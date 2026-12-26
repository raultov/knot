//! The objects a Kotlin file writes without declaring a class for them:
//! `object : Task { … }`. Each is a type of its own, whose members are named
//! after it and make their own calls (issue #239).

use tree_sitter::Node;

use super::{child_of_kind, extract_delegation_specifiers};
use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::context::compute_fqn_and_context;
use crate::pipeline::parser::extractor::FileContext;
use crate::pipeline::parser::utils::{last_line, node_text};

/// The name every one of them has.
const ANONYMOUS: &str = "<anonymous>";

/// How the FQNs of the members of `object` name it.
pub(crate) fn object_name(object: Node<'_>) -> String {
    format!("<anonymous@{}>", object.start_position().row + 1)
}

/// The function or the property around `object`, in the same class: one that
/// is an entity, and no variable of a function.
pub(crate) fn declaration_around(object: Node<'_>, source: &[u8]) -> Option<String> {
    let around = std::iter::successors(object.parent(), Node::parent).take_while(|node| {
        !matches!(
            node.kind(),
            "class_declaration" | "object_declaration" | "companion_object" | "object_literal"
        )
    });
    let is_of_function = |node: Node<'_>| {
        let parent = node.parent().map_or("", |parent| parent.kind());
        !matches!(parent, "source_file" | "class_body" | "enum_class_body")
    };
    let mut names = around.filter_map(|node| match node.kind() {
        "function_declaration" => node.child_by_field_name("name"),
        "property_declaration" if !is_of_function(node) => {
            let variable = child_of_kind(node, &["variable_declaration"])?;
            child_of_kind(variable, &["identifier"])
        }
        _ => None,
    });
    names.next().map(|name| node_text(name, source))
}

/// Whether `node` declares a member of an object without a class, which is an
/// entity.
pub(super) fn is_member_of_object(node: Node<'_>) -> bool {
    let is_member = matches!(
        node.kind(),
        "function_declaration" | "property_declaration" | "class_declaration"
    );
    is_member
        && node
            .parent()
            .filter(|body| body.kind() == "class_body")
            .and_then(|body| body.parent())
            .is_some_and(|object| object.kind() == "object_literal")
}

/// Adds the objects written below `node` to `entities`, each with the types
/// it is made from.
pub(crate) fn add_objects(
    node: Node<'_>,
    file: &FileContext<'_>,
    entities: &mut Vec<ParsedEntity>,
) {
    if node.kind() == "object_literal" {
        entities.push(object_entity(node, file));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        add_objects(child, file, entities);
    }
}

fn object_entity(object: Node<'_>, file: &FileContext<'_>) -> ParsedEntity {
    let own_name = object_name(object);
    let named = match declaration_around(object, file.source) {
        Some(declaration) => format!("{declaration}.{own_name}"),
        None => own_name,
    };
    let kind = EntityKind::KotlinObject;
    let (fqn, class) = compute_fqn_and_context(&named, &kind, object.start_byte(), file.classes());
    let class_fqn = fqn.strip_suffix(&format!(".{named}")).map(str::to_string);
    let packaged = |path: String| match file.package() {
        Some(package) => format!("{package}.{path}"),
        None => path,
    };
    let mut entity = ParsedEntity::new(
        ANONYMOUS,
        kind,
        packaged(fqn),
        None,
        None,
        file.lang_name,
        file.file_path,
        object.start_position().row + 1,
        last_line(object),
        class,
        file.repo_name,
    );
    entity.enclosing_class_fqn = class_fqn.map(packaged);
    if let Some(specifiers) = child_of_kind(object, &["delegation_specifiers"]) {
        extract_delegation_specifiers(
            specifiers,
            file.source,
            &mut entity.reference_intents,
            false,
        );
    }
    entity
}

#[cfg(test)]
mod tests {
    use crate::models::EntityKind;
    use crate::pipeline::parser::test_utils::{collect_implements, parse_repo};

    /// Every object is an entity, with the types it is made from, in the
    /// declaration around it.
    #[test]
    fn an_object_is_an_entity() {
        let source = "package qa\n\
            class Foo {\n\
            \u{20}   val field = object : Iface {}\n\
            \u{20}   fun bar() {\n\
            \u{20}       val x = object : Iface by other { fun foo() {} }\n\
            \u{20}       val y = object { fun foo() {} }\n\
            \u{20}   }\n\
            }\n";
        let entities = parse_repo(&[("Foo.kt", source)]);
        let mut objects: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::KotlinObject)
            .inspect(|e| assert_eq!(e.name, "<anonymous>"))
            .map(|e| {
                let class = e.enclosing_class_fqn.as_deref();
                (&*e.fqn, class, collect_implements(&e.reference_intents))
            })
            .collect();
        objects.sort();
        let class = Some("qa.Foo");
        assert_eq!(
            objects,
            [
                ("qa.Foo.bar.<anonymous@5>", class, vec!["Iface"]),
                ("qa.Foo.bar.<anonymous@6>", class, vec![]),
                ("qa.Foo.field.<anonymous@3>", class, vec!["Iface"]),
            ]
        );
    }
}
