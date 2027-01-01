//! What a parse run reads besides the files it parses, shared by its threads
//! and computed once, on first use:
//!
//! - the files discovery lists in the repository: a file read besides
//!   those parsed must be one of them, so nothing from a gitignored file or
//!   through a symlink reaches the index (`Directory.Packages.props`,
//!   issue #94; the `Chart.yaml` naming a Helm chart, issue #108);
//! - the crates of the repository, which anchor Rust FQNs, discovered once
//!   per run rather than once per Rust file (issue #95);
//! - the `Directory.Packages.props` files read, each parsed once per run
//!   and never reused by a later run of the same process (issue #99);
//! - for each parsed file, the files besides its own its entities were
//!   built from, so that it follows their edits (issue #98).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use super::ParseConfig;
use super::languages::msbuild::CpmCache;
use super::languages::rust::RustRepo;
use crate::pipeline::input::list_repo_relative;
use crate::pipeline::rust_crate_discovery::CrateDiscovery;
use crate::pipeline::state::{FileDependencies, RUST_CRATE_DEPENDENCY};

pub(crate) struct RunFiles {
    /// [`ParseConfig::repo_root`].
    repo_root: PathBuf,
    /// [`ParseConfig::repo_path`]: the root Rust files are qualified
    /// against, `None` when they are not.
    repo_path: Option<PathBuf>,
    /// [`ParseConfig::include_config_files`]: whether the run indexes
    /// configuration files, which discovery then lists too.
    include_config_files: bool,
    /// The files discovery lists under `repo_root`, repo-relative.
    listed: OnceLock<BTreeSet<String>>,
    crates: OnceLock<CrateDiscovery>,
    cpm_cache: CpmCache,
    dependencies: Mutex<FileDependencies>,
}

impl RunFiles {
    pub(crate) fn new(cfg: &ParseConfig) -> Self {
        Self {
            repo_root: cfg.repo_root.clone(),
            repo_path: cfg.repo_path.as_ref().map(PathBuf::from),
            include_config_files: cfg.include_config_files,
            listed: OnceLock::new(),
            crates: OnceLock::new(),
            cpm_cache: CpmCache::default(),
            dependencies: Mutex::default(),
        }
    }

    fn listed(&self) -> &BTreeSet<String> {
        self.listed.get_or_init(|| {
            list_repo_relative(&self.repo_root, self.include_config_files)
                .into_iter()
                .collect()
        })
    }

    /// The repo-relative form of `path`, an absolute path under
    /// [`ParseConfig::repo_root`]; `None` outside it.
    fn relative(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.repo_root).ok()?.to_str()?;
        Some(relative.replace('\\', "/"))
    }

    /// Whether discovery lists `path`, an absolute path under
    /// [`ParseConfig::repo_root`]: a regular file, not ignored.
    pub(crate) fn is_listed(&self, path: &Path) -> bool {
        self.relative(path)
            .is_some_and(|file| self.listed().contains(&file))
    }

    /// The `Directory.Packages.props` files the run read.
    pub(crate) fn cpm_cache(&self) -> &CpmCache {
        &self.cpm_cache
    }

    /// Record that the entities of `file` (repo-relative) were built from
    /// `paths` too (absolute; those outside the repository are dropped).
    pub(crate) fn record_dependencies(&self, file: &str, paths: &[PathBuf]) {
        let paths: BTreeSet<String> = paths.iter().filter_map(|p| self.relative(p)).collect();
        if paths.is_empty() {
            return;
        }
        self.dependencies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(file.to_string())
            .or_default()
            .extend(paths);
    }

    /// Record the crate the Rust `file` (repo-relative) is qualified
    /// against, as a [`RUST_CRATE_DEPENDENCY`] entry: a rename of the crate,
    /// another root file, or a manifest taking the file over, re-parses it
    /// (issue #147).
    pub(crate) fn record_rust_crate(&self, file: &str) {
        let Some(repo) = self.rust_repo() else {
            return;
        };
        let entry = match repo.crates.crate_for_file(&repo.root.join(file)) {
            Some(root) => match self.relative(&root.root_dir.join("Cargo.toml")) {
                Some(manifest) => format!("{RUST_CRATE_DEPENDENCY}{manifest}={}", root.layout()),
                None => return,
            },
            None => RUST_CRATE_DEPENDENCY.to_string(),
        };
        self.dependencies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(file.to_string())
            .or_default()
            .insert(entry);
    }

    /// The dependencies the run's files recorded.
    pub(crate) fn into_dependencies(self) -> FileDependencies {
        self.dependencies
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The repository Rust files are qualified against, `None` without a
    /// [`ParseConfig::repo_path`].
    pub(crate) fn rust_repo(&self) -> Option<RustRepo<'_>> {
        let root = self.repo_path.as_deref()?;
        let crates = self.crates.get_or_init(|| {
            if root == self.repo_root {
                CrateDiscovery::from_listed(root, self.listed().iter().map(String::as_str))
            } else {
                CrateDiscovery::discover(root)
            }
        });
        Some(RustRepo { root, crates })
    }
}

