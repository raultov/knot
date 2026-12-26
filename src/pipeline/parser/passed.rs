//! The functions handed over as values: `register(handle)`, `.open = my_open`,
//! `bus.Done += OnDone` (issue #237). Each is referred to as a call of it would
//! be, and is one only if what it names is a function.

use tree_sitter::Node;

use super::declared_types::DeclaredTypes;
use super::utils::node_text;
use crate::models::ReferenceIntent;

/// Whether the expression `node` gives its value to something else: a
/// parameter, a variable, a field, an item of a list, or the caller. In C, C++,
/// C# and Python.
pub(crate) fn is_handed_over(node: Node<'_>) -> bool {
    let mut value = node;
    while let Some(parent) = value.parent() {
        let is_field = |name: &str| parent.child_by_field_name(name) == Some(value);
        match parent.kind() {
            "parenthesized_expression" => {}
            "conditional_expression" => {
                // That of Python has no fields: `handle if ready else stop`.
                let is_condition = match parent.child_by_field_name("condition") {
                    Some(condition) => condition == value,
                    None => parent.named_child(1) == Some(value),
                };
                if is_condition {
                    return false;
                }
            }
            "cast_expression" if is_field("value") => {}
            "pointer_expression" if parent.child(0).is_some_and(|it| it.kind() == "&") => {}
            // The bases of a Python class are written as arguments.
            "argument_list" => {
                let around = parent.parent();
                return around.is_none_or(|around| around.kind() != "class_definition");
            }
            "initializer_list"
            | "return_statement"
            | "initializer_expression"
            | "arrow_expression_clause"
            | "list"
            | "tuple"
            | "set"
            | "expression_list" => return true,
            "argument" | "variable_declarator" => return !is_field("name"),
            "assignment_expression" | "assignment" => return is_field("right"),
            "init_declarator"
            | "initializer_pair"
            | "pair"
            | "default_parameter"
            | "typed_default_parameter" => return is_field("value"),
            _ => return false,
        }
        value = parent;
    }
    false
}

/// The function a call of `name` on `receiver` would call.
pub(crate) fn passed(name: String, receiver: Option<String>, line: usize) -> ReferenceIntent {
    let call = ReferenceIntent::Call {
        method: name,
        receiver,
        line,
        arg_count: None,
    };
    ReferenceIntent::PassedFunction {
        call: Box::new(call),
    }
}

/// The function the identifier `node` hands over: none for a variable or a
/// parameter.
pub(crate) fn passed_by_name(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<ReferenceIntent> {
    let name = node_text(node, source);
    let is_function = node.kind() == "identifier"
        && is_handed_over(node)
        && !types.is_variable(&name, node.start_byte());
    is_function.then(|| passed(name, None, node.start_position().row + 1))
}
