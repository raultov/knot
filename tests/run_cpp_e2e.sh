#!/usr/bin/env bash
# E2E test: C/C++ Support (Phase 11)
# Verifies:
#  1. Header Inclusion
#  2. Class & Method Extraction with Namespaces
#  3. Call Graph for Pointers/Refs
#  4. Macro Tracking
#
# Usage: ./tests/run_cpp_e2e.sh
# When KNOT_E2E_EXTERNAL_DB is set, the databases are expected to be already
# running.
set -eu

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; BLUE='\033[0;34m'; NC='\033[0m'
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/knot_bins.sh"
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
TMP_REPO_DIR="$SCRIPT_DIR/.e2e_cpp_repo"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"; NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_cpp_e2e"
REPO_NAME="cpp_e2e"

cleanup() {
    local exit_code=$?
    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}C/C++ E2E tests failed!${NC}"
    fi
    if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    fi
    rm -rf "$TMP_REPO_DIR" 2>/dev/null || true
}
trap cleanup EXIT

echo -e "${BLUE}C/C++ E2E Test${NC}"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"

# ── Set up infra ────────────────────────────────────────
rm -rf "$TMP_REPO_DIR" 2>/dev/null || true
mkdir -p "$TMP_REPO_DIR/src"

# Helper for eventually consistent searches (Qdrant/Neo4j index delays)
retry_match() {
    local expected="$1"
    shift
    local max_attempts=10
    local attempt=1
    while [ $attempt -le $max_attempts ]; do
        if "$@" 2>/dev/null | grep -qiE "$expected"; then
            return 0
        fi
        sleep 1
        attempt=$((attempt + 1))
    done
    return 1
}

# Helper that retries until a command output contains at least N matches of a pattern
retry_count() {
    local expected_count="$1"
    local pattern="$2"
    shift 2
    local max_attempts=10
    local attempt=1
    while [ $attempt -le $max_attempts ]; do
        local count
        count=$("$@" 2>/dev/null | grep -cE "$pattern" || echo "0")
        if [ "$count" -ge "$expected_count" ]; then
            return 0
        fi
        sleep 1
        attempt=$((attempt + 1))
    done
    return 1
}


if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo "Starting Neo4j + Qdrant..."
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    docker compose -f "$COMPOSE_FILE" up -d --wait
    sleep 5
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${YELLOW}Using shared DB (KNOT_E2E_EXTERNAL_DB set)${NC}"
    echo -e "${GREEN}✓${NC}"
fi

# ── Create test source files ───────────────────────────
cat > "$TMP_REPO_DIR/src/lib.hpp" << 'EOF'
#ifndef LIB_HPP
#define LIB_HPP

#define MAX_BUF 1024

namespace Engine {
    class MyClass {
    public:
        void start();
    };
}

#endif // LIB_HPP
EOF

cat > "$TMP_REPO_DIR/src/main.cpp" << 'EOF'
#include "lib.hpp"
#include <iostream>

int main() {
    int buf[MAX_BUF];
    Engine::MyClass* obj = new Engine::MyClass();
    obj->start();
    return 0;
}
EOF

# File with operator overloads and reference return types (regression)
cat > "$TMP_REPO_DIR/src/string_ops.cpp" << 'EOF'
class String {
public:
    String & copy(const char *pstr, unsigned int length) { return *this; }
    String & operator =(const char *pstr) { if (pstr) copy(pstr, 10); return *this; }
    void clear() { copy("", 0); }
};
EOF

# Exact WString.cpp pattern: qualified definitions + macros + casts
cat > "$TMP_REPO_DIR/src/WString.cpp" << 'WEOF'
#include <string.h>

#define PGM_P const char *
#define strlen_P(s) strlen((s))

class __FlashStringHelper;

class String {
public:
    String & copy(const __FlashStringHelper *pstr, unsigned int length);
    String & operator = (const __FlashStringHelper *pstr);
    unsigned char reserve(unsigned int size);
    void invalidate();
    unsigned char * wbuffer();
    void setLen(unsigned int len);
};

