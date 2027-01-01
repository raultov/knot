use super::utils::*;
use crate::models::EntityKind;
use tree_sitter::Node;

/// What may stand between a declaration and the comments written before it:
/// its keywords, attributes, annotations, decorators and template parameters.
const BEFORE_DECLARATION: &[&str] = &[
    // JavaScript and TypeScript
    "export",
    "default",
    "declare",
    "const",
    "let",
    "var",
    "decorator",
    // Rust
    "attribute_item",
    // C++
    "template",
    "template_parameter_list",
    "requires_clause",
];

/// The nodes whose first part may be a declaration, the comments of which are
/// then written before them. A Python block starts with no brace.
const AROUND_DECLARATION: &[&str] = &[
    "export_statement",
    "ambient_declaration",
    "lexical_declaration",
    "variable_declaration",
    "template_declaration",
    "decorated_definition",
    "block",
];

fn is_comment(node: Node<'_>) -> bool {
    matches!(node.kind(), "comment" | "line_comment" | "block_comment")
}

/// The last line of `node`, which may hold its line break: a preprocessor
/// directive and a doc comment of Rust do.
fn last_line(node: Node<'_>) -> usize {
    let end = node.end_position();
    end.row.saturating_sub(usize::from(end.column == 0))
}

/// Whether `comment` ends the line of what is written before it, and says
/// nothing of the `declaration` on a line below.
fn is_trailing(comment: Node<'_>, declaration: Node<'_>, source: &[u8]) -> bool {
    let line = comment.start_position().row;
    // The `{` of a class of Objective-C may be written over what the comment
    // starts with.
    let is_written = |before: &Node<'_>| source[before.start_byte()] != b'/';
    let before = comment.prev_sibling();
    let before = before.filter(|before| !is_comment(*before) && is_written(before));
    line < declaration.start_position().row
        && before.is_some_and(|before| last_line(before) == line)
}

/// Whether a comment is one of the file, and not of what follows it: the line
/// a script starts with, that of a Rust module, or the license, which an
/// empty line parts from the code.
fn is_of_file(text: &str, is_apart: bool) -> bool {
    let is_license = || {
        let text = text.to_lowercase();
        ["copyright", "licensed under", "spdx-license-identifier"]
            .iter()
            .any(|words| text.contains(words))
    };
    ["//!", "/*!", "#!"]
        .iter()
        .any(|start| text.starts_with(start))
        || is_apart && is_license()
}

/// The comments written before `declaration`, in source order: at most one
/// empty line parts them from it, and none parts one from the next.
fn preceding_comments<'a>(declaration: Node<'a>, source: &[u8]) -> Vec<Node<'a>> {
    let mut comments = Vec::new();
    let mut part = declaration;
    // The line what was read last starts at.
    let mut below = declaration.start_position().row;
    'before: loop {
        let mut previous = part.prev_sibling();
        while let Some(node) = previous {
            previous = node.prev_sibling();
            let text = node.utf8_text(source).unwrap_or_default();
            if is_comment(node) {
                let empty_lines = below.saturating_sub(last_line(node) + 1);
                if empty_lines > usize::from(comments.is_empty())
                    || is_of_file(text, empty_lines > 0)
                {
                    break 'before;
                }
                if !is_trailing(node, declaration, source) {
                    comments.push(node);
                }
            } else if text.trim().is_empty() {
                continue;
            } else if !BEFORE_DECLARATION.contains(&node.kind()) {
                break 'before;
            }
            below = node.start_position().row;
        }
        match part.parent() {
            Some(around) if AROUND_DECLARATION.contains(&around.kind()) => part = around,
            _ => break,
        }
    }
    comments.reverse();
    comments
}

