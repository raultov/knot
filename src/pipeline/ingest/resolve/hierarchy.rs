//! The supertypes of the types, and the members they give them.

use std::collections::{HashMap, HashSet, VecDeque};

use uuid::Uuid;

use super::calls::{CallerScope, Language, lookup_in_type_hierarchy};
use super::context::{ResolutionContext, simple_type_name};
use crate::models::EntityKind;

/// The supertypes `map` holds for `class`, looked up by the name given and,
/// for a qualified or generic one the map does not know (`models.Base`,
/// `Base<T>`), by its simple name. The FQN of an indexed type is exact: one
/// the map does not know has no parents, whatever a same-named type of
/// another package extends (issue #118).
fn supertypes_in<'a>(
    map: &'a HashMap<String, Vec<String>>,
    class: &str,
    ctx: &ResolutionContext<'_>,
) -> &'a [String] {
    let simple = simple_type_name(class);
    map.get(class)
        .or_else(|| {
            let is_exact = simple != class && ctx.fqn_to_uuid.contains_key(class);
            (!is_exact).then(|| map.get(simple)).flatten()
        })
        .map_or(&[], Vec::as_slice)
}

/// The types `class` extends.
pub(super) fn parents_of<'a>(class: &str, ctx: &'a ResolutionContext<'_>) -> &'a [String] {
    supertypes_in(ctx.extends_map, class, ctx)
}

/// `class` and its supertypes, the nearest first: the types it extends, then
/// the interfaces all of them implement, whose default methods they have
/// unless a superclass declares one.
pub(super) fn type_hierarchy<'a>(
    class: &'a str,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = &'a str> {
    let mut seen: HashSet<&'a str> = HashSet::from([class]);
    let mut queue: VecDeque<&'a str> = VecDeque::from([class]);
    let mut visited: Vec<&'a str> = Vec::new();
    let mut interfaces_added = false;
    std::iter::from_fn(move || {
        if queue.is_empty() && !interfaces_added {
            interfaces_added = true;
            for of_class in &visited {
                for interface in supertypes_in(ctx.implements_map, of_class, ctx) {
                    if seen.insert(interface) {
                        queue.push_back(interface);
                    }
                }
            }
        }
        let next = queue.pop_front()?;
        for parent in parents_of(next, ctx) {
            if seen.insert(parent) {
                queue.push_back(parent);
            }
        }
        if !interfaces_added {
            visited.push(next);
        }
        Some(next)
    })
}

/// Whether the type `name` is `ancestor`, a simple name, or one of its
/// subtypes.
pub(super) fn is_or_extends(name: &str, ancestor: &str, ctx: &ResolutionContext<'_>) -> bool {
    type_hierarchy(name, ctx).any(|class| simple_type_name(class) == ancestor)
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
                lookup_in_type_hierarchy(fqn, name, caller_file, ctx)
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
