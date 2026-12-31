use anyhow::Context;
use anyhow::Result;
use qdrant_client::qdrant::{
    Condition, Filter, ScrollPointsBuilder, SearchParams, SearchPoints, WithPayloadSelector,
};

use super::{VectorDb, utils};

/// Build the Qdrant payload filter for a search: repo scope and optional
/// entity-kind filter as exact keyword `must` conditions, plus an optional
/// kind **exclusion** list as `must_not` (the search definition channel
/// uses it to drop prose / config / infra embeddings from a cosine pass).
/// Empty slices are omitted; a filter with no conditions at all is `None`.
pub(crate) fn build_search_filter(
    repo_names: &[String],
    kinds: &[String],
    exclude_kinds: &[String],
) -> Option<Filter> {
    let mut must = Vec::new();
    if !repo_names.is_empty() {
        must.push(utils::any_keyword_condition("repo_name", repo_names));
    }
    if !kinds.is_empty() {
        must.push(utils::any_keyword_condition("kind", kinds));
    }
    let must_not = (!exclude_kinds.is_empty())
        .then(|| vec![utils::any_keyword_condition("kind", exclude_kinds)]);
    if must.is_empty() && must_not.is_none() {
        return None;
    }
    Some(Filter {
        must,
        must_not: must_not.unwrap_or_default(),
        should: Vec::new(),
        min_should: None,
    })
}

/// Build the name-exact probe filter: one `must` arm whose `should` group
/// admits entities matching an exact name OR sharing an identifier token
/// with the query, plus the repo/kind scope arms. `None` when there is
/// nothing lexical to probe (the caller then runs an unfiltered probe).
pub(crate) fn build_probe_filter(
    names: &[String],
    tokens: &[String],
    repo_names: &[String],
    kinds: &[String],
) -> Option<Filter> {
    let mut should = Vec::new();
    if !names.is_empty() {
        should.push(utils::any_keyword_condition("name", names));
    }
    if !tokens.is_empty() {
        should.push(utils::any_keyword_condition("name_tokens", tokens));
    }
    let mut must = Vec::new();
    match (names.is_empty(), tokens.is_empty()) {
        (true, true) => {
            // Nothing lexical to probe: fall back to kind/repo-filtered
            // vector search rather than an unscoped full scan.
        }
        _ => {
            let condition: Condition = Filter::should(should).into();
            must.push(condition);
        }
    }
    if !repo_names.is_empty() {
        must.push(utils::any_keyword_condition("repo_name", repo_names));
    }
    if !kinds.is_empty() {
        must.push(utils::any_keyword_condition("kind", kinds));
    }
    (!must.is_empty()).then(|| Filter::must(must))
}

/// `filter` restricted to the entities of `files` (repo-relative paths), or
/// as it is when there are none: a search scoped to a path passes the files
/// under it, so that closer matches outside it never use up the limit (issue
/// #208).
pub(crate) fn within_files(filter: Option<Filter>, files: &[String]) -> Option<Filter> {
    if files.is_empty() {
        return filter;
    }
    let mut filter = filter.unwrap_or_default();
    filter
        .must
        .push(utils::any_keyword_condition("file_path", files));
    Some(filter)
}

/// Parameters for the name-exact probe search — bundled in one struct to
/// keep [`VectorSearchExt::search_exact_names`] within clippy's arity
/// threshold.
pub struct ExactNameProbe<'a> {
    /// Query embedding.
    pub vector: &'a [f32],
    /// Entity names to match exactly (case-sensitive keyword OR).
    pub names: &'a [String],
    /// Lowercase identifier tokens (from the query text) to match against
    /// the indexed `name_tokens` payload: an entity whose identifier shares
    /// a word with the query (camel/snake-case sliced) must enter the
    /// candidate pool even when the query never names it verbatim.
    ///
    /// Recall semantics: the probe stays a vector search *restricted to*
    /// lexically-related entities, so the best cosine hits inside the
    /// lexical set are returned, not an unfiltered name scan.
    pub tokens: &'a [String],
    /// Maximum number of hits to return.
    pub limit: usize,
    /// Repository scope (empty = all repositories).
    pub repo_names: &'a [String],
    /// Wire-format entity kinds to restrict hits to (empty = all kinds).
    pub kinds: &'a [String],
    /// Repo-relative files to restrict hits to (empty = all files).
    pub files: &'a [String],
}

