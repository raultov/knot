//! What a Rust path names in the index (`coreb::util::parse`), once the
//! parser anchored it at the crate it starts with (issues #150, #202).

use std::collections::{HashMap, HashSet};

use super::rust_targets::{is_of_binary, package_of, within_package};
use crate::pipeline::parser::languages::rust::{GLOB, OR, UNTOLD, USED_AS};

/// The std names every module has without importing them.
const PRELUDE: &[&str] = &[
    "AsMut",
    "AsRef",
    "Box",
    "Clone",
    "Copy",
    "Default",
    "DoubleEndedIterator",
    "Drop",
    "Eq",
    "Err",
    "ExactSizeIterator",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "FromIterator",
    "Future",
    "Into",
    "IntoFuture",
    "IntoIterator",
    "Iterator",
    "None",
    "Ok",
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Result",
    "Send",
    "Sized",
    "Some",
    "String",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Vec",
    "align_of",
    "align_of_val",
    "drop",
    "size_of",
    "size_of_val",
];

/// The paths a re-export is followed through at most: two modules bringing
/// each other in by a glob give names without end.
const MAX_FOLLOWED: usize = 64;

/// The separator of the segments of a Rust path, and of an FQN.
const SEPARATOR: &str = "::";

/// The crate a path starts with (`coreb` for `coreb::util::parse`).
pub(crate) fn crate_of(path: &str) -> &str {
    path.split_once(SEPARATOR).map_or(path, |(first, _)| first)
}

/// The last segment of a path or an FQN.
pub(crate) fn simple_name(path: &str) -> &str {
    path.rsplit(SEPARATOR).next().unwrap_or(path)
}

/// The names the Rust files give to what others declare
/// ([`crate::models::RustFileFacts::reexports`]).
#[derive(Debug, Default)]
pub(crate) struct Reexports {
    /// Path → what it names.
    names: HashMap<String, Vec<String>>,
    /// Module → those it brings in the names of.
    globs: HashMap<String, Vec<String>>,
    /// Type → the types its values are used as: the one an alias names, the
    /// target of `Deref`, the supertraits of a trait.
    used_as: HashMap<String, Vec<String>>,
}

impl Reexports {
    pub(crate) fn new<'a>(recorded: impl IntoIterator<Item = &'a String>) -> Self {
        let mut reexports = Self::default();
        for (paths, targets) in recorded.into_iter().filter_map(|r| r.split_once('=')) {
            for path in paths.split(OR) {
                let is_glob = path.strip_suffix("::*");
                let (found, path) = match (path.strip_suffix(USED_AS), is_glob) {
                    // Its target is a written path, looked for as any other.
                    (Some(of_type), _) => {
                        let known = reexports.used_as.entry(of_type.to_string());
                        known.or_default().push(targets.to_string());
                        continue;
                    }
                    (_, Some(module)) => (&mut reexports.globs, module),
                    _ => (&mut reexports.names, path),
                };
                let known = found.entry(path.to_string()).or_default();
                for target in targets.split(OR) {
                    if !known.iter().any(|known| known == target) {
                        known.push(target.to_string());
                    }
                }
            }
        }
        reexports
    }

    /// Whether a file gives `path` to what another path names, one of its own
    /// module included: `#[macro_export]`, `pub(crate) use check;`.
    pub(super) fn gives(&self, path: &str) -> bool {
        self.names.contains_key(path)
    }

    /// Whether the crate `name` has what is declared as `fqn`: its own, or in
    /// a module it shares with the library of its package.
    fn has(&self, name: &str, fqn: &str) -> bool {
        let (declaring, path) = fqn.split_at(crate_of(fqn).len());
        let is_shared = |end: usize| {
            let module = self.names.get(&format!("{name}{}", &path[..end]));
            let shared = format!("{declaring}{}", &path[..end]);
            module.is_some_and(|targets| targets.contains(&shared))
        };
        let mut ends = path.match_indices(SEPARATOR).map(|(end, _)| end);
        declaring == name || is_of_binary(name) && ends.any(is_shared)
    }

    /// The paths of the types the values of the type `path` are used as.
    pub(super) fn used_as(&self, path: &str) -> &[String] {
        self.used_as.get(path).map_or(&[], Vec::as_slice)
    }

    /// Each type of [`Reexports::used_as`], as its file names it.
    pub(super) fn types_used_as_others(&self) -> impl Iterator<Item = (&String, &Vec<String>)> {
        self.used_as.iter()
    }

    /// `path`, then the paths it leads to, the nearest first:
    /// `qa::prelude::Store` → `qa::store::Store`, `qa::api::store::Store`
    /// with `pub use crate::store;` in `api`.
    pub(super) fn follow(&self, path: &str) -> Followed<'_> {
        Followed {
            reexports: self,
            found: vec![path.to_string()],
            given: 0,
            read: 0,
        }
    }

    /// The paths `path` or one of the modules it goes through re-exports.
    fn targets_of(&self, path: &str) -> Vec<String> {
        let ends = path.match_indices(SEPARATOR).map(|(end, _)| end);
        let mut targets = Vec::new();
        for end in std::iter::once(path.len()).chain(ends.collect::<Vec<_>>().into_iter().rev()) {
            let (prefix, rest) = path.split_at(end);
            let globs = self.globs.get(prefix).filter(|_| !rest.is_empty());
            targets.extend(
                [self.names.get(prefix), globs]
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|target| format!("{target}{rest}")),
            );
        }
        targets
    }
}

