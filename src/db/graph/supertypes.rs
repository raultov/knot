//! Supertypes outside an indexing batch, read back from the graph so that
//! method-level `OVERRIDES` edges reach them (issue #61).
//!
//! An incremental run re-indexes a modified class without its unchanged
//! interface, and the interface of a library is in another repository (issue
//! #224), while the overrides pass only links a method to declarations it can
//! see. This module gives it the types the batch extends or implements, their
//! ancestors, and the same-named methods they declare.

use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result};
use neo4rs::{Row, query};
use uuid::Uuid;

use super::{GraphDb, utils};
use crate::models::{EntityKind, RelationshipType, ResolutionEntity};

/// `roots` and their ancestors in the repositories `$repo_names`, up to 32
/// levels up, each with the UUIDs of its direct supertypes.
const ANCESTORS_QUERY: &str = "UNWIND $roots AS root
     MATCH (r:Entity {uuid: root})
     WHERE r.repo_name IN $repo_names
     MATCH (r)-[:EXTENDS|IMPLEMENTS*0..32]->(a:Entity)
     WHERE a.repo_name IN $repo_names
     WITH DISTINCT a
     RETURN a.repo_name AS repo_name,
            a.uuid AS uuid, a.name AS name, a.fqn AS fqn, a.kind AS kind,
            a.file_path AS file_path, a.start_line AS start_line, a.signature AS signature,
            [(a)-[:EXTENDS|IMPLEMENTS]->(p:Entity) | p.uuid] AS parents";

/// The declarations in C# of the types `$type_fqns`: the parts of a `partial`
/// one, or `IStore<T>` and `IStore`, which share their FQN.
const PARTS_QUERY: &str = "UNWIND $repo_names AS repo_name
     UNWIND $type_fqns AS type_fqn
     MATCH (t:Entity {repo_name: repo_name, fqn: type_fqn})
     WHERE t.file_path ENDS WITH '.cs'
     RETURN t.uuid AS uuid";

/// The members named in `$names` of the types `$type_fqns`, looked up in
/// every file of their repository declaring such a type (a C# partial class
/// spans several).
const METHODS_QUERY: &str = "UNWIND $repo_names AS repo_name
     UNWIND $type_fqns AS type_fqn
     MATCH (t:Entity {repo_name: repo_name, fqn: type_fqn})
     WITH DISTINCT repo_name, type_fqn, t.file_path AS file
     MATCH (m:Entity {file_path: file})
     WHERE m.repo_name = repo_name AND m.name IN $names
       AND m.fqn = type_fqn + '.' + m.name
     RETURN DISTINCT repo_name,
            m.uuid AS uuid, m.name AS name, m.fqn AS fqn, m.kind AS kind,
            m.file_path AS file_path, m.start_line AS start_line, m.signature AS signature";

/// A type outside the batch, or a method of one, and the repository
/// declaring it.
#[derive(Debug, Clone)]
pub struct OutsideDeclaration {
    pub repo_name: String,
    pub entity: ResolutionEntity,
}

#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait SupertypeContextExt {
    /// The types `roots`, their ancestors, and the members named in
    /// `method_names` they declare, those of the repositories `repo_names`
    /// alone. Types carry their direct supertypes as `Extends` relationships.
    async fn supertype_context(
        &self,
        repo_names: &[String],
        roots: &[Uuid],
        method_names: &[String],
    ) -> Result<Vec<OutsideDeclaration>>;
}

impl SupertypeContextExt for GraphDb {
    async fn supertype_context(
        &self,
        repo_names: &[String],
        roots: &[Uuid],
        method_names: &[String],
    ) -> Result<Vec<OutsideDeclaration>> {
        if roots.is_empty() || method_names.is_empty() {
            return Ok(Vec::new());
        }
        // An edge leads to one declaration of a C# type, and each may write
        // supertypes of its own: those of the others are read in turn.
        let mut context: Vec<OutsideDeclaration> = Vec::new();
        let mut read: HashSet<Uuid> = HashSet::new();
        let mut asked: HashSet<Uuid> = roots.iter().copied().collect();
        let mut roots = roots.to_vec();
        while !roots.is_empty() {
            let mut types = self.ancestors(repo_names, &roots).await?;
            types.retain(|found| read.insert(found.entity.uuid));
            let parts = self.csharp_parts(repo_names, &types).await?;
            context.extend(types);
            roots = parts;
            roots.retain(|part| !read.contains(part) && asked.insert(*part));
        }
        if context.is_empty() {
            return Ok(context);
        }

        let type_fqns: BTreeSet<String> = context.iter().map(|t| t.entity.fqn.clone()).collect();
        let mut rows = self
            .graph
            .execute(
                query(METHODS_QUERY)
                    .param("repo_names", repo_names.to_vec())
                    .param("type_fqns", type_fqns.into_iter().collect::<Vec<_>>())
                    .param("names", method_names.to_vec()),
            )
            .await
            .context("Failed to read the methods of the supertypes outside the batch")?;
        while let Some(row) = rows.next().await? {
            context.extend(declaration_from_row(&row));
        }
        Ok(context)
    }
}

