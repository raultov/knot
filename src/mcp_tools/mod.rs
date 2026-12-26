//! MCP Tools module - implements all available tools for the knot MCP server.

pub mod explore_file;
pub mod find_callers;
pub mod list_endpoints;
pub mod list_files;
pub mod list_repo_dependencies;
pub mod list_repositories;
pub mod search_hybrid_context;

use crate::models::RepoScope;
use rust_mcp_sdk::schema::{Tool, schema_utils::CallToolError};

/// Extract the repository scope from tool-call arguments.
/// Accepts: absent/null → All · string (comma-separated, "all"/"*" sentinel) → parse
/// · array of strings → joined then parsed. Anything else, a value without any
/// name included, is an error, never a wider scope (issues #216, #249).
pub(crate) fn repo_scope_from_args(
    args: &serde_json::Map<String, serde_json::Value>,
) -> Result<RepoScope, CallToolError> {
    RepoScope::from_json(args.get("repo_name")).map_err(CallToolError::from_message)
}

/// The optional argument `name`, which the schema declares a string or null. A
/// value of another type is an error: a filter read as absent would answer for
/// everything while looking like a filtered answer (issue #250).
pub(crate) fn text_arg<'a>(
    args: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<Option<&'a str>, String> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(text)) => Ok(Some(text)),
        Some(received) => Err(format!("Invalid '{name}': {received}. Expected a string")),
    }
}

/// An argument the schema declares `integer`, read as the caller wrote it:
/// any JSON integer, `u64::MAX` included, or a float without a fractional
/// part (`1000.0` is an integer to JSON Schema). An out-of-range request is
/// then clamped with a notice like any other instead of being taken for an
/// absent one (issue #130). `None` when absent, `null` or not an integer.
pub(crate) fn integer_arg(value: Option<&serde_json::Value>) -> Option<i128> {
    let number = value?.as_number()?;
    if let Some(n) = number.as_i64() {
        return Some(n.into());
    }
    if let Some(n) = number.as_u64() {
        return Some(n.into());
    }
    // `as` saturates: 1e30 reads as i128::MAX.
    number
        .as_f64()
        .filter(|f| f.fract() == 0.0)
        .map(|f| f as i128)
}

/// An [`integer_arg`] as a count: negative → 0, beyond `usize` → `usize::MAX`.
pub(crate) fn count_arg(value: Option<&serde_json::Value>) -> Option<usize> {
    integer_arg(value).map(|n| usize::try_from(n.max(0)).unwrap_or(usize::MAX))
}

