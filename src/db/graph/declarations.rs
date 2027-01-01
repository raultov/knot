//! What the files of a repository declare, and the edges its entities hold:
//! what an incremental run needs to bind again the references of the files it
//! did not re-index (issues #192, #193, see `crate::pipeline::rebind`).

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use neo4rs::{BoltType, query};
use uuid::Uuid;

use super::upsert::RustFile;
use super::{GraphDb, utils};
use crate::models::{EntityKind, LanguageFamily, ResolutionEntity, RustFileFacts};
use crate::pipeline::parser::languages::javascript::{PARTS, written};

/// Sources or edges per query.
const EDGE_BATCH: usize = 5_000;

/// An edge between two entities of the graph.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoredEdge {
    pub source: Uuid,
    /// The wire name of its type (`CALLS`).
    pub rel_type: String,
    pub target: Uuid,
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
    /// Whether only its own file can call it (a C `static` function).
    pub internal_linkage: bool,
    /// Whether it is compiled for the tests alone, whose methods no other
    /// Rust code calls.
    pub is_test_context: bool,
    /// On the first entity of a C or C++ file, the source files it includes.
    pub included_sources: Vec<String>,
    /// On the first entity of a Rust file, what it says for the calls of
    /// others ([`crate::models::RustFileFacts::persisted`]), sorted.
    pub rust_facts: Vec<String>,
    /// The default export of a JavaScript or TypeScript module, `""` for
    /// anything else.
    pub default_export: String,
    /// The module a re-export takes it from, `""` for anything else, and the
    /// name it has there.
    pub alias_module_path: String,
    pub original_export_name: String,
    /// On the first entity of a file, what it gives that others declare
    /// ([`crate::models::ParsedEntity::given_names`]).
    pub given_names: Vec<String>,
    /// Whether a function declares it, for itself alone.
    pub is_local: bool,
    /// What the function around it, or the object holding it, is named, for
    /// a method of an object and for what a function declares: the values
    /// made there have it (issue #242). For a method of the object a prototype
    /// is given, its function (`Pump`), and `Pump.*` for one of an object in
    /// that one. `""` for anything else.
    pub owner: String,
    /// How many lines above it, in its file, declare another one with its FQN,
    /// kind and signature: the edges into them are told apart by it
    /// ([`super::IncomingEdge::place`]).
    pub place: usize,
}

impl Declaration {
    /// What an edge into it knows it by.
    fn identity(&self) -> [String; 4] {
        let identity = [&self.file_path, &self.fqn, &self.kind, &self.signature];
        identity.map(String::clone)
    }
}

/// The types an entity tells of the values it, or its file, declares
/// ([`crate::models::value_types`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToldTypes {
    pub file_path: String,
    pub fqn: String,
    pub name: String,
    pub facts: Vec<String>,
}

impl ToldTypes {
    /// Those of `entity`, when it tells any.
    pub(crate) fn of(entity: &ResolutionEntity) -> Option<Self> {
        (!entity.value_types.is_empty()).then(|| Self {
            file_path: entity.file_path.clone(),
            fqn: entity.fqn.clone(),
            name: entity.name.clone(),
            facts: entity.value_types.clone(),
        })
    }
}

/// A Rust file of an index, with what it declares.
#[derive(Debug, Clone)]
pub struct DeclaringFile {
    pub file: RustFile,
    /// The FQNs of its entities.
    pub declared: Vec<String>,
    /// See [`crate::models::ParsedEntity::included_sources`].
    pub included_sources: Vec<String>,
}

/// The Rust files of an index, in the order the resolver reads them.
#[derive(Debug, Default)]
pub struct RustFiles {
    pub files: Vec<DeclaringFile>,
    /// Its packages, named as paths name them (`my_crate`).
    pub packages: HashSet<String>,
}

/// A declaration with its lines, first and last, which tell what is around it.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    pub(crate) declaration: Declaration,
    pub(crate) lines: (usize, usize),
    pub(crate) in_class: bool,
}

impl Placed {
    /// Whether something else than its FQN tells what it belongs to.
    fn is_inner(&self) -> bool {
        self.declaration.is_local || self.is_of_object()
    }

    fn is_of_object(&self) -> bool {
        self.declaration.kind == EntityKind::Method.to_string()
            && !self.in_class
            && LanguageFamily::of_file(&self.declaration.file_path)
                == Some(LanguageFamily::JavaScript)
    }

    /// Whether functions, or an object with methods, may be written in it.
    fn may_hold_functions(&self) -> bool {
        [EntityKind::PythonFunction, EntityKind::PythonMethod]
            .iter()
            .chain([&EntityKind::Function, &EntityKind::Method])
            .chain([&EntityKind::Constant])
            .any(|kind| self.declaration.kind == kind.to_string())
    }
}

