//! The members the objects of a module have under another name than that of
//! what they are, or from another module, for the calls other files make on
//! them: `halt` for `stop` in `export const api = { stop: halt }`.

use tree_sitter::Node;

use super::bindings::{binding, is_function_or_class};
use super::modules::{ModuleName, WHOLE_MODULE};
use crate::pipeline::parser::utils::node_text;

/// Those of the objects a module declares, and of those its functions return,
/// as [`crate::models::ParsedEntity::given_names`]: `api.stop()=halt`,
/// `useForm().submit()=onSubmit`, `api.find()=./users#findUser` for one
/// imported from `./users`.
pub(crate) fn renamed_members(
    root: Node<'_>,
    source: &[u8],
    imported: &[ModuleName],
) -> Vec<String> {
    let mut renamed: Vec<String> = objects_of(root, source)
        .into_iter()
        .flat_map(|(owner, object)| members(&owner, object, source, imported))
        .collect();
    renamed.sort();
    renamed.dedup();
    renamed
}

/// The objects of the module `root`, each with what it is read from: the name
/// of a constant, the path of a field (`Page.store`), a call to the function
/// returning it (`useForm()`).
pub(super) fn objects_of<'t>(root: Node<'t>, source: &[u8]) -> Vec<(String, Node<'t>)> {
    let mut objects = Vec::new();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let declaration = statement.child_by_field_name("declaration");
        let declaration = declaration.unwrap_or(statement);
        declared_objects(declaration, source, &mut objects);
        fields(declaration, source, &mut objects);
    }
    objects
}

/// The objects the fields of the class `declaration` are given, by the path of
/// the field.
fn fields<'t>(declaration: Node<'t>, source: &[u8], objects: &mut Vec<(String, Node<'t>)>) {
    let is_class = matches!(
        declaration.kind(),
        "class_declaration" | "abstract_class_declaration"
    );
    let field = |node: Node<'t>, name: &str| node.child_by_field_name(name);
    let (Some(name), Some(body)) = (field(declaration, "name"), field(declaration, "body")) else {
        return;
    };
    let class = node_text(name, source);
    let mut cursor = body.walk();
    let members = body.named_children(&mut cursor).filter(|_| is_class);
    objects.extend(members.filter_map(|member| {
        let name = field(member, "name").or_else(|| field(member, "property"))?;
        let object = object_of(field(member, "value")?, source)?;
        Some((format!("{class}.{}", node_text(name, source)), object))
    }));
}

/// The objects `declaration` gives a name, each with what it is read from:
/// `api`, `useForm()`.
fn declared_objects<'t>(
    declaration: Node<'t>,
    source: &[u8],
    objects: &mut Vec<(String, Node<'t>)>,
) {
    let name_of = |node: Node<'_>| {
        let name = node.child_by_field_name("name");
        name.filter(|name| name.kind() == "identifier")
            .map(|name| node_text(name, source))
    };
    match declaration.kind() {
        "function_declaration" => {
            if let Some(name) = name_of(declaration) {
                returned_objects(declaration, &format!("{name}()"), source, objects);
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = declaration.walk();
            for variable in declaration.named_children(&mut cursor) {
                let value = variable.child_by_field_name("value");
                let (Some(name), Some(value)) = (name_of(variable), value) else {
                    continue;
                };
                if is_function(value) {
                    returned_objects(value, &format!("{name}()"), source, objects);
                } else if let Some(object) = object_of(value, source) {
                    objects.push((name, object));
                }
            }
        }
        _ => {}
    }
}

