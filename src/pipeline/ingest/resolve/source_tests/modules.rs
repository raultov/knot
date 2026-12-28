//! What a name imported from a module of JavaScript, TypeScript or Python
//! stands for: another module may declare it.

use super::super::test_utils::located_edges_of_tree;
use crate::models::RelationshipType;

/// Checks the calls and the references of `tree` made by the files under
/// `app/use`, as [`located_edges_of_tree`] gives them.
fn check(tree: &str, calls: &[&str], references: &[&str]) {
    for (rel_type, expected) in [
        (RelationshipType::Calls, calls),
        (RelationshipType::References, references),
    ] {
        let mut edges = located_edges_of_tree(tree, &rel_type);
        edges.retain(|edge| edge.starts_with("app/use"));
        assert_eq!(edges, expected, "{rel_type}");
    }
}

/// Modules giving the names they have from others.
const PYTHON_FACADE: &str = r#"
=== app/gen.py
from voluptuous import Schema
class MockObj:
    def add(self): pass
def add(x): pass
def helper(): pass
LIMIT = 3
=== app/other.py
class Schema: pass
def add(x): pass
def helper(): pass
def starred(): pass
def deepest(): pass
LIMIT = 4
=== app/codegen.py
# Nothing is declared here.
from app.gen import (  # noqa
    MockObj,
    add,
    helper as assist,
    LIMIT,
    Schema,
)
import app.api.views as views
from .stars import *
def own():
    from app.other import local
=== app/stars.py
from .deep import *
def starred(): pass
=== app/deep.py
from .stars import *
def deepest(): pass
=== app/api/__init__.py
from .foo import shared
from .bar import bar as baz
from . import views
=== app/api/foo.py
def shared(): pass
=== app/api/bar.py
def bar(): pass
def shared(): pass
=== app/api/views.py
def index(): pass
=== app/web/views.py
def index(): pass
=== app/use.py
import app.codegen as cg
from app.codegen import add, assist, starred
from app import api
from app.api import shared, baz
def through_module():
    cg.add(1)
    cg.assist()
    cg.MockObj().add()
    cg.starred()
    cg.deepest()
    cg.views.index()
def by_name():
    add(1)
    assist()
    starred()
    shared()
    baz()
def through_package():
    api.shared()
    api.baz()
    api.views.index()
def typed(x: cg.MockObj):
    x.add()
def of_a_package():
    cg.Schema({})
def of_nothing():
    cg.nothing()
    cg.local()
def read():
    return cg.LIMIT
"#;

/// What a file imports may be read from it (`import app.codegen as cg`), and
/// all of what a module it imports everything of has.
#[test]
fn a_python_module_gives_what_it_imports() {
    check(
        PYTHON_FACADE,
        &[
            "app/use.py#by_name -> app/api/bar.py#bar",
            "app/use.py#by_name -> app/api/foo.py#shared",
            "app/use.py#by_name -> app/gen.py#add",
            "app/use.py#by_name -> app/gen.py#helper",
            "app/use.py#by_name -> app/stars.py#starred",
            "app/use.py#through_module -> app/api/views.py#index",
            "app/use.py#through_module -> app/deep.py#deepest",
            "app/use.py#through_module -> app/gen.py#MockObj",
            "app/use.py#through_module -> app/gen.py#MockObj.add",
            "app/use.py#through_module -> app/gen.py#add",
            "app/use.py#through_module -> app/gen.py#helper",
            "app/use.py#through_module -> app/stars.py#starred",
            "app/use.py#through_package -> app/api/bar.py#bar",
            "app/use.py#through_package -> app/api/foo.py#shared",
            "app/use.py#through_package -> app/api/views.py#index",
            "app/use.py#typed -> app/gen.py#MockObj.add",
        ],
        &[
            "app/use.py#read -> app/gen.py#LIMIT",
            "app/use.py#typed -> app/gen.py#MockObj",
        ],
    );
}

/// The dots of a relative path tell the package it starts at, one without
/// `__init__.py` included.
#[test]
fn a_relative_import_starts_at_a_package_around() {
    check(
        r#"
=== app/core/iface.py
class Dim: pass
def run(): pass
=== app/use/run.py
def run(): pass
=== app/use/a.py
from ..core.iface import Dim, run
from . import run as beside
def go():
    run()
    beside.run()
    return Dim()
=== app/use/b/c.py
from ...core.iface import run
from ...core import iface
from ..run import run as near
def go():
    run()
    near()
    iface.run()
=== app/use/b/d/e.py
from .... import core
from ..... import missing
def go():
    core.iface.run()
    missing.run()
"#,
        &[
            "app/use/a.py#go -> app/core/iface.py#Dim",
            "app/use/a.py#go -> app/core/iface.py#run",
            "app/use/a.py#go -> app/use/run.py#run",
            "app/use/b/c.py#go -> app/core/iface.py#run",
            "app/use/b/c.py#go -> app/use/run.py#run",
            "app/use/b/d/e.py#go -> app/core/iface.py#run",
        ],
        &["app/use/a.py#<module> -> app/core/iface.py#Dim"],
    );
}

