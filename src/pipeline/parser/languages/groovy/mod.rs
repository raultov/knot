//! Groovy language support (`.groovy`): a lexical parser.
//!
//! tree-sitter-groovy (v0.1.2) query compilation is unreliable on CI runners
//! with tree-sitter 0.26 (disabled since v1.2.0), so the entities and the
//! references of a file are read from its tokens. [`capture`] stays wired for
//! the query-driven path and the `.scm` contract tests.
//!
//! | Submodule        | Responsibility |
//! |------------------|----------------|
//! | [`tokens`]       | The words, literals and symbols of a file, without its comments, and what its strings interpolate |
//! | [`declarations`] | Types, methods, properties and script variables, their extent, and the types a file tells of its names |
//! | [`accessors`]    | Synthetic getter/setter emission for properties |
//! | [`refs`]         | The calls made, with what each is made on, and the types named |
//! | [`utils`]        | GroovyDoc extraction |
//! | [`capture`]      | Tree-sitter capture name → entity mapping |

mod accessors;
mod capture;
mod declarations;
mod refs;
mod tokens;
mod utils;

#[cfg(test)]
mod tests;

pub(crate) use capture::handle_groovy_capture;
pub(crate) use tokens::{Code, Language, without_comments};

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use crate::models::{ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::lines::Lines;
use crate::pipeline::parser::orphans::{first_entity, module_entity};
use crate::pipeline::parser::settle::settle_references;
use declarations::{Declared, File};

/// Extracts the entities of a Groovy source file and their references.
pub(crate) fn extract_entities_groovy(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let file = File {
        source,
        path: file_path,
        repo: repo_name,
    };
    let codes = tokens::read(source);
    let mut declared = declarations::read(&codes[0], &file);
    let references = refs::references(&codes, &declared);
    assign(references, &mut declared, &file);
    let lines = Lines::of(source.as_bytes());
    settle_references(&mut declared.entities, &declared.types, &lines);
    accessors::synthesize_property_accessors(&mut declared, &file);

    let scope = Arc::new(declared.imports);
    let mut entities = declared.entities;
    // Two overloads written on one line have one identity.
    let mut known = HashSet::new();
    entities.retain(|entity| known.insert(entity.uuid));
    let facts = declared
        .types
        .record_facts(&mut entities, &lines, Some(scope.as_ref()));
    if !facts.is_empty() {
        let first = first_entity(&mut entities, "groovy", file_path, repo_name);
        first.value_types.extend(facts);
    }
    for entity in &mut entities {
        entity.import_scope = Some(Arc::clone(&scope));
    }
    entities
}

/// Gives each reference to the innermost entity around it, and those of the
/// statements of a script to a synthetic `<module>` one.
fn assign(references: Vec<(usize, ReferenceIntent)>, declared: &mut Declared, file: &File<'_>) {
    let mut spans = std::mem::take(&mut declared.spans);
    spans.sort_by_key(|(bytes, _)| (bytes.start, Reverse(bytes.end)));
    let mut spans = spans.into_iter().peekable();
    let mut around = Vec::new();
    let mut of_script = Vec::new();
    for (at, intent) in references {
        while let Some(span) = spans.next_if(|(bytes, _)| bytes.start <= at) {
            around.push(span);
        }
        while around.pop_if(|(bytes, _)| bytes.end <= at).is_some() {}
        match around.last() {
            Some((_, entity)) => declared.entities[*entity].reference_intents.push(intent),
            None => of_script.push(intent),
        }
    }
    if !of_script.is_empty() {
        let mut module = module_entity("groovy", file.path, file.repo);
        module.reference_intents = of_script;
        declared.entities.push(module);
    }
}
