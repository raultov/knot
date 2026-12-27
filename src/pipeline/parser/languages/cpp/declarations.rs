//! The functions and the types a C or C++ file declares, each with the scopes
//! it is in.

use tree_sitter::Node;

use super::objc;
use crate::pipeline::parser::utils::{node_text, signature_text};

/// Extensions of the files compiled on their own, unlike a header.
const SOURCE_EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx", "m", "mm"];

/// The nodes a class, a struct or a union is written as.
const CLASSES: [&str; 3] = ["class_specifier", "struct_specifier", "union_specifier"];

/// A function, a type or a namespace of a file.
pub(crate) struct Declared<'t> {
    pub name: String,
    /// The namespaces and the classes it is in, those its own name is written
    /// with included: `eng::Motor` for `void eng::Motor::start() {}`.
    pub scope: Option<String>,
    /// The statement declaring it, its body included.
    pub node: Node<'t>,
    /// The line of its name, from 0.
    pub row: usize,
    pub signature: Option<String>,
}

impl<'t> Declared<'t> {
    /// What `node` declares under `name`, in `around` besides the scopes the
    /// name is written with.
    fn named(name: Node<'_>, node: Node<'t>, mut around: Vec<String>, source: &[u8]) -> Self {
        let (mut names, last) = names_of(name, source);
        let name = names.pop().unwrap_or_default();
        // `void ::open() {}`
        around.extend(names.into_iter().filter(|name| !name.is_empty()));
        Self {
            name,
            scope: (!around.is_empty()).then(|| around.join("::")),
            node,
            row: last.start_position().row,
            signature: None,
        }
    }
}

/// The names of the path `name`, without their template arguments, and the
/// node of the last one: `Outer`, `Stack`, `push` for `Outer::Stack<T>::push`.
/// A name of the global scope (`::open`) starts with an empty one.
pub(crate) fn names_of<'t>(name: Node<'t>, source: &[u8]) -> (Vec<String>, Node<'t>) {
    let mut names = Vec::new();
    let mut current = name;
    loop {
        let field = |field| current.child_by_field_name(field);
        match current.kind() {
            "qualified_identifier" => {
                match field("scope") {
                    Some(scope) => names.extend(names_of(scope, source).0),
                    None => names.push(String::new()),
                }
                match field("name") {
                    Some(name) => current = name,
                    None => return (names, current),
                }
            }
            "template_type" | "template_function" | "template_method" => match field("name") {
                Some(name) => current = name,
                None => return (names, current),
            },
            // `ptr->template run<int>()`
            "dependent_name" => match current.named_child(0) {
                Some(name) => current = name,
                None => return (names, current),
            },
            "nested_namespace_specifier" => {
                let written = node_text(current, source);
                names.extend(written.split("::").map(|name| name.trim().to_string()));
                return (names, current);
            }
            "operator_cast" => {
                names.push(cast_name(current, source));
                return (names, current);
            }
            _ => {
                names.push(node_text(current, source));
                return (names, current);
            }
        }
    }
}

/// `operator bool` for `operator bool() const`.
fn cast_name(cast: Node<'_>, source: &[u8]) -> String {
    let written = node_text(cast, source);
    let name = written.split('(').next().unwrap_or(&written);
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `node` is the name of something, or a path to one.
pub(super) fn is_name(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "field_identifier"
            | "type_identifier"
            | "namespace_identifier"
            | "qualified_identifier"
            | "template_function"
            | "template_method"
            | "template_type"
            | "dependent_name"
            | "operator_name"
            | "operator_cast"
            | "destructor_name"
    )
}

/// The name the function declarator `declarator` declares: none for a pointer
/// to a function (`int (*callback)(int)`).
fn declared_name(declarator: Node<'_>) -> Option<Node<'_>> {
    if declarator.kind() == "operator_cast" {
        return Some(declarator);
    }
    let mut name = declarator.child_by_field_name("declarator")?;
    // `int (max)(int a)`, `void stop [[noreturn]] ()`
    while matches!(
        name.kind(),
        "parenthesized_declarator" | "attributed_declarator"
    ) {
        name = name.named_child(0)?;
    }
    is_name(name).then_some(name)
}

/// The function `captured` declares, being its declarator or the name in it:
/// none for a parameter, a variable or a type.
pub(crate) fn declared_function<'t>(captured: Node<'t>, source: &[u8]) -> Option<Declared<'t>> {
    if captured.kind() == "type_identifier" {
        return function_of_macro(captured, source);
    }
    let mut declarator = captured;
    while !matches!(declarator.kind(), "function_declarator" | "operator_cast") {
        declarator = declarator.parent()?;
    }
    let name = declared_name(declarator)?;
    let node = statement_of(declarator)?;
    let has_body = node.kind() == "function_definition";
    let is_friend = node
        .parent()
        .is_some_and(|parent| parent.kind() == "friend_declaration");
    if !has_body && (is_friend || is_in_body(node)) {
        return None;
    }
    if let Some((selector, signature)) = objc::method(node, name, source) {
        return Some(Declared {
            name: selector,
            scope: objc::container_around(node, source).map(|around| around.class),
            node,
            row: name.start_position().row,
            signature: Some(signature),
        });
    }
    let mut declared = Declared::named(name, node, scopes_around(node, is_friend, source), source);
    declared.signature = Some(signature_text(declarator, source));
    Some(declared)
}

