pub mod aliases;
mod bare_calls;
pub mod calls;
mod chains;
pub mod context;
mod cpp;
pub mod cross_repo;
mod hierarchy;
pub mod http_calls;
mod locals;
pub(crate) mod module_paths;
mod modules;
mod named_types;
pub mod non_calls;
pub mod overrides;
pub(crate) mod projects;
pub(crate) mod python_modules;
mod receivers;
mod rust_calls;
pub(crate) mod rust_paths;
pub(crate) mod rust_targets;
mod standard_methods;
mod told;
pub mod trait_impls;
mod varnish;

#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod test_utils;

use anyhow::Result;
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::info;
use uuid::Uuid;

use crate::config::Config;
use crate::db::graph::{
    DeclaredSupertypes, EntityMappings, GraphDb, RelationshipChunk, RustFile, RustType,
    StoredEntity, SupertypeContextExt, UpsertExt,
};
use crate::models::{
    CallIntent, EntityKind, ImportScope, LanguageFamily, ReferenceIntent, RelationshipType,
    ResolutionEntity, RustFileFacts,
};
use crate::pipeline::parser::K8S_FQN_PREFIX;
use crate::pipeline::parser::languages::html::import_target_candidates;
use crate::pipeline::progress::{ProgressEvent, ProgressTracker};

pub use context::{ResolutionContext, RunMetrics};
pub use cross_repo::link_cross_repo_dependencies;
pub use http_calls::{link_http_calls, link_http_calls_if_facts_changed};
pub use trait_impls::link_trait_impls;

