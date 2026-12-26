//! How a call is written: the path or the receiver before its arguments, in
//! the syntax tree and among the raw tokens of a macro body.

use super::impls::named_type_path;
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// A method called on a value, as the source writes it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct MethodCall {
    pub(super) method: String,
    /// The receiver as [`render_receiver`] writes it.
    pub(super) receiver: String,
    /// The variable it is, `self` included: `pcm` in `pcm.len()` and
    /// `(&pcm).len()`.
    pub(super) variable: Option<String>,
}

/// A call in the body of a macro.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TokenCall {
    /// Of the function at a path: `f()`, `util::f()`, `Repo::new()`.
    Path(Vec<String>),
    Method(MethodCall),
}

/// Placeholder receiver for an expression with no identifiable path: a call
/// on it is one of no function.
const OPAQUE_RECEIVER: &str = "(expr)";

/// The method called through the `field_expression` `callee`: `self.repo.save`.
pub(super) fn method_call(callee: Node<'_>, source: &[u8]) -> Option<MethodCall> {
    let field = callee.child_by_field_name("field")?;
    if field.kind() != "field_identifier" {
        return None;
    }
    let value = callee.child_by_field_name("value")?;
    Some(MethodCall {
        method: node_text(field, source),
        receiver: render_receiver(value, source).unwrap_or_else(|| OPAQUE_RECEIVER.to_string()),
        variable: variable_of(value).map(|variable| node_text(variable, source)),
    })
}

/// The variable the receiver `value` is, behind parentheses, borrows and
/// dereferences.
fn variable_of(value: Node<'_>) -> Option<Node<'_>> {
    let behind = match value.kind() {
        "identifier" | "self" => return Some(value),
        "parenthesized_expression" => value.named_child(0)?,
        "reference_expression" => value.child_by_field_name("value")?,
        "unary_expression" if value.child(0)?.kind() == "*" => value.named_child(0)?,
        _ => return None,
    };
    variable_of(behind)
}

/// Render a method-call receiver as a compact dotted path, dropping call
/// arguments, `.await`, `?`, parentheses, derefs and borrows so the resolver
/// sees the same shape other languages produce (`self.repo`, `a.b()`).
/// Returns `None` when the expression carries no identifiable path.
fn render_receiver(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "self" | "identifier" | "crate" | "super" => Some(node_text(node, source)),
        "scoped_identifier" => match named_type_path(node, source) {
            Some(path) => Some(path.join("::")),
            None => Some(node_text(node, source).split_whitespace().collect()),
        },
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

/// A token of a macro body, among those beside it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Token<'x, 't> {
    pub(super) beside: &'x [Node<'t>],
    pub(super) at: usize,
}

impl<'t> Token<'_, 't> {
    pub(super) fn node(&self) -> Node<'t> {
        self.beside[self.at]
    }

    /// Its kind: that of an identifier for a keyword that also is one, as in
    /// `Disk::default()`.
    pub(super) fn kind(&self) -> &'t str {
        match self.node().kind() {
            "default" | "gen" | "union" => "identifier",
            kind => kind,
        }
    }

    pub(super) fn text(&self, source: &[u8]) -> String {
        node_text(self.node(), source)
    }

    pub(super) fn next(&self) -> Option<Self> {
        let at = self.at + 1;
        (at < self.beside.len()).then_some(Self { at, ..*self })
    }

    pub(super) fn previous(&self) -> Option<Self> {
        let at = self.at.checked_sub(1)?;
        Some(Self { at, ..*self })
    }

    /// Whether it is the arguments of a call: `(…)`.
    fn is_arguments(&self, source: &[u8]) -> bool {
        self.kind() == "token_tree" && source.get(self.node().start_byte()) == Some(&b'(')
    }
}

/// The call `token` names in a macro body: an identifier followed by
/// arguments, after its generic ones (`parse::<u8>(…)`) or not. `items[0]` is
/// an index, and `fn run()` declares a function.
pub(super) fn token_call(token: Token<'_, '_>, source: &[u8]) -> Option<TokenCall> {
    if token.kind() != "identifier" {
        return None;
    }
    let next = token.next()?;
    let arguments = after_generic_arguments(next).unwrap_or(next);
    if !arguments.is_arguments(source) {
        return None;
    }
    let previous = token.previous();
    match previous.map(|previous| previous.kind()) {
        // `pcm.len()`, `lines.collect::<T>()`.
        Some(".") => {
            let receiver = previous.and_then(|dot| token_receiver(dot, source));
            let receiver = receiver.unwrap_or_else(|| OPAQUE_RECEIVER.to_string());
            let is_name = |c: char| c.is_alphanumeric() || c == '_';
            Some(TokenCall::Method(MethodCall {
                method: token.text(source),
                variable: receiver.chars().all(is_name).then(|| receiver.clone()),
                receiver,
            }))
        }
        Some("fn" | "struct") => None,
        _ => token_path(token, source).map(TokenCall::Path),
    }
}

