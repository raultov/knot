//! The Java and Kotlin files the cross-file constants lookup may read
//! ([`super::cross_file`]): those of the batch and those file discovery
//! returns, so regular files only, ignore rules applied. A path derived
//! from a package or an import is read only when it is one of them: nothing
//! from a gitignored file (issue #85) or through a symlink (issue #86)
//! reaches the index.
//!
//! The files outside the batch are also indexed by the package they
//! declare, read from their first lines, for a source tree whose
//! directories do not follow the packages (issue #90). Both lists are built
//! once, on first use.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::Path;

use tracing::warn;

use crate::pipeline::files::to_repo_relative;
use crate::pipeline::input::list_indexable_files;

/// How much of a file is read to find its `package` declaration.
const PACKAGE_HEADER_BYTES: u64 = 16 * 1024;

/// The extensions of the files holding route constants.
const JVM_EXTENSIONS: &[&str] = &[".java", ".kt"];

pub(super) struct RepoFiles<'a> {
    root: &'a Path,
    /// Repo-relative paths of the batch's files.
    batch: BTreeSet<String>,
    /// The batch's files and the discovered Java/Kotlin files.
    known: OnceCell<BTreeSet<String>>,
    /// The discovered Java/Kotlin files outside the batch, by package.
    packages: OnceCell<HashMap<String, Vec<String>>>,
}

impl<'a> RepoFiles<'a> {
    /// The files under `root`, `batch` (repo-relative paths) among them.
    pub(super) fn new(root: &'a Path, batch: BTreeSet<String>) -> Self {
        Self {
            root,
            batch,
            known: OnceCell::new(),
            packages: OnceCell::new(),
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

    /// The files outside the batch declaring `package` whose name ends with
    /// one of `suffixes` and whose text names `word` (the type or constant
    /// looked for), sorted, those named `<word><suffix>` first.
    pub(super) fn declaring_package(
        &self,
        package: &str,
        suffixes: &[&str],
        word: &str,
    ) -> Vec<String> {
        let mut files: Vec<String> = self
            .packages()
            .get(package)
            .into_iter()
            .flatten()
            .filter(|file| suffixes.iter().any(|s| file.ends_with(s)))
            .filter(|file| self.names(file, word))
            .cloned()
            .collect();
        files.sort_by_key(|file| {
            let name = file.rsplit('/').next().unwrap_or(file);
            !suffixes.iter().any(|s| name.strip_suffix(s) == Some(word))
        });
        files
    }

    fn known(&self) -> &BTreeSet<String> {
        self.known.get_or_init(|| {
            let mut known = self.batch.clone();
            known.extend(discovered_jvm_files(self.root));
            known
        })
    }

    fn packages(&self) -> &HashMap<String, Vec<String>> {
        self.packages.get_or_init(|| {
            let mut packages: HashMap<String, Vec<String>> = HashMap::new();
            for file in self.known().difference(&self.batch) {
                if let Some(package) = declared_package(&self.path(file)) {
                    packages.entry(package).or_default().push(file.clone());
                }
            }
            packages
        })
    }

    /// Whether the text of `file` holds `word` as a whole identifier.
    fn names(&self, file: &str, word: &str) -> bool {
        std::fs::read_to_string(self.path(file)).is_ok_and(|text| names_word(&text, word))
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

/// Whether `text` holds `word` delimited by non-identifier characters.
fn names_word(text: &str, word: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    !word.is_empty()
        && text.match_indices(word).any(|(start, _)| {
            let before = text[..start].chars().next_back();
            let after = text[start + word.len()..].chars().next();
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
}

/// The package a Java/Kotlin file declares (`""`: the default package), or
/// `None` when it cannot be read.
fn declared_package(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(PACKAGE_HEADER_BYTES)
        .read_to_end(&mut head)
        .ok()?;
    Some(package_of(&String::from_utf8_lossy(&head)))
}

/// The package `source` declares, `""` for the default package. Only what
/// may come before the declaration is skipped: a shebang line, comments and
/// annotations (`@file:JvmName("Routes")`, those of a `package-info.java`).
fn package_of(source: &str) -> String {
    let mut rest = source.strip_prefix('\u{feff}').unwrap_or(source);
    if rest.starts_with("#!") {
        rest = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("//") {
            rest = after.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, r)| r);
        } else if let Some(after) = rest.strip_prefix('@') {
            rest = skip_annotation(after);
        } else {
            break;
        }
    }
    match rest.strip_prefix("package") {
        Some(after) if after.starts_with(char::is_whitespace) => after
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '`'))
            .filter(|c| *c != '`')
            .collect(),
        _ => String::new(),
    }
}

/// What follows the annotation `rest` starts with (its `@` stripped): its
/// name, `file:` target included, then its arguments in parentheses or
/// brackets.
fn skip_annotation(rest: &str) -> &str {
    let name_end = rest
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':')))
        .unwrap_or(rest.len());
    let after_name = &rest[name_end..];
    let arguments = after_name.trim_start();
    match arguments.chars().next() {
        Some('(') => skip_balanced(arguments, '(', ')'),
        Some('[') => skip_balanced(arguments, '[', ']'),
        _ => after_name,
    }
}

/// What follows the group `text` opens with `open`, string literals aside;
/// `""` when it is not closed.
fn skip_balanced(text: &str, open: char, close: char) -> &str {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if c == '"' {
            in_string = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return &text[i + c.len_utf8()..];
            }
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_of_skips_what_may_precede_the_declaration() {
        let cases = [
            ("package com.x.api\n\nclass A", "com.x.api"),
            ("package com.x.api;\nclass A {}", "com.x.api"),
            ("/* Copyright\n * (c) */\n// note\npackage com.x\n", "com.x"),
            (
                "@file:JvmName(\"Routes\")\n@file:Suppress(\"a)\", \"b\")\npackage com.x\n",
                "com.x",
            ),
            (
                "@file:[JvmName(\"R\") JvmMultifileClass]\npackage com.x",
                "com.x",
            ),
            ("@Deprecated\npackage com.x.legacy;", "com.x.legacy"),
            ("\u{feff}package com.`my`.x", "com.my.x"),
            ("#!/usr/bin/env kotlin\npackage com.x", "com.x"),
            ("import com.x.A\nclass B", ""),
            ("class packageless", ""),
            ("packages.x", ""),
            ("/* never closed", ""),
        ];
        for (source, package) in cases {
            assert_eq!(package_of(source), package, "{source:?}");
        }
    }

    #[test]
    fn names_word_matches_whole_identifiers() {
        assert!(names_word("const val VERSION = \"v3\"", "VERSION"));
        assert!(names_word("object Paths {", "Paths"));
        assert!(!names_word("val API_VERSION = 1", "VERSION"));
        assert!(!names_word("class PathsHolder", "Paths"));
        assert!(!names_word("anything", ""));
    }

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
        assert_eq!(
            files.declaring_package("com.qa.flat", &[".kt"], "VERSION"),
            ["src/Paths.kt", "src/Routes.kt"]
        );
        assert_eq!(
            files.declaring_package("com.qa.flat", &[".kt"], "Paths"),
            ["src/Paths.kt"]
        );
        assert!(
            files
                .declaring_package("com.qa.other", &[".kt"], "VERSION")
                .is_empty()
        );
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
