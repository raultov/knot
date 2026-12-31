//! The FQNs of Rust entities, anchored at the crate and the module of their
//! file, so that same-named entities of different crates or files do not
//! collide on the bare name.
//!
//! The parser names everything from the file ([`super::names`]); this pass
//! anchors those paths, of the entities and of what they refer to.

use super::facts::FILE_MARK;
use super::names::OR;
use super::uses::{FILE_MODULE, GLOB, is_path_keyword, segments};
use crate::models::{ParsedEntity, ReferenceIntent, RustFileFacts};
use crate::pipeline::parser::orphans::is_module_entity;
use crate::pipeline::rust_crate_discovery::{CrateDiscovery, CrateRoot};
use std::path::Path;

/// The repository Rust files are qualified against: its root (the
/// `ParseConfig::repo_path`) and its crates, discovered once per parse run
/// (issue #95).
pub(crate) struct RustRepo<'a> {
    pub root: &'a Path,
    pub crates: &'a CrateDiscovery,
}

/// Anchor at its crate everything the Rust `entities` of `file_path` name:
/// `Config` in `src/config.rs` becomes `knot::config::Config`, and
/// `crate::store::Store`, `knot::store::Store`. A path into another crate
/// stays as it is written, its FQNs being anchored at that crate's name, but
/// for one starting with the name of the package's own library, which its
/// binaries have too: `::knot::store::Store` (issue #297).
///
/// `file_path` is repo-relative, or absolute. Without a `repo`, the paths
/// start at the module of the file.
pub(crate) fn qualify_rust_fqns(
    entities: &mut [ParsedEntity],
    file_path: &str,
    repo: Option<&RustRepo<'_>>,
) {
    let anchor = Anchor::of(file_path, repo);
    for entity in entities.iter_mut().filter(|e| e.language == "rust") {
        if !is_module_entity(entity) {
            entity.fqn = anchor.fqn(&entity.fqn);
        }
        let enclosing = entity.enclosing_class_fqn.take();
        entity.enclosing_class_fqn = enclosing.map(|fqn| anchor.fqn(&fqn));
        for intent in &mut entity.reference_intents {
            anchor.qualify(intent);
        }
        anchor.qualify_facts(&mut entity.rust_file, repo);
        if let Some(trait_impls) = &mut entity.trait_impls {
            for recorded in &mut *trait_impls {
                *recorded = anchor.implementation(recorded);
            }
            // Two paths may be of one type.
            trait_impls.sort();
            trait_impls.dedup();
            // The first entity, which tells of the file.
            anchor.place(&mut entity.rust_file.targets, file_path);
        }
    }
}

/// The segment standing for the module of a name its file neither declares nor
/// imports: `qa::?::Vec` is some `Vec` seen from the crate `qa`.
pub(crate) const UNTOLD: &str = "?";

/// `str`, `u8`: a type of the language, which no path names.
pub(super) fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "str" | "bool" | "char" | "f32" | "f64" | "usize" | "isize"
    ) || name
        .strip_prefix(['u', 'i'])
        .is_some_and(|bits| matches!(bits, "8" | "16" | "32" | "64" | "128"))
}

/// What a file is for the crates of its package, as
/// [`RustFileFacts::targets`] calls it.
const LIBRARY: &str = "lib";
const OTHER_ROOT: &str = "bin";
const MODULE: &str = "in";

/// The directories whose files are each a crate of their own.
const TARGET_DIRECTORIES: &[&str] = &["tests", "examples", "benches"];

/// Where the paths of a file start.
#[derive(Debug, PartialEq, Eq)]
struct Anchor {
    /// What the FQNs of the file start with, segment by segment: its crate and
    /// its module (`["knot", "pipeline", "embed"]`), or for a file outside a
    /// `src/`, `__fixture` or `__loose` and its path.
    module: Vec<String>,
    /// How many of them `crate` may stand for, the likeliest first: the whole
    /// of a file is the root of a crate when it is the one of a binary, a test
    /// or an example, else one of the directories around it is.
    crate_roots: Vec<usize>,
    /// Whether the modules the file declares are beside it, not in a directory
    /// of its name.
    has_modules_beside: bool,
    /// What the file is for the crates of its package.
    target: &'static str,
}

