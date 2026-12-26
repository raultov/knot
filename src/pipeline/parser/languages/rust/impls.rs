//! What the header of an `impl` block says: the type its members are named
//! after, so that `impl Foo { fn new() }` declares `Foo::new`.

use super::uses::segments;
use crate::pipeline::parser::utils::node_text;
use tree_sitter::Node;

/// The type an `impl` block is of, as the block writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SelfType {
    /// The path of a type, its generic arguments aside.
    Named(Vec<String>),
    /// That of the type or trait behind a reference, a pointer or a `dyn`:
    /// `&Disk`, `dyn Store`.
    Behind(Vec<String>),
    /// A type parameter of the block: `impl<T> Store for T`.
    Parameter(String),
    /// `str`, `u8`.
    Primitive(String),
    /// Any other one, by its text: `[u8]`, `(A,B)`.
    Unnamed(String),
}

impl SelfType {
    /// The type of the `impl_item` `block`.
    pub(super) fn of_block(block: Node<'_>, source: &[u8]) -> Self {
        let Some(header) = block.child_by_field_name("type") else {
            return Self::Unnamed(String::new());
        };
        let written = peeled(header);
        let is_behind = written != header;
        match named_type_path(written, source) {
            Some(path) if path.len() == 1 && type_parameters(block, source).contains(&path[0]) => {
                Self::Parameter(path.concat())
            }
            Some(path) if is_behind => Self::Behind(path),
            Some(path) => Self::Named(path),
            None if written.kind() == "primitive_type" => {
                Self::Primitive(node_text(written, source))
            }
            None => Self::Unnamed(node_text(written, source).split_whitespace().collect()),
        }
    }

    /// The name its members are written after.
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Named(path) | Self::Behind(path) => path.last().map_or("", String::as_str),
            Self::Parameter(name) | Self::Primitive(name) | Self::Unnamed(name) => name,
        }
    }
}

/// The type behind the references, the pointers or the `dyn` that `written`
/// is, itself when it is none.
pub(super) fn peeled(written: Node<'_>) -> Node<'_> {
    let behind = match written.kind() {
        "reference_type" | "pointer_type" => written.child_by_field_name("type"),
        "dynamic_type" => written.child_by_field_name("trait"),
        // `dyn Store + Send`.
        "bounded_type" => written.named_child(0),
        _ => None,
    };
    behind.map_or(written, peeled)
}

/// The path a type or trait is named by, its generic arguments aside;
/// `None` for one without a name (`&Disk`, `[u8]`) or behind another
/// (`<T as Load>::Item`).
pub(super) fn named_type_path(node: Node<'_>, source: &[u8]) -> Option<Vec<String>> {
    let named = match node.kind() {
        "generic_type" => node.child_by_field_name("type")?,
        _ => node,
    };
    let path: Vec<String> = match named.kind() {
        "type_identifier" | "identifier" => vec![node_text(named, source)],
        "scoped_type_identifier" | "scoped_identifier" => {
            // `crate::Ring::<u8>::Item`.
            let mut path = match named.child_by_field_name("path") {
                None => Vec::new(),
                Some(scope) => match scope.kind() {
                    "bracketed_type" => return None,
                    "crate" | "self" | "super" | "metavariable" => {
                        segments(&node_text(scope, source)).collect()
                    }
                    _ => named_type_path(scope, source)?,
                },
            };
            path.push(node_text(named.child_by_field_name("name")?, source));
            path
        }
        _ => return None,
    };
    Some(path)
}

/// The names of the generic parameters `block` declares.
fn type_parameters(block: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(parameters) = block.child_by_field_name("type_parameters") else {
        return Vec::new();
    };
    let mut cursor = parameters.walk();
    parameters
        .named_children(&mut cursor)
        .filter_map(|parameter| parameter.child_by_field_name("name"))
        .map(|name| node_text(name, source))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_of_a_block_as_written() {
        let path = |path: &str| segments(path).collect::<Vec<String>>();
        for (header, expected) in [
            ("impl Disk", SelfType::Named(path("Disk"))),
            ("impl Store for Disk", SelfType::Named(path("Disk"))),
            (
                "impl<T> a::Store<T> for crate::model::Disk<T>",
                SelfType::Named(path("crate::model::Disk")),
            ),
            (
                "impl Store for &'a mut Disk",
                SelfType::Behind(path("Disk")),
            ),
            (
                "impl Store for *const Disk<u8>",
                SelfType::Behind(path("Disk")),
            ),
            ("impl dyn Store", SelfType::Behind(path("Store"))),
            (
                "impl Load for dyn crate::Store + Send",
                SelfType::Behind(path("crate::Store")),
            ),
            ("impl<T> Store for T", SelfType::Parameter("T".to_string())),
            ("impl<T> Store for &T", SelfType::Parameter("T".to_string())),
            ("impl Store for str", SelfType::Primitive("str".to_string())),
            ("impl Store for [u8]", SelfType::Unnamed("[u8]".to_string())),
            (
                "impl Store for (Disk, u8)",
                SelfType::Unnamed("(Disk,u8)".to_string()),
            ),
            (
                "impl Store for <T as Load>::Item",
                SelfType::Unnamed("<TasLoad>::Item".to_string()),
            ),
        ] {
            let source = format!("{header} {{}}\n");
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_rust::LANGUAGE.into())
                .expect("rust grammar");
            let tree = parser.parse(&source, None).expect("parse");
            let block = tree.root_node().named_child(0).expect("a block");
            let found = SelfType::of_block(block, source.as_bytes());
            assert_eq!(found, expected, "{header}");
        }
    }
}
