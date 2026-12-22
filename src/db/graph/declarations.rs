//! What the files of a repository declare, and the edges its entities hold:
//! what an incremental run needs to bind again the references of the files it
//! did not re-index (issues #192, #193, see `crate::pipeline::rebind`).

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use neo4rs::{BoltType, query};
use uuid::Uuid;

use super::GraphDb;
use crate::models::ResolutionEntity;

/// Sources or edges per query.
const EDGE_BATCH: usize = 5_000;

/// An edge between two entities of the graph.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoredEdge {
    pub source: Uuid,
    /// The wire name of its type (`CALLS`).
    pub rel_type: String,
    pub target: Uuid,
    pub target_name: String,
    pub target_fqn: String,
}

/// An entity as other files refer to it: its position in its file aside, so
/// that an edit moving it down declares nothing new.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Declaration {
    pub file_path: String,
    pub fqn: String,
    pub name: String,
    pub kind: String,
    /// `""` for an entity without a signature.
    pub signature: String,
    /// The default export of a JavaScript or TypeScript module, `""` for
    /// anything else.
    pub default_export: String,
    /// The module a re-export takes it from, `""` for anything else.
    pub alias_module_path: String,
}

impl From<&ResolutionEntity> for Declaration {
    fn from(entity: &ResolutionEntity) -> Self {
        Self {
            file_path: entity.file_path.clone(),
            fqn: entity.fqn.clone(),
            name: entity.name.clone(),
            kind: entity.kind.to_string(),
            signature: entity.signature.clone().unwrap_or_default(),
            default_export: entity.default_export.clone().unwrap_or_default(),
            alias_module_path: entity.alias_module_path.clone().unwrap_or_default(),
        }
    }
}

/// The simple names of the supertypes of each type, by its file and FQN.
pub type Supertypes = HashMap<(String, String), BTreeSet<String>>;

#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait DeclarationExt {
    /// What the files `file_paths` (repo-relative) of `repo_name` declare.
    async fn declarations_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<BTreeSet<Declaration>>;
    /// The supertypes that the types of the files `file_paths` of
    /// `repo_name` are linked to: those no repository declares are not.
    async fn supertypes_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Supertypes>;
    /// Those of `names` that a type of `repo_name` has.
    async fn declared_types(&self, repo_name: &str, names: &[String]) -> Result<Vec<String>>;
    /// The edges leaving the entities `sources`.
    async fn edges_from(&self, sources: &[Uuid]) -> Result<HashSet<StoredEdge>>;
    async fn delete_edges(&self, edges: &[StoredEdge]) -> Result<()>;
    /// The FQNs of the entities `uuids`.
    async fn fqns_of(&self, uuids: &[Uuid]) -> Result<HashMap<Uuid, String>>;
}