/// The prose of `comment`.
fn comment_text(comment: Node<'_>, source: &[u8], lang_name: &str) -> String {
    match lang_name {
        // The text of a doc comment is in a child of its node.
        "rust" => {
            let mut cursor = comment.walk();
            let doc = comment
                .children(&mut cursor)
                .find(|child| child.kind() == "doc_comment");
            strip_comment_markers(&node_text(doc.unwrap_or(comment), source))
        }
        // C# XML doc comments wrap prose in tags (`<summary>`, `</summary>`,
        // …). Stripping the known doc tags keeps the actual prose (which is
        // what gets displayed and embedded) instead of a leading `<summary>`
        // line.
        "csharp" => strip_xml_doc_tags(&strip_comment_markers(&node_text(comment, source))),
        "python" => node_text(comment, source)
            .trim_start_matches('#')
            .trim()
            .to_string(),
        // The `{` of a class may be written over what it starts with.
        "objc" | "objcpp" => {
            let (start, end) = (comment.start_byte(), comment.end_byte());
            let start = start - usize::from(start > 0 && source[start - 1] == b'/');
            strip_comment_markers(&String::from_utf8_lossy(&source[start..end]))
        }
        _ => strip_comment_markers(&node_text(comment, source)),
    }
}

/// The docstring of a Python function or class: the string its body starts
/// with.
fn python_docstring(definition: Node<'_>, source: &[u8]) -> Option<String> {
    let body = definition.child_by_field_name("body")?;
    let mut cursor = body.walk();
    let first = body
        .named_children(&mut cursor)
        .find(|statement| !is_comment(*statement))?;
    let string = first
        .named_child(0)
        .filter(|string| first.kind() == "expression_statement" && string.kind() == "string")?;
    let mut cursor = string.walk();
    let text: String = string
        .named_children(&mut cursor)
        .filter(|part| part.kind() == "string_content")
        .map(|part| node_text(part, source))
        .collect();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    Some(lines.join("\n"))
}

/// Extract docstring (preceding comments) and inline_comments from an entity node.
///
/// **Docstring extraction (upward pass):** the comments written before the
/// declaration ([`preceding_comments`]), after the docstring a Python
/// definition starts with.
///
/// **Inline comments extraction (downward pass):**
/// - Walks the entity's body looking for comment nodes
/// - For classes: captures comments in the class body but NOT inside nested methods
/// - For methods/functions: captures comments in the method/function body
/// - Aggregates all found comments into a list
pub(crate) fn extract_comments(
    entity_node: Node<'_>,
    source: &[u8],
    lang_name: &str,
    kind: &EntityKind,
) -> (Option<String>, Vec<String>) {
    let own = (lang_name == "python")
        .then(|| python_docstring(entity_node, source))
        .flatten();
    let before = preceding_comments(entity_node, source)
        .into_iter()
        .map(|comment| comment_text(comment, source, lang_name));
    let docstring = own
        .into_iter()
        .chain(before)
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let docstring = (!docstring.is_empty()).then_some(docstring);

    // **Downward pass (Inline Comments):** Find comments within the entity body
    // Build a set of extracted entity nodes to avoid capturing their comments
    let mut inline_comments: Vec<String> = Vec::new();
    let extracted_child_entities = extract_child_entity_nodes(entity_node, lang_name);

    extract_inline_comments_recursive(
        entity_node,
        source,
        kind,
        &extracted_child_entities,
        &mut inline_comments,
    );

    (docstring, inline_comments)
}

/// Extract decorators/annotations from an entity node.
///
fn collect_nested_child_text(
    node: Node<'_>,
    source: &[u8],
    container_kind: &str,
    item_kinds: &[&str],
) -> Vec<String> {
    let mut results = Vec::new();
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == container_kind {
            let mut item_child = c.child(0);
            while let Some(ic) = item_child {
                if item_kinds.contains(&ic.kind()) {
                    let text = node_text(ic, source);
                    if !text.is_empty() {
                        results.push(text);
                    }
                }
                item_child = ic.next_sibling();
            }
        }
        child = c.next_sibling();
    }
    results
}

fn typescript_decorators(entity_node: Node<'_>, source: &[u8]) -> Vec<String> {
    decorator_nodes(entity_node)
        .into_iter()
        .map(|d| node_text(d, source))
        .filter(|text| !text.is_empty())
        .collect()
}

