//! The types a C or C++ file writes.

use std::ops::Range;

use tree_sitter::Node;

use super::items::item_among;
use super::table::Told;
use super::{
    CONTAINER, Collector, Dialect, FILE, Outside, POINTS_TO, Place, Shape, block_around,
    child_of_kind,
};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::languages::cpp::{
    is_in_body, names_of, namespace_path, untyped_parameters,
};
use crate::pipeline::parser::utils::node_text;

pub(super) const DIALECT: Dialect = Dialect {
    blocks: &[
        "compound_statement",
        "for_statement",
        "for_range_loop",
        "if_statement",
        "while_statement",
        "switch_statement",
        "catch_clause",
        "lambda_expression",
        "function_definition",
        "namespace_definition",
    ],
    functions: &[],
    classes: &["class_specifier", "struct_specifier", "union_specifier"],
    supertypes,
    declare,
    type_name,
    item,
    shape,
    created: None,
    implicit_this: true,
    member_types: false,
    member_aliases: true,
    globals: false,
    only_values: true,
    makers: false,
};

/// The smart pointers, whose `->` reaches the object they hold.
const POINTERS: [&str; 5] = [
    "unique_ptr",
    "shared_ptr",
    "weak_ptr",
    "optional",
    "intrusive_ptr",
];

/// The functions returning what their template argument names.
const CASTS: [&str; 6] = [
    "static_cast",
    "dynamic_cast",
    "reinterpret_cast",
    "const_cast",
    "make_unique",
    "make_shared",
];

fn supertypes(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(bases) = child_of_kind(declaration, &["base_class_clause"]) else {
        return Vec::new();
    };
    let mut cursor = bases.walk();
    let bases = bases.named_children(&mut cursor);
    bases.filter_map(|base| type_name(base, source)).collect()
}

