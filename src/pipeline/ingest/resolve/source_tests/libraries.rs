//! What the code of a repository uses of those it depends on, each of them
//! indexed apart.

use super::super::test_utils::edges_to_libraries;
use crate::models::RelationshipType;

const GAUGES: &str = "
=== Cargo.toml
[package]
name = \"qa-probe\"
version = \"0.1.0\"
=== src/lib.rs
pub struct Gauge;
impl Gauge {
    pub fn named() -> Gauge { Gauge }
    pub async fn try_start() -> Result<Self, ()> { Ok(Self) }
    pub fn ping(&self) {}
    pub fn level(&self) {}
}
pub struct Tank;
impl Tank {
    pub fn filled() -> Tank { Tank }
    pub fn level(&self) {}
}
pub fn open() -> Gauge { Gauge }
";

/// The calls of `method` that `files`, those of the crate `qa_app`, make to
/// `libraries`, each end written from the root of its crate.
fn calls_of(method: &str, files: &str, libraries: &[&str]) -> Vec<String> {
    let manifest = "[package]\nname = \"qa-app\"\nversion = \"0.1.0\"\n";
    let tree = format!("\n=== Cargo.toml\n{manifest}{files}");
    let calls = edges_to_libraries(&tree, libraries, &RelationshipType::Calls).into_iter();
    let calls = calls.filter(|call| call.ends_with(&format!("::{method}")));
    let short = |call: String| call.replace("qa_app::", "").replace("qa_probe::", "");
    calls.map(short).collect()
}

/// Issue #320: the type that a function of another file gives a value is not
/// told by the file, and the only method of a name is often that of a library.
#[test]
fn a_value_has_the_only_method_of_its_name_in_a_library() {
    let app = "
=== src/helpers.rs
pub fn helper() -> qa_probe::Gauge { qa_probe::Gauge::named() }
=== src/lib.rs
pub mod helpers;
use qa_probe::{Gauge, Tank};
fn local() -> Gauge { Gauge::named() }
pub fn a_typed(m: &Gauge) { m.ping(); }
pub fn b_of_this_file() { let m = local(); m.ping(); }
pub fn c_of_the_type() { let m = Gauge::named(); m.ping(); }
pub async fn d_awaited() { let m = Gauge::try_start().await.unwrap(); m.ping(); }
pub fn e_of_the_library() { let m = qa_probe::open(); m.ping(); }
pub fn f_of_another_file() { let m = helpers::helper(); m.ping(); }
pub fn gauge_level() { let m = Gauge::named(); m.level(); }
pub fn tank_level() { let m = Tank::filled(); m.level(); }
";
    assert_eq!(
        calls_of("ping", app, &[GAUGES]),
        [
            "a_typed -> Gauge::ping",
            "b_of_this_file -> Gauge::ping",
            "c_of_the_type -> Gauge::ping",
            "d_awaited -> Gauge::ping",
            "e_of_the_library -> Gauge::ping",
            "f_of_another_file -> Gauge::ping",
        ]
    );
    // Two types have one: the name alone does not tell which.
    assert_eq!(calls_of("level", app, &[GAUGES]), [""; 0]);
}

/// A function without `self` is never called on a value, whichever repository
/// declares it.
#[test]
fn a_value_is_not_called_with_an_associated_function() {
    let app = "
=== src/lib.rs
mod given;
fn of_a_value() { let m = given::value(); m.filled(); }
fn of_the_type() { qa_probe::Tank::filled(); }
";
    let with_its_own = format!("{app}pub struct Own;\nimpl Own {{ pub fn filled() {{}} }}\n");
    for app in [app, &with_its_own] {
        assert_eq!(
            calls_of("filled", app, &[GAUGES]),
            ["of_the_type -> Tank::filled"]
        );
    }
}

/// The name of a method tells its type when a single one has it, whichever of
/// the repositories declares the others.
#[test]
fn a_method_that_two_repositories_declare_is_not_guessed() {
    let meters = GAUGES
        .replace("qa-probe", "qa-meter")
        .replace("Gauge", "Meter");
    let app = "
=== src/lib.rs
mod given;
fn guess() { let m = given::value(); m.ping(); }
";
    let with_its_own = format!("{app}pub struct Own;\nimpl Own {{ pub fn ping(&self) {{}} }}\n");
    for (app, libraries, expected) in [
        (app, &[GAUGES][..], &["guess -> Gauge::ping"][..]),
        (app, &[GAUGES, &meters], &[]),
        (&with_its_own, &[GAUGES], &[]),
    ] {
        assert_eq!(calls_of("ping", app, libraries), expected, "{app}");
    }
}
