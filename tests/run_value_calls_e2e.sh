#!/usr/bin/env bash
# E2E tests: the calls made on values, and the names a file has from other
# modules. A call goes to the method of the type of the value, whatever other
# types declare one of that name, and to nothing when that type is unknown.
#
# Each language has a small tree: its edges are checked after a full index,
# then after each file is re-indexed alone.
#
# Usage: ./tests/run_value_calls_e2e.sh
# When KNOT_E2E_EXTERNAL_DB is set, the databases are expected to be already
# running.
set -eu

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; BLUE='\033[0;34m'; NC='\033[0m'
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/knot_bins.sh"
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
WORK_DIR=$(mktemp -d)

cleanup() {
    local exit_code=$?
    [ $exit_code -eq 0 ] || echo -e "\n${RED}Value calls E2E tests failed!${NC}"
    if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    fi
    rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Calls on Values E2E Tests${NC}"
echo -e "${BLUE}========================================${NC}"

if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "\n${YELLOW}Starting Docker containers...${NC}"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    docker compose -f "$COMPOSE_FILE" up -d --wait
    sleep 5
fi
knot_build_bins

export KNOT_NEO4J_URI="$E2E_NEO4J_URI" KNOT_NEO4J_USER="neo4j" KNOT_NEO4J_PASSWORD="e2e_test_password"
export KNOT_QDRANT_URL="$E2E_QDRANT_URL" KNOT_QDRANT_COLLECTION="knot_value_calls_e2e"

# The edges between the entities of $REPO, one a line, each as
# `<file>#<fqn> <TYPE> <file>#<fqn>` without the type of a call. A function is
# used by what hands it over (`register(handle)`).
edges() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$REPO'})-[r:CALLS|EXTENDS|REFERENCES]->(b:Entity)
        WHERE type(r) <> 'REFERENCES' OR toLower(b.kind) =~ '.*(function|method)'
        WITH a.file_path + '#' + a.fqn
             + CASE type(r) WHEN 'CALLS' THEN ' -> ' WHEN 'EXTENDS' THEN ' extends ' ELSE ' uses ' END
             + b.file_path + '#' + b.fqn AS edge
        RETURN DISTINCT edge ORDER BY edge"
}

# expect_edges <dir> <what> [file...] : the edges on stdin, after every run.
expect_edges() {
    local dir=$1 what=$2 expected
    shift 2
    expected=$(cat)
    scratch_expect_every_run "$WORK_DIR/$dir" "$REPO" edges "$expected" "$@"
    echo -e "${GREEN}✓ $what${NC}"
}

echo ""
echo "Test 1: what a TypeScript factory, an object or a package gives..."
REPO=qa-values-ts
mkdir -p "$WORK_DIR/ts/packages/db/src" "$WORK_DIR/ts/app"
cd "$WORK_DIR/ts"
cat > app/clock.ts <<'TS'
export function makeClock() {
  const start = () => tick();
  function stop() {}
  return { start, stop };
}
function tick() {}
export const useClock = () => makeClock();
TS
cat > app/api.ts <<'TS'
function halt() {}
export const api = { open() { api.close(); }, close() {}, stop: halt };
TS
# Same-named functions and methods nothing here calls.
cat > app/other.ts <<'TS'
export class Door { open() {} close() {} start() {} stop() {} push() {} query() {} }
export function start() {}
TS
printf '{ "name": "@qa/db", "exports": { ".": "./src/index.ts" } }\n' > packages/db/package.json
printf 'export * from "./pool";\n' > packages/db/src/index.ts
printf 'export class Pool { query() {} }\nexport function connect(): Pool { return new Pool(); }\n' > packages/db/src/pool.ts
cat > app/main.ts <<'TS'
import { makeClock, useClock } from "./clock";
import { api } from "./api";
import { connect } from "@qa/db";
import { start } from "react";

export function viaFactory() { const clock = makeClock(); clock.start(); }
export function viaWrapper() { const { stop } = useClock(); stop(); }
export function viaObject() { api.open(); api.stop(); }
export function viaPackage() { connect(); }
export function outside(items: string[]) { start(); items.push("a"); }
TS
expect_edges ts "factories, wrappers, objects and packages are followed" app/main.ts app/clock.ts app/api.ts packages/db/src/pool.ts <<'EDGES'
app/api.ts#open -> app/api.ts#close
app/clock.ts#makeClock -> app/clock.ts#tick
app/clock.ts#start -> app/clock.ts#tick
app/clock.ts#useClock -> app/clock.ts#makeClock
app/main.ts#viaFactory -> app/clock.ts#makeClock
app/main.ts#viaFactory -> app/clock.ts#start
app/main.ts#viaObject -> app/api.ts#halt
app/main.ts#viaObject -> app/api.ts#open
app/main.ts#viaPackage -> packages/db/src/pool.ts#connect
app/main.ts#viaWrapper -> app/clock.ts#stop
app/main.ts#viaWrapper -> app/clock.ts#useClock
packages/db/src/pool.ts#connect -> packages/db/src/pool.ts#Pool
EDGES

