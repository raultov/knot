use crate::models::ReferenceIntent;
use tree_sitter::Node;

/// Extract the UTF-8 text of a Tree-sitter node.
pub(crate) fn node_text(node: Node<'_>, source: &[u8]) -> String {
    node.utf8_text(source).unwrap_or_default().trim().to_owned()
}

/// The deepest syntax tree a parse thread walks. The extraction passes are
/// recursive, so a tree nested deeper (an expression in thousands of
/// parentheses, as generated code holds) would overflow the stack and abort
/// the whole run (issue #109); such a file is skipped instead. Parse threads
/// get [`PARSE_STACK_BYTES`] so that every pass fits at this depth.
pub(crate) const MAX_AST_DEPTH: usize = 3_000;

/// The deepest tree walked on a thread with a default stack: the files read
/// besides those parsed (route constants).
pub(crate) const MAX_AST_DEPTH_SMALL_STACK: usize = 500;

/// Stack of a parse thread: room for the recursive passes over a tree of
/// [`MAX_AST_DEPTH`] levels, debug builds included.
pub(crate) const PARSE_STACK_BYTES: usize = 32 * 1024 * 1024;

/// Whether the tree under `root` is nested deeper than `limit` levels.
/// Iterative, so it is safe on any tree.
pub(crate) fn exceeds_depth(root: Node<'_>, limit: usize) -> bool {
    let mut cursor = root.walk();
    let mut depth = 0usize;
    loop {
        if cursor.goto_first_child() {
            depth += 1;
            if depth > limit {
                return true;
            }
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
            depth -= 1;
        }
    }
}

/// An error for a tree the recursive passes must not walk (see
/// [`MAX_AST_DEPTH`]).
pub(crate) fn ensure_walkable(root: Node<'_>) -> anyhow::Result<()> {
    anyhow::ensure!(
        !exceeds_depth(root, MAX_AST_DEPTH),
        "syntax nested deeper than {MAX_AST_DEPTH} levels"
    );
    Ok(())
}

/// Check if a name starts with an uppercase letter (likely a class/type/component).
pub(crate) fn is_capitalized(name: &str) -> bool {
    name.chars().next().is_some_and(|ch| ch.is_uppercase())
}

/// Extract decorator references from JavaScript/TypeScript decorators (e.g., @Component, @NgModule).
///
/// Recursively searches for `decorator` nodes and extracts capitalized identifiers
/// (likely class/component names) as TypeReference intents.
///
/// Example:
/// ```typescript
/// @NgModule({
///   declarations: [AppComponent, UserComponent],
///   bootstrap: [AppComponent]
/// })
/// export class AppModule {}
/// ```
///
/// This will extract: AppComponent (twice), UserComponent
pub(crate) fn extract_decorator_references(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = node.start_position().row + 1;

    if node.kind() == "decorator" {
        extract_identifiers_from_decorator(node, source, intents, line);
    }

    let mut child = node.child(0);
    while let Some(c) = child {
        extract_decorator_references(c, source, intents);
        child = c.next_sibling();
    }
}

