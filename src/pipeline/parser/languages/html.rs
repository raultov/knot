//! HTML/Angular template extraction for custom elements and attributes.
//!
//! Handles:
//! - HTML id and class attributes
//! - Custom HTML elements (Web Components, Angular components)
//! - HTML file imports (<script> and <link> tags)
//! - Phase 4 cross-language linking

use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// Extract the name and trimmed value from an attribute node.
/// Returns (attr_name, attr_value).
fn parse_html_attribute_node(attr_node: Node<'_>, source: &[u8]) -> (String, String) {
    let mut attr_name = String::new();
    let mut attr_value = String::new();

    for attr_part in attr_node.children(&mut attr_node.walk()) {
        match attr_part.kind() {
            "attribute_name" => {
                attr_name =
                    String::from_utf8_lossy(&source[attr_part.start_byte()..attr_part.end_byte()])
                        .to_string();
            }
            "quoted_attribute_value" => {
                let raw_value =
                    String::from_utf8_lossy(&source[attr_part.start_byte()..attr_part.end_byte()])
                        .to_string();
                attr_value = raw_value
                    .trim_start_matches('"')
                    .trim_start_matches('\'')
                    .trim_end_matches('"')
                    .trim_end_matches('\'')
                    .to_string();
            }
            _ => {}
        }
    }

    (attr_name, attr_value)
}

/// Extract id and class attributes from HTML elements
#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn extract_html_attribute(
    attr_node: Node<'_>,
    source: &[u8],
    entities: &mut Vec<ParsedEntity>,
    line: usize,
    file_path: &str,
    repo_name: &str,
) {
    // Find attribute_name child
    let mut attr_name = String::new();
    let mut attr_value = String::new();

    let mut child = attr_node.child(0);
    while let Some(c) = child {
        match c.kind() {
            "attribute_name" => {
                attr_name = node_text(c, source);
            }
            "quoted_attribute_value" => {
                // Extract the actual value (without quotes)
                let mut value_child = c.child(0);
                while let Some(vc) = value_child {
                    if vc.kind() == "attribute_value" {
                        attr_value = node_text(vc, source);
                        break;
                    }
                    value_child = vc.next_sibling();
                }
            }
            _ => {}
        }
        child = c.next_sibling();
    }

    if attr_name == "id" && !attr_value.is_empty() {
        entities.push(ParsedEntity::new(
            attr_value.clone(),
            EntityKind::HtmlId,
            format!("#{}", attr_value),
            None,
            None,
            "html",
            file_path,
            line,
            line,
            None,
            repo_name,
        ));
    } else if attr_name == "class" && !attr_value.is_empty() {
        for class_name in attr_value.split_whitespace() {
            if !class_name.is_empty() {
                entities.push(ParsedEntity::new(
                    class_name,
                    EntityKind::HtmlClass,
                    format!(".{}", class_name),
                    None,
                    None,
                    "html",
                    file_path,
                    line,
                    line,
                    None,
                    repo_name,
                ));
            }
        }
    }
}

/// Recursively extract custom elements and attributes from HTML AST
fn extract_html_elements(
    node: Node<'_>,
    source: &[u8],
    entities: &mut Vec<ParsedEntity>,
    file_path: &str,
    repo_name: &str,
) {
    if node.kind() == "element" {
        let line = node.start_position().row + 1;

        // Extract start_tag and its children
        let mut child = node.child(0);
        while let Some(c) = child {
            if c.kind() == "start_tag" {
                // Find tag_name and attributes
                let mut tag_child = c.child(0);
                while let Some(tc) = tag_child {
                    match tc.kind() {
                        "tag_name" => {
                            let tag_name = node_text(tc, source);
                            #[expect(
                                clippy::excessive_nesting,
                                reason = "function is verbose but correct — extraction deferred"
                            )]
                            if tag_name.contains('-') {
                                // Web Component / Angular Component
                                entities.push(ParsedEntity::new(
                                    tag_name.clone(),
                                    EntityKind::HtmlElement,
                                    format!("<{}>", tag_name),
                                    None,
                                    None,
                                    "html",
                                    file_path,
                                    line,
                                    line,
                                    None,
                                    repo_name,
                                ));
                            }
                        }
                        "attribute" => {
                            extract_html_attribute(
                                tc, source, entities, line, file_path, repo_name,
                            );
                        }
                        _ => {}
                    }
                    tag_child = tc.next_sibling();
                }
            }
            child = c.next_sibling();
        }
    }

    // Recurse to children
    let mut child = node.child(0);
    while let Some(c) = child {
        extract_html_elements(c, source, entities, file_path, repo_name);
        child = c.next_sibling();
    }
}

