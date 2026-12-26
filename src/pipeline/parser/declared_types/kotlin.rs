//! The types a Kotlin file writes.

use std::ops::Range;

use tree_sitter::Node;

use super::items::item_among;
use super::table::Told;
use super::{
    Collector, Dialect, FILE, Place, Shape, block_around, child_of_kind, inner_expression,
    jvm_type, last_named_child,
};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::languages::kotlin::supertypes_of;
use crate::pipeline::parser::utils::node_text;

pub(super) const DIALECT: Dialect = Dialect {
    blocks: &[
        "block",
        "lambda_literal",
        "anonymous_function",
        "function_declaration",
        "secondary_constructor",
        "getter",
        "setter",
        "for_statement",
        "catch_block",
        "when_expression",
    ],
    functions: &[
        "function_declaration",
        "anonymous_function",
        "lambda_literal",
        "secondary_constructor",
        "anonymous_initializer",
        "getter",
        "setter",
    ],
    // The parameters of the primary constructor precede the body.
    classes: &[
        "class_declaration",
        "object_declaration",
        "companion_object",
        "object_literal",
        "enum_entry",
    ],
    supertypes: supertypes_of,
    declare,
    type_name,
    item,
    shape,
    created: Some(jvm_type),
    implicit_this: true,
    member_types: true,
    member_aliases: false,
    globals: false,
    only_values: false,
    makers: false,
};

const TYPES: [&str; 5] = [
    "user_type",
    "nullable_type",
    "function_type",
    "parenthesized_type",
    "non_nullable_type",
];

