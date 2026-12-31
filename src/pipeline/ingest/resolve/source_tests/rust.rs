//! Rust: what the names, the types and the macros of a crate lead to.

use super::super::test_utils::{edges_of_repo, edges_of_tree};
use crate::models::RelationshipType;

const MANIFEST: (&str, &str) = (
    "Cargo.toml",
    "[package]\nname = \"qa\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
);

/// The edges of the files of `tree` in the crate `qa`, each end written from
/// its root.
fn edges(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let tree = format!("\n=== {}\n{}{tree}", MANIFEST.0, MANIFEST.1);
    let edges = edges_of_tree(&tree, rel_type).into_iter();
    let mut edges: Vec<String> = edges
        .map(|edge| {
            let ends = edge.split(" -> ");
            let ends: Vec<&str> = ends
                .map(|end| end.strip_prefix("qa::").unwrap_or(end))
                .collect();
            ends.join(" -> ")
        })
        .collect();
    edges.sort();
    edges
}

fn calls(tree: &str) -> Vec<String> {
    edges(tree, &RelationshipType::Calls)
}

fn references(tree: &str) -> Vec<String> {
    edges(tree, &RelationshipType::References)
}

/// A function is the one its name or its path tells, whatever other modules
/// declare: one of the file, one it imports under any name, or none of the
/// index.
#[test]
fn a_function_is_found_by_its_path() {
    let tree = "
=== src/lib.rs
pub mod a;
pub mod b;
pub mod app;
pub fn up() {}
=== src/a.rs
pub fn load() {}
pub fn only() {}
pub fn parse() {}
pub fn spawn() {}
=== src/b.rs
pub fn load() {}
=== src/app.rs
use crate::b::load as open;
use crate::b;
use tokio::spawn;
use super::*;
mod inner {
    pub fn deep() {}
}
fn renamed() { open(); }
fn through_module() { b::load(); }
fn through_keywords() { crate::a::load(); self::inner::deep(); super::up(); }
fn through_glob() { up(); }
fn in_macro() { assert!(b::load::<u8>()); }
fn outside() { spawn(); serde_json::only(); std::mem::only(); }
pub struct Parser;
impl Parser {
    pub fn parse(&self) { parse(); }
}
fn parse() {}
fn shadowed() {
    fn parse() {}
    parse();
}
";
    assert_eq!(
        calls(tree),
        [
            "app::Parser::parse -> app::parse",
            "app::in_macro -> b::load",
            "app::renamed -> b::load",
            "app::shadowed -> app::shadowed::parse",
            "app::through_glob -> up",
            "app::through_keywords -> a::load",
            "app::through_keywords -> app::inner::deep",
            "app::through_keywords -> up",
            "app::through_module -> b::load",
        ]
    );
}

/// A function of a type is that of the type the file means, which its methods
/// reach through `Self` too.
#[test]
fn a_function_of_a_type_is_that_of_the_type_meant() {
    let tree = "
=== src/lib.rs
pub mod a;
pub mod b;
pub mod app;
=== src/a.rs
pub struct Repo;
impl Repo {
    pub fn new() -> Self { Self::with(1) }
    fn with(n: u8) -> Self { Repo }
}
=== src/b.rs
pub struct Repo;
impl Repo {
    pub fn new() -> Self { Self::with(1) }
    fn with(n: u8) -> Self { Repo }
    pub const MAX: u32 = limit();
}
fn limit() -> u32 { 1 }
=== src/app.rs
use crate::b::Repo;
use std::collections::HashMap;
struct Map;
impl Map { fn new() {} }
fn typed() { Repo::new(); }
fn through_path() { crate::a::Repo::new(); }
fn outside() { HashMap::new(); Vec::<u8>::new(); }
fn in_macro() { assert!(Vec::<u8>::new()); }
";
    assert_eq!(
        calls(tree),
        [
            "a::Repo::new -> a::Repo::with",
            "app::through_path -> a::Repo::new",
            "app::typed -> b::Repo::new",
            "b::Repo::MAX -> b::limit",
            "b::Repo::new -> b::Repo::with",
        ]
    );
}

