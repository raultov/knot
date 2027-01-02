//! Pipeline orchestration and execution.
//!
//! This module encapsulates the core indexing pipeline logic that coordinates
//! all stages: discovery, parsing, preparation, embedding, ingestion, and relationship resolution.

use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};

use crate::config::{
    CHANNEL_BATCHES, Config, MAX_BATCH_SIZE, MAX_INGEST_CONCURRENCY, bounded_count,
    max_rayon_threads,
};
use crate::db::{
    graph::GraphDb, graph::IncomingEdge, graph::IncomingEdgeExt, graph::Member,
    graph::RepoQueryExt, graph::RestoredEdges, graph::UpsertExt, vector::VectorDb,
    vector::VectorSearchExt,
};
use crate::models::{EmbeddedEntity, ParsedEntity, ResolutionEntity};
use crate::pipeline::{
    embed::{Embedder, needs_reset},
    files::{
        ParsedFiles, calculate_files_to_delete, calculate_files_to_parse,
        classify_files_for_indexing, to_repo_relative, update_index_state,
    },
    ingest::{
        Projects, RunMetrics, ingest_batch, link_cross_repo_dependencies, link_http_calls,
        link_http_calls_if_facts_changed, link_trait_impls, print_run_summary,
        resolve_relationships, save_relationships,
    },
    input::discover_files,
    parser::{
        FileDependenciesCallback, FileParsedCallback, FileReadCallback, ParseCallbacks,
        ParseConfig, parse_files_stream,
    },
    prepare::prepare_entities,
    progress::{IndexingStage, ProgressEvent, ProgressTracker},
    rebind::{DeclaredBefore, Rebinding, Rebound, UnchangedFiles, keep_new_edges},
    run_lock::RunLock,
    state::{FileDependencies, IndexState, ReadHashes},
};
use crate::startup_guard::RepoEmbedMarker;

/// Existing entry point — unchanged signature. Creates a private throwaway
/// tracker internally so progress *logging* always happens (knot-indexer
/// gets the log lines for free without opting into the API).
pub async fn run_indexing_pipeline(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    index_state: &mut IndexState,
) -> Result<RunMetrics> {
    run_indexing_pipeline_with_progress(
        cfg,
        vector_db,
        graph_db,
        index_state,
        Arc::new(ProgressTracker::new()),
    )
    .await
}

/// New entry point for callers that want to observe progress (knot-server).
/// The caller keeps a clone of `progress` and polls `snapshot()` from
/// another task/thread while this future runs.
///
/// The run waits for any other one going on in the directory to end (issue
/// #290). Without `cfg.clean`, `index_state` is then the state file, whatever
/// the caller read before.
pub async fn run_indexing_pipeline_with_progress(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    index_state: &mut IndexState,
    progress: Arc<ProgressTracker>,
) -> Result<RunMetrics> {
    progress.begin_run(&cfg.repo_name);
    let result = run_pipeline_inner(cfg, vector_db, graph_db, index_state, &progress).await;
    match &result {
        Ok(_) => {
            progress.complete();
            // A final line with every counter, so operators see the run
            // reach 100%.
            progress.snapshot().log_progress(ProgressEvent::Complete);
        }
        Err(e) => progress.fail(&format!("{e:#}")),
    }
    result
}

/// Core indexing pipeline orchestrator.
///
/// This function coordinates all stages of the indexing process:
/// 1. Discover and classify files (unchanged, modified, added, deleted)
/// 2. Clean stale data from databases
/// 3. Parse files in parallel (Rayon)
/// 4. Batch and embed entities (fastembed)
/// 5. Ingest into Qdrant and Neo4j (dual-write)
/// 6. Resolve cross-repository relationships
async fn run_pipeline_inner(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    index_state: &mut IndexState,
    progress: &Arc<ProgressTracker>,
) -> Result<RunMetrics> {
    ensure_run_limits_in_range(cfg)?;
    // Held until the state is saved.
    let _lock = RunLock::acquire(&cfg.repo_path).await;
    if !cfg.clean {
        index_state.read_again(&cfg.repo_path, &cfg.embed_model)?;
    }
    let state_dropped = forget_foreign_state(vector_db, graph_db, cfg, index_state).await?;

    let PipelineInputs {
        unchanged_files,
        modified_files,
        added_files,
        deleted_files,
        repo_root,
    } = match classify_pipeline_inputs(cfg, index_state, state_dropped, progress)? {
        RunInputs::Changed(inputs) => inputs,
        RunInputs::Unchanged => {
            refresh_unchanged_repository(graph_db, cfg).await?;
            return Ok(RunMetrics::new(0));
        }
        RunInputs::Nothing => return Ok(RunMetrics::new(0)),
    };

    // Index-time model guard (§F4.4): refuse to mix models inside one
    // repository's index. A run without a marker mismatch proceeds; with
    // `--clean`, the marker is overwritten below, so only a clean run needs
    // no check.
    ensure_embed_marker_allows_run(graph_db, cfg).await?;

    // Detect a full indexing run (no prior state on disk) so that we can
    // short-circuit the slow per-file deletion path with a single bulk
    // `delete_by_repo` query. Without this, initial indexing on a populated
    // database would issue one DELETE per file in the repo.
    let is_full_index = index_state.file_hashes.is_empty();
    let wipes_repository = cfg.clean || is_full_index;

    // The wipe below empties the repository long before the new state is
    // saved: with the old state still on disk, a run failing in between
    // would leave the next one trusting it and indexing nothing (issue #59).
    let stale = StaleFiles {
        deleted: &deleted_files,
        modified: &modified_files,
        repo_root: &repo_root,
    };
    let declared_before = if wipes_repository {
        IndexState::discard(&cfg.repo_path)?;
        None
    } else {
        Some(begin_incremental_run(graph_db, cfg, index_state, &stale, &added_files).await?)
    };

    // Clean stale data before re-indexing.
    progress.set_stage(IndexingStage::CleaningStaleData);
    let incoming_edges = clean_stale_data(vector_db, graph_db, cfg, stale, is_full_index).await?;

    let files_to_parse = calculate_files_to_parse(added_files, modified_files);
    progress.set_total_files(files_to_parse.len() as u64);

    let StreamingOutput {
        resolution_entities,
        total_entities,
        read_hashes,
        file_dependencies,
    } = run_streaming_ingest(cfg, vector_db, graph_db, progress, &files_to_parse).await?;

    restore_edges_into_reindexed(
        graph_db,
        &cfg.repo_name,
        &incoming_edges,
        &files_to_parse,
        &repo_root,
    )
    .await?;

    let before = declared_before.as_ref();
    link_members_of_run(&resolution_entities, before, graph_db, cfg).await?;

    link_repositories(&resolution_entities, graph_db, cfg).await?;

    if files_to_parse.is_empty() && deleted_files.is_empty() {
        return Ok(RunMetrics::new(0));
    }
    let rebinding = before.map(|before| Rebinding {
        before,
        unchanged: UnchangedFiles {
            paths: &unchanged_files,
            state: index_state,
            parse_cfg: parse_config_of(cfg),
            threads: parse_threads(cfg),
        },
    });
    let rebinding = rebinding.as_ref();
    let metrics =
        resolve_with_rebound(resolution_entities, rebinding, graph_db, cfg, progress).await?;
    update_index_state(
        index_state,
        ParsedFiles {
            paths: &files_to_parse,
            read_hashes: &read_hashes,
            dependencies: &file_dependencies,
        },
        &deleted_files,
        &cfg.repo_path,
        &repo_root,
        total_entities,
        &cfg.embed_model,
    )?;
    if !files_to_parse.is_empty() {
        print_run_summary(&metrics);
    }
    Ok(metrics)
}