/// The function named after the macro `name` that writes its start: `TEST` for
/// `TEST(suite, name) { … }`, which C reads as something of the type `TEST`.
/// So is one whose type is not written: `main(argc, argv) { … }`.
fn function_of_macro<'t>(name: Node<'t>, source: &[u8]) -> Option<Declared<'t>> {
    let node = name.parent()?;
    let arguments = node.child_by_field_name("declarator")?;
    let mut declared = Declared::named(name, node, Vec::new(), source);
    let arguments = match untyped_parameters(node, source) {
        // Those declared after the brackets are left out.
        Some(written) => {
            let mut depth = 0_i32;
            let end = written.find(|c: char| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                depth == 0
            })?;
            written[..=end].to_string()
        }
        None if arguments.kind() == "identifier" => return None,
        None => signature_text(arguments, source),
    };
    declared.signature = Some(signature_text(name, source) + &arguments);
    Some(declared)
}

/// What is between the name of the function `definition` and its body, when its
/// type is not written: `(argc, argv) char **argv;`. The grammar is given a
/// name instead ([`super::gaps`]).
pub(crate) fn untyped_parameters<'s>(definition: Node<'_>, source: &'s [u8]) -> Option<&'s str> {
    let field = |name| definition.child_by_field_name(name);
    field("declarator").filter(|declarator| declarator.kind() == "identifier")?;
    let written = field("type")?.end_byte()..field("body")?.start_byte();
    let written = std::str::from_utf8(source.get(written)?).ok()?.trim();
    written.starts_with('(').then_some(written)
}

/// The statement the declarator of a function is of, through those of the type
/// it returns: `char **names()`, `void (*handler(int signal))(int)`.
fn statement_of(declarator: Node<'_>) -> Option<Node<'_>> {
    let mut node = declarator.parent()?;
    loop {
        match node.kind() {
            "function_definition" | "declaration" | "field_declaration" => return Some(node),
            "pointer_declarator"
            | "reference_declarator"
            | "parenthesized_declarator"
            | "array_declarator"
            | "attributed_declarator"
            | "function_declarator"
            | "qualified_identifier" => node = node.parent()?,
            _ => return None,
        }
    }
}

/// Whether the statement `node` is one of the body of a function. What looks
/// there like the declaration of a function is that of a variable: `Repo
/// repo(path);`.
pub(crate) fn is_in_body(node: Node<'_>) -> bool {
    let mut around = node.parent();
    while let Some(parent) = around {
        match parent.kind() {
            "field_declaration_list" => return false,
            "function_definition" | "lambda_expression" => return true,
            _ => around = parent.parent(),
        }
    }
    false
}

/// The namespaces and the classes around `node`, the outermost first. A friend
/// function is of no class.
fn scopes_around(node: Node<'_>, is_friend: bool, source: &[u8]) -> Vec<String> {
    let mut scopes = Vec::new();
    let mut around = node.parent();
    while let Some(parent) = around {
        // What C declares among the members of a class of Objective-C is of the
        // file.
        let is_class =
            CLASSES.contains(&parent.kind()) && objc::container(parent, source).is_none();
        if (is_class && !is_friend || parent.kind() == "namespace_definition")
            && let Some(name) = scope_name(parent)
        {
            scopes.push(names_of(name, source).0.join("::"));
        }
        around = parent.parent();
    }
    scopes.reverse();
    scopes
}

/// The other name `name` that `namespace name = eng::motors;` gives a
/// namespace, whose path is its signature.
pub(crate) fn namespace_alias<'t>(name: Node<'t>, source: &[u8]) -> Option<Declared<'t>> {
    let node = name.parent()?;
    let last = u32::try_from(node.named_child_count())
        .ok()?
        .checked_sub(1)?;
    let named = node
        .named_child(last)
        .filter(|named| named.id() != name.id())?;
    let mut declared = Declared::named(name, node, scopes_around(node, false, source), source);
    declared.signature = Some(names_of(named, source).0.join("::"));
    Some(declared)
}

