//! What a Rust path names in the index (`coreb::util::parse`), once the
//! parser anchored it at the crate it starts with (issues #150, #202).

use std::collections::{HashMap, HashSet};

/// The segment standing for the module a glob import brings a name from.
const GLOB_SEGMENT: &str = "::*::";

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
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Result",
    "Send",
    "Sized",
    "String",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Vec",
];

/// The paths a re-export is followed through at most: two modules bringing
/// each other in by a glob give names without end.
const MAX_FOLLOWED: usize = 64;

/// The separator of the segments of a Rust path, and of an FQN.
const SEPARATOR: &str = "::";

/// The crate a path starts with (`coreb` for `coreb::util::parse`).
pub(super) fn crate_of(path: &str) -> &str {
    path.split_once(SEPARATOR).map_or(path, |(first, _)| first)
}

/// The last segment of a path or an FQN.
pub(super) fn simple_name(path: &str) -> &str {
    path.rsplit(SEPARATOR).next().unwrap_or(path)
}

/// What the `pub use` declarations of the Rust files re-export
/// ([`crate::models::RustFileFacts::reexports`]).
#[derive(Debug, Default)]
pub(super) struct Reexports {
    /// Path → what it names.
    names: HashMap<String, Vec<String>>,
    /// Module → those it brings in the names of.
    globs: HashMap<String, Vec<String>>,
}

impl Reexports {
    pub(super) fn new<'a>(recorded: impl IntoIterator<Item = &'a String>) -> Self {
        let mut reexports = Self::default();
        for (path, target) in recorded.into_iter().filter_map(|r| r.split_once('=')) {
            let (found, path) = match path.strip_suffix("::*") {
                Some(module) => (&mut reexports.globs, module),
                None => (&mut reexports.names, path),
            };
            let targets = found.entry(path.to_string()).or_default();
            if !targets.iter().any(|known| known == target) {
                targets.push(target.to_string());
            }
        }
        reexports
    }

    /// `path`, then the paths it leads to, the nearest first:
    /// `qa::prelude::Store` → `qa::store::Store`, `qa::api::store::Store`
    /// with `pub use crate::store;` in `api`.
    pub(super) fn follow(&self, path: &str) -> Vec<String> {
        let mut found = vec![path.to_string()];
        let mut next = 0;
        while let Some(path) = found.get(next)
            && found.len() < MAX_FOLLOWED
        {
            for target in self.targets_of(path) {
                if !found.contains(&target) {
                    found.push(target);
                }
            }
            next += 1;
        }
        found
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

/// A path as a file writes it, anchored by the parser.
#[derive(Debug, Clone, Copy)]
pub(super) struct WrittenPath<'a> {
    pub(super) path: &'a str,
    pub(super) reexports: &'a Reexports,
    /// The crates of the index, named as paths name them.
    pub(super) crates: &'a HashSet<String>,
}

impl WrittenPath<'_> {
    /// The path without the segment of a glob import, and what it leads to.
    pub(super) fn followed(&self) -> Vec<String> {
        self.reexports
            .follow(&self.path.replace(GLOB_SEGMENT, SEPARATOR))
    }

    /// The declarations the path names among those `of_name` gives for a
    /// simple name, each with its FQN:
    ///
    /// 1. those of its FQN, or of one it leads to through re-exports;
    /// 2. else those of the crate it starts with, or of any other for one
    ///    re-exporting it ([`candidates`]). In `qa::model::*::Disk` a glob
    ///    import brings `Disk` from `qa::model`, which may re-export it.
    ///
    /// None for a path of a crate outside the index (`std::error::Error` is
    /// no `Error` of the repository), nor for a name of the prelude that no
    /// glob import of a module declaring it hides.
    pub(super) fn names<'t, T: Copy>(&self, of_name: impl Fn(&str) -> Vec<(T, &'t str)>) -> Vec<T> {
        let followed = self.followed();
        for path in &followed {
            let exact: Vec<T> = of_name(simple_name(path))
                .into_iter()
                .filter(|(_, fqn)| fqn == path)
                .map(|(entity, _)| entity)
                .collect();
            if !exact.is_empty() {
                return exact;
            }
        }
        let path = followed[0].as_str();
        let from_glob = self.path.contains(GLOB_SEGMENT);
        if from_glob && PRELUDE.contains(&simple_name(path)) {
            return Vec::new();
        }
        let crate_name = crate_of(path);
        // The synthetic crates of the files outside `src/`.
        let is_indexed = crate_name.starts_with("__") || self.crates.contains(crate_name);
        candidates(path, &of_name(simple_name(path)), from_glob || is_indexed)
    }
}

