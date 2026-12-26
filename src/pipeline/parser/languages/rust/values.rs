//! The types the expressions of a function have, as far as its file writes
//! them: what a function of the file returns, the fields of its types, and the
//! items of the containers these are (issue #238).
//!
//! `for node in tree() { node.kind(); }` calls the `kind` of what `tree`, of
//! the same file, returns the items of. A type is the node writing it, read
//! where it is written ([`super::receivers`]).

use std::collections::HashMap;

use tree_sitter::Node;

use super::impls::named_type_path;
use super::items::Items;
use super::receivers::{SelfOf, Variables, is_pointer};
use crate::pipeline::parser::utils::node_text;

/// The type of a value: a node of the file writing it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Typed<'t> {
    pub(super) written: Node<'t>,
    /// The scope it is written in.
    pub(super) scope: usize,
    pub(super) self_type: Option<SelfOf<'t>>,
    /// Whether the value holds one of that type, or several: the `Option` of
    /// `items.first()`.
    pub(super) is_held: bool,
}

/// What the functions of a file return and the types of the fields it
/// declares, by the path of the function, or of the type and the field, as
/// [`super::names`] writes them.
#[derive(Debug, Default)]
pub(super) struct Written<'t> {
    returned: HashMap<String, Typed<'t>>,
    fields: HashMap<String, Typed<'t>>,
}

/// The types holding values of their first argument.
const HOLDERS: &[&str] = &[
    "BTreeSet",
    "BinaryHeap",
    "HashSet",
    "IndexSet",
    "IntoIter",
    "Iter",
    "Option",
    "Peekable",
    "Result",
    "Vec",
    "VecDeque",
];

/// Those holding values of their second argument, by the first.
const MAPS: &[&str] = &["BTreeMap", "HashMap", "IndexMap"];

/// The methods of a holder giving one of the same items.
const SAME_ITEMS: &[&str] = &[
    "as_mut",
    "as_ref",
    "as_slice",
    "by_ref",
    "chain",
    "clone",
    "cloned",
    "copied",
    "cycle",
    "drain",
    "filter",
    "fuse",
    "inspect",
    "into_iter",
    "iter",
    "iter_mut",
    "or",
    "or_else",
    "peekable",
    "rev",
    "skip",
    "skip_while",
    "step_by",
    "take",
    "take_while",
    "to_vec",
];

/// The methods of a holder giving one item, if it has one.
const MAYBE_ITEM: &[&str] = &[
    "back",
    "find",
    "first",
    "first_mut",
    "front",
    "get",
    "get_mut",
    "last",
    "last_mut",
    "max",
    "max_by_key",
    "min",
    "min_by_key",
    "next",
    "next_back",
    "nth",
    "peek",
    "pop",
    "pop_back",
    "pop_front",
];

/// The methods of a holder giving an item.
const ITEM: &[&str] = &[
    "expect",
    "swap_remove",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// The methods of a holder calling a closure on each item.
const ON_ITEM: &[&str] = &[
    "all",
    "and_then",
    "any",
    "filter",
    "filter_map",
    "find",
    "find_map",
    "flat_map",
    "for_each",
    "inspect",
    "is_none_or",
    "is_ok_and",
    "is_some_and",
    "map",
    "map_or",
    "map_or_else",
    "map_while",
    "max_by_key",
    "min_by_key",
    "partition",
    "position",
    "retain",
    "skip_while",
    "sort_by_key",
    "sort_unstable_by_key",
    "take_while",
];

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name)
}

/// The type parameters `node` declares, by name.
fn parameters_of(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(parameters) = field(node, "type_parameters") else {
        return Vec::new();
    };
    let mut cursor = parameters.walk();
    let named = parameters.named_children(&mut cursor);
    named
        .filter_map(|parameter| field(parameter, "name"))
        .map(|name| node_text(name, source))
        .collect()
}

/// Whether `written` names one of `names`: it is then another type for each
/// value.
fn names_any(written: Node<'_>, names: &[String], source: &[u8]) -> bool {
    if names.is_empty() {
        return false;
    }
    let mut pending = vec![written];
    while let Some(node) = pending.pop() {
        if node.kind() == "type_identifier" && names.contains(&node_text(node, source)) {
            return true;
        }
        pending.extend(node.named_children(&mut node.walk()));
    }
    false
}

/// The fields of the struct `node`, with their types.
fn fields_of<'t>(node: Node<'t>, source: &[u8]) -> Vec<(String, Node<'t>)> {
    let Some(body) = field(node, "body").filter(|body| body.kind() == "field_declaration_list")
    else {
        return Vec::new();
    };
    let mut cursor = body.walk();
    let declared = body.named_children(&mut cursor);
    declared
        .filter_map(|declared| Some((field(declared, "name")?, field(declared, "type")?)))
        .map(|(name, written)| (node_text(name, source), written))
        .collect()
}

