//! The types a Python file writes.

use std::ops::Range;

use tree_sitter::Node;

use super::items::item_argument;
use super::table::{Table, Told};
use super::{CONTAINER, Collector, Dialect, FILE, Place, Shape, THIS, block_around, child_of_kind};
use crate::models::BUILTIN_RECEIVER;
use crate::pipeline::parser::utils::{is_capitalized, node_text};

pub(super) const DIALECT: Dialect = Dialect {
    blocks: &[],
    functions: &[
        "function_definition",
        "lambda",
        "list_comprehension",
        "set_comprehension",
        "dictionary_comprehension",
        "generator_expression",
    ],
    classes: &["class_definition"],
    supertypes,
    declare,
    type_name,
    item,
    shape,
    created: Some(|path| Some(path.to_string())),
    implicit_this: false,
    member_types: false,
    member_aliases: false,
    globals: true,
    only_values: false,
    makers: false,
};

/// `class Page(Base, Generic[T], metaclass=Meta)`: `Base` and `Generic`.
fn supertypes(declaration: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(bases) = declaration.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    let mut cursor = bases.walk();
    let bases = bases.named_children(&mut cursor);
    let named = bases.filter_map(|base| match base.kind() {
        "subscript" => base.child_by_field_name("value"),
        "identifier" | "attribute" => Some(base),
        _ => None,
    });
    named.map(|base| node_text(base, source)).collect()
}

/// The generic types whose value is one of their first type argument, or gives
/// one to `with`.
const TRANSPARENT: [&str; 13] = [
    "Optional",
    "Annotated",
    "Final",
    "ClassVar",
    "Awaitable",
    "Required",
    "NotRequired",
    "Type",
    "type",
    "ContextManager",
    "AbstractContextManager",
    "AsyncContextManager",
    "AbstractAsyncContextManager",
];

/// The decorators of `contextlib` making a context manager of a generator.
const CONTEXT_MANAGERS: [&str; 2] = ["contextmanager", "asynccontextmanager"];

/// The class an annotation names, with the module it is written with
/// (`models.Repo`). `None` for a union of several and for `Any`.
fn type_name(type_node: Node<'_>, source: &[u8]) -> Option<String> {
    match type_node.kind() {
        "type" => type_name(type_node.named_child(0)?, source),
        // `"Repo"`, of a class declared further down.
        "string" => {
            let content = child_of_kind(type_node, &["string_content"])?;
            written_type(&node_text(content, source))
        }
        "none" => None,
        _ => written_type(&node_text(type_node, source)),
    }
}

/// [`type_name`] of an annotation given by its text.
fn written_type(text: &str) -> Option<String> {
    let text = text.trim().trim_matches(['"', '\'']);
    let mut alternatives = split_outside_brackets(text, '|')
        .into_iter()
        .filter(|alternative| *alternative != "None");
    let only = alternatives.next()?;
    if alternatives.next().is_some() {
        return None;
    }
    let Some((name, arguments)) = only.split_once('[') else {
        return simple_type(only);
    };
    let last = name.rsplit('.').next().unwrap_or(name).trim();
    let arguments = split_outside_brackets(arguments.trim_end().strip_suffix(']')?, ',');
    if last == "Union" {
        let mut named = arguments.into_iter().filter(|argument| *argument != "None");
        let only = named.next()?;
        return named.next().is_none().then(|| written_type(only)).flatten();
    }
    if TRANSPARENT.contains(&last) {
        return written_type(arguments.first()?);
    }
    simple_type(name)
}

fn simple_type(name: &str) -> Option<String> {
    let is_path = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    let marked = match name.rsplit('.').next()? {
        "Any" | "object" | "None" => return None,
        "Self" => THIS,
        "str" | "bytes" | "int" | "float" | "bool" | "complex" | "Callable" => BUILTIN_RECEIVER,
        "list" | "dict" | "set" | "frozenset" | "tuple" | "List" | "Dict" | "Set" | "Tuple"
        | "Sequence" | "Iterable" | "Iterator" | "Mapping" => CONTAINER,
        _ => name,
    };
    is_path.then(|| marked.to_string())
}

