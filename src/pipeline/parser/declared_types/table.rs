//! The declarations of each name of a file, found by position.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use super::items::ITEMS;
use super::{FILE, Root};

/// What the value of a name is read from, a name or a call to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Table {
    /// `repo`
    Names,
    /// `this.repo`
    Members,
    /// `open()`
    Functions,
    /// `this.open()`
    Methods,
}

/// The value `name` of `table` has at byte `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Read {
    pub table: Table,
    pub name: String,
    pub at: usize,
}

/// A value read from another: `r.getUsage()`, `useCopy().copy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Expression {
    pub root: Root,
    /// The names read from it, the last one first.
    pub path: Vec<String>,
    /// The byte it is at.
    pub at: usize,
}

/// What a declaration tells of the type of its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Told {
    /// Written beside the name: `repo: Repo`. That of a container is followed
    /// by the one of its items: `List[]Repo`.
    Written(String),
    /// Shown by the value the name is given: `repo = Repo()`.
    Shown(String),
    /// The type of another name: `this.repo = repo`.
    Copied(Read),
    /// What another value gives.
    Made(Expression),
    /// The object written at a byte: `{ open() {} }`.
    Object(usize),
    /// The name is given a value of a type the file does not tell.
    Unknown,
    /// The name is declared, and nothing said of its type: `repo = None`.
    Nothing,
}

impl Told {
    pub(crate) fn written(declared_type: Option<String>) -> Self {
        declared_type.map_or(Self::Unknown, Self::Written)
    }

    pub(super) fn shown(declared_type: Option<String>) -> Self {
        declared_type.map_or(Self::Unknown, Self::Shown)
    }

    /// What two declarations of one name in one scope tell together: the type
    /// written, else the one every value shows.
    fn with(self, other: Self) -> Self {
        let is_copy = |a: &Self, b: &Self| match (a, b) {
            (Self::Copied(a), Self::Copied(b)) => (a.table, &a.name) == (b.table, &b.name),
            _ => false,
        };
        match (self, other) {
            (told, Self::Nothing) | (Self::Nothing, told) => told,
            (a, b) if a == b || is_copy(&a, &b) => a,
            (object @ Self::Object(_), Self::Object(_)) => object,
            (Self::Written(_), Self::Written(_)) => Self::Unknown,
            (written @ Self::Written(_), _) | (_, written @ Self::Written(_)) => written,
            _ => Self::Unknown,
        }
    }
}

