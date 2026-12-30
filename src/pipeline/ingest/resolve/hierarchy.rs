//! The supertypes of the types, and the members they give them.

use std::collections::{HashSet, VecDeque};

use uuid::Uuid;

use super::calls::{CallerScope, Language, lookup_in_type_hierarchy};
use super::context::{ResolutionContext, simple_type_name};
use super::named_types::{is_type, types_of_name};
use super::projects::SeenType;
use crate::models::{EntityKind, LanguageFamily};

/// How a type has its supertypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Relation {
    Extends,
    Implements,
}

/// The types `class` extends, or those it implements.
///
/// They are looked up by its FQN or the name given and, for a qualified or
/// generic one that is not known (`models.Base`, `Base<T>`), by its simple
/// name. The FQN of an indexed type is exact: one that is not known has no
/// parents, whatever a same-named type of another package extends (issue
/// #118). Those of a type several projects declare are read from the
/// declarations meant, whose files tell which types they name (issue #289). A
/// name that several types have stands for the first of them with supertypes,
/// whatever files the run re-indexes.
pub(super) fn supertypes_of<'a>(
    class: SeenType<'a>,
    relation: Relation,
    ctx: &'a ResolutionContext<'_>,
) -> Vec<SeenType<'a>> {
    let known = match relation {
        Relation::Extends => ctx.extends_map,
        Relation::Implements => ctx.implements_map,
    };
    let simple = simple_type_name(class.fqn);
    let is_exact = simple != class.fqn && ctx.fqn_to_uuid.contains_key(class.fqn);
    let mut from = class.from;
    let mut of_name = None;
    if LanguageFamily::has_types_by_project(from) {
        let declared = ctx.declared_as(class.fqn, from);
        let declared: Vec<Uuid> = declared.filter(|uuid| is_type(uuid, ctx)).collect();
        if let Some(first) = declared.first() {
            if ctx.projects.is_shared(first) {
                return of_declarations(&declared, relation, ctx);
            }
            from = ctx.file_of(first).unwrap_or(from);
        } else if !is_exact {
            let mut types = types_of_name(simple, from, ctx);
            of_name = types.find_map(|fqn| known.get(fqn).filter(|of_type| !of_type.is_empty()));
        }
    }
    let named = of_name
        .or_else(|| known.get(class.fqn))
        .or_else(|| known.get(simple).filter(|_| !is_exact));
    let named = named.into_iter().flatten();
    named.map(|fqn| SeenType { fqn, from }).collect()
}

/// The supertypes the types `declared` write, each from the file writing it.
fn of_declarations<'a>(
    declared: &[Uuid],
    relation: Relation,
    ctx: &'a ResolutionContext<'_>,
) -> Vec<SeenType<'a>> {
    let written = declared.iter().filter_map(|uuid| {
        let supertypes = ctx.supertypes.get(uuid)?;
        let written = match relation {
            Relation::Extends => &supertypes.extends,
            Relation::Implements => &supertypes.implements,
        };
        Some((ctx.file_of(uuid)?, written))
    });
    written
        .flat_map(|(from, written)| written.iter().map(move |fqn| SeenType { fqn, from }))
        .collect()
}

/// `class` and its supertypes, the nearest first: the types it extends, then
/// the interfaces all of them implement, whose default methods they have
/// unless a superclass declares one.
pub(super) fn type_hierarchy<'a>(
    class: SeenType<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = SeenType<'a>> {
    walk_up(class, true, ctx)
}

/// `class` and the types it extends, the nearest first.
pub(super) fn superclasses<'a>(
    class: SeenType<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = SeenType<'a>> {
    walk_up(class, false, ctx)
}

fn walk_up<'a>(
    class: SeenType<'a>,
    with_interfaces: bool,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = SeenType<'a>> {
    let supertypes = move |of_class: &SeenType<'a>, relation| {
        let supertypes = supertypes_of(*of_class, relation, ctx).into_iter();
        supertypes.map(move |supertype| supertype.through(class.from, ctx))
    };
    let mut seen: HashSet<&'a str> = HashSet::from([class.fqn]);
    let mut queue: VecDeque<SeenType<'a>> = VecDeque::from([class]);
    let mut visited: Vec<SeenType<'a>> = Vec::new();
    let mut interfaces_added = !with_interfaces;
    std::iter::from_fn(move || {
        if queue.is_empty() && !interfaces_added {
            interfaces_added = true;
            let interfaces = visited
                .iter()
                .flat_map(|of_class| supertypes(of_class, Relation::Implements));
            queue.extend(interfaces.filter(|interface| seen.insert(interface.fqn)));
        }
        let next = queue.pop_front()?;
        let parents = supertypes(&next, Relation::Extends);
        queue.extend(parents.filter(|parent| seen.insert(parent.fqn)));
        if !interfaces_added {
            visited.push(next);
        }
        Some(next)
    })
}

