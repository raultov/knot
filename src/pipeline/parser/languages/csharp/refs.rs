//! Reference-intent extraction for C#.
//!
//! AST-to-intent mapping (plan §9.3):
//!
//! | AST node | Emitted intent |
//! |---|---|
//! | `invocation_expression` with `function: (identifier)` | `Call { receiver: None }` |
//! | `invocation_expression` with `function: (member_access_expression)` | `Call { method: name, receiver: expression }` |
//! | `invocation_expression` with `function: (conditional_access_expression)` (`a?.M()`) | `Call { method: member_binding name, receiver: condition }` |
//! | `object_creation_expression type:` | `Call { receiver: "new" }` (the constructor of that arity, if declared) |
//! | `base_list` on `interface_declaration` | `Extends` for every entry |
//! | `base_list` on `struct_declaration` / record-struct | `Implements` for every entry |
//! | `base_list` on `class_declaration` / record-class | first entry `Extends` unless `^I[A-Z]`, rest `Implements` |
//! | `identifier`, `member_access_expression` as an argument, an assigned value… | `PassedFunction`, kept for a method |
//! | `attribute name:` | `Call { receiver: "[]" }` (mirrors the Java annotation pass) |
//! | parameter / returns / property / variable types | `TypeReference` ([`super::named`]) |
//! | `using_directive` | `TypeReference` (the whole path) |
//! | outermost `member_access_expression` / `qualified_name` chain of plain identifiers with a capitalized penultimate segment, not an invocation callee | `TypeReference { type_name: "<dotted path>" }` |
//!
//! Two C#-specific refinements improve resolution:
//!
//! - **Receiver-type substitution** — a member call on a field
//!   (`_repository.FindByIdAsync()`, `this._repository.FindByIdAsync()`)
//!   rewrites the receiver to the field's declared type (`UserRepository`),
//!   letting the resolver find the exact implementation method.
//! - **`base` → `super`** — `base.Process()` is emitted with the receiver
//!   `super`, which the shared resolver already routes through the extends
//!   map (C# `base` ≡ Java `super`).
//!
//! All type names are stripped of type arguments before emission
//! (`IRepository<User>` → `IRepository`).

