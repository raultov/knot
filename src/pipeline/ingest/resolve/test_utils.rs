//! Shared test helpers for the `resolve` pipeline.
//!
//! Used by the `#[cfg(test)]` modules in `mod.rs`, `calls.rs`, and
//! `non_calls.rs` to avoid duplicating mock-factory functions across
//! every file.

use super::resolve_reference_intents_with_mappings;
use crate::db::graph::EntityMappings;
use crate::models::{EntityKind, RelationshipType, ResolutionEntity};
use crate::pipeline::parser::test_utils::parse_repo;
use uuid::Uuid;

pub(crate) fn mock_resolution_entity_with_kind(
    name: &str,
    fqn: &str,
    enclosing: Option<&str>,
    file_path: &str,
    kind: EntityKind,
) -> ResolutionEntity {
    ResolutionEntity {
        uuid: Uuid::new_v4(),
        name: name.to_string(),
        fqn: fqn.to_string(),
        file_path: file_path.to_string(),
        start_line: 1,
        end_line: 1,
        scope_lines: None,
        kind,
        enclosing_class: enclosing.map(|s| s.to_string()),
        enclosing_class_fqn: None,
        object_types: Default::default(),
        signature: None,
        reference_intents: Vec::new(),
        relationships: Vec::new(),
        alias_module_path: None,
        original_export_name: None,
        default_export: None,
        given_names: Vec::new(),
        value_types: Vec::new(),
        is_test_context: false,
        internal_linkage: false,
        included_sources: Vec::new(),
        rust_file: Default::default(),
        import_scope: None,
    }
}

pub(crate) fn mock_resolution_entity_at(
    name: &str,
    fqn: &str,
    enclosing: Option<&str>,
    file_path: &str,
) -> ResolutionEntity {
    mock_resolution_entity_with_kind(name, fqn, enclosing, file_path, EntityKind::Method)
}

pub(crate) fn mock_resolution_entity(
    name: &str,
    fqn: &str,
    enclosing: Option<&str>,
) -> ResolutionEntity {
    mock_resolution_entity_at(name, fqn, enclosing, "test/file.java")
}

/// The edges of type `rel_type` a full index of the repository holding
/// `files` (path, content) makes, sorted, as `<caller> -> <target FQN>`: what
/// the parser reads and the resolver binds, without a database.
pub(crate) fn edges_of_repo(files: &[(&str, &str)], rel_type: &RelationshipType) -> Vec<String> {
    edges_named(files, rel_type, |caller, target| {
        format!("{} -> {}", caller.name, target.fqn)
    })
}

/// The edges [`edges_of_repo`] gives, as `<caller FQN> -> <target FQN>`, of
/// the files written in `tree`, each one after a line `=== <path>`.
pub(crate) fn edges_of_tree(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    edges_named(&files_of_tree(tree), rel_type, |caller, target| {
        format!("{} -> {}", caller.fqn, target.fqn)
    })
}

/// [`edges_of_tree`] with the line of each entity, for the trees declaring
/// several of one FQN: `<caller FQN>:<line> -> <target FQN>:<line>`.
pub(crate) fn placed_edges_of_tree(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let place = |entity: &ResolutionEntity| format!("{}:{}", entity.fqn, entity.start_line);
    edges_named(&files_of_tree(tree), rel_type, |caller, target| {
        format!("{} -> {}", place(caller), place(target))
    })
}

/// [`edges_of_tree`] with the file of each entity, for the languages whose
/// FQNs hold no module: `<file>#<caller FQN> -> <file>#<target FQN>`.
pub(crate) fn located_edges_of_tree(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let place = |entity: &ResolutionEntity| format!("{}#{}", entity.file_path, entity.fqn);
    edges_named(&files_of_tree(tree), rel_type, |caller, target| {
        format!("{} -> {}", place(caller), place(target))
    })
}

/// [`located_edges_of_tree`] with the line of each entity, for the files
/// declaring several of one FQN:
/// `<file>:<line>#<caller FQN> -> <file>:<line>#<target FQN>`.
pub(crate) fn lined_edges_of_tree(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let place = |entity: &ResolutionEntity| {
        let (file, line) = (&entity.file_path, entity.start_line);
        format!("{file}:{line}#{}", entity.fqn)
    };
    edges_named(&files_of_tree(tree), rel_type, |caller, target| {
        format!("{} -> {}", place(caller), place(target))
    })
}

/// The edges that the files of `tree` have to those of `libraries`, each one
/// the tree of a repository that its own depends on, indexed before it:
/// `<caller FQN> -> <target FQN>`.
pub(crate) fn edges_to_libraries(
    tree: &str,
    libraries: &[&str],
    rel_type: &RelationshipType,
) -> Vec<String> {
    let entities_of = |tree: &&str| entities_of(&files_of_tree(tree));
    let libraries: Vec<Vec<ResolutionEntity>> = libraries.iter().map(entities_of).collect();
    let mut entities = entities_of(&tree);
    let mappings = EntityMappings::of_libraries(&libraries);
    resolve_reference_intents_with_mappings(&mut entities, mappings);
    let targets = libraries.concat();
    edges_between(&entities, &targets, rel_type, |caller, target| {
        format!("{} -> {}", caller.fqn, target.fqn)
    })
}

/// The files (path, content) written in `tree`.
pub(crate) fn files_of_tree(tree: &str) -> Vec<(&str, &str)> {
    let files = tree
        .split("\n=== ")
        .filter_map(|file| file.split_once('\n'));
    let files: Vec<(&str, &str)> = files.filter(|(path, _)| !path.is_empty()).collect();
    assert!(!files.is_empty(), "no file in {tree}");
    files
}

fn edges_named(
    files: &[(&str, &str)],
    rel_type: &RelationshipType,
    named: impl Fn(&ResolutionEntity, &ResolutionEntity) -> String,
) -> Vec<String> {
    let mut entities = entities_of(files);
    resolve_reference_intents_with_mappings(&mut entities, EntityMappings::default());
    edges_between(&entities, &entities, rel_type, named)
}

fn entities_of(files: &[(&str, &str)]) -> Vec<ResolutionEntity> {
    let parsed = parse_repo(files);
    parsed.iter().map(ResolutionEntity::from).collect()
}

/// The edges of type `rel_type` from `callers` to `targets`, sorted.
fn edges_between(
    callers: &[ResolutionEntity],
    targets: &[ResolutionEntity],
    rel_type: &RelationshipType,
    named: impl Fn(&ResolutionEntity, &ResolutionEntity) -> String,
) -> Vec<String> {
    let mut edges: Vec<String> = callers
        .iter()
        .flat_map(|caller| caller.relationships.iter().map(move |edge| (caller, edge)))
        .filter(|(_, (_, rel))| rel == rel_type)
        .filter_map(|(caller, (target, _))| {
            let target = targets.iter().find(|entity| entity.uuid == *target)?;
            Some(named(caller, target))
        })
        .collect();
    edges.sort();
    edges
}
