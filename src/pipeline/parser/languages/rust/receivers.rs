//! The types variables are declared with, for the calls made on them.
//!
//! `pcm.len()` calls the `len` of the type `pcm` is declared with, whatever
//! other types declare one and whatever the variable is called (issue #206).
//! [`Variables`] follows the walk that collects the calls: it holds what is in
//! scope at the node visited, innermost last.
//!
//! A declaration that writes no type (a closure parameter, a loop variable, a
//! pattern, `let x = f()`) has the type the rest of the file tells
//! ([`super::values`]). It hides the outer ones all the same: a call on one
//! nothing tells the type of is left with the name of its variable.

use std::collections::HashMap;

use super::calls::Token;
use super::impls::{named_type_path, peeled};
use super::items::{FILE, Items};
use super::names::{is_type_name, without_variant};
use super::uses::{GLOB, segments};
use super::values::{Matched, Typed, Written};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// The types whose methods are those of what they point to.
const POINTERS: &[&str] = &[
    "Arc",
    "Box",
    "Cow",
    "Lazy",
    "LazyCell",
    "LazyLock",
    "ManuallyDrop",
    "MappedMutexGuard",
    "MutexGuard",
    "OwnedMutexGuard",
    "OwnedRwLockReadGuard",
    "OwnedRwLockWriteGuard",
    "Pin",
    "Rc",
    "Ref",
    "RefMut",
    "RwLockReadGuard",
    "RwLockWriteGuard",
];

/// The pointers whose `clone` is their own: it copies the pointer.
const SHARED_POINTERS: &[&str] = &["Arc", "Rc"];

/// Where a declaration tells the type of its variable.
#[derive(Debug, Clone, Copy)]
enum Declared<'t> {
    Type(Typed<'t>),
    /// `&self`.
    SelfType,
    /// The value of a `let` without a type.
    Value(Node<'t>),
    Untold,
    /// In a macro body, what may be a variable or a word of the macro's own
    /// syntax.
    Doubtful,
}

#[derive(Debug)]
struct Variable<'t> {
    name: String,
    declared: Declared<'t>,
    /// A `const` or `static`, which the functions nested below it see too.
    is_item: bool,
    /// The scope it is declared in.
    scope: usize,
}

/// A type parameter with one of the places bounding it.
#[derive(Debug)]
struct TypeParameter<'t> {
    name: String,
    bounds: Option<Node<'t>>,
    scope: usize,
}

/// What `Self` stands for: the type of an `impl` block, or a trait by its
/// name.
#[derive(Debug, Clone, Copy)]
pub(super) struct SelfOf<'t> {
    pub(super) written: Node<'t>,
    pub(super) scope: usize,
}

/// What is in scope at a node, to go back to once it is left.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mark<'t> {
    variables: usize,
    type_parameters: usize,
    generics: usize,
    function: usize,
    module: usize,
    self_type: Option<SelfOf<'t>>,
    scope: usize,
}

/// The variables in scope at the node a walk visits.
#[derive(Debug)]
pub(super) struct Variables<'a, 't> {
    pub(super) source: &'a [u8],
    pub(super) items: &'a Items,
    pub(super) written: Written<'t>,
    /// The scope of `items` the node is in.
    pub(super) scope: usize,
    declared: Vec<Variable<'t>>,
    /// The places in `declared` of each name.
    by_name: HashMap<String, Vec<usize>>,
    type_parameters: Vec<TypeParameter<'t>>,
    /// The place in `type_parameters` those of the innermost item start at:
    /// one written in a function sees none of its.
    generics: usize,
    /// The place in `declared` the innermost function starts at: it sees the
    /// items declared before it, not the variables.
    function: usize,
    /// The place the innermost module starts at: it sees nothing before it.
    module: usize,
    self_type: Option<SelfOf<'t>>,
}

