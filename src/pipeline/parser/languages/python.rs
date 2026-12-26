use crate::models::{CallIntent, EntityKind, ImportScope, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::languages::javascript::WHOLE_MODULE;
use crate::pipeline::parser::passed::passed_by_name;
use crate::pipeline::parser::utils::{is_capitalized, node_text, push_calls};
use tree_sitter::Node;

pub(crate) fn handle_python_capture(
    cap_name: &str,
    text: &str,
    node: Node<'_>,
) -> Option<(String, EntityKind, usize)> {
    let start_line = node.start_position().row + 1;

    match cap_name {
        "python.class.name" => Some((text.to_string(), EntityKind::PythonClass, start_line)),
        "python.function.name" => {
            let kind = if is_inside_class_body(node) {
                EntityKind::PythonMethod
            } else {
                EntityKind::PythonFunction
            };
            Some((text.to_string(), kind, start_line))
        }
        "python.constant.name" => Some((text.to_string(), EntityKind::PythonConstant, start_line)),
        _ => None,
    }
}

/// Whether the function named by `node` is declared in the body of a class,
/// not in one of its methods.
pub(crate) fn is_inside_class_body(node: Node<'_>) -> bool {
    let declaration = node.parent();
    let mut current = declaration.and_then(|declaration| declaration.parent());
    while let Some(parent) = current {
        match parent.kind() {
            "class_definition" => return true,
            "function_definition" | "lambda" => return false,
            _ => current = parent.parent(),
        }
    }
    false
}

pub(crate) fn extract_reference_intents_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut calls = Vec::new();
    extract_call_intents_python(node, source, types, &mut calls);
    push_calls(calls, intents);

    let mut import_intents = Vec::new();
    extract_import_intents_python(node, source, &mut import_intents);
    for import in import_intents {
        intents.push(import);
    }

    extract_value_references_python(node, source, types, intents);
}

/// The call a node makes, `None` for any other node and for a call to what an
/// expression returns (`handlers[0]()`).
fn single_call_intent_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let (method, receiver) = match node.kind() {
        "call" => {
            let function = node.child_by_field_name("function")?;
            match function.kind() {
                "identifier" => (node_text(function, source), None),
                "attribute" => {
                    let object = function.child_by_field_name("object")?;
                    let method = function.child_by_field_name("attribute")?;
                    let receiver = types.receiver(object, source);
                    (node_text(method, source), Some(receiver))
                }
                _ => return None,
            }
        }
        "print_statement" => ("print".to_string(), None),
        _ => return None,
    };
    Some(CallIntent {
        method,
        receiver,
        line: node.start_position().row + 1,
        arg_count: None,
    })
}

pub(crate) fn extract_call_intents_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<CallIntent>,
) {
    intents.extend(single_call_intent_python(node, source, types));

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_call_intents_python(child, source, types, intents);
    }
}

/// Every reference of the file, with its position.
pub(crate) fn collect_all_reference_intents_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let mut made = Vec::new();
    push_calls(single_call_intent_python(node, source, types), &mut made);
    made.extend(import_intents(node, source));
    made.extend(value_reference(node, source, types));
    intents.extend(made.into_iter().map(|intent| (intent, node.start_byte())));

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_all_reference_intents_python(child, source, types, intents);
    }
}

/// The names a file imports, each with the dotted path it stands for
/// (`.models.Repo` after `from .models import Repo`), and the modules it
/// imports every name of.
pub(crate) fn extract_import_scope(root: Node<'_>, source: &[u8]) -> ImportScope {
    let mut scope = ImportScope::default();
    collect_imports(root, source, &[], &mut scope);
    for paths in [&mut scope.module_sources, &mut scope.imported_names] {
        paths.sort();
        paths.dedup();
    }
    scope
}

/// The names a module has from others ([`crate::models::ParsedEntity::given_names`]):
/// those it imports outside its functions and its classes.
pub(crate) fn given_names(root: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut scope = ImportScope::default();
    let apart = ["function_definition", "class_definition"];
    collect_imports(root, source, &apart, &mut scope);
    let named = scope.module_sources.iter();
    let whole = scope.wildcards.iter();
    let mut given: Vec<String> = named
        .map(|(name, path)| format!("{name}={path}"))
        .chain(whole.map(|module| format!("{WHOLE_MODULE}={module}")))
        .collect();
    given.sort();
    given.dedup();
    given
}

