//! Objective-C, which the C++ grammar reads once it is written as C++
//! ([`text`]). What its tree has no node for is read from the source, whose
//! bytes are the same: the selector of a message, the kind of a type.
//!
//! A class and its categories have one FQN, `Motor`, and a method the one its
//! selector gives it, `Motor::startWithSpeed:`.

mod messages;
mod text;

use tree_sitter::Node;

use super::tokens::is_word_byte;
use crate::models::EntityKind;
use messages::Tokens;
pub(super) use text::as_cpp;
pub(crate) use text::{has_cpp, is_objc_header, is_objective_c};

/// How many bytes of a type are read for its header, and the rest of the name
/// they end in.
const MAX_HEADER: usize = 512;

/// The names of the languages of this module: Objective-C and Objective-C++.
pub(crate) fn is_objc(lang_name: &str) -> bool {
    matches!(lang_name, "objc" | "objcpp")
}

/// What an `@interface`, an `@implementation` or a `@protocol` declares.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Container {
    pub kind: EntityKind,
    /// The class, that of a category included.
    pub class: String,
    /// `Motor`, `Motor(Extra)` for a category, `Motor()` for an extension.
    pub name: String,
}

/// What `node` declares, when it is written with an `@`.
pub(crate) fn container(node: Node<'_>, source: &[u8]) -> Option<Container> {
    let start = node.start_byte();
    if node.kind() != "class_specifier" || source.get(start) != Some(&b'@') {
        return None;
    }
    let whole = &source[start..node.end_byte()];
    let end = MAX_HEADER.min(whole.len());
    let rest = whole[end..].iter().take_while(|byte| is_word_byte(**byte));
    let header = String::from_utf8_lossy(&whole[..end + rest.count()]);
    let tokens = Tokens::of(&header);
    let text = |at: usize| tokens.code.text(at);
    let class = text(2).to_string();
    let after = tokens.after_angles(3);
    let open = after.unwrap_or(3);
    let category = tokens.closing(open).filter(|_| tokens.is(open, b'('));
    let kind = match (text(1), category) {
        ("protocol", _) => EntityKind::ObjcProtocol,
        (_, Some(_)) => EntityKind::ObjcCategory,
        _ => EntityKind::ObjcClass,
    };
    let name = match category {
        Some(end) => {
            let named: String = (open..=end).map(text).collect();
            format!("{class}{named}")
        }
        None => class.clone(),
    };
    Some(Container { kind, class, name })
}

/// What `node` is a member of, when that is written with an `@`.
pub(crate) fn container_around(node: Node<'_>, source: &[u8]) -> Option<Container> {
    let mut around = node.parent();
    while let Some(parent) = around {
        match parent.kind() {
            "class_specifier" => return container(parent, source),
            "function_definition"
            | "struct_specifier"
            | "union_specifier"
            | "lambda_expression" => return None,
            _ => around = parent.parent(),
        }
    }
    None
}

/// The selector and the signature of the method `node` declares, whose name is
/// `name`: none for a function of C among the members of a class.
pub(super) fn method(node: Node<'_>, name: Node<'_>, source: &[u8]) -> Option<(String, String)> {
    container_around(node, source)?;
    let start = name.start_byte();
    let end = node
        .child_by_field_name("body")
        .map_or(node.end_byte(), |body| body.start_byte());
    let written = String::from_utf8_lossy(source.get(start..end)?);
    // The name may be written from the `)` of the type, or from the sign.
    let written = written.trim_start_matches([')', '-', '+']);
    let tokens = Tokens::of(written);
    let is_function = tokens.is_word(0) && tokens.is(1, b'(');
    let method = tokens.method(0).filter(|_| !is_function)?;
    let sign = source[..=start]
        .iter()
        .rposition(|byte| matches!(byte, b'-' | b'+' | b';' | b'}'))
        .filter(|at| matches!(source[*at], b'-' | b'+'))?;
    let signature = String::from_utf8_lossy(&source[sign..end]);
    let signature = signature.trim_end_matches(|c: char| c.is_whitespace() || "{;".contains(c));
    Some((tokens.selector(&method.parts), signature.to_string()))
}

/// Whether `node`, a field for the grammar, declares properties.
pub(crate) fn is_property(node: Node<'_>, source: &[u8]) -> bool {
    let before = |node: Node<'_>| node.start_byte().checked_sub(1);
    let mut cursor = node.walk();
    // Asked for each of the names it declares.
    let mut before_names = node
        .children(&mut cursor)
        .take_while(|part| part.kind() != ",");
    node.kind() == "field_declaration"
        && before_names.any(|part| {
            part.kind() == "type_qualifier"
                && before(part).is_some_and(|at| source[at..].starts_with(b"@property"))
        })
}

/// Whether the call `node` is a message: `[motor start]`.
pub(crate) fn is_message(node: Node<'_>, source: &[u8]) -> bool {
    node.kind() == "call_expression" && source.get(node.end_byte() - 1) == Some(&b']')
}

/// The selector of the message `node`, and what receives it.
pub(crate) fn message<'t>(node: Node<'t>, source: &[u8]) -> Option<(Node<'t>, String)> {
    if !is_message(node, source) {
        return None;
    }
    let receiver = node.child_by_field_name("function")?;
    // Its `[` is before what it starts with, itself a message perhaps.
    let is_before = |byte: &u8| byte.is_ascii_whitespace() || matches!(byte, b'[' | b'@');
    let start = node.start_byte();
    let before = source[..start].iter().rev();
    let start = start - before.take_while(|byte| is_before(byte)).count();
    let written = String::from_utf8_lossy(&source[start..node.end_byte()]);
    let tokens = Tokens::of(&written);
    let end = tokens.code.tokens.len().checked_sub(1)?;
    let open = (0..end).find(|at| tokens.closing(*at) == Some(end))?;
    let selector = tokens.selector(&tokens.message(open)?.parts);
    Some((receiver, selector))
}

/// The receiver of the message `node`, whose value is cast, when it is itself
/// a cast: `(Motor *)value` in `(id)[(Motor *)value start]`.
pub(crate) fn cast_receiver<'t>(node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let cast = node
        .parent()
        .filter(|cast| cast.kind() == "cast_expression")?;
    let before = source[..cast.start_byte()].trim_ascii_end();
    before.ends_with(b"[").then_some(cast)
}

/// The selector `name` stands for: `go:to:` in `@selector(go:to:)`.
pub(super) fn selector_named(name: Node<'_>, source: &[u8]) -> Option<String> {
    let before = source[..name.start_byte()].trim_ascii_end();
    let before = before.strip_suffix(b"(")?.trim_ascii_end();
    before.strip_suffix(b"@selector")?;
    let written = &source[name.start_byte()..];
    let end = written.iter().position(|byte| *byte == b')')?;
    let selector = String::from_utf8_lossy(&written[..end]);
    Some(selector.split_whitespace().collect())
}

/// The property and the instance variable a setter gives a value: `speed` for
/// `setSpeed:`.
pub(crate) fn property_set_by(selector: &str) -> Option<String> {
    let name = selector.strip_prefix("set")?.strip_suffix(':')?;
    let mut letters = name.chars();
    let first = letters.next().filter(|first| first.is_uppercase())?;
    let is_one = !name.contains(':');
    is_one.then(|| first.to_lowercase().chain(letters).collect())
}
