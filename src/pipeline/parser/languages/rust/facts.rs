//! What a Rust file writes for the calls of other files, before its paths are
//! qualified ([`crate::models::RustFileFacts`]).

use std::collections::BTreeSet;

use super::impls::{named_type_path, type_parameters};
use super::uses::{GLOB, use_clause_bindings};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// The crates whose globs bring in no trait of the index.
const STD_CRATES: &[&str] = &["std", "core", "alloc"];

/// A method of a trait: a default one, or one of an `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TraitMethod {
    pub(super) trait_name: String,
    /// The type of the `impl` block, `None` for a default method.
    pub(super) self_type: Option<SelfType>,
    /// The name and line of the method, `None` for the block itself.
    pub(super) method: Option<(String, usize)>,
}

/// The self type of an `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SelfType {
    /// The path written, segment by segment.
    Path(Vec<String>),
    /// `str`, `u8`.
    Primitive(String),
    /// A type parameter of the block or a type without a name (`[u8]`).
    Any,
}

/// The facts of a file, as written.
#[derive(Debug, Default)]
pub(super) struct WrittenFacts {
    /// The functions its `extern` blocks declare.
    pub(super) foreign: BTreeSet<String>,
    pub(super) exports: Vec<Export>,
    /// See [`crate::models::RustFileFacts::imported`].
    pub(super) imported: BTreeSet<String>,
    pub(super) trait_methods: Vec<TraitMethod>,
    pub(super) included_sources: Vec<IncludedSource>,
}

/// A function exported to another language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Export {
    /// See [`crate::models::LanguageFamily::of_export`].
    pub(super) language: &'static str,
    /// The name that language calls it by.
    pub(super) symbol: String,
    pub(super) name: String,
    pub(super) line: usize,
}

/// A file compiled as a part of this one or of a module below it, wherever it
/// is: `#[path = "x.rs"] mod x;`, `include!("x.rs")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IncludedSource {
    /// The path written.
    path: String,
    /// The inline modules around a `#[path]`, outermost first, each a
    /// directory the path is read from.
    modules: Vec<String>,
}

impl IncludedSource {
    /// Its repo-relative path, `file` being that of the file naming it.
    /// `None` for one outside the repository.
    pub(super) fn path_from(&self, file: &str) -> Option<String> {
        let (directory, name) = file.rsplit_once('/').unwrap_or(("", file));
        let mut path: Vec<&str> = directory.split('/').filter(|s| !s.is_empty()).collect();
        let stem = name.strip_suffix(".rs").unwrap_or(name);
        if !self.modules.is_empty() && !matches!(stem, "mod" | "lib" | "main") {
            path.push(stem);
        }
        path.extend(self.modules.iter().map(String::as_str));
        if self.path.starts_with('/') {
            return None;
        }
        for segment in self.path.split(['/', '\\']) {
            match segment {
                "" | "." => {}
                ".." => {
                    path.pop()?;
                }
                segment => path.push(segment),
            }
        }
        Some(path.join("/"))
    }
}

pub(super) fn collect_facts(root: Node<'_>, source: &[u8]) -> WrittenFacts {
    let mut facts = WrittenFacts::default();
    // Each node with the number of inline modules around it.
    let mut stack = vec![(root, 0_usize)];
    while let Some((node, modules)) = stack.pop() {
        facts.read(node, modules, source);
        let modules = modules + usize::from(node.kind() == "mod_item");
        let mut cursor = node.walk();
        stack.extend(
            node.named_children(&mut cursor)
                .map(|child| (child, modules)),
        );
    }
    facts
}

