use std::collections::HashSet;

use super::declarations::{Declared, File, Property};
use crate::models::{EntityKind, ParsedEntity};

/// Emits Groovy's compiler-generated property accessors as first-class
/// method entities, so name-based OVERRIDES linking can match a subtype
/// property against a supertype getter (see resolve/overrides.rs).
///
/// A field with a visibility (`private Path dir`) is no property, and has
/// none; nor has a constant of an interface.
pub(super) fn synthesize_property_accessors(declared: &mut Declared, file: &File<'_>) {
    let methods: HashSet<String> = declared
        .entities
        .iter()
        .filter(|entity| entity.kind == EntityKind::GroovyMethod)
        .map(|entity| entity.fqn.clone())
        .collect();
    let mut accessors: Vec<ParsedEntity> = Vec::new();
    for property in &declared.properties {
        let entity = &declared.entities[property.entity];
        for name in accessor_names(&entity.name, property) {
            let class = entity.fqn.len() - entity.name.len();
            let fqn = format!("{}{name}", &entity.fqn[..class]);
            if !methods.contains(&fqn) {
                accessors.push(accessor(&name, fqn, entity, file));
            }
        }
    }
    declared.entities.append(&mut accessors);
}

/// The accessors of the property `name`: none when it is named as one.
fn accessor_names(name: &str, property: &Property) -> Vec<String> {
    let is_accessor = ["get", "set", "is"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(char::is_uppercase))
    });
    let mut letters = name.chars();
    let Some(first) = letters.next().filter(|_| !is_accessor) else {
        return Vec::new();
    };
    let capitalized = format!("{}{}", first.to_uppercase(), letters.as_str());
    let mut prefixes = vec!["get"];
    if property.is_boolean {
        prefixes.push("is");
    }
    if !property.is_final {
        prefixes.push("set");
    }
    prefixes
        .into_iter()
        .map(|prefix| format!("{prefix}{capitalized}"))
        .collect()
}

fn accessor(name: &str, fqn: String, property: &ParsedEntity, file: &File<'_>) -> ParsedEntity {
    ParsedEntity::new(
        name,
        EntityKind::GroovyMethod,
        fqn,
        Some("<synthetic Groovy property accessor>".to_string()),
        property.docstring.clone(),
        "groovy",
        file.path,
        property.start_line,
        property.end_line,
        property.enclosing_class.clone(),
        file.repo,
    )
}