/// **TypeScript:** Looks for `decorator` nodes preceding the entity.
/// Example: `@OnEvent('foo')` or `@Override`
///
/// **Java:** Looks for `annotation` nodes in the modifiers.
/// Examples: `@Override`, `@GetMapping("/path")`, `@OnEvent('foo')`
///
/// Returns a vector of decorator strings (e.g., `["@Override", "@OnEvent('foo')"]`).
pub(crate) fn extract_decorators(
    entity_node: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> Vec<String> {
    match lang_name {
        "typescript" => typescript_decorators(entity_node, source),
        "java" => collect_nested_child_text(
            entity_node,
            source,
            "modifiers",
            &["annotation", "marker_annotation"],
        ),
        "kotlin" => collect_nested_child_text(entity_node, source, "modifiers", &["annotation"]),
        "csharp" => {
            collect_nested_child_text(entity_node, source, "attribute_list", &["attribute"])
        }
        _ => Vec::new(),
    }
}

/// Extract all child method/function/class declarations within a node.
/// Used to prevent parent entities from capturing comments of their children.
pub(crate) fn extract_child_entity_nodes<'a>(node: Node<'a>, lang_name: &str) -> Vec<Node<'a>> {
    let mut children = Vec::new();
    let mut child = node.child(0);

    let entity_kinds = if lang_name == "java" {
        vec![
            "method_declaration",
            "class_declaration",
            "interface_declaration",
            "annotation_type_declaration",
            "record_declaration",
        ]
    } else if lang_name == "csharp" {
        // C# child declarations whose comments belong to the child, not the
        // enclosing type.
        vec![
            "method_declaration",
            "constructor_declaration",
            "property_declaration",
            "class_declaration",
            "interface_declaration",
            "struct_declaration",
            "record_declaration",
            "enum_declaration",
        ]
    } else {
        vec![
            "method_definition",
            "method_signature",
            "abstract_method_signature",
            "function_declaration",
            "generator_function_declaration",
            "class_declaration",
            "abstract_class_declaration",
            "interface_declaration",
            "lexical_declaration",
            "export_statement",
        ]
    };

    while let Some(c) = child {
        if entity_kinds.contains(&c.kind()) {
            children.push(c);
        }
        child = c.next_sibling();
    }

    children
}

/// Recursively extract inline comments from within an entity's body,
/// skipping over any child entity declarations.
pub(crate) fn extract_inline_comments_recursive(
    node: Node<'_>,
    source: &[u8],
    _kind: &EntityKind,
    extracted_children: &[Node<'_>],
    comments: &mut Vec<String>,
) {
    if matches!(node.kind(), "comment" | "line_comment" | "block_comment") {
        let text = node_text(node, source);
        let cleaned = strip_comment_markers(&text);
        if !cleaned.trim().is_empty() {
            comments.push(cleaned);
        }
        return;
    }

    // Skip child entities to avoid capturing their comments
    if extracted_children
        .iter()
        .any(|child| child.id() == node.id())
    {
        return;
    }

    let mut child = node.child(0);
    while let Some(c) = child {
        extract_inline_comments_recursive(c, source, _kind, extracted_children, comments);
        child = c.next_sibling();
    }
}

/// Remove common comment markers from a doc-comment string.
///
/// Strips `/**`, `*/`, leading `*`, `//`, `///`, and surrounding whitespace.
pub(crate) fn strip_comment_markers(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            let trimmed = line.trim();
            let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
            let trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
            let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
            let trimmed = trimmed.strip_prefix("///").unwrap_or(trimmed);
            let trimmed = trimmed.strip_prefix("//").unwrap_or(trimmed);
            let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
            trimmed.trim()
        })
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The length of the comment `text` starts with, if it does: `// …` up to the
/// end of its line, or `/* … */`, which may hold others when they `nest`, as
/// those of Kotlin do.
pub(crate) fn comment_length(text: &str, nest: bool) -> Option<usize> {
    if text.starts_with("//") {
        return Some(text.find('\n').unwrap_or(text.len()));
    }
    let mut rest = text.strip_prefix("/*")?;
    let mut open = 1usize;
    while open > 0 && !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("*/") {
            open -= 1;
            rest = after;
        } else if let Some(after) = rest.strip_prefix("/*")
            && nest
        {
            open += 1;
            rest = after;
        } else {
            let mut chars = rest.chars();
            chars.next();
            rest = chars.as_str();
        }
    }
    Some(text.len() - rest.len())
}