impl GraphDb {
    /// The types `roots` and their ancestors in the repositories `repo_names`,
    /// following the edges of the graph.
    async fn ancestors(
        &self,
        repo_names: &[String],
        roots: &[Uuid],
    ) -> Result<Vec<OutsideDeclaration>> {
        let roots: Vec<String> = roots.iter().map(Uuid::to_string).collect();
        let mut rows = self
            .graph
            .execute(
                query(ANCESTORS_QUERY)
                    .param("repo_names", repo_names.to_vec())
                    .param("roots", roots),
            )
            .await
            .context("Failed to read the supertypes outside the batch")?;
        let mut types = Vec::new();
        while let Some(row) = rows.next().await? {
            if let Some(mut found) = declaration_from_row(&row) {
                let parents = row.get("parents").unwrap_or_default();
                found.entity.relationships = parent_edges(parents);
                types.push(found);
            }
        }
        Ok(types)
    }

    /// Every declaration in the repositories `repo_names` of those of `types`
    /// that are written in C#.
    async fn csharp_parts(
        &self,
        repo_names: &[String],
        types: &[OutsideDeclaration],
    ) -> Result<Vec<Uuid>> {
        let is_csharp = |found: &&OutsideDeclaration| found.entity.file_path.ends_with(".cs");
        let fqns: BTreeSet<&str> = types
            .iter()
            .filter(is_csharp)
            .map(|found| found.entity.fqn.as_str())
            .collect();
        if fqns.is_empty() {
            return Ok(Vec::new());
        }
        let parts = query(PARTS_QUERY)
            .param("repo_names", repo_names.to_vec())
            .param("type_fqns", fqns.into_iter().collect::<Vec<_>>());
        let context = "Failed to read the parts of the supertypes outside the batch";
        let uuids = self.column_strings(parts, "uuid", context).await?;
        Ok(uuids
            .iter()
            .filter_map(|uuid| Uuid::parse_str(uuid).ok())
            .collect())
    }
}

fn declaration_from_row(row: &Row) -> Option<OutsideDeclaration> {
    Some(OutsideDeclaration {
        repo_name: row.get("repo_name").ok()?,
        entity: entity_from_row(row)?,
    })
}

/// A stored entity as a resolution entity; `None` when a column is missing
/// or the kind is unknown.
fn entity_from_row(row: &Row) -> Option<ResolutionEntity> {
    let uuid = Uuid::parse_str(&row.get::<String>("uuid").ok()?).ok()?;
    let kind = EntityKind::from_wire(&row.get::<String>("kind").ok()?)?;
    Some(ResolutionEntity {
        uuid,
        name: row.get("name").ok()?,
        fqn: row.get("fqn").ok()?,
        file_path: row.get("file_path").ok()?,
        start_line: utils::line(row, "start_line"),
        end_line: 0,
        scope_lines: None,
        kind,
        enclosing_class: None,
        enclosing_class_fqn: None,
        object_types: Default::default(),
        signature: row.get("signature").ok(),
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
    })
}

/// The direct supertypes of a type as the `Extends` relationships the
/// overrides pass walks; unreadable UUIDs are left out.
fn parent_edges(parents: Vec<String>) -> Vec<(Uuid, RelationshipType)> {
    parents
        .iter()
        .filter_map(|p| Uuid::parse_str(p).ok())
        .map(|p| (p, RelationshipType::Extends))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_edges_are_extends_and_skip_unreadable_uuids() {
        let parent = Uuid::new_v4();
        let edges = parent_edges(vec![parent.to_string(), "not-a-uuid".to_string()]);
        assert_eq!(edges, vec![(parent, RelationshipType::Extends)]);
    }

    #[test]
    fn ancestors_query_stays_in_the_repositories_in_scope() {
        assert!(ANCESTORS_QUERY.contains("WHERE r.repo_name IN $repo_names"));
        assert!(ANCESTORS_QUERY.contains("WHERE a.repo_name IN $repo_names"));
        assert!(ANCESTORS_QUERY.contains("[:EXTENDS|IMPLEMENTS*0..32]"));
    }

    #[test]
    fn parts_query_reads_the_declarations_in_csharp_alone() {
        // Both properties of the composite index `entity_repo_fqn`.
        assert!(PARTS_QUERY.contains("(t:Entity {repo_name: repo_name, fqn: type_fqn})"));
        assert!(PARTS_QUERY.contains("t.file_path ENDS WITH '.cs'"));
    }

    #[test]
    fn methods_query_selects_members_by_name_and_fqn_in_the_repository_of_the_type() {
        assert!(METHODS_QUERY.contains("UNWIND $repo_names AS repo_name"));
        // Both properties of the composite index `entity_repo_fqn`.
        assert!(METHODS_QUERY.contains("(t:Entity {repo_name: repo_name, fqn: type_fqn})"));
        assert!(METHODS_QUERY.contains("m.repo_name = repo_name"));
        assert!(METHODS_QUERY.contains("m.name IN $names"));
        assert!(METHODS_QUERY.contains("m.fqn = type_fqn + '.' + m.name"));
    }
}
