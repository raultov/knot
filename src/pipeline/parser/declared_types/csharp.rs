//! The types a C# file writes.

use tree_sitter::Node;

use super::items::item_among;
use super::table::Told;
use super::{
    CONTAINER, Collector, Dialect, Place, Shape, block_around, child_of_kind, last_named_child,
};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::utils::node_text;

pub(super) const DIALECT: Dialect = Dialect {
    // An `if` is not one: a pattern or `out` variable of its condition stays
    // visible after it.
    blocks: &[
        "block",
        "switch_section",
        "switch_expression_arm",
        "for_statement",
        "foreach_statement",
        "while_statement",
        "do_statement",
        "using_statement",
        "fixed_statement",
        "catch_clause",
        "lambda_expression",
        "anonymous_method_expression",
        "local_function_statement",
        "query_expression",
        "method_declaration",
        "constructor_declaration",
        "destructor_declaration",
        "operator_declaration",
        "conversion_operator_declaration",
        "indexer_declaration",
        "property_declaration",
        "event_declaration",
        "accessor_declaration",
        "delegate_declaration",
        "field_declaration",
    ],
    functions: &[
        "method_declaration",
        "constructor_declaration",
        "destructor_declaration",
        "operator_declaration",
        "conversion_operator_declaration",
        "accessor_declaration",
        "local_function_statement",
        "lambda_expression",
        "anonymous_method_expression",
    ],
    classes: &[
        "class_declaration",
        "interface_declaration",
        "struct_declaration",
        "record_declaration",
        "enum_declaration",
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

fn supertypes(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(bases) = child_of_kind(declaration, &["base_list"]) else {
        return Vec::new();
    };
    let mut cursor = bases.walk();
    let bases = bases.named_children(&mut cursor).map(|base| {
        // `record B(int n) : A(n)`
        let named = match base.kind() {
            "primary_constructor_base_type" => base.child_by_field_name("type"),
            _ => None,
        };
        named.unwrap_or(base)
    });
    bases.filter_map(|base| type_name(base, source)).collect()
}

/// The type a type node names, as it is written, without type arguments and
/// nullable marker. `None` for `var` and `dynamic`.
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    match type_node.kind() {
        "implicit_type" => None,
        "nullable_type" => type_name(type_node.child_by_field_name("type")?, source),
        "array_type" | "tuple_type" | "pointer_type" => Some(CONTAINER.to_string()),
        "predefined_type" => Some(BUILTIN_RECEIVER.to_string()),
        "ref_type" | "scoped_type" => type_name(type_node.child_by_field_name("type")?, source),
        _ => {
            let raw = node_text(type_node, source);
            let name = raw.split(['<', '[', '?']).next()?.trim();
            // `Task<Repo>`: only `await` gives its value a name.
            (!name.is_empty() && name != "dynamic").then(|| name.to_string())
        }
    }
}

/// The type a call to a function returning `type_node` gives once awaited:
/// `Repo` for `Task<Repo>`.
fn returned_type(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    if type_node.kind() == "generic_name" {
        let generic = child_of_kind(type_node, &["identifier"])?;
        if matches!(node_text(generic, source).as_str(), "Task" | "ValueTask") {
            let arguments = child_of_kind(type_node, &["type_argument_list"])?;
            return type_name(arguments.named_child(0)?, source);
        }
    }
    type_name(type_node, source)
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    match type_node.kind() {
        "nullable_type" | "ref_type" | "scoped_type" => {
            item(type_node.child_by_field_name("type")?, source)
        }
        "array_type" => type_node.child_by_field_name("type"),
        "qualified_name" => item(type_node.child_by_field_name("name")?, source),
        "generic_name" => {
            let name = node_text(child_of_kind(type_node, &["identifier"])?, source);
            let arguments = child_of_kind(type_node, &["type_argument_list"])?;
            item_among(&name, arguments)
        }
        _ => None,
    }
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        // `x!`
        "postfix_unary_expression" => node_text(node, source)
            .ends_with('!')
            .then(|| node.child(0))
            .flatten()
            .map(Shape::Same),
        "base" | "base_expression" => Some(Shape::Super),
        "this_expression" => Some(Shape::This),
        "as_expression" => field("right").map(Shape::Of),
        // `Ext.Do<int>`, `Repo<User>.Create()`
        "generic_name" => {
            let name = child_of_kind(node, &["identifier"])?;
            Some(Shape::Name(node_text(name, source)))
        }
        // `a?.B`
        "conditional_access_expression" => {
            let binding = child_of_kind(node, &["member_binding_expression"])?;
            let name = binding.child_by_field_name("name")?;
            Some(Shape::Member(field("condition")?, name))
        }
        "predefined_type" => Some(Shape::Of(node)),
        "qualified_name" => Some(Shape::Name(node_text(node, source))),
        "interpolated_string_expression"
        | "verbatim_string_literal"
        | "raw_string_literal"
        | "integer_literal"
        | "real_literal"
        | "typeof_expression" => Some(Shape::Literal),
        "implicit_array_creation_expression" | "collection_expression" => Some(Shape::Container),
        _ => None,
    }
}

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let mut cursor = node.walk();
    match node.kind() {
        "variable_declaration" => variables(node, place, out),
        "property_declaration" => {
            if let (Some(name), Some(class)) = (field("name"), &place.class) {
                let told = out.told(field("type"), None);
                out.member(name, told, class);
            }
        }
        // The parameters of a primary constructor are visible in the class.
        "parameter_list" => parameters(node, place, out),
        "parameter"
            if node
                .parent()
                .is_some_and(|parent| parent.kind() != "parameter_list") =>
        {
            if let Some(name) = field("name") {
                let told = out.told(field("type"), None);
                out.variable(name, told, &place.block);
            }
        }
        // `x => …`
        "implicit_parameter" => {
            let function = node.parent().filter(|it| it.kind() == "lambda_expression");
            let told = function.map_or(Told::Unknown, |function| out.given_to(function));
            out.variable(node, told, &place.block);
        }
        // The collection is evaluated outside the scope of the variable.
        "foreach_statement" => {
            if let (Some(name), Some(body)) = (field("left"), field("body")) {
                let scope = body.byte_range();
                if name.kind() == "identifier" {
                    let told = match out.told(field("type"), None) {
                        Told::Unknown => out.item_of(field("right")),
                        told => told,
                    };
                    out.variable(name, told, &scope);
                } else {
                    out.pattern(name, &["identifier"], &scope);
                }
            }
        }
        // `join T x in …`, `let x = …`: the name has no field.
        "join_clause" | "join_into_clause" | "let_clause" => {
            let declared = field("type");
            let name = node.named_children(&mut cursor).find(|child| {
                child.kind() == "identifier" && Some(child.id()) != declared.map(|ty| ty.id())
            });
            if let Some(name) = name {
                let told = out.told(declared, None);
                out.variable(name, told, &place.block);
            }
        }
        "declaration_pattern"
        | "recursive_pattern"
        | "var_pattern"
        | "list_pattern"
        | "tuple_pattern"
        | "parenthesized_variable_designation"
        | "declaration_expression"
        | "catch_declaration"
        | "from_clause" => {
            let told = out.told(field("type"), None);
            for name in node.children_by_field_name("name", &mut cursor) {
                out.variable(name, told.clone(), &place.block);
            }
        }
        "method_declaration" | "local_function_statement" => {
            let returned = field("returns").or_else(|| field("type"));
            if let (Some(name), Some(returned)) = (field("name"), returned) {
                let returned = Told::written(returned_type(returned, out.source));
                let is_method = node.kind() == "method_declaration";
                let around = Place {
                    block: block_around(node, DIALECT.blocks),
                    ..place.clone()
                };
                out.function(name, returned, &around, is_method);
            }
        }
        "type_parameter" => {
            let declaration = node.parent().and_then(|list| list.parent());
            if let (Some(name), Some(declaration)) = (field("name"), declaration) {
                let bound = constraint(declaration, &out.text(name), out);
                out.type_alias(name, bound, &declaration.byte_range());
            }
        }
        _ => {}
    }
}

