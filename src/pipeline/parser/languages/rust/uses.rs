//! The names `use` declarations bring into a module, so that the self type
//! of an `impl` block written in another file than its type
//! (`use super::Model; impl Model { … }` in `src/model/ops.rs`) is
//! qualified by the module declaring it (issue #91). A glob import
//! (`use super::*;`) is kept under the name [`GLOB`], and the self types
//! written as a path (`impl super::Model { … }`) are collected too
//! (issue #107).

use super::impls::{impl_blocks, named_type_path};
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// The [`UseBinding::name`] of a glob import: `use super::*;` is the
/// binding `*` of the path `super`.
pub(super) const GLOB: &str = "*";

/// A name a `use` declaration binds in a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UseBinding {
    /// The inline module path the declaration sits in (`""`: the file's
    /// top level, `"outer::inner"`), as entities record theirs.
    pub(super) module: String,
    /// The name bound: the last segment, the alias of `as`, or [`GLOB`].
    pub(super) name: String,
    /// The path as written, segment by segment (`["super", "Model"]`); for
    /// a glob, the module whose names it brings in (`["super"]`).
    pub(super) path: Vec<String>,
    /// Whether other modules see it: `pub use`, `pub(crate) use`.
    pub(super) is_reexport: bool,
}

/// An `impl` block whose self type is written as a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ImplPath {
    pub(super) start_line: usize,
    pub(super) end_line: usize,
    /// The self type as written, segment by segment (`["super", "Model"]`).
    pub(super) path: Vec<String>,
}

/// Every `impl` block under `root` whose self type is a path
/// (`impl super::Model`, `impl Trait for crate::model::Model<T>`).
pub(super) fn collect_impl_paths(root: Node<'_>, source: &[u8]) -> Vec<ImplPath> {
    impl_blocks(root)
        .into_iter()
        .filter_map(|block| {
            let path = named_type_path(block.child_by_field_name("type")?, source)?;
            Some(ImplPath {
                start_line: block.start_position().row + 1,
                end_line: block.end_position().row + 1,
                path,
            })
            .filter(|found| found.path.len() > 1)
        })
        .collect()
}

/// Every name the module-level `use` declarations under `root` bind: those
/// of the file and of its inline `mod` blocks, not those of function
/// bodies. A glob import binds [`GLOB`].
pub(super) fn collect_use_bindings(root: Node<'_>, source: &[u8]) -> Vec<UseBinding> {
    let mut bindings = Vec::new();
    collect_in_module(root, source, "", &mut bindings);
    bindings
}

fn collect_in_module(items: Node<'_>, source: &[u8], module: &str, out: &mut Vec<UseBinding>) {
    let mut cursor = items.walk();
    for item in items.named_children(&mut cursor) {
        match item.kind() {
            "use_declaration" => {
                let is_reexport = item
                    .children(&mut item.walk())
                    .any(|child| child.kind() == "visibility_modifier");
                let found = use_clause_bindings(item, source);
                out.extend(found.into_iter().map(|(name, path)| UseBinding {
                    module: module.to_string(),
                    name,
                    path,
                    is_reexport,
                }));
            }
            "mod_item" => {
                let name = item.child_by_field_name("name");
                let body = item.child_by_field_name("body");
                if let (Some(name), Some(body)) = (name, body) {
                    let name = node_text(name, source);
                    let inner = if module.is_empty() {
                        name.to_string()
                    } else {
                        format!("{module}::{name}")
                    };
                    collect_in_module(body, source, &inner, out);
                }
            }
            _ => {}
        }
    }
}

/// The `(name, path)` pairs the `use` declaration `item` binds.
pub(super) fn use_clause_bindings(item: Node<'_>, source: &[u8]) -> Vec<(String, Vec<String>)> {
    let mut found = Vec::new();
    if let Some(argument) = item.child_by_field_name("argument") {
        collect_use_clause(argument, source, &[], &mut found);
    }
    found
}

/// The `(name, path)` pairs one use clause binds, under `prefix`.
fn collect_use_clause(
    node: Node<'_>,
    source: &[u8],
    prefix: &[String],
    out: &mut Vec<(String, Vec<String>)>,
) {
    let joined = |path: Node<'_>| -> Vec<String> {
        prefix
            .iter()
            .cloned()
            .chain(segments(&node_text(path, source)))
            .collect()
    };
    match node.kind() {
        "identifier" | "scoped_identifier" => {
            let path = joined(node);
            if let Some(name) = path.last().filter(|n| !is_path_keyword(n)) {
                out.push((name.clone(), path));
            }
        }
        "use_as_clause" => {
            if let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) {
                out.push((node_text(alias, source).to_string(), joined(path)));
            }
        }
        "scoped_use_list" => {
            let inner = node
                .child_by_field_name("path")
                .map_or_else(|| prefix.to_vec(), joined);
            if let Some(list) = node.child_by_field_name("list") {
                collect_use_clause(list, source, &inner, out);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_use_clause(child, source, prefix, out);
            }
        }
        "use_wildcard" => {
            let text = node_text(node, source);
            let module = text.trim_end_matches('*').trim_end_matches("::");
            let path = prefix.iter().cloned().chain(segments(module)).collect();
            out.push((GLOB.to_string(), path));
        }
        _ => {}
    }
}

