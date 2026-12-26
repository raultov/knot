//! Find References Tool
//!
//! Performs comprehensive reverse dependency lookup: given an entity name,
//! finds all other entities that reference it through any relationship type
//! (CALLS, EXTENDS, IMPLEMENTS, REFERENCES).
//!
//! **Key Capabilities:**
//! - **Dead Code Detection**: Identify truly unused methods/functions (zero incoming references)
//! - **Impact Analysis**: Understand "If I modify this class/interface, what breaks?"
//! - **Refactoring Safety**: Find all references before renaming or removing code
//! - **Inheritance Chain**: Discover all subclasses (EXTENDS) and implementers (IMPLEMENTS)
//! - **Type Usage**: Track all type annotations and usages (REFERENCES)
//! - **Call Graph Traversal**: Explore the full dependency chain of a method
//! - **Multi-language Support**: Works with every language knot indexes

use rust_mcp_sdk::macros::{JsonSchema, mcp_tool};
use rust_mcp_sdk::schema::*;

use crate::mcp_handler::KnotMcpHandler;
use crate::mcp_tools::repo_scope_from_args;

/// Input contract for `find_callers`.
///
/// The `#[mcp_tool]` macro derives `FindCallersTool::tool()` from this
/// declaration, so the JSON Schema advertised over MCP stays in lockstep with
/// the fields documented here.
#[mcp_tool(
    name = "find_callers",
    title = "Find callers (reverse dependencies)",
    description = "Read-only reverse dependency lookup. Use this to find all code that references, calls, extends, or implements a specific entity. \
                   Answers 'who uses this code?' by querying the graph database. Differs from search tools by providing exact dependency tracking. \
                   \n\nUsage: Use for impact analysis before refactoring or to detect dead code. Do NOT use this for semantic feature discovery—use 'search_hybrid_context' instead. \
                    \n\nMatching is precedence-based: exact FQN (containing '.' or '::') → FQN suffix (`Type.member`) → exact name → signature prefix (`accept(List`) → name prefix (queries under 4 characters) → fuzzy substring (queries of 4+ characters). A trailing parameter list of types addresses one overload: 'Foo.bar(int, int)' resolves 'Foo.bar' through the tiers above and keeps only the overloads whose declared parameter types match (simple type names; generic arguments compared only when written; 'name: Type' accepted); when none matches, the response lists the declared overloads. Overloads sharing an FQN are labelled by their parameter list in the target list and '### Target:' headers. \
                    The first tier that matches wins, so an exact name never returns fuzzy noise. Queries shorter than 4 characters resolve by anchored name prefix instead of substring, avoiding substring noise on short strings. Pass a qualified name (`Namespace.Type.Member`) to disambiguate homonyms. \
                    Responses state which tier matched and flag fuzzy results explicitly. \
                    When no entity in scope has the name, it is looked up in the repositories those of the scope depend on, and only the references made from the scope are listed. \
                   \n\nBehaviour & Return: Read-only graph traversal with no side effects. Returns Markdown grouped by relationship type (Calls, Extends, Implements, References, Overridden by, Overrides, Dispatched calls) with exact file paths and line numbers. \
                   When every reference and target belongs to one repository, the 'Found N reference(s)' line names it once as `(repo: name)`; otherwise each caller entry and each resolved target states its repository, so rows are attributable when multiple repositories are in scope. \
                   For JVM code (Java/Kotlin/Groovy) and C#, 'Overridden by' lists method implementations/overrides in subtypes and 'Overrides' lists the supertype methods a method implements/overrides. \
                   'Dispatched calls' lists callers bound to an override or to a supertype method of the target (dynamic dispatch), each under the method it is statically bound to, so an interface method called only through its implementation is never reported as unused. \
                   When the query resolves to more than one entity with that name (homonyms, e.g., 'find_nearest_entity_by_line' in orphans.rs vs rust.rs), results are grouped by target entity showing which specific target each caller references — even when only one of the homonyms has callers. \
                     Each caller entry is one line: name, kind, file_path:line_number and, when it is not empty, its signature. When multiple targets exist, each group shows the target's location and signature. References made from test code (test files, Rust #[cfg(test)]) are included in every count but listed only with include_tests=true; each group then ends with '+N in tests'. A file's `<module>` row (its import) is folded into the other rows of that file. \
                     \n\nEntity-kind scope: target resolution is code-only by default — documentation, configuration, build-system and Kubernetes/Helm metadata (markdown_section, config_property, build_dependency, cargo_package, project_identity, k8s_*, helm_*, …) can never be presented as resolved targets. \
                     When the filter removed matches, the response says so ('Non-code matches hidden — N entities …'), never silently. \
                     Pass kinds='all' (or '*') to disable the filter, or a comma-separated allow-list of exact kinds/aliases ('callable', 'config', 'docs', 'rust_function', 'build_dependency', …) to scope resolution explicitly. \
                     The response's resolution.kind_filter field states which scope applied ('code_default', 'any', 'explicit'). \
                     \n\nRelationship coverage: the buckets cover every edge type the pipeline produces — Calls, Extends, Implements, References, Macro calls (MACRO_CALLS), DOM references (JS → HTML id), CSS class usage (JS → CSS class), script/stylesheet imports, the VCL edges (uses backend/probe/acl, includes, imports vmod, declared-unused) and HTTP routes (ROUTES_TO: the endpoint serving a handler) — plus Overridden by / Overrides / Dispatched calls, and 'HTTP callers (heuristic: client call → endpoint)': the HTTP client calls (OpenFeign, MicroProfile REST Client, Spring @HttpExchange, RestTemplate, WebClient, RestClient; test code excluded) of any indexed repository linked to the target endpoint or handler by HTTP_CALLS — matched by verb, path, service name and context path, never linked when several endpoints match equally well. \
                     \n\nTruncation & completeness: the queried name is first resolved to concrete targets (capped at 25 by default). \
                    When more targets match than fit the cap, the response states 'Truncated — N targets matched; showing the first M by FQN' and \
                    'Counts below are partial — they cover only the M of N targets shown', so bucket counts are never mistaken for the complete impact set. \
                    Raise 'max_targets' (up to 500) to retrieve more targets when the notice reports truncation. \
                    \n\nParameter guidance: 'entity_name' supports exact names or signature fragments (e.g., 'handleRequest' or 'handle(Request'). Include 'repo_name' to filter results to the specific codebase being analyzed. \
                   \n\nSupports Java, Kotlin, C#, Rust, TypeScript/JavaScript, Python, C/C++, Objective-C and Groovy codebases.",
    read_only_hint = true,
    destructive_hint = false,
    idempotent_hint = true,
    open_world_hint = false
)]
#[derive(JsonSchema)]
pub struct FindCallersTool {
    #[json_schema(
        description = "The name of the function, method, or class to find callers for",
        min_length = 1,
        max_length = 255
    )]
    pub entity_name: String,
    #[json_schema(
        description = "Optional but HIGHLY RECOMMENDED: repository scope. Accepts a single repository name (`'my-repo'`), a comma-separated list (`'repo-a,repo-b'`), an array of names (`[\"repo-a\", \"repo-b\"]`), or `'all'` (or `'*'`) to query every indexed repository. If you know the repository you are working on, include it in your FIRST query to avoid mixed results from other indexed projects. Omit to search across all repositories.",
        min_length = 1,
        max_length = 255
    )]
    pub repo_name: Option<String>,
    #[json_schema(
        description = "Maximum number of resolved targets to include (default: 25, max: 500). Raise this when the response reports a truncated target list and you need the complete impact set.",
        minimum = 1,
        maximum = 500,
        default = 25
    )]
    pub max_targets: Option<i64>,
    #[json_schema(
        description = "Optional entity-kind scope for target resolution. Omit for the default code-only scope (docs/config/build metadata are hidden from the target list and the response discloses them). Use 'all' (or '*') to disable filtering, or a comma-separated allow-list of exact kinds or aliases ('callable', 'class', 'config', 'docs', 'rust_function', 'build_dependency', ...).",
        min_length = 1,
        max_length = 1024
    )]
    pub kinds: Option<String>,
    #[json_schema(
        description = "List the references made from test code (test files, Rust #[cfg(test)]) instead of only counting them. Default false: counts always include them."
    )]
    pub include_tests: Option<bool>,
}

