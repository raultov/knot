use std::ops::Range;

use crate::models::{
    CallIntent, DECORATOR_RECEIVER, EntityKind, ImportScope, OF_FUNCTION, ReferenceIntent,
};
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
    extract_import_intents_python(node, source, types, &mut import_intents);
    for import in import_intents {
        intents.push(import);
    }

    extract_value_references_python(node, source, types, intents);
}

/// The name of `function`, what a call or a decorator applies, and its
/// receiver. `None` for what an expression returns (`handlers[0]()`).
fn applied_function(
    function: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<(String, Option<String>)> {
    match function.kind() {
        "identifier" => Some((node_text(function, source), None)),
        "attribute" => {
            let object = function.child_by_field_name("object")?;
            let method = function.child_by_field_name("attribute")?;
            let receiver = types.receiver(object, source);
            Some((node_text(method, source), Some(receiver)))
        }
        _ => None,
    }
}

/// The call a node makes, `None` for any other node.
fn single_call_intent_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let (method, receiver) = match node.kind() {
        "call" => applied_function(node.child_by_field_name("function")?, source, types)?,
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
    made.extend(import_intents(node, source, types));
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
    let imports = Imports::of(root, source, &[]);
    let mut scope = ImportScope {
        module_sources: imports.of_module,
        wildcards: imports.whole_modules,
        ..ImportScope::default()
    };
    for LocalImport {
        known_by, paths, ..
    } in imports.of_functions
    {
        let named = paths.into_iter().map(|path| (known_by.clone(), path));
        scope.module_sources.extend(named);
    }
    scope.module_sources.sort();
    scope.module_sources.dedup();
    scope
}

/// The names a module has from others ([`crate::models::ParsedEntity::given_names`]):
/// those it imports outside its functions and its classes.
pub(crate) fn given_names(root: Node<'_>, source: &[u8]) -> Vec<String> {
    let imports = Imports::of(root, source, &["function_definition", "class_definition"]);
    let named = imports.of_module.iter();
    let whole = imports.whole_modules.iter();
    let mut given: Vec<String> = named
        .map(|(name, path)| format!("{name}={path}"))
        .chain(whole.map(|module| format!("{WHOLE_MODULE}={module}")))
        .collect();
    given.sort();
    given.dedup();
    given
}

/// What the functions of a file import for themselves (issue #269).
pub(crate) fn imports_of_functions(root: Node<'_>, source: &[u8]) -> Vec<LocalImport> {
    Imports::of(root, source, &[]).of_functions
}

/// A name a function imports, seen in its `bytes` alone.
#[derive(Debug)]
pub(crate) struct LocalImport {
    pub name: String,
    /// The one the file knows it by, since another function may import another
    /// thing under its name: `open$app$db$open`. No name of Python holds a `$`.
    pub known_by: String,
    /// What it stands for: `try: import json`, `except: from app import json`.
    paths: Vec<String>,
    pub bytes: Range<usize>,
}

/// What the import statements of a file bind.
#[derive(Default)]
struct Imports {
    /// The names the whole module sees, those of its classes included.
    of_module: Vec<(String, String)>,
    whole_modules: Vec<String>,
    of_functions: Vec<LocalImport>,
}

/// A function importing names, all of its own but those it says to be
/// `global`.
struct Importing {
    bytes: Range<usize>,
    globals: Vec<String>,
}

impl Imports {
    /// What a file imports, the nodes of the kinds `apart` aside.
    fn of(root: Node<'_>, source: &[u8], apart: &[&str]) -> Self {
        let mut imports = Self::default();
        imports.collect(root, source, apart, None);
        for import in &mut imports.of_functions {
            let paths = import.paths.iter();
            let paths: Vec<String> = paths.map(|path| path.replace('.', OF_FUNCTION)).collect();
            let paths = paths.join(OF_FUNCTION);
            import.known_by = format!("{}{OF_FUNCTION}{paths}", import.name);
        }
        imports
    }

    /// Adds what `node` imports, in `function` if it is in one.
    fn collect(
        &mut self,
        node: Node<'_>,
        source: &[u8],
        apart: &[&str],
        function: Option<&mut Importing>,
    ) {
        match node.kind() {
            "import_statement" | "import_from_statement" => {
                self.add(node, source, function.as_deref());
                return;
            }
            "global_statement" => {
                if let Some(function) = function {
                    let mut cursor = node.walk();
                    let names = node.named_children(&mut cursor);
                    let names = names.map(|name| node_text(name, source));
                    function.globals.extend(names);
                }
                return;
            }
            _ => {}
        }
        let mut importing = Importing {
            bytes: node.byte_range(),
            globals: Vec::new(),
        };
        let mut function = if node.kind() == "function_definition" {
            Some(&mut importing)
        } else {
            function
        };
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if !apart.contains(&child.kind()) {
                self.collect(child, source, apart, function.as_deref_mut());
            }
        }
    }

    fn add(&mut self, statement: Node<'_>, source: &[u8], function: Option<&Importing>) {
        let path =
            |node: Node<'_>| -> String { node_text(node, source).split_whitespace().collect() };
        let module = statement.child_by_field_name("module_name").map(path);
        let mut cursor = statement.walk();
        for name in statement.children_by_field_name("name", &mut cursor) {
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
            match function.filter(|function| !function.globals.contains(&local)) {
                Some(function) => self.add_local(local, stands_for, &function.bytes),
                None => self.of_module.push((local, stands_for)),
            }
        }
        let mut cursor = statement.walk();
        let imports_all = statement
            .named_children(&mut cursor)
            .any(|child| child.kind() == "wildcard_import");
        self.whole_modules.extend(module.filter(|_| imports_all));
    }

    /// Adds the `name` that the function of these `bytes`, the last one read,
    /// imports from `path`.
    fn add_local(&mut self, name: String, path: String, bytes: &Range<usize>) {
        let of_function = self.of_functions.iter_mut().rev();
        let mut of_function = of_function.take_while(|import| import.bytes.end > bytes.start);
        let known = of_function.find(|import| import.name == name && import.bytes == *bytes);
        match known {
            Some(import) if import.paths.contains(&path) => {}
            Some(import) => import.paths.push(path),
            None => self.of_functions.push(LocalImport {
                name,
                known_by: String::new(),
                paths: vec![path],
                bytes: bytes.clone(),
            }),
        }
    }
}

