use crate::models::{CallIntent, EntityKind, ImportScope, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::hidden::{HiddenAnnotation, ParsedFile};
use crate::pipeline::parser::lines::Lines;
use crate::pipeline::parser::utils::{
    collect_recursive_call_intents, is_capitalized, node_text, parse_source, push_calls,
    signature_text, types_of_path,
};
use std::ops::Range;
use tree_sitter::{Node, Parser, Tree};

mod text;

pub(crate) use text::{file_text, text_to_parse};

/// How many times a file is parsed again without the annotations misread.
const MAX_PARSES_AGAIN: usize = 4;

/// The syntax tree of a Kotlin file and the annotations missing in it
/// ([`text::hide_annotations`]).
pub(crate) fn parse(parser: &mut Parser, source: &str) -> anyhow::Result<ParsedFile> {
    let mut text = text_to_parse(source).into_owned();
    let mut tree = parse_source(parser, &text)?;
    let mut misread_ones = Vec::new();
    for _ in 0..MAX_PARSES_AGAIN {
        let misread = text::hide_annotations(source, &mut text, &annotated_expressions(&tree));
        if misread.is_empty() {
            break;
        }
        misread_ones.extend(misread);
        tree = parse_source(parser, &text)?;
    }
    let mut parsed = ParsedFile::from(tree);
    if misread_ones.is_empty() {
        return Ok(parsed);
    }
    let lines = Lines::of(source.as_bytes());
    for misread in misread_ones {
        let on = parsed.hidden.entry(misread.target).or_default();
        for annotation in misread.annotations {
            let line = lines.line_of(annotation.start);
            let text = source
                .get(annotation.clone())
                .unwrap_or_default()
                .to_string();
            let references = references_of_annotation(&text, annotation.start, line);
            on.push(HiddenAnnotation { text, references });
        }
    }
    Ok(parsed)
}

/// The bytes of the annotated expressions of `tree`, in order.
fn annotated_expressions(tree: &Tree) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "annotated_expression" {
            found.push(node.byte_range());
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// The references the annotation `written` at byte `at` of `line` makes to its
/// class and to those its arguments name, each with the byte it is at.
fn references_of_annotation(
    written: &str,
    at: usize,
    line: usize,
) -> Vec<(ReferenceIntent, usize)> {
    let paths = text::names(written).into_iter();
    paths
        .flat_map(|(start, path)| {
            let types = types_of_path(&path).into_iter();
            types.map(move |type_name| {
                let reference = ReferenceIntent::TypeReference { type_name, line };
                (reference, at + start)
            })
        })
        .collect()
}

/// The methods every class has from `Any`, which no interface implements.
const ANY_METHODS: [&str; 3] = ["equals", "hashCode", "toString"];

/// The signature of the function with the parameters `params`: that of an
/// extension starts with the type it extends, as Kotlin writes the type of
/// such a function (`String.(limit: Int)`).
pub(crate) fn signature_with_extended_type(params: Node<'_>, source: &[u8]) -> String {
    let extended = params
        .parent()
        .filter(|function| function.kind() == "function_declaration")
        .and_then(|function| {
            let name = function.child_by_field_name("name")?;
            let mut cursor = function.walk();
            function.children(&mut cursor).find(|child| {
                matches!(child.kind(), "user_type" | "nullable_type")
                    && child.start_byte() < name.start_byte()
            })
        });
    let params = signature_text(params, source);
    match extended {
        Some(extended) => format!("{}.{params}", node_text(extended, source)),
        None => params,
    }
}

/// The file's `package` header (`com.example.app`), if any.
pub(crate) fn extract_package_name(root: Node<'_>, source: &[u8]) -> Option<String> {
    let header = root
        .children(&mut root.walk())
        .find(|c| c.kind() == "package_header")?;
    let name = header
        .children(&mut header.walk())
        .find(|c| c.kind() == "qualified_identifier")?;
    Some(node_text(name, source).split_whitespace().collect())
}

/// The file's package, single-type imports (keyed by their `as` alias when
/// present) and on-demand imports.
pub(crate) fn extract_import_scope(root: Node<'_>, source: &[u8]) -> ImportScope {
    let mut scope = ImportScope {
        package: extract_package_name(root, source),
        ..ImportScope::default()
    };
    for import in root
        .children(&mut root.walk())
        .filter(|c| c.kind() == "import")
    {
        let mut cursor = import.walk();
        let mut names = import
            .named_children(&mut cursor)
            .map(|n| node_text(n, source).split_whitespace().collect::<String>());
        let Some(path) = names.next() else {
            continue;
        };
        if import.children(&mut import.walk()).any(|c| c.kind() == "*") {
            scope.wildcards.push(path);
        } else {
            let local = names
                .next()
                .unwrap_or_else(|| path.rsplit('.').next().unwrap_or(&path).to_string());
            scope.imports.push((local, path));
        }
    }
    scope
}

/// Recursively extract all call intents from Kotlin.
pub(crate) fn collect_all_reference_intents_kotlin(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let byte_pos = node.start_byte();
    let line = node.start_position().row + 1;

    match node.kind() {
        "call_expression" => {
            // Use non-recursive extraction to avoid double-processing children
            let call_intents = extract_single_call_intent_kotlin(node, source, types);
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
        "import" => {
            collect_import_intents_kotlin(node, source, intents, byte_pos, line);
        }
        _ => {}
    }
    let named = types_named(node, source, types).into_iter();
    intents.extend(named.map(|type_name| {
        let reference = ReferenceIntent::TypeReference { type_name, line };
        (reference, byte_pos)
    }));

    // Recursively process children
    let mut cursor = node.walk();
    for child in children_naming_types(node, source, &mut cursor) {
        collect_all_reference_intents_kotlin(child, source, types, intents);
    }
}

/// The path a `navigation_expression` of names alone writes:
/// `qa.model.User`, `Color.RED`.
fn navigation_path(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" => Some(node_text(node, source)),
        "navigation_expression" if child_of_kind(node, &["."]).is_some() => {
            let name = last_child(node).filter(|name| name.kind() == "identifier")?;
            let object = navigation_path(node.child(0)?, source)?;
            Some(format!("{object}.{}", node_text(name, source)))
        }
        _ => None,
    }
}

fn last_child(node: Node<'_>) -> Option<Node<'_>> {
    node.child(node.child_count().checked_sub(1)?)
}

/// The types `node` names by itself, its children aside: one written as such,
/// those of the path of a `navigation_expression`, the type arguments the
/// grammar is not given (`decode<User>(text)`, see [`text`]), and a capitalized
/// name where a value may be, unless a parameter, a variable or a property
/// around it bears it.
fn types_named(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Vec<String> {
    let is_value = |name: &str| types.is_local_value(name, node.start_byte());
    match node.kind() {
        "user_type" => types_of_path(&user_type_path(node, source)),
        "identifier" => {
            let name = node_text(node, source);
            let is_type = is_capitalized(&name) && !is_value(&name);
            Vec::from_iter(is_type.then_some(name))
        }
        "navigation_expression" => navigation_path(node, source)
            .filter(|path| !path.split('.').next().is_some_and(is_value))
            .map(|path| types_of_path(&path))
            .unwrap_or_default(),
        "call_expression" => {
            let arguments = node.child(0).zip(node.child(1)).and_then(|(callee, next)| {
                let between = source.get(callee.end_byte()..next.start_byte())?;
                let arguments = std::str::from_utf8(between).ok()?.trim_end();
                arguments.strip_prefix('<')?.strip_suffix('>')
            });
            let named = arguments.into_iter().flat_map(|named| named.split(','));
            named.flat_map(types_of_path).collect()
        }
        _ => Vec::new(),
    }
}

/// The children of `node` that may name types [`types_named`] does not give:
/// neither what is read from a value nor what `node` declares or labels.
fn children_naming_types<'t>(
    node: Node<'t>,
    source: &[u8],
    cursor: &mut tree_sitter::TreeCursor<'t>,
) -> Vec<Node<'t>> {
    let children = node.children(cursor);
    match node.kind() {
        "navigation_expression" => {
            let object = node.child(0);
            object
                .filter(|_| navigation_path(node, source).is_none())
                .into_iter()
                .collect()
        }
        "package_header" | "import" => Vec::new(),
        // What these name by an identifier of their own is what they declare,
        // or a label: a type is a node of another kind.
        "class_declaration"
        | "object_declaration"
        | "companion_object"
        | "function_declaration"
        | "enum_entry"
        | "parameter"
        | "class_parameter"
        | "variable_declaration"
        | "catch_block"
        | "type_parameter"
        | "type_constraint"
        | "type_alias"
        | "user_type"
        | "setter"
        | "labeled_expression" => children
            .filter(|child| child.kind() != "identifier")
            .collect(),
        "return_expression" => {
            let label = node.child_by_field_name("label");
            children.filter(|child| Some(*child) != label).collect()
        }
        // `f(User = 1)`
        "value_argument" if child_of_kind(node, &["="]).is_some() => children.skip(1).collect(),
        // `a Join b`
        "infix_expression" => {
            let function = node.named_child(1);
            children.filter(|child| Some(*child) != function).collect()
        }
        _ => children.collect(),
    }
}

fn collect_import_intents_kotlin(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
) {
    let has_wildcard = node.children(&mut node.walk()).any(|c| c.kind() == "*");
    if has_wildcard {
        return;
    }

    let mut imported_name: Option<String> = None;
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == "as" {
            break;
        }
        if c.kind() == "qualified_identifier" || c.kind() == "identifier" {
            // The whole path: the file may give the name to another type.
            imported_name = Some(node_text(c, source).split_whitespace().collect::<String>());
        }
        child = c.next_sibling();
    }

    if let Some(name) = imported_name {
        if name.rsplit('.').next().is_some_and(is_capitalized) {
            intents.push((
                ReferenceIntent::TypeReference {
                    type_name: name,
                    line,
                },
                byte_pos,
            ));
        } else if !name.is_empty() {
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

/// The types `node` names: those of parameters, properties, results,
/// annotations and expressions.
pub(crate) fn extract_type_references(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = node.start_position().row + 1;
    let named = types_named(node, source, types).into_iter();
    intents.extend(named.map(|type_name| ReferenceIntent::TypeReference { type_name, line }));

    let mut cursor = node.walk();
    for child in children_naming_types(node, source, &mut cursor) {
        extract_type_references(child, source, types, intents);
    }
}

/// The identifiers a `user_type` is written with, its type arguments aside.
fn user_type_segments<'a>(user_type: Node<'a>) -> Vec<Node<'a>> {
    user_type
        .children(&mut user_type.walk())
        .filter(|c| {
            matches!(
                c.kind(),
                "identifier" | "type_identifier" | "simple_identifier"
            )
        })
        .collect()
}

/// The type a `user_type` names, without type arguments: `Base`,
/// `LoginContract.View`, `qa.base.Base`.
fn user_type_path(user_type: Node<'_>, source: &[u8]) -> String {
    let segments: Vec<String> = user_type_segments(user_type)
        .into_iter()
        .map(|segment| node_text(segment, source))
        .collect();
    segments.join(".")
}

/// Whether a `class_declaration` is an interface, `fun interface` included.
/// Its keyword is a token of its own, whatever annotations and modifiers
/// precede it (issue #226).
pub(crate) fn is_interface_declaration(class_node: Node<'_>) -> bool {
    child_of_kind(class_node, &["interface"]).is_some()
}

/// Whether a `class_declaration` is an `enum class`.
pub(crate) fn is_enum_declaration(class_node: Node<'_>) -> bool {
    child_of_kind(class_node, &["modifiers"]).is_some_and(|modifiers| {
        modifiers
            .children(&mut modifiers.walk())
            .any(|modifier| child_of_kind(modifier, &["enum"]).is_some())
    })
}

/// Extract extends/implements relationships from Kotlin class/interface declarations.
///
/// In Kotlin, both superclass and superinterface declarations follow the `:` token as
/// delegation specifiers:
/// - `class Foo : Base(), Iface1, Iface2 by delegate`
/// - `interface Bar : SuperIface1, SuperIface2`
///
/// In tree-sitter-kotlin-ng v1.1.0, the AST for these is:
/// ```text
/// (delegation_specifiers
///   (delegation_specifier
///     (constructor_invocation  ← present → EXTENDS (parent class)
///       (user_type (identifier)))
///     (value_arguments))
///   (delegation_specifier
///     (user_type (identifier)))  ← no parens → IMPLEMENTS (interface)
/// )
/// ```
///
/// For interface declarations, all delegation specifiers are treated as EXTENDS
/// because interfaces extend other interfaces (they do not implement).
pub(crate) fn extract_class_inheritance_kotlin(
    class_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    // For interfaces, everything after : is EXTENDS, not IMPLEMENTS.
    let is_interface = is_interface_declaration(class_node);

    // Find the delegation_specifiers node
    let mut child = class_node.child(0);
    while let Some(c) = child {
        if c.kind() == "delegation_specifiers" {
            extract_delegation_specifiers(c, source, intents, is_interface);
            return;
        }
        child = c.next_sibling();
    }
}

/// Recursively walk delegation_specifier nodes and emit EXTENDS/IMPLEMENTS intents.
fn extract_delegation_specifiers(
    specifiers_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    is_interface: bool,
) {
    let mut child = specifiers_node.child(0);
    while let Some(c) = child {
        if c.kind() == "delegation_specifier" {
            extract_single_delegation(c, source, intents, is_interface);
        }
        child = c.next_sibling();
    }
}

/// Extract a single delegation_specifier into an EXTENDS or IMPLEMENTS intent.
fn extract_single_delegation(
    specifier: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    is_interface: bool,
) {
    let line = specifier.start_position().row + 1;

    // Extract the type name from user_type → identifier
    let type_name = extract_delegation_type_name(specifier, source);

    if type_name.is_none() {
        return;
    }
    let type_name = type_name.unwrap();

    // Determine if this is a constructor invocation (EXTENDS) or plain user_type (IMPLEMENTS)
    // The argument may stand for a delegate (see [`text`]).
    let has_constructor_invocation = specifier.child(0).is_some_and(|invocation| {
        invocation.kind() == "constructor_invocation"
            && child_of_kind(invocation, &["value_arguments"])
                .is_none_or(|arguments| source[arguments.start_byte()] == b'(')
    });

    let has_explicit_delegation = specifier
        .children(&mut specifier.walk())
        .any(|c| c.kind() == "explicit_delegation");

    if has_constructor_invocation {
        // Parent class — always EXTENDS
        intents.push(ReferenceIntent::Extends {
            parent: type_name,
            line,
        });
    } else if has_explicit_delegation || !is_interface {
        // Delegation by `by` or regular interface implementation
        intents.push(ReferenceIntent::Implements {
            interface: type_name,
            line,
        });
    } else {
        // Interface extending another interface — use EXTENDS
        intents.push(ReferenceIntent::Extends {
            parent: type_name,
            line,
        });
    }
}

/// The types a class or an object is declared with, as they are written.
pub(crate) fn supertypes_of(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(specifiers) = child_of_kind(declaration, &["delegation_specifiers"]) else {
        return Vec::new();
    };
    let mut cursor = specifiers.walk();
    specifiers
        .children(&mut cursor)
        .filter(|specifier| specifier.kind() == "delegation_specifier")
        .filter_map(|specifier| extract_delegation_type_name(specifier, source))
        .collect()
}

/// Walk down from a delegation_specifier to its user_type, and give the type
/// as it is written, without type arguments.
fn extract_delegation_type_name(specifier: Node<'_>, source: &[u8]) -> Option<String> {
    // Structure: (delegation_specifier (user_type ...))
    //        or: (delegation_specifier (constructor_invocation (user_type ...)))
    //        or: (delegation_specifier (explicit_delegation (user_type ...)))
    let first = child_of_kind(
        specifier,
        &["user_type", "constructor_invocation", "explicit_delegation"],
    )?;
    let user_type = if first.kind() == "user_type" {
        first
    } else {
        child_of_kind(first, &["user_type"])?
    };
    Some(user_type_path(user_type, source)).filter(|path| !path.is_empty())
}

/// The first child of `node` of one of `kinds`.
fn child_of_kind<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    node.children(&mut node.walk())
        .find(|child| kinds.contains(&child.kind()))
}

/// Extract reference intents from a Kotlin method body.
pub(crate) fn extract_reference_intents_kotlin(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_kotlin(node, source, types, &mut calls);
    push_calls(calls, intents);
}

/// Extract function/method invocation call intents from a Kotlin method body.
pub(crate) fn extract_call_intents_kotlin(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
) {
    collect_recursive_call_intents(node, intents, &|node| {
        extract_single_call_intent_kotlin(node, source, types)
    });
}

/// The declaration `super` belongs to: the innermost class, object or enum
/// entry around it, or the class `label` names (`super@Page`).
fn class_of_super<'a>(
    super_expression: Node<'a>,
    label: Option<&str>,
    source: &[u8],
) -> Option<Node<'a>> {
    std::iter::successors(super_expression.parent(), Node::parent).find(|node| match label {
        Some(label) => {
            is_named_class(*node)
                && child_of_kind(*node, &["identifier"])
                    .is_some_and(|name| node_text(name, source) == label)
        }
        None => {
            is_named_class(*node)
                || matches!(
                    node.kind(),
                    "object_literal" | "companion_object" | "enum_entry"
                )
        }
    })
}

