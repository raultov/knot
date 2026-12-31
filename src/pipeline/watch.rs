//! Filesystem watch mode for real-time incremental indexing.
//!
//! Monitors the repository for changes to supported source files and the
//! directories holding them, and triggers the indexing pipeline
//! automatically with intelligent batching to avoid redundant re-indexing
//! when IDEs generate multiple events.

use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::config::Config;
use crate::db::{graph::GraphDb, vector::VectorDb};
use crate::pipeline::{
    files::is_supported_file,
    input::discover_files,
    parser::http_endpoints::is_app_config_file,
    progress::ProgressTracker,
    runner::run_indexing_pipeline_with_progress,
    state::{IndexState, STATE_DIR},
};

/// Setup and run the watch mode event loop.
///
/// This function:
/// 1. Creates a filesystem watcher, ignoring access events (see
///    [`is_content_event`])
/// 2. Groups filesystem events into batches, [`DEBOUNCE`] apart, keeping the
///    paths that can change what is indexed (see [`is_relevant_change`])
/// 3. Drains accumulated events before indexing to avoid redundant pipeline executions
/// 4. Deduplicates paths within a batch
/// 5. Triggers incremental re-indexing once per batch
/// 6. Leaves the events raised during a run to the next batch, so a change
///    saved while indexing is not lost
///
/// To keep the changes saved during an initial run as well, start a
/// [`RepoWatcher`] before it and [`RepoWatcher::run`] it afterwards.
pub async fn setup_watch_mode(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    index_state: &mut IndexState,
) -> Result<()> {
    setup_watch_mode_with_progress(
        cfg,
        vector_db,
        graph_db,
        index_state,
        Arc::new(ProgressTracker::new()),
    )
    .await
}

pub async fn setup_watch_mode_with_progress(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    index_state: &mut IndexState,
    progress: Arc<ProgressTracker>,
) -> Result<()> {
    RepoWatcher::start(cfg)?
        .with_progress(progress)
        .run(cfg, vector_db, graph_db, index_state)
        .await
}

/// A filesystem watcher over the repository that queues the content events
/// it sees until [`RepoWatcher::run`] handles them. Started before the
/// initial run of `--watch`, it keeps the changes saved during that run,
/// which the run may not have read (issue #77).
pub struct RepoWatcher {
    /// Kept alive: dropping it stops the watch.
    watcher: notify::RecommendedWatcher,
    /// The directories watched without their subdirectories, one of which
    /// cannot be read (see [`watch_tree`]).
    partly_watched: HashSet<PathBuf>,
    events: mpsc::UnboundedReceiver<Vec<PathBuf>>,
    progress: Arc<ProgressTracker>,
}

impl RepoWatcher {
    /// Starts watching `cfg.repo_path` and every directory below it that
    /// can be read.
    pub fn start(cfg: &Config) -> Result<Self> {
        let (tx, events) = mpsc::unbounded_channel::<Vec<PathBuf>>();

        // Every path of a content event is forwarded: the event loop batches
        // them and tells the relevant ones apart, with the index state at hand.
        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(event) = res
                    && is_content_event(&event.kind)
                    && !event.paths.is_empty()
                {
                    let _ = tx.send(event.paths);
                }
            })?;

        let mut partly_watched = HashSet::new();
        watch_tree(&mut watcher, Path::new(&cfg.repo_path), &mut partly_watched)?;
        if partly_watched.is_empty() {
            info!("Recursive watch mode enabled for {}", cfg.repo_path);
        } else {
            info!(
                "Watch mode enabled for the readable directories of {}",
                cfg.repo_path
            );
        }
        Ok(Self {
            watcher,
            partly_watched,
            events,
            progress: Arc::new(ProgressTracker::new()),
        })
    }

    /// Reports the progress of the runs the watcher triggers to `progress`.
    pub fn with_progress(mut self, progress: Arc<ProgressTracker>) -> Self {
        self.progress = progress;
        self
    }

    /// The event loop: handles the queued events, then every later one,
    /// until the watcher stops.
    pub async fn run(
        mut self,
        cfg: &Config,
        vector_db: &Arc<VectorDb>,
        graph_db: &Arc<GraphDb>,
        index_state: &mut IndexState,
    ) -> Result<()> {
        let repo_path = Path::new(&cfg.repo_path);
        let include_cf = cfg.include_config_files;
        while let Some(mut paths) = self.events.recv().await {
            // [PHASE 1] Let the burst this event starts settle, then drain every
            // event that arrived meanwhile: one pipeline run for changes made in
            // quick succession (an IDE save, a checkout).
            tokio::time::sleep(DEBOUNCE).await;
            while let Ok(mut more_paths) = self.events.try_recv() {
                paths.append(&mut more_paths);
            }

            // Deduplicate paths (IDEs may report the same file multiple times)
            paths.sort();
            paths.dedup();
            // Before the run, which reads the files already in them.
            self.watch_new_directories(&paths);
            paths.retain(|p| is_relevant_change(p, repo_path, index_state, include_cf));
            if paths.is_empty() {
                continue;
            }

            // Log the detected changes
            if paths.len() == 1 {
                info!("Change detected in: {}", paths[0].display());
            } else {
                info!(
                    "Changes detected in {} files, triggering update...",
                    paths.len()
                );
            }

            // [PHASE 2] Execute the pipeline once for all accumulated changes
            if let Err(e) = run_indexing_pipeline_with_progress(
                cfg,
                vector_db,
                graph_db,
                index_state,
                Arc::clone(&self.progress),
            )
            .await
            {
                error!("Error during incremental update: {e:#}");
            }
            // Events raised during the run stay queued for the next batch: a
            // change saved while indexing may postdate what the run read. The
            // run's own reads raise access events only, which are not queued.
        }

        Ok(())
    }

    /// Watch the directories among `paths` that appeared, or became readable,
    /// directly in a partly watched one: the watcher only follows new
    /// directories below a recursive watch.
    fn watch_new_directories(&mut self, paths: &[PathBuf]) {
        for path in paths {
            let in_partly_watched = path
                .parent()
                .is_some_and(|parent| self.partly_watched.contains(parent));
            if !in_partly_watched || !is_watchable_dir(path) {
                continue;
            }
            if let Err(e) = watch_tree(&mut self.watcher, path, &mut self.partly_watched) {
                warn_not_watched(path, &e);
            }
        }
    }
}

