//! What a function declares in its body, which its lines alone may name.

use super::super::test_utils::placed_edges_of_tree;
use crate::models::RelationshipType;

fn calls(tree: &str) -> Vec<String> {
    placed_edges_of_tree(tree, &RelationshipType::Calls)
}

/// The references of `tree`, those of the `<module>` entities aside.
fn references(tree: &str) -> Vec<String> {
    let mut edges = placed_edges_of_tree(tree, &RelationshipType::References);
    edges.retain(|edge| !edge.starts_with("<module>"));
    edges
}

/// Each block calls the function it declares, one of a method and one of a
/// function without a name (`describe(…)`) included.
#[test]
fn a_block_calls_the_function_it_declares() {
    let tree = "
=== app.tsx
import { helper } from './helpers';
class Page {
  open() {
    function helper() {}
    const close = () => helper();
    close();
  }
  handler = () => {
    const helper = () => 1;
    return helper();
  };
  load() { helper(); }
}
export const Button = forwardRef((props) => {
  const click = () => {
    props.save();
  };
  click();
});
export const Link = forwardRef((props) => {
  const click = () => {
    props.open();
  };
  click();
});
describe('one', () => {
  function setup() {}
  it('works', () => { setup(); });
});
describe('two', () => {
  function setup() {}
  it('works', () => { setup(); });
});
export function late() { click(); setup(); }
=== helpers.ts
export function helper() {}
";
    assert_eq!(
        calls(tree),
        [
            "<module>:1 -> setup:27",
            "<module>:1 -> setup:31",
            "Button:14 -> click:15",
            "Link:20 -> click:21",
            "Page.handler:8 -> helper:9",
            "Page.load:12 -> helper:1",
            "Page.open:3 -> close:5",
            "Page.open:3 -> helper:4",
            "close:5 -> helper:4",
        ]
    );
}

/// A module may hand over what a function of it declares.
#[test]
fn a_wrapped_module_gives_what_it_declares() {
    let tree = "
=== umd.js
(function (root, factory) {
  if (typeof module === 'object') { module.exports = factory(); } else { root.umd = factory(); }
}(this, function () {
  function open() { return close(); }
  function close() { return 1; }
  return { open: open, close: close };
}));
=== amd.js
define(['./umd'], function (umd) {
  function start() {}
  start();
  return { start };
});
=== use.js
const { open } = require('./umd');
const umd = require('./umd');
const amd = require('./amd');
function run() {
  open();
  umd.close();
  amd.start();
}
";
    assert_eq!(
        calls(tree),
        [
            "<module>:1 -> start:2",
            "open:4 -> close:5",
            "run:4 -> close:5",
            "run:4 -> open:4",
            "run:4 -> start:2",
        ]
    );
}

/// The members of a namespace are seen outside the functions of it, and those
/// of `declare global` everywhere.
#[test]
fn a_namespace_is_no_function() {
    let tree = "
=== store.ts
export namespace N {
  export function open() { helper(); }
  function helper() {}
  export function outer() {
    function helper() {}
    helper();
  }
}
declare global {
  interface Window { thing: Thing }
}
interface Thing {}
if (process.env.X) {
  function patch() {}
}
export function run(window: Window) { patch(); N.open(); }
";
    assert_eq!(
        calls(tree),
        [
            "N.open:2 -> N.helper:3",
            "N.outer:4 -> N.helper:5",
            "run:16 -> N.open:2",
            "run:16 -> patch:14",
        ]
    );
    assert_eq!(
        references(tree),
        ["Window:10 -> Thing:12", "run:16 -> Window:10"]
    );
}

/// In Python a function of a method is no method, each test may have a class
/// of its own, and a constant of a class is read from it.
#[test]
fn a_python_function_declares_functions_classes_and_constants() {
    let tree = "
=== models.py
class Model:
    LIMIT = 1
    def check(self): pass
def helper(): pass
=== test_models.py
from models import Model, helper
def test_one():
    class User(Model):
        KEY = 1
        def save(self):
            return self.check() + self.KEY + self.LIMIT
        def check(self): pass
    User().save()
    print(User.KEY)
def test_two():
    class User(Model):
        KEY = 2
        def save(self):
            return self.check() + self.KEY
        def close(self): self.save()
    User().save()
    print(User.KEY)
def test_three():
    helper()
    User().save()
class Page:
    def open(self):
        def helper():
            LIMIT = 3
            return LIMIT
        double = lambda: helper()
        helper()
        run(fn=helper)
        return Model.LIMIT
def test_four():
    print(LIMIT)
";
    assert_eq!(
        calls(tree),
        [
            "Page.open:22 -> helper:23",
            "User.close:15 -> User.save:13",
            "User.save:13 -> Model.check:3",
            "User.save:5 -> User.check:7",
            "double:26 -> helper:23",
            "test_one:2 -> User.check:7",
            "test_one:2 -> User.save:5",
            "test_one:2 -> User:3",
            "test_three:18 -> helper:4",
            "test_two:10 -> Model.check:3",
            "test_two:10 -> User.save:13",
            "test_two:10 -> User:11",
        ]
    );
    assert_eq!(
        references(tree),
        [
            "Page.open:22 -> Model.LIMIT:2",
            "Page.open:22 -> helper:23",
            "User.save:13 -> User.KEY:12",
            "User.save:5 -> Model.LIMIT:2",
            "User.save:5 -> User.KEY:4",
            "test_one:2 -> Model.LIMIT:2",
            "test_one:2 -> User.KEY:4",
            "test_two:10 -> User.KEY:12",
        ]
    );
}

/// Those of Kotlin and of C# have the FQN of a member of the class around, and
/// are none.
#[test]
fn a_local_function_of_a_method_is_no_member() {
    let tree = "
=== qa/K.kt
package qa
fun validate(x: Int) {}
class K {
  fun one() {
    fun validate() {}
    validate()
  }
  fun two() {
    fun validate(n: Int, m: Int) {}
    validate(1, 2)
    validate(1)
  }
  fun three() { validate(3) }
}
fun top() {
  fun inner() {}
  inner()
}
=== qa/K2.kt
package qa
fun other(k: K) {
  inner()
  k.validate(1, 2)
}
=== L.cs
namespace Qa;
class L {
  void One() {
    Repo Open() { return new Repo(); }
    Open().Save();
  }
  void Two() {
    int Open(int x) => x;
    Open(1);
  }
  void Three() { Open(1); }
}
class Repo { public void Save() {} }
";
    assert_eq!(
        calls(tree),
        [
            "Qa.L.One:3 -> Qa.L.Open:4",
            "Qa.L.One:3 -> Qa.Repo.Save:13",
            "Qa.L.One:3 -> Qa.Repo:13",
            "Qa.L.Open:4 -> Qa.Repo:13",
            "Qa.L.Two:7 -> Qa.L.Open:8",
            "qa.K.one:4 -> qa.K.validate:5",
            "qa.K.three:13 -> qa.validate:2",
            "qa.K.two:8 -> qa.K.validate:9",
            "qa.K.two:8 -> qa.validate:2",
            "qa.top:15 -> qa.inner:16",
        ]
    );
}
