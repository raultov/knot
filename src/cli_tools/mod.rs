//! Core CLI Tools Module
//!
//! Shared logic for CLI and MCP tools. These functions encapsulate
//! the business logic for searching, finding callers, and exploring files.
//! Both the CLI and MCP interfaces use these functions to avoid duplication.

pub mod deps;
pub mod endpoints;
pub mod explore_file;
pub mod find_callers;
pub mod formatters;
pub mod kinds;
pub mod list_files;
pub mod repos;
pub(crate) mod resolution;
pub mod search_hybrid_context;
pub mod subgraph;

pub use deps::{
    DEFAULT_MAX_DEPTH, DeclaredDependency, DeclaringConsumer, DepsDiagnostics, DepsDirection,
    MAX_DEPTH_CEILING, collect_deps_diagnostics, describe_deps, format_deps_output,
    format_deps_output_with_diagnostics, resolve_max_depth, run_deps,
};
pub use endpoints::{format_endpoints_output, format_list_endpoints_markdown, run_list_endpoints};
pub use explore_file::{format_file_entities, run_explore_file};
pub use find_callers::{
    CallersFormat, ReferenceOptions, format_reference_entry, format_references_result,
    format_references_result_with, run_find_callers, run_find_callers_with,
};
pub use list_files::{format_files_output, format_list_files_markdown, run_list_files};
pub use repos::{format_repos_output, run_list_repos};
pub use search_hybrid_context::{
    DEFAULT_MAX_RESULTS, MAX_RESULTS_CEILING, ResolvedLimit, SearchContext, SearchFilters,
    SearchOptions, resolve_max_results, run_search_hybrid_context, run_search_hybrid_context_with,
};
pub use subgraph::{DEFAULT_MAX_NODES, SubgraphQueryParams, run_get_subgraph};

// --- JSON helper functions shared across CLI formatters ---

/// Pretty JSON for `--output json`; the Markdown rendering otherwise (the
/// table and Markdown outputs of the listing commands are the same).
pub(crate) fn format_json_or_markdown(
    result: &serde_json::Value,
    output: crate::config::OutputFormat,
    markdown: fn(&serde_json::Value) -> String,
) -> String {
    match output {
        crate::config::OutputFormat::Json => {
            serde_json::to_string_pretty(result).unwrap_or_default()
        }
        crate::config::OutputFormat::Table | crate::config::OutputFormat::Markdown => {
            markdown(result)
        }
    }
}

/// The repository every row of a listing belongs to, when they all belong to
/// one: the listing then names it once instead of in a column on every row.
pub(crate) fn sole_repository(rows: &[serde_json::Value]) -> Option<&str> {
    let mut repos = rows
        .iter()
        .map(|row| row.get("repo_name").and_then(|v| v.as_str()).unwrap_or("?"));
    let first = repos.next()?;
    repos.all(|repo| repo == first).then_some(first)
}

/// Extract the `start_line` field from a JSON entity as a string, defaulting to `"-"`.
pub(crate) fn json_line_number(entity: &serde_json::Value) -> String {
    entity
        .get("start_line")
        .and_then(|v| v.as_i64())
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".to_string())
}

/// Resolve the target name for a reference entity.
///
/// Prefers `target_fqn` when available (qualified identifiers disambiguate
/// homonyms like `WidgetA::new` vs `WidgetB::new`), falling back to `target_name`
/// and finally to the provided `fallback`.
pub(crate) fn json_target_name(entity: &serde_json::Value, fallback: &str) -> String {
    entity
        .get("target_fqn")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            entity
                .get("target_name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| fallback.to_string())
}

/// Extract the entities array from a JSON result.
///
/// Handles both the wrapped form `{"entities": [...]}` and the plain array form `[...]`.
pub(crate) fn json_entities_array(result: &serde_json::Value) -> Vec<serde_json::Value> {
    if let Some(obj) = result.as_object() {
        obj.get("entities")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    } else if let Some(arr) = result.as_array() {
        arr.clone()
    } else {
        Vec::new()
    }
}

/// A signature on one line (`(\n    a: A,\n    b: B,\n)` → `(a: A, b: B)`),
/// or `None` when it carries nothing: empty or `()` (issue #50).
pub(crate) fn compact_signature(signature: &str) -> Option<String> {
    let mut compact = signature.split_whitespace().collect::<Vec<_>>().join(" ");
    for (from, to) in [("( ", "("), (" )", ")"), (",)", ")")] {
        compact = compact.replace(from, to);
    }
    (!compact.is_empty() && compact != "()").then_some(compact)
}

/// The first paragraph of `docstring` on one line, stopping at a blank line
/// or a tag line (`@param`, `@return`) (issue #50).
pub(crate) fn doc_summary(docstring: &str) -> String {
    let mut paragraph = String::new();
    for line in docstring.lines().map(str::trim) {
        if line.starts_with('@') || (line.is_empty() && !paragraph.is_empty()) {
            break;
        }
        if !line.is_empty() {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(line);
        }
    }
    paragraph
}

/// Append a signature line to `output` if the entity has a non-empty `signature` field.
pub(crate) fn append_signature_if_present(output: &mut String, entity: &serde_json::Value) {
    if let Some(signature) = entity
        .get("signature")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        output.push_str(&format!("  - Signature: `{}`\n", signature));
    }
}

