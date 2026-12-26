use crate::models::{CREATION_RECEIVER, CallIntent, ImportScope, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::declared_types::java::{inner_creation, type_path};
use crate::pipeline::parser::utils::{
    collect_recursive_call_intents, is_capitalized, node_text, push_calls, types_of_path,
};
use tree_sitter::Node;

/// Recursively extract all call intents from Java.
pub(crate) fn collect_all_reference_intents_java(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let byte_pos = node.start_byte();
    let line = node.start_position().row + 1;

    match node.kind() {
        "method_invocation" | "object_creation_expression" | "method_reference" => {
            // Use non-recursive extraction to avoid double-processing children
            // (this function already handles recursion via the child loop below)
            let call_intents = extract_single_call_intent_java(node, source, types);
            for call in call_intents {
                intents.push((
                    ReferenceIntent::Call {
                        method: call.method,
                        receiver: call.receiver,
                        line,
                        arg_count: call.arg_count,
                    },
                    byte_pos,
                ));
            }
        }
        "marker_annotation" | "annotation" => {
            // Extract annotation references (e.g., @Component, @Autowired)
            let mut annotation_refs = Vec::new();
            extract_identifiers_from_annotation(node, source, &mut annotation_refs, line);
            for ref_intent in annotation_refs {
                intents.push((ref_intent, byte_pos));
            }
        }
        "type_identifier" => {
            // Extract type references (e.g., constructor parameters, field types)
            let type_name = node_text(node, source);
            // Only capture capitalized identifiers (likely classes/interfaces)
            if type_name.chars().next().is_some_and(|c| c.is_uppercase()) {
                intents.push((ReferenceIntent::TypeReference { type_name, line }, byte_pos));
            }
        }
        "import_declaration" => {
            collect_import_intents_java(node, source, intents, byte_pos, line);
        }
        _ => {}
    }

    // Recursively process children
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_all_reference_intents_java(child, source, types, intents);
    }
}

fn collect_import_intents_java(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
) {
    let has_wildcard = node
        .children(&mut node.walk())
        .any(|c| c.kind() == "asterisk");
    if has_wildcard {
        return;
    }

    let is_static = node
        .children(&mut node.walk())
        .any(|c| c.kind() == "static");

    let mut idents: Vec<String> = Vec::new();
    fn collect_scoped_idents(n: Node<'_>, source: &[u8], out: &mut Vec<String>) {
        let mut child = n.child(0);
        while let Some(c) = child {
            if c.kind() == "identifier" {
                out.push(node_text(c, source));
            } else if c.kind() == "scoped_identifier" {
                collect_scoped_idents(c, source, out);
            }
            child = c.next_sibling();
        }
    }

    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == "scoped_identifier" {
            collect_scoped_idents(c, source, &mut idents);
            break;
        }
        child = c.next_sibling();
    }

    if idents.is_empty() {
        return;
    }

    // The whole path: the file may give the name to another type.
    let path = idents.join(".");
    let imported_type = |path: &str| {
        let name = path.rsplit('.').next().unwrap_or(path);
        is_capitalized(name).then(|| ReferenceIntent::TypeReference {
            type_name: path.to_string(),
            line,
        })
    };
    match path.rsplit_once('.').filter(|_| is_static) {
        Some((class, _)) => {
            intents.extend(imported_type(class).map(|class| (class, byte_pos)));
            let member = ReferenceIntent::ValueReference {
                value_name: path,
                line,
            };
            intents.push((member, byte_pos));
        }
        None => intents.extend(imported_type(&path).map(|imported| (imported, byte_pos))),
    }
}

/// Extract annotation references from Java annotations (e.g., @Component, @Autowired).
///
/// Recursively searches for `marker_annotation` and `annotation` nodes and extracts
/// capitalized identifiers (likely class/component names) as TypeReference intents.
///
/// Example:
/// ```java
/// @Configuration
/// @ComponentScan(basePackageClasses = {AppConfig.class, SecurityConfig.class})
/// public class AppModule {}
/// ```
///
/// This will extract: AppConfig, SecurityConfig
pub(crate) fn extract_annotation_references(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = node.start_position().row + 1;

    // If this is an annotation node, extract references from its arguments
    if matches!(node.kind(), "marker_annotation" | "annotation") {
        extract_identifiers_from_annotation(node, source, intents, line);
    }

    // Recursively process children
    let mut child = node.child(0);
    while let Some(c) = child {
        extract_annotation_references(c, source, intents);
        child = c.next_sibling();
    }
}