/// The TypeScript/JavaScript decorators of `entity_node`, in source order:
/// its `decorator` children or, when it has none, the decorators written
/// directly before it. tree-sitter-typescript emits member decorators as
/// siblings in `class_body` (and exported-class decorators before `export`),
/// so the walk goes backwards from the entity and never reaches an earlier
/// member's decorators (#47). Comments and anonymous tokens (`export`, `;`)
/// are skipped; any other node ends the run.
pub(crate) fn decorator_nodes(entity_node: Node<'_>) -> Vec<Node<'_>> {
    let mut decorators: Vec<Node<'_>> = entity_node
        .children(&mut entity_node.walk())
        .filter(|c| c.kind() == "decorator")
        .collect();
    if decorators.is_empty() {
        let mut sibling = entity_node.prev_sibling();
        while let Some(s) = sibling {
            if s.kind() == "decorator" {
                decorators.push(s);
            } else if s.is_named() && !s.kind().contains("comment") {
                break;
            }
            sibling = s.prev_sibling();
        }
        decorators.reverse();
    }
    decorators
}

/// Extract the references of a decorator: the function it names, whatever
/// its case (`@logged`, `@cached(...)`, issue #169), and the capitalized
/// identifiers of its arguments (likely class references).
pub(crate) fn extract_identifiers_from_decorator(
    decorator_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    // A lowercase name is a function, never a type: as a value reference it
    // reaches the function, which a type reference only does when an import
    // pins a capitalized name.
    if let Some(value_name) =
        decorator_function_name(decorator_node, source).filter(|name| !is_capitalized(name))
    {
        intents.push(ReferenceIntent::ValueReference { value_name, line });
    }
    extract_capitalized_identifiers(decorator_node, source, intents, line);
}

/// The identifier a decorator names or calls (`logged` in `@logged` and
/// `@logged(1)`); `None` for a member expression (`@observable.ref`).
fn decorator_function_name(decorator_node: Node<'_>, source: &[u8]) -> Option<String> {
    let expression = decorator_node.named_child(0)?;
    let function = if expression.kind() == "call_expression" {
        expression.child_by_field_name("function")?
    } else {
        expression
    };
    (function.kind() == "identifier").then(|| node_text(function, source))
}

/// Capitalized identifiers under `node`, as TypeReference intents.
fn extract_capitalized_identifiers(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    let mut child = node.child(0);
    while let Some(c) = child {
        match c.kind() {
            "identifier" | "type_identifier" => {
                let name = node_text(c, source);
                if is_capitalized(&name) {
                    intents.push(ReferenceIntent::TypeReference {
                        type_name: name,
                        line,
                    });
                }
            }
            _ => {
                extract_capitalized_identifiers(c, source, intents, line);
            }
        }
        child = c.next_sibling();
    }
}

/// The content of the Groovy string literal `s` starts with: `'…'`, `"…"`
/// (a backslash escapes the quote) or the triple-quoted forms. `None` for
/// anything else, a literal not closed in `s` included.
pub(crate) fn leading_string_literal(s: &str) -> Option<String> {
    let s = s.trim_start();
    let mut chars = s.chars();
    let quote = chars.next().filter(|c| matches!(c, '\'' | '"'))?;
    let triple = String::from(quote).repeat(3);
    if let Some(rest) = s.strip_prefix(&triple) {
        return rest.find(&triple).map(|end| rest[..end].trim().to_string());
    }
    let mut content = String::new();
    while let Some(c) = chars.next() {
        match c {
            c if c == quote => return Some(content),
            '\\' => match chars.next()? {
                escaped if escaped == quote => content.push(quote),
                escaped => content.extend(['\\', escaped]),
            },
            c => content.push(c),
        }
    }
    None
}

/// The types a dotted `path` names, each as it is written: `qa.ann.Audit`,
/// or `Outer` and `Outer.Inner`. By its simple name alone, a type written
/// with its package was taken for a same-named one the file imports (issue
/// #229). None for what is not a path of identifiers (`Outer<T>.Inner`).
pub(crate) fn types_of_path(path: &str) -> Vec<String> {
    let segments: Vec<&str> = path.split('.').map(str::trim).collect();
    let is_identifier = |segment: &&str| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
    };
    if !segments.iter().all(is_identifier) {
        return Vec::new();
    }
    (0..segments.len())
        .filter(|&last| is_capitalized(segments[last]))
        .map(|last| segments[..=last].join("."))
        .collect()
}

/// Recursively extracts TypeReference intents from `type_identifier` AST nodes.
///
/// Used by Java, TypeScript, and Kotlin parsers to capture type annotations
/// (constructor parameters, method params, field types, return types).
pub(crate) fn extract_type_references(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = node.start_position().row + 1;

    // Java: `qa.model.User`, `Map.Entry`.
    if node.kind() == "scoped_type_identifier" {
        let types = types_of_path(&node_text(node, source));
        if !types.is_empty() {
            let references = types
                .into_iter()
                .map(|type_name| ReferenceIntent::TypeReference { type_name, line });
            intents.extend(references);
            return;
        }
    }

    if node.kind() == "type_identifier" {
        let type_name = node_text(node, source);
        if is_capitalized(&type_name) {
            intents.push(ReferenceIntent::TypeReference { type_name, line });
        }
    }

    let mut child = node.child(0);
    while let Some(c) = child {
        extract_type_references(c, source, intents);
        child = c.next_sibling();
    }
}

