//! The types a Java file writes.

use tree_sitter::Node;

use super::items::item_among;
use super::table::Told;
use super::{
    CONTAINER, Collector, Dialect, Place, Shape, child_of_kind, jvm_type, last_named_child,
};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::utils::node_text;

pub(super) const DIALECT: Dialect = Dialect {
    blocks: &[
        "block",
        "constructor_body",
        "switch_block",
        "switch_rule",
        "for_statement",
        "catch_clause",
        "try_with_resources_statement",
        "lambda_expression",
        "method_declaration",
        "constructor_declaration",
        "compact_constructor_declaration",
    ],
    functions: &[],
    classes: &[
        "class_body",
        "interface_body",
        "enum_body",
        "annotation_type_body",
    ],
    supertypes,
    declare,
    type_name,
    item,
    shape,
    created: None,
    implicit_this: true,
    member_types: true,
    member_aliases: false,
    globals: false,
    only_values: false,
    makers: false,
};

/// Those of a class, of an interface or of the class of an object
/// (`new Base() { … }`).
pub(crate) fn supertypes(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    let created = declaration.child_by_field_name("type");
    let mut named: Vec<Node<'_>> = created.into_iter().collect();
    let mut cursor = declaration.walk();
    for clause in declaration.named_children(&mut cursor) {
        let types = match clause.kind() {
            "superclass" => Some(clause),
            "super_interfaces" | "extends_interfaces" => child_of_kind(clause, &["type_list"]),
            _ => None,
        };
        if let Some(types) = types {
            named.extend(types.named_children(&mut types.walk()));
        }
    }
    named
        .into_iter()
        .filter_map(|named| type_path(named, source))
        .collect()
}

/// The class a declared type names (see [`jvm_type`]). `None` for `var`.
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    match type_node.kind() {
        "array_type" => return Some(CONTAINER.to_string()),
        "integral_type" | "floating_point_type" | "boolean_type" | "void_type" => {
            return Some(BUILTIN_RECEIVER.to_string());
        }
        _ => {}
    }
    jvm_type(&type_path(type_node, source)?)
}

/// The path naming the type `node` writes, without its type arguments nor its
/// annotations: `Outer<String>.Inner<T>` → `Outer.Inner`.
pub(crate) fn type_path(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    let mut parts = node
        .named_children(&mut cursor)
        .filter_map(|part| type_path(part, source));
    match node.kind() {
        "type_identifier" | "identifier" => Some(node_text(node, source)),
        "generic_type" | "catch_type" => parts.next(),
        // `@NonNull Repo`
        "annotated_type" => parts.last(),
        "scoped_type_identifier" | "field_access" | "scoped_identifier" => {
            Some(parts.collect::<Vec<_>>().join("."))
        }
        _ => None,
    }
}

/// The value `outer.new Inner()` is made in, and the type it names.
pub(crate) fn inner_creation(creation: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let outer = creation.child(0)?;
    let is_inner = creation.child(1).is_some_and(|dot| dot.kind() == ".");
    let created = creation.child_by_field_name("type")?;
    is_inner.then_some((outer, created))
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    match type_node.kind() {
        "array_type" => type_node.child_by_field_name("element"),
        "generic_type" => {
            let arguments = child_of_kind(type_node, &["type_arguments"])?;
            let name = type_path(type_node, source)?;
            let argument = item_among(&name, arguments)?;
            // `? extends Repo`
            if argument.kind() == "wildcard" {
                return last_named_child(argument);
            }
            Some(argument)
        }
        _ => None,
    }
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    match node.kind() {
        // `Outer.this`
        "field_access" => {
            let field = node.child_by_field_name("field")?;
            let object = node.child_by_field_name("object")?;
            (field.kind() == "this").then_some(Shape::Same(object))
        }
        "object_creation_expression" => {
            inner_creation(node).map(|(outer, inner)| Shape::OfInner(outer, inner))
        }
        // The type of a method reference: `List<String>::size`.
        "generic_type" | "scoped_type_identifier" => type_name(node, source).map(Shape::Name),
        _ => None,
    }
}

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let from_here = node.start_byte()..place.block.end;
    match node.kind() {
        "local_variable_declaration" => {
            for (name, told) in declarators(node, out) {
                out.variable(name, told, &from_here);
            }
        }
        "field_declaration" | "constant_declaration" => {
            if let Some(class) = &place.class {
                for (name, told) in declarators(node, out) {
                    out.member(name, told, class);
                }
            }
        }
        "method_declaration" => {
            if let (Some(name), Some(returned)) = (field("name"), field("type")) {
                let returned = out.written(returned);
                out.function(name, returned, place, true);
            }
        }
        "class_declaration" | "enum_declaration" => logger(node, out),
        // `new Thread() { … }`
        "object_creation_expression" => {
            let made_from = field("type").and_then(|created| type_path(created, out.source));
            if let Some(body) = child_of_kind(node, &["class_body"]) {
                let types: Vec<String> = made_from.into_iter().collect();
                out.types.add_object(&types, body.byte_range());
            }
        }
        // The components of a record are its fields.
        "record_declaration" => record(node, out),
        "formal_parameters" if !is_of_record(node) => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if let Some((name, told)) = parameter(child, out) {
                    out.variable(name, told, &place.block);
                }
            }
        }
        "inferred_parameters" if only_name(node).is_none() => {
            out.pattern(node, &["identifier"], &place.block);
        }
        "lambda_expression" => {
            if let Some(name) = field("parameters").and_then(only_name) {
                let told = out.given_to(node);
                out.variable(name, told, &place.block);
            }
        }
        // `for (Type x : xs)`: not visible in `xs`.
        "enhanced_for_statement" => {
            if let (Some(name), Some(body)) = (field("name"), field("body")) {
                let told = match out.told(field("type"), None) {
                    Told::Unknown => out.item_of(field("value")),
                    told => told,
                };
                out.variable(name, told, &body.byte_range());
            }
        }
        // `catch (A | B x)` tells no type.
        "catch_formal_parameter" => {
            let types = child_of_kind(node, &["catch_type"]);
            let single = types.filter(|types| types.named_child_count() == 1);
            if let Some(name) = field("name") {
                let told = out.told(single, None);
                out.variable(name, told, &place.block);
            }
        }
        "resource" => {
            if let Some(name) = field("name") {
                let told = out.told(field("type"), field("value"));
                out.variable(name, told, &from_here);
            }
        }
        // A pattern variable stays visible after the `if` it is tested in
        // (`if (!(o instanceof Type x)) return;`).
        "instanceof_expression" => {
            if let Some(name) = field("name") {
                let told = out.told(field("right"), None);
                out.variable(name, told, &from_here);
            }
        }
        "type_pattern" | "record_pattern_component" => {
            let mut cursor = node.walk();
            let parts: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
            if let [.., declared, name] = parts.as_slice()
                && name.kind() == "identifier"
            {
                let told = out.written(*declared);
                out.variable(*name, told, &from_here);
            }
        }
        "type_parameter" => {
            let declaration = node.parent().and_then(|list| list.parent());
            let name = child_of_kind(node, &["type_identifier"]);
            if let (Some(name), Some(declaration)) = (name, declaration) {
                let bound = child_of_kind(node, &["type_bound"])
                    .and_then(|bound| bound.named_child(0))
                    .and_then(|bound| out.type_name(bound));
                out.type_alias(name, bound, &declaration.byte_range());
            }
        }
        _ => {}
    }
}