/// The class a type names (see [`jvm_type`]), without its type arguments.
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    match type_node.kind() {
        "nullable_type" | "parenthesized_type" | "non_nullable_type" => {
            type_name(child_of_kind(type_node, &TYPES)?, source)
        }
        "function_type" => Some(BUILTIN_RECEIVER.to_string()),
        "user_type" => {
            let mut cursor = type_node.walk();
            let path: Vec<String> = type_node
                .named_children(&mut cursor)
                .filter(|segment| segment.kind() == "identifier")
                .map(|segment| node_text(segment, source))
                .collect();
            jvm_type(&path.join("."))
        }
        _ => None,
    }
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    match type_node.kind() {
        "nullable_type" | "parenthesized_type" | "non_nullable_type" => {
            item(child_of_kind(type_node, &TYPES)?, source)
        }
        "user_type" => {
            let arguments = child_of_kind(type_node, &["type_arguments"])?;
            let name = type_name(type_node, source)?;
            let argument = item_among(name.trim_end_matches('>'), arguments)?;
            child_of_kind(argument, &TYPES)
        }
        _ => None,
    }
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    match node.kind() {
        "this_expression" => Some(Shape::This),
        "super_expression" => Some(Shape::Super),
        // `x!!`
        "unary_expression" => {
            child_of_kind(node, &["!!"])?;
            node.child_by_field_name("argument").map(Shape::Same)
        }
        "as_expression" => node.child_by_field_name("right").map(Shape::Of),
        // `object : Task { … }`
        "object_literal" => {
            let specifiers = child_of_kind(node, &["delegation_specifiers"])?;
            let first = child_of_kind(specifiers, &["delegation_specifier"])?;
            let created = child_of_kind(first, &["constructor_invocation", "explicit_delegation"]);
            child_of_kind(created.unwrap_or(first), &["user_type"]).map(Shape::Of)
        }
        // `a.b`, `a?.b`, `a::b`
        "navigation_expression" => {
            let last = node.child(node.child_count().checked_sub(1)?)?;
            let object = node.child(0)?;
            (last.kind() == "identifier").then_some(Shape::Member(object, last))
        }
        // Names, for the grammar.
        "identifier" => match node_text(node, source).as_str() {
            "null" => Some(Shape::Null),
            "true" | "false" => Some(Shape::Literal),
            _ => None,
        },
        _ => None,
    }
}

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    match node.kind() {
        "property_declaration" => property(node, place, out),
        "class_parameter" => {
            if let Some((name, told)) = named_and_typed(node, out)
                && let Some(class) = &place.class
            {
                out.member(name, told, class);
            }
        }
        "function_value_parameters" => parameters(node, place, out),
        // `{ it.run() }`
        "lambda_literal" if child_of_kind(node, &["lambda_parameters"]).is_none() => {
            let told = out.given_to(node);
            if told != Told::Unknown {
                out.given_parameter("it".to_string(), told, &node.byte_range());
            }
        }
        "function_declaration" => function(node, place, out),
        // `object : Table("t") { … }`, `companion object : Factory() { … }`
        "object_literal" | "companion_object" => {
            let types = supertypes_of(node, out.source);
            out.types.add_object(&types, node.byte_range());
        }
        // `context(repo: Repo)`, which the grammar is given as an annotation.
        "annotation" if out.source[node.start_byte()] != b'@' => {
            context_parameters(node, place, out);
        }
        "lambda_parameters" => {
            let mut cursor = node.walk();
            for parameter in node.named_children(&mut cursor) {
                if parameter.kind() == "multi_variable_declaration" {
                    components(parameter, &place.block, out);
                } else if let Some((name, told)) = named_and_typed(parameter, out) {
                    let is_only = node.named_child_count() == 1;
                    let told = match (told, node.parent()) {
                        (Told::Unknown, Some(function)) if is_only => out.given_to(function),
                        (told, _) => told,
                    };
                    out.variable(name, told, &place.block);
                }
            }
        }
        "for_statement" | "when_subject" => given_variable(node, place, out),
        "catch_block" => {
            if let Some((name, told)) = named_and_typed(node, out) {
                out.variable(name, told, &place.block);
            }
        }
        "is_expression" => smart_cast(node, place, out),
        "when_entry" => when_entry(node, out),
        "type_parameter" => {
            let declaration = node.parent().and_then(|list| list.parent());
            let name = child_of_kind(node, &["identifier"]);
            if let (Some(name), Some(declaration)) = (name, declaration) {
                let bound = child_of_kind(node, &TYPES).and_then(|bound| out.type_name(bound));
                out.type_alias(name, bound, &declaration.byte_range());
            }
        }
        "type_alias" => {
            let name = node.child_by_field_name("type");
            if let (Some(name), Some(written)) = (name, child_of_kind(node, &TYPES)) {
                let stands_for = out.type_name(written);
                out.type_alias(name, stands_for, &place.block);
            }
        }
        _ => {}
    }
}

/// `for (repo in repos)`, `when (val repo = open())`.
fn given_variable(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    if let Some(variable) = child_of_kind(node, &["variable_declaration"])
        && let Some((name, told)) = named_and_typed(variable, out)
    {
        let told = match (told, node.named_child(1)) {
            (Told::Unknown, Some(value)) if node.kind() == "when_subject" => out.shown(value),
            (Told::Unknown, value) => out.item_of(value),
            (told, _) => told,
        };
        out.variable(name, told, &place.block);
    }
    if let Some(variables) = child_of_kind(node, &["multi_variable_declaration"]) {
        components(variables, &place.block, out);
    }
}

/// `(name: Type, vararg names: Type)`.
fn parameters(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let mut cursor = node.walk();
    let mut is_vararg = false;
    for child in node.named_children(&mut cursor) {
        if child.kind() == "parameter_modifiers" {
            is_vararg = out.text(child).split_whitespace().any(|m| m == "vararg");
        } else if let Some((name, told)) = named_and_typed(child, out) {
            let told = if is_vararg {
                out.array_of(child_of_kind(child, &TYPES))
            } else {
                told
            };
            out.variable(name, told, &place.block);
            is_vararg = false;
        }
    }
}

/// `name: Type` in a parameter or a variable declaration.
fn named_and_typed<'t>(node: Node<'t>, out: &Collector<'_>) -> Option<(Node<'t>, Told)> {
    let name = child_of_kind(node, &["identifier"])?;
    let written = child_of_kind(node, &TYPES);
    Some((name, out.told(written, None)))
}

