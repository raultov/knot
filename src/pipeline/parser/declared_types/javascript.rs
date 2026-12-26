//! The types a JavaScript or TypeScript file writes.

use std::ops::Range;

use tree_sitter::Node;

use super::items::item_among;
use super::table::{Expression, Table, Told};
use super::{
    CONTAINER, Collector, Dialect, FILE, Object, Place, Shape, block_around, child_of_kind,
    inner_expression,
};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::utils::node_text;

pub(super) const DIALECT: Dialect = Dialect {
    blocks: &[
        "statement_block",
        "for_statement",
        "for_in_statement",
        "catch_clause",
        "switch_body",
        "function_declaration",
        "function_expression",
        "generator_function_declaration",
        "generator_function",
        "arrow_function",
        "method_definition",
        "class_static_block",
        // The parameters of a type are names of nothing else.
        "function_type",
        "constructor_type",
        "function_signature",
        "method_signature",
        "abstract_method_signature",
        "call_signature",
        "construct_signature",
        "index_signature",
    ],
    functions: &[
        "function_declaration",
        "function_expression",
        "generator_function_declaration",
        "generator_function",
        "arrow_function",
        "method_definition",
        "class_static_block",
    ],
    classes: &["class_body", "interface_body", "object_type"],
    supertypes,
    declare,
    type_name,
    item,
    shape,
    created: None,
    implicit_this: false,
    member_types: false,
    member_aliases: false,
    globals: true,
    only_values: false,
    makers: true,
};

/// What a class or an interface extends. An interface a class implements gives
/// it nothing.
fn supertypes(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    if let Some(extended) = child_of_kind(declaration, &["extends_type_clause"]) {
        let mut cursor = extended.walk();
        let extended = extended.named_children(&mut cursor);
        return extended.filter_map(|it| type_name(it, source)).collect();
    }
    let extended = child_of_kind(declaration, &["class_heritage"]).and_then(|heritage| {
        // JavaScript has no clause of its own for it.
        let clause = child_of_kind(heritage, &["extends_clause"]);
        clause.unwrap_or(heritage).named_child(0)
    });
    let named = extended.and_then(|extended| type_name(extended, source));
    named.into_iter().collect()
}

/// The nodes naming a variable in a destructuring pattern.
const PATTERN_NAMES: [&str; 2] = ["identifier", "shorthand_property_identifier_pattern"];

/// The types whose value is, or resolves to, one of their type argument.
const TRANSPARENT: [&str; 7] = [
    "Promise",
    "PromiseLike",
    "Awaited",
    "Readonly",
    "Required",
    "Partial",
    "NonNullable",
];

