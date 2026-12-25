#!/usr/bin/env bash
# E2E Integration Test Script for JavaScript Support in knot
#
# This script tests JavaScript-specific features:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes JavaScript test files (alias + import fixtures)
# 3. Queries via MCP to validate JavaScript entity extraction
# 4. Tests class, import/require, alias resolution, circular dependency handling
# 5. Cleans up containers and data
#
# Usage: ./tests/run_javascript_e2e.sh
# Requirements: docker, docker-compose

set -e  # Exit on error
set -u  # Exit on undefined variable

# Color output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Configuration
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/knot_bins.sh"
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/javascript"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_javascript_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_javascript_e2e_test"
REPO_NAME="javascript_e2e_test_repo"

# Timeout settings
TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

# Export common env for the knot binaries
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot JavaScript E2E Integration Test${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}JavaScript E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up JavaScript E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

# Register cleanup on script exit
trap cleanup EXIT INT TERM

# Step 1: Start Docker containers (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for JavaScript E2E test...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    docker compose -f "$COMPOSE_FILE" up -d
else
    echo -e "${YELLOW}[1/5] Skipping Docker start (KNOT_E2E_EXTERNAL_DB set; expecting shared DB)${NC}"
fi

# Step 2: Wait for services to be ready (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[2/5] Skipping wait (KNOT_E2E_EXTERNAL_DB set; orchestrator manages readiness)${NC}"
else
    echo -e "${YELLOW}[2/5] Waiting for services to be ready...${NC}"

    wait_for_port() {
        local port=$1
        local service=$2
        local container=$3
        local elapsed=0

        echo -n "Waiting for $service"
        while true; do
            if [ "$service" = "Neo4j" ]; then
                local status
                status=$(docker inspect --format='{{.State.Health.Status}}' "$container" 2>/dev/null || echo "starting")
                if [ "$status" = "healthy" ]; then
                    echo ""
                    echo -e "${GREEN}✓ $service is ready (healthy)${NC}"
                    return 0
                fi
            else
                if nc -z localhost "$port" 2>/dev/null; then
                    echo ""
                    echo -e "${GREEN}✓ $service is ready on port $port${NC}"
                    return 0
                fi
            fi

            if [ $elapsed -ge $TIMEOUT_SECONDS ]; then
                echo ""
                echo -e "${RED}ERROR: $service did not start within ${TIMEOUT_SECONDS}s${NC}"
                return 1
            fi
            sleep $HEALTH_CHECK_INTERVAL
            elapsed=$((elapsed + HEALTH_CHECK_INTERVAL))
            echo -n "."
        done
    }

    wait_for_port "$KNOT_E2E_NEO4J_BOLT_PORT" "Neo4j" "$E2E_NEO4J_CONTAINER"
    wait_for_port "$KNOT_E2E_QDRANT_GRPC_PORT" "Qdrant" "$E2E_QDRANT_CONTAINER"
    sleep 5
fi

# Step 3: Index JavaScript test files
echo -e "${YELLOW}[3/5] Indexing JavaScript test files...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

echo "Running indexer for JavaScript files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ JavaScript files indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating JavaScript entities via knot-mcp and knot CLI...${NC}"


# Test 1: JavaScript cross-file alias resolution (require)
echo ""
echo "Test 1: Verifying JavaScript cross-file alias resolution (MyJsAlias → MyJsTarget)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"MyJsTarget\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "MyJsTarget" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "callerJs" || echo "$CLI_RESPONSE" | grep -q "callerJs"; then
    echo -e "${GREEN}✓ Found cross-file alias resolution callerJs → MyJsTarget${NC}"
else
    echo -e "${RED}✗ Missing alias resolution callerJs → MyJsTarget${NC}"
    exit 1
fi