# main.ts, unchanged, follows the function the object names.
cat > app/api.ts <<'TS'
function halt() {}
function pause() {}
export const api = { open() { api.close(); }, close() {}, stop: pause };
TS
scratch_index "$WORK_DIR/ts" "$REPO"
scratch_expect "$(edges | grep viaObject)" "app/main.ts#viaObject -> app/api.ts#open
app/main.ts#viaObject -> app/api.ts#pause" "calls of an object given another function"
echo -e "${GREEN}✓ An unchanged caller follows the function an object names${NC}"

echo ""
echo "Test 2: what a Python package gives from its modules..."
REPO=qa-values-py
mkdir -p "$WORK_DIR/py/app/gen"
cd "$WORK_DIR/py"
printf 'from .generator import add\nfrom .more import *\n' > app/gen/__init__.py
printf 'def add(x):\n    pass\n' > app/gen/generator.py
printf 'def extra():\n    pass\n\ndef add_all():\n    pass\n' > app/gen/more.py
cat > app/repo.py <<'PY'
class Repo:
    LIMIT = 3

    def find(self):
        pass


class Door:
    def find(self):
        pass

    def add(self):
        pass
PY
cat > app/main.py <<'PY'
import app.gen as gen
from app.repo import Repo

try:
    from fast import load
except ImportError:
    def load():
        pass


class Service:
    def __init__(self, repo: Repo):
        self.repo = repo

    def run(self):
        self.repo.find()
        gen.add(1)
        gen.extra()
        load()
PY
expect_edges py "packages, typed attributes and import fallbacks are followed" app/main.py app/gen/generator.py app/gen/__init__.py app/repo.py <<'EDGES'
app/main.py#Service.run -> app/gen/generator.py#add
app/main.py#Service.run -> app/gen/more.py#extra
app/main.py#Service.run -> app/main.py#load
app/main.py#Service.run -> app/repo.py#Repo.find
EDGES

echo ""
echo "Test 3: a nested type of Java that its outer type inherits..."
REPO=qa-values-java
mkdir -p "$WORK_DIR/java/qa/a" "$WORK_DIR/java/qa/b" "$WORK_DIR/java/qa/c"
cd "$WORK_DIR/java"
printf 'package qa.a;\npublic abstract class Prompt {\n  protected static class Base<T> {\n    T name(String m) { return null; }\n    void check() {}\n  }\n}\n' > qa/a/Prompt.java
printf 'package qa.b;\npublic abstract class Core {\n  protected static class Base<T> {\n    T name(String m) { return null; }\n    void check() {}\n  }\n}\n' > qa/b/Core.java
cat > qa/c/Sync.java <<'JAVA'
package qa.c;

import qa.b.Core;

public class Sync extends Core {
  public static Builder builder() { return new Builder(); }

  public static class Builder extends Base<Builder> {
    public Sync build() { check(); return null; }
  }
}
JAVA
printf 'package qa.c;\n\nclass Use {\n  void go() { Sync.builder().name("m").build(); }\n}\n' > qa/c/Use.java
expect_edges java "a builder is followed to the class its outer type inherits" qa/c/Use.java qa/c/Sync.java qa/b/Core.java <<'EDGES'
qa/c/Sync.java#qa.c.Sync extends qa/b/Core.java#qa.b.Core
qa/c/Sync.java#qa.c.Sync.Builder extends qa/b/Core.java#qa.b.Core.Base
qa/c/Sync.java#qa.c.Sync.Builder.build -> qa/b/Core.java#qa.b.Core.Base.check
qa/c/Sync.java#qa.c.Sync.builder -> qa/c/Sync.java#qa.c.Sync.Builder
qa/c/Use.java#qa.c.Use.go -> qa/b/Core.java#qa.b.Core.Base.name
qa/c/Use.java#qa.c.Use.go -> qa/c/Sync.java#qa.c.Sync.Builder.build
qa/c/Use.java#qa.c.Use.go -> qa/c/Sync.java#qa.c.Sync.builder
EDGES

echo ""
echo "Test 4: Kotlin the grammar misreads..."
REPO=qa-values-kt
mkdir -p "$WORK_DIR/kt"
cat > "$WORK_DIR/kt/Door.kt" <<'KT'
package qa

class Door {
    fun close(hard: Boolean): Boolean = true
    fun open(file: String) = file
}

class Window {
    fun close(hard: Boolean): Boolean = false
}
KT
cat > "$WORK_DIR/kt/Main.kt" <<'KT'
package qa