/// What a file says of a name where it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding<'a> {
    Typed(&'a str),
    /// Of the type of what it is a copy of.
    Copied(&'a Read),
    /// What another value gives.
    Made(&'a Expression),
    /// The object written at a byte.
    Object(usize),
    /// Declared, with no type the file tells.
    Untyped,
    /// Not declared in the file.
    Unbound,
}

#[derive(Debug, Clone)]
struct Declaration {
    told: Told,
    /// The bytes it is visible in.
    scope: Range<usize>,
    /// The innermost declaration of the same name around this one.
    around: Option<usize>,
}

impl Declaration {
    fn binding(&self) -> Binding<'_> {
        match &self.told {
            Told::Written(name) | Told::Shown(name) => Binding::Typed(name),
            Told::Copied(from) => Binding::Copied(from),
            Told::Made(made) => Binding::Made(made),
            Told::Object(at) => Binding::Object(*at),
            Told::Unknown | Told::Nothing => Binding::Untyped,
        }
    }
}

/// The declarations of a file, by name. The innermost one at a position is
/// found without reading the others: a generated file may declare one name
/// ten thousand times.
#[derive(Debug, Default, Clone)]
pub(super) struct Declarations {
    added: Vec<(String, Told, Range<usize>)>,
    by_name: HashMap<String, Vec<Declaration>>,
}

impl Declarations {
    pub(super) fn add(&mut self, name: impl Into<String>, told: Told, scope: Range<usize>) {
        let name = name.into();
        if name.is_empty() {
            return;
        }
        let (told, items) = match told {
            Told::Written(written) => {
                let (told, items) = of_container(&written);
                (Told::Written(told), items.map(Told::Written))
            }
            Told::Shown(shown) => {
                let (told, items) = of_container(&shown);
                (Told::Shown(told), items.map(Told::Shown))
            }
            told => (told, None),
        };
        if let Some(items) = items {
            self.add(format!("{name}{ITEMS}"), items, scope.clone());
        }
        self.added.push((name, told, scope));
    }

    /// The names declared in each scope, sorted.
    pub(super) fn by_scope(&self) -> Vec<(Range<usize>, Vec<&str>)> {
        let mut by_scope: BTreeMap<(usize, usize), Vec<&str>> = BTreeMap::new();
        for (name, declarations) in &self.by_name {
            for Declaration { scope, .. } in declarations {
                let names = by_scope.entry((scope.start, scope.end)).or_default();
                names.push(name);
            }
        }
        by_scope
            .into_iter()
            .map(|((start, end), mut names)| {
                names.sort_unstable();
                (start..end, names)
            })
            .collect()
    }

    /// Makes the declarations added searchable. Several of one name in one
    /// scope become one.
    pub(super) fn index(&mut self) {
        let mut by_name: HashMap<String, HashMap<(usize, usize), Told>> = HashMap::new();
        for (name, told, scope) in self.added.drain(..) {
            let scopes = by_name.entry(name).or_default();
            let known = scopes
                .remove(&(scope.start, scope.end))
                .unwrap_or(Told::Nothing);
            scopes.insert((scope.start, scope.end), known.with(told));
        }
        self.by_name = by_name
            .into_iter()
            .map(|(name, scopes)| (name, nested(scopes)))
            .collect();
    }

    fn innermost(&self, name: &str, at: usize) -> Option<&Declaration> {
        self.reaching(name, &(at..at + 1))
    }

    /// The innermost declaration of `name` visible in some of `bytes`, the
    /// last one of those beside each other.
    fn reaching(&self, name: &str, bytes: &Range<usize>) -> Option<&Declaration> {
        let declarations = self.by_name.get(name)?;
        let started = declarations.partition_point(|d| d.scope.start < bytes.end);
        let mut declaration = &declarations[started.checked_sub(1)?];
        while declaration.scope.end <= bytes.start {
            declaration = &declarations[declaration.around?];
        }
        Some(declaration)
    }

    /// What the innermost declaration of `name` visible at byte `at` tells.
    pub(super) fn at(&self, name: &str, at: usize) -> Binding<'_> {
        self.innermost(name, at)
            .map_or(Binding::Unbound, Declaration::binding)
    }

    /// What the declaration of `name` visible in some of `bytes` tells, and
    /// the bytes it is visible in.
    pub(super) fn within(
        &self,
        name: &str,
        bytes: &Range<usize>,
    ) -> Option<(Binding<'_>, &Range<usize>)> {
        let declaration = self.reaching(name, bytes)?;
        Some((declaration.binding(), &declaration.scope))
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(String::as_str)
    }

    /// Every declaration of `name`, and the bytes it is visible in.
    pub(super) fn declared(
        &self,
        name: &str,
    ) -> impl Iterator<Item = (Binding<'_>, &Range<usize>)> {
        let declarations = self.by_name.get(name).map_or(&[][..], Vec::as_slice);
        declarations
            .iter()
            .map(|declaration| (declaration.binding(), &declaration.scope))
    }

    /// The types told by the declarations of `name` visible in a part of
    /// `bytes` alone.
    pub(super) fn told_within(
        &self,
        name: &str,
        bytes: &Range<usize>,
    ) -> impl Iterator<Item = &str> {
        let declarations = self.by_name.get(name).map_or(&[][..], Vec::as_slice);
        let first = declarations.partition_point(|d| d.scope.start < bytes.start);
        let started = declarations[first..].iter();
        started
            .take_while(|declaration| declaration.scope.start < bytes.end)
            .filter_map(|declaration| match declaration.binding() {
                Binding::Typed(told) => Some(told),
                _ => None,
            })
    }

    /// Whether a value of a type that is not told, visible at byte `at`,
    /// hides what the file declares or imports as `name`.
    pub(super) fn hides_file_name(&self, name: &str, at: usize) -> bool {
        let is_of_file = |declaration: &Declaration| declaration.scope == FILE;
        let hidden = self.by_name.get(name).and_then(|named| named.first());
        hidden.is_some_and(is_of_file)
            && self.innermost(name, at).is_some_and(|declaration| {
                !is_of_file(declaration)
                    && matches!(
                        declaration.told,
                        Told::Unknown | Told::Copied(_) | Told::Made(_)
                    )
            })
    }

    /// The scope of the innermost declaration of `name` visible at byte `at`.
    pub(super) fn scope_at(&self, name: &str, at: usize) -> Option<&Range<usize>> {
        self.innermost(name, at)
            .map(|declaration| &declaration.scope)
    }
}