impl WrittenFacts {
    fn read(&mut self, node: Node<'_>, modules: usize, source: &[u8]) {
        let text = |node: Node<'_>| node_text(node, source).to_string();
        let name = || node.child_by_field_name("name").map(text);
        match node.kind() {
            "use_declaration" => {
                for (name, path) in use_clause_bindings(node, source) {
                    self.add_import(name, path, modules);
                }
            }
            "foreign_mod_item" => self.foreign.extend(
                items_of(node, "function_signature_item")
                    .into_iter()
                    .filter_map(|function| function.child_by_field_name("name").map(text)),
            ),
            "function_item" => {
                if let Some(name) = name() {
                    self.exports.extend(exports_of(node, &name, source));
                }
            }
            // The methods of a trait the file declares are callable in it.
            "trait_item" => {
                if let Some(name) = name() {
                    self.imported.insert(name.clone());
                    self.add_methods(node, &name, None, source);
                }
            }
            "impl_item" => self.add_impl(node, source),
            "mod_item" if node.child_by_field_name("body").is_none() => {
                let modules = inline_modules_around(node, source);
                self.included_sources.extend(
                    attributes_of(node, source)
                        .iter()
                        .filter_map(|attribute| attribute_value(attribute, "path"))
                        .filter(|path| path.ends_with(".rs"))
                        .map(|path| IncludedSource {
                            path,
                            modules: modules.clone(),
                        }),
                );
            }
            "macro_invocation" => self
                .included_sources
                .extend(included_file(node, source).map(|path| IncludedSource {
                    path,
                    modules: Vec::new(),
                })),
            _ => {}
        }
    }

    fn add_import(&mut self, name: String, path: Vec<String>, modules: usize) {
        if name != GLOB {
            self.imported.extend(path.last().cloned());
            self.imported.insert(name);
            return;
        }
        // `use super::*;` in an inline module: the file itself.
        let in_file = path.len() <= modules && path.iter().all(|segment| segment == "super");
        let is_std = path
            .first()
            .is_some_and(|name| STD_CRATES.contains(&name.as_str()));
        if !in_file && !is_std {
            self.imported.insert(name);
        }
    }

    /// An `impl Trait for Type` block and the methods it defines.
    fn add_impl(&mut self, block: Node<'_>, source: &[u8]) {
        let Some(trait_name) = block
            .child_by_field_name("trait")
            .filter(|node| node.prev_sibling().is_none_or(|s| s.kind() != "!"))
            .and_then(|node| named_type_path(node, source)?.pop())
        else {
            return;
        };
        let Some(written) = block.child_by_field_name("type") else {
            return;
        };
        // `impl Write for &Sink` gives `write` to a `Sink`, not to any type.
        let mut written = written;
        while let Some(referred) = written
            .child_by_field_name("type")
            .filter(|_| written.kind() == "reference_type")
        {
            written = referred;
        }
        let self_type = match named_type_path(written, source) {
            Some(path) if path.len() == 1 && type_parameters(block, source).contains(&path[0]) => {
                SelfType::Any
            }
            Some(path) => SelfType::Path(path),
            None if written.kind() == "primitive_type" => {
                SelfType::Primitive(node_text(written, source).to_string())
            }
            None => SelfType::Any,
        };
        self.trait_methods.push(TraitMethod {
            trait_name: trait_name.clone(),
            self_type: Some(self_type.clone()),
            method: None,
        });
        self.add_methods(block, &trait_name, Some(self_type), source);
    }

    fn add_methods(
        &mut self,
        block: Node<'_>,
        trait_name: &str,
        self_type: Option<SelfType>,
        source: &[u8],
    ) {
        for function in items_of(block, "function_item") {
            if let Some(name) = function.child_by_field_name("name") {
                self.trait_methods.push(TraitMethod {
                    trait_name: trait_name.to_string(),
                    self_type: self_type.clone(),
                    method: Some((
                        node_text(name, source).to_string(),
                        function.start_position().row + 1,
                    )),
                });
            }
        }
    }
}

/// The items of that kind in the body of `block`.
fn items_of<'t>(block: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let Some(body) = block.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter(|item| item.kind() == kind)
        .collect()
}

