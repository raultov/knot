use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use anyhow::{Context, Result};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor};

use crate::models::{ImportScope, ParsedEntity};
use crate::pipeline::parser::context::{ClassContext, extract_class_contexts};
use crate::pipeline::parser::languages::{cpp, java, javascript, kotlin, typescript};
use crate::pipeline::parser::orphans::first_entity;
use crate::pipeline::parser::utils::*;

/// Deterministic richness of one match's captures: how much of an entity's
/// real content (signature, docstring, decorators, inline comments) the
/// match carried. Only used to order duplicate matches of the same identity
/// before `dedup_by`, so the richest copy survives.
fn entity_richness(e: &ParsedEntity) -> usize {
    usize::from(e.signature.is_some())
        + usize::from(e.docstring.is_some())
        + e.decorators.len()
        + e.inline_comments.len()
        + usize::from(!e.reference_intents.is_empty())
        + usize::from(!e.embed_text.is_empty())
}

/// Local names an ES module or CommonJS file imports, the modules it
/// imports them from, and the names a renaming import reads. Receiverless
/// call resolution uses these to keep unrelated modules isolated (issues
/// #48, #140) and to follow a renamed import (issue #149).
fn javascript_import_scope(
    root: Node<'_>,
    source: &[u8],
    entities: &[ParsedEntity],
) -> ImportScope {
    let mut module_sources: Vec<(String, String)> = Vec::new();
    let mut imported_names: Vec<(String, String)> = Vec::new();
    for (local_name, module_path, original_name, is_renamed) in
        typescript::scan_import_module_aliases(root, source)
    {
        if is_renamed && let Some(original_name) = original_name {
            imported_names.push((local_name.clone(), original_name));
        }
        module_sources.push((local_name, module_path));
    }
    for binding in javascript::collect_require_bindings(root, source) {
        if let Some(exported) = binding.exported {
            imported_names.push((binding.local.clone(), exported));
        }
        module_sources.push((binding.local, binding.module));
    }
    imported_names.retain(|(local_name, original_name)| local_name != original_name);
    imported_names.sort();
    imported_names.dedup();
    module_sources.extend(entities.iter().filter_map(|entity| {
        let module_path = entity.alias_module_path.as_ref()?;
        Some((entity.name.clone(), module_path.clone()))
    }));
    module_sources.sort();
    module_sources.dedup();
    let mut module_bindings: Vec<String> = module_sources
        .iter()
        .map(|(local_name, _)| local_name.clone())
        .collect();
    module_bindings.dedup();
    module_sources.retain(|(_, module_path)| !module_path.is_empty());
    ImportScope {
        module_bindings,
        module_sources,
        imported_names,
        ..ImportScope::default()
    }
}

/// The query `query_src` of `language`, compiled once per process:
/// compiling one takes longer than running it over most files. A custom
/// query edited since is another source, hence another entry.
fn compiled_query(language: &Language, query_src: &str) -> Result<Arc<Query>> {
    type Compiled = HashMap<Language, HashMap<String, Arc<Query>>>;
    static COMPILED: LazyLock<Mutex<Compiled>> = LazyLock::new(Mutex::default);

    // The lock is held while compiling: the other threads wait for the
    // query instead of compiling it too.
    let mut compiled = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    let of_language = compiled.entry(language.clone()).or_default();
    if let Some(query) = of_language.get(query_src) {
        return Ok(Arc::clone(query));
    }
    let query = Query::new(language, query_src).context("Failed to compile Tree-sitter query")?;
    let query = Arc::new(query);
    of_language.insert(query_src.to_string(), Arc::clone(&query));
    Ok(query)
}

mod captures;
mod enrich;
mod post_passes;
#[cfg(test)]
mod tests;

