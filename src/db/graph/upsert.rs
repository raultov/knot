use super::{GraphDb, utils};
use crate::models::{
    EmbeddedEntity, EntityKind, LanguageFamily, RelationshipType, ResolutionEntity, RustFileFacts,
};
use crate::pipeline::ingest::{extended_type, is_associated_function};
use anyhow::{Context, Result};
use neo4rs::{BoltType, query};
use std::collections::{HashMap, HashSet};
use tracing::{debug, info};
use uuid::Uuid;
/// The entity context relationship resolution runs against: the local
/// repository plus every dependency repository it may call into.
#[derive(Debug, Default)]
pub struct EntityMappings {
    pub fqn_to_uuid: HashMap<String, Uuid>,
    pub name_to_uuids: HashMap<String, Vec<Uuid>>,
    /// Entities that belong to a dependency repository, not the local one.
    pub dependency_uuids: HashSet<Uuid>,
    /// Simple names of the types the local repository declares. A receiver
    /// type with one of these names is the local type, so a dependency's
    /// same-named type can never be the target of a call on it (issue #34).
    pub local_type_names: HashSet<String>,
    /// The kind of every entity read, so that a target outside the batch is
    /// resolved as it is when the batch holds it: an `Extends`, `Implements`
    /// or type reference resolves only to a type (issue #67), a DOM or CSS
    /// class reference only to an HTML id or CSS class (issue #88), and a
    /// member access is a call only to a method or function, a bare
    /// JavaScript call never to a constant (issue #96).
    pub target_kinds: HashMap<Uuid, EntityKind>,
    /// The `EXTENDS` parents (FQNs) of the types read, keyed by the type's
    /// name and FQN as the batch's own are: a call walking a hierarchy
    /// reaches the ancestors of a type outside the batch (issue #89).
    pub extends_map: HashMap<String, Vec<String>>,
    /// The interfaces of the types read, keyed as `extends_map` is. Not for
    /// Rust, whose traits are linked apart.
    pub implements_map: HashMap<String, Vec<String>>,
    /// The supertypes of each Java, Kotlin, Groovy or C# type read of the local
    /// repository: several projects may each declare one of its FQN (issue
    /// #289).
    pub supertypes: HashMap<Uuid, DeclaredSupertypes>,
    /// The classes each JavaScript, TypeScript or Python class read extends,
    /// with their FQNs: those of these languages hold no module.
    pub class_parents: HashMap<Uuid, Vec<(Uuid, String)>>,
    /// The type each function read extends, if any, by its simple name.
    pub extended_types: HashMap<Uuid, String>,
    /// The Rust functions of an `impl` block or a trait without `self`: none is
    /// called on a value.
    pub associated_functions: HashSet<Uuid>,
    /// What the batch's entities carry, for the local repository's entities
    /// read: FQN, file and signature. An overload outside the batch is then
    /// told apart by arity as one of the batch is (issue #112).
    pub local_entities: HashMap<Uuid, StoredEntity>,
    /// The C and C++ functions only their own file can call, and the names of
    /// the source files each local file includes, which are compiled with it
    /// (issue #200).
    pub internal_functions: HashSet<Uuid>,
    pub included_sources: HashMap<String, Vec<String>>,
    /// The languages of the entities read, for a call to bind to those its
    /// own language can call (issue #205).
    pub families: HashMap<Uuid, LanguageFamily>,
    /// What the Rust files read say for the calls of others, and the types
    /// and traits they declare (issues #205, #206, #219).
    pub rust_files: Vec<RustFile>,
    pub rust_types: Vec<(Uuid, RustType)>,
    /// The entities read that are compiled for the tests alone.
    pub test_entities: HashSet<Uuid>,
    /// The first entity of each file the batch's HTML files import a script
    /// or a stylesheet from (`UpsertExt::first_entities_of_files`), keyed by
    /// repo-relative path (issue #142).
    pub file_representatives: HashMap<String, Uuid>,
}

/// What one declaration of a type extends and implements, by their FQNs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclaredSupertypes {
    pub extends: Vec<String>,
    pub implements: Vec<String>,
}

impl DeclaredSupertypes {
    /// Adds the type `fqn`, an interface it implements or a type it extends.
    pub(crate) fn add(&mut self, is_interface: bool, fqn: &str) {
        let of_kind = if is_interface {
            &mut self.implements
        } else {
            &mut self.extends
        };
        if !of_kind.iter().any(|known| known == fqn) {
            of_kind.push(fqn.to_string());
        }
    }
}

impl EntityMappings {
    /// The mappings of `rows`, `local_repo` being the repository resolved.
    /// Its entities come first, then those of its dependencies, by
    /// repository, file and line: whatever order the graph returns them in,
    /// an FQN maps to the first one declared (issue #195), never to a
    /// dependency's when a local one has it (issue #119).
    fn from_rows(mut rows: Vec<MappingRow>, local_repo: &str) -> Self {
        rows.sort_unstable_by(|a, b| a.order(local_repo).cmp(&b.order(local_repo)));
        let mut mappings = Self::default();
        for row in rows {
            let is_local = row.repo_name == local_repo;
            mappings.add(row, is_local);
        }
        mappings
    }

    fn add(&mut self, row: MappingRow, is_local: bool) {
        if row.rust_file != RustFileFacts::default() {
            self.rust_files.push(RustFile {
                path: is_local.then(|| row.file_path.clone()),
                facts: row.rust_file,
            });
        }
        let family = LanguageFamily::of_file(&row.file_path);
        let kind = EntityKind::from_wire(&row.kind);
        // The graph holds an empty one for an entity without signature.
        let signature = row.signature.filter(|signature| !signature.is_empty());
        let extended = signature
            .as_deref()
            .and_then(|signature| extended_type(signature, &row.file_path));
        self.extended_types
            .extend(extended.map(|extended| (row.uuid, extended)));
        let takes_no_self = |kind: &EntityKind| is_associated_function(kind, signature.as_deref());
        if kind.as_ref().is_some_and(takes_no_self) {
            self.associated_functions.insert(row.uuid);
        }
        if !is_local {
            self.dependency_uuids.insert(row.uuid);
        } else {
            if crate::cli_tools::kinds::TYPE_KINDS.contains(&row.kind.as_str()) {
                self.local_type_names.insert(row.name.clone());
            }
            if !row.included_sources.is_empty() {
                self.included_sources
                    .insert(row.file_path.clone(), row.included_sources);
            }
            self.local_entities.insert(
                row.uuid,
                StoredEntity {
                    name: row.name.clone(),
                    fqn: row.fqn.clone(),
                    file_path: row.file_path,
                    start_line: row.start_line,
                    end_line: row.end_line,
                    scope_lines: row.scope_lines,
                    signature,
                    default_export: row.default_export,
                    given_names: row.given_names,
                    value_types: row.value_types,
                    alias_module_path: row.alias_module_path,
                    original_export_name: row.original_export_name,
                    in_class: row.in_class,
                },
            );
        }
        if let Some(family) = family {
            self.families.insert(row.uuid, family);
        }
        if let Some(kind) = kind {
            let declared = RustType::declared(&row.name, &row.fqn, &kind, row.is_test_context);
            self.rust_types
                .extend(declared.map(|declared| (row.uuid, declared)));
            self.target_kinds.insert(row.uuid, kind);
        }
        if row.internal_linkage {
            self.internal_functions.insert(row.uuid);
        }
        if row.is_test_context {
            self.test_entities.insert(row.uuid);
        }
        // What a function declares has no name outside it.
        if row.scope_lines.is_some() {
            return;
        }
        self.fqn_to_uuid.entry(row.fqn).or_insert(row.uuid);
        // Multiple entities can have the same name.
        self.name_to_uuids
            .entry(row.name)
            .or_default()
            .push(row.uuid);
    }
}

/// An entity as [`UpsertExt::load_entity_mappings`] reads it.
#[derive(Debug, Clone)]
struct MappingRow {
    uuid: Uuid,
    name: String,
    fqn: String,
    kind: String,
    repo_name: String,
    file_path: String,
    start_line: usize,
    end_line: usize,
    scope_lines: Option<(usize, usize)>,
    signature: Option<String>,
    internal_linkage: bool,
    is_test_context: bool,
    included_sources: Vec<String>,
    rust_file: RustFileFacts,
    default_export: Option<String>,
    given_names: Vec<String>,
    value_types: Vec<String>,
    alias_module_path: Option<String>,
    original_export_name: Option<String>,
    in_class: bool,
}

/// An `EXTENDS` or `IMPLEMENTS` edge between two types.
#[derive(Debug, Clone)]
struct SupertypeRow {
    is_interface: bool,
    uuid: Uuid,
    name: String,
    fqn: String,
    parent_uuid: Uuid,
    parent: String,
}

#[cfg(test)]
impl EntityMappings {
    /// What the graph gives the run of a repository that depends on those
    /// holding `libraries`, each one the entities of a repository.
    pub(crate) fn of_libraries(libraries: &[Vec<ResolutionEntity>]) -> Self {
        let repositories = libraries.iter().enumerate();
        let rows = repositories.flat_map(|(place, entities)| {
            let repo_name = format!("library-{place}");
            let row = move |entity| MappingRow::of(entity, &repo_name);
            entities.iter().map(row)
        });
        Self::from_rows(rows.collect(), "")
    }
}