/// The path ending with the identifier `token` in a macro body: `coreb`,
/// `util` and `helper` for `assert!(coreb::util::helper())`. `None` after
/// what is no path, as in `<T as Make>::make()`.
pub(super) fn token_path(token: Token<'_, '_>, source: &[u8]) -> Option<Vec<String>> {
    let mut path = vec![token.text(source)];
    let mut current = token;
    while let Some(separator) = current
        .previous()
        .filter(|previous| previous.kind() == "::")
    {
        let Some(mut segment) = separator.previous() else {
            break;
        };
        // `Vec::<u8>::new`.
        if matches!(segment.kind(), ">" | ">>") {
            segment = before_generic_arguments(segment)?;
        }
        match segment.kind() {
            "identifier" | "primitive_type" | "crate" | "self" | "super" => {
                path.push(segment.text(source));
            }
            "metavariable" => {
                // `$ty::new()` is one of any type.
                let name = segment.text(source);
                path.push(Some(name).filter(|name| name == "$crate")?);
            }
            // `f(::std::mem::take(x))`: the separator starts the path.
            _ => break,
        }
        current = segment;
    }
    path.reverse();
    Some(path)
}

/// The receiver written before the `.` token `dot` in a macro body, as
/// [`render_receiver`] writes that of a parsed call.
fn token_receiver(dot: Token<'_, '_>, source: &[u8]) -> Option<String> {
    let mut token = dot.previous()?;
    let mut rendered = String::new();
    loop {
        let previous = token.previous();
        let after = |kind: &str| previous.filter(|previous| previous.kind() == kind);
        match token.kind() {
            "?" => token = previous?,
            "await" => token = after(".")?.previous()?,
            // Call arguments or an index, not an expression in parentheses.
            "token_tree" => {
                if let Some(bang) = after("!") {
                    let name = bang.previous()?.text(source);
                    return Some(format!("{name}!(){rendered}"));
                }
                let arguments = token.is_arguments(source);
                token = previous.filter(|value| match value.kind() {
                    "identifier" => true,
                    "metavariable" | "token_tree" | "?" => !arguments,
                    _ => false,
                })?;
                rendered.insert_str(0, if arguments { "()" } else { "[]" });
            }
            // `$log` in the body of a `macro_rules!`.
            "metavariable" => return Some(format!("{}{rendered}", token.text(source))),
            "identifier" | "self" | "integer_literal" => {
                let name = token.text(source);
                if let Some(dot) = after(".") {
                    rendered = format!(".{name}{rendered}");
                    token = dot.previous()?;
                    continue;
                }
                let path = token_path(token, source)?;
                return (token.kind() != "integer_literal")
                    .then(|| format!("{}{rendered}", path.join("::")));
            }
            _ => return None,
        }
    }
}

/// How many generic argument lists the token `kind` opens, or closes.
fn angles(kind: &str, open: bool) -> usize {
    match (kind, open) {
        ("<", true) | (">", false) => 1,
        ("<<", true) | (">>", false) => 2,
        _ => 0,
    }
}

/// The token following the generic arguments `separator` opens in a macro
/// body (`::<Vec<u8>>`), `None` when it opens none.
fn after_generic_arguments<'x, 't>(separator: Token<'x, 't>) -> Option<Token<'x, 't>> {
    let mut token = separator
        .next()
        .filter(|next| separator.kind() == "::" && angles(next.kind(), true) > 0)?;
    let mut depth = 0_usize;
    loop {
        depth += angles(token.kind(), true);
        depth = depth.saturating_sub(angles(token.kind(), false));
        token = token.next()?;
        if depth == 0 {
            return Some(token);
        }
    }
}

/// The token before the generic arguments `end` closes in a macro body and
/// the `::` opening them, `None` when there is none (`<T as Make>`).
fn before_generic_arguments<'x, 't>(end: Token<'x, 't>) -> Option<Token<'x, 't>> {
    let mut token = end;
    let mut depth = 0_usize;
    loop {
        depth += angles(token.kind(), false);
        depth = depth.saturating_sub(angles(token.kind(), true));
        token = token.previous()?;
        if depth == 0 {
            return (token.kind() == "::").then(|| token.previous())?;
        }
    }
}
