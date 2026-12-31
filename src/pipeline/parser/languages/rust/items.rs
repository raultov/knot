//! The items of a Rust file: what each one is declared in, and what every
//! scope declares and imports.
//!
//! One walk over the tree collects them ([`Items::of`]). [`super::names`]
//! reads from them what a name denotes, [`super::references`] which entity a
//! reference belongs to, and [`super::facts`] what the file says for the
//! calls of others.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::impls::{SelfType, named_type_path};
use super::text::node_text;
use super::uses::{FILE_MODULE, UseBinding, is_path_keyword, use_bindings};

/// The scope of the file itself, among those of [`Items`].
pub(super) const FILE: usize = 0;

/// What names the items declared in it: the file, an inline module, or a
/// function, whose items are seen from its body alone.
#[derive(Debug, Default)]
pub(super) struct Scope {
    name: String,
    /// The block a method is a member of.
    block: Option<usize>,
    pub(super) around: Option<usize>,
    pub(super) is_module: bool,
    /// Whether it is compiled for the tests alone.
    is_test: bool,
    /// What it imports, by the name each `use` binds; the first one for a
    /// name bound twice, as two `cfg` do.
    pub(super) bindings: HashMap<String, UseBinding>,
    /// The modules whose names its glob imports bring in.
    pub(super) globs: Vec<UseBinding>,
    /// The traits it brings in scope without a name (`use Store as _;`).
    pub(super) unnamed: Vec<UseBinding>,
    /// The types and traits, the functions and the modules it declares, by
    /// their place in [`Items::declared`].
    pub(super) types: HashMap<String, usize>,
    pub(super) functions: HashMap<String, usize>,
    pub(super) modules: HashMap<String, usize>,
    /// The functions its `extern` blocks declare.
    pub(super) foreign: HashSet<String>,
    /// Where it is, as [`super::names`] writes paths.
    pub(super) path: Vec<String>,
}

/// An `impl` block or a trait, whose members are named after a type.
#[derive(Debug)]
pub(super) struct Block {
    pub(super) scope: usize,
    pub(super) line: usize,
    pub(super) self_type: SelfType,
    /// The trait an `impl` block implements, or the one the block declares.
    pub(super) trait_path: Option<Vec<String>>,
    pub(super) is_trait: bool,
    attributes: Vec<String>,
    /// Where its type is declared, as far as the file tells.
    pub(super) type_path: Vec<String>,
}

impl Block {
    /// Whether it tells what the values of its type are used as.
    pub(super) fn is_deref(&self) -> bool {
        let implemented = self.trait_path.as_ref().and_then(|path| path.last());
        matches!(self.self_type, SelfType::Named(_))
            && implemented.is_some_and(|name| name == "Deref")
    }
}

/// An item an entity is made of.
#[derive(Debug)]
pub(super) struct Item {
    pub(super) name: String,
    /// The line of its name, its entity's first one.
    pub(super) line: usize,
    pub(super) is_function: bool,
    /// A module whose body is in another file.
    pub(super) is_file_module: bool,
    pub(super) scope: usize,
    /// The block it is a member of.
    pub(super) block: Option<usize>,
    pub(super) is_private: bool,
    pub(super) attributes: Vec<String>,
}

/// Where an item is declared, for the entity made of it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub name: String,
    /// Its path from the file: `tests::Cache::load`, or
    /// `super::Model::run` for a method of a type of another module.
    pub fqn: String,
    /// The simple name of the type or trait it is a member of, and its path.
    pub enclosing_type: Option<(String, String)>,
    /// Whether only its module, and those below it, see it.
    pub is_private: bool,
    /// Whether it is compiled for the tests alone.
    pub is_test: bool,
}

/// What the walk of the references enters with a node.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Entered {
    /// The item declared.
    pub(super) item: Option<usize>,
    /// The scope opened.
    pub(super) scope: Option<usize>,
    pub(super) block: Option<usize>,
}

