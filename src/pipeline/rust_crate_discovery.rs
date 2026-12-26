//! Crate discovery for Rust repositories.
//!
//! Finds the `Cargo.toml` files of a repository and records the directory
//! in which each one lives plus the parsed crate name. The result is used by
//! the parser to prefix Rust entity FQNs with their owning crate (e.g.
//! `crate_a::config::Config`) so that the same type defined in two
//! different crates does not collide on the bare name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use toml::de::{DeTable, DeValue};

use crate::pipeline::files::read_source;
use crate::pipeline::input::list_repo_relative;

/// A single Rust crate discovered in the repository.
#[derive(Debug, Clone)]
pub struct CrateRoot {
    /// What paths call it: the name of its library, that of its package but
    /// for a `[lib] name` (dashes → underscores).
    pub crate_name: String,
    pub root_dir: PathBuf,
    /// The file its library is read from, relative to `root_dir`.
    pub(crate) lib_file: PathBuf,
    /// The other files its manifest names as the root of a crate, relative
    /// to `root_dir`: `[[bin]] path = "src/tool.rs"`.
    pub(crate) root_files: BTreeSet<PathBuf>,
}

/// Where Cargo looks for a library.
const LIB_FILE: &str = "src/lib.rs";

impl CrateRoot {
    /// The crate the manifest at `path` declares, `None` when it declares
    /// none (that of a workspace alone) or cannot be read.
    fn declared_by(path: &Path) -> Option<Self> {
        let content = read_source(path).ok()?;
        // One being edited is read around its errors.
        let (manifest, _) = DeTable::parse_recoverable(&content);
        let manifest = manifest.get_ref();
        let section = |name: &str| manifest.get(name).map(toml::Spanned::get_ref);
        let text = |section: &DeValue<'_>, key: &str| {
            let value = section.get(key)?.get_ref().as_str()?;
            (!value.is_empty()).then(|| value.to_string())
        };
        let package = section("package")?;
        let package_name = text(package, "name")?;
        let lib = section("lib");
        let of_lib = |key: &str| lib.and_then(|lib| text(lib, key));

        let targets = ["bin", "example", "test", "bench"].into_iter();
        let targets = targets
            .filter_map(section)
            .filter_map(DeValue::as_array)
            .flatten()
            .filter_map(|target| text(target.get_ref(), "path"));
        let root_files = targets.chain(text(package, "build"));
        Some(Self {
            crate_name: of_lib("name").unwrap_or(package_name).replace('-', "_"),
            root_dir: path.parent()?.to_path_buf(),
            lib_file: normalized(of_lib("path").as_deref().unwrap_or(LIB_FILE)),
            root_files: root_files.map(|path| normalized(&path)).collect(),
        })
    }

    /// What the FQNs of its files follow from: its name, then the files that
    /// are the root of a crate because its manifest says so.
    pub(crate) fn layout(&self) -> String {
        let lib_file = Some(&self.lib_file).filter(|file| *file != Path::new(LIB_FILE));
        let mut layout = self.crate_name.clone();
        for file in lib_file.into_iter().chain(&self.root_files) {
            layout.push(' ');
            // `=` ends the manifest's path where this is recorded.
            layout.push_str(&file.to_string_lossy().replace('=', "%3D"));
        }
        layout
    }
}

/// The path `written` in a manifest, `./` aside.
fn normalized(written: &str) -> PathBuf {
    let components = Path::new(written).components();
    components
        .filter(|component| *component != Component::CurDir)
        .collect()
}

/// The crates of a repository, by the directory of their `Cargo.toml`.
#[derive(Debug, Clone, Default)]
pub struct CrateDiscovery {
    crates: BTreeMap<PathBuf, CrateRoot>,
}

impl CrateDiscovery {
    /// The crates of the repository at `repo_path`: one [`CrateRoot`] per
    /// `Cargo.toml` file discovery lists, outside hidden, `target/` and
    /// `node_modules/` directories. Discovery returns regular files only,
    /// ignore rules applied: a linked manifest anchors no crate and a link
    /// to a directory is not walked (issue #87), nor is a gitignored
    /// manifest read.
    pub fn discover(repo_path: &Path) -> Self {
        let files = list_repo_relative(repo_path, false);
        Self::from_listed(repo_path, files.iter().map(String::as_str))
    }

