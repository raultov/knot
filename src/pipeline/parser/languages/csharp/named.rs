//! The types a C# file names.
//!
//! The grammar gives the name of a type, of a property and of a namespace the
//! same node: where it is written tells which one is meant.

use tree_sitter::Node;

use super::fqn::static_using;
use super::refs::{first_identifier, qualified_base_name};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::utils::{is_capitalized, node_text};

/// What a name may stand for, from where it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// `Foo` in `Foo f`.
    Type,
    /// `Foo` in `Foo.Max` and in `x is Foo`: a type, unless the method or the
    /// class around it declares a value of that name.
    Any,
    /// A value, or what is being declared.
    Value,
}

/// Where a node is.
#[derive(Debug, Clone, Copy)]
struct Written {
    naming: Naming,
    /// Whether it is part of a longer path (`Qa.Models` in `Qa.Models.Repo`)
    /// or the method an invocation calls.
    is_part: bool,
}

/// Gives `found` each type the node `root` and those below it name, by its
/// path without type arguments, with the node naming it.
pub(super) fn named_types<'t>(
    root: Node<'t>,
    source: &[u8],
    types: &DeclaredTypes,
    found: &mut impl FnMut(String, Node<'t>),
) {
    let written = Written {
        naming: Naming::Value,
        is_part: false,
    };
    visit(root, written, source, types, found);
}

fn visit<'t>(
    node: Node<'t>,
    written: Written,
    source: &[u8],
    types: &DeclaredTypes,
    found: &mut impl FnMut(String, Node<'t>),
) {
    match node.kind() {
        // `using static Qa.Helpers;`, `using Alias = Qa.Item;`
        "using_directive" => {
            let named = node.named_child(node.named_child_count().saturating_sub(1) as u32);
            if let Some(path) = named.and_then(|named| qualified_base_name(named, source))
                && is_capitalized(last_name(&path))
            {
                found(static_using(node, source).unwrap_or(path), node);
            }
            return;
        }
        "identifier" => {
            let name = node_text(node, source);
            if is_capitalized(&name) && may_be_type(&name, node, written.naming, source, types) {
                found(name, node);
            }
            return;
        }
        "qualified_name" if !written.is_part && written.naming != Naming::Value => {
            let path = qualified_base_name(node, source);
            let path = path.filter(|path| is_capitalized(last_name(path)));
            path.into_iter().for_each(|path| found(path, node));
        }
        "member_access_expression" if !written.is_part => {
            if let Some(path) = path_read_from_type(node, source, types) {
                found(path, node);
            }
        }
        _ => {}
    }

    let is_nameof = || {
        let function = node.child_by_field_name("function");
        function.is_some_and(|function| node_text(function, source) == "nameof")
    };
    let around = match node.kind() {
        "invocation_expression" if is_nameof() => Naming::Any,
        "invocation_expression" => Naming::Value,
        _ => written.naming,
    };
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            let written = place(node.kind(), cursor.field_name(), around);
            visit(child, written, source, types, found);
        }
        if !cursor.goto_next_sibling() {
            return;
        }
    }
}

/// Where the child of the `field` of a node of the kind `parent` is, a name in
/// place of that node being one of `around`.
fn place(parent: &str, field: Option<&str>, around: Naming) -> Written {
    let naming = match (parent, field) {
        (_, Some("type" | "returns")) => Naming::Type,
        ("as_expression" | "is_expression", Some("right")) => Naming::Type,
        ("type_argument_list" | "base_list" | "explicit_interface_specifier", _)
        | ("attribute", Some("name")) => Naming::Type,
        ("member_access_expression", Some("expression")) | ("constant_pattern", _) => Naming::Any,
        ("qualified_name", Some("qualifier"))
        | ("alias_qualified_name", Some("name"))
        | ("generic_name", None) => around,
        // `nameof(Repo)`
        ("invocation_expression", Some("arguments")) | ("argument_list" | "argument", None)
            if around == Naming::Any =>
        {
            around
        }
        _ => Naming::Value,
    };
    let is_part = matches!(
        (parent, field),
        ("member_access_expression", Some("expression"))
            | ("qualified_name", Some("qualifier"))
            | ("invocation_expression", Some("function"))
    );
    Written { naming, is_part }
}

/// Whether the capitalized `name` written at `node` may be that of a type. A
/// property named after its type (`Color Color`) reads as both.
fn may_be_type(
    name: &str,
    node: Node<'_>,
    naming: Naming,
    source: &[u8],
    types: &DeclaredTypes,
) -> bool {
    match naming {
        Naming::Type => true,
        Naming::Any => types.receiver(node, source) == name,
        Naming::Value => false,
    }
}

/// The path of what the member access `node` reads from a type: `Color.Red`,
/// `Qa.Limits.Max`. A lowercase name before the last one means it starts at a
/// value (`user.Name`), and so does a property or a variable of the first name.
fn path_read_from_type(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Option<String> {
    let mut names = Vec::new();
    let mut current = node;
    while current.kind() == "member_access_expression" {
        let name = simple_name(current.child_by_field_name("name")?)?;
        names.push(node_text(name, source));
        current = current.child_by_field_name("expression")?;
    }
    let first = simple_name(current)?;
    names.push(node_text(first, source));
    names.reverse();
    let is_type = is_capitalized(&names[names.len() - 2])
        && may_be_type(&names[0], first, Naming::Any, source, types);
    is_type.then(|| names.join("."))
}

/// The identifier of a name, one with type arguments included.
fn simple_name(node: Node<'_>) -> Option<Node<'_>> {
    matches!(node.kind(), "identifier" | "generic_name")
        .then(|| first_identifier(node))
        .flatten()
}

fn last_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}
