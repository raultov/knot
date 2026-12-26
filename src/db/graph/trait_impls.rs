//! Graph storage of the traits Rust types implement (issue #198).
//!
//! An `impl` block may be written in another file than its type and its
//! trait, so no re-indexed file alone tells which `IMPLEMENTS` edges are to
//! be made or deleted. Each Rust file keeps its blocks on its first entity
//! (`ParsedEntity::trait_impls`), and the edges are made from those of every
//! file (`crate::pipeline::ingest::resolve::trait_impls`).

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use neo4rs::{Row, query};
use uuid::Uuid;

use super::GraphDb;
use super::declarations::{DeclarationExt, StoredEdge};
use super::upsert::{RELATIONSHIP_CHUNK_SIZE, create_relationship_chunk};
use crate::models::{EntityKind, RelationshipType};

/// A struct, enum, union or trait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustTypeRow {
    pub uuid: Uuid,
    pub fqn: String,
    pub is_trait: bool,
    /// Whether the repository linked declares it, not a dependency.
    pub is_local: bool,
}

/// What the `IMPLEMENTS` edges of a repository's Rust types are made from.
#[derive(Debug, Default)]
pub struct TraitImplInputs {
    /// The trait implementations of its files, `<trait> for <type>`.
    pub trait_impls: Vec<String>,
    /// Whether every Rust file recorded them: one indexed by knot 1.33.1 or
    /// earlier did not.
    pub complete: bool,
    /// The types and traits of the repository and of its dependencies, by
    /// simple name, those of one name by file and line.
    pub types: HashMap<String, Vec<RustTypeRow>>,
    /// The crates they declare, named as paths name them (`my_crate`).
    pub crates: HashSet<String>,
    /// What their files re-export
    /// ([`crate::models::RustFileFacts::reexports`]).
    pub reexports: Vec<String>,
    /// The edges the graph holds.
    pub stored: HashSet<StoredEdge>,
}

/// The implementations each Rust file recorded, `NULL` for one that did not.
const TRAIT_IMPLS_QUERY: &str = "MATCH (e:Entity {repo_name: $repo_name})
     WHERE e.language = 'rust'
     WITH e.file_path AS file, collect(e.trait_impls) AS recorded
     RETURN CASE size(recorded) WHEN 0 THEN NULL ELSE recorded[0] END AS trait_impls";

const TYPES_QUERY: &str = "MATCH (e:Entity)
     WHERE e.repo_name IN $repo_names AND e.kind IN $kinds
     RETURN e.uuid AS uuid, e.name AS name, coalesce(e.fqn, e.name) AS fqn, e.kind AS kind,
            e.repo_name = $repo_name AS is_local
     ORDER BY e.file_path, e.start_line, uuid";

const REEXPORTS_QUERY: &str = "MATCH (e:Entity)
     WHERE e.repo_name IN $repo_names AND e.reexports IS NOT NULL
     UNWIND e.reexports AS reexport
     RETURN reexport";

const STORED_QUERY: &str = "MATCH (s:Entity {repo_name: $repo_name})-[:IMPLEMENTS]->(t:Entity)
     WHERE s.language = 'rust' AND t.repo_name IN $repo_names
     RETURN DISTINCT s.uuid AS source, t.uuid AS target";

#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait TraitImplExt {
    /// What the `IMPLEMENTS` edges of the Rust types of `repo_name` are made
    /// from, the traits being those of `repo_names`, it included. Empty for a
    /// repository without Rust files.
    async fn trait_impl_inputs(
        &self,
        repo_name: &str,
        repo_names: &[String],
    ) -> Result<TraitImplInputs>;
    /// Create the `(type, trait)` edges `added` and delete those `stale`.
    async fn write_trait_impls(&self, added: &[(Uuid, Uuid)], stale: &[StoredEdge]) -> Result<()>;
}

