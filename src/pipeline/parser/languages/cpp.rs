use crate::models::{CallIntent, ReferenceIntent};
use crate::pipeline::parser::utils::{node_text, signature_text};
use tree_sitter::Node;

fn node_name(node: Node<'_>, source: &[u8]) -> Option<String> {
    let name_node = node.child_by_field_name("name")?;
    let name = std::str::from_utf8(&source[name_node.byte_range()]).ok()?;
    Some(name.trim().to_string())
}

/// The scope a C++ entity's FQN is qualified with: the namespaces and
/// classes enclosing `node`, outermost first, then for a function the scope
/// its own name is written with (`Motor` for `void Motor::start() {}`).
///
/// Only the function's own declarator is read. A qualified name in its
/// return type (`std::string Gauge::label()`), parameters or body
/// (`eng::Motor m;`) says nothing about where the function belongs
/// (issue #111).
pub(crate) fn build_cpp_fqn(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut parts = Vec::new();

    let mut current = node.parent();

    while let Some(parent) = current {
        match parent.kind() {
            "class_specifier" | "struct_specifier" | "namespace_definition" => {
                if let Some(name) = node_name(parent, source) {
                    parts.push(name);
                }
            }
            _ => {}
        }
        current = parent.parent();
    }
    parts.reverse();
    parts.extend(declarator_scope(node, source));

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

/// The scope segments the name of the function `node` declares or defines
/// is qualified with: `["eng", "Motor"]` for `int eng::Motor::stop() {}`,
/// none for an unqualified name or another kind of node.
fn declarator_scope(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut scope = Vec::new();
    if !matches!(
        node.kind(),
        "function_definition" | "declaration" | "field_declaration"
    ) {
        return scope;
    }
    // Through the pointer and reference declarators of the return type
    // down to the function declarator, then to the declared name.
    let mut declarator = node.child_by_field_name("declarator");
    while let Some(d) = declarator
        && d.kind() != "function_declarator"
    {
        declarator = match d.kind() {
            "pointer_declarator" | "reference_declarator" => d
                .child_by_field_name("declarator")
                .or_else(|| d.named_children(&mut d.walk()).last()),
            _ => None,
        };
    }
    let mut name = declarator.and_then(|d| d.child_by_field_name("declarator"));
    while let Some(qualified) = name.filter(|n| n.kind() == "qualified_identifier") {
        if let Some(segment) = qualified.child_by_field_name("scope") {
            // `Stack<T>::push` belongs to `Stack`.
            let text = node_text(segment, source);
            let segment = text.split('<').next().unwrap_or(&text).trim();
            if !segment.is_empty() {
                scope.push(segment.to_string());
            }
        }
        name = qualified.child_by_field_name("name");
    }
    scope
}

/// Extensions of the files compiled on their own, unlike a header.
const SOURCE_EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx"];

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
            "class_specifier" | "struct_specifier" | "union_specifier" => return false,
            "namespace_definition" => {
                internal |= enclosing.child_by_field_name("name").is_none();
            }
            _ => {}
        }
        scope = enclosing.parent();
    }
    internal
}

