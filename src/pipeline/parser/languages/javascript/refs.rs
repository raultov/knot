use super::imports::{collect_import_intents_javascript, collect_require_destructure_intents};
use super::jsx::extract_jsx_component_invocation;
use crate::models::{CallIntent, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::utils::{
    extract_identifiers_from_decorator, extract_new_expression_name, is_capitalized, node_text,
    push_calls,
};
use tree_sitter::Node;

/// Recursively extract all reference intents from JavaScript, returning (intent, byte_pos) pairs.
pub(crate) fn collect_all_reference_intents_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let byte_pos = node.start_byte();
    let line = node.start_position().row + 1;

    match node.kind() {
        "call_expression" | "new_expression" | "jsx_attribute" => {
            // Use non-recursive extraction to avoid double-processing children
            let call_intents = extract_single_call_intent_javascript(node, source, types);
            for call in call_intents {
                intents.push((
                    ReferenceIntent::Call {
                        method: call.method,
                        receiver: call.receiver,
                        line,
                        arg_count: call.arg_count,
                    },
                    byte_pos,
                ));
            }
        }
        "jsx_self_closing_element" | "jsx_opening_element" => {
            let mut call_intents = Vec::new();
            extract_jsx_component_invocation(node, source, &mut call_intents);
            for call in call_intents {
                intents.push((
                    ReferenceIntent::Call {
                        method: call.method,
                        receiver: call.receiver,
                        line,
                        arg_count: call.arg_count,
                    },
                    byte_pos,
                ));
            }
        }
        "decorator" => {
            // Extract decorator references (e.g., @Component({ declarations: [AppComponent] }))
            let mut decorator_refs = Vec::new();
            extract_identifiers_from_decorator(node, source, &mut decorator_refs, line);
            for ref_intent in decorator_refs {
                intents.push((ref_intent, byte_pos));
            }
        }
        "import_statement" => {
            collect_import_intents_javascript(node, source, intents, byte_pos, line, false);
        }
        "lexical_declaration" | "variable_declaration" => {
            collect_require_destructure_intents(node, source, intents, byte_pos, line);
        }
        "member_expression" => {
            let passed = passed_member(node, source, types);
            intents.extend(passed.map(|passed| (passed, byte_pos)));
        }
        _ => {}
    }

    // Recursively process children
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_all_reference_intents_javascript(child, source, types, intents);
    }
}

/// Extract reference intents from a JavaScript function/method body.
pub(crate) fn extract_reference_intents_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_javascript(node, source, types, &mut calls);
    push_calls(calls, intents);

    extract_member_accesses_javascript(node, source, types, intents);
    // Also extract enum/static member usages (e.g., ClassName.STATIC, Constants.VALUE)
    extract_enum_usages_javascript(node, source, types, intents);
}

/// Extract call expression call intents from a JavaScript function/method body.
///
/// Handles:
/// - Direct calls: `method()`, `this.method()`
/// - Member calls: `obj.method()`, `this.service.method()`
/// - New expressions: `new MyClass()`
/// - JSX components: `<ChartToolbar />`, `<Sheet.Content />`
/// - Callbacks passed as arguments: `app.use(handler)` -> records call to handler
/// - Bind calls: `this.method.bind(this)` -> records call to method
///
/// `this.<member>` reads and writes, and members passed as arguments, are
/// member accesses, not calls (see [`extract_member_accesses_javascript`]).
pub(crate) fn extract_call_intents_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
) {
    intents.extend(extract_single_call_intent_javascript(node, source, types));

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_call_intents_javascript(child, source, types, intents);
    }
}

