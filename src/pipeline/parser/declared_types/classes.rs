//! The classes of a file, found by the path naming them.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

/// The place of a class among those of its file.
type Index = usize;

/// How many classes are read to find what one inherits.
const MAX_HIERARCHY: usize = 16;

#[derive(Debug)]
struct Class {
    /// `None` for that of an object: what it declares has no path.
    name: Option<String>,
    /// The types it extends, as the file names them.
    supertypes: Vec<String>,
    body: Range<usize>,
    /// The innermost class around it.
    around: Option<Index>,
}

/// The classes of a file, those a path starts with being looked for from the
/// place it is written at: two classes of a file may each declare a `Builder`.
#[derive(Debug, Default)]
pub(super) struct Classes {
    classes: Vec<Class>,
    /// By name, then by the class around them: `None` for a name a class
    /// declares several times.
    by_name: HashMap<String, HashMap<Option<Index>, Option<Index>>>,
    /// The bytes of the parts of the classes written in several, by name: the
    /// `@interface`, the `@implementation` and the categories of one of
    /// Objective-C.
    parts: HashMap<String, Vec<Range<usize>>>,
}

impl Classes {
    pub(super) fn add(
        &mut self,
        name: Option<String>,
        supertypes: Vec<String>,
        body: Range<usize>,
    ) {
        self.classes.push(Class {
            name,
            supertypes,
            body,
            around: None,
        });
    }

    /// Tells that these `bytes` are a part of the class `name`.
    pub(super) fn add_part(&mut self, name: String, bytes: Range<usize>) {
        self.parts.entry(name).or_default().push(bytes);
    }

    /// The parts of the class of the bytes `body` that are elsewhere.
    pub(super) fn other_parts(&self, body: &Range<usize>) -> Vec<Range<usize>> {
        let mut classes = self.parts.values();
        let parts = classes.find(|parts| parts.contains(body));
        let others = parts.into_iter().flatten().filter(|part| *part != body);
        others.cloned().collect()
    }

    /// Makes the classes added searchable.
    pub(super) fn index(&mut self) {
        self.by_name.clear();
        self.classes
            .sort_by_key(|class| (class.body.start, Reverse(class.body.end)));
        let mut open: Vec<Index> = Vec::new();
        for index in 0..self.classes.len() {
            let start = self.classes[index].body.start;
            while open
                .last()
                .is_some_and(|&around| self.classes[around].body.end <= start)
            {
                open.pop();
            }
            let around = open.last().copied();
            open.push(index);
            let class = &mut self.classes[index];
            class.around = around;
            if let Some(name) = class.name.clone() {
                // The first part of a class stands for all of them.
                let has_parts = self.parts.contains_key(&name);
                self.by_name
                    .entry(name)
                    .or_default()
                    .entry(around)
                    .and_modify(|class| *class = class.filter(|_| has_parts))
                    .or_insert(Some(index));
            }
        }
    }

    /// The class of the bytes `body`.
    fn of_body(&self, body: &Range<usize>) -> Option<&Class> {
        let place = |body: &Range<usize>| (body.start, Reverse(body.end));
        let first = self
            .classes
            .partition_point(|class| place(&class.body) < place(body));
        self.classes.get(first).filter(|class| class.body == *body)
    }

    pub(super) fn has(&self, body: &Range<usize>) -> bool {
        self.of_body(body).is_some()
    }

    /// The name of the class of the bytes `body`.
    pub(super) fn name_of(&self, body: &Range<usize>) -> Option<&str> {
        self.of_body(body)?.name.as_deref()
    }

    fn innermost(&self, at: usize) -> Option<Index> {
        let started = self.classes.partition_point(|class| class.body.start <= at);
        let mut class = started.checked_sub(1)?;
        while self.classes[class].body.end <= at {
            class = self.classes[class].around?;
        }
        Some(class)
    }

    /// The class `name` is at byte `at`: the one the innermost class around it
    /// declares, or else the file.
    fn visible(&self, name: &str, at: usize) -> Option<Index> {
        let declared = self.by_name.get(name)?;
        let mut around = self.innermost(at);
        loop {
            if let Some(class) = declared.get(&around) {
                return *class;
            }
            around = self.classes[around?].around;
        }
    }

    /// The only class named `name`.
    fn only(&self, name: &str) -> Option<Index> {
        let mut declared = self.by_name.get(name)?.values();
        let class = declared.next().copied().flatten();
        class.filter(|_| declared.next().is_none())
    }

    /// The bytes of the class `path` names at byte `at`. Unless it
    /// `is_visible`, its first name may be that of a class declared where it
    /// is not, when no other has it.
    pub(super) fn find(&self, path: &str, at: usize, is_visible: bool) -> Option<&Range<usize>> {
        let class = self.named(path, at, is_visible)?;
        Some(&self.classes[class].body)
    }

    fn named(&self, path: &str, at: usize, is_visible: bool) -> Option<Index> {
        let mut names = path.split(['.', ':']).filter(|name| !name.is_empty());
        let first = names.next()?;
        let only = || self.only(first).filter(|_| !is_visible);
        let first = self.visible(first, at).or_else(only)?;
        names.try_fold(first, |class, name| {
            *self.by_name.get(name)?.get(&Some(class))?
        })
    }

