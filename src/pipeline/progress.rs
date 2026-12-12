use serde::Serialize;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tracing::info;

use crate::models::RelationshipType;

/// Tracing target of the `[Progress]` log lines, so that a consumer can tell
/// them apart without parsing their text (issue #124).
pub const PROGRESS_TARGET: &str = "knot::pipeline::progress";

/// Width of the text bar of a `[Progress]` line, in characters.
const BAR_WIDTH: usize = 10;

/// Lower bound of the ingest band, expressed as a percentage of the whole run.
/// `parse band`     → 0% .. PARSE_BAND_END
/// `ingest band`    → PARSE_BAND_END .. INGEST_BAND_END
const PARSE_BAND_END: f32 = 10.0;
/// Upper bound of the ingest band.
const INGEST_BAND_END: f32 = 90.0;
/// Percentage reported while the runner is in `ResolvingReferences`. No
/// sub-counters are available for resolution, so we hold the bar at a fixed
/// known-good value between the ingest ceiling (90%) and completion (100%).
const RESOLVING_PERCENT: f32 = 95.0;

/// Inputs to the banded percentage formula.
///
/// Grouped into a struct so the pure helper `compute_percent` stays under the
/// `too-many-arguments-threshold = 5` clippy lint and is trivially unit
/// testable without spinning up a `ProgressTracker`.
struct PercentInputs {
    stage: IndexingStage,
    total_files: u64,
    parsed_files: u64,
    /// `Some(n)` once the parser has published its total; `None` until then.
    /// `Some(0)` and `None` are distinct (the former is a legitimate empty
    /// repo; the latter is "still aggregating").
    total_entities: Option<u64>,
    entities_ingested: u64,
    /// `Some(n)` once the edges to create are counted; `None` until then.
    total_relationships: Option<u64>,
    relationships_created: u64,
}

/// Banded percentage formula (v1.6.2).
///
/// Resolution order — see `docs/specs/indexing_progress_accuracy_plan.md` §3.2:
/// 1. `Completed`                          → `100.0`
/// 2. `ResolvingReferences`                → `RESOLVING_PERCENT`
/// 3. `total_entities` known               → `PARSE_BAND_END + ratio * (INGEST_BAND_END - PARSE_BAND_END)`
/// 4. parse band available (files > 0)     → `(parsed_files / total_files) * PARSE_BAND_END`
/// 5. otherwise                            → `0.0`
///
/// `Failed` deliberately falls through to steps 3-5 — the bar freezes at
/// whatever value the work-in-progress has produced, never resets to 0.
fn compute_percent(inputs: &PercentInputs) -> f32 {
    if inputs.stage == IndexingStage::Completed {
        return 100.0;
    }
    if inputs.stage == IndexingStage::ResolvingReferences {
        return RESOLVING_PERCENT;
    }
    if let Some(total_entities) = inputs.total_entities {
        // Ingest band: 10% .. 90% of the whole run.
        // If total_entities is 0 the band collapses instantly to its ceiling
        // (the parsing run produced nothing to ingest).
        let ratio = if total_entities == 0 {
            1.0
        } else {
            (inputs.entities_ingested as f32 / total_entities as f32).clamp(0.0, 1.0)
        };
        return PARSE_BAND_END + ratio * (INGEST_BAND_END - PARSE_BAND_END);
    }
    if inputs.total_files > 0 {
        let raw = (inputs.parsed_files as f32 / inputs.total_files as f32) * PARSE_BAND_END;
        return raw.clamp(0.0, PARSE_BAND_END);
    }
    0.0
}

/// Percentage of the stage the run is in, from 0 to 100% (issue #124): the
/// files parsed while `Parsing`, the entities written while `Ingesting`, the
/// relationships created while `ResolvingReferences`. `Failed` keeps the
/// percentage of the last stage whose total was known.
fn compute_stage_percent(inputs: &PercentInputs) -> f32 {
    let files = ratio_percent(inputs.parsed_files, Some(inputs.total_files));
    let entities = ratio_percent(inputs.entities_ingested, inputs.total_entities);
    let relationships = ratio_percent(inputs.relationships_created, inputs.total_relationships);
    match inputs.stage {
        IndexingStage::Completed => 100.0,
        IndexingStage::Parsing => files,
        IndexingStage::Ingesting => entities,
        IndexingStage::ResolvingReferences => relationships,
        IndexingStage::Failed if inputs.total_relationships.is_some() => relationships,
        IndexingStage::Failed if inputs.total_entities.is_some() => entities,
        IndexingStage::Failed if inputs.total_files > 0 => files,
        _ => 0.0,
    }
}

