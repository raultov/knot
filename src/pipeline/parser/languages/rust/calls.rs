//! Function and method call extraction for Rust source.
//!
//! Walks `call_expression` nodes plus the body of macro `token_tree` nodes
//! (whose interior is not parsed by tree-sitter) to record every call site.
//! The result is a [`ReferenceIntent::Call`] entry attached to the nearest
//! enclosing entity.

use super::utils::find_nearest_entity_by_line;
use crate::models::{ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// Collect function calls from Rust source and attach to nearest entities.
///
/// Handles:
/// - Direct function calls: `function_name()`
/// - Method calls: `obj.method()`
/// - Scoped calls: `module::function()` or `Type::method()`
pub(crate) fn collect_rust_call_references(
    root: Node<'_>,
    source: &[u8],
    entities: &mut [ParsedEntity],
    _file_path: &str,
    _repo_name: &str,
) {
    let mut call_intents: Vec<(usize, String, Option<String>)> = Vec::new();

    // Start from root, not first child (to process all top-level items)
    collect_call_nodes(&root, source, &mut call_intents);

    for (line, func_name, receiver) in call_intents {
        let target_idx = find_nearest_entity_by_line(entities, line);
        if target_idx < entities.len() {
            if let Some(path) = receiver
                .as_deref()
                .and_then(|receiver| receiver.strip_suffix(GENERIC_PATH_END))
            {
                entities[target_idx]
                    .reference_intents
                    .push(ReferenceIntent::RustGenericPathCall {
                        function: func_name,
                        module_path: format!("{path}{MODULE_PATH_END}"),
                        line,
                    });
                continue;
            }
            // Translate `Self::method` to the enclosing class. Strategy 1 of
            // the resolver (local call) keys on `caller_enclosing_class`, not
            // the literal `Self` keyword, so we substitute here at parse time.
            let receiver = if receiver.as_deref() == Some("Self")
                && let Some(enclosing) = entities[target_idx].enclosing_class.clone()
            {
                Some(enclosing)
            } else {
                receiver
            };
            entities[target_idx]
                .reference_intents
                .push(ReferenceIntent::Call {
                    method: func_name,
                    receiver,
                    line,
                    arg_count: None,
                });
        }
    }
}

/// Recursively collect call_expression nodes from the AST.
pub(crate) fn collect_call_nodes(
    node: &Node<'_>,
    source: &[u8],
    calls: &mut Vec<(usize, String, Option<String>)>,
) {
    if node.kind() == "call_expression" {
        let line = node.start_position().row + 1;

        // Try to extract function name and optional receiver
        if let Some((func_name, receiver)) = extract_call_details(*node, source) {
            calls.push((line, func_name, receiver));
        }
    } else if node.kind() == "token_tree" {
        // Special case: tree-sitter does not parse the inside of macro invocations.
        // It exposes the contents as a `token_tree` of raw tokens.
        // To recover function calls inside `assert!(...)`, `vec![...]`, etc.,
        // we manually scan for the pattern: `identifier` (or `scoped_identifier`)
        // immediately followed by a `token_tree` that starts with `(` or `[`.
        let mut child = node.child(0);
        while let Some(c) = child {
            if let Some(call) = token_tree_call(c, source) {
                calls.push((c.start_position().row + 1, call.0, call.1));
            }
            child = c.next_sibling();
        }
    }

    // Recurse to children
    let mut child = node.child(0);
    while let Some(c) = child {
        collect_call_nodes(&c, source, calls);
        child = c.next_sibling();
    }
}

/// The call a token of a macro body starts: an `identifier` (after the
/// `seg::` tokens of its path, if any) or a `scoped_identifier` followed by
/// a `token_tree` opening with `(` or `[`, with generic arguments in between
/// (`parse::<u8>(…)`) or not.
fn token_tree_call(token: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    let next = token.next_sibling()?;
    let after_generics = after_generic_arguments(next);
    let arguments = after_generics
        .or(Some(next))
        .filter(|n| n.kind() == "token_tree")?;
    let arguments = node_text(arguments, source);
    if !(arguments.starts_with('(') || arguments.starts_with('[')) {
        return None;
    }
    match token.kind() {
        "identifier" => {
            let mut segments = token_path_before(token, source);
            segments.push(node_text(token, source).to_string());
            if after_generics.is_none() {
                return path_call(segments);
            }
            if segments.len() > 1 {
                return generic_path_call(segments);
            }
            // `parse::<u8>(…)`, neither a method (`x.collect::<T>()`) nor a
            // name behind a type that is no path (`<T as Make>::make::<u8>()`).
            let is_bare = token
                .prev_sibling()
                .is_none_or(|previous| !matches!(previous.kind(), "." | "::"));
            is_bare.then(|| path_call(segments)).flatten()
        }
        "scoped_identifier" => extract_from_scoped_identifier(token, source),
        _ => None,
    }
}

/// The token following the generic arguments `separator` opens in a macro
/// body (`::<Vec<u8>>`), `None` when it opens none.
fn after_generic_arguments(separator: Node<'_>) -> Option<Node<'_>> {
    let mut token = separator
        .next_sibling()
        .filter(|next| separator.kind() == "::" && matches!(next.kind(), "<" | "<<"))?;
    let mut depth = 0_usize;
    loop {
        match token.kind() {
            "<" => depth += 1,
            "<<" => depth += 2,
            ">" => depth = depth.saturating_sub(1),
            ">>" => depth = depth.saturating_sub(2),
            _ => {}
        }
        token = token.next_sibling()?;
        if depth == 0 {
            return Some(token);
        }
    }
}

/// Extract function name and receiver from a call_expression node.
fn extract_call_details(node: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    extract_callee(node.child_by_field_name("function")?, source)
}

/// Extract function name and receiver from the callee of a call_expression.
fn extract_callee(callee: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    match callee.kind() {
        // Direct function call: identifier
        "identifier" => Some((node_text(callee, source).to_string(), None)),
        // Method call: field_expression (receiver.method)
        "field_expression" => {
            let (method_name, receiver) = extract_from_field_expression(callee, source)?;
            Some((method_name, Some(receiver)))
        }
        // Scoped call: scoped_identifier (Module::function or Type::method)
        "scoped_identifier" => extract_from_scoped_identifier(callee, source),
        // Turbofish call: `x.collect::<Vec<_>>()`, `Widget::make::<u8>()`.
        "generic_function" => {
            let function = callee.child_by_field_name("function")?;
            if function.kind() == "scoped_identifier" {
                return generic_path_call(scoped_segments(function, source));
            }
            extract_callee(function, source)
        }
        _ => None,
    }
}

/// Placeholder receiver for an expression with no identifiable path. It is
/// never `None` (that would let implicit-`self` resolution bind the call to
/// the enclosing type) and never `self`.
const OPAQUE_RECEIVER: &str = "(expr)";

/// Extract method name and receiver from field_expression (e.g., obj.method).
///
/// The receiver is rendered by [`render_receiver`]: `self.m()` → `self`,
/// `self.repo.save()` → `self.repo`, `a.b().c()` → `a.b()`.
fn extract_from_field_expression(node: Node<'_>, source: &[u8]) -> Option<(String, String)> {
    let field = node.child_by_field_name("field")?;
    if field.kind() != "field_identifier" {
        return None;
    }
    let method_name = node_text(field, source).to_string();
    let receiver = node
        .child_by_field_name("value")
        .and_then(|value| render_receiver(value, source))
        .unwrap_or_else(|| OPAQUE_RECEIVER.to_string());
    Some((method_name, receiver))
}

/// Render a method-call receiver as a compact dotted path, dropping call
/// arguments, `.await`, `?`, parentheses, derefs and borrows so the resolver
/// sees the same shape other languages produce (`self.repo`, `a.b()`).
/// Returns `None` when the expression carries no identifiable path.
fn render_receiver(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "self" | "identifier" | "crate" | "super" => Some(node_text(node, source).to_string()),
        "scoped_identifier" | "type_identifier" | "generic_type" => Some(
            node_text(node, source)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect(),
        ),
        "field_expression" => {
            let value = render_receiver(node.child_by_field_name("value")?, source)?;
            let field = node_text(node.child_by_field_name("field")?, source);
            Some(format!("{value}.{field}"))
        }
        "call_expression" => {
            let function = render_receiver(node.child_by_field_name("function")?, source)?;
            Some(format!("{function}()"))
        }
        "generic_function" => render_receiver(node.child_by_field_name("function")?, source),
        "index_expression" => Some(format!(
            "{}[]",
            render_receiver(node.named_child(0)?, source)?
        )),
        "macro_invocation" => {
            let name = node_text(node.child_by_field_name("macro")?, source);
            Some(format!("{name}!()"))
        }
        "try_expression"
        | "await_expression"
        | "parenthesized_expression"
        | "unary_expression"
        | "reference_expression" => {
            // The operand is the last named child (`&mut x` has a
            // `mutable_specifier` before it).
            let last = u32::try_from(node.named_child_count().checked_sub(1)?).ok()?;
            render_receiver(node.named_child(last)?, source)
        }
        _ => None,
    }
}

/// Extract function name and optional receiver from scoped_identifier.
///
/// Examples:
///
/// - `module::function` → `("function", Some("module::"))` — a lowercase
///   module: the receiver is the module path followed by `::`, which
///   `qualify_rust_fqns` anchors at the crate (issue #150).
/// - `Type::method` → `("method", Some("Type"))` — uppercase type, receiver set.
/// - `crate::mcp_handler::KnotMcpHandler::new` → `("new", Some("KnotMcpHandler"))`
///   — a type receiver is the segment before the method alone; we walk all
///   `identifier` children (recursing into nested `scoped_identifier` nodes)
///   and pick the last one as the method name, then take the segment
///   immediately before it as the receiver when its first character is
///   uppercase ASCII.
fn extract_from_scoped_identifier(
    node: Node<'_>,
    source: &[u8],
) -> Option<(String, Option<String>)> {
    path_call(scoped_segments(node, source))
}

/// The segments of the path a `scoped_identifier` writes.
fn scoped_segments(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut segments = Vec::new();
    collect_scoped_identifiers(node, source, &mut segments);
    segments
}

/// The function and receiver of a call through the path `segments`: the
/// segment before the function when it is a type, else the module path.
fn path_call(mut segments: Vec<String>) -> Option<(String, Option<String>)> {
    let method_name = segments.pop()?;
    let receiver = segments.last().map(|prev| {
        if prev.starts_with(|c: char| c.is_ascii_uppercase()) {
            prev.clone()
        } else {
            format!("{}{MODULE_PATH_END}", segments.join("::"))
        }
    });
    Some((method_name, receiver))
}

/// [`path_call`] for a path followed by generic arguments
/// (`Widget::make::<u8>()`, issue #202). A module path that does not start
/// at the crate may lead out of the index (`serde_yaml::from_str::<T>()`):
/// its receiver ends with [`GENERIC_PATH_END`]. `None` without a path to
/// bind by (`<T as Make>::make::<u8>()`), the bare name reaching any
/// homonym.
fn generic_path_call(segments: Vec<String>) -> Option<(String, Option<String>)> {
    let starts_at_crate = matches!(segments.first()?.as_str(), "crate" | "self" | "super");
    let (function, receiver) = path_call(segments)?;
    let receiver = receiver?;
    let receiver = match receiver.strip_suffix(MODULE_PATH_END) {
        Some(path) if !starts_at_crate => format!("{path}{GENERIC_PATH_END}"),
        _ => receiver,
    };
    Some((function, Some(receiver)))
}

/// The path segments written before `name` in a macro body, where
/// tree-sitter leaves raw tokens: `coreb`, `util` before `helper` in
/// `assert!(coreb::util::helper())`.
fn token_path_before(name: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = name;
    while let Some(separator) = current.prev_sibling().filter(|s| s.kind() == "::")
        && let Some(segment) = separator.prev_sibling().filter(|s| {
            matches!(
                s.kind(),
                "identifier" | "type_identifier" | "crate" | "self" | "super"
            )
        })
    {
        segments.push(node_text(segment, source).to_string());
        current = segment;
    }
    segments.reverse();
    segments
}

/// The end of a receiver that is a module path (`coreb::util::`), told
/// apart from a value or a type receiver.
pub(crate) const MODULE_PATH_END: &str = "::";

/// The end of the receiver [`collect_call_nodes`] gives a call that becomes
/// a [`ReferenceIntent::RustGenericPathCall`] (`coreb::util::<>`).
const GENERIC_PATH_END: &str = "::<>";

/// Recursively walk a `scoped_identifier` (and its nested children) to
/// collect every path segment in left-to-right order, the `crate`, `self`
/// and `super` keywords included.
fn collect_scoped_identifiers(node: Node<'_>, source: &[u8], out: &mut Vec<String>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "identifier" | "type_identifier" | "crate" | "self" | "super" => {
                out.push(node_text(child, source).to_string());
            }
            // Nested scoped paths, and a type with its generic arguments
            // (`Widget::<u8>::make()`), which are left out.
            "scoped_identifier" | "generic_type" => {
                collect_scoped_identifiers(child, source, out);
            }
            _ => {}
        }
    }
}