/// `val (a, b) = pair`.
fn components(variables: Node<'_>, scope: &Range<usize>, out: &mut Collector<'_>) {
    let mut cursor = variables.walk();
    for variable in variables.named_children(&mut cursor) {
        if let Some((name, told)) = named_and_typed(variable, out) {
            out.variable(name, told, scope);
        }
    }
}

fn property(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let from_here = node.start_byte()..place.block.end;
    if let Some(variables) = child_of_kind(node, &["multi_variable_declaration"]) {
        components(variables, &from_here, out);
        return;
    }
    let Some(variable) = child_of_kind(node, &["variable_declaration"]) else {
        return;
    };
    let Some(name) = child_of_kind(variable, &["identifier"]) else {
        return;
    };
    let told = out.told(child_of_kind(variable, &TYPES), property_value(node, out));
    // A property of an extension (`val Repo.size`) is visible as any other.
    let is_member = node
        .parent()
        .is_some_and(|body| matches!(body.kind(), "class_body" | "enum_class_body"));
    if let Some(class) = class_of_companion(node) {
        out.member(name, told.clone(), &class);
    }
    match &place.class {
        Some(class) if is_member => out.member(name, told, class),
        // One of the file is visible before its declaration.
        _ if place.block == FILE => out.variable(name, told, &place.block),
        _ => out.variable(name, told, &from_here),
    }
}

/// The value a property has: its initializer, what `by lazy { … }` gives, or
/// what its getter returns.
fn property_value<'t>(property: Node<'t>, out: &Collector<'_>) -> Option<Node<'t>> {
    let mut cursor = property.walk();
    let initializer = property
        .children(&mut cursor)
        .skip_while(|child| child.kind() != "=")
        .nth(1);
    if initializer.is_some() {
        return initializer;
    }
    let delegate = child_of_kind(property, &["property_delegate"])?;
    let call = child_of_kind(delegate, &["call_expression"])?;
    let is_lazy = call.child(0).is_some_and(|name| out.text(name) == "lazy");
    let lambda = child_of_kind(call, &["annotated_lambda"])
        .and_then(|lambda| child_of_kind(lambda, &["lambda_literal"]))?;
    last_named_child(lambda).filter(|_| is_lazy)
}

/// `fun Repo.find(…): Item`: `this` is the `Repo` in the body, and a call
/// returns the `Item`.
fn function(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let mut cursor = node.walk();
    let types: Vec<Node<'_>> = node
        .named_children(&mut cursor)
        .filter(|child| TYPES.contains(&child.kind()))
        .collect();
    let extended = types.iter().find(|ty| ty.start_byte() < name.start_byte());
    if let Some(extended) = extended {
        let told = out.written(*extended);
        out.types.names.add("this", told, node.byte_range());
    }
    let returned = types.iter().find(|ty| ty.start_byte() > name.start_byte());
    // `fun make() = Repo()`
    let value = child_of_kind(node, &["function_body"])
        .filter(|body| body.child(0).is_some_and(|start| start.kind() == "="))
        .and_then(inner_expression);
    let returned = out.told(returned.copied(), value);
    let is_method = node
        .parent()
        .is_some_and(|body| matches!(body.kind(), "class_body" | "enum_class_body"));
    let around = Place {
        block: block_around(node, DIALECT.blocks),
        ..place.clone()
    };
    // An extension is called on a value of its type, not on `this`.
    if extended.is_some() {
        let name = out.text(name);
        out.types.add_function(name, returned, &node.byte_range());
        return;
    }
    if let Some(class) = class_of_companion(node) {
        out.types
            .add_method(out.text(name), returned.clone(), &class);
    }
    out.function(name, returned, &around, is_method);
}

/// The bytes of the class `member` is one of the companion object of: it is
/// one of the class too, by its name and by that of the class.
fn class_of_companion(member: Node<'_>) -> Option<Range<usize>> {
    let companion = member.parent()?.parent()?;
    let class = companion.parent()?.parent()?;
    (companion.kind() == "companion_object").then(|| class.byte_range())
}