/// Extract entities from HTML files (Angular templates, Web Components)
pub(crate) fn extract_entities_html(
    root: Node<'_>,
    source: &[u8],
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    extract_html_elements(root, source, &mut entities, file_path, repo_name);
    // Phase 4: Extract HTML file imports (<script src> and <link href>)
    extract_html_file_imports(root, source, &mut entities, file_path, repo_name);
    entities
}

/// Process HTML capture names (html_id_value, html_class_value, etc.)
/// and extract entity information.
///
/// Returns (name, kind, start_line) or None if not a named entity.
pub(crate) fn handle_html_capture(
    cap_name: &str,
    text: &str,
    node: Node<'_>,
) -> Option<(String, EntityKind, usize)> {
    let start_line = node.start_position().row + 1;

    match cap_name {
        "html_id_value" => {
            let clean_id = text
                .trim_start_matches('"')
                .trim_start_matches('\'')
                .trim_end_matches('"')
                .trim_end_matches('\'')
                .to_string();
            Some((clean_id, EntityKind::HtmlId, start_line))
        }
        "html_class_value" => {
            let clean_class = text
                .trim_start_matches('"')
                .trim_start_matches('\'')
                .trim_end_matches('"')
                .trim_end_matches('\'')
                .to_string();
            if !clean_class.is_empty() {
                Some((clean_class, EntityKind::HtmlClass, start_line))
            } else {
                None
            }
        }
        "html_element_name" => Some((text.to_string(), EntityKind::HtmlElement, start_line)),
        _ => None,
    }
}

fn extract_script_imports(
    node: Node<'_>,
    source: &[u8],
    entities: &mut Vec<ParsedEntity>,
    file_path: &str,
    repo_name: &str,
) {
    for child in node.children(&mut node.walk()) {
        if child.kind() == "start_tag" {
            for attr_child in child.children(&mut child.walk()) {
                if attr_child.kind() == "attribute" {
                    let (attr_name, attr_value) = parse_html_attribute_node(attr_child, source);

                    if attr_name == "src" && !attr_value.is_empty() {
                        let line = attr_child.start_position().row + 1;
                        let mut entity = ParsedEntity::new(
                            format!("import({})", attr_value),
                            EntityKind::Function,
                            format!("{}::import({})", file_path, attr_value),
                            None,
                            None,
                            "html",
                            file_path,
                            line,
                            line,
                            None,
                            repo_name,
                        );
                        entity
                            .reference_intents
                            .push(ReferenceIntent::HtmlFileImport {
                                file_path: attr_value,
                                line: attr_child.start_position().row + 1,
                            });
                        entities.push(entity);
                    }
                }
            }
        }
    }
}

fn find_tag_name(node: Node<'_>, source: &[u8]) -> String {
    if let Some(start_tag) = node.child(0).filter(|n| n.kind() == "start_tag") {
        let mut found_tag = String::new();
        for child in start_tag.children(&mut start_tag.walk()) {
            if child.kind() == "tag_name" {
                found_tag = String::from_utf8_lossy(&source[child.start_byte()..child.end_byte()])
                    .to_string();
                break;
            }
        }
        found_tag
    } else {
        String::new()
    }
}