pub async fn resolve_and_save_relationships(
    entities: &mut [ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<RunMetrics> {
    let progress = ProgressTracker::new();
    progress.begin_run(&cfg.repo_name);
    resolve_and_save_relationships_with_progress(entities, graph_db, cfg, &progress).await
}

/// `resolve_and_save_relationships`, reporting the relationships it creates
/// to `progress` (issue #124).
pub async fn resolve_and_save_relationships_with_progress(
    entities: &mut [ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
    progress: &ProgressTracker,
) -> Result<RunMetrics> {
    let metrics = resolve_relationships(entities, graph_db, cfg).await?;
    save_relationships(entities, graph_db, progress).await?;
    link_trait_impls(graph_db, cfg).await?;
    Ok(metrics)
}

/// The repositories `cfg`'s build files make it depend on, those of its
/// fixtures included.
async fn auto_dependencies(graph_db: &GraphDb, cfg: &Config) -> Vec<String> {
    graph_db
        .dependencies_of_scope(std::slice::from_ref(&cfg.repo_name), None)
        .await
        .unwrap_or_default()
}

/// The repositories whose entities the references of `cfg`'s may name: its
/// own, the dependencies it is configured with and its `auto_deps`.
fn repos_in_scope(cfg: &Config, auto_deps: &[String]) -> Vec<String> {
    let mut repos = vec![cfg.repo_name.clone()];
    repos.extend_from_slice(&cfg.dependency_repos);
    repos.extend_from_slice(auto_deps);
    repos.sort();
    repos.dedup();
    repos
}

/// The [`repos_in_scope`] of `cfg`, its dependencies being read from the graph.
pub(crate) async fn scope_of(graph_db: &GraphDb, cfg: &Config) -> Vec<String> {
    repos_in_scope(cfg, &auto_dependencies(graph_db, cfg).await)
}

/// Resolves the references of `entities` into their `relationships`, against
/// the graph, without writing them.
pub(crate) async fn resolve_relationships(
    entities: &mut [ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<RunMetrics> {
    if !entities.is_empty() {
        let auto_deps = auto_dependencies(graph_db, cfg).await;
        let repos_to_load = repos_in_scope(cfg, &auto_deps);

        info!("Loading global entity context from Neo4j for relationship resolution...");
        let mut mappings = graph_db
            .load_entity_mappings(&repos_to_load, &cfg.repo_name)
            .await?;
        // The batch is ingested: the graph holds the first entity of every
        // imported file, the batch's included.
        mappings.file_representatives = graph_db
            .first_entities_of_files(&cfg.repo_name, &imported_file_candidates(entities))
            .await?;

        if !cfg.dependency_repos.is_empty() || !auto_deps.is_empty() {
            info!(
                "Cross-repository resolution enabled: {} local repo(s) + {} manual dep(s) + {} auto dep(s)",
                1,
                cfg.dependency_repos.len(),
                auto_deps.len()
            );
        }

        info!(
            "Resolving reference intents with global context ({} FQNs, {} names)...",
            mappings.fqn_to_uuid.len(),
            mappings.name_to_uuids.len()
        );

        let parts = overrides::parts_outside(entities, &mappings);
        let stored = mappings.local_entities.values().map(|e| &e.file_path);
        let files = stored.chain(entities.iter().map(|e| &e.file_path));
        let projects = projects::Projects::of_files(files.map(String::as_str));
        let metrics = resolve_intents(entities, mappings);

        // Method-level OVERRIDES, with the supertypes the batch extends or
        // implements but does not hold read from the graph: an incremental
        // run re-indexes a class without its unchanged interface (issue #61),
        // or a part of a C# class without the others (issue #195), and the
        // interface of a library is in another repository (issue #224).
        let outside = overrides::outside_supertypes(entities, parts);
        let context = graph_db
            .supertype_context(&repos_to_load, &outside.roots, &outside.method_names)
            .await?;
        overrides::link_method_overrides_with_context(
            entities,
            &cfg.repo_name,
            &projects,
            &context,
        );

        Ok(metrics)
    } else {
        Ok(RunMetrics::new(0))
    }
}

/// Creates the relationships of `entities`, counted first, and logs the
/// progress after each chunk written.
pub(crate) async fn save_relationships(
    entities: &[ResolutionEntity],
    graph_db: &GraphDb,
    progress: &ProgressTracker,
) -> Result<()> {
    if entities.is_empty() {
        return Ok(());
    }
    info!("Creating typed relationships in Neo4j...");
    let total = entities.iter().map(|e| e.relationships.len() as u64).sum();
    progress.set_total_relationships(total);
    let on_chunk = |chunk: RelationshipChunk| {
        progress.set_relationships_created(chunk.created);
        progress
            .snapshot()
            .log_progress(ProgressEvent::RelationshipsCreated {
                rel_type: chunk.rel_type,
            });
    };
    graph_db
        .upsert_relationships_with_progress(entities, &on_chunk)
        .await
}

pub fn print_run_summary(metrics: &RunMetrics) {
    use std::sync::atomic::Ordering;
    let entities = metrics.entities_indexed.load(Ordering::Relaxed);
    let resolved = metrics.references_resolved.load(Ordering::Relaxed);
    let ambiguous = metrics.references_ambiguous_skipped.load(Ordering::Relaxed);
    let unresolved = metrics.references_unresolved.load(Ordering::Relaxed);
    info!(
        "Indexing complete: {} entities, {} references resolved, {} ambiguous skipped, {} unresolved",
        entities, resolved, ambiguous, unresolved
    );
    if ambiguous > 0 {
        info!(
            "Ambiguous references skipped: {} (set RUST_LOG=debug for details)",
            ambiguous
        );
    }
}

/// The VCL file the line `include` names by `path`: the one at that path,
/// from the repository's root or from the includer's directory, else the
/// first one by path with its file name (`/etc/varnish/extra.vcl` is a path
/// of the deployed tree).
///
/// The `include` lines naming a file are declared under its FQN too, and are
/// never the target: that is the entity of the file itself.
fn resolve_vcl_include(
    path: &str,
    include: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let repo_name = include.fqn.split(':').nth(1).unwrap_or("");
    let prefix = format!("vcl:{repo_name}:");
    let vcl_file = |file: &str| {
        let fqn = format!("{prefix}{file}");
        let first = ctx.fqn_to_uuid.get(&fqn)?;
        calls::overloads_of(&fqn, first, ctx)
            .iter()
            .find(|uuid| ctx.uuid_to_file.get(uuid).is_some_and(|f| f == file))
            .copied()
    };

    let stripped_path = path.strip_prefix('/').unwrap_or(path);
    let from_includer = include
        .file_path
        .rsplit_once('/')
        .map(|(directory, _)| format!("{directory}/{stripped_path}"));
    if let Some(uuid) =
        vcl_file(stripped_path).or_else(|| from_includer.and_then(|file| vcl_file(&file)))
    {
        return Some(uuid);
    }

    // `alpha/shared.vcl` and `beta/shared.vcl` both match
    // `include "shared.vcl"`: rank every hit instead of returning the first
    // one out of the map, whose iteration order is randomized per process. An
    // include target is a different file from the includer by construction, so
    // same-file locality cannot disambiguate here.
    let name = path.rsplit('/').next();
    let candidates: Vec<(&str, Uuid)> = ctx
        .fqn_to_uuid
        .keys()
        .filter_map(|fqn| Some((fqn.as_str(), fqn.strip_prefix(&prefix)?)))
        .filter(|(_, file)| file.rsplit('/').next() == name)
        .filter_map(|(fqn, file)| Some((fqn, vcl_file(file)?)))
        .collect();
    calls::pick_deterministic_candidate(&candidates, None)
}

/// How many times the supertypes of a batch are looked up again with those
/// found: an outer type may name its own by what another one inherits.
const MAX_INHERITED_SCOPES: usize = 4;

/// The supertypes the batch writes, each as the type its edge leads to.
#[derive(Default)]
struct BatchSupertypes {
    /// What each type extends and implements, by its FQN.
    extends: HashMap<String, Vec<String>>,
    implements: HashMap<String, Vec<String>>,
    /// The same of each declaration, where several projects may each have one
    /// of an FQN.
    by_declaration: HashMap<Uuid, DeclaredSupertypes>,
    /// The classes extended by those of a language whose FQNs hold no module,
    /// and the classes extending one no loaded repository declares.
    class_parents: HashMap<Uuid, Vec<(Uuid, String)>>,
    open_classes: HashSet<Uuid>,
}

/// An entity resolution knows the declaration of: one of the batch, or a
/// local one read from the graph.
struct Known<'a> {
    uuid: Uuid,
    name: &'a str,
    /// For what a Rust binary declares, with the name of its crate
    /// ([`rust_targets`]).
    fqn: Cow<'a, str>,
    file_path: &'a str,
    start_line: usize,
    is_local: bool,
    signature: Option<&'a str>,
}

/// What resolution reads from an entity's declaration, for the batch and
/// for the local entities outside it (the unchanged files of an incremental
/// run). A call into those is then resolved as on a `--clean` run, which
/// holds them all in the batch (issue #112).
struct DeclarationMaps {
    uuid_to_file: HashMap<Uuid, String>,
    uuid_to_arg_count: HashMap<Uuid, usize>,
    /// The Rust functions of an `impl` block without `self`.
    associated_functions: HashSet<Uuid>,
    uuid_to_fqn: HashMap<Uuid, String>,
    /// The entities declaring each FQN, in declaration order, but for those of
    /// a function: it alone sees them.
    declared: HashMap<String, Vec<Uuid>>,
    /// The place of each entity in declaration order: by file, then line. The
    /// first of several entities sharing an FQN or a name is then the same
    /// whatever files the run re-indexed, in whatever order they were parsed,
    /// and wherever its file declares it. UUIDs give no such order, since
    /// they change with the line (issue #195).
    order: HashMap<Uuid, usize>,
}

impl DeclarationMaps {
    fn build(
        entities: &[ResolutionEntity],
        mappings: &EntityMappings,
        targets: &rust_targets::Targets,
    ) -> Self {
        let batch_uuids: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
        let mut known: Vec<Known<'_>> = mappings
            .local_entities
            .iter()
            .filter(|(uuid, _)| !batch_uuids.contains(uuid))
            .map(|(uuid, e)| Known {
                uuid: *uuid,
                name: &e.name,
                fqn: targets.fqn(&e.file_path, &e.fqn),
                file_path: &e.file_path,
                start_line: e.start_line,
                is_local: e.scope_lines.is_some(),
                signature: e.signature.as_deref(),
            })
            .chain(entities.iter().map(|e| Known {
                uuid: e.uuid,
                name: &e.name,
                fqn: targets.fqn(&e.file_path, &e.fqn),
                file_path: &e.file_path,
                start_line: e.start_line,
                is_local: e.scope_lines.is_some(),
                signature: e.signature.as_deref(),
            }))
            .collect();
        let kinds = &mappings.target_kinds;
        let kind = |uuid: &Uuid| kinds.get(uuid).map(ToString::to_string);
        known.sort_unstable_by(|a, b| {
            (a.file_path, a.start_line)
                .cmp(&(b.file_path, b.start_line))
                .then_with(|| (kind(&a.uuid), a.uuid).cmp(&(kind(&b.uuid), b.uuid)))
        });

        let uuid_to_arg_count: HashMap<Uuid, usize> = known
            .iter()
            .filter_map(|e| {
                // Variable-arity methods (varargs, defaults) get no entry: an
                // unknown arity never rules a candidate out.
                let signature = e.signature?;
                // `- (void)go:(int)speed`: the selector tells its arguments.
                if signature.starts_with(['-', '+', '@']) {
                    return None;
                }
                let count = match overrides::declared_call_arity(signature, e.name, e.file_path) {
                    overrides::DeclaredArity::Fixed(count) => Some(count),
                    overrides::DeclaredArity::Variable => None,
                    overrides::DeclaredArity::Unparsed => count_params_from_signature(signature),
                };
                count.map(|c| (e.uuid, c))
            })
            .collect();

        let takes_no_self = |e: &&Known<'_>| {
            kinds.get(&e.uuid) == Some(&EntityKind::RustMethod)
                && e.signature.is_some_and(|signature| !takes_self(signature))
        };
        let associated_functions = known.iter().filter(takes_no_self).map(|e| e.uuid).collect();

        let mut declared: HashMap<String, Vec<Uuid>> = HashMap::new();
        for e in known.iter().filter(|e| !e.is_local) {
            declared.entry(e.fqn.to_string()).or_default().push(e.uuid);
        }

        Self {
            uuid_to_file: known
                .iter()
                .map(|e| (e.uuid, e.file_path.to_string()))
                .collect(),
            uuid_to_arg_count,
            associated_functions,
            uuid_to_fqn: known.iter().map(|e| (e.uuid, e.fqn.to_string())).collect(),
            declared,
            order: known.iter().enumerate().map(|(i, e)| (e.uuid, i)).collect(),
        }
    }
}

/// Owned lookup maps for reference resolution: the incoming global context
/// seeded with the current batch, plus the per-batch derived maps.
struct LookupMaps {
    fqn_to_uuid: HashMap<String, Uuid>,
    name_to_uuids: HashMap<String, Vec<Uuid>>,
    uuid_to_file: HashMap<Uuid, String>,
    uuid_to_arg_count: HashMap<Uuid, usize>,
    associated_functions: HashSet<Uuid>,
    uuid_to_fqn: HashMap<Uuid, String>,
    uuid_to_kind: HashMap<Uuid, EntityKind>,
    uuid_to_name: HashMap<Uuid, String>,
    extends_map: HashMap<String, Vec<String>>,
    implements_map: HashMap<String, Vec<String>>,
    projects: projects::Projects,
    supertypes: HashMap<Uuid, DeclaredSupertypes>,
    class_parents: HashMap<Uuid, Vec<(Uuid, String)>>,
    open_classes: HashSet<Uuid>,
    extended_types: HashMap<Uuid, String>,
    modules: modules::ModuleIndex,
    class_member_index: HashMap<String, Vec<(String, Uuid)>>,
    fqn_segments: context::FqnSegments,
    fqn_overloads: HashMap<String, Vec<Uuid>>,
    dependency_uuids: HashSet<Uuid>,
    local_type_names: HashSet<String>,
    import_scopes: HashMap<String, Arc<ImportScope>>,
    file_representatives: HashMap<String, Uuid>,
    internal_functions: HashSet<Uuid>,
    included_sources: HashMap<String, HashSet<String>>,
    families: HashMap<Uuid, LanguageFamily>,
    foreign_callers: HashMap<Uuid, Vec<LanguageFamily>>,
    rust: rust_calls::RustIndex,
    namespace_aliases: HashMap<String, String>,
    value_types: told::ValueTypes,
}

/// Give the entities of `mappings`, read from the graph with the FQNs their
/// files write, those of `fqns`. `declared` holds the entities of each FQN, in
/// declaration order.
fn rename_stored(
    mappings: &mut EntityMappings,
    fqns: &HashMap<Uuid, String>,
    declared: &HashMap<String, Vec<Uuid>>,
) {
    let stored = mappings.local_entities.iter();
    for (uuid, e) in stored.filter(|(uuid, e)| fqns[*uuid] != e.fqn) {
        let is_first = mappings.fqn_to_uuid.get(&e.fqn) == Some(uuid);
        if is_first {
            mappings.fqn_to_uuid.remove(&e.fqn);
        }
        for fqn in [&e.fqn, &fqns[uuid]] {
            let first = declared.get(fqn).and_then(|uuids| uuids.first());
            let first = first.map(|first| (fqn.clone(), *first));
            mappings.fqn_to_uuid.extend(first);
        }
    }
    for (uuid, declared) in &mut mappings.rust_types {
        if let Some(fqn) = fqns.get(uuid) {
            declared.fqn.clone_from(fqn);
        }
    }
}

/// Add to `mappings`, read from the graph, what the entities of the batch,
/// always those of the local repository, say. `declared` holds the entities
/// of each FQN, in declaration order, and `fqns` the FQN of each.
fn add_batch(
    mappings: &mut EntityMappings,
    entities: &[ResolutionEntity],
    declared: &HashMap<String, Vec<Uuid>>,
    fqns: &HashMap<Uuid, String>,
) {
    for e in entities {
        let fqn = &fqns[&e.uuid];
        let kind = e.kind.to_string();
        if crate::cli_tools::kinds::TYPE_KINDS.contains(&kind.as_str()) {
            mappings.local_type_names.insert(e.name.clone());
        }
        let family = LanguageFamily::of_file(&e.file_path);
        mappings
            .families
            .extend(family.map(|family| (e.uuid, family)));
        let rust_type = RustType::declared(&e.name, fqn, &e.kind, e.is_test_context);
        mappings
            .rust_types
            .extend(rust_type.map(|declared| (e.uuid, declared)));
        if e.is_test_context {
            mappings.test_entities.insert(e.uuid);
        }
        if e.rust_file != RustFileFacts::default() {
            mappings.rust_files.push(RustFile {
                path: Some(e.file_path.clone()),
                facts: e.rust_file.clone(),
            });
        }
        let extended = e
            .signature
            .as_deref()
            .and_then(|signature| overrides::extended_type(signature, &e.file_path));
        mappings
            .extended_types
            .extend(extended.map(|extended| (e.uuid, extended)));
        if e.internal_linkage {
            mappings.internal_functions.insert(e.uuid);
        }
        if !e.included_sources.is_empty() {
            mappings
                .included_sources
                .insert(e.file_path.clone(), e.included_sources.clone());
        }
        if e.scope_lines.is_some() {
            continue;
        }
        if let Some(first) = declared.get(fqn).and_then(|uuids| uuids.first()) {
            mappings.fqn_to_uuid.insert(fqn.clone(), *first);
        }
        mappings
            .name_to_uuids
            .entry(e.name.clone())
            .or_default()
            .push(e.uuid);
    }
}

/// The names of the classes read from the graph, then those of the batch:
/// instantiating a class outside the batch is redirected to its `__init__` as
/// on a `--clean` run (issue #103).
fn constructible_names(
    entities: &[ResolutionEntity],
    name_to_uuids: &HashMap<String, Vec<Uuid>>,
    kinds: &HashMap<Uuid, EntityKind>,
) -> HashMap<Uuid, String> {
    let is_constructible = |uuid: &Uuid| kinds.get(uuid).is_some_and(calls::is_constructible_kind);
    let mut names: HashMap<Uuid, String> = name_to_uuids
        .iter()
        .flat_map(|(name, uuids)| uuids.iter().map(move |uuid| (uuid, name)))
        .filter(|(uuid, _)| is_constructible(uuid))
        .map(|(uuid, name)| (*uuid, name.clone()))
        .collect();
    names.extend(entities.iter().map(|e| (e.uuid, e.name.clone())));
    names
}

/// The paths of the C++ namespaces the other names given to them stand for:
/// a namespace has a signature when it is one of those.
fn namespace_aliases(
    entities: &[ResolutionEntity],
    stored: &HashMap<Uuid, StoredEntity>,
    kinds: &HashMap<Uuid, EntityKind>,
) -> HashMap<String, String> {
    let stored = stored.iter().map(|(uuid, e)| (*uuid, &e.fqn, &e.signature));
    let of_batch = entities.iter().map(|e| (e.uuid, &e.fqn, &e.signature));
    stored
        .chain(of_batch)
        .filter(|(uuid, ..)| kinds.get(uuid) == Some(&EntityKind::CppNamespace))
        .filter_map(|(_, fqn, signature)| Some((fqn.clone(), signature.clone()?)))
        .collect()
}

/// What each file imports: those of the batch, and those outside it whose
/// types are told, which hold the names of the types they write.
fn import_scopes(
    entities: &[ResolutionEntity],
    value_types: &mut told::ValueTypes,
) -> HashMap<String, Arc<ImportScope>> {
    let mut scopes: HashMap<String, Arc<ImportScope>> = entities
        .iter()
        .filter_map(|e| Some((e.file_path.clone(), Arc::clone(e.import_scope.as_ref()?))))
        .collect();
    for (file, scope) in std::mem::take(&mut value_types.scopes) {
        scopes.entry(file).or_insert_with(|| Arc::new(scope));
    }
    scopes
}

/// The entities of each FQN that several have, from those `declared` under
/// each: overloads share one, and `fqn_to_uuid` keeps a single one of them
/// (issue #35). A namespace is one, however many files declare it.
fn overloads(
    mut declared: HashMap<String, Vec<Uuid>>,
    kinds: &HashMap<Uuid, EntityKind>,
) -> HashMap<String, Vec<Uuid>> {
    declared.retain(|_, uuids| {
        let mut namespaces: Vec<&EntityKind> = Vec::new();
        uuids.retain(|uuid| match kinds.get(uuid) {
            Some(kind) if kind.is_namespace() => {
                let is_first = !namespaces.contains(&kind);
                namespaces.push(kind);
                is_first
            }
            _ => true,
        });
        uuids.len() > 1
    });
    declared
}

/// The projects of the repository, and which of them declare each type that
/// several do: `overloads` holds the entities sharing an FQN, and `extended`
/// the types that extension methods are called on.
fn projects_declaring(
    overloads: &HashMap<String, Vec<Uuid>>,
    fqns: &HashMap<Uuid, String>,
    files: &HashMap<Uuid, String>,
    kinds: &HashMap<Uuid, EntityKind>,
    extended: &HashMap<Uuid, String>,
) -> projects::Projects {
    let file_of = |uuid: &Uuid| files.get(uuid).map(String::as_str);
    let is_type = |uuid: &&Uuid| kinds.get(*uuid).is_some_and(named_types::is_type_kind);
    let types = overloads.iter().map(|(fqn, declared)| {
        let types = declared.iter().filter(is_type);
        (fqn.as_str(), types.filter_map(file_of).collect())
    });
    // Code calls an extension method without naming the class holding it, but
    // in Kotlin, where it is one of the code of that class.
    let is_named = |uuid: &Uuid, file: &str| {
        !extended.contains_key(uuid) || calls::Language::of_file(file) == calls::Language::Kotlin
    };
    let entities = fqns.iter().filter_map(|(uuid, fqn)| {
        let file = file_of(uuid).filter(|file| is_named(uuid, file))?;
        Some((uuid, fqn.as_str(), file))
    });
    projects::Projects::of_files(files.values().map(String::as_str)).with_types(types, entities)
}

impl LookupMaps {
    fn build(entities: &[ResolutionEntity], mut mappings: EntityMappings) -> Self {
        // The kinds read from the graph, then the batch's: a target outside
        // the batch keeps its kind, so a type (issue #67), HTML id or CSS
        // class (issue #88), method or constant (issue #96) resolves as it
        // does when the batch holds it.
        let kinds = entities.iter().map(|e| (e.uuid, e.kind.clone()));
        mappings.target_kinds.extend(kinds);
        let targets = rust_targets::Targets::of_index(entities, &mappings);
        let DeclarationMaps {
            uuid_to_file,
            uuid_to_arg_count,
            associated_functions,
            uuid_to_fqn,
            declared,
            order,
        } = DeclarationMaps::build(entities, &mappings, &targets);
        if !targets.is_empty() {
            rename_stored(&mut mappings, &uuid_to_fqn, &declared);
        }
        add_batch(&mut mappings, entities, &declared, &uuid_to_fqn);
        let rust_names = rust_calls::RustNames::of(&mappings);
        let EntityMappings {
            fqn_to_uuid,
            mut name_to_uuids,
            dependency_uuids,
            local_type_names,
            target_kinds: uuid_to_kind,
            // The supertypes stored in the graph; the batch's replace those of
            // a type it re-parsed (`add_supertypes`): a hierarchy walk goes on
            // past a type outside the batch (issue #89).
            extends_map,
            implements_map,
            supertypes,
            class_parents,
            extended_types,
            local_entities,
            file_representatives,
            internal_functions,
            included_sources,
            families,
            rust_files,
            rust_types,
            ..
        } = mappings;

        let rust_files = targets.told_by(&rust_files);
        let mut value_types = told::ValueTypes::of(entities, &local_entities);
        let import_scopes = import_scopes(entities, &mut value_types);
        let fqn_overloads = overloads(declared, &uuid_to_kind);
        let projects = projects_declaring(
            &fqn_overloads,
            &uuid_to_fqn,
            &uuid_to_file,
            &uuid_to_kind,
            &extended_types,
        );

        let foreign_callers = context::foreign_callers(
            &rust_files,
            &fqn_to_uuid,
            &mut name_to_uuids,
            &families,
            &internal_functions,
        );

        // The local entities first, then the dependencies', as they are read.
        for uuids in name_to_uuids.values_mut() {
            uuids.sort_by_key(|uuid| order.get(uuid).copied().unwrap_or(usize::MAX));
            uuids.dedup();
        }

        let uuid_to_name = constructible_names(entities, &name_to_uuids, &uuid_to_kind);
        let rust =
            rust_calls::RustIndex::new(rust_types, &rust_files, entities, rust_names, targets);
        let included_sources = context::compiled_sources(&included_sources);
        let namespace_aliases = namespace_aliases(entities, &local_entities, &uuid_to_kind);
        let modules = modules::ModuleIndex::build(entities, &local_entities, &uuid_to_kind, &order);
        let class_member_index = context::build_class_member_index(&fqn_to_uuid);
        let fqn_segments = context::FqnSegments::build(&fqn_to_uuid);

        let mut maps = Self {
            fqn_to_uuid,
            name_to_uuids,
            uuid_to_file,
            uuid_to_arg_count,
            associated_functions,
            uuid_to_fqn,
            uuid_to_kind,
            uuid_to_name,
            extends_map,
            implements_map,
            projects,
            supertypes,
            class_parents,
            open_classes: HashSet::new(),
            extended_types,
            modules,
            class_member_index,
            fqn_segments,
            fqn_overloads,
            dependency_uuids,
            local_type_names,
            import_scopes,
            file_representatives,
            internal_functions,
            included_sources,
            families,
            foreign_callers,
            rust,
            namespace_aliases,
            value_types,
        };
        maps.add_supertypes(entities);
        maps
    }

    /// Adds the supertypes the types of the batch write, in the place of
    /// those the graph holds for them.
    fn add_supertypes(&mut self, entities: &[ResolutionEntity]) {
        let mut declaring: Vec<&ResolutionEntity> = entities
            .iter()
            .filter(|e| e.reference_intents.iter().any(is_supertype))
            .collect();
        // The first type of a name is then the same in every run.
        declaring.sort_by_key(|e| (&e.file_path, e.start_line));

        let batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
        self.supertypes.retain(|uuid, _| !batch.contains(uuid));
        // A part of a C# class may be outside the batch, with its supertypes.
        let is_whole = |fqn: &str| {
            let parts = self.fqn_overloads.get(fqn).into_iter().flatten();
            parts.copied().all(|part| batch.contains(&part))
        };
        let of_other_parts = |known: &HashMap<String, Vec<String>>| {
            let parted = declaring.iter().filter(|e| !is_whole(&e.fqn));
            let stored = parted.filter_map(|e| Some((e.fqn.clone(), known.get(&e.fqn)?.clone())));
            stored.collect::<HashMap<String, Vec<String>>>()
        };
        let stored = [
            of_other_parts(&self.extends_map),
            of_other_parts(&self.implements_map),
        ];

        // A nested type names those its outer type inherits, which are known
        // once the supertypes of that one are: `class Builder extends
        // AbstractBuilder` in a class extending the one declaring it.
        let mut found = self.supertypes_of(&declaring);
        for _ in 0..MAX_INHERITED_SCOPES {
            self.know_supertypes(&declaring, &found, &stored);
            let again = self.supertypes_of(&declaring);
            let is_settled = again.extends == found.extends
                && again.implements == found.implements
                && again.by_declaration == found.by_declaration;
            found = again;
            if is_settled {
                break;
            }
        }
        self.class_parents.extend(found.class_parents);
        self.open_classes = found.open_classes;
    }

    /// Makes the supertypes `found` those of the types `declaring` them, with
    /// the ones `stored` has for the parts of these outside the batch.
    fn know_supertypes(
        &mut self,
        declaring: &[&ResolutionEntity],
        found: &BatchSupertypes,
        stored: &[HashMap<String, Vec<String>>; 2],
    ) {
        for ((known, of_batch), stored) in [
            (&mut self.extends_map, &found.extends),
            (&mut self.implements_map, &found.implements),
        ]
        .into_iter()
        .zip(stored)
        {
            let mut named: HashSet<&str> = HashSet::new();
            for e in declaring {
                let Some(supertypes) = of_batch.get(&e.fqn) else {
                    continue;
                };
                if named.insert(&e.name) && e.name != e.fqn {
                    known.insert(e.name.clone(), supertypes.clone());
                }
                let mut supertypes = supertypes.clone();
                supertypes.extend(stored.get(&e.fqn).into_iter().flatten().cloned());
                known.insert(e.fqn.clone(), supertypes);
            }
        }
        let by_declaration = found.by_declaration.iter();
        self.supertypes
            .extend(by_declaration.map(|(uuid, supertypes)| (*uuid, supertypes.clone())));
    }

    /// The supertypes `declaring` write. Each is the FQN of the type its edge
    /// leads to: a hierarchy walk then follows the edges, never a same-named
    /// type of another package (issue #118). One resolving to no type keeps
    /// its written name.
    fn supertypes_of(&self, declaring: &[&ResolutionEntity]) -> BatchSupertypes {
        let ctx = self.context();
        let scratch = RunMetrics::new(0);
        let mut of_batch = BatchSupertypes::default();
        for e in declaring {
            for intent in &e.reference_intents {
                let (written, supertypes) = match intent {
                    ReferenceIntent::Extends { parent, .. } => (parent, &mut of_batch.extends),
                    ReferenceIntent::Implements { interface, .. }
                        if !e.file_path.ends_with(".rs") =>
                    {
                        (interface, &mut of_batch.implements)
                    }
                    _ => continue,
                };
                let is_extended = matches!(intent, ReferenceIntent::Extends { .. });
                let around = outer_scope(e, intent.line(), &ctx);
                let target = resolve_type_name(written, e, &around, &ctx, &scratch);
                let fqn = target.and_then(|uuid| ctx.fqn_of(&uuid));
                let named = fqn.unwrap_or_else(|| around.as_declared(written));
                let named = named.to_string();
                let of_type = supertypes.entry(e.fqn.clone()).or_default();
                if !of_type.contains(&named) {
                    of_type.push(named.clone());
                }
                if LanguageFamily::has_types_by_project(&e.file_path) {
                    let of_declaration = of_batch.by_declaration.entry(e.uuid).or_default();
                    of_declaration.add(!is_extended, &named);
                }
                match target {
                    _ if !is_extended => {}
                    Some(parent) => {
                        let parents = of_batch.class_parents.entry(e.uuid).or_default();
                        parents.push((parent, named));
                    }
                    None => {
                        of_batch.open_classes.insert(e.uuid);
                    }
                }
            }
        }
        of_batch
    }

    fn context(&self) -> ResolutionContext<'_> {
        ResolutionContext {
            fqn_to_uuid: &self.fqn_to_uuid,
            name_to_uuids: &self.name_to_uuids,
            uuid_to_file: &self.uuid_to_file,
            extends_map: &self.extends_map,
            implements_map: &self.implements_map,
            projects: &self.projects,
            supertypes: &self.supertypes,
            class_parents: &self.class_parents,
            open_classes: &self.open_classes,
            extended_types: &self.extended_types,
            uuid_to_arg_count: Some(&self.uuid_to_arg_count),
            associated_functions: &self.associated_functions,
            uuid_to_fqn: Some(&self.uuid_to_fqn),
            uuid_to_kind: Some(&self.uuid_to_kind),
            uuid_to_name: Some(&self.uuid_to_name),
            class_member_index: &self.class_member_index,
            fqn_segments: &self.fqn_segments,
            fqn_overloads: &self.fqn_overloads,
            dependency_uuids: &self.dependency_uuids,
            local_type_names: &self.local_type_names,
            import_scopes: &self.import_scopes,
            modules: &self.modules,
            file_representatives: &self.file_representatives,
            internal_functions: &self.internal_functions,
            included_sources: &self.included_sources,
            families: &self.families,
            foreign_callers: &self.foreign_callers,
            rust: &self.rust,
            namespace_aliases: &self.namespace_aliases,
            value_types: &self.value_types,
        }
    }
}

pub fn resolve_reference_intents_with_context(
    entities: &mut [ResolutionEntity],
    fqn_to_uuid: HashMap<String, Uuid>,
    name_to_uuids: HashMap<String, Vec<Uuid>>,
) -> RunMetrics {
    resolve_reference_intents_with_mappings(
        entities,
        EntityMappings {
            fqn_to_uuid,
            name_to_uuids,
            ..EntityMappings::default()
        },
    )
}

/// Resolve the batch against `mappings`: the local repository plus any
/// dependency repositories loaded for cross-repo resolution.
pub fn resolve_reference_intents_with_mappings(
    entities: &mut [ResolutionEntity],
    mappings: EntityMappings,
) -> RunMetrics {
    let metrics = resolve_intents(entities, mappings);

    // JVM method-level OVERRIDES linking. Runs after type-level
    // Extends/Implements edges are resolved and before upsert. Additive and
    // batch-local here (see `overrides::link_method_overrides`);
    // `resolve_and_save_relationships` adds the supertypes outside the batch.
    overrides::link_method_overrides(entities);

    metrics
}

/// Resolves the reference intents of the batch into relationships, without
/// the method-level OVERRIDES pass.
fn resolve_intents(entities: &mut [ResolutionEntity], mappings: EntityMappings) -> RunMetrics {
    let maps = LookupMaps::build(entities, mappings);
    let ctx = maps.context();
    let metrics = RunMetrics::new(entities.len() as u64);

    entities.par_iter_mut().for_each(|entity| {
        let reference_intents = entity.reference_intents.clone();
        let mut seen: HashSet<(Uuid, RelationshipType)> = HashSet::new();

        for intent in &reference_intents {
            let (uuid, rel_type) = resolve_intent(intent, entity, &ctx, &metrics);
            let aliases = &maps.modules.aliases;
            let Some(uuid) = uuid.map(|u| aliases.get(&u).copied().unwrap_or(u)) else {
                continue;
            };
            push_relationship(uuid, rel_type, entity, &ctx, &mut seen);
        }
    });

    metrics
}

/// Pushes a resolved relationship onto the entity, but for one with itself
/// other than a call and one with what it declares, once each. The alias
/// redirection is applied by the caller before this point.
fn push_relationship(
    uuid: Uuid,
    rel_type: RelationshipType,
    entity: &mut ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    seen: &mut HashSet<(Uuid, RelationshipType)>,
) {
    let is_call = matches!(
        rel_type,
        RelationshipType::Calls | RelationshipType::MacroCalls
    );
    if uuid == entity.uuid && !is_call {
        return;
    }
    if rel_type == RelationshipType::References
        && let Some(uuid_to_fqn) = ctx.uuid_to_fqn
        && let Some(target_fqn) = uuid_to_fqn.get(&uuid)
        && target_fqn.starts_with(&format!("{}.", entity.fqn))
    {
        // A parent should not emit a References edge to one of
        // its own nested declarations (the parent → child
        // direction is implicit ownership, not a usage
        // reference). Examples: a record's static field typed
        // by one of its nested records.
        return;
    }
    if seen.insert((uuid, rel_type)) {
        entity.relationships.push((uuid, rel_type));
    }
}

/// The FQN of the type enclosing `entity`: the one the parser records (C#,
/// Kotlin, Rust), else the entity's FQN without its name when that ends with
/// the enclosing type (`qa.two.Page.head` → `qa.two.Page` in Java and
/// Groovy). A hierarchy walk then starts at the caller's own type, never at
/// a same-named type of another package (issue #118).
fn enclosing_type_fqn(entity: &ResolutionEntity) -> Option<&str> {
    if let Some(fqn) = entity.enclosing_class_fqn.as_deref() {
        return Some(fqn);
    }
    let class = entity.enclosing_class.as_deref()?;
    let owner = entity
        .fqn
        .strip_suffix(entity.name.as_str())?
        .strip_suffix('.')?;
    owner
        .strip_suffix(class)
        .is_some_and(|package| package.is_empty() || package.ends_with('.'))
        .then_some(owner)
}

/// Whether `intent` names a supertype.
fn is_supertype(intent: &ReferenceIntent) -> bool {
    matches!(
        intent,
        ReferenceIntent::Extends { .. } | ReferenceIntent::Implements { .. }
    )
}

/// The context a name written around `entity` on the line `line`, as those of
/// its supertypes are, is resolved from.
fn outer_scope<'a>(
    entity: &'a ResolutionEntity,
    line: usize,
    ctx: &'a ResolutionContext<'_>,
) -> calls::CallerScope<'a> {
    let of_file = calls::CallerScope::of_file(&entity.file_path, &entity.fqn);
    let extended_type = ctx.extended_types.get(&entity.uuid);
    // The methods of a class a function declares are in the function too.
    let of_class = (!entity.kind.is_type_like())
        .then(|| ctx.modules.locals.type_in(entity, line))
        .flatten();
    let (enclosing_class, enclosing_class_fqn) = match of_class {
        Some((name, fqn)) => (Some(name), Some(fqn)),
        None => (
            entity.enclosing_class.as_deref(),
            enclosing_type_fqn(entity),
        ),
    };
    calls::CallerScope {
        enclosing_class,
        enclosing_class_fqn,
        // In C# and Groovy it is a parameter like any other, not `this`.
        extended_type: extended_type
            .filter(|_| of_file.language == calls::Language::Kotlin)
            .map(String::as_str),
        object_types: &entity.object_types.around,
        inner_object_types: &entity.object_types.within,
        line,
        ..of_file
    }
}

