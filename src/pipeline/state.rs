//! File state tracking for incremental indexing.
//!
//! Manages a persistent index state file (.knot/index_state.json) that tracks
//! SHA-256 hashes of indexed source files to enable incremental re-indexing.
//!
//! File hashes are keyed by **canonical repo-relative paths** (see
//! `docs/specs/relative_file_paths.md` §3.2). Callers pass absolute
//! `PathBuf`s in (discovery is unchanged); the relative key is computed
//! against `repo_root` on every classification.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

use crate::pipeline::files::to_repo_relative;
use crate::pipeline::rust_crate_discovery::{CrateDiscovery, is_crate_manifest};

/// State directory name within the repository.
pub(crate) const STATE_DIR: &str = ".knot";

/// State file name containing file hashes.
const STATE_FILE: &str = "index_state.json";

/// Current on-disk version of the index state file.
///
/// Bumping this number forces a clean re-index because earlier versions
/// produced FQNs that are incompatible with the current schema (e.g. Rust
/// entities now carry crate-qualified FQNs introduced in v2, and
/// `__fixture::`/`__loose::` prefixed FQNs for non-src files in v3)
/// — or embeddings that are incomparable with the current ones (v5: the
/// embed text now carries the FQN, the tokenized identifier and the
/// tokenized outgoing call names, and every Rust entity keeps its
/// signature, so vectors built by v4 and earlier must be rebuilt).
///
/// v6: the embed text now leads with a natural-language role sentence
/// (identifier phrase + first docstring sentence, or the outgoing call
/// names for doc-less callables) and the embedding model is configurable
/// via `KNOT_EMBED_MODEL`. Vectors built by v5 and earlier are
/// incomparable and must be rebuilt.
///
/// v7: adds the optional `is_test_context` payload field (absent-tolerant)
/// and the optional `embed_model` marker. Old versions are accepted via
/// [`MIN_COMPATIBLE_STATE_VERSION`]: the model that produced the vectors is
/// tracked by the `:Repository` embed marker (see
/// `crate::startup_guard`), NOT by this number — a version bump here would
/// force every upgrading user into a re-index, which the two-model
/// selection plan explicitly rejects.
const CURRENT_STATE_VERSION: u32 = 7;

/// Oldest on-disk schema whose vectors remain valid. v6 introduced the
/// role-sentence embed text; v7 only adds the optional `is_test_context`
/// payload field, which is absent-tolerant — so a v6 index needs no
/// re-index. The model that produced the vectors is tracked by the
/// `:Repository` marker, not by this number.
const MIN_COMPATIBLE_STATE_VERSION: u32 = 6;

/// Returns the cache directory for fastembed models.
/// Prioritizes the `KNOT_FASTEMBED_CACHE_DIR` environment variable, whose
/// leading `~/` is the home directory: no shell expands it in a `.env` file
/// (issue #191).
/// If not set, defaults to `<repo_path>/.knot/fastembed_cache/`.
pub fn fastembed_cache_dir(repo_path: &str) -> PathBuf {
    if let Ok(custom_dir) = std::env::var("KNOT_FASTEMBED_CACHE_DIR") {
        return expand_home(&custom_dir, std::env::home_dir());
    }
    Path::new(repo_path).join(STATE_DIR).join("fastembed_cache")
}

/// `path` with a leading `~` component replaced with `home`; `path` as
/// written without one, or when the home directory is unknown.
fn expand_home(path: &str, home: Option<PathBuf>) -> PathBuf {
    match (Path::new(path).strip_prefix("~"), home) {
        (Ok(below), Some(home)) if !home.as_os_str().is_empty() => home.join(below),
        _ => PathBuf::from(path),
    }
}

/// Classification of a file based on state comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStatus {
    /// File exists in both old and new state with identical hash.
    Unchanged,
    /// File exists in both states but hash differs.
    Modified,
    /// File exists in new state but not in old state.
    Added,
    /// File exists in old state but not in new state.
    Deleted,
}

/// Type alias for file classification result: (unchanged, modified, added, deleted)
pub type FileClassification = (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>, Vec<String>);

/// The SHA-256 (hex) of the content the parser read from each file, keyed by
/// the path it was given (see `crate::pipeline::parser::FileReadCallback`).
pub type ReadHashes = HashMap<PathBuf, String>;

/// For each file, the files whose content its entities were built from
/// besides its own: the files its endpoints looked up route constants in
/// (issue #74). All paths are repo-relative. A dependency `dir/*.ext`
/// stands for the files of `dir` (not of its subdirectories) whose name ends
/// with `.ext`, those added later included (issue #81), and `**/*.ext` for
/// those of every directory (issue #114). A dependency
/// `jvm-package:<package>#<name>` ([`PACKAGE_DEPENDENCY`]) stands for the Java
/// and Kotlin files declaring that name in that package, wherever they are
/// (issue #105), and `rust-crate:<manifest>=<layout>`
/// ([`RUST_CRATE_DEPENDENCY`]) for the crate a Rust file was qualified against
/// (issue #147).
pub type FileDependencies = BTreeMap<String, BTreeSet<String>>;

/// Prefix of a [`FileDependencies`] entry naming a type or a constant of a
/// Java/Kotlin package rather than a path, `<package>#<name>`: any file of the
/// package may declare it later, whatever its directory (issue #105). Up to
/// version 1.39.3 an entry named the package only, for all its files.
pub(crate) const PACKAGE_DEPENDENCY: &str = "jvm-package:";

/// Prefix of a [`FileDependencies`] entry naming the crate a Rust file's
/// FQNs are anchored at: `rust-crate:<manifest>=<layout>`, the crate name
/// and the files its manifest makes the root of a crate
/// (`CrateRoot::layout`), or `rust-crate:` for a file of no crate. The file
/// is re-parsed when that manifest declares another layout or is deleted,
/// and when a manifest is added (or gains a name) between the file and that
/// manifest's directory, or anywhere above a file of no crate (issue #147).
/// An edit keeping the layout (a version or dependency bump) re-parses
/// nothing.
pub(crate) const RUST_CRATE_DEPENDENCY: &str = "rust-crate:";

/// The hash of a file an unfinished run was indexing: that of no content, so
/// the file is never classified as unchanged (see [`IndexState::begin_run`]).
const PENDING_HASH: &str = "";

/// Persistent index state tracking file hashes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexState {
    /// Schema version of the on-disk state file. Versions older than
    /// [`MIN_COMPATIBLE_STATE_VERSION`] are treated as incompatible and
    /// force a full re-index on load; versions newer than
    /// [`CURRENT_STATE_VERSION`] are rejected (downgrade).
    #[serde(default)]
    pub version: u32,
    /// Map of file_path -> SHA-256 hash (hex string).
    pub file_hashes: HashMap<String, String>,
    /// The embedding model that built the vectors recorded in this state.
    /// Absent in v6 files (deserialized to `None` — absent-tolerant) and
    /// written by every new save. The Neo4j `:Repository` marker is the
    /// authority; this field is a belt-and-braces local defense for an
    /// indexer run without graph access.
    #[serde(default)]
    pub embed_model: Option<String>,
    /// The repository name the tracked files were indexed under. The state
    /// file is per directory, so a directory indexed under two names holds
    /// the hashes of the last one (issue #64). Absent in files written by
    /// earlier versions (deserialized to `None` — absent-tolerant).
    #[serde(default)]
    pub repo_name: Option<String>,
    /// The files each tracked file depends on (see [`FileDependencies`]): a
    /// change to one of them re-parses the dependent file (issue #74).
    /// Absent in files written by earlier versions (absent-tolerant).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub file_dependencies: FileDependencies,
    /// The files the parser could not read, by repo-relative path. While a
    /// file stays unreadable it is classified as unchanged, so a run with
    /// nothing else to index has nothing to do; once it can be read, it is
    /// added (issue #82). Absent in files written by earlier versions
    /// (absent-tolerant).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unreadable_files: BTreeSet<String>,
    /// Whether an incremental run started and did not end: the graph may
    /// hold what it wrote without the edges of the files it left unchanged,
    /// which the next run then binds again. Absent in files written by
    /// earlier versions (absent-tolerant).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfinished_run: bool,
}

