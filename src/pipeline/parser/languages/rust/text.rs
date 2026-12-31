//! The text of the nodes of a Rust file, which every name is read from.

use crate::pipeline::parser::utils;
use tree_sitter::Node;

/// What a raw identifier starts with.
const RAW: &str = "r#";

/// The text of `node`, a name written as a raw identifier without its prefix:
/// `r#type` is the name `type`, as the module `type.rs` has it (issue #302).
/// What a string or a comment holds is no name.
pub(super) fn node_text(node: Node<'_>, source: &[u8]) -> String {
    let mut text = utils::node_text(node, source);
    let is_name = |at: usize| {
        let at = node.start_byte() + at;
        let read = node.descendant_for_byte_range(at, at + RAW.len());
        read.is_some_and(|read| read.start_byte() == at && read.kind().ends_with("identifier"))
    };
    let prefixes = text.rmatch_indices(RAW).map(|(at, _)| at);
    // The last one first, for the places of the others to stay.
    let prefixes: Vec<usize> = prefixes.filter(|at| is_name(*at)).collect();
    for at in prefixes {
        text.replace_range(at..at + RAW.len(), "");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_read_without_its_prefix() {
        for (source, expected) in [
            ("use r#type::r#fn;", "use type::fn;"),
            ("struct r#Mod<r#T>(r#T);", "struct Mod<T>(T);"),
            ("run!(r#type::r#fn());", "run!(type::fn());"),
            ("f(for#x);", "f(for#x);"),
            // No names.
            (
                "f(r#\"r#type\"#, \"r#type\"); // r#type",
                "f(r#\"r#type\"#, \"r#type\"); // r#type",
            ),
        ] {
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_rust::LANGUAGE.into())
                .expect("rust grammar");
            let tree = parser.parse(source, None).expect("parse");
            let read = node_text(tree.root_node(), source.as_bytes());
            assert_eq!(read, expected);
        }
    }
}
