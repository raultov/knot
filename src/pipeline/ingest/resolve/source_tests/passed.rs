//! The functions handed over as values (issue #237).

use super::super::test_utils::edges_of_tree;
use crate::models::RelationshipType;

/// The references to functions the functions of `tree` make.
fn references(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::References)
}

/// A variable or a parameter of that name is no function, nor is a constant.
#[test]
fn a_c_function_is_handed_over() {
    let tree = "
=== a.h
struct ops { void (*open)(void); void (*close)(void); };
void handle(void);
void reg(void (*f)(void));
#define LIMIT 10
=== a.c
#include \"a.h\"
void reg(void (*f)(void)) {}
void handle(void) {}
static void my_open(void) {}
static int total;
static struct ops table = { .open = my_open, handle };
void init(struct ops *o) { reg(handle); reg(&handle); o->open = my_open; }
void chosen(int c) { void (*f)(void) = c ? handle : 0; reg((void (*)(void))my_open); f(); }
void not_passed(void (*handle)(void)) { reg(handle); reg(total); reg(LIMIT); }
void called(void) { handle(); if (handle) {} }
=== b.c
int total(void) { return 0; }
";
    assert_eq!(
        references(tree)
            .into_iter()
            .filter(|edge| !edge.ends_with("ops"))
            .collect::<Vec<_>>(),
        [
            "<module> -> handle",
            "<module> -> my_open",
            "chosen -> handle",
            "chosen -> my_open",
            "init -> handle",
            "init -> my_open"
        ]
    );
}

#[test]
fn a_cpp_member_is_handed_over_by_its_path() {
    let tree = "
=== a.cpp
namespace eng { void tick() {} }
struct Motor { void start() {} static void stop() {} int size; void own(); };
struct Other { int size() { return 0; } };
template <class F> void reg(F f) {}
void init() { reg(&Motor::start); reg(Motor::stop); reg(eng::tick); }
void Motor::own() { reg(size); }
void unknown() { reg(size); reg(start); }
";
    assert_eq!(
        references(tree),
        [
            "init -> Motor",
            "init -> Motor::start",
            "init -> Motor::stop",
            "init -> eng::tick"
        ]
    );
}

#[test]
fn a_python_function_is_handed_over() {
    let tree = "
=== app.py
from jobs import run, Job
LIMIT = 3
def reg(f, g=None):
    pass
def handle():
    pass
class Page:
    def init(self, job):
        reg(handle)
        reg(run)
        reg(self.done)
        reg(LIMIT)
        table = {'a': handle, 'b': [run]}
        return handle
    def done(self):
        pass
    def not_passed(self, handle):
        run = handle
        reg(handle)
        reg(run)
def called():
    handle()
def loud(f=handle):
    cb = handle if f else run
=== jobs.py
def run():
    pass
class Job:
    pass
";
    assert_eq!(
        references(tree),
        [
            "<module> -> Job",
            "Page.init -> Page.done",
            "Page.init -> handle",
            "Page.init -> run",
            "loud -> handle",
            "loud -> run"
        ]
    );
}

#[test]
fn a_kotlin_function_is_referred_to() {
    let tree = "
=== qa/Page.kt
package qa
class Repo { fun save() {}  val name = 1 }
class Page(val repo: Repo) {
    fun reg(f: () -> Unit) {}
    fun init() { reg(::handle); reg(::own); reg(this::own); reg(repo::save) }
    fun byType(all: List<Repo>) { all.forEach(Repo::save); all.map(Repo::name); reg(Repo::class) }
    fun own() {}
}
fun handle() {}
val table = listOf(::handle)
=== qa/Other.kt
package qa.other
class Other { fun save() {} fun own() {} }
fun handle() {}
";
    let functions = references(tree).into_iter();
    let functions = functions.filter(|edge| !edge.ends_with("Repo"));
    assert_eq!(
        functions.collect::<Vec<_>>(),
        [
            "qa.Page.byType -> qa.Repo.save",
            "qa.Page.init -> qa.Page.own",
            "qa.Page.init -> qa.Repo.save",
            "qa.Page.init -> qa.handle",
            "qa.table -> qa.handle"
        ]
    );
}

#[test]
fn a_csharp_method_is_handed_over() {
    let tree = "
=== Page.cs
namespace Qa;
class Bus { public event System.Action Done; public void Register(string n, System.Action a) {} public int Total; }
class Base { protected void Inherited() {} }
class Page : Base {
    System.Action field = Fixed;
    void Init(Bus bus) { bus.Done += OnDone; bus.Register(\"a\", Handle); bus.Done -= this.OnDone; }
    void More(Bus bus) { bus.Register(\"b\", Inherited); var x = Tools.Run; bus.Register(\"c\", bus.Total); }
    void NotPassed(Bus bus, System.Action Handle) { bus.Register(\"a\", Handle); }
    static void Fixed() {}
    void OnDone() {}
    void Handle() {}
    System.Action Arrow => Handle;
}
static class Tools { public static void Run() {} }
class Other { void Handle() {} int Total() { return 0; } }
";
    let functions = references(tree).into_iter();
    let functions =
        functions.filter(|edge| !edge.ends_with("Bus") && !edge.starts_with("Qa.Page ->"));
    assert_eq!(
        functions.collect::<Vec<_>>(),
        [
            "Qa.Page.Arrow -> Qa.Page.Handle",
            "Qa.Page.Init -> Qa.Page.Handle",
            "Qa.Page.Init -> Qa.Page.OnDone",
            "Qa.Page.More -> Qa.Base.Inherited",
            "Qa.Page.More -> Qa.Tools",
            "Qa.Page.More -> Qa.Tools.Run",
            "Qa.Page.field -> Qa.Page.Fixed"
        ]
    );
}

#[test]
fn a_rust_function_is_handed_over() {
    let tree = "
=== src/lib.rs
pub mod util;
use util::parse;
const LIMIT: u8 = 1;
struct Job { run: fn() }
impl Job {
    fn of(text: &str) -> Job { Job { run: handle } }
    fn all(text: &str) { text.lines().map(Self::of); text.lines().map(Job::of).map(util::parse); }
}
fn reg(f: fn()) {}
fn handle() {}
fn init() { reg(handle); reg(parse); let f = handle; reg(LIMIT); reg(f); }
fn table() { let all = [handle as fn(), parse]; }
fn not_passed(handle: fn()) { reg(handle); for parse in x { reg(parse); } }
fn called() { handle(); }
=== src/util.rs
pub fn parse() {}
";
    let functions = references(tree).into_iter();
    let functions = functions.filter(|edge| !edge.ends_with("Job"));
    assert_eq!(
        functions.collect::<Vec<_>>(),
        [
            "<module> -> __loose::src::util::parse",
            "__loose::src::Job::all -> __loose::src::Job::of",
            "__loose::src::Job::all -> __loose::src::util::parse",
            "__loose::src::Job::of -> __loose::src::handle",
            "__loose::src::init -> __loose::src::handle",
            "__loose::src::init -> __loose::src::util::parse",
            "__loose::src::table -> __loose::src::handle",
            "__loose::src::table -> __loose::src::util::parse"
        ]
    );
}
