//! What a name written in a Rust file denotes, as far as the file tells.
//!
//! The answer is a path: from the file (`self::tests::Cache`,
//! `super::Model`), from a module it declares in another one
//! (`mod;::util::Cache`), from its crate (`crate::store::Store`) or from
//! another one (`std::fmt::Error`), which [`super::fqn`] anchors. A name the
//! file neither declares nor imports is left as it is written; one a glob
//! import may bring is given as one of its module, `super::*::Disk`. When
//! several may, or a longer path starts with such a name, the paths are
//! separated by [`OR`].

use super::items::{Item, Items, Scope};
use super::uses::{GLOB, is_path_keyword};

/// What separates the paths a name may stand for: it is that of the first one
/// naming something.
pub(crate) const OR: char = '|';

/// The crates whose names no module of the index brings in.
pub(super) const STD_CRATES: &[&str] = &["std", "core", "alloc"];

/// The `use` a path is followed through at most, two of them leading to each
/// other.
const MAX_FOLLOWED: usize = 16;

/// What a name is looked up as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Space {
    Type,
    /// A function, or a type called as one: `Config(1)`.
    Function,
    /// What a longer path starts with: a module or a type.
    Scope,
}

/// The paths a name may stand for, the nearest first.
#[derive(Debug, Default)]
struct Denoted {
    paths: Vec<Vec<String>>,
    /// Whether the file tells the last one, the others being those of glob
    /// imports nearer than it.
    is_told: bool,
}

/// A name looked for from scope to scope.
struct Search<'n> {
    name: &'n str,
    space: Space,
    /// The scope of the code naming it.
    from: usize,
    /// What the glob imports read may bring from other files.
    found: Denoted,
    /// The scopes already looked in.
    read: Vec<usize>,
}

impl Denoted {
    fn written(&self, items: &Items) -> String {
        let paths: Vec<String> = self.paths.iter().map(|path| items.written(path)).collect();
        paths.join(&OR.to_string())
    }
}

/// `Pcm`, `Self`, `T`, neither a function (`new`) nor a constant (`MAX_LEN`).
pub(super) fn is_type_name(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
        && (name.len() == 1 || name.contains(|c: char| c.is_lowercase()))
}

/// The path of the enum when `path` names one of its variants
/// (`Kind::Open`), else `path`.
pub(super) fn without_variant(path: &[String]) -> &[String] {
    match path {
        [owner @ .., variant]
            if owner.last().is_some_and(|name| is_type_name(name)) && is_type_name(variant) =>
        {
            owner
        }
        _ => path,
    }
}

impl Scope {
    /// Whether it declares `name`, for code of another module than those in
    /// it when `is_outside`.
    fn declares(&self, name: &str, space: Space, items: &Items, is_outside: bool) -> bool {
        let is_seen = |item: &usize| !is_outside || !items.declared[*item].is_private;
        let is_type = self.types.get(name).is_some_and(is_seen);
        match space {
            Space::Type => is_type,
            Space::Function => {
                is_type
                    || self.functions.get(name).is_some_and(is_seen)
                    || self.foreign.contains(name)
            }
            Space::Scope => is_type || self.modules.get(name).is_some_and(is_seen),
        }
    }
}

impl Items {
    /// The path of the type or trait written as `written` in `scope`.
    pub(super) fn type_named(&self, written: &[String], scope: usize) -> String {
        self.named(written, scope, Space::Type).written(self)
    }

    /// The path of the function called as `written` in `scope`, `None` when
    /// the file does not tell where it comes from.
    pub(super) fn function_named(&self, written: &[String], scope: usize) -> Option<String> {
        let named = self.named(written, scope, Space::Function);
        (written.len() > 1 || named.is_told || named.paths != [written])
            .then(|| named.written(self))
    }

    /// The path of the macro invoked as `written` in `scope`. One the file
    /// declares is seen from the modules below it too, and one another file
    /// does, from those after it: a glob import never tells it is not that.
    pub(super) fn macro_named(&self, written: &[String], scope: usize) -> String {
        let [name] = written else {
            return self.named(written, scope, Space::Scope).written(self);
        };
        if let Some(declared) = self.macros.get(name) {
            let mut declared: Vec<&Item> =
                declared.iter().map(|item| &self.declared[*item]).collect();
            // The one of the innermost scope around, else the last one.
            declared.reverse();
            let mut around = self.around(scope);
            let nearest = around.find_map(|scope| declared.iter().find(|i| i.scope == scope));
            return self.written(&self.path_of(nearest.unwrap_or(&declared[0])));
        }
        let mut named = self.named(written, scope, Space::Type);
        if !named.is_told && named.paths != [written] {
            named.paths.push(written.to_vec());
        }
        named.written(self)
    }

