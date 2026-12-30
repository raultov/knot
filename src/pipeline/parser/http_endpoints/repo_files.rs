//! The Java and Kotlin files the cross-file constants lookup may read
//! ([`super::cross_file`]): those of the batch and those file discovery
//! returns, so regular files only, ignore rules applied. A path derived
//! from a package or an import is read only when it is one of them: nothing
//! from a gitignored file (issue #85) or through a symlink (issue #86)
//! reaches the index.
//!
//! What a file of the batch declares is told by its entities. The files
//! outside it are read for that: the package in their first lines, wherever
//! they are, since the directories of a source tree may not follow the
//! packages (issue #90), then the names after a `class` or a `val`. They are
//! listed, and each of them read, on first use only.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use super::constants::split_package;
use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::files::{decode_source, read_source};
use crate::pipeline::input::list_repo_relative;

/// How much of a file is read to find its `package` declaration.
const PACKAGE_HEADER_BYTES: u64 = 16 * 1024;

/// The extensions of the files holding route constants.
const JVM_EXTENSIONS: &[&str] = &[".java", ".kt"];

/// The words before the name of a type or of a Kotlin property where it is
/// declared.
const DECLARING_WORDS: &[&str] = &["class", "enum", "interface", "object", "record", "val"];

pub(super) struct RepoFiles<'a> {
    root: &'a Path,
    /// Repo-relative paths of the batch's files.
    batch: BTreeSet<String>,
    /// Those declaring each type, and each Kotlin property outside any, by its
    /// FQN.
    parsed: HashMap<String, BTreeSet<String>>,
    /// The discovered Java/Kotlin files outside the batch, each with the names
    /// it declares.
    others: OnceCell<BTreeMap<String, OnceCell<HashSet<String>>>>,
    /// The same files, by package.
    packages: OnceCell<HashMap<String, Vec<String>>>,
}

impl<'a> RepoFiles<'a> {
    /// The files under `root`, those of the batch having `entities`.
    pub(super) fn new(root: &'a Path, entities: &[ParsedEntity]) -> Self {
        let mut parsed: HashMap<String, BTreeSet<String>> = HashMap::new();
        for entity in entities.iter().filter(|e| may_hold_constants(e)) {
            let files = parsed.entry(entity.fqn.clone()).or_default();
            files.insert(entity.file_path.clone());
        }
        Self {
            root,
            batch: entities.iter().map(|e| e.file_path.clone()).collect(),
            parsed,
            others: OnceCell::new(),
            packages: OnceCell::new(),
        }
    }

    /// The absolute path of the repo-relative `file`.
    pub(super) fn path(&self, file: &str) -> std::path::PathBuf {
        self.root.join(file)
    }

    /// Whether the lookup may read the repo-relative `file`.
    pub(super) fn readable(&self, file: &str) -> bool {
        self.batch.contains(file) || self.others().contains_key(file)
    }

    /// The files directly in the repo-relative `dir` that declare `fqn`, a type
    /// or a Kotlin property outside any: those of the batch, else the others.
    pub(super) fn declaring_in(&self, dir: &str, fqn: &str) -> Vec<String> {
        let in_dir = |file: &&String| file.rsplit_once('/').map_or("", |(dir, _)| dir) == dir;
        let parsed = self.parsed.get(fqn).into_iter().flatten();
        let parsed: Vec<String> = parsed.filter(in_dir).cloned().collect();
        if !parsed.is_empty() {
            return parsed;
        }
        let name = split_package(fqn).1;
        self.others()
            .range(dir.to_string()..)
            .map(|(file, _)| file)
            .take_while(|file| file.starts_with(dir))
            .filter(in_dir)
            .filter(|file| self.declares(file, name))
            .cloned()
            .collect()
    }

    /// All the files that declare `fqn`, a type or a Kotlin property outside
    /// any, wherever they are.
    pub(super) fn declaring(&self, fqn: &str) -> BTreeSet<String> {
        let (package, name) = split_package(fqn);
        let others = self.packages().get(package).into_iter().flatten();
        let others = others.filter(|file| self.declares(file, name));
        let parsed = self.parsed.get(fqn).into_iter().flatten();
        parsed.chain(others).cloned().collect()
    }

    fn others(&self) -> &BTreeMap<String, OnceCell<HashSet<String>>> {
        self.others.get_or_init(|| {
            list_repo_relative(self.root, false)
                .into_iter()
                .filter(|file| JVM_EXTENSIONS.iter().any(|ext| file.ends_with(ext)))
                .filter(|file| !self.batch.contains(file))
                .map(|file| (file, OnceCell::new()))
                .collect()
        })
    }

    fn packages(&self) -> &HashMap<String, Vec<String>> {
        self.packages.get_or_init(|| {
            let mut packages: HashMap<String, Vec<String>> = HashMap::new();
            for file in self.others().keys() {
                if let Some(package) = declared_package(&self.path(file)) {
                    packages.entry(package).or_default().push(file.clone());
                }
            }
            packages
        })
    }

    /// Whether the text of `file`, one outside the batch, declares `name`.
    fn declares(&self, file: &str, name: &str) -> bool {
        self.others().get(file).is_some_and(|names| {
            let names = names.get_or_init(|| declared_names(&self.path(file)));
            names.contains(name)
        })
    }
}

/// Whether `entity` is a type or a Kotlin property outside any.
fn may_hold_constants(entity: &ParsedEntity) -> bool {
    match entity.kind {
        EntityKind::Class
        | EntityKind::Interface
        | EntityKind::Enum
        | EntityKind::KotlinClass
        | EntityKind::KotlinInterface
        | EntityKind::KotlinObject => true,
        EntityKind::KotlinProperty => entity.enclosing_class.is_none(),
        _ => false,
    }
}