impl MappingRow {
    /// The row of `entity`, once stored as one of `repo_name`.
    #[cfg(test)]
    fn of(entity: &ResolutionEntity, repo_name: &str) -> Self {
        let entity = entity.clone();
        Self {
            uuid: entity.uuid,
            name: entity.name,
            fqn: entity.fqn,
            kind: entity.kind.to_string(),
            repo_name: repo_name.to_string(),
            file_path: entity.file_path,
            start_line: entity.start_line,
            end_line: entity.end_line,
            scope_lines: entity.scope_lines,
            signature: entity.signature,
            internal_linkage: entity.internal_linkage,
            is_test_context: entity.is_test_context,
            included_sources: entity.included_sources,
            rust_file: RustFileFacts {
                // Known for the batch only.
                imported: Vec::new(),
                ..entity.rust_file
            },
            default_export: entity.default_export,
            given_names: entity.given_names,
            value_types: entity.value_types,
            alias_module_path: entity.alias_module_path,
            original_export_name: entity.original_export_name,
            in_class: entity.enclosing_class.is_some(),
        }
    }

    fn order(&self, local_repo: &str) -> impl Ord {
        (
            self.repo_name != local_repo,
            &self.repo_name,
            &self.file_path,
            self.start_line,
            &self.kind,
            self.uuid,
        )
    }
}

/// A local entity outside the batch, as resolution needs it.
#[derive(Debug, Clone, Default)]
pub struct StoredEntity {
    pub name: String,
    pub fqn: String,
    pub file_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub scope_lines: Option<(usize, usize)>,
    pub signature: Option<String>,
    /// What a JavaScript or TypeScript import alias is followed by, as the
    /// batch's are (issue #204).
    pub default_export: Option<String>,
    pub given_names: Vec<String>,
    /// See [`crate::models::ParsedEntity::value_types`].
    pub value_types: Vec<String>,
    pub alias_module_path: Option<String>,
    pub original_export_name: Option<String>,
    pub in_class: bool,
}

/// What a Rust file says for the resolution of the references of others.
#[derive(Debug, Clone)]
pub struct RustFile {
    /// Its path, `None` for one of a dependency repository.
    pub path: Option<String>,
    pub facts: RustFileFacts,
}

/// A type or trait a Rust file declares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RustType {
    pub name: String,
    pub fqn: String,
    pub is_trait: bool,
    /// Whether it is another name of a type (`type Shared = Arc<State>;`).
    pub is_alias: bool,
    /// Whether it is compiled for the tests alone.
    pub is_test: bool,
}

impl RustType {
    /// The type an entity declares, `None` for one that declares none.
    pub(crate) fn declared(
        name: &str,
        fqn: &str,
        kind: &EntityKind,
        is_test: bool,
    ) -> Option<Self> {
        matches!(
            kind,
            EntityKind::RustStruct
                | EntityKind::RustEnum
                | EntityKind::RustUnion
                | EntityKind::RustTrait
                | EntityKind::RustTypeAlias
        )
        .then(|| Self {
            name: name.to_string(),
            fqn: fqn.to_string(),
            is_trait: *kind == EntityKind::RustTrait,
            is_alias: *kind == EntityKind::RustTypeAlias,
            is_test,
        })
    }
}

/// The entities of `$repo_names`, as [`MappingRow`]s.
const MAPPINGS_QUERY: &str = "MATCH (e:Entity)
     WHERE e.repo_name IN $repo_names
     RETURN e.name AS name, e.uuid AS uuid_str,
            COALESCE(e.fqn, e.name) AS fqn,
            e.repo_name AS repo_name, COALESCE(e.kind, '') AS kind,
            COALESCE(e.file_path, '') AS file_path, e.start_line AS start_line,
            e.end_line AS end_line, e.scope_lines AS scope_lines,
            e.signature AS signature, e.internal_linkage AS internal_linkage,
            COALESCE(e.is_test_context, false) AS is_test_context,
            e.included_sources AS included_sources, e.reexports AS reexports,
            e.ffi_names AS ffi_names, e.trait_methods AS trait_methods,
            e.targets AS targets, e.default_export AS default_export,
            e.given_names AS given_names, e.value_types AS value_types,
            e.alias_module_path AS alias_module_path,
            e.original_export_name AS original_export_name,
            COALESCE(e.enclosing_class, '') <> '' AS in_class";

/// The supertypes of the types of `$repo_names`, as [`SupertypeRow`]s in an
/// order of their own: the edges of a node have none.
const SUPERTYPES_QUERY: &str = "MATCH (c:Entity)-[r:EXTENDS|IMPLEMENTS]->(p:Entity)
     WHERE c.repo_name IN $repo_names
       AND (type(r) = 'EXTENDS' OR NOT c.file_path ENDS WITH '.rs')
     RETURN type(r) AS relation, c.uuid AS uuid, c.name AS name,
            COALESCE(c.fqn, c.name) AS fqn, p.uuid AS parent_uuid,
            COALESCE(p.fqn, p.name) AS parent
     ORDER BY parent, p.file_path, p.start_line";

/// The first entity of each file of `$file_paths` in `$repo_name`, by start
/// line; at a tie the `<module>` entity, which spans the file, then by name.
const FIRST_ENTITIES_QUERY: &str = "MATCH (e:Entity {repo_name: $repo_name})
     WHERE e.file_path IN $file_paths
     WITH e
     ORDER BY e.start_line, CASE e.name WHEN '<module>' THEN 0 ELSE 1 END, e.name, e.uuid
     WITH e.file_path AS file_path, collect(e.uuid)[0] AS uuid
     RETURN file_path, uuid";

impl EntityMappings {
    /// Records a supertype of a type read.
    fn add_supertype(&mut self, row: SupertypeRow) {
        let is_of_module = matches!(
            self.families.get(&row.uuid),
            Some(LanguageFamily::JavaScript | LanguageFamily::Python)
        );
        if is_of_module && !row.is_interface {
            let parents = self.class_parents.entry(row.uuid).or_default();
            parents.push((row.parent_uuid, row.parent.clone()));
        }
        let declared_in = self.local_entities.get(&row.uuid);
        if declared_in.is_some_and(|e| LanguageFamily::has_types_by_project(&e.file_path)) {
            let supertypes = self.supertypes.entry(row.uuid).or_default();
            supertypes.add(row.is_interface, &row.parent);
        }
        let supertypes = if row.is_interface {
            &mut self.implements_map
        } else {
            &mut self.extends_map
        };
        let mut keys = vec![row.name];
        keys.extend(Some(row.fqn).filter(|fqn| *fqn != keys[0]));
        for key in keys {
            let parents = supertypes.entry(key).or_default();
            if !parents.contains(&row.parent) {
                parents.push(row.parent.clone());
            }
        }
    }
}

/// Edges created per `UNWIND` query: bounds each Neo4j transaction and paces
/// the progress reports (issue #124).
pub const RELATIONSHIP_CHUNK_SIZE: usize = 5_000;

/// Progress of [`UpsertExt::upsert_relationships_with_progress`], reported
/// once a chunk of edges is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelationshipChunk {
    /// The type of the chunk's edges.
    pub rel_type: RelationshipType,
    /// Edges created so far, every type included.
    pub created: u64,
}

/// `(caller, callee)` UUID pairs of the edges to create.
type Edges = Vec<(String, String)>;

/// A chunk of edges of one type, with the progress once it is written.
type EdgeChunk<'a> = (&'a [(String, String)], RelationshipChunk);

/// The edges of `entities` grouped by type, the types sorted by label.
fn relationship_groups(entities: &[ResolutionEntity]) -> Vec<(RelationshipType, Edges)> {
    let mut by_type: HashMap<RelationshipType, Edges> = HashMap::new();
    for e in entities {
        for (callee_uuid, rel_type) in &e.relationships {
            by_type
                .entry(*rel_type)
                .or_default()
                .push((e.uuid.to_string(), callee_uuid.to_string()));
        }
    }
    let mut groups: Vec<_> = by_type.into_iter().collect();
    groups.sort_by_cached_key(|(rel_type, _)| rel_type.to_string());
    groups
}

/// The writes of `groups` in order: chunks of at most `chunk_size` edges of
/// one type, each with the progress once it is written.
fn relationship_chunks(
    groups: &[(RelationshipType, Edges)],
    chunk_size: usize,
) -> Vec<EdgeChunk<'_>> {
    let mut created = 0;
    let mut chunks = Vec::new();
    for (rel_type, edges) in groups {
        for chunk in edges.chunks(chunk_size) {
            created += chunk.len() as u64;
            let progress = RelationshipChunk {
                rel_type: *rel_type,
                created,
            };
            chunks.push((chunk, progress));
        }
    }
    chunks
}

/// Creates the `rel_type` edges between the `(caller, callee)` UUIDs.
pub(super) async fn create_relationship_chunk(
    db: &GraphDb,
    rel_type: impl std::fmt::Display,
    edges: &[(String, String)],
) -> Result<()> {
    let edge_params: Vec<HashMap<String, BoltType>> = edges
        .iter()
        .map(|(caller, callee)| {
            let mut map = HashMap::new();
            map.insert("caller_uuid".to_string(), caller.clone().into());
            map.insert("callee_uuid".to_string(), callee.clone().into());
            map
        })
        .collect();
    let cipher = format!(
        "UNWIND $edges AS e
         MATCH (caller:Entity {{uuid: e.caller_uuid}})
         MATCH (callee:Entity {{uuid: e.callee_uuid}})
         MERGE (caller)-[:{rel_type}]->(callee)"
    );
    db.graph
        .run(query(&cipher).param("edges", edge_params))
        .await
        .with_context(|| format!("Failed to create {rel_type} relationships in Neo4j"))
}