/// What a trait declares for its types, called on the trait, on a type or on
/// a type parameter.
#[test]
fn a_function_of_a_trait_is_found_from_a_type() {
    let tree = "
=== src/lib.rs
pub trait Shape {
    fn make() -> Self;
    fn name() -> String { label() }
}
fn label() -> String { String::new() }
pub struct Square;
impl Shape for Square { fn make() -> Self { Square } }
pub struct Circle;
impl Shape for Circle { fn make() -> Self { Circle } fn name() -> String { label() } }
impl Circle { fn make() {} }
pub trait Clear { fn clear(); }
impl Clear for Square { fn clear() {} }
fn of_trait() { <Square as Shape>::make(); }
fn of_default() { Square::name(); <Square as Shape>::name(); }
fn of_override() { Circle::name(); <Circle as Shape>::name(); }
fn of_only<T: Clear>() { T::clear(); Clear::clear(); }
fn of_several<T: Shape>() { T::make(); }
#[cfg(test)]
mod tests {
    struct Fake;
    impl super::Clear for Fake { fn clear() {} }
    fn of_test<T: super::Clear>() { T::clear(); }
}
fn of_bound<T: Shape>() { T::name(); }
fn of_associated<T: Load>() { T::Item::name(); }
";
    assert_eq!(
        calls(tree),
        [
            "Circle::name -> label",
            "Shape::name -> label",
            "of_bound -> Shape::name",
            "of_default -> Shape::name",
            "of_only -> Square::clear",
            "of_override -> Circle::name",
            "of_trait -> Square::make",
        ]
    );
}

/// A method is that of the type of its receiver, through what a value of it
/// is used as: the type behind an alias or a `Deref`, the supertraits of a
/// trait.
#[test]
fn a_method_is_that_of_the_type_of_its_receiver() {
    let tree = "
=== src/lib.rs
pub mod other;
use std::ops::Deref;
use std::sync::Arc;
pub trait Base { fn open(&self) {} }
pub trait Store: Base { fn save(&self); }
pub struct Tape;
impl Tape {
    pub fn wind(&self) { self.check(); }
    fn check(&self) {}
}
impl Store for Tape { fn save(&self) {} }
impl Base for Tape {}
pub struct Reel { tape: Tape }
impl Deref for Reel {
    type Target = Tape;
    fn deref(&self) -> &Tape { &self.tape }
}
pub type Shared = Arc<Tape>;
pub struct Cell<T>(T);
impl<T> Deref for Cell<T> {
    type Target = T;
    fn deref(&self) -> &T { &self.0 }
}
fn own(tape: &Tape) { tape.wind(); }
fn alias(tape: Shared) { tape.wind(); }
fn deref(reel: Reel) { reel.wind(); }
fn deref_of_any(cell: Cell<Tape>) { cell.wind(); }
fn supertrait(store: &dyn Store) { store.open(); store.save(); }
fn bounds<S: Store + Clone>(store: S) { store.open(); store.clone(); }
fn defaults(tape: Tape) { tape.open(); }
fn outside(text: &str, list: Vec<Tape>) { text.wind(); list.save(); }
fn wrapped(tape: Option<Tape>) { tape.wind(); }
=== src/other.rs
pub struct Film;
impl Film { pub fn wind(&self) {} pub fn check(&self) {} pub fn clone(&self) {} }
";
    assert_eq!(
        calls(tree),
        [
            "Tape::wind -> Tape::check",
            "alias -> Tape::wind",
            "bounds -> Base::open",
            "defaults -> Base::open",
            "deref -> Tape::wind",
            "deref_of_any -> Tape::wind",
            "own -> Tape::wind",
            "supertrait -> Base::open",
            "supertrait -> Tape::save",
        ]
    );
}

/// `impl Deref for Cell<T>` leads to a type nothing tells: a method declared
/// once is taken for that of it.
#[test]
fn a_type_with_an_unknown_target_keeps_the_name_lookup() {
    let tree = "
=== src/lib.rs
pub struct Cell<T>(T);
impl<T> std::ops::Deref for Cell<T> { type Target = T; }
pub struct Tape;
impl Tape { pub fn wind(&self) {} pub fn len(&self) {} }
fn run(cell: Cell<Tape>) { cell.wind(); cell.len(); }
";
    assert_eq!(calls(tree), ["run -> Tape::wind"]);
}

