use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use anyhow::{Context, Result};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor};

use crate::models::{ImportScope, ParsedEntity};
use crate::pipeline::parser::context::{ClassContext, extract_class_contexts};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::hidden::{HiddenAnnotations, ParsedFile};
use crate::pipeline::parser::languages::{cpp, csharp, java, javascript, kotlin, python, rust};
use crate::pipeline::parser::lines::Lines;
use crate::pipeline::parser::orphans::{Covered, first_entity};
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
mod modules;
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
            .then(a.fqn.cmp(&b.fqn))
            .then(format!("{:?}", a.kind).cmp(&format!("{:?}", b.kind)))
            .then(a.start_line.cmp(&b.start_line))
            .then(entity_richness(b).cmp(&entity_richness(a)))
            .then(a.signature.is_some().cmp(&b.signature.is_some()))
    });
    entities.dedup_by(|a, b| {
        a.file_path == b.file_path
            && a.name == b.name
            && a.fqn == b.fqn
            && a.kind == b.kind
            && a.start_line == b.start_line
    });
}

/// A file being read, and what its declarations are read with.
pub(crate) struct FileContext<'a> {
    pub source: &'a [u8],
    pub lang_name: &'a str,
    pub file_path: &'a str,
    pub repo_name: &'a str,
    pub types: DeclaredTypes,
    pub hidden: HiddenAnnotations,
    lines: Lines,
    classes: Vec<ClassContext>,
    /// The package or the file-scoped namespace every declaration is in.
    package: Option<String>,
    rust_items: Option<rust::Items>,
}

impl FileContext<'_> {
    /// The classes of the file, each before those in it.
    pub(crate) fn classes(&self) -> &[ClassContext] {
        &self.classes
    }

    pub(crate) fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    /// The package of a file of Java or Kotlin, and the file-scoped namespace
    /// of C# (C# 10+), which has no body and cannot be reached by the ancestor
    /// walk (plan §3.2).
    fn package_of(root: Node<'_>, source: &[u8], lang_name: &str) -> Option<String> {
        match lang_name {
            "java" => java::extract_package_name(root, source),
            "kotlin" => kotlin::extract_package_name(root, source),
            "csharp" => csharp::extract_file_scoped_namespace(root, source),
            _ => None,
        }
    }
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
    let parsed = match lang_name {
        "kotlin" => kotlin::parse(&mut parser, source)?,
        "c" | "cpp" | "objc" | "objcpp" => cpp::parse(&mut parser, source, lang_name)?,
        _ => ParsedFile::from(parse_source(&mut parser, source)?),
    };
    let root = parsed.tree.root_node();
    ensure_walkable(root)?;

    let source = source.as_bytes();
    // First pass: extract all class/interface names and their line ranges for context
    let mut classes: Vec<ClassContext> = Vec::new();
    extract_class_contexts(root, source, &mut classes);
    let file = FileContext {
        source,
        lang_name,
        file_path,
        repo_name,
        types: DeclaredTypes::of(lang_name, root, source),
        hidden: parsed.hidden,
        lines: Lines::of(source),
        classes,
        package: FileContext::package_of(root, source, lang_name),
        rust_items: (lang_name == "rust").then(|| rust::Items::of(root, source)),
    };

    // Second pass: extract entities and resolve their contexts
    let query = compiled_query(&language, query_src)?;
    let mut found = Found::default();
    found.read(&query, root, &file);
    if let Some(directives) = &parsed.directives {
        found.read(&query, directives.root_node(), &file);
    }
    let Found {
        mut entities,
        covered,
        included_sources,
    } = found;
    dedup_entities(&mut entities);

    post_passes::run_post_passes(root, &file, &mut entities, &covered);
    if let Some(items) = &file.rust_items {
        rust::collect_rust_references(root, &file, items, &mut entities);
    }
    if !included_sources.is_empty() {
        let first = first_entity(&mut entities, lang_name, file_path, repo_name);
        first.included_sources = included_sources;
    }
    let scope = import_scope(root, &file, &mut entities);
    let facts = file
        .types
        .record_facts(&mut entities, &file.lines, scope.as_ref());
    if !facts.is_empty() {
        let first = first_entity(&mut entities, lang_name, file_path, repo_name);
        first.value_types.extend(facts);
    }
    if let Some(scope) = scope.map(Arc::new) {
        for entity in &mut entities {
            entity.import_scope = Some(Arc::clone(&scope));
        }
    }
    Ok(entities)
}

/// What the query of its language finds in a file.
#[derive(Default)]
struct Found {
    entities: Vec<ParsedEntity>,
    covered: Covered,
    /// The source files a file of C compiles with it.
    included_sources: Vec<String>,
}

impl Found {
    /// Reads the matches of `query` in the tree `root` of `file`.
    fn read<'a>(&mut self, query: &Query, root: Node<'a>, file: &'a FileContext<'_>) {
        let names = query.capture_names();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, root, file.source);
        while let Some(found) = {
            matches.advance();
            matches.get()
        } {
            let mut state = captures::CaptureState::default();
            for capture in found.captures() {
                let name = names[capture.index as usize];
                let text = node_text(capture.node, file.source);
                if name == "preproc.include" {
                    self.included_sources.extend(cpp::included_source(&text));
                }
                captures::process_capture(name, text, capture.node, file, &mut state);
            }
            enrich::enrich_and_create_entity(
                &mut state,
                file,
                &mut self.entities,
                &mut self.covered,
            );
        }
    }
}

/// What the names of `file` stand for. What a module of JavaScript or Python
/// gives of others is recorded in its `entities`.
fn import_scope(
    root: Node<'_>,
    file: &FileContext<'_>,
    entities: &mut Vec<ParsedEntity>,
) -> Option<ImportScope> {
    let source = file.source;
    let give = |given: Vec<String>, entities: &mut Vec<ParsedEntity>| {
        if !given.is_empty() {
            let first = first_entity(entities, file.lang_name, file.file_path, file.repo_name);
            first.given_names = given;
        }
    };
    match file.lang_name {
        "java" => Some(java::extract_import_scope(root, source)),
        "kotlin" => Some(kotlin::extract_import_scope(root, source)),
        "javascript" | "typescript" => {
            let names = javascript::ModuleNames::of(root, source, file.file_path);
            modules::add_aliases(
                &names,
                file.lang_name,
                file.file_path,
                file.repo_name,
                entities,
            );
            let wrappers = file.types.wrappers().into_iter();
            let wrappers = wrappers.map(|(name, wrapped)| format!("{name}()={wrapped}"));
            let renamed = javascript::renamed_members(root, source, &names.imported);
            let parts = javascript::parts(root, source, &names.imported, &file.types);
            let given = names.given().into_iter().chain(wrappers);
            let given = given.chain(renamed).chain(parts);
            give(given.collect(), entities);
            Some(modules::import_scope(&names))
        }
        "python" => {
            give(python::given_names(root, source), entities);
            Some(python::extract_import_scope(root, source))
        }
        "csharp" => Some(csharp::extract_import_scope(root, source)),
        "c" | "cpp" | "objc" | "objcpp" => Some(cpp::extract_import_scope_cpp(root, source)),
        _ => None,
    }
}