/// The path of the namespace `namespace` defines, with those around it: `None`
/// for one without a name.
pub(crate) fn namespace_path(namespace: Node<'_>, source: &[u8]) -> Option<String> {
    let mut scopes = scopes_around(namespace, false, source);
    let name = namespace.child_by_field_name("name")?;
    scopes.extend(names_of(name, source).0);
    Some(scopes.join("::"))
}

/// The name of a class or of a namespace: `Point` for `typedef struct { … }
/// Point;`.
fn scope_name(scope: Node<'_>) -> Option<Node<'_>> {
    let defined = || {
        let definition = scope
            .parent()
            .filter(|node| node.kind() == "type_definition")?;
        let name = definition.child_by_field_name("declarator")?;
        (name.kind() == "type_identifier").then_some(name)
    };
    scope.child_by_field_name("name").or_else(defined)
}

/// The type or the namespace defined as `name`: none for one only named
/// (`struct point *p`, `class Repo;`).
pub(crate) fn declared_type<'t>(name: Node<'t>, source: &[u8]) -> Option<Declared<'t>> {
    let node = name.parent()?;
    node.child_by_field_name("body")?;
    let mut scopes = scopes_around(node, false, source);
    // `class ::Repo`
    scopes.retain(|scope| !scope.is_empty());
    Some(Declared::named(name, node, scopes, source))
}

/// The property of Objective-C `declarator`, one of a field for the grammar,
/// declares.
pub(crate) fn declared_property<'t>(declarator: Node<'t>, source: &[u8]) -> Option<Declared<'t>> {
    let node = declarator
        .parent()
        .filter(|field| objc::is_property(*field, source))?;
    let mut name = declarator;
    // `*pump`, `(^handler)(int)`
    while name.kind() != "field_identifier" {
        let inner = name.child_by_field_name("declarator");
        name = inner.or_else(|| {
            name.named_child(name.named_child_count().checked_sub(1)?.try_into().ok()?)
        })?;
    }
    let around = objc::container_around(node, source)?;
    let from = source[..node.start_byte()]
        .iter()
        .rposition(|byte| *byte == b'@');
    let written = &source[from.unwrap_or(node.start_byte())..node.end_byte()];
    let signature = String::from_utf8_lossy(written);
    Some(Declared {
        name: node_text(name, source),
        scope: Some(around.class),
        node,
        row: name.start_position().row,
        signature: Some(signature.trim_end_matches(';').to_string()),
    })
}

/// The type `typedef struct { … } name;` defines, its specifier with it. The
/// one of `typedef struct point { … } point;` has that name already.
pub(crate) fn typedef_type<'t>(name: Node<'t>, source: &[u8]) -> Option<(Declared<'t>, Node<'t>)> {
    let node = name
        .parent()
        .filter(|node| node.kind() == "type_definition")?;
    let specifier = node.child_by_field_name("type")?;
    specifier.child_by_field_name("body")?;
    let declared = Declared::named(name, node, scopes_around(node, false, source), source);
    let own_name = specifier.child_by_field_name("name");
    let is_own = own_name.is_some_and(|own| node_text(own, source) == declared.name);
    (!is_own).then_some((declared, specifier))
}

/// Whether `path` names a C or C++ source file, not a header.
fn is_source_file(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension))
}

/// The name of the source file an `#include` of `path` (`"../src/rt.c"`)
/// compiles with the file it is written in, `None` for a header.
pub(crate) fn included_source(path: &str) -> Option<String> {
    let path = path.trim_matches(['"', '<', '>']);
    let name = path.rsplit(['/', '\\']).next()?;
    is_source_file(name).then(|| name.to_string())
}

/// Whether only `file_path` can call the function `node` declares or
/// defines: it has internal linkage, being `static` outside a class or in an
/// unnamed namespace, and the file is not a header (issue #200).
pub(crate) fn has_internal_linkage(node: Node<'_>, source: &[u8], file_path: &str) -> bool {
    if !is_source_file(file_path) {
        return false;
    }
    let mut internal = node.children(&mut node.walk()).any(|child| {
        child.kind() == "storage_class_specifier" && node_text(child, source) == "static"
    });
    let mut scope = node.parent();
    while let Some(enclosing) = scope {
        match enclosing.kind() {
            // A `static` member belongs to its class, not to the file.
            kind if CLASSES.contains(&kind) => {
                return internal && objc::container(enclosing, source).is_some();
            }
            "namespace_definition" => {
                internal |= enclosing.child_by_field_name("name").is_none();
            }
            _ => {}
        }
        scope = enclosing.parent();
    }
    internal
}