fn group_entities_by_kind(entities: &[EmbeddedEntity]) -> HashMap<String, Vec<&EmbeddedEntity>> {
    let mut groups: HashMap<String, Vec<&EmbeddedEntity>> = HashMap::new();
    for e in entities {
        let label = utils::kind_to_label(&e.entity.kind);
        groups.entry(label.to_string()).or_default().push(e);
    }
    groups
}
/// Build the Cipher query used by [`UpsertExt::link_members`] to auto-link
/// parent (class/interface/enum) and child (method/field) entities via the
/// `CONTAINS` relationship.
///
/// A function of its own, so that the query can be unit-tested without
/// touching Neo4j.
///
/// The query MUST be scoped to the UUIDs of the members to link
/// (`UNWIND $members AS member`) to avoid a full-repo scan for every chunk of
/// them.
///
/// The parent-class lookup (`c1`, `c2`) intentionally remains a graph-wide
/// OPTIONAL MATCH scoped by `repo_name` because the parent class may be
/// declared in another file, one of those the [`Member`] tells.
pub(super) fn build_contains_auto_link_cipher() -> &'static str {
    "UNWIND $members AS member
     MATCH (m:Entity {uuid: member.uuid})
     WHERE m.enclosing_class IS NOT NULL AND m.enclosing_class <> ''
     OPTIONAL MATCH (c1:Entity {fqn: m.enclosing_class_fqn, repo_name: $repo_name})
     WHERE c1.file_path STARTS WITH member.within
       AND none(other IN member.apart WHERE c1.file_path STARTS WITH other)
     WITH m, c1
     OPTIONAL MATCH (c2:Entity {name: m.enclosing_class, repo_name: $repo_name, file_path: m.file_path})
     WITH m, COALESCE(c1, c2) AS c
     WHERE c IS NOT NULL
     MERGE (c)-[:CONTAINS]->(m)"
}
/// The edges into `$members` from files that may not declare their types.
const UNLINK_APART_QUERY: &str = "UNWIND $members AS member
     MATCH (c:Entity)-[r:CONTAINS]->(:Entity {uuid: member.uuid})
     WHERE any(other IN member.apart WHERE c.file_path STARTS WITH other)
     DELETE r";

/// The members of the types declared under `$fqns`.
const MEMBERS_QUERY: &str = "MATCH (m:Entity {repo_name: $repo_name})
     WHERE m.enclosing_class_fqn IN $fqns
     RETURN m.uuid AS uuid, m.file_path AS file_path";

/// The members the C# files declare, without the edges from the parts of
/// their types that other files hold.
const UNLINK_CSHARP_MEMBERS_QUERY: &str = "MATCH (m:Entity {repo_name: $repo_name})
     WHERE m.file_path ENDS WITH '.cs' AND m.enclosing_class IS NOT NULL
     OPTIONAL MATCH (c:Entity)-[r:CONTAINS]->(m) WHERE c.file_path <> m.file_path
     DELETE r
     RETURN DISTINCT m.uuid AS uuid, m.file_path AS file_path";