/// The type of a container, and that of its items: `List`, `Repo` for
/// `List[]Repo`.
fn of_container(told: &str) -> (String, Option<String>) {
    match told.split_once(ITEMS) {
        Some((container, items)) => (container.to_string(), Some(items.to_string())),
        None => (told.to_string(), None),
    }
}

/// The declarations of one name, by the start of their scope, each knowing
/// the one around it. Scopes are those of a syntax tree: two of them are
/// nested or apart.
fn nested(scopes: HashMap<(usize, usize), Told>) -> Vec<Declaration> {
    let mut scopes: Vec<((usize, usize), Told)> = scopes.into_iter().collect();
    scopes.sort_unstable_by_key(|((start, end), _)| (*start, Reverse(*end)));
    let mut declarations: Vec<Declaration> = Vec::with_capacity(scopes.len());
    let mut open: Vec<usize> = Vec::new();
    for ((start, end), told) in scopes {
        while open
            .last()
            .is_some_and(|&around| declarations[around].scope.end <= start)
        {
            open.pop();
        }
        let around = open.last().copied();
        open.push(declarations.len());
        declarations.push(Declaration {
            told,
            scope: start..end,
            around,
        });
    }
    declarations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(name: &str) -> Told {
        Told::Written(name.to_string())
    }

    #[test]
    fn the_innermost_declaration_is_found() {
        let mut names = Declarations::default();
        for (told, scope) in [
            (written("File"), 0..100),
            (written("First"), 10..20),
            (written("Second"), 30..60),
            (Told::Unknown, 40..50),
        ] {
            names.add("x", told, scope);
        }
        names.add("y", Told::Nothing, 30..60);
        names.index();
        for (at, expected) in [
            (0, Binding::Typed("File")),
            (15, Binding::Typed("First")),
            (20, Binding::Typed("File")),
            (45, Binding::Untyped),
            (55, Binding::Typed("Second")),
            (60, Binding::Typed("File")),
            (100, Binding::Unbound),
        ] {
            assert_eq!(names.at("x", at), expected, "byte {at}");
        }
        for (bytes, expected) in [
            (0..5, Some((Binding::Typed("File"), &(0..100)))),
            (5..12, Some((Binding::Typed("First"), &(10..20)))),
            (15..35, Some((Binding::Typed("Second"), &(30..60)))),
            (20..30, Some((Binding::Typed("File"), &(0..100)))),
            (100..120, None),
        ] {
            assert_eq!(names.within("x", &bytes), expected, "{bytes:?}");
        }
        assert_eq!(names.at("y", 40), Binding::Untyped);
        assert_eq!(names.at("y", 10), Binding::Unbound);
        assert_eq!(names.at("z", 40), Binding::Unbound);
        assert_eq!(names.scope_at("x", 55), Some(&(30..60)));
    }

    /// `repo: Repo = None` in a class and `self.repo = load()` in a method
    /// are one declaration of the type written.
    #[test]
    fn declarations_of_one_scope_agree_or_tell_nothing() {
        let shown = |name: &str| Told::Shown(name.to_string());
        for (declared, expected) in [
            (vec![written("A"), Told::Unknown], Binding::Typed("A")),
            (vec![shown("B"), written("A")], Binding::Typed("A")),
            (vec![written("A"), written("B")], Binding::Untyped),
            (vec![Told::Nothing, shown("A")], Binding::Typed("A")),
            (vec![shown("A"), shown("A")], Binding::Typed("A")),
            (vec![shown("A"), shown("B")], Binding::Untyped),
            (vec![shown("A"), Told::Unknown], Binding::Untyped),
            (vec![Told::Nothing], Binding::Untyped),
        ] {
            let mut names = Declarations::default();
            for told in declared.clone() {
                names.add("x", told, 0..10);
            }
            names.index();
            assert_eq!(names.at("x", 5), expected, "{declared:?}");
        }
    }
}