/// The functions written in the objects that prototypes are given, by file and
/// name: the lines of each, and the function having that prototype (`Pump` for
/// `run` of `Pump.prototype = { run() {} }`). The objects themselves have no
/// name.
type PrototypeOwners = HashMap<(String, String), Vec<((usize, usize), String)>>;

fn owners_of_prototypes(placed: &[Placed]) -> PrototypeOwners {
    let mut owners = PrototypeOwners::new();
    for declaration in placed.iter().map(|placed| &placed.declaration) {
        for given in &declaration.given_names {
            let Some((name, part)) = given.split_once('=') else {
                continue;
            };
            if let (Some(owner), Some((function, lines))) =
                (name.strip_suffix(PARTS), written(part))
            {
                let function = (declaration.file_path.clone(), function.to_string());
                let of_name = owners.entry(function).or_default();
                of_name.push((lines, owner.to_string()));
            }
        }
    }
    owners
}

/// The declarations of `placed`, each with its [`Declaration::owner`] and its
/// [`Declaration::place`].
pub(crate) fn with_owners(mut placed: Vec<Placed>) -> BTreeSet<Declaration> {
    let of_prototypes = owners_of_prototypes(&placed);
    let place = |p: &Placed| {
        let (first, last) = p.lines;
        (first, Reverse(last), p.is_inner())
    };
    placed.sort_by(|a, b| {
        let (one, other) = (&a.declaration, &b.declaration);
        let by_file = one.file_path.cmp(&other.file_path);
        by_file
            .then_with(|| place(a).cmp(&place(b)))
            .then_with(|| one.cmp(other))
    });
    // What is around the current one, outermost first.
    let mut around: Vec<Placed> = Vec::new();
    // The line of the last one with an identity, and its place.
    let mut homonyms: HashMap<[String; 4], (usize, usize)> = HashMap::new();
    let mut declarations = BTreeSet::new();
    for current in placed {
        let is_around = |outer: &Placed| {
            outer.declaration.file_path == current.declaration.file_path
                && outer.lines.1 >= current.lines.1
        };
        while around.last().is_some_and(|outer| !is_around(outer)) {
            around.pop();
        }
        let mut declaration = current.declaration.clone();
        let first_line = current.lines.0;
        if current.is_inner() {
            let of_prototype = |function: &str| {
                let written = (declaration.file_path.clone(), function.to_string());
                let mut owners = of_prototypes.get(&written)?.iter();
                let is_on = |lines: &(usize, usize)| (lines.0..=lines.1).contains(&first_line);
                owners
                    .find(|(lines, _)| is_on(lines))
                    .map(|(_, owner)| owner.clone())
            };
            let of_others = |outer: &&Placed| !outer.is_inner() || outer.lines != current.lines;
            let around = || {
                let owner = around.iter().rfind(of_others);
                owner.map(|owner| owner.declaration.name.clone())
            };
            // One of an object in that of the prototype.
            let nested = || of_prototype("").map(|owner| owner + PARTS);
            let owner = of_prototype(&declaration.name)
                .or_else(around)
                .or_else(nested);
            declaration.owner = owner.unwrap_or_default();
        }
        let homonym = homonyms.entry(declaration.identity());
        let (line, place) = homonym.or_insert((first_line, 0));
        // Two on one line are one entity of the graph.
        *place += usize::from(*line != first_line);
        *line = first_line;
        declaration.place = *place;
        // Which lines something is on tells nothing to other files.
        for given in &mut declaration.given_names {
            let told = given.split_once('=').and_then(|(name, part)| {
                let (function, _) = written(part)?;
                Some(format!("{name}={function}{{}}"))
            });
            if let Some(told) = told {
                *given = told;
            }
        }
        declarations.insert(declaration);
        if current.may_hold_functions() {
            around.push(current);
        }
    }
    declarations
}

impl From<&ResolutionEntity> for Placed {
    fn from(entity: &ResolutionEntity) -> Self {
        Self {
            declaration: Declaration::from(entity),
            lines: (entity.start_line, entity.end_line),
            in_class: entity.enclosing_class.is_some(),
        }
    }
}

impl From<&ResolutionEntity> for Declaration {
    fn from(entity: &ResolutionEntity) -> Self {
        Self {
            file_path: entity.file_path.clone(),
            fqn: entity.fqn.clone(),
            name: entity.name.clone(),
            kind: entity.kind.to_string(),
            signature: entity.signature.clone().unwrap_or_default(),
            internal_linkage: entity.internal_linkage,
            is_test_context: entity.is_test_context,
            included_sources: entity.included_sources.clone(),
            rust_facts: {
                let mut facts: Vec<String> = entity.rust_file.persisted().cloned().collect();
                facts.sort();
                facts
            },
            default_export: entity.default_export.clone().unwrap_or_default(),
            alias_module_path: entity.alias_module_path.clone().unwrap_or_default(),
            original_export_name: entity.original_export_name.clone().unwrap_or_default(),
            given_names: entity.given_names.clone(),
            is_local: entity.scope_lines.is_some(),
            owner: String::new(),
            place: 0,
        }
    }
}