/// `done` of `total` as a percentage: 0 while the total is unknown, 100 when
/// there is nothing to do.
fn ratio_percent(done: u64, total: Option<u64>) -> f32 {
    match total {
        None => 0.0,
        Some(0) => 100.0,
        Some(total) => ((done as f64 * 100.0 / total as f64) as f32).clamp(0.0, 100.0),
    }
}

/// A bar of `BAR_WIDTH` characters, one filled per complete tenth.
fn text_bar(percent: f32) -> String {
    let filled = ((percent.clamp(0.0, 100.0) * BAR_WIDTH as f32 / 100.0) as usize).min(BAR_WIDTH);
    format!("{}{}", "█".repeat(filled), "░".repeat(BAR_WIDTH - filled))
}

/// A moment of the run that a `[Progress]` line reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEvent {
    /// Every file is parsed and the entities are extracted.
    Parsed,
    /// Batch `batch` is written to both databases.
    EntitiesWritten { batch: usize },
    /// Reference resolution starts; no relationship is created yet.
    Resolving,
    /// A chunk of `rel_type` relationships is created.
    RelationshipsCreated { rel_type: RelationshipType },
    /// The run is complete.
    Complete,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexingStage {
    #[default]
    Idle,
    Discovering,
    Classifying,
    CleaningStaleData,
    Parsing,
    Ingesting,
    ResolvingReferences,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IndexingProgress {
    pub repo_name: String,
    pub stage: IndexingStage,
    pub total_files: u64,
    pub parsed_files: u64,
    /// The whole run, non-decreasing: banded over the stages.
    pub percent_complete: f32,
    /// The stage in `stage`, from 0 to 100% (see `compute_stage_percent`).
    pub stage_percent: f32,
    /// Entities written to both databases.
    pub entities_ingested: u64,
    /// Batches written to both databases.
    pub batches_ingested: u64,
    pub total_entities: u64,
    pub relationships_created: u64,
    /// Relationships to create, `0` until they are counted.
    pub total_relationships: u64,
    pub error: Option<String>,
}

impl IndexingProgress {
    /// The `[Progress]` line reporting `event`: the stage and its percentage
    /// first, with a text bar, then the counters.
    pub fn progress_line(&self, event: ProgressEvent) -> String {
        let (stage, percent, detail) = match event {
            ProgressEvent::Parsed => (
                "parsing",
                ratio_percent(self.parsed_files, Some(self.total_files)),
                format!(
                    "files {}/{}, {} entities extracted",
                    self.parsed_files, self.total_files, self.total_entities
                ),
            ),
            ProgressEvent::EntitiesWritten { batch } => (
                "entities",
                ratio_percent(self.entities_ingested, Some(self.total_entities)),
                format!(
                    "{}/{} (batch #{batch})",
                    self.entities_ingested, self.total_entities
                ),
            ),
            ProgressEvent::Resolving => ("relationships", 0.0, "resolving references…".into()),
            ProgressEvent::RelationshipsCreated { rel_type } => (
                "relationships",
                ratio_percent(self.relationships_created, Some(self.total_relationships)),
                format!(
                    "{}/{} ({rel_type})",
                    self.relationships_created, self.total_relationships
                ),
            ),
            ProgressEvent::Complete => (
                "complete",
                100.0,
                format!(
                    "files {}/{}, entities {}/{}, relationships {}/{}",
                    self.parsed_files,
                    self.total_files,
                    self.entities_ingested,
                    self.total_entities,
                    self.relationships_created,
                    self.total_relationships
                ),
            ),
        };
        format!(
            "[Progress] [{}] {stage} {} {percent:.1}% — {detail}",
            self.repo_name,
            text_bar(percent)
        )
    }

    /// Logs the `[Progress]` line of `event` under `PROGRESS_TARGET`.
    pub(crate) fn log_progress(&self, event: ProgressEvent) {
        info!(target: PROGRESS_TARGET, "{}", self.progress_line(event));
    }
}

pub struct ProgressTracker {
    repo_name: RwLock<String>,
    stage: RwLock<IndexingStage>,
    error: RwLock<Option<String>>,
    total_files: AtomicU64,
    parsed_files: AtomicU64,
    entities_ingested: AtomicU64,
    batches_ingested: AtomicU64,
    total_entities: AtomicU64,
    total_entities_known: AtomicBool,
    relationships_created: AtomicU64,
    total_relationships: AtomicU64,
    total_relationships_known: AtomicBool,
}

impl ProgressTracker {
    pub fn new() -> Self {
        Self {
            repo_name: RwLock::new(String::new()),
            stage: RwLock::new(IndexingStage::Idle),
            error: RwLock::new(None),
            total_files: AtomicU64::new(0),
            parsed_files: AtomicU64::new(0),
            entities_ingested: AtomicU64::new(0),
            batches_ingested: AtomicU64::new(0),
            total_entities: AtomicU64::new(0),
            total_entities_known: AtomicBool::new(false),
            relationships_created: AtomicU64::new(0),
            total_relationships: AtomicU64::new(0),
            total_relationships_known: AtomicBool::new(false),
        }
    }

    pub fn snapshot(&self) -> IndexingProgress {
        let stage = *self.stage.read().unwrap();
        let total = self.total_files.load(Ordering::Relaxed);
        let parsed = self.parsed_files.load(Ordering::Relaxed);
        let entities = self.entities_ingested.load(Ordering::Relaxed);
        let batches = self.batches_ingested.load(Ordering::Relaxed);
        let total_entities_value = self.total_entities.load(Ordering::Acquire);
        let relationships = self.relationships_created.load(Ordering::Relaxed);
        let total_relationships_value = self.total_relationships.load(Ordering::Acquire);

        // The `known` flags are consumed here so their semantics are local
        // to the snapshot computation. Without them, we could not
        // distinguish "parser has not finished aggregating yet" from
        // "parser finished and produced zero entities".
        let known = |value: u64, flag: &AtomicBool| flag.load(Ordering::Acquire).then_some(value);
        let inputs = PercentInputs {
            stage,
            total_files: total,
            parsed_files: parsed,
            total_entities: known(total_entities_value, &self.total_entities_known),
            entities_ingested: entities,
            total_relationships: known(total_relationships_value, &self.total_relationships_known),
            relationships_created: relationships,
        };

        IndexingProgress {
            repo_name: self.repo_name.read().unwrap().clone(),
            stage,
            total_files: total,
            parsed_files: parsed,
            percent_complete: compute_percent(&inputs),
            stage_percent: compute_stage_percent(&inputs),
            entities_ingested: entities,
            batches_ingested: batches,
            total_entities: total_entities_value,
            relationships_created: relationships,
            total_relationships: total_relationships_value,
            error: self.error.read().unwrap().clone(),
        }
    }

    pub(crate) fn begin_run(&self, repo_name: &str) {
        *self.repo_name.write().unwrap() = repo_name.to_string();
        *self.stage.write().unwrap() = IndexingStage::Discovering;
        *self.error.write().unwrap() = None;
        self.total_files.store(0, Ordering::Relaxed);
        self.parsed_files.store(0, Ordering::Relaxed);
        self.entities_ingested.store(0, Ordering::Relaxed);
        self.batches_ingested.store(0, Ordering::Relaxed);
        self.total_entities.store(0, Ordering::Release);
        self.total_entities_known.store(false, Ordering::Release);
        self.relationships_created.store(0, Ordering::Relaxed);
        self.total_relationships.store(0, Ordering::Release);
        self.total_relationships_known
            .store(false, Ordering::Release);
    }

    pub(crate) fn set_stage(&self, stage: IndexingStage) {
        *self.stage.write().unwrap() = stage;
    }

    pub(crate) fn set_total_files(&self, total: u64) {
        self.total_files.store(total, Ordering::Relaxed);
    }

    pub(crate) fn incr_parsed_files(&self) {
        self.parsed_files.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a batch once both databases hold it (issue #124).
    pub(crate) fn record_batch_ingested(&self, entity_count: u64) {
        self.batches_ingested.fetch_add(1, Ordering::Relaxed);
        self.entities_ingested
            .fetch_add(entity_count, Ordering::Relaxed);
    }

    /// Record the total number of entities the parse stage produced.
    ///
    /// Called exactly once, after the parser has finished collecting entities
    /// from every file, and before they are pushed into the bounded channel.
    /// `0` is a legal value (empty repository), so the caller uses a separate
    /// `AtomicBool` (`total_entities_known`) to disambiguate "not yet seen"
    /// from "saw the value, and it was zero".
    pub(crate) fn set_total_entities(&self, n: u64) {
        self.total_entities.store(n, Ordering::Release);
        self.total_entities_known.store(true, Ordering::Release);
    }

    /// Record the number of relationships to create, before the first is
    /// written. `0` is a real total, as for `set_total_entities`.
    pub(crate) fn set_total_relationships(&self, n: u64) {
        self.total_relationships.store(n, Ordering::Release);
        self.total_relationships_known
            .store(true, Ordering::Release);
    }

    /// Record the number of relationships created so far.
    pub(crate) fn set_relationships_created(&self, n: u64) {
        self.relationships_created.store(n, Ordering::Relaxed);
    }

    pub(crate) fn complete(&self) {
        *self.stage.write().unwrap() = IndexingStage::Completed;
    }

    pub(crate) fn fail(&self, msg: &str) {
        *self.stage.write().unwrap() = IndexingStage::Failed;
        *self.error.write().unwrap() = Some(msg.to_string());
    }
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_tracker_is_idle_zeroed() {
        let t = ProgressTracker::new();
        let snap = t.snapshot();
        assert_eq!(snap.stage, IndexingStage::Idle);
        assert_eq!(snap.total_files, 0);
        assert_eq!(snap.parsed_files, 0);
        assert_eq!(snap.percent_complete, 0.0);
        assert_eq!(snap.entities_ingested, 0);
        assert_eq!(snap.batches_ingested, 0);
        assert!(snap.error.is_none());
    }

    #[test]
    fn test_percent_basic() {
        let t = ProgressTracker::new();
        t.set_total_files(5000);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..1000 {
            t.incr_parsed_files();
        }
        let snap = t.snapshot();
        // 1000/5000 = 20% of the parse band (which is 0..10%) → 2.0
        assert_eq!(snap.percent_complete, 2.0);
    }

    #[test]
    fn test_percent_zero_total() {
        let t = ProgressTracker::new();
        t.set_stage(IndexingStage::Parsing);
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 0.0);
    }

    #[test]
    fn test_completed_forces_100() {
        let t = ProgressTracker::new();
        t.complete();
        let snap = t.snapshot();
        assert_eq!(snap.stage, IndexingStage::Completed);
        assert_eq!(snap.percent_complete, 100.0);
    }

    #[test]
    fn test_fail_records_error() {
        let t = ProgressTracker::new();
        t.set_total_files(100);
        t.incr_parsed_files();
        t.fail("boom");
        let snap = t.snapshot();
        assert_eq!(snap.stage, IndexingStage::Failed);
        assert_eq!(snap.error, Some("boom".to_string()));
        assert_eq!(snap.parsed_files, 1);
    }

    #[test]
    fn test_begin_run_resets() {
        let t = ProgressTracker::new();
        t.begin_run("repo1");
        t.set_total_files(100);
        t.incr_parsed_files();
        t.record_batch_ingested(10);
        t.set_total_entities(500);
        t.fail("oops");
        t.begin_run("repo2");
        let snap = t.snapshot();
        assert_eq!(snap.repo_name, "repo2");
        assert_eq!(snap.stage, IndexingStage::Discovering);
        assert_eq!(snap.total_files, 0);
        assert_eq!(snap.parsed_files, 0);
        assert_eq!(snap.entities_ingested, 0);
        assert_eq!(snap.batches_ingested, 0);
        assert_eq!(snap.total_entities, 0);
        assert!(snap.error.is_none());
    }

    #[test]
    fn test_concurrent_increments() {
        let t = std::sync::Arc::new(ProgressTracker::new());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let t = std::sync::Arc::clone(&t);
                std::thread::spawn(move || {
                    for _ in 0..1000 {
                        t.incr_parsed_files();
                    }
                })
            })
            .collect();
        for th in threads {
            th.join().unwrap();
        }
        assert_eq!(t.snapshot().parsed_files, 8000);
    }

    #[test]
    fn test_record_batch_accumulates() {
        let t = ProgressTracker::new();
        t.record_batch_ingested(64);
        t.record_batch_ingested(64);
        t.record_batch_ingested(10);
        let snap = t.snapshot();
        assert_eq!(snap.batches_ingested, 3);
        assert_eq!(snap.entities_ingested, 138);
    }

    #[test]
    fn test_serialize_snapshot_json() {
        let t = ProgressTracker::new();
        t.begin_run("my-repo");
        t.set_stage(IndexingStage::Ingesting);
        let snap = t.snapshot();
        let val = serde_json::to_value(snap).unwrap();
        assert_eq!(val["stage"], "ingesting");
        assert!(val["repo_name"].is_string());
        assert!(val["total_files"].is_number());
        assert!(val["parsed_files"].is_number());
        assert!(val["percent_complete"].is_number());
        assert!(val["total_entities"].is_number());
        assert_eq!(val["error"], serde_json::Value::Null);
    }

    #[test]
    fn test_percent_clamped() {
        let t = ProgressTracker::new();
        t.set_total_files(100);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..200 {
            t.incr_parsed_files();
        }
        let snap = t.snapshot();
        // Over-counting parsing must NOT force 100% (that was the v1.6.1 bug);
        // the parse band saturates at 10% and ingestion is still pending.
        assert_eq!(snap.percent_complete, 10.0);
    }

    // ---- v1.6.2: tracker contract for `total_entities` ----

    #[test]
    fn given_new_tracker_when_snapshot_then_total_entities_is_zero_and_unknown() {
        let t = ProgressTracker::new();
        let snap = t.snapshot();
        assert_eq!(snap.total_entities, 0);
    }

    #[test]
    fn given_parse_finished_when_total_entities_recorded_then_snapshot_exposes_it() {
        let t = ProgressTracker::new();
        t.set_total_entities(83_456);
        let snap = t.snapshot();
        assert_eq!(snap.total_entities, 83_456);
    }

    #[test]
    fn given_a_populated_tracker_when_begin_run_then_total_entities_is_reset() {
        let t = ProgressTracker::new();
        t.begin_run("repo1");
        t.set_total_entities(500);
        t.begin_run("repo2");
        let snap = t.snapshot();
        assert_eq!(snap.total_entities, 0);
    }

    #[test]
    fn given_zero_value_when_set_total_entities_then_zero_is_recorded_as_a_real_total() {
        let t = ProgressTracker::new();
        t.set_total_entities(0);
        let snap = t.snapshot();
        assert_eq!(snap.total_entities, 0);
    }

    // ---- v1.6.2: banded percentage formula ----
    //
    // The percentage now spans the entire pipeline:
    //   parse band     → 0%  .. 10%   (parsed_files / total_files)
    //   ingest band    → 10% .. 90%   (entities_ingested / total_entities)
    //   resolving      → 95%         (fixed; no sub-counters available)
    //   completed      → 100%        (forced)
    //
    // Constants kept here mirror those in `compute_percent`; if they drift
    // these tests will fail and surface the divergence.

    #[test]
    fn given_half_the_files_parsed_when_snapshot_then_percent_is_half_the_parse_band() {
        let t = ProgressTracker::new();
        t.set_total_files(5000);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..2500 {
            t.incr_parsed_files();
        }
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 5.0);
    }

    #[test]
    fn given_all_files_parsed_but_nothing_ingested_when_snapshot_then_percent_stays_in_parse_band()
    {
        // Regression test for the v1.6.1 bug: with 100% files read, the
        // percentage must NOT jump to 100% — we have not embedded/ingested
        // anything yet. It must sit at the parse band ceiling (10%).
        let t = ProgressTracker::new();
        t.set_total_files(3713);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..3713 {
            t.incr_parsed_files();
        }
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 10.0);
    }

    #[test]
    fn given_half_the_entities_ingested_when_snapshot_then_percent_is_mid_ingest_band() {
        let t = ProgressTracker::new();
        t.set_total_files(3713);
        for _ in 0..3713 {
            t.incr_parsed_files();
        }
        t.set_total_entities(1000);
        t.set_stage(IndexingStage::Ingesting);
        t.record_batch_ingested(500);
        let snap = t.snapshot();
        // 10 + 0.5 * (90 - 10) = 50.0
        assert_eq!(snap.percent_complete, 50.0);
    }

    #[test]
    fn given_all_entities_ingested_when_snapshot_then_percent_is_ingest_band_ceiling() {
        let t = ProgressTracker::new();
        t.set_total_files(3713);
        for _ in 0..3713 {
            t.incr_parsed_files();
        }
        t.set_total_entities(1000);
        t.set_stage(IndexingStage::Ingesting);
        t.record_batch_ingested(1000);
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 90.0);
    }

    #[test]
    fn given_zero_entities_parsed_when_snapshot_then_percent_jumps_to_ingest_band_ceiling() {
        // A repo that parses to zero entities (empty / unsupported-only)
        // is a legitimate state: `0` cannot mean "unknown", only "known zero".
        // The ingest band must collapse to its ceiling instantly.
        let t = ProgressTracker::new();
        t.set_total_files(10);
        for _ in 0..10 {
            t.incr_parsed_files();
        }
        t.set_total_entities(0);
        t.set_stage(IndexingStage::Ingesting);
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 90.0);
    }

    #[test]
    fn given_more_entities_ingested_than_expected_when_snapshot_then_percent_is_clamped() {
        let t = ProgressTracker::new();
        t.set_total_files(100);
        for _ in 0..100 {
            t.incr_parsed_files();
        }
        t.set_total_entities(100);
        t.set_stage(IndexingStage::Ingesting);
        t.record_batch_ingested(150); // over-count
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 90.0);
    }

    #[test]
    fn given_resolving_references_stage_when_snapshot_then_percent_is_resolving_constant() {
        let t = ProgressTracker::new();
        t.set_total_files(3713);
        for _ in 0..3713 {
            t.incr_parsed_files();
        }
        t.set_total_entities(83_456);
        t.set_stage(IndexingStage::ResolvingReferences);
        let snap = t.snapshot();
        assert_eq!(snap.percent_complete, 95.0);
    }

    #[test]
    fn given_failed_stage_when_snapshot_then_percent_reflects_work_done_so_far() {
        // On failure the bar must NOT snap to 0% or 100%; it freezes at
        // whatever value the work-in-progress has produced.
        let t = ProgressTracker::new();
        t.set_total_files(3713);
        for _ in 0..1856 {
            t.incr_parsed_files();
        }
        t.set_total_entities(83_456);
        t.set_stage(IndexingStage::Ingesting);
        t.record_batch_ingested(20_000);
        t.fail("boom");
        let snap = t.snapshot();
        assert_eq!(snap.stage, IndexingStage::Failed);
        // parsed band alone: 1856/3713 * 10 ≈ 5.0
        // ingest band: 10 + (20000/83456) * 80 ≈ 10 + 19.17 ≈ 29.17
        // Total ≈ 34.17 — well below 100 and well above 0.
        assert!(snap.percent_complete > 0.0);
        assert!(snap.percent_complete < 100.0);
    }

    // ---- v1.6.2: monotonicity property (the user-facing guarantee) ----

    #[test]
    fn given_a_full_pipeline_sequence_when_progressing_then_percent_never_decreases() {
        // Drive the tracker through the real sequence the runner follows,
        // snapshotting at every transition. The percentage must be
        // monotonically non-decreasing across the run and reach 100% only
        // once `complete()` is called.
        let t = ProgressTracker::new();
        let mut pct: Vec<f32> = Vec::new();

        // begin_run → Discovering
        t.begin_run("opencode");
        pct.push(t.snapshot().percent_complete);

        // set_total_files → still 0%
        t.set_total_files(3713);
        pct.push(t.snapshot().percent_complete);

        // Parsing — sample every 500 files so we don't inflate the test
        // runtime; monotonicity is a property of the formula, not of
        // density of samples.
        t.set_stage(IndexingStage::Parsing);
        let mut parsed = 0u64;
        while parsed < 3713 {
            for _ in 0..500 {
                if parsed < 3713 {
                    t.incr_parsed_files();
                    parsed += 1;
                }
            }
            pct.push(t.snapshot().percent_complete);
        }

        // Parse band must have saturated BELOW the ingest band ceiling
        // (this is the v1.6.1 bug regression).
        let parse_band_peak = *pct.last().unwrap();
        assert!(
            parse_band_peak < 90.0,
            "parse band must not exceed ingest ceiling, got {parse_band_peak}"
        );

        // Publish the entity total and switch to Ingesting
        let total_entities = 83_456u64;
        let batch_size = 128u64;
        let batches = total_entities / batch_size; // 652 batches
        t.set_total_entities(total_entities);
        t.set_stage(IndexingStage::Ingesting);

        let mut ingested = 0u64;
        for _ in 0..batches {
            let n = batch_size.min(total_entities - ingested);
            t.record_batch_ingested(n);
            ingested += n;
            pct.push(t.snapshot().percent_complete);
        }

        // ResolvingReferences — fixed jump to RESOLVING_PERCENT.
        t.set_stage(IndexingStage::ResolvingReferences);
        pct.push(t.snapshot().percent_complete);

        // Completion — final jump to 100.
        t.complete();
        pct.push(t.snapshot().percent_complete);

        // Property under test: pct[i] >= pct[i-1] for every consecutive pair.
        for w in pct.windows(2) {
            assert!(
                w[1] >= w[0],
                "progress decreased: {} -> {} (full series: {:?})",
                w[0],
                w[1],
                pct
            );
        }

        // And the bar lands at exactly 100% on completion.
        assert_eq!(pct.last().copied(), Some(100.0));
    }

    // ---- issue #124: a percentage per stage ----

    /// A tracker of 168 files and 1573 entities, every file parsed.
    fn parsed_tracker() -> ProgressTracker {
        let t = ProgressTracker::new();
        t.begin_run("my-repo");
        t.set_total_files(168);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..168 {
            t.incr_parsed_files();
        }
        t.set_total_entities(1573);
        t.set_stage(IndexingStage::Ingesting);
        t
    }

    #[test]
    fn given_each_stage_when_snapshot_then_stage_percent_measures_that_stage_alone() {
        let t = ProgressTracker::new();
        t.begin_run("my-repo");
        assert_eq!(t.snapshot().stage_percent, 0.0);
        t.set_total_files(200);
        t.set_stage(IndexingStage::Parsing);
        for _ in 0..50 {
            t.incr_parsed_files();
        }
        assert_eq!(t.snapshot().stage_percent, 25.0);

        let t = parsed_tracker();
        assert_eq!(t.snapshot().stage_percent, 0.0);
        t.record_batch_ingested(1536);
        let snap = t.snapshot();
        assert!((snap.stage_percent - 97.647).abs() < 0.01, "{snap:?}");
        assert!((snap.percent_complete - 88.118).abs() < 0.01, "{snap:?}");
        t.record_batch_ingested(37);
        assert_eq!(t.snapshot().stage_percent, 100.0);

        // Relationships: nothing created while they are not counted yet.
        t.set_stage(IndexingStage::ResolvingReferences);
        assert_eq!(t.snapshot().stage_percent, 0.0);
        t.set_total_relationships(2000);
        t.set_relationships_created(500);
        let snap = t.snapshot();
        assert_eq!(snap.stage_percent, 25.0);
        assert_eq!(
            snap.percent_complete, 95.0,
            "the overall percentage is unchanged"
        );
        assert_eq!(
            (snap.relationships_created, snap.total_relationships),
            (500, 2000)
        );

        t.complete();
        assert_eq!(t.snapshot().stage_percent, 100.0);
    }

    #[test]
    fn given_a_stage_with_nothing_to_do_when_snapshot_then_stage_percent_is_complete() {
        let t = parsed_tracker();
        t.set_total_entities(0);
        assert_eq!(t.snapshot().stage_percent, 100.0);
        t.set_stage(IndexingStage::ResolvingReferences);
        t.set_total_relationships(0);
        assert_eq!(t.snapshot().stage_percent, 100.0);
    }

    #[test]
    fn given_a_failed_run_when_snapshot_then_stage_percent_is_the_last_known_stage() {
        let t = ProgressTracker::new();
        t.set_total_files(4);
        t.set_stage(IndexingStage::Parsing);
        t.incr_parsed_files();
        t.fail("boom");
        assert_eq!(t.snapshot().stage_percent, 25.0);

        let t = parsed_tracker();
        t.record_batch_ingested(1573);
        t.fail("boom");
        assert_eq!(t.snapshot().stage_percent, 100.0);

        let t = parsed_tracker();
        t.set_stage(IndexingStage::ResolvingReferences);
        t.set_total_relationships(10);
        t.set_relationships_created(3);
        t.fail("boom");
        assert_eq!(t.snapshot().stage_percent, 30.0);
    }

    #[test]
    fn given_relationship_counters_when_begin_run_then_they_are_reset() {
        let t = parsed_tracker();
        t.set_total_relationships(10);
        t.set_relationships_created(10);
        t.begin_run("repo2");
        let snap = t.snapshot();
        assert_eq!(
            (snap.relationships_created, snap.total_relationships),
            (0, 0)
        );
        t.set_stage(IndexingStage::ResolvingReferences);
        assert_eq!(
            t.snapshot().stage_percent,
            0.0,
            "the total is unknown again"
        );
    }

    #[test]
    fn given_a_snapshot_when_serialized_then_stage_percent_and_relationships_are_exposed() {
        let val = serde_json::to_value(parsed_tracker().snapshot()).unwrap();
        assert!(val["stage_percent"].is_number());
        assert_eq!(val["relationships_created"], 0);
        assert_eq!(val["total_relationships"], 0);
        let default = IndexingProgress::default();
        assert_eq!(default.stage, IndexingStage::Idle);
        assert_eq!(default.stage_percent, 0.0);
    }

    #[test]
    fn given_percentages_when_text_bar_then_one_cell_per_complete_tenth() {
        assert_eq!(text_bar(0.0), "░░░░░░░░░░");
        assert_eq!(text_bar(9.9), "░░░░░░░░░░");
        assert_eq!(text_bar(70.0), "███████░░░");
        assert_eq!(text_bar(97.6), "█████████░");
        assert_eq!(text_bar(100.0), "██████████");
        assert_eq!(text_bar(150.0), "██████████");
    }

    #[test]
    fn given_each_event_when_progress_line_then_stage_and_percentage_come_first() {
        let t = parsed_tracker();
        let line = |event| t.snapshot().progress_line(event);
        assert_eq!(
            line(ProgressEvent::Parsed),
            "[Progress] [my-repo] parsing ██████████ 100.0% — files 168/168, 1573 entities extracted"
        );
        t.record_batch_ingested(1536);
        assert_eq!(
            line(ProgressEvent::EntitiesWritten { batch: 24 }),
            "[Progress] [my-repo] entities █████████░ 97.6% — 1536/1573 (batch #24)"
        );
        t.record_batch_ingested(37);
        assert_eq!(
            line(ProgressEvent::EntitiesWritten { batch: 25 }),
            "[Progress] [my-repo] entities ██████████ 100.0% — 1573/1573 (batch #25)"
        );
        t.set_stage(IndexingStage::ResolvingReferences);
        assert_eq!(
            line(ProgressEvent::Resolving),
            "[Progress] [my-repo] relationships ░░░░░░░░░░ 0.0% — resolving references…"
        );
        t.set_total_relationships(2261);
        t.set_relationships_created(1540);
        assert_eq!(
            line(ProgressEvent::RelationshipsCreated {
                rel_type: RelationshipType::References
            }),
            "[Progress] [my-repo] relationships ██████░░░░ 68.1% — 1540/2261 (REFERENCES)"
        );
        t.set_relationships_created(2261);
        t.complete();
        assert_eq!(
            line(ProgressEvent::Complete),
            "[Progress] [my-repo] complete ██████████ 100.0% — files 168/168, entities 1573/1573, relationships 2261/2261"
        );
    }

    /// The target, level and message of every event `f` logs.
    fn captured_events(f: impl FnOnce()) -> Vec<(String, tracing::Level, String)> {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::layer::{Context, SubscriberExt};

        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        type Events = Arc<Mutex<Vec<(String, tracing::Level, String)>>>;
        struct Capture(Events);
        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Capture {
            fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
                let mut message = Message(String::new());
                event.record(&mut message);
                let metadata = event.metadata();
                self.0.lock().unwrap().push((
                    metadata.target().to_string(),
                    *metadata.level(),
                    message.0,
                ));
            }
        }

        let events = Events::default();
        let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&events)));
        tracing::subscriber::with_default(subscriber, f);
        std::mem::take(&mut *events.lock().unwrap())
    }

    #[test]
    fn given_a_progress_event_when_logged_then_it_goes_to_the_progress_target_at_info() {
        let snap = parsed_tracker().snapshot();
        let events = captured_events(|| snap.log_progress(ProgressEvent::Parsed));
        assert_eq!(
            events,
            [(
                PROGRESS_TARGET.to_string(),
                tracing::Level::INFO,
                snap.progress_line(ProgressEvent::Parsed)
            )]
        );
    }
}