pub(crate) fn extract_import_intents_python(
    node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    intents.extend(import_intents(node, source, types));
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_import_intents_python(child, source, types, intents);
    }
}

/// What an import statement names, by the name it is declared under: the
/// alias it is given here is a name of this file alone. That of a function
/// tells what it is too.
fn import_intents(node: Node<'_>, source: &[u8], types: &DeclaredTypes) -> Vec<ReferenceIntent> {
    if !matches!(node.kind(), "import_statement" | "import_from_statement") {
        return Vec::new();
    }
    let line = node.start_position().row + 1;
    let mut cursor = node.walk();
    node.children_by_field_name("name", &mut cursor)
        .filter_map(|name| {
            let Some(alias) = name.child_by_field_name("alias") else {
                return Some(node_text(name, source));
            };
            let of_function = types.imported(&node_text(alias, source), &alias.byte_range());
            of_function.or_else(|| Some(node_text(name.child_by_field_name("name")?, source)))
        })
        .map(|type_name| ReferenceIntent::TypeReference { type_name, line })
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

/// The calls the decorators of a definition make, each on its own line: what
/// the definition declares is not seen there.
pub(crate) fn extract_decorator_intents_python(
    entity_node: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let decorated = entity_node.parent();
    let Some(decorated) = decorated.filter(|parent| parent.kind() == "decorated_definition") else {
        return;
    };
    let mut cursor = decorated.walk();
    let calls = decorated
        .children(&mut cursor)
        .filter(|child| child.kind() == "decorator")
        .filter_map(|decorator| decorator_call(decorator, entity_node, source, types));
    push_calls(calls, intents);
}

/// The call `decorator` makes on `definition`: `@cached`, `@app.task`,
/// `@router.get("/items")`, the last two with their receiver (issue #267).
fn decorator_call(
    decorator: Node<'_>,
    definition: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
) -> Option<CallIntent> {
    let applied = decorator.named_child(0)?;
    let function = match applied.kind() {
        "call" => applied.child_by_field_name("function")?,
        _ => applied,
    };
    if is_python_reserved_value(&node_text(function, source))
        || is_read_from_replaced(function, definition, source)
    {
        return None;
    }
    let (method, receiver) = applied_function(function, source, types)?;
    Some(CallIntent {
        method,
        receiver: receiver.map(|receiver| format!("{DECORATOR_RECEIVER}{receiver}")),
        line: decorator.start_position().row + 1,
        arg_count: None,
    })
}

/// Whether `function` is read from the member of the class `definition` takes
/// the name of, as `size.setter` is before `def size`: it is one of a property,
/// which no file declares.
fn is_read_from_replaced(function: Node<'_>, definition: Node<'_>, source: &[u8]) -> bool {
    let Some(object) = function.child_by_field_name("object") else {
        return false;
    };
    // `@Base.size.setter`
    let replaced = object.child_by_field_name("attribute").unwrap_or(object);
    definition.child_by_field_name("name").is_some_and(|name| {
        is_inside_class_body(name) && node_text(name, source) == node_text(replaced, source)
    })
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
        let types = DeclaredTypes::of("python", tree.root_node(), code.as_bytes());
        extract_import_intents_python(tree.root_node(), code.as_bytes(), &types, &mut intents);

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
        let types = DeclaredTypes::of("python", tree.root_node(), code.as_bytes());
        extract_import_intents_python(tree.root_node(), code.as_bytes(), &types, &mut intents);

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
            ("json$json$app$json", "app.json"),
            ("json$json$app$json", "json"),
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
            let types = DeclaredTypes::of("python", tree.root_node(), code.as_bytes());
            extract_import_intents_python(tree.root_node(), code.as_bytes(), &types, &mut intents);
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

    /// The calls the decorators of the first function of `code` make:
    /// `<line> <receiver>.<name>`.
    fn decorator_calls(code: &str) -> Vec<String> {
        let tree = parse(code);
        let function = crate::pipeline::parser::test_utils::find_first_node(
            tree.root_node(),
            &["function_definition"],
        );
        let types = DeclaredTypes::of("python", tree.root_node(), code.as_bytes());
        let mut intents = Vec::new();
        let function = function.expect("function_definition not found");
        extract_decorator_intents_python(function, code.as_bytes(), &types, &mut intents);
        let calls = intents.iter().map(|intent| match intent {
            ReferenceIntent::Call {
                method,
                receiver,
                line,
                ..
            } => match receiver {
                Some(receiver) => format!("{line} {receiver}.{method}"),
                None => format!("{line} {method}"),
            },
            other => panic!("Expected Call intent, not {other:?}"),
        });
        calls.collect()
    }

    /// Issue #267: what a decorator is read from is the receiver of its call.
    #[test]
    fn test_extract_decorator_intents() {
        for (code, expected) in [
            ("def foo(): pass", vec![]),
            ("@staticmethod\ndef foo(): pass", vec!["1 staticmethod"]),
            ("@route(\"/path\")  # why\ndef foo(): pass", vec!["1 route"]),
            ("@app.route\ndef foo(): pass", vec!["1 @<app>.route"]),
            ("@app.route(\"/\")\ndef foo(): pass", vec!["1 @<app>.route"]),
            (
                "@app.jobs.task()\ndef foo(): pass",
                vec!["1 @<app>.jobs.task"],
            ),
            (
                "@staticmethod\n@property\ndef foo(): pass",
                vec!["1 staticmethod", "2 property"],
            ),
            (
                "import web\nrouter = web.Router()\n@router.get(\"/\")\ndef foo(): pass",
                vec!["3 @web.Router.get"],
            ),
            ("@handlers[0]\ndef foo(): pass", vec![]),
            // The property of the class that the function replaces.
            ("class A:\n    @foo.setter\n    def foo(self): pass", vec![]),
            (
                "class A:\n    @Base.foo.setter\n    def foo(self): pass",
                vec![],
            ),
            (
                "class A:\n    foo = attr.ib()\n    @foo.default\n    def _foo(self): pass",
                vec!["3 @self.foo=attr.ib().default"],
            ),
            // A module named like the function.
            (
                "import foo\n@foo.cached\ndef foo(): pass",
                vec!["2 @foo.cached"],
            ),
        ] {
            assert_eq!(decorator_calls(code), expected, "{code}");
        }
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