/// Format a canonical file-line mention per §5.1 of
/// `docs/specs/relative_file_paths.md`.
///
/// Canonical rendering:
///   `src/pipeline/embed.rs  (repo: knot)`
///
/// When `repo_name` is unknown, the trailing `(repo: ...)` is omitted so the
/// output degrades gracefully. When `local_absolute` is provided (the
/// consumer knows its local checkout of that repo, e.g. `knot-mcp` via
/// `KNOT_REPO_PATH`), it is appended for direct opening.
///
/// This is the single shared renderer used by both the CLI and the MCP
/// tool answers — callers must NOT re-render file paths inline.
pub(crate) fn format_file_line(file_path: &str, repo_name: Option<&str>) -> String {
    match repo_name {
        Some(repo) if !repo.is_empty() => format!("`{}`  (repo: {})", file_path, repo),
        _ => format!("`{}`", file_path),
    }
}

/// `text` as the cell of a Markdown table holds it, in a code span too: a `|`
/// would end the cell (issue #248).
pub(crate) fn table_cell(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('|') {
        text.replace('|', "\\|").into()
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // --- json_line_number ---

    #[test]
    fn test_json_line_number_present() {
        let entity = json!({"start_line": 42});
        assert_eq!(json_line_number(&entity), "42");
    }

    #[test]
    fn test_json_line_number_missing() {
        let entity = json!({"name": "foo"});
        assert_eq!(json_line_number(&entity), "-");
    }

    #[test]
    fn test_json_line_number_zero() {
        let entity = json!({"start_line": 0});
        assert_eq!(json_line_number(&entity), "0");
    }

    // --- json_target_name ---

    #[test]
    fn test_json_target_name_prefers_fqn() {
        let entity = json!({"target_fqn": "crate::mod::Fn", "target_name": "Fn"});
        assert_eq!(json_target_name(&entity, "fallback"), "crate::mod::Fn");
    }

    #[test]
    fn test_json_target_name_falls_back_to_target_name() {
        let entity = json!({"target_name": "MyClass"});
        assert_eq!(json_target_name(&entity, "fallback"), "MyClass");
    }

    #[test]
    fn test_json_target_name_falls_back_to_fallback() {
        let entity = json!({});
        assert_eq!(
            json_target_name(&entity, "default_entity"),
            "default_entity"
        );
    }

    #[test]
    fn test_json_target_name_ignores_empty_fqn() {
        let entity = json!({"target_fqn": "", "target_name": "RealName"});
        assert_eq!(json_target_name(&entity, "fallback"), "RealName");
    }

    // --- json_entities_array ---

    #[test]
    fn test_json_entities_array_from_wrapped_object() {
        let result = json!({"entities": [{"name": "A"}, {"name": "B"}]});
        let arr = json_entities_array(&result);
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "A");
    }

    #[test]
    fn test_json_entities_array_from_plain_array() {
        let result = json!([{"name": "X"}, {"name": "Y"}]);
        let arr = json_entities_array(&result);
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[1]["name"], "Y");
    }

    #[test]
    fn test_json_entities_array_null_returns_empty() {
        let arr = json_entities_array(&serde_json::Value::Null);
        assert!(arr.is_empty());
    }

    #[test]
    fn test_json_entities_array_empty_object_returns_empty() {
        let arr = json_entities_array(&json!({"entities": []}));
        assert!(arr.is_empty());
    }

    // --- compact_signature / doc_summary (issue #50) ---

    #[test]
    fn test_compact_signature() {
        assert_eq!(
            compact_signature("(\n    a: A,\n    b: B,\n)").as_deref(),
            Some("(a: A, b: B)")
        );
        assert_eq!(
            compact_signature("public void f(int x)").as_deref(),
            Some("public void f(int x)")
        );
        assert_eq!(compact_signature("()"), None);
        assert_eq!(compact_signature(" \n "), None);
    }

    #[test]
    fn test_doc_summary_keeps_first_paragraph_without_tags() {
        assert_eq!(
            doc_summary("\n  First line\n  second line.\n\n  Next paragraph."),
            "First line second line."
        );
        assert_eq!(doc_summary("Does x.\n@return y"), "Does x.");
        assert_eq!(doc_summary("  \n "), "");
    }

    // --- append_signature_if_present ---

    #[test]
    fn test_append_signature_with_value() {
        let mut output = String::new();
        let entity = json!({"signature": "pub fn foo()"});
        append_signature_if_present(&mut output, &entity);
        assert!(output.contains("pub fn foo()"));
        assert!(output.contains("Signature"));
    }

    #[test]
    fn test_append_signature_missing_field() {
        let mut output = String::new();
        let entity = json!({"name": "foo"});
        append_signature_if_present(&mut output, &entity);
        assert!(output.is_empty());
    }

    #[test]
    fn test_append_signature_empty_string() {
        let mut output = String::new();
        let entity = json!({"signature": ""});
        append_signature_if_present(&mut output, &entity);
        assert!(output.is_empty());
    }

    #[test]
    fn test_append_signature_whitespace_only() {
        let mut output = String::new();
        let entity = json!({"signature": "   "});
        append_signature_if_present(&mut output, &entity);
        assert!(!output.is_empty()); // "   " is not empty, just whitespace
    }

    // --- format_file_line ---

    #[test]
    fn test_file_line_includes_repo_name() {
        let line = format_file_line("src/pipeline/embed.rs", Some("knot"));
        assert!(line.contains("src/pipeline/embed.rs"));
        assert!(line.contains("(repo: knot)"), "got {line}");
    }

    #[test]
    fn test_file_line_without_repo_name_omits_annotation() {
        let line = format_file_line("src/lib.rs", None);
        assert_eq!(line, "`src/lib.rs`");
        assert!(!line.contains("repo:"));
    }

    #[test]
    fn test_file_line_with_empty_repo_name_omits_annotation() {
        let line = format_file_line("src/lib.rs", Some(""));
        assert_eq!(line, "`src/lib.rs`");
    }
}