// Out-of-class definition (exact WString.cpp pattern)
String & String::copy(const __FlashStringHelper *pstr, unsigned int length) {
    if (!reserve(length)) {
        invalidate();
        return *this;
    }
    memcpy(wbuffer(), (PGM_P)pstr, length + 1);
    setLen(length);
    return *this;
}

String & String::operator = (const __FlashStringHelper *pstr)
{
    if (pstr) copy(pstr, strlen_P((PGM_P)pstr));
    else invalidate();

    return *this;
}
WEOF

cat > "$TMP_REPO_DIR/src/overload_test.cpp" << 'EOF'
class Printer {
public:
    size_t write(uint8_t c);
    size_t write(const uint8_t *buffer, size_t size);
    size_t write(const char *str);
};

size_t Printer::write(uint8_t c) { return 1; }

size_t Printer::write(const uint8_t *buffer, size_t size) { return size; }

size_t Printer::write(const char *str) {
    return write((const uint8_t *)str, 10);
}

size_t Printer::printf(const char *fmt) {
    uint8_t buf[16];
    return write(buf, 16);
}

void test_overloads() {
    Printer p;
    p.write('a');
}
EOF

cat > "$TMP_REPO_DIR/src/Print.h" << 'EOF'
#ifndef PRINT_H
#define PRINT_H

#include <stdint.h>
#include <stddef.h>

class Print {
public:
    virtual size_t write(uint8_t) = 0;
    size_t write(const uint8_t *buffer, size_t size);

    size_t print(const char str[]);
    size_t print(char c);
    size_t print(int n, int base);

    size_t println(const char[]);
    size_t println(char);
    size_t println(int, int);
    size_t println(void);
};

#endif
EOF

cat > "$TMP_REPO_DIR/src/Print.cpp" << 'EOF'
#include "Print.h"

size_t Print::write(const uint8_t *buffer, size_t size) {
    size_t n = 0;
    while(size--) {
        n += write(*buffer++);
    }
    return n;
}

size_t Print::print(const char str[]) {
    return write(str);
}

size_t Print::print(char c) {
    return write(c);
}

size_t Print::print(int n, int base) {
    return 0;
}

size_t Print::println(const char c[]) {
    size_t n = print(c);
    n += println();
    return n;
}

size_t Print::println(char c) {
    size_t n = print(c);
    n += println();
    return n;
}

size_t Print::println(int num, int base) {
    size_t n = print(num, base);
    n += println();
    return n;
}

size_t Print::println(void) {
    return print("\r\n");
}
EOF

# ── Index the repo ─────────────────────────────────────
CLEAN_FLAG=""
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    CLEAN_FLAG="--clean"
    export KNOT_CLEAN="true"
fi

cd "$PROJECT_ROOT"
knot_build_bins
echo -n "Indexing... "
IDX_OUT=$(env \
    KNOT_REPO_PATH="$TMP_REPO_DIR" \
    KNOT_REPO_NAME="$REPO_NAME" \
    KNOT_QDRANT_URL="$QDRANT_URL" \
    KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" \
    KNOT_NEO4J_URI="$NEO4J_URI" \
    KNOT_NEO4J_USER="$NEO4J_USER" \
    KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" \
    "$KNOT_INDEXER_BIN" $CLEAN_FLAG 2>&1)
IDX_EXIT=$?
if [ $IDX_EXIT -eq 0 ] && echo "$IDX_OUT" | grep -q "Incremental\|initial"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ Indexing failed (exit: $IDX_EXIT)${NC}"
    echo "$IDX_OUT"
    exit 1
fi

sleep 2

KNOT_ENV=(
    KNOT_REPO_NAME="$REPO_NAME"
    KNOT_QDRANT_URL="$QDRANT_URL"
    KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
    KNOT_NEO4J_URI="$NEO4J_URI"
    KNOT_NEO4J_USER="$NEO4J_USER"
    KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
)

run_knot() {
    env "${KNOT_ENV[@]}" "$KNOT_CLI_BIN" "$@" 2>/dev/null
}

run_mcp() {
    echo "$1" | env "${KNOT_ENV[@]}" "$KNOT_MCP_BIN" 2>/dev/null | tail -1
}