/// Whether the type `class` is `ancestor`, a simple name, or one of its
/// subtypes.
pub(super) fn is_or_extends(
    class: SeenType<'_>,
    ancestor: &str,
    ctx: &ResolutionContext<'_>,
) -> bool {
    type_hierarchy(class, ctx).any(|class| simple_type_name(class.fqn) == ancestor)
}

/// The member `name` of `class`, a class of a JavaScript, TypeScript or
/// Python file: its own, or the one of the nearest class it extends. Classes
/// of one name are told apart by their files, their FQNs holding no module.
pub(super) fn class_member(
    class: Uuid,
    name: &str,
    caller_file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    own_member(class, name, ctx).or_else(|| inherited_member(class, name, caller_file, ctx))
}

/// The one `path` names from `class` that it declares: `run`, `Inner.run`.
/// Its file may declare several classes of its FQN: each test function has a
/// `Model` of its own.
fn own_member(class: Uuid, path: &str, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let (file, class_fqn) = (ctx.file_of(&class)?, ctx.fqn_of(&class)?);
    let fqn = format!("{class_fqn}.{path}");
    let named = ctx.modules.named_in(file, simple_type_name(path));
    let members: Vec<(Uuid, usize)> = named
        .filter(|(uuid, _)| ctx.fqn_of(uuid) == Some(&fqn))
        .collect();
    let mut own = members
        .iter()
        .filter(|(_, line)| class_in(file, class_fqn, *line, ctx) == Some(class));
    // The parts of a class may be declared apart, as an interface of its name
    // is, but those of two functions are two classes.
    let is_only = !ctx.modules.locals.has(&class);
    let found = own.next().or_else(|| members.first().filter(|_| is_only));
    found.map(|(uuid, _)| *uuid)
}

/// [`class_member`] without those `class` declares itself.
pub(super) fn inherited_member(
    class: Uuid,
    name: &str,
    caller_file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let mut seen: HashSet<Uuid> = HashSet::from([class]);
    let mut queue: VecDeque<Uuid> = VecDeque::from([class]);
    while let Some(class) = queue.pop_front() {
        for (parent, fqn) in ctx.class_parents.get(&class).into_iter().flatten() {
            let member = if ctx.file_of(parent).is_some() {
                own_member(*parent, name, ctx)
            } else {
                // One of a dependency, known by its FQN alone.
                let from = caller_file;
                lookup_in_type_hierarchy(SeenType { fqn, from }, name, ctx)
            };
            if member.is_some() {
                return member;
            }
            if seen.insert(*parent) {
                queue.push_back(*parent);
            }
        }
    }
    None
}

/// `class`, of a file of these languages, and the classes it extends, the
/// nearest first.
pub(super) fn class_hierarchy<'a>(
    class: Uuid,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = Uuid> + 'a {
    let mut seen: HashSet<Uuid> = HashSet::from([class]);
    let mut queue: VecDeque<Uuid> = VecDeque::from([class]);
    std::iter::from_fn(move || {
        let class = queue.pop_front()?;
        let parents = ctx.class_parents.get(&class).into_iter().flatten();
        let parents = parents.map(|(parent, _)| *parent);
        queue.extend(parents.filter(|parent| seen.insert(*parent)));
        Some(class)
    })
}

/// The class around `caller`, in a JavaScript, TypeScript or Python file.
pub(super) fn own_class(caller: &CallerScope<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let fqn = caller.enclosing_class_fqn.or(caller.enclosing_class)?;
    matches!(caller.language, Language::JavaScript | Language::Python)
        .then(|| class_in(caller.file_path, fqn, caller.line, ctx))
        .flatten()
}

/// The class `fqn` that `file` declares: of several, the last one before the
/// line `line`, which is in it.
pub(super) fn class_in(
    file: &str,
    fqn: &str,
    line: usize,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.modules.named_in(file, simple_type_name(fqn));
    let classes = named.filter(|(uuid, _)| {
        ctx.fqn_of(uuid) == Some(fqn) && ctx.kind_of(uuid).is_some_and(may_have_members)
    });
    let last = classes.reduce(|found, class| if class.1 <= line { class } else { found });
    last.map(|(uuid, _)| uuid)
}

/// Whether the entities of `kind` have members: the types, and the functions of
/// JavaScript, whose prototype may be given some.
pub(super) fn may_have_members(kind: &EntityKind) -> bool {
    kind.is_type_like() || *kind == EntityKind::Function
}

/// The class `names` read from the class `outer` in turn name:
/// `Outer.Inner`, in Python.
pub(super) fn nested_class(
    outer: Uuid,
    names: &[&str],
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let nested = own_member(outer, &names.join("."), ctx)?;
    let is_type = ctx.kind_of(&nested).is_some_and(EntityKind::is_type_like);
    is_type.then_some(nested)
}