    /// Where the type `written` in `scope`, that of an `impl` block, is
    /// declared in the crate: in the module of the block or in another,
    /// `use super::Model; impl Model` (issue #91), `impl super::Model` or,
    /// through a glob import, `use super::*; impl Model` (issue #107). With
    /// several of those, that of `super` is taken, the usual way to split an
    /// `impl`. `None` for a type of another crate or that nothing tells.
    pub(super) fn type_of_crate(&self, written: &[String], scope: usize) -> Option<Vec<String>> {
        let is_of_crate =
            |path: &Vec<String>| path.first().is_some_and(|first| is_path_keyword(first));
        let mut named = self.named(written, scope, Space::Type);
        if named.is_told {
            return named.paths.pop().filter(is_of_crate);
        }
        let of_globs: Vec<Vec<String>> = named
            .paths
            .into_iter()
            .filter(|path| written.len() == 1 && is_of_crate(path))
            .map(|path| path.into_iter().filter(|s| s != GLOB).collect())
            .collect();
        if let [only] = of_globs.as_slice() {
            return Some(only.clone());
        }
        let of_super = self.path_from_module(&["super".to_string()], scope);
        of_globs.into_iter().find(|path| {
            path.split_last()
                .is_some_and(|(_, module)| module == of_super)
        })
    }

    /// The scopes whose names a `use` of the scope `place` may start with:
    /// those it sees, and the modules of the file they bring in the names of
    /// (`use super::*;`).
    fn reached_from(&self, place: usize) -> Vec<usize> {
        let mut reached: Vec<usize> = self.seen_from(place).collect();
        let mut read = 0;
        while let Some(scope) = reached.get(read).copied() {
            read += 1;
            for glob in &self.scopes[scope].globs {
                let is_of_crate = glob
                    .path
                    .first()
                    .is_some_and(|first| is_path_keyword(first));
                let module = is_of_crate.then(|| self.path_from_module(&glob.path, scope));
                let module = module.and_then(|path| self.module_at(&path));
                reached.extend(module.filter(|module| !reached.contains(module)));
            }
        }
        reached
    }

    /// The path of what the scope `place` declares as `name`.
    pub(super) fn member_of(&self, place: usize, name: &str) -> Vec<String> {
        let mut path = self.scopes[place].path.clone();
        path.push(name.to_string());
        path
    }

    fn named(&self, written: &[String], scope: usize, space: Space) -> Denoted {
        let Some((first, rest)) = written.split_first() else {
            return Denoted::default();
        };
        if is_path_keyword(first) {
            return Denoted {
                paths: vec![self.path_from_module(written, scope)],
                is_told: true,
            };
        }
        let space = if rest.is_empty() { space } else { Space::Scope };
        let mut found = self.look_up(first, scope, space);
        for path in &mut found.paths {
            path.extend_from_slice(rest);
        }
        // The name of a crate, or one of the prelude or of a macro.
        if !found.is_told && (found.paths.is_empty() || !rest.is_empty()) {
            found.paths.push(written.to_vec());
        }
        found
    }

    fn look_up(&self, name: &str, scope: usize, space: Space) -> Denoted {
        let mut search = Search {
            name,
            space,
            from: scope,
            found: Denoted::default(),
            read: Vec::new(),
        };
        let mut places = self.seen_from(scope);
        let told = places.find_map(|place| self.told_by(place, &mut search));
        let mut found = search.found;
        found.is_told = told.is_some();
        found.paths.extend(told);
        if space == Space::Scope && STD_CRATES.contains(&name) && !found.is_told {
            found.paths.clear();
        }
        found
    }

    /// What the scope `place` declares or imports as the name looked for.
    fn told_by(&self, place: usize, search: &mut Search<'_>) -> Option<Vec<String>> {
        if search.read.contains(&place) {
            return None;
        }
        search.read.push(place);
        let name = search.name;
        let scope = &self.scopes[place];
        let is_outside = !self.around(search.from).any(|scope| scope == place);
        if scope.declares(name, search.space, self, is_outside) {
            return Some(self.member_of(place, name));
        }
        if let Some(binding) = scope.bindings.get(name)
            && (binding.is_reexport || !is_outside)
        {
            return Some(self.imported(&binding.path, place));
        }
        for glob in &scope.globs {
            if is_outside && !glob.is_reexport {
                continue;
            }
            let mut module = self.imported(&glob.path, place);
            if let Some(inner) = self.module_at(&module) {
                let told = self.told_by(inner, search);
                if told.is_some() {
                    return told;
                }
            } else {
                module.extend([GLOB.to_string(), name.to_string()]);
                let paths = &mut search.found.paths;
                if !paths.contains(&module) {
                    paths.push(module);
                }
            }
        }
        None
    }

