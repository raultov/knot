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
# `<file>#<fqn> <TYPE> <file>#<fqn>` without the type of a call.
edges() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$REPO'})-[r:CALLS|EXTENDS]->(b:Entity)
        WITH a.file_path + '#' + a.fqn + CASE type(r) WHEN 'CALLS' THEN ' -> ' ELSE ' extends ' END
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
app/api.ts#api -> app/api.ts#close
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
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All value calls E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