/// The function a `callee` names, and the value it is called on. `m.bind(x)`
/// names `m`.
fn called_function(
    callee: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<(String, Option<String>)> {
    match callee.kind() {
        "identifier" => {
            let name = node_text(callee, source);
            // `const { copy } = useCopy(); copy()`
            Some(match types.part_of_result(&name, callee.start_byte()) {
                Some((part, maker)) => (part.to_string(), Some(format!("={maker}"))),
                None => (name, None),
            })
        }
        // `this.onChange!()`, `(onChange)()`; `await load<User>(id)` is read as
        // `(await load)<User>(id)`.
        "non_null_expression" | "parenthesized_expression" | "await_expression" => {
            called_function(callee.named_child(0)?, source, types)
        }
        "member_expression" => {
            let object = callee.child_by_field_name("object")?;
            let name = node_text(callee.child_by_field_name("property")?, source);
            if name == "bind" {
                return called_function(object, source, types);
            }
            // `const api = { open }; api.open()`
            if let Some(given) = types.given_in_object(object, &name, source) {
                return Some((given.to_string(), None));
            }
            Some((name, Some(types.receiver(object, source))))
        }
        _ => None,
    }
}

/// Number of arguments of a `call_expression`, comments excluded. `None`
/// when a spread argument (`...xs`) makes the count unknown, or for a tagged
/// template (`` tag`...` ``). Recorded for TypeScript and JavaScript alike; the
/// resolver decides whether arity is binding for the language.
fn argument_count(call: Node<'_>) -> Option<usize> {
    let args = call.child_by_field_name("arguments")?;
    if args.kind() != "arguments" {
        return None;
    }
    let mut cursor = args.walk();
    let mut count = 0;
    for arg in args.named_children(&mut cursor) {
        match arg.kind() {
            "comment" => {}
            "spread_element" => return None,
            _ => count += 1,
        }
    }
    Some(count)
}

fn call_expression_intents(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
) {
    let line = node.start_position().row + 1;
    let callee = node.child_by_field_name("function");
    if let Some(callee) = callee
        && let Some((method, receiver)) = called_function(callee, source, types)
    {
        // The arguments of `bind` are not those of the function.
        let is_bind = callee
            .child_by_field_name("property")
            .is_some_and(|name| node_text(name, source) == "bind");
        intents.push(CallIntent {
            method,
            receiver,
            line,
            arg_count: argument_count(node).filter(|_| !is_bind),
        });
    }

    extract_callback_arguments(node, source, types, intents, line);
}

/// The class a `new_expression` creates an object of: `new Repo()`, `new
/// models.Repo()`.
fn created_class(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Option<CallIntent> {
    let class = node.child_by_field_name("constructor")?;
    let (method, receiver) = match class.kind() {
        "member_expression" => {
            let object = class.child_by_field_name("object")?;
            let name = class.child_by_field_name("property")?;
            (
                node_text(name, source),
                Some(types.receiver(object, source)),
            )
        }
        _ => (extract_new_expression_name(node, source)?, None),
    };
    Some(CallIntent {
        method,
        receiver,
        line: node.start_position().row + 1,
        arg_count: None,
    })
}

fn is_this_member(node: Node<'_>, source: &[u8]) -> bool {
    node.kind() == "member_expression"
        && node
            .child_by_field_name("object")
            .is_some_and(|object| node_text(object, source) == "this")
}

/// Whether `node` is what an attribute of a JSX element is given.
fn is_attribute_value(node: Node<'_>) -> bool {
    let attribute = node.parent().and_then(|expression| expression.parent());
    attribute.is_some_and(|it| it.kind() == "jsx_attribute" && attribute_value(it) == Some(node))
}

/// A member that is not called (issue #49): a `this.<member>` read, written or
/// passed, or the one of another value passed as an argument
/// (`app.use(auth.handler)`). The callee of a call (`this.m()`) is recorded by
/// the call path instead. The resolver turns an access to a method or getter
/// into a call, so a callback argument (`app.use(this.handler)`) still produces
/// a CALLS edge while a field argument (`log(this.items)`) produces a
/// reference.
fn member_access(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Option<ReferenceIntent> {
    if node.kind() != "member_expression" {
        return None;
    }
    let parent = node.parent()?;
    let is_callee =
        parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(node);
    let receiver = if is_callee {
        return None;
    } else if is_this_member(node, source) {
        "this".to_string()
    } else if parent.kind() == "arguments" || is_attribute_value(node) {
        types.receiver(node.child_by_field_name("object")?, source)
    } else {
        return None;
    };
    let property = node.child_by_field_name("property")?;
    Some(ReferenceIntent::MemberAccess {
        member: node_text(property, source),
        receiver,
        line: node.start_position().row + 1,
    })
}

/// That of a member passed outside of any function: `app.use(auth.handler)`.
pub(crate) fn passed_member(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<ReferenceIntent> {
    let access = Some(node).filter(|node| !is_this_member(*node, source))?;
    member_access(access, source, types)
}

/// Every member of `this` read or written in the subtree of `node`, and every
/// member of another value passed there as an argument.
pub(crate) fn extract_member_accesses_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    intents.extend(member_access(node, source, types));
    let mut child = node.child(0);
    while let Some(c) = child {
        extract_member_accesses_javascript(c, source, types, intents);
        child = c.next_sibling();
    }
}

pub(crate) fn extract_single_call_intent_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Vec<CallIntent> {
    let mut intents = Vec::new();

    match node.kind() {
        "call_expression" => call_expression_intents(node, source, types, &mut intents),
        "new_expression" => intents.extend(created_class(node, source, types)),
        "jsx_self_closing_element" | "jsx_opening_element" => {
            extract_jsx_component_invocation(node, source, &mut intents);
        }
        "jsx_attribute" => {
            let value = attribute_value(node).filter(|value| value.kind() == "identifier");
            let line = node.start_position().row + 1;
            intents.extend(value.and_then(|name| passed_by_name(name, source, types, line)));
        }
        _ => {}
    }

    intents
}

/// What the attribute of a JSX element is given: `onSave` in
/// `onClick={onSave}`.
fn attribute_value(attribute: Node<'_>) -> Option<Node<'_>> {
    let value = attribute.named_child(1)?;
    (value.kind() == "jsx_expression").then(|| value.named_child(0))?
}

/// The function `name`, passed as a value, may be: none for a keyword, a
/// parameter or a variable.
fn passed_by_name(
    name: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    line: usize,
) -> Option<CallIntent> {
    let method = node_text(name, source);
    let is_name = !is_reserved_keyword(&method)
        && method.starts_with(char::is_alphabetic)
        && !types.is_local_value(&method, name.start_byte());
    is_name.then_some(CallIntent {
        method,
        receiver: None,
        line,
        arg_count: None,
    })
}

/// Extract callback arguments from a call expression.
///
/// Detects functions passed by their name: `emitter.on('event', onEvent)`
/// records a call to `onEvent`. A member (`app.use(auth.handler)`) is a member
/// access instead (see [`member_access`]).
fn extract_callback_arguments(
    call_node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
    line: usize,
) {
    // Find the arguments node
    if let Some(args_node) = call_node.child_by_field_name("arguments") {
        let mut arg = args_node.child(0);
        while let Some(a) = arg {
            if a.kind() == "identifier" {
                // Sometimes callbacks are just identifiers: app.use(authHandler)
                intents.extend(passed_by_name(a, source, types, line));
            }
            arg = a.next_sibling();
        }
    }
}

/// Check if a string is a JavaScript reserved keyword.
pub(crate) fn is_reserved_keyword(word: &str) -> bool {
    matches!(
        word,
        "true"
            | "false"
            | "null"
            | "undefined"
            | "this"
            | "super"
            | "import"
            | "export"
            | "from"
            | "as"
            | "async"
            | "await"
            | "yield"
            | "return"
            | "throw"
            | "try"
            | "catch"
            | "finally"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "break"
            | "continue"
            | "switch"
            | "case"
            | "default"
            | "const"
            | "let"
            | "var"
            | "class"
            | "function"
            | "new"
            | "delete"
            | "typeof"
            | "instanceof"
            | "in"
            | "of"
            | "static"
            | "interface"
            | "enum"
            | "type"
            | "public"
            | "private"
            | "protected"
            | "readonly"
            | "abstract"
            | "extends"
            | "implements"
            | "declare"
    )
}

/// The classes and enums the members read in `node` are of: `Color` in
/// `Color.RED`, unless a parameter or a variable bears that name.
pub(crate) fn extract_enum_usages_javascript(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let object = node
        .child_by_field_name("object")
        .filter(|object| node.kind() == "member_expression" && object.kind() == "identifier");
    if let Some(object) = object {
        let type_name = node_text(object, source);
        if is_capitalized(&type_name) && !types.is_local_value(&type_name, object.start_byte()) {
            let line = object.start_position().row + 1;
            intents.push(ReferenceIntent::TypeReference { type_name, line });
        }
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        extract_enum_usages_javascript(child, source, types, intents);
    }
}