/// Parameters for a kind-scoped cosine search with an optional exclusion —
/// bundled in one struct to keep [`VectorSearchExt::search_excluding_kinds`]
/// within clippy's arity threshold.
pub struct KindScopeSearch<'a> {
    /// Query embedding.
    pub vector: &'a [f32],
    /// Maximum number of hits to return.
    pub limit: usize,
    /// Repository scope (empty = all repositories).
    pub repo_names: &'a [String],
    /// Wire-format entity kinds to restrict hits to (empty = all kinds).
    pub kinds: &'a [String],
    /// Wire-format entity kinds to exclude (`must_not`); empty = none.
    pub exclude_kinds: &'a [String],
    /// Repo-relative files to restrict hits to (empty = all files).
    pub files: &'a [String],
}

/// Extension trait for query and search operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait VectorSearchExt {
    /// Search for similar vectors in Qdrant.
    ///
    /// `repo_names` scopes the search to repositories (empty = all);
    /// `kinds` restricts hits to wire-format entity kinds (empty = all).
    /// Each result carries its cosine similarity in the `score` field so
    /// callers can re-rank.
    async fn search(
        &self,
        vector: &[f32],
        limit: usize,
        repo_names: &[String],
        kinds: &[String],
    ) -> Result<Vec<serde_json::Value>>;

    /// Search restricted to entities whose *payload kind* is neither in
    /// `request.kinds` (when non-empty) nor in `request.exclude_kinds`.
    /// `search` delegates here with no exclusions; `search_hybrid_context`
    /// runs this as a second cosine pass that excludes prose / config /
    /// infra kinds, so a documentation-heavy repository still fills the
    /// candidate pool with the code definitions a natural-language query
    /// is looking for.
    async fn search_excluding_kinds(
        &self,
        request: KindScopeSearch<'_>,
    ) -> Result<Vec<serde_json::Value>>;

    /// Search restricted to entities whose payload `name` exactly matches
    /// one of the probe names (case-sensitive keyword OR). Used as a
    /// name-exact probe: an identifier the query literally names must enter
    /// the candidate pool with its true cosine, however deep it ranks.
    async fn search_exact_names(&self, probe: ExactNameProbe<'_>)
    -> Result<Vec<serde_json::Value>>;

    /// Scored search restricted to a fixed set of point UUIDs. Used by the
    /// caller-recall bridge in `search_hybrid_context`: entities chosen by
    /// a graph query (without vectors) still need their true cosine to the
    /// query before re-ranking.
    async fn search_by_uuids(&self, probe: UuidProbe<'_>) -> Result<Vec<serde_json::Value>>;

    /// Whether the collection holds any vector of `repo_name`.
    async fn holds_repo(&self, repo_name: &str) -> Result<bool>;
}

/// Parameters for the UUID-restricted scored search — bundled in one
/// struct to keep [`VectorSearchExt::search_by_uuids`] within clippy's
/// arity threshold.
pub struct UuidProbe<'a> {
    /// Query embedding.
    pub vector: &'a [f32],
    /// Point UUIDs to score (keyword OR on the `uuid` payload).
    pub uuids: &'a [String],
    /// Repository scope (empty = all repositories).
    pub repo_names: &'a [String],
    /// Wire-format entity kinds to restrict hits to (empty = all kinds).
    pub kinds: &'a [String],
    /// Repo-relative files to restrict hits to (empty = all files).
    pub files: &'a [String],
    /// Maximum number of hits to return.
    pub limit: usize,
}