/// The parts of `text` between the `separator`s outside brackets.
fn split_outside_brackets(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (position, c) in text.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if c == separator && depth == 0 => {
                parts.push(text[start..position].trim());
                start = position + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

fn item<'t>(type_node: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let (name, arguments) = match type_node.kind() {
        "type" => return item(type_node.named_child(0)?, source),
        // `list[Repo] | None`
        "union_type" | "binary_operator" => {
            let mut cursor = type_node.walk();
            let mut members = type_node
                .named_children(&mut cursor)
                .filter(|member| node_text(*member, source) != "None");
            let only = members.next().filter(|_| members.next().is_none());
            return item(only?, source);
        }
        "generic_type" => {
            let list = child_of_kind(type_node, &["type_parameter"])?;
            let mut cursor = list.walk();
            let arguments: Vec<Node<'_>> = list.named_children(&mut cursor).collect();
            (type_node.named_child(0)?, arguments)
        }
        "subscript" => {
            let mut cursor = type_node.walk();
            let arguments = type_node.children_by_field_name("subscript", &mut cursor);
            let arguments: Vec<Node<'_>> = arguments.collect();
            (type_node.child_by_field_name("value")?, arguments)
        }
        _ => return None,
    };
    let name = node_text(name, source);
    let name = name.rsplit('.').next().unwrap_or(&name);
    if TRANSPARENT.contains(&name) {
        return item(*arguments.first()?, source);
    }
    // `tuple[Repo, ...]`
    let is_repeated = arguments
        .last()
        .is_some_and(|last| node_text(*last, source) == "...");
    let count = arguments.len() - usize::from(is_repeated);
    arguments.get(item_argument(name, count)?).copied()
}

fn shape<'t>(node: Node<'t>, source: &[u8]) -> Option<Shape<'t>> {
    if node.kind() == "call" {
        let class = class_created(node, source)?;
        // An object is known by its class: `cls` is what `self` is.
        return Some(match shape(class, source) {
            Some(_) => Shape::Same(class),
            None => Shape::Of(class),
        });
    }
    let is_self =
        node.kind() == "identifier" && matches!(node_text(node, source).as_str(), "self" | "cls");
    is_self.then_some(Shape::This)
}

/// The class `call` creates an object of, whatever class has the method:
/// `cls` for `Base.__new__(cls, name)`. Any other variable may hold any class.
fn class_created<'t>(call: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let method = call.child_by_field_name("function")?;
    let method = method.child_by_field_name("attribute")?;
    let class = call.child_by_field_name("arguments")?.named_child(0)?;
    let is_class = match class.kind() {
        "identifier" => shape(class, source).is_some() || is_capitalized(&node_text(class, source)),
        "attribute" => {
            let name = class.child_by_field_name("attribute")?;
            is_capitalized(&node_text(name, source))
        }
        _ => false,
    };
    (is_class && node_text(method, source) == "__new__").then_some(class)
}

/// The nodes naming a variable in the target of an assignment.
const TARGETS: [&str; 1] = ["identifier"];

fn declare(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "assignment" => {
            let Some(target) = field("left") else {
                return;
            };
            // `a = b = Repo()`
            let mut value = field("right");
            while let Some(inner) = value.filter(|value| value.kind() == "assignment") {
                value = inner.child_by_field_name("right");
            }
            let told = out.told(field("type"), value);
            assign(target, told, place, out);
            if target.kind() == "identifier"
                && let Some(class) = class_around(target)
            {
                let seen = node.end_byte()..class.end;
                let name = out.text(target);
                out.types.of_bodies.add(name, Told::Nothing, seen);
            }
        }
        "named_expression" => {
            if let Some(name) = field("name") {
                let told = out.told(None, field("value"));
                assign(name, told, place, out);
            }
        }
        "parameters" | "lambda_parameters" => {
            let mut cursor = node.walk();
            for parameter in node.named_children(&mut cursor) {
                declare_parameter(parameter, &place.function, out);
            }
        }
        "for_statement" | "for_in_clause" => {
            if let Some(target) = field("left") {
                let told = out.item_of(field("right"));
                assign(target, told, place, out);
            }
        }
        "as_pattern" => named_by_as(node, place, out),
        "case_pattern" => {
            if let Some(name) = child_of_kind(node, &["dotted_name", "splat_pattern"]) {
                out.pattern(name, &TARGETS, &place.function);
            }
        }
        "global_statement" | "nonlocal_statement" => {
            out.pattern(node, &TARGETS, &FILE);
        }
        "import_statement" | "import_from_statement" => {
            let mut cursor = node.walk();
            let names: Vec<Node<'_>> = node.children_by_field_name("name", &mut cursor).collect();
            for name in names {
                // `import a.b` binds `a`.
                let bound = name
                    .child_by_field_name("alias")
                    .or_else(|| name.named_child(0));
                if let Some(bound) = bound {
                    out.item(bound, &place.function);
                }
            }
        }
        "function_definition" => function(node, out),
        "return_statement" => {
            if let Some(value) = node.named_child(0) {
                out.returned(value);
            }
        }
        // Calling a class of the file creates an object of it, whatever the
        // case of its name.
        "class_definition" => {
            if let Some(name) = field("name") {
                let scope = block_around(node, DIALECT.functions);
                let named = out.text(name);
                let created = Told::Written(named.clone());
                out.types.functions.add(named, created, scope.clone());
                out.item(name, &scope);
            }
        }
        "if_statement" | "conditional_expression" | "boolean_operator" | "assert_statement" => {
            instance_check(node, place, out);
        }
        _ => {}
    }
}

