//! What a Rust path names in the index (`coreb::util::parse`), once the
//! parser anchored it at the crate it starts with (issues #150, #202).

/// The separator of the segments of a Rust path, and of an FQN.
const SEPARATOR: &str = "::";

/// The crate a path starts with (`coreb` for `coreb::util::parse`).
pub(super) fn crate_of(path: &str) -> &str {
    path.split_once(SEPARATOR).map_or(path, |(first, _)| first)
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