/// The entities `path` may name among `named`, those called as its last
/// segment, each with its FQN (`""` when unknown):
///
/// 1. those of that FQN;
/// 2. else those of the crate it starts with, a module of which re-exports
///    them;
/// 3. else all of them when `anywhere`, a crate re-exporting another's, and
///    otherwise those whose FQN ends with the path, whose first segment a
///    glob import brought in.
pub(super) fn candidates<T: Copy>(path: &str, named: &[(T, &str)], anywhere: bool) -> Vec<T> {
    let crate_prefix = format!("{}{SEPARATOR}", crate_of(path));
    let suffix = format!("{SEPARATOR}{path}");
    let accepted = |accepts: &dyn Fn(&str) -> bool| -> Vec<T> {
        named
            .iter()
            .filter(|(_, fqn)| accepts(fqn))
            .map(|(entity, _)| *entity)
            .collect()
    };
    [
        accepted(&|fqn| fqn == path),
        accepted(&|fqn| fqn.starts_with(&crate_prefix)),
        accepted(&|fqn| anywhere || fqn.ends_with(&suffix)),
    ]
    .into_iter()
    .find(|found| !found.is_empty())
    .unwrap_or_default()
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
            ("lib::Store", vec!["lib::Store"]),
        ] {
            let followed = reexports.follow(path);
            assert!(
                expected
                    .iter()
                    .all(|path| followed.iter().any(|f| f == path)),
                "{path}: {followed:?}"
            );
        }
        // Through the root of the crate, then the prelude.
        let followed = reexports.follow("qa::Shop");
        assert!(followed.iter().any(|path| path == "qa::store::Store"));
        // Two modules bringing each other in.
        assert!(reexports.follow("qa::a::Missing").len() <= MAX_FOLLOWED + 2);
    }

    #[test]
    fn a_written_path_names_the_types_of_its_module() {
        let fqns = [
            "qa::store::Store",
            "qa::other::Store",
            "qa::list::Vec",
            "qa::pcm::Pcm",
        ];
        let reexports = Reexports::new(&["qa::prelude::Store=qa::store::Store".to_string()]);
        let crates = HashSet::from(["qa".to_string()]);
        for (path, expected) in [
            ("qa::prelude::Store", vec![fqns[0]]),
            ("qa::prelude::*::Store", vec![fqns[0]]),
            ("qa::missing::Store", vec![fqns[0], fqns[1]]),
            // The prelude's, unless the glob import brings another.
            ("qa::calls::*::Vec", vec![]),
            ("qa::list::*::Vec", vec![fqns[2]]),
            ("qa::calls::*::Pcm", vec![fqns[3]]),
            ("std::pcm::Pcm", vec![]),
        ] {
            let written = WrittenPath {
                path,
                reexports: &reexports,
                crates: &crates,
            };
            let named = written.names(|name| {
                fqns.iter()
                    .filter(|fqn| simple_name(fqn) == name)
                    .map(|fqn| (*fqn, *fqn))
                    .collect()
            });
            assert_eq!(named, expected, "{path}");
        }
    }

    #[test]
    fn a_path_names_the_nearest_declarations() {
        let fqns = [
            "coreb::util::parse",
            "coreb::text::parse",
            "corec::util::parse",
            "corec::json::util::parse",
        ];
        let named: Vec<(&str, &str)> = fqns.iter().map(|fqn| (*fqn, *fqn)).collect();
        for (path, anywhere, expected) in [
            ("coreb::util::parse", false, &fqns[..1]),
            // Re-exported at the root of the crate.
            ("coreb::parse", false, &fqns[..2]),
            ("util::parse", false, &[fqns[0], fqns[2], fqns[3]]),
            ("json::util::parse", false, &fqns[3..]),
            ("serde_yaml::parse", false, &[]),
            ("til::parse", false, &[]),
            // The facade crate `core` re-exports what the others declare.
            ("core::parse", true, &fqns[..]),
        ] {
            assert_eq!(candidates(path, &named, anywhere), expected, "{path}");
        }
        assert_eq!(crate_of("coreb::util::parse"), "coreb");
        assert_eq!(crate_of("parse"), "parse");
    }
}