/// The class or interface a type annotation names, with its namespace
/// (`ns.Repo`). `None` for a type written out (`{ run(): void }`), a union of
/// several, `any` and `unknown`.
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    let first = || type_node.named_child(0);
    match type_node.kind() {
        "type_annotation" | "parenthesized_type" => type_name(first()?, source),
        "type_identifier" | "identifier" | "nested_type_identifier" => {
            Some(node_text(type_node, source))
        }
        // `new ns.Repo()`
        "member_expression" => path_text(type_node, source),
        "predefined_type" => {
            let name = node_text(type_node, source);
            let is_any = matches!(name.as_str(), "any" | "unknown" | "object");
            (!is_any).then(|| BUILTIN_RECEIVER.to_string())
        }
        "literal_type" | "template_literal_type" | "function_type" | "type_predicate" => {
            Some(BUILTIN_RECEIVER.to_string())
        }
        "array_type" | "tuple_type" | "readonly_type" => Some(CONTAINER.to_string()),
        "generic_type" => {
            let name = node_text(type_node.child_by_field_name("name")?, source);
            let argument = || {
                let arguments = type_node.child_by_field_name("type_arguments")?;
                arguments.named_child(0)
            };
            if TRANSPARENT.contains(&name.as_str()) {
                return type_name(argument()?, source);
            }
            // `ReturnType<typeof open>`
            let function = argument()
                .filter(|function| name == "ReturnType" && function.kind() == "type_query");
            let function = function.and_then(|function| function.named_child(0));
            let function = function.and_then(|function| path_text(function, source));
            Some(function.map_or(name, |function| function + "()"))
        }
        // `Repo | null`
        "union_type" => {
            let mut named = Vec::new();
            flatten_union(type_node, source, &mut named);
            named.dedup();
            match named.as_slice() {
                [only] => only.clone(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The text of `path`, when it is made of names: `ns.Repo`.
fn path_text(path: Node<'_>, source: &[u8]) -> Option<String> {
    let path = node_text(path, source);
    let is_path = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '$');
    path.chars().all(is_path).then_some(path)
}

/// The types of a union, `null` and `undefined` aside.
fn flatten_union(union: Node<'_>, source: &[u8], out: &mut Vec<Option<String>>) {
    let mut cursor = union.walk();
    for member in union.named_children(&mut cursor) {
        if member.kind() == "union_type" {
            flatten_union(member, source, out);
        } else if !matches!(node_text(member, source).as_str(), "null" | "undefined") {
            out.push(type_name(member, source));
        }
    }
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let first = || type_node.named_child(0);
    match type_node.kind() {
        "type_annotation" | "parenthesized_type" | "readonly_type" => item(first()?, source),
        "array_type" => first(),
        "generic_type" => {
            let name = node_text(type_node.child_by_field_name("name")?, source);
            let arguments = type_node.child_by_field_name("type_arguments")?;
            if TRANSPARENT.contains(&name.as_str()) {
                return item(arguments.named_child(0)?, source);
            }
            item_among(&name, arguments)
        }
        // `Repo[] | null`
        "union_type" => {
            let mut cursor = type_node.walk();
            let mut members = type_node.named_children(&mut cursor).filter(|member| {
                !matches!(node_text(*member, source).as_str(), "null" | "undefined")
            });
            let only = members.next().filter(|_| members.next().is_none());
            item(only?, source)
        }
        _ => None,
    }
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    match node.kind() {
        "non_null_expression" | "satisfies_expression" => inner_expression(node).map(Shape::Same),
        "as_expression" => {
            let Some(written) = node.named_child(1) else {
                // `x as const` writes no type.
                return node.named_child(0).map(Shape::Same);
            };
            Some(match type_name(written, source) {
                Some(_) => Shape::Of(written),
                None => Shape::Other,
            })
        }
        // `Object.freeze({ … })`
        "call_expression" => {
            let function = node.child_by_field_name("function")?;
            let is_same = function.kind() == "member_expression"
                && matches!(
                    node_text(function, source).as_str(),
                    "Object.freeze" | "Object.seal"
                );
            let arguments = node.child_by_field_name("arguments")?;
            arguments
                .named_child(0)
                .filter(|_| is_same)
                .map(Shape::Same)
        }
        // `<Repo>x`
        "type_assertion" => {
            let written = child_of_kind(node, &["type_arguments"])?;
            written.named_child(0).map(Shape::Of)
        }
        "new_expression" => {
            let created = node.child_by_field_name("constructor")?;
            Some(match type_name(created, source) {
                Some(_) => Shape::Of(created),
                None => Shape::Other,
            })
        }
        "nested_identifier" => Some(Shape::Name(node_text(node, source))),
        _ => None,
    }
}

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "variable_declarator" => variable(node, place, out),
        "object" => {
            let object = object(node, out.source);
            out.types.objects.insert(node.start_byte(), object);
        }
        "required_parameter" | "optional_parameter" => typed_parameter(node, place, out),
        // Those of JavaScript are the patterns themselves.
        "formal_parameters" => plain_parameters(node, place, out),
        "arrow_function" => {
            if let Some(name) = field("parameter") {
                let told = out.given_to(node);
                out.variable(name, told, &place.block);
            }
        }
        "catch_clause" => {
            if let Some(parameter) = field("parameter") {
                out.pattern(parameter, &PATTERN_NAMES, &place.block);
            }
        }
        "for_in_statement" => loop_variable(node, place, out),
        "public_field_definition" | "field_definition" => {
            let name = field("name").or_else(|| field("property"));
            if let (Some(name), Some(class)) = (name, &place.class) {
                let told = out.told(field("type"), field("value"));
                out.member(name, told, class);
            }
        }
        "property_signature" => property_signature(node, place, out),
        "method_signature" | "abstract_method_signature" => {
            if let (Some(name), Some(returned)) = (field("name"), field("return_type")) {
                let returned = out.written(returned);
                out.function(name, returned, place, true);
            }
        }
        "method_definition" => method(node, place, out),
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            if let Some(name) = field("name") {
                let scope = block_around(node, DIALECT.blocks);
                let returning = (Table::Functions, out.text(name), scope.clone());
                out.returning(node, field("return_type"), returning);
                out.item(name, &scope);
            }
        }
        "return_statement" => {
            if let Some(value) = inner_expression(node) {
                out.returned(value);
            }
        }
        "class_declaration"
        | "abstract_class_declaration"
        | "class"
        | "enum_declaration"
        | "internal_module"
        | "module"
        | "interface_declaration"
        | "function_expression" => {
            if let Some(name) = field("name") {
                let scope = block_around(node, DIALECT.blocks);
                out.item(name, &scope);
            }
        }
        "import_specifier" => {
            if let Some(name) = field("alias").or_else(|| field("name")) {
                out.item(name, &place.function);
            }
        }
        "import_clause" | "namespace_import" | "import_require_clause" => {
            if let Some(name) = child_of_kind(node, &["identifier"]) {
                out.item(name, &place.function);
            }
        }
        "assignment_expression" => assignment(node, place, out),
        "binary_expression" => instance_check(node, out),
        "type_parameter" => {
            let declaration = node.parent().and_then(|list| list.parent());
            if let (Some(name), Some(declaration)) = (field("name"), declaration) {
                let bound = field("constraint")
                    .and_then(|constraint| constraint.named_child(0))
                    .and_then(|bound| out.type_name(bound));
                out.type_alias(name, bound, &declaration.byte_range());
            }
        }
        "type_alias_declaration" => {
            if let (Some(name), Some(value)) = (field("name"), field("value")) {
                let stands_for = out.type_name(value);
                out.type_alias(name, stands_for, &place.block);
            }
        }
        _ => {}
    }
}