/// The caller-side context an intent of `entity` on the line `line` is
/// resolved from. The calls of a type itself are those of its fields and of
/// its initializers, made in it.
fn caller_scope<'a>(
    entity: &'a ResolutionEntity,
    line: usize,
    ctx: &'a ResolutionContext<'_>,
) -> calls::CallerScope<'a> {
    let outer = outer_scope(entity, line, ctx);
    if entity.kind.is_type_like() && !entity.file_path.ends_with(".rs") {
        calls::CallerScope {
            enclosing_class: Some(&entity.name),
            enclosing_class_fqn: Some(&entity.fqn),
            ..outer
        }
    } else {
        outer
    }
}

/// The context the names of a pattern on the line `line` of `entity` are
/// resolved from. A type of C# has the references of those nested in it too:
/// each is made in the innermost one.
fn pattern_scope<'a>(
    entity: &'a ResolutionEntity,
    line: usize,
    ctx: &'a ResolutionContext<'_>,
) -> calls::CallerScope<'a> {
    let mut caller = caller_scope(entity, line, ctx);
    if let Some((class, fqn)) = ctx.modules.locals.type_in(entity, line) {
        caller.enclosing_class = Some(class);
        caller.enclosing_class_fqn = Some(fqn);
    }
    caller
}

/// The function handed over by a value `call` would call (issue #237).
fn resolve_passed(
    call: &ReferenceIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> Option<Uuid> {
    let (target, _) = resolve_intent(call, entity, ctx, metrics);
    target.filter(|uuid| may_be_passed(uuid, call, entity, ctx))
}

/// Maps a single reference intent to its resolved target UUID (if any) and
/// the relationship type the intent produces.
fn resolve_intent(
    intent: &ReferenceIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> (Option<Uuid>, RelationshipType) {
    if let ReferenceIntent::PassedFunction { call } = intent {
        let target = resolve_passed(call, entity, ctx, metrics);
        return (target, RelationshipType::References);
    }
    if entity.file_path.ends_with(".rs")
        && let Some((target, rel_type)) = rust_calls::resolve_rust_intent(intent, entity, ctx)
    {
        let is_call = rel_type == RelationshipType::Calls;
        let target = if is_call {
            target
        } else {
            counted(target, metrics)
        };
        return (target, rel_type);
    }
    let line = intent.line();
    let type_named = |name: &str, caller: calls::CallerScope<'_>| {
        resolve_type_name(name, entity, &caller, ctx, metrics)
    };
    match intent {
        ReferenceIntent::Call {
            method,
            receiver,
            arg_count,
            ..
        } => {
            let call = CallIntent {
                method: method.clone(),
                receiver: receiver.clone(),
                line,
                arg_count: *arg_count,
            };
            resolve_call(call, entity, ctx)
        }
        // Those only the files of that language make.
        ReferenceIntent::RustPathCall { .. } | ReferenceIntent::RustTypedCall { .. } => {
            (None, RelationshipType::Calls)
        }
        ReferenceIntent::RustMacroCall { .. } => (None, RelationshipType::MacroCalls),
        ReferenceIntent::MemberAccess {
            member, receiver, ..
        } => {
            let access = CallIntent {
                method: member.clone(),
                receiver: Some(receiver.clone()),
                line,
                arg_count: None,
            };
            resolve_member_access(&access, entity, ctx)
        }
        ReferenceIntent::Extends { parent, .. } => (
            type_named(parent, outer_scope(entity, line, ctx)),
            RelationshipType::Extends,
        ),
        // A Rust type is linked to its traits from the `impl` blocks of every
        // file ([`link_trait_impls`]).
        ReferenceIntent::Implements { .. } if entity.file_path.ends_with(".rs") => {
            (None, RelationshipType::Implements)
        }
        ReferenceIntent::Implements { interface, .. } => (
            type_named(interface, outer_scope(entity, line, ctx)),
            RelationshipType::Implements,
        ),
        ReferenceIntent::TypeReference { type_name, .. } => (
            type_named(type_name, caller_scope(entity, line, ctx)),
            RelationshipType::References,
        ),
        ReferenceIntent::PatternReference {
            name,
            is_type_first,
            ..
        } => {
            let caller = pattern_scope(entity, line, ctx);
            let constant = named_types::constant_in_pattern(name, *is_type_first, &caller, ctx);
            let target = match constant {
                Some(_) => counted(constant, metrics),
                None => type_named(name, caller),
            };
            (target, RelationshipType::References)
        }
        // A Kubernetes resource is named by its FQN (issue #113).
        ReferenceIntent::ValueReference { value_name, .. }
            if value_name.starts_with(K8S_FQN_PREFIX) =>
        {
            (
                ctx.fqn_to_uuid.get(value_name).copied(),
                RelationshipType::References,
            )
        }
        ReferenceIntent::ValueReference { value_name, .. } => (
            resolve_value(
                value_name,
                entity,
                &caller_scope(entity, line, ctx),
                ctx,
                metrics,
            ),
            RelationshipType::References,
        ),
        ReferenceIntent::RoutesTo { handler, .. } => (Some(*handler), RelationshipType::RoutesTo),
        _ => resolve_page_or_vcl_intent(intent, entity, ctx, metrics),
    }
}

/// Whether `target`, what a call of a name written as a value in `entity` would
/// be to, is a function it hands over. The members of a C++ class are only
/// under their paths (`&Motor::start`).
fn may_be_passed(
    target: &Uuid,
    call: &ReferenceIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> bool {
    let kind = ctx.kind_of(target);
    let is_bare = matches!(call, ReferenceIntent::Call { receiver: None, .. });
    let is_member = || kind == Some(&EntityKind::CppMethod) && receivers::is_method(target, ctx);
    // The name of a class stands for its constructor when it is called.
    let is_constructor = ctx.fqn_of(target).is_some_and(|fqn| {
        let mut names = fqn.rsplit(['.', ':']).filter(|name| !name.is_empty());
        let name = names.next();
        name == Some("__init__") || name == names.next()
    });
    let is_function = !is_constructor && kind.is_some_and(EntityKind::is_function_like);
    is_function && *target != entity.uuid && !(is_bare && is_member())
}

/// [`resolve_intent`] of what a page, or the code handling one, refers to, and
/// of what a VCL file does.
fn resolve_page_or_vcl_intent(
    intent: &ReferenceIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> (Option<Uuid>, RelationshipType) {
    let declared_in_vcl = |name: &str, kind: EntityKind| {
        let target = varnish::declared(name, &kind, &entity.file_path, ctx);
        counted(target, metrics)
    };
    match intent {
        ReferenceIntent::DomElementReference { element_id, .. } => (
            resolve_web_reference(element_id, EntityKind::HtmlId, entity, ctx, metrics),
            RelationshipType::ReferencesDOM,
        ),
        ReferenceIntent::CssClassUsage { class_name, .. } => (
            resolve_web_reference(class_name, EntityKind::CssClass, entity, ctx, metrics),
            RelationshipType::UsesCSSClass,
        ),
        ReferenceIntent::HtmlFileImport { file_path, .. } => (
            resolve_file_import(file_path, entity, ctx),
            RelationshipType::ImportsScript,
        ),
        ReferenceIntent::CssFileImport { file_path, .. } => (
            resolve_file_import(file_path, entity, ctx),
            RelationshipType::ImportsStylesheet,
        ),
        ReferenceIntent::VclSubCall { sub_name, .. } => {
            let call = CallIntent {
                method: sub_name.clone(),
                receiver: None,
                line: intent.line(),
                arg_count: None,
            };
            resolve_call(call, entity, ctx)
        }
        ReferenceIntent::VclBackendRef { backend_name, .. } => (
            declared_in_vcl(backend_name, EntityKind::VclBackend),
            RelationshipType::UsesBackend,
        ),
        ReferenceIntent::VclProbeRef { probe_name, .. } => (
            declared_in_vcl(probe_name, EntityKind::VclProbe),
            RelationshipType::UsesProbe,
        ),
        ReferenceIntent::VclAclRef { acl_name, .. } => (
            declared_in_vcl(acl_name, EntityKind::VclAcl),
            RelationshipType::UsesAcl,
        ),
        ReferenceIntent::VclInclude { path, .. } => (
            resolve_vcl_include(path, entity, ctx),
            RelationshipType::Includes,
        ),
        ReferenceIntent::VclVmodImport { module, .. } => (
            resolve_plain(module, entity, ctx, metrics),
            RelationshipType::ImportsVmod,
        ),
        ReferenceIntent::VclUnusedRef { name, .. } => (
            resolve_plain(name, entity, ctx, metrics),
            RelationshipType::DeclaredUnused,
        ),
        // Those of [`resolve_intent`].
        _ => (None, RelationshipType::References),
    }
}

/// The first entity of the file an HTML script or stylesheet import names
/// (`<script src>`, `<link rel="stylesheet" href>`), taken from the HTML
/// file's directory (issue #142).
fn resolve_file_import(
    reference: &str,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    import_target_candidates(&entity.file_path, reference)
        .iter()
        .find_map(|path| ctx.file_representatives.get(path).copied())
}

/// Every file the HTML script and stylesheet imports of `entities` may name.
fn imported_file_candidates(entities: &[ResolutionEntity]) -> Vec<String> {
    let mut files: Vec<String> = entities
        .iter()
        .flat_map(|entity| {
            entity
                .reference_intents
                .iter()
                .filter_map(|intent| match intent {
                    ReferenceIntent::HtmlFileImport { file_path, .. }
                    | ReferenceIntent::CssFileImport { file_path, .. } => {
                        Some(import_target_candidates(&entity.file_path, file_path))
                    }
                    _ => None,
                })
        })
        .flatten()
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The target of `call`, and what `entity` makes of it. An argument
/// (`retry(onError)`) is given as a call of it without arguments of its own: a
/// function will be called, a constant of JavaScript is only read.
fn resolve_call(
    call: CallIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> (Option<Uuid>, RelationshipType) {
    let is_argument = call.arg_count.is_none();
    let is_binding = |_: &usize| overrides::call_arity_is_binding(&entity.file_path);
    let call = CallIntent {
        arg_count: call.arg_count.filter(is_binding),
        ..call
    };
    let caller = caller_scope(entity, call.line, ctx);
    let target = calls::resolve_single_call_intent(&call, &caller, ctx)
        .map(|uuid| calls::redirect_class_call_to_constructor(uuid, &entity.file_path, ctx));
    let is_constant = |uuid| ctx.kind_of(&uuid) == Some(&EntityKind::Constant);
    let rel_type = if is_argument && target.is_some_and(is_constant) {
        RelationshipType::References
    } else {
        RelationshipType::Calls
    };
    (target, rel_type)
}

/// A member access resolves like a call on its receiver (issue #49), but the
/// edge depends on the target: reading a getter (or taking a method
/// reference) runs code, so it is a call; reading or writing a field or
/// constant is a reference. The kinds of the targets outside the batch are
/// read from the graph, so the edge is the same on an incremental run as on
/// a `--clean` one (issue #96); a target of unknown kind is treated as a
/// field.
fn resolve_member_access(
    access: &CallIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> (Option<Uuid>, RelationshipType) {
    let caller = caller_scope(entity, access.line, ctx);
    let resolved = receivers::resolve_member_access(access, &caller, ctx);
    let callable = resolved
        .and_then(|uuid| ctx.uuid_to_kind.and_then(|kinds| kinds.get(&uuid)))
        .is_some_and(|kind| {
            matches!(
                kind,
                EntityKind::Method | EntityKind::Function | EntityKind::ObjcMethod
            )
        });
    let rel_type = if callable {
        RelationshipType::Calls
    } else {
        RelationshipType::References
    };
    (resolved, rel_type)
}

/// Counts what a reference led to, `None` being an unresolved one.
fn counted(target: Option<Uuid>, metrics: &RunMetrics) -> Option<Uuid> {
    let counter = if target.is_some() {
        &metrics.references_resolved
    } else {
        &metrics.references_unresolved
    };
    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    target
}

/// What a name used as a value stands for: a JavaScript, TypeScript or Python
/// one is told by the imports of its file.
fn resolve_value(
    name: &str,
    entity: &ResolutionEntity,
    caller: &calls::CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> Option<Uuid> {
    match named_types::referenced_value(name, caller, ctx) {
        Some(target) => counted(target, metrics),
        None => resolve_plain(name, entity, ctx, metrics),
    }
}

/// Name-only non-call reference resolution (no kind/FQN disambiguation).
fn resolve_plain(
    name: &str,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> Option<Uuid> {
    non_calls::resolve_non_call_reference(name, entity, false, ctx, metrics)
}

/// Web-reference resolution (REFERENCES_DOM / USES_CSS_CLASS): routed to the
/// kind-exact resolver — the intent already names the exact kind it targets,
/// so the plain ambiguity-prone ladder must not run (see
/// [`non_calls::resolve_web_reference`]).
fn resolve_web_reference(
    name: &str,
    preferred: EntityKind,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> Option<Uuid> {
    non_calls::resolve_web_reference(
        name,
        preferred,
        &entity.file_path,
        ctx.name_to_uuids,
        ctx.uuid_to_file,
        ctx.uuid_to_kind,
        metrics,
    )
}

/// Non-call reference resolution with kind/FQN disambiguation. The name of a
/// supertype is one of the scopes around `entity`: a class does not see its
/// own member types there.
fn resolve_type_name(
    name: &str,
    entity: &ResolutionEntity,
    caller: &calls::CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
    metrics: &RunMetrics,
) -> Option<Uuid> {
    if let Some(target) = named_types::referenced_type(name, caller, ctx) {
        return counted(target, metrics);
    }
    if let Some(uuid) = type_in_enclosing_scopes(name, entity, ctx) {
        return counted(Some(uuid), metrics);
    }
    non_calls::resolve_non_call_reference(name, entity, true, ctx, metrics)
}

/// The type a simple `name` denotes from inside `entity`, looked up in the
/// scopes enclosing it, innermost first: from `qa.two.Page`, `Base` is
/// `qa.two.Base` whatever other `Base` the repositories declare (issue #118).
/// A package or module scope (lowercase last segment) is the last one tried:
/// Java, Kotlin, Groovy and Rust see a parent package's types only through
/// an import. `None` leaves the name to the name-based ladder.
fn type_in_enclosing_scopes(
    name: &str,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let scope_fqn = entity.fqn.as_str();
    let is_simple = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let (Some(kinds), Some(fqns)) = (ctx.uuid_to_kind, ctx.uuid_to_fqn) else {
        return None;
    };
    if !is_simple {
        return None;
    }
    let types: Vec<Uuid> = ctx
        .name_to_uuids
        .get(name)?
        .iter()
        .filter(|uuid| kinds.get(*uuid).is_some_and(EntityKind::is_type_like))
        .filter(|uuid| ctx.is_of_callable_language(uuid, &entity.file_path))
        .copied()
        .collect();
    let types = ctx.seen_from(types, &entity.file_path);
    let separator = if scope_fqn.contains("::") { "::" } else { "." };
    let mut scope = scope_fqn;
    while let Some((outer, _)) = scope.rsplit_once(separator) {
        let candidate = format!("{outer}{separator}{name}");
        if let Some(uuid) = types
            .iter()
            .find(|uuid| fqns.get(*uuid).is_some_and(|fqn| *fqn == candidate))
        {
            return Some(*uuid);
        }
        let is_package = outer
            .rsplit(separator)
            .next()
            .is_some_and(|segment| segment.starts_with(char::is_lowercase));
        if is_package {
            break;
        }
        scope = outer;
    }
    None
}

/// Resolve the batch by itself: no other entity is known.
pub fn resolve_reference_intents(entities: &mut [ResolutionEntity]) -> RunMetrics {
    resolve_reference_intents_with_mappings(entities, EntityMappings::default())
}

/// Whether the first parameter of a Rust `signature` is `self`, by value or
/// by reference, with a lifetime, `mut` or a type or not.
fn takes_self(signature: &str) -> bool {
    let parameters = signature.split_once('(').map_or("", |(_, after)| after);
    let first = parameters.split([',', ':', ')']).next().unwrap_or("");
    first.rsplit([' ', '&', '\n', '\t']).next() == Some("self")
}

fn count_params_from_signature(sig: &str) -> Option<usize> {
    let open = sig.rfind('(')?;
    let close = sig.rfind(')')?;
    if close <= open {
        return None;
    }
    let params = sig[open + 1..close].trim();
    if params.is_empty() {
        Some(0)
    } else {
        Some(params.chars().filter(|&c| c == ',').count() + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::test_utils::*;
    use super::*;
    use crate::models::{ReferenceIntent, RelationshipType, ResolutionEntity};

    /// The `fqn (kind)` of each type a Rust function of `src/braced.rs`
    /// references through `type_names`, among `declared` entities
    /// `(name, fqn, file, kind)`.
    fn rust_type_reference_targets(
        type_names: &[&str],
        declared: &[(&str, &str, &str, EntityKind)],
    ) -> Vec<String> {
        let mut user = mock_resolution_entity_with_kind(
            "anchor",
            "qa::braced::anchor",
            None,
            "src/braced.rs",
            EntityKind::RustFunction,
        );
        user.reference_intents = type_names
            .iter()
            .map(|type_name| ReferenceIntent::TypeReference {
                type_name: type_name.to_string(),
                line: 1,
            })
            .collect();
        let mut entities = vec![user];
        entities.extend(declared.iter().map(|(name, fqn, file, kind)| {
            mock_resolution_entity_with_kind(name, fqn, None, file, kind.clone())
        }));
        resolve_reference_intents(&mut entities);
        entities[0]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| format!("{} ({:?})", e.fqn, e.kind))
            .collect()
    }

    /// Issue #146: a Rust type reference the parser qualified binds to the
    /// type of that FQN, beside a same-named type of another module and the
    /// `impl` block sharing its FQN. One no type has (a re-export) falls
    /// back to the simple name, as before.
    #[test]
    fn test_rust_qualified_type_reference_binds_its_fqn() {
        let declared = [
            (
                "Config",
                "qa::alpha::Config",
                "src/alpha.rs",
                EntityKind::RustStruct,
            ),
            (
                "Config",
                "qa::beta::Config",
                "src/beta.rs",
                EntityKind::RustImpl,
            ),
            (
                "Config",
                "qa::beta::Config",
                "src/beta.rs",
                EntityKind::RustStruct,
            ),
            (
                "Only",
                "qa::inner::Only",
                "src/inner.rs",
                EntityKind::RustStruct,
            ),
            (
                "helper",
                "qa::util::helper",
                "src/util.rs",
                EntityKind::RustFunction,
            ),
        ];
        assert_eq!(
            rust_type_reference_targets(&["qa::beta::Config"], &declared),
            ["qa::beta::Config (RustStruct)"]
        );
        // A re-export: the simple name, unique.
        assert_eq!(
            rust_type_reference_targets(&["qa::Only"], &declared),
            ["qa::inner::Only (RustStruct)"]
        );
        // A `use` may import a function.
        assert_eq!(
            rust_type_reference_targets(&["qa::util::helper"], &declared),
            ["qa::util::helper (RustFunction)"]
        );
        // A re-export of an ambiguous name, another crate.
        assert!(rust_type_reference_targets(&["qa::Config", "serde::Only"], &declared).is_empty());
    }

    /// Issue #142: a `<script src>` / `<link rel="stylesheet" href>` links
    /// the import to the first entity of the file it names from the HTML
    /// file's directory, never by looking the raw path up as an FQN.
    #[test]
    fn test_html_imports_link_to_the_imported_files() {
        let mut page = mock_resolution_entity_with_kind(
            "import(js/app.js)",
            "web/index.html::import(js/app.js)",
            None,
            "web/index.html",
            EntityKind::Function,
        );
        page.reference_intents = vec![
            ReferenceIntent::HtmlFileImport {
                file_path: "js/app.js".to_string(),
                line: 3,
            },
            ReferenceIntent::CssFileImport {
                file_path: "/css/site.css?v=2".to_string(),
                line: 4,
            },
            ReferenceIntent::HtmlFileImport {
                file_path: "https://cdn.example.com/lib.js".to_string(),
                line: 5,
            },
            ReferenceIntent::HtmlFileImport {
                file_path: "js/missing.js".to_string(),
                line: 6,
            },
        ];
        let mut entities = vec![page];
        assert_eq!(
            imported_file_candidates(&entities),
            [
                "css/site.css",
                "web/css/site.css",
                "web/js/app.js",
                "web/js/missing.js"
            ]
        );
        let (script, stylesheet, decoy) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mappings = EntityMappings {
            // The raw paths as FQNs must not be what links them.
            fqn_to_uuid: HashMap::from([("js/app.js".to_string(), decoy)]),
            file_representatives: HashMap::from([
                ("web/js/app.js".to_string(), script),
                ("css/site.css".to_string(), stylesheet),
            ]),
            ..EntityMappings::default()
        };
        resolve_reference_intents_with_mappings(&mut entities, mappings);
        assert_eq!(
            entities[0].relationships,
            vec![
                (script, RelationshipType::ImportsScript),
                (stylesheet, RelationshipType::ImportsStylesheet)
            ]
        );
    }

    /// Issue #118: a simple type name resolves in the scopes enclosing the
    /// referencing entity first — its enclosing types, then its package or
    /// namespace — and a package is the last scope tried: a parent
    /// namespace is searched only when capitalized (C#).
    #[test]
    fn test_type_names_resolve_in_the_enclosing_scopes() {
        let class = |fqn: &str, file: &str| {
            let name = fqn.rsplit('.').next().unwrap();
            mock_resolution_entity_with_kind(name, fqn, None, file, EntityKind::Class)
        };
        let extends_target = |child: &str, file: &str, types: &[&str]| {
            let mut page = class(child, file);
            page.reference_intents.push(ReferenceIntent::Extends {
                parent: "Base".to_string(),
                line: 1,
            });
            let mut entities = vec![page];
            entities.extend(types.iter().map(|fqn| class(fqn, &format!("{fqn}.x"))));
            resolve_reference_intents(&mut entities);
            entities[0]
                .relationships
                .iter()
                .filter(|(_, rel)| *rel == RelationshipType::Extends)
                .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
                .map(|e| e.fqn.clone())
                .collect::<Vec<_>>()
        };
        // Groovy: no import scope, the package's own `Base`.
        assert_eq!(
            extends_target(
                "qa.gtwo.Page",
                "qa/gtwo/Page.groovy",
                &["qa.gone.Base", "qa.gtwo.Base"]
            ),
            ["qa.gtwo.Base"]
        );
        // C#: namespaces nest, so `Qa.Base` is visible from `Qa.Ctwo`.
        assert_eq!(
            extends_target(
                "Qa.Ctwo.Page",
                "Qa/Ctwo/Page.cs",
                &["Qa.Base", "Other.Base"]
            ),
            ["Qa.Base"]
        );
        // A package does not see its parent's types: still ambiguous.
        assert!(
            extends_target(
                "qa.two.Page",
                "qa/two/Page.groovy",
                &["qa.Base", "other.Base"]
            )
            .is_empty()
        );
    }

    #[test]
    fn test_resolve_deduplication() {
        let mut caller = mock_resolution_entity("A", "A", None);
        let callee = mock_resolution_entity("B", "B", None);

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "B".to_string(),
            receiver: None,
            line: 1,
            arg_count: None,
        });
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "B".to_string(),
            receiver: None,
            line: 2,
            arg_count: None,
        });

        let mut entities = vec![caller, callee];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 1);
    }

    /// Issue #33: an endpoint routes to its handler by UUID, even when a
    /// same-named method exists elsewhere.
    #[test]
    fn test_routes_to_binds_the_handler_uuid() {
        let handler =
            mock_resolution_entity("read", "com.a.ItemsResource.read", Some("ItemsResource"));
        let homonym = mock_resolution_entity("read", "com.b.Other.read", Some("Other"));
        let mut endpoint = mock_resolution_entity_with_kind(
            "GET /items",
            "com.a.ItemsResource.read[GET /items]",
            Some("ItemsResource"),
            "test/file.java",
            EntityKind::HttpEndpoint,
        );
        endpoint.reference_intents.push(ReferenceIntent::RoutesTo {
            handler: handler.uuid,
            line: 3,
        });
        let handler_uuid = handler.uuid;
        let mut entities = vec![endpoint, homonym, handler];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(handler_uuid, RelationshipType::RoutesTo)]
        );
    }

    #[test]
    fn test_resolve_context_deduplication() {
        let mut caller = mock_resolution_entity("caller", "caller", None);
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "unique_func".to_string(),
            receiver: None,
            line: 1,
            arg_count: None,
        });

        let entity =
            mock_resolution_entity_at("unique_func", "unique_func", None, "test/unique.java");
        let uuid = entity.uuid;

        let fqn_to_uuid = HashMap::from([("unique_func".to_string(), uuid)]);
        let name_to_uuids = HashMap::from([("unique_func".to_string(), vec![uuid])]);

        let mut batch = vec![caller, entity];
        resolve_reference_intents_with_context(&mut batch, fqn_to_uuid, name_to_uuids);

        assert_eq!(batch[0].relationships.len(), 1);
        assert_eq!(batch[0].relationships[0].0, uuid);
    }

    #[test]
    fn test_parallel_resolution_deterministic() {
        let mut entities: Vec<ResolutionEntity> = (0..50)
            .map(|i| {
                let mut e = mock_resolution_entity_with_kind(
                    &format!("Entity{i}"),
                    &format!("com.example.Entity{i}"),
                    Some(&format!("Class{i}")),
                    "test/file.java",
                    EntityKind::Class,
                );
                if i % 2 == 0 && i + 1 < 50 {
                    e.reference_intents.push(ReferenceIntent::TypeReference {
                        type_name: format!("Entity{}", i + 1),
                        line: 1,
                    });
                }
                e
            })
            .collect();

        resolve_reference_intents(&mut entities);

        for i in (0..50).step_by(2) {
            if i + 1 < 50 {
                let caller = &entities[i];
                let callee = &entities[i + 1];
                assert!(
                    caller
                        .relationships
                        .contains(&(callee.uuid, RelationshipType::References))
                );
            }
        }
    }

    /// Collect every `(caller FQN, target UUID, relationship type)` triple as
    /// a set so runs can be compared without depending on push order.
    fn relationship_set(
        entities: &[ResolutionEntity],
    ) -> HashSet<(String, Uuid, RelationshipType)> {
        entities
            .iter()
            .flat_map(|e| {
                e.relationships
                    .iter()
                    .map(move |(uuid, rel)| (e.fqn.clone(), *uuid, *rel))
            })
            .collect()
    }

    /// Run [`resolve_reference_intents`] `runs` times over clones of
    /// `entities` and assert the resulting relationship set is identical on
    /// every run.
    ///
    /// Each run builds fresh `HashMap`s, so `RandomState` reshuffles their
    /// iteration order. Any "first match wins" scan over a map therefore
    /// returns a different target on each run — which is exactly the bug this
    /// harness exists to catch. Cloning the fixture keeps UUIDs stable so the
    /// sets are directly comparable.
    fn assert_resolution_deterministic(
        entities: &[ResolutionEntity],
        runs: usize,
    ) -> HashSet<(String, Uuid, RelationshipType)> {
        let mut reference: Option<HashSet<(String, Uuid, RelationshipType)>> = None;
        for run in 0..runs {
            let mut batch = entities.to_vec();
            resolve_reference_intents(&mut batch);
            let got = relationship_set(&batch);
            match &reference {
                None => reference = Some(got),
                Some(expected) => assert_eq!(
                    &got, expected,
                    "run {run} produced a different relationship set: HashMap \
                     iteration order leaked into the resolution result"
                ),
            }
        }
        reference.expect("at least one run is required")
    }

    /// Regression: `resolve_receiver_call` matched candidate FQNs by
    /// substring (`fqn.contains("Widget.render")`) and returned the first hit
    /// out of `fqn_to_uuid`. Three `render` methods under distinct module
    /// paths all contain `Widget.render`, so the edge landed on an arbitrary
    /// one of them depending on `RandomState`.
    #[test]
    fn test_resolution_deterministic_under_fqn_substring_collisions() {
        let mut entities: Vec<ResolutionEntity> = [
            ("pkg.alpha.Widget.render", "src/alpha.java"),
            ("pkg.beta.Widget.render", "src/beta.java"),
            ("pkg.gamma.delta.Widget.render", "src/gamma.java"),
        ]
        .into_iter()
        .map(|(fqn, file)| {
            mock_resolution_entity_with_kind(
                "render",
                fqn,
                Some("Widget"),
                file,
                EntityKind::Method,
            )
        })
        .collect();
        // `pkg.alpha.Widget.render` is the lexicographically smallest match.
        let expected_target = entities[0].uuid;

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "pkg.app.caller",
            None,
            "src/app.java",
            EntityKind::Method,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "render".to_string(),
            receiver: Some("widget".to_string()),
            line: 1,
            arg_count: None,
        });
        entities.push(caller);

        let rels = assert_resolution_deterministic(&entities, 64);
        assert_eq!(
            rels,
            HashSet::from([(
                "pkg.app.caller".to_string(),
                expected_target,
                RelationshipType::Calls
            )]),
            "an ambiguous receiver match must resolve to the lexicographically \
             smallest matching FQN"
        );
    }

    /// Same substring collision, but the caller lives in the same file as one
    /// of the candidates: same-file locality must win over the FQN ordering.
    #[test]
    fn test_resolution_prefers_same_file_candidate_in_fqn_scan() {
        let mut entities: Vec<ResolutionEntity> = [
            ("pkg.alpha.Widget.render", "src/alpha.java"),
            ("pkg.beta.Widget.render", "src/beta.java"),
            ("pkg.gamma.delta.Widget.render", "src/gamma.java"),
        ]
        .into_iter()
        .map(|(fqn, file)| {
            mock_resolution_entity_with_kind(
                "render",
                fqn,
                Some("Widget"),
                file,
                EntityKind::Method,
            )
        })
        .collect();
        // Same file as `pkg.beta.Widget.render`, which is NOT the smallest FQN.
        let expected_target = entities[1].uuid;

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "pkg.app.caller",
            None,
            "src/beta.java",
            EntityKind::Method,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "render".to_string(),
            receiver: Some("widget".to_string()),
            line: 1,
            arg_count: None,
        });
        entities.push(caller);

        let rels = assert_resolution_deterministic(&entities, 64);
        assert_eq!(
            rels,
            HashSet::from([(
                "pkg.app.caller".to_string(),
                expected_target,
                RelationshipType::Calls
            )]),
            "a candidate declared in the caller's own file must win over the FQN ordering"
        );
    }

    /// Regression: `lookup_method_in_class_hierarchy` matched classes by
    /// suffix (`class_fqn.ends_with(".ChatModel")`) and returned the first hit
    /// out of `uuid_to_fqn`. Several `ChatModel` classes across modules each
    /// own a `run` method, so `super.run()` landed on an arbitrary one
    /// depending on `RandomState`.
    #[test]
    fn test_resolution_deterministic_under_class_suffix_collisions() {
        let mut entities: Vec<ResolutionEntity> = [
            ("pkg.alpha.ChatModel", "src/alpha.java"),
            ("pkg.beta.ChatModel", "src/beta.java"),
            ("pkg.gamma.delta.ChatModel", "src/gamma.java"),
        ]
        .into_iter()
        .map(|(fqn, file)| {
            mock_resolution_entity_with_kind("ChatModel", fqn, None, file, EntityKind::Class)
        })
        .collect();

        let mut run_methods: Vec<ResolutionEntity> = [
            ("pkg.alpha.ChatModel.run", "src/alpha.java"),
            ("pkg.beta.ChatModel.run", "src/beta.java"),
            ("pkg.gamma.delta.ChatModel.run", "src/gamma.java"),
        ]
        .into_iter()
        .map(|(fqn, file)| {
            mock_resolution_entity_with_kind(
                "run",
                fqn,
                Some("ChatModel"),
                file,
                EntityKind::Method,
            )
        })
        .collect();
        // `pkg.alpha.ChatModel` is the lexicographically smallest class FQN
        // matching the `.ChatModel` suffix.
        let expected_target = run_methods[0].uuid;
        entities.append(&mut run_methods);

        // `Child extends ChatModel` populates the extends map that
        // `resolve_super_call` walks. The parent name itself is ambiguous
        // (three `ChatModel` classes), so that edge is skipped as ambiguous
        // and the expected set below holds only the super call.
        let mut child = mock_resolution_entity_with_kind(
            "Child",
            "pkg.app.Child",
            None,
            "src/app.java",
            EntityKind::Class,
        );
        child.reference_intents.push(ReferenceIntent::Extends {
            parent: "ChatModel".to_string(),
            line: 1,
        });
        entities.push(child);

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "pkg.app.Child.caller",
            Some("Child"),
            "src/app.java",
            EntityKind::Method,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "run".to_string(),
            receiver: Some("super".to_string()),
            line: 1,
            arg_count: None,
        });
        entities.push(caller);

        let rels = assert_resolution_deterministic(&entities, 64);
        assert_eq!(
            rels,
            HashSet::from([(
                "pkg.app.Child.caller".to_string(),
                expected_target,
                RelationshipType::Calls
            )]),
            "an ambiguous class-suffix match must resolve to the \
             lexicographically smallest matching class FQN"
        );
    }

    /// Regression: `resolve_vcl_include`'s basename fallback scanned
    /// `fqn_to_uuid` and returned the first hit. Several VCL files can share a
    /// basename (`alpha/shared.vcl`, `beta/shared.vcl`), so the `Includes`
    /// edge landed on an arbitrary one depending on `RandomState`.
    #[test]
    fn test_resolution_deterministic_under_vcl_basename_collisions() {
        let mut entities: Vec<ResolutionEntity> = [
            "vcl:myrepo:alpha/shared.vcl",
            "vcl:myrepo:beta/shared.vcl",
            "vcl:myrepo:gamma/delta/shared.vcl",
        ]
        .into_iter()
        .map(|fqn| {
            mock_resolution_entity_with_kind(
                "shared",
                fqn,
                None,
                fqn.trim_start_matches("vcl:myrepo:"),
                EntityKind::Function,
            )
        })
        .collect();
        // `vcl:myrepo:alpha/shared.vcl` is the lexicographically smallest
        // FQN with the `shared.vcl` basename.
        let expected_target = entities[0].uuid;

        let mut caller = mock_resolution_entity_with_kind(
            "entry",
            "vcl:myrepo:entry.vcl",
            None,
            "entry.vcl",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::VclInclude {
            path: "shared.vcl".to_string(),
            line: 1,
        });
        entities.push(caller);

        let rels = assert_resolution_deterministic(&entities, 64);
        assert_eq!(
            rels,
            HashSet::from([(
                "vcl:myrepo:entry.vcl".to_string(),
                expected_target,
                RelationshipType::Includes
            )]),
            "an ambiguous VCL include basename match must resolve to the \
             lexicographically smallest matching FQN"
        );
    }

    /// The `include` lines naming a file share its FQN: they are never the
    /// target of one, and neither is a file whose name only ends alike.
    #[test]
    fn test_vcl_include_targets_the_file() {
        let entity = |file: &str, declared_as: &str| {
            let fqn = format!("vcl:repo:{declared_as}");
            mock_resolution_entity_with_kind(declared_as, &fqn, None, file, EntityKind::VclVersion)
        };
        let include = |file: &str, path: &str| ResolutionEntity {
            reference_intents: vec![ReferenceIntent::VclInclude {
                path: path.to_string(),
                line: 1,
            }],
            ..entity(file, path)
        };
        for (file, path, expected) in [
            ("a.vcl", "routes.vcl", Some("routes.vcl")),
            ("a.vcl", "sub/near.vcl", Some("sub/near.vcl")),
            ("sub/b.vcl", "near.vcl", Some("sub/near.vcl")),
            ("a.vcl", "/etc/varnish/near.vcl", Some("sub/near.vcl")),
            ("a.vcl", "es.vcl", None),
            ("a.vcl", "missing.vcl", None),
        ] {
            let mut entities = vec![include(file, path), include("0.vcl", path)];
            let declared = ["routes.vcl", "sub/near.vcl", "zed/near.vcl"];
            entities.extend(declared.map(|declared| entity(declared, declared)));
            let files: HashMap<Uuid, String> = entities
                .iter()
                .map(|e| (e.uuid, e.file_path.clone()))
                .collect();
            resolve_reference_intents(&mut entities);
            let target = entities[0]
                .relationships
                .first()
                .map(|(uuid, _)| &files[uuid]);
            assert_eq!(target.map(String::as_str), expected, "{path} from {file}");
        }
    }

    #[test]
    fn test_parallel_resolution_deduplication() {
        let mut caller = mock_resolution_entity("A", "A", None);
        let callee = mock_resolution_entity("B", "B", None);

        for i in 0..100 {
            caller.reference_intents.push(ReferenceIntent::Call {
                method: "B".to_string(),
                receiver: None,
                line: i,
                arg_count: None,
            });
        }

        let mut entities = vec![caller, callee];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 1);
    }

    #[test]
    fn test_parallel_resolution_many_to_one() {
        let callee = mock_resolution_entity_with_kind(
            "Target",
            "com.Target",
            None,
            "test/target.java",
            EntityKind::Class,
        );
        let callee_uuid = callee.uuid;

        let mut callers: Vec<ResolutionEntity> = (0..20)
            .map(|i| {
                let mut e =
                    mock_resolution_entity(&format!("Caller{i}"), &format!("com.Caller{i}"), None);
                e.reference_intents.push(ReferenceIntent::TypeReference {
                    type_name: "Target".to_string(),
                    line: 1,
                });
                e
            })
            .collect();

        let mut entities = vec![callee];
        entities.append(&mut callers);
        resolve_reference_intents(&mut entities);

        for e in entities.iter().skip(1) {
            assert_eq!(e.relationships.len(), 1);
            assert_eq!(
                e.relationships[0],
                (callee_uuid, RelationshipType::References)
            );
        }
    }

    #[test]
    fn takes_self_reads_the_first_parameter() {
        for (signature, expected) in [
            ("(&self)", true),
            ("(self)", true),
            ("(mut self, other: u8)", true),
            ("(&'a mut self)", true),
            ("(\n        &self,\n        limit: usize,\n    )", true),
            ("(self: Box<Self>)", true),
            ("()", false),
            ("(path: &Path)", false),
            ("(myself: u8)", false),
            ("(other: &Self, this: u8)", false),
        ] {
            assert_eq!(takes_self(signature), expected, "{signature}");
        }
    }
}