/// A trait gives its methods where it is in scope, by any name.
#[test]
fn a_trait_gives_its_methods_where_it_is_in_scope() {
    let tree = "
=== src/lib.rs
pub mod ext;
pub mod named;
pub mod unnamed;
pub mod globbed;
pub mod without;
pub struct Disk;
=== src/ext.rs
pub trait Shout { fn shout(&self); fn twice(&self) {} }
impl Shout for str { fn shout(&self) {} }
impl Shout for crate::Disk { fn shout(&self) {} }
=== src/named.rs
use crate::ext::Shout as Loud;
fn run(text: &str) { text.shout(); text.twice(); }
fn owned(text: String) { text.shout(); }
fn on_type(disk: &crate::Disk) { disk.shout(); }
=== src/unnamed.rs
use crate::ext::Shout as _;
fn run(text: &str) { text.shout(); }
=== src/globbed.rs
use crate::ext::*;
fn run(text: &str) { text.shout(); }
=== src/without.rs
fn run(text: &str, list: Vec<u8>) { text.shout(); list.shout(); }
";
    assert_eq!(
        calls(tree),
        [
            "globbed::run -> ext::str::shout",
            "named::on_type -> Disk::shout",
            "named::owned -> ext::str::shout",
            "named::run -> ext::Shout::twice",
            "named::run -> ext::str::shout",
            "unnamed::run -> ext::str::shout",
        ]
    );
}

/// The tests of a crate and the files their modules are.
#[test]
fn a_test_calls_the_modules_it_declares() {
    let tree = "
=== src/lib.rs
pub fn setup() {}
pub fn serve() {}
=== tests/api.rs
mod common;
mod one { pub fn line() { super::common::setup(); } }
use qa::serve;
fn starts() { common::setup(); serve(); one::line(); helper(); }
fn helper() { common::deep::dig(); }
=== tests/common/mod.rs
pub mod deep;
pub fn setup() { crate::common::deep::dig(); deep::dig(); }
=== tests/common/deep.rs
pub fn dig() { super::setup(); }
";
    assert_eq!(
        calls(tree),
        [
            "__fixture::tests::api::helper -> __fixture::tests::common::deep::dig",
            "__fixture::tests::api::one::line -> __fixture::tests::common::setup",
            "__fixture::tests::api::starts -> __fixture::tests::api::helper",
            "__fixture::tests::api::starts -> __fixture::tests::api::one::line",
            "__fixture::tests::api::starts -> __fixture::tests::common::setup",
            "__fixture::tests::api::starts -> serve",
            "__fixture::tests::common::deep::dig -> __fixture::tests::common::setup",
            "__fixture::tests::common::setup -> __fixture::tests::common::deep::dig",
        ]
    );
}

/// What a `pub use`, a renamed library and a `#[path]` lead to.
#[test]
fn a_path_is_followed_to_what_it_names() {
    let tree = "
=== src/lib.rs
pub mod a;
pub mod b;
pub mod prelude;
pub mod app;
#[path = \"unix/mod.rs\"]
mod sys;
=== src/a.rs
pub struct Config;
impl Config { pub fn load() {} pub fn check(&self) {} }
pub fn start() {}
=== src/b.rs
pub struct Config;
impl Config { pub fn load() {} pub fn check(&self) {} }
pub fn start() {}
=== src/prelude.rs
pub use crate::b::{Config, start};
pub use crate::a as first;
=== src/unix/mod.rs
pub fn open() {}
fn own() { super::app::run(); }
=== src/other/mod.rs
pub fn open() {}
=== src/app.rs
use crate::prelude::*;
use crate::prelude::first;
pub fn run() { start(); first::start(); crate::sys::open(); }
fn typed(config: &Config) { config.check(); Config::load(); first::Config::load(); }
";
    let files = calls(tree);
    assert_eq!(
        files,
        [
            "app::run -> a::start",
            "app::run -> b::start",
            "app::run -> unix::open",
            "app::typed -> a::Config::load",
            "app::typed -> b::Config::check",
            "app::typed -> b::Config::load",
            "unix::own -> app::run",
        ]
    );
    let found = references(tree);
    assert!(found.contains(&"app::typed -> b::Config".to_string()));
    assert!(found.contains(&"app::typed -> a::Config".to_string()));
}