/// The name a qualified function declarator declares: its innermost `name`
/// (`run` for `a::b::C::D::run`, `~Pump` for `Pump::~Pump`), when it names a
/// function, a method, an operator or a destructor (issue #157).
pub(crate) fn qualified_declarator_name(qualified: Node<'_>) -> Option<Node<'_>> {
    let mut name = qualified.child_by_field_name("name")?;
    while name.kind() == "qualified_identifier" {
        name = name.child_by_field_name("name")?;
    }
    matches!(
        name.kind(),
        "identifier" | "field_identifier" | "operator_name" | "destructor_name"
    )
    .then_some(name)
}

/// The function a callee names without its template arguments: `make` for
/// `make<int>`, `get` for the `get<int>` of `r.get<int>()` (issue #156).
fn template_callee_name(callee: Node<'_>, source: &[u8]) -> String {
    match callee.kind() {
        "template_function" | "template_method" => callee
            .child_by_field_name("name")
            .map_or_else(|| node_text(callee, source), |name| node_text(name, source)),
        _ => node_text(callee, source),
    }
}

/// The method and receiver of a call through a qualified name:
/// `("clamp_to", "qa")` for `qa::clamp_to<int>`, `("size", "std::vector")`
/// for `std::vector<int>::size`. Template arguments are dropped
/// structurally, so `ns::f<std::string>` keeps `ns` as its receiver.
fn qualified_callee(qualified: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    let mut scope = Vec::new();
    let mut current = qualified;
    while current.kind() == "qualified_identifier" {
        if let Some(segment) = current.child_by_field_name("scope") {
            let segment = match segment.kind() {
                "template_type" => segment.child_by_field_name("name").unwrap_or(segment),
                _ => segment,
            };
            scope.push(node_text(segment, source));
        }
        current = current.child_by_field_name("name")?;
    }
    let receiver = (!scope.is_empty()).then(|| scope.join("::"));
    Some((template_callee_name(current, source), receiver))
}

pub(crate) fn extract_reference_intents_cpp(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    crate::pipeline::parser::utils::convert_call_intents_to_reference_intents(
        node,
        source,
        intents,
        extract_call_intents_cpp,
    );
}

fn extract_call_expr_intent(node: Node<'_>, source: &[u8], intents: &mut Vec<CallIntent>) {
    let line = node.start_position().row + 1;

    // Comments inside the argument list are named nodes too (issue #38).
    let arg_count = node.child_by_field_name("arguments").map(|args_node| {
        let mut cursor = args_node.walk();
        args_node
            .named_children(&mut cursor)
            .filter(|c| c.kind() != "comment")
            .count()
    });

    if let Some(function_node) = node.child_by_field_name("function") {
        let kind = function_node.kind();
        if kind == "identifier" || kind == "field_identifier" || kind == "template_function" {
            intents.push(CallIntent {
                method: template_callee_name(function_node, source),
                receiver: None,
                line,
                arg_count,
            });
        } else if kind == "field_expression" {
            let mut receiver = None;
            let mut method = None;

            let mut child = function_node.child(0);
            while let Some(c) = child {
                if c.kind() == "identifier" || c.kind() == "this" {
                    if receiver.is_none() {
                        receiver = Some(node_text(c, source));
                    } else if method.is_none() {
                        method = Some(node_text(c, source));
                    }
                } else if c.kind() == "field_identifier" || c.kind() == "template_method" {
                    method = Some(template_callee_name(c, source));
                }
                child = c.next_sibling();
            }

            if let Some(m) = method {
                intents.push(CallIntent {
                    method: m,
                    receiver,
                    line,
                    arg_count,
                });
            }
        } else if kind == "qualified_identifier"
            && let Some((method, receiver)) = qualified_callee(function_node, source)
        {
            intents.push(CallIntent {
                method,
                receiver,
                line,
                arg_count,
            });
        }
    }
}

fn extract_type_identifier_intent(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<CallIntent>,
) -> bool {
    if let Some(parent) = node.parent() {
        if parent.kind() == "qualified_identifier" {
            let text = node_text(parent, source);
            let mut parts: Vec<&str> = text.split("::").collect();

            if !parts.is_empty() {
                let type_name = parts.pop().unwrap().to_string();
                let receiver = if parts.is_empty() {
                    None
                } else {
                    Some(parts.join("::"))
                };
                intents.push(CallIntent {
                    method: type_name,
                    receiver,
                    line: node.start_position().row + 1,
                    arg_count: None,
                });
            }
            true
        } else {
            intents.push(CallIntent {
                method: node_text(node, source),
                receiver: None,
                line: node.start_position().row + 1,
                arg_count: None,
            });
            false
        }
    } else {
        false
    }
}

pub(crate) fn extract_call_intents_cpp(
    node: Node<'_>,
    source: &[u8],
    intents: &mut Vec<CallIntent>,
) {
    if node.kind() == "call_expression" {
        extract_call_expr_intent(node, source, intents);
    } else if node.kind() == "identifier" {
        let text = node_text(node, source);
        if text
            .chars()
            .all(|c| c.is_uppercase() || c == '_' || c.is_numeric())
            && text.chars().any(|c| c.is_alphabetic())
        {
            intents.push(CallIntent {
                method: text,
                receiver: None,
                line: node.start_position().row + 1,
                arg_count: None,
            });
        }
    } else if node.kind() == "preproc_include" {
        if let Some(path_node) = node.child_by_field_name("path") {
            let mut path_str = node_text(path_node, source);
            if path_str.starts_with('"') || path_str.starts_with('<') {
                path_str = path_str[1..path_str.len() - 1].to_string();
            }
            intents.push(CallIntent {
                method: path_str,
                receiver: None,
                line: node.start_position().row + 1,
                arg_count: None,
            });
        }
    } else if node.kind() == "type_identifier" {
        let skip_children = extract_type_identifier_intent(node, source, intents);
        if skip_children {
            return;
        }
    }

    // Recursively process children
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_call_intents_cpp(child, source, intents);
    }
}