class Main(private val door: Door) {
    val data = $$"$literal"
    fun shut(): Boolean = !door.close(true) && !ready(1)
    private fun ready(n: Int): Boolean { open(data) ; return n > 0 } }

fun open(file: String) = Door().open(file)
KT
expect_edges kt "negated calls, soft keywords and a member on the last line are read" Main.kt Door.kt <<'EDGES'
Main.kt#qa.Main.ready -> Main.kt#qa.open
Main.kt#qa.Main.shut -> Door.kt#qa.Door.close
Main.kt#qa.Main.shut -> Main.kt#qa.Main.ready
Main.kt#qa.open -> Door.kt#qa.Door
Main.kt#qa.open -> Door.kt#qa.Door.open
EDGES

echo ""
echo "Test 5: C++ classes, namespaces and macros..."
REPO=qa-values-cpp
mkdir -p "$WORK_DIR/cpp"
cat > "$WORK_DIR/cpp/motor.hpp" <<'CPP'
#pragma once
#define API __attribute__((visibility("default")))
#define CHECK(x) do { if (!(x)) report(); } while (0)
void report();
namespace eng::core {
class API Base {
 public:
  void start();
  Base* self();
};
class Motor : public Base {
 public:
  explicit Motor(int size);
  API void run() noexcept;
};
}
namespace other {
struct Base { void start(); };
}
CPP
cat > "$WORK_DIR/cpp/motor.cpp" <<'CPP'
#include "motor.hpp"
void report() {}
namespace eng::core {
void Base::start() {}
Base* Base::self() { return this; }
Motor::Motor(int size) {}
void Motor::run() noexcept {
  start();
  CHECK(self());
}
}
CPP
cat > "$WORK_DIR/cpp/main.cpp" <<'CPP'
#include "motor.hpp"
using namespace eng::core;
int main() {
  Motor motor(3);
  motor.run();
  motor.start();
  return 0;
}
CPP
expect_edges cpp "inherited members, constructors and macros are found" main.cpp motor.cpp <<'EDGES'
main.cpp#main -> motor.cpp#eng::core::Base::start
main.cpp#main -> motor.cpp#eng::core::Motor::Motor
main.cpp#main -> motor.cpp#eng::core::Motor::run
motor.cpp#eng::core::Motor::run -> motor.cpp#eng::core::Base::self
motor.cpp#eng::core::Motor::run -> motor.cpp#eng::core::Base::start
motor.cpp#eng::core::Motor::run -> motor.hpp#CHECK
motor.hpp#CHECK -> motor.hpp#report
motor.hpp#eng::core::Base -> motor.hpp#API
motor.hpp#eng::core::Motor extends motor.hpp#eng::core::Base
motor.hpp#eng::core::Motor::run -> motor.hpp#API
EDGES

echo ""
echo "Test 6: Rust paths, and names of no crate of the index..."
REPO=qa-values-rs
mkdir -p "$WORK_DIR/rs/src"
cd "$WORK_DIR/rs"
printf '[package]\nname = "qa-rs"\nversion = "0.1.0"\nedition = "2024"\n' > Cargo.toml
printf 'pub mod store;\npub mod other;\npub mod app;\npub mod prelude {\n    pub use crate::store::*;\n}\n' > src/lib.rs
printf 'pub struct Disk;\nimpl Disk {\n    pub fn open(&self) {}\n}\npub trait Store {\n    fn load(&self) { self.check(); }\n    fn check(&self) {}\n}\nimpl Store for Disk {}\npub fn spawn() {}\n' > src/store.rs
printf 'pub struct Tape;\nimpl Tape {\n    pub fn open(&self) {}\n    pub fn load(&self) {}\n}\npub fn helper() {}\n' > src/other.rs
printf 'use crate::prelude::*;\nuse tokio::spawn;\n\npub fn run(disk: &Disk) {\n    disk.open();\n    disk.load();\n    spawn();\n    crate::other::helper();\n}\n' > src/app.rs
expect_edges rs "globs, traits and paths lead to what the compiler finds" src/app.rs src/store.rs <<'EDGES'
src/app.rs#qa_rs::app::run -> src/other.rs#qa_rs::other::helper
src/app.rs#qa_rs::app::run -> src/store.rs#qa_rs::store::Disk::open
src/app.rs#qa_rs::app::run -> src/store.rs#qa_rs::store::Store::load
src/store.rs#qa_rs::store::Store::load -> src/store.rs#qa_rs::store::Store::check
EDGES