/// A macro is no function, and one of another crate is the one it exports.
#[test]
fn a_macro_is_invoked_by_its_path() {
    let tree = "
=== src/lib.rs
#[macro_use]
mod macros;
pub mod app;
pub struct Writer;
impl Writer { pub fn write(&self) {} pub fn vec(&self) {} }
pub fn note() {}
=== src/macros.rs
macro_rules! check { () => {} }
#[macro_export]
macro_rules! shown { () => {} }
=== src/app.rs
macro_rules! local { () => {} }
mod below { fn run() { local!(); } }
fn run() { check!(); local!(); shown!(); crate::shown!(); }
fn outside() { write!(1); vec![1]; note!(); log::check!(); }
=== log/Cargo.toml
[package]
name = \"qa-log\"
version = \"0.1.0\"
=== log/src/lib.rs
#[macro_export]
macro_rules! info { () => { $crate::print!() } }
#[macro_export]
macro_rules! print { () => {} }
macro_rules! hidden { () => {} }
=== src/user.rs
use qa_log::info as say;
fn run() { say!(); qa_log::info!(); }
fn brought() { info!(); hidden!(); }
";
    assert_eq!(
        edges(tree, &RelationshipType::MacroCalls),
        [
            "app::below::run -> app::local",
            "app::run -> app::local",
            "app::run -> macros::check",
            "app::run -> macros::shown",
            "user::brought -> qa_log::info",
            "user::run -> qa_log::info",
        ]
    );
}

/// A type is the one its name or its path tells; the prelude's is none of the
/// crate, even with one of its name at the root.
#[test]
fn a_type_is_found_by_its_path() {
    let tree = "
=== src/lib.rs
pub mod model;
pub mod old;
pub mod app;
pub type Result<T> = std::result::Result<T, u8>;
pub struct Error;
=== src/model.rs
pub struct Disk;
pub enum Kind { Open, Closed }
=== src/old.rs
pub struct Disk;
pub struct Only;
=== src/app.rs
use crate::model::{Disk, Kind};
use std::fmt::{self, Error};
fn told(disk: Disk) -> Kind { run(Kind::Open) }
fn through_path(disk: crate::old::Disk) {}
fn prelude() -> Result<u8> { Ok(1) }
fn outside(error: Error, other: fmt::Error) {}
fn untold(only: Only) {}
fn variants() { use Kind::*; run(Open); }
struct Held<Disk>(Disk);
";
    assert_eq!(
        references(tree),
        [
            "<module> -> model::Disk",
            "<module> -> model::Kind",
            "app::through_path -> old::Disk",
            "app::told -> model::Disk",
            "app::told -> model::Kind",
            "app::untold -> old::Only",
        ]
    );
}

/// A value of a type nothing tells is often named after it: of several types
/// of that name, none is chosen.
#[test]
fn a_value_is_taken_for_what_it_is_named_after() {
    let tree = "
=== src/lib.rs
pub mod a;
pub mod b;
pub struct PriceRules;
impl PriceRules { pub fn apply(&self) {} pub fn len(&self) {} }
pub struct Draft;
impl Draft { pub fn apply(&self) {} }
pub struct Cart;
impl Cart {
    fn field(&self) { self.price_rules.apply(); self.price_rules().len(); }
    fn homonyms(&self) { self.repo.save(); }
}
=== src/a.rs
pub struct Repo;
impl Repo { pub fn save(&self) {} }
=== src/b.rs
pub struct Repo;
impl Repo { pub fn save(&self) {} }
";
    assert_eq!(
        calls(tree),
        [
            "Cart::field -> PriceRules::apply",
            "Cart::field -> PriceRules::len",
        ]
    );
}