/// Adds to `scope` what `node` imports, the nodes of the kinds `apart` aside.
fn collect_imports(node: Node<'_>, source: &[u8], apart: &[&str], scope: &mut ImportScope) {
    let path = |node: Node<'_>| -> String { node_text(node, source).split_whitespace().collect() };
    match node.kind() {
        "import_statement" | "import_from_statement" => {
            let module = node.child_by_field_name("module_name").map(path);
            let mut cursor = node.walk();
            for name in node.children_by_field_name("name", &mut cursor) {
                let imported = path(name.child_by_field_name("name").unwrap_or(name));
                let alias = name.child_by_field_name("alias").map(path);
                let (local, stands_for) = match (&module, alias) {
                    (Some(module), alias) => {
                        let dot = if module.ends_with('.') { "" } else { "." };
                        let stands_for = format!("{module}{dot}{imported}");
                        (alias.unwrap_or(imported), stands_for)
                    }
                    (None, Some(alias)) => (alias, imported),
                    // `import a.b` binds `a`.
                    (None, None) => {
                        let first = imported.split('.').next().unwrap_or("").to_string();
                        (first.clone(), first)
                    }
                };
                scope.module_sources.push((local, stands_for));
            }
            let mut cursor = node.walk();
            let imports_all = node
                .named_children(&mut cursor)
                .any(|child| child.kind() == "wildcard_import");
            scope.wildcards.extend(module.filter(|_| imports_all));
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if !apart.contains(&child.kind()) {
                    collect_imports(child, source, apart, scope);
                }
            }
        }
    }
}

pub(crate) fn extract_import_intents_python(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    intents.extend(import_intents(node, source));
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_import_intents_python(child, source, intents);
    }
}

/// What an import statement names, by the name it is declared under: the
/// alias it is given here is a name of this file alone.
fn import_intents(node: Node<'_>, source: &[u8]) -> Vec<ReferenceIntent> {
    if !matches!(node.kind(), "import_statement" | "import_from_statement") {
        return Vec::new();
    }
    let line = node.start_position().row + 1;
    let mut cursor = node.walk();
    node.children_by_field_name("name", &mut cursor)
        .filter_map(|name| match name.kind() {
            "aliased_import" => name.child_by_field_name("name"),
            _ => Some(name),
        })
        .map(|name| ReferenceIntent::TypeReference {
            type_name: node_text(name, source),
            line,
        })
        .collect()
}

pub(crate) fn extract_value_references_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    intents.extend(value_reference(node, source, types));
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_value_references_python(child, source, types, intents);
    }
}

/// The value a keyword argument (`target=run`), an attribute (`jobs.run`) or
/// a name (`start(run)`) reads: none for a parameter or a variable of the function.
fn value_reference(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<ReferenceIntent> {
    let line = node.start_position().row + 1;
    match node.kind() {
        "keyword_argument" => {
            let value = node.child_by_field_name("value")?;
            let value_name = node_text(value, source);
            let is_named = value.kind() == "identifier"
                && !types.is_local_value(&value_name, value.start_byte())
                && !is_python_reserved_value(&value_name);
            is_named.then_some(ReferenceIntent::ValueReference { value_name, line })
        }
        "attribute" if is_attribute_value_context(node) => Some(ReferenceIntent::MemberAccess {
            member: node_text(node.child_by_field_name("attribute")?, source),
            receiver: types.receiver(node.child_by_field_name("object")?, source),
            line,
        }),
        "identifier" => passed_by_name(node, source, types),
        _ => None,
    }
}

/// True if the attribute node's trailing identifier is being *read* as a value
/// (or written to as an assignment target), rather than:
/// 1. Acting as the function of a call (already captured by call extraction).
/// 2. Being the `object` of a wider attribute chain (the outermost link in
///    the chain will emit the trailing identifier, avoiding duplicates).
fn is_attribute_value_context(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };

    if parent.kind() == "call"
        && parent
            .child_by_field_name("function")
            .is_some_and(|f| f.id() == node.id())
    {
        return false;
    }

    if parent.kind() == "attribute"
        && parent
            .child_by_field_name("object")
            .is_some_and(|o| o.id() == node.id())
    {
        return false;
    }

    true
}

