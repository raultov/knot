//! The calls on values whose type another file tells (issue #235), and the
//! names other files give to types (issue #240).

use super::super::test_utils::{edges_of_tree, located_edges_of_tree};
use crate::models::RelationshipType;

fn calls(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::Calls)
}

#[test]
fn a_java_value_is_of_the_type_its_class_writes() {
    let tree = "
=== qa/Usage.java
package qa;
public class Usage { public int total() { return 0; } }
=== qa/Other.java
package qa;
public class Other { public int total() { return 0; } public int length() { return 0; } }
=== lib/Usage.java
package lib;
public class Usage { public int total() { return 0; } }
=== qa/Reply.java
package qa;
import java.util.*;
public class Reply extends Base {
    public Usage field;
    private List<Usage> all;
    public Usage getUsage() { return null; }
    public String getName() { return null; }
    public List<Usage> getAll() { return all; }
    public Map<String, Usage> byName() { return null; }
    public Optional<Usage> maybe() { return null; }
    public static Reply load() { return null; }
}
=== qa/Base.java
package qa;
import lib.Usage;
class Base { protected Usage inherited; public Usage older() { return null; } }
=== qa/Row.java
package qa;
record Row(Usage usage) {}
=== app/Use.java
package app;
import qa.*;
class Use {
    int go(Reply r) { return r.getUsage().total(); }
    int field(Reply r) { return r.field.total(); }
    int local(Reply r) { var u = r.getUsage(); return u.total(); }
    int parent(Reply r) { return r.older().total(); }
    int made() { return Reply.load().getUsage().total(); }
    int record(Row r) { return r.usage().total(); }
    int library(Reply r) { return r.getName().length(); }
    int first(Reply r) { return r.getAll().get(0).total(); }
    int named(Reply r) { return r.byName().get(\"a\").total(); }
    int optional(Reply r) { return r.maybe().orElseThrow().total(); }
    void each(Reply r) { for (var u : r.getAll()) { u.total(); } }
    void lambda(Reply r) { r.getAll().stream().filter(u -> u.total() > 1); }
    void ifPresent(Reply r) { r.maybe().ifPresent(u -> u.total()); }
}
class Sub extends Reply {
    int own() { return getUsage().total(); }
    int ofParent() { return inherited.total(); }
}
";
    let totals = calls(tree).into_iter();
    let totals = totals.filter(|edge| edge.ends_with(".total") || edge.ends_with(".length"));
    assert_eq!(
        totals.collect::<Vec<_>>(),
        [
            "app.Sub.ofParent -> lib.Usage.total",
            "app.Sub.own -> qa.Usage.total",
            "app.Use.each -> qa.Usage.total",
            "app.Use.field -> qa.Usage.total",
            "app.Use.first -> qa.Usage.total",
            "app.Use.go -> qa.Usage.total",
            "app.Use.ifPresent -> qa.Usage.total",
            "app.Use.lambda -> qa.Usage.total",
            "app.Use.local -> qa.Usage.total",
            "app.Use.made -> qa.Usage.total",
            "app.Use.named -> qa.Usage.total",
            "app.Use.optional -> qa.Usage.total",
            "app.Use.parent -> lib.Usage.total",
            "app.Use.record -> qa.Usage.total"
        ]
    );
}

#[test]
fn a_typescript_value_is_of_the_type_its_module_writes() {
    let tree = "
=== types.ts
import { Clock as Watch } from './clock';
export class Logger { info() {} child(): Logger { return this; } }
export interface Options { log: Logger; make(): Logger; all?: Logger[]; open: () => Logger }
export type Inline = { log: Logger; watch: Watch };
export type Named = Logger;
export type Many = Logger[];
export class Page { log = new Logger(); watch: Watch; getLog(): Logger { return this.log; } get clock() { return this.watch; } }
export class SubPage extends Page {}
export const shared = new Logger();
export let loose = new Logger();
export const logs: Map<string, Logger> = new Map();
export function makeLogger(): Logger { return new Logger(); }
export const inferred = () => new Logger();
export const many = (): Logger[] => [];
=== clock.ts
export class Clock { info() {} }
=== use.ts
import { shared, logs, makeLogger, inferred, many, loose } from './types';
import type { Logger, Options, Inline, Named, Many, Page, SubPage } from './types';
import * as types from './types';
export class Other { info() {} }
export function viaField(o: Options) { o.log.info(); }
export function viaMethod(o: Options) { o.make().info(); o.open().info(); }
export function viaElement(all: Logger[]) { all[0].info(); }
export function viaItems(o: Options) { o.all.forEach((it) => it.info()); }
export function viaLoop(o: Options) { for (const it of o.all) it.info(); }
export function viaInline(o: Inline) { o.log.child().info(); }
export function viaRenamed(o: Inline) { o.watch.info(); }
export function viaAlias(o: Named, all: Many) { o.info(); }
export function viaClass(p: Page) { p.log.info(); p.getLog().info(); }
export function viaGetter(p: SubPage) { p.clock.info(); }
export function viaLocal(o: Options) { const { log } = o; log.info(); }
export function viaCopy(o: Options) { const mine = o.log; mine.info(); }
export function viaConstant() { shared.info(); }
export function viaVariable() { loose.info(); }
export function viaMap() { logs.get('a').info(); }
export function viaFunction() { makeLogger().info(); }
export function viaInferred() { const log = inferred(); log.info(); }
export function viaMany() { many().filter((it) => it.info()); }
export function viaModule() { types.makeLogger().info(); types.shared.info(); }
";
    let infos = located_edges_of_tree(tree, &RelationshipType::Calls).into_iter();
    let infos = infos.filter(|edge| edge.ends_with(".info"));
    assert_eq!(
        infos.collect::<Vec<_>>(),
        [
            "use.ts#viaAlias -> types.ts#Logger.info",
            "use.ts#viaClass -> types.ts#Logger.info",
            "use.ts#viaConstant -> types.ts#Logger.info",
            "use.ts#viaCopy -> types.ts#Logger.info",
            "use.ts#viaElement -> types.ts#Logger.info",
            "use.ts#viaField -> types.ts#Logger.info",
            "use.ts#viaFunction -> types.ts#Logger.info",
            "use.ts#viaGetter -> clock.ts#Clock.info",
            "use.ts#viaInferred -> types.ts#Logger.info",
            "use.ts#viaInline -> types.ts#Logger.info",
            "use.ts#viaItems -> types.ts#Logger.info",
            "use.ts#viaLocal -> types.ts#Logger.info",
            "use.ts#viaLoop -> types.ts#Logger.info",
            "use.ts#viaMany -> types.ts#Logger.info",
            "use.ts#viaMap -> types.ts#Logger.info",
            "use.ts#viaMethod -> types.ts#Logger.info",
            "use.ts#viaModule -> types.ts#Logger.info",
            "use.ts#viaRenamed -> clock.ts#Clock.info",
            "use.ts#viaVariable -> types.ts#Logger.info"
        ]
    );
}

#[test]
fn a_python_value_is_of_the_type_its_module_writes() {
    let tree = "
=== app/models.py
from typing import Optional
from app.clock import Clock as Watch
class Usage:
    def total(self): pass
class Reply:
    usage: Usage
    watch: Optional[Watch] = None
    all: list[Usage]
    def __init__(self):
        self.made = Usage()
    def get(self) -> Usage: pass
    def every(self) -> dict[str, Usage]: pass
    @property
    def main(self) -> Usage: pass
def load() -> Reply: pass
def guess():
    return Usage()
shared = Usage()
LIMIT = Usage()
=== app/clock.py
class Clock:
    def total(self): pass
=== app/use.py
from app.models import Reply, load, guess, shared, LIMIT
from app import models
class Other:
    def total(self): pass
def field(r: Reply): r.usage.total()
def optional(r: Reply): r.watch.total()
def made(r: Reply): r.made.total()
def method(r: Reply): r.get().total()
def prop(r: Reply): r.main.total()
def local(r: Reply):
    u = r.get()
    u.total()
def item(r: Reply): r.all[0].total()
def loop(r: Reply):
    for u in r.all:
        u.total()
def listed(r: Reply): return [u.total() for u in r.all]
def named(r: Reply): r.every().get('a').total()
def function(): load().get().total()
def guessed(): guess().total()
def variable(): shared.total()
def constant(): LIMIT.total()
def module(): models.load().usage.total()
def created(): Reply().get().total()
class Sub(Reply):
    def own(self): self.usage.total()
";
    let totals = located_edges_of_tree(tree, &RelationshipType::Calls).into_iter();
    let totals = totals.filter(|edge| edge.ends_with(".total"));
    assert_eq!(
        totals.collect::<Vec<_>>(),
        [
            "app/use.py#Sub.own -> app/models.py#Usage.total",
            "app/use.py#constant -> app/models.py#Usage.total",
            "app/use.py#created -> app/models.py#Usage.total",
            "app/use.py#field -> app/models.py#Usage.total",
            "app/use.py#function -> app/models.py#Usage.total",
            "app/use.py#guessed -> app/models.py#Usage.total",
            "app/use.py#item -> app/models.py#Usage.total",
            "app/use.py#listed -> app/models.py#Usage.total",
            "app/use.py#local -> app/models.py#Usage.total",
            "app/use.py#loop -> app/models.py#Usage.total",
            "app/use.py#made -> app/models.py#Usage.total",
            "app/use.py#method -> app/models.py#Usage.total",
            "app/use.py#module -> app/models.py#Usage.total",
            "app/use.py#named -> app/models.py#Usage.total",
            "app/use.py#optional -> app/clock.py#Clock.total",
            "app/use.py#prop -> app/models.py#Usage.total",
            "app/use.py#variable -> app/models.py#Usage.total"
        ]
    );
}

#[test]
fn a_kotlin_value_is_of_the_type_its_class_writes() {
    let tree = "
=== qa/Reply.kt
package qa
class Usage { fun total() {} }
class Reply(val usage: Usage, val all: List<Usage>) {
    fun make(): Usage = usage
    val lazyOne by lazy { Usage() }
}
fun load(): Reply = TODO()
fun Reply.first(): Usage = usage
val shared = Usage()
=== qa/Bean.java
package qa;
public class Bean { public Usage getUsage() { return null; } }
=== qa/Use.kt
package qa.use
import qa.*
class Other { fun total() {} }
fun field(r: Reply) { r.usage.total() }
fun method(r: Reply) { r.make().total() }
fun lazy(r: Reply) { r.lazyOne.total() }
fun local(r: Reply) { val u = r.make(); u.total() }
fun function() { load().usage.total() }
fun extension(r: Reply) { r.first().total() }
fun bean(b: Bean) { b.usage.total() }
fun items(r: Reply) { r.all.forEach { it.total() } }
fun named(r: Reply) { r.all.filter { u -> u.total() } }
fun loop(r: Reply) { for (u in r.all) u.total() }
fun scoped(r: Reply) { r.usage?.let { it.total() } }
fun constant() { shared.total() }
";
    let totals = calls(tree).into_iter();
    let totals = totals.filter(|edge| edge.ends_with(".total"));
    assert_eq!(
        totals.collect::<Vec<_>>(),
        [
            "qa.use.bean -> qa.Usage.total",
            "qa.use.constant -> qa.Usage.total",
            "qa.use.extension -> qa.Usage.total",
            "qa.use.field -> qa.Usage.total",
            "qa.use.function -> qa.Usage.total",
            "qa.use.items -> qa.Usage.total",
            "qa.use.lazy -> qa.Usage.total",
            "qa.use.local -> qa.Usage.total",
            "qa.use.loop -> qa.Usage.total",
            "qa.use.method -> qa.Usage.total",
            "qa.use.named -> qa.Usage.total",
            "qa.use.scoped -> qa.Usage.total"
        ]
    );
}

#[test]
fn a_csharp_value_is_of_the_type_its_class_writes() {
    let tree = "
=== Reply.cs
using System.Collections.Generic;
namespace Qa;
public class Usage { public int Total() => 0; }
public partial class Reply {
    public Usage Usage { get; set; }
    public List<Usage> All { get; }
    public static Reply Load() => null;
}
=== Reply.Parts.cs
namespace Qa;
public partial class Reply { private Usage field; public Usage Make() => field; }
=== Use.cs
using Qa;
namespace App;
class Other { public int Total() => 0; }
class Use {
    int Field(Reply r) => r.Usage.Total();
    int Method(Reply r) => r.Make().Total();
    int Local(Reply r) { var u = r.Make(); return u.Total(); }
    int Static() => Reply.Load().Usage.Total();
    int Item(Reply r) => r.All[0].Total();
    void Loop(Reply r) { foreach (var u in r.All) { u.Total(); } }
    void Lambda(Reply r) { r.All.Where(u => u.Total() > 1); }
}
class Sub : Reply { int Own() => Usage.Total(); int OwnMethod() => Make().Total(); }
";
    let totals = calls(tree).into_iter();
    let totals = totals.filter(|edge| edge.ends_with(".Total"));
    assert_eq!(
        totals.collect::<Vec<_>>(),
        [
            "App.Sub.Own -> Qa.Usage.Total",
            "App.Sub.OwnMethod -> Qa.Usage.Total",
            "App.Use.Field -> Qa.Usage.Total",
            "App.Use.Item -> Qa.Usage.Total",
            "App.Use.Lambda -> Qa.Usage.Total",
            "App.Use.Local -> Qa.Usage.Total",
            "App.Use.Loop -> Qa.Usage.Total",
            "App.Use.Method -> Qa.Usage.Total",
            "App.Use.Static -> Qa.Usage.Total"
        ]
    );
}

#[test]
fn a_cpp_value_is_of_the_type_its_header_writes() {
    let tree = "
=== reply.h
#include <vector>
#include <memory>
namespace qa {
struct Usage { int total(); };
struct Reply {
    Usage usage;
    std::unique_ptr<Usage> held;
    std::vector<Usage *> all;
    Usage *make();
    static Reply *load();
};
Reply *load();
}
=== use.cpp
#include \"reply.h\"
using namespace qa;
struct Other { int total(); };
int Usage::total() { return 0; }
int Other::total() { return 0; }
int field(Reply *r) { return r->usage.total(); }
int held(Reply &r) { return r.held->total(); }
int method(Reply *r) { return r->make()->total(); }
int local(Reply *r) { auto *u = r->make(); return u->total(); }
int item(Reply *r) { return r->all[0]->total(); }
void loop(Reply *r) { for (auto *u : r->all) u->total(); }
int function() { return load()->usage.total(); }
int named() { return qa::Reply::load()->usage.total(); }
struct Sub : Reply { int own() { return usage.total(); } };
";
    let totals = calls(tree).into_iter();
    let totals = totals.filter(|edge| edge.ends_with("total"));
    assert_eq!(
        totals.collect::<Vec<_>>(),
        [
            "Sub::own -> qa::Usage::total",
            "field -> qa::Usage::total",
            "function -> qa::Usage::total",
            "held -> qa::Usage::total",
            "item -> qa::Usage::total",
            "local -> qa::Usage::total",
            "loop -> qa::Usage::total",
            "method -> qa::Usage::total",
            "named -> qa::Usage::total"
        ]
    );
}

/// Issue #240.
#[test]
fn an_alias_of_a_header_is_the_type_it_stands_for() {
    let tree = "
=== a.h
struct Motor { void start(); };
typedef struct Motor motor_t;
using Engine = Motor;
namespace eng { using Drive = Motor; struct Pool { typedef Motor Item; }; }
using Chained = Engine;
=== c.h
typedef struct pump { int size; } pump_t;
void pump_open(pump_t *pump);
=== b.cpp
#include \"a.h\"
struct Other { void start(); };
void Motor::start() {}
void Other::start() {}
void run(Engine* e, motor_t* m) { e->start(); m->start(); }
void in_namespace(eng::Drive *d) { d->start(); }
void in_class(eng::Pool::Item *i) { i->start(); }
void chained(Chained *c) { c->start(); }
void created() { Engine e; auto *m = new motor_t(); m->start(); }
";
    assert_eq!(
        calls(tree),
        [
            "chained -> Motor::start",
            "created -> Motor",
            "created -> Motor::start",
            "in_class -> Motor::start",
            "in_namespace -> Motor::start",
            "run -> Motor::start"
        ]
    );
}

/// An alias may lead, through a type of the repository, to more names than are
/// written where it is used: `Missing.Deep` for `Deep`.
#[test]
fn a_call_on_what_a_type_does_not_declare_is_no_other_call() {
    let tree = "
=== Outer.cs
namespace Qa;
public class Outer { }
public class One { public void Go() { } }
public class Two { public void Go() { } }
=== Use.cs
using Deep = Qa.Outer.Missing.Deep;
namespace Qa.App;
public class Use
{
    public void Alias() { Deep.Make().Go(); }
    public void Written() { Qa.Outer.Missing.Deep.Make().Go(); }
}
";
    assert_eq!(calls(tree), [""; 0]);
}

/// What a constant is may be told by a function of a third file.
#[test]
fn a_constant_is_what_a_function_of_another_file_gives() {
    let tree = "
=== a.ts
export class A { info() {} }
=== b.ts
export class B { info() {} }
=== types.ts
import { A as Logger } from './a';
export const make = () => new Logger();
export class Box { log = make(); }
=== again.ts
import { make, Box } from './types';
export const again = make();
export const box = new Box();
export const inner = box.log;
=== use.ts
import { again, box, inner } from './again';
export function viaOther() { again.info(); }
export function viaBox() { box.log.info(); }
export function viaInner() { inner.info(); }
=== models.py
class A:
    def total(self): pass
class B:
    def total(self): pass
def make(): return A()
=== again.py
from models import make
again = make()
=== use.py
from again import again
def via(): again.total()
";
    let on_values = calls(tree).into_iter();
    let on_values = on_values.filter(|edge| edge.starts_with("via"));
    assert_eq!(
        on_values.collect::<Vec<_>>(),
        [
            "via -> A.total",
            "viaBox -> A.info",
            "viaInner -> A.info",
            "viaOther -> A.info"
        ]
    );
}