/// Records in the state file that a run of the `stale` and the `added` files
/// began, and reads what the former declare before their entities are deleted.
async fn begin_incremental_run(
    graph_db: &GraphDb,
    cfg: &Config,
    index_state: &mut IndexState,
    stale: &StaleFiles<'_>,
    added: &[PathBuf],
) -> Result<DeclaredBefore> {
    let files = calculate_files_to_delete(stale.deleted, stale.modified, stale.repo_root);
    let added = added
        .iter()
        .map(|path| to_repo_relative(path, stale.repo_root));
    let added: Vec<String> = added.collect();
    let pending: Vec<String> = files.iter().chain(&added).cloned().collect();
    let after_unfinished_run = index_state.begin_run(&cfg.repo_path, &pending)?;
    DeclaredBefore::read(
        graph_db,
        &cfg.repo_name,
        &files,
        &added,
        after_unfinished_run,
    )
    .await
}

/// Links the types to their members: those of `entities`, which the run
/// indexed, and those that are linked otherwise in unchanged files, `before`
/// being what the files of the run declared before it, `None` when it indexed
/// every one. The edges into the members of a type among `entities` went with
/// its former entity (issue #195), and the members of a removed one may be those
/// of the type another file declares under its FQN (issue #297).
async fn link_members_of_run(
    entities: &[ResolutionEntity],
    before: Option<&DeclaredBefore>,
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<()> {
    let mut members: Vec<(String, String)> = entities
        .iter()
        .filter(|entity| entity.enclosing_class.is_some())
        .map(|entity| (entity.uuid.to_string(), entity.file_path.clone()))
        .collect();
    if let Some(before) = before {
        let declared = entities.iter().map(|entity| entity.fqn.as_str());
        let declared: BTreeSet<&str> = declared.chain(before.fqns()).collect();
        let declared: Vec<String> = declared.into_iter().map(str::to_string).collect();
        members.extend(graph_db.members_of(&cfg.repo_name, &declared).await?);
        // The parts of a type may no longer be of one project, or may be now
        // (issue #289).
        if before.has_other_csharp_projects(entities) {
            members.extend(graph_db.unlink_csharp_members(&cfg.repo_name).await?);
        }
    }
    let mut by_file: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (uuid, file) in members {
        by_file.entry(file).or_default().insert(uuid);
    }
    let identities = graph_db.find_project_identities(&cfg.repo_name).await?;
    let projects = Projects::of_files(identities.iter().map(|project| project.file_path.as_str()));
    let members = by_file
        .iter()
        .flat_map(|(file, uuids)| projects.members(file, uuids.iter().cloned()));
    let members: Vec<Member> = members.collect();
    graph_db.link_members(&cfg.repo_name, &members).await
}

/// What a run links besides the references of its files, `entities` being
/// those it indexed.
async fn link_repositories(
    entities: &[ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<()> {
    // Cross-repo dependency linking: upsert Repository nodes and the edges between them.
    // Must run BEFORE relationship resolution so that auto-discovered dependencies
    // are available for cross-repo call resolution.
    //
    // It must ALSO run on re-index runs with no modified files (empty batch),
    // so that: (a) a freshly indexed library retroactively links already
    // indexed consumers via the reverse sweep, and (b) an unchanged consumer
    // links a newly indexed dependency. An empty batch is safe — linking
    // unions the batch with the build dependencies persisted in Neo4j.
    link_cross_repo_dependencies(entities, graph_db, cfg).await?;

    // Stage 7a: persist the embedding-model marker on this repository's
    // `:Repository` node. `MERGE ... SET` ⇒ idempotent, self-heals a legacy
    // index on its next run. Deliberately its own step so the marker does
    // not depend on cross-repo linking succeeding.
    record_embed_marker(graph_db, cfg).await?;

    // Stage 7b: HTTP client calls → endpoints (issue #46). Every run, empty
    // batches included: the links span every indexed repository, so a newly
    // indexed server links the clients indexed before it.
    link_http_calls(graph_db, cfg).await
}

/// Resolves the references of the re-indexed files, `entities`, together with
/// those of the unchanged files the run may have bound otherwise (issues
/// #192, #193), and writes the relationships of the first and what differs
/// for the second. `rebinding` tells them, `None` when the run indexed every
/// file.
async fn resolve_with_rebound(
    mut entities: Vec<ResolutionEntity>,
    rebinding: Option<&Rebinding<'_>>,
    graph_db: &GraphDb,
    cfg: &Config,
    progress: &ProgressTracker,
) -> Result<RunMetrics> {
    let reindexed = entities.len();
    let mut rebound = match rebinding {
        Some(rebinding) => rebinding.rebind(&entities, graph_db, cfg).await?,
        None => Rebound::default(),
    };
    entities.append(&mut rebound.entities);
    let metrics = resolve_relationships(&mut entities, graph_db, cfg).await?;
    // The run indexed no entity of the unchanged files.
    metrics
        .entities_indexed
        .store(reindexed as u64, std::sync::atomic::Ordering::Relaxed);
    if entities.len() > reindexed {
        keep_new_edges(&mut entities[reindexed..], graph_db).await?;
    }
    save_relationships(&entities, graph_db, progress).await?;
    if let Some(rebinding) = rebinding {
        let mut others = rebinding
            .rebind_to_homonyms(&entities, &rebound, graph_db, cfg)
            .await?;
        if !others.is_empty() {
            resolve_relationships(&mut others, graph_db, cfg).await?;
            keep_new_edges(&mut others, graph_db).await?;
            save_relationships(&others, graph_db, progress).await?;
        }
    }
    link_trait_impls(graph_db, cfg).await?;
    Ok(metrics)
}

/// `knot-indexer` rejects these values at startup; a caller building its own
/// `Config` gets the same refusal before anything is deleted. A batch size of
/// 0 panicked creating the channels, an ingestion concurrency of 0 never
/// granted a permit (issue #134), and values above what a tokio channel or
/// semaphore holds panicked creating them (issue #139). Rayon threads of 0
/// never started a parse (issue #145).
fn ensure_run_limits_in_range(cfg: &Config) -> Result<()> {
    bounded_count(cfg.batch_size, MAX_BATCH_SIZE)
        .map_err(|e| anyhow::anyhow!("batch_size (--batch-size / KNOT_BATCH_SIZE) {e}"))?;
    bounded_count(cfg.ingest_concurrency, MAX_INGEST_CONCURRENCY).map_err(|e| {
        anyhow::anyhow!("ingest_concurrency (--ingest-concurrency / KNOT_INGEST_CONCURRENCY) {e}")
    })?;
    if let Some(threads) = cfg.rayon_threads {
        bounded_count(threads, max_rayon_threads()).map_err(|e| {
            anyhow::anyhow!("rayon_threads (--rayon-threads / KNOT_RAYON_THREADS) {e}")
        })?;
    }
    Ok(())
}

async fn record_embed_marker(graph_db: &GraphDb, cfg: &Config) -> Result<()> {
    graph_db
        .upsert_repo_embed_marker(
            &cfg.repo_name,
            &cfg.embed_model,
            cfg.embed_dim,
            &cfg.qdrant_collection,
        )
        .await
}

/// A run with no file changed still does what every run does from the
/// graph alone: link the repository's dependencies, both ways, from the
/// identity and declarations stored (issue #136), record the model marker
/// of an index written before markers existed (issue #137), and relink the
/// HTTP client calls when an edited configuration file changed the
/// repository's context paths or service names (issue #141). A marker
/// naming another model is left as it is: this run embedded nothing.
async fn refresh_unchanged_repository(graph_db: &GraphDb, cfg: &Config) -> Result<()> {
    link_cross_repo_dependencies(&[], graph_db, cfg).await?;
    link_http_calls_if_facts_changed(graph_db, cfg).await?;
    let markers = graph_db
        .repo_embed_markers(std::slice::from_ref(&cfg.repo_name))
        .await
        .context("Failed to read this repository's embed-model marker")?;
    let recorded = markers.first().and_then(|m| m.embed_model.as_deref());
    if recorded.is_none_or(|model| model == cfg.embed_model) {
        record_embed_marker(graph_db, cfg).await?;
    }
    Ok(())
}

/// Edges from unchanged files into the re-indexed ones (issue #53): their
/// targets were deleted and re-created, the files pointing at them were not
/// re-parsed. Edges into an entity its file no longer declares follow it to
/// another file (issues #76, #176), or are recorded until it is declared
/// again (issue #182).
async fn restore_edges_into_reindexed(
    graph_db: &GraphDb,
    repo_name: &str,
    incoming_edges: &[IncomingEdge],
    files_to_parse: &[PathBuf],
    repo_root: &Path,
) -> Result<()> {
    let reindexed: Vec<String> = files_to_parse
        .iter()
        .map(|path| to_repo_relative(path, repo_root))
        .collect();
    let RestoredEdges { restored, lost } = graph_db
        .restore_incoming_edges(repo_name, incoming_edges, &reindexed)
        .await?;
    if !incoming_edges.is_empty() {
        info!(
            "Restored {restored} edge(s) from unchanged files, {lost} kept until their target \
             is declared again"
        );
    }
    Ok(())
}

/// What stage 1 found for one indexing run.
enum RunInputs {
    /// No supported file, and none tracked: nothing was ever indexed.
    Nothing,
    /// No file changed since the last run.
    Unchanged,
    Changed(PipelineInputs),
}

/// Files to process for one indexing run, as classified against the
/// persisted index state.
struct PipelineInputs {
    unchanged_files: Vec<PathBuf>,
    modified_files: Vec<PathBuf>,
    added_files: Vec<PathBuf>,
    deleted_files: Vec<String>,
    repo_root: PathBuf,
}

/// Drop the tracked hashes of a state saved for another repository name or
/// for other databases, and name `cfg`'s in it. Returns whether it did.
async fn forget_foreign_state(
    vector_db: &VectorDb,
    graph_db: &GraphDb,
    cfg: &Config,
    index_state: &mut IndexState,
) -> Result<bool> {
    let of_other_repo = forget_state_of_other_repo(index_state, &cfg.repo_name);
    if of_other_repo {
        log_state_of_other_repo(&cfg.repo_name);
    }
    let of_other_databases =
        forget_state_if_databases_replaced(vector_db, graph_db, cfg, index_state).await?;
    index_state.repo_name = Some(cfg.repo_name.clone());
    Ok(of_other_repo || of_other_databases)
}

/// The state file can outlive the databases: emptied, replaced, or the
/// repository deleted from them. Trusting it would classify every file as
/// unchanged and index nothing, so the run then indexes every file instead.
/// Returns whether it dropped the tracked hashes.
async fn forget_state_if_databases_replaced(
    vector_db: &VectorDb,
    graph_db: &GraphDb,
    cfg: &Config,
    index_state: &mut IndexState,
) -> Result<bool> {
    if cfg.clean || index_state.file_hashes.is_empty() {
        return Ok(false);
    }
    let Some(reason) = databases_replaced(vector_db, graph_db, cfg).await? else {
        return Ok(false);
    };
    log_state_without_databases(&cfg.repo_name, index_state.file_hashes.len(), &reason);
    index_state.file_hashes.clear();
    Ok(true)
}

/// What tells that the databases are not those the state file was saved for:
/// the repository's `:Repository` node ([`marker_mismatch`]), or a collection
/// without any vector of a repository the graph holds (issue #199).
async fn databases_replaced(
    vector_db: &VectorDb,
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<Option<String>> {
    let markers = graph_db
        .repo_embed_markers(std::slice::from_ref(&cfg.repo_name))
        .await
        .context("Failed to look up this repository's :Repository node")?;
    let mismatch = marker_mismatch(markers.first(), &cfg.qdrant_collection);
    if mismatch.is_some()
        || vector_db.holds_repo(&cfg.repo_name).await?
        || !graph_db.holds_repo(&cfg.repo_name).await?
    {
        return Ok(mismatch);
    }
    Ok(Some(format!(
        "the Qdrant collection '{}' holds none of its vectors (collection emptied or replaced?)",
        cfg.qdrant_collection
    )))
}

/// Every completed run upserts the `:Repository` node before it saves the
/// state: without one, the graph is another one (issue #57). It names the
/// collection the run wrote to: the vectors another `collection` holds, if
/// any, are of an earlier run.
fn marker_mismatch(marker: Option<&RepoEmbedMarker>, collection: &str) -> Option<String> {
    let Some(marker) = marker else {
        return Some(
            "the graph has no :Repository node for it (databases emptied or replaced?)".to_string(),
        );
    };
    let indexed_into = marker.qdrant_collection.as_deref()?;
    (indexed_into != collection).then(|| {
        format!(
            "it was last indexed into the Qdrant collection '{indexed_into}', not '{collection}'"
        )
    })
}

/// Drops the tracked file hashes when they were indexed under another
/// repository name: the state file is per directory, so a directory indexed
/// under two names holds the hashes of the name that ran last (issue #64).
/// A state written before the name was recorded is kept. Returns whether it
/// dropped them.
fn forget_state_of_other_repo(index_state: &mut IndexState, repo_name: &str) -> bool {
    let other = index_state
        .repo_name
        .as_deref()
        .is_some_and(|name| name != repo_name);
    if !other || index_state.file_hashes.is_empty() {
        return false;
    }
    index_state.file_hashes.clear();
    true
}

fn log_state_of_other_repo(repo_name: &str) {
    warn!(
        "The index state of this directory was written for another repository name than \
         '{repo_name}' — indexing every file"
    );
}

fn log_state_without_databases(repo_name: &str, tracked: usize, reason: &str) {
    warn!(
        "The index state tracks {tracked} file(s) of repository '{repo_name}', but {reason} \
         — indexing every file"
    );
}

/// Index-time model guard (§F4.4): if this repository's persisted marker
/// names a different embedding model and the run is not `--clean`, bail —
/// the current marker is authoritative for the vectors already stored for
/// this repository in the active collection.
async fn ensure_embed_marker_allows_run(graph_db: &GraphDb, cfg: &Config) -> Result<()> {
    if cfg.clean {
        // A clean run overwrites the stored data and the marker anyway.
        return Ok(());
    }
    let markers = graph_db
        .repo_embed_markers(std::slice::from_ref(&cfg.repo_name))
        .await
        .context("Failed to read this repository's embed-model marker")?;
    if let Some(marker) = markers.first()
        && let Some(model) = marker.embed_model.as_deref()
        && model != cfg.embed_model
    {
        anyhow::bail!(
            "Repository '{}' was indexed with embedding model '{}' but this run is \
             configured with '{}'. Incremental indexing would mix models inside one \
             collection. Run `knot-indexer --clean` to rebuild the repository entirely \
             with '{}'.",
            cfg.repo_name,
            model,
            cfg.embed_model,
            cfg.embed_model
        );
    }
    Ok(())
}

/// Centralized progress logging for the "nothing to do" outcomes of stage 1./// Tracing macros carry a large clippy cognitive-complexity cost, so keeping
/// them in dedicated helpers lets the classification logic stay below the
/// threshold without suppression attributes.
fn log_nothing_to_index(msg: &str) {
    info!("{msg}");
}

/// Logs the file-classification summary for the indexing run.
fn log_file_classification(unchanged_count: usize, modified: usize, added: usize, deleted: usize) {
    info!(
        "File classification: {} unchanged, {} modified, {} added, {} deleted",
        unchanged_count, modified, added, deleted
    );
}

/// Stage 1: file discovery + classification. `state_dropped` tells that the
/// state tracked files of another index, whose hashes were dropped.
fn classify_pipeline_inputs(
    cfg: &Config,
    index_state: &IndexState,
    state_dropped: bool,
    progress: &Arc<ProgressTracker>,
) -> Result<RunInputs> {
    let all_files = discover_files(&cfg.repo_path, cfg.include_config_files)?;
    // A state that still tracks files has their deletion to apply, even when
    // none is left (issue #62), and `--clean` its wipe (issue #117). So does
    // the full index a dropped state calls for: the databases selected may
    // hold what the deleted files declared (issue #214).
    let wipes_repository = cfg.clean || state_dropped;
    if all_files.is_empty() && index_state.file_hashes.is_empty() {
        log_nothing_to_index("No supported source files found.");
        if !wipes_repository {
            return Ok(RunInputs::Nothing);
        }
    }

    progress.set_stage(IndexingStage::Classifying);
    let repo_root = PathBuf::from(&cfg.repo_path);
    let (unchanged_files, modified_files, added_files, deleted_files) =
        classify_files_for_indexing(&all_files, index_state, cfg.clean, &repo_root)?;

    log_file_classification(
        unchanged_files.len(),
        modified_files.len(),
        added_files.len(),
        deleted_files.len(),
    );

    if !wipes_repository
        && modified_files.is_empty()
        && added_files.is_empty()
        && deleted_files.is_empty()
    {
        log_nothing_to_index("No files changed — index is up to date!");
        return Ok(RunInputs::Unchanged);
    }

    Ok(RunInputs::Changed(PipelineInputs {
        unchanged_files,
        modified_files,
        added_files,
        deleted_files,
        repo_root,
    }))
}

/// What the streaming pipeline of one run produced.
#[derive(Default)]
struct StreamingOutput {
    resolution_entities: Vec<ResolutionEntity>,
    total_entities: usize,
    /// The hash of the content the parser read from each file (issue #66).
    read_hashes: ReadHashes,
    /// The files each parsed file depends on (issue #74).
    file_dependencies: FileDependencies,
}

/// Stages 2–6: the streaming parse → embed → ingest pipeline. Returns the
/// collected resolution entities, the total number of ingested entities and
/// the hash of each file as parsed: none of them without a file to parse.
async fn run_streaming_ingest(
    cfg: &Config,
    vector_db: &Arc<VectorDb>,
    graph_db: &Arc<GraphDb>,
    progress: &Arc<ProgressTracker>,
    files_to_parse: &[PathBuf],
) -> Result<StreamingOutput> {
    if files_to_parse.is_empty() {
        return Ok(StreamingOutput::default());
    }
    info!(
        "Will parse and index {} file(s) (added/modified)",
        files_to_parse.len()
    );
    // --- STREAMING PIPELINE ---
    // Bounded channels provide backpressure: capacity = batch_size * 4
    // limits worst-case memory to ~1.3MB (256 entities * ~5KB each). The
    // batch size is at most `MAX_BATCH_SIZE`, so the capacity fits a tokio
    // channel (issue #139).
    let capacity = cfg.batch_size * CHANNEL_BATCHES;
    let (parse_tx, parse_rx) = mpsc::channel::<ParsedEntity>(capacity);
    let (embed_tx, embed_rx) = mpsc::channel::<Vec<EmbeddedEntity>>(16);
    let (res_tx, mut res_rx) = mpsc::channel::<ResolutionEntity>(capacity);

    // Stage 2: Parallel Parsing (std::thread::scope OS threads)
    info!(
        "Stage 2: Starting parallel parsing of {} files...",
        files_to_parse.len()
    );
    let read_hashes: Arc<std::sync::Mutex<ReadHashes>> = Arc::default();
    let file_dependencies: Arc<std::sync::Mutex<FileDependencies>> = Arc::default();
    let parse_handle = spawn_parse_stage(
        files_to_parse,
        cfg,
        progress,
        parse_tx,
        ParseRecords {
            read_hashes: Arc::clone(&read_hashes),
            file_dependencies: Arc::clone(&file_dependencies),
        },
    );

    // Stage 3 & 4: Batching & Embedding (CPU)
    let cache_dir = crate::pipeline::state::fastembed_cache_dir(&cfg.repo_path);
    let embed_handle = spawn_embed_task(parse_rx, embed_tx.clone(), cfg, cache_dir)?;

    // Stage 5 & 6: Ingestion & Resolution Prep (concurrent via JoinSet)
    // Drain res_rx concurrently to prevent the ingestion task from
    // deadlocking when the bounded res_tx channel fills up.
    let res_handle = tokio::spawn(async move {
        let mut resolution_entities = Vec::new();
        while let Some(res_entity) = res_rx.recv().await {
            resolution_entities.push(res_entity);
        }
        resolution_entities
    });

    let ingest_handle = spawn_ingest_task(embed_rx, res_tx, (vector_db, graph_db), cfg, progress);

    // Wait for embedding and ingestion to finish
    embed_handle.await??;
    drop(embed_tx); // Ensure ingest task finishes when embed_rx is empty
    let total_entities = ingest_handle.await??;
    finish_parse_stage(parse_handle).await?;

    // Stage 7: Relationship Resolution
    // The ingest task drops res_tx on exit, which closes the channel
    // and causes res_handle to finish naturally.
    progress.set_stage(IndexingStage::ResolvingReferences);
    progress.snapshot().log_progress(ProgressEvent::Resolving);
    let resolution_entities = res_handle.await?;

    // Every file was read before the parse stage closed its channel, which
    // the embed and ingest tasks awaited above.
    Ok(StreamingOutput {
        resolution_entities,
        total_entities,
        read_hashes: take_locked(&read_hashes),
        file_dependencies: take_locked(&file_dependencies),
    })
}

/// The value behind `shared`, left empty.
fn take_locked<T: Default>(shared: &std::sync::Mutex<T>) -> T {
    std::mem::take(
        &mut *shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// What the parse stage records about the files it parsed.
struct ParseRecords {
    /// The hash of each file as read.
    read_hashes: Arc<std::sync::Mutex<ReadHashes>>,
    /// The files each parsed file depends on.
    file_dependencies: Arc<std::sync::Mutex<FileDependencies>>,
}

/// Waits for the parse stage, whose entities are written. A panic closes its
/// channel as its end does: without this, a run that indexed nothing would
/// record every file as indexed.
async fn finish_parse_stage(stage: JoinHandle<()>) -> Result<()> {
    stage
        .await
        .context("The parse stage failed, the index is incomplete")
}

/// Spawns the OS-thread pool that parses `files_to_parse` and streams
/// entities into `parse_tx`, recording into `records` the hash of each file
/// as read and the files each depends on.
fn spawn_parse_stage(
    files_to_parse: &[PathBuf],
    cfg: &Config,
    progress: &Arc<ProgressTracker>,
    parse_tx: mpsc::Sender<ParsedEntity>,
    records: ParseRecords,
) -> JoinHandle<()> {
    let parse_cfg = parse_config_of(cfg);
    let files_to_parse_clone = files_to_parse.to_vec();
    let cpus = parse_threads(cfg);

    // Build the per-file completion callback.
    let parse_progress = Arc::clone(progress);
    let on_file_parsed: FileParsedCallback = Arc::new(move || parse_progress.incr_parsed_files());

    // Hook invoked exactly once, after the parser has aggregated every
    // entity and *before* any entity is pushed into the bounded channel.
    // This is the moment the progress observer learns the total entity
    // count and switches from the parse band (0–10%) to the ingest band
    // (10–90%) — preventing the "100% then frozen" bug. Every file is
    // parsed by then: the entities stage starts.
    let total_progress = Arc::clone(progress);
    let on_entities_extracted: crate::pipeline::parser::EntitiesExtractedCallback =
        Arc::new(move |n: usize| {
            total_progress.set_total_entities(n as u64);
            total_progress.set_stage(IndexingStage::Ingesting);
            total_progress
                .snapshot()
                .log_progress(ProgressEvent::Parsed);
        });

    progress.set_stage(IndexingStage::Parsing);

    let ParseRecords {
        read_hashes,
        file_dependencies,
    } = records;
    let on_file_read: FileReadCallback = Arc::new(move |path: &Path, hash: String| {
        read_hashes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path.to_path_buf(), hash);
    });
    let on_file_dependencies: FileDependenciesCallback =
        Arc::new(move |dependencies: FileDependencies| {
            *file_dependencies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = dependencies;
        });
    let parse_callbacks = ParseCallbacks {
        on_file_parsed: Some(on_file_parsed),
        on_entities_extracted: Some(on_entities_extracted),
        on_file_read: Some(on_file_read),
        on_file_dependencies: Some(on_file_dependencies),
    };
    tokio::task::spawn_blocking(move || {
        parse_files_stream(
            &files_to_parse_clone,
            &parse_cfg,
            parse_tx,
            cpus,
            Some(parse_callbacks),
        );
        // Every entity is in the channel; ingest continues draining. The
        // stage was flipped to `Ingesting` once the entities were counted:
        // flipping it here could overwrite `ResolvingReferences`.
        info!("Stage 2: Parallel parsing complete.");
    })
}

/// The most entities a batch reserves room for before it fills.
const MAX_PREALLOCATED_BATCH: usize = 1024;

/// The most entities of a batch the model runs at a time. It pads the texts
/// it runs together to the longest one: with the 128 of a batch, most of what
/// it computed was padding. fastembed sorts the texts by length, eight
/// inference batches at a time, so 16 is also the least that sorts those 128
/// together (`docs/measurements/fastembed82_batches.md`, issue #306). It also
/// stops a batch at 2,048 padded tokens, so a larger number gains nothing
/// (`docs/measurements/fastembed9_batches.md`, issue #319).
///
/// Public for the parity gate of `tools/embed-parity`, which compares the
/// vectors of the batches knot runs.
pub const MAX_INFERENCE_BATCH: usize = 16;

/// Shared environment for the background embedding task.
struct EmbedTaskEnv {
    embedder: Arc<tokio::sync::Mutex<Embedder>>,
    embed_tx: mpsc::Sender<Vec<EmbeddedEntity>>,
    batch_size: usize,
    reset_interval: usize,
}

/// Spawns the batching & embedding task: drains `parse_rx`, groups entities
/// into batches and forwards embedded batches to the ingest channel.
fn spawn_embed_task(
    mut parse_rx: mpsc::Receiver<ParsedEntity>,
    embed_tx: mpsc::Sender<Vec<EmbeddedEntity>>,
    cfg: &Config,
    cache_dir: PathBuf,
) -> Result<JoinHandle<Result<()>>> {
    let embedder = Arc::new(tokio::sync::Mutex::new(Embedder::init(cache_dir)?));
    let env = EmbedTaskEnv {
        embedder,
        embed_tx,
        batch_size: cfg.batch_size,
        reset_interval: cfg.embedder_reset_interval,
    };

    Ok(tokio::spawn(async move {
        // A batch fills as entities arrive: a huge batch size reserves no
        // memory up front (issue #139).
        let preallocated = env.batch_size.min(MAX_PREALLOCATED_BATCH);
        let mut current_batch = Vec::with_capacity(preallocated);
        let mut batch_count = 0;
        while let Some(entity) = parse_rx.recv().await {
            current_batch.push(entity);
            if current_batch.len() >= env.batch_size {
                batch_count += 1;
                let batch = std::mem::replace(&mut current_batch, Vec::with_capacity(preallocated));
                embed_and_forward(&env, batch, batch_count, false).await?;
            }
        }
        if !current_batch.is_empty() {
            batch_count += 1;
            embed_and_forward(&env, current_batch, batch_count, true).await?;
        }
        Ok::<(), anyhow::Error>(())
    }))
}

/// Embeds one parsed batch — resetting the ONNX session when the reset
/// interval is hit — and forwards the embedded batch to the ingest channel.
async fn embed_and_forward(
    env: &EmbedTaskEnv,
    mut batch: Vec<ParsedEntity>,
    batch_count: usize,
    is_final: bool,
) -> Result<()> {
    maybe_reset_session(env, batch_count).await?;

    let batch_label = if is_final { "final batch" } else { "batch" };
    info!(
        "[Worker: Embedder] [{}] Stage 3: Embedding {} #{} ({} entities)...",
        batch[0].repo_name,
        batch_label,
        batch_count,
        batch.len()
    );

    prepare_entities(&mut batch);
    let embedder_clone = Arc::clone(&env.embedder);
    let batch_size = env.batch_size.min(MAX_INFERENCE_BATCH);
    let embedded = tokio::task::spawn_blocking(move || {
        let mut lock = embedder_clone.blocking_lock();
        lock.embed(batch, batch_size)
    })
    .await??;
    env.embed_tx.send(embedded).await?;
    Ok(())
}

/// Resets the ONNX session when the configured reset interval is hit, to
/// release BFCArena memory accumulated across batches.
async fn maybe_reset_session(env: &EmbedTaskEnv, batch_count: usize) -> Result<()> {
    if needs_reset(batch_count, env.reset_interval) {
        info!(
            "[Worker: Embedder] Resetting ONNX session at batch #{} to release BFCArena memory",
            batch_count
        );
        env.embedder.lock().await.reinit()?;
    }
    Ok(())
}

/// Spawns the ingestion task: drains `embed_rx`, forwards resolution
/// entities to `res_tx` and ingests embedded batches with bounded
/// concurrency. Returns the total number of ingested entities.
fn spawn_ingest_task(
    mut embed_rx: mpsc::Receiver<Vec<EmbeddedEntity>>,
    res_tx: mpsc::Sender<ResolutionEntity>,
    dbs: (&Arc<VectorDb>, &Arc<GraphDb>),
    cfg: &Config,
    progress: &Arc<ProgressTracker>,
) -> JoinHandle<Result<usize>> {
    let (vector_db, graph_db) = dbs;
    let vector_db = Arc::clone(vector_db);
    let graph_db = Arc::clone(graph_db);
    let max_concurrent = cfg.ingest_concurrency;
    let semaphore = Arc::new(Semaphore::new(max_concurrent));
    let ingest_progress = Arc::clone(progress);

    info!("Ingestion concurrency: {max_concurrent} simultaneous batches");

    tokio::spawn(async move {
        let mut total_ingested = 0;
        let mut batch_count = 0;
        let mut join_set = JoinSet::new();

        while let Some(embedded_batch) = embed_rx.recv().await {
            batch_count += 1;
            let bl = embedded_batch.len();
            total_ingested += bl;

            // Dispatch resolution entities before ingestion spawns
            for ee in &embedded_batch {
                res_tx.send(ResolutionEntity::from(ee)).await?;
            }

            // Acquire a semaphore permit to limit concurrency
            let permit = semaphore.clone().acquire_owned().await?;
            let vdb = Arc::clone(&vector_db);
            let gdb = Arc::clone(&graph_db);
            let batch_progress = Arc::clone(&ingest_progress);
            let bc = batch_count;

            join_set.spawn(async move {
                info!(
                    "[Worker: Ingester] [{}] Ingesting batch #{bc} ({bl} entities)...",
                    embedded_batch[0].entity.repo_name
                );
                let result = ingest_batch(&embedded_batch, &vdb, &gdb).await;
                drop(permit);
                result?;
                // Counted once written, not when received (issue #124).
                batch_progress.record_batch_ingested(bl as u64);
                batch_progress
                    .snapshot()
                    .log_progress(ProgressEvent::EntitiesWritten { batch: bc });
                Ok::<(), anyhow::Error>(())
            });
        }

        info!(
            "All {} batches dispatched — waiting for ingestion workers to finish...",
            batch_count
        );

        // Drain all completed tasks, propagating any errors
        while let Some(result) = join_set.join_next().await {
            result??;
        }

        Ok::<usize, anyhow::Error>(total_ingested)
    })
}

/// The files whose indexed data an incremental run must delete first.
#[derive(Clone, Copy)]
pub struct StaleFiles<'a> {
    /// Repo-relative keys of the files deleted since the last run.
    pub deleted: &'a [String],
    /// Discovered paths (under `repo_root`) of the files modified since then.
    pub modified: &'a [PathBuf],
    /// Root the modified paths are relative to.
    pub repo_root: &'a Path,
}

/// Clean stale data from databases based on files to delete.
///
/// When `cfg.clean` is set or this is a full indexing run (no prior state on
/// disk), the entire repository is wiped in a single bulk operation, otherwise
/// only the files that already exist in the database (deleted and modified)
/// are removed incrementally. Returns the edges from other files into the
/// modified and deleted ones, to restore once they are re-indexed (issue
/// #53) or moved (issue #76), with those an earlier run lost (issue #182);
/// on a full run, the edges from other repositories into this one, which no
/// other run would re-create (issue #125).
pub async fn clean_stale_data(
    vector_db: &VectorDb,
    graph_db: &GraphDb,
    cfg: &Config,
    stale: StaleFiles<'_>,
    is_full_index: bool,
) -> Result<Vec<IncomingEdge>> {
    use crate::db::graph::DeleteExt;
    use crate::db::vector::VectorDeleteExt;

    if cfg.clean || is_full_index {
        // Full clean / initial indexing: delete entire repository in one query.
        if cfg.clean {
            info!("Performing full clean for repo '{}'", cfg.repo_name);
        } else {
            info!(
                "Detected full indexing run — wiping repo '{}' before re-indexing",
                cfg.repo_name
            );
        }
        let from_other_repos = graph_db
            .incoming_edges_from_other_repositories(&cfg.repo_name)
            .await?;
        if !from_other_repos.is_empty() {
            info!(
                "Keeping {} edge(s) from other repositories into '{}' to restore after the wipe",
                from_other_repos.len(),
                cfg.repo_name
            );
        }
        tokio::try_join!(
            vector_db.delete_by_repo(&cfg.repo_name),
            graph_db.delete_by_repo(&cfg.repo_name),
        )?;
        return Ok(from_other_repos);
    }

    // Incremental: delete only modified and deleted files
    let files_to_delete = calculate_files_to_delete(stale.deleted, stale.modified, stale.repo_root);
    // Modified files come back; the entities they or a deleted file no longer
    // declare may come back in another file (a move), now or in a later run.
    let incoming_edges = graph_db
        .incoming_edges(&cfg.repo_name, &files_to_delete)
        .await?;
    if files_to_delete.is_empty() {
        return Ok(incoming_edges);
    }
    info!(
        "Deleting {} stale file(s) from databases (incremental mode)",
        files_to_delete.len()
    );
    tokio::try_join!(
        vector_db.delete_by_file_paths(&cfg.repo_name, &files_to_delete),
        graph_db.delete_by_file_paths(&cfg.repo_name, &files_to_delete),
    )?;
    Ok(incoming_edges)
}

/// How the files of a run are parsed.
fn parse_config_of(cfg: &Config) -> ParseConfig {
    build_parse_config(
        cfg.custom_queries_path.clone(),
        cfg.repo_name.clone(),
        cfg.include_config_files,
        Some(cfg.repo_path.clone()),
    )
}

/// How many files are parsed at a time.
fn parse_threads(cfg: &Config) -> usize {
    cfg.rayon_threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    })
}

/// Build configuration for the parsing stage.
fn build_parse_config(
    custom_queries_path: Option<String>,
    repo_name: String,
    include_config_files: bool,
    repo_path: Option<String>,
) -> ParseConfig {
    let repo_root = if let Some(ref p) = repo_path {
        std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))
    } else {
        PathBuf::from(".")
    };
    ParseConfig {
        repo_root,
        custom_queries_path,
        repo_name,
        include_config_files,
        repo_path,
    }
}