/// Extract a CallIntent from a `new_expression` / `object_creation_expression` node.
/// Returns the constructor name or None if not found.
pub(crate) fn extract_new_expression_name(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == "identifier" || c.kind() == "type_identifier" {
            return Some(node_text(c, source));
        }
        child = c.next_sibling();
    }
    None
}

/// Truncate a string to `max_len` characters, appending "..." if truncated.
pub(crate) fn truncate_string(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}...", &s[..max_len.saturating_sub(3)])
    }
}

/// Find the parent node of a given kind by traversing up the AST.
pub(crate) fn find_parent_by_kind<'a>(mut node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    while let Some(parent) = node.parent() {
        if parent.kind() == kind {
            return Some(parent);
        }
        node = parent;
    }
    None
}

/// The nearest ancestor of `node` whose kind is one of `kinds`.
pub(crate) fn find_parent_by_kind_any<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut current = node.parent();
    while let Some(parent) = current {
        if kinds.contains(&parent.kind()) {
            return Some(parent);
        }
        current = parent.parent();
    }
    None
}

/// Convert extracted `CallIntent`s into `ReferenceIntent::Call` items.
pub(crate) fn convert_call_intents_to_reference_intents<F>(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    extractor: F,
) where
    F: FnOnce(Node<'_>, &[u8], &mut Vec<crate::models::CallIntent>),
{
    let mut call_intents = Vec::new();
    extractor(node, source, &mut call_intents);
    for call in call_intents {
        intents.push(ReferenceIntent::Call {
            method: call.method,
            receiver: call.receiver,
            line: call.line,
            arg_count: call.arg_count,
        });
    }
}

/// Recursively collect `CallIntent` items from a tree node using a single-node extractor.
pub(crate) fn collect_recursive_call_intents<F>(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<crate::models::CallIntent>,
    single_node_extractor: F,
) where
    F: Fn(Node<'_>, &[u8]) -> Vec<crate::models::CallIntent> + Copy,
{
    intents.extend(single_node_extractor(node, source));

    let mut child = node.child(0);
    while let Some(c) = child {
        collect_recursive_call_intents(c, source, intents, single_node_extractor);
        child = c.next_sibling();
    }
}

/// Recursively search an AST for a single string matching a predicate.
pub(crate) fn find_node_value_recursive<F>(root: Node<'_>, matcher: F) -> Option<String>
where
    F: Fn(Node<'_>) -> Option<String> + Copy,
{
    fn walk<F>(node: Node<'_>, matcher: F) -> Option<String>
    where
        F: Fn(Node<'_>) -> Option<String> + Copy,
    {
        if let Some(found) = matcher(node) {
            return Some(found);
        }
        let mut child = node.child(0);
        while let Some(c) = child {
            if let Some(result) = walk(c, matcher) {
                return Some(result);
            }
            child = c.next_sibling();
        }
        None
    }
    walk(root, matcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_node_text_basic() {
        let code = "public class Test { }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        let root = tree.root_node();
        let text = node_text(root, code.as_bytes());
        // Root text should be the whole code
        assert!(!text.is_empty());
    }

    #[test]
    fn test_node_text_with_whitespace_trimmed() {
        let code = "  public void test()  \n  { }  ";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        let root = tree.root_node();
        let text = node_text(root, code.as_bytes());
        // Whitespace should be trimmed
        assert!(!text.starts_with(' '));
        assert!(!text.ends_with(' '));
    }

    #[test]
    fn test_find_parent_by_kind_found() {
        let code = "public class Test { public void method() {} }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let source = code.as_bytes();

        // Traverse the tree to find a method identifier
        fn find_identifier<'a>(node: Node<'a>, source: &[u8]) -> Option<Node<'a>> {
            if node.kind() == "identifier"
                && let Ok(text) = node.utf8_text(source)
                && text.contains("method")
            {
                return Some(node);
            }
            let mut i = 0u32;
            while let Some(child) = node.child(i) {
                if let Some(found) = find_identifier(child, source) {
                    return Some(found);
                }
                i += 1;
            }
            None
        }

        if let Some(identifier) = find_identifier(tree.root_node(), source) {
            let parent = find_parent_by_kind(identifier, "method_declaration");
            assert!(parent.is_some(), "Should find method_declaration parent");
        }
    }

    /// Issue #169: a decorator references its own function whatever its
    /// case; the identifiers of its arguments only when capitalized.
    #[test]
    fn decorator_references_its_own_name_in_any_case() {
        let code = "class Svc {\n  @logged\n  a() {}\n  @Logged\n  b() {}\n  @cached(ttl, Store)\n  c() {}\n  @Inject(Token)\n  d() {}\n}\n";
        let names = |tree: tree_sitter::Tree| {
            let mut intents = Vec::new();
            extract_decorator_references(tree.root_node(), code.as_bytes(), &mut intents);
            intents
                .into_iter()
                .filter_map(|intent| match intent {
                    ReferenceIntent::TypeReference { type_name, .. } => Some(type_name),
                    ReferenceIntent::ValueReference { value_name, .. } => {
                        Some(format!("value:{value_name}"))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let expected = [
            "value:logged",
            "Logged",
            "value:cached",
            "Store",
            "Inject",
            "Token",
        ];
        let typescript = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        assert_eq!(names(typescript), expected);
        let javascript = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
            .expect("Failed to parse JavaScript code");
        assert_eq!(names(javascript), expected);
    }
}

#[cfg(test)]
mod depth_tests {
    use super::*;

    fn nested_c(depth: usize) -> String {
        format!(
            "int deep(void) {{ return {}1{}; }}\n",
            "(".repeat(depth),
            ")".repeat(depth)
        )
    }

    /// Issue #109: the depth check walks any tree without recursing.
    #[test]
    fn exceeds_depth_measures_nesting_iteratively() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_c::LANGUAGE.into())
            .expect("c grammar");
        let shallow = parser.parse(nested_c(10), None).expect("parse");
        assert!(!exceeds_depth(shallow.root_node(), 100));
        assert!(exceeds_depth(shallow.root_node(), 5));
        assert!(ensure_walkable(shallow.root_node()).is_ok());

        let deep = parser.parse(nested_c(20_000), None).expect("parse");
        assert!(exceeds_depth(deep.root_node(), MAX_AST_DEPTH));
        let error = ensure_walkable(deep.root_node()).expect_err("too deep");
        assert!(error.to_string().contains("nested deeper"), "{error}");
    }

    /// Issue #109: a file nested deeper than the limit is skipped and the
    /// other files of the run are parsed; one nested just under the limit
    /// is parsed on the parse thread's stack.
    #[test]
    fn a_file_nested_too_deep_is_skipped_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, content: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).expect("write");
            path
        };
        let files = [
            write("deep.c", &nested_c(MAX_AST_DEPTH + 5_000)),
            write(
                "near.c",
                &nested_c(MAX_AST_DEPTH - 100).replace("deep", "near"),
            ),
            write("ok.c", "int fine(void) { return 1; }\n"),
        ];
        let cfg = crate::pipeline::parser::ParseConfig {
            repo_root: dir.path().to_path_buf(),
            repo_name: "deep".to_string(),
            ..Default::default()
        };
        let mut names: Vec<String> = crate::pipeline::parser::parse_files(&files, &cfg)
            .into_iter()
            .map(|e| e.name)
            .collect();
        names.sort();
        assert_eq!(names, ["fine", "near"]);
    }
}
