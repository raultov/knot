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
                    if spec.kind() == "import_specifier" {
                        let name_node = spec.child_by_field_name("name");
                        if let Some(nn) = name_node {
                            let name = node_text(nn, source);
                            push_import_ref_if_capitalized(
                                name,
                                is_type_import,
                                intents,
                                byte_pos,
                                line,
                            );
                        }
                    }
                    spec_child = spec.next_sibling();
                }
            }
            "identifier" => {
                let name = node_text(c, source);
                push_import_ref_if_capitalized(name, is_type_import, intents, byte_pos, line);
            }
            _ => {}
        }
        clause_child = c.next_sibling();
    }
}

fn push_import_ref_if_capitalized(
    name: String,
    is_type_import: bool,
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
) {
    if is_capitalized(&name) {
        if is_type_import {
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

pub(crate) fn collect_require_destructure_intents(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<(ReferenceIntent, usize)>,
    byte_pos: usize,
    line: usize,
) {
    let mut declarator = None;
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == "variable_declarator" {
            declarator = Some(c);
            break;
        }
        child = c.next_sibling();
    }
    let Some(decl) = declarator else {
        return;
    };

    let Some(value) = decl.child_by_field_name("value") else {
        return;
    };
    if value.kind() != "call_expression" {
        return;
    }
    let Some(func) = value.child_by_field_name("function") else {
        return;
    };
    if func.kind() != "identifier" || node_text(func, source) != "require" {
        return;
    }

    let Some(name_node) = decl.child_by_field_name("name") else {
        return;
    };
    if name_node.kind() != "object_pattern" {
        return;
    }

    let mut pattern_child = name_node.child(0);
    while let Some(pc) = pattern_child {
        match pc.kind() {
            "shorthand_property_identifier_pattern" => {
                let name = node_text(pc, source);
                if is_capitalized(&name) {
                    intents.push((
                        ReferenceIntent::ValueReference {
                            value_name: name,
                            line,
                        },
                        byte_pos,
                    ));
                }
            }
            "pair_pattern" => {
                if let Some(key) = pc.child_by_field_name("key") {
                    let name = node_text(key, source);
                    if is_capitalized(&name) {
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
            _ => {}
        }
        pattern_child = pc.next_sibling();
    }
}

// ── Alias extraction (require / module.exports) ──────────────────

pub(crate) fn extract_require_module_path(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut declarator = node;
    if node.kind() == "lexical_declaration" || node.kind() == "variable_declaration" {
        let mut child = node.child(0);
        while let Some(c) = child {
            if c.kind() == "variable_declarator" {
                declarator = c;
                break;
            }
            child = c.next_sibling();
        }
    }

    let value = declarator.child_by_field_name("value")?;
    if value.kind() == "new_expression" {
        if let Some(constructor) = value.child_by_field_name("constructor") {
            extract_require_string(constructor, source)
        } else {
            None
        }
    } else if value.kind() == "call_expression" {
        extract_require_string(value, source)
    } else {
        None
    }
}

fn extract_require_string(call_node: Node<'_>, source: &[u8]) -> Option<String> {
    let func = call_node.child_by_field_name("function")?;
    if func.kind() != "identifier" || node_text(func, source) != "require" {
        return None;
    }
    let args = call_node.child_by_field_name("arguments")?;
    let first_arg = args.child(1)?;
    if first_arg.kind() != "string" {
        return None;
    }
    let raw = node_text(first_arg, source);
    Some(
        raw.trim_matches(|c| c == '\'' || c == '"' || c == '`')
            .to_string(),
    )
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
                if right.kind() == "identifier" {
                    return Some(node_text(right, source));
                }
            }
        }
        None
    })
}

/// A local name a CommonJS `require(...)` declarator binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequireBinding {
    pub local: String,
    /// The specifier of the module it is required from.
    pub module: String,
    /// The module's property it is read from, when the destructuring
    /// renames it (`{ helper: h }`).
    pub exported: Option<String>,
}

/// Local names bound by CommonJS `require(...)` declarators, including object
/// destructuring (`const { helper, raw: alias } = require('./m')`), each
/// with the module specifier it is required from.
pub(crate) fn collect_require_bindings(root: Node<'_>, source: &[u8]) -> Vec<RequireBinding> {
    let mut bindings = Vec::new();
    collect_require_bindings_recursive(root, source, &mut bindings);
    bindings
}

fn collect_require_bindings_recursive(
    node: Node<'_>,
    source: &[u8],
    bindings: &mut Vec<RequireBinding>,
) {
    if node.kind() == "variable_declarator"
        && let Some(module_path) = extract_require_module_path(node, source)
        && let Some(name_node) = node.child_by_field_name("name")
    {
        let mut names = Vec::new();
        collect_require_pattern_bindings(name_node, source, &mut names);
        bindings.extend(names.into_iter().map(|(local, exported)| RequireBinding {
            local,
            module: module_path.clone(),
            exported,
        }));
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_require_bindings_recursive(child, source, bindings);
    }
}

/// The property a destructuring pair reads: `helper` in `{ helper: h }`
/// or `{ 'helper': h }`. A computed key names none.
fn pattern_property_name(key: Node<'_>, source: &[u8]) -> Option<String> {
    match key.kind() {
        "property_identifier" => Some(node_text(key, source)),
        "string" => Some(
            node_text(key, source)
                .trim_matches(|c| c == '\'' || c == '"')
                .to_string(),
        ),
        _ => None,
    }
}

/// Each local name of a `require` pattern, with the module's property it
/// reads when a pair renames it (issue #149). A nested pattern's names read
/// properties of a property, not of the module.
fn collect_require_pattern_bindings(
    node: Node<'_>,
    source: &[u8],
    bindings: &mut Vec<(String, Option<String>)>,
) {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            bindings.push((node_text(node, source), None));
        }
        "pair_pattern" => {
            let Some(value) = node.child_by_field_name("value") else {
                return;
            };
            let local = match value.kind() {
                "identifier" => Some(value),
                "assignment_pattern" => value
                    .child_by_field_name("left")
                    .filter(|left| left.kind() == "identifier"),
                _ => None,
            };
            match local {
                Some(local) => {
                    let exported = node
                        .child_by_field_name("key")
                        .and_then(|key| pattern_property_name(key, source));
                    bindings.push((node_text(local, source), exported));
                }
                None => collect_require_pattern_bindings(value, source, bindings),
            }
        }
        "assignment_pattern" => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_require_pattern_bindings(left, source, bindings);
            }
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_require_pattern_bindings(child, source, bindings);
            }
        }
    }
}
