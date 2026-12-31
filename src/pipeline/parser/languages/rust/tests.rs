//! What a Rust file gives: its entities, what each one refers to and what the
//! file says for others.

use super::capture::handle_rust_capture;
use super::fqn::{RustRepo, qualify_rust_fqns};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent, RustFileFacts};
use crate::pipeline::rust_crate_discovery::CrateDiscovery;

/// The entities of the Rust file `file`, before their qualification: their
/// paths start at the file.
fn extract(source: &str, file: &str) -> Vec<ParsedEntity> {
    crate::pipeline::parser::extractor::extract_entities(
        source,
        tree_sitter_rust::LANGUAGE.into(),
        include_str!("../../../../../queries/rust.scm"),
        "rust",
        file,
        "test_repo",
    )
    .expect("entities")
}

/// The entities of the file `file` of the crate `qa-one`.
fn qualified(source: &str, file: &str) -> Vec<ParsedEntity> {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        tmp.path().join("Cargo.toml"),
        "[package]\nname = \"qa-one\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write");
    let crates = CrateDiscovery::discover(tmp.path());
    let repo = RustRepo {
        root: tmp.path(),
        crates: &crates,
    };
    let mut entities = extract(source, file);
    qualify_rust_fqns(&mut entities, file, Some(&repo));
    entities
}

/// A reference as one line: `path()` for a function, `f()` for one nothing
/// tells, `<A+B>.f()` for a call on the types `A` and `B`, `x.f()` for one on
/// the value `x`, `m!` for a macro, and the path of a type.
fn rendered(intent: &ReferenceIntent) -> String {
    match intent {
        ReferenceIntent::Call {
            method, receiver, ..
        } => match receiver {
            Some(receiver) => format!("{receiver}.{method}()"),
            None => format!("{method}()"),
        },
        ReferenceIntent::RustPathCall { path, .. } => format!("{path}()"),
        ReferenceIntent::RustTypedCall {
            method,
            receiver_types,
            ..
        } => format!("<{}>.{method}()", receiver_types.join("+")),
        ReferenceIntent::RustMacroCall { macro_name, .. } => format!("{macro_name}!"),
        ReferenceIntent::TypeReference { type_name, .. } => type_name.clone(),
        ReferenceIntent::Implements { interface, .. } => format!("impl {interface}"),
        other => panic!("not a reference of Rust: {other:?}"),
    }
}

/// What the entity called `name` refers to, sorted.
fn references_of(entities: &[ParsedEntity], name: &str) -> Vec<String> {
    let found = entities.iter().find(|entity| entity.name == name);
    let found = found.unwrap_or_else(|| panic!("no entity {name}"));
    let mut references: Vec<String> = found.reference_intents.iter().map(rendered).collect();
    references.sort();
    references
}

/// What `body` refers to in `impl Foo { fn caller(&self) { <body> } }`.
fn references_in(body: &str) -> Vec<String> {
    let source = format!("impl Foo {{\n    fn caller(&self) {{\n        {body}\n    }}\n}}\n");
    references_of(&extract(&source, "test.rs"), "caller")
}

/// The calls among [`references_in`].
fn calls_in(body: &str) -> Vec<String> {
    let mut references = references_in(body);
    references.retain(|reference| reference.ends_with("()"));
    references
}

fn facts_of(entities: &[ParsedEntity]) -> &RustFileFacts {
    &entities[0].rust_file
}

#[test]
fn captures_name_the_kinds_of_entities() {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("rust grammar");
    let tree = parser.parse("Named", None).expect("parse");
    for (capture, kind) in [
        ("rust.struct.name", Some(EntityKind::RustStruct)),
        ("rust.enum.name", Some(EntityKind::RustEnum)),
        ("rust.trait.name", Some(EntityKind::RustTrait)),
        ("rust.function.name", Some(EntityKind::RustFunction)),
        ("rust.macro_def.name", Some(EntityKind::RustMacroDef)),
        ("rust.type_alias.name", Some(EntityKind::RustTypeAlias)),
        ("rust.constant.name", Some(EntityKind::RustConstant)),
        ("rust.module.name", Some(EntityKind::RustModule)),
        ("rust.generics", None),
        ("unknown.name", None),
    ] {
        let found = handle_rust_capture(capture, "Named", tree.root_node());
        let expected = kind.map(|kind| ("Named".to_string(), kind, 1));
        assert_eq!(found, expected, "{capture}");
    }
}

/// Items declared in modules, functions and blocks of `src/model/ops.rs`.
const NESTED_ITEMS: &str = "\
use super::Model;
use super::Other as Renamed;
mod util;
pub struct Local;
pub trait Shape {
    const SIDES: u32 = 4;
    fn area(&self);
    fn label(&self) {
        fn inner() {}
    }
}
impl Local {
    const SIZE: usize = 1;
    pub fn stay(&self) {
        fn nested() {}
        struct Held;
        impl Held {
            fn hold(&self) {}
        }
    }
}
impl<T> Shape for Local<T> { fn area(&self) {} }
impl Model { pub fn run(&self) {} }
impl Renamed { fn go(&self) {} }
impl super::Deep { fn dive(&self) {} }
impl util::Tool { fn turn(&self) {} }
impl Shape for str { fn area(&self) {} }
impl Shape for [u8] { fn area(&self) {} }
impl dyn Shape { fn boxed(&self) {} }
impl Shape for &Local { fn borrowed(&self) {} }
impl<T> Shape for T { fn blanket(&self) {} }
mod one { pub fn line() {} pub mod two { pub struct Deeper; } }
mod tests {
    use super::*;
    struct Local;
    impl Local { fn fake(&self) {} }
    impl Shape for Renamed { fn seen(&self) {} }
}
";

/// What each item is called, whatever it is declared in.
#[test]
fn an_item_is_named_after_what_it_is_declared_in() {
    let entities = qualified(NESTED_ITEMS, "src/model/ops.rs");
    let mut found: Vec<(&str, Option<&str>)> = entities
        .iter()
        .filter(|entity| entity.name != "<module>")
        .map(|entity| {
            let enclosing = entity.enclosing_class_fqn.as_deref();
            (entity.fqn.as_str(), enclosing)
        })
        .collect();
    found.sort_unstable();
    let ops = "qa_one::model::ops";
    let of_file = |path: &str| format!("{ops}::{path}");
    let member = |owner: &str, name: &str| (format!("{owner}::{name}"), Some(owner.to_string()));
    let mut expected: Vec<(String, Option<String>)> = [
        "Local",
        "Shape",
        "Shape::label::inner",
        "Local::stay::nested",
        "Local::stay::Held",
        "one",
        "one::line",
        "one::two",
        "one::two::Deeper",
        "tests",
        "tests::Local",
        "util",
    ]
    .map(|path| (of_file(path), None))
    .into_iter()
    .chain([
        member(&of_file("Shape"), "SIDES"),
        member(&of_file("Shape"), "label"),
        member(&of_file("Local"), "SIZE"),
        member(&of_file("Local"), "stay"),
        member(&of_file("Local"), "area"),
        member(&of_file("Local"), "borrowed"),
        member(&of_file("Local::stay::Held"), "hold"),
        member("qa_one::model::Model", "run"),
        member("qa_one::model::Other", "go"),
        member("qa_one::model::Other", "seen"),
        member("qa_one::model::Deep", "dive"),
        member(&of_file("util::Tool"), "turn"),
        member(&of_file("str"), "area"),
        member(&of_file("[u8]"), "area"),
        member(&of_file("Shape"), "boxed"),
        member(&of_file("T"), "blanket"),
        member(&of_file("tests::Local"), "fake"),
    ])
    .collect();
    expected.sort();
    let expected: Vec<(&str, Option<&str>)> = expected
        .iter()
        .map(|(fqn, enclosing)| (fqn.as_str(), enclosing.as_deref()))
        .collect();
    assert_eq!(found, expected);

    let kinds = |name: &str| -> Vec<&EntityKind> {
        let named = entities.iter().filter(|entity| entity.name == name);
        named.map(|entity| &entity.kind).collect()
    };
    assert_eq!(kinds("label"), [&EntityKind::RustMethod]);
    assert_eq!(kinds("stay"), [&EntityKind::RustMethod]);
    assert_eq!(kinds("nested"), [&EntityKind::RustFunction]);
    assert_eq!(kinds("line"), [&EntityKind::RustFunction]);
}