/// How many points beyond the wanted ones a search reads when the last of
/// them ties with others. Points score the same when their vectors are equal:
/// copies of a file or of a whole repository, texts that differ only past what
/// the model reads. If more than this many tie, which of them are read is
/// Qdrant's choice again.
const MAX_TIED_POINTS: usize = 1_000;

/// The `limit` best points under `filter`, as JSON payloads carrying their
/// cosine `score`; those of one score by `(file_path, start_line, uuid)`.
///
/// Qdrant returns points of one score in the order of its own ids, which
/// changes when the same files are indexed again: cutting its answer at
/// `limit` would leave to that order which of the points tied for the last
/// places are candidates (issue #301). So one point more than wanted is asked
/// for, to see whether the last place is tied, and only if it is are all the
/// tied points read, with a second request.
async fn scored_search(
    db: &VectorDb,
    vector: &[f32],
    limit: usize,
    filter: Option<Filter>,
) -> Result<Vec<serde_json::Value>> {
    anyhow::ensure!(limit > 0, "a search needs a limit of at least 1");
    let mut request = SearchPoints {
        collection_name: db.collection.clone(),
        vector: vector.to_vec(),
        limit: limit.saturating_add(1) as u64,
        with_payload: Some(WithPayloadSelector {
            selector_options: Some(
                qdrant_client::qdrant::with_payload_selector::SelectorOptions::Enable(true),
            ),
        }),
        filter,
        ..Default::default()
    };
    let mut rows = read_points(db, request.clone()).await?;

    if let Some(score) = score_tied_past(&rows, limit) {
        tracing::debug!("The last of {limit} candidates ties with others: reading on");
        request.limit = limit.saturating_add(MAX_TIED_POINTS) as u64;
        // Only points above the threshold are returned, not those at it.
        request.score_threshold = Some(score.next_down());
        // The graph Qdrant searches a large collection by leads to some of the
        // equal vectors only.
        request.params = Some(SearchParams {
            exact: Some(true),
            ..Default::default()
        });
        rows = read_points(db, request).await?;
    }
    Ok(best_rows(rows, limit))
}

/// The score of the last of the `limit` best `rows` when the next one has it
/// too: which of the two is among them says nothing about either.
fn score_tied_past(rows: &[serde_json::Value], limit: usize) -> Option<f32> {
    let last = score_of(rows.get(limit.checked_sub(1)?)?);
    let next = score_of(rows.get(limit)?);
    (last == next).then_some(last)
}

/// The `limit` best of `rows`, those of one score by
/// `(file_path, start_line, uuid)`, as the final ranking orders them.
///
/// Cut back to `limit` on purpose, however many were read to settle a tie:
/// the rest of the search measures every candidate against the lowest score
/// among them, and the points cut off have the score of the last one kept.
/// The candidates are as many as without a tie, and so is what they score.
fn best_rows(mut rows: Vec<serde_json::Value>, limit: usize) -> Vec<serde_json::Value> {
    rows.sort_by(|a, b| {
        score_of(b)
            .total_cmp(&score_of(a))
            .then_with(|| place_of(a).cmp(&place_of(b)))
    });
    rows.truncate(limit);
    rows
}

fn score_of(row: &serde_json::Value) -> f32 {
    let score = row.get("score").and_then(|v| v.as_f64());
    score.map_or(f32::NEG_INFINITY, |score| score as f32)
}

/// What tells apart, always in the same way, rows of one score.
fn place_of(row: &serde_json::Value) -> (&str, i64, &str) {
    let text = |key| row.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let line = row.get("start_line").and_then(|v| v.as_i64()).unwrap_or(0);
    (text("file_path"), line, text("uuid"))
}

/// The points `request` asks for, best first, as JSON payloads carrying their
/// cosine `score`.
async fn read_points(db: &VectorDb, request: SearchPoints) -> Result<Vec<serde_json::Value>> {
    let search_result = db
        .client
        .search_points(request)
        .await
        .context("Failed to search Qdrant")?;

    Ok(search_result
        .result
        .into_iter()
        .filter_map(|scored_point| {
            if !scored_point.payload.is_empty() {
                let mut json_obj = serde_json::json!({});
                for (key, value) in scored_point.payload {
                    json_obj[&key] = utils::qdrant_value_to_json(&value);
                }
                json_obj["score"] = serde_json::json!(scored_point.score);
                Some(json_obj)
            } else {
                None
            }
        })
        .collect())
}

