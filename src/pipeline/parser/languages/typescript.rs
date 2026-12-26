use crate::models::ReferenceIntent;
use crate::pipeline::parser::utils::{
    extract_identifiers_from_decorator, extract_type_references, find_node_value_recursive,
    find_parent_by_kind, is_capitalized, node_text, push_calls, qualified_type,
};
use tree_sitter::Node;

pub(crate) use super::javascript::extract_enum_usages_javascript as extract_enum_usages_typescript;
pub(crate) use super::javascript::extract_jsx_component_invocation;
pub(crate) use super::javascript::extract_single_call_intent_javascript as extract_single_call_intent_typescript;
use super::javascript::{
    DEFAULT_EXPORT, collect_require_destructure_intents, extract_call_intents_javascript,
    extract_member_accesses_javascript, parent_types, passed_member,
};
use crate::pipeline::parser::declared_types::DeclaredTypes;

/// Recursively extract all call intents from TypeScript/TSX, returning (intent, byte_pos) pairs.
pub(crate) fn collect_all_reference_intents_typescript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let byte_pos = node.start_byte();
    let line = node.start_position().row + 1;

    match node.kind() {
        "call_expression" | "new_expression" | "jsx_attribute" => {
            // Use non-recursive extraction to avoid double-processing children
            // (this function already handles recursion via the child loop below)
            let call_intents = extract_single_call_intent_typescript(node, source, types);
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
        "jsx_self_closing_element" | "jsx_opening_element" => {
            let mut call_intents = Vec::new();
            extract_jsx_component_invocation(node, source, &mut call_intents);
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
        "decorator" => {
            // Extract decorator references (e.g., @NgModule({ declarations: [AppComponent] }))
            let mut decorator_refs = Vec::new();
            extract_identifiers_from_decorator(node, source, &mut decorator_refs, line);
            for ref_intent in decorator_refs {
                intents.push((ref_intent, byte_pos));
            }
        }
        "type_identifier" => {
            // Extract type references (e.g., constructor parameters, property types)
            let type_name = node_text(node, source);
            // Only capture capitalized identifiers (likely classes/interfaces)
            if is_capitalized(&type_name) {
                intents.push((ReferenceIntent::TypeReference { type_name, line }, byte_pos));
            }
        }
        "nested_type_identifier" => {
            if let Some(type_name) = qualified_type(node, source) {
                intents.push((ReferenceIntent::TypeReference { type_name, line }, byte_pos));
            }
            return;
        }
        "export_statement" => {
            extract_export_statement_intents(node, source, intents);
        }
        "import_statement" => {
            let is_type_import = node.children(&mut node.walk()).any(|c| c.kind() == "type");
            super::javascript::collect_import_intents_javascript(
                node,
                source,
                intents,
                byte_pos,
                line,
                is_type_import,
            );
        }
        "lexical_declaration" | "variable_declaration" => {
            collect_require_destructure_intents(node, source, intents, byte_pos, line);
        }
        "member_expression" => {
            let passed = passed_member(node, source, types);
            intents.extend(passed.map(|passed| (passed, byte_pos)));
        }
        "identifier" => {
            let reference = value_reference(node, source, types);
            intents.extend(reference.map(|reference| (reference, byte_pos)));
        }
        _ => {}
    }

    // Recursively process children
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_all_reference_intents_typescript(child, source, types, intents);
    }
}

fn extract_export_statement_intents(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    // Handle re-exports: `export { A, B } from './x'`
    if node.child_by_field_name("source").is_none() {
        return;
    }

    let is_type_export = node.children(&mut node.walk()).any(|c| c.kind() == "type");
    let mut clause_child = node.child(0);

    while let Some(c) = clause_child {
        if matches!(c.kind(), "export_clause" | "export_type_clause") {
            process_export_clause_specifiers(c, source, intents, is_type_export);
        }
        clause_child = c.next_sibling();
    }
}