/// The directory `dir` and those above it up to `root`, the nearest first. Both
/// paths are absolute.
pub(crate) fn directories<'p>(dir: &'p Path, root: &'p Path) -> impl Iterator<Item = &'p Path> {
    dir.ancestors().take_while(move |dir| dir.starts_with(root))
}

/// The nearest file called `name` that `is_it` accepts, from the directory `dir`
/// up to `root`, never above it, with every candidate looked at: the nearest
/// first, the one found last. What the file being parsed says depends on all of
/// them. Both paths are absolute.
pub(crate) fn nearest_file(
    dir: &Path,
    root: &Path,
    name: &str,
    mut is_it: impl FnMut(&Path) -> bool,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut looked_at = Vec::new();
    for dir in directories(dir, root) {
        let candidate = dir.join(name);
        let found = is_it(&candidate);
        looked_at.push(candidate);
        if found {
            return (looked_at.last().cloned(), looked_at);
        }
    }
    (None, looked_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ParsedEntity;

    fn write_crate(dir: &std::path::Path, name: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
        )
        .expect("write");
    }

    /// Issue #95: the crates are discovered on the first lookup of the run
    /// only, so a crate added afterwards is not seen by it.
    #[test]
    fn crates_are_discovered_once_per_run() {
        let root = tempfile::tempdir().expect("tempdir");
        write_crate(root.path(), "once");
        let cfg = ParseConfig {
            repo_root: root.path().to_path_buf(),
            repo_path: root.path().to_str().map(str::to_string),
            ..ParseConfig::default()
        };
        let files = RunFiles::new(&cfg);

        let first = files.rust_repo().expect("a repository").crates;
        write_crate(&root.path().join("nested"), "later");
        let second = files.rust_repo().expect("a repository").crates;

        assert!(std::ptr::eq(first, second));
        let owner = second
            .crate_for_file(&root.path().join("nested/src/lib.rs"))
            .expect("the root crate");
        assert_eq!(owner.crate_name, "once");
    }

    /// Issue #147: a Rust file records its crate's manifest and name, the
    /// innermost crate taking it; a file of no crate records none.
    #[test]
    fn rust_files_record_their_crate() {
        let root = tempfile::tempdir().expect("tempdir");
        write_crate(root.path(), "outer-crate");
        write_crate(&root.path().join("crates/inner"), "inner");
        let cfg = ParseConfig {
            repo_root: root.path().to_path_buf(),
            repo_path: root.path().to_str().map(str::to_string),
            ..ParseConfig::default()
        };
        let files = RunFiles::new(&cfg);
        for file in ["src/lib.rs", "crates/inner/src/lib.rs"] {
            files.record_rust_crate(file);
        }
        let crate_of = |entry: &str| BTreeSet::from([format!("{RUST_CRATE_DEPENDENCY}{entry}")]);
        assert_eq!(
            files.into_dependencies(),
            FileDependencies::from([
                (
                    "crates/inner/src/lib.rs".to_string(),
                    crate_of("crates/inner/Cargo.toml=inner")
                ),
                ("src/lib.rs".to_string(), crate_of("Cargo.toml=outer_crate")),
            ])
        );

        let loose = tempfile::tempdir().expect("tempdir");
        let cfg = ParseConfig {
            repo_root: loose.path().to_path_buf(),
            repo_path: loose.path().to_str().map(str::to_string),
            ..ParseConfig::default()
        };
        let files = RunFiles::new(&cfg);
        files.record_rust_crate("tool.rs");
        assert_eq!(
            files.into_dependencies(),
            FileDependencies::from([("tool.rs".to_string(), crate_of(""))])
        );
    }

    /// Issue #94: only the files discovery lists may be read: neither a
    /// gitignored file nor a symlink, nor a path outside the repository.
    #[test]
    fn listed_files_are_regular_and_not_ignored() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join(".git")).expect("mkdir");
        std::fs::create_dir_all(root.path().join("src/Ignored")).expect("mkdir");
        std::fs::write(root.path().join(".gitignore"), "src/Ignored/\n").expect("write");
        for file in [
            "Directory.Packages.props",
            "src/Ignored/Directory.Packages.props",
        ] {
            std::fs::write(root.path().join(file), "<Project />").expect("write");
        }
        let cfg = ParseConfig {
            repo_root: root.path().to_path_buf(),
            ..ParseConfig::default()
        };
        let files = RunFiles::new(&cfg);

        assert!(files.is_listed(&root.path().join("Directory.Packages.props")));
        assert!(!files.is_listed(&root.path().join("src/Ignored/Directory.Packages.props")));
        assert!(!files.is_listed(&root.path().join("src/Missing.props")));
        assert!(!files.is_listed(&outside.path().join("Directory.Packages.props")));
        #[cfg(unix)]
        {
            std::fs::write(
                outside.path().join("Directory.Packages.props"),
                "<Project />",
            )
            .expect("write");
            std::fs::create_dir_all(root.path().join("src/Linked")).expect("mkdir");
            std::os::unix::fs::symlink(
                outside.path().join("Directory.Packages.props"),
                root.path().join("src/Linked/Directory.Packages.props"),
            )
            .expect("symlink");
            let files = RunFiles::new(&cfg);
            assert!(!files.is_listed(&root.path().join("src/Linked/Directory.Packages.props")));
        }
    }

    /// Issue #98: the recorded dependencies are repo-relative, merged per
    /// file; a path outside the repository is dropped.
    #[test]
    fn dependencies_are_recorded_per_file() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        let cfg = ParseConfig {
            repo_root: root.path().to_path_buf(),
            ..ParseConfig::default()
        };
        let files = RunFiles::new(&cfg);
        let props = |dir: &Path| dir.join("Directory.Packages.props");

        files.record_dependencies(
            "src/App/App.csproj",
            &[props(&root.path().join("src/App")), props(outside.path())],
        );
        files.record_dependencies("src/App/App.csproj", &[props(root.path())]);
        files.record_dependencies("src/Other/Other.csproj", &[props(outside.path())]);

        let dependencies = files.into_dependencies();
        assert_eq!(
            dependencies,
            FileDependencies::from([(
                "src/App/App.csproj".to_string(),
                BTreeSet::from([
                    "Directory.Packages.props".to_string(),
                    "src/App/Directory.Packages.props".to_string(),
                ]),
            )])
        );
    }

    /// Writes `files`, each a path and its content, in a new directory.
    fn repository(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("tempdir");
        for (path, content) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a directory")).expect("mkdir");
            std::fs::write(path, content).expect("write");
        }
        root
    }

    /// The names of the entities of `file`, parsed alone, and the files the run
    /// reports it was built from.
    fn parse_alone(root: &tempfile::TempDir, file: &str) -> (Vec<String>, Vec<String>) {
        let (entities, built_from) = parse_entities_alone(root, file);
        let names = entities.into_iter().map(|entity| entity.name);
        (names.collect(), built_from)
    }

    /// [`parse_alone`] with the entities themselves.
    fn parse_entities_alone(
        root: &tempfile::TempDir,
        file: &str,
    ) -> (Vec<ParsedEntity>, Vec<String>) {
        use std::sync::Arc;

        let root = root.path().canonicalize().expect("canonical root");
        let files = [root.join(file)];
        let cfg = ParseConfig {
            repo_root: root,
            ..ParseConfig::default()
        };
        let reported: Arc<Mutex<FileDependencies>> = Arc::default();
        let sink = Arc::clone(&reported);
        let callbacks = super::super::ParseCallbacks {
            on_file_dependencies: Some(Arc::new(move |deps| *sink.lock().expect("lock") = deps)),
            ..super::super::ParseCallbacks::default()
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);

        super::super::parse_files_stream(&files, &cfg, tx, 2, Some(callbacks));

        let mut entities = Vec::new();
        while let Ok(entity) = rx.try_recv() {
            entities.push(entity);
        }
        let built_from = reported.lock().expect("lock").remove(file);
        (entities, built_from.into_iter().flatten().collect())
    }

    /// Issue #98: a parse run reports, for a project using Central Package
    /// Management, every props candidate its lookup looked at.
    #[test]
    fn a_parse_run_reports_the_props_files_of_a_project() {
        let root = repository(&[
            (
                "Directory.Packages.props",
                "<Project><ItemGroup><PackageVersion Include=\"Foo\" Version=\"1.0.0\" /></ItemGroup></Project>",
            ),
            (
                "src/App/App.csproj",
                "<Project><ItemGroup><PackageReference Include=\"Foo\" /></ItemGroup></Project>",
            ),
        ]);
        let (names, built_from) = parse_alone(&root, "src/App/App.csproj");
        assert!(names.contains(&"nuget:Foo:1.0.0".to_string()), "{names:?}");
        assert_eq!(
            built_from,
            [
                "Directory.Packages.props",
                "src/App/Directory.Packages.props",
                "src/Directory.Packages.props",
            ]
        );
    }

    /// Issue #264: the manifest of the workspace a package takes dependencies
    /// from is the nearest one above it, or the one it names, if discovery
    /// lists it. The package follows those looked at.
    #[test]
    fn a_crate_follows_the_manifest_of_its_workspace() {
        const MEMBER: &str = "[dependencies]\nnet.workspace = true\n";
        let workspace = |package: &str| {
            format!(
                "[workspace.dependencies]\nnet = {{ package = \"{package}\", version = \"1\" }}\n"
            )
        };
        let outer = workspace("outer-net");
        let inner = workspace("inner-net");
        let named = format!("[package]\nname = \"tool\"\nworkspace = \"../inner\"\n{MEMBER}");
        let root = repository(&[
            (".git/HEAD", ""),
            (".gitignore", "hidden/Cargo.toml\n"),
            ("Cargo.toml", &outer),
            ("crates/app/Cargo.toml", MEMBER),
            ("crates/Cargo.toml", "[package]\nname = \"crates\"\n"),
            ("inner/Cargo.toml", &inner),
            ("inner/app/Cargo.toml", MEMBER),
            ("tool/Cargo.toml", &named),
            ("hidden/Cargo.toml", &inner),
            ("hidden/app/Cargo.toml", MEMBER),
            (
                "alone/Cargo.toml",
                "[dependencies]\nnet = { package = \"own-net\", version = \"1\" }\n",
            ),
        ]);
        for (file, expected, looked_at) in [
            (
                "crates/app/Cargo.toml",
                "outer-net:1",
                &["Cargo.toml", "crates/Cargo.toml"][..],
            ),
            ("inner/app/Cargo.toml", "inner-net:1", &["inner/Cargo.toml"]),
            ("tool/Cargo.toml", "inner-net:1", &["inner/Cargo.toml"]),
            (
                "hidden/app/Cargo.toml",
                "outer-net:1",
                &["Cargo.toml", "hidden/Cargo.toml"],
            ),
            ("alone/Cargo.toml", "own-net:1", &[]),
        ] {
            let (names, built_from) = parse_alone(&root, file);
            assert!(names.contains(&expected.to_string()), "{file}: {names:?}");
            assert_eq!(built_from, looked_at, "{file}");
        }
    }

    /// Issue #296: a Gradle project without a group or a version of its own has
    /// the one that a build file above it gives its subprojects, the nearest
    /// first, and follows those looked at. The group of the root project is its
    /// own alone.
    #[test]
    fn a_gradle_subproject_follows_the_build_files_above_it() {
        let root = repository(&[
            (".git/HEAD", ""),
            (".gitignore", "hidden/build.gradle\n"),
            (
                "build.gradle",
                "group = 'org.root'\nallprojects {\n    group = 'org.qa'\n}\n",
            ),
            ("core/build.gradle", "plugins { id 'java' }\n"),
            ("own/build.gradle", "group = 'org.own'\nversion = '1.0'\n"),
            (
                "plugins/build.gradle",
                "subprojects {\n    group = 'org.qa.plugins'\n}\n",
            ),
            ("plugins/aws/build.gradle", ""),
            ("libs/build.gradle", "group = 'org.libs'\n"),
            ("libs/http/build.gradle", ""),
            (
                "hidden/build.gradle",
                "subprojects { group = 'org.hidden' }\n",
            ),
            ("hidden/app/build.gradle", ""),
        ]);
        for (file, expected, looked_at) in [
            ("core/build.gradle", "org.qa:core", &["build.gradle"][..]),
            ("own/build.gradle", "org.own:own", &[]),
            // The group of its own subprojects is not its own.
            ("plugins/build.gradle", "org.qa:plugins", &["build.gradle"]),
            (
                "plugins/aws/build.gradle",
                "org.qa.plugins:aws",
                // The second one for the version alone.
                &["build.gradle", "plugins/build.gradle"],
            ),
            (
                "libs/http/build.gradle",
                "org.qa:http",
                &["build.gradle", "libs/build.gradle"],
            ),
            (
                "hidden/app/build.gradle",
                "org.qa:app",
                &[
                    "build.gradle",
                    "hidden/build.gradle",
                    "hidden/build.gradle.kts",
                ],
            ),
        ] {
            let (names, mut built_from) = parse_alone(&root, file);
            built_from.retain(|file| file.contains("build.gradle"));
            assert_eq!(names[0], expected, "{file}");
            assert_eq!(built_from, looked_at, "{file}");
        }
        let alone = repository(&[
            ("build.gradle", "group = 'org.root'\n"),
            ("core/build.gradle", ""),
        ]);
        let (names, _) = parse_alone(&alone, "core/build.gradle");
        assert_eq!(names, ["unknown:core"]);
    }

    /// Issue #310: a Gradle project has the group and the version that its
    /// build file or one above sets, else those of the `gradle.properties`
    /// beside it, else those of the one at the root of its build, where the
    /// nearest settings file is. It follows the files that may tell.
    #[test]
    fn a_gradle_project_follows_its_properties() {
        let root = repository(&[
            (".git/HEAD", ""),
            (".gitignore", "hidden/gradle.properties\n"),
            ("settings.gradle", "rootProject.name = 'lib'\n"),
            ("gradle.properties", "group=org.qa\nversion=1.0\n"),
            ("build.gradle", ""),
            ("core/build.gradle", ""),
            ("own/build.gradle", ""),
            ("own/gradle.properties", "group=org.own\n"),
            ("set/build.gradle", "group = 'org.set'\nversion = '3.0'\n"),
            ("set/gradle.properties", "group=org.own\nversion=2.0\n"),
            (
                "plugins/build.gradle",
                "subprojects { group = 'org.sub' }\n",
            ),
            ("plugins/gradle.properties", "group=org.own\nversion=2.0\n"),
            ("plugins/aws/build.gradle", ""),
            ("hidden/build.gradle", ""),
            ("hidden/gradle.properties", "group=org.hidden\n"),
            ("nested/settings.gradle.kts", ""),
            ("nested/gradle.properties", "group=org.nested\n"),
            ("nested/core/build.gradle", ""),
        ]);
        // With the directories whose properties, and whose settings, may tell.
        for (file, name, version, properties, settings) in [
            ("build.gradle", "org.qa:lib", "1.0", &[""][..], &[""][..]),
            (
                "core/build.gradle",
                "org.qa:core",
                "1.0",
                &["core/", ""],
                &["core/", ""],
            ),
            // Its own have no version.
            (
                "own/build.gradle",
                "org.own:own",
                "1.0",
                &["own/", ""],
                &["own/", ""],
            ),
            ("set/build.gradle", "org.set:set", "3.0", &[], &[]),
            // The group of its subprojects comes last.
            (
                "plugins/build.gradle",
                "org.own:plugins",
                "2.0",
                &["plugins/"],
                &[],
            ),
            // Those between the project and the root are not its own.
            (
                "plugins/aws/build.gradle",
                "org.sub:aws",
                "1.0",
                &["plugins/aws/", ""],
                &["plugins/aws/", "plugins/", ""],
            ),
            (
                "hidden/build.gradle",
                "org.qa:hidden",
                "1.0",
                &["hidden/", ""],
                &["hidden/", ""],
            ),
            (
                "nested/core/build.gradle",
                "org.nested:core",
                "unknown",
                &["nested/core/", "nested/"],
                &["nested/core/", "nested/"],
            ),
        ] {
            let (entities, mut built_from) = parse_entities_alone(&root, file);
            assert_eq!(entities[0].name, name, "{file}");
            assert_eq!(
                entities[0].signature,
                Some(format!("version: {version}, build_system: gradle")),
                "{file}"
            );
            let in_each = |directories: &[&str], file: &str| {
                let paths = directories
                    .iter()
                    .map(|directory| format!("{directory}{file}"));
                paths.collect::<Vec<_>>()
            };
            let looked_at = BTreeSet::from_iter(
                [
                    in_each(properties, "gradle.properties"),
                    in_each(settings, "settings.gradle"),
                    in_each(settings, "settings.gradle.kts"),
                ]
                .concat(),
            );
            built_from.retain(|file| !file.contains("build.gradle"));
            assert_eq!(built_from, Vec::from_iter(looked_at), "{file}");
        }
        let (names, _) = parse_alone(&root, "gradle.properties");
        assert!(names.is_empty(), "no configuration file: {names:?}");
    }

    /// Issue #309: what a Gradle build file names of the version catalog is what
    /// the one at the root of its build declares, which it then follows.
    #[test]
    fn a_gradle_project_follows_the_catalog_it_names() {
        const BUILD: &str = "\
plugins {
    alias(libs.plugins.boot)
}
dependencies {
    implementation libs.nacos.client
}
";
        let catalog = |version: &str| {
            format!(
                "[plugins]\nboot = \"qa.boot:1.0\"\n\
                 [libraries]\nnacos-client = \"qa.nacos:client:{version}\"\n"
            )
        };
        let [outer, beside, inner, hidden] = ["1.0", "2.0", "3.0", "4.0"].map(catalog);
        let root = repository(&[
            (".git/HEAD", ""),
            (".gitignore", "hidden/gradle/\n"),
            ("gradle/libs.versions.toml", &outer),
            ("app/build.gradle", BUILD),
            ("app/gradle/libs.versions.toml", &beside),
            ("nested/settings.gradle", ""),
            ("nested/gradle/libs.versions.toml", &inner),
            ("nested/build.gradle", BUILD),
            ("hidden/settings.gradle", ""),
            ("hidden/gradle/libs.versions.toml", &hidden),
            ("hidden/build.gradle", BUILD),
            (
                "plain/build.gradle",
                "dependencies {\n    implementation project(':app')\n}\n",
            ),
        ]);
        let named = |version: &str| {
            vec![
                "qa.boot".into(),
                format!("implementation:qa.nacos:client:{version}"),
            ]
        };
        for (file, expected, looked_at) in [
            (
                "app/build.gradle",
                named("1.0"),
                "gradle/libs.versions.toml",
            ),
            (
                "nested/build.gradle",
                named("3.0"),
                "nested/gradle/libs.versions.toml",
            ),
            (
                "hidden/build.gradle",
                vec![],
                "hidden/gradle/libs.versions.toml",
            ),
            ("plain/build.gradle", vec![], ""),
        ] {
            let (names, mut built_from) = parse_alone(&root, file);
            built_from.retain(|file| file.ends_with(".toml"));
            assert_eq!(names[1..], expected, "{file}");
            assert_eq!(built_from.join(" "), looked_at, "{file}");
        }
        let (names, _) = parse_alone(&root, "gradle/libs.versions.toml");
        assert!(names.is_empty(), "no manifest: {names:?}");
    }

    /// Issue #309: a build may mix the languages of Gradle. In a directory with
    /// both build files, Gradle takes the one in Groovy: the other is a script
    /// as any of Kotlin.
    #[test]
    fn a_gradle_build_may_be_in_both_languages() {
        let root = repository(&[
            (".git/HEAD", ""),
            ("build.gradle.kts", "subprojects { group = \"org.qa\" }\n"),
            ("core/build.gradle", "plugins { id 'java' }\n"),
            ("web/build.gradle.kts", "plugins { java }\n"),
            ("old/build.gradle", "allprojects { group = 'org.old' }\n"),
            ("old/app/build.gradle.kts", ""),
            ("both/build.gradle", "group = 'org.both'\n"),
            (
                "both/build.gradle.kts",
                "plugins { java }\nsubprojects { group = \"org.unread\" }\nfun helper() {}\n",
            ),
            ("both/app/build.gradle", ""),
        ]);
        for (file, expected, looked_at) in [
            (
                "core/build.gradle",
                &["java", "org.qa:core"][..],
                &["build.gradle", "build.gradle.kts"][..],
            ),
            (
                "web/build.gradle.kts",
                &["<module>", "java", "org.qa:web"],
                &["build.gradle", "build.gradle.kts", "web/build.gradle"],
            ),
            (
                "old/app/build.gradle.kts",
                &["org.old:app"],
                // Those of the root for the version alone.
                &[
                    "build.gradle",
                    "build.gradle.kts",
                    "old/app/build.gradle",
                    "old/build.gradle",
                ],
            ),
            (
                "both/build.gradle.kts",
                &["<module>", "helper"],
                &["both/build.gradle"],
            ),
            (
                "both/app/build.gradle",
                &["org.qa:app"],
                &["both/build.gradle", "build.gradle", "build.gradle.kts"],
            ),
        ] {
            let (names, build_files) = parse_script_alone(&root, file);
            assert_eq!(names, expected, "{file}");
            assert_eq!(build_files, looked_at, "{file}");
        }
    }

    /// Issue #309: a build may name the build file of each project after its
    /// directory, as that of JUnit does. One called `build` is read before it.
    #[test]
    fn a_kotlin_build_file_may_have_the_name_of_its_directory() {
        const SCRIPT: &str = "plugins { java }\n";
        let root = repository(&[
            (".git/HEAD", ""),
            ("build.gradle.kts", "subprojects { group = \"org.qa\" }\n"),
            ("core/core.gradle.kts", SCRIPT),
            ("core/docs.gradle.kts", SCRIPT),
            ("web/build.gradle.kts", ""),
            ("web/web.gradle.kts", SCRIPT),
        ]);
        for (file, expected, looked_at) in [
            (
                "core/core.gradle.kts",
                &["<module>", "java", "org.qa:core"][..],
                &[
                    "build.gradle",
                    "build.gradle.kts",
                    "core/build.gradle",
                    "core/build.gradle.kts",
                ][..],
            ),
            ("core/docs.gradle.kts", &["<module>", "java"], &[]),
            (
                "web/web.gradle.kts",
                &["<module>", "java"],
                &["web/build.gradle", "web/build.gradle.kts"],
            ),
        ] {
            let (names, build_files) = parse_script_alone(&root, file);
            assert_eq!(names, expected, "{file}");
            assert_eq!(build_files, looked_at, "{file}");
        }
    }

    /// [`parse_alone`] with the names sorted, and with the build files alone of
    /// those `file` was built from.
    fn parse_script_alone(root: &tempfile::TempDir, file: &str) -> (Vec<String>, Vec<String>) {
        let (mut names, mut built_from) = parse_alone(root, file);
        names.sort();
        built_from.retain(|file| file.contains("build.gradle"));
        (names, built_from)
    }

    /// Issue #309: the other scripts of the Kotlin DSL that configure a project
    /// declare what a build file does, but no project. Those of the settings
    /// and of an init script configure none.
    #[test]
    fn a_script_of_gradle_declares_no_project() {
        const SCRIPT: &str = "plugins { java }\ngroup = \"org.qa\"\n";
        let files = [
            ("conventions.gradle.kts", true),
            (
                "buildSrc/src/main/kotlin/qa.settings-reader.gradle.kts",
                true,
            ),
            ("settings.gradle.kts", false),
            ("init.gradle.kts", false),
            ("buildSrc/src/main/kotlin/qa.settings.gradle.kts", false),
            ("tool.kts", false),
        ];
        let root = repository(&files.map(|(file, _)| (file, SCRIPT)));
        for (file, is_of_project) in files {
            let (names, built_from) = parse_alone(&root, file);
            assert_eq!(names.contains(&"java".to_string()), is_of_project, "{file}");
            assert!(!names.iter().any(|name| name.contains("org.qa")), "{file}");
            assert!(built_from.is_empty(), "{file}: {built_from:?}");
        }
    }

    #[test]
    fn no_rust_repo_without_repo_path() {
        let files = RunFiles::new(&ParseConfig::default());
        assert!(files.rust_repo().is_none());
    }
}