/// See the module.
#[derive(Debug, Default)]
pub(crate) struct Items {
    /// The file first, each one after those around it.
    pub(super) scopes: Vec<Scope>,
    pub(super) blocks: Vec<Block>,
    pub(super) declared: Vec<Item>,
    /// The macros each name declares, by their place in `declared`.
    pub(super) macros: HashMap<String, Vec<usize>>,
    /// The files `include!("x.rs")` names.
    pub(super) included: Vec<String>,
    /// The items by the byte of their name.
    by_name: HashMap<usize, usize>,
    /// What each node opens, by its first byte.
    entered: HashMap<usize, Entered>,
    /// The scopes by their paths.
    by_path: HashMap<Vec<String>, usize>,
}

fn line_of(node: Node<'_>) -> usize {
    node.start_position().row + 1
}

impl Items {
    pub(crate) fn of(root: Node<'_>, source: &[u8]) -> Self {
        let mut items = Self::default();
        items.scopes.push(Scope {
            is_module: true,
            ..Scope::default()
        });
        let mut walk = Walk {
            source,
            items: &mut items,
        };
        walk.children(root, FILE, None);
        items.settle_paths();
        items
    }

    /// Tells where every scope and block is: the modules first, whose names the
    /// type of a block may come from, then the functions, each after those
    /// around it.
    fn settle_paths(&mut self) {
        self.scopes[FILE].path = vec!["self".to_string()];
        self.by_path.insert(self.scopes[FILE].path.clone(), FILE);
        for of_modules in [true, false] {
            for place in 0..self.scopes.len() {
                let scope = &self.scopes[place];
                let Some(around) = scope.around.map(|around| &self.scopes[around].path) else {
                    continue;
                };
                // A module of a function has no path before it has one.
                if !scope.path.is_empty() || (of_modules && (!scope.is_module || around.is_empty()))
                {
                    continue;
                }
                let mut path = match scope.block {
                    Some(block) => self.type_of_block(&self.blocks[block]),
                    None => around.clone(),
                };
                path.push(scope.name.clone());
                self.scopes[place].path.clone_from(&path);
                self.by_path.entry(path).or_insert(place);
            }
        }
        for block in 0..self.blocks.len() {
            self.blocks[block].type_path = self.type_of_block(&self.blocks[block]);
        }
    }

    /// Where the type `block` is of is declared: in its own scope, as far as
    /// the file tells no other place in the crate.
    fn type_of_block(&self, block: &Block) -> Vec<String> {
        let declared = match &block.self_type {
            SelfType::Named(path) | SelfType::Behind(path) => self.type_of_crate(path, block.scope),
            _ => None,
        };
        declared.unwrap_or_else(|| self.member_of(block.scope, block.self_type.name()))
    }

    /// Where the item whose name starts at byte `at` is declared.
    pub(crate) fn placed(&self, at: usize) -> Option<Placed> {
        let item = &self.declared[*self.by_name.get(&at)?];
        let block = item.block.map(|block| &self.blocks[block]);
        Some(Placed {
            name: item.name.clone(),
            fqn: self.fqn_of(item),
            enclosing_type: block.map(|block| {
                let name = block.type_path.last().cloned().unwrap_or_default();
                (name, self.path_from_file(&block.type_path))
            }),
            // A member of a trait is as visible as the trait.
            is_private: item.is_private && block.is_none_or(|block| block.trait_path.is_none()),
            is_test: self.scopes[item.scope].is_test,
        })
    }

    /// The path of `item`, as [`super::names`] writes them.
    pub(super) fn path_of(&self, item: &Item) -> Vec<String> {
        let around = match item.block {
            Some(block) => &self.blocks[block].type_path,
            None => &self.scopes[item.scope].path,
        };
        around.iter().chain([&item.name]).cloned().collect()
    }

    /// [`Placed::fqn`].
    pub(super) fn fqn_of(&self, item: &Item) -> String {
        self.path_from_file(&self.path_of(item))
    }

    /// `path`, one of the file itself being written from it
    /// (`self::tests::Cache` → `tests::Cache`).
    fn path_from_file(&self, path: &[String]) -> String {
        let written = self.written(path);
        match written.strip_prefix("self::") {
            Some(path) => path.to_string(),
            None => written,
        }
    }