fn process_export_clause_specifiers(
    clause_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    is_type_export: bool,
) {
    let byte_pos = clause_node.start_byte();
    let line = clause_node.start_position().row + 1;
    let mut spec_child = clause_node.child(0);
    while let Some(spec) = spec_child {
        if spec.kind() == "export_specifier"
            && let Some(name_node) = spec.child_by_field_name("name")
        {
            let declared = node_text(name_node, source);
            // The name the file knows it by.
            let name = spec
                .child_by_field_name("alias")
                .map_or_else(|| declared.clone(), |alias| node_text(alias, source));
            if is_capitalized(&declared) || is_capitalized(&name) {
                if is_type_export || clause_node.kind() == "export_type_clause" {
                    intents.push((
                        ReferenceIntent::TypeReference {
                            type_name: name,
                            line,
                        },
                        byte_pos,
                    ));
                } else {
                    intents.push((
                        ReferenceIntent::ValueReference {
                            value_name: name,
                            line,
                        },
                        byte_pos,
                    ));
                }
            }
        }
        spec_child = spec.next_sibling();
    }
}

/// Known JavaScript/TypeScript global builtins that should not generate ValueReference intents.
const TS_GLOBALS: &[&str] = &[
    "Math",
    "JSON",
    "Promise",
    "String",
    "Number",
    "Boolean",
    "Array",
    "Object",
    "Error",
    "Date",
    "RegExp",
    "Map",
    "Set",
    "Symbol",
    "BigInt",
    "WeakMap",
    "WeakSet",
    "Proxy",
    "Reflect",
    "Intl",
    "console",
    "window",
    "document",
    "globalThis",
    "undefined",
    "NaN",
    "Infinity",
    "null",
    "arguments",
    "this",
    "super",
];

/// The reference the capitalized `identifier` makes to a value: none for the
/// name of what is declared or imported there, which `parent` tells, nor for a
/// parameter or a variable of the blocks around it.
fn value_reference(
    identifier: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<ReferenceIntent> {
    let value_name = node_text(identifier, source);
    let is_named = is_capitalized(&value_name)
        && !TS_GLOBALS.contains(&value_name.as_str())
        && !names_what_is_declared(identifier.parent()?, identifier)
        && !types.is_local_value(&value_name, identifier.start_byte());
    let line = identifier.start_position().row + 1;
    is_named.then_some(ReferenceIntent::ValueReference { value_name, line })
}

/// Whether `node` is what `parent` declares, imports or exports by that name,
/// or the key of a property.
fn names_what_is_declared(parent: Node<'_>, node: Node<'_>) -> bool {
    let is_field = |field: &str| parent.child_by_field_name(field).as_ref() == Some(&node);
    match parent.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "class"
        | "interface_declaration"
        | "enum_declaration"
        | "enum_assignment"
        | "internal_module"
        | "module"
        | "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "function_signature"
        | "variable_declarator" => is_field("name"),
        "method_definition"
        | "import_specifier"
        | "export_specifier"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "property_identifier"
        | "shorthand_property_identifier" => true,
        "member_expression" => is_field("property"),
        "pair" => is_field("key"),
        _ => false,
    }
}

/// Recursively extract capitalized identifiers used as values (not types) from TS/JS AST.
///
/// Emits `ValueReference` for capitalized identifiers found in:
/// - Object literal values (`{ key: ClassName }`)
/// - Array elements (`[ClassName]`)
/// - Variable initializers (`const x = ClassName`)
/// - Assignment right-hand side (`x = ClassName`)
/// - Function call arguments (`foo(ClassName)`)
/// - Return statements (`return ClassName`)
/// - Spread elements (`[...arr, ClassName]`)
///
/// Excludes identifiers that are:
/// - Part of a declaration (variable name, class name, function name)
/// - Part of a `member_expression.property` (handled by enum_usages)
/// - Known global builtins
pub(crate) fn extract_value_references_typescript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    if node.kind() == "identifier" {
        intents.extend(value_reference(node, source, types));
        return;
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        extract_value_references_typescript(child, source, types, intents);
    }
}