/// The paths one leads to, looked for as they are asked for.
pub(super) struct Followed<'a> {
    reexports: &'a Reexports,
    found: Vec<String>,
    /// How many of `found` were given, and how many were followed.
    given: usize,
    read: usize,
}

impl Iterator for Followed<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        while self.given == self.found.len() {
            if self.found.len() >= MAX_FOLLOWED {
                return None;
            }
            let targets = self.reexports.targets_of(self.found.get(self.read)?);
            self.read += 1;
            for target in targets {
                if !self.found.contains(&target) {
                    self.found.push(target);
                }
            }
        }
        self.given += 1;
        self.found.get(self.given - 1).cloned()
    }
}

/// A path as a file writes it, anchored by the parser: the FQN of what it
/// names, or those it may have, the likeliest first
/// ([`crate::models::ReferenceIntent::RustPathCall`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct WrittenPath<'a> {
    pub(crate) path: &'a str,
    pub(crate) reexports: &'a Reexports,
    /// The crates of the index, named as paths name them.
    pub(crate) crates: &'a HashSet<String>,
}

impl<'a> WrittenPath<'a> {
    fn alternatives(self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.path.split(OR)
    }

    /// Only the last path it may be, which its file tells or which stands for
    /// any one of the crate, the others being those of glob imports. Where that
    /// one may be in several crates of its package, it is in each of them.
    pub(super) fn last(self) -> Self {
        let last = self.alternatives().next_back().map(within_package);
        let is_other = |path: &&str| Some(within_package(path)) != last;
        let others = self.alternatives().take_while(is_other);
        let start: usize = others.map(|path| path.len() + OR.len_utf8()).sum();
        Self {
            path: &self.path[start..],
            ..self
        }
    }