use super::named::named_types;
use crate::models::{ATTRIBUTE_RECEIVER, CREATION_RECEIVER, CallIntent, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::passed::{is_handed_over, passed_by_name};
use crate::pipeline::parser::utils::{node_text, push_calls};
use tree_sitter::Node;

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Extract call + type-reference intents from a method-like entity
/// (method, constructor, local function). Used by the capture router.
pub(crate) fn extract_reference_intents_csharp(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    out: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_csharp(node, source, types, &mut calls);
    push_calls(calls, out);
    extract_type_references_csharp(node, source, types, out);
    passed_functions(node, source, types, &mut |passed, _| out.push(passed));
}

/// Gives `found` the methods handed over as values in `node`, each with the
/// byte it is at: `Handle` in `bus.Register(Handle)`, `OnDone` in
/// `bus.Done += this.OnDone`.
fn passed_functions(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    found: &mut impl FnMut(ReferenceIntent, usize),
) {
    let passed = match node.kind() {
        "identifier" => passed_by_name(node, source, types),
        "member_access_expression" if is_handed_over(node) => {
            let read = member_call_intent(
                node,
                node,
                node.child_by_field_name("expression"),
                source,
                types,
            );
            read.map(|read| ReferenceIntent::PassedFunction {
                call: Box::new(ReferenceIntent::MemberAccess {
                    member: read.method,
                    receiver: read.receiver.unwrap_or_default(),
                    line: read.line,
                }),
            })
        }
        _ => None,
    };
    if let Some(passed) = passed {
        found(passed, node.start_byte());
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        passed_functions(child, source, types, found);
    }
}

/// Extract the EXTENDS/IMPLEMENTS heuristic from a type declaration's
/// `base_list` (plan §3.3).
pub(crate) fn extract_class_inheritance_csharp(
    class_node: Node<'_>,
    source: &[u8],
    out: &mut Vec<ReferenceIntent>,
) {
    let line = class_node.start_position().row + 1;

    let mut child = class_node.child(0);
    while let Some(c) = child {
        if c.kind() == "base_list" {
            let entries: Vec<String> = base_entries(c, source);
            let is_record_struct =
                class_node.kind() == "record_declaration" && record_is_struct(class_node);
            for (idx, name) in entries.iter().enumerate() {
                let intent = match class_node.kind() {
                    // An interface can only extend.
                    "interface_declaration" => ReferenceIntent::Extends {
                        parent: name.clone(),
                        line,
                    },
                    // A struct cannot inherit; record-struct likewise.
                    "struct_declaration" => ReferenceIntent::Implements {
                        interface: name.clone(),
                        line,
                    },
                    "record_declaration" if is_record_struct => ReferenceIntent::Implements {
                        interface: name.clone(),
                        line,
                    },
                    // Classes and record-classes: the base class is listed
                    // first and interface names use the near-universal
                    // `IPascalCase` prefix (plan §3.3).
                    "class_declaration" | "record_declaration" => {
                        if idx == 0 && !is_interface_prefix(name) {
                            ReferenceIntent::Extends {
                                parent: name.clone(),
                                line,
                            }
                        } else {
                            ReferenceIntent::Implements {
                                interface: name.clone(),
                                line,
                            }
                        }
                    }
                    // Enum base lists declare the underlying integral type;
                    // struct-like handling is the least-wrong mapping.
                    _ => ReferenceIntent::Implements {
                        interface: name.clone(),
                        line,
                    },
                };
                out.push(intent);
            }
        }
        child = c.next_sibling();
    }
}

/// Extract `Call` intents from C# attribute names (`[Obsolete]`,
/// `[Authorize(Roles = "…")]`). C# attributes live in `attribute_list`
/// children of the declaration, **not** inside a `modifiers` node as in
/// Java/Kotlin, so this cannot reuse either existing branch.
pub(crate) fn extract_attribute_references(
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<ReferenceIntent>,
) {
    if node.kind() == "attribute_list" {
        let line = node.start_position().row + 1;
        let mut child = node.child(0);
        while let Some(c) = child {
            if let Some(call) = attribute_intent(c, source) {
                out.push(ReferenceIntent::Call {
                    method: call.method,
                    receiver: call.receiver,
                    line,
                    arg_count: call.arg_count,
                });
            }
            child = c.next_sibling();
        }
        return;
    }

    let mut child = node.child(0);
    while let Some(c) = child {
        extract_attribute_references(c, source, out);
        child = c.next_sibling();
    }
}

/// The types `node` names: those of signatures, of members and of expressions
/// ([`named_types`]).
pub(crate) fn extract_type_references_csharp(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    out: &mut Vec<ReferenceIntent>,
) {
    named_types(node, source, types, &mut |type_name, named| {
        let line = named.start_position().row + 1;
        out.push(ReferenceIntent::TypeReference { type_name, line });
    });
}

/// Collect ALL reference intents from the entire AST, paired with byte
/// position (the Kotlin approach): intents inside covered entity ranges are
/// discarded by the orphan pass, so calls inside method bodies fall within
/// covered ranges and are NOT orphaned.
pub(crate) fn collect_all_reference_intents_csharp(
    root: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    out: &mut Vec<(ReferenceIntent, usize)>,
) {
    named_types(root, source, types, &mut |type_name, named| {
        let line = named.start_position().row + 1;
        let reference = ReferenceIntent::TypeReference { type_name, line };
        out.push((reference, named.start_byte()));
    });
    collect_all_calls_csharp(root, source, types, out);
    passed_functions(root, source, types, &mut |passed, at| {
        out.push((passed, at));
    });
}

fn collect_all_calls_csharp(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    out: &mut Vec<(ReferenceIntent, usize)>,
) {
    let mut calls = single_call_intents(node, source, types);
    calls.extend(attribute_intent(node, source));
    let mut made = Vec::new();
    push_calls(calls, &mut made);
    out.extend(made.into_iter().map(|call| (call, node.start_byte())));

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_all_calls_csharp(child, source, types, out);
    }
}

// ---------------------------------------------------------------------------
// Call intents
// ---------------------------------------------------------------------------