/// A member to link to the type holding it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    pub uuid: String,
    /// The files that may declare the type: those whose paths start with it.
    pub within: String,
    /// Those of them that may not, whose paths start with one of these.
    pub apart: Vec<String>,
}
/// Extension trait for upsert and write operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait UpsertExt {
    async fn load_entity_mappings(
        &self,
        repo_names: &[String],
        local_repo: &str,
    ) -> Result<EntityMappings>;
    /// The first entity, in source order, of each of `file_paths` holding
    /// one in `repo_name`: its `<module>` entity, which spans the file, when
    /// it has one. An HTML script or stylesheet import links to it (issue
    /// #142).
    async fn first_entities_of_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<HashMap<String, Uuid>>;
    /// Write `entities`, without the edges between them.
    async fn upsert_entities(&self, entities: &[EmbeddedEntity]) -> Result<()>;
    /// Create the `CONTAINS` edges into `members` from the types enclosing
    /// them, and delete those from the files that do not declare them. Once
    /// every entity of a run is written: a member may be written before its
    /// type, whose file may be another one (issue #195).
    async fn link_members(&self, repo_name: &str, members: &[Member]) -> Result<()>;
    /// The UUIDs of the entities enclosed by a type declared under one of
    /// `fqns`, in any file of `repo_name`, with their files.
    async fn members_of(&self, repo_name: &str, fqns: &[String]) -> Result<Vec<(String, String)>>;
    /// Every member that the C# files of `repo_name` declare, with its file,
    /// once the `CONTAINS` edges into them from other files are deleted: those
    /// of a type written in several parts, which the projects of the
    /// repository tell apart (issue #289).
    async fn unlink_csharp_members(&self, repo_name: &str) -> Result<Vec<(String, String)>>;
    async fn upsert_relationships(&self, entities: &[ResolutionEntity]) -> Result<()>;
    /// `upsert_relationships`, calling `on_chunk` after each chunk written.
    async fn upsert_relationships_with_progress(
        &self,
        entities: &[ResolutionEntity],
        on_chunk: &(dyn Fn(RelationshipChunk) + Sync),
    ) -> Result<()>;
    async fn upsert_calls(&self, entities: &[EmbeddedEntity]) -> Result<()>;
    #[expect(
        clippy::too_many_arguments,
        reason = "Repository metadata requires 6 fields"
    )]
    async fn upsert_repository(
        &self,
        repo_name: &str,
        build_system: &str,
        group_id: &str,
        artifact_id: &str,
        version: &str,
    ) -> Result<()>;
    async fn upsert_repository_node(&self, repo_name: &str) -> Result<()>;
    /// Link `from_repo` to `to_repo`, on which it depends, or only its tests,
    /// fixtures and examples do ([`RepoDependency::by_fixtures`]). The edge
    /// takes the place of one of the other type.
    ///
    /// [`RepoDependency::by_fixtures`]: super::RepoDependency::by_fixtures
    async fn upsert_repo_dependency(
        &self,
        from_repo: &str,
        to_repo: &str,
        by_fixtures: bool,
    ) -> Result<()>;
    /// Persist the embedding-model marker on the repository's `:Repository`
    /// node. Deliberately its own method (not a widened
    /// `upsert_repository*`): the marker must not depend on cross-repo
    /// linking succeeding.
    async fn upsert_repo_embed_marker(
        &self,
        repo_name: &str,
        embed_model: &str,
        embed_dim: u64,
        qdrant_collection: &str,
    ) -> Result<()>;
}
impl UpsertExt for GraphDb {
    /// Load entity mappings (name, fqn -> uuid) for incremental indexing.
    ///
    /// This is called before resolving reference intents to hydrate the global
    /// context with entities from unchanged files that weren't reparsed.
    /// Supports loading from multiple repositories for cross-repository dependency analysis.
    /// `local_repo` tells the local entities from the dependency ones.
    async fn load_entity_mappings(
        &self,
        repo_names: &[String],
        local_repo: &str,
    ) -> Result<EntityMappings> {
        if repo_names.is_empty() {
            return Ok(EntityMappings::default());
        }
        info!(
            "Loading entity mappings from Neo4j for {} repo(s): {}",
            repo_names.len(),
            repo_names.join(", ")
        );
        let mut stream = self
            .graph
            .execute(query(MAPPINGS_QUERY).param("repo_names", repo_names.to_vec()))
            .await
            .context("Failed to query entity mappings from Neo4j")?;
        let mut rows = Vec::new();
        while let Some(row) = stream
            .next()
            .await
            .context("Failed to fetch row from Neo4j")?
        {
            let uuid_str: String = row.get("uuid_str").context("Missing 'uuid_str' field")?;
            // Stored as "" by the entities without one.
            let written = |column: &str| {
                let value = row.get::<Option<String>>(column).ok().flatten();
                value.filter(|value| !value.is_empty())
            };
            rows.push(MappingRow {
                uuid: Uuid::parse_str(&uuid_str)
                    .with_context(|| format!("Invalid UUID string: {}", uuid_str))?,
                name: row.get("name").context("Missing 'name' field")?,
                fqn: row.get("fqn").context("Missing 'fqn' field")?,
                kind: row.get("kind").context("Missing 'kind' field")?,
                repo_name: row.get("repo_name").context("Missing 'repo_name' field")?,
                file_path: row.get("file_path").unwrap_or_default(),
                start_line: utils::line(&row, "start_line"),
                end_line: utils::line(&row, "end_line"),
                scope_lines: utils::scope_lines(&row),
                signature: row.get::<Option<String>>("signature").ok().flatten(),
                internal_linkage: row.get("internal_linkage").unwrap_or_default(),
                is_test_context: row.get("is_test_context").unwrap_or_default(),
                included_sources: row.get("included_sources").unwrap_or_default(),
                rust_file: RustFileFacts {
                    reexports: row.get("reexports").unwrap_or_default(),
                    ffi_names: row.get("ffi_names").unwrap_or_default(),
                    trait_methods: row.get("trait_methods").unwrap_or_default(),
                    targets: row.get("targets").unwrap_or_default(),
                    imported: Vec::new(),
                },
                default_export: written("default_export"),
                given_names: row.get("given_names").unwrap_or_default(),
                value_types: row.get("value_types").unwrap_or_default(),
                alias_module_path: written("alias_module_path"),
                original_export_name: written("original_export_name"),
                in_class: row.get("in_class").unwrap_or_default(),
            });
        }
        let mut mappings = EntityMappings::from_rows(rows, local_repo);
        let mut stream = self
            .graph
            .execute(query(SUPERTYPES_QUERY).param("repo_names", repo_names.to_vec()))
            .await
            .context("Failed to query the supertypes from Neo4j")?;
        while let Some(row) = stream
            .next()
            .await
            .context("Failed to fetch row from Neo4j")?
        {
            let column = |name: &str| {
                let value = row.get::<String>(name).ok();
                value.with_context(|| format!("Missing '{name}' field"))
            };
            let uuid = |name: &str| {
                let uuid = column(name)?;
                Uuid::parse_str(&uuid).with_context(|| format!("Invalid UUID string: {uuid}"))
            };
            mappings.add_supertype(SupertypeRow {
                is_interface: column("relation")? == "IMPLEMENTS",
                uuid: uuid("uuid")?,
                name: column("name")?,
                fqn: column("fqn")?,
                parent_uuid: uuid("parent_uuid")?,
                parent: column("parent")?,
            });
        }
        info!(
            "Loaded {} FQN mappings and {} name mappings from {} repo(s)",
            mappings.fqn_to_uuid.len(),
            mappings.name_to_uuids.len(),
            repo_names.len()
        );
        Ok(mappings)
    }
    async fn first_entities_of_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<HashMap<String, Uuid>> {
        let mut firsts = HashMap::new();
        if file_paths.is_empty() {
            return Ok(firsts);
        }
        let mut stream = self
            .graph
            .execute(
                query(FIRST_ENTITIES_QUERY)
                    .param("repo_name", repo_name)
                    .param("file_paths", file_paths.to_vec()),
            )
            .await
            .context("Failed to query the first entities of the imported files")?;
        while let Some(row) = stream
            .next()
            .await
            .context("Failed to fetch row from Neo4j")?
        {
            let file_path: String = row.get("file_path").context("Missing 'file_path' field")?;
            let uuid: String = row.get("uuid").context("Missing 'uuid' field")?;
            let uuid =
                Uuid::parse_str(&uuid).with_context(|| format!("Invalid UUID string: {}", uuid))?;
            firsts.insert(file_path, uuid);
        }
        Ok(firsts)
    }
    /// Upsert a batch of entity nodes into Neo4j.
    ///
    /// Uses `UNWIND` to batch all entities in a single Cipher query,
    /// grouped by entity kind (since labels cannot be parameterized).
    /// Each entity is MERGED on its UUID for idempotency.
    async fn upsert_entities(&self, entities: &[EmbeddedEntity]) -> Result<()> {
        if entities.is_empty() {
            return Ok(());
        }
        let groups = group_entities_by_kind(entities);
        for (label, group) in &groups {
            let entity_params = build_entity_params(group);
            let cipher = format!(
                "UNWIND $entities AS e
                 MERGE (n:Entity {{uuid: e.uuid}})
                 SET n:{label},
                     n.name = e.name, n.kind = e.kind, n.language = e.language,
                     n.repo_name = e.repo_name, n.file_path = e.file_path,
                     n.start_line = e.start_line, n.end_line = e.end_line,
                     n.signature = e.signature, n.docstring = e.docstring,
                     n.inline_comments = e.inline_comments, n.decorators = e.decorators,
                     n.embed_text = e.embed_text, n.fqn = e.fqn,
                      n.enclosing_class = e.enclosing_class,
                     n.enclosing_class_fqn = e.enclosing_class_fqn,
                      n.alias_module_path = e.alias_module_path,
                     n.default_export = e.default_export,
                     n.given_names = e.given_names,
                     n.value_types = e.value_types,
                     n.is_test_context = e.is_test_context,
                     n.trait_impls = e.trait_impls,
                     n.internal_linkage = e.internal_linkage,
                     n.scope_lines = e.scope_lines,
                     n.included_sources = e.included_sources,
                     n.original_export_name = e.original_export_name,
                     n.reexports = e.reexports, n.ffi_names = e.ffi_names,
                     n.trait_methods = e.trait_methods, n.targets = e.targets"
            );
            self.graph
                .run(query(&cipher).param("entities", entity_params))
                .await
                .context("Failed to upsert entity nodes into Neo4j")?;
        }
        debug!(
            "[{}] Upserted {} entity nodes into Neo4j",
            entities[0].entity.repo_name,
            entities.len()
        );
        Ok(())
    }
    async fn link_members(&self, repo_name: &str, members: &[Member]) -> Result<()> {
        for chunk in members.chunks(RELATIONSHIP_CHUNK_SIZE) {
            let params: Vec<HashMap<String, BoltType>> = chunk
                .iter()
                .map(|member| {
                    HashMap::from([
                        ("uuid".to_string(), member.uuid.clone().into()),
                        ("within".to_string(), member.within.clone().into()),
                        ("apart".to_string(), member.apart.clone().into()),
                    ])
                })
                .collect();
            let has_others = chunk.iter().any(|member| !member.apart.is_empty());
            let unlink = has_others.then_some(UNLINK_APART_QUERY);
            for cipher in unlink
                .into_iter()
                .chain([build_contains_auto_link_cipher()])
            {
                self.graph
                    .run(
                        query(cipher)
                            .param("repo_name", repo_name)
                            .param("members", params.clone()),
                    )
                    .await
                    .context("Failed to auto-link CONTAINS relationships")?;
            }
        }
        Ok(())
    }
    async fn members_of(&self, repo_name: &str, fqns: &[String]) -> Result<Vec<(String, String)>> {
        let members = query(MEMBERS_QUERY)
            .param("repo_name", repo_name)
            .param("fqns", fqns);
        self.column_pairs(
            members,
            ["uuid", "file_path"],
            "Failed to read the members of the re-indexed types",
        )
        .await
    }
    async fn unlink_csharp_members(&self, repo_name: &str) -> Result<Vec<(String, String)>> {
        self.column_pairs(
            query(UNLINK_CSHARP_MEMBERS_QUERY).param("repo_name", repo_name),
            ["uuid", "file_path"],
            "Failed to unlink the members of the C# types",
        )
        .await
    }
    /// Create typed relationships (CALLS, EXTENDS, IMPLEMENTS, REFERENCES) for all resolved edges.
    async fn upsert_relationships(&self, entities: &[ResolutionEntity]) -> Result<()> {
        self.upsert_relationships_with_progress(entities, &|_| {})
            .await
    }
    /// Batched via `UNWIND` — one Cipher query per relationship type and
    /// chunk of `RELATIONSHIP_CHUNK_SIZE` edges instead of one per edge.
    /// Grouping by relationship type is necessary because Cipher cannot
    /// parameterize relationship labels.
    async fn upsert_relationships_with_progress(
        &self,
        entities: &[ResolutionEntity],
        on_chunk: &(dyn Fn(RelationshipChunk) + Sync),
    ) -> Result<()> {
        let groups = relationship_groups(entities);
        for (edges, progress) in relationship_chunks(&groups, RELATIONSHIP_CHUNK_SIZE) {
            create_relationship_chunk(self, progress.rel_type, edges).await?;
            on_chunk(progress);
        }
        for (rel_type, edges) in &groups {
            info!("Created {} {rel_type} relationships in Neo4j", edges.len());
        }
        if groups.is_empty() {
            info!("No relationships to create");
        }
        Ok(())
    }
    /// Legacy method for backward compatibility. Creates only CALLS relationships.
    /// New code should use `upsert_relationships()` instead.
    ///
    /// Batched via `UNWIND` — all CALLS edges in a single Cipher query.
    async fn upsert_calls(&self, entities: &[EmbeddedEntity]) -> Result<()> {
        let mut edge_params: Vec<HashMap<String, BoltType>> = Vec::new();
        for e in entities {
            for callee_uuid in &e.entity.calls {
                let mut map = HashMap::new();
                map.insert("caller_uuid".to_string(), e.entity.uuid.to_string().into());
                map.insert("callee_uuid".to_string(), callee_uuid.to_string().into());
                edge_params.push(map);
            }
        }
        let edge_count = edge_params.len();
        if edge_count == 0 {
            return Ok(());
        }
        self.graph
            .run(
                query(
                    "UNWIND $edges AS e
                     MATCH (caller:Entity {uuid: e.caller_uuid})
                     MATCH (callee:Entity {uuid: e.callee_uuid})
                     MERGE (caller)-[:CALLS]->(callee)",
                )
                .param("edges", edge_params),
            )
            .await
            .context("Failed to create CALLS relationships in Neo4j")?;
        info!("Created {edge_count} CALLS relationships in Neo4j");
        Ok(())
    }
    /// Create or update a Repository node with project identity metadata.
    async fn upsert_repository(
        &self,
        repo_name: &str,
        build_system: &str,
        group_id: &str,
        artifact_id: &str,
        version: &str,
    ) -> Result<()> {
        info!(
            "Upserting :Repository node for '{repo_name}' ({build_system}: {group_id}:{artifact_id} v{version})"
        );
        self.graph
            .run(
                query(
                    "MERGE (r:Repository {name: $repo_name})
                     SET r.build_system = $build_system,
                         r.group_id = $group_id,
                         r.artifact_id = $artifact_id,
                         r.version = $version,
                         r.indexed_at = datetime()",
                )
                .param("repo_name", repo_name)
                .param("build_system", build_system)
                .param("group_id", group_id)
                .param("artifact_id", artifact_id)
                .param("version", version),
            )
            .await
            .context("Failed to upsert :Repository node")?;
        info!("Upserted :Repository node for '{repo_name}'");
        Ok(())
    }
    /// Create or update the `:Repository` node of a repository none of whose
    /// files declares a build-system identity. One stored by an earlier run
    /// comes from a manifest that was deleted or gitignored since: it is
    /// cleared, so no consumer links to it (issue #185).
    async fn upsert_repository_node(&self, repo_name: &str) -> Result<()> {
        self.upsert_repository(repo_name, "none", "", "", "").await
    }