# ── Test 1: Class & Method Extraction with Namespaces ─
echo -n "Test 1: FQN extraction for Engine::MyClass::start... "
if retry_match "Engine::MyClass::start" neo4j_query_rows "MATCH (e:Entity {name: 'start'}) RETURN e.fqn"; then
    echo -e "${GREEN}✓ Engine::MyClass::start found${NC}"
else
    echo -e "${RED}✗ Engine::MyClass::start NOT found in FQNs${NC}"
    exit 1
fi

# ── Test 2: Call Graph for Pointers/Refs ─
echo -n "Test 2: find_callers on start() finds main()... "
if retry_match "main" run_knot callers start --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓ main found as caller${NC}"
else
    echo -e "${RED}✗ main NOT found as caller${NC}"
    exit 1
fi

# ── Test 3: Macro Tracking ─
echo -n "Test 3: macro MAX_BUF used in main()... "
if retry_match "main" run_knot callers MAX_BUF --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓ MAX_BUF usage found in main${NC}"
else
    echo -e "${RED}✗ MAX_BUF usage NOT found${NC}"
    exit 1
fi

# ── Test 4: Namespace and Class References ─
echo -n "Test 4: MyClass referenced in main()... "
if retry_match "main" run_knot callers MyClass --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓ MyClass reference found in main${NC}"
else
    echo -e "${RED}✗ MyClass reference NOT found${NC}"
    exit 1
fi

# ── Test 5: Operator Overload & Reference Return ─
echo -n "Test 5: operator = extracted with FQN... "
if retry_match "String::operator =" neo4j_query_rows "MATCH (e:Entity {name: 'operator ='}) RETURN e.fqn"; then
    echo -e "${GREEN}✓ operator = extracted${NC}"
else
    echo -e "${RED}✗ operator = NOT found${NC}"
    exit 1
fi

echo -n "Test 6: copy() ref-return method extracted... "
if retry_match "String::copy" neo4j_query_rows "MATCH (e:Entity {name: 'copy'}) RETURN e.fqn"; then
    echo -e "${GREEN}✓ ref-return method extracted${NC}"
else
    echo -e "${RED}✗ ref-return method NOT found${NC}"
    exit 1
fi

echo -n "Test 7: find_callers copy finds clear()... "
if retry_match "clear" run_knot callers copy --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓ clear() calls copy()${NC}"
else
    echo -e "${RED}✗ clear() NOT found as caller of copy()${NC}"
    exit 1
fi

echo -n "Test 8: find_callers copy finds operator =... "
if retry_match "operator" run_knot callers copy --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓ operator = calls copy()${NC}"
else
    echo -e "${RED}✗ operator = NOT found as caller of copy()${NC}"
    exit 1
fi

# ── Test 9: WString.cpp qualified definitions in Neo4j ─
echo -n "Test 9: String::copy in Neo4j... "
if retry_match "String::copy" neo4j_query_rows "MATCH (e:Entity {name: 'copy'}) RETURN e.fqn"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ String::copy NOT found${NC}"
    exit 1
fi

echo -n "Test 9: String::operator = in Neo4j... "
if retry_match "String::operator =" neo4j_query_rows "MATCH (e:Entity {name: 'operator ='}) RETURN e.fqn"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ String::operator = NOT found${NC}"
    exit 1
fi

echo -n "Test 9: operator = CALLS copy edge in Neo4j... "
if retry_match "CALLS" neo4j_query_rows "MATCH (c:Entity {name:'operator ='})-[r:CALLS]->(p:Entity {name:'copy'}) RETURN type(r)"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ operator = -[CALLS]-> copy NOT found${NC}"
    exit 1
fi

echo -n "Test 10: Overload resolution - 3 write() overloads in Neo4j... "
if retry_count 3 "Printer::write" neo4j_query_rows "MATCH (e:Entity {name: 'write'}) RETURN e.fqn"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ Expected 3 write overloads in Neo4j${NC}"
    exit 1
fi

echo -n "Test 10: Overload resolution - find_callers write... "
if retry_match "printf" run_knot callers write --repo "$REPO_NAME" && retry_match "test_overloads" run_knot callers write --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ find_callers write missing expected callers${NC}"
    exit 1
fi