    /// The path a `use` of the scope `place` names, whose first segment is
    /// that of a crate unless the scope sees a module, a type or another `use`
    /// of that name.
    pub(super) fn imported(&self, written: &[String], place: usize) -> Vec<String> {
        let mut path = written.to_vec();
        for _ in 0..MAX_FOLLOWED {
            let Some((first, rest)) = path.split_first() else {
                break;
            };
            if is_path_keyword(first) {
                return self.path_from_module(&path, place);
            }
            let reached = self.reached_from(place);
            let scopes = || reached.iter().copied();
            if let Some(declaring) = scopes().find(|scope| {
                let scope = &self.scopes[*scope];
                scope.declares(first, Space::Scope, self, false)
            }) {
                let mut found = self.member_of(declaring, first);
                found.extend_from_slice(rest);
                return found;
            }
            // `use cfg::cfg;` binds the name its own path starts with.
            let binding = scopes()
                .filter_map(|scope| self.scopes[scope].bindings.get(first))
                .find(|binding| binding.path != path && binding.path != [first.as_str()]);
            let Some(binding) = binding else {
                break;
            };
            path = binding.path.iter().chain(rest).cloned().collect();
        }
        // `pub(crate) use check;` of a `macro_rules! check` before it.
        let of_macro = match path.as_slice() {
            [name] => self.macros.get(name).and_then(|declared| declared.last()),
            _ => None,
        };
        of_macro.map_or(path, |item| self.path_of(&self.declared[*item]))
    }