/// `for (const repo of repos)`.
fn loop_variable(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let is_of = field("operator").is_some_and(|operator| operator.kind() == "of");
    match field("left") {
        Some(name) if name.kind() == "identifier" && is_of => {
            let told = out.item_of(field("right"));
            out.variable(name, told, &place.block);
        }
        Some(left) => out.pattern(left, &PATTERN_NAMES, &place.block),
        None => {}
    }
}

/// `log: Logger` in an interface, and `open: () => Repo`, which is a method.
fn property_signature(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let (Some(name), Some(class)) = (field("name"), &place.class) else {
        return;
    };
    let told = out.told(field("type"), None);
    out.member(name, told, class);
    let function = field("type").and_then(|written| written.named_child(0));
    let function = function.filter(|function| function.kind() == "function_type");
    if let Some(returned) = function.and_then(|it| it.child_by_field_name("return_type")) {
        let returned = out.written(returned);
        out.function(name, returned, place, true);
    }
}

/// `const a: T = …`, `const { a, b } = …`.
fn variable(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let is_var = node
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declaration");
    let scope = if is_var {
        &place.function
    } else {
        &place.block
    };
    let Some(name) = field("name") else {
        return;
    };
    if name.kind() == "identifier" {
        let told = out.told(field("type"), field("value"));
        out.variable(name, told, scope);
        if field("value").is_some_and(|value| is_item(value, out.source)) {
            out.item(name, scope);
        }
        // `const open = (): Repo => …`
        let function = field("value").filter(|value| {
            matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        });
        if let Some(function) = function {
            let written = function.child_by_field_name("return_type");
            let returning = (Table::Functions, out.text(name), scope.clone());
            out.returning(function, written, returning);
        }
    } else {
        let is_module = field("value").is_some_and(|value| is_item(value, out.source));
        let maker = field("value").and_then(|value| out.read_from(value));
        match maker.filter(|_| !is_module) {
            Some(maker) => parts_of_pattern(name, &maker, scope, out),
            None => out.pattern(name, &PATTERN_NAMES, scope),
        }
        if is_module {
            items_of_pattern(name, scope, out);
        }
    }
}