impl<'a, 't> Variables<'a, 't> {
    pub(super) fn new(root: Node<'t>, source: &'a [u8], items: &'a Items) -> Self {
        Self {
            source,
            items,
            written: Written::of(root, source, items),
            scope: FILE,
            declared: Vec::new(),
            by_name: HashMap::new(),
            type_parameters: Vec::new(),
            generics: 0,
            function: 0,
            module: 0,
            self_type: None,
        }
    }

    pub(super) fn mark(&self) -> Mark<'t> {
        Mark {
            variables: self.declared.len(),
            type_parameters: self.type_parameters.len(),
            generics: self.generics,
            function: self.function,
            module: self.module,
            self_type: self.self_type,
            scope: self.scope,
        }
    }

    pub(super) fn leave(&mut self, mark: Mark<'t>) {
        for variable in self.declared.drain(mark.variables..) {
            if let Some(places) = self.by_name.get_mut(&variable.name) {
                places.pop();
            }
        }
        self.type_parameters.truncate(mark.type_parameters);
        self.generics = mark.generics;
        self.function = mark.function;
        self.module = mark.module;
        self.self_type = mark.self_type;
        self.scope = mark.scope;
    }

    /// Whether what is declared under a node of that kind ends with it.
    pub(super) fn is_scope(kind: &str) -> bool {
        matches!(
            kind,
            "source_file"
                | "mod_item"
                | "impl_item"
                | "trait_item"
                | "struct_item"
                | "enum_item"
                | "union_item"
                | "type_item"
                | "associated_type"
                | "function_item"
                | "function_signature_item"
                | "closure_expression"
                | "block"
                | "if_expression"
                | "while_expression"
                | "for_expression"
                | "match_arm"
                | "token_tree"
                | "token_repetition"
        )
    }

    /// Enter `node`: what it declares for the whole of its content.
    pub(super) fn enter(&mut self, node: Node<'t>) {
        match node.kind() {
            "mod_item" => {
                self.module = self.declared.len();
                self.function = self.declared.len();
                self.generics = self.type_parameters.len();
                self.self_type = None;
            }
            "impl_item" => self.enter_block(node, "type"),
            "trait_item" => self.enter_block(node, "name"),
            "function_item" | "function_signature_item" => {
                let item = self.items.entered(node.start_byte()).item;
                if item.is_some_and(|item| self.items.declared[item].block.is_none()) {
                    self.generics = self.type_parameters.len();
                }
                self.function = self.declared.len();
                self.declare_type_parameters(node);
                self.declare_parameters(node);
            }
            "struct_item" | "enum_item" | "union_item" => {
                self.generics = self.type_parameters.len();
                self.declare_type_parameters(node);
            }
            "type_item" | "associated_type" => self.declare_type_parameters(node),
            "closure_expression" => self.declare_parameters(node),
            // Its items are visible before the line they are written on.
            "source_file" | "block" => self.declare_items(node),
            "declaration_list" if self.self_type.is_none() => self.declare_items(node),
            _ => {}
        }
    }

    /// Enter the block `node`, whose `Self` is what its `field` writes.
    fn enter_block(&mut self, node: Node<'t>, field: &str) {
        let written = node.child_by_field_name(field);
        self.self_type = written.map(|written| SelfOf {
            written,
            scope: self.scope,
        });
        self.generics = self.type_parameters.len();
        self.declare_type_parameters(node);
    }

    /// Declare what `child` of `parent`, just visited, binds for what follows
    /// it: a `let`, the pattern of a match arm before its guard, and that of
    /// a `for` once its iterator is read.
    pub(super) fn declare_after(&mut self, parent: Node<'t>, child: Node<'t>) {
        let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
        let matched_value = |node| self.type_of(node).map(Matched::One);
        let (pattern, declared, matched) = match (parent.kind(), child.kind()) {
            (_, "let_declaration") => {
                let value = field(child, "value");
                let written = field(child, "type").filter(|written| is_told(*written, self.source));
                let declared = match (written, value) {
                    (Some(written), _) => Some(Declared::Type(self.typed(written))),
                    (None, Some(value)) => {
                        let types = self.reading("", self.scope).types_of_value(value);
                        types.map(|_| Declared::Value(value))
                    }
                    (None, None) => None,
                };
                let matched = match written {
                    Some(written) => Some(Matched::One(self.typed(written))),
                    None => value.and_then(matched_value),
                };
                (field(child, "pattern"), declared, matched)
            }
            (_, "let_condition") => {
                let value = field(child, "value");
                (field(child, "pattern"), None, value.and_then(matched_value))
            }
            ("match_pattern", _) if parent.child(0) == Some(child) => {
                let value = Self::matched_by(parent);
                (Some(child), None, value.and_then(matched_value))
            }
            ("for_expression", _) if field(parent, "value") == Some(child) => {
                (field(parent, "pattern"), None, self.items_of(child))
            }
            _ => return,
        };
        if let Some(pattern) = pattern {
            match (declared, matched) {
                (Some(declared), _) if is_name(pattern) => self.declare_pattern(pattern, declared),
                (_, matched) => self.declare_matched(pattern, matched),
            }
        }
    }

    /// Declare the names `pattern` binds, each with the type `matched`, what
    /// the pattern matches, tells of it.
    fn declare_matched(&mut self, pattern: Node<'t>, matched: Option<Matched<'t>>) {
        self.declare_names(pattern, Declared::Untold);
        let parts = matched.map(|matched| self.parts_of(pattern, matched));
        for (part, typed) in parts.into_iter().flatten() {
            let name = self.text(part);
            let place = self.by_name.get(&name).and_then(|places| places.last());
            if let Some(place) = place {
                self.declared[*place].declared = Declared::Type(typed);
            }
        }
    }

    /// The type `written` where the walk is.
    fn typed(&self, written: Node<'t>) -> Typed<'t> {
        Typed {
            written,
            scope: self.scope,
            self_type: self.self_type,
            is_held: false,
        }
    }

    /// Declare what the token `token` of a macro body starts a declaration
    /// of. No pattern is parsed there, so this only tells which names no
    /// longer are the variables around the macro: `let x`, `x in`, `x =>`,
    /// `|x, (y, z)|`, `Some(x) =`, `Some(x) =>`, `x = future =>`. In
    /// `info!(total = total.len())`, `total` names an argument.
    pub(super) fn declare_in_macro(&mut self, token: Token<'_, 't>) {
        let source = self.source;
        let binds = || {
            token
                .next()
                .is_some_and(|next| matches!(next.kind(), "=" | "=>") || next.text(source) == "in")
        };
        match token.kind() {
            "identifier" if names_argument(token) => {}
            "identifier" | "token_tree" if binds() => {
                self.declare_names(token.node(), Declared::Doubtful);
            }
            "let" => {
                let named = token
                    .next()
                    .and_then(|next| match next.kind() {
                        "mutable_specifier" => next.next(),
                        _ => Some(next),
                    })
                    .filter(|name| name.kind() == "identifier");
                if let Some(name) = named {
                    self.declare_pattern(name.node(), Declared::Untold);
                }
            }
            "|" => {
                let mut parameter = token.next();
                let mut parameters = Vec::new();
                while let Some(token) = parameter {
                    match token.kind() {
                        "|" => {
                            for node in parameters {
                                self.declare_pattern(node, Declared::Untold);
                            }
                            break;
                        }
                        "identifier" | "token_tree" => parameters.push(token.node()),
                        "," | "&" | "_" | ":" | "mutable_specifier" => {}
                        _ => break,
                    }
                    parameter = token.next();
                }
            }
            _ => {}
        }
    }

    /// The innermost declaration of `name` in scope.
    fn in_scope(&self, name: &str) -> Option<&Variable<'t>> {
        self.by_name
            .get(name)?
            .iter()
            .rev()
            .take_while(|place| **place >= self.module)
            .map(|place| (*place, &self.declared[*place]))
            .find(|(place, variable)| *place >= self.function || variable.is_item)
            .map(|(_, variable)| variable)
    }

    /// Whether `name` is a variable in scope: `name()` then calls the closure
    /// it holds, not a function of that name.
    pub(super) fn holds_closure(&self, name: &str) -> bool {
        self.in_scope(name).is_some_and(|variable| {
            !variable.is_item && !matches!(variable.declared, Declared::Doubtful)
        })
    }

    /// The places bounding the type parameter `name`, none when it is no
    /// type parameter in scope.
    fn bounds_of(&self, name: &str) -> impl Iterator<Item = &TypeParameter<'t>> {
        let in_scope = self.type_parameters[self.generics..].iter();
        in_scope.filter(move |parameter| parameter.name == name)
    }

    pub(super) fn is_type_parameter(&self, name: &str) -> bool {
        self.bounds_of(name).next().is_some()
    }

    /// The path of the type `Self` stands for, as [`super::names`] writes it:
    /// that behind a reference (`impl Put for &Sink`), and none for one
    /// without a name.
    pub(super) fn self_type(&self) -> Option<String> {
        let of_block = self.self_type?;
        let written = peeled(of_block.written);
        let path = named_type_path(written, self.source)?;
        let is_named = !(path.len() == 1 && self.is_type_parameter(&path[0]));
        is_named.then(|| self.items.type_named(&path, of_block.scope))
    }

    /// The paths ([`super::names`]) of the types the variable `name` is
    /// declared with, for a call of its `method`: the type itself, or the
    /// bounds of a type parameter, of `impl Trait` or `dyn Trait`; none for a
    /// type without a name. `None` when no declaration in scope writes its
    /// type.
    pub(super) fn types_of(&self, name: &str, method: &str) -> Option<Vec<String>> {
        let variable = self.in_scope(name)?;
        let reading = self.reading(method, variable.scope);
        match variable.declared {
            Declared::Type(typed) => self.types_of_typed(&typed, method),
            Declared::SelfType => reading.self_types(),
            Declared::Value(node) => reading.types_of_value(node),
            Declared::Untold | Declared::Doubtful => None,
        }
    }

    /// The type the variable `name` is declared with, as the file writes it.
    pub(super) fn type_of_variable(&self, name: &str) -> Option<Typed<'t>> {
        match self.in_scope(name)?.declared {
            Declared::Type(typed) => Some(typed),
            Declared::SelfType => {
                let of_block = self.self_type?;
                Some(Typed {
                    written: of_block.written,
                    scope: of_block.scope,
                    self_type: None,
                    is_held: false,
                })
            }
            _ => None,
        }
    }

    /// [`Self::types_of`] for a value of the type `typed`.
    pub(super) fn types_of_typed(&self, typed: &Typed<'t>, method: &str) -> Option<Vec<String>> {
        // An `Option`, an iterator.
        if typed.is_held {
            return Some(Vec::new());
        }
        let reading = Reading {
            self_type: typed.self_type,
            ..self.reading(method, typed.scope)
        };
        reading.types(typed.written)
    }

    /// The types of what the expression `value` builds, or of the variable it
    /// is.
    pub(super) fn types_of_expression(&self, value: Node<'t>) -> Option<Vec<String>> {
        if value.kind() == "identifier" {
            return self.types_of(&self.text(value), "");
        }
        self.reading("", self.scope).types_of_value(value)
    }

    /// The types of what the expression `receiver` builds, as the calls render
    /// it: `Pcm::new()`, `Mode::Load()`. `None` when it is no constructor.
    pub(super) fn types_built_by(&self, receiver: &str, method: &str) -> Option<Vec<String>> {
        let path: Vec<String> = segments(receiver.strip_suffix("()")?).collect();
        // `Settings::from_env().client()` calls `client`, of another type.
        if !path.last().is_some_and(|name| is_plain(name)) {
            return None;
        }
        let owner = built_by(&path)?;
        let is_pointer = owner
            .last()
            .is_some_and(|name| POINTERS.contains(&name.as_str()));
        (!is_pointer).then(|| self.types_named(owner, method))?
    }

    /// The types the path `written` names, for a call of their `method`:
    /// `Self` and the type parameters by what they stand for. `None` for an
    /// associated type (`T::Item`).
    pub(super) fn types_named(&self, written: &[String], method: &str) -> Option<Vec<String>> {
        self.reading(method, self.scope).named_by(written)
    }

    /// What a value of the type `written` is used as: its types, or [`GLOB`]
    /// for that of a type parameter or one this module does not read.
    pub(super) fn stands_for(&self, written: Node<'t>) -> Vec<String> {
        let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
        let mut pointed = written;
        loop {
            let next = match pointed.kind() {
                "reference_type" => field(pointed, "type"),
                "generic_type" if self.is_pointer(pointed) => {
                    field(pointed, "type_arguments").and_then(|arguments| arguments.named_child(0))
                }
                _ => None,
            };
            let Some(next) = next else {
                break;
            };
            pointed = next;
        }
        let is_parameter =
            pointed.kind() == "type_identifier" && self.is_type_parameter(&self.text(pointed));
        self.types_written(written, "")
            .filter(|_| !is_parameter)
            .unwrap_or_else(|| vec![GLOB.to_string()])
    }

    /// Whether the generic type `written` is a pointer of the std.
    fn is_pointer(&self, written: Node<'t>) -> bool {
        named_type_path(written, self.source)
            .and_then(|path| path.last().map(|name| is_pointer(name)))
            .unwrap_or_default()
    }

    /// The traits of the `bounds` of a trait or of a type parameter.
    pub(super) fn bounds_written(&self, bounds: Node<'t>) -> Vec<String> {
        let mut found = Vec::new();
        self.reading("", self.scope)
            .collect_bounds(bounds, self.scope, &mut found);
        found
    }

    /// The types the node `written` names, as [`Variables::types_named`].
    pub(super) fn types_written(&self, written: Node<'t>, method: &str) -> Option<Vec<String>> {
        self.reading(method, self.scope).types(written)
    }

    fn reading<'v>(&'v self, method: &'v str, scope: usize) -> Reading<'v, 'a, 't> {
        Reading {
            variables: self,
            method,
            scope,
            self_type: self.self_type,
        }
    }

    fn push(&mut self, name: String, declared: Declared<'t>, is_item: bool) {
        self.by_name
            .entry(name.clone())
            .or_default()
            .push(self.declared.len());
        self.declared.push(Variable {
            name,
            declared,
            is_item,
            scope: self.scope,
        });
    }

    fn text(&self, node: Node<'t>) -> String {
        node_text(node, self.source)
    }

    fn declare_items(&mut self, scope: Node<'t>) {
        for item in scope.named_children(&mut scope.walk()) {
            if matches!(item.kind(), "const_item" | "static_item")
                && let (Some(name), Some(written)) = (
                    item.child_by_field_name("name"),
                    item.child_by_field_name("type"),
                )
            {
                self.push(self.text(name), Declared::Type(self.typed(written)), true);
            }
        }
    }

    /// The parameters of a function or a closure.
    fn declare_parameters(&mut self, node: Node<'t>) {
        let Some(parameters) = node.child_by_field_name("parameters") else {
            return;
        };
        let mut given = self.given_to(node);
        for parameter in parameters.named_children(&mut parameters.walk()) {
            if parameter.kind() == "self_parameter" {
                self.push("self".to_string(), Declared::SelfType, false);
            } else if parameter.kind() != "parameter" {
                self.declare_matched(parameter, given.take());
            } else if let Some(pattern) = parameter.child_by_field_name("pattern") {
                let written = parameter
                    .child_by_field_name("type")
                    .map(|written| self.typed(written));
                match written {
                    Some(typed) if is_name(pattern) => {
                        self.declare_pattern(pattern, Declared::Type(typed));
                    }
                    typed => self.declare_matched(pattern, typed.map(Matched::One)),
                }
            }
        }
    }

    /// The names `pattern` binds. `declared` tells the type of the whole of
    /// it, so not that of the names within one (`(a, b)`, `Some(x)`).
    fn declare_pattern(&mut self, pattern: Node<'t>, declared: Declared<'t>) {
        let is_name = is_name(pattern);
        self.declare_names(pattern, if is_name { declared } else { Declared::Untold });
    }

    /// Declare every name `pattern` binds.
    fn declare_names(&mut self, pattern: Node<'t>, declared: Declared<'t>) {
        let mut names = Vec::new();
        let mut stack = vec![pattern];
        while let Some(node) = stack.pop() {
            match node.kind() {
                // The last ones in a macro body ([`Token::kind`]).
                "identifier"
                | "shorthand_field_identifier"
                | "self"
                | "default"
                | "gen"
                | "union" => {
                    names.push(self.text(node));
                }
                // `Mode::Fast`, the `ring::Ring` of `ring::Ring { n }` and the
                // `Some` of `Some(x)`: what is matched.
                "scoped_identifier" | "scoped_type_identifier" => {}
                kind => {
                    let matched = node
                        .child_by_field_name("type")
                        .filter(|_| kind == "tuple_struct_pattern");
                    let mut cursor = node.walk();
                    stack.extend(
                        node.named_children(&mut cursor)
                            .filter(|child| Some(*child) != matched),
                    );
                }
            }
        }
        for name in names {
            self.push(name, declared, false);
        }
    }

    /// The type parameters of `node` and the bounds its `where` clause adds
    /// to them or to those of the block around it.
    fn declare_type_parameters(&mut self, node: Node<'t>) {
        let scope = self.scope;
        let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
        if let Some(parameters) = field(node, "type_parameters") {
            for parameter in parameters.named_children(&mut parameters.walk()) {
                if parameter.kind() == "type_parameter"
                    && let Some(name) = field(parameter, "name")
                {
                    self.type_parameters.push(TypeParameter {
                        name: self.text(name),
                        bounds: field(parameter, "bounds"),
                        scope,
                    });
                }
            }
        }
        for clause in node.named_children(&mut node.walk()) {
            if clause.kind() != "where_clause" {
                continue;
            }
            for predicate in clause.named_children(&mut clause.walk()) {
                // `where Vec<T>: X` declares no parameter, and one that names
                // a type (`where Disk: Store`) says nothing of its own.
                let bounded = field(predicate, "left")
                    .filter(|left| left.kind() == "type_identifier")
                    .map(|left| self.text(left))
                    .filter(|name| self.is_type_parameter(name));
                if let Some(name) = bounded {
                    self.type_parameters.push(TypeParameter {
                        name,
                        bounds: field(predicate, "bounds"),
                        scope,
                    });
                }
            }
        }
    }
}

