//! Graph storage of the traits Rust types implement (issue #198).
//!
//! An `impl` block may be written in another file than its type and its
//! trait, so no re-indexed file alone tells which `IMPLEMENTS` edges are to
//! be made or deleted. Each Rust file keeps its blocks on its first entity
//! (`ParsedEntity::trait_impls`), and the edges are made from those of every
//! file (`crate::pipeline::ingest::resolve::trait_impls`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use neo4rs::{Row, query};
use uuid::Uuid;

use super::GraphDb;
use super::declarations::{DeclarationExt, StoredEdge};
use super::upsert::{
    Member, RELATIONSHIP_CHUNK_SIZE, RustFile, UpsertExt, create_relationship_chunk,
};
use crate::models::{EntityKind, RelationshipType, RustFileFacts};
use crate::pipeline::ingest::{CompiledFile, CompiledFiles, RootsOfFiles, Targets, roots_of_files};

/// A struct, enum, union or trait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustTypeRow {
    pub uuid: Uuid,
    pub fqn: String,
    pub is_trait: bool,
    /// Whether the repository linked declares it, not a dependency.
    pub is_local: bool,
}

/// What the `IMPLEMENTS` edges of a repository's Rust types are made from, and
/// the members to link anew. What a binary declares beside a library has the
/// name of its own crate in the paths and the FQNs (issue #297).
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
    /// The members of the types that a binary declares.
    pub members: Vec<Member>,
}

/// The implementations each Rust file recorded, `NULL` for one that did not,
/// and what tells its crates.
const RECORDED_QUERY: &str = "MATCH (e:Entity {repo_name: $repo_name})
     WHERE e.language = 'rust'
     WITH e.file_path AS file_path, collect(e.trait_impls) AS recorded,
          collect(e.targets) AS targets, collect(e.included_sources) AS included
     RETURN file_path, CASE size(recorded) WHEN 0 THEN NULL ELSE recorded[0] END AS trait_impls,
            targets[0] AS targets, included[0] AS included_sources";

const TYPES_QUERY: &str = "MATCH (e:Entity)
     WHERE e.repo_name IN $repo_names AND e.kind IN $kinds
     RETURN e.uuid AS uuid, e.name AS name, coalesce(e.fqn, e.name) AS fqn, e.kind AS kind,
            e.file_path AS file_path, e.repo_name = $repo_name AS is_local
     ORDER BY e.file_path, e.start_line, uuid";

const REEXPORTS_QUERY: &str = "MATCH (e:Entity)
     WHERE e.repo_name IN $repo_names AND e.reexports IS NOT NULL
     RETURN e.reexports AS reexports,
            CASE WHEN e.repo_name = $repo_name THEN e.file_path END AS file_path";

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
        let files = self.recorded_files(repo_name).await?;
        if files.is_empty() {
            return Ok(inputs);
        }
        let targets = Targets::of(&compiled_files(&files));
        for (path, file) in &files {
            let recorded = file.trait_impls.iter().flatten();
            inputs.complete &= file.trait_impls.is_some();
            inputs
                .trait_impls
                .extend(recorded.flat_map(|recorded| targets.implemented_in(path, recorded)));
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
        // FQN of a local type → its declarations, each with the file.
        let mut declared: BTreeMap<String, Vec<String>> = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            if let Some((fqn, file)) = inputs.add_declaration(&row, &targets) {
                declared.entry(fqn).or_default().push(file);
            }
        }
        inputs.members = self.members_apart(repo_name, declared, &targets).await?;

        let mut rows = self
            .graph
            .execute(
                query(REEXPORTS_QUERY)
                    .param("repo_name", repo_name)
                    .param("repo_names", repo_names),
            )
            .await
            .context("Failed to read what the Rust files re-export")?;
        let mut reexporting = Vec::new();
        while let Some(row) = rows.next().await? {
            reexporting.push(RustFile {
                path: row.get::<Option<String>>("file_path").ok().flatten(),
                facts: RustFileFacts {
                    reexports: row.get("reexports").unwrap_or_default(),
                    ..RustFileFacts::default()
                },
            });
        }
        let told = targets.told_by(&reexporting).into_iter();
        let told = told.flat_map(|facts| facts.reexports);
        inputs.reexports = targets.reexports().iter().cloned().chain(told).collect();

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