impl DeclarationExt for GraphDb {
    async fn declarations_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<BTreeSet<Declaration>> {
        let mut declarations = BTreeSet::new();
        if file_paths.is_empty() {
            return Ok(declarations);
        }
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity)
                     WHERE e.repo_name = $repo_name AND e.file_path IN $file_paths
                     RETURN e.file_path AS file_path, coalesce(e.fqn, e.name) AS fqn,
                            e.name AS name, coalesce(e.kind, '') AS kind,
                            coalesce(e.signature, '') AS signature,
                            coalesce(e.default_export, '') AS default_export,
                            coalesce(e.alias_module_path, '') AS alias_module_path",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to read the declarations of the files to re-index")?;
        while let Some(row) = rows.next().await.context("Failed to fetch a declaration")? {
            let column = |name: &str| row.get::<String>(name).unwrap_or_default();
            declarations.insert(Declaration {
                file_path: column("file_path"),
                fqn: column("fqn"),
                name: column("name"),
                kind: column("kind"),
                signature: column("signature"),
                default_export: column("default_export"),
                alias_module_path: column("alias_module_path"),
            });
        }
        Ok(declarations)
    }

    async fn supertypes_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Supertypes> {
        let mut supertypes = Supertypes::new();
        if file_paths.is_empty() {
            return Ok(supertypes);
        }
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity)-[:EXTENDS|IMPLEMENTS]->(s:Entity)
                     WHERE e.repo_name = $repo_name AND e.file_path IN $file_paths
                     RETURN DISTINCT e.file_path AS file_path,
                            coalesce(e.fqn, e.name) AS fqn, s.name AS supertype",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to read the supertypes of the files to re-index")?;
        while let Some(row) = rows.next().await.context("Failed to fetch a supertype")? {
            if let (Ok(file_path), Ok(fqn), Ok(supertype)) =
                (row.get("file_path"), row.get("fqn"), row.get("supertype"))
            {
                supertypes
                    .entry((file_path, fqn))
                    .or_default()
                    .insert(supertype);
            }
        }
        Ok(supertypes)
    }

    async fn declared_types(&self, repo_name: &str, names: &[String]) -> Result<Vec<String>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let kinds: Vec<String> = crate::cli_tools::kinds::TYPE_KINDS
            .iter()
            .map(|kind| kind.to_string())
            .collect();
        self.column_strings(
            query(
                "MATCH (e:Entity {repo_name: $repo_name})
                 WHERE e.name IN $names AND e.kind IN $kinds
                 RETURN DISTINCT e.name AS name",
            )
            .param("repo_name", repo_name)
            .param("names", names)
            .param("kinds", kinds),
            "name",
            "Failed to look up the new supertypes",
        )
        .await
    }

    async fn edges_from(&self, sources: &[Uuid]) -> Result<HashSet<StoredEdge>> {
        let mut edges = HashSet::new();
        for batch in sources.chunks(EDGE_BATCH) {
            let uuids: Vec<String> = batch.iter().map(Uuid::to_string).collect();
            let mut rows = self
                .graph
                .execute(
                    query(
                        "UNWIND $uuids AS uuid
                         MATCH (:Entity {uuid: uuid})-[r]->(t:Entity)
                         RETURN DISTINCT uuid AS source, type(r) AS rel_type,
                                t.uuid AS target, t.name AS target_name,
                                coalesce(t.fqn, t.name) AS target_fqn",
                    )
                    .param("uuids", uuids),
                )
                .await
                .context("Failed to read the edges of the unchanged files")?;
            while let Some(row) = rows.next().await.context("Failed to fetch an edge")? {
                let uuid = |column: &str| Uuid::parse_str(&row.get::<String>(column).ok()?).ok();
                if let (Some(source), Some(target), Ok(rel_type)) =
                    (uuid("source"), uuid("target"), row.get("rel_type"))
                {
                    edges.insert(StoredEdge {
                        source,
                        rel_type,
                        target,
                        target_name: row.get("target_name").unwrap_or_default(),
                        target_fqn: row.get("target_fqn").unwrap_or_default(),
                    });
                }
            }
        }
        Ok(edges)
    }

    async fn delete_edges(&self, edges: &[StoredEdge]) -> Result<()> {
        for batch in edges.chunks(EDGE_BATCH) {
            let params: Vec<HashMap<String, BoltType>> = batch
                .iter()
                .map(|edge| {
                    HashMap::from([
                        ("source".to_string(), edge.source.to_string().into()),
                        ("rel_type".to_string(), edge.rel_type.clone().into()),
                        ("target".to_string(), edge.target.to_string().into()),
                    ])
                })
                .collect();
            self.graph
                .run(
                    query(
                        "UNWIND $edges AS e
                         MATCH (:Entity {uuid: e.source})-[r]->(:Entity {uuid: e.target})
                         WHERE type(r) = e.rel_type
                         DELETE r",
                    )
                    .param("edges", params),
                )
                .await
                .context("Failed to delete the edges that references no longer make")?;
        }
        Ok(())
    }

    async fn fqns_of(&self, uuids: &[Uuid]) -> Result<HashMap<Uuid, String>> {
        let mut fqns = HashMap::new();
        for batch in uuids.chunks(EDGE_BATCH) {
            let batch: Vec<String> = batch.iter().map(Uuid::to_string).collect();
            let mut rows = self
                .graph
                .execute(
                    query(
                        "UNWIND $uuids AS uuid
                         MATCH (e:Entity {uuid: uuid})
                         RETURN DISTINCT uuid, coalesce(e.fqn, e.name) AS fqn",
                    )
                    .param("uuids", batch),
                )
                .await
                .context("Failed to read the FQNs of the new targets")?;
            while let Some(row) = rows.next().await.context("Failed to fetch an FQN")? {
                if let (Ok(uuid), Ok(fqn)) = (row.get::<String>("uuid"), row.get("fqn"))
                    && let Ok(uuid) = Uuid::parse_str(&uuid)
                {
                    fqns.insert(uuid, fqn);
                }
            }
        }
        Ok(fqns)
    }
}