impl Default for IndexState {
    fn default() -> Self {
        Self {
            version: CURRENT_STATE_VERSION,
            file_hashes: HashMap::new(),
            embed_model: None,
            repo_name: None,
            file_dependencies: FileDependencies::new(),
            unreadable_files: BTreeSet::new(),
            unfinished_run: false,
        }
    }
}

impl IndexState {
    /// Load the index state from disk, or return empty state if not found.
    ///
    /// Returns an error when the on-disk state is older than
    /// [`MIN_COMPATIBLE_STATE_VERSION`] (incompatible FQN/embed schema) or
    /// newer than [`CURRENT_STATE_VERSION`] (downgrade) because the caller
    /// flags `--clean`.
    pub fn load_for_indexer(
        repo_path: &str,
        configured_embed_model: &str,
        clean: bool,
    ) -> Result<Self> {
        let state = Self::load(repo_path)?;
        if !clean {
            state.ensure_built_with(configured_embed_model)?;
        }
        Ok(state)
    }

    /// Belt-and-braces defense: the persisted model is not authoritative (the
    /// Neo4j `:Repository` marker is), but if the on-disk state was written
    /// under a different model and the run is not a clean re-index, the
    /// vectors recorded here would be mixed with new-model ones on an
    /// incremental run.
    fn ensure_built_with(&self, configured_embed_model: &str) -> Result<()> {
        if let Some(model) = &self.embed_model
            && model != configured_embed_model
        {
            anyhow::bail!(
                "The persisted index state was built with embedding model '{model}' \
                 but this run is configured with '{configured_embed_model}'. \
                 Run `knot-indexer --clean` to rebuild this repository with '{configured_embed_model}'."
            );
        }
        Ok(())
    }

    /// Takes the state file in place of `self`, which was read before the run
    /// waited for the others of its directory (issue #290). The file is right:
    /// every run ends by saving it, and one that wipes the repository starts by
    /// deleting it.
    pub(crate) fn read_again(
        &mut self,
        repo_path: &str,
        configured_embed_model: &str,
    ) -> Result<()> {
        let saved = Self::read(repo_path)?.unwrap_or_default();
        saved.ensure_built_with(configured_embed_model)?;
        if saved.file_hashes != self.file_hashes {
            info!(
                "Another run changed the index state meanwhile: it tracks {} files",
                saved.file_hashes.len()
            );
        }
        *self = saved;
        Ok(())
    }

    /// Load the index state from disk, or return empty state if not found.
    fn load(repo_path: &str) -> Result<Self> {
        let Some(state) = Self::read(repo_path)? else {
            info!("No existing index state found — will perform full indexing");
            return Ok(Self::default());
        };
        info!(
            "Loaded index state v{} with {} tracked files",
            state.version,
            state.file_hashes.len()
        );
        Ok(state)
    }

    /// The state file, `None` when there is none.
    ///
    /// One that is not valid JSON (truncated, corrupt) is treated like a
    /// missing one: the run indexes every file, which wipes the repository
    /// first, and saves a new state (issue #70).
    fn read(repo_path: &str) -> Result<Option<Self>> {
        let state_path = Self::state_file_path(repo_path);

        if !state_path.exists() {
            return Ok(None);
        }

        let content = fs::read(&state_path)
            .with_context(|| format!("Failed to read state file: {}", state_path.display()))?;

        let state: IndexState = match serde_json::from_slice(&content) {
            Ok(state) => state,
            Err(e) => {
                warn!(
                    "The index state file {} is unreadable ({e}) — ignoring it and indexing \
                     every file",
                    state_path.display()
                );
                return Ok(None);
            }
        };

        if state.version < MIN_COMPATIBLE_STATE_VERSION {
            anyhow::bail!(
                "Detected index_state v{}; the minimum compatible version is v{} \
                 (current v{}). The on-disk index is incompatible.\n\
                 Run `knot-indexer --clean` to rebuild from scratch.",
                state.version,
                MIN_COMPATIBLE_STATE_VERSION,
                CURRENT_STATE_VERSION
            );
        }

        if state.version > CURRENT_STATE_VERSION {
            anyhow::bail!(
                "Detected index_state v{}, which is newer than this knot understands \
                 (current v{}). The index was written by a newer knot version.\n\
                 Upgrade knot, or run `knot-indexer --clean` to rebuild from scratch.",
                state.version,
                CURRENT_STATE_VERSION
            );
        }

        Ok(Some(state))
    }

    /// Save the index state to disk.
    pub fn save(&self, repo_path: &str) -> Result<()> {
        let state_dir = Self::state_dir_path(repo_path);
        let state_path = Self::state_file_path(repo_path);

        // Ensure .knot directory exists
        fs::create_dir_all(&state_dir).with_context(|| {
            format!("Failed to create state directory: {}", state_dir.display())
        })?;

        let to_persist = Self {
            version: CURRENT_STATE_VERSION,
            file_hashes: self.file_hashes.clone(),
            embed_model: self.embed_model.clone(),
            repo_name: self.repo_name.clone(),
            file_dependencies: self.file_dependencies.clone(),
            unreadable_files: self.unreadable_files.clone(),
            unfinished_run: self.unfinished_run,
        };

        let content = serde_json::to_string_pretty(&to_persist)
            .context("Failed to serialize index state to JSON")?;

        // Written next to the state file, then renamed over it: an
        // interrupted save leaves the previous state, never a truncated one
        // (issue #70).
        let temp_path = state_dir.join(format!("{STATE_FILE}.{}.tmp", std::process::id()));
        fs::write(&temp_path, content)
            .with_context(|| format!("Failed to write state file: {}", temp_path.display()))?;
        if let Err(e) = fs::rename(&temp_path, &state_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(e)
                .with_context(|| format!("Failed to write state file: {}", state_path.display()));
        }

        info!(
            "Saved index state v{} with {} tracked files",
            CURRENT_STATE_VERSION,
            self.file_hashes.len()
        );

        Ok(())
    }

    /// Record that an incremental run starts on the files `pending`
    /// (repo-relative), until [`Self::save`] is called with its outcome;
    /// returns whether the previous one did not end.
    ///
    /// The run deletes what the databases hold of these files, or writes some
    /// of it, before it ends: each gets [`PENDING_HASH`], so that after a run
    /// cut short the next one indexes it again, or deletes it when it is
    /// gone, whatever its content is by then (issue #210).
    pub fn begin_run(&mut self, repo_path: &str, pending: &[String]) -> Result<bool> {
        let unfinished = std::mem::replace(&mut self.unfinished_run, true);
        for file in pending {
            self.file_hashes
                .insert(file.clone(), PENDING_HASH.to_string());
        }
        self.save(repo_path)?;
        Ok(unfinished)
    }