/// Whether `pattern` is a name, `self` included (`self: Arc<Self>`).
fn is_name(pattern: Node<'_>) -> bool {
    matches!(pattern.kind(), "identifier" | "self")
}

/// Whether the type `written` is none left to the compiler: `_`, `Vec<_>`.
fn is_told(written: Node<'_>, source: &[u8]) -> bool {
    node_text(written, source) != "_"
}

/// Whether `name` is that of a type whose methods are those of what it points
/// to.
pub(super) fn is_pointer(name: &str) -> bool {
    POINTERS.contains(&name)
}

/// Reads the type of a variable for a call of its `method`.
struct Reading<'v, 'a, 't> {
    variables: &'v Variables<'a, 't>,
    method: &'v str,
    /// The scope the type is written in.
    scope: usize,
    self_type: Option<SelfOf<'t>>,
}

impl<'t> Reading<'_, '_, 't> {
    fn text(&self, node: Node<'t>) -> String {
        self.variables.text(node)
    }

    fn path(&self, written: Node<'t>) -> Option<Vec<String>> {
        named_type_path(written, self.variables.source)
    }

    /// The types `Self` stands for.
    fn self_types(&self) -> Option<Vec<String>> {
        let of_block = self.self_type?;
        // The header of a block does not name `Self`.
        let reading = Reading {
            scope: of_block.scope,
            self_type: None,
            ..*self
        };
        reading.types(of_block.written)
    }