pub(crate) fn extract_cpp_signature(entity_node: Node<'_>, source: &[u8]) -> Option<String> {
    fn find_func_declarator(node: Node<'_>, depth: u32) -> Option<Node<'_>> {
        if depth > 4 {
            return None;
        }
        if node.kind() == "function_declarator" {
            return Some(node);
        }
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i)
                && let Some(result) = find_func_declarator(child, depth + 1)
            {
                return Some(result);
            }
        }
        None
    }
    find_func_declarator(entity_node, 0).map(|n| signature_text(n, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RelationshipType;
    use tree_sitter::Parser;
    use tree_sitter::StreamingIterator;

    fn get_parser() -> Parser {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_cpp::LANGUAGE.into())
            .unwrap();
        parser
    }

    /// Issue #38: comments inside an argument list are not arguments.
    #[test]
    fn test_call_arg_count_excludes_comments() {
        let code = "void f() { obj.draw(1, /* width */ 2); reset(); }";
        let tree = get_parser().parse(code, None).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_cpp(tree.root_node(), code.as_bytes(), &mut intents);
        let arities: Vec<(String, Option<usize>)> = intents
            .into_iter()
            .map(|i| (i.method, i.arg_count))
            .collect();
        assert!(
            arities.contains(&("draw".to_string(), Some(2))),
            "{arities:?}"
        );
        assert!(
            arities.contains(&("reset".to_string(), Some(0))),
            "{arities:?}"
        );
    }

    /// `(name, fqn)` of the entities of `kind` a C or C++ snippet gives.
    fn extracted(
        source: &str,
        cpp: bool,
        kind: crate::models::EntityKind,
    ) -> Vec<(String, String)> {
        use crate::pipeline::parser::extractor::extract_entities;
        let (language, query, lang_name, file) = if cpp {
            (
                tree_sitter_cpp::LANGUAGE.into(),
                include_str!("../../../../queries/cpp.scm"),
                "cpp",
                "src/a.cpp",
            )
        } else {
            (
                tree_sitter_c::LANGUAGE.into(),
                include_str!("../../../../queries/c.scm"),
                "c",
                "src/a.c",
            )
        };
        let mut found: Vec<(String, String)> =
            extract_entities(source, language, query, lang_name, file, "test_repo")
                .expect("extraction")
                .into_iter()
                .filter(|e| e.kind == kind)
                .map(|e| (e.name, e.fqn))
                .collect();
        found.sort();
        found
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(name, fqn)| (name.to_string(), fqn.to_string()))
            .collect()
    }

    /// Issue #200: the functions of a source file no other file can call, and
    /// the source files compiled with it.
    #[test]
    fn test_internal_linkage() {
        use crate::pipeline::parser::extractor::extract_entities;
        let c = "\
#include \"util.h\"
#include \"parts/rt.c\"
#ifdef EXTRA
#include <extra.c>
#endif
static int scale(int x) { return x; }
inline static char **names(void) { return 0; }
int run(void) { static int count = 0; return count; }
";
        let cpp = "\
static int proto(int x);
template <typename T> static T twice(T x) { return x + x; }
namespace { int hidden() { return 1; } }
namespace shop { static int local() { return 1; } int open() { return 2; } }
struct Motor { static int count(); static int make() { return 1; } };
int Motor::count() { return 0; }
";
        let extracted = |source: &str, file: &str| {
            let (language, query, lang_name) = if file.ends_with(".c") {
                let query = include_str!("../../../../queries/c.scm");
                (tree_sitter_c::LANGUAGE.into(), query, "c")
            } else {
                let query = include_str!("../../../../queries/cpp.scm");
                (tree_sitter_cpp::LANGUAGE.into(), query, "cpp")
            };
            extract_entities(source, language, query, lang_name, file, "repo").expect("extraction")
        };
        let internal = |source: &str, file: &str| -> Vec<String> {
            let mut names: Vec<String> = extracted(source, file)
                .into_iter()
                .filter(|e| e.internal_linkage)
                .map(|e| e.name)
                .collect();
            names.sort();
            names
        };
        assert_eq!(internal(c, "src/a.c"), ["names", "scale"]);
        assert_eq!(
            internal(cpp, "src/a.cpp"),
            ["hidden", "local", "proto", "twice"]
        );
        // The files including a header can call what it defines.
        assert!(internal(c, "src/a.h").is_empty());
        assert!(internal(cpp, "src/a.hpp").is_empty());

        let included = |source: &str, file: &str| -> Vec<String> {
            extracted(source, file)
                .into_iter()
                .flat_map(|e| e.included_sources)
                .collect()
        };
        assert_eq!(included(c, "src/a.c"), ["rt.c", "extra.c"]);
        // A file of `#include`s only, compiling the others as one.
        let unity = "#include \"rt.c\"\n#include \"dl.c\"\n";
        assert_eq!(included(unity, "src/all.c"), ["rt.c", "dl.c"]);
    }

    /// Issue #110: a function-like macro is a macro definition like an
    /// object-like one, and a function returning a pointer to a pointer is
    /// a function, in C and in C++.
    #[test]
    fn test_function_like_macros_and_double_pointer_returns() {
        use crate::models::EntityKind;
        let source = "\
#define LIMIT 10
#define SQUARE(x) ((x) * (x))

char **split_words(const char *s) { return 0; }
char ***deeper(void) { return 0; }
int area(int w) { return SQUARE(w) + LIMIT; }
";
        for cpp in [false, true] {
            assert_eq!(
                extracted(source, cpp, EntityKind::MacroDefinition),
                pairs(&[("LIMIT", "LIMIT"), ("SQUARE", "SQUARE")]),
                "cpp={cpp}"
            );
        }
        assert_eq!(
            extracted(source, false, EntityKind::CFunction),
            pairs(&[
                ("area", "area"),
                ("deeper", "deeper"),
                ("split_words", "split_words")
            ])
        );
        let cpp_source = "\
struct Text { char **lines(); };
char **Text::lines() { return 0; }
char **split_words(const char *s) { return 0; }
";
        assert_eq!(
            extracted(cpp_source, true, EntityKind::CppMethod),
            pairs(&[
                ("lines", "Text::lines"),
                ("lines", "Text::lines"),
                ("split_words", "split_words")
            ])
        );
    }

    /// Issue #111: a function's FQN comes from the namespaces and classes
    /// around it and from the scope its own name is written with — never
    /// from a qualified name of its return type or body. A definition
    /// qualified by several scopes is indexed too.
    #[test]
    fn test_cpp_function_fqn_reads_its_own_declarator_only() {
        use crate::models::EntityKind;
        let source = "\
namespace eng {
struct Motor { void start(); int stop(); std::string label() const; };
void Motor::start() {}
}
int eng::Motor::stop() { return 1; }
std::string eng::Motor::label() const { return \"m\"; }
int run_motor() {
    eng::Motor m;
    return 0;
}
struct Gauge { std::string name; int label() const; };
std::string Gauge::label() const { return \"g\"; }
template <typename T> struct Stack { void push(T); };
template <typename T> void Stack<T>::push(T value) {}
std::vector<int> *eng::Motor::parts() { return nullptr; }
";
        assert_eq!(
            extracted(source, true, EntityKind::CppMethod),
            pairs(&[
                ("label", "Gauge::label"),
                ("label", "Gauge::label"),
                ("label", "eng::Motor::label"),
                ("label", "eng::Motor::label"),
                ("parts", "eng::Motor::parts"),
                ("push", "Stack::push"),
                ("push", "Stack::push"),
                ("run_motor", "run_motor"),
                ("start", "eng::Motor::start"),
                ("start", "eng::Motor::start"),
                ("stop", "eng::Motor::stop"),
                ("stop", "eng::Motor::stop"),
            ])
        );
        // A member using a qualified type does not move its class.
        assert_eq!(
            extracted(source, true, EntityKind::CStruct),
            pairs(&[
                ("Gauge", "Gauge"),
                ("Motor", "eng::Motor"),
                ("Stack", "Stack")
            ])
        );
    }

    /// Issue #157: a destructor is indexed like a constructor, declared or
    /// defined in its class or out of it, and a definition is indexed
    /// however many scopes qualify its name.
    #[test]
    fn test_cpp_destructors_and_deeply_qualified_definitions() {
        use crate::models::EntityKind;
        let source = "\
struct Pump {
    Pump();
    ~Pump();
};
Pump::Pump() {}
Pump::~Pump() {}
namespace eng {
struct Valve { virtual ~Valve() {} };
struct Gauge { ~Gauge(); };
Gauge::~Gauge() {}
}
void a::b::C::D::run() {}
int *a::b::C::D::E::ptr() { return 0; }
char **a::b::C::lines() { return 0; }
eng::Gauge::~Gauge() {}
";
        assert_eq!(
            extracted(source, true, EntityKind::CppMethod),
            pairs(&[
                ("Pump", "Pump::Pump"),
                ("Pump", "Pump::Pump"),
                ("lines", "a::b::C::lines"),
                ("ptr", "a::b::C::D::E::ptr"),
                ("run", "a::b::C::D::run"),
                ("~Gauge", "eng::Gauge::~Gauge"),
                ("~Gauge", "eng::Gauge::~Gauge"),
                ("~Gauge", "eng::Gauge::~Gauge"),
                ("~Pump", "Pump::~Pump"),
                ("~Pump", "Pump::~Pump"),
                ("~Valve", "eng::Valve::~Valve"),
            ])
        );
    }

    /// Issue #156: explicit template arguments do not hide the function a
    /// call names, bare, qualified or through a member.
    #[test]
    fn test_cpp_calls_with_explicit_template_arguments() {
        let code = "\
int f(qa::Registry r) {
    make<int>();
    qa::clamp_to<int>(5, 0, 3);
    r.get<int>(7);
    p->peek<long, 2>();
    ns::wrap<std::string>(s);
    std::vector<int>::size();
    ::global_fn();
    return 0;
}";
        let tree = get_parser().parse(code, None).unwrap();
        let mut intents = Vec::new();
        extract_call_intents_cpp(tree.root_node(), code.as_bytes(), &mut intents);
        let calls: Vec<(String, Option<String>, Option<usize>)> = intents
            .into_iter()
            .filter(|i| i.arg_count.is_some())
            .map(|i| (i.method, i.receiver, i.arg_count))
            .collect();
        let call =
            |m: &str, r: Option<&str>, n: usize| (m.to_string(), r.map(String::from), Some(n));
        assert_eq!(
            calls,
            [
                call("make", None, 0),
                call("clamp_to", Some("qa"), 3),
                call("get", Some("r"), 1),
                call("peek", Some("p"), 0),
                call("wrap", Some("ns"), 1),
                call("size", Some("std::vector"), 0),
                call("global_fn", None, 0),
            ]
        );
    }

    #[test]
    fn test_cpp_fqn_resolution_nested_namespaces() {
        let source = r#"
            namespace Engine {
                namespace Physics {
                    class Body {
                        void update() {}
                    };
                }
            }
        "#;
        let mut parser = get_parser();
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();

        // Find the `update` method node
        let mut update_node = None;
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "function_definition" {
                update_node = Some(node);
                break;
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }

        let update_node = update_node.expect("update method not found");
        let fqn = build_cpp_fqn(update_node, source.as_bytes()).unwrap();
        assert_eq!(fqn, "Engine::Physics::Body");
    }

    fn collect_query_captures(
        source: &str,
        language: tree_sitter::Language,
        query_source: &str,
        capture_name: &str,
    ) -> Vec<String> {
        let mut parser = Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let query = tree_sitter::Query::new(&language, query_source).unwrap();
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
        let mut names = Vec::new();
        while let Some(m) = {
            matches.advance();
            matches.get()
        } {
            for capture in m.captures() {
                if query.capture_names()[capture.index as usize] == capture_name {
                    names.push(node_text(capture.node, source.as_bytes()));
                }
            }
        }
        names
    }

    fn calls_print_relationship(
        entity: &crate::models::ResolutionEntity,
        resolution_entities: &[crate::models::ResolutionEntity],
    ) -> bool {
        entity.relationships.iter().any(|(uuid, rel_type)| {
            *rel_type == RelationshipType::Calls
                && resolution_entities
                    .iter()
                    .any(|target| target.uuid == *uuid && target.name == "print")
        })
    }

    #[test]
    fn test_cpp_operator_overload_and_ref_return() {
        let source = r#"class String {
    String & copy(const char *pstr, unsigned int length) { return *this; }
    String & operator =(const char *pstr) { if (pstr) copy(pstr, 10); return *this; }
};"#;

        let entity_names = collect_query_captures(
            source,
            tree_sitter_cpp::LANGUAGE.into(),
            include_str!("../../../../queries/cpp.scm"),
            "cpp_method.name",
        );

        assert!(
            entity_names.contains(&"copy".to_string()),
            "Expected 'copy' in entities, got: {:?}",
            entity_names
        );
        assert!(
            entity_names.contains(&"operator =".to_string()),
            "Expected 'operator =' in entities, got: {:?}",
            entity_names
        );
    }

    #[test]
    fn test_cpp_pointer_return_and_declarations() {
        // pointer return type, declaration (no body), field_declaration
        let source = r#"
            class A {
            public:
                int * getPtr() { return nullptr; }
                void start();
                long & getRef();
            };
            void start() {}
            long & getRef() { long x = 0; return x; }
        "#;

        let entity_names = collect_query_captures(
            source,
            tree_sitter_cpp::LANGUAGE.into(),
            include_str!("../../../../queries/cpp.scm"),
            "cpp_method.name",
        );

        // getPtr has pointer return (int*)
        assert!(
            entity_names.contains(&"getPtr".to_string()),
            "Expected 'getPtr', got: {:?}",
            entity_names
        );
        // start is a declaration (no body)
        assert!(
            entity_names.contains(&"start".to_string()),
            "Expected 'start', got: {:?}",
            entity_names
        );
        // getRef has reference return (long&)
        assert!(
            entity_names.contains(&"getRef".to_string()),
            "Expected 'getRef', got: {:?}",
            entity_names
        );
    }

    #[test]
    fn test_c_pointer_return() {
        // test c.scm patterns — C has no references, only pointers
        let source = r#"
            int * getPtr() { return 0; }
            void doWork() {}
        "#;

        let entity_names = collect_query_captures(
            source,
            tree_sitter_c::LANGUAGE.into(),
            include_str!("../../../../queries/c.scm"),
            "c_function.name",
        );

        assert!(
            entity_names.contains(&"getPtr".to_string()),
            "Expected 'getPtr', got: {:?}",
            entity_names
        );
        assert!(
            entity_names.contains(&"doWork".to_string()),
            "Expected 'doWork', got: {:?}",
            entity_names
        );
    }

    #[test]
    fn test_cpp_reference_intents_pointers_and_namespaces() {
        let source = r#"
            void test() {
                foo();
                obj.bar();
                ptr->baz();
                std::vector::size();
                this->compute();
            }
        "#;
        let mut parser = get_parser();
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();

        let mut intents = Vec::new();
        extract_reference_intents_cpp(root, source.as_bytes(), &mut intents);

        assert_eq!(intents.len(), 5);

        // Check foo()
        let call_foo = intents
            .iter()
            .find(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "foo"))
            .unwrap();
        if let ReferenceIntent::Call { receiver, line, .. } = call_foo {
            assert_eq!(*receiver, None);
            assert_eq!(*line, 3);
        }

        // Check obj.bar()
        let call_bar = intents
            .iter()
            .find(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "bar"))
            .unwrap();
        if let ReferenceIntent::Call { receiver, line, .. } = call_bar {
            assert_eq!(*receiver, Some("obj".to_string()));
            assert_eq!(*line, 4);
        }

        // Check ptr->baz()
        let call_baz = intents
            .iter()
            .find(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "baz"))
            .unwrap();
        if let ReferenceIntent::Call { receiver, line, .. } = call_baz {
            assert_eq!(*receiver, Some("ptr".to_string()));
            assert_eq!(*line, 5);
        }

        // Check std::vector::size()
        let call_size = intents
            .iter()
            .find(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "size"))
            .unwrap();
        if let ReferenceIntent::Call { receiver, line, .. } = call_size {
            assert_eq!(*receiver, Some("std::vector".to_string()));
            assert_eq!(*line, 6);
        }

        // Check this->compute()
        let call_compute = intents
            .iter()
            .find(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "compute"))
            .unwrap();
        if let ReferenceIntent::Call { receiver, line, .. } = call_compute {
            assert_eq!(*receiver, Some("this".to_string()));
            assert_eq!(*line, 7);
        }
    }

    const PRINT_CPP_SOURCE: &str = r#"
