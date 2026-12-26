use crate::models::ReferenceIntent;
use crate::pipeline::parser::utils::{is_capitalized, type_path};
use tree_sitter::Node;

/// Extract class inheritance (extends clause) from JavaScript class AST.
/// JavaScript doesn't have implements, so we only handle extends.
pub(crate) fn extract_class_inheritance_js(
    class_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let line = class_node.start_position().row + 1;
    let mut cursor = class_node.walk();
    let heritage = class_node
        .children(&mut cursor)
        .find(|child| child.kind() == "class_heritage");
    let parents = heritage
        .and_then(|heritage| heritage.named_child(0))
        .map(|parent| parent_types(parent, source));
    let extends = |parent| ReferenceIntent::Extends { parent, line };
    intents.extend(parents.into_iter().flatten().map(extends));
}

/// The types an `extends` or an `implements` clause names by `node`, each
/// with the names it is written after and without its type arguments:
/// `Repo<T>` → `Repo`, `models.Repo` → `models.Repo`. A call makes a subclass
/// of the classes it is given (`Timestamped(Base)`).
pub(crate) fn parent_types(node: Node<'_>, source: &[u8]) -> Vec<String> {
    match node.kind() {
        "call_expression" => {
            let Some(arguments) = node.child_by_field_name("arguments") else {
                return Vec::new();
            };
            let mut cursor = arguments.walk();
            arguments
                .named_children(&mut cursor)
                .flat_map(|argument| parent_types(argument, source))
                .filter(|parent| is_capitalized(parent.rsplit('.').next().unwrap_or(parent)))
                .collect()
        }
        "parenthesized_expression" | "as_expression" | "non_null_expression" => node
            .named_child(0)
            .map(|inner| parent_types(inner, source))
            .unwrap_or_default(),
        _ => type_path(node, source).into_iter().collect(),
    }
}