const PYTHON_RESERVED_VALUES: &[&str] = &["self", "cls"];

fn is_python_reserved_value(name: &str) -> bool {
    PYTHON_RESERVED_VALUES.contains(&name)
}

pub(crate) fn extract_inheritance_intents_python(
    entity_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    if entity_node.kind() != "class_definition" {
        return;
    }

    let line = entity_node.start_position().row + 1;

    for i in 0..entity_node.child_count() {
        if let Some(child) = entity_node.child(i)
            && child.kind() == "argument_list"
        {
            // Walk the argument_list to find parent class identifiers
            extract_superclass_names(child, source, intents, line);
        }
    }
}

/// The base classes among the arguments of a class definition: the
/// positional ones, each as it is written, with its module (`models.Model`):
/// another `Model` may be declared here. A metaclass (`metaclass=Meta`) and the type
/// arguments of a generic base (`Repo[User]`) are not bases: the class only
/// references them (issue #187). The result of a call is unknown, except
/// `six.with_metaclass(Meta, Base)`, whose bases follow the metaclass.
fn extract_superclass_names(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    match node.kind() {
        "identifier" => {
            let parent = node_text(node, source);
            if !is_python_reserved_value(&parent) {
                intents.push(ReferenceIntent::Extends { parent, line });
            }
        }
        "attribute" => {
            let base = dotted_name(node, source);
            intents.extend(base.map(|parent| ReferenceIntent::Extends { parent, line }));
        }
        "subscript" => {
            if let Some(generic) = node.child_by_field_name("value") {
                extract_superclass_names(generic, source, intents, line);
            }
            let mut cursor = node.walk();
            for argument in node.children_by_field_name("subscript", &mut cursor) {
                extract_class_references(argument, source, intents, line);
            }
        }
        "keyword_argument" => {
            if let Some(value) = node.child_by_field_name("value") {
                extract_class_references(value, source, intents, line);
            }
        }
        "call" => {
            let is_with_metaclass = node
                .child_by_field_name("function")
                .is_some_and(|f| node_text(f, source).rsplit('.').next() == Some("with_metaclass"));
            if is_with_metaclass && let Some(arguments) = node.child_by_field_name("arguments") {
                let mut cursor = arguments.walk();
                for (i, argument) in arguments.named_children(&mut cursor).enumerate() {
                    if i == 0 {
                        extract_class_references(argument, source, intents, line);
                    } else {
                        extract_superclass_names(argument, source, intents, line);
                    }
                }
            }
        }
        "list_splat" | "dictionary_splat" => {}
        // The argument list itself, `(Base)`, `Base if PY3 else Other`.
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                extract_superclass_names(child, source, intents, line);
            }
        }
    }
}

/// The path `node` writes with names alone (`models.Model`), else the name it
/// ends with.
fn dotted_name(node: Node<'_>, source: &[u8]) -> Option<String> {
    let name = node_text(node.child_by_field_name("attribute")?, source);
    let object = node.child_by_field_name("object")?;
    let module = match object.kind() {
        "identifier" => Some(node_text(object, source)),
        "attribute" => dotted_name(object, source).filter(|_| is_dotted(object)),
        _ => None,
    };
    Some(match module {
        Some(module) => format!("{module}.{name}"),
        None => name,
    })
}

/// Whether `node` is made of names and dots alone.
fn is_dotted(node: Node<'_>) -> bool {
    match node.kind() {
        "identifier" => true,
        "attribute" => node.child_by_field_name("object").is_some_and(is_dotted),
        _ => false,
    }
}