# Test 2: JS circular require alias resolution — completes without hanging
echo ""
echo "Test 2: Verifying JS circular require alias resolution (CycleB ⇄ CycleA)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"CycleA_target\",\"repo_name\":\"$REPO_NAME\",\"max_results\":5}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "CycleA_target" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "CycleA_target" || echo "$CLI_RESPONSE" | grep -q "CycleA_target"; then
    echo -e "${GREEN}✓ Circular require aliases resolved without deadlock; CycleA_target found${NC}"
else
    echo -e "${RED}✗ Missing CycleA_target after circular alias resolution${NC}"
    exit 1
fi

# Test 3: JS circular require — cross-file caller relationship preserved
echo ""
echo "Test 3: Verifying JS circular require preserves relationships (callerInB → CycleA_target)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"CycleA_target\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "CycleA_target" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "callerInB" || echo "$CLI_RESPONSE" | grep -q "callerInB"; then
    echo -e "${GREEN}✓ callerInB → CycleA_target relationship preserved across circular alias${NC}"
else
    echo -e "${RED}✗ Missing callerInB → CycleA_target relationship${NC}"
    exit 1
fi

# Test 4: JavaScript import capture — find_callers for JsImportFoo
echo ""
echo "Test 4: Verifying JavaScript import capture — find_callers for JsImportFoo..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"JsImportFoo\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "JsImportFoo" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "js_imports_uses.js" || echo "$CLI_RESPONSE" | grep -q "js_imports_uses.js"; then
    echo -e "${GREEN}✓ Found js_imports_uses.js as caller of JsImportFoo via import${NC}"
else
    echo -e "${RED}✗ js_imports_uses.js not found as caller of JsImportFoo${NC}"
    exit 1
fi

# Test 5: JavaScript require destructuring — find_callers for JsImportQux
echo ""
echo "Test 5: Verifying JavaScript require destructuring — find_callers for JsImportQux..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"JsImportQux\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "JsImportQux" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "js_imports_uses.js" || echo "$CLI_RESPONSE" | grep -q "js_imports_uses.js"; then
    echo -e "${GREEN}✓ Found js_imports_uses.js as caller of JsImportQux via require destructuring${NC}"
else
    echo -e "${RED}✗ js_imports_uses.js not found as caller of JsImportQux${NC}"
    exit 1
fi

# Test 6: JavaScript explore_file on js_imports_uses.js — verify Imports section
echo ""
echo "Test 6: Verifying explore_file on js_imports_uses.js shows Imports / Referenced Types..."
JS_IMPORTS_FILE="$TEST_FILES_DIR/js_imports_uses.js"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$JS_IMPORTS_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$JS_IMPORTS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "## Imports / Referenced Types" && echo "$CLI_RESPONSE" | grep -q "## Imports / Referenced Types"; then
    echo -e "${GREEN}✓ explore_file shows Imports / Referenced Types section (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ explore_file missing Imports / Referenced Types section${NC}"
    exit 1
fi

if (echo "$MCP_RESPONSE" | grep -q "JsImportFoo") && (echo "$MCP_RESPONSE" | grep -q "JsImportQux"); then
    echo -e "${GREEN}✓ Imports section lists JsImportFoo and JsImportQux (MCP)${NC}"
else
    echo -e "${RED}✗ Imports section missing JsImportFoo or JsImportQux${NC}"
    exit 1
fi