impl GraphDb {
    /// What each Rust file of `repo_name` recorded, by its path.
    async fn recorded_files(&self, repo_name: &str) -> Result<BTreeMap<String, RecordedFile>> {
        let mut rows = self
            .graph
            .execute(query(RECORDED_QUERY).param("repo_name", repo_name))
            .await
            .context("Failed to read what the Rust files recorded")?;
        let mut files = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            let recorded = RecordedFile::of(&row);
            files.insert(row.get("file_path").unwrap_or_default(), recorded);
        }
        Ok(files)
    }

    /// [`roots_of_files`] of `repo_name`, as the graph holds it.
    pub(crate) async fn roots_of_rust_files(&self, repo_name: &str) -> Result<RootsOfFiles> {
        let files = self.recorded_files(repo_name).await?;
        Ok(roots_of_files(&compiled_files(&files)))
    }

    /// The members of the types of `repo_name` that a binary declares, each to
    /// link to those of its own crates: the library may have a type of that FQN
    /// too, or only its members. `declared` holds the files declaring each.
    async fn members_apart(
        &self,
        repo_name: &str,
        mut declared: BTreeMap<String, Vec<String>>,
        targets: &Targets,
    ) -> Result<Vec<Member>> {
        declared.retain(|_, files| files.iter().any(|file| targets.is_of_binaries(file)));
        if declared.is_empty() {
            return Ok(Vec::new());
        }
        let fqns: Vec<String> = declared.keys().cloned().collect();
        let files: BTreeSet<&String> = declared.values().flatten().collect();
        let members = self.members_of(repo_name, &fqns).await?;
        let members = members.into_iter().map(|(uuid, file)| Member {
            uuid,
            within: String::new(),
            apart: files
                .iter()
                .filter(|declaring| targets.are_apart(&file, declaring))
                .map(|declaring| declaring.to_string())
                .collect(),
        });
        Ok(members.collect())
    }
}

/// What a Rust file recorded.
struct RecordedFile {
    trait_impls: Option<Vec<String>>,
    targets: Vec<String>,
    included: Vec<String>,
}

impl RecordedFile {
    /// That of a row of [`RECORDED_QUERY`].
    fn of(row: &Row) -> Self {
        let list = |column: &str| row.get::<Option<Vec<String>>>(column).ok().flatten();
        Self {
            trait_impls: list("trait_impls"),
            targets: list("targets").unwrap_or_default(),
            included: list("included_sources").unwrap_or_default(),
        }
    }
}

fn compiled_files(files: &BTreeMap<String, RecordedFile>) -> CompiledFiles<'_> {
    let compiled = files.iter().map(|(path, file)| {
        let file = CompiledFile {
            targets: &file.targets,
            included: &file.included,
        };
        (path.as_str(), file)
    });
    compiled.collect()
}

impl TraitImplInputs {
    /// Add a row of [`TYPES_QUERY`]. The FQN and the file of a type of the
    /// repository.
    fn add_declaration(&mut self, row: &Row, targets: &Targets) -> Option<(String, String)> {
        let column = |name: &str| row.get::<String>(name).ok();
        let uuid = uuid_of(row, "uuid")?;
        let (name, declared, kind) = (column("name")?, column("fqn")?, column("kind")?);
        if kind == EntityKind::CargoPackage.to_string() {
            self.crates.insert(name.replace('-', "_"));
            return None;
        }
        let is_local = row.get("is_local").unwrap_or_default();
        let file = column("file_path").filter(|_| is_local);
        let fqn = match &file {
            Some(file) => targets.fqn(file, &declared).into_owned(),
            None => declared.clone(),
        };
        // A library may be called otherwise than its package.
        let crate_name = fqn.split("::").next().filter(|first| *first != fqn);
        self.crates.extend(crate_name.map(str::to_string));
        self.types.entry(name).or_default().push(RustTypeRow {
            uuid,
            fqn,
            is_trait: kind == EntityKind::RustTrait.to_string(),
            is_local,
        });
        file.map(|file| (declared, file))
    }
}

fn uuid_of(row: &Row, column: &str) -> Option<Uuid> {
    Uuid::parse_str(&row.get::<String>(column).ok()?).ok()
}