    /// The types `written` names, `None` for one this module does not read
    /// (`_`, `T::Item`, a macro).
    fn types(&self, written: Node<'t>) -> Option<Vec<String>> {
        match written.kind() {
            "reference_type" => self.types(written.child_by_field_name("type")?),
            "primitive_type" => Some(vec![self.text(written)]),
            "type_identifier" | "scoped_type_identifier" => self.named(written),
            "generic_type" => {
                let base = written.child_by_field_name("type")?;
                let pointer = self.path(base)?;
                if !POINTERS.contains(&pointer.last()?.as_str()) {
                    return self.named(base);
                }
                self.pointed_by(&pointer, || {
                    let arguments = written.child_by_field_name("type_arguments")?;
                    let pointed = arguments
                        .named_children(&mut arguments.walk())
                        .find(|argument| argument.kind() != "lifetime")?;
                    self.types(pointed)
                })
            }
            "dynamic_type" | "abstract_type" | "bounded_type" => {
                let mut bounds = Vec::new();
                self.collect_bounds(written, self.scope, &mut bounds);
                Some(bounds)
            }
            "array_type" | "tuple_type" | "unit_type" | "function_type" | "pointer_type"
            | "never_type" => Some(Vec::new()),
            _ => None,
        }
    }

    /// The types of what the std pointer `pointer` points to, but for a
    /// method of its own, then the pointer: a trait may be implemented for it
    /// (`impl Service for Arc<State>`).
    fn pointed_by(
        &self,
        pointer: &[String],
        pointed: impl FnOnce() -> Option<Vec<String>>,
    ) -> Option<Vec<String>> {
        let is_shared = pointer
            .last()
            .is_some_and(|name| SHARED_POINTERS.contains(&name.as_str()));
        let mut types = if self.method == "clone" && is_shared {
            Vec::new()
        } else {
            pointed()?
        };
        types.push(self.variables.items.type_named(pointer, self.scope));
        Some(types)
    }

