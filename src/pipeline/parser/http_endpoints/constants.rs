//! Compile-time string constants of one Java/Kotlin file, so routes built
//! from them (`@Path(ITEMS)`, `@GetMapping(Api.BASE + "/{id}")`) resolve.

use std::ops::Range;
use std::path::Path;

use tree_sitter::Node;

use super::annotation::{
    JvmLanguage, StringConstants, eval_concatenation, mask_comments, parse_annotation,
};
use crate::pipeline::parser::utils::{find_parent_by_kind_any, node_text};

/// A declared constant before evaluation: its owner type (if any), its
/// name and its initializer text, comments aside.
struct RawConstant {
    owner: Option<String>,
    name: String,
    initializer: String,
}

/// Rounds of evaluation, so constants built from other constants of the
/// same file resolve whatever their declaration order.
const MAX_ROUNDS: usize = 4;

/// The string constants of one file (see [`extract_string_constants`]),
/// with those declared outside any type apart: only these are visible by
/// their bare name from other files (Kotlin top-level `const val`).
pub(crate) struct FileConstants {
    pub(crate) values: StringConstants,
    pub(crate) top_level: StringConstants,
}

/// Every string constant of the file, keyed by `NAME` and `Owner.NAME`:
/// Java `static final` fields and interface constants, Kotlin `const val`.
/// Constants whose value depends on something outside the file are left
/// out.
pub(crate) fn extract_string_constants(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> StringConstants {
    extract_file_constants(root, source, lang_name).values
}

/// [`extract_string_constants`], with the top-level constants apart.
pub(crate) fn extract_file_constants(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> FileConstants {
    let mut raw = Vec::new();
    collect(root, source, lang_name, &mut raw);
    let language = JvmLanguage::of(lang_name);
    let values = evaluate(&raw, language);
    let top_level = raw
        .iter()
        .filter(|constant| constant.owner.is_none())
        .filter_map(|constant| {
            let value = eval_concatenation(&constant.initializer, language, &values);
            (!value.contains('<')).then(|| (constant.name.clone(), value))
        })
        .collect();
    FileConstants { values, top_level }
}

fn evaluate(raw: &[RawConstant], language: JvmLanguage) -> StringConstants {
    let mut constants = StringConstants::new();
    for _ in 0..MAX_ROUNDS {
        let before = constants.len();
        for constant in raw {
            let value = eval_concatenation(&constant.initializer, language, &constants);
            if value.contains('<') {
                continue;
            }
            if let Some(owner) = &constant.owner {
                constants.insert(format!("{owner}.{}", constant.name), value.clone());
            }
            constants.insert(constant.name.clone(), value);
        }
        if constants.len() == before {
            break;
        }
    }
    constants
}

fn collect(node: Node<'_>, source: &[u8], lang_name: &str, out: &mut Vec<RawConstant>) {
    match (lang_name, node.kind()) {
        ("java", "field_declaration" | "constant_declaration") => {
            java_constants(node, source, out);
        }
        ("kotlin", "property_declaration") => kotlin_constant(node, source, out),
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, source, lang_name, out);
    }
}

/// `static final String X = ...;` and interface constants (implicitly
/// static final).
fn java_constants(node: Node<'_>, source: &[u8], out: &mut Vec<RawConstant>) {
    let is_type_string = node
        .child_by_field_name("type")
        .is_some_and(|t| matches!(node_text(t, source).as_str(), "String" | "java.lang.String"));
    let modifiers = first_child_text(node, "modifiers", source).unwrap_or_default();
    let in_interface = node.kind() == "constant_declaration";
    let is_constant =
        in_interface || (has_word(&modifiers, "static") && has_word(&modifiers, "final"));
    if !is_type_string || !is_constant {
        return;
    }
    let owner = java_owner(node, source);
    let mut cursor = node.walk();
    for declarator in node.children_by_field_name("declarator", &mut cursor) {
        if let (Some(name), Some(value)) = (
            declarator.child_by_field_name("name"),
            declarator.child_by_field_name("value"),
        ) {
            out.push(RawConstant {
                owner: owner.clone(),
                name: node_text(name, source),
                initializer: initializer(value.byte_range(), source, JvmLanguage::Java),
            });
        }
    }
}

/// The expression at `range`, its comments blanked out.
fn initializer(range: Range<usize>, source: &[u8], language: JvmLanguage) -> String {
    let text = std::str::from_utf8(&source[range]).unwrap_or_default();
    mask_comments(text, language).0
}

fn java_owner(node: Node<'_>, source: &[u8]) -> Option<String> {
    owner_name(
        node,
        source,
        &[
            "class_declaration",
            "interface_declaration",
            "enum_declaration",
            "record_declaration",
        ],
    )
}

/// Name of the nearest enclosing declaration whose kind is in `kinds`.
fn owner_name(node: Node<'_>, source: &[u8], kinds: &[&str]) -> Option<String> {
    find_parent_by_kind_any(node, kinds)
        .and_then(|owner| owner.child_by_field_name("name"))
        .map(|name| node_text(name, source))
}

/// `const val X = ...` at top level, in an object or in a companion object
/// (owned by its class).
fn kotlin_constant(node: Node<'_>, source: &[u8], out: &mut Vec<RawConstant>) {
    let modifiers = first_child_text(node, "modifiers", source).unwrap_or_default();
    if !has_word(&modifiers, "const") {
        return;
    }
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
    let child = |kind: &str| children.iter().find(|c| c.kind() == kind);
    let (Some(name), Some(equals), Some(value)) = (
        child("variable_declaration").and_then(|v| v.named_child(0)),
        child("="),
        children.last(),
    ) else {
        return;
    };
    // The dollars before a string (`$$"..."`) are in no node.
    let value = equals.end_byte()..value.end_byte();
    out.push(RawConstant {
        owner: kotlin_owner(node, source),
        name: node_text(name, source),
        initializer: initializer(value, source, JvmLanguage::Kotlin),
    });
}

fn kotlin_owner(node: Node<'_>, source: &[u8]) -> Option<String> {
    owner_name(node, source, &["class_declaration", "object_declaration"])
}

/// The class that what the Kotlin file at `path` declares outside any type
/// belongs to on the JVM: the one `@file:JvmName("Routes")` names, else
/// `RoutesKt` for `routes.kt`.
pub(crate) fn file_class(root: Node<'_>, source: &[u8], path: &Path) -> String {
    let mut cursor = root.walk();
    let given = root
        .children(&mut cursor)
        .filter(|child| child.kind() == "file_annotation")
        .flat_map(|annotation| {
            annotation
                .children(&mut annotation.walk())
                .collect::<Vec<_>>()
        })
        .filter_map(|child| {
            let text = format!("@{}", node_text(child, source));
            parse_annotation(&text, JvmLanguage::Kotlin)
        })
        .find(|annotation| annotation.name == "JvmName")
        .and_then(|annotation| annotation.property(&["value", "name"], &StringConstants::new()));
    if let Some(name) = given {
        return name;
    }
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let name = stem
        .unwrap_or_default()
        .replace(|c: char| !(c.is_alphabetic() || c.is_ascii_digit()), "_");
    let mut rest = name.chars();
    match rest.next().filter(|first| !first.is_ascii_digit()) {
        Some(first) => format!("{}{}Kt", first.to_uppercase(), rest.as_str()),
        None => format!("_{name}Kt"),
    }
}

fn first_child_text(node: Node<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|c| c.kind() == kind)
        .map(|c| node_text(c, source))
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|token| token == word)
}