echo -n "Test 10: Overload resolution - printf CALLS 2-arg write... "
if retry_match "CALLS" neo4j_query_rows "MATCH (c:Entity {name:'printf'})-[r:CALLS]->(e:Entity {name:'write'}) WHERE c.fqn CONTAINS 'Printer' RETURN type(r)"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ printf not calling write overload${NC}"
    exit 1
fi

echo -n "Test 10: Overload resolution - write(char*) CALLS write (any overload)... "
if retry_match "CALLS" neo4j_query_rows "MATCH (c:Entity)-[r:CALLS]->(e:Entity) WHERE c.name='write' AND e.name='write' AND c.fqn CONTAINS 'Printer' RETURN type(r)"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ write(char*) not calling another write overload${NC}"
    exit 1
fi

echo -n "Test 10: Overload resolution - test_overloads CALLS write (any overload)... "
if retry_match "CALLS" neo4j_query_rows "MATCH (c:Entity {name:'test_overloads'})-[r:CALLS]->(e:Entity {name:'write'}) RETURN type(r)"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ test_overloads not calling write${NC}"
    exit 1
fi

# ── Test 11: Signature-based overload disambiguation ─
echo -n "Test 11: Signature stored for C++ write overloads... "
if retry_match "write" neo4j_query_rows "MATCH (e:Entity {name: 'write'}) WHERE e.signature IS NOT NULL RETURN e.name"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ No write entities have signature stored${NC}"
    exit 1
fi

echo -n "Test 11: Signature contains parameter info (const uint8_t)... "
if retry_match "Printer::write" neo4j_query_rows "MATCH (e:Entity {name: 'write', fqn: 'Printer::write'}) WHERE e.signature CONTAINS 'const uint8_t' RETURN e.fqn"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ No write signature contains 'const uint8_t'${NC}"
    exit 1
fi

echo -n "Test 11: find_callers with signature fragment finds printf... "
if retry_match "printf" run_knot callers "write(const uint8_t" --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ find_callers 'write(const uint8_t' did not find printf${NC}"
    exit 1
fi

echo -n "Test 11: find_callers write returns at least 2 callers (printf, write(char*))... "
if retry_match "printf" run_knot callers write --repo "$REPO_NAME" && retry_match "| write " run_knot callers write --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ find_callers write missing expected callers${NC}"
    exit 1
fi

# ── Test 12: Overload isolation via arg_count disambiguation ─
echo -n "Test 12: find_callers 'write(const uint8_t' excludes test_overloads..."
if retry_match "printf" run_knot callers "write(const uint8_t" --repo "$REPO_NAME" && ! run_knot callers "write(const uint8_t" --repo "$REPO_NAME" | grep -q "test_overloads"; then
    echo -e "${GREEN}✓ test_overloads correctly excluded${NC}"
else
    echo -e "${RED}✗ test_overloads should NOT appear for write(const uint8_t)${NC}"
    exit 1
fi

echo -n "Test 12: printf CALLS the 2-arg write (const uint8_t* signature)... "
if retry_match "CALLS" neo4j_query_rows "MATCH (c:Entity {name:'printf'})-[r:CALLS]->(e:Entity {name:'write', fqn:'Printer::write'}) WHERE e.signature CONTAINS 'const uint8_t' RETURN type(r)"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ printf does not call write(const uint8_t*)${NC}"
    exit 1
fi

echo -n "Test 12: test_overloads CALLS the 1-arg write (NOT const uint8_t*)... "
# Wait for stabilization, then ensure 0 CALLS to the 2-arg version exist
sleep 2
if [ "$(neo4j_query_value "MATCH (c:Entity {name:'test_overloads'})-[r:CALLS]->(e:Entity {name:'write', fqn:'Printer::write'}) WHERE e.signature CONTAINS 'const uint8_t' RETURN count(r)")" = "0" ]; then
    echo -e "${GREEN}✓ test_overloads calls 1-arg write, not const uint8_t* version${NC}"
else
    echo -e "${RED}✗ test_overloads should call write(uint8_t), not write(const uint8_t*)${NC}"
    exit 1
fi

# ── Test 13: Print.cpp entities extracted with correct FQN ─
echo -n "Test 13: Print.cpp entities extracted (Print::print and Print::println)... "
if retry_count 3 "Print::print" neo4j_query_rows "MATCH (e:Entity) WHERE e.fqn = 'Print::print' AND e.file_path CONTAINS 'Print.cpp' RETURN e.fqn"; then
    echo -e "${GREEN}✓ (print overloads found)${NC}"
