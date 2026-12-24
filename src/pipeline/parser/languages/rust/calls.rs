//! Function and method call extraction for Rust source.
//!
//! Walks `call_expression` nodes plus the body of macro `token_tree` nodes
//! (whose interior is not parsed by tree-sitter) to record every call site.
//! The result is a [`ReferenceIntent::Call`] entry attached to the nearest
//! enclosing entity.

use super::receivers::Variables;
use super::utils::find_nearest_entity_by_line;
use crate::models::{ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// A call as the source writes it.
#[derive(Debug)]
struct RustCall {
    line: usize,
    name: String,
    receiver: Option<String>,
    /// The types the receiver is declared with, when it is a variable whose
    /// declaration writes one ([`Variables::types_of`]).
    receiver_types: Option<Vec<String>>,
}

impl RustCall {
    /// The intent the call becomes on `caller`.
    fn into_intent(self, caller: &ParsedEntity) -> ReferenceIntent {
        let Self {
            line,
            name,
            receiver,
            receiver_types,
        } = self;
        match (receiver, receiver_types) {
            (_, Some(receiver_types)) => ReferenceIntent::RustTypedCall {
                method: name,
                receiver_types,
                line,
            },
            (Some(receiver), None) if receiver.ends_with(GENERIC_PATH_END) => {
                let path = receiver.trim_end_matches(GENERIC_PATH_END);
                ReferenceIntent::RustGenericPathCall {
                    function: name,
                    module_path: format!("{path}{MODULE_PATH_END}"),
                    line,
                }
            }
            (receiver, _) => {
                // Translate `Self::method` to the enclosing class. Strategy 1
                // of the resolver (local call) keys on `caller_enclosing_class`,
                // not the literal `Self` keyword, so we substitute here at
                // parse time.
                let is_self_type = receiver.as_deref() == Some("Self");
                let enclosing = caller.enclosing_class.clone().filter(|_| is_self_type);
                ReferenceIntent::Call {
                    method: name,
                    receiver: enclosing.or(receiver),
                    line,
                    arg_count: None,
                }
            }
        }
    }
}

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
    let mut calls = Vec::new();
    // Start from root, not first child (to process all top-level items)
    collect_calls(root, source, &mut Variables::default(), &mut calls);

    for call in calls {
        let caller = find_nearest_entity_by_line(entities, call.line);
        if let Some(caller) = entities.get_mut(caller) {
            let intent = call.into_intent(caller);
            caller.reference_intents.push(intent);
        }
    }
}

/// Recursively collect the calls under `node`, with the variables in scope
/// at each of them.
fn collect_calls<'t>(
    node: Node<'t>,
    source: &[u8],
    variables: &mut Variables<'t>,
    calls: &mut Vec<RustCall>,
) {
    let mark = variables.mark();
    variables.enter(node, source);
    if node.kind() == "call_expression"
        && let Some((name, receiver)) = extract_call_details(node, source)
        && !(receiver.is_none() && variables.holds_closure(&name))
    {
        let receiver_types = match called_variable(node) {
            Some(variable) => variables.types_of(&node_text(variable, source), &name, source),
            None => receiver
                .as_deref()
                .and_then(|receiver| variables.types_built_by(receiver, &name, source)),
        };
        calls.push(RustCall {
            line: node.start_position().row + 1,
            name,
            receiver,
            receiver_types,
        });
    }

    // tree-sitter does not parse the inside of macro invocations: it exposes
    // the contents as a `token_tree` of raw tokens. To recover function calls
    // inside `assert!(...)`, `vec![...]`, etc., we scan for the pattern:
    // `identifier` (or `scoped_identifier`) followed by a `token_tree` that
    // starts with `(`.
    let is_token_tree = node.kind() == "token_tree";
    let mut cursor = node.walk();
    let mut has_child = cursor.goto_first_child();
    while has_child {
        let child = cursor.node();
        if is_token_tree {
            variables.declare_in_macro(child, source);
            if let Some((name, receiver)) = token_tree_call(child, source)
                && !(receiver.is_none() && variables.holds_closure(&name))
            {
                let receiver_types = receiver.as_deref().and_then(|receiver| {
                    variables
                        .types_of(receiver, &name, source)
                        .or_else(|| variables.types_built_by(receiver, &name, source))
                });
                calls.push(RustCall {
                    line: child.start_position().row + 1,
                    name,
                    receiver,
                    receiver_types,
                });
            }
        }
        collect_calls(child, source, variables, calls);
        variables.declare_after(node, child, source);
        has_child = cursor.goto_next_sibling();
    }
    if Variables::is_scope(node.kind()) {
        variables.leave(mark);
    }
}