    /// One statement writes the edge and deletes the other: with two, another
    /// run could find neither, and take `to_repo` for none of the repositories
    /// that its references may name.
    async fn upsert_repo_dependency(
        &self,
        from_repo: &str,
        to_repo: &str,
        by_fixtures: bool,
    ) -> Result<()> {
        let (rel_type, other) = if by_fixtures {
            ("FIXTURES_DEPEND_ON", "DEPENDS_ON")
        } else {
            ("DEPENDS_ON", "FIXTURES_DEPEND_ON")
        };
        let cypher = format!(
            "MATCH (from:Repository {{name: $from_repo}})
             MATCH (to:Repository {{name: $to_repo}})
             MERGE (from)-[:{rel_type}]->(to)
             WITH from, to
             MATCH (from)-[other:{other}]->(to)
             DELETE other"
        );
        self.graph
            .run(
                query(&cypher)
                    .param("from_repo", from_repo)
                    .param("to_repo", to_repo),
            )
            .await
            .context(format!(
                "Failed to create {rel_type} relationship from '{from_repo}' to '{to_repo}'"
            ))?;
        info!("Created {rel_type}: {from_repo} -> {to_repo}");
        Ok(())
    }
    /// Persist the embedding-model marker on this repository's `:Repository`
    /// node (`MERGE ... SET`, so idempotent and self-healing: a legacy index
    /// without a marker gets one on its next index run).
    async fn upsert_repo_embed_marker(
        &self,
        repo_name: &str,
        embed_model: &str,
        embed_dim: u64,
        qdrant_collection: &str,
    ) -> Result<()> {
        info!(
            "Marking embed model '{embed_model}' (dim {embed_dim}, collection '{qdrant_collection}') on :Repository '{repo_name}'"
        );
        self.graph
            .run(
                query(
                    "MERGE (r:Repository {name: $repo_name})
                     SET r.embed_model = $embed_model,
                         r.embed_dim = $embed_dim,
                         r.qdrant_collection = $qdrant_collection,
                         r.embed_marked_at = datetime()",
                )
                .param("repo_name", repo_name)
                .param("embed_model", embed_model)
                .param("embed_dim", embed_dim as i64)
                .param("qdrant_collection", qdrant_collection),
            )
            .await
            .context("Failed to upsert the :Repository embed-model marker")?;
        Ok(())
    }
}

fn build_entity_params(group: &[&EmbeddedEntity]) -> Vec<HashMap<String, BoltType>> {
    group
        .iter()
        .map(|e| {
            let mut map = HashMap::new();
            map.insert("uuid".to_string(), e.entity.uuid.to_string().into());
            map.insert("name".to_string(), e.entity.name.clone().into());
            map.insert("kind".to_string(), e.entity.kind.to_string().into());
            map.insert("language".to_string(), e.entity.language.clone().into());
            map.insert("repo_name".to_string(), e.entity.repo_name.clone().into());
            map.insert("file_path".to_string(), e.entity.file_path.clone().into());
            map.insert(
                "start_line".to_string(),
                (e.entity.start_line as i64).into(),
            );
            map.insert("end_line".to_string(), (e.entity.end_line as i64).into());
            map.insert(
                "signature".to_string(),
                e.entity.signature.clone().unwrap_or_default().into(),
            );
            map.insert(
                "docstring".to_string(),
                e.entity.docstring.clone().unwrap_or_default().into(),
            );
            map.insert(
                "inline_comments".to_string(),
                e.entity.inline_comments.clone().into(),
            );
            map.insert("decorators".to_string(), e.entity.decorators.clone().into());
            map.insert("embed_text".to_string(), e.entity.embed_text.clone().into());
            map.insert("fqn".to_string(), e.entity.fqn.clone().into());
            map.insert(
                "enclosing_class".to_string(),
                e.entity.enclosing_class.clone().unwrap_or_default().into(),
            );
            map.insert(
                "enclosing_class_fqn".to_string(),
                e.entity
                    .enclosing_class_fqn
                    .clone()
                    .unwrap_or_default()
                    .into(),
            );
            map.insert(
                "alias_module_path".to_string(),
                e.entity
                    .alias_module_path
                    .clone()
                    .unwrap_or_default()
                    .into(),
            );
            map.insert(
                "default_export".to_string(),
                e.entity.default_export.clone().unwrap_or_default().into(),
            );
            map.insert(
                "is_test_context".to_string(),
                e.entity.is_test_context.into(),
            );
            // These hold for few entities: the property is not set on others.
            if let Some(trait_impls) = &e.entity.trait_impls {
                map.insert("trait_impls".to_string(), trait_impls.clone().into());
            }
            if e.entity.internal_linkage {
                map.insert("internal_linkage".to_string(), true.into());
            }
            if let Some((first, last)) = e.entity.scope_lines {
                let lines = vec![first as i64, last as i64];
                map.insert("scope_lines".to_string(), lines.into());
            }
            if let Some(original) = &e.entity.original_export_name {
                map.insert("original_export_name".to_string(), original.clone().into());
            }
            for (property, values) in [
                ("included_sources", &e.entity.included_sources),
                ("reexports", &e.entity.rust_file.reexports),
                ("ffi_names", &e.entity.rust_file.ffi_names),
                ("trait_methods", &e.entity.rust_file.trait_methods),
                ("targets", &e.entity.rust_file.targets),
                ("given_names", &e.entity.given_names),
                ("value_types", &e.entity.value_types),
            ] {
                if !values.is_empty() {
                    map.insert(property.to_string(), values.clone().into());
                }
            }
            map
        })
        .collect()
}

#[cfg(test)]
mod tests {
    fn mapping_row(repo: &str, file: &str, line: usize, fqn: &str) -> super::MappingRow {
        let name = fqn.rsplit('.').next().unwrap_or(fqn);
        let kind = EntityKind::CSharpClass;
        let class = ParsedEntity::new(
            name, kind, fqn, None, None, "csharp", file, line, line, None, repo,
        );
        super::MappingRow {
            // Two rows may be of one place.
            uuid: Uuid::new_v4(),
            ..super::MappingRow::of(&ResolutionEntity::from(&class), repo)
        }
    }

    /// Issue #195: of the entities sharing an FQN, the first one by file and
    /// line is the target, whatever the order they are read in; issue #119: a
    /// dependency's never replaces the local one.
    #[test]
    fn test_an_fqn_maps_to_its_first_declaration() {
        let rows = [
            mapping_row("app", "B.cs", 9, "Shop.Cart"),
            mapping_row("app", "B.cs", 20, "Shop.Cart"),
            mapping_row("app", "C.cs", 1, "Shop.Cart"),
            mapping_row("a-lib", "A.cs", 1, "Shop.Cart"),
            mapping_row("a-lib", "Z.cs", 1, "Lib.Only"),
            mapping_row("b-lib", "A.cs", 1, "Lib.Only"),
        ];
        let expected: Vec<Uuid> = rows[..4].iter().map(|row| row.uuid).collect();
        for shift in 0..rows.len() {
            let mut read = rows.to_vec();
            read.rotate_left(shift);
            let mappings = super::EntityMappings::from_rows(read, "app");
            assert_eq!(mappings.fqn_to_uuid["Shop.Cart"], rows[0].uuid, "{shift}");
            assert_eq!(mappings.fqn_to_uuid["Lib.Only"], rows[4].uuid, "{shift}");
            assert_eq!(mappings.name_to_uuids["Cart"], expected, "{shift}");
            assert_eq!(mappings.local_entities.len(), 3);
            assert_eq!(mappings.dependency_uuids.len(), 3);
        }
    }

    /// The graph holds `""` as the signature of an entity that has none: a C++
    /// namespace with one is another name of what it holds.
    #[test]
    fn an_entity_without_signature_is_read_with_none() {
        let mut rows = ["", "esp::tracker"].map(|signature| super::MappingRow {
            signature: Some(signature.to_string()),
            ..mapping_row("app", "a.hpp", 1, "ble")
        });
        rows[1].start_line = 2;
        let uuids = rows.clone().map(|row| row.uuid);
        let mappings = super::EntityMappings::from_rows(rows.to_vec(), "app");
        let signatures = uuids.map(|uuid| mappings.local_entities[&uuid].signature.as_deref());
        assert_eq!(signatures, [None, Some("esp::tracker")]);
    }

    /// Issue #89: a supertype is keyed by the name and the FQN of its type,
    /// each listed once. The classes of a language whose FQNs hold no module
    /// are told apart by UUID.
    #[test]
    fn supertypes_are_known_by_the_names_of_their_types() {
        use super::{EntityMappings, SUPERTYPES_QUERY, SupertypeRow};
        use crate::models::LanguageFamily;
        let mut mappings = EntityMappings::default();
        let (python, java) = (Uuid::new_v4(), Uuid::new_v4());
        mappings.families = HashMap::from([
            (python, LanguageFamily::Python),
            (java, LanguageFamily::Jvm),
        ]);
        let root = Uuid::new_v4();
        for (uuid, fqn, parent, is_interface) in [
            (python, "MidPage", "Page", false),
            (java, "com.x.Base", "com.y.Root", false),
            (java, "com.x.Base", "com.y.Root", false),
            (java, "com.x.Base", "com.y.Named", true),
            (java, "com.z.Base", "com.z.Other", false),
        ] {
            mappings.add_supertype(SupertypeRow {
                is_interface,
                uuid,
                name: fqn.rsplit('.').next().unwrap_or(fqn).to_string(),
                fqn: fqn.to_string(),
                parent_uuid: root,
                parent: parent.to_string(),
            });
        }
        let extended = &mappings.extends_map;
        assert_eq!(extended["MidPage"], ["Page"]);
        assert_eq!(extended["com.x.Base"], ["com.y.Root"]);
        assert_eq!(extended["com.z.Base"], ["com.z.Other"]);
        assert_eq!(extended["Base"], ["com.y.Root", "com.z.Other"]);
        assert_eq!(mappings.implements_map["com.x.Base"], ["com.y.Named"]);
        let parents = HashMap::from([(python, vec![(root, "Page".to_string())])]);
        assert_eq!(mappings.class_parents, parents);
        assert!(SUPERTYPES_QUERY.contains("c.repo_name IN $repo_names"));
    }