/// The member of a class the object `node`, one with functions, is written in:
/// `store` of `store = { open() {} }`. None for one in another such object.
pub(crate) fn member_around(node: Node<'_>) -> Option<Node<'_>> {
    if !has_functions(node) {
        return None;
    }
    let mut inner = node;
    while let Some(around) = inner.parent() {
        if around.kind() == "class_body" {
            let field = |name| inner.child_by_field_name(name);
            return field("name").or_else(|| field("property"));
        }
        if has_functions(around) {
            return None;
        }
        inner = around;
    }
    None
}

/// Whether `node` is an object with functions among its members.
pub(super) fn has_functions(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.kind() == "object" && node.named_children(&mut cursor).any(is_function_of_object)
}

/// Whether `member`, one of an object, is a function or a class.
pub(super) fn is_function_of_object(member: Node<'_>) -> bool {
    match member.kind() {
        "method_definition" => true,
        "pair" => member
            .child_by_field_name("value")
            .is_some_and(is_function_or_class),
        _ => false,
    }
}

/// The parts of `declaration`, that of a constant, whose references are its
/// own: all of it but, for an object, the functions in it that are entities.
pub(crate) fn own_parts<'t>(declaration: Node<'t>, source: &[u8]) -> Vec<Node<'t>> {
    let value = declaration.child_by_field_name("value");
    let Some(object) = value.and_then(|value| object_of(value, source)) else {
        return vec![declaration];
    };
    let mut cursor = declaration.walk();
    let children = declaration.named_children(&mut cursor);
    let mut own: Vec<Node<'t>> = children.filter(|child| Some(*child) != value).collect();
    let mut pending = vec![object];
    while let Some(part) = pending.pop() {
        let value = part.child_by_field_name("value");
        let is_entity = match part.kind() {
            "method_definition" => part
                .child_by_field_name("name")
                .is_some_and(|name| name.kind() == "property_identifier"),
            "pair" => value.is_some_and(|value| {
                is_function_or_class(value) && binding(value, source).is_some()
            }),
            _ => false,
        };
        let is_object = part.kind() == "object";
        if is_object || value.is_some_and(|value| value.kind() == "object") {
            let object = if is_object {
                part
            } else {
                value.unwrap_or(part)
            };
            let mut cursor = object.walk();
            pending.extend(object.named_children(&mut cursor));
        } else if !is_entity {
            own.push(part);
        }
    }
    own
}

fn is_function(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

/// The objects `function` returns, but for those of the functions in it.
fn returned_objects<'t>(
    function: Node<'t>,
    owner: &str,
    source: &[u8],
    objects: &mut Vec<(String, Node<'t>)>,
) {
    let Some(body) = function.child_by_field_name("body") else {
        return;
    };
    let mut returned = object_of(body, source).into_iter().collect::<Vec<_>>();
    let mut pending = vec![body];
    while let Some(node) = pending.pop() {
        if node.kind() == "return_statement" {
            let value = node.named_child(0);
            returned.extend(value.and_then(|value| object_of(value, source)));
            continue;
        }
        let mut cursor = node.walk();
        let statements = node.named_children(&mut cursor);
        pending.extend(statements.filter(|child| !is_function(*child)));
    }
    objects.extend(
        returned
            .into_iter()
            .map(|object| (owner.to_string(), object)),
    );
}

/// The object `value` is written as: `({ … })`, `{ … } as const`,
/// `Object.freeze({ … })`.
pub(super) fn object_of<'t>(value: Node<'t>, source: &[u8]) -> Option<Node<'t>> {
    let mut value = value;
    loop {
        value = match value.kind() {
            "object" => return Some(value),
            "parenthesized_expression" | "as_expression" | "satisfies_expression" => {
                value.named_child(0)?
            }
            "call_expression" => {
                let function = value.child_by_field_name("function")?;
                let function = node_text(function, source);
                if !matches!(function.as_str(), "Object.freeze" | "Object.seal") {
                    return None;
                }
                value.child_by_field_name("arguments")?.named_child(0)?
            }
            _ => return None,
        };
    }
}

/// The [`renamed_members`] of `object`, read from `owner`.
fn members(owner: &str, object: Node<'_>, source: &[u8], imported: &[ModuleName]) -> Vec<String> {
    let mut cursor = object.walk();
    let members = object.named_children(&mut cursor).filter_map(|member| {
        let (key, value) = match member.kind() {
            "shorthand_property_identifier" => (member, member),
            "pair" => (
                member.child_by_field_name("key")?,
                member.child_by_field_name("value")?,
            ),
            _ => return None,
        };
        let is_name = matches!(
            key.kind(),
            "property_identifier" | "shorthand_property_identifier"
        ) && matches!(value.kind(), "identifier" | "shorthand_property_identifier");
        let (key, value) = is_name.then(|| (node_text(key, source), node_text(value, source)))?;
        let taken = imported.iter().find(|name| name.local == value);
        let what = match taken.map(|name| (name, name.original.as_deref())) {
            Some((name, Some(original))) if original != WHOLE_MODULE => {
                format!("{}#{original}", name.module)
            }
            Some(_) => return None,
            // One a function returns is found among what it declares.
            None if key == value && owner.ends_with(')') => return None,
            None => value,
        };
        Some(format!("{owner}.{key}()={what}"))
    });
    members.collect()
}
