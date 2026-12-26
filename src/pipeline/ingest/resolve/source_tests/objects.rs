//! The methods of the objects and of the functions of JavaScript and
//! TypeScript: those they have, and those a sibling of their file has alone.

use super::super::test_utils::located_edges_of_tree;
use crate::models::RelationshipType;

/// The calls of `tree` made by the functions whose name starts with `on`, as
/// `<caller> -> <file>#<target>`.
fn calls(tree: &str) -> Vec<String> {
    let edges = located_edges_of_tree(tree, &RelationshipType::Calls).into_iter();
    let edges = edges.filter_map(|edge| Some(edge.split_once('#')?.1.to_string()));
    let mut edges: Vec<String> = edges
        .filter(|edge| {
            let caller = edge.split(' ').next().unwrap_or(edge);
            let name = caller.rsplit('.').next().unwrap_or(caller);
            name.starts_with("on")
        })
        .collect();
    edges.sort();
    edges
}

/// Issue #246: what an object lacks is no method of another one of its file,
/// but what it is made of has it.
#[test]
fn an_object_has_no_method_of_its_siblings() {
    let tree = "
=== base.ts
export const base = { start() {}, stop() {} };
export function make() { return { halt() {} }; }
=== parts.ts
import { lib } from 'some-library';
import { base as shared, make } from './base';
const own = { join() {} };
function share() {}
export const pump = { start() {}, run() {}, leave() {} };
export const plain = { stop() {} };
export const foreign = { ...lib, stop() {} };
export const made = { ...own, ...shared, share };
export const called = { ...make() };
export const twice = { ...made };
export const unknown = { ...lib.tools };
function onOwn() { made.join(); made.run(); }
=== use.ts
import { called, foreign, made, plain, twice, unknown } from './parts';
function onPlain() { plain.start(); plain.stop(); }
function onForeign() { foreign.start(); foreign.stop(); }
function onMade() { made.start(); made.join(); made.share(); made.run(); }
function onCalled() { called.halt(); }
function onTwice() { twice.start(); twice.share(); twice.leave(); }
function onUnknown() { unknown.leave(); }
";
    assert_eq!(
        calls(tree),
        [
            "onCalled -> base.ts#halt",
            "onForeign -> parts.ts#stop",
            "onMade -> base.ts#start",
            "onMade -> parts.ts#join",
            "onMade -> parts.ts#share",
            "onOwn -> parts.ts#join",
            "onPlain -> parts.ts#stop",
            "onTwice -> base.ts#start",
            "onTwice -> parts.ts#share",
            // Its file does not tell what it is made of.
            "onUnknown -> parts.ts#leave",
        ]
    );
}

/// Issue #246: a constructor function has the methods of its prototype, and
/// those of the prototypes that one is made of.
#[test]
fn a_function_has_the_methods_of_its_prototype() {
    let tree = "
=== pump.js
import { events } from './events';
export function Pump() {}
Pump.prototype.run = function () {};
export function Valve() {}
export function Fan() {}
Fan.prototype.run = function () {};
const api = { probe() {} };
export function Created() {}
Created.prototype = Object.create(Pump.prototype);
export function Inherited() {}
util.inherits(Inherited, Pump);
export function Written() {}
Written.prototype = { spin() {} };
export function Mixed() {}
Object.assign(Mixed.prototype, events, Pump.prototype, { drain() {} });
export function Copied() {}
Copied.prototype.flow = Written.prototype.flow;
Written.prototype.flow = function () {};
function onValve() { new Valve().run(); new Valve().probe(); }
=== events.js
export const events = { emit() {} };
=== use.js
import { Copied, Created, Inherited, Mixed, Pump, Valve, Written } from './pump';
function onPump() { new Pump().run(); }
function onSibling() { new Valve().run(); }
function onCreated() { new Created().run(); }
function onInherited() { new Inherited().run(); }
function onWritten() { new Written().spin(); }
function onMixed() { new Mixed().run(); new Mixed().emit(); new Mixed().drain(); }
function onCopied() { new Copied().flow(); }
";
    let mut methods = calls(tree);
    methods.retain(|edge| !edge.ends_with(|c: char| c.is_uppercase()) && edge.contains(" -> "));
    let of_functions = |edge: &String| {
        let target = edge.rsplit('#').next().unwrap_or(edge);
        !target.starts_with(char::is_uppercase) || target.contains('.')
    };
    methods.retain(of_functions);
    assert_eq!(
        methods,
        [
            "onCopied -> pump.js#Written.flow",
            "onCreated -> pump.js#Pump.run",
            "onInherited -> pump.js#Pump.run",
            "onMixed -> events.js#emit",
            "onMixed -> pump.js#Pump.run",
            "onMixed -> pump.js#drain",
            "onPump -> pump.js#Pump.run",
            "onWritten -> pump.js#spin",
        ]
    );
}

/// Issues #246, #247: an object a field of a class is given has its methods,
/// called from the file of the class and from others, and none of another
/// field.
#[test]
fn a_field_has_the_methods_of_its_object() {
    let page = "
=== page.ts
import lib from 'some-library';
function halt() {}
const own = { join() {} };
export class Page { store = { open() {} }; other = { open() {}, shut() {}, stop: halt }; net = { http: { send() {} } }; far = { ...lib }; mixed = { ...own }; items = [];
  onThis() { this.store.open(); this.other.open(); this.store.shut(); }
}
export class Sub extends Page { onSuper() { this.other.open(); } }
";
    let uses = "
function onStore(p: Page) { p.store.open(); }
function onOther(p: Page) { p.other.open(); p.other.stop(); }
function onMissing(p: Page) { p.store.shut(); p.far.shut(); }
function onNested(p: Page) { p.net.http.send(); }
function onMixed(p: Page) { p.mixed.join(); p.mixed.shut(); }
function onMade() { const p = new Page(); const store = p.store; store.open(); }
function onSub(s: Sub) { s.other.shut(); }
class Holder { page: Page; onHeld() { this.page.store.open(); } }
";
    let expected = [
        "Holder.onHeld -> page.ts#Page.store.open",
        "Page.onThis -> page.ts#Page.other.open",
        "Page.onThis -> page.ts#Page.store.open",
        "Sub.onSuper -> page.ts#Page.other.open",
        "onMade -> page.ts#Page",
        "onMade -> page.ts#Page.store.open",
        "onMixed -> page.ts#join",
        "onNested -> page.ts#Page.net.send",
        "onOther -> page.ts#Page.other.open",
        "onOther -> page.ts#halt",
        "onStore -> page.ts#Page.store.open",
        "onSub -> page.ts#Page.other.shut",
    ];
    assert_eq!(calls(&format!("{page}{uses}")), expected, "in the file");
    let apart = format!("{page}=== use.ts\nimport {{ Page, Sub }} from './page';{uses}");
    assert_eq!(calls(&apart), expected, "in another file");
}