impl FindCallersTool {
    pub async fn handle(
        params: CallToolRequestParams,
        handler: &KnotMcpHandler,
    ) -> std::result::Result<CallToolResult, CallToolError> {
        use crate::cli_tools;

        let args = params
            .arguments
            .ok_or_else(|| CallToolError::from_message("Missing arguments".to_string()))?;

        let entity_name = args
            .get("entity_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CallToolError::from_message("Missing 'entity_name' parameter".to_string())
            })?;

        let repo = repo_scope_from_args(&args)?;

        let max_targets = parse_max_targets(&args);
        let kinds =
            crate::mcp_tools::text_arg(&args, "kinds").map_err(CallToolError::from_message)?;
        let format = cli_tools::CallersFormat {
            include_tests: args
                .get("include_tests")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        };

        // Check if in offline mode
        if handler.graph_db.is_none() {
            return Err(CallToolError::from_message(
                "Server running in offline mode - graph database not available".to_string(),
            ));
        }

        // Extract reference (must be done before await to avoid Send issues)
        let graph_db = handler
            .graph_db
            .as_ref()
            .ok_or_else(|| CallToolError::from_message("Graph DB not available".to_string()))?;

        // Call the shared CLI tool logic
        let json_result =
            cli_tools::run_find_callers(entity_name, &repo, graph_db, max_targets, kinds)
                .await
                .map_err(|e| CallToolError::from_message(format!("Find callers failed: {}", e)))?;