echo ""
echo "Test 7: sources that are not plain UTF-8..."
REPO=qa-values-enc
mkdir -p "$WORK_DIR/enc"
cd "$WORK_DIR/enc"
printf 'class Wide {\n    void Run() { Helper.Go(); }\n}\n' | iconv -f UTF-8 -t UTF-16 > Wide.cs
printf 'class Helper {\n    public static void Go() {} // \000 \377\n}\n' > Helper.cs
scratch_index "$WORK_DIR/enc" "$REPO" --clean
scratch_expect "$(edges)" "Wide.cs#Wide.Run -> Helper.cs#Helper.Go" "a UTF-16 file and one with a NUL byte"
echo -e "${GREEN}✓ UTF-16 sources and sources with invalid bytes are indexed${NC}"

echo ""
echo "Test 8: the types the files of a Java, Kotlin or Groovy repository write (#235)..."
REPO=qa-values-jvm-types
mkdir -p "$WORK_DIR/jvmtypes"
cd "$WORK_DIR/jvmtypes"
cat > Usage.java <<'SRC'
package qa;
public class Usage { public int total() { return 0; } }
SRC
cat > Other.java <<'SRC'
package qa;
public class Other { public int total() { return 0; } }
SRC
cat > Base.java <<'SRC'
package qa;
import java.util.List;
class Base { protected List<Usage> all; public Usage older() { return null; } }
SRC
cat > Reply.java <<'SRC'
package qa;
public class Reply extends Base { public Usage getUsage() { return null; } public String getName() { return null; } }
SRC
cat > Use.java <<'SRC'
package qa;
class Use {
    int go(Reply r) { return r.getUsage().total(); }
    int inherited(Reply r) { var u = r.older(); return u.total(); }
    void each(Reply r) { r.all.forEach(it -> it.total()); }
    int none(Reply r) { return r.getName().total(); }
}
SRC
cat > Use.kt <<'SRC'
package qa.k
import qa.*
fun property(r: Reply) { r.usage.total() }
SRC
cat > Use.groovy <<'SRC'
package qa.g
import qa.*
class Use { def go(Reply r) { r.usage.total() } }
SRC
expect_edges jvmtypes "a value has the type its class writes" Use.java Reply.java Base.java Use.kt Use.groovy <<'EDGES'
Reply.java#qa.Reply extends Base.java#qa.Base
Use.groovy#qa.g.Use.go -> Usage.java#qa.Usage.total
Use.java#qa.Use.each -> Usage.java#qa.Usage.total
Use.java#qa.Use.go -> Reply.java#qa.Reply.getUsage
Use.java#qa.Use.go -> Usage.java#qa.Usage.total
Use.java#qa.Use.inherited -> Base.java#qa.Base.older
Use.java#qa.Use.inherited -> Usage.java#qa.Usage.total
Use.java#qa.Use.none -> Reply.java#qa.Reply.getName
Use.kt#qa.k.property -> Usage.java#qa.Usage.total
EDGES

echo ""
echo "Test 9: the types the modules of a TypeScript and a Python repository write (#235)..."
REPO=qa-values-module-types
mkdir -p "$WORK_DIR/modtypes"
cd "$WORK_DIR/modtypes"
cat > types.ts <<'SRC'
export class Logger { info() {} }
export interface Options { log: Logger; all: Logger[] }
export const shared = new Logger();
export const make = () => new Logger();
SRC
cat > use.ts <<'SRC'
import { Logger, Options, shared, make } from "./types";
export class Other { info() {} }
export function viaField(o: Options) { o.log.info(); }
export function viaElement(all: Logger[]) { all[0].info(); all.forEach((it) => it.info()); }
export function viaLoop(o: Options) { for (const it of o.all) it.info(); }
export function viaConstant() { shared.info(); }
export function viaFunction() { const log = make(); log.info(); }
SRC
cat > models.py <<'SRC'
class Usage:
    def total(self): pass

class Reply:
    items: list[Usage]
    def __init__(self):
        self.usage = Usage()
    def load(self) -> "Usage": pass
SRC
cat > use.py <<'SRC'
from models import Reply

class Other:
    def total(self): pass

def field(r: Reply):
    r.usage.total()

def method(r: Reply):
    r.load().total()

def loop(r: Reply):
    for item in r.items:
        item.total()
SRC
expect_edges modtypes "fields, results, items and constants have their type" use.ts types.ts use.py models.py <<'EDGES'
models.py#Reply.__init__ -> models.py#Usage
types.ts#make -> types.ts#Logger
types.ts#shared -> types.ts#Logger
use.py#field -> models.py#Usage.total
use.py#loop -> models.py#Usage.total
use.py#method -> models.py#Reply.load
use.py#method -> models.py#Usage.total
use.ts#viaConstant -> types.ts#Logger.info
use.ts#viaElement -> types.ts#Logger.info
use.ts#viaField -> types.ts#Logger.info
use.ts#viaFunction -> types.ts#Logger.info
use.ts#viaFunction -> types.ts#make
use.ts#viaLoop -> types.ts#Logger.info
EDGES