/// A type that others are linked to as their supertype: its simple name, and
/// where it is declared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Supertype {
    pub name: String,
    pub fqn: String,
    pub file_path: String,
    pub repo_name: String,
}

/// The supertypes of each type, by its file and FQN.
pub type Supertypes = HashMap<(String, String), BTreeSet<Supertype>>;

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
    /// The types the entities of the files `file_paths` of `repo_name` tell.
    async fn told_types_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Vec<ToldTypes>>;
    /// The supertypes that the types of the files `file_paths` of
    /// `repo_name` are linked to: those no repository declares are not. The
    /// traits of a Rust type are left out: no call binds through them.
    async fn supertypes_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Supertypes>;
    /// Those of `names` that a type of one of `repo_names` has.
    async fn declared_types(&self, repo_names: &[String], names: &[String]) -> Result<Vec<String>>;
    /// The source files each file of `repo_name` compiles with it
    /// ([`Declaration::included_sources`]).
    async fn included_sources(&self, repo_name: &str) -> Result<Vec<(String, Vec<String>)>>;
    /// The Rust files of `repo_names`, `repo_name` being the local one.
    async fn rust_files(&self, repo_name: &str, repo_names: &[String]) -> Result<RustFiles>;
    /// The edges leaving the entities `sources`.
    async fn edges_from(&self, sources: &[Uuid]) -> Result<HashSet<StoredEdge>>;
    async fn delete_edges(&self, edges: &[StoredEdge]) -> Result<()>;
}

impl DeclarationExt for GraphDb {
    async fn declarations_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<BTreeSet<Declaration>> {
        let mut placed = Vec::new();
        if file_paths.is_empty() {
            return Ok(BTreeSet::new());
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
                            coalesce(e.internal_linkage, false) AS internal_linkage,
                            coalesce(e.is_test_context, false) AS is_test_context,
                            coalesce(e.included_sources, []) AS included_sources,
                            coalesce(e.reexports, []) + coalesce(e.ffi_names, [])
                              + coalesce(e.trait_methods, []) AS rust_facts,
                            coalesce(e.default_export, '') AS default_export,
                            coalesce(e.alias_module_path, '') AS alias_module_path,
                            coalesce(e.original_export_name, '') AS original_export_name,
                            coalesce(e.given_names, []) AS given_names,
                            e.scope_lines IS NOT NULL AS is_local,
                            e.start_line AS start_line, e.end_line AS end_line,
                            coalesce(e.enclosing_class, '') <> '' AS in_class",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to read the declarations of the files to re-index")?;
        while let Some(row) = rows.next().await.context("Failed to fetch a declaration")? {
            let column = |name: &str| row.get::<String>(name).unwrap_or_default();
            let mut rust_facts: Vec<String> = row.get("rust_facts").unwrap_or_default();
            rust_facts.sort();
            let declaration = Declaration {
                file_path: column("file_path"),
                fqn: column("fqn"),
                name: column("name"),
                kind: column("kind"),
                signature: column("signature"),
                internal_linkage: row.get("internal_linkage").unwrap_or_default(),
                is_test_context: row.get("is_test_context").unwrap_or_default(),
                included_sources: row.get("included_sources").unwrap_or_default(),
                rust_facts,
                default_export: column("default_export"),
                alias_module_path: column("alias_module_path"),
                original_export_name: column("original_export_name"),
                given_names: row.get("given_names").unwrap_or_default(),
                is_local: row.get("is_local").unwrap_or_default(),
                owner: String::new(),
                place: 0,
            };
            placed.push(Placed {
                declaration,
                lines: (
                    utils::line(&row, "start_line"),
                    utils::line(&row, "end_line"),
                ),
                in_class: row.get("in_class").unwrap_or_default(),
            });
        }
        Ok(with_owners(placed))
    }