/// Keep one copy of each entity several patterns matched, the richest.
///
/// When duplicate matches exist (e.g. `rust.scm` alternates `function_item`
/// into two patterns — one carrying `parameters: (parameters) @signature`,
/// one fallback without), sort the copies of one identity so the *richest*
/// match comes first: a match that captured the signature, the docstring
/// and the decorators strictly carries more of the entity's real content
/// than a bare name/line match. Without this tie-break, dedup silently
/// keeps the thin copy and the signature never reaches `embed_text`.
fn dedup_entities(entities: &mut Vec<ParsedEntity>) {
    entities.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then(a.name.cmp(&b.name))
            .then(format!("{:?}", a.kind).cmp(&format!("{:?}", b.kind)))
            .then(a.start_line.cmp(&b.start_line))
            .then(entity_richness(b).cmp(&entity_richness(a)))
            .then(a.signature.is_some().cmp(&b.signature.is_some()))
    });
    entities.dedup_by(|a, b| {
        a.file_path == b.file_path
            && a.name == b.name
            && a.kind == b.kind
            && a.start_line == b.start_line
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
pub(crate) fn extract_entities(
    source: &str,
    language: Language,
    query_src: &str,
    lang_name: &str,
    file_path: &str,
    repo_name: &str,
) -> Result<Vec<ParsedEntity>> {
    let mut parser = Parser::new();
    parser
        .set_language(&language)
        .context("Failed to set Tree-sitter language")?;

    let tree = parser
        .parse(source, None)
        .context("Tree-sitter failed to parse source")?;
    ensure_walkable(tree.root_node())?;

    let query = compiled_query(&language, query_src)?;

    let source_bytes = source.as_bytes();
    let mut cursor = QueryCursor::new();

    let capture_names: Vec<String> = query
        .capture_names()
        .iter()
        .map(|s| s.to_string())
        .collect();

    let mut entities: Vec<ParsedEntity> = Vec::new();
    // First pass: extract all class/interface names and their line ranges for context
    let mut class_contexts: Vec<ClassContext> = Vec::new();
    extract_class_contexts(tree.root_node(), source_bytes, &mut class_contexts);

    // Extract the package / file-scoped namespace name for FQN prefixing.
    // Java and Kotlin contribute their `package` declaration; C# its
    // file-scoped namespace (C# 10+), which has no body and cannot be
    // reached by the ancestor walk (plan §3.2).
    let package_prefix = match lang_name {
        "java" => java::extract_package_name(tree.root_node(), source_bytes),
        "kotlin" => kotlin::extract_package_name(tree.root_node(), source_bytes),
        "csharp" => crate::pipeline::parser::languages::csharp::extract_file_scoped_namespace(
            tree.root_node(),
            source_bytes,
        ),
        _ => None,
    };

    // Second pass: extract entities and resolve their contexts
    let mut matches = cursor.matches(&query, tree.root_node(), source_bytes);
    let mut covered_ranges: Vec<(usize, usize)> = Vec::new();
    let mut included_sources: Vec<String> = Vec::new();

    while let Some(m) = {
        matches.advance();
        matches.get()
    } {
        let mut state = captures::CaptureState::default();

        for cap in m.captures() {
            let cap_name = &capture_names[cap.index as usize];
            let node = cap.node;
            let text = node_text(node, source_bytes);
            if cap_name == "preproc.include" {
                included_sources.extend(cpp::included_source(&text));
            }

            captures::process_capture(cap_name, text, node, source_bytes, lang_name, &mut state);
        }

        enrich::enrich_and_create_entity(
            &mut state,
            source_bytes,
            lang_name,
            file_path,
            repo_name,
            &class_contexts,
            &package_prefix,
            &mut entities,
            &mut covered_ranges,
        );
    }

    dedup_entities(&mut entities);

    post_passes::run_post_passes(
        tree.root_node(),
        source_bytes,
        lang_name,
        file_path,
        repo_name,
        &mut entities,
        &covered_ranges,
    );

    if !included_sources.is_empty() {
        let first = first_entity(&mut entities, lang_name, file_path, repo_name);
        first.included_sources = included_sources;
    }

    let import_scope = match lang_name {
        "java" => Some(java::extract_import_scope(tree.root_node(), source_bytes)),
        "kotlin" => Some(kotlin::extract_import_scope(tree.root_node(), source_bytes)),
        "javascript" | "typescript" => Some(javascript_import_scope(
            tree.root_node(),
            source_bytes,
            &entities,
        )),
        _ => None,
    };
    if let Some(scope) = import_scope.map(std::sync::Arc::new) {
        for entity in &mut entities {
            entity.import_scope = Some(std::sync::Arc::clone(&scope));
        }
    }

    Ok(entities)
}