/// `tool` with its `repo_name` declared as a repository name or an array of
/// names, as [`repo_scope_from_args`] reads it: a client validating the
/// arguments against the schema would otherwise reject the array form
/// before it reaches the server (issue #131). The derive behind
/// `#[mcp_tool]` cannot express a union, so the property is rewritten here:
/// its length bounds apply to every name, and an optional `repo_name` stays
/// nullable.
pub(crate) fn with_repo_scope_schema(mut tool: Tool) -> Tool {
    let Some(property) = tool
        .input_schema
        .properties
        .as_mut()
        .and_then(|properties| properties.get_mut("repo_name"))
    else {
        return tool;
    };
    let nullable = property
        .get("type")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|types| types.iter().any(|t| t == "null"));
    let mut name = serde_json::Map::from_iter([("type".to_string(), "string".into())]);
    for bound in ["minLength", "maxLength"] {
        if let Some(value) = property.remove(bound) {
            name.insert(bound.to_string(), value);
        }
    }
    let mut forms = vec![
        serde_json::Value::Object(name.clone()),
        serde_json::json!({"type": "array", "items": name, "minItems": 1}),
    ];
    if nullable {
        forms.push(serde_json::json!({"type": "null"}));
    }
    property.remove("type");
    property.insert("anyOf".to_string(), forms.into());
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_tools::{
        explore_file::ExploreFileTool, find_callers::FindCallersTool, list_files::ListFilesTool,
        list_repo_dependencies::ListRepoDependenciesTool, list_repositories::ListRepositoriesTool,
        search_hybrid_context::SearchHybridContextTool,
    };

    #[test]
    fn repo_scope_from_args_absent_is_all() {
        let args = serde_json::Map::new();
        assert_eq!(repo_scope_from_args(&args).unwrap(), RepoScope::All);
    }

    #[test]
    fn repo_scope_from_args_string_all() {
        let mut args = serde_json::Map::new();
        args.insert("repo_name".to_string(), serde_json::json!("all"));
        assert_eq!(repo_scope_from_args(&args).unwrap(), RepoScope::All);
    }

    #[test]
    fn repo_scope_from_args_string_list() {
        let mut args = serde_json::Map::new();
        args.insert("repo_name".to_string(), serde_json::json!("a,b"));
        assert_eq!(
            repo_scope_from_args(&args).unwrap(),
            RepoScope::Many(vec!["a".to_string(), "b".to_string()])
        );
    }

    #[test]
    fn repo_scope_from_args_array() {
        let mut args = serde_json::Map::new();
        args.insert("repo_name".to_string(), serde_json::json!(["a", "b"]));
        assert_eq!(
            repo_scope_from_args(&args).unwrap(),
            RepoScope::Many(vec!["a".to_string(), "b".to_string()])
        );
    }

    /// Issue #250: a filter of another type is not an absent one.
    #[test]
    fn text_args_are_strings_or_null() {
        use serde_json::json;
        let read = |value: serde_json::Value| {
            let args = serde_json::Map::from_iter([("path".to_string(), value)]);
            text_arg(&args, "path").map(|text| text.map(str::to_string))
        };
        assert_eq!(text_arg(&serde_json::Map::new(), "path"), Ok(None));
        assert_eq!(read(json!(null)), Ok(None));
        assert_eq!(read(json!("api")), Ok(Some("api".to_string())));
        for value in [json!(["api"]), json!([]), json!(1), json!(true), json!({})] {
            let refused = read(value.clone()).expect_err("refused");
            assert_eq!(
                refused,
                format!("Invalid 'path': {value}. Expected a string")
            );
        }
    }

    /// Issue #130: integral floats and integers beyond `i64` are integers.
    #[test]
    fn integer_args_accept_integral_floats_and_huge_integers() {
        use serde_json::json;
        assert_eq!(integer_arg(Some(&json!(7))), Some(7));
        assert_eq!(integer_arg(Some(&json!(-7))), Some(-7));
        assert_eq!(integer_arg(Some(&json!(7.0))), Some(7));
        assert_eq!(integer_arg(Some(&json!(u64::MAX))), Some(u64::MAX.into()));
        assert_eq!(integer_arg(Some(&json!(1e40))), Some(i128::MAX));
        for not_an_integer in [json!(2.5), json!("5"), json!(true), json!(null)] {
            assert_eq!(integer_arg(Some(&not_an_integer)), None, "{not_an_integer}");
        }
        assert_eq!(integer_arg(None), None);
        assert_eq!(count_arg(Some(&json!(-5))), Some(0));
        assert_eq!(count_arg(Some(&json!(u64::MAX))), Some(usize::MAX));
        assert_eq!(count_arg(Some(&json!(1e40))), Some(usize::MAX));
    }

    #[test]
    fn repo_scope_from_args_null_is_all() {
        let mut args = serde_json::Map::new();
        args.insert("repo_name".to_string(), serde_json::Value::Null);
        assert_eq!(repo_scope_from_args(&args).unwrap(), RepoScope::All);
    }

    #[test]
    fn test_scope_descriptions_mention_all_and_lists() {
        let explore = ExploreFileTool::tool();
        let find_callers = FindCallersTool::tool();
        let search = SearchHybridContextTool::tool();

        let tools = [explore, find_callers, search];
        for tool in tools {
            let props = tool.input_schema.properties.unwrap();
            let repo_prop = props.get("repo_name").unwrap();
            let desc = repo_prop.get("description").unwrap().as_str().unwrap();

            assert!(
                desc.contains("'all'"),
                "tool {} repo_name description does not contain 'all': {}",
                tool.name,
                desc
            );
            assert!(
                desc.contains("comma-separated"),
                "tool {} repo_name description does not contain 'comma-separated': {}",
                tool.name,
                desc
            );
        }
    }

    /// Issue #131: every tool taking a repository scope advertises `repo_name`
    /// as a name, an array of names or null; `list_repo_dependencies` takes
    /// one required name.
    #[test]
    fn test_advertised_repo_name_accepts_a_name_or_an_array() {
        use serde_json::json;
        let name = json!({"type": "string", "minLength": 1, "maxLength": 255});
        let expected =
            json!([name, {"type": "array", "items": name, "minItems": 1}, {"type": "null"}]);
        let tools = crate::mcp_handler::KnotMcpHandler::tools();
        let mut scoped = Vec::new();
        for tool in &tools {
            let properties = tool.input_schema.properties.as_ref().unwrap();
            let Some(repo_name) = properties.get("repo_name") else {
                continue;
            };
            if tool.name == "list_repo_dependencies" {
                assert_eq!(repo_name.get("type"), Some(&json!("string")));
                continue;
            }
            scoped.push(tool.name.as_str());
            assert_eq!(repo_name.get("anyOf"), Some(&expected), "{}", tool.name);
            assert!(repo_name.get("type").is_none(), "{}", tool.name);
            let description = repo_name.get("description").unwrap().as_str().unwrap();
            assert!(
                description.contains(r#"an array of names (`["repo-a", "repo-b"]`)"#),
                "{}: {description}",
                tool.name
            );
        }
        assert_eq!(
            scoped,
            [
                "search_hybrid_context",
                "find_callers",
                "explore_file",
                "list_files",
                "list_endpoints"
            ]
        );
    }

    #[test]
    fn test_all_tools_have_valid_names() {
        let explore = ExploreFileTool::tool();
        let find_callers = FindCallersTool::tool();
        let search = SearchHybridContextTool::tool();
        let deps = ListRepoDependenciesTool::tool();
        let repos = ListRepositoriesTool::tool();
        let files = ListFilesTool::tool();

        assert_eq!(explore.name, "explore_file");
        assert_eq!(find_callers.name, "find_callers");
        assert_eq!(search.name, "search_hybrid_context");
        assert_eq!(deps.name, "list_repo_dependencies");
        assert_eq!(repos.name, "list_repositories");
        assert_eq!(files.name, "list_files");
    }

    #[test]
    fn test_all_tools_have_descriptions() {
        let explore = ExploreFileTool::tool();
        let find_callers = FindCallersTool::tool();
        let search = SearchHybridContextTool::tool();
        let deps = ListRepoDependenciesTool::tool();
        let repos = ListRepositoriesTool::tool();
        let files = ListFilesTool::tool();

        assert!(explore.description.is_some());
        assert!(find_callers.description.is_some());
        assert!(search.description.is_some());
        assert!(deps.description.is_some());
        assert!(repos.description.is_some());
        assert!(files.description.is_some());

        assert!(!explore.description.unwrap().is_empty());
        assert!(!find_callers.description.unwrap().is_empty());
        assert!(!search.description.unwrap().is_empty());
        assert!(!deps.description.unwrap().is_empty());
        assert!(!repos.description.unwrap().is_empty());
        assert!(!files.description.unwrap().is_empty());
    }

    /// Issue #251: what the descriptions say of the answers is what
    /// `cli_tools` renders.
    #[test]
    fn descriptions_tell_the_form_of_the_answers() {
        let description = |tool: Tool| tool.description.unwrap();
        let dependencies = description(ListRepoDependenciesTool::tool());
        assert!(!dependencies.contains("JSON"), "{dependencies}");
        assert!(dependencies.contains("Returns a Markdown tree"));
        for (tool, columns) in [
            (ListFilesTool::tool(), "columns: File, Entities,"),
            (
                list_endpoints::ListEndpointsTool::tool(),
                "columns: Method, Path, Handler, Location,",
            ),
        ] {
            let description = description(tool);
            assert!(description.contains(columns), "{description}");
            assert!(description.contains("the repositories in the answer are several"));
        }
    }

    #[test]
    fn test_all_tools_have_input_schema() {
        let explore = ExploreFileTool::tool();
        let find_callers = FindCallersTool::tool();
        let search = SearchHybridContextTool::tool();
        let deps = ListRepoDependenciesTool::tool();
        let repos = ListRepositoriesTool::tool();
        let files = ListFilesTool::tool();

        // All tools must have required parameters (except list_repositories
        // and list_files, whose parameters are all optional).
        assert!(!explore.input_schema.required.is_empty());
        assert!(!find_callers.input_schema.required.is_empty());
        assert!(!search.input_schema.required.is_empty());
        assert!(!deps.input_schema.required.is_empty());
        assert!(repos.input_schema.required.is_empty());
        assert!(files.input_schema.required.is_empty());

        // All tools must have properties defined
        assert!(explore.input_schema.properties.is_some());
        assert!(find_callers.input_schema.properties.is_some());
        assert!(search.input_schema.properties.is_some());
        assert!(deps.input_schema.properties.is_some());
        assert!(repos.input_schema.properties.is_some());
        assert!(files.input_schema.properties.is_some());
    }

    #[test]
    fn test_explore_file_schema_has_file_path() {
        let tool = ExploreFileTool::tool();
        let props = tool.input_schema.properties.unwrap();

        assert!(props.contains_key("file_path"));
        assert!(
            tool.input_schema
                .required
                .contains(&"file_path".to_string())
        );
    }

    #[test]
    fn test_find_callers_schema_has_entity_name() {
        let tool = FindCallersTool::tool();
        let props = tool.input_schema.properties.unwrap();

        assert!(props.contains_key("entity_name"));
        assert!(
            tool.input_schema
                .required
                .contains(&"entity_name".to_string())
        );
    }

    #[test]
    fn test_search_hybrid_context_schema_has_query() {
        let tool = SearchHybridContextTool::tool();
        let props = tool.input_schema.properties.unwrap();

        assert!(props.contains_key("query"));
        assert!(tool.input_schema.required.contains(&"query".to_string()));
    }

    #[test]
    fn test_all_tools_have_optional_repo_name() {
        let explore = ExploreFileTool::tool();
        let find_callers = FindCallersTool::tool();
        let search = SearchHybridContextTool::tool();

        // repo_name should be in properties for filtering
        let explore_props = explore.input_schema.properties.unwrap();
        let find_props = find_callers.input_schema.properties.unwrap();
        let search_props = search.input_schema.properties.unwrap();

        assert!(explore_props.contains_key("repo_name"));
        assert!(find_props.contains_key("repo_name"));
        assert!(search_props.contains_key("repo_name"));
    }

    #[test]
    fn test_list_repo_dependencies_schema_has_repo_name() {
        let tool = ListRepoDependenciesTool::tool();
        let props = tool.input_schema.properties.unwrap();

        assert!(props.contains_key("repo_name"));
        assert!(
            tool.input_schema
                .required
                .contains(&"repo_name".to_string())
        );
    }

    #[test]
    fn test_list_repositories_schema_has_optional_filter() {
        let tool = ListRepositoriesTool::tool();
        let props = tool.input_schema.properties.unwrap();

        assert!(props.contains_key("filter"));
        assert!(!tool.input_schema.required.contains(&"filter".to_string()));
    }
}
