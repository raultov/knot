//! What a parse run reads besides the files it parses, shared by its threads
//! and computed once, on first use: the files discovery lists in the
//! repository, and the crates of the repository, which anchor Rust FQNs,
//! discovered once per run rather than once per Rust file (issue #95).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use super::ParseConfig;
use super::languages::rust::RustRepo;
use crate::pipeline::input::list_repo_relative;
use crate::pipeline::rust_crate_discovery::CrateDiscovery;

pub(crate) struct RunFiles {
    /// [`ParseConfig::repo_root`].
    repo_root: PathBuf,
    /// [`ParseConfig::repo_path`]: the root Rust files are qualified
    /// against, `None` when they are not.
    repo_path: Option<PathBuf>,
    /// The files discovery lists under `repo_root`, repo-relative.
    listed: OnceLock<BTreeSet<String>>,
    crates: OnceLock<CrateDiscovery>,
}

impl RunFiles {
    pub(crate) fn new(cfg: &ParseConfig) -> Self {
        Self {
            repo_root: cfg.repo_root.clone(),
            repo_path: cfg.repo_path.as_ref().map(PathBuf::from),
            listed: OnceLock::new(),
            crates: OnceLock::new(),
        }
    }

    fn listed(&self) -> &BTreeSet<String> {
        self.listed
            .get_or_init(|| list_repo_relative(&self.repo_root).into_iter().collect())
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn no_rust_repo_without_repo_path() {
        let files = RunFiles::new(&ParseConfig::default());
        assert!(files.rust_repo().is_none());
    }
}