/// Issue #107: with several globs the type is that of `super`; one from
/// another crate brings none of this one.
#[test]
fn the_type_of_a_block_may_come_from_a_glob_import() {
    for (globs, expected) in [
        ("use super::*;", "qa_one::model::Model::run"),
        (
            "use super::*;\nuse crate::prelude::*;\nuse serde::*;",
            "qa_one::model::Model::run",
        ),
        ("use serde::*;", "qa_one::model::ops::Model::run"),
        // Which one, nothing tells.
        (
            "use crate::a::*;\nuse crate::b::*;",
            "qa_one::model::ops::Model::run",
        ),
    ] {
        let source = format!("{globs}\nimpl Model {{ pub fn run(&self) {{}} }}\n");
        let entities = qualified(&source, "src/model/ops.rs");
        let run = entities.iter().find(|entity| entity.name == "run");
        assert_eq!(run.expect("run").fqn, expected, "{globs}");
    }
}

/// What is compiled for the tests alone: in a module with `#[cfg(test)]`, or
/// with a condition requiring `test` among others.
#[test]
fn a_test_module_is_told_by_its_condition() {
    for (attribute, is_test) in [
        ("#[cfg(test)]", true),
        ("#[cfg(all(test, unix))]", true),
        ("#[cfg(any(test, all(test, unix)))]", true),
        ("#[cfg(any(test, feature = \"testing\"))]", false),
        ("#[cfg(not(test))]", false),
        ("#[cfg(feature = \"test\")]", false),
        ("#[cfg_attr(test, allow(unused))]", false),
        ("#[allow(dead_code)]", false),
    ] {
        let source = format!("{attribute}\nmod inner {{\n    fn run() {{}}\n}}\n");
        let entities = extract(&source, "src/lib.rs");
        let run = entities.iter().find(|entity| entity.name == "run");
        assert_eq!(run.expect("run").is_test_context, is_test, "{attribute}");
    }
    let whole = extract("#![cfg(test)]\nfn run() {}\n", "src/checks.rs");
    assert!(whole.iter().all(|entity| entity.is_test_context));
}

/// Issue #201: a reference belongs to the innermost item it is written in,
/// what follows an item declared in a function to that function; one written
/// outside of any, to the file.
#[test]
fn a_reference_belongs_to_the_item_it_is_written_in() {
    let source = "\
use crate::store::Table;
fn helper(n: u32) -> u32 { n }
fn after_const() -> u32 {
    const LIMIT: u32 = seed();
    note!(LIMIT);
    helper(LIMIT)
}
fn after_fn() -> u32 {
    fn inner() -> u32 { seed() }
    helper(inner())
}
fn one() { helper(1); } fn two() { seed(); }
struct Reader { config: Config }
impl Load<Config> for Reader {
    fn read(&self) -> Config {
        const SIZE: usize = 8;
        Self::open(SIZE);
        self.load()
    }
}
impl Load<Table> for crate::Remote {}
#[derive(Clone)]
#[serde(default = \"x\", with = Codec::new())]
struct Tagged;
mod inline { use super::Reader; top!{} }
";
    let entities = extract(source, "src/lib.rs");
    for (name, expected) in [
        ("after_const", vec!["note!", "self::helper()"]),
        ("LIMIT", vec!["seed()"]),
        (
            "after_fn",
            vec!["self::after_fn::inner()", "self::helper()"],
        ),
        ("inner", vec!["seed()"]),
        ("one", vec!["self::helper()"]),
        ("two", vec!["seed()"]),
        // The header of its `impl` block too.
        ("Reader", vec!["Config", "Config", "Load", "impl Load"]),
        (
            "read",
            vec![
                "<self::Reader>.load()",
                "<self::Reader>.open()",
                "Config",
                "self::Reader",
            ],
        ),
        ("Tagged", vec!["<Codec>.new()", "Codec"]),
        ("inline", vec!["self::Reader", "top!"]),
        (
            "<module>",
            vec![
                "Load",
                "crate::Remote",
                "crate::store::Table",
                "crate::store::Table",
            ],
        ),
    ] {
        assert_eq!(references_of(&entities, name), expected, "{name}");
    }
}

/// Neither the names a file declares nor those only another file tells are
/// references to a type.
#[test]
fn a_type_is_referred_to_by_the_names_that_mean_one() {
    let source = "\
pub enum Kind { Open, Named { config: Config } }
pub struct Held<Item>(Vec<Item>, Limit<{ SIZE }>);
pub trait Shape {
    type Output: Clone;
    fn area(&self) -> Self::Output;
    fn same(&self, other: &dyn Shape) -> bool { other.is_open() }
}
impl<Item: Copy> Shape for Held<Item> {
    type Output = Pair<Item>;
}
fn matching(kind: Kind) -> bool {
    match kind { Kind::Open => true, Kind::Named { config: Config { .. } } => false }
}
fn returned() -> Kind2 { Kind::Open }
fn given() { run(Kind::Open); let held = Wrapper { kind: Kind::Open }; }
fn bound<Item: Shape>(item: Item::Output) where Item: Into<Other> {}
fn standalone() -> Self { Self }
fn paths(a: std::fmt::Error, b: &mut crate::Beta, c: <Disk as Load>::Item) {}
";
    let entities = extract(source, "src/lib.rs");
    for (name, expected) in [
        ("Kind", vec!["Config"]),
        // The bounds of its `impl` block too.
        (
            "Held",
            vec!["Copy", "Limit", "Vec", "impl Shape", "self::Shape"],
        ),
        ("Shape", vec!["Clone"]),
        ("same", vec!["<self::Shape>.is_open()", "self::Shape"]),
        ("matching", vec!["Config", "self::Kind"]),
        ("returned", vec!["Kind2"]),
        ("given", vec!["Wrapper", "run()", "self::Kind"]),
        ("bound", vec!["Into", "Other", "self::Shape"]),
        ("standalone", vec![]),
        (
            "paths",
            vec!["Disk", "Load", "crate::Beta", "std::fmt::Error"],
        ),
    ] {
        assert_eq!(references_of(&entities, name), expected, "{name}");
    }
}

/// `Self` is the type of the block, by its own path.
#[test]
fn self_is_the_type_of_its_block() {
    let source = "\
use super::Model;
struct Foo { value: i32 }
impl Foo {
    fn new() -> Self { Self::with(1) }
    fn build() -> Foo { Self { value: 0 } }
}
impl Model { fn copy(&self) -> Self { self.clone() } }
impl<T> Load for T { fn load(&self) -> Self { self.take() } }
";
    let entities = extract(source, "src/lib.rs");
    for (name, expected) in [
        ("new", vec!["<self::Foo>.with()", "self::Foo"]),
        ("build", vec!["self::Foo", "self::Foo"]),
        ("copy", vec!["<super::Model>.clone()", "super::Model"]),
        // Any type.
        ("load", vec!["<>.take()"]),
    ] {
        let mut found = references_of(&entities, name);
        found.dedup_by(|a, b| name != "build" && a == b);
        let expected: Vec<&str> = if name == "build" {
            // On the same line, once.
            vec!["self::Foo"]
        } else {
            expected
        };
        assert_eq!(found, expected, "{name}");
    }
}

