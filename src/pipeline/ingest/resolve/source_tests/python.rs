//! What Python alone writes: decorators, context managers, `Self`, and imports
//! in functions.

use super::super::test_utils::located_edges_of_tree;
use crate::models::RelationshipType;

/// What calls `target`, the end of a file and an FQN, in `tree`.
fn callers_of(tree: &str, target: &str) -> Vec<String> {
    let calls = located_edges_of_tree(tree, &RelationshipType::Calls);
    let callers = calls.iter().filter_map(|edge| {
        let (caller, _) = edge.strip_suffix(target)?.split_once(" -> ")?;
        caller.split_once('#')
    });
    callers.map(|(_, name)| name.to_string()).collect()
}

/// Issue #267: a decorator calls what its object has, and no function of the
/// file that merely has the name.
#[test]
fn a_decorator_is_called_on_its_object() {
    let tree = r#"
=== app/store.py
def delete(key): return key
def setter(key): return key
class Encoder:
    def default(self, value): return value
    def setter(self, value): return value
=== app/registry.py
class Registry:
    def register(self, name): return name
    def plain(self, function): return function
    def of_function(self, function): return function
    @staticmethod
    def shared(function): return function
@singledispatch
def render(value): return value
@render.of_function
def _(value: int): return value
class Other:
    def register(self, name): return name
def traced(function): return function
class Sub(Registry): pass
SHARED = Registry()
=== app/api.py
import attr
from fastapi import APIRouter
from app import registry
from app.registry import Registry, SHARED, Sub, traced
from app.store import delete, setter
router = APIRouter()
own = Registry()
@router.delete("/items")
def drop_items(): return None
@own.register("a")
def by_variable(): return 1
@SHARED.register("b")
def by_import(): return 2
@registry.traced
def by_module(): return 3
@Sub.shared
def by_class(): return 4
@traced
def by_name(): return 5
@own.plain
class Decorated: pass
class Box:
    own = attr.ib()
    kept = Registry()
    @property
    def size(self): return self._size
    @size.setter
    def size(self, size): self._size = size
    @own.default
    def _own(self): return []
    @kept.register("c")
    def of_body(self): return self.of_function
def outer(own: Registry):
    @own.register("d")
    def inner():
        own = delete
    return inner
"#;
    for (target, expected) in [
        (
            "#Registry.register",
            vec![
                "<module>",
                "Box",
                "Box.of_body",
                "by_import",
                "by_variable",
                "inner",
                "outer",
            ],
        ),
        ("Registry.plain", vec!["Decorated"]),
        ("Registry.shared", vec!["by_class"]),
        ("Registry.of_function", vec![]),
        ("#traced", vec!["by_module", "by_name"]),
        ("delete", vec![]),
        ("setter", vec![]),
        ("default", vec![]),
        ("Other.register", vec![]),
    ] {
        assert_eq!(callers_of(tree, target), expected, "{target}");
    }
}

/// What is read from a function is seldom what is declared beside it, unless
/// it has the name of a class: `Grid(rows).rank` is read from what it gives.
#[test]
fn a_function_named_like_a_class_gives_an_object() {
    let tree = r#"
=== grid.py
class Matrix:
    @property
    def rank(self): return 1
    @property
    def reset(self): return 2
def Grid(rows): return Matrix(rows)
def render(value): return value
=== use.py
from grid import Grid, render
def of_object(): return Grid([]).rank
def of_function():
    render.reset = None
    return render.reset
"#;
    let read = located_edges_of_tree(tree, &RelationshipType::References);
    let read = read.iter().filter(|edge| edge.contains("#Matrix."));
    assert_eq!(
        read.collect::<Vec<_>>(),
        ["use.py#of_object -> grid.py#Matrix.rank"]
    );
}

/// Functions importing names other ones, or the module, import too.
const LOCAL_IMPORTS: &str = r#"
=== alpha.py
def main(): return 1
def make(): return Repo()
class Repo:
    def find(self): pass
class Root:
    def shared(self): pass
state = Repo()
=== gamma.py
def main(): return 2
def make(): return Repo()
class Repo:
    def find(self): pass
class Base:
    def shared(self): pass
=== pkg/__init__.py
=== pkg/near.py
def main(): return 3
=== pkg/use.py
def relative():
    from . import near
    from .near import main as run
    near.main()
    run()
=== cli.py
from gamma import main, Base
def of_module(): return main()
def of_function():
    from alpha import main
    def nested(): return main()
    return main()
def of_another():
    from pkg.near import main
    start(main)
def hidden():
    from alpha import state
    def nested(state): return state.find()
def whole():
    import alpha
    alpha.main()
    alpha.Repo().find()
def either():
    try:
        import fast as impl
    except ImportError:
        import gamma as impl
    impl.main()
def given():
    if first: from alpha import main
    else: main = given.main
    main()
def derived():
    class Local(Base): pass
    from alpha import Root as Other
    class Far(Other): pass
    Local().shared()
    Far().shared()
def shared():
    global make
    from gamma import make
def of_shared(): return make()
=== lazy.py
class Page:
    def __init__(self):
        from alpha import Repo, make
        self.repo = Repo()
        self.made = make()
        self.all: list[Repo] = []
    def other(self):
        from gamma import Repo
        self.second = Repo()
        return Repo
    def go(self): self.repo.find()
    def of_call(self): self.made.find()
    def of_items(self): self.all[0].find()
    def of_other(self): self.second.find()
