use super::languages::{javascript, kotlin};
use super::utils::*;
use crate::models::EntityKind;
use tree_sitter::Node;

/// What names the entities written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextKind {
    Class,
    /// A TypeScript namespace: it names what it contains, and is no class.
    Namespace,
    /// An object written in a member of a JavaScript class, known by the name
    /// of that member: what it contains is no member of the class.
    Object,
}

/// Helper struct to track class context for FQN computation.
#[derive(Debug, Clone)]
pub(crate) struct ClassContext {
    pub(crate) name: String,
    /// Byte of the declared name. The entities named after it and before `end` are members, those of a
    /// class written on one line included.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: ContextKind,
    /// The function or the property an object without a class is written in.
    pub(crate) declaration: Option<String>,
}

/// Extract all class/interface/object declarations and their byte ranges.
pub(crate) fn extract_class_contexts(
    node: Node<'_>,
    source: &[u8],
    contexts: &mut Vec<ClassContext>,
) {
    if matches!(
        node.kind(),
        "class_declaration"
            | "interface_declaration"
            | "annotation_type_declaration" // Java
            | "abstract_class_declaration"
            | "class_definition" // Python
            | "object_declaration"
            | "struct_declaration"    // C#
            | "record_declaration"    // C#
            | "enum_declaration" // C#
    ) {
        // Find the name child
        let mut cursor = node.walk();
        let class_name = node
            .children(&mut cursor)
            .find(|child| matches!(child.kind(), "identifier" | "type_identifier"));

        // The context opens at the declared name, not at the declaration
        // node: Java/Kotlin annotations (`@Service`) are children
        // of the declaration, so a node-based start would place the type's own
        // entity strictly inside its context and double its FQN
        // (`DefaultLookupService.DefaultLookupService`).
        if let Some(name) = class_name {
            contexts.push(ClassContext {
                name: node_text(name, source),
                start: name.start_byte(),
                end: node.end_byte(),
                kind: ContextKind::Class,
                declaration: None,
            });
        }
    } else if node.kind() == "class"
        // The keyword has this kind too.
        && node.is_named()
        && let Some(binding) = javascript::binding(node, source)
    {
        contexts.push(ClassContext {
            name: binding.name,
            start: node.start_byte(),
            end: node.end_byte(),
            kind: ContextKind::Class,
            declaration: None,
        });
    } else if matches!(node.kind(), "internal_module" | "module")
        && let Some(name) = node.child_by_field_name("name")
        // `declare module 'vue' {}` names a package.
        && name.kind() != "string"
    {
        contexts.push(ClassContext {
            name: node_text(name, source),
            start: name.start_byte(),
            end: node.end_byte(),
            kind: ContextKind::Namespace,
            declaration: None,
        });
    }

    if let Some(member) = javascript::member_around(node) {
        contexts.push(ClassContext {
            name: node_text(member, source),
            start: node.start_byte(),
            end: node.end_byte(),
            kind: ContextKind::Object,
            declaration: None,
        });
    }
    if node.kind() == "object_literal" {
        contexts.push(ClassContext {
            name: kotlin::object_name(node),
            start: node.start_byte(),
            end: node.end_byte(),
            kind: ContextKind::Class,
            declaration: kotlin::declaration_around(node, source),
        });
    }

    // Recursively process children
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        extract_class_contexts(child, source, contexts);
    }
}

