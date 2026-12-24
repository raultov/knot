//! The types variables are declared with, for the calls made on them.
//!
//! `pcm.len()` calls the `len` of the type `pcm` is declared with, whatever
//! other types declare one and whatever the variable is called (issue #206).
//! [`Variables`] follows the walk that collects the calls: it holds what is in
//! scope at the node visited, innermost last.
//!
//! A declaration that writes no type (a closure parameter, a loop variable, a
//! pattern, `let x = f()`) still hides the outer ones: the call is then left
//! with the name of its variable.

use std::collections::HashMap;

use super::impls::named_type_path;
use super::uses::segments;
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
    Type(Node<'t>),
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
}

/// A type parameter with one of the places bounding it.
#[derive(Debug)]
struct TypeParameter<'t> {
    name: String,
    bounds: Option<Node<'t>>,
}

/// What is in scope at a node, to go back to once it is left.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mark<'t> {
    variables: usize,
    type_parameters: usize,
    function: usize,
    module: usize,
    self_type: Option<Node<'t>>,
}

/// The variables in scope at the node a walk visits.
#[derive(Debug, Default)]
pub(super) struct Variables<'t> {
    declared: Vec<Variable<'t>>,
    /// The places in `declared` of each name.
    by_name: HashMap<String, Vec<usize>>,
    type_parameters: Vec<TypeParameter<'t>>,
    /// The place in `declared` the innermost function starts at: it sees the
    /// items declared before it, not the variables.
    function: usize,
    /// The place the innermost module starts at: it sees nothing before it.
    module: usize,
    /// What `Self` stands for: the type of an `impl` block, or the name of a
    /// trait.
    self_type: Option<Node<'t>>,
}