/// What a `use` names, a module by a glob aside; the variant of an enum names
/// the enum.
#[test]
fn a_use_refers_to_what_it_imports() {
    for (written, expected) in [
        ("use crate::db::Embedder;", vec!["crate::db::Embedder"]),
        (
            "use crate::db::{VectorDb, deep::{Search as Find}};",
            vec!["crate::db::VectorDb", "crate::db::deep::Search"],
        ),
        ("use foo::*;", vec![]),
        ("use crate::Kind::Open;", vec!["crate::Kind"]),
        ("use crate::store::Store as _;", vec!["crate::store::Store"]),
        ("mod util;\nuse util::Tool;", vec!["mod;::util::Tool"]),
    ] {
        let entities = extract(&format!("{written}\n"), "src/lib.rs");
        let module = entities.iter().find(|entity| entity.name == "<module>");
        let found = module.map(|module| references_of(std::slice::from_ref(module), "<module>"));
        assert_eq!(found.unwrap_or_default(), expected, "{written}");
    }
}

/// Issue #197: the elements of a long literal are siblings, so walking them
/// must not deepen the stack. These overflowed the 2 MiB of a test thread;
/// the 32 MiB of a parse thread took ten times as many.
#[test]
fn a_long_literal_does_not_exhaust_the_stack() {
    let source = format!(
        "static TABLE: [u8; 10000] = [\n{}];\nfn log_it() {{\n    note!(1);\n}}\n",
        "0,".repeat(10_000)
    );
    let entities = extract(&source, "test.rs");
    assert_eq!(references_of(&entities, "log_it"), ["note!"]);
}

/// The macros invoked are those written at any depth, an invocation's own
/// arguments aside.
#[test]
fn a_macro_is_invoked_at_any_depth() {
    let source = "\
fn a() {
    if ready() { deep!(inside!()); }
    log::last!()
}
macro_rules! ready { () => { inside!() } }
";
    let entities = extract(source, "test.rs");
    assert_eq!(
        references_of(&entities, "a"),
        ["deep!", "log::last!", "ready()"]
    );
    assert!(references_of(&entities, "ready").is_empty());
}

/// tree-sitter leaves the arguments of a macro as raw tokens.
#[test]
fn the_types_in_a_macro_are_those_of_its_paths() {
    let source = "\
macro_rules! handler {
    ($ty:ty, $($log:expr),*) => {
        impl Handler for $ty { fn handle() { MyType::process(); $ty::make(); $($log.emit();)* } }
    };
}
fn run() {
    println!(\"FakeType::variant {}\", EntityKind::Method);
    vec![
        vec![model::Config::new(), Item::<u8>::default()],
        invalid::variant,
        $crate::Deep::new(),
    ];
}
";
    let entities = extract(source, "test.rs");
    assert_eq!(
        references_of(&entities, "handler"),
        ["$log.emit()", "<MyType>.process()", "MyType"]
    );
    assert_eq!(
        references_of(&entities, "run"),
        [
            "<Item>.default()",
            "<crate::Deep>.new()",
            "<model::Config>.new()",
            "EntityKind",
            "Item",
            "crate::Deep",
            "model::Config",
            "println!",
            "vec!",
        ]
    );
    // After any character, one of several bytes too: the text was cut inside
    // it.
    let entities = extract(
        "fn f() {\n    show! {\n        // «Config::load», \u{feff}Cache::new\n        \
         \"Text::in\" → Kind::A\n    }\n}\n",
        "src/lib.rs",
    );
    assert_eq!(references_of(&entities, "f"), ["Kind", "show!"]);
}

/// Issue #198: the traits a type implements in its own file, by their names;
/// not those of a block that implements nothing for a named type.
#[test]
fn a_type_is_given_the_traits_its_file_implements_for_it() {
    let source = "\
struct Disk;
impl crate::store::Store for Disk {}
impl Load<u8> for self::Disk {}
impl<T> store::Convert<T> for self::Disk
where
    T: Copy,
{
}
unsafe impl !Send for Disk {}
impl<Disk> Any for Disk {}
impl Borrowed for &Disk {}
impl Listed for [Disk] {}
impl Disk {}
mod tests {
    impl Inner for super::Disk {}
}
";
    let entities = extract(source, "test.rs");
    let implemented: Vec<(&str, usize)> = entities[0]
        .reference_intents
        .iter()
        .filter_map(|intent| match intent {
            ReferenceIntent::Implements { interface, line } => Some((interface.as_str(), *line)),
            _ => None,
        })
        .collect();
    assert_eq!(
        implemented,
        [("Store", 2), ("Load", 3), ("Convert", 4), ("Inner", 15)]
    );
}

/// Issue #198: the implementations a file records name the trait and the type
/// by their paths, wherever they are declared.
#[test]
fn an_implementation_is_recorded_by_paths() {
    let recorded = |file: &str, source: &str| {
        let entities = qualified(source, file);
        entities[0].trait_impls.clone().expect("recorded")
    };
    let source = "\
use super::cloud::*;
use crate::Disk;
use crate::model;
use crate::model::Tape as Reel;
use std::fmt::Display;
mod local;
pub trait Store {}
pub struct Memory;
impl Store for Memory {}
impl Store for Disk {}
impl crate::store::Store for crate::Disk {}
impl Store for model::Tape {}
impl Store for Reel {}
impl Display for Memory {}
impl Store for Bucket<u8> {}
impl Store for local::Inner {}
impl<T> Store for T {}
mod tests {
    use super::*;
    struct Fake;
    impl Store for Fake {}
    impl super::Store for super::Memory {}
}
";
    assert_eq!(
        recorded("src/store.rs", source),
        [
            "qa_one::store::Store for qa_one::Disk",
            "qa_one::store::Store for qa_one::cloud::*::Bucket",
            "qa_one::store::Store for qa_one::model::Tape",
            "qa_one::store::Store for qa_one::store::Memory",
            "qa_one::store::Store for qa_one::store::local::Inner",
            "qa_one::store::Store for qa_one::store::tests::Fake",
            "std::fmt::Display for qa_one::store::Memory",
        ]
    );
    // A file declaring nothing records its implementations too.
    assert_eq!(
        recorded(
            "src/markers.rs",
            "use crate::{Disk, Marker};\nimpl Marker for Disk {}\n"
        ),
        ["qa_one::Marker for qa_one::Disk"]
    );
    assert_eq!(
        recorded(
            "tests/fake.rs",
            "use qa_one::Store;\nstruct Fake;\nimpl Store for Fake {}\nmod inner {\n    \
             impl Default for super::Fake {}\n}\n"
        ),
        [
            "__fixture::?::Default for __fixture::tests::fake::Fake",
            "qa_one::Store for __fixture::tests::fake::Fake",
        ]
    );
}

/// A function is named by its path when the file tells it, and by its name
/// alone otherwise.
#[test]
fn a_function_is_called_by_its_path() {
    for (body, expected) in [
        ("missing();", "missing()"),
        ("crate::util::helper();", "crate::util::helper()"),
        ("self::helper();", "self::helper()"),
        ("super::up();", "super::up()"),
        ("std::env::set_var(1);", "std::env::set_var()"),
        ("coreb::util::parse::<u8>();", "coreb::util::parse()"),
        ("assert!(coreb::util::helper());", "coreb::util::helper()"),
        ("f::<u8>;assert!(::std::mem::take(1));", "std::mem::take()"),
        ("fn build() {} build(1);", "self::Foo::caller::build()"),
    ] {
        assert_eq!(calls_in(body), [expected], "{body}");
    }
}

