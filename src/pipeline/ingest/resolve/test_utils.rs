//! Shared test helpers for the `resolve` pipeline.
//!
//! Used by the `#[cfg(test)]` modules in `mod.rs`, `calls.rs`, and
//! `non_calls.rs` to avoid duplicating mock-factory functions across
//! every file.

use super::resolve_reference_intents;
use crate::models::{EntityKind, ParsedEntity, RelationshipType, ResolutionEntity};
use crate::pipeline::parser::{ParseConfig, parse_files_stream};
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
        kind,
        enclosing_class: enclosing.map(|s| s.to_string()),
        enclosing_class_fqn: None,
        signature: None,
        reference_intents: Vec::new(),
        relationships: Vec::new(),
        alias_module_path: None,
        original_export_name: None,
        default_export: None,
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
    let root = tempfile::tempdir().expect("a temporary directory");
    let mut paths = Vec::new();
    for (path, content) in files {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("the directory");
        std::fs::write(&path, content).expect("the file");
        paths.push(path);
    }
    let config = ParseConfig {
        repo_root: root.path().to_path_buf(),
        repo_path: Some(root.path().to_string_lossy().into_owned()),
        repo_name: "probe".to_string(),
        ..ParseConfig::default()
    };
    let (sender, mut parsed) = tokio::sync::mpsc::channel::<ParsedEntity>(10_000);
    parse_files_stream(&paths, &config, sender, 1, None);
    let mut entities: Vec<ResolutionEntity> = Vec::new();
    while let Ok(entity) = parsed.try_recv() {
        entities.push(ResolutionEntity::from(&entity));
    }
    resolve_reference_intents(&mut entities);
    let mut edges: Vec<String> = entities
        .iter()
        .flat_map(|caller| caller.relationships.iter().map(move |edge| (caller, edge)))
        .filter(|(_, (_, rel))| rel == rel_type)
        .filter_map(|(caller, (target, _))| {
            let target = entities.iter().find(|entity| entity.uuid == *target)?;
            Some(format!("{} -> {}", caller.name, target.fqn))
        })
        .collect();
    edges.sort();
    edges
}