# Test 7: a bare call to an imported function binds into the imported module
echo ""
echo "Test 7: a bare call to an imported function binds into its module, never to a same-named function of another file (#140)..."
JSVIS_DIR=$(mktemp -d)
mkdir -p "$JSVIS_DIR/lib"
printf 'export function helper() {\n  return "a";\n}\n' > "$JSVIS_DIR/a.js"
printf 'function helper() {\n  return "b";\n}\nmodule.exports = { helper };\n' > "$JSVIS_DIR/b.js"
printf 'export function helper() {\n  return "impl";\n}\n' > "$JSVIS_DIR/lib/impl.js"
printf 'export { helper } from "./impl.js";\n' > "$JSVIS_DIR/lib/index.js"
printf 'function helper() {\n  return "l";\n}\n' > "$JSVIS_DIR/local.js"
printf 'function helper() {\n  return "z";\n}\n' > "$JSVIS_DIR/zz.js"
printf 'import { helper } from "./a.js";\n\nexport function useA() {\n  return helper();\n}\n' > "$JSVIS_DIR/esm.js"
printf 'import { helper } from "./a";\n\nexport function useNoExt() {\n  return helper();\n}\n' > "$JSVIS_DIR/noext.js"
printf 'const { helper } = require("./b.js");\n\nfunction useB() {\n  return helper();\n}\nmodule.exports = { useB };\n' > "$JSVIS_DIR/cjs.js"
printf 'import { helper } from "./lib";\n\nexport function useLib() {\n  return helper();\n}\n' > "$JSVIS_DIR/barrel.js"
jsvis_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-jsvis'})-[:CALLS]->(t:Entity {repo_name: 'qa-jsvis', name: 'helper'}) WITH c.name + '->' + t.file_path AS x RETURN x ORDER BY x"
}
JSVIS_EXPECTED="useA->a.js,useB->b.js,useLib->lib/impl.js,useNoExt->a.js"
scratch_index "$JSVIS_DIR" qa-jsvis --clean
scratch_expect "$(jsvis_calls)" "$JSVIS_EXPECTED" "helper callers after a full index"
# Incremental runs: the callee alone, an unrelated homonym alone, then the
# caller alone switching its import to the CommonJS module.
printf '// edited\n' >> "$JSVIS_DIR/a.js"
scratch_index "$JSVIS_DIR" qa-jsvis
scratch_expect "$(jsvis_calls)" "$JSVIS_EXPECTED" "helper callers after re-indexing a.js alone"
printf '// edited\n' >> "$JSVIS_DIR/local.js"
scratch_index "$JSVIS_DIR" qa-jsvis
scratch_expect "$(jsvis_calls)" "$JSVIS_EXPECTED" "helper callers after re-indexing local.js alone"
printf 'import { helper } from "./b.js";\n\nexport function useA() {\n  return helper();\n}\n' > "$JSVIS_DIR/esm.js"
scratch_index "$JSVIS_DIR" qa-jsvis
JSVIS_SWITCHED="useA->b.js,useB->b.js,useLib->lib/impl.js,useNoExt->a.js"
scratch_expect "$(jsvis_calls)" "$JSVIS_SWITCHED" "helper callers after esm.js imports ./b.js"
scratch_index "$JSVIS_DIR" qa-jsvis --clean
scratch_expect "$(jsvis_calls)" "$JSVIS_SWITCHED" "helper callers after a full index of the edited tree"
rm -rf "$JSVIS_DIR"
echo -e "${GREEN}✓ ESM with and without extension, CommonJS and a barrel bind into their module; local.js and zz.js get no caller${NC}"