/// Recursively extract call intents, substituting field, parameter and local
/// receivers with their declared types.
fn extract_call_intents_csharp(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    out: &mut Vec<CallIntent>,
) {
    out.extend(single_call_intents(node, source, types));

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_call_intents_csharp(child, source, types, out);
    }
}

/// Extract call intents from a SINGLE node without recursive descent.
fn single_call_intents(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Vec<CallIntent> {
    let mut intents = Vec::new();
    let line = node.start_position().row + 1;

    if node.kind() == "invocation_expression" {
        if let Some(function) = node.child_by_field_name("function") {
            match function.kind() {
                "identifier" => intents.push(CallIntent {
                    method: node_text(function, source),
                    receiver: None,
                    line,
                    arg_count: argument_count(node),
                }),
                "generic_name" => {
                    if let Some(id) = first_identifier(function) {
                        intents.push(CallIntent {
                            method: node_text(id, source),
                            receiver: None,
                            line,
                            arg_count: argument_count(node),
                        });
                    }
                }
                "member_access_expression" => intents.extend(member_call_intent(
                    node,
                    function,
                    function.child_by_field_name("expression"),
                    source,
                    types,
                )),
                // `_repo?.Find()`: the receiver is the condition, the name
                // sits in the `.Find` member binding (issue #155).
                "conditional_access_expression" => {
                    if let Some(binding) =
                        first_child_of_kind(function, "member_binding_expression")
                    {
                        intents.extend(member_call_intent(
                            node,
                            binding,
                            function.child_by_field_name("condition"),
                            source,
                            types,
                        ));
                    }
                }
                _ => {}
            }
        }
    } else {
        let created = match node.kind() {
            "object_creation_expression" => node.child_by_field_name("type"),
            "implicit_object_creation_expression" => written_type(node),
            _ => None,
        };
        // An initializer alone (`new Item { Id = 1 }`) passes no argument.
        let arguments = argument_count(node).or(Some(0));
        intents.extend(
            created.and_then(|ty| made_from(ty, CREATION_RECEIVER, arguments, node, source)),
        );
    }

    intents
}

/// The call an `attribute` node makes to the class it names.
fn attribute_intent(node: Node<'_>, source: &[u8]) -> Option<CallIntent> {
    let name = node.child_by_field_name("name")?;
    (node.kind() == "attribute")
        .then(|| made_from(name, ATTRIBUTE_RECEIVER, None, node, source))
        .flatten()
}

/// The call making an object of the type `type_node` names. A method may be
/// named as a type is: `marker` tells the type is meant, with the names it is
/// written after.
fn made_from(
    type_node: Node<'_>,
    marker: &str,
    arg_count: Option<usize>,
    at: Node<'_>,
    source: &[u8],
) -> Option<CallIntent> {
    let path = qualified_base_name(type_node, source)?;
    let (receiver, method) = match path.rsplit_once('.') {
        Some((qualifier, name)) => (format!("{marker} {qualifier}"), name.to_string()),
        None => (marker.to_string(), path),
    };
    Some(CallIntent {
        method,
        receiver: Some(receiver),
        line: at.start_position().row + 1,
        arg_count,
    })
}

/// The type of the variable, the field or the property `new(…)` gives its
/// value to.
fn written_type(creation: Node<'_>) -> Option<Node<'_>> {
    let mut value = creation;
    while let Some(parent) = value.parent() {
        match parent.kind() {
            "variable_declarator" | "equals_value_clause" => value = parent,
            "variable_declaration" | "property_declaration" => {
                return parent.child_by_field_name("type");
            }
            _ => return None,
        }
    }
    None
}

/// The call `invocation` makes to the `name` of `access` (a member access or
/// a member binding) on `receiver`.
fn member_call_intent(
    invocation: Node<'_>,
    access: Node<'_>,
    receiver: Option<Node<'_>>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let method = base_name_from_type_node(access.child_by_field_name("name")?, source)?;
    Some(CallIntent {
        method,
        receiver: receiver.map(|expr| types.receiver(expr, source)),
        line: invocation.start_position().row + 1,
        arg_count: argument_count(invocation),
    })
}

/// Number of named `argument` nodes in the invocation's argument list.
fn argument_count(invocation: Node<'_>) -> Option<usize> {
    // `new(1)` gives its arguments no name.
    let args = invocation.child_by_field_name("arguments").or_else(|| {
        let mut cursor = invocation.walk();
        invocation
            .named_children(&mut cursor)
            .find(|child| child.kind() == "argument_list")
    })?;
    let mut count = 0;
    let mut child = args.child(0);
    while let Some(c) = child {
        if c.kind() == "argument" {
            count += 1;
        }
        child = c.next_sibling();
    }
    Some(count)
}

// ---------------------------------------------------------------------------
// base_list heuristic (plan §3.3)
// ---------------------------------------------------------------------------

/// `true` when the name, or the last segment of a qualified one, follows the
/// `IPascalCase` interface prefix (`^I[A-Z]`), the near-universal .NET
/// convention.
fn is_interface_prefix(name: &str) -> bool {
    let bytes = name.rsplit('.').next().unwrap_or(name).as_bytes();
    bytes.len() >= 2 && bytes[0] == b'I' && bytes[1].is_ascii_uppercase()
}

/// `true` for `record struct …` declarations (the anonymous `struct` token
/// among the `record_declaration` children, plan §2.3, Gap 3).
pub(crate) fn record_is_struct(record_node: Node<'_>) -> bool {
    let mut child = record_node.child(0);
    while let Some(c) = child {
        if c.kind() == "struct" && !c.is_named() {
            return true;
        }
        child = c.next_sibling();
    }
    false
}

/// Extract base names from a `base_list` node, stripping type arguments and
/// keeping the namespace a base is written with (`Qa.A.IStore`), so two
/// same-named bases of different namespaces stay apart (issue #162).
fn base_entries(base_list: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut entries = Vec::new();
    let mut child = base_list.child(0);
    while let Some(c) = child {
        if c.is_named()
            && let Some(name) = qualified_base_name(c, source)
        {
            entries.push(name);
        }
        child = c.next_sibling();
    }
    entries
}

/// Reduce a type-shaped node to its base name, dropping generics
/// (`IRepository<User>` → `IRepository`) and qualifiers
/// (`System.IEquatable` → `IEquatable`).
fn base_name_from_type_node(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" => Some(node_text(node, source)),
        "generic_name" => first_identifier(node).map(|id| node_text(id, source)),
        "qualified_name" | "alias_qualified_name" => node
            .child_by_field_name("name")
            .and_then(|n| base_name_from_type_node(n, source)),
        "nullable_type" => node
            .child_by_field_name("type")
            .and_then(|n| base_name_from_type_node(n, source)),
        // `record Foo(...)` primary-constructor base entry
        // (`record Derived : Base(args)` — aliased to base_list).
        "primary_constructor_base_type" => node
            .child_by_field_name("type")
            .and_then(|n| base_name_from_type_node(n, source)),
        _ => None,
    }
}

/// [`base_name_from_type_node`] keeping the qualifier of a qualified name
/// (`Qa.A.IRepo<User>` → `Qa.A.IRepo`); an `alias::` prefix such as
/// `global::` is dropped.
pub(super) fn qualified_base_name(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "qualified_name" => {
            let name = qualified_base_name(node.child_by_field_name("name")?, source)?;
            match node
                .child_by_field_name("qualifier")
                .and_then(|q| qualified_base_name(q, source))
            {
                Some(qualifier) => Some(format!("{qualifier}.{name}")),
                None => Some(name),
            }
        }
        "nullable_type" | "primary_constructor_base_type" => node
            .child_by_field_name("type")
            .and_then(|n| qualified_base_name(n, source)),
        _ => base_name_from_type_node(node, source),
    }
}

// ---------------------------------------------------------------------------
// Small AST helpers
// ---------------------------------------------------------------------------

pub(super) fn first_identifier(node: Node<'_>) -> Option<Node<'_>> {
    if node.kind() == "identifier" {
        return Some(node);
    }
    let mut child = node.child(0);
    while let Some(c) = child {
        if let Some(found) = first_identifier(c) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

fn first_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut child = node.child(0);
    while let Some(c) = child {
        if c.kind() == kind {
            return Some(c);
        }
        child = c.next_sibling();
    }
    None
}