else
    echo -e "${RED}✗ Expected Print::print entities in Print.cpp not found${NC}"
    exit 1
fi

# ── Test 14: println CALLS print (internal cross-method call) ─
echo -n "Test 14: println CALLS print in Print.cpp... "
if retry_match "CALLS" neo4j_query_rows \
    "MATCH (c:Entity {name:'println'})-[r:CALLS]->(p:Entity {name:'print'}) \
     WHERE c.file_path CONTAINS 'Print.cpp' AND p.fqn = 'Print::print' \
     RETURN type(r)"; then
    echo -e "${GREEN}✓ (CALLS edges found)${NC}"
else
    echo -e "${RED}✗ println does NOT call print in Print.cpp${NC}"
    exit 1
fi

# ── Test 15: find_callers print includes println ─
echo -n "Test 15: find_callers print includes println from Print.cpp... "
if retry_match "println" run_knot callers print --repo "$REPO_NAME"; then
    echo -e "${GREEN}✓${NC}"
else
    echo -e "${RED}✗ find_callers print did not find println${NC}"
    exit 1
fi

# ── Test 16: Print.h parsed correctly (class Print extracted) ─
echo -n "Test 16: Print class extracted from Print.h... "
if retry_match "cpp_class" neo4j_query_rows \
    "MATCH (e:Entity {name:'Print'}) WHERE e.file_path CONTAINS 'Print.h' RETURN e.kind"; then
    echo -e "${GREEN}✓ Print.h parsed as C++ (CppClass found)${NC}"
else
    echo -e "${RED}✗ Print class NOT extracted from Print.h (may be parsed as C instead of C++)${NC}"
    exit 1
fi

# ── Scratch repositories: macros, pointer returns, FQNs, overloads, nesting ──
export KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
export KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
CPP_SCRATCH="$(mktemp -d)"

echo -n "Test 17: function-like macros and T** returns are indexed, with their callers (#110)... "
C_REPO="cpp_scratch_macros_e2e"
mkdir -p "$CPP_SCRATCH/macros"
cat > "$CPP_SCRATCH/macros/geom.c" <<'GEOM'
#define LIMIT 10
#define SQUARE(x) ((x) * (x))

char **split_words(const char *s) {
    return 0;
}

int area(int w) {
    return SQUARE(w) + LIMIT;
}

int count_words(const char *s) {
    char **words = split_words(s);
    return words ? 1 : 0;
}
GEOM
scratch_index "$CPP_SCRATCH/macros" "$C_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$C_REPO'}) WITH e.name + ':' + e.kind AS x RETURN x ORDER BY x")" \
    "LIMIT:macro_definition,SQUARE:macro_definition,area:c_function,count_words:c_function,split_words:c_function" "entities of geom.c"
scratch_expect "$(scratch_rows "MATCH (a:Entity {repo_name: '$C_REPO'})-[:CALLS]->(b:Entity {repo_name: '$C_REPO'}) WITH a.name + '->' + b.name AS x RETURN x ORDER BY x")" \
    "area->LIMIT,area->SQUARE,count_words->split_words" "calls of geom.c"
echo -e "${GREEN}✓ SQUARE and split_words are entities with callers${NC}"