/// The type a type node names, with its namespace and without its template
/// arguments: `None` for `auto`. A smart pointer names the type it holds,
/// after [`POINTS_TO`].
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    let field = |name| type_node.child_by_field_name(name);
    match type_node.kind() {
        "primitive_type" | "sized_type_specifier" => Some(BUILTIN_RECEIVER.to_string()),
        "type_identifier" | "identifier" => Some(node_text(type_node, source)),
        "type_descriptor" => type_name(field("type")?, source),
        "struct_specifier" | "class_specifier" | "union_specifier" | "enum_specifier" => {
            type_name(field("name")?, source)
        }
        "template_type" => {
            let name = node_text(field("name")?, source);
            if POINTERS.contains(&name.as_str()) {
                let held = field("arguments")?.named_child(0)?;
                return Some(format!("{POINTS_TO}{}", type_name(held, source)?));
            }
            Some(name)
        }
        "qualified_identifier" => {
            let name = type_name(field("name")?, source)?;
            if name.starts_with(POINTS_TO) || name == BUILTIN_RECEIVER {
                return Some(name);
            }
            let scope = field("scope").map(|scope| match scope.kind() {
                "template_type" => scope
                    .child_by_field_name("name")
                    .map_or_else(String::new, |name| node_text(name, source)),
                _ => node_text(scope, source),
            });
            match scope.filter(|scope| !scope.is_empty()) {
                Some(scope) => Some(format!("{scope}::{name}")),
                None => Some(name),
            }
        }
        _ => None,
    }
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let field = |name| type_node.child_by_field_name(name);
    match type_node.kind() {
        "type_descriptor" => item(field("type")?, source),
        "qualified_identifier" => item(field("name")?, source),
        "template_type" => {
            let arguments = field("arguments")?;
            let name = node_text(field("name")?, source);
            if POINTERS.contains(&name.as_str()) {
                return item(arguments.named_child(0)?, source);
            }
            item_among(&name, arguments)
        }
        _ => None,
    }
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        // `*p`, `&x`
        "pointer_expression" => field("argument").map(Shape::Same),
        "new_expression" => field("type").map(Shape::Of),
        "qualified_identifier" => Some(type_name(node, source).map_or(Shape::Other, Shape::Name)),
        "call_expression" => {
            // `static_cast<Repo *>(p)`, `std::make_unique<Repo>(…)`
            let mut callee = field("function")?;
            while callee.kind() == "qualified_identifier" {
                callee = callee.child_by_field_name("name")?;
            }
            if callee.kind() != "template_function" {
                return None;
            }
            let name = node_text(callee.child_by_field_name("name")?, source);
            let argument = callee.child_by_field_name("arguments")?.named_child(0)?;
            Some(if CASTS.contains(&name.as_str()) {
                Shape::Of(argument)
            } else {
                Shape::Other
            })
        }
        "user_defined_literal" | "raw_string_literal" => Some(Shape::Literal),
        _ => None,
    }
}

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "declaration" => {
            // One of a function sees what precedes it, one of a file what a
            // function above it reads too (`extern`).
            let scope = if place.block == FILE {
                place.block.clone()
            } else {
                node.start_byte()..place.block.end
            };
            for (name, told) in declarators(node, out) {
                out.variable(name, told, &scope);
            }
            if let Some(name) = misread_variable(node) {
                let told = out.told(field("type"), None);
                out.variable(name, told, &scope);
            } else {
                returned_by(node, place, out);
            }
        }
        "field_declaration" => {
            if let Some(class) = &place.class {
                for (name, told) in declarators(node, out) {
                    out.member(name, told, class);
                }
            }
            returned_by(node, place, out);
        }
        "function_definition" => {
            if let Some(function) = function_declarator(node) {
                parameters(function, &node.byte_range(), out);
            }
            let untyped = untyped_parameters(node, out.source).unwrap_or_default();
            let words = untyped.split(|c: char| !c.is_alphanumeric() && c != '_');
            for name in words.filter(|word| !word.is_empty()) {
                let scope = node.byte_range();
                out.types
                    .add_variable(name.to_string(), Told::Unknown, &scope);
            }
            returned_by(node, place, out);
        }
        "lambda_expression" => {
            if let Some(function) = field("declarator") {
                parameters(function, &node.byte_range(), out);
            }
        }
        "catch_clause" => parameters(node, &node.byte_range(), out),
        "for_range_loop" => {
            for (name, told) in declarators(node, out) {
                let told = match told {
                    Told::Unknown => out.item_of(field("right")),
                    told => told,
                };
                out.variable(name, told, &node.byte_range());
            }
        }
        "alias_declaration" | "type_definition" => {
            let name = field("name").or_else(|| field("declarator"));
            if let (Some(name), Some(written)) = (name, field("type"))
                && name.kind() == "type_identifier"
                && written.child_by_field_name("body").is_none()
            {
                let stands_for = out.type_name(written);
                let is_member = node
                    .parent()
                    .is_some_and(|body| body.kind() == "field_declaration_list");
                let class = place.class.as_ref().filter(|_| is_member);
                out.type_alias(name, stands_for, class.unwrap_or(&place.block));
            }
        }
        "namespace_definition" => {
            if let Some(path) = namespace_path(node, out.source) {
                out.types.add_namespace(&node.byte_range(), path);
            }
        }
        "type_parameter_declaration" | "optional_type_parameter_declaration" => {
            let declaration = node.parent().and_then(|list| list.parent());
            let name = child_of_kind(node, &["type_identifier"]);
            if let (Some(name), Some(declaration)) = (name, declaration) {
                out.type_alias(name, None, &declaration.byte_range());
            }
        }
        _ => {}
    }
}

/// The variables a declaration names, but for functions.
fn declarators<'t>(declaration: Node<'t>, out: &Collector<'_>) -> Vec<(Node<'t>, Told)> {
    let written = declaration.child_by_field_name("type");
    let mut found = Vec::new();
    let mut cursor = declaration.walk();
    for declarator in declaration.children_by_field_name("declarator", &mut cursor) {
        let value = declarator
            .child_by_field_name("value")
            .filter(|value| !matches!(value.kind(), "argument_list" | "initializer_list"));
        if let Some((name, made_of)) = declared_name(declarator) {
            let told = match made_of {
                Some(CONTAINER) => out.array_of(written),
                Some(made_of) => Told::Written(made_of.to_string()),
                None => out.told(written, value),
            };
            found.push((name, told));
        } else {
            let mut cursor = declarator.walk();
            let binding = child_of_kind(declarator, &["structured_binding_declarator"]);
            let names = binding
                .into_iter()
                .flat_map(|binding| binding.named_children(&mut cursor).collect::<Vec<_>>());
            found.extend(names.map(|name| (name, Told::Unknown)));
        }
    }
    found
}