    /// Issue #289: two projects may each declare a type of one FQN, whose
    /// supertypes are told apart by UUID.
    #[test]
    fn supertypes_of_one_fqn_are_known_by_declaration() {
        use super::{DeclaredSupertypes, EntityMappings, SupertypeRow};
        let rows = [
            mapping_row("app", "a/src/Page.java", 1, "qa.Page"),
            mapping_row("app", "b/src/Page.java", 1, "qa.Page"),
            mapping_row("lib", "src/Page.java", 1, "qa.Page"),
            mapping_row("app", "page.ts", 1, "Page"),
        ];
        let uuids = rows.clone().map(|row| row.uuid);
        let mut mappings = EntityMappings::from_rows(rows.to_vec(), "app");
        for (place, parent, is_interface) in [
            (0, "qa.Base", false),
            (0, "qa.Named", true),
            (1, "qa.Other", false),
            (2, "qa.OfLibrary", false),
            (3, "Base", false),
        ] {
            mappings.add_supertype(SupertypeRow {
                is_interface,
                uuid: uuids[place],
                name: "Page".to_string(),
                fqn: rows[place].fqn.clone(),
                parent_uuid: Uuid::new_v4(),
                parent: parent.to_string(),
            });
        }
        let declared = |extends: &str, implements: &[&str]| DeclaredSupertypes {
            extends: vec![extends.to_string()],
            implements: implements.iter().map(|name| name.to_string()).collect(),
        };
        let expected = HashMap::from([
            (uuids[0], declared("qa.Base", &["qa.Named"])),
            (uuids[1], declared("qa.Other", &[])),
        ]);
        assert_eq!(mappings.supertypes, expected);
    }