size_t Print::print(const char str[]) {
    return write(str);
}

size_t Print::print(char c) {
    return write(c);
}

size_t Print::print(int n, int base) {
    return 0;
}

size_t Print::println(const char c[]) {
    size_t n = print(c);
    n += println();
    return n;
}

size_t Print::println(char c) {
    size_t n = print(c);
    n += println();
    return n;
}

size_t Print::println(int num, int base) {
    size_t n = print(num, base);
    n += println();
    return n;
}

size_t Print::println(void) {
    return print("\r\n");
}
"#;

    #[test]
    fn test_cpp_print_println_extraction() {
        use crate::pipeline::parser::extractor::extract_entities;

        let query_source = include_str!("../../../../queries/cpp.scm");

        let entities = extract_entities(
            PRINT_CPP_SOURCE,
            tree_sitter_cpp::LANGUAGE.into(),
            query_source,
            "cpp",
            "src/Print.cpp",
            "test_repo",
        )
        .expect("Failed to extract entities from Print.cpp");

        let print_entities: Vec<_> = entities.iter().filter(|e| e.name == "print").collect();
        let println_entities: Vec<_> = entities.iter().filter(|e| e.name == "println").collect();

        assert!(
            print_entities.len() >= 3,
            "Expected at least 3 print overloads, got {}",
            print_entities.len()
        );
        assert!(
            println_entities.len() >= 4,
            "Expected at least 4 println overloads, got {}",
            println_entities.len()
        );

        for entity in &print_entities {
            assert_eq!(
                entity.fqn, "Print::print",
                "print FQN should be Print::print, got {}",
                entity.fqn
            );
            assert_eq!(entity.enclosing_class.as_deref(), Some("Print"));
        }
        for entity in &println_entities {
            assert_eq!(
                entity.fqn, "Print::println",
                "println FQN should be Print::println, got {}",
                entity.fqn
            );
            assert_eq!(entity.enclosing_class.as_deref(), Some("Print"));
        }

        let println_char = println_entities
            .iter()
            .find(|e| e.signature.as_deref().is_some_and(|s| s.contains("char c")))
            .expect("println(char) not found");

        let has_print_call = println_char.reference_intents.iter().any(|intent| {
            matches!(intent, ReferenceIntent::Call { method, receiver, .. }
                if method == "print" && receiver.is_none())
        });
        assert!(
            has_print_call,
            "println(char) should have a Call intent to print, intents: {:?}",
            println_char.reference_intents
        );
    }

    #[test]
    fn test_cpp_print_println_resolution() {
        use crate::models::ResolutionEntity;
        use crate::pipeline::parser::extractor::extract_entities;
        use std::collections::HashMap;

        let query_source = include_str!("../../../../queries/cpp.scm");

        let entities = extract_entities(
            PRINT_CPP_SOURCE,
            tree_sitter_cpp::LANGUAGE.into(),
            query_source,
            "cpp",
            "src/Print.cpp",
            "test_repo",
        )
        .expect("Failed to extract entities from Print.cpp");

        let mut resolution_entities: Vec<ResolutionEntity> =
            entities.iter().map(|e| e.into()).collect();

        crate::pipeline::ingest::resolve_reference_intents_with_context(
            &mut resolution_entities,
            HashMap::new(),
            HashMap::new(),
        );

        let println_char_res = resolution_entities
            .iter()
            .find(|e| {
                e.name == "println" && e.signature.as_deref().is_some_and(|s| s.contains("char c"))
            })
            .expect("println(char) resolution entity not found");

        let calls_print = calls_print_relationship(println_char_res, &resolution_entities);
        assert!(
            calls_print,
            "println(char) should CALL print, relationships: {:?}",
            println_char_res.relationships
        );

        let println_void_res = resolution_entities
            .iter()
            .find(|e| {
                e.name == "println"
                    && e.signature
                        .as_deref()
                        .is_some_and(|s| s.contains("void") || !s.contains(','))
            })
            .or_else(|| {
                resolution_entities.iter().find(|e| {
                    e.name == "println"
                        && e.signature
                            .as_deref()
                            .is_some_and(|s| s.contains("(void)") || s.contains("()"))
                })
            });

        if let Some(pv) = println_void_res {
            let calls_print = calls_print_relationship(pv, &resolution_entities);
            assert!(
                calls_print,
                "println(void) should CALL print, relationships: {:?}",
                pv.relationships
            );
        }
    }
}
