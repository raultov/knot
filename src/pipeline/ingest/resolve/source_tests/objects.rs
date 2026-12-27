//! The methods of the objects and of the functions of JavaScript and
//! TypeScript: those they have, and those a sibling of their file has alone.

use uuid::Uuid;

use super::super::resolve_reference_intents_with_mappings;
use super::super::test_utils::{lined_edges_of_tree, located_edges_of_tree};
use crate::db::graph::EntityMappings;
use crate::models::{RelationshipType, ResolutionEntity};
use crate::pipeline::parser::test_utils::parse_repo;

/// The calls of `tree` made by the functions whose name starts with `on`, as
/// `<caller> -> <file>#<target>`.
fn calls(tree: &str) -> Vec<String> {
    made_by_on(located_edges_of_tree(tree, &RelationshipType::Calls))
}

/// Those of `edges` that leave a function whose name starts with `on`, without
/// the file of that function.
fn made_by_on(edges: Vec<String>) -> Vec<String> {
    let edges = edges.into_iter();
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

/// Those of [`calls`] that are no creation of an object (`new Pump()`).
fn method_calls(tree: &str) -> Vec<String> {
    without_creations(calls(tree))
}

fn without_creations(mut calls: Vec<String>) -> Vec<String> {
    calls.retain(|edge| {
        let target = edge.rsplit('#').next().unwrap_or(edge);
        !target.starts_with(char::is_uppercase) || target.contains('.')
    });
    calls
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
export const foreign = { ...lib, ...lib.tools, stop() {} };
export const made = { ...own, ...shared, share };
export const called = { ...make() };
export const twice = { ...made };
export const unknown = { ...own.tools };
function onOwn() { made.join(); made.run(); }
=== use.ts
import { called, foreign, made, plain, twice, unknown } from './parts';
function onPlain() { plain.start(); plain.stop(); }
function onForeign() { foreign.start(); foreign.stop(); foreign.leave(); }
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
    assert_eq!(
        method_calls(tree),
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

/// Issue #253: what a function and the one it inherits from lack is no method
/// of a third one, however the first is written to inherit.
#[test]
fn an_inheriting_function_has_no_method_of_a_sibling() {
    for inheriting in [
        "Child.prototype = Object.create(Valve.prototype);",
        "Child.prototype = Object.create(Valve.prototype, { constructor: { value: Child } });",
        "Child.prototype = new Valve();",
        "Child.prototype = Valve.prototype;",
        "Child.prototype.__proto__ = Valve.prototype;",
        "Object.setPrototypeOf(Child.prototype, Valve.prototype);",
        "Object.assign(Child.prototype, Valve.prototype);",
        "util.inherits(Child, Valve);",
        "require('util').inherits(Child, Valve);",
        "function Middle() {} util.inherits(Middle, Valve); util.inherits(Child, Middle);",
    ] {
        let tree = format!(
            "
=== kids.js
function Valve() {{}}
Valve.prototype.pour = function () {{}};
function Child() {{}}
{inheriting}
Child.prototype.turn = function () {{}};
function Sibling() {{}}
Sibling.prototype.run = function () {{}};
function onChild() {{ new Child().pour(); new Child().turn(); new Child().run(); }}
function onSibling() {{ new Sibling().run(); }}
"
        );
        assert_eq!(
            method_calls(&tree),
            [
                "onChild -> kids.js#Child.turn",
                "onChild -> kids.js#Valve.pour",
                "onSibling -> kids.js#Sibling.run",
            ],
            "{inheriting}"
        );
    }
}

/// Issue #253: one inheriting from something of a package, or of the
/// platform, has its own methods alone.
#[test]
fn a_function_inheriting_from_a_package_has_no_method_of_a_sibling() {
    let emitter = "const EventEmitter = require('events');";
    let events = "const events = require('events');";
    for (importing, inheriting) in [
        (emitter, "util.inherits(Child, EventEmitter);"),
        (
            emitter,
            "Child.prototype = Object.create(EventEmitter.prototype);",
        ),
        (
            emitter,
            "Object.assign(Child.prototype, EventEmitter.prototype);",
        ),
        (events, "Object.assign(Child.prototype, events);"),
        (events, "util.inherits(Child, events.EventEmitter);"),
        (events, "Child.prototype = new events.EventEmitter();"),
        (
            events,
            "Child.prototype = Object.create(events.EventEmitter.prototype);",
        ),
        (
            "const { EventEmitter } = require('events');",
            "Child.prototype = new EventEmitter();",
        ),
        (
            "import EventEmitter from 'events';",
            "util.inherits(Child, EventEmitter);",
        ),
        (
            "import * as events from 'events';",
            "util.inherits(Child, events.EventEmitter);",
        ),
        (
            "var events = require('events'), Emitter = events.EventEmitter;",
            "util.inherits(Child, Emitter);",
        ),
        (
            "import events from 'events'; const { EventEmitter } = events;",
            "util.inherits(Child, EventEmitter);",
        ),
        ("", "util.inherits(Child, require('events'));"),
        ("", "util.inherits(Child, require('events').EventEmitter);"),
        (
            "",
            "Child.prototype = Object.create(require('events').prototype);",
        ),
        ("", "Child.prototype = Object.create(Error.prototype);"),
        ("", "util.inherits(Child, Error);"),
        (
            "",
            "Child.prototype = Object.create(Phaser.Sprite.prototype);",
        ),
        ("", "Child.prototype = Object.create(null);"),
        // The `Error` another module declares is not that of this one.
        (
            "import { other } from './other';",
            "Child.prototype = Object.create(Error.prototype);",
        ),
    ] {
        let mut tree = format!(
            "
=== kids.js
{importing}
function Child() {{}}
{inheriting}
Child.prototype.turn = function () {{}};
function Sibling() {{}}
Sibling.prototype.run = function () {{}};
function onChild() {{ new Child().turn(); new Child().run(); }}
"
        );
        if importing.contains("./other") {
            tree += "=== other.js\nexport function other() {}\nexport class Error { run() {} }\n";
        }
        assert_eq!(
            method_calls(&tree),
            ["onChild -> kids.js#Child.turn"],
            "{importing} {inheriting}"
        );
    }
}

/// Issue #253: a function inheriting from a package may have a method of the
/// repository loaded for it, one inheriting from the platform has none of its.
#[test]
fn only_a_parent_of_a_package_has_the_methods_of_a_library() {
    for (parent, has_it) in [("require('queue')", true), ("Array", false)] {
        let source = format!(
            "function Stack() {{}}\nStack.prototype = Object.create({parent}.prototype);\n\
             function onStack() {{ new Stack().push(1); }}\n"
        );
        let push = Uuid::new_v4();
        let mut mappings = EntityMappings::default();
        mappings.dependency_uuids.insert(push);
        let named = mappings.name_to_uuids.entry("push".to_string());
        named.or_default().push(push);
        let parsed = parse_repo(&[("stack.js", &source)]);
        let mut entities: Vec<ResolutionEntity> =
            parsed.iter().map(ResolutionEntity::from).collect();
        resolve_reference_intents_with_mappings(&mut entities, mappings);
        let mut edges = entities.iter().flat_map(|entity| &entity.relationships);
        assert_eq!(edges.any(|(target, _)| *target == push), has_it, "{parent}");
    }
}

/// Issue #253: what a package may have by the name of the method is a guess,
/// which a parent of the repository having it settles.
#[test]
fn a_parent_of_the_file_comes_before_a_package() {
    for (inheriting, is_own) in [("util.inherits(Panel, Base);", true), ("", false)] {
        let source = format!(
            "const {{ Emitter }} = require('emitter');\nfunction Base() {{}}\n\
             Base.prototype.close = function () {{}};\nfunction Panel() {{}}\n{inheriting}\n\
             Object.assign(Panel.prototype, Emitter.prototype);\n\
             function onPanel() {{ new Panel().close(); }}\n"
        );
        let modal = Uuid::new_v4();
        let mut mappings = EntityMappings::default();
        mappings.dependency_uuids.insert(modal);
        let named = mappings.name_to_uuids.entry("close".to_string());
        named.or_default().push(modal);
        let parsed = parse_repo(&[("panel.js", &source)]);
        let mut entities: Vec<ResolutionEntity> =
            parsed.iter().map(ResolutionEntity::from).collect();
        resolve_reference_intents_with_mappings(&mut entities, mappings);
        let own = entities.iter().find(|entity| entity.fqn == "Base.close");
        let own = own.expect("the method of the parent").uuid;
        let caller = entities.iter().find(|entity| entity.name == "onPanel");
        let called = &caller.expect("the caller").relationships;
        let calls = |uuid| called.iter().any(|(target, _)| *target == uuid);
        assert_eq!(
            (calls(own), calls(modal)),
            (is_own, !is_own),
            "{inheriting}"
        );
    }
}

/// Issue #253: what a function inherits is that of the one it names, which
/// its file imports or another script declares.
#[test]
fn a_function_inherits_from_one_of_another_file() {
    for (importing, inheriting) in [
        (
            "const Far = require('./far');",
            "util.inherits(Child, Far);",
        ),
        (
            "const all = require('./far');",
            "util.inherits(Child, all.Far);",
        ),
        ("", "util.inherits(Child, require('./far').Far);"),
        (
            "import { Far as Base } from './far';",
            "Child.prototype = Object.create(Base.prototype);",
        ),
        ("", "Child.prototype = Object.create(Far.prototype);"),
        (
            "const all = require('./far'); const Base = all.Far;",
            "util.inherits(Child, Base);",
        ),
    ] {
        let tree = format!(
            "
=== far.js
function Far() {{}}
Far.prototype.spin = function () {{}};
function Other() {{}}
Other.prototype.spin = function () {{}};
Other.prototype.run = function () {{}};
module.exports = Far;
module.exports.Far = Far;
=== kids.js
{importing}
function Child() {{}}
{inheriting}
function Sibling() {{}}
Sibling.prototype.run = function () {{}};
function onChild() {{ new Child().spin(); new Child().run(); }}
"
        );
        assert_eq!(
            method_calls(&tree),
            ["onChild -> far.js#Far.spin"],
            "{importing} {inheriting}"
        );
    }
}

/// Issue #253: a value another file makes with a function has the methods of
/// that function, and none of its siblings'.
#[test]
fn a_value_of_another_file_has_the_methods_of_its_function() {
    let tree = "
=== kids.js
function Valve() {}
Valve.prototype.pour = function () {};
function Child() {}
Child.prototype = Object.create(Valve.prototype);
function Sibling() {}
Sibling.prototype.pour = function () {};
Sibling.prototype.run = function () {};
const held = new Child();
function make() { return new Child(); }
module.exports = { held, make };
=== use.js
const { held, make } = require('./kids');
function onHeld() { held.pour(); held.run(); }
function onMade() { make().pour(); make().run(); }
function onVariable() { const made = make(); made.pour(); made.run(); }
class Page { child = make(); onField() { this.child.pour(); this.child.run(); } }
";
    assert_eq!(
        method_calls(tree),
        [
            "Page.onField -> kids.js#Valve.pour",
            "onHeld -> kids.js#Valve.pour",
            "onMade -> kids.js#Valve.pour",
            "onMade -> kids.js#make",
            "onVariable -> kids.js#Valve.pour",
            "onVariable -> kids.js#make",
        ]
    );
}

/// Issue #253: what its file does not give a function may be told by the
/// declaration file describing it.
#[test]
fn a_function_has_the_members_its_declaration_file_gives() {
    let tree = "
=== index.d.ts
export class Fault extends Error { static from(cause: Error): Fault; explain(): string; }
=== faults.js
function Fault() {}
util.inherits(Fault, Error);
Object.assign(Fault, helpers);
function Sibling() {}
Sibling.prototype.from = function () {};
Sibling.prototype.run = function () {};
function onFault(cause) { Fault.from(cause); new Fault().explain(); new Fault().run(); }
";
    assert_eq!(
        method_calls(tree),
        [
            "onFault -> index.d.ts#Fault.explain",
            "onFault -> index.d.ts#Fault.from",
        ]
    );
}

/// Issue #253: the methods of an object written for a prototype are those of
/// its function, and of the functions inheriting from it unless they have
/// their own. The methods of several objects may share a name, so the lines
/// tell them apart.
#[test]
fn the_object_of_a_prototype_is_of_its_function() {
    let tree = "
=== base.js
export function Base() {}
Base.prototype = {
  run() {},
  halt: function () {},
};
export function Spare() {}
Spare.prototype = {
  run() {},
  halt() {},
};
=== kids.js
import { Base, Spare } from './base';
function halt() {}
function Child() {}
Child.prototype = Object.assign(Object.create(Base.prototype), {
  run() {},
});
function Plain() {}
util.inherits(Plain, Spare);
function Mixed() {}
util.inherits(Mixed, Spare);
Object.assign(Mixed.prototype, {
  halt() {},
  walk() {},
});
function Bare() {}
function onChild() { new Child().run(); new Child().walk(); }
function onPlain() { new Plain().run(); new Plain().walk(); }
function onMixed() { new Mixed().run(); new Mixed().halt(); new Mixed().walk(); }
function onBare() { new Bare().run(); new Bare().walk(); }
=== use.js
import { Base, Spare } from './base';
function onBase() { new Base().run(); new Base().halt(); }
function onSpare() { new Spare().run(); new Spare().halt(); }
";
    let calls = made_by_on(lined_edges_of_tree(tree, &RelationshipType::Calls));
    assert_eq!(
        without_creations(calls),
        [
            "onBase -> base.js:3#run",
            "onBase -> base.js:4#halt",
            "onChild -> kids.js:5#run",
            "onMixed -> base.js:8#run",
            "onMixed -> kids.js:12#halt",
            "onMixed -> kids.js:13#walk",
            "onPlain -> base.js:8#run",
            "onSpare -> base.js:8#run",
            "onSpare -> base.js:9#halt",
        ]
    );
}

/// Issue #253: the functions of an object written in that of a prototype are
/// none of its function, which has what it inherits.
#[test]
fn a_function_has_no_method_of_an_object_in_its_prototype() {
    for (object, expected) in [
        (
            "Object.assign(Child.prototype, { init() {}, hooks: { run() {}, halt() {} } });",
            &["onChild -> kids.js:2#Base.run", "onChild -> kids.js:5#init"][..],
        ),
        (
            "Object.assign(Child.prototype, {\n  hooks: {\n    run() {},\n  },\n  init() {},\n  run() {},\n});",
            &["onChild -> kids.js:10#run", "onChild -> kids.js:9#init"],
        ),
        // One that is no entity hides what the parent has.
        (
            "Object.assign(Child.prototype, { init() {}, run: function () {} });",
            &["onChild -> kids.js:5#init"],
        ),
    ] {
        let tree = format!(
            "
=== kids.js
function Base() {{}}
Base.prototype.run = function () {{}};
function Child() {{}}
util.inherits(Child, Base);
{object}
function onChild() {{ new Child().run(); new Child().init(); new Child().halt(); }}
function run() {{}}
"
        );
        let calls = made_by_on(lined_edges_of_tree(&tree, &RelationshipType::Calls));
        assert_eq!(without_creations(calls), expected, "{object}");
    }
}

/// Issue #253: of the methods several parts of an object or of a prototype
/// have, the call is one of what it is given last, and what it inherits comes
/// after.
#[test]
fn what_a_prototype_is_given_hides_what_it_inherits() {
    let tree = "
=== parts.js
export function Base() {}
Base.prototype = { run() {}, halt() {}, walk() {} };
export const mixin = { run() {} };
export const other = {
  run() {}, halt() {} };
=== kids.js
import { Base, mixin, other } from './parts';
function First() {}
Object.assign(First.prototype, other, mixin);
util.inherits(First, Base);
function Second() {}
Second.prototype = Object.assign(Object.create(Base.prototype), mixin, other);
function Third() {}
Third.prototype = $.extend({}, mixin, Base.prototype);
function Fourth() {}
Fourth.prototype = new Base();
Object.assign(Fourth.prototype, mixin);
Object.assign(Fourth.prototype, {
  run() {} });
Object.assign(Fourth.prototype, {
  run() {} });
const spread = { ...mixin, ...other };
const turned = { ...other, ...mixin };
function onFirst() { new First().run(); new First().halt(); new First().walk(); }
function onSecond() { new Second().run(); new Second().walk(); }
function onThird() { new Third().run(); }
function onFourth() { new Fourth().run(); }
function onSpread() { spread.run(); }
function onTurned() { turned.run(); turned.halt(); }
";
    let calls = made_by_on(lined_edges_of_tree(tree, &RelationshipType::Calls));
    assert_eq!(
        without_creations(calls),
        [
            "onFirst -> parts.js:2#walk",
            "onFirst -> parts.js:3#run",
            "onFirst -> parts.js:5#halt",
            "onFourth -> kids.js:15#run",
            "onSecond -> parts.js:2#walk",
            "onSecond -> parts.js:5#run",
            "onSpread -> parts.js:5#run",
            "onThird -> parts.js:2#run",
            "onTurned -> parts.js:3#run",
            "onTurned -> parts.js:5#halt",
        ]
    );
}

/// Issue #253: the methods of an object given to a prototype through a call
/// are those of its function alone.
#[test]
fn an_object_merged_into_a_prototype_is_of_its_function() {
    for merged in [
        "$.extend({}, base, OBJECT)",
        "_extends({}, OBJECT)",
        "Object.assign(Object.create(null), OBJECT)",
        "build(Valve, OBJECT)",
        "{}; $.extend(true, Sibling.prototype, OBJECT)",
    ] {
        let object = "{\n  run() {},\n}";
        let tree = format!(
            "
=== kids.js
function Valve() {{}}
function Child() {{}}
Child.prototype = Object.create(Valve.prototype);
function Sibling() {{}}
Sibling.prototype = {};
function onChild() {{ new Child().run(); }}
function onSibling() {{ new Sibling().run(); }}
",
            merged.replace("OBJECT", object)
        );
        assert_eq!(
            method_calls(&tree),
            ["onSibling -> kids.js#run"],
            "{merged}"
        );
    }
}

/// Issue #253: a script sees the names of the other scripts, not those a file
/// of another language declares.
#[test]
fn a_function_inherits_from_none_of_another_language() {
    let tree = "
=== errors.py
class Error:
    def run(self): pass
class Tank:
    def spin(self): pass
=== tank.js
function Tank() {}
Tank.prototype.spin = function () {};
=== kids.js
function Child() {}
util.inherits(Child, Error);
function Barrel() {}
Barrel.prototype = Object.create(Tank.prototype);
function onChild() { new Child().run(); }
function onBarrel() { new Barrel().spin(); }
";
    assert_eq!(method_calls(tree), ["onBarrel -> tank.js#Tank.spin"]);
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