/// The parameter of `it -> …` or `(it) -> …`, the only one.
fn only_name(parameters: Node<'_>) -> Option<Node<'_>> {
    match parameters.kind() {
        "identifier" => Some(parameters),
        "inferred_parameters" => parameters
            .named_child(0)
            .filter(|_| parameters.named_child_count() == 1),
        _ => None,
    }
}

/// A record, whose components are its fields.
fn record(node: Node<'_>, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    logger(node, out);
    if let (Some(parameters), Some(body)) = (field("parameters"), field("body")) {
        let mut cursor = parameters.walk();
        for component in parameters.named_children(&mut cursor) {
            if let Some((name, told)) = parameter(component, out) {
                out.member(name, told, &body.byte_range());
            }
        }
    }
}

/// The logger of a type: `@Slf4j class Page { … }`.
fn logger(declaration: Node<'_>, out: &mut Collector<'_>) {
    let Some(modifiers) = child_of_kind(declaration, &["modifiers"]) else {
        return;
    };
    let mut cursor = modifiers.walk();
    let annotations: Vec<String> = modifiers
        .named_children(&mut cursor)
        .filter(|modifier| matches!(modifier.kind(), "marker_annotation" | "annotation"))
        .filter_map(|annotation| Some(out.text(annotation.child_by_field_name("name")?)))
        .collect();
    if let Some(body) = declaration.child_by_field_name("body") {
        let annotations = annotations.iter().map(String::as_str);
        out.types.add_logger(annotations, &body.byte_range());
    }
}

fn is_of_record(parameters: Node<'_>) -> bool {
    parameters
        .parent()
        .is_some_and(|owner| owner.kind() == "record_declaration")
}

/// The names of `Type a = …, b[] = …;`.
fn declarators<'t>(declaration: Node<'t>, out: &Collector<'_>) -> Vec<(Node<'t>, Told)> {
    let mut cursor = declaration.walk();
    declaration
        .children_by_field_name("declarator", &mut cursor)
        .filter_map(|declarator| {
            let name = declarator.child_by_field_name("name")?;
            let told = if declarator.child_by_field_name("dimensions").is_some() {
                out.array_of(declaration.child_by_field_name("type"))
            } else {
                let value = declarator.child_by_field_name("value");
                out.told(declaration.child_by_field_name("type"), value)
            };
            Some((name, told))
        })
        .collect()
}

/// `Type a`, `Type a[]`, `Type... a`.
fn parameter<'t>(parameter: Node<'t>, out: &Collector<'_>) -> Option<(Node<'t>, Told)> {
    match parameter.kind() {
        "formal_parameter" => {
            let name = parameter.child_by_field_name("name")?;
            if parameter.child_by_field_name("dimensions").is_some() {
                return Some((name, out.array_of(parameter.child_by_field_name("type"))));
            }
            Some((name, out.told(parameter.child_by_field_name("type"), None)))
        }
        "spread_parameter" => {
            let declarator = child_of_kind(parameter, &["variable_declarator"])?;
            let mut cursor = parameter.walk();
            let written = parameter
                .named_children(&mut cursor)
                .find(|child| !matches!(child.kind(), "modifiers" | "variable_declarator"));
            Some((
                declarator.child_by_field_name("name")?,
                out.array_of(written),
            ))
        }
        _ => None,
    }
}
