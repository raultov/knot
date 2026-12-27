use super::*;
use crate::pipeline::parser::languages::cpp;
use crate::pipeline::parser::utils::ensure_walkable;

/// `source` written as C++, without its spaces.
fn written(source: &str) -> String {
    let text = as_cpp(source, true);
    assert_eq!(text.len(), source.len(), "{source}");
    let breaks =
        |text: &str| -> Vec<usize> { text.match_indices('\n').map(|(at, _)| at).collect() };
    assert_eq!(breaks(&text), breaks(source), "{source}");
    without_spaces(&text)
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

#[test]
fn messages_are_written_as_calls() {
    for (source, expected) in [
        ("[m start];", "m ( );"),
        ("[m go:1 to:2];", "m ( 1 , 2);"),
        ("[m go:1 :2];", "m ( 1 ,2);"),
        ("[[M alloc]init];", "M ( ) ( );"),
        ("[(M *)m start];", "((M *)m)( );"),
        ("(id)[(M *)m start];", "(id) (M *)m ( );"),
        ("a[0] = b[i];", "a[0] = b[i];"),
        (
            "[m log:@\"%@\", @(a), @[b, c], @{ d: e }];",
            "m ( \"%@\", (a), (b, c), ( d, e ));",
        ),
        ("[m go:^{ a(); }];", "m (  []{ a(); });"),
        ("[m go:1 then:^(int a) { }];", "m ( 1 , [](int a) { });"),
        ("run(q, ^BOOL(id a) { });", "run(q,[] (id a) { });"),
        ("run(^{ a(); });", "run([] { a(); });"),
        ("[m tell:@selector(go:to:)];", "m ( go );"),
    ] {
        assert_eq!(written(source), without_spaces(expected), "{source}");
    }
}

#[test]
fn types_are_written_as_classes() {
    for (source, expected) in [
        ("@interface M : B <P, Q>\n@end", "class M : B , P, Q{ };"),
        ("@interface M : B\n@end", "class M : B {};"),
        ("@interface M (Extra)\n@end", "class M { };"),
        ("@interface M () <P>\n@end", "class M : P{ };"),
        (
            "@interface M<__covariant T> : B<T *>\n- (void)a;\n@end",
            "class M : B {x(); };",
        ),
        (
            "@protocol P <Q>\n@optional\n- (int)a:(id)b;\n@end",
            "class P : Q{ int a(); };",
        ),
        ("@protocol P;\n@class A, B;\n", ""),
        ("@implementation M\n@synthesize a = _a;\n@end", "class { };"),
        (
            "@interface M : B {\n@private\n  int a;\n}\n@end",
            "class M : B { int a; };",
        ),
        (
            "@interface M : B\n@property (copy) id<P> a;\n@end",
            "class M : B {mutable P* a; };",
        ),
        (
            "@interface M : B\n#pragma mark - A\n- (void)a;\n@end",
            "class M : B { x(); };",
        ),
        (
            "typedef NS_ENUM(NSInteger, Mode) { A };",
            "enum Mode { A };",
        ),
    ] {
        assert_eq!(written(source), without_spaces(expected), "{source}");
    }
}

#[test]
fn methods_are_written_as_functions() {
    for (body, expected) in [
        (
            "- (void)a:(int)b to:(M *)c { d(); }",
            "void a ( int b , M *c){ d(); }",
        ),
        (
            "- (void)a:(int)b\n{\n    d(); }",
            "void a ( int b ) { d(); }",
        ),
        (
            "- (void)abc { self.d = self; }",
            "void a() { this.d = this; }",
        ),
        ("- (id)a{ }", "x() { }"),
        ("+ (id)abc:(void (^)(int))d { }", "auto abc ( auto d){ }"),
        ("- (void)abc:(int)b {}", "void abc ( int b){}"),
        ("- (void)abc:(int)b{}", "void a() {}"),
    ] {
        let source = format!("@implementation M\n{body}\n@end");
        let expected = format!("class {{ {expected} }};");
        assert_eq!(written(&source), without_spaces(&expected), "{body}");
    }
}

/// Issue #257: a name with no room for its brackets is never written next to
/// the type before it, as a part of that type.
#[test]
fn a_short_name_is_no_part_of_its_type() {
    for (method, expected) in [
        ("- (void)abc;", "void a();"),
        ("- (void)go;", "x() ;"),
        ("- (BOOL)a { }", "x() { }"),
        ("- (BOOL)go{ }", "x() { }"),
        ("- (BOOL)go\n{ }", "x() { }"),
        ("- (BOOL)a // b\n{ }", "x() // b { }"),
        ("- (void) go;", "void x();"),
        ("- (A *)go;", "A *x();"),
        ("- (id)go;", "x() ;"),
        ("- (id) go;", "x() ;"),
        ("- (id)  go;", "auto x();"),
        ("- (void)a;", "x() ;"),
        ("- go;", "x() ;"),
        ("-a { }", "x(){ }"),
    ] {
        let text = as_cpp(&format!("@implementation M\n{method}\n@end"), true);
        let words: Vec<&str> = text.split_whitespace().collect();
        assert_eq!(
            words.join(" "),
            format!("class {{ {expected} }};"),
            "{method}"
        );
    }
}

/// Issue #259: a block that each branch of a conditional opens is closed once,
/// after it.
#[test]
fn blocks_are_counted_along_one_branch_of_each_conditional() {
    for method in [
        "- (void)abc:(int)b {\n#if A\nif (b) {\n#else\nif (!b) {\n#endif\n} }",
        "- (void)abc:(int)b {\n#if A\nif (b) {\n#elif B\nif (c) {\n#else\nif (d) {\n#endif\n} }",
        "- (void)abc:(int)b {\n#if A\n#if B\nif (b) {\n#else\nif (c) {\n#endif\n#else\nif (d) {\n#endif\n} }",
        "- (void)abc:(int)b { if (b) {\n#if A\n} else if (c) {\n#else\n} else {\n#endif\n} }",
        "- (void)abc:(int)b { if (b) {\n#if A\n}\n#else\nc(); }\n#endif\n}",
        "- (void)abc:(int)b {\n#if A\nif (b) {\n#endif\nc();\n#if A\n}\n#endif\n}",
        "- (void)abc:(int)b {\n#if 0\nif (b) { if (c) {\n#else\nif (d) {\n#endif\n} }",
        "- (void)abc:(int)b {\n#if 0\nif (b) {\n#endif\n}",
        "#if A\n- (void)abc:(int)b {\n#else\n- (void)abc:(float)b {\n#endif\n}",
        "#if 0\n- (void)abc:(int)b { {\n#else\n- (void)abc:(float)b {\n#endif\n}",
    ] {
        let text = written(&format!(
            "@implementation M\n{method}\n- (void)def {{ }}\n@end"
        ));
        assert!(text.ends_with("}voidd(){}};"), "{method}: {text}");
        assert!(!text.contains("abc:"), "{method}: {text}");
    }
}

#[test]
fn statements_are_those_of_cpp() {
    for (source, expected) in [
        ("for (id a in b) { }", "for (id a : b) { }"),
        (
            "@try { a(); } @catch (E *e) { } @finally { b(); }",
            "try { a(); } catch (E *e) { } { b(); }",
        ),
        ("@try { a(); } @finally { b(); }", "{ a(); } { b(); }"),
        ("@synchronized(a) { }", "if (a) { }"),
        ("@autoreleasepool { }", "{ }"),
        ("__weak typeof(a) b = a;", "auto b = a;"),
        ("void (^a)(int) = b;", "void (*a)(int) = b;"),
        ("B<C> b([[A alloc] init]);", "B<C> b(!A() ());"),
        ("return b([a c]);", "return b( a()) ;"),
        ("int new = class;", "int New = Class;"),
        ("a ^ (b);", "a ^ (b);"),
    ] {
        assert_eq!(written(source), without_spaces(expected), "{source}");
    }
}

/// Whatever the text, it is written on the same bytes and is read.
#[test]
fn broken_texts_are_read() {
    let source = "@interface M : B <P>\n@property (copy) void (^a)(int);\n- (id)go:(id<P>)a;\n@end\n\
        @implementation M\n- (id)go:(id<P>)a { return [[a b:^(int c) { [d e]; } f:@[@1, @{@2: g}]] h]; }\n@end\n";
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_cpp::LANGUAGE.into())
        .unwrap();
    for end in 0..=source.len() {
        for start in [0, end / 2] {
            let cut = &source[start..end];
            assert_eq!(as_cpp(cut, true).len(), cut.len());
            let parsed = cpp::parse(&mut parser, cut, "objc").unwrap();
            ensure_walkable(parsed.tree.root_node()).unwrap();
        }
    }
    for unusual in [
        "@",
        "@end",
        "- a",
        "[^",
        "^",
        "[a b:",
        "@interface",
        "@interface é : ñ",
        "@selector(",
    ] {
        assert_eq!(as_cpp(unusual, true).len(), unusual.len());
    }
}

#[test]
fn objective_c_is_told_from_matlab_and_from_c() {
    for (source, expected) in [
        ("#import \"a.h\"\n", true),
        ("#include <stdio.h>\nint main() { }", true),
        ("@implementation A\n@end", true),
        ("% @interface A\nfunction y = f(x)\n", false),
        ("f = @class;\n#include notes\n", false),
        ("", false),
    ] {
        assert_eq!(is_objective_c(source), expected, "{source}");
    }
    for (source, expected) in [
        ("@protocol A;\n", true),
        ("typedef void (^done)(int);", true),
        ("/** @class A\n@interface A */\nclass A { };", false),
        ("#import \"a.h\"\nint a;", false),
    ] {
        assert_eq!(is_objc_header(source), expected, "{source}");
    }
}