/// A method declared once is taken for that of a value nothing tells the type
/// of, but for the names std types have methods of.
#[test]
fn a_method_declared_once_is_that_of_an_unknown_value() {
    let tree = "
=== src/lib.rs
pub mod list;
pub struct Pool;
impl Pool {
    pub fn seal(&self) { self.inner.seal(); }
    pub fn collect(&self) {}
    pub fn open(path: &str) -> Self { Pool }
    pub fn settle(&self) {}
    pub fn summary(&self) {}
    fn copy(&self) -> Self { self.clone() }
}
pub struct Ring;
impl Ring { pub fn drive(&self) {} pub fn clone(&self) {} }
pub fn drive(path: &str) {}
=== src/app.rs
fn by_name() { let x = make(); x.seal(); x.drive(); x.summary(); }
fn std_name() { let x = make(); x.collect(); }
fn without_self() { let x = make(); x.open(); }
fn hidden() { let x = make(); x.settle(); }
fn chain() { items.iter().seal(); }
fn bare() { seal(); list(); }
fn of_test() { let x = make(); x.fake_only(); x.fixed_only(); }
#[cfg(test)]
mod tests {
    struct Fake;
    impl Fake { fn fake_only(&self) {} fn seal(&self) {} }
    fn checks() { let x = make(); x.fake_only(); x.drive(); }
}
=== tests/it.rs
struct Fixed;
impl Fixed { fn fixed_only(&self) {} fn drive(&self) {} }
fn checks() { let x = make(); x.fixed_only(); x.summary(); }
=== src/list.rs
pub struct List;
impl List { fn settle(&self) {} }
fn summary() {}
fn below() { let x = make(); x.settle(); }
";
    assert_eq!(
        calls(tree),
        [
            "__fixture::tests::it::checks -> Pool::summary",
            "__fixture::tests::it::checks -> __fixture::tests::it::Fixed::fixed_only",
            // What only a test declares is no other choice for a library.
            "app::by_name -> Pool::seal",
            "app::by_name -> Pool::summary",
            "app::by_name -> Ring::drive",
            "app::tests::checks -> Ring::drive",
            "app::tests::checks -> app::tests::Fake::fake_only",
            "list::below -> list::List::settle",
        ]
    );
}

/// A crate may give the names of another one as its own.
#[test]
fn a_crate_gives_what_another_one_declares() {
    let tree = "
=== base/Cargo.toml
[package]
name = \"qa-base\"
=== base/src/lib.rs
pub mod util;
pub struct Disk;
impl Disk { pub fn load(&self) {} }
=== base/src/util.rs
pub fn helper() {}
=== facade/Cargo.toml
[package]
name = \"qa-facade\"
=== facade/src/lib.rs
pub use qa_base::util::helper;
pub use qa_base::*;
=== src/lib.rs
use qa_facade::{Disk, helper};
fn run(disk: &Disk) { helper(); qa_facade::util::helper(); disk.load(); }
";
    assert_eq!(
        calls(tree),
        ["run -> qa_base::Disk::load", "run -> qa_base::util::helper"]
    );
}

/// `[lib] name = \"…\"` is what the paths to a library start with.
#[test]
fn a_library_is_called_as_its_manifest_says() {
    let tree = "
=== core/Cargo.toml
[package]
name = \"qa-core-package\"
version = \"0.1.0\"
[lib]
name = \"qa_core\"
=== core/src/lib.rs
pub mod util;
=== core/src/util.rs
pub fn helper() {}
=== src/lib.rs
fn run() { qa_core::util::helper(); }
";
    assert_eq!(calls(tree), ["run -> qa_core::util::helper"]);
}

/// The calls of the crate `qa` with `files`.
fn calls_of(files: &[(&str, &str)]) -> Vec<String> {
    edges_of_repo(&[&[MANIFEST], files].concat(), &RelationshipType::Calls)
}

/// The calls `src/app.rs` makes, `src/lib.rs` declaring what it calls.
fn calls_of_app(lib: &str, app: &str) -> Vec<String> {
    calls_of(&[("src/lib.rs", lib), ("src/app.rs", app)])
}