/// The capitalized names `node` mentions, as type references, each with the
/// module it is written after.
fn extract_class_references(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    if node.kind() == "attribute" {
        let path = dotted_name(node, source);
        let path = path.filter(|path| path.rsplit('.').next().is_some_and(is_capitalized));
        intents.extend(path.map(|type_name| ReferenceIntent::TypeReference { type_name, line }));
        return;
    }
    if node.kind() == "identifier" {
        let type_name = node_text(node, source);
        if is_capitalized(&type_name) {
            intents.push(ReferenceIntent::TypeReference { type_name, line });
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        extract_class_references(child, source, intents, line);
    }
}

pub(crate) fn extract_decorator_intents_python(
    entity_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    // Check if this definition has a decorated_definition parent
    let parent = match entity_node.parent() {
        Some(p) if p.kind() == "decorated_definition" => p,
        _ => return,
    };

    let line = entity_node.start_position().row + 1;

    for i in 0..parent.child_count() {
        if let Some(child) = parent.child(i)
            && child.kind() == "decorator"
        {
            extract_decorator_name(child, source, intents, line);
        }
    }
}

fn extract_decorator_name(
    decorator_node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
    line: usize,
) {
    // Case 1: @identifier (e.g., @staticmethod, @property, @dataclass)
    //   decorator → (identifier)
    // Case 2: @call(args) (e.g., @route("/path"), @app.get("/"))
    //   decorator → (call function: (identifier|attribute))
    for i in 0..decorator_node.child_count() {
        if let Some(child) = decorator_node.child(i) {
            let method_name = match child.kind() {
                "identifier" => Some(node_text(child, source)),
                "attribute" => child
                    .child_by_field_name("attribute")
                    .map(|n| node_text(n, source)),
                "call" => {
                    // @decorator(args): extract function name from call
                    child
                        .child_by_field_name("function")
                        .and_then(|func| match func.kind() {
                            "identifier" => Some(node_text(func, source)),
                            "attribute" => func
                                .child_by_field_name("attribute")
                                .map(|n| node_text(n, source)),
                            _ => None,
                        })
                }
                _ => None,
            };

            if let Some(method) = method_name
                && !is_python_reserved_value(&method)
            {
                intents.push(ReferenceIntent::Call {
                    method,
                    receiver: None,
                    line,
                    arg_count: None,
                });
            }
        }
    }
}

pub(crate) fn extract_decorator_names_python(
    entity_node: Node<'_>,
    source: &[u8],
    names: &mut Vec<String>,
) {
    let parent = match entity_node.parent() {
        Some(p) if p.kind() == "decorated_definition" => p,
        _ => return,
    };

    for i in 0..parent.child_count() {
        if let Some(child) = parent.child(i)
            && child.kind() == "decorator"
        {
            // Skip the leading '@' if present
            let mut start = child.start_byte();
            if start < source.len() && source[start] == b'@' {
                start += 1;
            }
            let end = child.end_byte().min(source.len());
            if start < end
                && let Ok(text) = std::str::from_utf8(&source[start..end])
            {
                names.push(format!("@{}", text.trim()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::parser::test_utils::parse_python_snippet;

    fn parse(code: &str) -> tree_sitter::Tree {
        parse_python_snippet(code).expect("Failed to parse Python code")
    }

    // ── handle_python_capture ────────────────────────────────────

    #[test]
    fn test_handle_python_capture_class() {
        let code = "class Foo: pass";
        let tree = parse(code);
        let class_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["class_definition"],
        )
        .expect("class_definition not found");
        // Find the identifier child for the class name
        let name_node = class_node
            .children(&mut class_node.walk())
            .find(|c| c.kind() == "identifier")
            .expect("identifier not found");
        let text = node_text(name_node, code.as_bytes());
        let result = handle_python_capture("python.class.name", &text, name_node);
        assert_eq!(
            result,
            Some(("Foo".to_string(), EntityKind::PythonClass, 1))
        );
    }

    #[test]
    fn test_handle_python_capture_function() {
        let code = "def foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let name_node = func_node
            .child_by_field_name("name")
            .expect("name field not found");
        let text = node_text(name_node, code.as_bytes());
        let result = handle_python_capture("python.function.name", &text, name_node);
        assert_eq!(
            result,
            Some(("foo".to_string(), EntityKind::PythonFunction, 1))
        );
    }

    #[test]
    fn test_handle_python_capture_method() {
        let code = "class Foo:\n    def bar(self): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let name_node = func_node
            .child_by_field_name("name")
            .expect("name field not found");
        let text = node_text(name_node, code.as_bytes());
        let result = handle_python_capture("python.function.name", &text, name_node);
        assert_eq!(
            result,
            Some(("bar".to_string(), EntityKind::PythonMethod, 2))
        );
    }

    #[test]
    fn test_handle_python_capture_constant() {
        let code = "FOO = 42";
        let tree = parse(code);
        let name_node =
            crate::pipeline::parser::test_utils::find_first_node(tree.root_node(), &["identifier"])
                .expect("identifier not found");
        let text = node_text(name_node, code.as_bytes());
        let result = handle_python_capture("python.constant.name", &text, name_node);
        assert_eq!(
            result,
            Some(("FOO".to_string(), EntityKind::PythonConstant, 1))
        );
    }

    #[test]
    fn test_handle_python_capture_unknown() {
        let code = "x = 1";
        let tree = parse(code);
        let name_node =
            crate::pipeline::parser::test_utils::find_first_node(tree.root_node(), &["identifier"])
                .expect("identifier not found");
        let text = node_text(name_node, code.as_bytes());
        let result = handle_python_capture("unknown.capture", &text, name_node);
        assert_eq!(result, None);
    }

    // ── is_inside_class_body ─────────────────────────────────────

    #[test]
    fn test_is_inside_class_body_true() {
        let code = "class Foo:\n    def bar(self): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        assert!(is_inside_class_body(func_node));
    }

    #[test]
    fn test_is_inside_class_body_false() {
        let code = "def foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        assert!(!is_inside_class_body(func_node));
    }

    // ── extract_call_intents_python ──────────────────────────────

    #[test]
    fn test_extract_call_simple_function() {
        let code = "foo()";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_call_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].method, "foo");
        assert_eq!(intents[0].receiver, None);
    }

    #[test]
    fn test_extract_call_with_receiver() {
        let code = "obj.method()";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_call_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].method, "method");
        assert_eq!(intents[0].receiver, Some("<obj>".to_string()));
    }

    #[test]
    fn test_extract_call_chained_receiver() {
        let code = "module.obj.method()";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_call_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].method, "method");
        assert_eq!(intents[0].receiver, Some("<module>.obj".to_string()));
    }

    #[test]
    fn test_extract_call_multiple_calls() {
        let code = "foo()\nbar()";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_call_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 2);
        assert_eq!(intents[0].method, "foo");
        assert_eq!(intents[1].method, "bar");
    }

    #[test]
    fn test_extract_call_nested() {
        let code = "foo(bar())";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_call_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 2);
        let methods: Vec<&str> = intents.iter().map(|i| i.method.as_str()).collect();
        assert!(methods.contains(&"foo"));
        assert!(methods.contains(&"bar"));
    }

    // ── extract_import_intents_python ────────────────────────────

    #[test]
    fn test_extract_import_simple() {
        let code = "import os";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_import_intents_python(tree.root_node(), code.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 1);
        match &intents[0] {
            ReferenceIntent::TypeReference { type_name, .. } => {
                assert_eq!(type_name, "os");
            }
            _ => panic!("Expected TypeReference"),
        }
    }

    #[test]
    fn test_extract_import_from() {
        let code = "from os import path";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_import_intents_python(tree.root_node(), code.as_bytes(), &mut intents);

        // Should contain a reference to the imported name
        let has_path = intents.iter().any(|i| {
            matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "path")
        });
        assert!(
            has_path,
            "Should have TypeReference for path, got: {:?}",
            intents
        );
    }

    #[test]
    fn imported_names_keep_the_path_they_stand_for() {
        let code = "import os, a.b.c\nimport a.b as c\nfrom . import views, forms as f\nfrom .models import Repo as R\n\
            from ..core import *\nfrom app.util import (helper, other)\nfrom __future__ import annotations\n\
            def run():\n    try:\n        import json\n    except ImportError:\n        from app import json\n";
        let tree = parse(code);
        let scope = extract_import_scope(tree.root_node(), code.as_bytes());
        let expected = [
            ("R", ".models.Repo"),
            ("a", "a"),
            ("c", "a.b"),
            ("f", ".forms"),
            ("helper", "app.util.helper"),
            ("json", "app.json"),
            ("json", "json"),
            ("os", "os"),
            ("other", "app.util.other"),
            ("views", ".views"),
        ];
        assert_eq!(
            scope.module_sources,
            expected.map(|(local, path)| (local.to_string(), path.to_string()))
        );
        assert_eq!(scope.wildcards, ["..core"]);
    }

    /// An alias is a name of this file alone: what it stands for is declared
    /// under another one.
    #[test]
    fn test_extract_import_aliased() {
        for (code, expected) in [
            ("import numpy as np", vec!["numpy"]),
            ("import os.path, sys", vec!["os.path", "sys"]),
            ("from os import path as p", vec!["path"]),
            ("from .models import Repo as R, Item", vec!["Repo", "Item"]),
        ] {
            let tree = parse(code);
            let mut intents = Vec::new();
            extract_import_intents_python(tree.root_node(), code.as_bytes(), &mut intents);
            let names: Vec<&str> = intents
                .iter()
                .map(|intent| match intent {
                    ReferenceIntent::TypeReference { type_name, .. } => type_name.as_str(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(names, expected, "{code}");
        }
    }

    // ── extract_value_references_python ──────────────────────────

    #[test]
    fn test_extract_value_reference_keyword_arg() {
        let code = "foo(bar=baz)";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_value_references_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        assert_eq!(intents.len(), 1);
        match &intents[0] {
            ReferenceIntent::ValueReference { value_name, .. } => {
                assert_eq!(value_name, "baz");
            }
            _ => panic!("Expected ValueReference"),
        }
    }

    #[test]
    fn test_extract_value_reference_filters_self() {
        let code = "foo(self=x)";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_value_references_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        // "self" is a reserved value, should be filtered
        let self_refs: Vec<_> = intents
            .iter()
            .filter(|i| matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "self"))
            .collect();
        assert!(
            self_refs.is_empty(),
            "self should be filtered as reserved value"
        );
    }

    /// What an attribute reads is a member of its object, which the file may
    /// tell the type of. The function of a call is read by none.
    #[test]
    fn an_attribute_reads_a_member_of_its_object() {
        let host = "
class Host:
    def __init__(self):
        self.chatter = Chat()

    def show(self, run):
        run(self.chatter.load_model, visible=self.chatter.loaded)
        self.chatter.start()
";
        for (code, expected) in [
            ("x = engine.chatter.loaded", vec!["<engine>.chatter loaded"]),
            (
                "button.click(engine.chatter.load, foo)",
                vec!["<engine>.chatter load"],
            ),
            ("engine.chatter.load(foo)", vec![]),
            (host, vec!["self chatter", "Chat load_model", "Chat loaded"]),
        ] {
            let tree = parse(code);
            let types = DeclaredTypes::of("python", tree.root_node(), code.as_bytes());
            let mut intents = Vec::new();
            extract_value_references_python(
                tree.root_node(),
                code.as_bytes(),
                &types,
                &mut intents,
            );
            let read: Vec<String> = intents
                .iter()
                .filter_map(|intent| match intent {
                    ReferenceIntent::MemberAccess {
                        member, receiver, ..
                    } => Some(format!("{receiver} {member}")),
                    ReferenceIntent::PassedFunction { .. } => None,
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(read, expected, "{code}");
        }
    }

    #[test]
    fn test_extract_value_reference_filters_cls() {
        let code = "foo(cls=x)";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_value_references_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        let cls_refs: Vec<_> = intents
            .iter()
            .filter(|i| matches!(i, ReferenceIntent::ValueReference { value_name, .. } if value_name == "cls"))
            .collect();
        assert!(
            cls_refs.is_empty(),
            "cls should be filtered as reserved value"
        );
    }

    // ── extract_inheritance_intents_python ───────────────────────

    #[test]
    fn test_extract_inheritance_single_parent() {
        let code = "class Foo(Bar): pass";
        let tree = parse(code);
        let class_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["class_definition"],
        )
        .expect("class_definition not found");
        let mut intents = Vec::new();
        extract_inheritance_intents_python(class_node, code.as_bytes(), &mut intents);

        let extends = crate::pipeline::parser::test_utils::collect_extends(&intents);
        assert_eq!(extends, &["Bar"]);
    }

    #[test]
    fn test_extract_inheritance_multiple_parents() {
        let code = "class Foo(Bar, Baz): pass";
        let tree = parse(code);
        let class_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["class_definition"],
        )
        .expect("class_definition not found");
        let mut intents = Vec::new();
        extract_inheritance_intents_python(class_node, code.as_bytes(), &mut intents);

        let extends = crate::pipeline::parser::test_utils::collect_extends(&intents);
        assert_eq!(extends.len(), 2);
        assert!(extends.contains(&"Bar"));
        assert!(extends.contains(&"Baz"));
    }

    /// Issue #187: only the positional base expressions are bases, each by
    /// its class name; the metaclass and type arguments are references.
    #[test]
    fn test_extract_inheritance_of_keyword_generic_and_dotted_bases() {
        for (bases, extends, references) in [
            ("Base, metaclass=Meta", vec!["Base"], vec!["Meta"]),
            ("metaclass=abc.ABCMeta", vec![], vec!["abc.ABCMeta"]),
            ("Repo[User]", vec!["Repo"], vec!["User"]),
            (
                "Mapping[str, List[User]], Mixin",
                vec!["Mapping", "Mixin"],
                vec!["List", "User"],
            ),
            ("models.Model", vec!["models.Model"], vec![]),
            ("db.models.Model", vec!["db.models.Model"], vec![]),
            ("bases()[0].Model", vec!["Model"], vec![]),
            (
                "generic.Repo[models.User]",
                vec!["generic.Repo"],
                vec!["models.User"],
            ),
            ("(Base)", vec!["Base"], vec![]),
            ("*bases, **options", vec![], vec![]),
            ("make_base(Other)", vec![], vec![]),
            (
                "six.with_metaclass(Meta, Base, Mixin)",
                vec!["Base", "Mixin"],
                vec!["Meta"],
            ),
        ] {
            let code = format!("class Foo({bases}): pass");
            let tree = parse(&code);
            let class_node = crate::pipeline::parser::test_utils::find_first_node(
                tree.root_node(),
                &["class_definition"],
            )
            .expect("class_definition not found");
            let mut intents = Vec::new();
            extract_inheritance_intents_python(class_node, code.as_bytes(), &mut intents);
            assert_eq!(
                crate::pipeline::parser::test_utils::collect_extends(&intents),
                extends,
                "{bases}"
            );
            let referenced: Vec<&str> = intents
                .iter()
                .filter_map(|intent| match intent {
                    ReferenceIntent::TypeReference { type_name, .. } => Some(type_name.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(referenced, references, "{bases}");
        }
    }

    #[test]
    fn test_extract_inheritance_none() {
        let code = "class Foo: pass";
        let tree = parse(code);
        let class_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["class_definition"],
        )
        .expect("class_definition not found");
        let mut intents = Vec::new();
        extract_inheritance_intents_python(class_node, code.as_bytes(), &mut intents);

        assert!(
            intents.is_empty(),
            "Expected no inheritance intents for class without parents"
        );
    }

    #[test]
    fn test_extract_inheritance_filters_self() {
        let code = "class Foo(self): pass";
        let tree = parse(code);
        let class_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["class_definition"],
        )
        .expect("class_definition not found");
        let mut intents = Vec::new();
        extract_inheritance_intents_python(class_node, code.as_bytes(), &mut intents);

        let self_refs: Vec<_> = intents
            .iter()
            .filter(|i| matches!(i, ReferenceIntent::Extends { parent, .. } if parent == "self"))
            .collect();
        assert!(
            self_refs.is_empty(),
            "self should be filtered as reserved value"
        );
    }

    // ── extract_decorator_intents_python ─────────────────────────

    #[test]
    fn test_extract_decorator_simple() {
        let code = "@staticmethod\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut intents = Vec::new();
        extract_decorator_intents_python(func_node, code.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 1);
        match &intents[0] {
            ReferenceIntent::Call {
                method, receiver, ..
            } => {
                assert_eq!(method, "staticmethod");
                assert_eq!(receiver, &None);
            }
            _ => panic!("Expected Call intent"),
        }
    }

    #[test]
    fn test_extract_decorator_with_call() {
        let code = "@route(\"/path\")\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut intents = Vec::new();
        extract_decorator_intents_python(func_node, code.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 1);
        match &intents[0] {
            ReferenceIntent::Call { method, .. } => {
                assert_eq!(method, "route");
            }
            _ => panic!("Expected Call intent"),
        }
    }

    #[test]
    fn test_extract_decorator_with_attribute() {
        let code = "@app.route\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut intents = Vec::new();
        extract_decorator_intents_python(func_node, code.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 1);
        match &intents[0] {
            ReferenceIntent::Call { method, .. } => {
                assert_eq!(method, "route");
            }
            _ => panic!("Expected Call intent"),
        }
    }

    #[test]
    fn test_extract_decorator_multiple() {
        let code = "@staticmethod\n@property\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut intents = Vec::new();
        extract_decorator_intents_python(func_node, code.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 2);
        let methods: Vec<&str> = intents
            .iter()
            .map(|i| match i {
                ReferenceIntent::Call { method, .. } => method.as_str(),
                _ => panic!("Expected Call intent"),
            })
            .collect();
        assert!(methods.contains(&"staticmethod"));
        assert!(methods.contains(&"property"));
    }

    #[test]
    fn test_extract_decorator_no_decorator() {
        let code = "def foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut intents = Vec::new();
        extract_decorator_intents_python(func_node, code.as_bytes(), &mut intents);

        assert!(
            intents.is_empty(),
            "Expected no decorator intents for undecorated function"
        );
    }

    // ── extract_decorator_names_python ───────────────────────────

    #[test]
    fn test_extract_decorator_names_simple() {
        let code = "@staticmethod\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut names = Vec::new();
        extract_decorator_names_python(func_node, code.as_bytes(), &mut names);

        assert_eq!(names, vec!["@staticmethod"]);
    }

    #[test]
    fn test_extract_decorator_names_with_call() {
        let code = "@route(\"/path\")\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut names = Vec::new();
        extract_decorator_names_python(func_node, code.as_bytes(), &mut names);

        assert_eq!(names.len(), 1);
        assert!(names[0].starts_with("@route"));
    }

    #[test]
    fn test_extract_decorator_names_multiple() {
        let code = "@staticmethod\n@property\ndef foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut names = Vec::new();
        extract_decorator_names_python(func_node, code.as_bytes(), &mut names);

        assert_eq!(names.len(), 2);
        assert!(names.contains(&"@staticmethod".to_string()));
        assert!(names.contains(&"@property".to_string()));
    }

    #[test]
    fn test_extract_decorator_names_no_decorator() {
        let code = "def foo(): pass";
        let tree = parse(code);
        let func_node = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        )
        .expect("function_definition not found");
        let mut names = Vec::new();
        extract_decorator_names_python(func_node, code.as_bytes(), &mut names);

        assert!(
            names.is_empty(),
            "Expected no decorator names for undecorated function"
        );
    }

    // ── extract_reference_intents_python (integration) ───────────

    #[test]
    fn test_extract_reference_intents_combined() {
        let code = "import os\n\ndef foo():\n    os.path.join(\"a\", \"b\")";
        let tree = parse(code);
        let mut intents = Vec::new();
        extract_reference_intents_python(
            tree.root_node(),
            code.as_bytes(),
            &DeclaredTypes::of("python", tree.root_node(), code.as_bytes()),
            &mut intents,
        );

        // Should have import reference + call intent
        let has_import = intents.iter().any(
            |i| matches!(i, ReferenceIntent::TypeReference { type_name, .. } if type_name == "os"),
        );
        let has_call = intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "join"));
        assert!(has_import, "Should have import reference for os");
        assert!(has_call, "Should have call intent for join");
    }
}
