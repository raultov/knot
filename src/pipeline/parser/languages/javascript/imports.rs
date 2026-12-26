use super::bindings::function_or_class_in;
use super::modules::destructured_names;
use crate::models::ReferenceIntent;
use crate::pipeline::parser::utils::{is_capitalized, node_text};
use tree_sitter::Node;

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
pub(crate) fn collect_import_intents_javascript(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
    is_type_import: bool,
) {
    let mut cursor = node.walk();
    let import_clause = node
        .children(&mut cursor)
        .find(|c| c.kind() == "import_clause");
    let Some(clause) = import_clause else {
        return;
    };

    let mut clause_child = clause.child(0);
    while let Some(c) = clause_child {
        match c.kind() {
            "named_imports" => {
                let mut spec_child = c.child(0);
                while let Some(spec) = spec_child {
                    if spec.kind() == "import_specifier"
                        && let Some(name) = spec.child_by_field_name("name")
                    {
                        // The name the file knows it by.
                        let local = spec.child_by_field_name("alias").unwrap_or(name);
                        if is_capitalized(&node_text(name, source))
                            || is_capitalized(&node_text(local, source))
                        {
                            let name = node_text(local, source);
                            intents.push((import_reference(name, is_type_import, line), byte_pos));
                        }
                    }
                    spec_child = spec.next_sibling();
                }
            }
            "identifier" => {
                let name = node_text(c, source);
                if is_capitalized(&name) {
                    intents.push((import_reference(name, is_type_import, line), byte_pos));
                }
            }
            _ => {}
        }
        clause_child = c.next_sibling();
    }
}

fn import_reference(name: String, is_type_import: bool, line: usize) -> ReferenceIntent {
    if is_type_import {
        ReferenceIntent::TypeReference {
            type_name: name,
            line,
        }
    } else {
        ReferenceIntent::ValueReference {
            value_name: name,
            line,
        }
    }
}

/// The references of a declaration to the types it destructures from the
/// modules it loads: `const { Repo } = require('./models')`.
pub(crate) fn collect_require_destructure_intents(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
) {
    for name in destructured_names(node, source) {
        let original = name.original.as_deref().unwrap_or_default();
        if is_capitalized(original) || is_capitalized(&name.local) {
            intents.push((import_reference(name.local, false, line), byte_pos));
        }
    }
}

pub(crate) fn scan_module_exports_target(root: Node<'_>, source: &[u8]) -> Option<String> {
    crate::pipeline::parser::utils::find_node_value_recursive(root, |node| {
        if node.kind() == "assignment_expression" {
            let left = node.child_by_field_name("left")?;
            if left.kind() == "member_expression"
                && let Some(obj) = left.child_by_field_name("object")
                && node_text(obj, source) == "module"
                && let Some(prop) = left.child_by_field_name("property")
                && node_text(prop, source) == "exports"
            {
                let right = node.child_by_field_name("right")?;
                let name = match function_or_class_in(right) {
                    Some(value) => value.child_by_field_name("name")?,
                    None => right,
                };
                if matches!(name.kind(), "identifier" | "type_identifier") {
                    return Some(node_text(name, source));
                }
            }
        }
        None
    })
}