/// Issue #206: a chain is of the type of its last call, a constructor's
/// of the type it is called on.
#[test]
fn a_receiver_is_typed_by_what_it_is() {
    let types = "pub mod app;\npub struct Settings;\nimpl Settings {\n    \
                 pub fn from_env() -> Self { Settings }\n    \
                 pub fn new_builder() -> Builder { Builder }\n}\n\
                 pub struct Client;\nimpl Client {\n    pub fn send_all(&self) {}\n}\n\
                 pub struct Builder;\nimpl Builder {\n    pub fn retries(&self) {}\n}\n";
    for (body, expected) in [
        (
            "Settings::from_env().client().send_all();",
            "run -> qa::Client::send_all",
        ),
        (
            "let b = Settings::new_builder(); b.retries();",
            "run -> qa::Builder::retries",
        ),
        (
            "info!(retries = b.retries(), \"x\");",
            "run -> qa::Builder::retries",
        ),
    ] {
        let app = format!("use crate::Settings;\npub fn run() {{\n    {body}\n}}\n");
        let calls = calls_of_app(types, &app);
        assert!(calls.contains(&expected.to_string()), "{body}: {calls:?}");
    }
}

/// A free function or a private one never makes a std method the only one
/// of its name.
#[test]
fn a_function_leaves_a_std_name_ambiguous() {
    let calls = calls_of(&[
        (
            "src/lib.rs",
            "mod app;\nmod list;\npub struct Pool;\nimpl Pool {\n    \
             pub fn collect(self) {}\n    pub fn settle(self) {}\n}\n",
        ),
        ("src/list.rs", "fn collect() {}\nfn settle() {}\n"),
        (
            "src/app.rs",
            "pub fn run(v: &[u8]) {\n    let it = v.iter();\n    it.collect();\n}\n\
             pub fn other() {\n    let it = make();\n    it.settle();\n}\n",
        ),
    ]);
    assert_eq!(calls, ["other -> qa::Pool::settle"]);
}

/// The metavariable of a macro is a receiver of an unknown type.
#[test]
fn a_macro_calls_methods_on_its_variables() {
    let lib = "pub mod app;\npub struct Log;\nimpl Log {\n    pub fn emit(&self) {}\n}\n";
    let app = "macro_rules! log {\n    ($log:expr) => { $log.emit() };\n}\n";
    assert_eq!(calls_of_app(lib, app), ["log -> qa::Log::emit"]);
}

/// What a trait gives a type, and what it does not.
#[test]
fn a_trait_implemented_for_a_pointer_or_a_reference() {
    let arc = "use std::sync::Arc;\npub mod app;\npub struct State;\n\
               pub trait Service {\n    fn run(&self);\n}\n\
               impl Service for Arc<State> {\n    fn run(&self) {}\n}\n";
    let app = "use crate::{Service, State};\nuse std::sync::Arc;\n\
               pub fn start(s: Arc<State>) { s.run(); }\n\
               pub fn lent(s: &State) { s.run(); }\n";
    assert_eq!(calls_of_app(arc, app), ["start -> qa::Arc::run"]);

    let sink = "pub mod app;\npub struct Sink;\npub trait Put {\n    fn put(&self);\n}\n\
                impl Put for &Sink {\n    fn put(&self) {}\n}\n";
    let app = "use crate::{Put, Sink};\npub fn sink(s: &Sink) { s.put(); }\n\
               pub fn bytes(v: Vec<u8>) { v.put(); }\n";
    let calls = calls_of_app(sink, app);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("sink -> "), "{calls:?}");

    // `clone` is of `Clone`, no supertrait of `Store`.
    let bounds = "pub mod app;\npub trait Base {\n    fn open(&self) {}\n}\n\
                  pub trait Store: Base {}\npub struct Tape;\n\
                  impl Clone for Tape {\n    fn clone(&self) -> Self { Tape }\n}\n";
    let app = "use crate::{Base, Store};\n\
               pub fn dup<S: Store + Clone>(s: &S) {\n    s.clone();\n    s.open();\n}\n";
    assert_eq!(calls_of_app(bounds, app), ["dup -> qa::Base::open"]);
}