/// The line, name and receiver of the calls of `code`.
#[cfg(test)]
pub(super) fn calls_of(code: &str) -> Vec<(usize, String, Option<String>)> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("rust grammar");
    let tree = parser.parse(code, None).expect("parse");
    let mut calls = Vec::new();
    collect_calls(
        tree.root_node(),
        code.as_bytes(),
        &mut Variables::default(),
        &mut calls,
    );
    calls
        .into_iter()
        .map(|call| (call.line, call.name, call.receiver))
        .collect()
}

/// The variable a call is made on: `pcm` in `pcm.len()` and `(&pcm).len()`.
fn called_variable(call: Node<'_>) -> Option<Node<'_>> {
    let mut function = call.child_by_field_name("function")?;
    if function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    if function.kind() != "field_expression" {
        return None;
    }
    let mut receiver = function.child_by_field_name("value")?;
    loop {
        receiver = match receiver.kind() {
            "identifier" => return Some(receiver),
            "parenthesized_expression" => receiver.named_child(0)?,
            "reference_expression" => receiver.child_by_field_name("value")?,
            "unary_expression" if receiver.child(0)?.kind() == "*" => receiver.named_child(0)?,
            _ => return None,
        };
    }
}

/// The call a token of a macro body starts: an `identifier` (after the
/// `seg::` tokens of its path, if any) or a `scoped_identifier` followed by
/// a `token_tree` opening with `(`, with generic arguments in between
/// (`parse::<u8>(…)`) or not. `items[0]` is an index.
fn token_tree_call(token: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    let next = token.next_sibling()?;
    let after_generics = after_generic_arguments(next);
    let arguments = after_generics
        .or(Some(next))
        .filter(|n| n.kind() == "token_tree")?;
    if !node_text(arguments, source).starts_with('(') {
        return None;
    }
    let method_of = token.prev_sibling().filter(|dot| dot.kind() == ".");
    match token.kind() {
        // `pcm.len()`, `lines.collect::<T>()`
        "identifier" if let Some(dot) = method_of => {
            let receiver = token_receiver(dot, source).unwrap_or_else(|| OPAQUE_RECEIVER.into());
            Some((node_text(token, source).to_string(), Some(receiver)))
        }
        "identifier" => {
            let mut segments = token_path_before(token, source);
            segments.push(node_text(token, source).to_string());
            if after_generics.is_none() {
                return path_call(segments);
            }
            if segments.len() > 1 {
                return generic_path_call(segments);
            }
            // `parse::<u8>(…)`, not a name behind a type that is no path
            // (`<T as Make>::make::<u8>()`).
            let is_bare = token
                .prev_sibling()
                .is_none_or(|previous| previous.kind() != "::");
            is_bare.then(|| path_call(segments)).flatten()
        }
        "scoped_identifier" => extract_from_scoped_identifier(token, source),
        _ => None,
    }
}

/// The receiver written before the `.` token `dot` in a macro body, as
/// [`render_receiver`] writes that of a parsed call.
fn token_receiver(dot: Node<'_>, source: &[u8]) -> Option<String> {
    let mut token = dot.prev_sibling()?;
    let mut rendered = String::new();
    loop {
        let previous = token.prev_sibling();
        let after = |kind: &str| previous.filter(|previous| previous.kind() == kind);
        match token.kind() {
            "?" => token = previous?,
            "await" => token = after(".")?.prev_sibling()?,
            // Call arguments or an index, not an expression in parentheses.
            "token_tree" => {
                if let Some(bang) = after("!") {
                    let name = node_text(bang.prev_sibling()?, source);
                    return Some(format!("{name}!(){rendered}"));
                }
                let arguments = node_text(token, source).starts_with('(');
                token = previous.filter(|value| match value.kind() {
                    "identifier" => true,
                    "metavariable" | "token_tree" | "?" => !arguments,
                    _ => false,
                })?;
                rendered.insert_str(0, if arguments { "()" } else { "[]" });
            }
            // `$log` in the body of a `macro_rules!`.
            "metavariable" => return Some(format!("{}{rendered}", node_text(token, source))),
            "identifier" | "self" | "integer_literal" => {
                let name = node_text(token, source);
                if let Some(dot) = after(".") {
                    rendered = format!(".{name}{rendered}");
                    token = dot.prev_sibling()?;
                    continue;
                }
                let mut path = token_path_before(token, source);
                path.push(name.to_string());
                return (token.kind() != "integer_literal")
                    .then(|| format!("{}{rendered}", path.join("::")));
            }
            _ => return None,
        }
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

/// The end of the receiver [`extract_callee`] gives a call that becomes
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