/// `except Error as e` names the class of `e`, `with open(…) as f` what gives
/// `f`.
fn named_by_as(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let target = field("alias").and_then(|target| target.named_child(0));
    if let (Some(target), Some(value)) = (target, node.named_child(0)) {
        // `except Error as e` names the class of `e`, `with
        // open(…) as f` what gives `f`.
        let is_exception = node
            .parent()
            .is_some_and(|parent| parent.kind().starts_with("except"));
        let told = if is_exception {
            out.written(value)
        } else {
            out.shown(value)
        };
        assign(target, told, place, out);
    }
}

/// A function, or a method of the class around.
fn function(node: Node<'_>, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let Some(name) = field("name") else {
        return;
    };
    let scope = block_around(node, DIALECT.functions);
    let decorators = decorators(node, out);
    let (table, visible) = match class_around(node) {
        Some(class) => {
            let is_property = decorators.iter().any(|name| name.contains("property"));
            let table = if is_property {
                Table::Members
            } else {
                Table::Methods
            };
            (table, class)
        }
        None => (Table::Functions, scope.clone()),
    };
    let returning = (table, out.text(name), visible);
    let is_context_manager = decorators.iter().any(|decorator| {
        let name = decorator.rsplit('.').next().unwrap_or(decorator);
        CONTEXT_MANAGERS.contains(&name)
    });
    match field("return_type").filter(|_| is_context_manager) {
        // `with` gives what the generator yields.
        Some(generator) => {
            let yielded = yielded(generator, out);
            out.types.add_returning(returning, yielded);
        }
        None => out.returning(node, field("return_type"), returning),
    }
    out.item(name, &scope);
}

/// The names of the decorators of `function`: `contextlib.contextmanager`.
fn decorators(function: Node<'_>, out: &Collector<'_>) -> Vec<String> {
    let decorated = function.parent();
    let Some(decorated) = decorated.filter(|parent| parent.kind() == "decorated_definition") else {
        return Vec::new();
    };
    let mut cursor = decorated.walk();
    decorated
        .children(&mut cursor)
        .filter(|child| child.kind() == "decorator")
        .filter_map(|decorator| {
            let applied = decorator.named_child(0)?;
            let called = applied.child_by_field_name("function");
            Some(out.text(called.unwrap_or(applied)))
        })
        .collect()
}

/// What a generator of the type `generator` writes yields: `Repo` for
/// `Iterator[Repo]` and `Generator[Repo, None, None]`.
fn yielded(generator: Node<'_>, out: &Collector<'_>) -> Told {
    if let Some(yielded) = item(generator, out.source) {
        return out.written(yielded);
    }
    // `"Iterator[Repo]"`
    let text = out.text(generator);
    let arguments = text.trim_matches(['"', '\'']).split_once('[');
    let arguments = arguments.and_then(|(_, arguments)| arguments.trim_end().strip_suffix(']'));
    let arguments = arguments.map(|arguments| split_outside_brackets(arguments, ','));
    let yielded = arguments.and_then(|arguments| written_type(arguments.first()?));
    Told::written(yielded.map(|name| out.types.known_by(name, generator.start_byte())))
}

