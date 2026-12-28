//! Core `list_files` logic shared between CLI and MCP.
//!
//! A read-only enumeration of the files an indexed repository carries,
//! backed by the Neo4j graph (`QueryExt::list_files`). Agents that do not
//! already know a path can discover the available files before narrowing
//! their searches (`search_hybrid_context` accepts the same prefixes via
//! its `path` parameter).
//!
//! # Semantics
//! - `path` is optional: absent/empty lists every file of the repository
//!   scope; otherwise it is normalized exactly like `explore_file` (POSIX
//!   separators, no leading `./`, local-root stripping) and matched as a
//!   **directory-prefix with path boundary**: `src/api` matches
//!   `src/api/users.ts` but not `src/api-notes.md`.
//! - Both plain prefixes and glob patterns (`*`, `?`, `**`) page the graph
//!   in reads of [`MAX_FILES`], applying the path-boundary filter to each
//!   page, so a literal `STARTS WITH` over-match can never fill the output
//!   window and hide valid files behind it. A glob scans the whole scope;
//!   a plain prefix lets the graph query pre-narrow the rows.
//! - The pager is capped at [`MAX_SCAN_PAGES`] iterations so a non-advancing
//!   fetcher terminates with `"truncated": true` instead of looping forever.
//! - Ordering is deterministic: `(repo_name, file_path)` from the graph
//!   query; glob filtering preserves that order; the reply carries
//!   `"truncated": true` when the output file count exceeds [`MAX_FILES`].
//! - `"total_matches"` is the pre-truncation match count. It is exact when
//!   the scan consumed the source and a lower bound otherwise, which
//!   `"total_is_lower_bound"` states explicitly.
//! - When truncated, the rendered markdown surfaces a notice indicating the
//!   truncation while still rendering the first [`MAX_FILES`] matches.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use serde_json::json;

use crate::db::graph::{GraphDb, QueryExt};
use crate::models::RepoScope;

/// Hard cap on output files returned: the read-only surface stays
/// bounded, and the reply surfaces `"truncated": true` so callers
/// know to narrow the filter.
const MAX_FILES: usize = 2000;

/// Hard cap on the number of pages a single listing scan may read.
/// The real Neo4j backend honours `SKIP`, so a scan always converges;
/// this bounds a fetcher that does not (non-advancing or non-shrinking
/// pages) so it terminates instead of looping forever. Reaching the cap
/// is reported as a truncated result — never a panic, never a silent stop.
const MAX_SCAN_PAGES: usize = 64;

/// Normalize caller-supplied path input to the canonical relative form of
/// the index — the `explore_file` §4 behavior inherited wholesale: POSIX
/// separators, no leading `./`, local-root stripping when the input names
/// something that exists on disk.
pub fn normalize_list_path(path: &str, cwd: Option<&Path>, repo_root: Option<&Path>) -> String {
    super::explore_file::normalize_explore_input(path, repo_root)
        .pipe(|normalized| resolve_against_disk(path, cwd, repo_root, normalized))
}

/// Helper so the normalization stays a single readable expression.
trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn resolve_against_disk(
    raw: &str,
    cwd: Option<&Path>,
    repo_root: Option<&Path>,
    normalized: String,
) -> String {
    let resolved = super::explore_file::resolve_explore_input(raw, cwd, repo_root);
    // `resolve_explore_input` only returns a shorter, meaningful value
    // when the input exists on disk; otherwise it echoes the normalized
    // form. Accept whichever is the canonical relative path. An absolute
    // path may be the root itself, which is the empty one (issue #255).
    let is_meaningful = !resolved.is_empty() || Path::new(raw).is_absolute();
    if resolved.len() < raw.len() && is_meaningful {
        resolved
    } else {
        normalized
    }
}