/// Watch `dir` and the directories below it. A recursive watch fails as a
/// whole on the first directory that cannot be read (a container's data
/// volume), leaving those listed after it unwatched (issue #189): `dir` is
/// then watched alone, recorded in `partly_watched`, and each of its
/// subdirectories in the same way, the unreadable ones skipped.
fn watch_tree(
    watcher: &mut impl Watcher,
    dir: &Path,
    partly_watched: &mut HashSet<PathBuf>,
) -> notify::Result<()> {
    match watcher.watch(dir, RecursiveMode::Recursive) {
        Err(e) if is_permission_denied(&e) => {}
        result => {
            partly_watched.remove(dir);
            return result;
        }
    }
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
    partly_watched.insert(dir.to_path_buf());
    let subdirectories = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_watchable_dir(path));
    for subdirectory in subdirectories {
        match watch_tree(watcher, &subdirectory, partly_watched) {
            // Unreadable, or deleted since it was listed.
            Err(e) if is_permission_denied(&e) || is_not_found(&e) => {
                warn_not_watched(&subdirectory, &e);
            }
            result => result?,
        }
    }
    Ok(())
}

/// Whether `path` is a directory whose changes can matter: neither a symlink,
/// which discovery never follows, nor knot's own `.knot/`.
fn is_watchable_dir(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name != STATE_DIR)
        && path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn is_permission_denied(e: &notify::Error) -> bool {
    matches!(&e.kind, notify::ErrorKind::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied)
}