/// An item to read, with the type parameters around it and what `Self` is
/// there.
struct Around<'t> {
    node: Node<'t>,
    parameters: Vec<String>,
    self_type: Option<SelfOf<'t>>,
}

impl<'t> Written<'t> {
    pub(super) fn of(root: Node<'t>, source: &[u8], items: &Items) -> Self {
        let mut written = Self::default();
        let mut pending = vec![Around {
            node: root,
            parameters: Vec::new(),
            self_type: None,
        }];
        while let Some(around) = pending.pop() {
            let node = around.node;
            let (mut parameters, mut self_type) = (around.parameters, around.self_type);
            let entered = items.entered(node.start_byte());
            let item = entered.item.map(|item| &items.declared[item]);
            let block = entered.block.map(|block| &items.blocks[block]);
            if item.is_none_or(|item| item.block.is_none()) {
                parameters = parameters_of(node, source);
                self_type = None;
            } else {
                parameters.extend(parameters_of(node, source));
            }
            if node.kind() == "impl_item" {
                self_type = field(node, "type")
                    .zip(block)
                    .map(|(written, block)| SelfOf {
                        written,
                        scope: block.scope,
                    });
            }
            if let Some(item) = item {
                let path = items.written(&items.path_of(item));
                let typed = |written: Node<'t>| Typed {
                    written,
                    scope: item.scope,
                    self_type,
                    is_held: false,
                };
                let is_told = |written: &Node<'t>| !names_any(*written, &parameters, source);
                if node.kind() == "function_item" {
                    let returned = field(node, "return_type").filter(is_told);
                    if let Some(returned) = returned {
                        let returned = typed(returned);
                        written.returned.entry(path).or_insert(returned);
                    }
                } else if node.kind() == "struct_item" {
                    let fields = fields_of(node, source).into_iter();
                    for (name, declared) in fields.filter(|(_, declared)| is_told(declared)) {
                        let field = format!("{path}::{name}");
                        written.fields.entry(field).or_insert(typed(declared));
                    }
                }
            }
            let holds_items = matches!(
                node.kind(),
                "source_file" | "mod_item" | "impl_item" | "trait_item" | "function_item"
            );
            let body = match node.kind() {
                "source_file" => Some(node),
                _ => field(node, "body").filter(|_| holds_items),
            };
            if let Some(body) = body {
                let mut cursor = body.walk();
                pending.extend(body.named_children(&mut cursor).map(|node| Around {
                    node,
                    parameters: parameters.clone(),
                    self_type,
                }));
            }
        }
        written
    }
}

impl<'t> Typed<'t> {
    fn of_node(self, written: Node<'t>) -> Self {
        Self { written, ..self }
    }

    fn held(self) -> Self {
        Self {
            is_held: true,
            ..self
        }
    }

    /// The name of the type and its arguments, lifetimes aside, behind the
    /// references and the pointers of the std.
    fn holder(self, source: &[u8]) -> Option<(String, Vec<Node<'t>>)> {
        let mut written = self.written;
        loop {
            match written.kind() {
                "reference_type" => written = field(written, "type")?,
                "generic_type" => {
                    let name = named_type_path(written, source)?.pop()?;
                    let arguments = field(written, "type_arguments")?;
                    let mut cursor = arguments.walk();
                    let arguments: Vec<Node<'t>> = arguments
                        .named_children(&mut cursor)
                        .filter(|argument| argument.kind() != "lifetime")
                        .collect();
                    if !is_pointer(&name) {
                        return Some((name, arguments));
                    }
                    written = *arguments.first()?;
                }
                _ => return Some((String::new(), vec![written])),
            }
        }
    }

    /// The type of the values this one holds: `T` for a `Vec<T>`, a `[T]`,
    /// an `Option<T>` or an `impl Iterator<Item = T>`.
    fn item(self, source: &[u8]) -> Option<Self> {
        if self.is_held {
            return Some(Self {
                is_held: false,
                ..self
            });
        }
        let (name, arguments) = self.holder(source)?;
        let first = *arguments.first()?;
        if HOLDERS.contains(&name.as_str()) {
            return Some(self.of_node(first));
        }
        match first.kind() {
            _ if !name.is_empty() => None,
            "array_type" => field(first, "element").map(|item| self.of_node(item)),
            "abstract_type" | "dynamic_type" | "bounded_type" => {
                item_bound(first, source).map(|item| self.of_node(item))
            }
            _ => None,
        }
    }