    /// The type a name or a path denotes: `Self` and the type parameters by
    /// what they stand for. `None` for an associated type of one of them.
    fn named(&self, written: Node<'t>) -> Option<Vec<String>> {
        self.named_by(&self.path(written)?)
    }

    fn named_by(&self, path: &[String]) -> Option<Vec<String>> {
        let (first, rest) = path.split_first()?;
        let is_read = |segment: &String| is_plain(segment) || segment == "$crate";
        if first == "_" || !path.iter().all(is_read) {
            return None;
        }
        let is_self = first == "Self";
        if (is_self || self.variables.is_type_parameter(first)) && !rest.is_empty() {
            return None;
        }
        if is_self {
            return self.self_types();
        }
        if !self.variables.is_type_parameter(first) {
            return Some(vec![self.variables.items.type_named(path, self.scope)]);
        }
        let mut found = Vec::new();
        for parameter in self.variables.bounds_of(first) {
            if let Some(bounds) = parameter.bounds {
                self.collect_bounds(bounds, parameter.scope, &mut found);
            }
        }
        Some(found)
    }

    /// The traits of `A + B<u8> + 'a`, written in `scope`, lifetimes and
    /// `Fn(..)` aside.
    fn collect_bounds(&self, node: Node<'t>, scope: usize, out: &mut Vec<String>) {
        for bound in node.named_children(&mut node.walk()) {
            match bound.kind() {
                "type_identifier" | "scoped_type_identifier" | "generic_type" => {
                    let path = self.path(bound);
                    out.extend(path.map(|path| self.variables.items.type_named(&path, scope)));
                }
                "dynamic_type" | "abstract_type" | "bounded_type" | "higher_ranked_trait_bound" => {
                    self.collect_bounds(bound, scope, out);
                }
                _ => {}
            }
        }
    }