    /// `path` as [`super::names`] gives it: one of something a module of
    /// another file declares starts with [`FILE_MODULE`], for [`super::fqn`] to
    /// tell where that file is.
    pub(super) fn written(&self, path: &[String]) -> String {
        if self.is_of_file_module(path) {
            format!("{FILE_MODULE}::{}", path[1..].join("::"))
        } else {
            path.join("::")
        }
    }

    /// [`Items::written`] of what a `use` imports: a name alone is that of a
    /// crate, `::serde`.
    pub(super) fn written_import(&self, path: &[String]) -> String {
        match path {
            [name] if !is_path_keyword(name) => format!("::{name}"),
            _ => self.written(path),
        }
    }

    /// Whether `path` goes through a `mod util;` of the file.
    fn is_of_file_module(&self, path: &[String]) -> bool {
        (1..path.len().saturating_sub(1)).any(|end| {
            let around = self.by_path.get(&path[..end]);
            let module = around.and_then(|scope| self.scopes[*scope].modules.get(&path[end]));
            module.is_some_and(|module| self.declared[*module].is_file_module)
        })
    }

    /// What the node starting at byte `at` opens, if it is an item.
    pub(super) fn entered(&self, at: usize) -> Entered {
        self.entered.get(&at).copied().unwrap_or_default()
    }

    /// The scopes whose names `scope` sees, itself first: those around it up
    /// to its module.
    pub(super) fn seen_from(&self, scope: usize) -> impl Iterator<Item = usize> {
        let mut next = Some(scope);
        std::iter::from_fn(move || {
            let current = next?;
            next = self.scopes[current]
                .around
                .filter(|_| !self.scopes[current].is_module);
            Some(current)
        })
    }

    /// `scope` and all those around it, innermost first.
    pub(super) fn around(&self, scope: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(scope), |scope| self.scopes[*scope].around)
    }

    /// The module `scope` is in, itself if it is one.
    pub(super) fn module_of(&self, scope: usize) -> usize {
        self.seen_from(scope).last().unwrap_or(FILE)
    }

    /// The module of the file at `path`.
    pub(super) fn module_at(&self, path: &[String]) -> Option<usize> {
        let found = self.by_path.get(path).copied();
        found.filter(|scope| self.scopes[*scope].is_module)
    }

    /// The item declaring the type `block` is of, when the file does.
    pub(super) fn owner_of(&self, block: usize) -> Option<usize> {
        let (name, around) = self.blocks[block].type_path.split_last()?;
        let declaring = self.by_path.get(around)?;
        self.scopes[*declaring].types.get(name).copied()
    }

    /// The attributes of `item` and those of the `impl` block it is in.
    pub(super) fn attributes_of<'a>(&'a self, item: &'a Item) -> (&'a [String], &'a [String]) {
        let of_block = item
            .block
            .map_or(&[][..], |block| self.blocks[block].attributes.as_slice());
        (&item.attributes, of_block)
    }

    /// The names of the inline modules around the items of `scope`, outermost
    /// first.
    pub(super) fn modules_around(&self, scope: usize) -> Vec<String> {
        let modules = self.around(scope).map(|scope| &self.scopes[scope]);
        let mut modules: Vec<String> = modules
            .filter(|scope| scope.is_module && scope.around.is_some())
            .map(|scope| scope.name.clone())
            .collect();
        modules.reverse();
        modules
    }
}

/// The walk filling [`Items`].
struct Walk<'a> {
    source: &'a [u8],
    items: &'a mut Items,
}