/// Extract capitalized identifiers from annotation arguments (likely class references).
/// The annotation itself and the types of its arguments keep the package they
/// are written with (`@qa.ann.Audit`, issue #229).
fn extract_identifiers_from_annotation(
    annotation_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    // Recursively scan all children for identifiers
    let mut child = annotation_node.child(0);
    while let Some(c) = child {
        match c.kind() {
            "scoped_identifier" | "scoped_type_identifier" => {
                let types = types_of_path(&node_text(c, source)).into_iter();
                intents.extend(
                    types.map(|type_name| ReferenceIntent::TypeReference { type_name, line }),
                );
            }
            "identifier" | "type_identifier" => {
                let name = node_text(c, source);
                // Only capture capitalized identifiers (likely classes/components)
                if name.chars().next().is_some_and(|ch| ch.is_uppercase()) {
                    intents.push(ReferenceIntent::TypeReference {
                        type_name: name,
                        line,
                    });
                }
            }
            _ => {
                // Recurse into nested structures (objects, arrays, etc.)
                extract_identifiers_from_annotation(c, source, intents, line);
            }
        }
        child = c.next_sibling();
    }
}

/// Extract reference intents from a Java method body.
pub(crate) fn extract_reference_intents_java(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_java(node, source, types, &mut calls);
    push_calls(calls, intents);
}

/// Extract method invocation call intents from a Java method body.
pub(crate) fn extract_call_intents_java(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
) {
    collect_recursive_call_intents(node, intents, &|node| {
        extract_single_call_intent_java(node, source, types)
    });
}

/// Number of arguments of a `method_invocation` (comments excluded).
fn argument_count(invocation: Node<'_>) -> Option<usize> {
    let args = invocation.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    let count = args
        .named_children(&mut cursor)
        .filter(|c| !matches!(c.kind(), "line_comment" | "block_comment"))
        .count();
    Some(count)
}

/// The receiver of a call on `super`, naming the type it starts from
/// (`resolve_super_call`, issue #221): the type `qualifier` names
/// (`Left.super.save()`), or the one an anonymous class is created from
/// (`new Thread() { … }`).
fn super_receiver(super_node: Node<'_>, qualifier: Option<Node<'_>>, source: &[u8]) -> String {
    if let Some(qualifier) = qualifier {
        return format!("super@{}", node_text(qualifier, source));
    }
    let class_body = std::iter::successors(super_node.parent(), Node::parent).find(|node| {
        matches!(
            node.kind(),
            "class_body" | "interface_body" | "enum_body_declarations"
        )
    });
    let created = class_body
        .and_then(|body| body.parent())
        .filter(|owner| owner.kind() == "object_creation_expression")
        .and_then(|creation| creation.child_by_field_name("type"))
        .and_then(|created| type_path(created, source));
    match created {
        Some(name) => format!("super<{name}>"),
        None => "super".to_string(),
    }
}

/// The creation of an object of the type `path` names, at `node`.
fn creation_intent(node: Node<'_>, path: String, types: &DeclaredTypes) -> Option<CallIntent> {
    let (receiver, method) = match path.rsplit_once('.') {
        Some((outer, name)) => (
            Some(format!("{CREATION_RECEIVER} {outer}")),
            name.to_string(),
        ),
        None => (types.of_object(None, &path, node.start_byte()), path),
    };
    Some(CallIntent {
        method,
        receiver,
        line: node.start_position().row + 1,
        arg_count: None,
    })
}

/// The call intent of a `method_invocation`.
fn method_invocation_intent(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let object = node.child_by_field_name("object");
    let mut cursor = node.walk();
    let super_node = node
        .children(&mut cursor)
        .find(|child| child.kind() == "super");
    let receiver = match (super_node, object) {
        // `Left.super.save()` or `super.save()`
        (Some(super_node), object) => {
            let qualifier = object.filter(|object| object.kind() != "super");
            Some(super_receiver(super_node, qualifier, source))
        }
        (None, object) => object.map(|object| types.receiver(object, source)),
    };
    let method = node_text(node.child_by_field_name("name")?, source);
    let receiver = types.of_object(receiver, &method, node.start_byte());
    Some(CallIntent {
        method,
        receiver,
        line: node.start_position().row + 1,
        arg_count: argument_count(node),
    })
}