def client() -> "Repo":
    from alpha import Repo
    return Repo()
def far_client() -> "Repo":
    from gamma import Repo
    return Repo()
=== use.py
from lazy import Page, client, far_client
def through_field(page: Page): page.repo.find()
def through_other(page: Page): page.second.find()
def through_function(): client().find()
def through_far(): far_client().find()
"#;

/// Issue #269: what a function imports is seen there alone, and the types it
/// gives values are those it imports wherever these are used.
#[test]
fn a_function_imports_names_for_itself() {
    let made = |kind: RelationshipType| {
        let edges = located_edges_of_tree(LOCAL_IMPORTS, &kind).into_iter();
        let of_these = ["cli.py", "lazy.py", "use.py", "pkg/use.py"];
        let edges = edges.filter(|edge| of_these.iter().any(|file| edge.starts_with(file)));
        edges.collect::<Vec<_>>()
    };
    assert_eq!(
        made(RelationshipType::Calls),
        [
            "cli.py#derived -> alpha.py#Root.shared",
            "cli.py#derived -> cli.py#Far",
            "cli.py#derived -> cli.py#Local",
            "cli.py#derived -> gamma.py#Base.shared",
            "cli.py#either -> gamma.py#main",
            "cli.py#given -> alpha.py#main",
            "cli.py#nested -> alpha.py#main",
            "cli.py#of_function -> alpha.py#main",
            "cli.py#of_module -> gamma.py#main",
            "cli.py#of_shared -> gamma.py#make",
            "cli.py#whole -> alpha.py#Repo",
            "cli.py#whole -> alpha.py#Repo.find",
            "cli.py#whole -> alpha.py#main",
            "lazy.py#Page.__init__ -> alpha.py#Repo",
            "lazy.py#Page.__init__ -> alpha.py#make",
            "lazy.py#Page.go -> alpha.py#Repo.find",
            "lazy.py#Page.of_call -> alpha.py#Repo.find",
            "lazy.py#Page.of_items -> alpha.py#Repo.find",
            "lazy.py#Page.of_other -> gamma.py#Repo.find",
            "lazy.py#Page.other -> gamma.py#Repo",
            "lazy.py#client -> alpha.py#Repo",
            "lazy.py#far_client -> gamma.py#Repo",
            "pkg/use.py#relative -> pkg/near.py#main",
            "use.py#through_far -> gamma.py#Repo.find",
            "use.py#through_far -> lazy.py#far_client",
            "use.py#through_field -> alpha.py#Repo.find",
            "use.py#through_function -> alpha.py#Repo.find",
            "use.py#through_function -> lazy.py#client",
            "use.py#through_other -> gamma.py#Repo.find",
        ]
    );
    assert_eq!(
        made(RelationshipType::References),
        [
            "cli.py#<module> -> gamma.py#Base",
            "cli.py#derived -> alpha.py#Root",
            "cli.py#of_another -> pkg/near.py#main",
            "lazy.py#Page.__init__ -> alpha.py#Repo",
            "lazy.py#Page.other -> gamma.py#Repo",
            "lazy.py#client -> alpha.py#Repo",
            "lazy.py#far_client -> gamma.py#Repo",
            "use.py#<module> -> lazy.py#Page",
        ]
    );
}

/// Issue #262: `with` gives what the generator of a context manager yields, in
/// another file too, and issue #268: a method giving `Self` gives an object of
/// the class it is called on.
#[test]
fn an_annotation_tells_what_with_and_self_give() {
    let tree = r#"
=== store.py
from contextlib import contextmanager
from typing import Generator, Iterator, Self
class Repo:
    def persist(self): pass
class Other:
    def persist(self): pass
    def fetch(self): pass
@contextmanager
def opened() -> Iterator[Repo]: yield Repo()
class Pool:
    @contextmanager
    def session(self) -> Generator[Repo, None, None]: yield Repo()
class Query:
    def narrow(self, key) -> Self: return self
    def children(self) -> list[Self]: return []
    def fetch(self): pass
class Special(Query):
    def fetch(self): pass
class Base:
    def __new__(cls, *args) -> Self: return object.__new__(cls)
class Made(Base):
    def __new__(cls):
        made = Base.__new__(cls)
        made.fetch()
        return made
    def fetch(self): pass
def here():
    with opened() as h: h.persist()
    Query().narrow(1).narrow(2).fetch()
=== use.py
from store import Pool, Query, Special, opened
def of_function():
    with opened() as h: h.persist()
def of_method(pool: Pool):
    with pool.session() as h: h.persist()
def fluent():
    q = Query().narrow(1)
    q.fetch()
def special(): Special().narrow(1).fetch()
def child(q: Query): q.children()[0].fetch()
"#;
    for (target, expected) in [
        ("#Repo.persist", vec!["here", "of_function", "of_method"]),
        ("#Query.fetch", vec!["here", "child", "fluent"]),
        ("#Special.fetch", vec!["special"]),
        ("#Made.fetch", vec!["Made.__new__"]),
        ("#Other.persist", vec![]),
        ("#Other.fetch", vec![]),
    ] {
        assert_eq!(callers_of(tree, target), expected, "{target}");
    }
}