/// Extract class inheritance (extends/implements) from the declaration of a
/// class, abstract or not, or of an interface.
pub(crate) fn extract_class_inheritance(
    entity_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = entity_node.start_position().row + 1;
    let extends = |parent| ReferenceIntent::Extends { parent, line };
    let implements = |interface| ReferenceIntent::Implements { interface, line };

    let mut cursor = entity_node.walk();
    for clauses in entity_node.named_children(&mut cursor) {
        match clauses.kind() {
            "class_heritage" => {
                let mut cursor = clauses.walk();
                for clause in clauses.named_children(&mut cursor) {
                    let types = types_of_clause(clause, source);
                    match clause.kind() {
                        "extends_clause" => intents.extend(types.map(extends)),
                        "implements_clause" => intents.extend(types.map(implements)),
                        _ => {}
                    }
                }
            }
            "extends_type_clause" => {
                intents.extend(types_of_clause(clauses, source).map(extends));
            }
            _ => {}
        }
    }
}

/// The types a heritage clause names, without their type arguments.
fn types_of_clause(clause: Node<'_>, source: &[u8]) -> impl Iterator<Item = String> {
    let mut cursor = clause.walk();
    let types: Vec<String> = clause
        .named_children(&mut cursor)
        .flat_map(|named| parent_types(named, source))
        .collect();
    types.into_iter()
}

/// Extract reference intents from a TypeScript function/method body (wrapper for backward compatibility).
pub(crate) fn extract_reference_intents_typescript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_javascript(node, source, types, &mut calls);
    push_calls(calls, intents);

    extract_member_accesses_javascript(node, source, types, intents);
    extract_enum_usages_typescript(node, source, types, intents);
    extract_type_references(node, source, intents);
    extract_value_references_typescript(node, source, types, intents);
}