/// The attributes written before `item`, the nearest first. tree-sitter makes
/// them *previous siblings* of the item they decorate; any other sibling ends
/// them.
pub(super) fn attributes_of(item: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut attributes = Vec::new();
    let mut sibling = item.prev_sibling();
    while let Some(node) = sibling {
        match node.kind() {
            "attribute_item" | "inner_attribute_item" => {
                attributes.push(node_text(node, source).to_string());
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = node.prev_sibling();
    }
    attributes
}

/// Whether only the module of the function `node`, and those below it, can
/// call it: it has no `pub` and is not a method of a trait, whose visibility
/// is the trait's (issue #206).
pub(crate) fn is_private_function(node: Node<'_>) -> bool {
    let has_visibility = node
        .children(&mut node.walk())
        .any(|child| child.kind() == "visibility_modifier");
    let is_trait_method = node
        .parent()
        .and_then(|body| body.parent())
        .is_some_and(|block| {
            block.kind() == "trait_item"
                || (block.kind() == "impl_item" && block.child_by_field_name("trait").is_some())
        });
    !has_visibility && !is_trait_method
}

/// The languages `function` is exported to and the name each calls it by:
/// C (`#[no_mangle]`, `#[export_name = "x"]`), Python (`#[pyfunction]`, the
/// methods of a `#[pymethods]` block) and JavaScript (`#[wasm_bindgen]`,
/// `#[napi]`, on the function or on its block).
fn exports_of(function: Node<'_>, name: &str, source: &[u8]) -> Vec<Export> {
    let own = attributes_of(function, source);
    let block = function
        .parent()
        .and_then(|body| body.parent())
        .filter(|block| block.kind() == "impl_item")
        .map(|block| attributes_of(block, source))
        .unwrap_or_default();
    let has = |attributes: &[String], names: &[&str]| {
        attributes
            .iter()
            .any(|attribute| words(attribute).any(|word| names.contains(&word)))
    };
    let bindings = ["wasm_bindgen", "napi"];
    let renamed = own
        .iter()
        .find_map(|attribute| attribute_value(attribute, "export_name"));
    let to_c = renamed.or_else(|| has(&own, &["no_mangle"]).then(|| name.to_string()));
    let to_python = has(&own, &["pyfunction"]) || has(&block, &["pymethods"]);
    let to_javascript = has(&own, &bindings) || has(&block, &bindings);
    [
        ("c", to_c),
        ("python", to_python.then(|| name.to_string())),
        ("javascript", to_javascript.then(|| name.to_string())),
    ]
    .into_iter()
    .filter_map(|(language, symbol)| {
        Some(Export {
            language,
            symbol: symbol?,
            name: name.to_string(),
            line: function.start_position().row + 1,
        })
    })
    .collect()
}

/// The identifiers of `text`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// The string an attribute gives `key`: `x.rs` for `path` in
/// `#[path = "x.rs"]` and `#[cfg_attr(unix, path = "x.rs")]`.
fn attribute_value(attribute: &str, key: &str) -> Option<String> {
    attribute.match_indices(key).find_map(|(at, _)| {
        let is_word = !attribute[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let value = attribute[at + key.len()..]
            .trim_start()
            .strip_prefix('=')
            .filter(|_| is_word)?
            .trim_start()
            .strip_prefix('"')?;
        Some(value.split_once('"')?.0.to_string())
    })
}

/// The names of the inline modules around `item`, outermost first.
fn inline_modules_around(item: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut modules = Vec::new();
    let mut around = item.parent();
    while let Some(node) = around {
        if node.kind() == "mod_item"
            && let Some(name) = node.child_by_field_name("name")
        {
            modules.insert(0, node_text(name, source).to_string());
        }
        around = node.parent();
    }
    modules
}

/// The path of `include!("dir/x.rs")`.
fn included_file(invocation: Node<'_>, source: &[u8]) -> Option<String> {
    let name = invocation.child_by_field_name("macro")?;
    if &*node_text(name, source) != "include" {
        return None;
    }
    let arguments = node_text(invocation, source);
    let argument = arguments.split_once('(')?.1.trim_start();
    let path = argument.strip_prefix('"')?.split('"').next()?;
    path.ends_with(".rs").then(|| path.to_string())
}