impl<'t> Variables<'t> {
    pub(super) fn mark(&self) -> Mark<'t> {
        Mark {
            variables: self.declared.len(),
            type_parameters: self.type_parameters.len(),
            function: self.function,
            module: self.module,
            self_type: self.self_type,
        }
    }

    pub(super) fn leave(&mut self, mark: Mark<'t>) {
        for variable in self.declared.drain(mark.variables..) {
            if let Some(places) = self.by_name.get_mut(&variable.name) {
                places.pop();
            }
        }
        self.type_parameters.truncate(mark.type_parameters);
        self.function = mark.function;
        self.module = mark.module;
        self.self_type = mark.self_type;
    }

    /// Whether what is declared under a node of that kind ends with it.
    pub(super) fn is_scope(kind: &str) -> bool {
        matches!(
            kind,
            "source_file"
                | "mod_item"
                | "impl_item"
                | "trait_item"
                | "function_item"
                | "closure_expression"
                | "block"
                | "if_expression"
                | "while_expression"
                | "for_expression"
                | "match_arm"
                | "token_tree"
        )
    }

    /// Enter `node`: what it declares for the whole of its content.
    pub(super) fn enter(&mut self, node: Node<'t>, source: &[u8]) {
        match node.kind() {
            "mod_item" => {
                self.module = self.declared.len();
                self.function = self.declared.len();
                self.self_type = None;
            }
            "impl_item" => {
                self.self_type = node.child_by_field_name("type");
                self.declare_type_parameters(node, source);
            }
            "trait_item" => {
                self.self_type = node.child_by_field_name("name");
                self.declare_type_parameters(node, source);
            }
            "function_item" => {
                self.function = self.declared.len();
                self.declare_type_parameters(node, source);
                self.declare_parameters(node, source);
            }
            "closure_expression" => self.declare_parameters(node, source),
            // Its items are visible before the line they are written on.
            "source_file" | "block" => self.declare_items(node, source),
            "declaration_list" if self.self_type.is_none() => self.declare_items(node, source),
            _ => {}
        }
    }

    /// Declare what `child` of `parent`, just visited, binds for what follows
    /// it: a `let`, the pattern of a match arm before its guard, and that of
    /// a `for` once its iterator is read.
    pub(super) fn declare_after(&mut self, parent: Node<'t>, child: Node<'t>, source: &[u8]) {
        let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
        let (pattern, declared) = match (parent.kind(), child.kind()) {
            (_, "let_declaration") => {
                let declared = field(child, "type")
                    .map(Declared::Type)
                    .or_else(|| field(child, "value").map(Declared::Value));
                (field(child, "pattern"), declared)
            }
            (_, "let_condition") => (field(child, "pattern"), None),
            ("match_pattern", _) if parent.child(0) == Some(child) => (Some(child), None),
            ("for_expression", _) if field(parent, "value") == Some(child) => {
                (field(parent, "pattern"), None)
            }
            _ => return,
        };
        if let Some(pattern) = pattern {
            self.declare_pattern(pattern, declared.unwrap_or(Declared::Untold), source);
        }
    }

    /// Declare what the token `token` of a macro body starts a declaration
    /// of. No pattern is parsed there, so this only tells which names no
    /// longer are the variables around the macro: `let x`, `x in`, `x =>`,
    /// `|x, (y, z)|`, `Some(x) =`, `Some(x) =>`, `x = future =>`. In
    /// `info!(total = total.len())`, `total` names an argument.
    pub(super) fn declare_in_macro(&mut self, token: Node<'t>, source: &[u8]) {
        let binds = |node: Node<'t>| {
            node.next_sibling().is_some_and(|next| {
                matches!(next.kind(), "=" | "=>") || &*node_text(next, source) == "in"
            })
        };
        match token.kind() {
            "identifier" if names_argument(token) => {}
            "identifier" | "token_tree" if binds(token) => {
                self.declare_names(token, Declared::Doubtful, source);
            }
            "let" => {
                let named = token
                    .next_sibling()
                    .and_then(|next| match next.kind() {
                        "mutable_specifier" => next.next_sibling(),
                        _ => Some(next),
                    })
                    .filter(|name| name.kind() == "identifier");
                if let Some(name) = named {
                    self.declare_pattern(name, Declared::Untold, source);
                }
            }
            "|" => {
                let mut parameter = token.next_sibling();
                let mut parameters = Vec::new();
                while let Some(node) = parameter {
                    match node.kind() {
                        "|" => {
                            for node in parameters {
                                self.declare_pattern(node, Declared::Untold, source);
                            }
                            break;
                        }
                        "identifier" | "token_tree" => parameters.push(node),
                        "," | "&" | "_" | ":" | "mutable_specifier" => {}
                        _ => break,
                    }
                    parameter = node.next_sibling();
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

    /// The paths of the types the variable `name` is declared with, for a
    /// call of its `method`: the type itself, or the bounds of a type
    /// parameter, of `impl Trait` or `dyn Trait`; none for a type without a
    /// name. `None` when no declaration in scope writes its type.
    pub(super) fn types_of(&self, name: &str, method: &str, source: &[u8]) -> Option<Vec<String>> {
        let variable = self.in_scope(name)?;
        let reading = Reading {
            variables: self,
            method,
            source,
        };
        match variable.declared {
            Declared::Type(node) => reading.types(node),
            Declared::Value(node) => reading.types_of_value(node),
            Declared::Untold | Declared::Doubtful => None,
        }
    }

    /// The types of what the expression `receiver` builds, as the calls render
    /// it: `Pcm::new()`, `Mode::Load()`. `None` when it is no constructor.
    pub(super) fn types_built_by(
        &self,
        receiver: &str,
        method: &str,
        source: &[u8],
    ) -> Option<Vec<String>> {
        let path: Vec<String> = segments(receiver.strip_suffix("()")?).collect();
        // `Settings::from_env().client()` calls `client`, of another type.
        if !path.last().is_some_and(|name| is_plain(name)) {
            return None;
        }
        let reading = Reading {
            variables: self,
            method,
            source,
        };
        let owner = built_by(&path)?;
        let is_pointer = owner
            .last()
            .is_some_and(|name| POINTERS.contains(&name.as_str()));
        (!is_pointer).then(|| reading.named_by(owner))?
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
        });
    }

    fn declare_items(&mut self, scope: Node<'t>, source: &[u8]) {
        for item in scope.named_children(&mut scope.walk()) {
            if matches!(item.kind(), "const_item" | "static_item")
                && let (Some(name), Some(written)) = (
                    item.child_by_field_name("name"),
                    item.child_by_field_name("type"),
                )
            {
                let name = node_text(name, source).to_string();
                self.push(name, Declared::Type(written), true);
            }
        }
    }

    /// The parameters of a function or a closure.
    fn declare_parameters(&mut self, node: Node<'t>, source: &[u8]) {
        let Some(parameters) = node.child_by_field_name("parameters") else {
            return;
        };
        for parameter in parameters.named_children(&mut parameters.walk()) {
            if parameter.kind() != "parameter" {
                self.declare_pattern(parameter, Declared::Untold, source);
            } else if let Some(pattern) = parameter.child_by_field_name("pattern") {
                let declared = parameter
                    .child_by_field_name("type")
                    .map_or(Declared::Untold, Declared::Type);
                self.declare_pattern(pattern, declared, source);
            }
        }
    }

    /// The names `pattern` binds. `declared` tells the type of the whole of
    /// it, so not that of the names within one (`(a, b)`, `Some(x)`).
    fn declare_pattern(&mut self, pattern: Node<'t>, declared: Declared<'t>, source: &[u8]) {
        let is_name = pattern.kind() == "identifier";
        self.declare_names(
            pattern,
            if is_name { declared } else { Declared::Untold },
            source,
        );
    }

    /// Declare every name `pattern` binds.
    fn declare_names(&mut self, pattern: Node<'t>, declared: Declared<'t>, source: &[u8]) {
        let mut names = Vec::new();
        let mut stack = vec![pattern];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "identifier" | "shorthand_field_identifier" => {
                    names.push(node_text(node, source).to_string());
                }
                // `Mode::Fast`, and the `Some` of `Some(x)`: what is matched.
                "scoped_identifier" => {}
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
    fn declare_type_parameters(&mut self, node: Node<'t>, source: &[u8]) {
        let mut declare = |named: Option<Node<'t>>, bounds: Option<Node<'t>>| {
            if let Some(named) = named {
                self.type_parameters.push(TypeParameter {
                    name: node_text(named, source).to_string(),
                    bounds,
                });
            }
        };
        if let Some(parameters) = node.child_by_field_name("type_parameters") {
            for parameter in parameters.named_children(&mut parameters.walk()) {
                if parameter.kind() == "type_parameter" {
                    declare(
                        parameter.child_by_field_name("name"),
                        parameter.child_by_field_name("bounds"),
                    );
                }
            }
        }
        for clause in node.named_children(&mut node.walk()) {
            if clause.kind() != "where_clause" {
                continue;
            }
            for predicate in clause.named_children(&mut clause.walk()) {
                let left = predicate
                    .child_by_field_name("left")
                    .filter(|left| left.kind() == "type_identifier");
                let bounds = predicate.child_by_field_name("bounds");
                // `where Vec<T>: X` declares no parameter, and one that names
                // a type (`where Disk: Store`) says nothing of its own.
                let is_parameter = left.is_some_and(|left| {
                    let name = node_text(left, source);
                    self.type_parameters.iter().any(|known| known.name == name)
                });
                if is_parameter && let Some(left) = left {
                    self.type_parameters.push(TypeParameter {
                        name: node_text(left, source).to_string(),
                        bounds,
                    });
                }
            }
        }
    }
}

/// Reads the type of a variable for a call of its `method`.
struct Reading<'a, 't> {
    variables: &'a Variables<'t>,
    method: &'a str,
    source: &'a [u8],
}

impl<'t> Reading<'_, 't> {
    fn text(&self, node: Node<'t>) -> String {
        node_text(node, self.source).to_string()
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
                let pointer = named_type_path(base, self.source)?;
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
                self.collect_bounds(written, &mut bounds);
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
        types.push(pointer.join("::"));
        Some(types)
    }

    /// The type a name or a path denotes: `Self` and the type parameters by
    /// what they stand for. `None` for an associated type of one of them.
    fn named(&self, written: Node<'t>) -> Option<Vec<String>> {
        self.named_by(&named_type_path(written, self.source)?)
    }

    fn named_by(&self, path: &[String]) -> Option<Vec<String>> {
        let (first, rest) = path.split_first()?;
        if first == "_" || !path.iter().all(|segment| is_plain(segment)) {
            return None;
        }
        let bounds: Vec<&TypeParameter<'t>> = self
            .variables
            .type_parameters
            .iter()
            .filter(|parameter| parameter.name == *first)
            .collect();
        match (first.as_str(), bounds.is_empty()) {
            ("Self", _) | (_, false) if !rest.is_empty() => None,
            // Its generic arguments name the parameters of the block, not
            // `Self` again.
            ("Self", _) => Some(vec![
                named_type_path(self.variables.self_type?, self.source)?.join("::"),
            ]),
            (_, false) => {
                let mut found = Vec::new();
                for bound in bounds.iter().filter_map(|parameter| parameter.bounds) {
                    self.collect_bounds(bound, &mut found);
                }
                Some(found)
            }
            _ => Some(vec![path.join("::")]),
        }
    }

    /// The traits of `A + B<u8> + 'a`, lifetimes and `Fn(..)` aside.
    fn collect_bounds(&self, node: Node<'t>, out: &mut Vec<String>) {
        for bound in node.named_children(&mut node.walk()) {
            match bound.kind() {
                "type_identifier" | "scoped_type_identifier" | "generic_type" => out.extend(
                    named_type_path(bound, self.source).map(|segments| segments.join("::")),
                ),
                "dynamic_type" | "abstract_type" | "bounded_type" | "higher_ranked_trait_bound" => {
                    self.collect_bounds(bound, out);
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
                let path = named_type_path(value.child_by_field_name("name")?, self.source)?;
                self.named_by(without_variant(&path))
            }
            "scoped_identifier" => {
                let path = self.path_of(value)?;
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
                "vec" => std_type("Vec"),
                "format" => std_type("String"),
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
        let path = self.path_of(function)?;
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

    /// The segments of the path of a function or a variant, generic arguments
    /// aside. `None` for one that is not plain (`<T as Make>::make`).
    fn path_of(&self, path: Node<'t>) -> Option<Vec<String>> {
        let mut found: Vec<String> = match path.child_by_field_name("path") {
            None => Vec::new(),
            Some(scope) => match scope.kind() {
                "scoped_identifier" => self.path_of(scope)?,
                "generic_type" => named_type_path(scope, self.source)?,
                "bracketed_type" => return None,
                _ => segments(&node_text(scope, self.source)).collect(),
            },
        };
        found.push(self.text(path.child_by_field_name("name")?));
        Some(found)
    }
}

/// Whether the identifier `token` of a macro body, followed by `=`, names an
/// argument (`total = total()`) and not the pattern of an arm
/// (`total = future => ..`).
fn names_argument(token: Node<'_>) -> bool {
    /// How far the `=>` of an arm is looked for.
    const MAX_TOKENS: usize = 32;
    let Some(equals) = token.next_sibling().filter(|next| next.kind() == "=") else {
        return false;
    };
    let arrow = std::iter::successors(equals.next_sibling(), Node::next_sibling)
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

/// The path of the enum when `path` names one of its variants
/// (`Kind::Open`), else `path`.
fn without_variant(path: &[String]) -> &[String] {
    match path {
        [owner @ .., variant]
            if owner.last().is_some_and(|name| is_type_name(name)) && is_type_name(variant) =>
        {
            owner
        }
        _ => path,
    }
}

/// Whether a segment of a path is an identifier alone.
fn is_plain(segment: &str) -> bool {
    segment.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `Pcm`, `Self`, `T`, neither a function (`new`) nor a constant (`MAX_LEN`).
fn is_type_name(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
        && (name.len() == 1 || name.contains(|c: char| c.is_lowercase()))
}

/// Whether a function of that name returns its type, by convention (Rust API
/// guidelines, C-CTOR). `new_builder` or `new_tab` may return another.
fn is_constructor(name: &str) -> bool {
    matches!(name, "new" | "default" | "from")
        || ["from_", "with_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}