        let formatted = cli_tools::format_references_result_with(entity_name, &json_result, format);

        Ok(CallToolResult {
            content: vec![ContentBlock::TextContent(TextContent::new(
                formatted, None, None,
            ))],
            is_error: None,
            meta: None,
            structured_content: None,
        })
    }
}

/// `max_targets` from the call arguments: absent → `None` (the shared core
/// applies the default of 25), at least 1, an integral float or an integer
/// beyond `i64` taken as a request like any other (issue #130); the db
/// layer clamps to [`crate::db::graph::MAX_TARGETS_CEILING`].
fn parse_max_targets(args: &serde_json::Map<String, serde_json::Value>) -> Option<usize> {
    crate::mcp_tools::count_arg(args.get("max_targets")).map(|n| n.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_callers_tool_schema() {
        let tool = FindCallersTool::tool();
        assert_eq!(tool.name, "find_callers");

        let schema = tool.input_schema;
        assert!(schema.required.contains(&"entity_name".to_string()));

        let props = schema.properties.unwrap();
        assert!(props.contains_key("entity_name"));
        assert!(props.contains_key("repo_name"));
        // v1.10.0: opt-in full impact set.
        assert!(props.contains_key("max_targets"));
        // v1.9.6: optional entity-kind scope for target resolution.
        assert!(props.contains_key("kinds"));
        assert!(!schema.required.contains(&"kinds".to_string()));
    }

    #[test]
    fn test_find_callers_kinds_param_documents_default_scope() {
        let tool = FindCallersTool::tool();
        let props = tool.input_schema.properties.unwrap();
        let kinds_prop = props.get("kinds").unwrap();
        let desc = kinds_prop.get("description").unwrap().as_str().unwrap();
        assert!(desc.contains("code-only"), "got: {desc}");
        assert!(desc.contains("'all'"));
    }

    #[test]
    fn test_find_callers_description_documents_kind_scope_and_edge_coverage() {
        let tool = FindCallersTool::tool();
        let desc = tool.description.unwrap();
        assert!(desc.contains("Entity-kind scope"));
        assert!(desc.contains("code-only by default"));
        assert!(desc.contains("Non-code matches hidden"));
        assert!(desc.contains("Relationship coverage"));
        assert!(desc.contains("Macro calls"));
        assert!(desc.contains("DOM references"));
        assert!(desc.contains("CSS class usage"));
    }

    #[test]
    fn test_find_callers_max_targets_is_optional_with_defaults() {
        let tool = FindCallersTool::tool();
        let schema = tool.input_schema;
        // Optional parameter — omitting it keeps the 25-target default.
        assert!(!schema.required.contains(&"max_targets".to_string()));
        let props = schema.properties.unwrap();
        let max_prop = props.get("max_targets").unwrap();
        let desc = max_prop.get("description").unwrap().as_str().unwrap();
        assert_eq!(
            desc,
            "Maximum number of resolved targets to include (default: 25, max: 500). Raise this when the response reports a truncated target list and you need the complete impact set."
        );
        let maximum = max_prop.get("maximum").unwrap().as_i64().unwrap();
        // Drift guard: the advertised ceiling must equal the bound the DB
        // layer actually clamps against.
        assert_eq!(maximum, crate::db::graph::MAX_TARGETS_CEILING as i64);
    }

    #[test]
    fn test_find_callers_description_documents_truncation_contract() {
        let tool = FindCallersTool::tool();
        let desc = tool.description.unwrap();
        assert!(desc.contains("Truncation & completeness"));
        assert!(desc.contains("Counts below are partial"));
        assert!(desc.contains("Raise 'max_targets' (up to 500)"));
    }

    fn max_targets_of(args: serde_json::Value) -> Option<usize> {
        parse_max_targets(args.as_object().unwrap())
    }

    #[test]
    fn test_max_targets_defaults_to_none_when_absent() {
        // Absent parameter → None → the shared core applies
        // DEFAULT_MAX_TARGETS (25).
        assert_eq!(
            max_targets_of(serde_json::json!({"entity_name": "delete"})),
            None
        );
    }

    #[test]
    fn test_max_targets_zero_is_bounded_from_below() {
        // A bogus `max_targets: 0` must not disable the cap (0 would mean
        // "no targets at all"); clamped to >= 1 here and to the ceiling in
        // the db layer.
        let args = serde_json::json!({"entity_name": "delete", "max_targets": 0});
        assert_eq!(max_targets_of(args), Some(1));
    }

    /// Issue #130: `500.0` and an integer beyond `i64` used to fall back to
    /// the default of 25 targets.
    #[test]
    fn test_max_targets_reads_floats_and_huge_integers() {
        let args = serde_json::json!({"entity_name": "delete", "max_targets": 500.0});
        assert_eq!(max_targets_of(args), Some(500));
        let args = serde_json::json!({"entity_name": "delete", "max_targets": u64::MAX});
        assert_eq!(max_targets_of(args), Some(usize::MAX));
        let args = serde_json::json!({"entity_name": "delete", "max_targets": -3.0});
        assert_eq!(max_targets_of(args), Some(1));
    }

    #[test]
    fn test_find_callers_schema_repo_name_documents_scope() {
        let tool = FindCallersTool::tool();
        let props = tool.input_schema.properties.unwrap();
        let repo_prop = props.get("repo_name").unwrap();
        let desc = repo_prop.get("description").unwrap().as_str().unwrap();

        assert_eq!(
            desc,
            "Optional but HIGHLY RECOMMENDED: repository scope. Accepts a single repository name (`'my-repo'`), a comma-separated list (`'repo-a,repo-b'`), an array of names (`[\"repo-a\", \"repo-b\"]`), or `'all'` (or `'*'`) to query every indexed repository. If you know the repository you are working on, include it in your FIRST query to avoid mixed results from other indexed projects. Omit to search across all repositories."
        );
    }

    #[test]
    fn test_find_callers_description_documents_tier_ladder() {
        let tool = FindCallersTool::tool();
        let desc = tool.description.unwrap();
        assert!(desc.contains("Matching is precedence-based: exact FQN"));
        assert!(!desc.contains("CRITICAL: For common method names"));
    }
}