    /// The bytes of the class of the bytes `body` and of the supertypes of it
    /// the file declares, the nearest first. Their names are read as `find`
    /// does.
    pub(super) fn hierarchy(&self, body: &Range<usize>, is_visible: bool) -> Vec<&Range<usize>> {
        let place = |body: &Range<usize>| (body.start, Reverse(body.end));
        let first = self
            .classes
            .partition_point(|class| place(&class.body) < place(body));
        let mut classes: Vec<Index> = Vec::new();
        classes.extend(
            self.classes
                .get(first)
                .filter(|class| class.body == *body)
                .map(|_| first),
        );
        let mut read = 0;
        while let Some(&class) = classes.get(read).filter(|_| read < MAX_HIERARCHY) {
            read += 1;
            let Class {
                supertypes, body, ..
            } = &self.classes[class];
            // Named from outside the class.
            let at = body.start.saturating_sub(1);
            for path in supertypes {
                let supertype = self.named(path, at, is_visible);
                classes.extend(supertype.filter(|supertype| !classes.contains(supertype)));
            }
        }
        classes
            .into_iter()
            .map(|class| &self.classes[class].body)
            .collect()
    }

    /// The path `Outer.Inner` of the class `name` is at byte `at`, when it is
    /// one of the file declared in another.
    pub(super) fn path(&self, name: &str, at: usize) -> Option<String> {
        let mut class = self.visible(name, at)?;
        let mut path = vec![name];
        while let Some(around) = self.classes[class].around {
            path.push(self.classes[around].name.as_deref()?);
            class = around;
        }
        path.reverse();
        (path.len() > 1).then(|| path.join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `A { Builder { Key } }`, `B { Builder, object { Local } }`, `C`.
    fn classes() -> Classes {
        let mut classes = Classes::default();
        for (name, body) in [
            ("Key", 20..30),
            ("Builder", 10..40),
            ("A", 0..50),
            ("B", 60..100),
            ("Builder", 65..70),
            ("Local", 85..88),
            ("Twice", 90..92),
            ("Twice", 93..95),
            ("C", 110..120),
        ] {
            classes.add(Some(name.to_string()), Vec::new(), body);
        }
        classes.add(None, Vec::new(), 80..89);
        classes.index();
        classes
    }

    #[test]
    fn a_path_is_followed_from_where_it_is_written() {
        let classes = classes();
        for (path, at, expected) in [
            ("Builder", 25, Some(10..40)),
            ("Builder", 45, Some(10..40)),
            ("Builder", 66, Some(65..70)),
            ("Builder", 86, Some(65..70)),
            // Two classes have one, none of them around.
            ("Builder", 115, None),
            ("A.Builder", 115, Some(10..40)),
            ("A.Builder.Key", 66, Some(20..30)),
            ("B::Builder", 5, Some(65..70)),
            ("A.Key", 5, None),
            // The only one of its name.
            ("Key", 115, Some(20..30)),
            ("Twice", 91, None),
            ("com.x.A", 5, None),
            ("", 5, None),
        ] {
            let found = classes.find(path, at, false);
            assert_eq!(found, expected.as_ref(), "{path} at {at}");
        }
        assert_eq!(classes.find("Key", 115, true), None);
        assert_eq!(classes.find("Key", 15, true), Some(&(20..30)));
    }

    #[test]
    fn a_class_declared_in_another_has_its_path() {
        let classes = classes();
        for (name, at, expected) in [
            ("Builder", 25, Some("A.Builder")),
            ("Builder", 61, Some("B.Builder")),
            ("Key", 25, Some("A.Builder.Key")),
            // Nothing says that it is the one meant.
            ("Key", 115, None),
            ("A", 25, None),
            // A class of an object has no path.
            ("Local", 86, None),
        ] {
            assert_eq!(
                classes.path(name, at).as_deref(),
                expected,
                "{name} at {at}"
            );
        }
    }

    /// `A`, `B: A`, `C { D: C.E, E: B }`, `F: G`, `G: F`, `H: H`.
    #[test]
    fn a_class_has_the_supertypes_its_file_declares() {
        let mut classes = Classes::default();
        for (name, supertypes, body) in [
            ("A", vec![], 0..10),
            ("B", vec!["A", "Library"], 10..20),
            ("C", vec![], 20..60),
            ("D", vec!["C.E"], 30..40),
            ("E", vec!["B"], 40..50),
            ("F", vec!["G"], 60..70),
            ("G", vec!["F"], 70..80),
            ("H", vec!["H"], 80..90),
        ] {
            let supertypes = supertypes.into_iter().map(str::to_string).collect();
            classes.add(Some(name.to_string()), supertypes, body);
        }
        classes.index();
        for (body, expected) in [
            (0..10, "0..10"),
            (10..20, "10..20 0..10"),
            (30..40, "30..40 40..50 10..20 0..10"),
            (60..70, "60..70 70..80"),
            (80..90, "80..90"),
            // No class.
            (31..32, ""),
        ] {
            let found = classes.hierarchy(&body, true).into_iter();
            let found: Vec<String> = found.map(|body| format!("{body:?}")).collect();
            assert_eq!(found.join(" "), expected, "{body:?}");
        }
    }
}