fn collect_link_attributes(node: Node<'_>, source: &[u8]) -> (bool, String) {
    let mut is_stylesheet = false;
    let mut href_value = String::new();

    for child in node.children(&mut node.walk()) {
        if child.kind() == "start_tag" {
            for attr_child in child.children(&mut child.walk()) {
                if attr_child.kind() == "attribute" {
                    let (attr_name, attr_value) = parse_html_attribute_node(attr_child, source);

                    if attr_name == "rel" && attr_value.contains("stylesheet") {
                        is_stylesheet = true;
                    }
                    if attr_name == "href" {
                        href_value = attr_value;
                    }
                }
            }
        }
    }

    (is_stylesheet, href_value)
}

fn extract_link_stylesheet_imports(
    node: Node<'_>,
    source: &[u8],
    entities: &mut Vec<ParsedEntity>,
    file_path: &str,
    repo_name: &str,
) {
    let tag_name = find_tag_name(node, source);

    if tag_name == "link" {
        let (is_stylesheet, href_value) = collect_link_attributes(node, source);

        if is_stylesheet && !href_value.is_empty() {
            let line = node.start_position().row + 1;
            let mut entity = ParsedEntity::new(
                format!("import({})", href_value),
                EntityKind::Constant,
                format!("{}::import({})", file_path, href_value),
                None,
                None,
                "html",
                file_path,
                line,
                line,
                None,
                repo_name,
            );
            entity
                .reference_intents
                .push(ReferenceIntent::CssFileImport {
                    file_path: href_value,
                    line: node.start_position().row + 1,
                });
            entities.push(entity);
        }
    }
}

/// Extract HTML file imports (<script src="..."> and <link rel="stylesheet" href="...">)
/// for cross-language linking.
///
/// This creates reference intents that link HTML files to imported JavaScript and CSS files,
/// enabling queries like "which HTML files import this JavaScript file?"
fn extract_html_file_imports(
    node: Node<'_>,
    source: &[u8],
    entities: &mut Vec<ParsedEntity>,
    file_path: &str,
    repo_name: &str,
) {
    if node.kind() == "script_element" {
        extract_script_imports(node, source, entities, file_path, repo_name);
    } else if node.kind() == "element" {
        extract_link_stylesheet_imports(node, source, entities, file_path, repo_name);
    }

    // Recursively process all children
    let mut child = node.child(0);
    while let Some(c) = child {
        extract_html_file_imports(c, source, entities, file_path, repo_name);
        child = c.next_sibling();
    }
}

/// The repo-relative paths the `src` of a `<script>` or the `href` of a
/// stylesheet `<link>` of `html_file` (repo-relative) may name, in the order
/// they are tried (issue #142). A relative reference is taken from the HTML
/// file's directory; a root-relative one (`/js/app.js`) from that directory
/// and each one above it up to the repository root, since the site's root
/// may be any of them. A URL with a scheme or a host (`https://…`,
/// `//cdn…`, `data:…`) names no file of the repository, nor does a
/// reference leaving it. The query and the fragment are dropped.
pub(crate) fn import_target_candidates(html_file: &str, reference: &str) -> Vec<String> {
    let reference = reference.trim();
    let reference = reference.split(['?', '#']).next().unwrap_or_default();
    let has_scheme = reference
        .split('/')
        .next()
        .is_some_and(|first| first.contains(':'));
    if reference.is_empty() || reference.starts_with("//") || has_scheme {
        return Vec::new();
    }
    let mut directory: Vec<&str> = html_file.split('/').collect();
    directory.pop();
    let bases: Vec<&[&str]> = match reference.strip_prefix('/') {
        Some(_) => (0..=directory.len())
            .rev()
            .map(|depth| &directory[..depth])
            .collect(),
        None => vec![&directory[..]],
    };
    let mut candidates: Vec<String> = Vec::new();
    for base in bases {
        if let Some(path) = join_reference(base, reference)
            && !candidates.contains(&path)
        {
            candidates.push(path);
        }
    }
    candidates
}