/// Issue #205: declaring a C function opens it, not its homonyms.
#[test]
fn a_foreign_name_opens_no_homonym() {
    let lib = "pub mod door;\nunsafe extern \"C\" {\n    fn reset();\n    fn close();\n}\n\
               pub fn rust_reset() { unsafe { reset() } }\n\
               pub fn rust_close(f: Handle) { f.close(); }\n";
    let door = "pub struct Door;\nimpl Door {\n    fn close(&self) {}\n}\n";
    let caller = "void b_run(void) {\n    reset();\n}\n";
    let with = |storage: &str| {
        let a = format!("{storage}void reset(void) {{}}\nvoid a_run(void) {{\n    reset();\n}}\n");
        calls_of(&[
            ("src/lib.rs", lib),
            ("src/door.rs", door),
            ("c/a.c", &a),
            ("c/b.c", caller),
        ])
    };
    assert_eq!(with("static "), ["a_run -> reset"]);
    assert_eq!(
        with(""),
        ["a_run -> reset", "b_run -> reset", "rust_reset -> reset"]
    );
}

/// The functions Rust exports, by the name each language calls them by.
#[test]
fn other_languages_call_what_rust_exports() {
    let lib = "#[unsafe(export_name = \"rs_sym\")]\nextern \"C\" fn renamed() {}\n\
               #[pyfunction]\nfn fast_sum() {}\npub fn hidden() {}\n\
               #[wasm_bindgen]\npub fn draw() {}\n";
    let calls = calls_of(&[
        ("src/lib.rs", lib),
        (
            "c/a.c",
            "void c_run(void) {\n    rs_sym();\n    fast_sum();\n}\n",
        ),
        (
            "py/a.py",
            "def py_run():\n    fast_sum()\n    hidden()\n    draw()\n",
        ),
    ]);
    assert_eq!(calls, ["c_run -> qa::renamed", "py_run -> qa::fast_sum"]);
}

/// `#[path = "imp/mod.rs"]` compiles that file, no other `mod.rs`.
#[test]
fn a_path_attribute_names_one_file() {
    let calls = calls_of(&[
        (
            "src/lib.rs",
            "#[path = \"imp/mod.rs\"]\nmod sys;\nmod other;\nfn settle() {}\n",
        ),
        ("src/imp/mod.rs", "pub fn sys_run() { warm(); }\n"),
        (
            "src/other/mod.rs",
            "fn warm() {}\npub fn own() { warm(); }\n",
        ),
        ("shared/x.rs", "fn unused() {}\n"),
    ]);
    assert_eq!(calls, ["own -> qa::other::warm"]);
    let calls = calls_of(&[
        (
            "src/deep/mod.rs",
            "#[path = \"../../gen/x.rs\"]\nmod x;\nfn settle() {}\n",
        ),
        ("gen/x.rs", "pub fn x_run() { settle(); }\n"),
        ("other/x.rs", "pub fn y_run() { settle(); }\n"),
    ]);
    assert_eq!(calls, ["x_run -> qa::deep::settle"]);
}

/// Issue #219: a type reference follows `pub use` as a trait does.
#[test]
fn a_type_reference_follows_a_reexport() {
    let files = [
        MANIFEST,
        (
            "src/lib.rs",
            "pub mod a;\npub mod app;\npub mod b;\npub mod prelude;\n",
        ),
        ("src/a.rs", "pub struct Config;\n"),
        ("src/b.rs", "pub struct Config;\n"),
        ("src/prelude.rs", "pub use crate::b::Config;\n"),
        (
            "src/app.rs",
            "use crate::prelude::Config;\npub fn run(_: &Config) {}\n",
        ),
    ];
    let references = edges_of_repo(&files, &RelationshipType::References);
    let expected = "run -> qa::b::Config".to_string();
    assert!(references.contains(&expected), "{references:?}");
    assert!(
        !references
            .iter()
            .any(|edge| edge.starts_with("run") && edge.ends_with("a::Config")),
        "{references:?}"
    );
}