echo ""
echo "Test 10: the types of C# and C++ files, and the names headers give them (#235, #240)..."
REPO=qa-values-c-types
mkdir -p "$WORK_DIR/cstypes"
cd "$WORK_DIR/cstypes"
cat > Reply.cs <<'SRC'
namespace Qa;
public class Usage { public int Total() => 0; }
public partial class Reply { public Usage Usage { get; set; } }
SRC
cat > Use.cs <<'SRC'
namespace App;
using Qa;
class Other { public int Total() => 0; }
class Use { int Go(Reply r) => r.Usage.Total(); }
SRC
cat > motor.h <<'SRC'
struct Motor { void start(); };
struct Car { Motor motor; Motor *spare(); };
typedef struct Motor motor_t;
using Engine = Motor;
SRC
cat > run.cpp <<'SRC'
#include "motor.h"
struct Other { void start(); };
void Motor::start() {}
void Other::start() {}
void run(Engine *e, motor_t *m) { e->start(); m->start(); }
void drive(Car &car) { car.motor.start(); car.spare()->start(); }
SRC
cat > old.c <<'SRC'
int before(void) { return 1; }
main(argc, argv)
char **argv;
{
    before();
}
SRC
expect_edges cstypes "members and other names of types are followed" Use.cs Reply.cs run.cpp motor.h old.c <<'EDGES'
Use.cs#App.Use.Go -> Reply.cs#Qa.Usage.Total
old.c#main -> old.c#before
run.cpp#drive -> motor.h#Car::spare
run.cpp#drive -> run.cpp#Motor::start
run.cpp#run -> run.cpp#Motor::start
EDGES

echo ""
echo "Test 11: a function handed over is used by who gives it (#237)..."
REPO=qa-values-passed
mkdir -p "$WORK_DIR/passed"
cd "$WORK_DIR/passed"
cat > a.c <<'SRC'
void reg(void (*f)(void)) {}
void handle_c(void) {}
void init_c(void) { reg(handle_c); }
SRC
cat > a.py <<'SRC'
def reg_py(f):
    pass

def handle_py():
    pass

def init_py():
    reg_py(handle_py)

def local_py(handle_py):
    reg_py(handle_py)
SRC
cat > A.kt <<'SRC'
package qa
fun regKt(f: () -> Unit) {}
fun handleKt() {}
fun initKt() { regKt(::handleKt) }
SRC
cat > Page.cs <<'SRC'
class Bus { public event System.Action Done; public void Register(string n, System.Action a) {} }
class Page {
    void Init(Bus bus) { bus.Done += OnDone; bus.Register("a", Handle); }
    void OnDone() {}
    void Handle() {}
}
SRC
expect_edges passed "C, Python, Kotlin and C# give the edge" a.c a.py A.kt Page.cs <<'EDGES'
A.kt#qa.initKt -> A.kt#qa.regKt
A.kt#qa.initKt uses A.kt#qa.handleKt
Page.cs#Page.Init -> Page.cs#Bus.Register
Page.cs#Page.Init uses Page.cs#Page.Handle
Page.cs#Page.Init uses Page.cs#Page.OnDone
a.c#init_c -> a.c#reg
a.c#init_c uses a.c#handle_c
a.py#init_py -> a.py#reg_py
a.py#init_py uses a.py#handle_py
a.py#local_py -> a.py#reg_py
EDGES

echo ""
echo "Test 12: the functions of JavaScript objects and prototypes (#236)..."
REPO=qa-values-objects
mkdir -p "$WORK_DIR/objects"
cd "$WORK_DIR/objects"
cat > nav.js <<'SRC'
export const nav = { back: () => { go(); }, next: function () { go(); } };
function go() {}
export function Pump() {}
Pump.prototype.start = function () { go(); };
SRC
cat > run.js <<'SRC'
import { nav, Pump } from "./nav";
export function run() { nav.back(); new Pump().start(); }
SRC
cat > view.tsx <<'SRC'
declare function boot(): void;
function onSave() {}
export function View() { boot(); return <button onClick={onSave}>x</button>; }
export class Page { store = { open() {} }; }
SRC
expect_edges objects "each is an entity with its callers" run.js nav.js view.tsx <<'EDGES'
nav.js#Pump.start -> nav.js#go
nav.js#back -> nav.js#go
nav.js#next -> nav.js#go
run.js#<module> uses nav.js#Pump
run.js#run -> nav.js#Pump
run.js#run -> nav.js#Pump.start
run.js#run -> nav.js#back
view.tsx#View -> view.tsx#boot
view.tsx#View -> view.tsx#onSave
EDGES