/// The simple names of the types and the Kotlin properties that the text of the
/// file at `path` declares, none when it cannot be read.
pub(crate) fn declared_names(path: &Path) -> HashSet<String> {
    read_source(path).map_or_else(|_| HashSet::new(), |source| names_in(&source))
}

/// The names `source` has after a [`DECLARING_WORDS`].
fn names_in(source: &str) -> HashSet<String> {
    let is_symbol = |c: char| !(c.is_alphanumeric() || c == '_' || c == '$');
    let words = source.split(|c: char| c.is_whitespace() || c == '`');
    let mut names = HashSet::new();
    let mut is_declared = false;
    for word in words.filter(|word| !word.is_empty()) {
        if is_declared {
            names.extend(word.split(is_symbol).next().map(str::to_string));
        }
        let last = word.rsplit(is_symbol).next();
        is_declared = last.is_some_and(|word| DECLARING_WORDS.contains(&word));
    }
    names
}

/// The package a Java/Kotlin file declares (`""`: the default package), or
/// `None` when it cannot be read.
pub(crate) fn declared_package(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(PACKAGE_HEADER_BYTES)
        .read_to_end(&mut head)
        .ok()?;
    Some(package_of(&decode_source(&head)))
}

/// The package `source` declares, `""` for the default package. Only what
/// may come before the declaration is skipped: a shebang line, comments and
/// annotations (`@file:JvmName("Routes")`, those of a `package-info.java`).
fn package_of(source: &str) -> String {
    let mut rest = source;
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
            ("package com.`my`.x", "com.my.x"),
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
    fn names_are_those_after_a_declaring_word() {
        let java = "public final class Api<T> extends Base {\n    enum Verb{GET}\n    \
                    @interface Route { String value(); }\n    record Page(int size) {}\n    \
                    static class\n        Nested {}\n    String of = Api.class.getName();\n}";
        assert_eq!(names(java), ["Api", "Nested", "Page", "Route", "Verb"]);
        let kotlin = "const val TOP=\"/top\"\nval LIST: List<String> = listOf()\n\
                      object `Paths`:Base() {}\nenum class Verb { GET }\n\
                      class Api { companion object { fun of() = TOP } }\nfun interface Route\n";
        assert_eq!(
            names(kotlin),
            ["Api", "LIST", "Paths", "Route", "TOP", "Verb"]
        );
        assert!(names("import com.x.Api;\n// classes, my_val X, objects Y\n").is_empty());
    }

    fn names(source: &str) -> Vec<String> {
        // An `enum class` declares a `class` too, a `companion object {` nothing.
        let names = names_in(source).into_iter();
        let names = names.filter(|name| !matches!(name.as_str(), "" | "class"));
        let mut names = Vec::from_iter(names);
        names.sort();
        names
    }

    /// The constant `fqn` that a Kotlin file of the batch declares outside any
    /// type.
    fn property(fqn: &str, file: &str) -> ParsedEntity {
        let name = split_package(fqn).1;
        let kind = EntityKind::KotlinProperty;
        ParsedEntity::new(
            name, kind, fqn, None, None, "kotlin", file, 1, 1, None, "repo",
        )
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
        let constant = "package com.qa.flat\n\nconst val VERSION = \"v3\"\n";
        write("src/Routes.kt", constant);
        write("src/Ignored.kt", constant);
        write("src/deeper/Same.kt", constant);
        write("src/Other.kt", &constant.replace("flat", "other"));
        write(
            "src/Paths.kt",
            "package com.qa.flat\n\nobject Paths { const val ITEMS = VERSION }\n",
        );
        write("src/api/Controller.kt", "package com.qa.flat\n");
        write("src/api/Notes.md", "# class VERSION\n");
        let entities = [property("com.qa.flat.VERSION", "src/api/Controller.kt")];

        let files = RepoFiles::new(root.path(), &entities);

        assert!(files.readable("src/Routes.kt"));
        assert!(files.readable("src/api/Controller.kt"));
        assert!(!files.readable("src/Ignored.kt"));
        assert!(!files.readable("src/api/Notes.md"));
        let declaring = |fqn: &str| Vec::from_iter(files.declaring(fqn));
        assert_eq!(
            declaring("com.qa.flat.VERSION"),
            [
                "src/Routes.kt",
                "src/api/Controller.kt",
                "src/deeper/Same.kt"
            ]
        );
        assert_eq!(declaring("com.qa.other.VERSION"), ["src/Other.kt"]);
        assert_eq!(declaring("com.qa.flat.Paths"), ["src/Paths.kt"]);
        assert!(declaring("com.qa.flat.Missing").is_empty());
        assert!(declaring("com.qa.none.VERSION").is_empty());
        let in_dir = |dir: &str| files.declaring_in(dir, "com.qa.flat.VERSION");
        assert_eq!(in_dir("src"), ["src/Other.kt", "src/Routes.kt"]);
        assert_eq!(in_dir("src/api"), ["src/api/Controller.kt"]);
        assert!(in_dir("").is_empty());
        assert!(in_dir("src/a").is_empty());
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

        let files = RepoFiles::new(root.path(), &[]);

        assert!(!files.readable("src/ApiPaths.java"));
        assert!(!files.readable("shared/ApiPaths.java"));
        for dir in ["src", "shared"] {
            assert!(files.declaring_in(dir, "ApiPaths").is_empty());
        }
        assert!(files.declaring("ApiPaths").is_empty());
    }
}