/// Whether `candidate` (a normalized repo-relative path) matches the
/// normalized `prefix` under directory-boundary semantics.
///
/// An empty prefix (or `.`, or `/`) matches everything. A plain directory
/// prefix must match on a `/` boundary: `src/api` matches `src/api/users.ts`
/// and the bare `src/api` itself, but not `src/api-notes.md`. A prefix
/// containing `*` or `?` is treated as a glob ([`glob_match`]).
pub fn path_matches(prefix: &str, candidate: &str) -> bool {
    let p = prefix.trim_matches('/');
    if p.is_empty() || p == "." {
        return true;
    }
    if p.contains('*') || p.contains('?') {
        return glob_match(p, candidate);
    }
    candidate == p || candidate.starts_with(&format!("{p}/"))
}

/// Minimal deterministic glob matcher over `/`-separated paths.
///
/// Pattern language:
/// - `?` — exactly one character, never `/`
/// - `*` — any run of characters except `/` (segment-local)
/// - `**` — a full path segment that matches any number of segments
///   (including zero): `src/**/*.rs`
///
/// Case-sensitive on all platforms. Segment-wise, so `*` can never cross
/// a path edge.
pub fn glob_match(pattern: &str, candidate: &str) -> bool {
    let p_segs: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let c_segs: Vec<&str> = candidate.split('/').filter(|s| !s.is_empty()).collect();
    segments_match(&p_segs, &c_segs)
}

/// Segment-wise matcher in one pass per pattern segment: `reachable[j]`
/// tells whether the pattern segments seen so far match the first `j`
/// candidate segments. O(pattern × candidate) whatever the number of `**`;
/// backtracking over every skip of every `**` was exponential (issue #63).
fn segments_match(p: &[&str], c: &[&str]) -> bool {
    let mut reachable = vec![false; c.len() + 1];
    reachable[0] = true;
    for &seg in p {
        if seg == "**" {
            // Zero or more segments: every position from the first reachable one.
            if let Some(first) = reachable.iter().position(|&r| r) {
                reachable[first..].fill(true);
            }
        } else {
            // Backwards, so `reachable[j - 1]` still holds the previous step.
            for j in (1..=c.len()).rev() {
                reachable[j] = reachable[j - 1] && segment_match(seg, c[j - 1]);
            }
            reachable[0] = false;
        }
    }
    reachable[c.len()]
}

/// One `/`-free segment: `*` wildcard runs and `?` single non-`/` chars.
fn segment_match(pattern: &str, segment: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = segment.chars().collect();
    // Classic two-slot wildcard match (backtracking on the last `*`).
    let (mut pi, mut si) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star = Some((pi, si));
                    pi += 1;
                    continue;
                }
                '?' => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                ch if ch == s[si] => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((re_pi, advanced_si)) => {
                pi = re_pi + 1;
                si = advanced_si + 1;
                star = Some((re_pi, advanced_si + 1));
            }
            None => return false,
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Format the JSON listing as a deterministic Markdown table; shared by
/// the MCP tool and the CLI.
pub fn format_list_files_markdown(files: &serde_json::Value) -> String {
    let rows = files
        .get("files")
        .or_else(|| files.as_array().map(|_| files))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if rows.is_empty() {
        return "No indexed files matched the given path.".to_string();
    }
    // A single repository is named once, not on every row (issue #175).
    let sole_repo = super::sole_repository(rows);
    let mut out = match sole_repo {
        Some(repo) => format!("Files (repo: {repo}):\n\n| File | Entities |\n|---|---:|\n"),
        None => String::from("| Repository | File | Entities |\n|---|---|---:|\n"),
    };
    for row in rows {
        let cell = |name: &str| {
            let text = row.get(name).and_then(|v| v.as_str());
            super::table_cell(text.unwrap_or("?"))
        };
        let (repo, file) = (cell("repo_name"), cell("file_path"));
        let count = row
            .get("entity_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        match sole_repo {
            Some(_) => out.push_str(&format!("| {file} | {count} |\n")),
            None => out.push_str(&format!("| {repo} | {file} | {count} |\n")),
        }
    }
    let is_truncated = files
        .get("truncated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if is_truncated {
        let shown = rows.len();
        let exact = files
            .get("total_matches")
            .and_then(serde_json::Value::as_u64)
            .filter(|_| {
                !files
                    .get("total_is_lower_bound")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true)
            });
        match exact {
            Some(total) => out.push_str(&format!(
                "\nShowing first {shown} of {total} files (truncated) — narrow the pattern."
            )),
            None => out.push_str(&format!(
                "\nShowing first {shown} of more than {shown} files (truncated) — narrow the pattern."
            )),
        }
    }
    out
}