    /// The paths it may be and those they lead to.
    pub(crate) fn followed(self) -> impl Iterator<Item = String> + 'a {
        let told = self.alternatives().filter(|path| !is_untold(path));
        told.flat_map(move |path| {
            let glob = format!("{SEPARATOR}{GLOB}{SEPARATOR}");
            self.reexports.follow(&path.replace(&glob, SEPARATOR))
        })
    }

    /// What it names: what `exact` gives for the first path that names
    /// something, its own or one it leads to through re-exports; else, for a
    /// path nothing leads to since a macro writes the declaration, the
    /// module or the re-export, the only one `of_name` gives the FQN of in
    /// its crate.
    ///
    /// None for a path of a crate outside the index (`std::error::Error` is
    /// no `Error` of the repository), nor for a name of the prelude that no
    /// module it comes from declares.
    pub(super) fn find<'n, T>(
        self,
        exact: impl Fn(&str) -> Option<T>,
        of_name: impl Fn(&str) -> Vec<&'n str>,
    ) -> Option<T> {
        self.exactly(&exact)
            .or_else(|| self.only_of_crate(exact, of_name))
    }

    /// The first step of [`WrittenPath::find`].
    pub(super) fn exactly<T>(self, exact: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.followed().find_map(|path| exact(&path))
    }

    /// The second step of [`WrittenPath::find`].
    pub(super) fn only_of_crate<'n, T>(
        self,
        exact: impl Fn(&str) -> Option<T>,
        of_name: impl Fn(&str) -> Vec<&'n str>,
    ) -> Option<T> {
        if !self.is_of_index() {
            return None;
        }
        let last = self.last();
        let name = simple_name(last.path);
        if PRELUDE.contains(&name) {
            return None;
        }
        // Those it may be in: a binary, and the library that a path or a glob
        // import of it may lead to.
        let of_package = self
            .alternatives()
            .filter(|path| package_of(path) == package_of(last.path));
        let crates: Vec<&str> = of_package.map(crate_of).collect();
        let mut named = of_name(name);
        named.retain(|fqn| crates.iter().any(|name| self.reexports.has(name, fqn)));
        let path = within_package(named.first()?);
        if named.iter().any(|fqn| within_package(fqn) != path) {
            return None;
        }
        // The one of the likeliest, when several have it.
        let mut of_crates = crates.iter().filter_map(|name| {
            let mut named = named.iter();
            named.find(|fqn| self.reexports.has(name, fqn))
        });
        exact(of_crates.next()?)
    }

    /// Whether all it may lead to is of the crates of the index: a name that
    /// may come from another one, or be a variant of an enum, is of none.
    pub(crate) fn is_of_index(self) -> bool {
        let is_of_index = |path: &str| {
            let crate_name = crate_of(path);
            let owner = path.rsplit(SEPARATOR).nth(1);
            let is_member = owner.is_some_and(|owner| owner.starts_with(char::is_uppercase));
            // The synthetic crates of the files outside `src/`.
            !is_member && (crate_name.starts_with("__") || self.crates.contains(crate_name))
        };
        self.followed().all(|path| is_of_index(&path)) && self.alternatives().all(is_of_index)
    }
}