impl Anchor {
    fn of(file_path: &str, repo: Option<&RustRepo<'_>>) -> Self {
        let Some(repo) = repo else {
            return Self {
                module: Vec::new(),
                crate_roots: vec![0],
                has_modules_beside: false,
                target: MODULE,
            };
        };
        let file = repo.root.join(file_path);
        let in_crate = repo.crates.crate_for_file(&file).and_then(|root| {
            let file = file.strip_prefix(&root.root_dir).ok()?;
            Some((root, file))
        });
        if let Some(anchor) = in_crate.and_then(|(root, file)| Self::in_library(root, file)) {
            return anchor;
        }
        let (prefix, path) = match in_crate {
            Some((_, path)) => ("__fixture", path),
            None => (
                "__loose",
                file.strip_prefix(repo.root)
                    .unwrap_or_else(|_| file.file_name().map_or(file.as_path(), Path::new)),
            ),
        };
        let is_declared_root = in_crate.is_some_and(|(root, file)| root.root_files.contains(file));
        let path = module_path(path);
        // `tests/it.rs`, `build.rs`: the root of a crate of its own.
        let is_root = path.is_own
            && match path.segments.as_slice() {
                [directory, _] if TARGET_DIRECTORIES.contains(&directory.as_str()) => true,
                segments => is_declared_root || segments.len() == 1,
            };
        let mut module = vec![prefix.to_string()];
        module.extend(path.segments);
        Self {
            crate_roots: (1..=module.len()).rev().collect(),
            has_modules_beside: is_root,
            module,
            target: MODULE,
        }
    }

    /// The anchor of a file of the library of the crate `root`, or of a
    /// binary beside it: one of the directory the library is in, its `src/`
    /// unless its manifest says otherwise. `file` is relative to `root`.
    fn in_library(root: &CrateRoot, file: &Path) -> Option<Self> {
        let of_library = file.strip_prefix(root.lib_file.parent()?).ok()?;
        if file == root.lib_file {
            return Some(Self {
                module: vec![root.crate_name.clone()],
                crate_roots: vec![1],
                has_modules_beside: false,
                target: LIBRARY,
            });
        }
        let path = module_path(of_library);
        let first = path.segments.first().map(String::as_str);
        // Beside a library at the root of its crate.
        let is_target = first.is_some_and(|first| TARGET_DIRECTORIES.contains(&first));
        if of_library == file && (is_target || file == Path::new("build.rs")) {
            return None;
        }
        let is_declared_root = root.root_files.contains(file);
        let is_binary = first == Some("bin") || is_declared_root;
        let mut module = vec![root.crate_name.clone()];
        module.extend(path.segments.iter().cloned());
        Some(Self {
            // `src/bin/tool.rs` is a crate of its own.
            crate_roots: if is_binary {
                (1..=module.len()).rev().collect()
            } else {
                vec![1]
            },
            has_modules_beside: path.is_own
                && (is_declared_root || (is_binary && path.segments.len() == 2)),
            module,
            target: if is_declared_root || is_binary_root(file) {
                OTHER_ROOT
            } else {
                MODULE
            },
        })
    }

    /// The paths the written one may be, the likeliest first.
    fn paths_of(&self, written: &str) -> Vec<Vec<String>> {
        let is_of_crate = written.starts_with("::");
        let written: Vec<String> = segments(written).collect();
        let Some((first, rest)) = written.split_first() else {
            return Vec::new();
        };
        let of_other_crate = || {
            // `::knot::store`, told from `crate::store`.
            let is_own_name = self.module.first() == Some(first);
            let mark = is_own_name.then(String::new);
            mark.into_iter().chain(written.iter().cloned()).collect()
        };
        if is_of_crate {
            return vec![of_other_crate()];
        }
        let under = |module: &[String], rest: &[String]| -> Vec<String> {
            module.iter().chain(rest).cloned().collect()
        };
        match first.as_str() {
            "self" => vec![under(&self.module, rest)],
            // Through `mod util;`.
            FILE_MODULE => {
                let kept = self.module.len() - usize::from(self.has_modules_beside);
                vec![under(&self.module[..kept], rest)]
            }
            "super" => {
                let above = written.iter().take_while(|segment| *segment == "super");
                let above = above.count();
                let kept = self.module.len().saturating_sub(above);
                vec![under(&self.module[..kept], &written[above..])]
            }
            "crate" => {
                let roots = self.crate_roots.iter();
                roots
                    .map(|kept| under(&self.module[..*kept], rest))
                    .collect()
            }
            _ if !rest.is_empty() || is_primitive(first) || first == GLOB => {
                vec![of_other_crate()]
            }
            // A name the file neither declares nor imports.
            _ => {
                let root = self.module.first().cloned();
                let unknown = [UNTOLD.to_string(), first.clone()];
                vec![root.into_iter().chain(unknown).collect()]
            }
        }
    }