/// `reference` taken from the directory `base`; `None` when it leaves the
/// repository or names its root.
fn join_reference(base: &[&str], reference: &str) -> Option<String> {
    let mut segments: Vec<&str> = base.to_vec();
    for segment in reference.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            name => segments.push(name),
        }
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

/// The files each HTML file of `entities` imports a script or a stylesheet
/// from, found or not: a change to one re-parses the HTML file, so its
/// import edges follow the imported file's first entity, or the file
/// itself once it is added (issue #142).
pub(crate) fn import_dependencies(
    entities: &[ParsedEntity],
) -> crate::pipeline::state::FileDependencies {
    let mut dependencies = crate::pipeline::state::FileDependencies::new();
    for entity in entities {
        for intent in &entity.reference_intents {
            let (ReferenceIntent::HtmlFileImport { file_path, .. }
            | ReferenceIntent::CssFileImport { file_path, .. }) = intent
            else {
                continue;
            };
            let candidates = import_target_candidates(&entity.file_path, file_path);
            if !candidates.is_empty() {
                dependencies
                    .entry(entity.file_path.clone())
                    .or_default()
                    .extend(candidates);
            }
        }
    }
    dependencies
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_references_are_taken_from_the_html_file() {
        assert_eq!(
            import_target_candidates("index.html", "js/app.js"),
            ["js/app.js"]
        );
        assert_eq!(
            import_target_candidates("site/pages/a.html", "../css/site.css?v=3#top"),
            ["site/css/site.css"]
        );
        assert_eq!(
            import_target_candidates("site/index.html", "./app.js"),
            ["site/app.js"]
        );
        assert_eq!(
            import_target_candidates("public/pages/a.html", "/js/app.js"),
            ["public/pages/js/app.js", "public/js/app.js", "js/app.js"]
        );
        assert_eq!(
            import_target_candidates("index.html", "/js/app.js"),
            ["js/app.js"]
        );
    }

    #[test]
    fn urls_and_references_leaving_the_repository_name_no_file() {
        for reference in [
            "https://cdn.example.com/app.js",
            "//cdn.example.com/app.js",
            "data:text/javascript,alert(1)",
            "",
            "  ",
            "?v=1",
            "../app.js",
            "/",
        ] {
            assert!(
                import_target_candidates("index.html", reference).is_empty(),
                "{reference:?}"
            );
        }
    }

    #[test]
    fn an_html_file_depends_on_the_files_it_imports() {
        let source = "<html><head><link rel=\"stylesheet\" href=\"css/site.css\">\
                      <script src=\"/js/app.js\"></script>\
                      <script src=\"https://cdn.example.com/x.js\"></script></head></html>";
        let tree = parse_html_snippet(source);
        let entities =
            extract_entities_html(tree.root_node(), source.as_bytes(), "web/index.html", "r");
        let dependencies = import_dependencies(&entities);
        assert_eq!(
            dependencies
                .get("web/index.html")
                .map(|files| files.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["js/app.js", "web/css/site.css", "web/js/app.js"])
        );
        assert_eq!(dependencies.len(), 1);
    }

    fn parse_html_snippet(source: &str) -> tree_sitter::Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_html::LANGUAGE.into())
            .expect("Failed to load HTML grammar");
        parser.parse(source, None).expect("Failed to parse HTML")
    }

    #[test]
    fn test_extract_custom_elements() {
        let source = r#"
<app-user-profile id="profile-main" class="card shadow">
  <p>User content</p>
</app-user-profile>
        "#;

        let tree = parse_html_snippet(source);
        let entities = extract_entities_html(
            tree.root_node(),
            source.as_bytes(),
            "/test/template.html",
            "test_repo",
        );

        // Should find 1 custom element, 1 id, and 2 classes
        let elements: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlElement)
            .collect();
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].name, "app-user-profile");

        let ids: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlId)
            .collect();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].name, "profile-main");

        let classes: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlClass)
            .collect();
        assert_eq!(classes.len(), 2);
        assert!(classes.iter().any(|c| c.name == "card"));
        assert!(classes.iter().any(|c| c.name == "shadow"));
    }

    #[test]
    fn test_extract_id_attributes() {
        let source = r#"<div id="app-root" class="container">Content</div>"#;

        let tree = parse_html_snippet(source);
        let entities = extract_entities_html(
            tree.root_node(),
            source.as_bytes(),
            "/test/index.html",
            "test_repo",
        );

        let ids: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlId)
            .collect();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].name, "app-root");
        assert_eq!(ids[0].fqn, "#app-root");
    }

    #[test]
    fn test_split_class_attributes() {
        let source = r#"<div class="btn btn-primary btn-lg">Button</div>"#;

        let tree = parse_html_snippet(source);
        let entities = extract_entities_html(
            tree.root_node(),
            source.as_bytes(),
            "/test/button.html",
            "test_repo",
        );

        let classes: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlClass)
            .collect();
        assert_eq!(classes.len(), 3);
        assert!(classes.iter().any(|c| c.name == "btn"));
        assert!(classes.iter().any(|c| c.name == "btn-primary"));
        assert!(classes.iter().any(|c| c.name == "btn-lg"));

        // Verify FQN format
        assert!(classes.iter().all(|c| c.fqn.starts_with('.')));
    }

    #[test]
    fn test_ignore_standard_html_elements() {
        let source = r#"<div><span>Content</span></div>"#;

        let tree = parse_html_snippet(source);
        let entities = extract_entities_html(
            tree.root_node(),
            source.as_bytes(),
            "/test/standard.html",
            "test_repo",
        );

        // No custom elements (div, span have no hyphens)
        let elements: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlElement)
            .collect();
        assert_eq!(elements.len(), 0);
    }

    #[test]
    fn test_extract_multiple_custom_elements() {
        let source = r#"
<my-header id="header">
  <my-nav class="main-nav"></my-nav>
</my-header>
<my-footer class="footer sticky"></my-footer>
        "#;

        let tree = parse_html_snippet(source);
        let entities = extract_entities_html(
            tree.root_node(),
            source.as_bytes(),
            "/test/layout.html",
            "test_repo",
        );

        let elements: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlElement)
            .collect();
        assert_eq!(elements.len(), 3);
        assert!(elements.iter().any(|e| e.name == "my-header"));
        assert!(elements.iter().any(|e| e.name == "my-nav"));
        assert!(elements.iter().any(|e| e.name == "my-footer"));

        let ids: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlId)
            .collect();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].name, "header");

        let classes: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HtmlClass)
            .collect();
        assert_eq!(classes.len(), 3);
        assert!(classes.iter().any(|c| c.name == "main-nav"));
        assert!(classes.iter().any(|c| c.name == "footer"));
        assert!(classes.iter().any(|c| c.name == "sticky"));
    }

    #[test]
    fn test_html_markup_entities_uuids_are_deterministic() {
        let source = r#"
<my-element id="my-id" class="class1 class2"></my-element>
        "#;
        let tree1 = parse_html_snippet(source);
        let entities1 = extract_entities_html(
            tree1.root_node(),
            source.as_bytes(),
            "index.html",
            "test_repo",
        );

        let tree2 = parse_html_snippet(source);
        let entities2 = extract_entities_html(
            tree2.root_node(),
            source.as_bytes(),
            "index.html",
            "test_repo",
        );

        assert_eq!(entities1.len(), 4); // 1 element, 1 id, 2 classes
        assert_eq!(entities1.len(), entities2.len());

        for (e1, e2) in entities1.iter().zip(entities2.iter()) {
            assert_eq!(
                e1.uuid, e2.uuid,
                "UUID should be deterministic for entity {}",
                e1.name
            );
        }
    }
}