fn is_named_class(node: Node<'_>) -> bool {
    matches!(node.kind(), "class_declaration" | "object_declaration")
}

/// The receiver of a call to `method` on a `super_expression`, naming the
/// type it starts from as the resolver reads it (`resolve_super_call`,
/// issue #227): `super<Left>` as written; `super` or `super@Page` for a class
/// with a superclass; otherwise the interfaces of the class, one of which has
/// the method (`super<Left,Right>`). The resolver knows no type for an object
/// expression, a companion object or an enum entry: their supertypes are
/// always named.
fn super_receiver(super_expression: Node<'_>, method: &str, source: &[u8]) -> String {
    if let Some(supertype) = child_of_kind(super_expression, &["user_type"]) {
        return format!("super<{}>", user_type_path(supertype, source));
    }
    let label = child_of_kind(super_expression, &["identifier"]).map(|l| node_text(l, source));
    let class = class_of_super(super_expression, label.as_deref(), source);
    let mut supertypes = Vec::new();
    if let Some(specifiers) = class.and_then(|c| child_of_kind(c, &["delegation_specifiers"])) {
        extract_delegation_specifiers(specifiers, source, &mut supertypes, false);
    }
    let superclass = supertypes.iter().find_map(|supertype| match supertype {
        ReferenceIntent::Extends { parent, .. } => Some(parent),
        _ => None,
    });
    if let Some(superclass) = superclass {
        return match label {
            _ if !class.is_some_and(is_named_class) => format!("super<{superclass}>"),
            Some(label) => format!("super@{label}"),
            None => "super".to_string(),
        };
    }
    let interfaces: Vec<&str> = supertypes
        .iter()
        .filter_map(|supertype| match supertype {
            ReferenceIntent::Implements { interface, .. } => Some(interface.as_str()),
            _ => None,
        })
        .filter(|_| !ANY_METHODS.contains(&method))
        .collect();
    format!("super<{}>", interfaces.join(","))
}