/// XML documentation tags recognized by [`strip_xml_doc_tags`]. Tags whose
/// name (ignoring `/` closers, `?` declarations, and attributes) is in this
/// set are removed together with their angle brackets; unknown text in angle
/// brackets (e.g. a generic `List<T>` mention in prose) is preserved.
const XML_DOC_TAGS: &[&str] = &[
    "summary",
    "remarks",
    "param",
    "typeparam",
    "returns",
    "value",
    "example",
    "exception",
    "permission",
    "see",
    "seealso",
    "paramref",
    "typeparamref",
    "cref",
    "para",
    "c",
    "code",
    "list",
    "item",
    "term",
    "description",
    "inheritdoc",
    "include",
    "br",
    "b",
    "i",
    "langword",
];

/// Strip XML doc-comment tags (`<summary>`, `</summary>`, `<param name="x">`,
/// `<see cref="Y"/>`, …) from a C# doc string so the prose survives.
pub(crate) fn strip_xml_doc_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;

    while let Some(start) = rest.find('<') {
        let Some(end_offset) = rest[start..].find('>') else {
            break;
        };
        let end = start + end_offset;
        out.push_str(&rest[..start]);

        let tag = &rest[start + 1..end];
        let tag_name = tag
            .trim()
            .trim_start_matches('/')
            .trim_start_matches('?')
            .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        if !XML_DOC_TAGS.contains(&tag_name) {
            out.push_str(&rest[start..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_class(node: Node) -> Option<Node> {
        if node.kind() == "class_declaration" {
            return Some(node);
        }
        let mut i = 0u32;
        while let Some(child) = node.child(i) {
            if let Some(found) = find_class(child) {
                return Some(found);
            }
            i += 1;
        }
        None
    }

    #[test]
    fn test_strip_comment_markers_java_block() {
        let raw = "/**\n * This is a doc comment\n * With multiple lines\n */";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "This is a doc comment\nWith multiple lines");
    }

    #[test]
    fn test_strip_comment_markers_java_line() {
        let raw = "// This is a line comment";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "This is a line comment");
    }

    #[test]
    fn test_strip_comment_markers_typescript_triple_slash() {
        let raw = "/// TypeScript doc comment\n/// Second line";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "TypeScript doc comment\nSecond line");
    }

    #[test]
    fn test_strip_comment_markers_mixed_block() {
        let raw = "/* Comment start\n * Middle line\n * End */";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "Comment start\nMiddle line\nEnd");
    }

    #[test]
    fn test_strip_comment_markers_empty_lines() {
        let raw = "// First\n//\n// Third";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "First\nThird");
    }

    #[test]
    fn test_strip_comment_markers_whitespace_only() {
        let raw = "//   \n//\n//";
        let stripped = strip_comment_markers(raw);
        assert_eq!(stripped, "");
    }

    #[ignore = "Tree-sitter query structure varies by language"]
    #[test]
    fn test_extract_child_entity_nodes_java() {
        // Test extract_child_entity_nodes with Java code
        let code = "class Test { void method1() {} void method2() {} }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        if let Some(class_node) = find_class(tree.root_node()) {
            let children = extract_child_entity_nodes(class_node, "java");
            // Should find methods
            assert!(!children.is_empty());
        }
    }

    #[ignore = "Tree-sitter query structure varies by language"]
    #[test]
    fn test_extract_child_entity_nodes_typescript() {
        let code = "class Test { method1() {} method2() {} }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(class_node) = find_class(tree.root_node()) {
            let children = extract_child_entity_nodes(class_node, "typescript");
            // Should find methods or method definitions
            assert!(!children.is_empty());
        }
    }

    #[test]
    fn test_extract_decorators_kotlin() {
        let code = r#"
@Service
class UserService {
    fun getUser(id: Int): User? {
        return null
    }
}
"#;
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        if let Some(class_node) = find_class(tree.root_node()) {
            let decorators = extract_decorators(class_node, code.as_bytes(), "kotlin");
            assert!(
                !decorators.is_empty(),
                "Expected to find decorators on Kotlin class"
            );
            assert!(
                decorators.iter().any(|d| d.contains("Service")),
                "Expected to find @Service decorator"
            );
        } else {
            panic!("Could not find class declaration in Kotlin code");
        }
    }

    #[test]
    fn test_extract_decorators_java() {
        let code = r#"
@Service
@RequestMapping("/users")
public class UserService {
}
"#;
        let lang = tree_sitter_java::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        if let Some(class_node) = find_class(tree.root_node()) {
            let decorators = extract_decorators(class_node, code.as_bytes(), "java");
            assert_eq!(decorators.len(), 2);
            assert!(decorators.iter().any(|d| d.contains("Service")));
            assert!(decorators.iter().any(|d| d.contains("RequestMapping")));
        } else {
            panic!("Could not find class declaration in Java code");
        }
    }

    #[test]
    fn test_extract_decorators_typescript() {
        let code = r#"
@Component({ selector: 'app-root' })
class AppComponent {
}
"#;
        let lang = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        if let Some(class_node) = find_class(tree.root_node()) {
            let decorators = extract_decorators(class_node, code.as_bytes(), "typescript");
            assert_eq!(decorators.len(), 1);
            assert!(decorators[0].contains("Component"));
        } else {
            panic!("Could not find class declaration in TypeScript code");
        }
    }

    /// Decorators written before `export` belong to the exported class.
    #[test]
    fn test_extract_decorators_typescript_exported_class() {
        let code =
            "@Injectable()\n@Component({ selector: 'app-root' })\nexport class AppComponent {}\n";
        let lang = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();
        let class_node = find_class(tree.root_node()).expect("class declaration");
        assert_eq!(
            extract_decorators(class_node, code.as_bytes(), "typescript"),
            vec!["@Injectable()", "@Component({ selector: 'app-root' })"]
        );
    }

    /// `(method name, decorators)` of every `method_definition` in `code`.
    fn method_decorators(code: &str, lang: tree_sitter::Language) -> Vec<(String, Vec<String>)> {
        fn walk(node: Node<'_>, source: &[u8], out: &mut Vec<(String, Vec<String>)>) {
            if node.kind() == "method_definition"
                && let Some(name) = node.child_by_field_name("name")
            {
                out.push((
                    node_text(name, source),
                    extract_decorators(node, source, "typescript"),
                ));
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk(child, source, out);
            }
        }
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();
        let mut out = Vec::new();
        walk(tree.root_node(), code.as_bytes(), &mut out);
        out
    }

    /// Issue #47: a class member takes only the decorators written directly
    /// before it, never those of an earlier member.
    #[test]
    fn test_typescript_member_decorators_do_not_leak() {
        let code = r#"
export class CartStore {
  constructor() { makeObservable(this); }
  helper(): void {}
  @computed
  get total(): number { return 1; }
  get plain(): number { return 2; }
  @action
  // the action resets the cart
  @bound
  reset(): void {}
  update(): void {}
}
"#;
        let expected: Vec<(String, Vec<String>)> = [
            ("constructor", vec![]),
            ("helper", vec![]),
            ("total", vec!["@computed"]),
            ("plain", vec![]),
            ("reset", vec!["@action", "@bound"]),
            ("update", vec![]),
        ]
        .into_iter()
        .map(|(name, decorators)| {
            (
                name.to_string(),
                decorators.into_iter().map(str::to_string).collect(),
            )
        })
        .collect();
        for lang in [
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            tree_sitter_typescript::LANGUAGE_TSX,
        ] {
            assert_eq!(method_decorators(code, lang.into()), expected);
        }
    }

    #[test]
    fn test_extract_decorators_csharp() {
        let code = r#"
[Obsolete("Use V2")]
class UserService {
}
"#;
        let lang = tree_sitter_c_sharp::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        if let Some(class_node) = find_class(tree.root_node()) {
            let decorators = extract_decorators(class_node, code.as_bytes(), "csharp");
            assert_eq!(decorators.len(), 1);
            assert!(decorators[0].contains("Obsolete"));
        } else {
            panic!("Could not find class declaration in C# code");
        }
    }
}
