//! What the references of a file name, once all of them are collected.
//!
//! A type parameter is no class of its name, an alias is the type it stands
//! for, and an entity does not refer to itself: other files have no say in it,
//! so none of these reaches the resolver.

use std::collections::HashMap;
use std::ops::Range;

use super::declared_types::{DeclaredTypes, StandsFor};
use super::lines::Lines;
use crate::models::{CREATION_RECEIVER, EntityKind, ParsedEntity, ReferenceIntent};

/// Gives the references of `entities`, those of the file with the lines
/// `lines`, the names of the types they are to, and drops those to none.
pub(crate) fn settle_references(
    entities: &mut [ParsedEntity],
    types: &DeclaredTypes,
    lines: &Lines,
) {
    // A function or a constant may bear the name of a type of its own, which
    // makes them one: `const Color = { … }; type Color = keyof typeof Color`.
    let mut declared: HashMap<String, Vec<usize>> = HashMap::new();
    let named = entities.iter().filter(|entity| is_nameable(entity));
    for entity in named {
        let at = lines.bytes(entity.start_line);
        declared
            .entry(entity.name.clone())
            .or_default()
            .push(at.start);
    }
    let is_declared = |name: &str, scope: &Range<usize>| {
        // The line of a declaration may start before what is declared.
        let (first, last) = (lines.line_of(scope.start), lines.line_of(scope.end));
        let starts = declared.get(name).into_iter().flatten();
        starts
            .map(|start| lines.line_of(*start))
            .any(|declared| first <= declared && declared <= last)
    };
    for entity in entities {
        let mut intents = std::mem::take(&mut entity.reference_intents);
        intents.retain_mut(|intent| {
            let line = lines.bytes(intent.line());
            let stands_for = |path: &str| types.stands_for(path, &line, is_declared);
            names_something(intent, stands_for) && !is_to_itself(intent, entity)
        });
        entity.reference_intents = intents;
    }
}

/// Whether a reference to a type or to a value may name `entity`.
fn is_nameable(entity: &ParsedEntity) -> bool {
    entity.kind.is_type_like() || matches!(entity.kind, EntityKind::Function | EntityKind::Constant)
}

/// Makes `intent` name the type its own is an alias of. Whether it names one.
fn names_something(intent: &mut ReferenceIntent, stands_for: impl Fn(&str) -> StandsFor) -> bool {
    let path = match intent {
        ReferenceIntent::TypeReference { type_name, .. } => type_name,
        ReferenceIntent::PatternReference { name, .. } => name,
        ReferenceIntent::ValueReference { value_name, .. } => value_name,
        ReferenceIntent::Extends { parent, .. } => parent,
        ReferenceIntent::Implements { interface, .. } => interface,
        ReferenceIntent::Call {
            method, receiver, ..
        } => return creates_something(method, receiver, stands_for),
        ReferenceIntent::PassedFunction { call } => return names_something(call, stands_for),
        _ => return true,
    };
    match stands_for(path) {
        StandsFor::Itself => true,
        StandsFor::Type(name) => {
            *path = name;
            true
        }
        StandsFor::Nothing => false,
    }
}

/// The same for the creation of an object by the name of its type:
/// `Alias(1)` in Kotlin and in C++, `new T()` in C#.
fn creates_something(
    method: &mut String,
    receiver: &mut Option<String>,
    stands_for: impl Fn(&str) -> StandsFor,
) -> bool {
    let is_created = receiver
        .as_deref()
        .is_none_or(|receiver| receiver == CREATION_RECEIVER);
    if !is_created {
        return true;
    }
    let name = match stands_for(method) {
        StandsFor::Itself => return true,
        StandsFor::Type(name) => name,
        StandsFor::Nothing => return false,
    };
    let (qualifier, simple) = name
        .rsplit_once("::")
        .or_else(|| name.rsplit_once('.'))
        .map_or((None, name.as_str()), |(of, simple)| (Some(of), simple));
    *receiver = match (receiver.take(), qualifier) {
        (Some(created), Some(qualifier)) => Some(format!("{created} {qualifier}")),
        (created, None) => created,
        (None, Some(qualifier)) => Some(qualifier.to_string()),
    };
    *method = simple.to_string();
    true
}

/// Whether `intent` is a reference to `entity`, which makes it: by its name,
/// or by the end of its FQN (`User.Builder` in `Builder`). A method, a
/// property or a function named after a type refers to it all the same
/// (`Color Color { get; }`), but in JavaScript and TypeScript, where a name is
/// one thing.
fn is_to_itself(intent: &ReferenceIntent, entity: &ParsedEntity) -> bool {
    let is_own = |path: &str| {
        path == entity.name
            || path.contains('.')
                && entity
                    .fqn
                    .strip_suffix(path)
                    .is_some_and(|scope| scope.is_empty() || scope.ends_with('.'))
    };
    let is_one_name = matches!(entity.language.as_str(), "javascript" | "typescript");
    let is_type = entity.kind.is_type_like() || is_one_name && is_nameable(entity);
    match intent {
        ReferenceIntent::TypeReference {
            type_name: name, ..
        }
        | ReferenceIntent::PatternReference { name, .. } => is_type && is_own(name),
        ReferenceIntent::ValueReference { value_name, .. } => *value_name == entity.name,
        // Python reads the base of `class User(User)` before binding its name.
        ReferenceIntent::Extends { parent, .. } => entity.language != "python" && is_own(parent),
        ReferenceIntent::Implements { interface, .. } => is_own(interface),
        _ => false,
    }
}