impl TraitImplExt for GraphDb {
    async fn trait_impl_inputs(
        &self,
        repo_name: &str,
        repo_names: &[String],
    ) -> Result<TraitImplInputs> {
        let mut inputs = TraitImplInputs {
            complete: true,
            ..TraitImplInputs::default()
        };
        let mut rows = self
            .graph
            .execute(query(TRAIT_IMPLS_QUERY).param("repo_name", repo_name))
            .await
            .context("Failed to read the trait implementations of the Rust files")?;
        let mut files = 0;
        while let Some(row) = rows.next().await? {
            files += 1;
            match row.get::<Option<Vec<String>>>("trait_impls") {
                Ok(Some(recorded)) => inputs.trait_impls.extend(recorded),
                _ => inputs.complete = false,
            }
        }
        if files == 0 {
            return Ok(inputs);
        }

        let kinds = [
            EntityKind::RustStruct,
            EntityKind::RustEnum,
            EntityKind::RustUnion,
            EntityKind::RustTrait,
            EntityKind::CargoPackage,
        ]
        .map(|kind| kind.to_string());
        let mut rows = self
            .graph
            .execute(
                query(TYPES_QUERY)
                    .param("repo_name", repo_name)
                    .param("repo_names", repo_names)
                    .param("kinds", kinds.to_vec()),
            )
            .await
            .context("Failed to read the Rust types and traits")?;
        while let Some(row) = rows.next().await? {
            inputs.add_declaration(&row);
        }

        inputs.reexports = self
            .column_strings(
                query(REEXPORTS_QUERY).param("repo_names", repo_names),
                "reexport",
                "Failed to read what the Rust files re-export",
            )
            .await?;

        let mut rows = self
            .graph
            .execute(
                query(STORED_QUERY)
                    .param("repo_name", repo_name)
                    .param("repo_names", repo_names),
            )
            .await
            .context("Failed to read the IMPLEMENTS edges of the Rust types")?;
        while let Some(row) = rows.next().await? {
            if let (Some(source), Some(target)) = (uuid_of(&row, "source"), uuid_of(&row, "target"))
            {
                inputs.stored.insert(StoredEdge {
                    source,
                    rel_type: RelationshipType::Implements.to_string(),
                    target,
                });
            }
        }
        Ok(inputs)
    }

    async fn write_trait_impls(&self, added: &[(Uuid, Uuid)], stale: &[StoredEdge]) -> Result<()> {
        let pairs: Vec<(String, String)> = added
            .iter()
            .map(|(source, target)| (source.to_string(), target.to_string()))
            .collect();
        for chunk in pairs.chunks(RELATIONSHIP_CHUNK_SIZE) {
            create_relationship_chunk(self, RelationshipType::Implements, chunk).await?;
        }
        self.delete_edges(stale).await
    }
}

impl TraitImplInputs {
    /// Add a row of [`TYPES_QUERY`].
    fn add_declaration(&mut self, row: &Row) {
        let (Some(uuid), Ok(name), Ok(fqn), Ok(kind)) = (
            uuid_of(row, "uuid"),
            row.get::<String>("name"),
            row.get::<String>("fqn"),
            row.get::<String>("kind"),
        ) else {
            return;
        };
        if kind == EntityKind::CargoPackage.to_string() {
            self.crates.insert(name.replace('-', "_"));
            return;
        }
        // A library may be called otherwise than its package.
        let crate_name = fqn.split("::").next().filter(|first| *first != fqn);
        self.crates.extend(crate_name.map(str::to_string));
        self.types.entry(name).or_default().push(RustTypeRow {
            uuid,
            fqn,
            is_trait: kind == EntityKind::RustTrait.to_string(),
            is_local: row.get("is_local").unwrap_or_default(),
        });
    }
}

fn uuid_of(row: &Row, column: &str) -> Option<Uuid> {
    Uuid::parse_str(&row.get::<String>(column).ok()?).ok()
}