/// An attribute read is that of its receiver, a property or a method given as
/// a value, or what the module declares under that name.
#[test]
fn a_python_attribute_is_that_of_its_receiver() {
    check(
        r#"
=== app/chat.py
class Chatter:
    LIMIT = 3
    @property
    def loaded(self): pass
    def run(self): pass
class Other:
    LIMIT = 4
    def loaded(self): pass
    def run(self): pass
def run(): pass
=== app/use.py
from app import chat
from app.chat import Chatter
class Page:
    def __init__(self):
        self.chatter = Chatter()
        self.unknown = make()
    def go(self):
        start(self.chatter.run)
        return self.chatter.loaded
    def limits(self):
        return Chatter.LIMIT + chat.Other.LIMIT
    def of_module(self):
        start(chat.run)
    def of_nothing(self):
        start(self.unknown.run)
        return self.unknown.loaded
"#,
        &["app/use.py#Page.__init__ -> app/chat.py#Chatter"],
        &[
            "app/use.py#<module> -> app/chat.py#Chatter",
            "app/use.py#Page.go -> app/chat.py#Chatter.loaded",
            "app/use.py#Page.go -> app/chat.py#Chatter.run",
            "app/use.py#Page.limits -> app/chat.py#Chatter.LIMIT",
            "app/use.py#Page.limits -> app/chat.py#Other.LIMIT",
            "app/use.py#Page.of_module -> app/chat.py#run",
        ],
    );
}

/// `export * from '../lib/store'` gives what a file outside the directory of
/// the module declares, and so does a whole module required to be exported.
#[test]
fn a_module_exports_what_another_one_declares() {
    check(
        r#"
=== app/lib/store.ts
export function save() {}
export function load() {}
export default function main() {}
=== app/other.ts
export function save() {}
export function other() {}
=== app/pkg/index.ts
export * from '../lib/store';
export * from './more';
export { other as renamed } from '../other';
=== app/pkg/more.ts
export * from './index';
export function more() {}
=== app/pkg/unrelated.ts
export function load() {}
=== app/whole.js
module.exports = require('./lib/store');
=== app/spread.js
module.exports = { ...require('./other'), extra: 1 };
=== packages/db/package.json
{ "name": "@qa/db" }
=== packages/db/src/index.ts
export * from './pool';
=== packages/db/src/pool.ts
export function open() {}
=== packages/db/src/old/pool.ts
export function open() {}
=== packages/log/package.json
{ "name": "@qa/log", "main": "lib/logger" }
=== packages/log/lib/logger.js
module.exports = Object.log || function log() {};
=== app/use.ts
import { save, more, renamed, load } from './pkg';
import * as pkg from './pkg';
import { open } from '@qa/db';
export function by_name() { save(); more(); renamed(); load(); }
export function through_module() { pkg.save(); pkg.more(); pkg.renamed(); }
export function of_a_package() { open(); }
=== app/use.js
const store = require('./whole');
const { save } = require('./whole');
const spread = require('./spread');
const Logger = require('@qa/log');
function required() { store.load(); save(); store(); spread.other(); }
function entry() { Logger(); }
"#,
        &[
            "app/use.js#entry -> packages/log/lib/logger.js#log",
            "app/use.js#required -> app/lib/store.ts#load",
            "app/use.js#required -> app/lib/store.ts#main",
            "app/use.js#required -> app/lib/store.ts#save",
            "app/use.js#required -> app/other.ts#other",
            "app/use.ts#by_name -> app/lib/store.ts#load",
            "app/use.ts#by_name -> app/lib/store.ts#save",
            "app/use.ts#by_name -> app/other.ts#other",
            "app/use.ts#by_name -> app/pkg/more.ts#more",
            "app/use.ts#of_a_package -> packages/db/src/pool.ts#open",
            "app/use.ts#through_module -> app/lib/store.ts#save",
            "app/use.ts#through_module -> app/other.ts#other",
            "app/use.ts#through_module -> app/pkg/more.ts#more",
        ],
        &[],
    );
}

/// A Python file may declare what the package it tries to import may not give.
#[test]
fn a_function_replaces_the_package_that_may_be_missing() {
    check(
        r#"
=== app/fast.py
def dump(x):
    pass
=== app/use.py
try:
    from orjson import loads, dumps
    from app.fast import dump
    import yaml
except ImportError:
    yaml = None
    def loads(x):
        pass
    def dump(x):
        pass
def run(x):
    loads(x)
    dumps(x)
    dump(x)
    yaml.load(x)
class Yaml:
    def load(self):
        pass
"#,
        &[
            "app/use.py#run -> app/fast.py#dump",
            "app/use.py#run -> app/use.py#loads",
        ],
        &[],
    );
}

/// Issue #265: a package is imported by the name its manifest gives it, which a
/// module of the repository may have too.
#[test]
fn a_renamed_package_is_no_module_of_the_repository() {
    check(
        r#"
=== package.json
{ "name": "app", "dependencies": { "debug": "npm:@acme/debug@^1.0.0", "plain": "^1.0.0" } }
=== app/debug.ts
export function log() {}
=== app/plain.ts
export function say() {}
=== app/use.ts
import { log } from 'debug';
import { say } from 'plain';
import { log as own } from './debug';
export function of_packages() { log(); say(); }
export function of_module() { own(); }
"#,
        &["app/use.ts#of_module -> app/debug.ts#log"],
        &[],
    );
}