    /// The types of the keys and of the values of a map.
    fn entries(self, source: &[u8]) -> Option<(Self, Self)> {
        let (name, arguments) = self.holder(source).filter(|_| !self.is_held)?;
        match arguments.as_slice() {
            [key, value, ..] if MAPS.contains(&name.as_str()) => {
                Some((self.of_node(*key), self.of_node(*value)))
            }
            _ => None,
        }
    }
}

/// `T` in `impl Iterator<Item = T> + 'a`.
fn item_bound<'t>(bounds: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let mut pending = vec![bounds];
    while let Some(node) = pending.pop() {
        match node.kind() {
            "type_binding" if node_text(field(node, "name")?, source) == "Item" => {
                return field(node, "type");
            }
            "abstract_type" | "dynamic_type" | "bounded_type" | "type_arguments" => {
                pending.extend(node.named_children(&mut node.walk()));
            }
            "generic_type" => pending.extend(field(node, "type_arguments")),
            _ => {}
        }
    }
    None
}

/// The value and the method of the call `value.method(…)`.
fn method_called<'t>(call: Node<'t>, source: &[u8]) -> Option<(Node<'t>, String)> {
    let mut function = field(call, "function").filter(|_| call.kind() == "call_expression")?;
    if function.kind() == "generic_function" {
        function = field(function, "function")?;
    }
    let method = field(function, "field").filter(|_| function.kind() == "field_expression")?;
    Some((field(function, "value")?, node_text(method, source)))
}

/// What a pattern matches.
#[derive(Debug, Clone, Copy)]
pub(super) enum Matched<'t> {
    One(Typed<'t>),
    /// A pair, the first of which may be of no type of the file.
    Pair(Option<Typed<'t>>, Typed<'t>),
}

impl<'t> Matched<'t> {
    fn first(self) -> Option<Typed<'t>> {
        match self {
            Self::One(typed) => Some(typed),
            Self::Pair(..) => None,
        }
    }
}