    async fn told_types_in_files(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Vec<ToldTypes>> {
        let mut told = Vec::new();
        if file_paths.is_empty() {
            return Ok(told);
        }
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity)
                     WHERE e.repo_name = $repo_name AND e.file_path IN $file_paths
                       AND size(coalesce(e.value_types, [])) > 0
                     RETURN e.file_path AS file_path, coalesce(e.fqn, e.name) AS fqn,
                            e.name AS name, e.value_types AS facts",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to read the types the files to re-index tell")?;
        while let Some(row) = rows.next().await.context("Failed to fetch told types")? {
            let column = |name: &str| row.get::<String>(name).unwrap_or_default();
            told.push(ToldTypes {
                file_path: column("file_path"),
                fqn: column("fqn"),
                name: column("name"),
                facts: row.get("facts").unwrap_or_default(),
            });
        }
        Ok(told)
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
                       AND e.language <> 'rust'
                     RETURN DISTINCT e.file_path AS file_path,
                            coalesce(e.fqn, e.name) AS fqn, s.name AS supertype,
                            coalesce(s.fqn, s.name) AS supertype_fqn,
                            s.file_path AS supertype_file,
                            s.repo_name AS supertype_repo",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to read the supertypes of the files to re-index")?;
        while let Some(row) = rows.next().await.context("Failed to fetch a supertype")? {
            let column = |name: &str| row.get::<String>(name).unwrap_or_default();
            supertypes
                .entry((column("file_path"), column("fqn")))
                .or_default()
                .insert(Supertype {
                    name: column("supertype"),
                    fqn: column("supertype_fqn"),
                    file_path: column("supertype_file"),
                    repo_name: column("supertype_repo"),
                });
        }
        Ok(supertypes)
    }

    async fn declared_types(&self, repo_names: &[String], names: &[String]) -> Result<Vec<String>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let kinds: Vec<String> = crate::cli_tools::kinds::TYPE_KINDS
            .iter()
            .map(|kind| kind.to_string())
            .collect();
        self.column_strings(
            query(
                "MATCH (e:Entity)
                 WHERE e.repo_name IN $repo_names AND e.name IN $names AND e.kind IN $kinds
                 RETURN DISTINCT e.name AS name",
            )
            .param("repo_names", repo_names)
            .param("names", names)
            .param("kinds", kinds),
            "name",
            "Failed to look up the new supertypes",
        )
        .await
    }

    async fn included_sources(&self, repo_name: &str) -> Result<Vec<(String, Vec<String>)>> {
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity {repo_name: $repo_name})
                     WHERE e.included_sources IS NOT NULL
                     RETURN e.file_path AS file_path, e.included_sources AS included_sources",
                )
                .param("repo_name", repo_name),
            )
            .await
            .context("Failed to read the included source files")?;
        let mut included = Vec::new();
        while let Some(row) = rows
            .next()
            .await
            .context("Failed to fetch an included source file")?
        {
            if let (Ok(file), Ok(sources)) = (row.get("file_path"), row.get("included_sources")) {
                included.push((file, sources));
            }
        }
        Ok(included)
    }

    async fn rust_files(&self, repo_name: &str, repo_names: &[String]) -> Result<RustFiles> {
        let packages = query(
            "MATCH (e:Entity)
             WHERE e.repo_name IN $repo_names AND e.kind = $kind
             RETURN DISTINCT replace(e.name, '-', '_') AS name",
        )
        .param("repo_names", repo_names)
        .param("kind", EntityKind::CargoPackage.to_string());
        let packages = self.column_strings(packages, "name", "Failed to read the Rust packages");
        let mut found = RustFiles {
            packages: packages.await?.into_iter().collect(),
            ..RustFiles::default()
        };
        // Only the first entity of a file holds what it says.
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity)
                     WHERE e.repo_name IN $repo_names AND e.language = 'rust'
                     WITH e.repo_name AS repo, e.file_path AS file_path,
                          collect(coalesce(e.fqn, e.name)) AS declared,
                          collect(e.reexports) AS reexports, collect(e.targets) AS targets,
                          collect(e.trait_methods) AS trait_methods,
                          collect(e.included_sources) AS included_sources
                     RETURN CASE WHEN repo = $repo_name THEN file_path END AS path, declared,
                            reexports[0] AS reexports, trait_methods[0] AS trait_methods,
                            targets[0] AS targets, included_sources[0] AS included_sources
                     ORDER BY repo <> $repo_name, repo, file_path",
                )
                .param("repo_name", repo_name)
                .param("repo_names", repo_names),
            )
            .await
            .context("Failed to read what the Rust files declare")?;
        while let Some(row) = rows.next().await.context("Failed to fetch a Rust file")? {
            let list = |column: &str| row.get::<Vec<String>>(column).unwrap_or_default();
            found.files.push(DeclaringFile {
                file: RustFile {
                    path: row.get::<Option<String>>("path").ok().flatten(),
                    facts: RustFileFacts {
                        reexports: list("reexports"),
                        trait_methods: list("trait_methods"),
                        targets: list("targets"),
                        ..RustFileFacts::default()
                    },
                },
                declared: list("declared"),
                included_sources: list("included_sources"),
            });
        }
        Ok(found)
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
                         RETURN DISTINCT uuid AS source, type(r) AS rel_type, t.uuid AS target",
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
}