echo -n "Test 18: a function's FQN comes from its own name and enclosing scopes only (#111)... "
FQN_REPO="cpp_scratch_fqn_e2e"
mkdir -p "$CPP_SCRATCH/fqn/src"
printf 'namespace eng { class Motor { public: void start(); }; }\n' > "$CPP_SCRATCH/fqn/src/motor.hpp"
printf '#include "motor.hpp"\nnamespace eng {\nvoid Motor::start() {}\n}\n' > "$CPP_SCRATCH/fqn/src/in_ns.cpp"
printf '#include "motor.hpp"\nint run_motor() {\n    eng::Motor m;\n    return 0;\n}\n' > "$CPP_SCRATCH/fqn/src/free_fn.cpp"
printf 'struct Gauge { std::string name; int label() const; };\nstd::string Gauge::label() const { return "g"; }\n' > "$CPP_SCRATCH/fqn/src/ret_type.cpp"
printf 'namespace eng { struct Pump { int stop(); }; }\nint eng::Pump::stop() { return 1; }\n' > "$CPP_SCRATCH/fqn/src/nested_q.cpp"
scratch_index "$CPP_SCRATCH/fqn" "$FQN_REPO" --clean
# The in-class declaration and the out-of-class definition share one FQN.
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$FQN_REPO'}) WHERE e.name IN ['start', 'run_motor', 'label', 'stop', 'Gauge'] AND e.file_path ENDS WITH '.cpp' WITH e.file_path + '|' + e.fqn AS x, count(*) AS n RETURN x + '|' + toString(n) ORDER BY x")" \
    "src/free_fn.cpp|run_motor|1,src/in_ns.cpp|eng::Motor::start|1,src/nested_q.cpp|eng::Pump::stop|2,src/ret_type.cpp|Gauge|1,src/ret_type.cpp|Gauge::label|2" "FQNs of the .cpp files"
echo -e "${GREEN}✓ run_motor, Gauge::label, eng::Motor::start and eng::Pump::stop${NC}"

echo -n "Test 19: a call from another file reaches the overload of its arity (#112)... "
OV_REPO="cpp_scratch_overloads_e2e"
mkdir -p "$CPP_SCRATCH/overloads"
printf '#pragma once\nclass Motor {\npublic:\n    int probe(int a) { return a; }\n    int probe(int a, int b) { return a + b; }\n};\n' > "$CPP_SCRATCH/overloads/motor.hpp"
printf '#include "motor.hpp"\nint one_arg(Motor &m) { return m.probe(1); }\nint two_args(Motor &m) { return m.probe(1, 2); }\n' > "$CPP_SCRATCH/overloads/main.cpp"
scratch_index "$CPP_SCRATCH/overloads" "$OV_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (a:Entity {repo_name: '$OV_REPO'})-[:CALLS]->(b:Entity {name: 'probe'}) WITH a.name + '->' + b.signature AS x RETURN x ORDER BY x")" \
    "one_arg->probe(int a),two_args->probe(int a, int b)" "calls to Motor::probe"
scratch_expect "$(scratch_callers Motor::probe "$OV_REPO")" "one_arg,two_args" "callers of Motor::probe"
echo -e "${GREEN}✓ one_arg and two_args each call their overload of Motor::probe${NC}"

echo -n "Test 20: a file nested too deep is skipped, the others are indexed (#109)... "
DEEP_REPO="cpp_scratch_deep_e2e"
mkdir -p "$CPP_SCRATCH/deep"
DEEP_OPEN=$(head -c 8000 /dev/zero | tr '\0' '(')
DEEP_CLOSE=$(head -c 8000 /dev/zero | tr '\0' ')')
printf 'int probe(int x) { return x; }\nint deep(void) { return %sprobe(1)%s; }\n' "$DEEP_OPEN" "$DEEP_CLOSE" > "$CPP_SCRATCH/deep/deep.c"
printf 'int fine(void) { return 1; }\n' > "$CPP_SCRATCH/deep/ok.c"
DEEP_STATUS=0
DEEP_LOG=$(KNOT_REPO_PATH="$CPP_SCRATCH/deep" KNOT_REPO_NAME="$DEEP_REPO" "$KNOT_INDEXER_BIN" --clean 2>&1) || DEEP_STATUS=$?
scratch_expect "$DEEP_STATUS" "0" "exit status of the indexer"
echo "$DEEP_LOG" | grep -q "Skipping .*deep\.c: syntax nested deeper" \
    || scratch_fail "no warning names deep.c as skipped"
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$DEEP_REPO'}) WITH e.file_path + ':' + e.name AS x RETURN x ORDER BY x")" \
    "ok.c:fine" "entities of the repository"
echo -e "${GREEN}✓ exit 0, deep.c skipped with a warning, ok.c indexed${NC}"