fn is_not_found(e: &notify::Error) -> bool {
    match &e.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(io) => io.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

fn warn_not_watched(dir: &Path, e: &notify::Error) {
    warn!(
        "Not watching {}: {e}. Changes below it are only indexed by the next run",
        dir.display()
    );
}

/// How long a burst of filesystem events is collected before it is handled.
const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether an event kind can mean changed content. Access events (a file
/// opened or read, a directory listed) cannot, and every pipeline run raises
/// them for the files it hashes and the directories it walks: counting them
/// started a new run after each run, forever (issue #69).
fn is_content_event(kind: &notify::EventKind) -> bool {
    !kind.is_access()
}

/// Whether a filesystem event on `path` can change what is indexed:
/// - a supported file;
/// - a configuration file the HTTP links are computed from
///   (`application*.yml`, indexed or not), which a run with no indexed file
///   changed still reads (issue #148);
/// - an existing directory holding supported files (moved into the
///   repository, or the new name of a renamed one);
/// - a path the index state tracks files under (a directory moved out of
///   the repository, deleted, emptied, or the old name of a renamed one).
///
/// A directory move is reported for the directory alone, never for the
/// files inside it (issue #69). Events under knot's own `.knot/` directory
/// never count: every run rewrites the state file there.
fn is_relevant_change(
    path: &Path,
    repo_root: &Path,
    index_state: &IndexState,
    include_config_files: bool,
) -> bool {
    let rel = path.strip_prefix(repo_root).ok();
    if rel.is_some_and(|rel| rel.components().any(|c| c.as_os_str() == STATE_DIR)) {
        return false;
    }
    if is_supported_file(path, include_config_files) {
        return true;
    }
    if rel.is_some_and(|rel| is_app_config_file(&rel.to_string_lossy().replace('\\', "/"))) {
        return true;
    }
    if path.is_dir() && holds_supported_files(path, include_config_files) {
        return true;
    }
    rel.is_some_and(|rel| tracks_files_under(index_state, rel))
}

/// Whether discovery finds a file to index under the directory `dir`. A
/// directory it cannot walk counts, so its change is not missed.
fn holds_supported_files(dir: &Path, include_config_files: bool) -> bool {
    dir.to_str().is_none_or(|dir| {
        discover_files(dir, include_config_files).map_or(true, |files| !files.is_empty())
    })
}

/// Whether the index state tracks `rel` (repo-relative) or files below it.
fn tracks_files_under(index_state: &IndexState, rel: &Path) -> bool {
    let key = rel.to_string_lossy().replace('\\', "/");
    let key = key.trim_matches('/');
    if key.is_empty() {
        return !index_state.file_hashes.is_empty();
    }
    let below = format!("{key}/");
    index_state
        .file_hashes
        .keys()
        .any(|tracked| tracked == key || tracked.starts_with(&below))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A repository with `src/pkg/mod.py` tracked by the state, and the
    /// state for it.
    fn watched_repo() -> (tempfile::TempDir, IndexState) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/pkg")).unwrap();
        std::fs::write(dir.path().join("src/pkg/mod.py"), "def f():\n    pass\n").unwrap();
        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("src/pkg/mod.py".to_string(), "h".to_string());
        (dir, state)
    }

    /// Issue #69: a directory moved out of the repository (or renamed away)
    /// is reported as one missing path, which the state tracks files under.
    #[test]
    fn test_missing_directory_with_tracked_files_is_relevant() {
        let (dir, state) = watched_repo();
        let root = dir.path();
        std::fs::rename(root.join("src/pkg"), root.join("moved")).unwrap();
        assert!(is_relevant_change(
            &root.join("src/pkg"),
            root,
            &state,
            false
        ));
        // `src` is still there, emptied: the state still tracks files below.
        assert!(is_relevant_change(&root.join("src"), root, &state, false));
        assert!(!is_relevant_change(
            &root.join("src/pk"),
            root,
            &state,
            false
        ));
        assert!(!is_relevant_change(
            &root.join("other"),
            root,
            &state,
            false
        ));
    }

    /// Issue #69: a directory moved in (or the new name of a renamed one)
    /// counts when it holds a supported file.
    #[test]
    fn test_existing_directory_counts_when_it_holds_supported_files() {
        let (dir, state) = watched_repo();
        let root = dir.path();
        assert!(is_relevant_change(
            &root.join("src/pkg"),
            root,
            &state,
            false
        ));
        std::fs::create_dir_all(root.join("assets/img")).unwrap();
        std::fs::write(root.join("assets/img/logo.png"), b"png").unwrap();
        assert!(!is_relevant_change(
            &root.join("assets"),
            root,
            &state,
            false
        ));
    }

    /// Issue #189: a directory that cannot be read leaves every other one
    /// watched, whatever their order, new ones included.
    #[cfg(unix)]
    #[test]
    fn test_unreadable_directory_leaves_the_others_watched() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        // The watcher reports paths under the watched one.
        let root = dir.path().canonicalize().unwrap();
        let sources: Vec<PathBuf> = (1..=8).map(|i| root.join(format!("d{i}/qa"))).collect();
        for source in &sources {
            std::fs::create_dir_all(source).unwrap();
        }
        let blocked = root.join("volumes/db");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::create_dir_all(root.join("volumes/scripts")).unwrap();
        let set_mode = |mode: u32| {
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o000);
        if std::fs::read_dir(&blocked).is_ok() {
            return; // Root reads everything: nothing to test.
        }

        let cfg = Config {
            repo_path: root.to_str().unwrap().to_string(),
            ..crate::pipeline::runner::test_config()
        };
        let mut watcher = RepoWatcher::start(&cfg).unwrap();
        assert_eq!(
            watcher.partly_watched,
            HashSet::from([root.clone(), root.join("volumes")])
        );
        // A directory added to a partly watched one is watched once handled.
        let added = root.join("added/deep");
        std::fs::create_dir_all(&added).unwrap();
        watcher.watch_new_directories(&[root.join("added")]);

        let mut expected: HashSet<PathBuf> = sources
            .iter()
            .chain([&added, &root.join("volumes/scripts")])
            .map(|source| source.join("Svc.java"))
            .collect();
        for file in &expected {
            std::fs::write(file, "class Svc {}").unwrap();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !expected.is_empty() && std::time::Instant::now() < deadline {
            match watcher.events.try_recv() {
                Ok(paths) => paths.iter().for_each(|path| {
                    expected.remove(path);
                }),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        set_mode(0o755);
        assert!(expected.is_empty(), "never reported: {expected:?}");
    }

    /// Every run opens the files it hashes and lists the directories it
    /// walks: those access events must not start another run.
    #[test]
    fn test_only_content_events_count() {
        use notify::event::{
            AccessKind, AccessMode, CreateKind, DataChange, EventKind, ModifyKind, RemoveKind,
            RenameMode,
        };
        assert!(!is_content_event(&EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(!is_content_event(&EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
        for kind in [
            EventKind::Create(CreateKind::Folder),
            EventKind::Modify(ModifyKind::Data(DataChange::Any)),
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            EventKind::Remove(RemoveKind::Folder),
            EventKind::Any,
        ] {
            assert!(is_content_event(&kind), "{kind:?}");
        }
    }

    #[test]
    fn test_state_directory_and_unsupported_files_are_not_relevant() {
        let (dir, state) = watched_repo();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".knot")).unwrap();
        let state_file = root.join(".knot/index_state.json");
        std::fs::write(&state_file, "{}").unwrap();
        assert!(!is_relevant_change(&state_file, root, &state, true));
        assert!(!is_relevant_change(&root.join(".knot"), root, &state, true));
        assert!(!is_relevant_change(
            &root.join("notes.txt"),
            root,
            &state,
            false
        ));
        assert!(is_relevant_change(
            &root.join("src/new.py"),
            root,
            &state,
            false
        ));
    }

    /// Issue #148: a configuration file the HTTP links are computed from
    /// counts even when configuration files are not indexed; a test, build
    /// or hidden copy of it, or another YAML file, does not.
    #[test]
    fn test_application_config_counts_without_indexed_config_files() {
        let (dir, state) = watched_repo();
        let root = dir.path();
        for relevant in [
            "src/main/resources/application.yml",
            "src/main/resources/application-k8s.yaml",
            "application.properties",
            "srv/src/main/resources/bootstrap.yml",
            "src/main/resources/META-INF/microprofile-config.properties",
        ] {
            assert!(
                is_relevant_change(&root.join(relevant), root, &state, false),
                "{relevant}"
            );
        }
        for irrelevant in [
            "src/test/resources/application.yml",
            "target/classes/application.yml",
            ".idea/application.yml",
            "src/main/resources/logback.yml",
            "src/main/resources/application.json",
        ] {
            assert!(
                !is_relevant_change(&root.join(irrelevant), root, &state, false),
                "{irrelevant}"
            );
        }
    }

    /// Issues #309, #310: so do the files that Gradle build files take their
    /// group and their libraries from.
    #[test]
    fn test_gradle_properties_and_catalogs_count_without_indexed_config_files() {
        let (dir, state) = watched_repo();
        let root = dir.path();
        for (file, is_relevant) in [
            ("gradle.properties", true),
            ("core/gradle.properties", true),
            ("gradle/libs.versions.toml", true),
            ("gradle/wrapper/gradle-wrapper.properties", false),
            ("gradle/tools.versions.toml", false),
        ] {
            assert_eq!(
                is_relevant_change(&root.join(file), root, &state, false),
                is_relevant,
                "{file}"
            );
        }
    }

    #[test]
    fn test_watch_supported_files() {
        assert!(is_supported_file(Path::new("test.java"), true));
        assert!(is_supported_file(Path::new("test.ts"), true));
        assert!(is_supported_file(Path::new("test.tsx"), true));
        assert!(is_supported_file(Path::new("test.cts"), true));
        assert!(is_supported_file(Path::new("test.kt"), true));
        assert!(is_supported_file(Path::new("test.kts"), true));
        assert!(is_supported_file(Path::new("test.html"), true));
        assert!(is_supported_file(Path::new("test.css"), true));
        assert!(is_supported_file(Path::new("test.scss"), true));
        assert!(is_supported_file(Path::new("test.rs"), true));

        assert!(!is_supported_file(Path::new("test.txt"), true));
        assert!(is_supported_file(Path::new("test.py"), true));
        assert!(is_supported_file(Path::new("test.pyi"), true));
        assert!(is_supported_file(Path::new("test.pyw"), true));
        assert!(is_supported_file(Path::new("test.md"), true));
    }

    #[test]
    fn test_path_deduplication() {
        // Test that duplicate paths are correctly removed
        let mut paths = vec![
            PathBuf::from("src/file1.ts"),
            PathBuf::from("src/file2.ts"),
            PathBuf::from("src/file1.ts"),
            PathBuf::from("src/file3.ts"),
            PathBuf::from("src/file2.ts"),
        ];

        paths.sort();
        paths.dedup();

        assert_eq!(paths.len(), 3);
        assert_eq!(paths[0], PathBuf::from("src/file1.ts"));
        assert_eq!(paths[1], PathBuf::from("src/file2.ts"));
        assert_eq!(paths[2], PathBuf::from("src/file3.ts"));
    }

    #[test]
    fn test_path_deduplication_empty() {
        // Test that empty paths remain empty after deduplication
        let mut paths: Vec<PathBuf> = vec![];

        paths.sort();
        paths.dedup();

        assert_eq!(paths.len(), 0);
    }

    #[test]
    fn test_path_deduplication_single_element() {
        // Test that single element paths are preserved
        let mut paths = vec![PathBuf::from("src/only_file.ts")];

        paths.sort();
        paths.dedup();

        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], PathBuf::from("src/only_file.ts"));
    }

    #[test]
    fn test_path_deduplication_all_duplicates() {
        // Test that all duplicates of the same path are reduced to one
        let mut paths = vec![
            PathBuf::from("src/file.ts"),
            PathBuf::from("src/file.ts"),
            PathBuf::from("src/file.ts"),
            PathBuf::from("src/file.ts"),
        ];

        paths.sort();
        paths.dedup();

        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], PathBuf::from("src/file.ts"));
    }

    #[test]
    fn test_supported_file_extensions() {
        // Test all supported extensions
        let supported = vec!["file.java", "module.ts", "component.tsx", "script.cts"];

        for filename in supported {
            assert!(
                is_supported_file(Path::new(filename), true),
                "File {} should be supported",
                filename
            );
        }
    }

    #[test]
    fn test_unsupported_file_extensions() {
        // Test common unsupported extensions (JS/TS, CSS, HTML, Kotlin, Rust, Python, Markdown are now supported)
        let unsupported = vec![
            "document.txt",
            "image.png",
            "script.pyc",
            "script.pyo",
            "script.py.bak",
            "styles.less",
        ];

        for filename in unsupported {
            assert!(
                !is_supported_file(Path::new(filename), true),
                "File {} should not be supported",
                filename
            );
        }
    }

    #[test]
    fn test_supported_file_with_nested_paths() {
        // Test that files with nested paths are correctly identified
        let supported_paths = vec![
            "src/components/Frame.ts",
            "packages/core/src/index.ts",
            "lib/utils/helper.tsx",
            "main/java/com/example/MyClass.java",
        ];

        for path in supported_paths {
            assert!(
                is_supported_file(Path::new(path), true),
                "Path {} should be supported",
                path
            );
        }
    }

    #[test]
    fn test_path_batch_accumulation_logic() {
        // Test the logic of accumulating multiple batches into one
        let mut batch1 = vec![PathBuf::from("src/file1.ts"), PathBuf::from("src/file2.ts")];

        let batch2 = vec![
            PathBuf::from("src/file3.ts"),
            PathBuf::from("src/file1.ts"), // Duplicate
        ];

        // Simulate appending batches
        batch1.append(&mut batch2.clone());

        // Simulate deduplication
        batch1.sort();
        batch1.dedup();

        assert_eq!(batch1.len(), 3);
        assert!(batch1.contains(&PathBuf::from("src/file1.ts")));
        assert!(batch1.contains(&PathBuf::from("src/file2.ts")));
        assert!(batch1.contains(&PathBuf::from("src/file3.ts")));
    }

    #[test]
    fn test_supported_files_case_sensitivity() {
        // Test that file extension matching is case-sensitive
        // (as per Rust's default behavior)
        assert!(is_supported_file(Path::new("file.ts"), true));
        // .TS (uppercase) should not be supported as is_supported_file uses lowercase matching
        assert!(!is_supported_file(Path::new("file.TS"), true));
    }
}
