use super::*;
use crate::models::ReferenceIntent;
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::languages::typescript;
use crate::pipeline::parser::test_utils::{
    find_call_expression, find_class_declaration, find_new_expression, parse_javascript_snippet,
    parse_typescript_snippet,
};

#[test]
fn test_is_reserved_keyword_true() {
    assert!(is_reserved_keyword("true"));
    assert!(is_reserved_keyword("false"));
    assert!(is_reserved_keyword("class"));
    assert!(is_reserved_keyword("function"));
    assert!(is_reserved_keyword("async"));
    assert!(is_reserved_keyword("await"));
}

#[test]
fn test_is_reserved_keyword_false() {
    assert!(!is_reserved_keyword("myVar"));
    assert!(!is_reserved_keyword("handler"));
    assert!(!is_reserved_keyword("MyClass"));
    assert!(!is_reserved_keyword("someFunction"));
}

#[test]
fn test_extract_jsx_component_invocation_simple() {
    crate::pipeline::parser::test_utils::assert_jsx_component_invocation(
        "function render() { return <ChartToolbar />; }",
        crate::pipeline::parser::test_utils::parse_javascript_snippet,
        "ChartToolbar",
        None,
    );
}

#[test]
fn test_extract_jsx_component_invocation_namespaced() {
    crate::pipeline::parser::test_utils::assert_jsx_component_invocation(
        "function render() { return <Sheet.Content />; }",
        crate::pipeline::parser::test_utils::parse_javascript_snippet,
        "Content",
        Some("Sheet"),
    );
}

#[test]
fn test_extract_single_call_intent_javascript_simple() {
    let code = "function test() { method(); }";
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");

    let call = find_call_expression(tree.root_node()).expect("Call expression not found");
    let code_bytes = code.as_bytes();
    let intents = extract_single_call_intent_javascript(
        call,
        code_bytes,
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
    );
    assert!(!intents.is_empty());
    assert_eq!(intents[0].method, "method");
    assert!(intents[0].receiver.is_none());
}

#[test]
fn test_extract_single_call_intent_javascript_member() {
    let code = "function test() { obj.method(); }";
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");

    let call = find_call_expression(tree.root_node()).expect("Call expression not found");
    let code_bytes = code.as_bytes();
    let intents = extract_single_call_intent_javascript(
        call,
        code_bytes,
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
    );
    assert!(!intents.is_empty());
    assert_eq!(intents[0].method, "method");
    assert_eq!(intents[0].receiver, Some("<obj>".to_string()));
}

#[test]
fn test_extract_single_call_intent_javascript_new() {
    let code = "function test() { new MyClass(); }";
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");

    let new_expr = find_new_expression(tree.root_node()).expect("New expression not found");
    let code_bytes = code.as_bytes();
    let intents = extract_single_call_intent_javascript(
        new_expr,
        code_bytes,
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
    );
    assert!(!intents.is_empty());
    assert_eq!(intents[0].method, "MyClass");
    assert!(intents[0].receiver.is_none());
}

#[test]
fn test_extract_single_call_intent_javascript_bind() {
    let code = "function test() { this.handleClick.bind(this); }";
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");

    let call = find_call_expression(tree.root_node()).expect("Call expression not found");
    let code_bytes = code.as_bytes();
    let intents = extract_single_call_intent_javascript(
        call,
        code_bytes,
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
    );
    assert!(!intents.is_empty());
    assert_eq!(intents[0].method, "handleClick");
    assert_eq!(intents[0].receiver, Some("this".to_string()));
}

