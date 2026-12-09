//! What a parse run reads besides the files it parses, shared by its threads
//! and computed once, on first use:
//!
//! - the files discovery lists in the repository: a file read besides
//!   those parsed must be one of them, so nothing from a gitignored file or
//!   through a symlink reaches the index (`Directory.Packages.props`,
//!   issue #94);
//! - the crates of the repository, which anchor Rust FQNs, discovered once
//!   per run rather than once per Rust file (issue #95);
//! - the `Directory.Packages.props` files read, each parsed once per run
//!   and never reused by a later run of the same process (issue #99).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::ParseConfig;
use super::languages::msbuild::CpmCache;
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
    cpm_cache: CpmCache,
}

impl RunFiles {
    pub(crate) fn new(cfg: &ParseConfig) -> Self {
        Self {
            repo_root: cfg.repo_root.clone(),
            repo_path: cfg.repo_path.as_ref().map(PathBuf::from),
            listed: OnceLock::new(),
            crates: OnceLock::new(),
            cpm_cache: CpmCache::default(),
        }
    }

    fn listed(&self) -> &BTreeSet<String> {
        self.listed
            .get_or_init(|| list_repo_relative(&self.repo_root).into_iter().collect())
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

    #[test]
    fn no_rust_repo_without_repo_path() {
        let files = RunFiles::new(&ParseConfig::default());
        assert!(files.rust_repo().is_none());
    }
}