/// Format the JSON listing for the requested CLI output format, shared
/// with the MCP tool's markdown rendering.
pub fn format_files_output(
    result: &serde_json::Value,
    output: crate::config::OutputFormat,
) -> String {
    super::format_json_or_markdown(result, output, format_list_files_markdown)
}

/// Outcome of a paged scan over the graph's file listing.
struct ScanOutcome {
    /// Rows that passed [`path_matches`], in graph order.
    rows: Vec<serde_json::Value>,
    /// `true` when the source ran out of rows, which makes `rows.len()`
    /// the exact pre-truncation match total. `false` when the scan
    /// stopped early — at the match cap or at [`MAX_SCAN_PAGES`] — which
    /// makes `rows.len()` a lower bound only.
    exhausted: bool,
}

/// Parameters for [`scan_matching_files`].
struct ScanParams<'a> {
    query_prefix: &'a str,
    filter: &'a str,
    repo_names: &'a [String],
    page_size: usize,
    stop_after: usize,
}

/// Page the graph's file listing, applying [`path_matches`] per page so a
/// literal `STARTS WITH` over-match (`src/api` → `src/api-notes.md`) can
/// never consume the output window and hide valid files behind it.
///
/// Stops on the first of: the source running out of rows (`exhausted`),
/// `stop_after` valid matches collected, or [`MAX_SCAN_PAGES`] pages read.
async fn scan_matching_files<F, Fut>(fetch_page: F, params: ScanParams<'_>) -> Result<ScanOutcome>
where
    F: Fn(String, Vec<String>, usize, usize) -> Fut,
    Fut: Future<Output = Result<serde_json::Value>>,
{
    let mut rows: Vec<serde_json::Value> = Vec::new();
    let mut skip = 0usize;
    let mut exhausted = false;

    for _ in 0..MAX_SCAN_PAGES {
        let page = fetch_page(
            params.query_prefix.to_string(),
            params.repo_names.to_vec(),
            skip,
            params.page_size,
        )
        .await?;
        let page_arr = page.as_array().cloned().unwrap_or_default();
        let fetched_len = page_arr.len();
        rows.extend(page_arr.into_iter().filter(|row| {
            let candidate = row.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            path_matches(params.filter, candidate)
        }));

        if fetched_len < params.page_size {
            exhausted = true;
            break;
        }
        if rows.len() >= params.stop_after {
            rows.truncate(params.stop_after);
            break;
        }
        skip += params.page_size;
    }

    Ok(ScanOutcome { rows, exhausted })
}

/// Every file of `repo_names` (empty = all) under the normalized `path`, a
/// directory prefix or a glob ([`path_matches`]).
pub(crate) async fn files_matching(
    path: &str,
    repo_names: &[String],
    graph_db: &GraphDb,
) -> Result<Vec<String>> {
    let fetch_page = |prefix: String, repo_names: Vec<String>, skip, limit| async move {
        graph_db.list_files(&prefix, &repo_names, skip, limit).await
    };
    let scan = scan_matching_files(
        &fetch_page,
        ScanParams {
            query_prefix: literal_prefix(path),
            filter: path,
            repo_names,
            page_size: MAX_FILES,
            stop_after: usize::MAX,
        },
    )
    .await?;
    let files: BTreeSet<String> = scan
        .rows
        .iter()
        .filter_map(|row| row.get("file_path")?.as_str())
        .map(str::to_string)
        .collect();
    Ok(files.into_iter().collect())
}

/// What the files [`path_matches`] accepts for the normalized `path` start
/// with: a glob constrains nothing before the graph is read, and neither does
/// the root (issue #255).
fn literal_prefix(path: &str) -> &str {
    let prefix = path.trim_matches('/');
    if prefix == "." || prefix.contains(['*', '?']) {
        ""
    } else {
        prefix
    }
}

/// Run the file listing shared by `knot files` and the `list_files` MCP
/// tool. Returns `{"files": [...], "truncated": bool}` or `null` when
/// nothing matched.
pub async fn run_list_files(
    path: Option<&str>,
    repo: &RepoScope,
    graph_db: &Arc<GraphDb>,
) -> Result<serde_json::Value> {
    run_list_files_with_fetcher(path, repo, |prefix, repo_names, skip, limit| async move {
        graph_db.list_files(&prefix, &repo_names, skip, limit).await
    })
    .await
}

async fn run_list_files_with_fetcher<F, Fut>(
    path: Option<&str>,
    repo: &RepoScope,
    fetch_page: F,
) -> Result<serde_json::Value>
where
    F: Fn(String, Vec<String>, usize, usize) -> Fut,
    Fut: Future<Output = Result<serde_json::Value>>,
{
    let cwd = std::env::current_dir().ok();
    let repo_root = std::env::var("KNOT_REPO_PATH").ok().map(PathBuf::from);
    let normalized = path
        .filter(|p| !p.trim().is_empty())
        .map(|p| normalize_list_path(p, cwd.as_deref(), repo_root.as_deref()))
        .unwrap_or_default();
    let repo_names = repo.filter_names();

    let scan = scan_matching_files(
        &fetch_page,
        ScanParams {
            query_prefix: literal_prefix(&normalized),
            filter: &normalized,
            repo_names: &repo_names,
            page_size: MAX_FILES,
            stop_after: MAX_FILES + 1,
        },
    )
    .await?;

    if scan.rows.is_empty() {
        return Ok(serde_json::Value::Null);
    }

    let total_matches = scan.rows.len();
    let is_truncated = total_matches > MAX_FILES || !scan.exhausted;
    let mut final_files = scan.rows;
    final_files.truncate(MAX_FILES);

    Ok(json!({
        "files": final_files,
        "truncated": is_truncated,
        "total_matches": total_matches,
        "total_is_lower_bound": !scan.exhausted,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- normalize_list_path ---

    #[test]
    fn normalize_list_path_posix() {
        assert_eq!(normalize_list_path("src/api", None, None), "src/api");
        assert_eq!(normalize_list_path("./src/api", None, None), "src/api");
        assert_eq!(normalize_list_path(r"src\api", None, None), "src/api");
        assert_eq!(normalize_list_path("", None, None), "");
    }

    #[test]
    fn normalize_list_path_strips_local_root() {
        let root = Path::new("/home/dev/repo");
        assert_eq!(
            normalize_list_path("/home/dev/repo/src/api", Some(root), Some(root)),
            "src/api"
        );
    }

    /// Issue #255: an absolute path may be the root itself, which restricts
    /// nothing.
    #[test]
    fn normalize_list_path_of_the_root_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        for input in [root.to_string(), format!("{root}/"), format!("{root}/.")] {
            assert_eq!(normalize_list_path(&input, Some(dir.path()), None), "");
        }
        // A relative one is from the root, whatever it names from elsewhere.
        let package = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = package.join("src");
        assert_eq!(
            normalize_list_path("src", Some(package), Some(&root)),
            "src"
        );
        // The current directory is not the root when that is elsewhere (issue
        // #266).
        let tests = package.join("tests");
        let input = tests.to_str().unwrap();
        let normalized = normalize_list_path(input, Some(&tests), Some(&root));
        assert!(!path_matches(&normalized, "main.rs"), "{normalized}");
        assert_eq!(normalize_list_path(input, Some(&tests), None), "");
    }

    /// Issue #255: the files read from the graph are those the filter accepts.
    #[test]
    fn literal_prefix_agrees_with_path_matches() {
        for path in ["", ".", "/", "*.rs", "src/**"] {
            assert_eq!(literal_prefix(path), "", "{path}");
        }
        for path in ["src/api", "/src/api", "src/api/"] {
            assert!(path_matches(path, "src/api/users.ts"), "{path}");
            assert_eq!(literal_prefix(path), "src/api", "{path}");
        }
    }

    // --- path_matches ---

    #[test]
    fn empty_prefix_matches_everything() {
        assert!(path_matches("", "src/main.rs"));
        assert!(path_matches(".", "Cargo.toml"));
    }

    #[test]
    fn boundary_prefix_respects_directory_edges() {
        assert!(path_matches("src/api", "src/api/users.ts"));
        assert!(path_matches("src/api", "src/api"));
        assert!(!path_matches("src/api", "src/api-notes.md"));
        assert!(!path_matches("src/api", "src/hooks/useThing.ts"));
    }

    // --- glob_match ---

    #[test]
    fn glob_star_is_segment_local() {
        assert!(glob_match("src/*.rs", "src/main.rs"));
        assert!(!glob_match("src/*.rs", "src/cli/main.rs"));
        assert!(glob_match("*/tests/*.ts", "hooks/tests/a.ts"));
    }

    #[test]
    fn glob_double_star_crosses_segments() {
        assert!(glob_match("src/**", "src/api/v1/users.ts"));
        assert!(glob_match("src/**/*.rs", "src/cli_tools/x/tests/a.rs"));
        // Zero segments also match.
        assert!(glob_match("src/**", "src"));
    }

    #[test]
    fn glob_question_mark_is_single_non_slash() {
        assert!(glob_match("a?.rs", "ab.rs"));
        assert!(!glob_match("a?.rs", "abc.rs"));
    }

    #[test]
    fn glob_double_star_combinations() {
        assert!(glob_match("**", ""));
        assert!(glob_match("**/a.rs", "a.rs"));
        assert!(glob_match("**/**/a.rs", "x/y/a.rs"));
        assert!(glob_match("src/**/tests/**/*.rs", "src/a/tests/b/c.rs"));
        assert!(glob_match("src/**/tests/**/*.rs", "src/tests/c.rs"));
        assert!(!glob_match("src/**/tests/**/*.rs", "src/a/c.rs"));
        assert!(!glob_match("**/a.rs", "a.rs/b"));
        assert!(!glob_match("src/*", "src"));
        assert!(!glob_match("a/b", "a"));
    }

    /// Issue #63: many `**` against a deep path answer at once (the
    /// backtracking matcher took minutes from about ten `**` on).
    #[test]
    fn glob_many_double_stars_against_a_deep_path() {
        let deep = format!("{}deep.py", "d/".repeat(30));
        let many = format!("{}nomatch.py", "**/".repeat(24));
        assert!(!glob_match(&many, &deep));
        assert!(glob_match(&format!("{}deep.py", "**/".repeat(24)), &deep));
    }

    // --- format ---

    #[test]
    fn markdown_table_lists_repo_file_count() {
        let files = json!({
            "files": [
                {"repo_name": "r", "file_path": "src/a.rs", "entity_count": 3},
                {"repo_name": "r", "file_path": "src/b.rs", "entity_count": 1},
            ],
            "truncated": false,
        });
        let md = format_list_files_markdown(&files);
        assert_eq!(
            md,
            "Files (repo: r):\n\n| File | Entities |\n|---|---:|\n| src/a.rs | 3 |\n| src/b.rs | 1 |\n"
        );
        assert!(!md.contains("(truncated)"));
    }

    /// Issue #175: files of several repositories keep the column.
    /// Issue #248: a `|` in a path or in a repository name ends no cell.
    #[test]
    fn markdown_table_escapes_pipes() {
        let row = |repo: &str| json!({"repo_name": repo, "file_path": "a|b.py", "entity_count": 1});
        let one = format_list_files_markdown(&json!([row("x|y")]));
        assert!(one.contains("\n| a\\|b.py | 1 |\n"), "{one}");
        let two = format_list_files_markdown(&json!([row("x|y"), row("z")]));
        assert!(two.contains("\n| x\\|y | a\\|b.py | 1 |\n"), "{two}");
    }

    #[test]
    fn markdown_table_names_each_repository_of_a_multi_repo_scope() {
        let files = json!({
            "files": [
                {"repo_name": "a", "file_path": "src/a.rs", "entity_count": 3},
                {"repo_name": "b", "file_path": "src/b.rs", "entity_count": 1},
            ],
            "truncated": false,
        });
        let md = format_list_files_markdown(&files);
        assert!(md.starts_with("| Repository | File | Entities |"));
        assert!(md.contains("| a | src/a.rs | 3 |"));
        assert!(md.contains("| b | src/b.rs | 1 |"));
    }

    #[test]
    fn markdown_table_renders_exact_truncated_notice() {
        let files = json!({
            "files": [
                {"repo_name": "r", "file_path": "src/a.rs", "entity_count": 3},
                {"repo_name": "r", "file_path": "src/b.rs", "entity_count": 1},
            ],
            "truncated": true,
            "total_matches": 3471,
            "total_is_lower_bound": false,
        });
        let md = format_list_files_markdown(&files);
        assert!(md.contains("| File | Entities |"));
        assert!(md.contains("| src/a.rs | 3 |"));
        assert!(md.contains("| src/b.rs | 1 |"));
        assert!(md.contains("Showing first 2 of 3471 files (truncated) — narrow the pattern."));
    }

    #[test]
    fn markdown_table_renders_lower_bound_notice() {
        let files = json!({
            "files": [
                {"repo_name": "r", "file_path": "src/a.rs", "entity_count": 3},
                {"repo_name": "r", "file_path": "src/b.rs", "entity_count": 1},
            ],
            "truncated": true,
            "total_matches": 2,
            "total_is_lower_bound": true,
        });
        let md = format_list_files_markdown(&files);
        assert!(
            md.contains("Showing first 2 of more than 2 files (truncated) — narrow the pattern.")
        );
        assert!(!md.contains("of at least 3"));
    }

    #[test]
    fn markdown_empty_list_hits_the_no_match_message() {
        let md = format_list_files_markdown(&json!([]));
        assert!(md.contains("No indexed files matched"));
    }

    #[tokio::test]
    async fn plain_prefix_behind_many_non_matching_siblings_pages_and_returns_matches() {
        let mut mock_files = Vec::new();
        for i in 0..2400 {
            mock_files.push(json!({
                "repo_name": "repo",
                "file_path": format!("src/api-notes/f{i}.md"),
                "entity_count": 1,
            }));
        }
        for i in 0..5 {
            mock_files.push(json!({
                "repo_name": "repo",
                "file_path": format!("src/api/users{i}.ts"),
                "entity_count": 2,
            }));
        }

        let repo_scope = RepoScope::All;

        let res = run_list_files_with_fetcher(
            Some("src/api"),
            &repo_scope,
            |prefix, _repo_names, skip, limit| {
                let mock_files = mock_files.clone();
                async move {
                    let filtered: Vec<serde_json::Value> = mock_files
                        .into_iter()
                        .filter(|f| {
                            let path = f.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                            path.starts_with(&prefix)
                        })
                        .skip(skip)
                        .take(limit)
                        .collect();
                    Ok(json!(filtered))
                }
            },
        )
        .await
        .unwrap();

        let files = res.get("files").and_then(|v| v.as_array()).unwrap();
        assert_eq!(files.len(), 5);
        for f in files {
            let path = f.get("file_path").and_then(|v| v.as_str()).unwrap();
            assert!(path.starts_with("src/api/"));
        }
        assert_eq!(res.get("truncated").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(res.get("total_matches").and_then(|v| v.as_u64()), Some(5));
        assert_eq!(
            res.get("total_is_lower_bound").and_then(|v| v.as_bool()),
            Some(false)
        );
    }

    #[tokio::test]
    async fn plain_prefix_with_unfiltered_overflow_but_filtered_under_cap_reports_not_truncated() {
        let mut mock_files = Vec::new();
        for i in 0..3000 {
            mock_files.push(json!({
                "repo_name": "repo",
                "file_path": format!("src/api-notes/f{i}.md"),
                "entity_count": 1,
            }));
        }
        for i in 0..10 {
            mock_files.push(json!({
                "repo_name": "repo",
                "file_path": format!("src/api/x{i}.ts"),
                "entity_count": 2,
            }));
        }

        let repo_scope = RepoScope::All;

        let res = run_list_files_with_fetcher(
            Some("src/api"),
            &repo_scope,
            |prefix, _repo_names, skip, limit| {
                let mock_files = mock_files.clone();
                async move {
                    let filtered: Vec<serde_json::Value> = mock_files
                        .into_iter()
                        .filter(|f| {
                            let path = f.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                            path.starts_with(&prefix)
                        })
                        .skip(skip)
                        .take(limit)
                        .collect();
                    Ok(json!(filtered))
                }
            },
        )
        .await
        .unwrap();

        let files = res.get("files").and_then(|v| v.as_array()).unwrap();
        assert_eq!(files.len(), 10);
        assert_eq!(res.get("truncated").and_then(|v| v.as_bool()), Some(false));
    }

    #[tokio::test]
    async fn pager_terminates_at_max_scan_pages_when_fetcher_ignores_skip() {
        use std::time::Duration;

        let repo_scope = RepoScope::All;

        let res = tokio::time::timeout(
            Duration::from_secs(5),
            run_list_files_with_fetcher(
                Some("auto/**"),
                &repo_scope,
                |_prefix, _repo_names, _skip, _limit| async move {
                    let mut page = Vec::new();
                    page.push(json!({
                        "repo_name": "repo",
                        "file_path": "auto/keep.java",
                        "entity_count": 1,
                    }));
                    for i in 0..1999 {
                        page.push(json!({
                            "repo_name": "repo",
                            "file_path": format!("other/f{i}.java"),
                            "entity_count": 1,
                        }));
                    }
                    Ok(json!(page))
                },
            ),
        )
        .await
        .expect("listing timed out — pager did not terminate")
        .unwrap();

        let files = res.get("files").and_then(|v| v.as_array()).unwrap();
        assert_eq!(files.len(), MAX_SCAN_PAGES);
        assert_eq!(res.get("truncated").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            res.get("total_matches").and_then(|v| v.as_u64()),
            Some(MAX_SCAN_PAGES as u64)
        );
        assert_eq!(
            res.get("total_is_lower_bound").and_then(|v| v.as_bool()),
            Some(true)
        );
    }

    #[tokio::test]
    async fn glob_pages_entire_graph_scope_without_dropping_matches() {
        // Create 2500 mock files where only the last 10 match the glob pattern.
        let mut mock_files = Vec::new();
        for i in 0..2490 {
            mock_files.push(json!({
                "repo_name": "spring-ai",
                "file_path": format!("core/src/main/java/File{i}.java"),
                "entity_count": 1,
            }));
        }
        for i in 0..10 {
            mock_files.push(json!({
                "repo_name": "spring-ai",
                "file_path": format!("auto-configurations/src/main/java/Config{i}.java"),
                "entity_count": 2,
            }));
        }

        let repo_scope = RepoScope::All;

        let res = run_list_files_with_fetcher(
            Some("auto-configurations/**/*.java"),
            &repo_scope,
            |prefix, _repo_names, skip, limit| {
                let mock_files = mock_files.clone();
                async move {
                    let filtered: Vec<serde_json::Value> = mock_files
                        .into_iter()
                        .filter(|f| {
                            let path = f.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                            path.starts_with(&prefix)
                        })
                        .skip(skip)
                        .take(limit)
                        .collect();
                    Ok(json!(filtered))
                }
            },
        )
        .await
        .unwrap();

        let files = res.get("files").and_then(|v| v.as_array()).unwrap();
        assert_eq!(files.len(), 10);
        assert_eq!(res.get("truncated").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(res.get("total_matches").and_then(|v| v.as_u64()), Some(10));
        assert_eq!(
            res.get("total_is_lower_bound").and_then(|v| v.as_bool()),
            Some(false)
        );
    }
}