echo ""
echo "Test 13: the members of a Kotlin object expression (#239)..."
REPO=qa-values-kt-object
mkdir -p "$WORK_DIR/ktobject"
cd "$WORK_DIR/ktobject"
cat > Page.kt <<'SRC'
package qb
interface Task { fun run() }
class Page {
    fun start() {
        val job = object : Task { override fun run() { stop() } }
        job.run()
    }
    fun stop() {}
}
SRC
expect_edges ktobject "they are of the object, and alone in calling what they call" Page.kt <<'EDGES'
Page.kt#qb.Page.start -> Page.kt#qb.Task.run
Page.kt#qb.Page.start.<anonymous@5>.run -> Page.kt#qb.Page.stop
EDGES

echo ""
echo "Test 14: a Rust value of a type of another crate (#238)..."
REPO=qa-values-rs-types
mkdir -p "$WORK_DIR/rsvalues/src"
cd "$WORK_DIR/rsvalues"
cat > Cargo.toml <<'SRC'
[package]
name = "qa-rs-types"
version = "0.1.0"
edition = "2024"
SRC
cat > src/lib.rs <<'SRC'
pub struct Token;
impl Token { pub fn kind(&self) {} }
pub struct Tree { pub tokens: Vec<Token> }
pub fn walk() { for node in tree() { node.kind(); } }
fn tree() -> Vec<tree_sitter::Node<'static>> { Vec::new() }
pub fn own(tree: &Tree) { for token in &tree.tokens { token.kind(); } }
fn reg(f: fn()) {}
fn handle() {}
pub fn init() { reg(handle); }
SRC
expect_edges rsvalues "it calls none of the repository, an item of a Vec does" src/lib.rs <<'EDGES'
src/lib.rs#qa_rs_types::init -> src/lib.rs#qa_rs_types::reg
src/lib.rs#qa_rs_types::init uses src/lib.rs#qa_rs_types::handle
src/lib.rs#qa_rs_types::own -> src/lib.rs#qa_rs_types::Token::kind
src/lib.rs#qa_rs_types::walk -> src/lib.rs#qa_rs_types::tree
EDGES

echo ""
echo "Test 15: a type of another language hides none and is none (#245)..."
REPO=qa-values-homonyms
mkdir -p "$WORK_DIR/homonyms"
cd "$WORK_DIR/homonyms"
printf 'namespace Qa;\npublic class Usage { public int Total() => 0; }\n' > Usage.cs
printf 'namespace Qa;\npublic class Reply { public Usage Item; }\n' > Reply.cs
printf 'namespace Qa;\npublic class Other { public int Total() => 0; }\n' > Other.cs
cat > Use.cs <<'SRC'
using Qa;
namespace App;
class Use {
    void Make() { new Usage(); }
    int Go(Reply r) => r.Item.Total();
}
class Sub : Usage { }
SRC
printf 'public class Motor { public static void start() {} }\n' > Motor.java
printf 'class Car extends Motor { void go() { Motor.start(); } }\n' > Car.java
# Same-named types nothing here names.
printf 'export class Usage { Total() {} }\nexport class Motor { start() {} }\n' > a.ts
printf 'class Reply:\n    pass\nclass Motor:\n    def start(self): pass\n' > a.py
printf 'struct Usage { int a; };\n' > a.h
expect_edges homonyms "C# and Java types are bound within their languages" Use.cs Usage.cs Car.java a.ts a.py <<'EDGES'
Car.java#Car extends Motor.java#Motor
Car.java#Car.go -> Motor.java#Motor.start
Use.cs#App.Sub extends Usage.cs#Qa.Usage
Use.cs#App.Use.Go -> Usage.cs#Qa.Usage.Total
Use.cs#App.Use.Make -> Usage.cs#Qa.Usage
EDGES

echo ""
echo "Test 16: an object has its methods and none of its siblings' (#246, #247)..."
REPO=qa-values-js-objects
mkdir -p "$WORK_DIR/jsobjects"
cd "$WORK_DIR/jsobjects"
cat > parts.ts <<'SRC'
import { lib } from "some-library";
import { base } from "./base";
export const pump = { start() {}, stop() {} };
export const valve = { ...lib, stop() {} };
export const made = { ...base };
export class Page { store = { open() {} }; other = { open() {}, shut() {} }; }
export function inFile(p: Page) { p.store.open(); p.store.shut(); }
SRC
printf 'export const base = { join() {} };\n' > base.ts
cat > use.ts <<'SRC'
import { made, valve, Page } from "./parts";
export function useObject() { valve.start(); valve.stop(); }
export function useSpread() { made.join(); made.start(); }
export function useField(p: Page) { p.other.open(); }
SRC
cat > proto.js <<'SRC'
function Pump() {}
function Valve() {}
function Fan() {}
Pump.prototype.run = function () {};
Fan.prototype = Object.create(Pump.prototype);
function useProto() { new Valve().run(); }
function useInherited() { new Fan().run(); }
SRC
expect_edges jsobjects "objects, fields and prototypes are told apart" use.ts parts.ts base.ts proto.js <<'EDGES'
parts.ts#inFile -> parts.ts#Page.store.open
proto.js#useInherited -> proto.js#Fan
proto.js#useInherited -> proto.js#Pump.run
proto.js#useProto -> proto.js#Valve
use.ts#useField -> parts.ts#Page.other.open
use.ts#useObject -> parts.ts#stop
use.ts#useSpread -> base.ts#join
EDGES