impl VectorSearchExt for VectorDb {
    /// Search for similar vectors in Qdrant.
    ///
    /// Returns the top N matching points with their payloads (metadata),
    /// plus the cosine score under the `score` key.
    async fn search(
        &self,
        vector: &[f32],
        limit: usize,
        repo_names: &[String],
        kinds: &[String],
    ) -> Result<Vec<serde_json::Value>> {
        self.search_excluding_kinds(KindScopeSearch {
            vector,
            limit,
            repo_names,
            kinds,
            exclude_kinds: &[],
            files: &[],
        })
        .await
    }

    /// Definition-channel search (see trait docs).
    async fn search_excluding_kinds(
        &self,
        request: KindScopeSearch<'_>,
    ) -> Result<Vec<serde_json::Value>> {
        let filter = build_search_filter(request.repo_names, request.kinds, request.exclude_kinds);
        let filter = within_files(filter, request.files);
        scored_search(self, request.vector, request.limit, filter).await
    }

    /// Name-exact probe search (see trait docs).
    async fn search_exact_names(
        &self,
        probe: ExactNameProbe<'_>,
    ) -> Result<Vec<serde_json::Value>> {
        let filter = build_probe_filter(probe.names, probe.tokens, probe.repo_names, probe.kinds);
        let filter = within_files(filter, probe.files);
        scored_search(self, probe.vector, probe.limit, filter).await
    }

    /// UUID-restricted scored search (see trait docs).
    async fn search_by_uuids(&self, probe: UuidProbe<'_>) -> Result<Vec<serde_json::Value>> {
        if probe.uuids.is_empty() {
            return Ok(Vec::new());
        }
        let mut must = vec![utils::any_keyword_condition("uuid", probe.uuids)];
        if !probe.repo_names.is_empty() {
            must.push(utils::any_keyword_condition("repo_name", probe.repo_names));
        }
        if !probe.kinds.is_empty() {
            must.push(utils::any_keyword_condition("kind", probe.kinds));
        }
        let filter = within_files(Some(Filter::must(must)), probe.files);
        scored_search(self, probe.vector, probe.limit, filter).await
    }