/// The call intent of a `method_reference`: `this::save`, `Item::name`,
/// `Item::new`.
fn method_reference_intent(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let mut cursor = node.walk();
    let parts: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
    let is_constructor = node
        .children(&mut node.walk())
        .any(|child| child.kind() == "new");
    if is_constructor {
        return creation_intent(node, type_path(*parts.first()?, source)?, types);
    }
    let method = parts.last().filter(|name| name.kind() == "identifier")?;
    let receiver = match parts.as_slice() {
        [object, _] if object.kind() == "super" => super_receiver(*object, None, source),
        [qualifier, object, _] if object.kind() == "super" => {
            super_receiver(*object, Some(*qualifier), source)
        }
        [object, ..] => types.receiver(*object, source),
        [] => return None,
    };
    let method = node_text(*method, source);
    Some(CallIntent {
        receiver: types.of_object(Some(receiver), &method, node.start_byte()),
        method,
        line: node.start_position().row + 1,
        arg_count: None,
    })
}

/// Extract call intents from a SINGLE Java node without recursive descent.
///
/// This is the non-recursive version of `extract_call_intents_java`,
/// designed to be used in contexts where the caller already handles tree traversal
/// (e.g., the fallback pass in `collect_all_reference_intents_java`).
///
/// By extracting only the current node's intent, we avoid double-processing children
/// that would cause duplicate CALLS with incorrect byte_pos/line attribution.
pub(crate) fn extract_single_call_intent_java(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Vec<CallIntent> {
    let intent = match node.kind() {
        "method_invocation" => method_invocation_intent(node, source, types),
        "method_reference" => method_reference_intent(node, source, types),
        "object_creation_expression" => match inner_creation(node) {
            // `outer.new Inner()`
            Some((outer, inner)) => types
                .inner_type(outer, inner, source)
                .map(|path| path.trim_matches(['<', '>']).to_string()),
            None => node
                .child_by_field_name("type")
                .and_then(|created| type_path(created, source)),
        }
        .and_then(|path| creation_intent(node, path, types)),
        _ => None,
    };
    intent.into_iter().collect()
}

pub(crate) fn extract_package_name(root: Node<'_>, source: &[u8]) -> Option<String> {
    let mut child = root.child(0);
    while let Some(c) = child {
        if c.kind() == "package_declaration" {
            let mut pkg_child = c.child(0);
            while let Some(pc) = pkg_child {
                if pc.kind() == "identifier" || pc.kind() == "scoped_identifier" {
                    return Some(node_text(pc, source));
                }
                pkg_child = pc.next_sibling();
            }
        }
        child = c.next_sibling();
    }
    None
}

/// The file's package, single-type imports and on-demand imports. Static
/// imports name members, not types: they are kept apart, for the route
/// constants they bring in (issue #80).
pub(crate) fn extract_import_scope(root: Node<'_>, source: &[u8]) -> ImportScope {
    let mut scope = ImportScope {
        package: extract_package_name(root, source),
        ..ImportScope::default()
    };
    for import in root
        .children(&mut root.walk())
        .filter(|c| c.kind() == "import_declaration")
    {
        let parts: Vec<Node<'_>> = import.children(&mut import.walk()).collect();
        let Some(path) = parts
            .iter()
            .find(|p| matches!(p.kind(), "scoped_identifier" | "identifier"))
            .map(|p| node_text(*p, source).split_whitespace().collect::<String>())
        else {
            continue;
        };
        let is_static = parts.iter().any(|p| p.kind() == "static");
        let (singles, on_demand) = if is_static {
            (&mut scope.static_imports, &mut scope.static_wildcards)
        } else {
            (&mut scope.imports, &mut scope.wildcards)
        };
        if parts.iter().any(|p| p.kind() == "asterisk") {
            on_demand.push(path);
        } else {
            let simple = path.rsplit('.').next().unwrap_or(&path).to_string();
            singles.push((simple, path));
        }
    }
    scope
}

pub(crate) fn extract_class_inheritance_java(
    class_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = class_node.start_position().row + 1;

    let mut child = class_node.child(0);
    while let Some(c) = child {
        match c.kind() {
            "superclass" => {
                extract_type_names_from_children(c, source, |name| {
                    intents.push(ReferenceIntent::Extends { parent: name, line });
                });
            }
            "super_interfaces" => {
                if let Some(type_list) = find_child_by_kind(c, "type_list") {
                    extract_type_names_from_children(type_list, source, |name| {
                        intents.push(ReferenceIntent::Implements {
                            interface: name,
                            line,
                        });
                    });
                }
            }
            "extends_interfaces" => {
                if let Some(type_list) = find_child_by_kind(c, "type_list") {
                    extract_type_names_from_children(type_list, source, |name| {
                        intents.push(ReferenceIntent::Extends { parent: name, line });
                    });
                }
            }
            _ => {}
        }
        child = c.next_sibling();
    }
}

fn extract_type_names_from_children(node: Node<'_>, source: &[u8], mut emit: impl FnMut(String)) {
    let mut child = node.child(0);
    while let Some(c) = child {
        match c.kind() {
            "type_identifier" => {
                emit(node_text(c, source));
            }
            "scoped_type_identifier" => {
                emit(node_text(c, source));
            }
            "generic_type" => {
                if let Some(inner) = c.child(0) {
                    emit(node_text(inner, source));
                }
            }
            _ => {}
        }
        child = c.next_sibling();
    }
}

fn find_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == kind {
            return Some(c);
        }
        child = c.next_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::BUILTIN_RECEIVER;

    /// `(method, arg_count)` of every call intent in `body`.
    fn call_arities(body: &str) -> Vec<(String, Option<usize>)> {
        let code = format!("void test() {{ {body} }}");
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(&code)
            .expect("Failed to parse Java code");
        let mut intents: Vec<CallIntent> = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        intents
            .into_iter()
            .map(|i| (i.method, i.arg_count))
            .collect()
    }

    /// Issue #35: method invocations carry their argument count so overload
    /// disambiguation can run for Java.
    #[test]
    fn test_method_invocation_carries_arg_count() {
        let arities =
            call_arities("foo.bar(1, 2); baz(); this.qux(a, /* c */ map.get(k)); s.f(x -> x, y);");
        for expected in [
            ("bar", Some(2)),
            ("baz", Some(0)),
            ("qux", Some(2)),
            ("get", Some(1)),
            ("f", Some(2)),
        ] {
            assert!(
                arities.contains(&(expected.0.to_string(), expected.1)),
                "expected {expected:?} in {arities:?}"
            );
        }
    }

    #[test]
    fn test_extract_single_call_intent_java_method_invocation() {
        let code = "void test() { obj.method(); }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        if let Some(invocation) = find_node_in_tree(tree.root_node(), "method_invocation") {
            let code_bytes = code.as_bytes();
            let intents = extract_single_call_intent_java(
                invocation,
                code_bytes,
                &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            );
            assert!(!intents.is_empty());
            assert_eq!(intents[0].method, "method");
            assert_eq!(intents[0].receiver, Some("obj".to_string()));
        }
    }

    #[test]
    fn test_extract_single_call_intent_java_this() {
        let code = "void test() { this.method(); }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        if let Some(invocation) = find_node_in_tree(tree.root_node(), "method_invocation") {
            let code_bytes = code.as_bytes();
            let intents = extract_single_call_intent_java(
                invocation,
                code_bytes,
                &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            );
            assert!(!intents.is_empty());
            assert_eq!(intents[0].method, "method");
            assert_eq!(intents[0].receiver, Some("this".to_string()));
        }
    }

    #[test]
    fn test_extract_call_intents_java_nested() {
        let code = "void test() { obj.method(other.call()); }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<CallIntent> = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code_bytes,
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        // Should find both method and call
        assert!(intents.len() >= 2);
        assert!(intents.iter().any(|i| i.method == "method"));
        assert!(intents.iter().any(|i| i.method == "call"));
    }

    #[test]
    fn test_extract_call_intent_java_field_access() {
        let code = "void test() { this.chatMemory.add(foo); }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<CallIntent> = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code_bytes,
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert!(!intents.is_empty());
        assert_eq!(intents[0].method, "add");
        assert_eq!(intents[0].receiver, Some("this.chatMemory".to_string()));
    }

    fn find_node_in_tree<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
        if node.kind() == kind {
            return Some(node);
        }
        let mut i = 0u32;
        while let Some(child) = node.child(i) {
            if let Some(found) = find_node_in_tree(child, kind) {
                return Some(found);
            }
            i += 1;
        }
        None
    }

    #[test]
    fn test_extract_package_name() {
        let code = "package com.example.app;\n\nclass Foo {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let pkg = extract_package_name(tree.root_node(), code.as_bytes());
        assert_eq!(pkg, Some("com.example.app".to_string()));
    }

    #[test]
    fn test_extract_package_name_none() {
        let code = "class Foo {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let pkg = extract_package_name(tree.root_node(), code.as_bytes());
        assert_eq!(pkg, None);
    }

    #[test]
    fn test_extract_class_inheritance_extends() {
        let code = "class Child extends Parent {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "class_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert_eq!(intents.len(), 1);
        assert!(
            matches!(&intents[0], ReferenceIntent::Extends { parent, .. } if parent == "Parent")
        );
    }

    #[test]
    fn test_extract_class_inheritance_implements() {
        let code = "class Foo implements Bar, Baz {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "class_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert_eq!(intents.len(), 2);
        assert!(
            matches!(&intents[0], ReferenceIntent::Implements { interface, .. } if interface == "Bar")
        );
        assert!(
            matches!(&intents[1], ReferenceIntent::Implements { interface, .. } if interface == "Baz")
        );
    }

    #[test]
    fn test_extract_class_inheritance_generic_stripping() {
        let code = "class Repo implements Repository<User> {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "class_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert_eq!(intents.len(), 1);
        assert!(
            matches!(&intents[0], ReferenceIntent::Implements { interface, .. } if interface == "Repository")
        );
    }

    #[test]
    fn test_extract_interface_extends() {
        let code = "interface Child extends Parent {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "interface_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert_eq!(intents.len(), 1);
        assert!(
            matches!(&intents[0], ReferenceIntent::Extends { parent, .. } if parent == "Parent")
        );
    }

    #[test]
    fn test_extract_class_inheritance_extends_and_implements() {
        let code = "class Admin extends User implements Serializable, Comparable<Admin> {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "class_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert_eq!(intents.len(), 3);
        let extends = crate::pipeline::parser::test_utils::collect_extends(&intents);
        let implements = crate::pipeline::parser::test_utils::collect_implements(&intents);
        assert_eq!(extends, ["User"]);
        assert!(implements.contains(&"Serializable"));
        assert!(implements.contains(&"Comparable"));
    }

    #[test]
    fn test_extract_class_inheritance_no_inheritance() {
        let code = "class Simple {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let class_node = find_node_in_tree(tree.root_node(), "class_declaration").unwrap();
        let mut intents = Vec::new();
        extract_class_inheritance_java(class_node, code.as_bytes(), &mut intents);
        assert!(intents.is_empty());
    }

    #[test]
    fn test_import_class_emits_type_reference() {
        let code = "import com.example.Foo;\n\nclass Bar {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let mut intents = Vec::new();
        collect_all_reference_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_foo = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::TypeReference { type_name, .. } => type_name == "com.example.Foo",
            _ => false,
        });
        assert!(
            has_foo,
            "Should emit TypeReference for Foo from import, got: {:?}",
            intents
        );
    }

    #[test]
    fn test_import_static_emits_type_and_value_reference() {
        let code = "import static com.example.Util.helper;\n\nclass Bar {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let mut intents = Vec::new();
        collect_all_reference_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_util = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::TypeReference { type_name, .. } => type_name == "com.example.Util",
            _ => false,
        });
        let has_helper = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::ValueReference { value_name, .. } => {
                value_name == "com.example.Util.helper"
            }
            _ => false,
        });
        assert!(
            has_util,
            "Should emit TypeReference for Util from static import, got: {:?}",
            intents
        );
        assert!(
            has_helper,
            "Should emit ValueReference for helper from static import, got: {:?}",
            intents
        );
    }

    #[test]
    fn test_import_wildcard_ignored() {
        let code = "import com.example.*;\n\nclass Bar {}";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");
        let mut intents = Vec::new();
        collect_all_reference_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let import_refs: Vec<_> = intents
            .iter()
            .filter(|(i, _)| matches!(i, ReferenceIntent::TypeReference { .. }))
            .collect();
        assert!(
            import_refs.is_empty(),
            "Wildcard import should emit no type references, got: {:?}",
            import_refs
        );
    }

    #[test]
    fn test_field_receiver_resolved_to_declared_type() {
        let code = r#"
            class ReportService {
                private final DataProvider source;
                void build() {
                    source.fetchItems();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "fetchItems")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("DataProvider".to_string()));
    }

    #[test]
    fn test_this_field_receiver_resolved_to_declared_type() {
        let code = r#"
            class ReportService {
                private final DataProvider source;
                void build() {
                    this.source.fetchItems();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "fetchItems")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("DataProvider".to_string()));
    }

    #[test]
    fn test_generic_field_type_stripped() {
        let code = r#"
            class ReportService {
                private List<Item> items;
                void build() {
                    items.size();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "size")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("List".to_string()));
    }

    #[test]
    fn test_scoped_field_type_keeps_its_package() {
        let code = r#"
            class ReportService {
                private com.example.DataProvider source;
                void build() {
                    source.fetch();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "fetch")
            .expect("call intent not found");
        assert_eq!(
            call.receiver,
            Some("<com.example.DataProvider>".to_string())
        );
    }

    #[test]
    fn test_parameter_shadows_field() {
        let code = r#"
            class ReportService {
                private Foo x;
                void build(Bar x) {
                    x.run();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "run")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("Bar".to_string()));
    }

    #[test]
    fn test_local_variable_shadows_field() {
        let code = r#"
            class ReportService {
                private Foo x;
                void build() {
                    Bar x = new Bar();
                    x.run();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "run")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("Bar".to_string()));
    }

    /// `var x = Factory.create()` leaves the type unknown: the receiver is
    /// kept as written (issue #42 types only `var x = new Bar()`).
    #[test]
    fn test_var_local_does_not_substitute() {
        let code = r#"
            class ReportService {
                void build() {
                    var x = Factory.create();
                    x.run();
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "run")
            .expect("call intent not found");
        assert_eq!(call.receiver, Some("x".to_string()));
    }

    #[test]
    fn test_method_reference_on_field() {
        let code = r#"
            class ReportService {
                private DataProvider source;
                void build() {
                    supply(source::fetchGroups);
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "fetchGroups")
            .expect("call intent for method ref not found");
        assert_eq!(call.receiver, Some("DataProvider".to_string()));
    }

    #[test]
    fn test_method_reference_on_type() {
        let code = r#"
            class ReportService {
                void build() {
                    items.forEach(String::toUpperCase);
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "toUpperCase")
            .expect("call intent for method ref not found");
        assert_eq!(call.receiver, Some("String".to_string()));
    }

    #[test]
    fn test_method_reference_this() {
        let code = r#"
            class ReportService {
                void build() {
                    items.forEach(this::process);
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let call = intents
            .iter()
            .find(|i| i.method == "process")
            .expect("call intent for method ref not found");
        assert_eq!(call.receiver, Some("this".to_string()));
    }

    #[test]
    fn test_method_reference_constructor_ignored() {
        let code = r#"
            class ReportService {
                void build() {
                    items.map(Foo::new);
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_new = intents.iter().any(|i| i.method == "new");
        assert!(
            !has_new,
            "Foo::new should not emit Call intent for method 'new'"
        );
    }

    #[test]
    fn test_orphan_pass_uses_field_types_and_method_refs() {
        let code = r#"
            class ReportService {
                private DataProvider source;
                void build() {
                    source.fetchItems();
                    supply(source::fetchGroups);
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        collect_all_reference_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let fetch_items = intents.iter().find(
            |(i, _)| matches!(i, ReferenceIntent::Call { method, .. } if method == "fetchItems"),
        );
        assert!(
            fetch_items.is_some(),
            "fetchItems call intent should be extracted in orphan pass"
        );
        if let Some((ReferenceIntent::Call { receiver, .. }, _)) = fetch_items {
            assert_eq!(receiver.as_deref(), Some("DataProvider"));
        }
        let fetch_groups = intents.iter().find(
            |(i, _)| matches!(i, ReferenceIntent::Call { method, .. } if method == "fetchGroups"),
        );
        assert!(
            fetch_groups.is_some(),
            "fetchGroups method ref should be extracted in orphan pass"
        );
        if let Some((ReferenceIntent::Call { receiver, .. }, _)) = fetch_groups {
            assert_eq!(receiver.as_deref(), Some("DataProvider"));
        }
    }

    /// Receiver recorded for the first call to `method` in `code`.
    fn receiver_of(code: &str, method: &str) -> Option<String> {
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_java(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("java", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        intents
            .into_iter()
            .find(|i| i.method == method)
            .unwrap_or_else(|| panic!("call intent for {method} not found"))
            .receiver
    }

    /// Issue #42: `var x = new Foo<>(…)` types the receiver; any other
    /// initializer leaves it unknown, still shadowing a same-named field.
    #[test]
    fn test_var_receiver_typed_only_by_new() {
        let code = "class A { private Bar r; void m() { var r = new java.util.TreeMap<String, Integer>(); r.put(1); } }";
        assert_eq!(
            receiver_of(code, "put"),
            Some("<java.util.TreeMap>".to_string())
        );
        let code = "class A { private Bar r; void m() { var r = Factory.create(); r.put(1); } }";
        assert_eq!(receiver_of(code, "put"), Some("r".to_string()));
        let code = "class A { void m() { var r = new Foo() { }; r.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("Foo".to_string()));
    }

    /// Issue #126: a member type keeps its outer type, so the resolver can
    /// pin `Outer` through the caller's imports, and the package written with
    /// it.
    #[test]
    fn test_member_type_receiver_keeps_its_outer_type() {
        let outer_zeta = Some("Outer.Zeta".to_string());
        let code = "class A { private Outer.Zeta zeta; void m() { zeta.execute(); } }";
        assert_eq!(receiver_of(code, "execute"), outer_zeta);
        let code = "class A { private qa.zed.Outer.Zeta zeta; void m() { this.zeta.execute(); } }";
        assert_eq!(
            receiver_of(code, "execute"),
            Some("<qa.zed.Outer.Zeta>".to_string())
        );
        let code = "class A { void m() { var z = new Outer.Zeta(); z.execute(); } }";
        assert_eq!(receiver_of(code, "execute"), outer_zeta);
        let code = "class A { void m(java.util.Map.Entry<String, Integer> e) { e.getKey(); } }";
        assert_eq!(
            receiver_of(code, "getKey"),
            Some("<java.util.Map.Entry>".to_string())
        );
        let code = "class A { void m(Outer.inner x) { x.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("x".to_string()));
    }

    /// knot-server#55: a call on a new expression is typed by the type it
    /// creates, as through a `var` it initializes; it had no receiver, so a
    /// homonym in another package left it unbound.
    #[test]
    fn test_call_on_a_new_expression_is_typed_by_the_created_type() {
        for (code, receiver) in [
            (
                "class A { int m() { return new Outer.Zeta().ping(); } }",
                "Outer.Zeta",
            ),
            (
                "class A { int m() { return new Outer.Zeta<String>().ping(); } }",
                "Outer.Zeta",
            ),
            ("class A { int m() { return new Foo<>(1).ping(); } }", "Foo"),
            (
                "class A { int m() { return new Foo() { }.ping(); } }",
                "Foo",
            ),
            (
                "class A { private Bar Foo; int m() { return new Foo().ping(); } }",
                "Foo",
            ),
            ("class A { int m() { return (new Foo()).ping(); } }", "Foo"),
        ] {
            assert_eq!(
                receiver_of(code, "ping"),
                Some(receiver.to_string()),
                "{code}"
            );
        }
        let code = "class A { int m() { return new Foo().make().ping(); } }";
        assert_eq!(receiver_of(code, "make"), Some("Foo".to_string()));
        assert_eq!(receiver_of(code, "ping"), Some("Foo.make()".to_string()));
        // A package written out may name another Outer than the imported
        // one (knot-server#55).
        for (code, created) in [
            (
                "class A { int m() { return new qa.alpha.Outer.Zeta().ping(); } }",
                "<qa.alpha.Outer.Zeta>",
            ),
            (
                "class A { int m() { return new java.util.TreeMap<String, Integer>().ping(); } }",
                "<java.util.TreeMap>",
            ),
        ] {
            let created = Some(created.to_string());
            assert_eq!(receiver_of(code, "ping"), created, "{code}");
        }
    }

    #[test]
    fn test_untyped_lambda_param_shadows_field() {
        let code = "class A { private Foo x; void m() { l.f(x -> x.run()); } }";
        assert_eq!(receiver_of(code, "run"), Some("x".to_string()));
    }

    #[test]
    fn test_inferred_lambda_params_shadow_field() {
        let code = "class A { private Foo x; void m() { l.f((x, y) -> x.run()); } }";
        assert_eq!(receiver_of(code, "run"), Some("x".to_string()));
    }

    #[test]
    fn test_typed_lambda_param_shadows_field() {
        let code = "class A { private Foo x; void m() { l.f((Bar x) -> x.run()); } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_enhanced_for_variable_shadows_field() {
        let code = "class A { private Foo x; void m() { for (Bar x : xs) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_enhanced_for_iterable_expression_sees_field() {
        let code = "class A { private Foo x; void m() { for (Bar x : x.items()) { } } }";
        assert_eq!(receiver_of(code, "items"), Some("Foo".to_string()));
    }

    #[test]
    fn test_var_local_shadows_field() {
        let code = "class A { private Foo x; void m() { var x = Factory.create(); x.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("x".to_string()));
        // A `new` initializer types the local; the field type never applies.
        let code = "class A { private Foo x; void m() { var x = new Bar(); x.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_catch_parameter_shadows_field() {
        let code = "class A { private Foo x; void m() { try { } catch (Bar x) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_multi_catch_parameter_shadows_field_untyped() {
        let code =
            "class A { private Foo x; void m() { try { } catch (Bar | Baz x) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("x".to_string()));
    }

    #[test]
    fn test_for_init_variable_shadows_field() {
        let code = "class A { private Foo x; void m() { for (Bar x = b(); ; ) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_try_resource_shadows_field() {
        let code = "class A { private Foo x; void m() { try (Bar x = o()) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_instanceof_pattern_shadows_field() {
        let code =
            "class A { private Foo x; void m(Object o) { if (o instanceof Bar x) { x.run(); } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_flow_scoped_pattern_does_not_fall_back_to_field() {
        let code = "class A { private Foo x; void m(Object o) { if (!(o instanceof Bar x)) { return; } x.run(); } }";
        assert_ne!(receiver_of(code, "run"), Some("Foo".to_string()));
    }

    #[test]
    fn test_switch_type_pattern_shadows_field() {
        let code = "class A { private Foo x; void m(Object o) { switch (o) { case Bar x -> x.run(); default -> { } } } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_spread_parameter_shadows_field_untyped() {
        let code = "class A { private Foo xs; void m(Bar... xs) { xs.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some(BUILTIN_RECEIVER.to_string()));
    }

    #[test]
    fn test_record_component_resolves_to_declared_type() {
        let code = "record R(Foo src) { void m() { src.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("Foo".to_string()));
    }

    #[test]
    fn test_inner_class_field_shadows_outer_local() {
        let code = "class A { void m() { Foo x = f(); new Runnable() { private Bar x; public void run() { x.go(); } }; } }";
        assert_eq!(receiver_of(code, "go"), Some("Bar".to_string()));
    }

    #[test]
    fn test_this_field_only_looks_at_innermost_class() {
        let code = "class A { private Foo x; void m() { new Runnable() { public void run() { this.x.go(); } }; } }";
        assert_eq!(receiver_of(code, "go"), Some("this.x".to_string()));
    }

    #[test]
    fn test_sibling_block_local_does_not_leak() {
        let code = "class A { private Foo x; void m() { { Bar x = b(); } x.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("Foo".to_string()));
    }

    #[test]
    fn test_conjunction_pattern_shadows_field() {
        let code = "class A { private Foo x; boolean m(Object o) { return o instanceof Bar x && x.run(); } }";
        assert_eq!(receiver_of(code, "run"), Some("Bar".to_string()));
    }

    #[test]
    fn test_array_field_binds_no_type() {
        let code = "class A { private Foo[] xs; void m() { xs.clone(); } }";
        assert_eq!(
            receiver_of(code, "clone"),
            Some(BUILTIN_RECEIVER.to_string())
        );
    }
}