impl Walk<'_> {
    fn text(&self, node: Node<'_>) -> String {
        node_text(node, self.source)
    }

    fn name_of(&self, node: Node<'_>) -> Option<String> {
        Some(self.text(node.child_by_field_name("name")?))
    }

    /// Visits what `node` holds: members of `block`, when there is one.
    fn children(&mut self, node: Node<'_>, scope: usize, block: Option<usize>) {
        let mut attributes = Vec::new();
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "attribute_item" => attributes.push(self.text(child)),
                "inner_attribute_item" => {
                    self.items.scopes[scope].is_test |= is_for_tests(&self.text(child));
                }
                "line_comment" | "block_comment" => {}
                _ => self.visit(child, scope, block, std::mem::take(&mut attributes)),
            }
        }
    }

    fn body(&mut self, node: Node<'_>, scope: usize, block: Option<usize>) {
        if let Some(body) = node.child_by_field_name("body") {
            self.children(body, scope, block);
        }
    }

    fn visit(
        &mut self,
        node: Node<'_>,
        scope: usize,
        block: Option<usize>,
        attributes: Vec<String>,
    ) {
        match node.kind() {
            "mod_item" => self.module(node, scope, attributes),
            "function_item" => {
                let Some(item) = self.add(node, scope, block, attributes) else {
                    return;
                };
                self.items.declared[item].is_function = true;
                let name = self.items.declared[item].name.clone();
                if block.is_none() {
                    self.items.scopes[scope]
                        .functions
                        .entry(name.clone())
                        .or_insert(item);
                }
                let inner = self.open(node, scope, block, name);
                self.body(node, inner, None);
            }
            "struct_item" | "enum_item" | "union_item" => {
                self.add_type(node, scope, attributes);
                // `[u8; { const N: usize = 4; N }]`.
                self.body(node, scope, None);
            }
            "trait_item" => {
                if let Some(item) = self.add_type(node, scope, attributes) {
                    let name = self.items.declared[item].name.clone();
                    let block = self.block(
                        node,
                        Block {
                            scope,
                            line: line_of(node),
                            self_type: SelfType::Named(vec![name.clone()]),
                            trait_path: Some(vec![name]),
                            is_trait: true,
                            attributes: Vec::new(),
                            type_path: Vec::new(),
                        },
                    );
                    self.body(node, scope, Some(block));
                }
            }
            "impl_item" => self.implementation(node, scope, attributes),
            // An associated type has no name of its own.
            "type_item" if block.is_none() => {
                self.add_type(node, scope, attributes);
            }
            "macro_definition" => {
                if let Some(item) = self.add(node, scope, None, attributes) {
                    let name = self.items.declared[item].name.clone();
                    self.items.macros.entry(name).or_default().push(item);
                }
            }
            "type_item" | "const_item" | "static_item" => {
                self.add(node, scope, block, attributes);
                self.children(node, scope, None);
            }
            "use_declaration" | "extern_crate_declaration" => {
                let scope = &mut self.items.scopes[scope];
                for binding in use_bindings(node, self.source) {
                    if binding.is_glob() {
                        scope.globs.push(binding);
                    } else if binding.is_unnamed() {
                        scope.unnamed.push(binding);
                    } else {
                        let name = binding.name.clone();
                        scope.bindings.entry(name).or_insert(binding);
                    }
                }
            }
            "function_signature_item" if block.is_none() => {
                let name = self.name_of(node);
                self.items.scopes[scope].foreign.extend(name);
            }
            "macro_invocation" => {
                let included = included_file(node, self.source);
                self.items.included.extend(included);
            }
            _ => self.children(node, scope, None),
        }
    }

    fn module(&mut self, node: Node<'_>, scope: usize, attributes: Vec<String>) {
        let is_test = attributes.iter().any(|attribute| is_for_tests(attribute));
        let has_body = node.child_by_field_name("body").is_some();
        let Some(item) = self.add(node, scope, None, attributes) else {
            return;
        };
        self.items.declared[item].is_file_module = !has_body;
        let name = self.items.declared[item].name.clone();
        self.items.scopes[scope]
            .modules
            .entry(name.clone())
            .or_insert(item);
        if has_body {
            let inner = self.open(node, scope, None, name);
            self.items.scopes[inner].is_module = true;
            self.items.scopes[inner].is_test |= is_test;
            self.body(node, inner, None);
        }
    }

    fn implementation(&mut self, node: Node<'_>, scope: usize, attributes: Vec<String>) {
        // `impl !Send for Disk` implements nothing.
        let implemented = node
            .child_by_field_name("trait")
            .filter(|_| !node.children(&mut node.walk()).any(|c| c.kind() == "!"));
        let block = self.block(
            node,
            Block {
                scope,
                line: line_of(node),
                self_type: SelfType::of_block(node, self.source),
                trait_path: implemented.and_then(|written| named_type_path(written, self.source)),
                is_trait: false,
                attributes,
                type_path: Vec::new(),
            },
        );
        self.body(node, scope, Some(block));
    }

    /// Adds the item `node` declares.
    fn add(
        &mut self,
        node: Node<'_>,
        scope: usize,
        block: Option<usize>,
        attributes: Vec<String>,
    ) -> Option<usize> {
        let named = node.child_by_field_name("name")?;
        let is_private = !has_visibility(node);
        let items = &mut *self.items;
        let place = items.declared.len();
        items.by_name.insert(named.start_byte(), place);
        items.entered.entry(node.start_byte()).or_default().item = Some(place);
        items.declared.push(Item {
            name: node_text(named, self.source),
            line: line_of(named),
            is_function: false,
            is_file_module: false,
            scope,
            block,
            is_private,
            attributes,
        });
        Some(place)
    }

    fn add_type(&mut self, node: Node<'_>, scope: usize, attributes: Vec<String>) -> Option<usize> {
        let item = self.add(node, scope, None, attributes)?;
        let name = self.items.declared[item].name.clone();
        self.items.scopes[scope].types.entry(name).or_insert(item);
        Some(item)
    }

    fn block(&mut self, node: Node<'_>, block: Block) -> usize {
        let place = self.items.blocks.len();
        self.items.blocks.push(block);
        let entered = self.items.entered.entry(node.start_byte());
        entered.or_default().block = Some(place);
        place
    }

    /// Opens the scope of a module, or of a function that may be a member of
    /// `block`.
    fn open(&mut self, node: Node<'_>, around: usize, block: Option<usize>, name: String) -> usize {
        let place = self.items.scopes.len();
        self.items.scopes.push(Scope {
            name,
            block,
            around: Some(around),
            is_test: self.items.scopes[around].is_test,
            ..Scope::default()
        });
        let entered = self.items.entered.entry(node.start_byte());
        entered.or_default().scope = Some(place);
        place
    }
}