echo -n "Test 21: destructors and definitions qualified by four scopes are indexed (#157)... "
DTOR_REPO="cpp_scratch_destructors_e2e"
mkdir -p "$CPP_SCRATCH/dtor"
printf 'struct Pump {\n    Pump();\n    ~Pump();\n};\nPump::Pump() {}\nPump::~Pump() {}\n' > "$CPP_SCRATCH/dtor/pump.cpp"
printf 'namespace eng {\nstruct Valve { virtual ~Valve() {} };\nstruct Gauge { ~Gauge(); };\nGauge::~Gauge() {}\n}\n' > "$CPP_SCRATCH/dtor/eng.cpp"
printf 'namespace a { namespace b { struct C { struct D { void run(); }; }; } }\nvoid a::b::C::D::run() {}\nint *a::b::C::D::E::ptr() { return 0; }\n' > "$CPP_SCRATCH/dtor/deep.cpp"
scratch_index "$CPP_SCRATCH/dtor" "$DTOR_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$DTOR_REPO', kind: 'cpp_method'}) WITH e.file_path + '|' + e.fqn + '|' + toString(e.start_line) AS x RETURN x ORDER BY x")" \
    "deep.cpp|a::b::C::D::E::ptr|3,deep.cpp|a::b::C::D::run|1,deep.cpp|a::b::C::D::run|2,eng.cpp|eng::Gauge::~Gauge|3,eng.cpp|eng::Gauge::~Gauge|4,eng.cpp|eng::Valve::~Valve|2,pump.cpp|Pump::Pump|2,pump.cpp|Pump::Pump|5,pump.cpp|Pump::~Pump|3,pump.cpp|Pump::~Pump|6" \
    "methods of the repository"
"$KNOT_CLI_BIN" explore pump.cpp -r "$DTOR_REPO" 2>/dev/null | grep -q 'Pump::~Pump' \
    || scratch_fail "knot explore pump.cpp does not list Pump::~Pump"
echo -e "${GREEN}✓ Pump::~Pump, eng::Gauge::~Gauge, eng::Valve::~Valve and a::b::C::D::run${NC}"

echo -n "Test 22: calls with explicit template arguments reach their function (#156)... "
TMPL_REPO="cpp_scratch_template_calls_e2e"
mkdir -p "$CPP_SCRATCH/tmpl"
cat > "$CPP_SCRATCH/tmpl/app.cpp" <<'TMPL'
template <typename T = int>
T make() {
    return T();
}
namespace qa {
template <typename T> T clamp_to(T v, T lo, T hi) { return v < lo ? lo : (v > hi ? hi : v); }
struct Registry {
    template <typename T> T get(T v) { return v; }
};
}
int use_deduced_style() {
    return make();
}
int use_explicit() {
    return make<int>();
}
int use_qualified() {
    return qa::clamp_to<int>(5, 0, 3);
}
int use_qualified_deduced() {
    return qa::clamp_to(5, 0, 3);
}
int use_member() {
    qa::Registry r;
    return r.get<int>(7);
}
int use_member_deduced() {
    qa::Registry r;
    return r.get(7);
}
TMPL
scratch_index "$CPP_SCRATCH/tmpl" "$TMPL_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (a:Entity {repo_name: '$TMPL_REPO'})-[:CALLS]->(b:Entity {repo_name: '$TMPL_REPO'}) WHERE b.name IN ['make', 'clamp_to', 'get'] WITH a.name + '->' + b.fqn AS x RETURN x ORDER BY x")" \
    "use_deduced_style->make,use_explicit->make,use_member->qa::Registry::get,use_member_deduced->qa::Registry::get,use_qualified->qa::clamp_to,use_qualified_deduced->qa::clamp_to" \
    "calls of app.cpp"
scratch_expect "$(scratch_callers make "$TMPL_REPO")" "use_deduced_style,use_explicit" "callers of make"
echo -e "${GREEN}✓ make<int>(), qa::clamp_to<int>() and r.get<int>() bind like their deduced forms${NC}"