echo ""
echo "Test 17: a function that inherits has none of a third one's methods (#253)..."
REPO=qa-values-js-inheriting
mkdir -p "$WORK_DIR/inheriting"
cd "$WORK_DIR/inheriting"
cat > kids.js <<'SRC'
const events = require("events");
const Emitter = events.EventEmitter;
function Valve() {}
Valve.prototype.pour = function () {};
function Child() {}
Child.prototype = Object.create(Valve.prototype);
function Gate() {}
util.inherits(Gate, Emitter);
Gate.prototype.shut = function () {};
function Sibling() {}
Sibling.prototype.run = function () {};
function useChild() { new Child().run(); new Child().pour(); }
function useGate() { new Gate().run(); new Gate().shut(); }
function useSibling() { new Sibling().run(); }
const held = new Child();
module.exports = { held };
SRC
cat > kinds.js <<'SRC'
export function Base() {}
Base.prototype = {
  open() {},
  close() {},
};
export function Spare() {}
Spare.prototype = { walk() {} };
SRC
cat > near.js <<'SRC'
import { Base, Spare } from "./kinds";
import { held } from "./kids";
function Near() {}
Near.prototype = Object.assign(Object.create(Base.prototype), { close() {}, doors: { open() {} } });
function useNear() { new Near().open(); new Near().close(); new Near().walk(); }
function useSpare() { new Spare().walk(); new Spare().open(); }
function useHeld() { held.pour(); held.run(); }
SRC
cat > fault.js <<'SRC'
function Fault() {}
util.inherits(Fault, Error);
function useFault() { new Fault().describe(); }
SRC
printf 'class Error:\n    def describe(self): pass\n' > errors.py
expect_edges inheriting "a parent, of another file or of a package, is not a sibling" kids.js kinds.js near.js fault.js errors.py <<'EDGES'
fault.js#<module> -> fault.js#Fault
fault.js#useFault -> fault.js#Fault
kids.js#<module> -> kids.js#Gate
kids.js#held -> kids.js#Child
kids.js#useChild -> kids.js#Child
kids.js#useChild -> kids.js#Valve.pour
kids.js#useGate -> kids.js#Gate
kids.js#useGate -> kids.js#Gate.shut
kids.js#useSibling -> kids.js#Sibling
kids.js#useSibling -> kids.js#Sibling.run
near.js#<module> uses kinds.js#Base
near.js#<module> uses kinds.js#Spare
near.js#useHeld -> kids.js#Valve.pour
near.js#useNear -> kinds.js#open
near.js#useNear -> near.js#Near
near.js#useNear -> near.js#close
near.js#useSpare -> kinds.js#Spare
near.js#useSpare -> kinds.js#walk
EDGES

echo ""
echo "Test 18: a Python decorator is called on its object (#267)..."
REPO=qa-values-py-decorators
mkdir -p "$WORK_DIR/decorators"
cd "$WORK_DIR/decorators"
printf 'def delete(key):\n    return key\n\nclass Encoder:\n    def default(self, value):\n        return value\n' > store.py
cat > registry.py <<'SRC'
class Registry:
    def register(self, name):
        return name

class Homonym:
    def register(self, name):
        return name

def traced(function):
    return function

SHARED = Registry()
SRC
cat > api.py <<'SRC'
import attr
import registry
from fastapi import APIRouter
from registry import SHARED, traced
from store import delete

router = APIRouter()

@router.delete("/items")
def drop_items():
    return None

@SHARED.register("a")
def registered():
    return 1

@registry.traced
def through_module():
    return 2

@traced
def by_name():
    return 3

class Box:
    own = attr.ib()

    @own.default
    def _own(self):
        return []

    @property
    def delete(self):
        return None

    @delete.setter
    def delete(self, value):
        pass
SRC
expect_edges decorators "a decorator of a package is no function of the file" api.py registry.py store.py <<'EDGES'
api.py#<module> -> registry.py#Registry.register
api.py#<module> uses registry.py#traced
api.py#by_name -> registry.py#traced
api.py#registered -> registry.py#Registry.register
api.py#through_module -> registry.py#traced
registry.py#SHARED -> registry.py#Registry
EDGES