    /// The type of the value a `let` without a type is given, when the value
    /// writes it: `Pcm { .. }`, a constructor (`Pcm::new(..)?`), a literal.
    fn types_of_value(&self, value: Node<'t>) -> Option<Vec<String>> {
        let std_type = |name: &str| Some(vec![name.to_string()]);
        match value.kind() {
            "reference_expression" => self.types_of_value(value.child_by_field_name("value")?),
            "parenthesized_expression" | "try_expression" | "await_expression" => {
                self.types_of_value(value.named_child(0)?)
            }
            "struct_expression" => {
                let path = self.path(value.child_by_field_name("name")?)?;
                self.named_by(without_variant(&path))
            }
            "scoped_identifier" => {
                let path = self.path(value)?;
                let owner = without_variant(&path);
                (owner.len() < path.len()).then(|| self.named_by(owner))?
            }
            "call_expression" => self.types_of_call(value),
            "string_literal" | "raw_string_literal" => std_type("str"),
            "integer_literal" => std_type("i32"),
            "float_literal" => std_type("f64"),
            "boolean_literal" => std_type("bool"),
            "char_literal" => std_type("char"),
            "array_expression" | "tuple_expression" => Some(Vec::new()),
            "macro_invocation" => match self.text(value.child_by_field_name("macro")?).as_str() {
                "vec" => std_type("std::vec::Vec"),
                "format" => std_type("std::string::String"),
                _ => None,
            },
            _ => None,
        }
    }

