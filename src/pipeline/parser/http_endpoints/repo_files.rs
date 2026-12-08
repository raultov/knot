//! The Java and Kotlin files the cross-file constants lookup may read
//! ([`super::cross_file`]): those of the batch and those file discovery
//! returns, so regular files only, ignore rules applied. A path derived
//! from a package or an import is read only when it is one of them: nothing
//! from a gitignored file (issue #85) or through a symlink (issue #86)
//! reaches the index. The list is built once, on first use.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::Path;

use tracing::warn;

use crate::pipeline::files::to_repo_relative;
use crate::pipeline::input::list_indexable_files;

/// The extensions of the files holding route constants.
const JVM_EXTENSIONS: &[&str] = &[".java", ".kt"];

pub(super) struct RepoFiles<'a> {
    root: &'a Path,
    /// Repo-relative paths of the batch's files.
    batch: BTreeSet<String>,
    /// The batch's files and the discovered Java/Kotlin files.
    known: OnceCell<BTreeSet<String>>,
}

impl<'a> RepoFiles<'a> {
    /// The files under `root`, `batch` (repo-relative paths) among them.
    pub(super) fn new(root: &'a Path, batch: BTreeSet<String>) -> Self {
        Self {
            root,
            batch,
            known: OnceCell::new(),
        }
    }

    /// The absolute path of the repo-relative `file`.
    pub(super) fn path(&self, file: &str) -> std::path::PathBuf {
        self.root.join(file)
    }

    /// Whether the lookup may read the repo-relative `file`.
    pub(super) fn readable(&self, file: &str) -> bool {
        self.batch.contains(file) || self.known().contains(file)
    }

    /// The readable files directly in the repo-relative `dir` whose name
    /// ends with `suffix`, sorted.
    pub(super) fn files_in(&self, dir: &str, suffix: &str) -> Vec<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.known()
            .range(prefix.clone()..)
            .take_while(|file| file.starts_with(&prefix))
            .filter(|file| !file[prefix.len()..].contains('/') && file.ends_with(suffix))
            .cloned()
            .collect()
    }

    fn known(&self) -> &BTreeSet<String> {
        self.known.get_or_init(|| {
            let mut known = self.batch.clone();
            known.extend(discovered_jvm_files(self.root));
            known
        })
    }
}

/// The Java/Kotlin files discovery returns under `root`, repo-relative.
fn discovered_jvm_files(root: &Path) -> Vec<String> {
    let listed = match root.to_str().map(|r| list_indexable_files(r, false)) {
        Some(Ok(listed)) => listed,
        Some(Err(e)) => {
            warn!(
                "Cannot list the files of {} for route constants: {e}",
                root.display()
            );
            return Vec::new();
        }
        None => return Vec::new(),
    };
    listed
        .iter()
        .map(|path| to_repo_relative(path, root))
        .filter(|file| JVM_EXTENSIONS.iter().any(|ext| file.ends_with(ext)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_those_of_the_batch_and_of_discovery() {
        let root = tempfile::tempdir().expect("tempdir");
        let write = |relative: &str, content: &str| {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, content).expect("write");
        };
        std::fs::create_dir_all(root.path().join(".git")).expect("mkdir");
        write(".gitignore", "src/Ignored.kt\n");
        write(
            "src/Routes.kt",
            "package com.qa.flat\n\nconst val VERSION = \"v3\"\n",
        );
        write(
            "src/Other.kt",
            "package com.qa.flat\n\nconst val OTHER = \"o\"\n",
        );
        write(
            "src/Paths.kt",
            "package com.qa.flat\n\nobject Paths { const val VERSION = \"x\" }\n",
        );
        write(
            "src/Ignored.kt",
            "package com.qa.flat\n\nconst val VERSION = \"no\"\n",
        );
        write("src/api/Controller.kt", "package com.qa.flat\n");
        write("src/api/Notes.md", "# notes\n");
        let batch = BTreeSet::from(["src/api/Controller.kt".to_string()]);

        let files = RepoFiles::new(root.path(), batch);

        assert!(files.readable("src/Routes.kt"));
        assert!(files.readable("src/api/Controller.kt"));
        assert!(!files.readable("src/Ignored.kt"));
        assert!(!files.readable("src/api/Notes.md"));
        assert_eq!(
            files.files_in("src", ".kt"),
            ["src/Other.kt", "src/Paths.kt", "src/Routes.kt"]
        );
        assert_eq!(files.files_in("src/api", ".kt"), ["src/api/Controller.kt"]);
    }

    /// Issue #86: a linked file is not readable, nor a file of a linked
    /// directory.
    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_readable() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        std::fs::write(outside.path().join("ApiPaths.java"), "class ApiPaths {}").expect("write");
        std::fs::create_dir_all(root.path().join("src")).expect("mkdir");
        std::os::unix::fs::symlink(
            outside.path().join("ApiPaths.java"),
            root.path().join("src/ApiPaths.java"),
        )
        .expect("symlink");
        std::os::unix::fs::symlink(outside.path(), root.path().join("shared")).expect("symlink");

        let files = RepoFiles::new(root.path(), BTreeSet::new());

        assert!(!files.readable("src/ApiPaths.java"));
        assert!(!files.readable("shared/ApiPaths.java"));
        assert!(files.files_in("shared", ".java").is_empty());
    }
}
