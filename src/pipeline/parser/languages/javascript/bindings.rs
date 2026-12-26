//! The names of the functions and of the classes written as expressions.

use tree_sitter::Node;

use super::modules::DEFAULT_EXPORT;
use crate::pipeline::parser::utils::{node_text, signature_text};

/// What a function or a class written as an expression is bound to.
pub(crate) struct Binding<'a> {
    /// The name others know it by, [`DEFAULT_EXPORT`] when the module exports
    /// it without one.
    pub(crate) name: String,
    /// 1-based line of that name.
    pub(crate) line: usize,
    /// The declarator or the statement binding it, whose comments are its
    /// own.
    pub(crate) statement: Node<'a>,
}

/// The binding of `value`: a variable (`const run = () => {}`), a name the
/// module exports (`exports.run = function () {}`), or its default export
/// (`export default class {}`, `module.exports = function () {}`), known by
/// its own name if it has one. An export may be chosen among several values
/// (`module.exports = Object.is || function () {}`). `None` for any other
/// expression.
pub(crate) fn binding<'a>(value: Node<'a>, source: &[u8]) -> Option<Binding<'a>> {
    let chosen = chosen_from(value);
    let parent = chosen.parent()?;
    let own = || {
        let name = value.child_by_field_name("name");
        let text = name.map(|name| node_text(name, source));
        (text.unwrap_or_else(|| DEFAULT_EXPORT.to_string()), value)
    };
    let (statement, (name, at)) = match parent.kind() {
        // A variable holding one of several values is a constant.
        "variable_declarator" if chosen == value => {
            let name = parent.child_by_field_name("name")?;
            let is_name = name.kind() == "identifier";
            (parent, is_name.then(|| (node_text(name, source), name))?)
        }
        "assignment_expression" => {
            let left = parent.child_by_field_name("left")?;
            let target = node_text(left, source);
            let exports = target.strip_prefix("module.").unwrap_or(&target);
            let bound = match exports.strip_prefix("exports")? {
                "" if target != exports => own(),
                property => {
                    let name = property.strip_prefix('.')?;
                    let is_name = !name.contains(['.', '[', '(']);
                    is_name.then(|| (name.to_string(), left))?
                }
            };
            let statement = parent
                .parent()
                .filter(|statement| statement.kind() == "expression_statement");
            (statement.unwrap_or(parent), bound)
        }
        "export_statement" => (parent, own()),
        _ => return None,
    };
    Some(Binding {
        name,
        line: at.start_position().row + 1,
        statement,
    })
}

/// The outermost expression whose value may be `value`: `a || value`,
/// `a ? value : b`, `(value)`.
fn chosen_from(mut value: Node<'_>) -> Node<'_> {
    while let Some(parent) = value.parent() {
        if !values_of(parent).contains(&Some(value)) {
            break;
        }
        value = parent;
    }
    value
}

/// The expressions `node` gives the value of one of, when it is a choice.
fn values_of(node: Node<'_>) -> [Option<Node<'_>>; 2] {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "parenthesized_expression" => [node.named_child(0), None],
        "ternary_expression" => [field("consequence"), field("alternative")],
        "binary_expression"
            if field("operator").is_some_and(|it| matches!(it.kind(), "||" | "&&" | "??")) =>
        {
            [field("left"), field("right")]
        }
        _ => [None, None],
    }
}

/// The first function or class `value` may be, itself included.
pub(crate) fn function_or_class_in(value: Node<'_>) -> Option<Node<'_>> {
    if is_function_or_class(value) {
        return Some(value);
    }
    let mut values = values_of(value).into_iter().flatten();
    values.find_map(function_or_class_in)
}

/// Whether `value` is a function or a class written as an expression.
pub(crate) fn is_function_or_class(value: Node<'_>) -> bool {
    matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "generator_function" | "class"
    )
}

/// The first name `pattern` binds: `a` of `{ a, b }`, `[a]`, `{ b: a = 1 }`.
pub(crate) fn first_name(pattern: Node<'_>) -> Option<Node<'_>> {
    let is_name = matches!(
        pattern.kind(),
        "identifier" | "shorthand_property_identifier_pattern"
    );
    if is_name {
        return Some(pattern);
    }
    let mut cursor = pattern.walk();
    pattern.named_children(&mut cursor).find_map(first_name)
}

/// The parameter list of a function, that of `x => x` included.
pub(crate) fn signature(function: Node<'_>, source: &[u8]) -> Option<String> {
    if let Some(parameters) = function.child_by_field_name("parameters") {
        return Some(signature_text(parameters, source));
    }
    let only = function.child_by_field_name("parameter")?;
    Some(format!("({})", node_text(only, source)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::parser::test_utils::{parse_javascript_snippet, parse_typescript_snippet};

    /// `name(signature) @line` of the first function or class expression.
    fn bound(code: &str) -> [Option<String>; 2] {
        [
            parse_javascript_snippet(code),
            parse_typescript_snippet(code),
        ]
        .map(|tree| {
            let tree = tree.expect("the tree");
            let kinds = [
                "arrow_function",
                "function_expression",
                "generator_function",
                "class",
            ];
            let expressions = kinds
                .iter()
                .filter_map(|kind| find_named(tree.root_node(), kind));
            let value = expressions
                .min_by_key(Node::start_byte)
                .expect("an expression");
            let binding = binding(value, code.as_bytes())?;
            let signature = signature(value, code.as_bytes()).unwrap_or_default();
            Some(format!("{}{signature} @{}", binding.name, binding.line))
        })
    }

    fn find_named<'a>(root: Node<'a>, kind: &str) -> Option<Node<'a>> {
        let mut cursor = root.walk();
        if root.kind() == kind && root.is_named() {
            return Some(root);
        }
        root.named_children(&mut cursor)
            .find_map(|child| find_named(child, kind))
    }

    #[test]
    fn an_expression_is_known_by_what_it_is_bound_to() {
        for (code, expected) in [
            ("const run = (a, b) => a;", Some("run(a, b) @1")),
            ("const run = a => a;", Some("run(a) @1")),
            ("let run =\n  async function go() {};", Some("run() @1")),
            ("var run = function* (a) {};", Some("run(a) @1")),
            ("exports.run = () => 1;", Some("run() @1")),
            ("module.exports.run = function () {};", Some("run() @1")),
            ("module.exports = function () {};", Some("default() @1")),
            ("module.exports = function run() {};", Some("run() @1")),
            ("module.exports = class Repo {};", Some("Repo @1")),
            ("export default a => a;", Some("default(a) @1")),
            ("export default class extends Base {}", Some("default @1")),
            ("const Repo = class Other {};", Some("Repo @1")),
            ("const { run = () => 1 } = options;", None),
            (
                "module.exports = Object.is || function is(a) {};",
                Some("is(a) @1"),
            ),
            (
                "module.exports = BOUND ? call : function () {};",
                Some("default() @1"),
            ),
            (
                "module.exports = a && b || (c ? () => 1 : d);",
                Some("default() @1"),
            ),
            ("exports.run = own || (() => 1);", Some("run() @1")),
            ("const run = own || function () {};", None),
            ("module.exports = fails(function () {}) ? a : b;", None),
            ("module.exports = (function () {})();", None),
            ("module.exports = !a || !function () {};", None),
            ("app.run = () => 1;", None),
            ("exports.a.b = () => 1;", None),
            ("Repo.prototype.exports = () => 1;", None),
            ("each(a => a);", None),
            ("exports = () => 1;", None),
        ] {
            let expected = expected.map(str::to_string);
            assert_eq!(bound(code), [expected.clone(), expected], "{code}");
        }
    }
}