/// Number of arguments of a Kotlin `call_expression`: its `value_argument`s
/// plus a trailing lambda. `None` when a spread argument (`*values`) makes the
/// count unknown, or when the call has no argument list at all.
///
/// `f(a) { ... }` parses as a call wrapping `f(a)` with the lambda attached to
/// the outer node, so the lambda of an enclosing call whose only other child
/// is this one is counted here.
fn kotlin_argument_count(node: Node<'_>) -> Option<usize> {
    let mut count = count_own_arguments(node)?;
    if let Some(parent) = node.parent()
        && parent.kind() == "call_expression"
        && parent.child(0) == Some(node)
    {
        let mut cursor = parent.walk();
        let rest: Vec<Node<'_>> = parent.named_children(&mut cursor).skip(1).collect();
        if !rest.is_empty() && rest.iter().all(|c| c.kind() == "annotated_lambda") {
            count += rest.len();
        }
    }
    Some(count)
}

/// Arguments written directly on `node`: `value_arguments` and trailing
/// lambdas. `None` with no argument list or with a spread argument.
fn count_own_arguments(node: Node<'_>) -> Option<usize> {
    let mut count = 0;
    let mut has_arguments = false;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "value_arguments" => {
                has_arguments = true;
                let mut args_cursor = child.walk();
                for arg in child.named_children(&mut args_cursor) {
                    if arg.kind() != "value_argument" {
                        continue;
                    }
                    let mut arg_cursor = arg.walk();
                    if arg
                        .named_children(&mut arg_cursor)
                        .any(|c| c.kind() == "spread_expression")
                    {
                        return None;
                    }
                    count += 1;
                }
            }
            "annotated_lambda" => {
                has_arguments = true;
                count += 1;
            }
            _ => {}
        }
    }
    has_arguments.then_some(count)
}