/// Scan the AST of a JavaScript or TypeScript module for the name it declares
/// its default export under: `export default X`, `export = X`, a declaration
/// exported by default (`export default class X {}`) or `export { X as default
/// }`. None for an expression, an anonymous declaration or another module's
/// export.
pub(crate) fn scan_default_export_target(root: Node<'_>, source: &[u8]) -> Option<String> {
    find_node_value_recursive(root, |node| {
        let has = |kind: &str| {
            let mut cursor = node.walk();
            node.children(&mut cursor).any(|child| child.kind() == kind)
        };
        let exported = match node.kind() {
            "export_statement" if has("default") => node
                .child_by_field_name("declaration")
                .and_then(|declaration| declaration.child_by_field_name("name"))
                .or_else(|| node.child_by_field_name("value")),
            "export_statement" if has("=") => node.named_child(0),
            "export_specifier" => {
                let alias = node.child_by_field_name("alias")?;
                let export = find_parent_by_kind(node, "export_statement")?;
                let is_local = export.child_by_field_name("source").is_none();
                (is_local && node_text(alias, source) == DEFAULT_EXPORT)
                    .then(|| node.child_by_field_name("name"))
                    .flatten()
            }
            _ => None,
        };
        exported
            .filter(|name| matches!(name.kind(), "identifier" | "type_identifier"))
            .map(|name| node_text(name, source))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::parser::test_utils::{
        assert_extends, assert_implements, find_call_expression, find_class_declaration,
        find_interface_declaration, find_new_expression,
    };
    use crate::pipeline::parser::utils::extract_decorator_references;

    #[test]
    fn test_extract_jsx_component_invocation_simple() {
        crate::pipeline::parser::test_utils::assert_jsx_component_invocation(
            "function render() { return <ChartToolbar />; }",
            crate::pipeline::parser::test_utils::parse_tsx_snippet,
            "ChartToolbar",
            None,
        );
    }

    #[test]
    fn test_extract_jsx_component_invocation_namespaced() {
        crate::pipeline::parser::test_utils::assert_jsx_component_invocation(
            "function render() { return <Sheet.Content />; }",
            crate::pipeline::parser::test_utils::parse_tsx_snippet,
            "Content",
            Some("Sheet"),
        );
    }

    #[test]
    fn test_extract_single_call_intent_typescript_simple() {
        let code = "function test() { method(); }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(call) = find_call_expression(tree.root_node()) {
            let code_bytes = code.as_bytes();
            let intents = extract_single_call_intent_typescript(
                call,
                code_bytes,
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            );
            assert!(!intents.is_empty());
            assert_eq!(intents[0].method, "method");
            assert!(intents[0].receiver.is_none());
        }
    }

    #[test]
    fn test_extract_single_call_intent_typescript_member() {
        let code = "function test() { obj.method(); }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(call) = find_call_expression(tree.root_node()) {
            let code_bytes = code.as_bytes();
            let intents = extract_single_call_intent_typescript(
                call,
                code_bytes,
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            );
            assert!(!intents.is_empty());
            assert_eq!(intents[0].method, "method");
            assert_eq!(intents[0].receiver, Some("<obj>".to_string()));
        }
    }

    #[test]
    fn test_extract_single_call_intent_typescript_new() {
        let code = "function test() { new MyClass(); }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(new_expr) = find_new_expression(tree.root_node()) {
            let code_bytes = code.as_bytes();
            let intents = extract_single_call_intent_typescript(
                new_expr,
                code_bytes,
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            );
            assert!(!intents.is_empty());
            assert_eq!(intents[0].method, "MyClass");
            assert!(intents[0].receiver.is_none());
        }
    }

    fn extract_inheritance_from_code(code: &str) -> Vec<ReferenceIntent> {
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let node = find_class_declaration(tree.root_node())
            .or_else(|| find_interface_declaration(tree.root_node()))
            .expect("No class or interface declaration found");
        let mut intents = Vec::new();
        extract_class_inheritance(node, code.as_bytes(), &mut intents);
        intents
    }

    /// The types a class, abstract or not, or an interface extends (`+`) and
    /// implements (`:`), each by the path its file gives it.
    #[test]
    fn heritage_clauses_name_the_supertypes() {
        for (code, expected) in [
            ("class A extends B {}", vec!["+B"]),
            (
                "abstract class A extends B<T> implements I<U>, ns.J<V> {}",
                vec!["+B", ":I", ":ns.J"],
            ),
            ("class A extends ns.deep.B<T> {}", vec!["+ns.deep.B"]),
            ("interface A extends I<T>, ns.J<U> {}", vec!["+I", "+ns.J"]),
            ("class A extends Timestamped(B)<T> {}", vec!["+B"]),
        ] {
            let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
                .expect("Failed to parse TypeScript code");
            let mut intents = Vec::new();
            let declaration = tree.root_node().named_child(0).expect("the declaration");
            extract_class_inheritance(declaration, code.as_bytes(), &mut intents);
            let supertypes: Vec<String> = intents
                .into_iter()
                .map(|intent| match intent {
                    ReferenceIntent::Extends { parent, .. } => format!("+{parent}"),
                    ReferenceIntent::Implements { interface, .. } => format!(":{interface}"),
                    other => format!("{other:?}"),
                })
                .collect();
            assert_eq!(supertypes, expected, "{code}");
        }
    }

    /// A type written after its module or its namespace keeps them, and a
    /// name exported from another module is the one this file gives it.
    #[test]
    fn references_name_what_the_file_does() {
        for (code, expected) in [
            (
                "let a: models.User<Item>; let b: ns.deep.Row[]; let c: ns.props;",
                vec!["ns.deep.Row", "models.User", "Item"],
            ),
            ("export { Repo } from './repo';", vec!["Repo"]),
            ("export { Repo as Store } from './repo';", vec!["Store"]),
            ("export { default as Repo } from './repo';", vec!["Repo"]),
            ("export { Repo as default } from './repo';", vec!["default"]),
            (
                "export type { Repo as Store } from './repo';",
                vec!["Store"],
            ),
            ("export { open, close as shut } from './repo';", vec![]),
            ("export { Repo as Store };", vec![]),
        ] {
            let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
                .expect("Failed to parse TypeScript code");
            let mut intents = Vec::new();
            collect_all_reference_intents_typescript(
                tree.root_node(),
                code.as_bytes(),
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
                &mut intents,
            );
            let mut names: Vec<String> = intents
                .into_iter()
                .filter_map(|(intent, _)| match intent {
                    ReferenceIntent::TypeReference { type_name, .. } => Some(type_name),
                    ReferenceIntent::ValueReference { value_name, .. } => Some(value_name),
                    _ => None,
                })
                .collect();
            names.sort_by(|a, b| b.cmp(a));
            assert_eq!(names, expected, "{code}");
        }
    }

    #[test]
    fn test_extract_class_inheritance_extends() {
        let intents = extract_inheritance_from_code("class Child extends Parent { }");
        assert_extends(&intents, "Parent");
    }

    #[test]
    fn test_extract_class_inheritance_implements() {
        let intents = extract_inheritance_from_code("class Child implements IFoo, IBar { }");
        assert_implements(&intents, "IFoo");
        assert_implements(&intents, "IBar");
    }

    #[test]
    fn test_extract_class_inheritance_extends_and_implements() {
        let intents =
            extract_inheritance_from_code("class Child extends Parent implements IFoo { }");
        assert_extends(&intents, "Parent");
        assert_implements(&intents, "IFoo");
    }

    #[test]
    fn test_extract_class_inheritance_generic_extends() {
        let intents = extract_inheritance_from_code("class Child extends Generic<T> { }");
        assert_extends(&intents, "Generic");
    }

    #[test]
    fn test_extract_interface_extends_simple() {
        let intents = extract_inheritance_from_code("interface IB extends IA { }");
        assert_extends(&intents, "IA");
    }

    #[test]
    fn test_extract_interface_extends_multiple() {
        let intents = extract_inheritance_from_code("interface IC extends IA, IB { }");
        assert_extends(&intents, "IA");
        assert_extends(&intents, "IB");
    }

    #[test]
    fn test_extract_enum_usages_typescript() {
        let code = "const val = Color.RED;";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<ReferenceIntent> = Vec::new();
        extract_enum_usages_typescript(
            tree.root_node(),
            code_bytes,
            &DeclaredTypes::of("typescript", tree.root_node(), code_bytes),
            &mut intents,
        );
        // Should find Color enum usage
        assert!(intents.iter().any(|i| {
            if let ReferenceIntent::TypeReference { type_name, .. } = i {
                type_name == "Color"
            } else {
                false
            }
        }));
    }

    /// `(member accesses, call names)` of the reference intents of `code`, the
    /// accesses to a member of `this` by its name alone.
    fn accesses_and_calls(code: &str) -> (Vec<String>, Vec<String>) {
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        extract_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let mut accesses = Vec::new();
        let mut calls = Vec::new();
        for intent in intents {
            match intent {
                ReferenceIntent::MemberAccess {
                    member, receiver, ..
                } => {
                    accesses.push(match receiver.as_str() {
                        "this" => member,
                        receiver => format!("{receiver}.{member}"),
                    });
                }
                ReferenceIntent::Call { method, .. } => calls.push(method),
                _ => {}
            }
        }
        (accesses, calls)
    }

    /// Issue #49: `this.x` reads and writes are member accesses, never calls.
    #[test]
    fn test_this_field_reads_and_writes_are_member_accesses() {
        let (accesses, calls) = accesses_and_calls(
            "class CartStore { reset() { this.items = []; this.loading = false; return this.items.length + this.#count; } }",
        );
        assert_eq!(accesses, ["items", "loading", "items", "#count"]);
        for field in ["items", "loading", "#count"] {
            assert!(!calls.iter().any(|c| c == field), "{field} in {calls:?}");
        }
    }

    /// A `this.m()` callee stays a call. A `this.handler` argument and the
    /// receiver of a further call (`this.client.send()`) are accesses; the
    /// resolver turns them into calls when the member is a method or getter.
    #[test]
    fn test_this_callee_is_a_call_and_arguments_are_member_accesses() {
        let (accesses, calls) = accesses_and_calls(
            "class Frame { navigate() { this.refresh(); app.use(this.handler, auth.handler); this.client.send('x'); } }",
        );
        assert_eq!(accesses, ["handler", "<auth>.handler", "client"]);
        for call in ["refresh", "use", "send"] {
            assert!(
                calls.iter().any(|c| c == call),
                "{call} missing in {calls:?}"
            );
        }
        for access in ["handler", "client"] {
            assert!(!calls.iter().any(|c| c == access), "{access} in {calls:?}");
        }
    }

    /// The values `intents` refer to.
    fn values(intents: &[ReferenceIntent]) -> Vec<&str> {
        let values = intents.iter().filter_map(|intent| match intent {
            ReferenceIntent::ValueReference { value_name, .. } => Some(value_name.as_str()),
            _ => None,
        });
        values.collect()
    }

    #[test]
    fn test_extract_decorator_references_angular_component() {
        let code = r#"
            @Component({
                selector: 'ngx-app',
                declarations: [AppComponent, UserComponent],
            })
            export class AppModule {}
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<ReferenceIntent> = Vec::new();
        extract_decorator_references(tree.root_node(), code_bytes, &mut intents);

        assert_eq!(
            values(&intents),
            ["Component", "AppComponent", "UserComponent"]
        );
    }

    #[test]
    fn test_extract_type_references_constructor_params() {
        let code = r#"
            class AppComponent {
                constructor(private analytics: AnalyticsService, private seo: SeoService) {}
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<ReferenceIntent> = Vec::new();
        extract_type_references(tree.root_node(), code_bytes, &mut intents);

        // Should find AnalyticsService and SeoService
        assert!(intents.iter().any(|i| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "AnalyticsService")
        }));
        assert!(intents.iter().any(|i| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "SeoService")
        }));
    }

    #[test]
    fn test_extract_type_references_method_params_and_return() {
        let code = r#"
            class Service {
                process(data: DataService): ResultType {
                    return null;
                }
            }
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<ReferenceIntent> = Vec::new();
        extract_type_references(tree.root_node(), code_bytes, &mut intents);

        // Should find DataService and ResultType
        assert!(intents.iter().any(|i| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "DataService")
        }));
        assert!(intents.iter().any(|i| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "ResultType")
        }));
    }

    #[test]
    fn test_extract_decorator_references_ngmodule() {
        let code = r#"
            @NgModule({
                declarations: [AppComponent],
                bootstrap: [AppComponent]
            })
            export class AppModule {}
        "#;
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let code_bytes = code.as_bytes();
        let mut intents: Vec<ReferenceIntent> = Vec::new();
        extract_decorator_references(tree.root_node(), code_bytes, &mut intents);

        assert_eq!(
            values(&intents),
            ["NgModule", "AppComponent", "AppComponent"]
        );
    }

    #[test]
    fn test_extract_jsx_attributes_id() {
        crate::pipeline::parser::test_utils::assert_jsx_attribute(
            r#"function App() { return <div id="main-container">Hello</div>; }"#,
            crate::pipeline::parser::test_utils::parse_tsx_snippet,
            "id",
            "main-container",
        );
    }

    #[test]
    fn test_extract_jsx_attributes_classname() {
        crate::pipeline::parser::test_utils::assert_jsx_attribute(
            r#"function Button() { return <button className="btn primary">Click</button>; }"#,
            crate::pipeline::parser::test_utils::parse_tsx_snippet,
            "className",
            "btn primary",
        );
    }

    fn find_function_decl(root: Node) -> Option<Node> {
        crate::pipeline::parser::test_utils::find_function_decl(root)
    }

    #[test]
    fn test_extract_ref_intents_function_param_type() {
        let code = "function foo(ctx: MyContext) { }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(func_node) = find_function_decl(tree.root_node()) {
            let mut intents = Vec::new();
            extract_reference_intents_typescript(
                func_node,
                code.as_bytes(),
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
                &mut intents,
            );
            let found = intents.iter().any(|i| {
                matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "MyContext")
            });
            assert!(found, "Expected TypeReference MyContext, got {:?}", intents);
        }
    }

    #[test]
    fn test_extract_ref_intents_function_return_type() {
        let code = "function getData(): Promise<MyResult> { return null as any; }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(func_node) = find_function_decl(tree.root_node()) {
            let mut intents = Vec::new();
            extract_reference_intents_typescript(
                func_node,
                code.as_bytes(),
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
                &mut intents,
            );
            let found = intents.iter().any(|i| {
                matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "MyResult")
            });
            assert!(
                found,
                "Expected TypeReference MyResult in return type, got {:?}",
                intents
            );
        }
    }

    #[test]
    fn test_extract_ref_intents_const_type() {
        let code = "const x: MyType = getValue();";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        if let Some(decl_node) = find_function_decl(tree.root_node()) {
            let mut intents = Vec::new();
            extract_reference_intents_typescript(
                decl_node,
                code.as_bytes(),
                &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
                &mut intents,
            );
            let found = intents.iter().any(|i| {
                matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "MyType")
            });
            assert!(found, "Expected TypeReference MyType, got {:?}", intents);
        }
    }

    #[test]
    fn test_extract_value_ref_object_literal() {
        let code = "const REGISTRY = { ozone: HomebridgeOzoneServer }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        extract_value_references_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let found = intents.iter().any(|i| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "HomebridgeOzoneServer")
        });
        assert!(
            found,
            "Expected ValueReference HomebridgeOzoneServer, got {:?}",
            intents
        );
    }

    #[test]
    fn test_extract_value_ref_array_element() {
        let code = "const servers = [HomebridgeOzoneServer, HomebridgeAirQualityServer]";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        extract_value_references_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let found = intents.iter().any(|i| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "HomebridgeOzoneServer")
        });
        assert!(
            found,
            "Expected ValueReference for array element, got {:?}",
            intents
        );
    }

    #[test]
    fn test_no_value_ref_for_global() {
        let code = "const x = Math.floor(Promise.resolve())";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        extract_value_references_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_math = intents.iter().any(|i| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "Math")
        });
        let has_promise = intents.iter().any(|i| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "Promise")
        });
        assert!(!has_math, "Math should be filtered as global");
        assert!(!has_promise, "Promise should be filtered as global");
    }

    #[test]
    fn test_collect_re_export_value() {
        let code = "export { HomebridgeOzoneServer } from './foo.js'";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let found = intents.iter().any(|(i, _)| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "HomebridgeOzoneServer")
        });
        assert!(
            found,
            "Expected ValueReference from re-export, got {:?}",
            intents
        );
    }

    #[test]
    fn test_collect_re_export_type() {
        let code = "export type { HomebridgeOzoneServer } from './foo.js'";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let found = intents.iter().any(|(i, _)| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "HomebridgeOzoneServer")
        });
        assert!(
            found,
            "Expected TypeReference from re-export type, got {:?}",
            intents
        );
    }

    #[test]
    fn test_collect_re_export_multi() {
        let code = "export { A, B } from './bar.js'";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_a = intents.iter().any(|(i, _)| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "A")
        });
        let has_b = intents.iter().any(|(i, _)| {
            matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "B")
        });
        assert!(
            has_a && has_b,
            "Expected ValueReferences for both A and B, got {:?}",
            intents
        );
    }

    #[test]
    fn test_import_named_specifier_emits_ref() {
        let code = "import { Foo } from './types';";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_foo = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::ValueReference { value_name, .. } => value_name == "Foo",
            _ => false,
        });
        assert!(
            has_foo,
            "Should emit ValueReference for Foo from named import, got: {:?}",
            intents
        );
    }

    #[test]
    fn test_import_default_emits_by_case() {
        let code = "import MyComponent from './comp';";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_component = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::ValueReference { value_name, .. } => value_name == "MyComponent",
            _ => false,
        });
        assert!(
            has_component,
            "Should emit ValueReference for MyComponent from default import, got: {:?}",
            intents
        );
    }

    #[test]
    fn test_import_side_effect_emits_nothing() {
        let code = "import './polyfill';";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut intents = Vec::new();
        collect_all_reference_intents_typescript(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("typescript", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let import_refs: Vec<_> = intents
            .iter()
            .filter(|(i, _)| {
                matches!(
                    i,
                    ReferenceIntent::ValueReference { .. } | ReferenceIntent::TypeReference { .. }
                )
            })
            .collect();
        assert!(
            import_refs.is_empty(),
            "Side-effect import should emit no references, got: {:?}",
            import_refs
        );
    }
}