impl<'t> Variables<'_, 't> {
    /// The type of `value`, `None` for one the file does not tell.
    pub(super) fn type_of(&self, value: Node<'t>) -> Option<Typed<'t>> {
        let source = self.source;
        match value.kind() {
            "identifier" => self.type_of_variable(&node_text(value, source)),
            "self" => self.type_of_variable("self"),
            "parenthesized_expression" | "await_expression" => self.type_of(value.named_child(0)?),
            "reference_expression" => self.type_of(field(value, "value")?),
            "unary_expression" if value.child(0)?.kind() == "*" => {
                self.type_of(value.named_child(0)?)
            }
            "try_expression" => self.type_of(value.named_child(0)?)?.item(source),
            "index_expression" => {
                let held = self.type_of(value.named_child(0)?)?;
                if value.named_child(1)?.kind() == "range_expression" {
                    return Some(held);
                }
                let of_map = || held.entries(source).map(|(_, value)| value);
                held.item(source).or_else(of_map)
            }
            "field_expression" => {
                let name = node_text(field(value, "field")?, source);
                let owners = self.types_of_owner(field(value, "value")?)?;
                let fields = &self.written.fields;
                owners
                    .iter()
                    .find_map(|owner| fields.get(&format!("{owner}::{name}")).copied())
            }
            "call_expression" => match method_called(value, source) {
                Some((receiver, method)) => self.type_of_method(receiver, &method),
                None => self.type_of_function(value),
            },
            _ => None,
        }
    }

    /// The paths of the types a value has the fields and the methods of.
    fn types_of_owner(&self, value: Node<'t>) -> Option<Vec<String>> {
        match self.type_of(value) {
            Some(typed) if typed.is_held => None,
            Some(typed) => self.types_of_typed(&typed, ""),
            None => self.types_of_expression(value),
        }
    }

    fn type_of_method(&self, receiver: Node<'t>, method: &str) -> Option<Typed<'t>> {
        let source = self.source;
        let typed = self.type_of(receiver);
        let owners = match typed {
            Some(typed) if typed.is_held => None,
            Some(typed) => self.types_of_typed(&typed, ""),
            None => self.types_of_expression(receiver),
        };
        let returned = &self.written.returned;
        let of_file = owners.iter().flatten();
        let of_file = of_file
            .filter_map(|owner| returned.get(&format!("{owner}::{method}")))
            .next();
        if let Some(returned) = of_file {
            return Some(*returned);
        }
        let typed = typed?;
        if let Some((key, value)) = typed.entries(source) {
            return match method {
                "get" | "get_mut" | "remove" | "values" | "values_mut" | "into_values" => {
                    Some(value.held())
                }
                "keys" | "into_keys" => Some(key.held()),
                "iter" | "iter_mut" | "into_iter" | "drain" | "clone" => Some(typed),
                _ => None,
            };
        }
        if method == "clone" {
            return Some(typed);
        }
        let item = typed.item(source)?;
        if SAME_ITEMS.contains(&method) {
            Some(typed)
        } else if MAYBE_ITEM.contains(&method) {
            Some(item.held())
        } else {
            ITEM.contains(&method).then_some(item)
        }
    }

    fn type_of_function(&self, call: Node<'t>) -> Option<Typed<'t>> {
        let mut function = field(call, "function")?;
        if function.kind() == "generic_function" {
            function = field(function, "function")?;
        }
        if !matches!(function.kind(), "identifier" | "scoped_identifier") {
            return None;
        }
        let path = named_type_path(function, self.source)?;
        let returned = &self.written.returned;
        match path.split_last()? {
            (name, []) if self.holds_closure(name) => None,
            (name, [owner]) if owner == "Self" => {
                let owner = self.self_type()?;
                returned.get(&format!("{owner}::{name}")).copied()
            }
            _ => {
                let path = self.items.function_named(&path, self.scope)?;
                returned.get(&path).copied()
            }
        }
    }

    /// What a pattern binding the items of `value` matches: the entries of a
    /// map, and the numbered items of `value.enumerate()`.
    pub(super) fn items_of(&self, value: Node<'t>) -> Option<Matched<'t>> {
        let source = self.source;
        if let Some((counted, method)) = method_called(value, source)
            && method == "enumerate"
        {
            let item = self.items_of(counted)?.first()?;
            return Some(Matched::Pair(None, item));
        }
        let typed = self.type_of(value)?;
        if let Some((key, value)) = typed.entries(source) {
            return Some(Matched::Pair(Some(key), value));
        }
        typed.item(source).map(Matched::One)
    }

    /// What the first parameter of `closure` matches, when it is given to a
    /// method calling it on the items of a value: `items.iter().map(|it| …)`.
    pub(super) fn given_to(&self, closure: Node<'t>) -> Option<Matched<'t>> {
        let arguments = closure.parent().filter(|node| node.kind() == "arguments")?;
        let (value, method) = method_called(arguments.parent()?, self.source)?;
        ON_ITEM
            .contains(&method.as_str())
            .then(|| self.items_of(value))?
    }

    /// The value the patterns of a match arm are tried on, `pattern` being
    /// that of one.
    pub(super) fn matched_by(pattern: Node<'t>) -> Option<Node<'t>> {
        let around = std::iter::successors(pattern.parent(), Node::parent);
        let matching = around
            .take_while(|node| {
                matches!(
                    node.kind(),
                    "match_arm" | "match_block" | "match_expression"
                )
            })
            .find(|node| node.kind() == "match_expression")?;
        field(matching, "value")
    }

    /// What each part of `pattern` binding names matches, `matched` being what
    /// the whole does. A part of it no type is told of is left out.
    pub(super) fn parts_of(
        &self,
        pattern: Node<'t>,
        matched: Matched<'t>,
    ) -> Vec<(Node<'t>, Typed<'t>)> {
        let source = self.source;
        let mut parts = Vec::new();
        let mut pending = vec![(pattern, matched)];
        while let Some((pattern, matched)) = pending.pop() {
            let mut cursor = pattern.walk();
            let mut inner = pattern.named_children(&mut cursor);
            match (pattern.kind(), matched) {
                ("identifier" | "self", Matched::One(typed)) => parts.push((pattern, typed)),
                ("mut_pattern" | "ref_pattern" | "reference_pattern", _) => {
                    let last = inner.last();
                    pending.extend(last.map(|inner| (inner, matched)));
                }
                ("tuple_struct_pattern", Matched::One(typed)) => {
                    let name = field(pattern, "type").map(|name| node_text(name, source));
                    if matches!(name.as_deref(), Some("Some" | "Ok"))
                        && let (Some(inner), Some(item)) = (inner.nth(1), typed.item(source))
                    {
                        pending.push((inner, Matched::One(item)));
                    }
                }
                ("tuple_pattern", Matched::Pair(first, second)) => {
                    let first = inner.next().zip(first);
                    let second = inner.next().map(|inner| (inner, second));
                    let both = first.into_iter().chain(second);
                    pending.extend(both.map(|(inner, typed)| (inner, Matched::One(typed))));
                }
                ("tuple_pattern", Matched::One(typed)) if typed.written.kind() == "tuple_type" => {
                    let mut cursor = typed.written.walk();
                    let types = typed.written.named_children(&mut cursor);
                    pending.extend(
                        inner
                            .zip(types)
                            .map(|(inner, written)| (inner, Matched::One(typed.of_node(written)))),
                    );
                }
                _ => {}
            }
        }
        parts
    }
}