# Test 8: a call through a renamed import binds to the name it imports
echo ""
echo "Test 8: a call through a renamed import (import { helper as h }, { helper: hh } = require) binds to the imported function (#149)..."
JSREN_DIR=$(mktemp -d)
printf 'export function helper() {\n  return "a";\n}\n\nexport function h() {\n  return "not helper";\n}\n' > "$JSREN_DIR/a.js"
printf 'export function helper() {\n  return "b";\n}\n' > "$JSREN_DIR/b.js"
printf 'function helper() {\n  return "l";\n}\n' > "$JSREN_DIR/local.js"
printf 'import { helper as h } from "./a.js";\n\nexport function useAlias() {\n  return h();\n}\n' > "$JSREN_DIR/alias.js"
printf 'const { helper: hh } = require("./a");\n\nfunction useRequireAlias() {\n  return hh();\n}\n\nmodule.exports = { useRequireAlias };\n' > "$JSREN_DIR/reqalias.js"
printf 'import { helper } from "./a.js";\n\nexport function usePlain() {\n  return helper();\n}\n' > "$JSREN_DIR/plain.js"
# The usual reason to rename: the file declares a helper of its own.
printf 'import { helper as fromB } from "./b.js";\n\nfunction helper() {\n  return "own";\n}\n\nexport function useShadow() {\n  return fromB() + helper();\n}\n' > "$JSREN_DIR/shadow.js"
printf 'import { helper as th } from "./a";\n\nexport function useTsAlias(): string {\n  return th();\n}\n' > "$JSREN_DIR/tsalias.ts"
jsren_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-jsren'})-[:CALLS]->(t:Entity {repo_name: 'qa-jsren'}) WHERE t.name IN ['helper', 'h'] WITH c.name + '->' + t.file_path + ':' + t.name AS x RETURN x ORDER BY x"
}
JSREN_EXPECTED="useAlias->a.js:helper,usePlain->a.js:helper,useRequireAlias->a.js:helper,useShadow->b.js:helper,useShadow->shadow.js:helper,useTsAlias->a.js:helper"
scratch_index "$JSREN_DIR" qa-jsren --clean
scratch_expect "$(jsren_calls)" "$JSREN_EXPECTED" "helper callers after a full index"
# Incremental runs: the callee alone, then a caller alone switching its
# renamed import to another module.
printf '// edited\n' >> "$JSREN_DIR/a.js"
scratch_index "$JSREN_DIR" qa-jsren
scratch_expect "$(jsren_calls)" "$JSREN_EXPECTED" "helper callers after re-indexing a.js alone"
printf 'import { helper as h } from "./b.js";\n\nexport function useAlias() {\n  return h();\n}\n' > "$JSREN_DIR/alias.js"
scratch_index "$JSREN_DIR" qa-jsren
JSREN_SWITCHED="useAlias->b.js:helper,usePlain->a.js:helper,useRequireAlias->a.js:helper,useShadow->b.js:helper,useShadow->shadow.js:helper,useTsAlias->a.js:helper"
scratch_expect "$(jsren_calls)" "$JSREN_SWITCHED" "helper callers after alias.js imports ./b.js"
scratch_index "$JSREN_DIR" qa-jsren --clean
scratch_expect "$(jsren_calls)" "$JSREN_SWITCHED" "helper callers after a full index of the edited tree"
rm -rf "$JSREN_DIR"
echo -e "${GREEN}✓ ES and CommonJS renamed imports bind to the module's helper; a.js's h, local.js and the caller's own helper are told apart${NC}"

# Test 9: class fields, generators and #private members are entities, the
# callers of what they call and callees themselves, as in TypeScript.
echo ""
echo "Test 9: class fields, generators and #private methods are indexed (#222, #231)..."
JSMEM_DIR=$(mktemp -d)
cat > "$JSMEM_DIR/queue.js" <<'JS'
function step() {
  return 1;
}

function* walk() {
  yield step();
}

class Queue {
  count = 0;
  static limit = 10;
  onTick = () => step();

  run() {
    this.#sync();
    return this.count;
  }

  #sync() {
    step();
  }
}
JS
cp "$JSMEM_DIR/queue.js" "$JSMEM_DIR/twin.ts"
jsmem_members() { # <file>
    scratch_rows "MATCH (e:Entity {repo_name: 'qa-jsmem', file_path: '$1'}) WITH e.kind + ' ' + e.fqn AS x RETURN x ORDER BY x"
}
jsmem_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-jsmem'})-[:CALLS]->(t:Entity) WHERE c.file_path = t.file_path WITH c.file_path + ' ' + c.name + '->' + t.name AS x RETURN x ORDER BY x"
}
JSMEM_EXPECTED=""
for file in queue.js twin.ts; do
    JSMEM_EXPECTED+="$file #sync->step,$file onTick->step,$file run->#sync,$file walk->step,"