/// `T a = …, b;`, variables or fields.
fn variables(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let is_field = node.parent().is_some_and(|parent| {
        matches!(
            parent.kind(),
            "field_declaration" | "event_field_declaration"
        )
    });
    let mut cursor = node.walk();
    for declarator in node.named_children(&mut cursor) {
        let Some(name) = declarator
            .child_by_field_name("name")
            .filter(|_| declarator.kind() == "variable_declarator")
        else {
            continue;
        };
        // The value has no field of its own.
        let value = last_named_child(declarator).filter(|value| value.id() != name.id());
        let told = out.told(field("type"), value);
        match &place.class {
            Some(class) if is_field => out.member(name, told, class),
            _ => out.variable(name, told, &place.block),
        }
    }
}

/// The parameters of a function, or those of a primary constructor, which are
/// visible in the class.
fn parameters(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let owner = node.parent().map_or("", |owner| owner.kind());
    let class = place
        .class
        .as_ref()
        .filter(|_| DIALECT.classes.contains(&owner));
    let array = child_of_kind(node, &["array_type"]);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        // `params T[] xs` is no `parameter` of its own.
        let (name, told) = match child.kind() {
            "parameter" => (
                child.child_by_field_name("name"),
                out.told(child.child_by_field_name("type"), None),
            ),
            "identifier" if array.is_some() => (Some(child), out.told(array, None)),
            _ => continue,
        };
        match (name, class) {
            (Some(name), Some(class)) => out.member(name, told, class),
            (Some(name), None) => out.variable(name, told, &place.block),
            (None, _) => {}
        }
    }
}

/// The type `where name : Type` requires of a type parameter.
fn constraint(declaration: Node<'_>, name: &str, out: &Collector<'_>) -> Option<String> {
    let mut cursor = declaration.walk();
    let clause = declaration.named_children(&mut cursor).find(|child| {
        child.kind() == "type_parameter_constraints_clause"
            && child
                .named_child(0)
                .is_some_and(|parameter| out.text(parameter) == name)
    })?;
    let mut cursor = clause.walk();
    clause
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "type_parameter_constraint")
        .find_map(|child| out.type_name(child.child_by_field_name("type")?))
}