pub(super) fn segments(path: &str) -> impl Iterator<Item = String> + '_ {
    path.split("::")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn is_path_keyword(segment: &str) -> bool {
    matches!(segment, "self" | "super" | "crate")
}

/// The crate-relative path `path` names from the module `current`
/// (crate-relative segments), when it stays in the crate: it starts with
/// `crate`, `self` or `super`. `None` for another crate or a `super` above
/// the crate root.
pub(super) fn crate_relative_path(path: &[String], current: &[String]) -> Option<Vec<String>> {
    let (first, rest) = path.split_first()?;
    let (mut resolved, rest) = match first.as_str() {
        "crate" => (Vec::new(), rest),
        "self" => (current.to_vec(), rest),
        "super" => (current.to_vec(), path),
        _ => return None,
    };
    for segment in rest {
        if segment == "super" {
            resolved.pop()?;
        } else {
            resolved.push(segment.clone());
        }
    }
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings(source: &str) -> Vec<(String, String, String)> {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("rust grammar");
        let tree = parser.parse(source, None).expect("parse");
        collect_use_bindings(tree.root_node(), source.as_bytes())
            .into_iter()
            .map(|b| (b.module, b.name, b.path.join("::")))
            .collect()
    }

    #[test]
    fn use_bindings_by_module() {
        let source = "\
use super::Model;
use crate::a::{b::Config as Cfg, Other, self};
use std::collections::*;
pub(crate) use self::inner::{Deep, more::{Deeper}};
mod tests {
    use super::Model as M;
    fn f() { use crate::Hidden; }
}
mod outer;
";
        assert_eq!(
            bindings(source),
            [
                ("", "Model", "super::Model"),
                ("", "Cfg", "crate::a::b::Config"),
                ("", "Other", "crate::a::Other"),
                ("", "*", "std::collections"),
                ("", "Deep", "self::inner::Deep"),
                ("", "Deeper", "self::inner::more::Deeper"),
                ("tests", "M", "super::Model"),
            ]
            .map(|(m, n, p)| (m.to_string(), n.to_string(), p.to_string()))
        );
    }

    /// Issue #107: a glob keeps the module it brings in, also inside a
    /// use list.
    #[test]
    fn glob_imports_bind_the_glob_name() {
        assert_eq!(
            bindings("use super::*;\nuse crate::{a::*, b::{self, *}};\n"),
            [
                ("", "*", "super"),
                ("", "*", "crate::a"),
                ("", "*", "crate::b"),
            ]
            .map(|(m, n, p)| (m.to_string(), n.to_string(), p.to_string()))
        );
    }

    /// Issue #107: only the impl blocks whose self type is a path.
    #[test]
    fn impl_paths_are_the_path_qualified_self_types() {
        let source = "\
impl super::Model {
    fn a(&self) {}
}
impl Plain {}
impl<T> fmt::Display for crate::model::Wrapper<T> {
    fn fmt(&self) {}
}
";
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("rust grammar");
        let tree = parser.parse(source, None).expect("parse");
        let mut found: Vec<(usize, usize, String)> =
            collect_impl_paths(tree.root_node(), source.as_bytes())
                .into_iter()
                .map(|i| (i.start_line, i.end_line, i.path.join("::")))
                .collect();
        found.sort();
        assert_eq!(
            found,
            [
                (1, 3, "super::Model".to_string()),
                (5, 7, "crate::model::Wrapper".to_string()),
            ]
        );
    }

    #[test]
    fn crate_relative_paths() {
        let path = |p: &str| -> Vec<String> { p.split("::").map(str::to_string).collect() };
        let current = path("model::ops");
        let resolve = |p: &str| crate_relative_path(&path(p), &current).map(|r| r.join("::"));
        assert_eq!(resolve("super::Model").as_deref(), Some("model::Model"));
        assert_eq!(resolve("super::super::Root").as_deref(), Some("Root"));
        assert_eq!(
            resolve("crate::decoy::Model").as_deref(),
            Some("decoy::Model")
        );
        assert_eq!(
            resolve("self::inner::T").as_deref(),
            Some("model::ops::inner::T")
        );
        assert_eq!(resolve("super::super::super::Gone"), None);
        assert_eq!(resolve("serde::Serialize"), None);
    }
}