    /// The path `written`, one of [`super::names`], anchored.
    fn named(&self, written: &str) -> String {
        let mut paths: Vec<String> = Vec::new();
        for path in written.split(OR).flat_map(|path| self.paths_of(path)) {
            let path = path.join("::");
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths.join(&OR.to_string())
    }

    /// The FQN of what the file declares as `path`, one of another module
    /// starting with a keyword (`super::Model::run`).
    fn fqn(&self, path: &str) -> String {
        let is_elsewhere = segments(path)
            .next()
            .is_some_and(|first| is_path_keyword(&first));
        let from_file = if is_elsewhere {
            path.to_string()
        } else {
            format!("self::{path}")
        };
        self.paths_of(&from_file)
            .pop()
            .map_or_else(String::new, |path| path.join("::"))
    }

    /// `<trait> for <type>`, or a trait alone, anchored.
    fn implementation(&self, written: &str) -> String {
        match written.split_once(" for ") {
            Some((implemented, self_type)) => {
                format!("{} for {}", self.named(implemented), self.named(self_type))
            }
            None => self.named(written),
        }
    }

    fn qualify(&self, intent: &mut ReferenceIntent) {
        match intent {
            ReferenceIntent::TypeReference { type_name, .. } => *type_name = self.named(type_name),
            ReferenceIntent::RustPathCall { path, .. } => *path = self.named(path),
            ReferenceIntent::RustMacroCall { macro_name, .. } => {
                *macro_name = self.named(macro_name);
            }
            ReferenceIntent::RustTypedCall { receiver_types, .. } => {
                for written in receiver_types {
                    *written = self.named(written);
                }
            }
            ReferenceIntent::PassedFunction { call } => self.qualify(call),
            _ => {}
        }
    }

    /// Completes `targets`, the modules the file at `file_path` has in other
    /// files, with where these are and with what the file is.
    fn place(&self, targets: &mut Vec<String>, file_path: &str) {
        let (directory, name) = file_path.rsplit_once('/').unwrap_or(("", file_path));
        let stem = name.strip_suffix(".rs").unwrap_or(name);
        let is_beside = self.has_modules_beside
            || self.target != MODULE
            || matches!(stem, "mod" | "lib" | "main");
        let around = [directory, if is_beside { "" } else { stem }];
        let around: String = around
            .iter()
            .filter(|segment| !segment.is_empty())
            .map(|segment| format!("{segment}/"))
            .collect();
        for module in &mut *targets {
            *module = format!("mod {around}{module}");
        }
        targets.push(format!("{} {}", self.target, self.module.join("::")));
        targets.sort();
    }

    /// Anchors the paths of what the file says for others.
    fn qualify_facts(&self, facts: &mut RustFileFacts, repo: Option<&RustRepo<'_>>) {
        for recorded in &mut facts.reexports {
            if let Some((name, target)) = recorded.split_once('=') {
                let target = match target.strip_prefix(FILE_MARK) {
                    Some(file) => Self::of(file, repo).module.join("::"),
                    None => self.named(target),
                };
                *recorded = format!("{}={target}", self.named(name));
            }
        }
        for recorded in &mut facts.trait_methods {
            if let Some((method, of)) = recorded.split_once('=') {
                let of = self.implementation(of);
                *recorded = format!("{}={of}", self.named(method));
            }
        }
        for recorded in &mut facts.ffi_names {
            if let Some((symbol, function)) = recorded.split_once('=') {
                *recorded = format!("{symbol}={}", self.named(function));
            }
        }
        facts.reexports.sort();
        facts.trait_methods.sort();
    }
}

/// Whether Cargo takes `file`, relative to its package, for the root of a
/// binary without the manifest telling so.
fn is_binary_root(file: &Path) -> bool {
    let segments: Vec<&str> = file.iter().filter_map(|name| name.to_str()).collect();
    matches!(
        segments.as_slice(),
        ["src", "main.rs"] | ["src", "bin", _] | ["src", "bin", _, "main.rs"]
    )
}

/// The module a file is, from the directory its crate starts in.
struct ModulePath {
    segments: Vec<String>,
    /// Whether the last one is the name of the file: neither `mod.rs` nor the
    /// root of a crate, which are the module of their directory.
    is_own: bool,
}

/// The module of `src/<file>`: `db::graph` for `db/graph.rs` and
/// `db/graph/mod.rs`, none for `lib.rs`.
fn module_path(file: &Path) -> ModulePath {
    let components = file.components().filter_map(|c| c.as_os_str().to_str());
    let mut segments: Vec<String> = components.map(str::to_string).collect();
    let name = segments.pop().unwrap_or_default();
    let stem = name.strip_suffix(".rs").unwrap_or(&name);
    let is_own = !matches!(stem, "mod" | "lib" | "main");
    segments.extend(is_own.then(|| stem.to_string()));
    ModulePath { segments, is_own }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(crate_name: Option<&str>, file: &str) -> Anchor {
        let tmp = tempfile::tempdir().expect("tempdir");
        if let Some(name) = crate_name {
            let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
            std::fs::write(tmp.path().join("Cargo.toml"), manifest).expect("write");
        }
        let crates = CrateDiscovery::discover(tmp.path());
        let repo = RustRepo {
            root: tmp.path(),
            crates: &crates,
        };
        Anchor::of(file, Some(&repo))
    }

    /// What each file calls its own, its modules and those of its crate.
    #[test]
    fn a_path_is_anchored_by_the_file_writing_it() {
        for (file, own, declared, parent, of_crate) in [
            ("src/lib.rs", "qa::X", "qa::util::X", "X", "qa::X"),
            (
                "src/db/graph.rs",
                "qa::db::graph::X",
                "qa::db::graph::util::X",
                "qa::db::X",
                "qa::X",
            ),
            (
                "src/db/mod.rs",
                "qa::db::X",
                "qa::db::util::X",
                "qa::X",
                "qa::X",
            ),
            // The root of a binary: its modules are beside it.
            (
                "src/bin/tool.rs",
                "qa::bin::tool::X",
                "qa::bin::util::X",
                "qa::bin::X",
                "qa::bin::tool::X|qa::bin::X|qa::X",
            ),
            (
                "src/bin/tool/main.rs",
                "qa::bin::tool::X",
                "qa::bin::tool::util::X",
                "qa::bin::X",
                "qa::bin::tool::X|qa::bin::X|qa::X",
            ),
            (
                "tests/it.rs",
                "__fixture::tests::it::X",
                "__fixture::tests::util::X",
                "__fixture::tests::X",
                "__fixture::tests::it::X|__fixture::tests::X|__fixture::X",
            ),
            (
                "tests/common/mod.rs",
                "__fixture::tests::common::X",
                "__fixture::tests::common::util::X",
                "__fixture::tests::X",
                "__fixture::tests::common::X|__fixture::tests::X|__fixture::X",
            ),
            (
                "tests/common/deep.rs",
                "__fixture::tests::common::deep::X",
                "__fixture::tests::common::deep::util::X",
                "__fixture::tests::common::X",
                "__fixture::tests::common::deep::X|__fixture::tests::common::X\
                 |__fixture::tests::X|__fixture::X",
            ),
            (
                "build.rs",
                "__fixture::build::X",
                "__fixture::util::X",
                "__fixture::X",
                "__fixture::build::X|__fixture::X",
            ),
        ] {
            let anchor = anchor(Some("qa"), file);
            for (written, expected) in [
                ("self::X", own),
                ("mod;::util::X", declared),
                ("super::X", parent),
                ("crate::X", of_crate),
                ("coreb::X", "coreb::X"),
                ("str", "str"),
            ] {
                assert_eq!(anchor.named(written), expected, "{written} in {file}");
            }
            assert_eq!(anchor.fqn("X"), own, "{file}");
        }
        assert_eq!(
            anchor(None, "src/config.rs").fqn("Config"),
            "__loose::src::config::Config"
        );
    }

    #[test]
    fn a_name_the_file_does_not_tell_is_one_of_its_crate() {
        let anchor = anchor(Some("qa"), "src/db.rs");
        for (written, expected) in [
            ("Vec", "qa::?::Vec"),
            ("super::*::Disk", "qa::*::Disk"),
            (
                "crate::a::*::Disk|serde::*::Disk",
                "qa::a::*::Disk|serde::*::Disk",
            ),
            ("super::super::up::X", "up::X"),
        ] {
            assert_eq!(anchor.named(written), expected, "{written}");
        }
        assert_eq!(anchor.fqn("super::Model::run"), "qa::Model::run");
        assert_eq!(anchor.fqn("tests::Fake"), "qa::db::tests::Fake");
    }

    /// Issue #297: `qa::X` is of the library, and `crate::X` of the crate of the
    /// file, which may be a binary.
    #[test]
    fn a_path_by_the_name_of_the_library_is_marked() {
        for (file, written, expected) in [
            ("src/main.rs", "qa::store::X", "::qa::store::X"),
            ("src/main.rs", "crate::store::X", "qa::store::X"),
            ("src/main.rs", "::qa", "::qa"),
            ("src/main.rs", "qa::*::X|serde::X", "::qa::*::X|serde::X"),
            ("src/main.rs", "::serde", "serde"),
            ("tests/it.rs", "qa::store::X", "qa::store::X"),
        ] {
            let anchor = anchor(Some("qa"), file);
            assert_eq!(anchor.named(written), expected, "{written} in {file}");
        }
    }

    /// Without a repository, the paths start at the module of the file.
    #[test]
    fn without_a_repository_paths_start_at_the_file() {
        let anchor = Anchor::of("src/config.rs", None);
        for (written, expected) in [
            ("self::tests::Fake", "tests::Fake"),
            ("super::Model", "Model"),
            ("crate::beta::Config", "beta::Config"),
            ("Missing", "?::Missing"),
        ] {
            assert_eq!(anchor.named(written), expected, "{written}");
        }
        assert_eq!(anchor.fqn("Config::load"), "Config::load");
    }
}