/// Qualification shape of an entity kind's FQN.
enum FqnShape {
    /// Dot-qualified with the enclosing class (JVM/C++/C# convention).
    DotQualified,
    /// FQN = prefix + name (CSS/SCSS selectors and variables).
    Prefixed(&'static str),
    /// `name!` (Rust macro invocations).
    MacroInvoke,
    /// The FQN is the bare entity name.
    BareName,
}

/// Classifies the qualification shape of an entity kind's FQN: dot-joined
/// with the enclosing class for JVM/C++/C#-style nesting, prefixed for
/// CSS/SCSS selectors, and bare for everything else, Rust included, whose
/// parser gives the FQNs.
fn fqn_shape(kind: &EntityKind) -> FqnShape {
    match kind {
        // Dot-qualified with the enclosing class for nested declarations.
        // For C++, the FQN will be updated dynamically in the extractor later.
        EntityKind::Class
        | EntityKind::Interface
        | EntityKind::KotlinClass
        | EntityKind::KotlinInterface
        | EntityKind::KotlinEnum
        | EntityKind::CppClass
        | EntityKind::CStruct
        | EntityKind::CppNamespace
        | EntityKind::Method
        | EntityKind::KotlinMethod
        | EntityKind::CppMethod
        | EntityKind::ObjcClass
        | EntityKind::ObjcProtocol
        | EntityKind::ObjcCategory
        | EntityKind::ObjcMethod
        | EntityKind::ObjcProperty
        // C# entities — intermediate form only. The extractor's C# branch
        // replaces the FQN with the namespace-qualified form
        // `<namespace>.<Outer>.<Nested>.<member>` via the ancestor walk
        // (see `csharp::build_csharp_fqn_prefix`). This arm keeps a sensible
        // dot-joined fallback when no namespace prefix is available.
        | EntityKind::CSharpClass
        | EntityKind::CSharpInterface
        | EntityKind::CSharpStruct
        | EntityKind::CSharpRecord
        | EntityKind::CSharpEnum
        | EntityKind::CSharpMethod
        | EntityKind::CSharpConstructor
        | EntityKind::CSharpProperty
        | EntityKind::CSharpField
        | EntityKind::CSharpConstant
        | EntityKind::CSharpDelegate
        | EntityKind::CSharpEvent
        | EntityKind::CSharpIndexer
        | EntityKind::CSharpOperator
        | EntityKind::CSharpLocalFunction
        // Constant FQN: ClassName.CONST_NAME or just CONST_NAME for top-level
        | EntityKind::Constant
        | EntityKind::KotlinProperty
        // Enum FQN: EnumName or ClassName.EnumName if nested
        | EntityKind::Enum
        // For nested objects/companions, include enclosing class name
        | EntityKind::KotlinObject
        | EntityKind::KotlinCompanionObject
        | EntityKind::PythonClass
        | EntityKind::PythonMethod
        | EntityKind::PythonConstant
        | EntityKind::GroovyMethod => FqnShape::DotQualified,
        EntityKind::RustMacroInvoke => FqnShape::MacroInvoke,
        // CSS entities: FQN is the selector/variable name
        EntityKind::CssClass => FqnShape::Prefixed("."),
        EntityKind::CssId => FqnShape::Prefixed("#"),
        EntityKind::CssVariable => FqnShape::Prefixed("--"),
        // SCSS entities: FQN is the variable/mixin/function name with prefix
        EntityKind::ScssVariable => FqnShape::Prefixed("$"),
        EntityKind::ScssMixin => FqnShape::Prefixed("@mixin "),
        EntityKind::ScssFunction => FqnShape::Prefixed("@function "),
        // Bare-name kinds: everything else (top-level entities, build
        // systems, config and infra entities whose FQN is the name itself).
        _ => FqnShape::BareName,
    }
}

/// Dot-joins the enclosing classes, outermost first, with the entity name —
/// the JVM, C++ and C# qualification convention (`Outer.Worker.execute`).
fn dot_qualified(enclosing: &[&ClassContext], name: &str) -> String {
    enclosing
        .iter()
        .flat_map(|ctx| ctx.declaration.as_deref().into_iter().chain([&*ctx.name]))
        .chain(std::iter::once(name))
        .collect::<Vec<_>>()
        .join(".")
}

/// The FQN of the innermost class around the byte `at`, whose instance the
/// arrow functions of an object written in it have as `this`.
pub(crate) fn class_around(at: usize, contexts: &[ClassContext]) -> Option<String> {
    let mut around: Vec<&ClassContext> = contexts
        .iter()
        .filter(|ctx| at > ctx.start && at < ctx.end)
        .collect();
    let class = around
        .iter()
        .rposition(|ctx| ctx.kind == ContextKind::Class)?;
    around.truncate(class + 1);
    let class = around.pop()?;
    Some(dot_qualified(&around, &class.name))
}

/// Compute FQN and enclosing_class of the entity named at byte `at`.
///
/// Kinds are classified by qualification shape ([`fqn_shape`]); the CSS/SCSS
/// selector forms and Rust macro invocations keep their dedicated prefixes.
pub(crate) fn compute_fqn_and_context(
    name: &str,
    kind: &EntityKind,
    at: usize,
    class_contexts: &[ClassContext],
) -> (String, Option<String>) {
    // The classes containing this entity, outermost first: the contexts are
    // listed in document order, a declaration before those nested in it. The
    // innermost one encloses the entity (issue #115).
    let enclosing: Vec<&ClassContext> = class_contexts
        .iter()
        .filter(|ctx| at > ctx.start && at < ctx.end)
        .collect();
    let (namespaces, classes): (Vec<&ClassContext>, Vec<&ClassContext>) = enclosing
        .iter()
        .partition(|ctx| ctx.kind == ContextKind::Namespace);
    let innermost = classes.last().filter(|ctx| ctx.kind == ContextKind::Class);
    let enclosing_class = innermost.map(|ctx| ctx.name.clone());

    let fqn = match fqn_shape(kind) {
        FqnShape::DotQualified => dot_qualified(&enclosing, name),
        FqnShape::Prefixed(prefix) => format!("{}{}", prefix, name),
        FqnShape::MacroInvoke => format!("{}!", name),
        // A TypeScript function is named after its namespace alone.
        FqnShape::BareName => dot_qualified(&namespaces, name),
    };

    (fqn, enclosing_class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_fqn_and_context_class() {
        let contexts = vec![];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("MyClass", &EntityKind::Class, 10, &contexts);
        assert_eq!(fqn, "MyClass");
        assert!(enclosing_class.is_none());
    }

    #[test]
    fn test_compute_fqn_and_context_method_with_class() {
        let contexts = vec![ClassContext {
            name: "MyClass".to_string(),
            start: 5,
            end: 20,
            kind: ContextKind::Class,
            declaration: None,
        }];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("myMethod", &EntityKind::Method, 10, &contexts);
        assert_eq!(fqn, "MyClass.myMethod");
        assert_eq!(enclosing_class, Some("MyClass".to_string()));
    }

    #[test]
    fn test_compute_fqn_and_context_method_without_class() {
        let contexts = vec![];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("myFunction", &EntityKind::Method, 10, &contexts);
        assert_eq!(fqn, "myFunction");
        assert!(enclosing_class.is_none());
    }

    #[test]
    fn test_compute_fqn_and_context_function() {
        let contexts = vec![];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("topLevelFunction", &EntityKind::Function, 10, &contexts);
        assert_eq!(fqn, "topLevelFunction");
        assert!(enclosing_class.is_none());
    }

    #[test]
    fn test_compute_fqn_and_context_constant_with_class() {
        let contexts = vec![ClassContext {
            name: "Constants".to_string(),
            start: 1,
            end: 50,
            kind: ContextKind::Class,
            declaration: None,
        }];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("CONST_VALUE", &EntityKind::Constant, 25, &contexts);
        assert_eq!(fqn, "Constants.CONST_VALUE");
        assert_eq!(enclosing_class, Some("Constants".to_string()));
    }

    #[test]
    fn test_compute_fqn_and_context_enum() {
        let contexts = vec![];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("Color", &EntityKind::Enum, 1, &contexts);
        assert_eq!(fqn, "Color");
        assert!(enclosing_class.is_none());
    }

    #[test]
    fn test_extract_class_contexts_java() {
        let code = "public class TestClass { }\npublic interface TestInterface { }";
        let tree = crate::pipeline::parser::test_utils::parse_java_snippet(code)
            .expect("Failed to parse Java code");

        let source = code.as_bytes();
        let mut contexts: Vec<ClassContext> = Vec::new();
        extract_class_contexts(tree.root_node(), source, &mut contexts);

        assert_eq!(contexts.len(), 2);
        assert!(contexts.iter().any(|c| c.name == "TestClass"));
        assert!(contexts.iter().any(|c| c.name == "TestInterface"));
    }

    #[test]
    fn test_extract_class_contexts_nested() {
        let code = "class Outer { \n  class Inner { } \n}";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");

        let source = code.as_bytes();
        let mut contexts: Vec<ClassContext> = Vec::new();
        extract_class_contexts(tree.root_node(), source, &mut contexts);

        // Both outer and inner classes should be captured
        assert!(!contexts.is_empty());
        assert!(contexts.iter().any(|c| c.name == "Outer"));
    }

    #[test]
    fn test_extract_class_contexts_kotlin_object() {
        let code = "object NodeUtils { fun stream() {} }";
        let tree = crate::pipeline::parser::test_utils::parse_kotlin_snippet(code)
            .expect("Failed to parse Kotlin code");

        let source = code.as_bytes();
        let mut contexts: Vec<ClassContext> = Vec::new();
        extract_class_contexts(tree.root_node(), source, &mut contexts);

        assert_eq!(contexts.len(), 1, "Expected 1 context for object NodeUtils");
        assert!(contexts.iter().any(|c| c.name == "NodeUtils"));
    }

    #[test]
    fn test_extract_class_contexts_kotlin_companion() {
        // tree-sitter-kotlin-ng v1.1.0 requires newlines in class body for companion_object.
        let code = "class Foo {\n    companion object {\n        fun bar() {}\n    }\n}";
        let tree = crate::pipeline::parser::test_utils::parse_kotlin_snippet(code)
            .expect("Failed to parse Kotlin code");

        let source = code.as_bytes();
        let mut contexts: Vec<ClassContext> = Vec::new();
        extract_class_contexts(tree.root_node(), source, &mut contexts);

        // Class Foo is captured via class_declaration.
        // companion_object does NOT create its own context (parent class already covers it).
        assert!(
            contexts.iter().any(|c| c.name == "Foo"),
            "Expected class Foo to be captured as context. Found: {:?}",
            contexts.iter().map(|c| &c.name).collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_compute_fqn_and_context_kotlin_method_in_object() {
        let contexts = vec![ClassContext {
            name: "NodeUtils".to_string(),
            start: 1,
            end: 3,
            kind: ContextKind::Class,
            declaration: None,
        }];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("stream", &EntityKind::KotlinMethod, 2, &contexts);
        assert_eq!(fqn, "NodeUtils.stream");
        assert_eq!(enclosing_class, Some("NodeUtils".to_string()));
    }

    #[test]
    fn test_compute_fqn_and_context_kotlin_object_nested() {
        let contexts = vec![ClassContext {
            name: "OuterClass".to_string(),
            start: 1,
            end: 50,
            kind: ContextKind::Class,
            declaration: None,
        }];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("InnerObject", &EntityKind::KotlinObject, 25, &contexts);
        assert_eq!(fqn, "OuterClass.InnerObject");
        assert_eq!(enclosing_class, Some("OuterClass".to_string()));
    }

    /// Issue #115: the innermost class encloses a member, and a
    /// dot-qualified FQN carries every class around it.
    #[test]
    fn test_compute_fqn_and_context_nested_classes() {
        let context = |name: &str, start: usize, end: usize| ClassContext {
            name: name.to_string(),
            start,
            end,
            kind: ContextKind::Class,
            declaration: None,
        };
        let contexts = vec![
            context("Outer", 1, 30),
            context("Worker", 5, 20),
            context("Deep", 10, 15),
        ];
        let at = |name: &str, kind: EntityKind, position: usize| {
            compute_fqn_and_context(name, &kind, position, &contexts)
        };
        let shape = |fqn: &str, enclosing: &str| (fqn.to_string(), Some(enclosing.to_string()));
        assert_eq!(
            at("top", EntityKind::Method, 25),
            shape("Outer.top", "Outer")
        );
        assert_eq!(
            at("Worker", EntityKind::Class, 5),
            shape("Outer.Worker", "Outer")
        );
        assert_eq!(
            at("execute", EntityKind::Method, 7),
            shape("Outer.Worker.execute", "Worker")
        );
        assert_eq!(
            at("dive", EntityKind::PythonMethod, 12),
            shape("Outer.Worker.Deep.dive", "Deep")
        );
        assert_eq!(
            at("Deep", EntityKind::PythonClass, 10),
            shape("Outer.Worker.Deep", "Worker")
        );
    }

    /// The FQN of what a TypeScript namespace declares, its functions
    /// included, holds its path: two of them may declare one name in a file.
    #[test]
    fn a_namespace_names_what_it_contains() {
        let code = "namespace A { namespace B.C { class D { m() {} } } }
            declare module 'vue' { interface V {} }
            declare global { interface W {} }";
        let tree = crate::pipeline::parser::test_utils::parse_typescript_snippet(code)
            .expect("Failed to parse TypeScript code");
        let mut contexts: Vec<ClassContext> = Vec::new();
        extract_class_contexts(tree.root_node(), code.as_bytes(), &mut contexts);
        for (name, kind, fqn, class) in [
            ("A", EntityKind::Interface, "A", None),
            ("D", EntityKind::Class, "A.B.C.D", None),
            ("D", EntityKind::Function, "A.B.C.D", None),
            ("m", EntityKind::Method, "A.B.C.D.m", Some("D")),
            ("m", EntityKind::Function, "A.B.C.m", Some("D")),
            ("V", EntityKind::Interface, "V", None),
            ("W", EntityKind::Interface, "W", None),
        ] {
            let at = code.find(&format!(" {name}")).map(|space| space + 1);
            let computed = compute_fqn_and_context(name, &kind, at.expect("the name"), &contexts);
            assert_eq!(computed, (fqn.to_string(), class.map(str::to_string)));
        }
    }

    #[test]
    fn test_compute_fqn_and_context_kotlin_function_top_level() {
        let contexts = vec![];
        let (fqn, enclosing_class) =
            compute_fqn_and_context("greetUser", &EntityKind::KotlinFunction, 5, &contexts);
        assert_eq!(fqn, "greetUser");
        assert!(
            enclosing_class.is_none(),
            "Top-level functions should have no enclosing class"
        );
    }
}