/// The class `function` is a method of.
fn class_around(function: Node<'_>) -> Option<Range<usize>> {
    let mut current = function.parent();
    while let Some(parent) = current {
        if DIALECT.functions.contains(&parent.kind()) {
            return None;
        }
        if parent.kind() == "class_definition" {
            return Some(parent.byte_range());
        }
        current = parent.parent();
    }
    None
}

/// `target = value`, the value telling `told`: a variable, `self.name`, or
/// several of them.
fn assign(target: Node<'_>, told: Told, place: &Place, out: &mut Collector<'_>) {
    match target.kind() {
        "identifier" => {
            // In the body of a class it is a member, and not visible in its
            // methods.
            let in_class = place
                .class
                .as_ref()
                .filter(|class| class.start > place.function.start || place.function.start == 0)
                .filter(|_| class_around(target).is_some());
            if let Some(class) = in_class {
                out.member(target, told, class);
                out.variable(target, Told::Nothing, &FILE);
            } else {
                out.variable(target, told, &place.function);
            }
        }
        "attribute" => {
            let is_self = target
                .child_by_field_name("object")
                .is_some_and(|object| matches!(out.text(object).as_str(), "self" | "cls"));
            if let Some(name) = target.child_by_field_name("attribute").filter(|_| is_self)
                && let Some(class) = &place.class
            {
                out.member(name, told, class);
            }
        }
        "subscript" => {}
        _ => {
            let mut cursor = target.walk();
            for part in target.named_children(&mut cursor) {
                assign(part, Told::Unknown, place, out);
            }
        }
    }
}

fn declare_parameter(parameter: Node<'_>, scope: &Range<usize>, out: &mut Collector<'_>) {
    let field = |name| parameter.child_by_field_name(name);
    match parameter.kind() {
        "identifier" => out.variable(parameter, Told::Unknown, scope),
        "typed_parameter" => {
            let Some(name) = parameter.named_child(0) else {
                return;
            };
            if name.kind() == "identifier" {
                let told = out.told(field("type"), None);
                out.variable(name, told, scope);
            } else {
                declare_parameter(name, scope, out);
            }
        }
        "default_parameter" | "typed_default_parameter" => {
            if let Some(name) = field("name") {
                let told = match field("type") {
                    Some(written) => out.written(written),
                    // Its default is one value of many.
                    None => Told::Unknown,
                };
                out.variable(name, told, scope);
            }
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => {
            if let Some(name) = parameter.named_child(0) {
                out.variable(name, Told::Written(CONTAINER.to_string()), scope);
            }
        }
        _ => {}
    }
}

/// `if isinstance(x, Repo):`: `x` is a `Repo` in the branch, or in the rest
/// of the condition.
fn instance_check(node: Node<'_>, place: &Place, out: &mut Collector<'_>) {
    let field = |name| node.child_by_field_name(name);
    let (check, scope) = match node.kind() {
        "if_statement" => (
            field("condition"),
            field("consequence").map(|branch| branch.byte_range()),
        ),
        "boolean_operator" if child_of_kind(node, &["and"]).is_some() => (
            field("left"),
            field("right").map(|right| right.byte_range()),
        ),
        // `a if check else b`
        "conditional_expression" => (
            node.named_child(1),
            node.named_child(0).map(|value| value.byte_range()),
        ),
        "assert_statement" => (
            node.named_child(0),
            Some(node.end_byte()..place.function.end),
        ),
        _ => return,
    };
    let (Some(check), Some(scope)) = (check, scope) else {
        return;
    };
    let is_check = check.kind() == "call"
        && check
            .child_by_field_name("function")
            .is_some_and(|function| out.text(function) == "isinstance");
    let Some(arguments) = check.child_by_field_name("arguments").filter(|_| is_check) else {
        return;
    };
    if let (Some(name), Some(class)) = (arguments.named_child(0), arguments.named_child(1))
        && name.kind() == "identifier"
        && matches!(class.kind(), "identifier" | "attribute")
    {
        let told = out.written(class);
        out.variable(name, told, &scope);
    }
}