done
scratch_expect_every_run "$JSMEM_DIR" qa-jsmem jsmem_calls "${JSMEM_EXPECTED%,}" queue.js twin.ts
JSMEM_MEMBERS="class Queue,constant Queue.count,constant Queue.limit,constant Queue.onTick,function step,function walk,method Queue.#sync,method Queue.run"
scratch_expect "$(jsmem_members queue.js)" "$JSMEM_MEMBERS" "entities of queue.js"
scratch_expect "$(jsmem_members twin.ts)" "$JSMEM_MEMBERS" "entities of twin.ts"
rm -rf "$JSMEM_DIR"
echo -e "${GREEN}✓ queue.js and twin.ts hold the same entities, and step is called by walk, onTick and #sync${NC}"

# Test 10: a default import is what its module exports by default, whatever
# the importing file calls it, and never a class member of that name (issue
# #230).
echo ""
echo "Test 10: a default import under another name binds to the default export (#230)..."
JSDEF_DIR=$(mktemp -d)
printf 'export default class Engine {\n}\n' > "$JSDEF_DIR/engine.js"
printf 'class Tools {\n  build = null;\n}\n\nfunction build() {\n  return 1;\n}\n\nexport { build as default };\n' > "$JSDEF_DIR/build.js"
printf 'class Pump {\n}\n\nmodule.exports = Pump;\n' > "$JSDEF_DIR/pump.js"
# Same-named declarations nobody imports.
printf 'export class Power {\n}\n\nexport class Turbine {\n}\n' > "$JSDEF_DIR/other.js"
cat > "$JSDEF_DIR/main.js" <<'JS'
import Engine from './engine';
import Power from './engine';
import make from './build.js';
import Inlet from './pump';

export function sameName() {
  return new Engine();
}

export function otherName() {
  return new Power();
}

export function called() {
  return make();
}

export function commonJs() {
  return new Inlet();
}
JS
jsdef_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-jsdef', file_path: 'main.js'})-[:CALLS]->(t:Entity) WITH c.name + '->' + t.file_path + ':' + t.fqn AS x RETURN x ORDER BY x"
}
scratch_expect_every_run "$JSDEF_DIR" qa-jsdef jsdef_calls \
    "called->build.js:build,commonJs->pump.js:Pump,otherName->engine.js:Engine,sameName->engine.js:Engine" \
    main.js engine.js other.js
# Another class becomes the default export: main.js, unchanged, follows.
printf 'export class Engine {\n}\n\nexport default class Turbine {\n}\n' > "$JSDEF_DIR/engine.js"
JSDEF_SWITCHED="called->build.js:build,commonJs->pump.js:Pump,otherName->engine.js:Turbine,sameName->engine.js:Turbine"
scratch_index "$JSDEF_DIR" qa-jsdef
scratch_expect "$(jsdef_calls)" "$JSDEF_SWITCHED" "calls of main.js once Turbine is the default export"
scratch_index "$JSDEF_DIR" qa-jsdef --clean
scratch_expect "$(jsdef_calls)" "$JSDEF_SWITCHED" "calls of main.js after a full index of the edited tree"
rm -rf "$JSDEF_DIR"
echo -e "${GREEN}✓ Classes, functions and CommonJS exports are found under any name, and followed when they change${NC}"

# Step 5: Summarize
echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All JavaScript E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated JavaScript features:"
echo "  ✓ JS cross-file alias resolution (callerJs → MyJsTarget)"
echo "  ✓ JS circular require alias resolution (CycleA ⇄ CycleB)"
echo "  ✓ JS cross-file caller relationship preservation (callerInB → CycleA_target)"
echo "  ✓ JS import capture (JsImportFoo via import)"
echo "  ✓ JS require destructuring (JsImportQux via require)"
echo "  ✓ JS explore_file shows Imports / Referenced Types section"
echo "  ✓ JS bare calls to imported functions bind into the imported module"
echo "  ✓ JS calls through renamed imports bind to the imported function"
echo "  ✓ JS class fields, generators and #private methods are entities and callers"
echo "  ✓ JS default imports bind to the default export, whatever their name"
echo ""

exit 0