/// Issue #206: calling a variable runs the closure it holds, whatever
/// function has its name.
#[test]
fn a_call_of_a_variable_names_no_function() {
    for (body, called) in [
        ("let build = |x| x; build(1);", false),
        ("let build = |x| x; assert!(build(1));", false),
        ("f(|build| build(1));", false),
        ("{ let build = 1; } build(1);", true),
        ("if let Some(build) = f() {} build(1);", true),
        ("if let Some(build) = f() {} else { build(1); }", true),
        ("if let build(x) = f() { build(x); }", true),
        ("let build = build(1);", true),
        ("fn build() {} build(1);", true),
        ("crate::build(1);", true),
        ("let build = 1; crate::build(1);", true),
        ("info!(build = build(1));", true),
        ("info!(build = 1, x = build(1));", true),
        ("select! { build = f() => build(1) }", true),
    ] {
        let calls = calls_in(body);
        let found = calls.iter().any(|call| call.ends_with("build()"));
        assert_eq!(found, called, "{body}: {calls:?}");
    }
}

/// A function of a type, by the type; the trait of `<Disk as Store>` after
/// it.
#[test]
fn a_function_of_a_type_is_called_on_the_type() {
    let source = |body: &str| {
        format!(
            "use crate::model::Tape;\nstruct Disk;\nimpl<T: Load> Disk {{\n    \
             fn caller<U: Make + Clone, V>() {{\n        {body}\n    }}\n}}\n"
        )
    };
    for (body, expected) in [
        ("Disk::open();", "<self::Disk>.open()"),
        ("Tape::open();", "<crate::model::Tape>.open()"),
        ("Self::open::<Vec<u8>>(1);", "<self::Disk>.open()"),
        ("Tape::<u8>::open();", "<crate::model::Tape>.open()"),
        ("Missing::open();", "<Missing>.open()"),
        ("model::Reel::open();", "<model::Reel>.open()"),
        ("U::make();", "<Make+Clone>.make()"),
        ("T::load();", "<Load>.load()"),
        ("V::make();", "<>.make()"),
        ("U::Item::make();", "<>.make()"),
        ("Self::Item::make();", "<>.make()"),
        ("<Disk as Make>::make();", "<self::Disk+Make>.make()"),
        ("<U as Make>::make();", "<Make+Clone+Make>.make()"),
        ("<U as Load>::Item::make();", "<>.make()"),
        ("<Vec<Disk>>::make();", "<Vec>.make()"),
        ("<[u8]>::make();", "<>.make()"),
        ("str::make();", "str::make()"),
    ] {
        let calls = |body: &str| {
            let entities = extract(&source(body), "src/lib.rs");
            let mut found = references_of(&entities, "caller");
            found.retain(|reference| reference.ends_with("()"));
            found
        };
        assert_eq!(calls(body), [expected], "{body}");
        // Among the raw tokens of a macro too, those of brackets aside.
        if !body.starts_with('<') {
            let in_macro = format!("assert!({});", body.trim_end_matches(';'));
            assert_eq!(calls(&in_macro), [expected], "{in_macro}");
        }
    }
    // Nothing tells what is called.
    for unbound in [
        "assert!(<Disk as Make>::make::<u8>());",
        "assert!(1 < 2);",
        "assert!(parse::<u8>);",
    ] {
        assert!(calls_in(unbound).is_empty(), "{unbound}");
    }
}

/// The receiver of a method whose type nothing tells, its arguments aside.
#[test]
fn a_method_is_called_on_the_receiver_it_is_written_on() {
    for (body, expected) in [
        ("self.repo.save();", vec!["self.repo.save()"]),
        ("a.b().c();", vec!["a.b().c()", "a.b()"]),
        (
            "self.builder().finish();",
            vec!["<Foo>.builder()", "self.builder().finish()"],
        ),
        (
            "items.iter().map(|x| {\n    x + 1\n}).sum();",
            vec![
                "items.iter()",
                "items.iter().map()",
                "items.iter().map().sum()",
            ],
        ),
        (
            "self.fetch().await?.decode();",
            vec!["<Foo>.fetch()", "self.fetch().decode()"],
        ),
        (
            "Repo::open().save();",
            vec!["<Repo>.open()", "Repo::open().save()"],
        ),
        (
            "self.items.collect::<Vec<_>>();",
            vec!["self.items.collect()"],
        ),
        ("(*boxed).run();", vec!["boxed.run()"]),
        ("(a + b).run();", vec!["(expr).run()"]),
        ("crate::POOL.get();", vec!["crate::POOL.get()"]),
        ("pcm.items[0].len();", vec!["pcm.items[].len()"]),
        ("vec![1].len();", vec!["vec!().len()"]),
    ] {
        let mut expected: Vec<&str> = expected;
        expected.sort_unstable();
        assert_eq!(calls_in(body), expected, "{body}");
    }
}

/// Issues #202, #206: a call is the same with its generic arguments written
/// out or not, and in the body of a macro, where tree-sitter leaves raw
/// tokens.
#[test]
fn a_call_is_the_same_however_it_is_written() {
    for (written, plain) in [
        ("Widget::make::<u8>();", "Widget::make();"),
        (
            "crate::model::Widget::make::<u8>();",
            "crate::model::Widget::make();",
        ),
        ("Self::make::<Vec<u8>>(1);", "Self::make(1);"),
        ("Widget::<u8>::make();", "Widget::make();"),
        (
            "model::Widget::<u8>::make::<u8>();",
            "model::Widget::make();",
        ),
        ("crate::parse::<u8>();", "crate::parse();"),
        ("super::parse::<u8>().run();", "super::parse().run();"),
        (
            "assert_eq!(crate::parse::<Vec<Vec<u8>>>(), Widget::make::<(u8, u8)>(1));",
            "assert_eq!(crate::parse(), Widget::make(1));",
        ),
        (
            "assert!(names.iter().collect::<Vec<_>>());",
            "assert!(names.iter().collect());",
        ),
        ("assert!(Vec::<u8>::new());", "assert!(Vec::new());"),
        (
            "assert!(parse::<<T as Bits>::Out>(1));",
            "assert!(parse(1));",
        ),
    ] {
        let expected = calls_in(plain);
        assert!(!expected.is_empty(), "{plain}");
        assert_eq!(calls_in(written), expected, "{written}");
    }
    for call in [
        "pcm.len()",
        "self.repo.save(1)",
        "self.build().finish()",
        "pcm.items[0].len()",
        "pcm.open()?.read().await?.close()",
        "vec![1].len()",
        "pcm.0.len()",
        "crate::POOL.get()",
        "lines.iter().map(|x| x.trim())",
        "(a + b).max(1)",
        "\"abc\".len()",
    ] {
        let expected = calls_in(&format!("{call};"));
        assert!(!expected.is_empty(), "{call}");
        assert_eq!(calls_in(&format!("assert!({call});")), expected, "{call}");
    }
}

/// The conditions of `cfg` are no calls.
#[test]
fn a_condition_of_an_attribute_calls_nothing() {
    let source = "\
#[cfg(any(unix, all(test, not(windows))))]
#[cfg_attr(any(unix), derive(Debug))]
fn run() {}
";
    let entities = extract(source, "src/lib.rs");
    assert!(references_of(&entities, "run").is_empty());
}