    /// Delete the state file, if any. A run that wipes the repository from
    /// the databases calls it first: if the run fails after the wipe, the
    /// next one finds no state and indexes every file (issue #59).
    pub fn discard(repo_path: &str) -> Result<()> {
        let state_path = Self::state_file_path(repo_path);
        match fs::remove_file(&state_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e)
                .with_context(|| format!("Failed to delete state file: {}", state_path.display())),
        }
    }

    /// Compute the SHA-256 hash of a file.
    pub fn compute_file_hash(file_path: &Path) -> Result<String> {
        let content = fs::read(file_path)
            .with_context(|| format!("Failed to read file for hashing: {}", file_path.display()))?;
        Ok(Self::hash_bytes(&content))
    }

    /// The SHA-256 (hex) of a file's content, as recorded in the state.
    pub fn hash_bytes(content: &[u8]) -> String {
        use std::fmt::Write as _;

        let hash = Sha256::digest(content);
        let mut hex = String::with_capacity(hash.len() * 2);
        for byte in hash {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    /// Classify files based on state comparison.
    ///
    /// `current_files` are absolute `PathBuf`s from `discover_files`.
    /// `repo_root` is the canonicalized repo root used to compute relative
    /// keys (see `docs/specs/relative_file_paths.md` §3.2). The returned
    /// `unchanged`/`modified`/`added` vectors carry absolute paths (callers
    /// need them for I/O); the `deleted` list carries relative keys (to
    /// match what is persisted and to plug into `delete_by_file_paths`).
    ///
    /// Returns four vectors:
    /// - unchanged: files with identical hashes
    /// - modified: files with different hashes
    /// - added: new files not in old state
    /// - deleted: files in old state but not on disk (relative keys)
    ///
    /// A file that cannot be read is classified as modified (or added) so
    /// that the parser, which skips it with a warning, decides its fate:
    /// its old entities are removed and the state forgets it, as a `--clean`
    /// run would leave it (issue #73). The state then remembers it as
    /// unreadable, and it is classified as unchanged while it stays so
    /// (issue #82); an unreadable file gone from the disk is deleted.
    ///
    /// An unchanged file that depends on a changed one (see
    /// [`FileDependencies`]) is classified as modified (issue #74).
    pub fn classify_files(
        &self,
        current_files: &[PathBuf],
        repo_root: &Path,
    ) -> Result<FileClassification> {
        let mut unchanged = Vec::new();
        let mut modified = Vec::new();
        let mut added = Vec::new();
        let mut changed_keys: HashSet<String> = HashSet::new();

        // Build a set of current *relative* file paths for deletion detection
        let current_rel_paths: HashSet<String> = current_files
            .iter()
            .map(|p| to_repo_relative(p, repo_root))
            .collect();

        // Classify current files
        for file_path in current_files {
            let key = to_repo_relative(file_path, repo_root);
            let current_hash = Self::compute_file_hash(file_path);

            match (self.file_hashes.get(&key), current_hash) {
                (Some(old_hash), Ok(hash)) if *old_hash == hash => {
                    unchanged.push(file_path.clone());
                    continue;
                }
                (None, Err(e)) if self.unreadable_files.contains(&key) => {
                    log_still_unreadable(&key, &e);
                    unchanged.push(file_path.clone());
                    continue;
                }
                (Some(_old_hash), _) => {
                    modified.push(file_path.clone());
                }
                (None, _) => {
                    added.push(file_path.clone());
                }
            }
            changed_keys.insert(key);
        }

        // Detect deleted files (in old state but not in current) — relative keys.
        let deleted: Vec<String> = self
            .file_hashes
            .keys()
            .chain(&self.unreadable_files)
            .filter(|old_path| !current_rel_paths.contains(*old_path))
            .cloned()
            .collect();
        changed_keys.extend(deleted.iter().cloned());

        let changed_names = changed_package_dependencies(
            self.file_dependencies.values().flatten(),
            modified.iter().chain(&added),
        );
        // The changed manifests, read only when a Rust file depends on its
        // crate (issue #147).
        let manifest_changes: std::cell::OnceCell<HashMap<String, Option<String>>> =
            std::cell::OnceCell::new();
        let crate_changed = |file: &str, entry: &str| {
            crate_dependency_changed(
                file,
                entry,
                manifest_changes
                    .get_or_init(|| changed_manifests(&modified, &added, &deleted, repo_root)),
            )
        };
        let (dependents, unchanged): (Vec<PathBuf>, Vec<PathBuf>) =
            unchanged.into_iter().partition(|file_path| {
                let key = to_repo_relative(file_path, repo_root);
                self.file_dependencies.get(&key).is_some_and(|deps| {
                    deps.iter().any(|dep| {
                        if dep.starts_with(PACKAGE_DEPENDENCY) {
                            changed_names.contains(dep.as_str())
                        } else if let Some(entry) = dep.strip_prefix(RUST_CRATE_DEPENDENCY) {
                            crate_changed(&key, entry)
                        } else {
                            names_changed(dep, &changed_keys)
                        }
                    })
                })
            });
        if !dependents.is_empty() {
            info!(
                "{} unchanged file(s) depend on a changed file and will be re-indexed",
                dependents.len()
            );
            modified.extend(dependents);
        }

        Ok((unchanged, modified, added, deleted))
    }

    /// Update the state with the hashes of the files a run parsed.
    ///
    /// `files` are absolute paths (from discovery / parsing). Keys stored
    /// in `file_hashes` are canonical relative paths against `repo_root`
    /// (see `docs/specs/relative_file_paths.md` §3.2).
    ///
    /// Each file gets the hash of the content the parser read
    /// (`read_hashes`), not of its content now: the files are not read
    /// again, so one edited since is re-parsed by the next run, and one
    /// deleted since is classified as deleted by it. A file the parser could
    /// not read is forgotten (issue #66), and remembered as unreadable while
    /// it still exists (issue #82).
    ///
    /// Each file's dependencies are replaced by those its parse reported
    /// (`dependencies`, keyed by repo-relative path).
    pub fn update_files(
        &mut self,
        files: &[PathBuf],
        read_hashes: &ReadHashes,
        dependencies: &FileDependencies,
        repo_root: &Path,
    ) {
        for file_path in files {
            let key = to_repo_relative(file_path, repo_root);
            self.file_dependencies.remove(&key);
            self.unreadable_files.remove(&key);
            match read_hashes.get(file_path) {
                Some(hash) => {
                    if let Some(deps) = dependencies.get(&key) {
                        self.file_dependencies.insert(key.clone(), deps.clone());
                    }
                    self.file_hashes.insert(key, hash.clone());
                }
                None => {
                    self.file_hashes.remove(&key);
                    if file_path.exists() {
                        self.unreadable_files.insert(key);
                    }
                }
            }
        }
    }

    /// Remove files from the state.
    pub fn remove_files(&mut self, file_paths: &[String]) {
        for path in file_paths {
            self.file_hashes.remove(path);
            self.file_dependencies.remove(path);
            self.unreadable_files.remove(path);
        }
    }

    /// Get the path to the .knot directory.
    fn state_dir_path(repo_path: &str) -> PathBuf {
        Path::new(repo_path).join(STATE_DIR)
    }

    /// Get the path to the index_state.json file.
    fn state_file_path(repo_path: &str) -> PathBuf {
        Self::state_dir_path(repo_path).join(STATE_FILE)
    }
}

/// Whether the dependency `dep` (see [`FileDependencies`]) names one of the
/// `changed` files: that file itself or, for a `dir/*.ext` pattern, a file of
/// `dir` whose name ends with `.ext` (issue #81); for `**/*.ext`, a file of
/// any directory (issue #114).
fn names_changed(dep: &str, changed: &HashSet<String>) -> bool {
    let (dir, name) = dep.rsplit_once('/').unwrap_or(("", dep));
    let Some(suffix) = name.strip_prefix('*') else {
        return changed.contains(dep);
    };
    changed.iter().any(|key| {
        let (key_dir, key_name) = key.rsplit_once('/').unwrap_or(("", key));
        (dir == ANY_DIRECTORY || key_dir == dir) && key_name.ends_with(suffix)
    })
}

/// The directory part of a dependency pattern naming the files of every
/// directory: `**/*.vcl`.
const ANY_DIRECTORY: &str = "**";

/// The changed `Cargo.toml` files among the modified, added and deleted
/// ones, by repo-relative path, with the layout of the crate each declares
/// now: `None` when it declares none or was deleted.
fn changed_manifests(
    modified: &[PathBuf],
    added: &[PathBuf],
    deleted: &[String],
    repo_root: &Path,
) -> HashMap<String, Option<String>> {
    let present = modified.iter().chain(added).filter_map(|path| {
        let key = to_repo_relative(path, repo_root);
        is_crate_manifest(&key).then(|| (key, CrateDiscovery::layout_of(path)))
    });
    let gone = deleted
        .iter()
        .filter(|key| is_crate_manifest(key))
        .map(|key| (key.clone(), None));
    present.chain(gone).collect()
}

/// Whether the crate the Rust `file` was qualified against, recorded as
/// `entry` (`<manifest>=<layout>`, or empty for no crate; see
/// [`RUST_CRATE_DEPENDENCY`]), is no longer the one it belongs to.
fn crate_dependency_changed(
    file: &str,
    entry: &str,
    changes: &HashMap<String, Option<String>>,
) -> bool {
    // A layout never holds a `=`, the manifest's path may (issue #159).
    let (manifest, layout) = entry.rsplit_once('=').unwrap_or(("", ""));
    let owner_dir = (!manifest.is_empty()).then(|| manifest_dir(manifest));
    if owner_dir.is_some()
        && let Some(layout_now) = changes.get(manifest)
        && layout_now.as_deref() != Some(layout)
    {
        return true;
    }
    // A manifest added, or gaining a name, nearer to the file than its
    // crate's: crate discovery takes the innermost one declaring a name.
    changes.iter().any(|(path, layout_now)| {
        let dir = manifest_dir(path);
        layout_now.is_some()
            && path != manifest
            && (dir.is_empty() || file.starts_with(&format!("{dir}/")))
            && owner_dir.is_none_or(|owner| {
                dir != owner && (owner.is_empty() || dir.starts_with(&format!("{owner}/")))
            })
    })
}

/// The directory of the repo-relative manifest `path`: `""` at the root.
fn manifest_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The [`PACKAGE_DEPENDENCY`]s among `dependencies` that one of the `changed`
/// files declares. Those files are read only when there are some.
fn changed_package_dependencies<'a>(
    dependencies: impl Iterator<Item = &'a String>,
    changed: impl Iterator<Item = &'a PathBuf>,
) -> HashSet<&'a str> {
    let mut by_package: HashMap<&str, HashMap<&str, &'a str>> = HashMap::new();
    for dependency in dependencies {
        if let Some(entry) = dependency.strip_prefix(PACKAGE_DEPENDENCY) {
            let (package, name) = entry.split_once('#').unwrap_or((entry, ""));
            let names = by_package.entry(package).or_default();
            names.insert(name, dependency);
        }
    }
    let mut found = HashSet::new();
    if by_package.is_empty() {
        return found;
    }
    let is_jvm = |path: &&PathBuf| path.extension().is_some_and(|e| e == "java" || e == "kt");
    for path in changed.filter(is_jvm) {
        let package = crate::pipeline::parser::declared_jvm_package(path);
        if let Some(names) = package.and_then(|package| by_package.get(package.as_str())) {
            let declared = crate::pipeline::parser::declared_jvm_names(path);
            let changed = names
                .iter()
                .filter(|(name, _)| name.is_empty() || declared.contains(**name));
            found.extend(changed.map(|(_, dependency)| dependency));
        }
    }
    found
}