/// Extract call intents from a SINGLE Kotlin node without recursive descent.
///
/// This is the non-recursive version of `extract_call_intents_kotlin`,
/// designed to be used in contexts where the caller already handles tree traversal.
///
/// By extracting only the current node's intent, we avoid double-processing children
/// that would cause duplicate CALLS with incorrect byte_pos/line attribution.
pub(crate) fn extract_single_call_intent_kotlin(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Vec<CallIntent> {
    if node.kind() != "call_expression" {
        return Vec::new();
    }
    let callee = node.child(0).and_then(|callee| match callee.kind() {
        "identifier" => Some((node_text(callee, source), None)),
        "navigation_expression" => {
            let name = callee.child(callee.child_count().checked_sub(1)?)?;
            let object = callee.child(0)?;
            if name.kind() != "identifier" {
                return None;
            }
            let method = node_text(name, source);
            let receiver = if object.kind() == "super_expression" {
                super_receiver(object, &method, source)
            } else {
                types.receiver(object, source)
            };
            Some((method, Some(receiver)))
        }
        _ => None,
    });
    let intent = callee.map(|(method, receiver)| CallIntent {
        receiver: types.of_object(receiver, &method, node.start_byte()),
        method,
        line: node.start_position().row + 1,
        arg_count: kotlin_argument_count(node),
    });
    intent.into_iter().collect()
}

/// Extract anonymous object implementations from Kotlin method bodies.
///
/// Kotlin frequently uses `object : Interface { ... }` expressions (anonymous objects)
/// to implement interfaces inline. These `object_literal` nodes in the AST contain
/// `delegation_specifiers` just like named class declarations.
///
/// This function walks the entire AST looking for `object_literal` nodes with delegation
/// specifiers, finds the enclosing named entity, and creates a synthetic `ParsedEntity`
/// (name: `<anonymous>`, kind: `KotlinObject`) with the appropriate `Implements`/`Extends`
/// reference intents.
#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
pub(crate) fn extract_anonymous_object_implementations(
    root: Node<'_>,
    source: &[u8],
    file_path: &str,
    repo_name: &str,
    existing_entities: &[ParsedEntity],
    out: &mut Vec<ParsedEntity>,
) {
    extract_anonymous_objects_recursive(
        root,
        source,
        file_path,
        repo_name,
        existing_entities,
        out,
        &mut 0u32,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn extract_anonymous_objects_recursive(
    node: Node<'_>,
    source: &[u8],
    file_path: &str,
    repo_name: &str,
    existing_entities: &[ParsedEntity],
    out: &mut Vec<ParsedEntity>,
    counter: &mut u32,
) {
    if node.kind() == "object_literal" {
        // Check if this anonymous object has delegation specifiers (i.e., `object : X, Y`)
        let has_delegation = node
            .children(&mut node.walk())
            .any(|c| c.kind() == "delegation_specifiers");

        if has_delegation {
            let line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;

            // Find enclosing entity (method, class, etc.) by line range
            let enclosing_fqn = find_enclosing_fqn(line, existing_entities);

            // Synthesize an FQN that includes the line number for uniqueness
            let name = "<anonymous>".to_string();
            let fqn = if let Some(ref enclosing) = enclosing_fqn {
                format!("{enclosing}.<anonymous@{line}>")
            } else {
                format!("<anonymous@{line}>")
            };

            // Extract delegation specifiers using the existing helper
            let mut intents = Vec::new();
            let mut child = node.child(0);
            while let Some(c) = child {
                if c.kind() == "delegation_specifiers" {
                    // Anonymous objects always create IMPLEMENTS for interfaces
                    // and EXTENDS for constructor invocations.
                    extract_delegation_specifiers(c, source, &mut intents, false);
                    break;
                }
                child = c.next_sibling();
            }

            if !intents.is_empty() {
                *counter += 1;
                let mut entity = ParsedEntity::new(
                    &name,
                    EntityKind::KotlinObject,
                    &fqn,
                    None,
                    None,
                    "kotlin",
                    file_path,
                    line,
                    end_line,
                    enclosing_fqn,
                    repo_name,
                );
                entity.reference_intents = intents;
                out.push(entity);
            }
        }
        // Even if no delegation, don't recurse into children of object_literal
        // (they are method overrides, not new anonymous objects).
        return;
    }

    // Recursively walk children
    let mut child = node.child(0);
    while let Some(c) = child {
        extract_anonymous_objects_recursive(
            c,
            source,
            file_path,
            repo_name,
            existing_entities,
            out,
            counter,
        );
        child = c.next_sibling();
    }
}

/// Find the FQN of the nearest enclosing entity that contains the given line.
fn find_enclosing_fqn(line: usize, entities: &[ParsedEntity]) -> Option<String> {
    let mut best: Option<&ParsedEntity> = None;
    for e in entities {
        if e.name == "<anonymous>" {
            continue; // Skip synthetic entities
        }
        if line >= e.start_line && line <= e.end_line {
            match best {
                None => best = Some(e),
                Some(b) => {
                    // Pick the innermost (smallest range)
                    let b_range = b.end_line - b.start_line;
                    let e_range = e.end_line - e.start_line;
                    if e_range < b_range {
                        best = Some(e);
                    }
                }
            }
        }
    }
    best.map(|e| e.fqn.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_call_intent_simple_function() {
        let code = "fun main() { println(\"Hello\") }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        let mut intents = Vec::new();
        extract_call_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        // At least verify parsing doesn't crash and produces a tree
        assert!(!tree.root_node().has_error());
    }

    #[test]
    fn test_extract_call_intent_with_receiver() {
        let code = "fun main() { obj.method() }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        let mut intents = Vec::new();
        extract_call_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        // At least verify parsing doesn't crash and produces a tree
        assert!(!tree.root_node().has_error());
    }

    #[test]
    fn test_extract_class_declaration() {
        let code = "class MyClass { }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        // Walk the tree to find class declaration
        let root = tree.root_node();
        let mut found_class = false;
        let mut child = root.child(0);
        while let Some(c) = child {
            if c.kind() == "class_declaration" {
                found_class = true;
                break;
            }
            child = c.next_sibling();
        }
        assert!(found_class, "Class declaration not found in AST");
    }

    #[test]
    fn test_extract_function_declaration() {
        let code = "fun myFunction() { }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        // Walk the tree to find function declaration
        let root = tree.root_node();
        let mut found_func = false;
        let mut child = root.child(0);
        while let Some(c) = child {
            if c.kind() == "function_declaration" {
                found_func = true;
                break;
            }
            child = c.next_sibling();
        }
        assert!(found_func, "Function declaration not found in AST");
    }

    #[test]
    fn test_extract_property_declaration() {
        let code = "val myProperty: String = \"test\"";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        // Walk the tree to find property declaration
        let root = tree.root_node();
        let mut found_property = false;
        let mut child = root.child(0);
        while let Some(c) = child {
            if c.kind() == "property_declaration" {
                found_property = true;
                break;
            }
            child = c.next_sibling();
        }
        assert!(found_property, "Property declaration not found in AST");
    }

    #[test]
    fn test_extract_call_intent_navigation() {
        let code = "fun main() { userService.getUser(1) }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        let mut intents = Vec::new();
        extract_call_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].method, "getUser");
        assert_eq!(intents[0].receiver, Some("userService".to_string()));
    }

    #[test]
    fn test_extract_call_intent_chained_navigation() {
        let code = "fun main() { Config.instance.getUser(1) }";
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(code, None).unwrap();

        let mut intents = Vec::new();
        extract_call_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].method, "getUser");
        assert!(intents[0].receiver.as_ref().unwrap().contains("Config"));
    }

    /// `(method, arg_count)` of every call intent in `body`.
    fn call_arities(body: &str) -> Vec<(String, Option<usize>)> {
        let code = format!("fun main() {{ {body} }}");
        let tree = parse_kotlin(&code);
        let mut intents = Vec::new();
        extract_call_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        intents
            .into_iter()
            .map(|i| (i.method, i.arg_count))
            .collect()
    }

    /// Issue #38: calls carry their argument count so overload
    /// disambiguation can run for Kotlin.
    #[test]
    fn test_call_carries_arg_count() {
        let arities = call_arities(
            "foo.bar(1, 2); baz(); f(a = 1, /* c */ b = 2); m.transform(1) { it }; run { x }",
        );
        for expected in [
            ("bar", Some(2)),
            ("baz", Some(0)),
            ("f", Some(2)),
            ("transform", Some(2)),
            ("run", Some(1)),
        ] {
            assert!(
                arities.contains(&(expected.0.to_string(), expected.1)),
                "expected {expected:?} in {arities:?}"
            );
        }
    }

    /// A spread argument (`*values`) expands to an unknown number of
    /// arguments.
    #[test]
    fn test_spread_argument_has_unknown_arg_count() {
        assert_eq!(
            call_arities("listOf(1, *values)"),
            vec![("listOf".to_string(), None)]
        );
    }

    // --- Inheritance extraction tests ---

    fn get_class_declaration(root: Node<'_>) -> Node<'_> {
        let mut child = root.child(0);
        while let Some(c) = child {
            if c.kind() == "class_declaration" {
                return c;
            }
            child = c.next_sibling();
        }
        panic!("class_declaration not found in AST");
    }

    fn parse_kotlin(code: &str) -> tree_sitter::Tree {
        let lang = tree_sitter_kotlin_ng::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        parser.parse(code, None).unwrap()
    }

    #[test]
    fn test_extract_class_inheritance_class_with_parent_and_interface() {
        let source = "class Foo : Base(), Iface {\n    fun bar() {}\n}";
        let tree = parse_kotlin(source);
        let node = get_class_declaration(tree.root_node());
        let mut intents = Vec::new();
        extract_class_inheritance_kotlin(node, source.as_bytes(), &mut intents);

        let extends = crate::pipeline::parser::test_utils::collect_extends(&intents);
        let implements = crate::pipeline::parser::test_utils::collect_implements(&intents);

        assert_eq!(
            extends,
            &["Base"],
            "Expected EXTENDS Base (constructor invocation)"
        );
        assert_eq!(
            implements,
            &["Iface"],
            "Expected IMPLEMENTS Iface (no constructor)"
        );
    }

    #[test]
    fn test_extract_class_inheritance_interface_extends() {
        let source = "interface Bar : Iface {\n    fun baz()\n}";
        let tree = parse_kotlin(source);
        let node = get_class_declaration(tree.root_node());
        let mut intents = Vec::new();
        extract_class_inheritance_kotlin(node, source.as_bytes(), &mut intents);

        let extends = crate::pipeline::parser::test_utils::collect_extends(&intents);

        assert_eq!(
            extends,
            &["Iface"],
            "Interface extending another interface should use EXTENDS"
        );
    }

    #[test]
    fn test_extract_class_inheritance_no_inheritance() {
        let source = "class Foo {\n    fun bar() {}\n}";
        let tree = parse_kotlin(source);
        let node = get_class_declaration(tree.root_node());
        let mut intents = Vec::new();
        extract_class_inheritance_kotlin(node, source.as_bytes(), &mut intents);

        assert!(
            intents.is_empty(),
            "Expected no inheritance intents for class without supertypes"
        );
    }

    #[test]
    fn test_extract_class_inheritance_delegation() {
        let source = "class Foo : Iface by delegate {\n    fun bar() {}\n}";
        let tree = parse_kotlin(source);
        let node = get_class_declaration(tree.root_node());
        let mut intents = Vec::new();
        extract_class_inheritance_kotlin(node, source.as_bytes(), &mut intents);

        let implements = crate::pipeline::parser::test_utils::collect_implements(&intents);

        assert_eq!(
            implements,
            &["Iface"],
            "Expected IMPLEMENTS Iface via delegation"
        );
    }

    #[test]
    fn test_extract_anonymous_object_implements() {
        let source = "class Foo {\n    fun bar() {\n        val x = object : Iface {\n            fun foo() {}\n        }\n    }\n}";
        let tree = parse_kotlin(source);
        // Build enclosing entity to test line-range resolution
        let existing = vec![
            ParsedEntity::new(
                "Foo",
                EntityKind::KotlinClass,
                "Foo",
                None,
                None,
                "kotlin",
                "test.kt",
                1,
                7,
                None,
                "test",
            ),
            ParsedEntity::new(
                "bar",
                EntityKind::KotlinMethod,
                "Foo.bar",
                None,
                None,
                "kotlin",
                "test.kt",
                2,
                6,
                Some("Foo".to_string()),
                "test",
            ),
        ];

        let mut out = Vec::new();
        extract_anonymous_object_implementations(
            tree.root_node(),
            source.as_bytes(),
            "test.kt",
            "test",
            &existing,
            &mut out,
        );

        assert_eq!(out.len(), 1, "Expected 1 anonymous object entity");
        assert_eq!(out[0].name, "<anonymous>");
        assert_eq!(out[0].kind, EntityKind::KotlinObject);
        assert!(
            out[0].fqn.contains("Foo.bar"),
            "FQN should contain enclosing method: {}",
            out[0].fqn
        );
        assert!(
            out[0].fqn.contains("<anonymous@"),
            "FQN should contain <anonymous@LINE>"
        );

        let implements =
            crate::pipeline::parser::test_utils::collect_implements(&out[0].reference_intents);
        assert_eq!(
            implements,
            &["Iface"],
            "Expected IMPLEMENTS Iface from anonymous object"
        );
    }

    #[test]
    fn test_extract_anonymous_object_no_inheritance() {
        let source = "fun main() { val x = object { fun foo() {} } }";
        let tree = parse_kotlin(source);
        let existing = vec![ParsedEntity::new(
            "main",
            EntityKind::KotlinFunction,
            "main",
            None,
            None,
            "kotlin",
            "test.kt",
            1,
            1,
            None,
            "test",
        )];

        let mut out = Vec::new();
        extract_anonymous_object_implementations(
            tree.root_node(),
            source.as_bytes(),
            "test.kt",
            "test",
            &existing,
            &mut out,
        );

        assert!(
            out.is_empty(),
            "Anonymous object without inheritance should not create entity"
        );
    }

    #[test]
    fn test_import_class_emits_type_reference() {
        let code = "import com.example.Foo\n\nclass Bar {}";
        let tree = crate::pipeline::parser::test_utils::parse_kotlin_snippet(code)
            .expect("Failed to parse Kotlin code");
        let mut intents = Vec::new();
        collect_all_reference_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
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
    fn test_import_aliased_uses_original_name() {
        let code = "import com.example.Foo as Bar\n\nclass Baz {}";
        let tree = crate::pipeline::parser::test_utils::parse_kotlin_snippet(code)
            .expect("Failed to parse Kotlin code");
        let mut intents = Vec::new();
        collect_all_reference_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let has_foo = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::TypeReference { type_name, .. } => type_name == "com.example.Foo",
            _ => false,
        });
        let has_bar = intents.iter().any(|(i, _)| match i {
            ReferenceIntent::TypeReference { type_name, .. } => type_name == "Bar",
            _ => false,
        });
        assert!(
            has_foo,
            "Should emit TypeReference for Foo (original), got: {:?}",
            intents
        );
        assert!(
            !has_bar,
            "Should NOT emit TypeReference for Bar (alias), got: {:?}",
            intents
        );
    }

    #[test]
    fn test_import_wildcard_ignored() {
        let code = "import com.example.*\n\nclass Bar {}";
        let tree = crate::pipeline::parser::test_utils::parse_kotlin_snippet(code)
            .expect("Failed to parse Kotlin code");
        let mut intents = Vec::new();
        collect_all_reference_intents_kotlin(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("kotlin", tree.root_node(), code.as_bytes()),
            &mut intents,
        );
        let import_type_refs: Vec<_> = intents.iter().filter(|(i, _)| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "example")
        }).collect();
        assert!(
            import_type_refs.is_empty(),
            "Wildcard import should not emit type refs for package name, got: {:?}",
            import_type_refs
        );
    }

    /// An annotation with one argument may be read as a value, and what it is on
    /// as an operation on it: it is then read apart.
    #[test]
    fn an_annotation_misread_is_read_apart() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_kotlin_ng::LANGUAGE.into())
            .expect("the Kotlin grammar");
        for (source, hidden, declared) in [
            (
                "@A(\"x\")\ndata object B",
                vec!["@A(\"x\")"],
                "object_declaration",
            ),
            (
                "fun f() {\n  @A(\"x\")\n  for (b in c) d()\n}",
                vec!["@A(\"x\")"],
                "for_statement",
            ),
            (
                "fun f() {\n  return @A(\"x\") g()\n}",
                vec!["@A(\"x\")"],
                "return_expression",
            ),
            (
                "fun f() {}\n@A(\"x\")\nfun interface C {\n  fun d()\n}",
                vec!["@A(\"x\")"],
                "class_body",
            ),
            // Those the grammar reads right stay in the tree.
            (
                "@A(\"x\")\nprivate val a = b()",
                vec![],
                "property_declaration",
            ),
            ("fun f() {\n  @A b()\n}", vec![], "annotated_expression"),
        ] {
            let source = format!("{source}\nclass End\n");
            let ParsedFile {
                tree,
                hidden: found,
                ..
            } = parse(&mut parser, &source).expect("a tree");
            let texts: Vec<&str> = found.values().flatten().map(|found| &*found.text).collect();
            assert_eq!(texts, hidden, "{source}");
            assert!(!tree.root_node().has_error(), "{source}");
            assert!(tree.root_node().to_sexp().contains(declared), "{source}");
        }
    }

    /// What such an annotation is on keeps it as a decorator, with what it
    /// refers to, and is declared where it is written.
    #[test]
    fn a_declaration_keeps_the_annotations_read_apart() {
        let source = r#"package qa

fun first() {}

@Marked("x", Kind.OPEN)
@Deprecated("old")
fun interface Action {
    fun run()
}

@Marked("y") internal class Page(val size: Int) : Closeable by open() {
    fun next() {}
}

@Marked("z")
operator fun Page.plus(other: Page): Page = other

@Marked("o")
data object Only

fun loops(pages: List<Page>) {
    @Suppress("x")
    for (page in pages) page.next()
}
"#;
        let mut entities = crate::pipeline::parser::test_utils::parse_repo(&[("qa/A.kt", source)]);
        entities.retain(|entity| entity.name != "<module>");
        entities.sort_by_key(|entity| entity.start_line);
        let described: Vec<String> = entities
            .iter()
            .map(|entity| {
                let types = entity
                    .reference_intents
                    .iter()
                    .filter_map(|intent| match intent {
                        ReferenceIntent::TypeReference { type_name, .. } => {
                            Some(type_name.as_str())
                        }
                        _ => None,
                    });
                let types: std::collections::BTreeSet<&str> = types.collect();
                let types = types.into_iter().collect::<Vec<_>>().join(" ");
                format!(
                    "{}-{} {} [{}] {types}",
                    entity.start_line,
                    entity.end_line,
                    entity.fqn,
                    entity.decorators.join(" "),
                )
            })
            .collect();
        assert_eq!(
            described,
            [
                "3-3 qa.first [] ",
                "7-9 qa.Action [@Marked(\"x\", Kind.OPEN) @Deprecated(\"old\")] Deprecated Kind Kind.OPEN Marked",
                "8-8 qa.Action.run [] ",
                "11-13 qa.Page [@Marked(\"y\")] Closeable Int Marked",
                "12-12 qa.Page.next [] ",
                "16-16 qa.plus [@Marked(\"z\")] Marked Page",
                "19-19 qa.Only [@Marked(\"o\")] Marked",
                "21-24 qa.loops [] List Page Suppress",
            ]
        );
    }
}