/// `{ open() {}, close, stop: halt }`
fn object(node: Node<'_>, source: &[u8]) -> Object {
    let mut cursor = node.walk();
    let given = node.named_children(&mut cursor).filter_map(|member| {
        let (name, value) = match member.kind() {
            "shorthand_property_identifier" => (member, member),
            "pair" => (
                member.child_by_field_name("key")?,
                member.child_by_field_name("value")?,
            ),
            _ => return None,
        };
        let is_name = value == member || value.kind() == "identifier";
        is_name.then(|| (node_text(name, source), node_text(value, source)))
    });
    let line = |position: tree_sitter::Point| position.row + 1;
    Object {
        lines: (line(node.start_position()), line(node.end_position())),
        given: given.collect(),
    }
}

/// The names `{ a, b: c, d = 1 }` gives the parts of what the call `maker`
/// gives.
fn parts_of_pattern(
    pattern: Node<'_>,
    maker: &Expression,
    scope: &Range<usize>,
    out: &mut Collector<'_>,
) {
    let mut cursor = pattern.walk();
    for part in pattern.named_children(&mut cursor) {
        let (key, name) = match part.kind() {
            "pair_pattern" => (
                part.child_by_field_name("key"),
                part.child_by_field_name("value"),
            ),
            "object_assignment_pattern" => {
                let name = part.child_by_field_name("left");
                (name, name)
            }
            _ => (Some(part), Some(part)),
        };
        match (key, name) {
            (Some(key), Some(name)) if PATTERN_NAMES.contains(&name.kind()) => {
                let mut part = maker.clone();
                part.path.insert(0, out.text(key));
                out.variable(name, Told::Made(part), scope);
            }
            _ => out.pattern(part, &PATTERN_NAMES, scope),
        }
    }
}

/// A parameter of TypeScript.
fn typed_parameter(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let Some(name) = field("pattern") else {
        return;
    };
    if name.kind() != "identifier" {
        out.pattern(name, &PATTERN_NAMES, &place.block);
        return;
    }
    let told = match (field("type"), field("value")) {
        (None, None) => given_to_function(node, out),
        (written, value) => out.told(written, value),
    };
    // `constructor(private repo: Repo)` declares a field too.
    let is_field = child_of_kind(node, &["accessibility_modifier", "readonly"]).is_some();
    if let Some(class) = place.class.as_ref().filter(|_| is_field) {
        out.member(name, told.clone(), class);
    }
    out.variable(name, told, &place.block);
}

/// The parameters of JavaScript, which are the patterns themselves.
fn plain_parameters(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let mut cursor = node.walk();
    for parameter in node.named_children(&mut cursor) {
        match parameter.kind() {
            "required_parameter" | "optional_parameter" => {}
            "assignment_pattern" => {
                let (left, right) = (
                    parameter.child_by_field_name("left"),
                    parameter.child_by_field_name("right"),
                );
                match left {
                    Some(name) if name.kind() == "identifier" => {
                        let told = out.told(None, right);
                        out.variable(name, told, &place.block);
                    }
                    Some(pattern) => out.pattern(pattern, &PATTERN_NAMES, &place.block),
                    None => {}
                }
            }
            "identifier" => {
                let told = given_to_function(parameter, out);
                out.variable(parameter, told, &place.block);
            }
            _ => out.pattern(parameter, &PATTERN_NAMES, &place.block),
        }
    }
}