/// Tracing macros carry a large clippy cognitive-complexity cost, so the
/// classification logs through this helper.
fn log_still_unreadable(key: &str, error: &anyhow::Error) {
    warn!("Skipping {key}: still unreadable ({})", error.root_cause());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn test_compute_file_hash() {
        let dir = tempdir().unwrap();
        let file_path = dir.path().join("test.txt");
        fs::write(&file_path, "test content").unwrap();

        let hash = IndexState::compute_file_hash(&file_path).unwrap();
        // SHA-256 for "test content" is 6ae8a75555209fd6c44157c0aed8016e763ff435a19cf186f76863140143ff72
        assert_eq!(
            hash,
            "6ae8a75555209fd6c44157c0aed8016e763ff435a19cf186f76863140143ff72"
        );

        // Hash should change if content changes
        fs::write(&file_path, "updated content").unwrap();
        let updated_hash = IndexState::compute_file_hash(&file_path).unwrap();
        assert_ne!(hash, updated_hash);
    }

    /// Issue #191: the `~/` of `.env.example` is the home directory.
    #[test]
    fn test_expand_home() {
        let home = || Some(PathBuf::from("/home/me"));
        for (path, expected) in [
            ("~/.cache/knot", "/home/me/.cache/knot"),
            ("~", "/home/me"),
            ("/srv/cache", "/srv/cache"),
            ("cache/~/x", "cache/~/x"),
            ("~other/cache", "~other/cache"),
        ] {
            assert_eq!(expand_home(path, home()), PathBuf::from(expected), "{path}");
        }
        assert_eq!(expand_home("~/x", None), PathBuf::from("~/x"));
    }

    #[test]
    fn test_state_save_and_load() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("file1.ts".to_string(), "hash1".to_string());
        state
            .file_hashes
            .insert("file2.java".to_string(), "hash2".to_string());

        // Save state
        state.save(repo_path).unwrap();

        // Verify file exists
        let state_file = dir.path().join(".knot").join("index_state.json");
        assert!(state_file.exists());

        // Load state
        let loaded_state = IndexState::load(repo_path).unwrap();

        // Check if loaded state matches original
        assert_eq!(loaded_state.file_hashes.len(), 2);
        assert_eq!(loaded_state.file_hashes.get("file1.ts").unwrap(), "hash1");
        assert_eq!(loaded_state.file_hashes.get("file2.java").unwrap(), "hash2");
    }

    #[test]
    fn test_classify_files() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let unchanged_file = repo_root.join("unchanged.ts");
        let modified_file = repo_root.join("modified.java");
        let added_file = repo_root.join("added.tsx");

        fs::write(&unchanged_file, "unchanged").unwrap();
        fs::write(&modified_file, "original content").unwrap();
        fs::write(&added_file, "new file").unwrap();

        let mut state = IndexState::default();
        // Keys are relative to repo_root (canonicalized).
        state.file_hashes.insert(
            to_repo_relative(&unchanged_file, repo_root),
            IndexState::compute_file_hash(&unchanged_file).unwrap(),
        );
        state.file_hashes.insert(
            to_repo_relative(&modified_file, repo_root),
            "fake_old_hash".to_string(),
        );
        state
            .file_hashes
            .insert("deleted.java".to_string(), "deleted_hash".to_string());

        // Files currently on disk (absolute paths from discover_files).
        let current_files = vec![
            unchanged_file.clone(),
            modified_file.clone(),
            added_file.clone(),
        ];

        let (unchanged, modified, added, deleted) =
            state.classify_files(&current_files, repo_root).unwrap();

        assert_eq!(unchanged.len(), 1);
        assert_eq!(unchanged[0], unchanged_file);

        assert_eq!(modified.len(), 1);
        assert_eq!(modified[0], modified_file);

        assert_eq!(added.len(), 1);
        assert_eq!(added[0], added_file);

        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0], "deleted.java");
    }

    /// Issue #73: a file that cannot be read no longer fails the whole
    /// classification. It goes to the parser like a changed file.
    #[test]
    fn test_classify_files_routes_unreadable_files_to_the_parser() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        // Reading a directory fails on every platform, even as root.
        let tracked_unreadable = repo_root.join("tracked.py");
        let new_unreadable = repo_root.join("new.py");
        fs::create_dir(&tracked_unreadable).unwrap();
        fs::create_dir(&new_unreadable).unwrap();
        let readable = repo_root.join("readable.py");
        fs::write(&readable, "def alpha():\n    pass\n").unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("tracked.py".to_string(), "old_hash".to_string());
        state
            .file_hashes
            .insert("readable.py".to_string(), "old_hash".to_string());

        let (unchanged, modified, added, deleted) = state
            .classify_files(
                &[
                    tracked_unreadable.clone(),
                    new_unreadable.clone(),
                    readable.clone(),
                ],
                repo_root,
            )
            .unwrap();

        assert!(unchanged.is_empty());
        assert_eq!(modified, vec![tracked_unreadable, readable]);
        assert_eq!(added, vec![new_unreadable]);
        assert!(deleted.is_empty());
    }

    /// Issue #74: an unchanged file is re-parsed when a file it depends on
    /// was modified, added or deleted.
    #[test]
    fn test_classify_files_reparses_dependents_of_changed_files() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let write = |name: &str| {
            let path = repo_root.join(name);
            fs::write(&path, name).unwrap();
            path
        };
        let paths = write("Paths.java");
        let on_modified = write("OrderController.java");
        let on_added = write("NewController.java");
        let on_deleted = write("OldController.java");
        let on_unchanged = write("StableController.java");
        let independent = write("Util.java");
        let added = write("Added.java");

        let mut state = IndexState::default();
        for file in [
            &on_modified,
            &on_added,
            &on_deleted,
            &on_unchanged,
            &independent,
        ] {
            state.file_hashes.insert(
                to_repo_relative(file, repo_root),
                IndexState::compute_file_hash(file).unwrap(),
            );
        }
        state
            .file_hashes
            .insert("Paths.java".to_string(), "old".to_string());
        state
            .file_hashes
            .insert("Gone.java".to_string(), "gone".to_string());
        let deps = |files: &[&str]| files.iter().map(|f| f.to_string()).collect();
        state.file_dependencies = [
            ("OrderController.java".to_string(), deps(&["Paths.java"])),
            ("NewController.java".to_string(), deps(&["Added.java"])),
            ("OldController.java".to_string(), deps(&["Gone.java"])),
            ("StableController.java".to_string(), deps(&["Util.java"])),
        ]
        .into_iter()
        .collect();

        let current = [
            paths.clone(),
            on_modified.clone(),
            on_added.clone(),
            on_deleted.clone(),
            on_unchanged.clone(),
            independent.clone(),
            added.clone(),
        ];
        let (unchanged, modified, added_files, deleted) =
            state.classify_files(&current, repo_root).unwrap();

        assert_eq!(unchanged, vec![on_unchanged, independent]);
        assert_eq!(modified, vec![paths, on_modified, on_added, on_deleted]);
        assert_eq!(added_files, vec![added]);
        assert_eq!(deleted, vec!["Gone.java".to_string()]);
    }

    /// Issue #81: a `dir/*.kt` dependency names the `.kt` files of `dir`,
    /// those added since included, but not those of its subdirectories or
    /// with another extension.
    #[test]
    fn test_names_changed_matches_directory_patterns() {
        let changed =
            |keys: &[&str]| -> HashSet<String> { keys.iter().map(|k| k.to_string()).collect() };
        let pattern = "src/com/x/*.kt";
        assert!(names_changed(pattern, &changed(&["src/com/x/Routes.kt"])));
        assert!(!names_changed(
            pattern,
            &changed(&["src/com/x/y/Routes.kt"])
        ));
        assert!(!names_changed(
            pattern,
            &changed(&["src/com/x/Routes.java"])
        ));
        assert!(!names_changed(pattern, &changed(&["src/com/xy/Routes.kt"])));
        assert!(names_changed("*.kt", &changed(&["Routes.kt"])));
        assert!(!names_changed("*.kt", &changed(&["src/Routes.kt"])));
        assert!(names_changed("src/A.kt", &changed(&["src/A.kt"])));
        assert!(!names_changed("src/A.kt", &changed(&["src/B.kt"])));
        // Issue #114: `**/*.ext` names the files of every directory.
        assert!(names_changed("**/*.vcl", &changed(&["main.vcl"])));
        assert!(names_changed("**/*.vcl", &changed(&["etc/sub/a.vcl"])));
        assert!(!names_changed("**/*.vcl", &changed(&["etc/a.vtc"])));
    }

    /// The Rust files re-parsed by a run after `edit` changes the tree of a
    /// crate `old` (`app/Cargo.toml`, `app/src/lib.rs`, `app/src/inner/x.rs`)
    /// and a file of no crate (`scripts/tool.rs`), each tracked with the
    /// crate it was qualified against.
    fn rust_files_reparsed_after(edit: impl FnOnce(&Path)) -> Vec<String> {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let write = |file: &str, content: &str| {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
        };
        write(
            "app/Cargo.toml",
            "[package]\nname = \"old\"\nversion = \"0.1.0\"\n",
        );
        let sources = ["app/src/lib.rs", "app/src/inner/x.rs", "scripts/tool.rs"];
        for file in sources {
            write(file, "pub fn f() {}\n");
        }
        let mut state = IndexState::default();
        for file in sources.iter().chain(&["app/Cargo.toml"]) {
            let hash = IndexState::compute_file_hash(&root.join(file)).unwrap();
            state.file_hashes.insert(file.to_string(), hash);
        }
        let crate_of = |entry: &str| -> BTreeSet<String> {
            [format!("{RUST_CRATE_DEPENDENCY}{entry}")]
                .into_iter()
                .collect()
        };
        state.file_dependencies = [
            ("app/src/lib.rs".to_string(), crate_of("app/Cargo.toml=old")),
            (
                "app/src/inner/x.rs".to_string(),
                crate_of("app/Cargo.toml=old"),
            ),
            ("scripts/tool.rs".to_string(), crate_of("")),
        ]
        .into_iter()
        .collect();

        edit(root);
        let current: Vec<PathBuf> = crate::pipeline::input::list_repo_relative(root, false)
            .into_iter()
            .map(|file| root.join(file))
            .collect();
        let (_, modified, _, _) = state.classify_files(&current, root).unwrap();
        let mut reparsed: Vec<String> = modified
            .iter()
            .map(|path| to_repo_relative(path, root))
            .filter(|file| file.ends_with(".rs"))
            .collect();
        reparsed.sort();
        reparsed
    }

    /// Issue #147: a rename of the crate re-parses its files, a version
    /// bump does not; a manifest added nearer to a file than its crate's,
    /// or above a file of no crate, re-parses the files it takes over.
    #[test]
    fn test_classify_files_reparses_rust_files_whose_crate_changed() {
        let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.2.0\"\n");
        let app_crate = ["app/src/inner/x.rs", "app/src/lib.rs"];
        assert_eq!(
            rust_files_reparsed_after(|root| {
                fs::write(root.join("app/Cargo.toml"), manifest("new")).unwrap();
            }),
            app_crate
        );
        assert!(
            rust_files_reparsed_after(|root| {
                fs::write(root.join("app/Cargo.toml"), manifest("old")).unwrap();
            })
            .is_empty()
        );
        // Deleted: its files belong to no crate.
        assert_eq!(
            rust_files_reparsed_after(|root| {
                fs::remove_file(root.join("app/Cargo.toml")).unwrap();
            }),
            app_crate
        );
        // A crate nested in app/src/inner, and one above scripts/.
        assert_eq!(
            rust_files_reparsed_after(|root| {
                fs::write(root.join("app/src/inner/Cargo.toml"), manifest("inner")).unwrap();
                fs::write(root.join("scripts/Cargo.toml"), manifest("tools")).unwrap();
            }),
            ["app/src/inner/x.rs", "scripts/tool.rs"]
        );
        // A workspace manifest above the crate takes none of its files.
        assert!(
            rust_files_reparsed_after(|root| {
                fs::write(
                    root.join("Cargo.toml"),
                    "[workspace]\nmembers = [\"app\"]\n",
                )
                .unwrap();
            })
            .is_empty()
        );
    }

    /// Issue #159: a manifest whose path holds a `=` is still the one the
    /// entry names, deleted or renamed.
    #[test]
    fn test_crate_dependency_changed_with_equals_sign_in_manifest_path() {
        let entry = "crates/a=b/Cargo.toml=qa_eq";
        let file = "crates/a=b/src/lib.rs";
        let changes = |name: Option<&str>| {
            HashMap::from([("crates/a=b/Cargo.toml".to_string(), name.map(String::from))])
        };
        assert!(crate_dependency_changed(file, entry, &changes(None)));
        assert!(crate_dependency_changed(
            file,
            entry,
            &changes(Some("qa_other"))
        ));
        assert!(!crate_dependency_changed(
            file,
            entry,
            &changes(Some("qa_eq"))
        ));
    }

    /// Issue #81: an unchanged controller whose lookup listed a package
    /// directory is re-parsed when a `.kt` file is added to it.
    #[test]
    fn test_classify_files_reparses_dependents_of_listed_directories() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let package = repo_root.join("src/com/x");
        fs::create_dir_all(package.join("sub")).unwrap();
        let write = |name: &str| {
            let path = package.join(name);
            fs::write(&path, name).unwrap();
            path
        };
        let controller = write("Controller.kt");
        let other = write("Other.kt");
        let mut state = IndexState::default();
        for file in [&controller, &other] {
            state.file_hashes.insert(
                to_repo_relative(file, repo_root),
                IndexState::compute_file_hash(file).unwrap(),
            );
        }
        state.file_dependencies = [(
            "src/com/x/Controller.kt".to_string(),
            ["src/com/x/*.kt".to_string()].into_iter().collect(),
        )]
        .into_iter()
        .collect();

        let in_subdirectory = write("sub/Nested.kt");
        let current = [controller.clone(), other.clone(), in_subdirectory.clone()];
        let (unchanged, modified, added, _) = state.classify_files(&current, repo_root).unwrap();
        assert_eq!(unchanged, vec![controller.clone(), other.clone()]);
        assert!(modified.is_empty());
        assert_eq!(added, vec![in_subdirectory.clone()]);

        let routes = write("Routes.kt");
        let current = [controller.clone(), other.clone(), in_subdirectory, routes];
        let (unchanged, modified, _, _) = state.classify_files(&current, repo_root).unwrap();
        assert_eq!(unchanged, vec![other]);
        assert_eq!(modified, vec![controller]);
    }

    /// Issue #105: an unchanged controller whose lookup found a type nowhere,
    /// or only in another directory, is re-parsed when a Java or Kotlin file
    /// declaring it in that package is added or edited, whatever its
    /// directory. One whose dependency names the package only, as version
    /// 1.39.3 wrote it, is when any file of the package is.
    #[test]
    fn test_classify_files_reparses_dependents_of_packages() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        fs::create_dir_all(repo_root.join("src/api")).unwrap();
        let write = |name: &str, content: &str| {
            let path = repo_root.join(name);
            fs::write(&path, content).unwrap();
            path
        };
        let named = write("src/api/Named.kt", "package com.x\n");
        let whole = write("src/api/Whole.kt", "package com.x\n");
        let mut state = IndexState::default();
        for (file, dependency) in [(&named, "com.x#Paths"), (&whole, "com.x")] {
            let key = to_repo_relative(file, repo_root);
            let hash = IndexState::compute_file_hash(file).unwrap();
            state.file_hashes.insert(key.clone(), hash);
            let dependency = format!("{PACKAGE_DEPENDENCY}{dependency}");
            state
                .file_dependencies
                .insert(key, [dependency].into_iter().collect());
        }
        let mut current = vec![named.clone(), whole.clone()];
        let mut classify = |added: PathBuf| {
            current.push(added);
            let (unchanged, modified, added, _) =
                state.classify_files(&current, repo_root).unwrap();
            assert_eq!(added.len(), current.len() - 2);
            (unchanged, modified)
        };

        let elsewhere = write("src/Other.kt", "// header\npackage com.y\nobject Paths\n");
        let both = (vec![named.clone(), whole.clone()], vec![]);
        assert_eq!(classify(elsewhere), both);
        let unrelated = write("src/notes.md", "package com.x\nobject Paths\n");
        assert_eq!(classify(unrelated), both);
        let user = write(
            "src/User.java",
            "package com.x;\nclass User extends Paths {}\n",
        );
        assert_eq!(classify(user), (vec![named.clone()], vec![whole.clone()]));
        let paths = write(
            "src/R.kt",
            "@file:JvmName(\"R\")\npackage com.x\nobject Paths\n",
        );
        assert_eq!(classify(paths), (vec![], vec![named, whole]));
    }

    /// Issue #82: a file the parser could not read is remembered while it
    /// exists. It is then classified as unchanged until it can be read,
    /// added once it can, and deleted once it is gone.
    #[test]
    fn test_unreadable_files_stay_unchanged_until_readable() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        // Reading a directory fails on every platform, even as root.
        let unreadable = repo_root.join("b.py");
        fs::create_dir(&unreadable).unwrap();
        let readable = repo_root.join("a.py");
        fs::write(&readable, "def alpha():\n    pass\n").unwrap();
        let vanished = repo_root.join("gone.py");
        let read_hashes: ReadHashes = [(
            readable.clone(),
            IndexState::compute_file_hash(&readable).unwrap(),
        )]
        .into_iter()
        .collect();

        let mut state = IndexState::default();
        state.update_files(
            &[readable.clone(), unreadable.clone(), vanished],
            &read_hashes,
            &FileDependencies::new(),
            repo_root,
        );
        assert_eq!(
            state.unreadable_files,
            ["b.py".to_string()].into_iter().collect()
        );
        assert!(!state.file_hashes.contains_key("b.py"));

        let current = [readable.clone(), unreadable.clone()];
        let (unchanged, modified, added, deleted) =
            state.classify_files(&current, repo_root).unwrap();
        assert_eq!(unchanged, vec![readable.clone(), unreadable.clone()]);
        assert!(modified.is_empty() && added.is_empty() && deleted.is_empty());

        // Persisted, and absent from the file when empty.
        let repo_path = repo_root.to_str().unwrap();
        state.save(repo_path).unwrap();
        let state = IndexState::load(repo_path).unwrap();
        assert_eq!(
            state.unreadable_files,
            ["b.py".to_string()].into_iter().collect()
        );

        fs::remove_dir(&unreadable).unwrap();
        fs::write(&unreadable, "def beta():\n    pass\n").unwrap();
        let (_, _, added, _) = state.classify_files(&current, repo_root).unwrap();
        assert_eq!(added, vec![unreadable.clone()]);

        fs::remove_file(&unreadable).unwrap();
        let (_, _, _, deleted) = state.classify_files(&[readable], repo_root).unwrap();
        assert_eq!(deleted, vec!["b.py".to_string()]);
        let mut state = state;
        state.remove_files(&deleted);
        assert!(state.unreadable_files.is_empty());
        state.save(repo_path).unwrap();
        let raw = fs::read_to_string(repo_root.join(".knot/index_state.json")).unwrap();
        assert!(!raw.contains("unreadable_files"), "{raw}");
    }

    /// Issue #74: a parsed file's dependencies replace its old ones, and a
    /// file removed from the state loses them.
    #[test]
    fn test_update_files_replaces_file_dependencies() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let controller = repo_root.join("Controller.kt");
        let plain = repo_root.join("Plain.kt");
        let mut state = IndexState::default();
        let deps =
            |files: &[&str]| -> BTreeSet<String> { files.iter().map(|f| f.to_string()).collect() };
        state.file_dependencies = [
            ("Controller.kt".to_string(), deps(&["Old.kt"])),
            ("Plain.kt".to_string(), deps(&["Old.kt"])),
            ("Gone.kt".to_string(), deps(&["Old.kt"])),
        ]
        .into_iter()
        .collect();
        let read_hashes: ReadHashes = [
            (controller.clone(), "h1".to_string()),
            (plain.clone(), "h2".to_string()),
        ]
        .into_iter()
        .collect();
        let reported: FileDependencies = [("Controller.kt".to_string(), deps(&["Routes.kt"]))]
            .into_iter()
            .collect();

        state.update_files(&[controller, plain], &read_hashes, &reported, repo_root);
        state.remove_files(&["Gone.kt".to_string()]);

        assert_eq!(state.file_dependencies, reported);

        // Persisted, and absent from the file when empty.
        let repo_path = repo_root.to_str().unwrap();
        state.save(repo_path).unwrap();
        assert_eq!(
            IndexState::load(repo_path).unwrap().file_dependencies,
            reported
        );
        state.file_dependencies.clear();
        state.save(repo_path).unwrap();
        let raw = fs::read_to_string(repo_root.join(".knot/index_state.json")).unwrap();
        assert!(!raw.contains("file_dependencies"), "{raw}");
    }

    #[test]
    fn test_update_and_remove_files() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let file1 = repo_root.join("file1.ts");
        let file2 = repo_root.join("file2.java");
        fs::write(&file1, "content1").unwrap();
        fs::write(&file2, "content2").unwrap();

        let mut state = IndexState::default();
        let read_hashes: ReadHashes = [&file1, &file2]
            .into_iter()
            .map(|f| (f.clone(), IndexState::compute_file_hash(f).unwrap()))
            .collect();

        // Update files — keys are relative paths.
        state.update_files(
            &[file1.clone(), file2.clone()],
            &read_hashes,
            &FileDependencies::new(),
            repo_root,
        );
        assert_eq!(state.file_hashes.len(), 2);

        let key1 = to_repo_relative(&file1, repo_root);
        let key2 = to_repo_relative(&file2, repo_root);
        assert!(state.file_hashes.contains_key(&key1));
        assert!(state.file_hashes.contains_key(&key2));

        // Remove a file by relative key.
        state.remove_files(std::slice::from_ref(&key1));
        assert_eq!(state.file_hashes.len(), 1);
        assert!(!state.file_hashes.contains_key(&key1));
        assert!(state.file_hashes.contains_key(&key2));
    }

    /// Issue #66: the state records what the parser read. A file edited or
    /// deleted after it was read is not read again, and one the parser could
    /// not read is forgotten.
    #[test]
    fn test_update_files_records_read_hashes_without_reading_again() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let edited = repo_root.join("edited.py");
        let deleted = repo_root.join("deleted.py");
        let unread = repo_root.join("unread.py");
        fs::write(&edited, "def late():\n    pass\n").unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("unread.py".to_string(), "stale".to_string());
        let read_hashes: ReadHashes = [
            (
                edited.clone(),
                IndexState::hash_bytes(b"def early():\n    pass\n"),
            ),
            (
                deleted.clone(),
                IndexState::hash_bytes(b"def gone():\n    pass\n"),
            ),
        ]
        .into_iter()
        .collect();

        state.update_files(
            &[edited.clone(), deleted, unread],
            &read_hashes,
            &FileDependencies::new(),
            repo_root,
        );

        assert_eq!(state.file_hashes["edited.py"], read_hashes[&edited]);
        assert_ne!(
            state.file_hashes["edited.py"],
            IndexState::compute_file_hash(&edited).unwrap(),
            "the edit made after the read must be seen as a change by the next run"
        );
        assert!(state.file_hashes.contains_key("deleted.py"));
        assert!(!state.file_hashes.contains_key("unread.py"));
    }

    #[test]
    fn test_hash_bytes_matches_compute_file_hash() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("f.rs");
        fs::write(&file, b"fn caf\xe9() {}").unwrap();
        assert_eq!(
            IndexState::hash_bytes(b"fn caf\xe9() {}"),
            IndexState::compute_file_hash(&file).unwrap()
        );
    }

    /// Issue #70: a truncated or corrupt state file is ignored, like a
    /// missing one, instead of failing every run.
    #[test]
    fn test_load_unreadable_state_returns_empty_state() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        for raw in [
            &b"{\n  \"version\": 7,\n  \"fi"[..],
            b"",
            b"\xff\xfe not json",
        ] {
            fs::write(&state_file, raw).unwrap();
            let loaded = IndexState::load_for_indexer(repo_path, "AllMiniLML6V2", false).unwrap();
            assert!(loaded.file_hashes.is_empty());
            assert_eq!(loaded.version, CURRENT_STATE_VERSION);
        }
    }

    /// Issue #70: the state is written to a temporary file renamed over the
    /// previous one, and no temporary file is left behind.
    #[test]
    fn test_save_replaces_the_state_file_and_leaves_no_temporary_file() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("a.rs".to_string(), "h1".to_string());
        state.save(repo_path).unwrap();
        state
            .file_hashes
            .insert("b.rs".to_string(), "h2".to_string());
        state.save(repo_path).unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(loaded.file_hashes.len(), 2);
        let entries: Vec<String> = fs::read_dir(dir.path().join(".knot"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["index_state.json".to_string()]);
    }

    #[test]
    fn test_default_state_uses_current_version() {
        let state = IndexState::default();
        assert_eq!(state.version, CURRENT_STATE_VERSION);
        assert!(state.file_hashes.is_empty());
    }

    #[test]
    fn test_save_writes_current_version() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let mut state = IndexState {
            version: 0,
            ..Default::default()
        };
        state
            .file_hashes
            .insert("file1.rs".to_string(), "hash1".to_string());

        state.save(repo_path).unwrap();

        let state_file = dir.path().join(".knot").join("index_state.json");
        let raw = fs::read_to_string(&state_file).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed.get("version").and_then(|v| v.as_u64()),
            Some(CURRENT_STATE_VERSION as u64)
        );
    }

    // ---- §F5 compatibility window tests ----

    #[test]
    fn test_load_v6_state_is_accepted_without_reindex() {
        // The v1.10.0 published format: vectors from a MiniLM index remain
        // valid, so v6 must load cleanly.
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        let raw = r#"{
            "version": 6,
            "file_hashes": {
                "src/lib.rs": "abc123"
            }
        }"#;
        fs::write(&state_file, raw).unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(loaded.version, 6);
        assert_eq!(loaded.file_hashes.get("src/lib.rs").unwrap(), "abc123");
        // Absent embed_model deserializes to None (absent-tolerant).
        assert_eq!(loaded.embed_model, None);
    }

    #[test]
    fn test_load_newer_version_rejected_as_downgrade() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        let raw = r#"{
            "version": 99,
            "file_hashes": {}
        }"#;
        fs::write(&state_file, raw).unwrap();

        let err = IndexState::load(repo_path).unwrap_err();
        let msg = format!("{}", err);
        assert!(
            msg.contains("newer than this knot understands"),
            "downgrade must be rejected with an Upgrade hint: {msg}"
        );
        assert!(msg.contains("--clean"), "must suggest --clean: {msg}");
    }

    #[test]
    fn test_save_round_trips_embed_model() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let mut state = IndexState {
            embed_model: Some("BGEBaseENV15".to_string()),
            ..Default::default()
        };
        state
            .file_hashes
            .insert("file1.rs".to_string(), "h".to_string());
        state.save(repo_path).unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(
            loaded.embed_model.as_deref(),
            Some("BGEBaseENV15"),
            "save() must round-trip the active model"
        );
    }

    #[test]
    fn test_save_round_trips_repo_name() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state = IndexState {
            repo_name: Some("repo-a".to_string()),
            ..Default::default()
        };
        state.save(repo_path).unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(loaded.repo_name.as_deref(), Some("repo-a"));
    }

    /// Issue #210: what a run cut short deleted or wrote is indexed again by
    /// the next one, whatever became of the files: reverted, restored, or
    /// added and deleted since.
    #[test]
    fn the_files_of_an_unfinished_run_are_never_unchanged() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let repo_path = root.to_str().unwrap();
        let files = ["kept.py", "reverted.py", "restored.py"].map(|name| root.join(name));
        let mut state = IndexState::default();
        for file in &files {
            fs::write(file, "x = 1").unwrap();
            state.file_hashes.insert(
                to_repo_relative(file, root),
                IndexState::hash_bytes(b"x = 1"),
            );
        }
        let pending = ["reverted.py", "restored.py", "added.py"].map(str::to_string);
        state.begin_run(repo_path, &pending).unwrap();

        let next = IndexState::load(repo_path).unwrap();
        let (unchanged, modified, added, deleted) = next.classify_files(&files, root).unwrap();
        assert_eq!(unchanged, files[..1]);
        assert_eq!(modified, files[1..]);
        assert!(added.is_empty());
        assert_eq!(deleted, ["added.py"]);
    }

    /// A run that starts and never saves its outcome is known to the next
    /// one, however many are cut short.
    #[test]
    fn begin_run_tells_whether_the_previous_run_ended() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let mut state = IndexState::default();
        state.file_hashes.insert("a.rs".into(), "h".into());

        assert!(!state.begin_run(repo_path, &[]).unwrap());
        for _ in 0..2 {
            let mut next = IndexState::load(repo_path).unwrap();
            assert_eq!(next.file_hashes, state.file_hashes);
            assert!(next.begin_run(repo_path, &[]).unwrap());
        }

        state.unfinished_run = false;
        state.save(repo_path).unwrap();
        let mut next = IndexState::load(repo_path).unwrap();
        assert!(!next.begin_run(repo_path, &[]).unwrap());
    }

    #[test]
    fn test_load_state_without_repo_name_is_accepted() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        fs::create_dir_all(dir.path().join(STATE_DIR)).unwrap();
        fs::write(
            dir.path().join(STATE_DIR).join(STATE_FILE),
            r#"{"version":7,"file_hashes":{"a.rs":"h"},"embed_model":"AllMiniLML6V2"}"#,
        )
        .unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(loaded.repo_name, None);
        assert_eq!(loaded.file_hashes.len(), 1);
    }

    #[test]
    fn test_discard_deletes_the_state_file() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("a.rs".to_string(), "h".to_string());
        state.save(repo_path).unwrap();

        IndexState::discard(repo_path).unwrap();

        assert!(!IndexState::state_file_path(repo_path).exists());
        assert!(IndexState::load(repo_path).unwrap().file_hashes.is_empty());
        // Nothing left to delete is not an error.
        IndexState::discard(repo_path).unwrap();
    }

    /// Issue #290: a run that waited for another one, or a watcher idle while
    /// one went on, goes by the state that one saved, or by none when it was
    /// stopped after the wipe it deletes the file for.
    #[test]
    fn test_read_again_takes_what_another_run_left() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let state_of = |file: &str| {
            let mut state = IndexState::default();
            state.file_hashes.insert(file.into(), "h".into());
            state.embed_model = Some("AllMiniLML6V2".into());
            state
        };
        let mut read_before = state_of("a.py");
        state_of("b.py").save(repo_path).unwrap();
        read_before.read_again(repo_path, "AllMiniLML6V2").unwrap();
        assert!(read_before.file_hashes.keys().eq(["b.py"]));

        let other_model = read_before.read_again(repo_path, "BGEBaseENV15");
        assert!(other_model.unwrap_err().to_string().contains("--clean"));

        IndexState::discard(repo_path).unwrap();
        read_before.read_again(repo_path, "AllMiniLML6V2").unwrap();
        assert!(read_before.file_hashes.is_empty());
    }

    #[test]
    fn test_load_for_indexer_rejects_model_mismatch_on_incremental_run() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state = IndexState {
            embed_model: Some("BGEBaseENV15".to_string()),
            ..Default::default()
        };
        state.save(repo_path).unwrap();

        let err = IndexState::load_for_indexer(repo_path, "AllMiniLML6V2", false).unwrap_err();
        let msg = format!("{}", err);
        assert!(msg.contains("BGEBaseENV15"), "{msg}");
        assert!(msg.contains("AllMiniLML6V2"), "{msg}");
        assert!(msg.contains("--clean"), "{msg}");

        // --clean overrides the defense (belt-and-braces only).
        let loaded = IndexState::load_for_indexer(repo_path, "AllMiniLML6V2", true).unwrap();
        assert_eq!(loaded.embed_model.as_deref(), Some("BGEBaseENV15"));

        // Same model on an incremental run is accepted.
        IndexState::load_for_indexer(repo_path, "BGEBaseENV15", false).unwrap();
    }

    #[test]
    fn test_load_older_version_returns_error_with_instructions() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        let raw = r#"{
            "version": 1,
            "file_hashes": {
                "/tmp/stale.rs": "abc123"
            }
        }"#;
        fs::write(&state_file, raw).unwrap();

        let err = IndexState::load(repo_path).unwrap_err();
        let msg = format!("{}", err);
        assert!(
            msg.contains("incompatible"),
            "error should mention incompatibility: {msg}"
        );
        assert!(
            msg.contains("--clean"),
            "error should suggest --clean flag: {msg}"
        );
    }
    #[test]
    fn test_load_missing_version_treated_as_incompatible() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        let raw = r#"{
            "file_hashes": {
                "/tmp/legacy.rs": "deadbeef"
            }
        }"#;
        fs::write(&state_file, raw).unwrap();

        let err = IndexState::load(repo_path).unwrap_err();
        let msg = format!("{}", err);
        assert!(
            msg.contains("incompatible"),
            "missing version should be treated as incompatible: {msg}"
        );
    }

    #[test]
    fn test_load_current_version_preserves_state() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("file1.rs".to_string(), "hash1".to_string());
        state.save(repo_path).unwrap();

        let loaded = IndexState::load(repo_path).unwrap();
        assert_eq!(loaded.version, CURRENT_STATE_VERSION);
        assert_eq!(loaded.file_hashes.len(), 1);
        assert_eq!(loaded.file_hashes.get("file1.rs").unwrap(), "hash1");
    }

    // ---- §10.1 unit tests for relative file path keys ----

    #[test]
    fn test_classify_files_uses_relative_keys() {
        // State populated with RELATIVE keys must classify a re-discovered
        // absolute path as `unchanged`.
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let file = repo_root.join("src/lib.rs");
        fs::create_dir_all(repo_root.join("src")).unwrap();
        fs::write(&file, "fn foo() {}").unwrap();

        let mut state = IndexState::default();
        let key = to_repo_relative(&file, repo_root);
        state
            .file_hashes
            .insert(key.clone(), IndexState::compute_file_hash(&file).unwrap());

        let current = vec![file.clone()];
        let (unchanged, modified, added, deleted) =
            state.classify_files(&current, repo_root).unwrap();

        assert_eq!(unchanged, vec![file]);
        assert!(modified.is_empty());
        assert!(added.is_empty());
        assert!(deleted.is_empty());
    }

    #[test]
    fn test_update_files_stores_relative_keys() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let f = repo_root.join("a/b.rs");
        fs::create_dir_all(repo_root.join("a")).unwrap();
        fs::write(&f, "fn x() {}").unwrap();

        let mut state = IndexState::default();
        let read_hashes: ReadHashes = [(f.clone(), IndexState::hash_bytes(b"fn x() {}"))]
            .into_iter()
            .collect();
        state.update_files(
            std::slice::from_ref(&f),
            &read_hashes,
            &FileDependencies::new(),
            repo_root,
        );

        let key = to_repo_relative(&f, repo_root);
        assert_eq!(key, "a/b.rs");
        assert!(state.file_hashes.contains_key(&key));
        assert!(
            !state.file_hashes.contains_key(f.to_str().unwrap()),
            "absolute path must NOT be used as a key"
        );
    }

    #[test]
    fn test_deleted_files_reported_relative() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        fs::create_dir_all(repo_root.join("src")).unwrap();
        let present = repo_root.join("src/present.rs");
        fs::write(&present, "x").unwrap();

        let mut state = IndexState::default();
        state
            .file_hashes
            .insert("src/present.rs".to_string(), "h".to_string());
        state
            .file_hashes
            .insert("src/gone.rs".to_string(), "h2".to_string());

        let current = vec![present.clone()];
        let (_, _, _, deleted) = state.classify_files(&current, repo_root).unwrap();

        assert_eq!(deleted, vec!["src/gone.rs".to_string()]);
    }

    #[test]
    fn test_load_rejects_v3_state() {
        // Mirror of the existing v1/v2 rejection tests: a state file
        // claiming version 3 (one below CURRENT_STATE_VERSION) must be
        // rejected so the caller rebuilds from scratch.
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let state_dir = dir.path().join(".knot");
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join("index_state.json");

        let raw = r#"{
            "version": 3,
            "file_hashes": {
                "/tmp/stale.rs": "abc123"
            }
        }"#;
        fs::write(&state_file, raw).unwrap();

        let err = IndexState::load(repo_path).unwrap_err();
        let msg = format!("{}", err);
        assert!(
            msg.contains("incompatible"),
            "error should mention incompatibility: {msg}"
        );
        assert!(
            msg.contains("--clean"),
            "error should suggest --clean flag: {msg}"
        );
    }
}