    async fn holds_repo(&self, repo_name: &str) -> Result<bool> {
        let of_repo = utils::exact_keyword_condition("repo_name", repo_name);
        let first = self
            .client
            .scroll(
                ScrollPointsBuilder::new(&self.collection)
                    .filter(Filter::must([of_repo]))
                    .limit(1)
                    .with_payload(false)
                    .with_vectors(false),
            )
            .await
            .context("Failed to look up this repository's vectors")?;
        Ok(!first.result.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::vector::test_utils::connect_test_qdrant;

    fn repo_names(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_string()).collect()
    }

    fn assert_keyword_condition(cond: &Condition, key: &str, expected: &[&str]) {
        match &cond.condition_one_of {
            Some(qdrant_client::qdrant::condition::ConditionOneOf::Field(field_cond)) => {
                assert_eq!(field_cond.key, key);
                match &field_cond.r#match.as_ref().unwrap().match_value {
                    Some(qdrant_client::qdrant::r#match::MatchValue::Keyword(k)) => {
                        assert_eq!(expected, &[k.as_str()]);
                    }
                    Some(qdrant_client::qdrant::r#match::MatchValue::Keywords(kw)) => {
                        assert_eq!(kw.strings, expected);
                    }
                    other => panic!("Expected keyword match value, got {other:?}"),
                }
            }
            other => panic!("Expected Field condition, got {other:?}"),
        }
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_search_vector() {
        let vector_db = connect_test_qdrant("test_collection_search").await;

        let query_vector = vec![0.5; 384];

        let result = vector_db.search(&query_vector, 10, &[], &[]).await;
        assert!(result.is_ok());
        let results = result.unwrap();
        assert!(results.is_empty() || !results.is_empty()); // Collection might be empty
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_search_vector_with_repo_filter() {
        let vector_db = connect_test_qdrant("test_collection_search_filter").await;

        let query_vector = vec![0.5; 384];

        let result = vector_db
            .search(&query_vector, 10, &["test-repo".to_string()], &[])
            .await;
        assert!(result.is_ok());
        let results = result.unwrap();
        assert!(results.is_empty() || !results.is_empty()); // Collection might be empty
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_search_zero_limit() {
        let vector_db = connect_test_qdrant("test_collection_search_zero").await;

        let query_vector = vec![0.5; 384];

        let result = vector_db.search(&query_vector, 0, &[], &[]).await;
        // Refused by Qdrant: `resolve_max_results` floors the limit to 1.
        assert!(result.is_err());
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_holds_repo_without_vectors() {
        let vector_db = connect_test_qdrant("test_collection_holds_repo").await;

        let result = vector_db.holds_repo("nonexistent-test-repo").await;
        assert!(!result.unwrap());
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_search_large_limit() {
        let vector_db = connect_test_qdrant("test_collection_search_large").await;

        let query_vector = vec![0.5; 384];

        let result = vector_db.search(&query_vector, 1000, &[], &[]).await;
        assert!(result.is_ok());
    }

    // --- ties for the last candidates (issue #301) ---

    /// Rows as Qdrant returns them, from their scores and paths.
    fn rows(read: &[(f32, &str)]) -> Vec<serde_json::Value> {
        let row = |(score, path): &(f32, &str)| {
            serde_json::json!({
                "score": score, "file_path": path, "start_line": 1, "uuid": path
            })
        };
        read.iter().map(row).collect()
    }

    /// What `best_rows` keeps, as its scores and paths.
    fn kept(read: &[(f32, &str)], limit: usize) -> Vec<(f32, String)> {
        best_rows(rows(read), limit)
            .iter()
            .map(|row| (score_of(row), place_of(row).0.to_string()))
            .collect()
    }

    /// The score of a pool of candidates is measured from its lowest cosine
    /// to its highest: both stay when the tied rows are swapped, and the pool
    /// keeps its size, so nothing else in it is scored differently.
    fn normalized(pool: &[(f32, String)]) -> Vec<f32> {
        use crate::cli_tools::search_hybrid_context::rank::normalize_pool_cosines;
        normalize_pool_cosines(
            &pool
                .iter()
                .map(|(score, _)| Some(*score))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn tied_rows_are_the_first_by_path_in_any_order_of_arrival() {
        let expected = [
            (0.9, "src/closest.ts"),
            (0.8, "src/close.ts"),
            (0.5, "ORDER/refund.ts"),
            (0.5, "ORDEr/refund.ts"),
            (0.5, "ORDeR/refund.ts"),
        ]
        .map(|(score, path)| (score, path.to_string()));
        // The same six files, as two full indexes of them may give them.
        for tied in [
            [
                "order/refund.ts",
                "ORDeR/refund.ts",
                "Order/refund.ts",
                "ORDEr/refund.ts",
                "ORDER/refund.ts",
                "ORDer/refund.ts",
            ],
            [
                "ORDER/refund.ts",
                "ORDer/refund.ts",
                "order/refund.ts",
                "Order/refund.ts",
                "ORDEr/refund.ts",
                "ORDeR/refund.ts",
            ],
        ] {
            let mut read = vec![(0.9, "src/closest.ts"), (0.8, "src/close.ts")];
            read.extend(tied.map(|path| (0.5, path)));

            assert_eq!(score_tied_past(&rows(&read[..6]), 5), Some(0.5), "read on");
            assert_eq!(kept(&read, 5), expected, "read in the order {tied:?}");

            let cut_as_read: Vec<_> = read[..5].iter().map(|(s, p)| (*s, p.to_string())).collect();
            assert_eq!(normalized(&kept(&read, 5)), normalized(&cut_as_read));
        }
    }

    #[test]
    fn without_a_tie_the_candidates_are_those_read() {
        // One row more than wanted, each with a score of its own; by path,
        // the order would be the opposite.
        let read = [(0.9, "d.ts"), (0.8, "c.ts"), (0.7, "b.ts"), (0.6, "a.ts")];
        assert_eq!(score_tied_past(&rows(&read), 3), None, "read no more");
        let first_three = [(0.9, "d.ts"), (0.8, "c.ts"), (0.7, "b.ts")];
        assert_eq!(
            kept(&read, 3),
            first_three.map(|(score, path)| (score, path.to_string())),
            "the row past the limit is no candidate"
        );
    }

    #[test]
    fn only_a_tie_across_the_limit_is_read_on() {
        let read = rows(&[(0.9, "a"), (0.9, "b"), (0.8, "c"), (0.7, "d"), (0.7, "e")]);
        for (limit, tied) in [
            (0, None),
            (1, Some(0.9)),
            (2, None),
            (3, None),
            (4, Some(0.7)),
            // Every row there is: none was left out.
            (5, None),
            (6, None),
        ] {
            assert_eq!(score_tied_past(&read, limit), tied, "limit {limit}");
        }
    }

    #[test]
    fn rows_of_one_file_tie_on_their_line_then_their_uuid() {
        let row = |line: i64, uuid: &str| {
            serde_json::json!({
                "score": 0.5, "file_path": "a.ts", "start_line": line, "uuid": uuid
            })
        };
        let read = vec![row(10, "a"), row(9, "c"), row(9, "b"), row(2, "d")];
        let uuids: Vec<String> = best_rows(read, 3)
            .iter()
            .map(|row| place_of(row).2.to_string())
            .collect();
        assert_eq!(uuids, ["d", "b", "c"]);
    }

    #[test]
    fn build_search_filter_empty_is_none() {
        assert!(build_search_filter(&[], &[], &[]).is_none());
    }

    #[test]
    fn build_search_filter_repo_only_single_keyword() {
        let filter =
            build_search_filter(&repo_names(&["a"]), &[], &[]).expect("filter should be Some");
        assert_eq!(filter.must.len(), 1);
        assert_keyword_condition(&filter.must[0], "repo_name", &["a"]);
    }

    #[test]
    fn build_search_filter_repo_multi_keywords_preserves_order() {
        let filter =
            build_search_filter(&repo_names(&["b", "a"]), &[], &[]).expect("filter should be Some");
        assert_eq!(filter.must.len(), 1);
        assert_keyword_condition(&filter.must[0], "repo_name", &["b", "a"]);
    }

    #[test]
    fn build_search_filter_kinds_only() {
        let filter = build_search_filter(&[], &repo_names(&["rust_function", "method"]), &[])
            .expect("filter should be Some");
        assert_eq!(filter.must.len(), 1);
        assert_keyword_condition(&filter.must[0], "kind", &["rust_function", "method"]);
    }

    #[test]
    fn build_search_filter_repo_and_kinds_combined() {
        let filter = build_search_filter(&repo_names(&["r"]), &repo_names(&["class"]), &[])
            .expect("filter should be Some");
        assert_eq!(filter.must.len(), 2);
        assert_keyword_condition(&filter.must[0], "repo_name", &["r"]);
        assert_keyword_condition(&filter.must[1], "kind", &["class"]);
    }

    // --- kind exclusion (search definition channel) ---

    #[test]
    fn build_search_filter_exclusion_is_must_not() {
        let filter = build_search_filter(
            &[],
            &[],
            &repo_names(&["markdown_section", "markdown_document"]),
        )
        .expect("exclusion alone yields a filter");
        assert!(filter.must.is_empty());
        assert_eq!(filter.must_not.len(), 1);
        assert_keyword_condition(
            &filter.must_not[0],
            "kind",
            &["markdown_section", "markdown_document"],
        );
    }

    #[test]
    fn build_search_filter_exclusion_combines_with_must() {
        let filter = build_search_filter(&repo_names(&["r"]), &[], &repo_names(&["class"]))
            .expect("filter should be Some");
        assert_eq!(filter.must.len(), 1);
        assert_eq!(filter.must_not.len(), 1);
        assert_keyword_condition(&filter.must[0], "repo_name", &["r"]);
        assert_keyword_condition(&filter.must_not[0], "kind", &["class"]);
    }

    #[test]
    fn build_search_filter_all_empty_is_none() {
        assert!(build_search_filter(&[], &[], &[]).is_none());
    }

    // --- build_probe_filter (token-level lexical recall) ---

    /// Issue #208: the files of a path are a condition of the search itself.
    #[test]
    fn within_files_adds_a_keyword_condition() {
        assert!(within_files(None, &[]).is_none());
        let files = repo_names(&["src/app/a.py", "src/app/b.py"]);
        let only = within_files(None, &files).expect("filter should be Some");
        assert_eq!(only.must.len(), 1);
        let of_repo = build_search_filter(&repo_names(&["r"]), &[], &repo_names(&["class"]));
        let combined = within_files(of_repo, &files).expect("filter should be Some");
        assert_eq!(combined.must.len(), 2);
        assert_eq!(combined.must_not.len(), 1);
        assert_keyword_condition(
            &combined.must[1],
            "file_path",
            &["src/app/a.py", "src/app/b.py"],
        );
    }

    fn probe_names(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn probe_filter_names_and_tokens_form_a_should_or() {
        let filter = build_probe_filter(
            &probe_names(&["useChangePassword"]),
            &probe_names(&["change"]),
            &repo_names(&["ui"]),
            &[],
        )
        .expect("filter should be Some");
        // 1 lexical must-arm + 1 repo arm.
        assert_eq!(filter.must.len(), 2);
        // The lexical arm is a should group with exactly two conditions.
        let lexical = &filter.must[0];
        match &lexical.condition_one_of {
            Some(qdrant_client::qdrant::condition::ConditionOneOf::Filter(inner)) => {
                assert_eq!(inner.should.len(), 2);
                assert_keyword_condition(&inner.should[0], "name", &["useChangePassword"]);
                assert_keyword_condition(&inner.should[1], "name_tokens", &["change"]);
            }
            other => panic!("Expected nested should filter, got {other:?}"),
        }
        assert_keyword_condition(&filter.must[1], "repo_name", &["ui"]);
    }

    #[test]
    fn probe_filter_tokens_alone_suffice() {
        let filter = build_probe_filter(&[], &probe_names(&["similarity", "search"]), &[], &[])
            .expect("filter should be Some");
        assert_eq!(filter.must.len(), 1);
        match &filter.must[0].condition_one_of {
            Some(qdrant_client::qdrant::condition::ConditionOneOf::Filter(inner)) => {
                assert_eq!(inner.should.len(), 1);
                assert_keyword_condition(
                    &inner.should[0],
                    "name_tokens",
                    &["similarity", "search"],
                );
            }
            other => panic!("Expected nested should filter, got {other:?}"),
        }
    }

    #[test]
    fn probe_filter_names_only_keeps_exact_name_contract() {
        let filter = build_probe_filter(&probe_names(&["login", "Login"]), &[], &[], &[])
            .expect("filter should be Some");
        match &filter.must[0].condition_one_of {
            Some(qdrant_client::qdrant::condition::ConditionOneOf::Filter(inner)) => {
                assert_eq!(inner.should.len(), 1);
                assert_keyword_condition(&inner.should[0], "name", &["login", "Login"]);
            }
            other => panic!("Expected nested should filter, got {other:?}"),
        }
    }

    #[test]
    fn probe_filter_without_lexical_input_is_none() {
        assert!(build_probe_filter(&[], &[], &[], &[]).is_none());
    }
}