    /// The crates of the repository at `repo_path` whose `Cargo.toml` is
    /// among `files`, the repo-relative paths discovery lists, so that a
    /// parse run lists the repository once rather than once per Rust file
    /// (issue #95).
    pub(crate) fn from_listed<'a>(repo_path: &Path, files: impl Iterator<Item = &'a str>) -> Self {
        let crates = files
            .filter(|file| is_crate_manifest(file))
            .filter_map(|file| CrateRoot::declared_by(&repo_path.join(file)))
            .map(|root| (root.root_dir.clone(), root))
            .collect();
        Self { crates }
    }

    /// The [`CrateRoot::layout`] of the crate the manifest at `path` declares,
    /// `None` when it declares none or cannot be read.
    pub(crate) fn layout_of(path: &Path) -> Option<String> {
        CrateRoot::declared_by(path).map(|root| root.layout())
    }

    /// Return the most deeply nested crate that contains `file_path`, if any.
    pub fn crate_for_file(&self, file_path: &Path) -> Option<&CrateRoot> {
        self.crates
            .iter()
            .rev()
            .find(|(crate_dir, _)| file_path.starts_with(crate_dir))
            .map(|(_, root)| root)
    }
}

/// Whether the repo-relative `file` is a `Cargo.toml` outside hidden,
/// `target/` and `node_modules/` directories.
pub(crate) fn is_crate_manifest(file: &str) -> bool {
    let mut parts = file.split('/').rev();
    parts.next() == Some("Cargo.toml")
        && parts.all(|dir| !dir.starts_with('.') && dir != "target" && dir != "node_modules")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn write_cargo_toml(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        let content = format!(
            "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            name
        );
        fs::write(dir.join("Cargo.toml"), content).unwrap();
    }

    #[test]
    fn test_discover_single_crate() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "my_crate");

        let discovery = CrateDiscovery::discover(root);
        let crate_root = discovery
            .crate_for_file(&root.join("src/lib.rs"))
            .expect("expected to find a crate root");
        assert_eq!(crate_root.crate_name, "my_crate");
        assert_eq!(crate_root.root_dir, root);
    }

    #[test]
    fn test_discover_workspace_members() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crate_a\", \"crate_b\"]\n",
        )
        .unwrap();

        write_cargo_toml(&root.join("crate_a"), "crate_a");
        write_cargo_toml(&root.join("crate_b"), "crate_b");

        let discovery = CrateDiscovery::discover(root);

        let a = discovery
            .crate_for_file(&root.join("crate_a/src/lib.rs"))
            .expect("crate_a not found");
        assert_eq!(a.crate_name, "crate_a");

        let b = discovery
            .crate_for_file(&root.join("crate_b/src/lib.rs"))
            .expect("crate_b not found");
        assert_eq!(b.crate_name, "crate_b");
    }

    #[test]
    fn test_crate_for_file_nested() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "deep_crate");

        let discovery = CrateDiscovery::discover(root);
        let crate_root = discovery
            .crate_for_file(&root.join("src/foo/bar/baz.rs"))
            .expect("expected to map nested file to crate");
        assert_eq!(crate_root.crate_name, "deep_crate");
    }

    #[test]
    fn test_crate_name_normalizes_dashes() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "my-crate");

        let discovery = CrateDiscovery::discover(root);
        let crate_root = discovery
            .crate_for_file(&root.join("src/lib.rs"))
            .expect("expected to find a crate root");
        assert_eq!(crate_root.crate_name, "my_crate");
    }

    /// A crate is called as its library, and laid out as its manifest says;
    /// a manifest with an error is read around it, and one without a package
    /// declares no crate, whatever else it names.
    #[test]
    fn a_manifest_tells_the_name_and_the_roots_of_its_crate() {
        for (manifest, expected) in [
            ("[package]\nname = \"qa-one\"\n", Some("qa_one")),
            (
                "[package]\nname = \"qa-one\"\n[lib]\nname = \"qa\"\n",
                Some("qa"),
            ),
            (
                "[package]\nname = \"qa\"\nbuild = \"gen/build.rs\"\n[lib]\npath = \"./src/qa.rs\"\n\
                 [[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n[[bin]]\nname = \"other\"\n\
                 [[test]]\npath = \"it/a=b.rs\"\n",
                Some("qa src/qa.rs gen/build.rs it/a%3Db.rs src/tool.rs"),
            ),
            (
                "[package]\nnamespaced = true\nedition = \nname = 'qa' # Its name.\n",
                Some("qa"),
            ),
            ("package.name = \"qa\"\n", Some("qa")),
            (
                "[workspace]\nmembers = [\"a\"]\n[workspace.metadata.release]\nname = \"qa\"\n",
                None,
            ),
            (
                "[package]\nversion = \"0.1.0\"\n[[bin]]\nname = \"qa\"\n",
                None,
            ),
        ] {
            let tmp = tempdir().unwrap();
            let path = tmp.path().join("Cargo.toml");
            fs::write(&path, manifest).unwrap();
            let found = CrateDiscovery::layout_of(&path);
            assert_eq!(found.as_deref(), expected, "{manifest}");
        }
    }

    #[test]
    fn test_no_cargo_toml_returns_none() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn main() {}").unwrap();

        let discovery = CrateDiscovery::discover(root);
        assert!(discovery.crate_for_file(&root.join("src/lib.rs")).is_none());
    }

    #[test]
    fn test_nested_workspace_picks_deepest_crate() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "outer");
        write_cargo_toml(&root.join("nested"), "inner");

        let discovery = CrateDiscovery::discover(root);
        let crate_root = discovery
            .crate_for_file(&root.join("nested/src/foo.rs"))
            .expect("expected to find nested crate");
        assert_eq!(crate_root.crate_name, "inner");
    }

    /// Issue #87: directory links back to the root are not walked (two of
    /// them used to make the walk branch twice per level until `ELOOP`),
    /// and a linked `Cargo.toml` is not read.
    #[cfg(unix)]
    #[test]
    fn test_symlinks_are_not_followed() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "loopy");
        std::os::unix::fs::symlink(".", root.join("linka")).unwrap();
        std::os::unix::fs::symlink(".", root.join("linkb")).unwrap();
        let outside = tempdir().unwrap();
        write_cargo_toml(outside.path(), "outside_crate");
        fs::create_dir_all(root.join("member")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("Cargo.toml"),
            root.join("member/Cargo.toml"),
        )
        .unwrap();

        let discovery = CrateDiscovery::discover(root);

        assert_eq!(
            discovery.crates.keys().collect::<Vec<_>>(),
            vec![&root.to_path_buf()]
        );
        let member = discovery
            .crate_for_file(&root.join("member/src/lib.rs"))
            .expect("the root crate");
        assert_eq!(member.crate_name, "loopy");
    }

    /// A gitignored manifest is not read: discovery does not list it.
    #[test]
    fn test_gitignored_manifest_is_not_read() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join(".git")).unwrap();
        write_cargo_toml(root, "outer");
        write_cargo_toml(&root.join("vendored"), "ignored_crate");
        fs::write(root.join(".gitignore"), "vendored/Cargo.toml\n").unwrap();

        let discovery = CrateDiscovery::discover(root);

        let crate_root = discovery
            .crate_for_file(&root.join("vendored/src/lib.rs"))
            .expect("the root crate");
        assert_eq!(crate_root.crate_name, "outer");
    }

    #[test]
    fn test_is_crate_manifest() {
        assert!(is_crate_manifest("Cargo.toml"));
        assert!(is_crate_manifest("crates/a/Cargo.toml"));
        assert!(!is_crate_manifest("target/package/a/Cargo.toml"));
        assert!(!is_crate_manifest("web/node_modules/x/Cargo.toml"));
        assert!(!is_crate_manifest(".cargo/registry/x/Cargo.toml"));
        assert!(!is_crate_manifest("docs/NotCargo.toml"));
        assert!(!is_crate_manifest("src/lib.rs"));
    }

    #[test]
    fn test_skips_target_and_node_modules() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_cargo_toml(root, "main_crate");
        write_cargo_toml(&root.join("target/some_dep"), "should_skip_target");
        write_cargo_toml(
            &root.join("node_modules/some_pkg"),
            "should_skip_node_modules",
        );

        let discovery = CrateDiscovery::discover(root);
        assert!(
            discovery
                .crate_for_file(&root.join("target/some_dep/src/lib.rs"))
                .is_none_or(|c| c.crate_name == "main_crate")
        );
        assert!(
            discovery
                .crate_for_file(&root.join("node_modules/some_pkg/src/lib.rs"))
                .is_none_or(|c| c.crate_name == "main_crate")
        );
    }
}
