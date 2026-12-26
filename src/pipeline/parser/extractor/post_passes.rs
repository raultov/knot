use crate::models::ParsedEntity;
use crate::pipeline::parser::http_endpoints;
use crate::pipeline::parser::languages::{javascript, kotlin, typescript};
use crate::pipeline::parser::orphans::{Covered, collect_orphaned_references, module_of};
use crate::pipeline::parser::settle::settle_references;
use tree_sitter::Node;

use super::FileContext;

pub(crate) fn run_post_passes(
    tree_root: Node<'_>,
    file: &FileContext<'_>,
    entities: &mut Vec<ParsedEntity>,
    covered: &Covered,
) {
    let FileContext {
        source: source_bytes,
        lang_name,
        file_path,
        repo_name,
        ..
    } = *file;
    // Must run AFTER entity dedup so existing_entities have correct line ranges.
    if lang_name == "kotlin" {
        let mut anon_entities = Vec::new();
        kotlin::extract_anonymous_object_implementations(
            tree_root,
            source_bytes,
            file_path,
            repo_name,
            entities,
            &mut anon_entities,
        );
        entities.extend(anon_entities);
    }

    // Third pass: capture orphaned reference intents (calls in top-level statements,
    // callbacks, etc. that were not captured by any named entity)
    if lang_name == "typescript"
        || lang_name == "java"
        || lang_name == "javascript"
        || lang_name == "kotlin"
        || lang_name == "python"
        || lang_name == "csharp"
        || lang_name == "c"
        || lang_name == "cpp"
    {
        collect_orphaned_references(tree_root, file, entities, covered);
    }

    // Fourth pass: extract HTML attributes from JSX elements (id, className)
    // This enables cross-language CSS/HTML search (e.g., "which components use class 'btn'?")
    if lang_name == "javascript" || lang_name == "typescript" {
        javascript::extract_jsx_html_attributes(
            tree_root,
            source_bytes,
            entities,
            file_path,
            repo_name,
        );
    }

    // Fifth pass: DOM element references and CSS class usages
    // (`getElementById`, `classList.add/…`, `className = '…'`). The query
    // captures fire on the string argument alone, so the per-match mechanism
    // cannot attach them; this post pass re-collects the call sites and
    // feeds the REFERENCES_DOM / USES_CSS_CLASS edges.
    if lang_name == "javascript" || lang_name == "typescript" {
        javascript::collect_dom_css_references(tree_root, file, entities);
    }

    // Sixth pass: what a module exports by default, `module.exports = X` or
    // `export default X`
    let default_export = match lang_name {
        "javascript" => javascript::scan_module_exports_target(tree_root, source_bytes)
            .or_else(|| typescript::scan_default_export_target(tree_root, source_bytes)),
        "typescript" => typescript::scan_default_export_target(tree_root, source_bytes),
        _ => None,
    };
    if let Some(target) = default_export {
        module_of(entities, lang_name, file_path, repo_name).default_export = Some(target);
    }

    // Those of Rust are collected later, and name what they are to.
    if lang_name != "rust" {
        settle_references(entities, &file.types, &file.lines);
    }

    add_http_endpoints(tree_root, source_bytes, lang_name, entities);
}

/// Last pass: HTTP endpoints of Java/Kotlin handler methods (issue #33)
/// and the HTTP calls of declarative client methods and imperative clients
/// (issue #46). They span a single line, so no earlier pass sees them.
fn add_http_endpoints(
    tree_root: Node<'_>,
    source_bytes: &[u8],
    lang_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    if !matches!(lang_name, "java" | "kotlin") {
        return;
    }
    let constants = http_endpoints::extract_string_constants(tree_root, source_bytes, lang_name);
    let endpoints = http_endpoints::extract_http_endpoints(entities, &constants);
    let client_calls = http_endpoints::extract_http_client_calls(entities, &constants);
    let imperative_calls = std::str::from_utf8(source_bytes)
        .map(|source| {
            http_endpoints::extract_imperative_calls(source, lang_name, entities, &constants)
        })
        .unwrap_or_default();
    entities.extend(endpoints);
    entities.extend(client_calls);
    entities.extend(imperative_calls);
}