/// A configuration indexing `/tmp/test-repo` as `test-repo`.
#[cfg(test)]
pub(crate) fn test_config() -> Config {
    Config {
        repo_path: "/tmp/test-repo".to_string(),
        repo_name: "test-repo".to_string(),
        qdrant_url: "http://localhost:6334".to_string(),
        qdrant_collection: "test".to_string(),
        neo4j_uri: "bolt://localhost:7687".to_string(),
        neo4j_user: "neo4j".to_string(),
        neo4j_password: "password".to_string(),
        custom_queries_path: None,
        embed_dim: 384,
        embed_model: crate::pipeline::embed::DEFAULT_EMBED_MODEL.to_string(),
        embedder_reset_interval: 0,
        batch_size: 64,
        clean: false,
        dependency_repos: Vec::new(),
        watch: false,
        dry_run: false,
        custom_ca_certs: None,
        output_format: crate::config::OutputFormat::Markdown,
        ingest_concurrency: 4,
        rayon_threads: None,
        include_config_files: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_tracking(files: &[&str]) -> IndexState {
        let mut state = IndexState::default();
        for file in files {
            state
                .file_hashes
                .insert((*file).to_string(), "hash".to_string());
        }
        state
    }

    /// The databases hold what the state describes when the graph has the
    /// repository's node (issue #57) and the run writes to the collection it
    /// names (issue #199), one written before it named any aside.
    #[tokio::test]
    async fn a_run_fails_when_its_parse_stage_panicked() {
        let stage = tokio::task::spawn_blocking(|| panic!("cannot aggregate"));
        let error = finish_parse_stage(stage).await.unwrap_err();
        assert!(format!("{error:#}").contains("the index is incomplete"));
        let stage = tokio::task::spawn_blocking(|| ());
        assert!(finish_parse_stage(stage).await.is_ok());
    }

    #[test]
    fn the_repository_node_tells_replaced_databases() {
        let marker = |collection: &str| {
            RepoEmbedMarker::from_row("repo".into(), String::new(), -1, collection.into())
        };
        let mismatch = |marker: Option<RepoEmbedMarker>| marker_mismatch(marker.as_ref(), "knot");
        assert!(mismatch(None).is_some_and(|reason| reason.contains(":Repository")));
        assert!(mismatch(Some(marker("old"))).is_some_and(|reason| reason.contains("'old'")));
        assert_eq!(mismatch(Some(marker("knot"))), None);
        assert_eq!(mismatch(Some(marker(""))), None);
    }

    #[test]
    fn forget_state_written_for_another_repo_name() {
        let mut state = state_tracking(&["src/a.rs"]);
        state.repo_name = Some("repo-b".to_string());
        assert!(forget_state_of_other_repo(&mut state, "repo-a"));
        assert!(state.file_hashes.is_empty());
    }

    #[test]
    fn keep_state_written_for_the_same_repo_name() {
        let mut state = state_tracking(&["src/a.rs"]);
        state.repo_name = Some("repo-a".to_string());
        assert!(!forget_state_of_other_repo(&mut state, "repo-a"));
        assert_eq!(state.file_hashes.len(), 1);
    }

    #[test]
    fn keep_state_written_before_the_name_was_recorded() {
        let mut state = state_tracking(&["src/a.rs"]);
        assert!(!forget_state_of_other_repo(&mut state, "repo-a"));
        assert_eq!(state.file_hashes.len(), 1);
    }

    #[test]
    fn test_build_parse_config_variants() {
        let cfg = build_parse_config(None, "repo1".to_string(), false, None);
        assert_eq!(cfg.repo_name, "repo1");
        assert!(cfg.custom_queries_path.is_none());
        assert!(cfg.repo_path.is_none());

        let cfg_custom = build_parse_config(
            Some("/path".to_string()),
            "repo2".to_string(),
            false,
            Some("/tmp/repo".to_string()),
        );
        assert_eq!(cfg_custom.repo_name, "repo2");
        assert_eq!(cfg_custom.custom_queries_path, Some("/path".to_string()));
        assert_eq!(cfg_custom.repo_path, Some("/tmp/repo".to_string()));
    }

    /// Verify that JoinSet + Semaphore correctly limits concurrent task execution.
    #[tokio::test]
    async fn test_joinset_semaphore_concurrency_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let max_concurrent = 2;
        let semaphore = Arc::new(Semaphore::new(max_concurrent));
        let concurrent_count = Arc::new(AtomicUsize::new(0));
        let peak_concurrent = Arc::new(AtomicUsize::new(0));

        let mut join_set = JoinSet::new();
        let total_tasks = 10;

        for i in 0..total_tasks {
            let permit = semaphore.clone().acquire_owned().await.unwrap();
            let concurrent = Arc::clone(&concurrent_count);
            let peak = Arc::clone(&peak_concurrent);

            join_set.spawn(async move {
                let current = concurrent.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                concurrent.fetch_sub(1, Ordering::SeqCst);
                drop(permit);
                Ok::<usize, anyhow::Error>(i)
            });
        }

        let mut results = Vec::new();
        while let Some(result) = join_set.join_next().await {
            results.push(result.unwrap().unwrap());
        }

        assert_eq!(results.len(), total_tasks);
        // Peak concurrent should not exceed the semaphore limit
        assert!(peak_concurrent.load(Ordering::SeqCst) <= max_concurrent);
    }

    /// Verify JoinSet drains properly and preserves data.
    #[tokio::test]
    async fn test_joinset_collects_all_tasks() {
        let mut join_set = JoinSet::new();
        let total_tasks = 5;

        for i in 0..total_tasks {
            join_set.spawn(async move { i * 2 });
        }

        let mut results = Vec::new();
        while let Some(result) = join_set.join_next().await {
            results.push(result.unwrap());
        }

        results.sort();
        assert_eq!(results, vec![0, 2, 4, 6, 8]);
    }

    /// Verify JoinSet properly propagates errors.
    #[tokio::test]
    async fn test_joinset_error_propagation() {
        let mut join_set = JoinSet::new();

        join_set.spawn(async { Ok::<_, anyhow::Error>(1) });
        join_set.spawn(async { Err::<i32, _>(anyhow::anyhow!("task failed")) });

        let mut error_seen = false;
        while let Some(result) = join_set.join_next().await {
            match result {
                Ok(Ok(_)) => {}
                Ok(Err(_)) => error_seen = true,
                Err(_) => error_seen = true,
            }
        }
        assert!(error_seen);
    }

    /// A configuration indexing `repo_path` as `test-repo`.
    fn config_for(repo_path: &str, clean: bool) -> Config {
        Config {
            repo_path: repo_path.to_string(),
            clean,
            ..test_config()
        }
    }

    /// With no supported file and no tracked state, an incremental run has
    /// nothing to do, but `--clean` still runs to wipe what the repository
    /// held (issue #117), and so does a run whose state was dropped, the
    /// databases being others (issue #214).
    #[test]
    fn empty_tree_is_a_no_op_unless_the_repository_is_wiped() {
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let progress = Arc::new(ProgressTracker::new());
        let state = IndexState::default();

        let incremental =
            classify_pipeline_inputs(&config_for(repo_path, false), &state, false, &progress);
        assert!(matches!(incremental.unwrap(), RunInputs::Nothing));

        for (clean, state_dropped) in [(true, false), (false, true)] {
            let cfg = config_for(repo_path, clean);
            let RunInputs::Changed(inputs) =
                classify_pipeline_inputs(&cfg, &state, state_dropped, &progress).unwrap()
            else {
                panic!("the run goes on to its wipe: {clean}, {state_dropped}");
            };
            assert!(inputs.added_files.is_empty());
            assert!(inputs.modified_files.is_empty());
            assert!(inputs.deleted_files.is_empty());
        }
    }

    /// A run with no file changed is told apart from one with nothing to
    /// index: it still links dependencies and records the marker (issues
    /// #136, #137). `--clean` always re-indexes.
    #[test]
    fn unchanged_tree_is_classified_as_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        let file = dir.path().join("a.py");
        std::fs::write(&file, "def f():\n    return 1\n").unwrap();
        let progress = Arc::new(ProgressTracker::new());
        let mut state = IndexState::default();
        state.file_hashes.insert(
            "a.py".to_string(),
            IndexState::compute_file_hash(&file).unwrap(),
        );

        let incremental =
            classify_pipeline_inputs(&config_for(repo_path, false), &state, false, &progress);
        assert!(matches!(incremental.unwrap(), RunInputs::Unchanged));

        let RunInputs::Changed(clean) =
            classify_pipeline_inputs(&config_for(repo_path, true), &state, false, &progress)
                .unwrap()
        else {
            panic!("a --clean run re-indexes every file");
        };
        assert_eq!(clean.added_files, vec![file]);
    }

    /// Issues #134 and #139: a caller building its own `Config` with a batch
    /// size or an ingestion concurrency of 0, or above what the pipeline's
    /// channels and semaphore hold, is refused before the run starts.
    #[test]
    fn out_of_range_batch_size_or_ingest_concurrency_is_refused() {
        let cfg = config_for("/tmp/repo", false);
        assert!(ensure_run_limits_in_range(&cfg).is_ok());
        let maxima = Config {
            batch_size: MAX_BATCH_SIZE,
            ingest_concurrency: MAX_INGEST_CONCURRENCY,
            ..cfg.clone()
        };
        assert!(ensure_run_limits_in_range(&maxima).is_ok());
        for (batch_size, ingest_concurrency, option, expected) in [
            (0, 4, "KNOT_BATCH_SIZE", "at least 1"),
            (128, 0, "KNOT_INGEST_CONCURRENCY", "at least 1"),
            (MAX_BATCH_SIZE + 1, 4, "KNOT_BATCH_SIZE", "at most"),
            (usize::MAX, 4, "KNOT_BATCH_SIZE", "at most"),
            (
                128,
                MAX_INGEST_CONCURRENCY + 1,
                "KNOT_INGEST_CONCURRENCY",
                "at most",
            ),
        ] {
            let cfg = Config {
                batch_size,
                ingest_concurrency,
                ..cfg.clone()
            };
            let error = ensure_run_limits_in_range(&cfg).unwrap_err().to_string();
            assert!(error.contains(option), "{error}");
            assert!(error.contains(expected), "{error}");
        }
    }

    /// Issue #145: rayon threads of 0, or more than a rayon pool runs, are
    /// refused before the run starts; unset, 1 and the maximum are accepted.
    #[test]
    fn out_of_range_rayon_threads_are_refused() {
        let cfg = config_for("/tmp/repo", false);
        for threads in [None, Some(1), Some(max_rayon_threads())] {
            let cfg = Config {
                rayon_threads: threads,
                ..cfg.clone()
            };
            assert!(ensure_run_limits_in_range(&cfg).is_ok(), "{threads:?}");
        }
        for (threads, expected) in [
            (0, "at least 1"),
            (max_rayon_threads() + 1, "at most"),
            (usize::MAX, "at most"),
        ] {
            let cfg = Config {
                rayon_threads: Some(threads),
                ..cfg.clone()
            };
            let error = ensure_run_limits_in_range(&cfg).unwrap_err().to_string();
            assert!(error.contains("KNOT_RAYON_THREADS"), "{error}");
            assert!(error.contains(expected), "{error}");
        }
    }
}