/// The name in `*x`, `&x`, `x[3]` or `x = …`, and what it is of when that is
/// not the type written: an array of it, or a function returning it (`(*x)()`).
/// `None` for a function.
fn declared_name(declarator: Node<'_>) -> Option<(Node<'_>, Option<&'static str>)> {
    let mut current = declarator;
    let mut made_of = None;
    loop {
        match current.kind() {
            "identifier" | "field_identifier" => return Some((current, made_of)),
            "array_declarator" => made_of = Some(CONTAINER),
            "function_declarator" if is_pointer_to_function(current) => {
                made_of = Some(BUILTIN_RECEIVER);
            }
            "init_declarator"
            | "pointer_declarator"
            | "reference_declarator"
            | "parenthesized_declarator" => {}
            _ => return None,
        }
        current = current.child_by_field_name("declarator").or_else(|| {
            child_of_kind(
                current,
                &[
                    "identifier",
                    "field_identifier",
                    "pointer_declarator",
                    "reference_declarator",
                    "array_declarator",
                ],
            )
        })?;
    }
}

/// Whether `declarator` is that of a pointer to a function: `(*run)(int)`.
fn is_pointer_to_function(declarator: Node<'_>) -> bool {
    let inner = declarator.child_by_field_name("declarator");
    let inner = inner.filter(|inner| inner.kind() == "parenthesized_declarator");
    let pointers = ["pointer_declarator", "reference_declarator"];
    inner.is_some_and(|inner| child_of_kind(inner, &pointers).is_some())
}

/// The variable of `Repo repo(path);`, which reads in the body of a function
/// as the declaration of one taking a `path`.
fn misread_variable(declaration: Node<'_>) -> Option<Node<'_>> {
    let declarator = declaration.child_by_field_name("declarator")?;
    let name = declarator.child_by_field_name("declarator")?;
    let parameters = declarator.child_by_field_name("parameters")?;
    let is_variable = declarator.kind() == "function_declarator"
        && name.kind() == "identifier"
        && parameters.named_child_count() > 0
        && is_in_body(declaration);
    is_variable.then_some(name)
}

/// The `function_declarator` of a definition: `Repo *Pool::open(int n)`.
fn function_declarator(definition: Node<'_>) -> Option<Node<'_>> {
    let mut current = definition.child_by_field_name("declarator")?;
    while current.kind() != "function_declarator" {
        current = current
            .child_by_field_name("declarator")
            .or_else(|| child_of_kind(current, &["function_declarator"]))?;
    }
    Some(current)
}

/// The function a declaration or a definition names, with the type it
/// returns.
fn returned_by(declaration: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let function = function_declarator(declaration);
    let name = function.and_then(|function| function.child_by_field_name("declarator"));
    let written = declaration.child_by_field_name("type");
    if let Some(name) = name.filter(|name| name.kind() == "qualified_identifier")
        && declaration.kind() == "function_definition"
    {
        // `Repo *Pool::open() { … }`, `Pool::Pool() { … }`
        let returned = written.map_or(Told::Nothing, |written| out.written(written));
        let (mut names, _) = names_of(name, out.source);
        let function = names.pop().unwrap_or_default();
        out.types.outside.push(Outside {
            definition: declaration.byte_range(),
            class: names.join("::"),
            named_at: name.byte_range(),
            function,
            returned,
        });
        return;
    }
    let (Some(name), Some(written)) = (name, written) else {
        return;
    };
    if matches!(name.kind(), "identifier" | "field_identifier") {
        let returned = out.written(written);
        let around = Place {
            block: block_around(declaration, DIALECT.blocks),
            ..place.clone()
        };
        let is_method = name.kind() == "field_identifier";
        out.function(name, returned, &around, is_method);
    }
}

fn parameters(owner: Node<'_>, scope: &Range<usize>, out: &mut Collector<'_>) {
    let Some(list) = owner.child_by_field_name("parameters") else {
        return;
    };
    let mut cursor = list.walk();
    for parameter in list.named_children(&mut cursor) {
        for (name, told) in declarators(parameter, out) {
            out.variable(name, told, scope);
        }
    }
}