/// Issue #238: a value has the type the functions and the fields of its file
/// write, which may be of a crate outside the index.
#[test]
fn a_method_is_that_of_what_a_function_of_the_file_returns() {
    let tree = "
=== src/lib.rs
pub mod token;
use token::Token;
pub fn walk() { for node in tree() { node.kind(); } }
fn tree() -> Vec<tree_sitter::Node<'static>> { Vec::new() }
pub fn read() { for token in tokens() { token.kind(); } }
fn tokens() -> Vec<Token> { Vec::new() }
pub struct Line { tokens: Vec<Token>, node: tree_sitter::Node<'static> }
impl Line {
    fn first(&self) { self.tokens[0].kind(); }
    fn all(&self) { self.tokens.iter().any(|it| it.kind()); }
    fn own(&self) { self.node.kind(); }
}
=== src/token.rs
pub struct Token;
impl Token { pub fn kind(&self) {} }
";
    assert_eq!(
        calls(tree),
        [
            "Line::all -> token::Token::kind",
            "Line::first -> token::Token::kind",
            "read -> token::Token::kind",
            "read -> tokens",
            "walk -> tree",
        ]
    );
}

/// Issue #304: a name a pattern binds hides the parameter in the condition
/// and the block it is seen from, not in the `else`.
#[test]
fn a_pattern_hides_a_parameter_where_it_is_seen() {
    let tree = "
=== src/lib.rs
pub struct Pcm;
impl Pcm { pub fn size(&self) -> usize { 1 } }
pub struct Ring;
impl Ring { pub fn size(&self) -> usize { 2 } }
fn in_then(p: &Pcm, other: Option<Ring>) -> usize { if let Some(p) = other { p.size() } else { 0 } }
fn in_else(p: &Pcm, other: Option<Ring>) -> usize { if let Some(p) = other { 0 } else { p.size() } }
fn in_else_if(p: &Pcm, other: Option<Ring>) -> usize {
    if let Some(p) = other { 0 } else if p.size() > 1 { 1 } else { 2 }
}
";
    assert_eq!(
        calls(tree),
        [
            "in_else -> Pcm::size",
            "in_else_if -> Pcm::size",
            "in_then -> Ring::size",
        ]
    );
}

/// Issue #302: what is named with a keyword is found by the paths writing it
/// `r#type`, whatever other modules declare.
#[test]
fn a_raw_identifier_leads_to_what_it_names() {
    let tree = "
=== src/lib.rs
pub mod r#type;
pub mod plain;
pub mod prelude;
pub mod app;
=== src/type.rs
pub fn parse() {}
pub fn r#match() {}
pub fn r#mod() {}
pub struct Kind;
impl Kind { pub fn fetch(&self) {} pub fn r#try(&self) {} }
=== src/plain.rs
pub fn parse() {}
pub fn r#match() {}
pub fn r#mod() {}
pub struct Kind;
impl Kind { pub fn fetch(&self) {} pub fn r#try(&self) {} }
=== src/prelude.rs
pub use crate::r#type::Kind as r#Final;
=== src/app.rs
use crate::prelude::Final;
use crate::r#type::{self, r#match as matches, r#mod};
pub mod r#fn { pub fn parse() {} }
fn control() { crate::plain::parse(); crate::plain::r#match(); }
fn through_crate() { crate::r#type::parse(); }
fn through_use() { r#type::parse(); }
fn renamed() { matches(); r#mod(); }
fn inline() { r#fn::parse(); }
fn in_macro(r#in: &r#type::Kind) { println!(\"{:?}\", (crate::r#type::parse(), r#in.fetch())); }
fn typed(kind: &crate::r#type::Kind, r#final: Final) { kind.fetch(); r#final.r#try(); }
";
    assert_eq!(
        calls(tree),
        [
            "app::control -> plain::match",
            "app::control -> plain::parse",
            "app::in_macro -> type::Kind::fetch",
            "app::in_macro -> type::parse",
            "app::inline -> app::fn::parse",
            "app::renamed -> type::match",
            "app::renamed -> type::mod",
            "app::through_crate -> type::parse",
            "app::through_use -> type::parse",
            "app::typed -> type::Kind::fetch",
            "app::typed -> type::Kind::try",
        ]
    );
}