#[test]
fn test_extract_single_call_intent_javascript_this_prop() {
    let code = "function test() { console.log(this.myProperty); }";
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");

    // find member_expression: this.myProperty
    fn find_this_member(node: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
        if node.kind() == "member_expression"
            && let Some(obj) = node.child_by_field_name("object")
            && obj.kind() == "this"
        {
            return Some(node);
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if let Some(n) = find_this_member(child) {
                return Some(n);
            }
        }
        None
    }

    // Issue #49: a `this.x` read is a member access, never a call intent.
    let member = find_this_member(tree.root_node()).expect("this member expression not found");
    let code_bytes = code.as_bytes();
    assert!(
        extract_single_call_intent_javascript(
            member,
            code_bytes,
            &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes())
        )
        .is_empty()
    );

    let mut intents = Vec::new();
    extract_reference_intents_javascript(
        tree.root_node(),
        code_bytes,
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
        &mut intents,
    );
    let accesses: Vec<&str> = intents
        .iter()
        .filter_map(|i| match i {
            ReferenceIntent::MemberAccess {
                member, receiver, ..
            } if receiver == "this" => Some(member.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(accesses, ["myProperty"]);
    assert!(
        !call_arities("console.log(this.myProperty);")
            .iter()
            .any(|(method, _, _)| method == "myProperty")
    );
}

/// What a class extends, by the path its file gives it: a call makes a
/// subclass of the classes it is given.
#[test]
fn a_class_extends_the_types_its_heritage_names() {
    for (heritage, expected) in [
        ("Parent", vec!["Parent"]),
        ("ns.Parent", vec!["ns.Parent"]),
        ("ns.models.Parent", vec!["ns.models.Parent"]),
        ("(Parent)", vec!["Parent"]),
        ("require('./parent').Parent", vec!["Parent"]),
        ("Timestamped(Parent)", vec!["Parent"]),
        (
            "mixin(Parent, ns.Other, { a: Option }, options)",
            vec!["Parent", "ns.Other"],
        ),
        ("make()", vec![]),
        ("(class {})", vec![]),
    ] {
        let code = format!("class Child extends {heritage} {{ run() {{}} }}");
        let mut extended = Vec::new();
        for parse in [parse_javascript_snippet, parse_typescript_snippet] {
            let tree = parse(&code).expect("the tree");
            let class = find_class_declaration(tree.root_node()).expect("the class");
            let mut intents = Vec::new();
            if extended.is_empty() {
                extract_class_inheritance_js(class, code.as_bytes(), &mut intents);
            } else {
                typescript::extract_class_inheritance(class, code.as_bytes(), &mut intents);
            }
            let parents = intents.into_iter().map(|intent| match intent {
                ReferenceIntent::Extends { parent, .. } => parent,
                other => format!("{other:?}"),
            });
            extended.push(parents.collect::<Vec<_>>());
        }
        assert_eq!(extended, [expected.clone(), expected], "{heritage}");
    }
}

#[test]
fn test_extract_jsx_attributes_multiple() {
    // Uses parse_tsx_snippet in typescript.rs (same function, TSX superset of JSX)
    crate::pipeline::parser::test_utils::assert_jsx_attributes_multi(
        r#"function Form() { return <input id="email-input" className="form-control" />; }"#,
        crate::pipeline::parser::test_utils::parse_javascript_snippet,
        2,
        &[("id", "email-input"), ("className", "form-control")],
    );
}

#[test]
fn test_extract_jsx_attributes_classname() {
    crate::pipeline::parser::test_utils::assert_jsx_attribute(
        r#"function Button() { return <button className="btn primary">Click</button>; }"#,
        crate::pipeline::parser::test_utils::parse_javascript_snippet,
        "className",
        "btn primary",
    );
}

/// A file refers to what it imports by the name it gives it, which the
/// scope of its imports resolves: `Bar` for `import { Foo as Bar }`.
#[test]
fn an_import_refers_to_the_name_its_file_gives() {
    for (code, expected) in [
        ("import { Foo, helper } from './types';", vec!["Foo"]),
        ("import { Foo as Bar } from './types';", vec!["Bar"]),
        ("import { default as Foo } from './types';", vec!["Foo"]),
        ("import { Foo as run } from './types';", vec!["run"]),
        ("import Foo, { Bar } from './types';", vec!["Foo", "Bar"]),
        ("import run from './types';", vec![]),
        ("const { Foo, helper } = require('./types');", vec!["Foo"]),
        ("const { Foo: Bar } = require('./types');", vec!["Bar"]),
        ("const { Foo: run } = require('./types');", vec!["run"]),
        (
            "const a = require('./a'), { Foo } = require('./types');",
            vec!["Foo"],
        ),
        ("const { Foo } = await import('./types');", vec!["Foo"]),
        ("const { Foo } = options;", vec![]),
    ] {
        for (language, parse) in [
            ("javascript", parse_javascript_snippet as fn(&str) -> _),
            ("typescript", parse_typescript_snippet),
        ] {
            let tree = parse(code).expect("the tree");
            let (root, source) = (tree.root_node(), code.as_bytes());
            let types = DeclaredTypes::of(language, root, source);
            let mut intents = Vec::new();
            if language == "javascript" {
                collect_all_reference_intents_javascript(root, source, &types, &mut intents);
            } else {
                typescript::collect_all_reference_intents_typescript(
                    root,
                    source,
                    &types,
                    &mut intents,
                );
            }
            let mut values: Vec<&str> = Vec::new();
            for (intent, _) in &intents {
                if let ReferenceIntent::ValueReference { value_name, .. } = intent
                    && !values.contains(&value_name.as_str())
                {
                    values.push(value_name);
                }
            }
            assert_eq!(values, expected, "{language}: {code}");
        }
    }
}

/// `(method, receiver, arg_count)` of every call intent in `code`.
fn call_arities_from_code(code: &str) -> Vec<(String, Option<String>, Option<usize>)> {
    let tree = crate::pipeline::parser::test_utils::parse_javascript_snippet(code)
        .expect("Failed to parse JavaScript code");
    let mut intents = Vec::new();
    extract_reference_intents_javascript(
        tree.root_node(),
        code.as_bytes(),
        &DeclaredTypes::of("javascript", tree.root_node(), code.as_bytes()),
        &mut intents,
    );
    intents
        .into_iter()
        .filter_map(|i| match i {
            ReferenceIntent::Call {
                method,
                receiver,
                arg_count,
                ..
            } => Some((method, receiver, arg_count)),
            _ => None,
        })
        .collect()
}

/// `(method, receiver, arg_count)` of every call intent in `body`.
fn call_arities(body: &str) -> Vec<(String, Option<String>, Option<usize>)> {
    call_arities_from_code(&format!("function test() {{ {body} }}"))
}

/// Issue #38: calls carry their argument count (comments excluded). The
/// callback references found among the arguments are not calls with that
/// arity, so they carry none.
#[test]
fn test_call_carries_arg_count() {
    let arities = call_arities("foo.bar(1, 2); baz(); qux(a, /* c */ b); app.use(handler);");
    for expected in [
        ("bar", Some("<foo>"), Some(2)),
        ("baz", None, Some(0)),
        ("qux", None, Some(2)),
        ("use", Some("<app>"), Some(1)),
        ("handler", None, None),
    ] {
        let expected = (
            expected.0.to_string(),
            expected.1.map(str::to_string),
            expected.2,
        );
        assert!(
            arities.contains(&expected),
            "expected {expected:?} in {arities:?}"
        );
    }
}

/// A spread argument (`...xs`) expands to an unknown number of arguments.
#[test]
fn test_spread_argument_has_unknown_arg_count() {
    assert!(call_arities("f(a, ...xs);").contains(&("f".to_string(), None, None)));
}

/// Issue #48: a local passed as an argument is a value, not a callback.
#[test]
fn test_local_argument_is_not_callback_intent() {
    let arities = call_arities("const snapshot = [1]; applyDiscount(snapshot, 10);");
    assert!(arities.contains(&("applyDiscount".to_string(), None, Some(2))));
    assert!(!arities.iter().any(|(method, _, _)| method == "snapshot"));
}

/// Issue #48: parameters, destructured locals, catch bindings and loop
/// bindings are values too. An imported or module-level callback remains a
// callback reference because it is not declared inside the enclosing function.
#[test]
fn test_function_bindings_are_not_callback_intents() {
    let arities = call_arities_from_code(
        r#"
        function logCoupon(coupon) { console.log(coupon); }
        function consumeBindings(state, items) {
            const { snapshot } = state;
            applyDiscount(snapshot);
            for (const item of items) { consume(item); }
            try { consume(state); } catch (error) { report(error); }
        }
        "#,
    );
    for local in ["coupon", "snapshot", "item", "error"] {
        assert!(
            !arities.iter().any(|(method, _, _)| method == local),
            "unexpected callback intent for local {local}: {arities:?}"
        );
    }

    let arities = call_arities("app.use(authHandler);");
    assert!(arities.contains(&("authHandler".to_string(), None, None)));
}