    /// The path `written` from `crate`, `self` or `super` in `scope`.
    fn path_from_module(&self, written: &[String], scope: usize) -> Vec<String> {
        let mut path = self.scopes[self.module_of(scope)].path.clone();
        for segment in written {
            match segment.as_str() {
                "self" => {}
                "crate" | "$crate" => path = vec!["crate".to_string()],
                // Above the module of the file.
                "super" if path == ["self"] => path = vec!["super".to_string()],
                "super" if path.last().is_some_and(|last| last != "super") => {
                    path.pop();
                }
                _ => path.push(segment.clone()),
            }
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::super::items::FILE;
    use super::super::uses::segments;
    use super::*;

    fn items(source: &str) -> Items {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("rust grammar");
        let tree = parser.parse(source, None).expect("parse");
        Items::of(tree.root_node(), source.as_bytes())
    }

    /// The scope at `path`, from the file.
    fn scope_at(items: &Items, path: &str) -> usize {
        let path: Vec<String> = segments("self").chain(segments(path)).collect();
        let found = items.scopes.iter().position(|scope| scope.path == path);
        found.unwrap_or_else(|| panic!("no scope {path:?}"))
    }

    const FILE_SOURCE: &str = "\
use crate::store::{Store, load as open, disk};
use std::fmt;
use cfg::cfg;
use disk::Sector;
mod local;
extern \"C\" { fn c_add(); }
struct Mine;
struct Pair(u8, u8);
fn helper() {}
mod tests {
    use super::*;
    use super::super::Outer;
    struct Fake;
    fn run() {
        use crate::late::Late;
        use crate::prelude::*;
        struct Inner;
        fn nested() {}
    }
}
mod other {
    pub use crate::deep::Deep;
    use crate::hidden::Hidden;
    pub struct Seen;
    struct Unseen;
}
mod reader {
    use super::other::*;
}
mod globs {
    use crate::a::*;
    use Shape::*;
    use super::*;
    use serde::*;
}
enum Shape { Circle }
mod up { mod inner { fn f() {} } }
";

    #[test]
    fn a_type_is_named_by_what_its_scope_sees() {
        let items = items(FILE_SOURCE);
        for (scope, written, expected) in [
            ("", "Mine", "self::Mine"),
            ("", "Store", "crate::store::Store"),
            ("", "fmt::Error", "std::fmt::Error"),
            ("", "cfg::Config", "cfg::cfg::Config"),
            ("", "Sector", "crate::store::disk::Sector"),
            ("", "local::Inner", "mod;::local::Inner"),
            ("", "super::Up", "super::Up"),
            ("", "crate::beta::Config", "crate::beta::Config"),
            ("", "serde::Value", "serde::Value"),
            // Nothing tells.
            ("", "Missing", "Missing"),
            ("", "Fake", "Fake"),
            ("tests", "Fake", "self::tests::Fake"),
            ("tests", "self::Fake", "self::tests::Fake"),
            ("tests", "super::Mine", "self::Mine"),
            ("tests", "super::super::Up", "super::Up"),
            ("tests", "Outer", "super::Outer"),
            // Through `use super::*;`, what the file imports for itself too.
            ("tests", "Mine", "self::Mine"),
            ("tests", "Store", "crate::store::Store"),
            ("tests", "Missing", "Missing"),
            ("tests::run", "Late", "crate::late::Late"),
            ("tests::run", "Inner", "self::tests::run::Inner"),
            ("tests::run", "Mine", "crate::prelude::*::Mine|self::Mine"),
            ("tests::run", "Missing", "crate::prelude::*::Missing"),
            (
                "tests::run",
                "missing::Type",
                "crate::prelude::*::missing::Type|missing::Type",
            ),
            ("tests::run", "std::fmt::Error", "std::fmt::Error"),
            // A module gives others what is `pub` alone.
            ("reader", "Seen", "self::other::Seen"),
            ("reader", "Deep", "crate::deep::Deep"),
            ("reader", "Unseen", "Unseen"),
            ("reader", "Hidden", "Hidden"),
            // The variants of an enum, declared by no type of their own.
            (
                "globs",
                "Missing",
                "crate::a::*::Missing|self::Shape::*::Missing|serde::*::Missing",
            ),
            ("up::inner", "super::super::Mine", "self::Mine"),
            ("up::inner", "super::super::super::Top", "super::Top"),
            (
                "up::inner",
                "super::super::super::super::Top",
                "super::super::Top",
            ),
        ] {
            let path: Vec<String> = segments(written).collect();
            let found = items.type_named(&path, scope_at(&items, scope));
            assert_eq!(found, expected, "{written} in `{scope}`");
        }
    }

    #[test]
    fn a_function_is_named_by_what_its_scope_sees() {
        let items = items(FILE_SOURCE);
        for (scope, written, expected) in [
            ("", "helper", Some("self::helper")),
            ("", "open", Some("crate::store::load")),
            ("", "c_add", Some("self::c_add")),
            ("", "Pair", Some("self::Pair")),
            ("", "disk::read", Some("crate::store::disk::read")),
            ("", "coreb::util::parse", Some("coreb::util::parse")),
            ("", "nested", None),
            ("", "missing", None),
            ("tests", "helper", Some("self::helper")),
            ("tests::run", "nested", Some("self::tests::run::nested")),
            (
                "tests::run",
                "helper",
                Some("crate::prelude::*::helper|self::helper"),
            ),
            ("tests::run", "missing", Some("crate::prelude::*::missing")),
        ] {
            let path: Vec<String> = segments(written).collect();
            let found = items.function_named(&path, scope_at(&items, scope));
            assert_eq!(found.as_deref(), expected, "{written} in `{scope}`");
        }
    }

    #[test]
    fn a_macro_is_seen_from_the_modules_below_it() {
        let source = "\
use qa_log::info;
macro_rules! note { () => {} }
mod inner {
    macro_rules! deep { () => {} }
    fn run() {}
}
mod globs { use proptest::*; }
";
        let items = items(source);
        let run = scope_at(&items, "inner::run");
        let globs = scope_at(&items, "globs");
        for (scope, written, expected) in [
            (run, "note", "self::note"),
            (run, "deep", "self::inner::deep"),
            (FILE, "deep", "self::inner::deep"),
            (FILE, "info", "qa_log::info"),
            (FILE, "log::warn", "log::warn"),
            (FILE, "crate::warn", "crate::warn"),
            (FILE, "$crate::warn", "crate::warn"),
            (FILE, "vec", "vec"),
            (globs, "vec", "proptest::*::vec|vec"),
        ] {
            let path: Vec<String> = segments(written).collect();
            assert_eq!(items.macro_named(&path, scope), expected, "{written}");
        }
    }

    /// Two modules bringing each other in, and two `use` leading to each
    /// other.
    #[test]
    fn a_circle_of_imports_has_an_end() {
        let source = "\
use a::*;
use b::c as d;
use d::e as b;
mod a { pub use super::*; }
";
        let items = items(source);
        let missing = ["Missing".to_string()];
        assert_eq!(items.type_named(&missing, FILE), "Missing");
        let circle = items.type_named(&["b".to_string()], FILE);
        assert!(!circle.is_empty());
    }
}