    /// The type a call builds: the owner of a constructor or of an enum
    /// variant, through `unwrap()` and `expect(..)`.
    fn types_of_call(&self, call: Node<'t>) -> Option<Vec<String>> {
        let mut function = call.child_by_field_name("function")?;
        if function.kind() == "generic_function" {
            function = function.child_by_field_name("function")?;
        }
        if function.kind() == "field_expression" {
            let method = self.text(function.child_by_field_name("field")?);
            return matches!(method.as_str(), "unwrap" | "expect")
                .then(|| self.types_of_value(function.child_by_field_name("value")?))?;
        }
        if function.kind() != "scoped_identifier" {
            return None;
        }
        let path = self.path(function)?;
        let owner = built_by(&path)?;
        let owner_name = owner.last()?;
        if POINTERS.contains(&owner_name.as_str()) {
            return self.pointed_by(owner, || {
                let arguments = call.child_by_field_name("arguments")?;
                self.types_of_value(arguments.named_child(0)?)
            });
        }
        self.named_by(owner)
    }
}

/// Whether the identifier `token` of a macro body, followed by `=`, names an
/// argument (`total = total()`) and not the pattern of an arm
/// (`total = future => ..`).
fn names_argument(token: Token<'_, '_>) -> bool {
    /// How far the `=>` of an arm is looked for.
    const MAX_TOKENS: usize = 32;
    let Some(equals) = token.next().filter(|next| next.kind() == "=") else {
        return false;
    };
    let arrow = std::iter::successors(equals.next(), Token::next)
        .take(MAX_TOKENS)
        .find(|token| matches!(token.kind(), "=>" | "," | ";"));
    arrow.is_none_or(|token| token.kind() != "=>")
}

/// The path of the type a call of the function or enum variant `path` builds,
/// by convention. `None` for another function, and for a constructor of a
/// type it does not write (`Default::default`).
fn built_by(path: &[String]) -> Option<&[String]> {
    let owner = without_variant(path);
    if owner.len() < path.len() {
        return Some(owner);
    }
    let (name, owner) = path.split_last()?;
    let owner_name = owner.last().filter(|name| is_type_name(name))?;
    let is_written = !matches!(owner_name.as_str(), "Default" | "From");
    (is_constructor(name) && is_written).then_some(owner)
}

/// Whether a segment of a path is an identifier alone.
fn is_plain(segment: &str) -> bool {
    segment.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Whether a function of that name returns its type, by convention (Rust API
/// guidelines, C-CTOR). `new_builder` or `new_tab` may return another.
fn is_constructor(name: &str) -> bool {
    matches!(name, "new" | "default" | "from")
        || ["from_", "with_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}