/// The types the receiver of the only call of `probe` in `source` is declared
/// with, `None` when it stays named by its variable.
fn probe_types(source: &str) -> Option<Vec<String>> {
    let mut found: Vec<Option<Vec<String>>> = extract(source, "test.rs")
        .into_iter()
        .flat_map(|entity| entity.reference_intents)
        .filter_map(|intent| match intent {
            ReferenceIntent::RustTypedCall {
                method,
                receiver_types,
                ..
            } if method == "probe" => Some(Some(receiver_types)),
            ReferenceIntent::Call { method, .. } if method == "probe" => Some(None),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1, "{source}: {found:?}");
    found.pop().flatten()
}

/// Issue #206: the type a parameter is declared with.
#[test]
fn the_type_of_a_parameter_is_the_one_written() {
    for (written, expected) in [
        ("Pcm", Some(vec!["Pcm"])),
        ("&Pcm", Some(vec!["Pcm"])),
        ("&'a mut crate::pcm::Pcm<u8>", Some(vec!["crate::pcm::Pcm"])),
        ("&Vec<Pcm>", Some(vec!["Vec"])),
        ("&str", Some(vec!["str"])),
        ("u64", Some(vec!["u64"])),
        // The pointer too, which may implement a trait.
        ("std::sync::Arc<Pcm>", Some(vec!["Pcm", "std::sync::Arc"])),
        ("Rc<RefCell<Pcm>>", Some(vec!["RefCell", "Rc"])),
        (
            "RwLockReadGuard<'_, Pcm>",
            Some(vec!["Pcm", "RwLockReadGuard"]),
        ),
        ("Box<dyn Store + Send>", Some(vec!["Store", "Send", "Box"])),
        ("&dyn store::Store", Some(vec!["store::Store"])),
        ("impl Store<u8> + 'static", Some(vec!["Store"])),
        ("T", Some(vec!["Store", "Load"])),
        ("&U", Some(vec![])),
        ("Self", Some(vec!["self::Tape"])),
        // No type to name.
        ("&[Pcm]", Some(vec![])),
        ("(Pcm, u8)", Some(vec![])),
        ("fn(u8) -> Pcm", Some(vec![])),
        // Not read.
        ("T::Item", None),
        ("<T as Store>::Item", None),
    ] {
        let source = format!(
            "struct Tape;\nimpl<T: Store> Tape<T> {{\n    \
             fn run<'a, U>(&self, x: {written})\n    \
             where\n        T: Load,\n    {{\n        x.probe();\n    }}\n}}\n"
        );
        let expected = expected.map(|types| types.into_iter().map(str::to_string).collect());
        assert_eq!(probe_types(&source), expected, "{written}");
    }
}

/// Issue #206: the type a variable is given in the body, and the nearer
/// declaration hiding the outer one, whether it writes a type or not.
#[test]
fn the_type_of_a_variable_is_that_of_its_nearest_declaration() {
    for (body, expected) in [
        ("p.probe();", Some(vec!["Pcm"])),
        ("(&p).probe();", Some(vec!["Pcm"])),
        ("(*p).probe();", Some(vec!["Pcm"])),
        ("assert!(p.probe());", Some(vec!["Pcm"])),
        ("assert_eq!(1, f(p.probe()));", Some(vec!["Pcm"])),
        ("let x: Ring = f(); x.probe();", Some(vec!["Ring"])),
        ("let mut x: &Ring = f(); x.probe();", Some(vec!["Ring"])),
        ("let x = Ring::new(1); x.probe();", Some(vec!["Ring"])),
        ("let x = ring::Ring::<u8>::open(); x.probe();", None),
        (
            "let x = &ring::Ring::with_capacity(1)?; x.probe();",
            Some(vec!["ring::Ring"]),
        ),
        (
            "let x = Ring::new().await.unwrap(); x.probe();",
            Some(vec!["Ring"]),
        ),
        (
            "let x = Arc::new(Ring::default()); x.probe();",
            Some(vec!["Ring", "Arc"]),
        ),
        ("let x = Ring { n: 1 }; x.probe();", Some(vec!["Ring"])),
        ("let x = Mode::Fast; x.probe();", Some(vec!["Mode"])),
        (
            "let x = Mode::Slow { n: 1 }; x.probe();",
            Some(vec!["Mode"]),
        ),
        ("let x = Mode::Load(1); x.probe();", Some(vec!["Mode"])),
        ("let x = LIMITS::MAX; x.probe();", None),
        ("let x = \"a\"; x.probe();", Some(vec!["str"])),
        ("let x = vec![1]; x.probe();", Some(vec!["std::vec::Vec"])),
        (
            "let x = format!(\"a\"); x.probe();",
            Some(vec!["std::string::String"]),
        ),
        ("POOL.probe();", Some(vec!["Pool", "LazyLock"])),
        ("ring::Ring::new(1)?.probe();", Some(vec!["ring::Ring"])),
        ("assert!(Ring::new(1).probe());", Some(vec!["Ring"])),
        ("Mode::Load(1).probe();", Some(vec!["Mode"])),
        ("Ring::open(1).probe();", None),
        ("Arc::new(p).probe();", None),
        ("Default::default().probe();", None),
        ("Ring::new(1).n.probe();", None),
        ("Ring::from_env().client().probe();", None),
        ("assert!(Ring::with_a(1).client().probe());", None),
        ("let x = Ring::new_builder(); x.probe();", None),
        (
            "LOCAL.probe(); const LOCAL: Ring = f();",
            Some(vec!["Ring"]),
        ),
        // A nearer declaration.
        ("let p = f(); p.probe();", None),
        ("let p: Ring = p.probe();", Some(vec!["Pcm"])),
        ("{ let p = f(); } p.probe();", Some(vec!["Pcm"])),
        ("for p in f() { p.probe(); }", None),
        ("for x in p.probe() {}", Some(vec!["Pcm"])),
        ("if let Some(p) = f() { p.probe(); }", None),
        ("if let Some(p) = f() && p.probe() {}", None),
        ("if let Some(p) = f() {} p.probe();", Some(vec!["Pcm"])),
        ("while let Some(p) = f() { p.probe(); }", None),
        ("let Some(p) = f() else { return; }; p.probe();", None),
        ("match f() { Some(p) if p.probe() => 1, _ => 2 };", None),
        (
            "match f() { Some(p) => 1, _ => p.probe() };",
            Some(vec!["Pcm"]),
        ),
        ("f(|p| p.probe());", None),
        ("f(|p: &Ring| p.probe());", Some(vec!["Ring"])),
        ("f(|(a, p)| p.probe());", None),
        ("f(move || p.probe());", Some(vec!["Pcm"])),
        ("let Pair { p, .. } = f(); p.probe();", None),
        ("fn inner() { p.probe(); }", None),
        // Declared in the macro.
        ("select! { p = f() => p.probe() }", None),
        ("select! { Some(p) = f() => p.probe() }", None),
        ("run!(|p| p.probe());", None),
        ("run!({ let p = 1; p.probe() });", None),
        ("run!({ for p in f() { p.probe() } });", None),
        // The name of an argument.
        ("info!(p = p.probe(), \"x\");", Some(vec!["Pcm"])),
        ("info!(p = 1, q = p.probe());", Some(vec!["Pcm"])),
        // Of the block it is in.
        (
            "use crate::ring::Deep; let x: Deep = f(); x.probe();",
            Some(vec!["crate::ring::Deep"]),
        ),
    ] {
        let source =
            format!("static POOL: LazyLock<Pool> = f();\nfn run(p: &Pcm) {{\n    {body}\n}}\n");
        let expected = expected.map(|types| types.into_iter().map(str::to_string).collect());
        assert_eq!(probe_types(&source), expected, "{body}");
    }
}

/// Issue #304: a name a pattern binds is seen from the rest of its condition
/// and from the block or the arm it leads to alone; anywhere else, the one of
/// the parameter it hides.
#[test]
fn a_name_is_seen_from_the_scope_it_is_bound_in() {
    for (body, expected) in [
        ("if let Some(p) = other { p.probe() } else { 0 }", "Ring"),
        ("if let Some(p) = other && p.probe() { 1 }", "Ring"),
        (
            "if let Some(p) = other && ok { p.probe() } else { 0 }",
            "Ring",
        ),
        ("if let Some(p) = other { 0 } else { p.probe() }", "Pcm"),
        ("if let Some(p) = p.probe() { 0 }", "Pcm"),
        (
            "if let Some(p) = other && ok { 0 } else { p.probe() }",
            "Pcm",
        ),
        (
            "if ok && let Some(p) = other { 0 } else { p.probe() }",
            "Pcm",
        ),
        (
            "if let Some(p) = other { 0 } else { assert!(p.probe()) }",
            "Pcm",
        ),
        // Each condition of an `else if` too.
        (
            "if let Some(p) = other { 0 } else if p.probe() { 1 }",
            "Pcm",
        ),
        (
            "if let Some(p) = other { 0 } else if ok { 1 } else { p.probe() }",
            "Pcm",
        ),
        (
            "if let Some(p) = other { 0 } else if let Some(p) = p.probe() { 1 }",
            "Pcm",
        ),
        (
            "if ok { 0 } else if let Some(p) = other { p.probe() } else { 1 }",
            "Ring",
        ),
        (
            "if ok { 0 } else if let Some(p) = other { 1 } else { p.probe() }",
            "Pcm",
        ),
        // An `else` in the block the condition leads to.
        (
            "if let Some(p) = other { if ok { 0 } else { p.probe() } } else { 1 }",
            "Ring",
        ),
        ("while let Some(p) = rings.pop() { p.probe(); }", "Ring"),
        ("while let Some(p) = rings.pop() && p.probe() {}", "Ring"),
        ("while let Some(p) = p.probe() {}", "Pcm"),
        ("while let Some(p) = rings.pop() {} p.probe();", "Pcm"),
        ("match other { Some(p) if p.probe() => 1, _ => 2 };", "Ring"),
        ("match other { Some(p) => p.probe(), _ => 2 };", "Ring"),
        (
            "match other { Some(p) if ok => 1, _ if p.probe() => 2, _ => 3 };",
            "Pcm",
        ),
        ("match other { Some(p) => 1, None => p.probe() };", "Pcm"),
        (
            "match ok { _ if let Some(p) = other => p.probe(), _ => 2 };",
            "Ring",
        ),
        (
            "match ok { _ if let Some(p) = other => 1, _ => p.probe() };",
            "Pcm",
        ),
        ("let Some(p) = other else { return 0 }; p.probe();", "Ring"),
        ("let Some(p) = other else { return p.probe() };", "Pcm"),
        ("other.map(|p| p.probe());", "Ring"),
        ("other.map(|p| 1); p.probe();", "Pcm"),
        ("for p in rings { p.probe(); }", "Ring"),
        ("for p in p.probe() {}", "Pcm"),
        ("for p in rings {} p.probe();", "Pcm"),
        ("{ let p = Ring::new(); p.probe(); }", "Ring"),
        ("{ let p = Ring::new(); } p.probe();", "Pcm"),
        ("let p = p.probe();", "Pcm"),
        // The path of a type binds no name.
        ("let p::Shape { n } = f(); p.probe();", "Pcm"),
    ] {
        let source = format!(
            "fn run(p: &Pcm, other: Option<Ring>, rings: Vec<Ring>, ok: bool) {{\n    \
             {body}\n}}\n"
        );
        let expected = Some(vec![expected.to_string()]);
        assert_eq!(probe_types(&source), expected, "{body}");
    }
}

/// `Arc::clone` copies the pointer, `Box::clone` what it points to.
#[test]
fn the_clone_of_a_shared_pointer_is_its_own() {
    for (written, expected) in [
        ("Arc<Pcm>", "<Arc>.clone()"),
        ("Box<Pcm>", "<Pcm+Box>.clone()"),
    ] {
        let source = format!("fn run(p: {written}) {{\n    p.clone();\n}}\n");
        let found = references_of(&extract(&source, "test.rs"), "run");
        assert!(
            found.iter().any(|reference| reference == expected),
            "{found:?}"
        );
    }
}

/// Issues #146, #150, #206: every path is anchored at the crate, one into
/// another crate being left as written.
#[test]
fn references_are_anchored_at_their_crate() {
    let source = "\
use crate::beta::Config;
use crate::delta::Thing as Renamed;
use std::collections::HashMap as Map;
use other_crate::Other;
use crate::util;
mod local;
struct Mine;
fn types(a: Config, b: crate::beta::Config, c: Renamed, d: Mine, e: Other, f: std::fmt::Error) {}
fn calls() {
    util::parse::<u8>();
    local::inner::<u8>();
    super::up();
    coreb::check::<u8>();
    missing();
}
fn typed(a: Config, b: Map<u8, u8>, c: Mine, d: Vec<u8>, e: &str) {
    a.x();
    b.x();
    c.x();
    d.x();
    e.x();
}
mod tests {
    use super::*;
    fn within(a: Config, c: Mine) { a.x(); c.x(); note!(); }
}
";
    let entities = qualified(source, "src/braced.rs");
    for (name, expected) in [
        (
            "types",
            vec![
                "other_crate::Other",
                "qa_one::beta::Config",
                "qa_one::braced::Mine",
                "qa_one::delta::Thing",
                "std::fmt::Error",
            ],
        ),
        (
            "calls",
            vec![
                "coreb::check()",
                "missing()",
                "qa_one::braced::local::inner()",
                "qa_one::up()",
                "qa_one::util::parse()",
            ],
        ),
        (
            "typed",
            vec![
                "<qa_one::?::Vec>.x()",
                "<qa_one::beta::Config>.x()",
                "<qa_one::braced::Mine>.x()",
                "<std::collections::HashMap>.x()",
                "<str>.x()",
                "qa_one::?::Vec",
                "qa_one::beta::Config",
                "qa_one::braced::Mine",
                "std::collections::HashMap",
            ],
        ),
        (
            "within",
            vec![
                "<qa_one::beta::Config>.x()",
                "<qa_one::braced::Mine>.x()",
                "qa_one::?::note!",
                "qa_one::beta::Config",
                "qa_one::braced::Mine",
            ],
        ),
    ] {
        assert_eq!(references_of(&entities, name), expected, "{name}");
    }
}

/// Issues #205, #206 and #219: what a file says for the calls of others.
#[test]
fn the_facts_a_file_records() {
    let source = "\
pub use crate::store::Store;
pub(crate) use super::disk::{Disk as Drive, *};
use crate::hidden::Hidden;
use crate::Shown as _;
use std::io::prelude::*;
pub mod inner {
    pub use super::Shout;
    use super::*;
}
mod files {
    use crate::seen::Below;
    #[path = \"../shared/checks.rs\"]
    mod checks;
    pub use checks::check;
}
include!(\"tables.rs\");
unsafe extern \"C\" {
    fn c_add(a: i32) -> i32;
}
/// Exported.
#[unsafe(no_mangle)]
pub extern \"C\" fn rs_add() {}
#[macro_export]
macro_rules! note { () => {} }
macro_rules! private_note { () => {} }
pub trait Shout: Clone + Hidden {
    fn name(&self);
    fn shout(&self) {}
}
impl Shout for str {
    fn name(&self) {}
}
impl<T> Shout for Vec<T> {}
impl Shout for &Shape {}
impl<T: Copy> crate::store::Load for T {
    fn load(&self) {}
}
type Alias = crate::store::Tape;
type Shared<T> = Arc<T>;
impl Deref for Shape { type Target = Box<Hidden>; }
struct Shape;
fn private() {}
fn body() {
    use crate::late::Late;
}
";
    let entities = qualified(source, "src/prelude.rs");
    let mut private: Vec<&str> = entities
        .iter()
        .filter(|e| e.internal_linkage)
        .map(|e| e.name.as_str())
        .collect();
    private.sort_unstable();
    assert_eq!(private, ["body", "private"]);

    let facts = facts_of(&entities);
    assert_eq!(
        facts.reexports,
        [
            "qa_one::note=qa_one::prelude::note",
            "qa_one::prelude::*=qa_one::disk",
            // As a module below in another file sees it.
            "qa_one::prelude::*=std::io::prelude",
            "qa_one::prelude::Alias::&=qa_one::store::Tape",
            "qa_one::prelude::Drive=qa_one::disk::Disk",
            "qa_one::prelude::Hidden=qa_one::hidden::Hidden",
            "qa_one::prelude::Shape::&=qa_one::disk::*::Box|std::io::prelude::*::Box",
            "qa_one::prelude::Shape::&=qa_one::hidden::Hidden",
            "qa_one::prelude::Shared::&=*",
            "qa_one::prelude::Shout::&=qa_one::disk::*::Clone|std::io::prelude::*::Clone",
            "qa_one::prelude::Shout::&=qa_one::hidden::Hidden",
            "qa_one::prelude::Store=qa_one::store::Store",
            "qa_one::prelude::files::Below=qa_one::seen::Below",
            "qa_one::prelude::files::check=qa_one::prelude::files::checks::check",
            "qa_one::prelude::files::checks=qa_one::prelude::shared::checks",
            "qa_one::prelude::inner::Shout=qa_one::prelude::Shout",
        ]
    );
    assert_eq!(
        facts.ffi_names,
        ["c rs_add=qa_one::prelude::rs_add", "c_add"]
    );
    assert_eq!(
        facts.trait_methods,
        [
            "=qa_one::disk::*::Deref|std::io::prelude::*::Deref for qa_one::prelude::Shape",
            "=qa_one::prelude::Shout for qa_one::disk::*::Vec|std::io::prelude::*::Vec",
            "=qa_one::prelude::Shout for qa_one::prelude::Shape",
            "=qa_one::prelude::Shout for str",
            "=qa_one::store::Load for *",
            "qa_one::prelude::Shout::shout=qa_one::prelude::Shout",
            "qa_one::prelude::T::load=qa_one::store::Load for *",
            "qa_one::prelude::str::name=qa_one::prelude::Shout for str",
        ]
    );
    assert_eq!(
        facts.imported,
        [
            "*", "Below", "Disk", "Drive", "Hidden", "Late", "Shout", "Shown", "Store", "check",
        ]
    );
}

/// Every kind of name a file holds, written as a raw identifier.
const RAW_NAMES: &str = "\
pub use crate::r#store::r#Disk as r#Drive;
use crate::r#store::{self, r#load as r#open, r#deep::{r#dig}};
use r#util::r#Tool;
use r#globbed::*;
extern crate r#serde as r#other;
mod r#util;
pub mod r#inner {
    pub fn r#parse() {}
    pub struct r#Held { pub r#disk: crate::r#store::r#Disk }
    impl r#Held { pub fn r#new() -> Self { r#Held { r#disk: r#make() } } }
}
pub struct r#Token<r#T> { r#held: r#inner::r#Held, r#all: Vec<r#inner::r#Held>, r#of: r#T }
pub enum r#Mode { r#Fast, r#Slow { r#n: u8 } }
pub union r#Bits { r#one: u8 }
pub trait r#Load: r#Base { fn r#load(&self) {} }
impl<r#T: r#Load> r#Token<r#T> {
    pub fn r#next(&self) -> r#inner::r#Held { self.r#held.r#probe(); Self::r#own() }
    fn r#run(&self, r#one: r#T) { r#one.r#load(); self.r#next().r#probe(); }
}
impl r#util::r#Tool { fn r#turn(&self) {} }
impl r#Load for super::r#Up {}
impl crate::r#Load for [r#Mode] {}
type r#Alias = std::sync::Arc<r#Mode>;
const r#LIMIT: r#Mode = r#inner::r#parse();
static r#POOL: r#inner::r#Held = r#inner::r#Held::r#new();
macro_rules! r#note { ($r#a:expr) => { crate::r#store::r#load($a).r#probe() } }
extern \"C\" { fn r#c_add(r#a: u8); }
#[no_mangle]
pub extern \"C\" fn r#exported() {}
fn r#calls(r#held: &r#inner::r#Held, r#modes: Vec<r#Mode>) -> u8 {
    r#open();
    r#dig();
    r#inner::r#parse::<r#Mode>();
    crate::r#store::r#load();
    r#store::r#load();
    r#held.r#probe();
    (*r#held).r#disk.r#probe();
    let r#kept = r#inner::r#Held::r#new();
    r#kept.r#probe();
    r#inner::r#Held::r#new().r#probe();
    for r#mode in r#modes.iter() { r#mode.r#probe(); }
    if let r#Mode::r#Slow { r#n } = r#mode() { r#n.r#probe(); }
    r#LIMIT.r#probe();
    <r#Mode as r#Load>::r#load();
    <r#Mode>::r#Item::r#load();
    r#note!(1);
    r#util::r#shout!(1);
    r#register(r#exported, r#Mode::r#Fast);
    let r#build = |r#x| r#x; r#build(1);
    println!(\"{}\", crate::r#store::r#load());
    assert!(r#held.r#probe() && r#inner::r#Held::r#new().r#disk.r#probe());
    run!({ let r#held = 1; r#held.r#probe(); r#Mode::r#Fast; });
}
";

/// Issue #302: `r#name` is another spelling of `name`, wherever it is
/// written. A signature shows the source.
#[test]
fn a_raw_identifier_is_the_name_it_writes() {
    let read = |source: &str| -> Vec<ParsedEntity> {
        let mut entities = qualified(source, "src/raw.rs");
        for entity in &mut entities {
            entity.signature = None;
            entity.embed_text = String::new();
        }
        entities
    };
    let (raw, plain) = (read(RAW_NAMES), read(&RAW_NAMES.replace("r#", "")));
    let calls = raw.iter().find(|entity| entity.name == "calls");
    assert!(calls.is_some_and(|calls| calls.reference_intents.len() > 20));
    assert_eq!(raw.len(), plain.len());
    for (raw, plain) in raw.iter().zip(&plain) {
        assert_eq!(format!("{raw:#?}"), format!("{plain:#?}"));
    }

    let source = "fn r#run(r#type: &r#type::Kind) {}\n";
    let entities = extract(source, "src/raw.rs");
    let signature = entities[0].signature.as_deref();
    assert_eq!(entities[0].name, "run");
    assert_eq!(signature, Some("(r#type: &r#type::Kind)"));
}

/// Issue #302: a keyword is a name like others, `mod` included, which paths
/// do not take for a module of another file.
#[test]
fn a_keyword_is_a_name_when_it_is_raw() {
    let source = "\
use crate::math::r#mod;
use crate::r#mod as modules;
pub mod r#type;
pub mod r#match {
    pub fn r#fn() {}
}
pub fn r#mod() {}
fn calls(kind: &r#type::Kind) {
    r#type::parse();
    r#match::r#fn();
    kind.r#try();
    modules::rem();
}
mod below {
    pub mod r#mod { pub fn rem() {} pub struct r#Mod; impl Mod { fn run() {} } }
    fn calls_below() { r#mod::rem(); super::r#mod(); super::r#type::parse(); }
}
mod imported {
    use crate::math::r#mod;
    fn calls_imported() { r#mod(5, 3); r#mod::rem(); }
}
";
    let entities = qualified(source, "src/app.rs");
    let mut fqns: Vec<&str> = entities.iter().map(|e| e.fqn.as_str()).collect();
    fqns.sort_unstable();
    assert_eq!(
        fqns,
        [
            "<module>",
            "qa_one::app::below",
            "qa_one::app::below::calls_below",
            "qa_one::app::below::mod",
            "qa_one::app::below::mod::Mod",
            "qa_one::app::below::mod::Mod::run",
            "qa_one::app::below::mod::rem",
            "qa_one::app::calls",
            "qa_one::app::imported",
            "qa_one::app::imported::calls_imported",
            "qa_one::app::match",
            "qa_one::app::match::fn",
            "qa_one::app::mod",
            "qa_one::app::type",
        ]
    );
    for (name, expected) in [
        (
            "calls",
            vec![
                "<qa_one::app::type::Kind>.try()",
                "qa_one::app::match::fn()",
                "qa_one::app::type::Kind",
                "qa_one::app::type::parse()",
                "qa_one::mod::rem()",
            ],
        ),
        (
            "calls_below",
            vec![
                "qa_one::app::below::mod::rem()",
                "qa_one::app::mod()",
                "qa_one::app::type::parse()",
            ],
        ),
        (
            "calls_imported",
            vec!["qa_one::math::mod()", "qa_one::math::mod::rem()"],
        ),
    ] {
        assert_eq!(references_of(&entities, name), expected, "{name}");
    }
    // What a module below in another file sees.
    let facts = facts_of(&entities);
    assert_eq!(
        facts.reexports,
        [
            "qa_one::app::mod=qa_one::math::mod",
            "qa_one::app::modules=qa_one::mod",
        ]
    );
}

/// Issue #205: the functions a file exports, with the language and the name
/// they are called by.
#[test]
fn the_functions_a_file_exports() {
    let source = "\
#[unsafe(export_name = \"rs_sym\")]
extern \"C\" fn renamed() {}
#[pyfunction]
#[pyo3(signature = (a, b))]
fn fast_sum() {}
#[wasm_bindgen]
pub fn draw() {}
struct Shape;
#[pymethods]
impl Shape {
    fn area(&self) {}
}
#[doc = \"no export_name here\"]
fn plain() {}
";
    assert_eq!(
        facts_of(&qualified(source, "src/lib.rs")).ffi_names,
        [
            "c rs_sym=qa_one::renamed",
            "javascript draw=qa_one::draw",
            "python area=qa_one::Shape::area",
            "python fast_sum=qa_one::fast_sum",
        ]
    );
}

/// Issue #206: the files compiled as a part of a module, by their paths.
#[test]
fn the_files_compiled_as_a_part_of_one() {
    for (file, source, expected) in [
        ("src/lib.rs", "#[path = \"x.rs\"] mod x;", vec!["src/x.rs"]),
        (
            "src/a.rs",
            "#[path = \"imp/mod.rs\"] mod x;",
            vec!["src/imp/mod.rs"],
        ),
        (
            "src/a.rs",
            "mod b { #[cfg_attr(unix, path = \"x.rs\")] mod x; }",
            vec!["src/a/b/x.rs"],
        ),
        (
            "src/a/mod.rs",
            "mod b { #[path = \"../x.rs\"] mod x; }",
            vec!["src/a/x.rs"],
        ),
        ("a.rs", "include!(\"gen/./t.rs\");", vec!["gen/t.rs"]),
        ("a.rs", "#[path = \"../out.rs\"] mod x;", vec![]),
        ("a.rs", "#[path = \"/etc/x.rs\"] mod x;", vec![]),
        ("a.rs", "include!(\"table.in\");", vec![]),
        ("a.rs", "mod x;", vec![]),
    ] {
        let entities = extract(source, file);
        let found = entities.first().map(|first| first.included_sources.clone());
        assert_eq!(found.unwrap_or_default(), expected, "{file}: {source}");
    }
}

/// Issue #238: the type of what a function of the file returns, of a field, or
/// of an item of either.
#[test]
fn the_type_of_a_value_is_the_one_its_file_writes() {
    let declared = "struct Token; struct Tree { items: Vec<Token>, by: HashMap<String, Token>, one: Token }\n\
        type Node = ts::Node;\n\
        fn tree() -> Vec<ts::Node<'static>> { x }\n\
        fn maybe() -> Option<Token> { x }\n\
        fn walk<'a>() -> impl Iterator<Item = &'a Token> + 'a { x }\n\
        fn any<T>() -> T { x }\n\
        fn pair() -> (Token, ts::Node) { x }\n\
        impl Tree { fn new() -> Self { x } fn all(&self) -> &[Token] { x } \
        fn tried(&self) -> Result<ts::Node> { x } }\n\
        impl<T> Cell<T> { fn get(&self) -> T { x } }\n";
    let token = Some(vec!["self::Token"]);
    let node = Some(vec!["ts::Node"]);
    for (body, expected) in [
        ("for it in tree() { it.probe(); }", &node),
        ("for it in tree().iter().rev() { it.probe(); }", &node),
        (
            "for (at, it) in tree().iter().enumerate() { it.probe(); }",
            &node,
        ),
        ("let it = maybe()?; it.probe();", &token),
        ("let it = maybe().unwrap(); it.probe();", &token),
        ("if let Some(it) = maybe() { it.probe(); }", &token),
        (
            "let Some(it) = maybe() else { return }; it.probe();",
            &token,
        ),
        (
            "match maybe() { Some(it) => it.probe(), None => {} }",
            &token,
        ),
        ("while let Some(it) = tree().pop() { it.probe(); }", &node),
        ("for it in walk() { it.probe(); }", &token),
        ("walk().for_each(|it| it.probe());", &token),
        ("tree().iter().map(|&it| it.probe());", &node),
        ("let (a, it) = pair(); it.probe();", &node),
        (
            "let tree = Tree::new(); for it in tree.all() { it.probe(); }",
            &token,
        ),
        (
            "let tree = Tree::new(); let it = tree.tried()?; it.probe();",
            &node,
        ),
        ("let tree = Tree::new(); tree.tried()?.probe();", &node),
        ("for it in &own.items { it.probe(); }", &token),
        ("own.items[0].probe();", &token),
        ("own.one.probe();", &token),
        ("for (key, it) in &own.by { it.probe(); }", &token),
        ("if let Some(it) = own.by.get(key) { it.probe(); }", &token),
        ("maybe().probe();", &Some(vec!["Option"])),
        ("own.items.first().probe();", &Some(vec![])),
        // What nothing tells: a type parameter, an item of another file, the
        // other names of a pattern, a macro.
        ("any().probe();", &None),
        ("cell.get().probe();", &None),
        ("for it in other() { it.probe(); }", &None),
        ("let it = other.items(); it.probe();", &None),
        (
            "for (it, node) in tree().iter().enumerate() { it.probe(); }",
            &None,
        ),
        ("let maybe = 1; let tree = other(); tree.probe();", &None),
        ("tree().iter().fold(0, |it, node| it.probe());", &None),
    ] {
        let source = format!("{declared}fn run(own: &Tree, cell: &Cell<u8>) {{ {body} }}\n");
        let expected: Option<Vec<String>> = expected
            .as_ref()
            .map(|types| types.iter().map(|name| name.to_string()).collect());
        assert_eq!(probe_types(&source), expected, "{body}");
    }
}

/// Issue #297: what a file is for the crates of its package, and where the
/// modules it declares are.
#[test]
fn a_file_tells_the_crates_it_is_in() {
    let source = "\
mod store;
mod outer { pub mod inner; }
mod r#type;
#[path = \"unix.rs\"]
mod sys;
mod here {}
fn run() {}
";
    for (file, is, directory) in [
        ("src/lib.rs", "lib qa_one", "src"),
        ("src/main.rs", "bin qa_one", "src"),
        ("src/bin/tool.rs", "bin qa_one::bin::tool", "src/bin"),
        (
            "src/bin/tool/main.rs",
            "bin qa_one::bin::tool",
            "src/bin/tool",
        ),
        ("src/db/mod.rs", "in qa_one::db", "src/db"),
        ("src/db.rs", "in qa_one::db", "src/db"),
        ("tests/it.rs", "in __fixture::tests::it", "tests"),
    ] {
        let entities = qualified(source, file);
        let mut expected = vec![is.to_string()];
        let modules = ["outer/inner", "store", "sys", "type"].iter();
        expected.extend(modules.map(|module| format!("mod {directory}/{module}")));
        assert_eq!(facts_of(&entities).targets, expected, "{file}");
        let of_others = entities.iter().skip(1);
        assert_eq!(of_others.flat_map(|e| &e.rust_file.targets).count(), 0);
    }
    // It makes no entity of a file declaring none.
    assert!(qualified("// Nothing.\n", "src/main.rs").is_empty());
}