echo ""
echo "Test 19: what a Python context manager yields, and Self (#262, #268)..."
REPO=qa-values-py-annotations
mkdir -p "$WORK_DIR/annotations"
cd "$WORK_DIR/annotations"
cat > store.py <<'SRC'
from contextlib import asynccontextmanager, contextmanager
from typing import AsyncIterator, Generator, Iterator, Self

class Repo:
    def persist(self): pass

class Query:
    def narrow(self, key) -> Self:
        return self

    def fetch(self): pass

class Special(Query):
    def fetch(self): pass

class Homonym:
    def persist(self): pass
    def fetch(self): pass

@contextmanager
def opened() -> Iterator[Repo]:
    yield Repo()

class Pool:
    @contextmanager
    def session(self) -> Generator[Repo, None, None]:
        yield Repo()

    @asynccontextmanager
    async def far(self) -> AsyncIterator["Repo"]:
        yield Repo()

def here():
    with opened() as h:
        h.persist()
SRC
cat > use.py <<'SRC'
from store import Pool, Query, Special, opened

def of_function():
    with opened() as h:
        h.persist()

def of_method(pool: Pool):
    with pool.session() as h:
        h.persist()

async def of_async(pool: Pool):
    async with pool.far() as h:
        h.persist()

def fluent():
    q = Query().narrow(1)
    q.narrow(2).fetch()

def of_subclass():
    Special().narrow(1).fetch()
SRC
expect_edges annotations "with and a fluent method keep the type of their value" use.py store.py <<'EDGES'
store.py#Pool.far -> store.py#Repo
store.py#Pool.session -> store.py#Repo
store.py#Special extends store.py#Query
store.py#here -> store.py#Repo.persist
store.py#here -> store.py#opened
store.py#opened -> store.py#Repo
use.py#fluent -> store.py#Query
use.py#fluent -> store.py#Query.fetch
use.py#fluent -> store.py#Query.narrow
use.py#of_async -> store.py#Pool.far
use.py#of_async -> store.py#Repo.persist
use.py#of_function -> store.py#Repo.persist
use.py#of_function -> store.py#opened
use.py#of_method -> store.py#Pool.session
use.py#of_method -> store.py#Repo.persist
use.py#of_subclass -> store.py#Query.narrow
use.py#of_subclass -> store.py#Special
use.py#of_subclass -> store.py#Special.fetch
EDGES

echo ""
echo "Test 20: a Python function imports names for itself (#269)..."
REPO=qa-values-py-imports
mkdir -p "$WORK_DIR/imports"
cd "$WORK_DIR/imports"
for module in alpha gamma; do
    printf 'class Repo:\n    def find(self): pass\n\ndef main():\n    return 1\n\ndef make():\n    return Repo()\n' > $module.py
done
cat > cli.py <<'SRC'
from gamma import main

def uses_module_import():
    return main()

def uses_local_import():
    from alpha import main
    return main()

def another():
    from alpha import main as run
    run()

def nested():
    from alpha import main
    def inner():
        return main()
    return inner
SRC
cat > lazy.py <<'SRC'
class Page:
    def __init__(self):
        from alpha import Repo, make
        self.repo = Repo()
        self.made = make()

    def go(self):
        self.repo.find()

    def of_made(self):
        self.made.find()

def client():
    from gamma import make
    return make()
SRC
printf 'from lazy import Page, client\n\ndef of_field(page: Page):\n    page.made.find()\n\ndef of_client():\n    client().find()\n' > use.py
expect_edges imports "the import of one function changes nothing for the others" cli.py lazy.py use.py alpha.py <<'EDGES'
alpha.py#make -> alpha.py#Repo
cli.py#another -> alpha.py#main
cli.py#inner -> alpha.py#main
cli.py#nested -> alpha.py#main
cli.py#nested uses cli.py#inner
cli.py#uses_local_import -> alpha.py#main
cli.py#uses_module_import -> gamma.py#main
gamma.py#make -> gamma.py#Repo
lazy.py#Page.__init__ -> alpha.py#Repo
lazy.py#Page.__init__ -> alpha.py#make
lazy.py#Page.go -> alpha.py#Repo.find
lazy.py#Page.of_made -> alpha.py#Repo.find
lazy.py#client -> gamma.py#make
use.py#of_client -> gamma.py#Repo.find
use.py#of_client -> lazy.py#client
use.py#of_field -> alpha.py#Repo.find
EDGES
# lazy.py and use.py, unchanged, follow what the functions they import give.
printf 'from alpha import Repo\n\ndef main():\n    return 1\n\ndef make():\n    return Repo()\n' > gamma.py
scratch_index "$WORK_DIR/imports" "$REPO"
scratch_expect "$(edges | grep of_client)" "use.py#of_client -> alpha.py#Repo.find
use.py#of_client -> lazy.py#client" "calls on what a function makes with a name it imports"
echo -e "${GREEN}✓ An unchanged caller follows what such a name gives${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All value calls E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