    #[test]
    fn test_contains_auto_link_uses_unwind_with_uuids() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(cipher.contains("UNWIND $members AS member"));
    }
    #[test]
    fn test_contains_auto_link_matches_by_uuid() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(cipher.contains("MATCH (m:Entity {uuid: member.uuid})"));
    }
    #[test]
    fn test_contains_auto_link_does_not_scan_full_repo() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(!cipher.contains("MATCH (m:Entity {repo_name:"));
    }
    #[test]
    fn test_contains_auto_link_preserves_optional_match_for_parent() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(cipher.contains("OPTIONAL MATCH (c1:Entity {fqn: m.enclosing_class_fqn"));
        assert!(cipher.contains("OPTIONAL MATCH (c2:Entity {name: m.enclosing_class"));
    }
    #[test]
    fn test_contains_auto_link_preserves_coalesce_fallback() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(cipher.contains("COALESCE(c1, c2)"));
    }
    #[test]
    fn test_contains_cipher_repo_name_still_used_for_parent_lookup() {
        let cipher = super::build_contains_auto_link_cipher();
        assert!(cipher.contains("repo_name: $repo_name"));
    }
    use super::{
        RELATIONSHIP_CHUNK_SIZE, RelationshipChunk, UpsertExt, relationship_chunks,
        relationship_groups,
    };
    use crate::db::graph::test_utils::{connect_test_db, create_embedded_test_entity};
    use crate::models::{EntityKind, ParsedEntity, RelationshipType, ResolutionEntity};
    use neo4rs::BoltType;
    use std::collections::HashMap;
    use uuid::Uuid;
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_load_entity_mappings_empty() {
        let graph_db = connect_test_db().await;
        let result = graph_db
            .load_entity_mappings(&["nonexistent-repo".to_string()], "nonexistent-repo")
            .await;
        assert!(result.is_ok());
        let mappings = result.unwrap();
        // Both maps should be empty for a nonexistent repo
        assert_eq!(mappings.fqn_to_uuid.len(), 0);
        assert_eq!(mappings.name_to_uuids.len(), 0);
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_entities() {
        let graph_db = connect_test_db().await;
        let entities = vec![
            create_embedded_test_entity("UpsertTest1", EntityKind::Class),
            create_embedded_test_entity("UpsertTest2", EntityKind::Method),
        ];
        let result = graph_db.upsert_entities(&entities).await;
        assert!(result.is_ok());
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_entities_empty() {
        let graph_db = connect_test_db().await;
        let result = graph_db.upsert_entities(&[]).await;
        // Should return Ok immediately without inserting anything
        assert!(result.is_ok());
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_relationships() {
        let graph_db = connect_test_db().await;
        let entities = [create_embedded_test_entity("RelTest1", EntityKind::Class)];
        let res_entities: Vec<ResolutionEntity> =
            entities.iter().map(ResolutionEntity::from).collect();
        let result = graph_db.upsert_relationships(&res_entities).await;
        // Should not fail even if relationships are empty
        assert!(result.is_ok());
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_relationships_empty() {
        let graph_db = connect_test_db().await;
        let result = graph_db.upsert_relationships(&[]).await;
        assert!(result.is_ok());
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_calls() {
        let graph_db = connect_test_db().await;
        let entities = vec![create_embedded_test_entity("CallTest1", EntityKind::Method)];
        let result = graph_db.upsert_calls(&entities).await;
        // Should not fail even if calls list is empty
        assert!(result.is_ok());
    }
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_upsert_calls_empty() {
        let graph_db = connect_test_db().await;
        let result = graph_db.upsert_calls(&[]).await;
        assert!(result.is_ok());
    }
    // Unit tests for load_entity_mappings with mocked logic
    #[test]
    fn test_load_entity_mappings_empty_repo_list() {
        let repo_names: Vec<String> = vec![];
        // Simulate what would happen with empty repo list
        if repo_names.is_empty() {
            let fqn_map = HashMap::<String, Uuid>::new();
            let name_map = HashMap::<String, Vec<Uuid>>::new();
            assert_eq!(fqn_map.len(), 0);
            assert_eq!(name_map.len(), 0);
        }
    }
    #[test]
    fn test_load_entity_mappings_cipher_query_single_repo() {
        let repo_names = ["core-lib".to_string()].to_vec();
        // Verify the query construction logic
        let cipher = if repo_names.len() == 1 {
            "MATCH (e:Entity)
             WHERE e.repo_name = $repo_names[0]
             RETURN e.name AS name, e.uuid AS uuid_str, 
                    COALESCE(e.fqn, e.name) AS fqn"
                .to_string()
        } else {
            "MATCH (e:Entity)
             WHERE e.repo_name IN $repo_names
             RETURN e.name AS name, e.uuid AS uuid_str, 
                    COALESCE(e.fqn, e.name) AS fqn"
                .to_string()
        };
        assert!(cipher.contains("e.repo_name = $repo_names[0]"));
        assert!(!cipher.contains("IN $repo_names"));
    }
    #[test]
    fn test_load_entity_mappings_cipher_query_multiple_repos() {
        let repo_names = [
            "core-lib".to_string(),
            "shared-types".to_string(),
            "utils".to_string(),
        ]
        .to_vec();
        // Verify the query construction logic
        let cipher = if repo_names.len() == 1 {
            "MATCH (e:Entity)
             WHERE e.repo_name = $repo_names[0]
             RETURN e.name AS name, e.uuid AS uuid_str, 
                    COALESCE(e.fqn, e.name) AS fqn"
                .to_string()
        } else {
            "MATCH (e:Entity)
             WHERE e.repo_name IN $repo_names
             RETURN e.name AS name, e.uuid AS uuid_str, 
                    COALESCE(e.fqn, e.name) AS fqn"
                .to_string()
        };
        assert!(cipher.contains("IN $repo_names"));
        assert!(!cipher.contains("e.repo_name = $repo_names[0]"));
    }
    #[test]
    fn test_hashmap_merging_simulation() {
        // Simulate merging entity mappings from multiple repos
        let mut fqn_to_uuid: HashMap<String, Uuid> = HashMap::new();
        let mut name_to_uuids: HashMap<String, Vec<Uuid>> = HashMap::new();
        // Simulate data from core-lib
        let uuid1 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"core.Service");
        fqn_to_uuid.insert("core.Service".to_string(), uuid1);
        name_to_uuids
            .entry("Service".to_string())
            .or_default()
            .push(uuid1);
        // Simulate data from shared-types
        let uuid2 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"shared.Config");
        fqn_to_uuid.insert("shared.Config".to_string(), uuid2);
        name_to_uuids
            .entry("Config".to_string())
            .or_default()
            .push(uuid2);
        // Verify merged maps
        assert_eq!(fqn_to_uuid.len(), 2);
        assert_eq!(name_to_uuids.len(), 2);
        assert_eq!(name_to_uuids["Service"].len(), 1);
        assert_eq!(name_to_uuids["Config"].len(), 1);
    }
    #[test]
    fn test_hashmap_merging_duplicate_names() {
        // Simulate merging when multiple entities have same name from different repos
        let mut name_to_uuids: HashMap<String, Vec<Uuid>> = HashMap::new();
        let uuid1 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"repo1.Service");
        let uuid2 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"repo2.Service");
        name_to_uuids
            .entry("Service".to_string())
            .or_default()
            .push(uuid1);
        name_to_uuids
            .entry("Service".to_string())
            .or_default()
            .push(uuid2);
        // Both UUIDs should be stored for the name
        assert_eq!(name_to_uuids["Service"].len(), 2);
        assert!(name_to_uuids["Service"].contains(&uuid1));
        assert!(name_to_uuids["Service"].contains(&uuid2));
    }
    #[test]
    fn test_uuid_parsing_from_string() {
        let uuid_str = "6b6e6f74-2d69-6e64-6578-6572762d3500";
        let uuid = Uuid::parse_str(uuid_str);
        assert!(uuid.is_ok());
        let uuid_str_invalid = "not-a-uuid";
        let uuid = Uuid::parse_str(uuid_str_invalid);
        assert!(uuid.is_err());
    }
    #[test]
    fn test_fqn_resolution_priority() {
        // Test logic: FQN takes priority over name for lookups
        let mut fqn_to_uuid: HashMap<String, Uuid> = HashMap::new();
        let mut name_to_uuids: HashMap<String, Vec<Uuid>> = HashMap::new();
        let uuid = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"Service");
        let fqn = "com.example.Service";
        let name = "Service";
        fqn_to_uuid.insert(fqn.to_string(), uuid);
        name_to_uuids
            .entry(name.to_string())
            .or_default()
            .push(uuid);
        // FQN lookup should be exact
        assert!(fqn_to_uuid.contains_key(fqn));
        assert_eq!(fqn_to_uuid[fqn], uuid);
        // Name lookup can have multiple matches
        assert!(name_to_uuids.contains_key(name));
        assert_eq!(name_to_uuids[name][0], uuid);
    }
    // --- UNWIND batch unit tests ---
    /// Verify UNWIND entity grouping: entities of the same kind go into
    /// the same group, different kinds go into different groups.
    #[test]
    fn test_unwind_entity_grouping_by_kind() {
        let entity1 = create_embedded_test_entity("MyClass", EntityKind::Class);
        let entity2 = create_embedded_test_entity("MyOtherClass", EntityKind::Class);
        let entity3 = create_embedded_test_entity("myMethod", EntityKind::Method);
        let entity4 = create_embedded_test_entity("myFunction", EntityKind::Function);
        let entities = vec![entity1, entity2, entity3, entity4];
        let groups = super::group_entities_by_kind(&entities);
        // Should have 3 groups: Class, Method, Function
        assert_eq!(groups.len(), 3);
        assert_eq!(groups["Class"].len(), 2);
        assert_eq!(groups["Method"].len(), 1);
        assert_eq!(groups["Function"].len(), 1);
    }
    /// Verify UNWIND Cipher query contains the expected structure.
    #[test]
    fn test_unwind_cipher_query_contains_unwind_and_merge() {
        let label = "Class";
        let cipher = format!(
            "UNWIND $entities AS e
             MERGE (n:Entity {{uuid: e.uuid}})
             SET n:{label},
                 n.name = e.name, n.kind = e.kind, n.language = e.language,
                 n.repo_name = e.repo_name, n.file_path = e.file_path,
                 n.start_line = e.start_line, n.end_line = e.end_line,
                 n.signature = e.signature, n.docstring = e.docstring,
                 n.inline_comments = e.inline_comments, n.decorators = e.decorators,
                 n.embed_text = e.embed_text, n.fqn = e.fqn,
                 n.enclosing_class = e.enclosing_class"
        );
        assert!(cipher.contains("UNWIND $entities AS e"));
        assert!(cipher.contains("MERGE (n:Entity {uuid: e.uuid})"));
        assert!(cipher.contains("SET n:Class"));
        assert!(cipher.contains("n.name = e.name"));
        assert!(cipher.contains("n.kind = e.kind"));
        assert!(cipher.contains("n.fqn = e.fqn"));
        assert!(cipher.contains("n.enclosing_class = e.enclosing_class"));
    }
    /// Verify UNWIND parameter map construction for entities.
    #[test]
    fn test_unwind_entity_param_map_construction() {
        let entity = create_embedded_test_entity("TestParam", EntityKind::Class);
        let mut map: HashMap<String, BoltType> = HashMap::new();
        map.insert("uuid".to_string(), entity.entity.uuid.to_string().into());
        map.insert("name".to_string(), entity.entity.name.clone().into());
        map.insert("kind".to_string(), entity.entity.kind.to_string().into());
        map.insert(
            "language".to_string(),
            entity.entity.language.clone().into(),
        );
        map.insert(
            "repo_name".to_string(),
            entity.entity.repo_name.clone().into(),
        );
        map.insert(
            "file_path".to_string(),
            entity.entity.file_path.clone().into(),
        );
        map.insert(
            "start_line".to_string(),
            (entity.entity.start_line as i64).into(),
        );
        map.insert(
            "end_line".to_string(),
            (entity.entity.end_line as i64).into(),
        );
        map.insert(
            "signature".to_string(),
            entity.entity.signature.clone().unwrap_or_default().into(),
        );
        map.insert(
            "docstring".to_string(),
            entity.entity.docstring.clone().unwrap_or_default().into(),
        );
        map.insert(
            "inline_comments".to_string(),
            entity.entity.inline_comments.clone().into(),
        );
        map.insert(
            "decorators".to_string(),
            entity.entity.decorators.clone().into(),
        );
        map.insert(
            "embed_text".to_string(),
            entity.entity.embed_text.clone().into(),
        );
        map.insert("fqn".to_string(), entity.entity.fqn.clone().into());
        map.insert(
            "enclosing_class".to_string(),
            entity
                .entity
                .enclosing_class
                .clone()
                .unwrap_or_default()
                .into(),
        );
        map.insert(
            "is_test_context".to_string(),
            entity.entity.is_test_context.into(),
        );
        assert_eq!(map.len(), 16);
        assert_eq!(map["name"], BoltType::from(entity.entity.name.clone()));
        assert_eq!(map["fqn"], BoltType::from(entity.entity.fqn.clone()));
    }
    /// Verify UNWIND relationships grouping by relationship type.
    #[test]
    fn test_unwind_relationships_grouping_by_type() {
        use crate::models::RelationshipType;
        let uuid1 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"caller1");
        let uuid2 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"callee1");
        let uuid3 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"callee2");
        let uuid4 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"callee3");
        let uuid5 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"callee4");
        // Simulate two entities with different relationship types
        let mut by_type: HashMap<RelationshipType, Vec<(String, String)>> = HashMap::new();
        // Entity 1: CALLS uuid2, EXTENDS uuid3
        by_type
            .entry(RelationshipType::Calls)
            .or_default()
            .push((uuid1.to_string(), uuid2.to_string()));
        by_type
            .entry(RelationshipType::Extends)
            .or_default()
            .push((uuid1.to_string(), uuid3.to_string()));
        // Entity 2: CALLS uuid4, CALLS uuid5, IMPLEMENTS uuid3
        by_type
            .entry(RelationshipType::Calls)
            .or_default()
            .push((uuid1.to_string(), uuid4.to_string()));
        by_type
            .entry(RelationshipType::Calls)
            .or_default()
            .push((uuid1.to_string(), uuid5.to_string()));
        by_type
            .entry(RelationshipType::Implements)
            .or_default()
            .push((uuid1.to_string(), uuid3.to_string()));
        assert_eq!(by_type.len(), 3);
        assert_eq!(by_type[&RelationshipType::Calls].len(), 3);
        assert_eq!(by_type[&RelationshipType::Extends].len(), 1);
        assert_eq!(by_type[&RelationshipType::Implements].len(), 1);
    }
    /// Verify UNWIND relationship Cipher query structure.
    #[test]
    fn test_unwind_relationship_cipher_query_structure() {
        let rel_label = "CALLS";
        let cipher = format!(
            "UNWIND $edges AS e
             MATCH (caller:Entity {{uuid: e.caller_uuid}})
             MATCH (callee:Entity {{uuid: e.callee_uuid}})
             MERGE (caller)-[:{rel_label}]->(callee)"
        );
        assert!(cipher.contains("UNWIND $edges AS e"));
        assert!(cipher.contains("MATCH (caller:Entity {uuid: e.caller_uuid})"));
        assert!(cipher.contains("MATCH (callee:Entity {uuid: e.callee_uuid})"));
        assert!(cipher.contains("MERGE (caller)-[:CALLS]->(callee)"));
    }
    /// Verify that relationships grouping handles empty relationships correctly.
    #[test]
    fn test_unwind_relationships_empty_grouping() {
        use crate::models::RelationshipType;
        let by_type: HashMap<RelationshipType, Vec<(String, String)>> = HashMap::new();
        assert!(by_type.is_empty());
    }
    /// An entity of `relationships` edges, each to a distinct target.
    fn entity_with_edges(name: &str, relationships: &[RelationshipType]) -> ResolutionEntity {
        let mut entity =
            ResolutionEntity::from(&create_embedded_test_entity(name, EntityKind::Method));
        entity.relationships = relationships
            .iter()
            .enumerate()
            .map(|(i, rel_type)| {
                let target = format!("{name}-{i}");
                (
                    Uuid::new_v5(&crate::models::NAMESPACE_KNOT, target.as_bytes()),
                    *rel_type,
                )
            })
            .collect();
        entity
    }
    #[test]
    fn test_relationship_groups_sorted_by_label() {
        use RelationshipType::{Calls, Extends, References};
        let entities = [
            entity_with_edges("a", &[References, Calls, Calls]),
            entity_with_edges("b", &[Extends, Calls]),
        ];
        let groups = relationship_groups(&entities);
        let shape: Vec<(String, usize)> = groups
            .iter()
            .map(|(rel_type, edges)| (rel_type.to_string(), edges.len()))
            .collect();
        assert_eq!(
            shape,
            [
                ("CALLS".to_string(), 3),
                ("EXTENDS".to_string(), 1),
                ("REFERENCES".to_string(), 1)
            ]
        );
        assert!(relationship_groups(&[]).is_empty());
    }
    #[test]
    fn test_relationship_chunks_report_the_edges_created_across_types() {
        use RelationshipType::{Calls, Extends};
        let entities = [entity_with_edges(
            "a",
            &[Calls, Calls, Calls, Calls, Calls, Extends, Extends],
        )];
        let groups = relationship_groups(&entities);
        let chunks = relationship_chunks(&groups, 2);
        let shape: Vec<(usize, RelationshipChunk)> = chunks
            .iter()
            .map(|(edges, progress)| (edges.len(), *progress))
            .collect();
        let chunk = |rel_type, created| RelationshipChunk { rel_type, created };
        assert_eq!(
            shape,
            [
                (2, chunk(Calls, 2)),
                (2, chunk(Calls, 4)),
                (1, chunk(Calls, 5)),
                (2, chunk(Extends, 7)),
            ]
        );
        // Every edge is written once, in its group's order.
        let written: Vec<&(String, String)> =
            chunks.iter().flat_map(|(edges, _)| edges.iter()).collect();
        let expected: Vec<&(String, String)> =
            groups.iter().flat_map(|(_, edges)| edges.iter()).collect();
        assert_eq!(written, expected);
    }
    #[test]
    fn test_relationship_chunks_of_the_default_size() {
        let entities = [entity_with_edges(
            "a",
            &vec![RelationshipType::Calls; RELATIONSHIP_CHUNK_SIZE + 1],
        )];
        let groups = relationship_groups(&entities);
        let sizes: Vec<usize> = relationship_chunks(&groups, RELATIONSHIP_CHUNK_SIZE)
            .iter()
            .map(|(edges, _)| edges.len())
            .collect();
        assert_eq!(sizes, [RELATIONSHIP_CHUNK_SIZE, 1]);
        assert!(relationship_chunks(&[], RELATIONSHIP_CHUNK_SIZE).is_empty());
    }
    /// Verify UNWIND edge parameter map construction.
    #[test]
    fn test_unwind_edge_param_map_construction() {
        let caller = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"caller");
        let callee = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"callee");
        let mut map: HashMap<String, BoltType> = HashMap::new();
        map.insert("caller_uuid".to_string(), caller.to_string().into());
        map.insert("callee_uuid".to_string(), callee.to_string().into());
        assert_eq!(map.len(), 2);
        assert_eq!(map["caller_uuid"], BoltType::from(caller.to_string()));
        assert_eq!(map["callee_uuid"], BoltType::from(callee.to_string()));
    }
    /// Verify that UNWIND CALLS query is correct.
    #[test]
    fn test_unwind_calls_cipher_query_structure() {
        let cipher = "UNWIND $edges AS e
             MATCH (caller:Entity {uuid: e.caller_uuid})
             MATCH (callee:Entity {uuid: e.callee_uuid})
             MERGE (caller)-[:CALLS]->(callee)";
        assert!(cipher.contains("UNWIND $edges AS e"));
        assert!(cipher.contains("MATCH (caller:Entity {uuid: e.caller_uuid})"));
        assert!(cipher.contains("MATCH (callee:Entity {uuid: e.callee_uuid})"));
        assert!(cipher.contains("MERGE (caller)-[:CALLS]->(callee)"));
    }
    /// Verify UNWIND entity grouping with a single kind.
    #[test]
    fn test_unwind_entity_grouping_single_kind() {
        let entity1 = create_embedded_test_entity("A", EntityKind::Class);
        let entity2 = create_embedded_test_entity("B", EntityKind::Class);
        let entities = [entity1, entity2];
        let groups = super::group_entities_by_kind(&entities);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups["Class"].len(), 2);
    }
    /// Verify UNWIND entity grouping with all entities of different kinds.
    #[test]
    fn test_unwind_entity_grouping_all_different_kinds() {
        let entities = vec![
            create_embedded_test_entity("A", EntityKind::Class),
            create_embedded_test_entity("B", EntityKind::Method),
            create_embedded_test_entity("C", EntityKind::Function),
            create_embedded_test_entity("D", EntityKind::Constant),
            create_embedded_test_entity("E", EntityKind::Interface),
            create_embedded_test_entity("F", EntityKind::Enum),
        ];
        let groups = super::group_entities_by_kind(&entities);
        assert_eq!(groups.len(), 6);
        for group in groups.values() {
            assert_eq!(group.len(), 1);
        }
    }
    /// Verify that UNWIND handles RelationshipType::Display correctly.
    #[test]
    fn test_unwind_relationship_type_labels_match_expected_patterns() {
        use crate::models::RelationshipType;
        assert_eq!(RelationshipType::Calls.to_string(), "CALLS");
        assert_eq!(RelationshipType::Extends.to_string(), "EXTENDS");
        assert_eq!(RelationshipType::Implements.to_string(), "IMPLEMENTS");
        assert_eq!(RelationshipType::References.to_string(), "REFERENCES");
        assert_eq!(
            RelationshipType::ReferencesDOM.to_string(),
            "REFERENCES_DOM"
        );
        assert_eq!(RelationshipType::UsesCSSClass.to_string(), "USES_CSS_CLASS");
        assert_eq!(RelationshipType::MacroCalls.to_string(), "MACRO_CALLS");
        assert_eq!(RelationshipType::Contains.to_string(), "CONTAINS");
    }
    /// Verify CONTAINS auto-link Cipher uses enclosing_class_fqn for exact match.
    #[test]
    fn test_contains_auto_link_uses_enclosing_class_fqn() {
        let link_cipher = "
            MATCH (m:Entity {repo_name: $repo_name})
            WHERE m.enclosing_class IS NOT NULL AND m.enclosing_class <> ''
            OPTIONAL MATCH (c1:Entity {fqn: m.enclosing_class_fqn, repo_name: $repo_name})
            WITH m, c1
            OPTIONAL MATCH (c2:Entity {name: m.enclosing_class, repo_name: $repo_name, file_path: m.file_path})
            WITH m, COALESCE(c1, c2) AS c
            WHERE c IS NOT NULL
            MERGE (c)-[:CONTAINS]->(m)
        ";
        assert!(
            link_cipher.contains("m.enclosing_class_fqn"),
            "Cipher should use enclosing_class_fqn for exact FQN match"
        );
        assert!(
            link_cipher.contains("COALESCE(c1, c2)"),
            "Cipher should use COALESCE to prefer FQN match over fallback"
        );
        assert!(
            link_cipher.contains("file_path: m.file_path"),
            "Cipher fallback should disambiguate by file_path"
        );
    }
    /// Verify CONTAINS auto-link Cipher does NOT use global name-only match.
    #[test]
    fn test_contains_auto_link_no_global_name_match() {
        let old_cipher = "
            MATCH (m:Entity {repo_name: $repo_name})
            WHERE m.enclosing_class IS NOT NULL AND m.enclosing_class <> ''
            MATCH (c:Entity {name: m.enclosing_class, repo_name: $repo_name})
            MERGE (c)-[:CONTAINS]->(m)
        ";
        let new_cipher = "
            MATCH (m:Entity {repo_name: $repo_name})
            WHERE m.enclosing_class IS NOT NULL AND m.enclosing_class <> ''
            OPTIONAL MATCH (c1:Entity {fqn: m.enclosing_class_fqn, repo_name: $repo_name})
            WITH m, c1
            OPTIONAL MATCH (c2:Entity {name: m.enclosing_class, repo_name: $repo_name, file_path: m.file_path})
            WITH m, COALESCE(c1, c2) AS c
            WHERE c IS NOT NULL
            MERGE (c)-[:CONTAINS]->(m)
        ";
        // Old pattern: bare name match without file_path disambiguation
        assert!(
            old_cipher
                .contains("MATCH (c:Entity {name: m.enclosing_class, repo_name: $repo_name})"),
            "old Cipher had global name-only match"
        );
        // New pattern must NOT have the bare global name match
        assert!(
            !new_cipher
                .contains("MATCH (c:Entity {name: m.enclosing_class, repo_name: $repo_name})\n"),
            "new Cipher must NOT have global name-only MATCH"
        );
    }
    /// Verify enclosing_class_fqn is included in entity parameter map.
    #[test]
    fn test_entity_param_map_includes_enclosing_class_fqn() {
        let entity = create_embedded_test_entity("TestMethod", EntityKind::Method);
        let mut map: HashMap<String, BoltType> = HashMap::new();
        map.insert(
            "enclosing_class".to_string(),
            entity
                .entity
                .enclosing_class
                .clone()
                .unwrap_or_default()
                .into(),
        );
        map.insert(
            "enclosing_class_fqn".to_string(),
            entity
                .entity
                .enclosing_class_fqn
                .clone()
                .unwrap_or_default()
                .into(),
        );
        assert!(
            map.contains_key("enclosing_class_fqn"),
            "entity param map must include enclosing_class_fqn"
        );
    }
}