/// Whether nothing tells where `path` leads (`qa::?::Vec`).
pub(super) fn is_untold(path: &str) -> bool {
    path.split(SEPARATOR).any(|segment| segment == UNTOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #219: a path is followed through the modules re-exporting it.
    #[test]
    fn reexports_are_followed_to_what_they_name() {
        let recorded = [
            "qa::prelude::Store=qa::store::Store",
            "qa::prelude::Shop=qa::store::Store",
            "qa::api::store=qa::store",
            "qa::*=qa::prelude",
            "qa::a::*=qa::b",
            "qa::b::*=qa::a",
            // The root of a test is that of a crate.
            "__fixture::tests::it::Cfg|__fixture::tests::Cfg=qa::a::Cfg|qa::b::Cfg",
            // No other name of the type.
            "qa::store::Disk::&=qa::store::Tape",
            "malformed",
        ]
        .map(str::to_string);
        let reexports = Reexports::new(&recorded);
        for (path, expected) in [
            ("qa::store::Store", vec!["qa::store::Store"]),
            (
                "qa::prelude::Shop",
                vec!["qa::prelude::Shop", "qa::store::Store"],
            ),
            (
                "qa::api::store::Store",
                vec!["qa::api::store::Store", "qa::store::Store"],
            ),
            (
                "__fixture::tests::Cfg",
                vec!["__fixture::tests::Cfg", "qa::a::Cfg", "qa::b::Cfg"],
            ),
            ("lib::Store", vec!["lib::Store"]),
        ] {
            let followed: Vec<String> = reexports.follow(path).collect();
            let mut found = followed.iter();
            assert!(
                expected.iter().all(|path| found.any(|f| f == path)),
                "{path}: {followed:?}"
            );
        }
        // Through the root of the crate, then the prelude.
        let mut followed = reexports.follow("qa::Shop");
        assert!(followed.any(|path| path == "qa::store::Store"));
        let mut followed = reexports.follow("qa::store::Disk::open");
        assert!(!followed.any(|path| path.contains("Tape")));
        // Two modules bringing each other in.
        assert!(reexports.follow("qa::a::Missing").count() <= MAX_FOLLOWED + 2);
    }

    /// Issue #297: in a file that a library and binaries share, the last path is
    /// one in each of these crates.
    #[test]
    fn the_last_path_is_one_in_each_crate_of_its_file() {
        let (reexports, crates) = (Reexports::default(), HashSet::new());
        for (path, expected) in [
            ("qa::a::X", "qa::a::X"),
            ("qa::a::X|qa::?::X", "qa::?::X"),
            ("serde::*::X|qa#1::?::X", "qa#1::?::X"),
            (
                "serde::*::X|qa::?::X|qa#1::?::X|qa#1+2::?::X",
                "qa::?::X|qa#1::?::X|qa#1+2::?::X",
            ),
            ("qa::X|qa#1::X", "qa::X|qa#1::X"),
            // In a binary, then in its library.
            (
                "qa#1::bin::X|qa#1::X|qa::bin::X|qa::X",
                "qa#1::X|qa::bin::X|qa::X",
            ),
        ] {
            let written = WrittenPath {
                path,
                reexports: &reexports,
                crates: &crates,
            };
            assert_eq!(written.last().path, expected, "{path}");
        }
    }

    #[test]
    fn a_written_path_names_the_types_of_its_module() {
        let fqns = [
            "qa::store::Store",
            "qa::other::Store",
            "qa::list::Vec",
            "qa::pcm::Pcm",
            "qb::ring::Ring",
            "qa::view::Open",
        ];
        let reexports = Reexports::new(&[
            "qa::prelude::Store=qa::store::Store".to_string(),
            "qa::prelude::Error=std::io::Error".to_string(),
        ]);
        let crates = HashSet::from(["qa".to_string(), "qb".to_string()]);
        for (path, expected) in [
            ("qa::prelude::Store", Some(fqns[0])),
            ("qa::prelude::*::Store", Some(fqns[0])),
            // The first one naming something.
            ("qa::pcm::*::Store|qa::other::Store", Some(fqns[1])),
            // Two of them in the crate.
            ("qa::missing::Store", None),
            ("qa::?::Store", None),
            // One: a macro declares the module, or its re-export.
            ("qa::calls::*::Pcm", Some(fqns[3])),
            ("qa::missing::Pcm", Some(fqns[3])),
            ("qa::?::Pcm", Some(fqns[3])),
            // The prelude's, unless a glob import brings another.
            ("qa::?::Vec", None),
            ("qa::calls::*::Vec", None),
            ("qa::list::*::Vec", Some(fqns[2])),
            // Of another crate, or that may be.
            ("std::pcm::Pcm", None),
            ("serde::*::Pcm|qa::?::Pcm", None),
            ("qa::prelude::Error", None),
            ("qa::?::Ring", None),
            // A variant.
            ("qa::pcm::Kind::*::Open", None),
        ] {
            let written = WrittenPath {
                path,
                reexports: &reexports,
                crates: &crates,
            };
            let exact = |path: &str| fqns.into_iter().find(|fqn| *fqn == path);
            let found = written.find(exact, |name| {
                fqns.into_iter()
                    .filter(|fqn| simple_name(fqn) == name)
                    .collect()
            });
            assert_eq!(found, expected, "{path}");
        }
        assert_eq!(crate_of("coreb::util::parse"), "coreb");
        assert_eq!(crate_of("parse"), "parse");
    }
}