/// `context(repo: Repo) fun find()`: the types of its parameters are the type
/// arguments of the annotation (see `languages/kotlin/text.rs`).
fn context_parameters(annotation: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let declaration = annotation.parent().and_then(|modifiers| modifiers.parent());
    let types = child_of_kind(annotation, &["user_type"])
        .and_then(|user_type| child_of_kind(user_type, &["type_arguments"]));
    let (Some(types), Some("function_declaration")) = (types, declaration.map(|d| d.kind())) else {
        return;
    };
    let mut cursor = types.walk();
    for projection in types.named_children(&mut cursor) {
        let before = &out.source[types.start_byte()..projection.start_byte()];
        let name = String::from_utf8_lossy(before)
            .trim_end()
            .strip_suffix(':')
            .and_then(|before| before.rsplit(['(', ',']).next())
            .map(|name| name.trim().to_string());
        if let (Some(name), Some(written)) = (name, child_of_kind(projection, &TYPES)) {
            let told = out.written(written);
            out.types.names.add(name, told, place.block.clone());
        }
    }
}

/// `x is Repo`: `x` is a `Repo` in the rest of the condition and where it
/// holds; after `if (x !is Repo) return`, in the rest of the block.
fn smart_cast(check: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| check.child_by_field_name(name);
    let (Some(name), Some(written)) = (field("left"), field("right")) else {
        return;
    };
    if name.kind() != "identifier" {
        return;
    }
    let is_negated = child_of_kind(check, &["!is"]).is_some();
    let scope = if is_negated {
        check.end_byte()..place.block.end
    } else {
        check.end_byte()..holding_end(check)
    };
    let told = out.written(written);
    out.variable(name, told, &scope);
}

/// Where what `check` says stops holding: the end of the branch of the `if`
/// it is a condition of, or of the conjunction it is in.
fn holding_end(check: Node<'_>) -> usize {
    let mut condition = check;
    while let Some(parent) = condition.parent() {
        match parent.kind() {
            "parenthesized_expression" => {}
            "binary_expression" if child_of_kind(parent, &["&&"]).is_some() => {}
            "if_expression" => {
                let is_condition =
                    parent.child_by_field_name("condition").map(|c| c.id()) == Some(condition.id());
                let branch = condition.next_named_sibling();
                return match branch {
                    Some(branch) if is_condition => branch.end_byte(),
                    _ => condition.end_byte(),
                };
            }
            _ => break,
        }
        condition = parent;
    }
    condition.end_byte()
}

/// `when (x) { is Repo -> … }`: `x` is a `Repo` in the branch.
fn when_entry(entry: Node<'_>, out: &mut Collector<'_>) {
    let mut cursor = entry.walk();
    let conditions: Vec<Node<'_>> = entry
        .children_by_field_name("condition", &mut cursor)
        .collect();
    // `is Repo if repo.isOpen ->`: the grammar is given its guard as another
    // condition.
    let is_guard = |guard: &Node<'_>| {
        out.source[..guard.start_byte()]
            .trim_ascii_end()
            .ends_with(b"if")
    };
    let condition = match conditions.as_slice() {
        [condition] => condition,
        [condition, guard] if is_guard(guard) => condition,
        _ => return,
    };
    let subject = entry
        .parent()
        .and_then(|when| child_of_kind(when, &["when_subject"]))
        .and_then(|subject| child_of_kind(subject, &["identifier", "variable_declaration"]));
    let subject = subject.and_then(|subject| match subject.kind() {
        "identifier" => Some(subject),
        _ => child_of_kind(subject, &["identifier"]),
    });
    let is_test = condition.kind() == "type_test" && child_of_kind(*condition, &["!is"]).is_none();
    if let Some(name) = subject
        && let Some(written) = child_of_kind(*condition, &TYPES).filter(|_| is_test)
    {
        let told = out.written(written);
        out.variable(name, told, &entry.byte_range());
    }
}
