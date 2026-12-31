//! The references a Rust file makes: the functions and methods it calls, the
//! types it names and the macros it invokes, each given to the entity making
//! it.
//!
//! One walk over the tree collects them, with what is in scope at each node.
//! tree-sitter leaves the arguments of a macro as raw tokens (a
//! `token_tree`), where the calls and the paths of types are told by the
//! tokens around them.

use std::collections::{HashMap, HashSet};

use super::calls::{MethodCall, Token, TokenCall, method_call, token_call, token_path};
use super::facts::{USED_AS, implemented_traits, record_rust_facts};
use super::impls::named_type_path;
use super::items::Items;
use super::names::without_variant;
use super::receivers::Variables;
use super::uses::use_bindings;
use crate::models::{ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::extractor::FileContext;
use crate::pipeline::parser::orphans::module_of;
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// Give each reference the file makes to the entity making it, those made
/// outside of any (a `use`, the `impl` block of a type of another file) to a
/// `<module>` one, and record what the file says for others.
pub(crate) fn collect_rust_references(
    root: Node<'_>,
    file: &FileContext<'_>,
    items: &Items,
    entities: &mut Vec<ParsedEntity>,
) {
    let source = file.source;
    let mut walk = Walk {
        source,
        items,
        variables: Variables::new(root, source, items),
        owner: None,
        names_types: false,
        named: HashSet::new(),
        found: Vec::new(),
        used_as: Vec::new(),
    };
    walk.visit(root, "", None);
    let Walk { found, used_as, .. } = walk;

    let by_place: HashMap<(usize, &str), usize> = entities
        .iter()
        .enumerate()
        .map(|(place, entity)| ((entity.start_line, entity.fqn.as_str()), place))
        .collect();
    let owners: Vec<Option<usize>> = items
        .declared
        .iter()
        .map(|item| {
            let fqn = items.fqn_of(item);
            by_place.get(&(item.line, fqn.as_str())).copied()
        })
        .collect();
    let implemented = implemented_traits(items).map(|(owner, interface, line)| {
        (Some(owner), ReferenceIntent::Implements { interface, line })
    });
    let mut of_file = Vec::new();
    for (owner, intent) in found.into_iter().chain(implemented) {
        match owner.and_then(|item| owners[item]) {
            Some(entity) => entities[entity].reference_intents.push(intent),
            None => of_file.push(intent),
        }
    }
    if !of_file.is_empty() {
        let module = module_of(entities, "rust", file.file_path, file.repo_name);
        module.reference_intents.extend(of_file);
    }
    record_rust_facts(file, items, used_as, entities);
}

/// The walk collecting the references.
struct Walk<'a, 't> {
    source: &'a [u8],
    items: &'a Items,
    variables: Variables<'a, 't>,
    /// The item, among [`Items::declared`], whose references are read.
    owner: Option<usize>,
    /// Whether a path to a member of a type (`Kind::Open`) names the type: it
    /// does as an argument and as the value of a field.
    names_types: bool,
    /// The types already named, by owner and line.
    named: HashSet<(Option<usize>, usize, String)>,
    found: Vec<(Option<usize>, ReferenceIntent)>,
    /// What the values of the types of the file are used as, as
    /// [`USED_AS`] records it.
    used_as: Vec<String>,
}

fn line_of(node: Node<'_>) -> usize {
    node.start_position().row + 1
}

/// Whether a node of that kind is an item, or an `impl` block.
fn is_item(kind: &str) -> bool {
    matches!(
        kind,
        "mod_item"
            | "function_item"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "trait_item"
            | "impl_item"
            | "type_item"
            | "const_item"
            | "static_item"
            | "macro_definition"
    )
}

/// Whether a node of that kind holds raw tokens of a macro: what brackets
/// enclose, and `$(…)*`.
fn holds_tokens(kind: &str) -> bool {
    matches!(kind, "token_tree" | "token_repetition")
}

/// Whether `node`, the `field` of a node of the kind `parent`, is a path giving
/// its value to a parameter, a variable, a field or an item of a list.
fn is_handed_over(node: Node<'_>, parent: &str, field: Option<&str>) -> bool {
    let is_value = match parent {
        "arguments"
        | "array_expression"
        | "tuple_expression"
        | "return_expression"
        | "reference_expression"
        | "type_cast_expression" => field != Some("type"),
        "let_declaration" | "field_initializer" | "const_item" | "static_item" | "match_arm" => {
            field == Some("value")
        }
        "assignment_expression" => field == Some("right"),
        _ => false,
    };
    is_value && matches!(node.kind(), "identifier" | "scoped_identifier")
}

/// Whether the `name` of a node of that kind is the one it declares or binds,
/// not a type it names.
fn declares_name(kind: &str) -> bool {
    is_item(kind)
        || matches!(
            kind,
            "associated_type" | "type_parameter" | "type_binding" | "scoped_type_identifier"
        )
}

impl<'t> Walk<'_, 't> {
    fn text(&self, node: Node<'t>) -> String {
        node_text(node, self.source)
    }

    fn give(&mut self, intent: ReferenceIntent) {
        self.found.push((self.owner, intent));
    }

    /// Visits `node`, the `field` of a node of the kind `parent`.
    fn visit(&mut self, node: Node<'t>, parent: &str, field: Option<&str>) {
        let mark = self.variables.mark();
        let (owner, names_types) = (self.owner, self.names_types);
        self.enter(node);
        if holds_tokens(node.kind()) {
            self.visit_tokens(node);
        } else if self.read(node, parent, field) {
            self.visit_children(node);
        }
        if Variables::is_scope(node.kind()) {
            self.variables.leave(mark);
        }
        self.owner = owner;
        self.names_types = names_types;
    }

    /// Enters `node`: what follows belongs to the item it declares, or to the
    /// type of the `impl` block it is.
    fn enter(&mut self, node: Node<'t>) {
        self.variables.enter(node);
        match node.kind() {
            kind if is_item(kind) => {
                let entered = self.items.entered(node.start_byte());
                let of_type = entered.block.and_then(|block| self.items.owner_of(block));
                self.owner = entered.item.or(of_type);
                self.names_types = false;
            }
            "arguments" | "field_initializer" => self.names_types = true,
            "call_expression" | "match_pattern" => self.names_types = false,
            _ => {}
        }
    }

    fn visit_children(&mut self, node: Node<'t>) {
        let kind = node.kind();
        let has_scope = matches!(kind, "mod_item" | "function_item");
        let outside = (kind == "if_expression").then(|| self.variables.mark());
        let mut attributes: Vec<Node<'t>> = Vec::new();
        let mut cursor = node.walk();
        let mut has_child = cursor.goto_first_child();
        while has_child {
            let child = cursor.node();
            let field = cursor.field_name();
            has_child = cursor.goto_next_sibling();
            match child.kind() {
                "attribute_item" => {
                    attributes.push(child);
                    continue;
                }
                "line_comment" | "block_comment" | "inner_attribute_item" => continue,
                _ => self.visit_attributes(attributes.drain(..), Some(child)),
            }
            if has_scope && field == Some("body") {
                let entered = self.items.entered(node.start_byte());
                self.variables.scope = entered.scope.unwrap_or(self.variables.scope);
            }
            // The names an `if let` binds are none of its `else` (issue #304).
            if let Some(outside) = outside.filter(|_| field == Some("alternative")) {
                self.variables.leave(outside);
            }
            self.visit(child, kind, field);
            self.variables.declare_after(node, child);
        }
        self.visit_attributes(attributes.drain(..), None);
    }

    /// Visits the raw tokens `node` holds, in the arguments or the body of a
    /// macro.
    fn visit_tokens(&mut self, node: Node<'t>) {
        let tokens: Vec<Node<'t>> = node.children(&mut node.walk()).collect();
        for at in 0..tokens.len() {
            let token = Token {
                beside: &tokens,
                at,
            };
            self.read_token(token);
            if holds_tokens(token.kind()) {
                self.visit(token.node(), "token_tree", None);
            }
        }
    }

    /// Visits the `attributes` written before `node`: they belong to the item
    /// it is.
    fn visit_attributes(
        &mut self,
        attributes: impl Iterator<Item = Node<'t>>,
        node: Option<Node<'t>>,
    ) {
        let owner = self.owner;
        let mut attributes = attributes.peekable();
        if attributes.peek().is_none() {
            return;
        }
        if let Some(node) = node.filter(|node| is_item(node.kind())) {
            let entered = self.items.entered(node.start_byte());
            let of_type = entered.block.and_then(|block| self.items.owner_of(block));
            self.owner = entered.item.or(of_type).or(owner);
        }
        for attribute in attributes {
            // The operators of a condition (`any(unix, test)`) are no calls.
            if !self.text(attribute).starts_with("#[cfg") {
                self.visit(attribute, "", None);
            }
        }
        self.owner = owner;
    }

    /// Reads the references `node` makes and tells whether to visit what it
    /// holds.
    fn read(&mut self, node: Node<'t>, parent: &str, field: Option<&str>) -> bool {
        let is_name = field == Some("name");
        if is_handed_over(node, parent, field) {
            self.pass(node);
        }
        match node.kind() {
            "type_identifier" if !(is_name && declares_name(parent)) => {
                self.name_type(&[self.text(node)], line_of(node));
            }
            "scoped_type_identifier" => {
                if let Some(path) = named_type_path(node, self.source) {
                    // `Mode::Slow { n }` in a pattern tells the variant.
                    let is_variant = without_variant(&path).len() < path.len();
                    if !(parent == "struct_pattern" && is_variant) {
                        self.name_type(&path, line_of(node));
                    }
                }
                self.visit_generics(node);
                return false;
            }
            "scoped_identifier" => {
                if self.names_types
                    && let Some(path) = named_type_path(node, self.source)
                {
                    self.name_owner(&path, line_of(node));
                }
                self.visit_generics(node);
                return false;
            }
            "use_declaration" => {
                self.name_imports(node);
                return false;
            }
            "extern_crate_declaration" => return false,
            "macro_invocation" => self.invoke(node),
            "call_expression" => self.call(node),
            "type_item" | "trait_item" => self.read_use(node),
            _ => {}
        }
        true
    }

    /// Records what the values of a type are used as: those of the alias
    /// `node` declares as the type it names, those of a type with
    /// `impl Deref` as its `Target`, and those of a trait as its supertraits.
    fn read_use(&mut self, node: Node<'t>) {
        let entered = self.items.entered(node.start_byte());
        let Some(item) = entered.item.map(|item| &self.items.declared[item]) else {
            return;
        };
        let of_block = item.block.map(|block| &self.items.blocks[block]);
        let (path, used_as) = match of_block {
            None if node.kind() == "trait_item" => {
                let bounds = node.child_by_field_name("bounds");
                let supertraits = bounds.map(|bounds| self.variables.bounds_written(bounds));
                (self.items.path_of(item), supertraits)
            }
            None => (self.items.path_of(item), self.used_as(node)),
            Some(block) if block.is_deref() && item.name == "Target" => {
                (block.type_path.clone(), self.used_as(node))
            }
            Some(_) => return,
        };
        let path = self.items.written(&path);
        for used_as in used_as.into_iter().flatten() {
            self.used_as.push(format!("{path}{USED_AS}={used_as}"));
        }
    }

    /// The types the `type_item` `node` gives a name to.
    fn used_as(&self, node: Node<'t>) -> Option<Vec<String>> {
        let written = node.child_by_field_name("type")?;
        Some(self.variables.stands_for(written))
    }

    /// Visits the generic arguments written in the path `node`, and the types
    /// of the brackets it starts with: `Vec::<Config>::new`,
    /// `<Disk as Store>::open`.
    fn visit_generics(&mut self, node: Node<'t>) {
        let mut next = node.child_by_field_name("path");
        while let Some(scope) = next {
            next = None;
            match scope.kind() {
                "scoped_identifier" | "scoped_type_identifier" => {
                    next = scope.child_by_field_name("path");
                }
                "generic_type" => {
                    if let Some(arguments) = scope.child_by_field_name("type_arguments") {
                        self.visit(arguments, "generic_type", None);
                    }
                    next = scope.child_by_field_name("type");
                }
                "bracketed_type" => self.visit_children(scope),
                _ => {}
            }
        }
    }

    /// The type written as `written`, a variant naming its enum.
    fn name_type(&mut self, written: &[String], line: usize) {
        let Some((first, rest)) = written.split_first() else {
            return;
        };
        // `T::Item` and `Self::Item` are types another file tells.
        if self.variables.is_type_parameter(first) || (first == "Self" && !rest.is_empty()) {
            return;
        }
        let path = if first == "Self" {
            self.variables.self_type()
        } else {
            let written = without_variant(written);
            Some(self.items.type_named(written, self.variables.scope))
        };
        if let Some(path) = path {
            self.refer_to(path, line);
        }
    }

    /// The type the path `written` goes through before its last segment.
    fn name_owner(&mut self, written: &[String], line: usize) {
        if let Some((_, owner)) = written.split_last()
            && owner.last().is_some_and(|name| is_capitalized(name))
        {
            self.name_type(owner, line);
        }
    }

    fn refer_to(&mut self, path: String, line: usize) {
        let is_itself = self.owner.is_some_and(|owner| {
            let own = self.items.path_of(&self.items.declared[owner]);
            self.items.written(&own) == path
        });
        if !is_itself && self.named.insert((self.owner, line, path.clone())) {
            let type_name = path;
            self.give(ReferenceIntent::TypeReference { type_name, line });
        }
    }

    /// What the `use` declaration `node` imports, a module by a glob aside.
    fn name_imports(&mut self, node: Node<'t>) {
        for binding in use_bindings(node, self.source) {
            if !binding.is_glob() {
                let written = without_variant(&binding.path);
                let path = self.items.imported(written, self.variables.scope);
                self.refer_to(self.items.written_import(&path), binding.line);
            }
        }
    }

    fn invoke(&mut self, node: Node<'t>) {
        let path = node
            .child_by_field_name("macro")
            .and_then(|name| named_type_path(name, self.source));
        if let Some(path) = path {
            let macro_name = self.items.macro_named(&path, self.variables.scope);
            self.give(ReferenceIntent::RustMacroCall {
                macro_name,
                line: line_of(node),
            });
        }
    }

    /// The function or method the `call_expression` `node` calls.
    fn call(&mut self, node: Node<'t>) {
        let line = line_of(node);
        let function = |node: Node<'t>| node.child_by_field_name("function");
        let callee = function(node).and_then(|callee| match callee.kind() {
            "generic_function" => function(callee),
            _ => Some(callee),
        });
        let Some(callee) = callee else {
            return;
        };
        match callee.kind() {
            "identifier" => self.call_path(&[self.text(callee)], line),
            "scoped_identifier" => match named_type_path(callee, self.source) {
                Some(path) => self.call_path(&path, line),
                None => self.call_bracketed(callee, line),
            },
            "field_expression" => {
                if let Some(call) = method_call(callee, self.source) {
                    self.call_method(call, callee.child_by_field_name("value"), line);
                }
            }
            _ => {}
        }
    }

    /// A call of the function or of the member of a type `written` names.
    fn call_path(&mut self, written: &[String], line: usize) {
        if let Some((_, owner)) = written.split_last()
            && owner.last().is_some_and(|name| is_capitalized(name))
        {
            self.name_type(owner, line);
        }
        if let Some(call) = self.call_to(written, line) {
            self.give(call);
        }
    }

    /// What a call of the path `written` is, `None` for that of a closure.
    fn call_to(&self, written: &[String], line: usize) -> Option<ReferenceIntent> {
        let (name, owner) = written.split_last()?;
        if owner.is_empty() && self.variables.holds_closure(name) {
            return None;
        }
        if owner.last().is_some_and(|name| is_capitalized(name)) {
            let receiver_types = self.variables.types_named(owner, name).unwrap_or_default();
            return Some(ReferenceIntent::RustTypedCall {
                method: name.clone(),
                receiver_types,
                line,
            });
        }
        let named = self.items.function_named(written, self.variables.scope);
        Some(match named {
            Some(path) => ReferenceIntent::RustPathCall { path, line },
            None => ReferenceIntent::Call {
                method: name.clone(),
                receiver: None,
                line,
                arg_count: None,
            },
        })
    }

    /// The function the path `node` hands over as a value.
    fn pass(&mut self, node: Node<'t>) {
        let path = named_type_path(node, self.source);
        // `CAPACITY`, `Mode::Fast`: a constant, a variant.
        let path = path.filter(|path| path.last().is_some_and(|name| !is_capitalized(name)));
        let call = path.and_then(|path| self.call_to(&path, line_of(node)));
        if let Some(call) = call.map(Box::new) {
            self.give(ReferenceIntent::PassedFunction { call });
        }
    }

    /// `<Disk as Store>::open()`, `<Vec<u8>>::load()`.
    fn call_bracketed(&mut self, callee: Node<'t>, line: usize) {
        let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
        let (Some(name), Some(scope)) = (field(callee, "name"), field(callee, "path")) else {
            return;
        };
        let method = self.text(name);
        // `<T as Load>::Item::open()` is one of a type another file tells.
        let written = (scope.kind() == "bracketed_type")
            .then(|| scope.named_child(0))
            .flatten();
        let written = match written {
            Some(written) if written.kind() == "qualified_type" => {
                vec![field(written, "type"), field(written, "alias")]
            }
            written => vec![written],
        };
        let types = written.into_iter().flatten();
        let receiver_types = types
            .filter_map(|written| self.variables.types_written(written, &method))
            .flatten()
            .collect();
        self.give(ReferenceIntent::RustTypedCall {
            method,
            receiver_types,
            line,
        });
    }

    /// A call of the method of a value, by its type when it is told.
    /// `value` is the node of the receiver, which a macro body has none of.
    fn call_method(&mut self, call: MethodCall, value: Option<Node<'t>>, line: usize) {
        let MethodCall {
            method,
            receiver,
            variable,
        } = call;
        let receiver_types = match variable {
            Some(variable) => self.variables.types_of(&variable, &method),
            None => {
                let built = self.variables.types_built_by(&receiver, &method);
                built.or_else(|| {
                    let typed = self.variables.type_of(value?)?;
                    self.variables.types_of_typed(&typed, &method)
                })
            }
        };
        self.give(match receiver_types {
            Some(receiver_types) => ReferenceIntent::RustTypedCall {
                method,
                receiver_types,
                line,
            },
            None => ReferenceIntent::Call {
                method,
                receiver: Some(receiver),
                line,
                arg_count: None,
            },
        });
    }

    /// The call or the type a `token` of a macro body names.
    fn read_token(&mut self, token: Token<'_, 't>) {
        self.variables.declare_in_macro(token);
        let line = line_of(token.node());
        match token_call(token, self.source) {
            Some(TokenCall::Path(path)) => self.call_path(&path, line),
            Some(TokenCall::Method(call)) => self.call_method(call, None, line),
            None => {
                let is_scope = token.next().is_some_and(|next| next.kind() == "::");
                if token.kind() == "identifier"
                    && is_scope
                    && is_capitalized(&token.text(self.source))
                    && let Some(path) = token_path(token, self.source)
                {
                    self.name_type(&path, line);
                }
            }
        }
    }
}

fn is_capitalized(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}