/// Whether the item `node` is written with a `pub`.
pub(super) fn has_visibility(node: Node<'_>) -> bool {
    node.children(&mut node.walk())
        .any(|child| child.kind() == "visibility_modifier")
}

/// Whether an attribute compiles what it is on for the tests alone:
/// `#[cfg(test)]`, `#[cfg(all(test, unix))]`. `#[cfg_attr(test, …)]` only adds
/// attributes to it there.
fn is_for_tests(attribute: &str) -> bool {
    let attribute: String = attribute.split_whitespace().collect();
    attribute.split_once("[cfg(").is_some_and(|(_, condition)| {
        requires_test(condition.trim_end_matches(']').trim_end_matches(')'))
    })
}

/// Whether the `cfg` condition `written`, its spaces aside, holds for the
/// tests alone.
fn requires_test(written: &str) -> bool {
    let arguments = |name: &str| {
        let arguments = written.strip_prefix(name)?.strip_prefix('(')?;
        let mut depth = 0_usize;
        Some(arguments.split(move |c| {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            c == ',' && depth == 0
        }))
    };
    if let Some(mut all) = arguments("all") {
        return all.any(requires_test);
    }
    if let Some(any) = arguments("any") {
        let any: Vec<&str> = any.collect();
        return any.into_iter().all(requires_test);
    }
    written.trim_end_matches(')') == "test"
}

/// The path of `include!("dir/x.rs")`.
fn included_file(invocation: Node<'_>, source: &[u8]) -> Option<String> {
    let name = invocation.child_by_field_name("macro")?;
    if node_text(name, source) != "include" {
        return None;
    }
    let arguments = node_text(invocation, source);
    let argument = arguments.split_once('(')?.1.trim_start();
    let path = argument.strip_prefix('"')?.split('"').next()?;
    path.ends_with(".rs").then(|| path.to_string())
}
