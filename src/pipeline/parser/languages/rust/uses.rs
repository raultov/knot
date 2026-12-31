//! The names the `use` declarations of a Rust file bring in, a glob import
//! (`use super::*;`) being kept under the name [`GLOB`].

use super::text::node_text;
use tree_sitter::Node;

/// The [`UseBinding::name`] of a glob import: `use super::*;` is the
/// binding `*` of the path `super`.
pub(crate) const GLOB: &str = "*";

/// A name a `use` declaration binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UseBinding {
    /// The name bound: the last segment, the alias of `as`, or [`GLOB`].
    /// `_` binds none, but brings the trait it names in scope.
    pub(super) name: String,
    /// The path as written, segment by segment (`["super", "Model"]`); for
    /// a glob, the module whose names it brings in (`["super"]`).
    pub(super) path: Vec<String>,
    /// Whether other modules see it: `pub use`, `pub(crate) use`.
    pub(super) is_reexport: bool,
    pub(super) line: usize,
}

impl UseBinding {
    pub(super) fn is_glob(&self) -> bool {
        self.name == GLOB
    }

    pub(super) fn is_unnamed(&self) -> bool {
        self.name == "_"
    }
}

/// What the declaration `item`, a `use` or an `extern crate`, binds.
pub(super) fn use_bindings(item: Node<'_>, source: &[u8]) -> Vec<UseBinding> {
    let mut found = Vec::new();
    if let Some(argument) = item.child_by_field_name("argument") {
        collect_use_clause(argument, source, &[], &mut found);
    }
    // `extern crate core as std;`
    if let Some(name) = item.child_by_field_name("name") {
        let bound = item.child_by_field_name("alias").unwrap_or(name);
        let path = vec![node_text(name, source)];
        found.push((bound, node_text(bound, source), path));
    }
    let is_reexport = super::items::has_visibility(item);
    let bindings = found.into_iter().map(|(node, name, path)| UseBinding {
        name,
        path,
        is_reexport,
        line: node.start_position().row + 1,
    });
    bindings.collect()
}

/// The node, the name and the path of what one use clause binds, under
/// `prefix`.
fn collect_use_clause<'t>(
    node: Node<'t>,
    source: &[u8],
    prefix: &[String],
    out: &mut Vec<(Node<'t>, String, Vec<String>)>,
) {
    let joined = |path: Node<'_>| -> Vec<String> {
        prefix
            .iter()
            .cloned()
            .chain(segments(&node_text(path, source)))
            .collect()
    };
    match node.kind() {
        // `use crate::model::{self};` binds `model`.
        "self" if !prefix.is_empty() => {
            out.extend(
                prefix
                    .last()
                    .map(|name| (node, name.clone(), prefix.to_vec())),
            );
        }
        "identifier" | "scoped_identifier" => {
            let path = joined(node);
            if let Some(name) = path.last().filter(|name| !is_path_keyword(name)) {
                out.push((node, name.clone(), path));
            }
        }
        "use_as_clause" => {
            if let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) {
                let mut path = joined(path);
                // `use crate::model::{self as shapes};`
                path.pop_if(|last| last == "self" && !prefix.is_empty());
                out.push((node, node_text(alias, source), path));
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
            out.push((node, GLOB.to_string(), path));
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

/// What the paths through a module of another file (`mod util;`) start with
/// ([`super::names`]): `mod` alone may be the name `r#mod`.
pub(super) const FILE_MODULE: &str = "mod;";

/// Whether a path starting with `segment` is one from the file or its crate.
pub(super) fn is_path_keyword(segment: &str) -> bool {
    matches!(segment, "self" | "super" | "crate" | "$crate" | FILE_MODULE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names `source` binds at its top level, each with its path.
    fn bindings(source: &str) -> Vec<(String, String)> {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("rust grammar");
        let tree = parser.parse(source, None).expect("parse");
        let root = tree.root_node();
        root.named_children(&mut root.walk())
            .flat_map(|item| use_bindings(item, source.as_bytes()))
            .map(|binding| (binding.name, binding.path.join("::")))
            .collect()
    }

    #[test]
    fn names_are_bound_to_their_path() {
        let source = "\
use super::Model;
use crate::a::{b::Config as Cfg, Other, self};
use crate::c::{self as see, *};
use std::collections::*;
pub(crate) use self::inner::{Deep, more::{Deeper}};
use crate::Hidden as _;
extern crate alloc;
extern crate core as base;
";
        assert_eq!(
            bindings(source),
            [
                ("Model", "super::Model"),
                ("Cfg", "crate::a::b::Config"),
                ("Other", "crate::a::Other"),
                ("a", "crate::a"),
                ("see", "crate::c"),
                ("*", "crate::c"),
                ("*", "std::collections"),
                ("Deep", "self::inner::Deep"),
                ("Deeper", "self::inner::more::Deeper"),
                ("_", "crate::Hidden"),
                ("alloc", "alloc"),
                ("base", "core"),
            ]
            .map(|(name, path)| (name.to_string(), path.to_string()))
        );
    }
}