/// What the function `parameter` is one of is called with, for the first of
/// them: `all.forEach((it) => …)`.
fn given_to_function(parameter: Node<'_>, out: &Collector<'_>) -> Told {
    let list = parameter.parent();
    let is_first = list.is_some_and(|list| list.named_child(0) == Some(parameter));
    let function = list.filter(|_| is_first).and_then(|list| list.parent());
    let function = function
        .filter(|function| matches!(function.kind(), "arrow_function" | "function_expression"));
    function.map_or(Told::Unknown, |function| out.given_to(function))
}

/// A method of a class.
fn method(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let (Some(name), Some(class)) = (field("name"), &place.class) else {
        return;
    };
    // One of an object literal is no method of the class around it.
    if node.parent().is_none_or(|body| body.kind() != "class_body") {
        return;
    }
    let is_getter = child_of_kind(node, &["get"]).is_some();
    let table = if is_getter {
        Table::Members
    } else {
        Table::Methods
    };
    let returning = (table, out.text(name), class.clone());
    out.returning(node, field("return_type"), returning);
}

/// Whether a name given `value` is one of what it is, not of a value: a
/// function, a class, or a module (`require('./repo')`, `await import(…)`) and
/// what is read from it.
fn is_item(value: Node<'_>, source: &[u8]) -> bool {
    match value.kind() {
        "arrow_function" | "function_expression" | "generator_function" | "class" => true,
        "member_expression" => value
            .child_by_field_name("object")
            .is_some_and(|object| is_item(object, source)),
        "await_expression" | "parenthesized_expression" => {
            inner_expression(value).is_some_and(|inner| is_item(inner, source))
        }
        "call_expression" => value
            .child_by_field_name("function")
            .is_some_and(|function| {
                function.kind() == "import" || node_text(function, source) == "require"
            }),
        _ => false,
    }
}

/// The names `{ a, b: c }` gives what it reads from a module.
fn items_of_pattern(pattern: Node<'_>, scope: &Range<usize>, out: &mut Collector<'_>) {
    if PATTERN_NAMES.contains(&pattern.kind()) {
        out.item(pattern, scope);
    }
    let mut cursor = pattern.walk();
    for child in pattern.named_children(&mut cursor) {
        items_of_pattern(child, scope, out);
    }
}

/// `this.repo = new Repo()`, and `repo = …` for a global of a script.
fn assignment(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let (Some(left), Some(right)) = (
        node.child_by_field_name("left"),
        node.child_by_field_name("right"),
    ) else {
        return;
    };
    match left.kind() {
        "identifier" => out.variable(left, Told::Nothing, &FILE),
        "member_expression" => {
            let is_this = left
                .child_by_field_name("object")
                .is_some_and(|object| object.kind() == "this");
            if let Some(name) = left.child_by_field_name("property").filter(|_| is_this)
                && let Some(class) = &place.class
            {
                let told = out.shown(right);
                out.member(name, told, class);
            }
        }
        _ => {}
    }
}

/// `x instanceof Repo`: `x` is a `Repo` in the rest of the condition and in
/// the branch it leads to.
fn instance_check(check: Node<'_>, out: &mut Collector<'_>) {
    let field = |name| check.child_by_field_name(name);
    let is_check = field("operator").is_some_and(|operator| operator.kind() == "instanceof");
    let (Some(name), Some(class)) = (field("left"), field("right")) else {
        return;
    };
    if !is_check || name.kind() != "identifier" {
        return;
    }
    let mut condition = check;
    while let Some(parent) = condition.parent() {
        match parent.kind() {
            "parenthesized_expression" => {}
            "binary_expression" if child_of_kind(parent, &["&&"]).is_some() => {}
            "if_statement" | "ternary_expression" => {
                if let Some(branch) = parent.child_by_field_name("consequence")
                    && branch.start_byte() > condition.start_byte()
                {
                    condition = branch;
                }
                break;
            }
            _ => break,
        }
        condition = parent;
    }
    let told = out.written(class);
    out.variable(name, told, &(check.end_byte()..condition.end_byte()));
}