echo -n "Test 23: a function visible in its own file only is called from no other file (#200)... "
LINK_REPO="cpp_scratch_internal_linkage_e2e"
mkdir -p "$CPP_SCRATCH/link/lib"
printf 'static int scale(int x) {\n    return x;\n}\nint a_run(void) {\n    return scale(1);\n}\n' > "$CPP_SCRATCH/link/lib/a.c"
printf 'int b_run(void) {\n    return scale(2);\n}\n' > "$CPP_SCRATCH/link/b.c"
# Compiled as one with a.c, whose static functions it sees.
printf '#include "lib/a.c"\nint unity_run(void) {\n    return scale(3);\n}\n' > "$CPP_SCRATCH/link/unity.c"
# Compiled as one by a file which holds nothing else.
printf 'static int probe(int x) {\n    return x;\n}\n' > "$CPP_SCRATCH/link/lib/dl.c"
printf 'int rt_run(void) {\n    return probe(5);\n}\n' > "$CPP_SCRATCH/link/lib/rt.c"
printf 'int other_run(void) {\n    return probe(6);\n}\n' > "$CPP_SCRATCH/link/other.c"
printf '#include "lib/rt.c"\n#include "lib/dl.c"\n' > "$CPP_SCRATCH/link/all.c"
# A static function of a header is one of each file including it.
printf 'static inline int clamp(int x) {\n    return x;\n}\n' > "$CPP_SCRATCH/link/clamp.h"
printf '#include "clamp.h"\nint clamp_run(void) {\n    return clamp(4);\n}\n' > "$CPP_SCRATCH/link/c.c"
cat > "$CPP_SCRATCH/link/x.cpp" <<'LINK'
namespace {
int hidden(int x) { return x; }
}
struct Shape {
    static int sides(int x) { return x; }
};
int x_run() { return hidden(1); }
LINK
printf 'int y_run() { return hidden(2); }\nint z_run() { return Shape::sides(3); }\n' > "$CPP_SCRATCH/link/y.cpp"
scratch_index "$CPP_SCRATCH/link" "$LINK_REPO" --clean
for pair in "scale:a_run,unity_run" "probe:rt_run" "clamp:clamp_run" "hidden:x_run" "sides:z_run"; do
    scratch_expect "$(scratch_callers "${pair%%:*}" "$LINK_REPO")" "${pair#*:}" "callers of ${pair%%:*}"
done
echo -e "${GREEN}✓ static and unnamed-namespace functions keep the callers that see them${NC}"

echo -n "Test 24: a static function is called through any depth of included source files (#212)... "
DEPTH_REPO="cpp_scratch_include_depth_e2e"
mkdir -p "$CPP_SCRATCH/depth"
printf 'static int leaf_scale(int x) {\n    return x;\n}\n' > "$CPP_SCRATCH/depth/leaf.c"
printf '#include "leaf.c"\nint mid_run(void) {\n    return leaf_scale(2);\n}\n' > "$CPP_SCRATCH/depth/mid.c"
printf '#include "mid.c"\nint unity_run(void) {\n    return leaf_scale(3);\n}\n' > "$CPP_SCRATCH/depth/unity.c"
printf 'int apart_run(void) {\n    return leaf_scale(4);\n}\n' > "$CPP_SCRATCH/depth/apart.c"
scratch_index "$CPP_SCRATCH/depth" "$DEPTH_REPO" --clean
scratch_expect "$(scratch_callers leaf_scale "$DEPTH_REPO")" "mid_run,unity_run" "callers of leaf_scale"
# unity.c is unchanged: it follows the edited include of mid.c.
printf 'int mid_run(void) {\n    return leaf_scale(2);\n}\n' > "$CPP_SCRATCH/depth/mid.c"
scratch_index "$CPP_SCRATCH/depth" "$DEPTH_REPO"
scratch_expect "$(scratch_callers leaf_scale "$DEPTH_REPO")" "" "callers once mid.c no longer includes leaf.c"
printf '#include "leaf.c"\nint mid_run(void) {\n    return leaf_scale(2);\n}\n' > "$CPP_SCRATCH/depth/mid.c"
scratch_index "$CPP_SCRATCH/depth" "$DEPTH_REPO"
scratch_expect "$(scratch_callers leaf_scale "$DEPTH_REPO")" "mid_run,unity_run" "callers once it does again"
echo -e "${GREEN}✓ unity.c calls leaf_scale through mid.c, and follows its includes${NC}"
rm -rf "$CPP_SCRATCH"

echo -e "\n${GREEN}✓ All C/C++ E2E tests passed!${NC}"
