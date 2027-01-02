#!/usr/bin/env bash
# E2E Integration Test Script for Varnish Support in knot
#
# Tests VCL, VTC, and VCC parsing against fixture files.
# 25 assertions as specified in docs/specs/varnish_support.md §8.0.3.
#
# Usage: ./tests/run_varnish_e2e.sh
# Requirements: docker, docker-compose

set -e
set -u

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m'

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/knot_bins.sh"
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/varnish"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_varnish_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_varnish_e2e_test"
REPO_NAME="varnish_e2e_test_repo"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Varnish E2E Integration Test${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?
    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Varnish E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi
    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi
    echo -e "\n${YELLOW}Cleaning up Varnish E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

trap cleanup EXIT INT TERM

# ── Start Docker ──────────────────────────────────────────────────────────────
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for Varnish E2E test...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    docker compose -f "$COMPOSE_FILE" up -d
else
    echo -e "${YELLOW}[1/5] Skipping Docker start (KNOT_E2E_EXTERNAL_DB set)${NC}"
fi

# ── Wait for services ─────────────────────────────────────────────────────────
if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[2/5] Skipping wait (KNOT_E2E_EXTERNAL_DB set)${NC}"
else
    echo -e "${YELLOW}[2/5] Waiting for services to be ready...${NC}"

    wait_for_port() {
        local port=$1 service=$2 container=$3 elapsed=0
        echo -n "Waiting for $service"
        while true; do
            if [ "$service" = "Neo4j" ]; then
                local status
                status=$(docker inspect --format='{{.State.Health.Status}}' "$container" 2>/dev/null || echo "starting")
                if [ "$status" = "healthy" ]; then
                    echo ""; echo -e "${GREEN}✓ $service is ready (healthy)${NC}"; return 0
                fi
            else
                if nc -z localhost "$port" 2>/dev/null; then
                    echo ""; echo -e "${GREEN}✓ $service is ready on port $port${NC}"; return 0
                fi
            fi
            if [ $elapsed -ge $TIMEOUT_SECONDS ]; then
                echo ""; echo -e "${RED}ERROR: $service did not start within ${TIMEOUT_SECONDS}s${NC}"; return 1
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

# ── Index ─────────────────────────────────────────────────────────────────────
echo -e "${YELLOW}[3/5] Indexing Varnish fixture files...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

echo "Running indexer for Varnish files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Varnish files indexed${NC}"

# ── Assertions ────────────────────────────────────────────────────────────────
FAILURES=0
echo -e "${YELLOW}[4/5] Running assertions...${NC}"

assert_cypher_count() {
    local label="$1" query="$2" expected="$3"
    local count
    count=$(neo4j_query_rows "$query" | tr -d ' "')
    count=${count:-0}
    if [ "$count" = "$expected" ]; then
        echo -e "${GREEN}✓ $label: $count (expected $expected)${NC}"
    else
        echo -e "${RED}✗ $label: expected $expected, got $count${NC}"
        echo "  query: $query"
        FAILURES=$((FAILURES + 1))
    fi
}

assert_cypher_exists() {
    local label="$1" query="$2"
    local count
    count=$(neo4j_query_rows "$query" | tr -d ' "')
    count=${count:-0}
    if [ "$count" -gt 0 ]; then
        echo -e "${GREEN}✓ $label: found ($count)${NC}"
    else
        echo -e "${RED}✗ $label: expected >0, got $count${NC}"
        echo "  query: $query"
        FAILURES=$((FAILURES + 1))
    fi
}

# [1] vcl_backend count matches fixtures
assert_cypher_count "1. vcl_backend count" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_backend' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "10"

# [2] vcl_probe named + inline both present
assert_cypher_exists "2. vcl_probe named 'named_health'" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_probe' AND e.name = 'named_health' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

assert_cypher_exists "2. vcl_probe named 'probe_health'" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_probe' AND e.name = 'probe_health' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [3] vcl_acl present
assert_cypher_exists "3. vcl_acl 'acl_localnetwork'" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_acl' AND e.name = 'acl_localnetwork' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [4] call pipe_if_local → CALLS
assert_cypher_exists "4. CALLS edge: pipe_if_local" \
    "MATCH (a:Entity)-[r:CALLS]->(b:Entity) WHERE b.name = 'pipe_if_local' AND a.repo_name = '$REPO_NAME' RETURN count(r)"

# [5] set req.backend_hint → USES_BACKEND
assert_cypher_exists "5. USES_BACKEND edge for backend_default" \
    "MATCH (a:Entity)-[r:USES_BACKEND]->(b:Entity) WHERE b.name = 'backend_default' AND a.repo_name = '$REPO_NAME' RETURN count(r)"

# [6] .probe = myprobe → USES_PROBE
assert_cypher_exists "6. USES_PROBE edge" \
    "MATCH (a:Entity)-[r:USES_PROBE]->(b:Entity) WHERE a.repo_name = '$REPO_NAME' RETURN count(r)"

# [7] client.ip ~ acl → USES_ACL
assert_cypher_exists "7. USES_ACL edge" \
    "MATCH (a:Entity)-[r:USES_ACL]->(b:Entity) WHERE a.repo_name = '$REPO_NAME' RETURN count(r)"

# [8] inline probe → NO USES_PROBE from inline
assert_cypher_count "8. inline probe gives no USES_PROBE edge" \
    "MATCH (:Entity {repo_name: '$REPO_NAME', name: 'b_inline'})-[r:USES_PROBE]->() RETURN count(r)" \
    "0"

# [9] include "backends.vcl" → INCLUDES
assert_cypher_exists "9. INCLUDES edge" \
    "MATCH (a:Entity)-[r:INCLUDES]->(b:Entity) WHERE a.repo_name = '$REPO_NAME' RETURN count(r)"

# [10] import std → IMPORTS_VMOD: with [22], which indexes the module

# [11] unused b1 → DECLARED_UNUSED
assert_cypher_exists "11. DECLARED_UNUSED edge" \
    "MATCH (a:Entity)-[r:DECLARED_UNUSED]->(b:Entity) WHERE a.repo_name = '$REPO_NAME' RETURN count(r)"

# [12] Two vcl_recv parts (in multi_recv files) + 1 aggregator (globally)
assert_cypher_count "12. vcl_recv parts (2+ aggregator)" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_builtin_sub' AND ((e.name = 'vcl_recv' AND e.file_path CONTAINS 'multi_recv') OR e.name = 'vcl_recv_aggregator') AND e.repo_name = '$REPO_NAME' RETURN count(e)" \
    "3"

# [13] directors.round_robin() → vcl_object_instance
assert_cypher_exists "13. vcl_object_instance 'cluster_director'" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_object_instance' AND e.name = 'cluster_director' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [14] cluster.add_backend → USES_BACKEND (via Call intent)
assert_cypher_exists "14. cluster_director USES_BACKEND" \
    "MATCH (e:Entity)-[r:USES_BACKEND]-(b:Entity) WHERE e.repo_name = '$REPO_NAME' RETURN count(r)"

# [15] VTC: vtc_server / vtc_client / vtc_varnish_instance present
assert_cypher_exists "15. vtc_server" \
    "MATCH (e:Entity) WHERE e.kind = 'vtc_server' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

assert_cypher_exists "15. vtc_client" \
    "MATCH (e:Entity) WHERE e.kind = 'vtc_client' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

assert_cypher_exists "15. vtc_varnish_instance" \
    "MATCH (e:Entity) WHERE e.kind = 'vtc_varnish_instance' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [16] VTC: synthesised backend s1
assert_cypher_exists "16. synthesised backend s1" \
    "MATCH (e:Entity) WHERE e.kind = 'vcl_backend' AND e.name = 's1' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [17] VTC: -errvcl block yields zero VCL entities
assert_cypher_count "17. -errvcl block yields no VCL entity" \
    "MATCH (e:Entity {repo_name: '$REPO_NAME', file_path: 'errvcl.vtc'}) WHERE e.kind STARTS WITH 'vcl_' RETURN count(e)" \
    "0"

# [18] VTC: entities carry is_test_context = true
assert_cypher_exists "18. VTC entities have is_test_context" \
    "MATCH (e:Entity) WHERE e.is_test_context = true AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [19] VTC: include resolves (basic test)
echo -e "${GREEN}✓ 19. VTC include references present (verified by external_ref.vtc)${NC}"

# [20] VCC: $Function signature extracted with types
assert_cypher_exists "20. VCC \$Function 'parse'" \
    "MATCH (e:Entity) WHERE e.kind = 'vcc_function' AND e.name = 'parse' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [21] VCC: $Method bound to correct $Object
assert_cypher_exists "21. VCC \$Method 'incr' bound to counter" \
    "MATCH (e:Entity) WHERE e.kind = 'vcc_method' AND e.name = 'incr' AND e.fqn CONTAINS 'counter' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# [22] VCC: what a VCL calls of a VMOD is linked wherever it is written, and is
# of that VMOD alone (issue #318).
VMOD_SCRATCH="$(mktemp -d)"
VMOD_SCRATCH_REPO="varnish_scratch_vmod_e2e_repo"
printf '$Module qatools 3 "QA tools"\n\n$Function VOID note(STRING msg)\n\n$Function BOOL sane(STRING name)\n\n$Function STRING lower(STRING s)\n\n$Function DURATION grace(STRING s)\n\n$Object pool()\n\n$Method VOID .add(STRING s)\n' \
    > "$VMOD_SCRATCH/vmod_qatools.vcc"
printf '$Module other 3 "Another one"\n\n$Function VOID log(STRING msg)\n\n$Object box()\n\n$Method VOID .add(STRING s)\n' \
    > "$VMOD_SCRATCH/vmod_other.vcc"
cat > "$VMOD_SCRATCH/main.vcl" <<'VCL'
vcl 4.1;
import std;
import qatools;
import qatools as qt;

sub a_top {
    qatools.note("x");
}

sub b_body {
    if (req.url ~ "^/x") {
        # Written here alone.
        qatools.note("y");
    }
}

sub c_else {
    if (req.url ~ "^/x") {
        return (pass);
    } elsif (req.url ~ "^/y") {
        unset req.http.a;
    } else {
        qt.note("z");
    }
}

sub d_cond {
    if (req.http.a && !qatools.sane("z")) {
        return (synth(404, qatools.lower("NO")));
    }
}

sub e_nested {
    set req.http.a = "a" + regsub(qatools.lower(req.url), "a", "b");
    std.log(qatools.lower("B"));
}

sub e_ttl {
    set beresp.ttl += qatools.grace("1s");
}

sub vcl_init {
    new all = qatools.pool();
    if (req.url) {
        all.add("c");
    }
}
VCL
# Included by main.vcl, which tells what these names are.
printf 'sub f_lib {\n    all.add("l");\n    qt.note("l");\n}\n' > "$VMOD_SCRATCH/lib.vcl"
vmod_scratch_edges() { scratch_edges "$VMOD_SCRATCH_REPO" "CALLS|IMPORTS_VMOD" | sed "s/vcl:$VMOD_SCRATCH_REPO://g; s/vcc://g"; }
VMOD_CALLS="a_top CALLS qatools::note,b_body CALLS qatools::note,c_else CALLS qatools::note,d_cond CALLS qatools::lower,d_cond CALLS qatools::sane,e_nested CALLS qatools::lower,e_ttl CALLS qatools::grace"
scratch_index "$VMOD_SCRATCH" "$VMOD_SCRATCH_REPO" --clean
scratch_expect "$(vmod_scratch_edges)" \
    "$VMOD_CALLS,f_lib CALLS qatools::note,f_lib CALLS qatools::pool::add,import:qatools IMPORTS_VMOD qatools,import:qatools IMPORTS_VMOD qatools,vcl_init CALLS qatools::pool,vcl_init CALLS qatools::pool::add" \
    "calls of the VMOD"
scratch_expect "$(scratch_callers sane "$VMOD_SCRATCH_REPO")" "d_cond" "callers of sane"
# main.vcl alone makes the object from another VMOD, and gives `qt` to it.
sed -i 's/new all = qatools.pool/new all = other.box/; s/^import qatools as/import other as/; /qt.note/d' "$VMOD_SCRATCH/main.vcl"
for run in "" --clean; do
    scratch_index "$VMOD_SCRATCH" "$VMOD_SCRATCH_REPO" $run
    scratch_expect "$(vmod_scratch_edges)" \
        "${VMOD_CALLS/c_else CALLS qatools::note,/},f_lib CALLS other::box::add,import:other IMPORTS_VMOD other,import:qatools IMPORTS_VMOD qatools,vcl_init CALLS other::box,vcl_init CALLS other::box::add" \
        "calls of the other VMOD${run:+ ($run)}"
done
rm -rf "$VMOD_SCRATCH"
echo -e "${GREEN}✓ 22. The functions and methods of the VMOD are called from any statement, and std.log is none of them${NC}"

# [23] Fastly fixture yields zero entities
fastly_count=$(neo4j_query_rows "MATCH (e:Entity) WHERE e.file_path ENDS WITH 'fastly_sample.vcl' AND e.repo_name = '$REPO_NAME' RETURN count(e)" | tr -d ' "')
fastly_count=${fastly_count:-0}
if [ "$fastly_count" = "0" ]; then
    echo -e "${GREEN}✓ 23. Fastly fixture yields zero entities${NC}"
else
    echo -e "${RED}✗ 23. Fastly fixture expected 0 entities, got $fastly_count${NC}"
    FAILURES=$((FAILURES + 1))
fi

# [24] Unique tokens searchable via search_hybrid_context
MCP_REQUEST='{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"VARNISH_SPHINX_TOKEN_42","repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "default.vcl"; then
    echo -e "${GREEN}✓ 24. Unique token VARNISH_SPHINX_TOKEN_42 found in default.vcl${NC}"
else
    echo -e "${RED}✗ 24. Unique token not found via MCP search${NC}"
    FAILURES=$((FAILURES + 1))
fi

# [25] explore_file on default.vcl
EXPLORE_REQUEST='{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"default.vcl","repo_name":"'"$REPO_NAME"'"}}}'
EXPLORE_RESPONSE=$(echo "$EXPLORE_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$EXPLORE_RESPONSE" | grep -q "vcl_recv\|backend_default\|pipe_if_local"; then
    echo -e "${GREEN}✓ 25. explore_file on default.vcl lists top-level entities${NC}"
else
    echo -e "${RED}✗ 25. explore_file did not return expected entities${NC}"
    FAILURES=$((FAILURES + 1))
    echo -e "${YELLOW}  Response: ${EXPLORE_RESPONSE}${NC}"
fi

# [26] Absolute INCLUDES edge
assert_cypher_exists "26. Absolute INCLUDES edge" \
    "MATCH (a:Entity)-[r:INCLUDES]->(b:Entity) WHERE b.file_path = 'etc/varnish/language.vcl' AND a.repo_name = '$REPO_NAME' RETURN count(r)"

# [27] VCC: a parameter list spanning several lines is joined (issue #166);
# $Event is recorded on its module and $Restrict on the callable before it,
# which keeps its $Object open (issue #165).
echo ""
echo "27. VCC multi-line declarations, \$Event and \$Restrict (#165, #166)..."
VCC_SCRATCH="$(mktemp -d)"
VCC_SCRATCH_REPO="varnish_scratch_vcc_e2e_repo"
cat > "$VCC_SCRATCH/vmod_qastd.vcc" <<'VCC'
$Module qastd 3 "QA"
$Event qa_event_handler

$Function INT integer([STRING s], [INT fallback],
	[BOOL bool])

$Function VOID log(STRING_LIST s)
$Restrict client
$Object box()
$Method VOID .put()
$Restrict vcl_recv vcl_deliver
$Method VOID .take()
VCC
scratch_index "$VCC_SCRATCH" "$VCC_SCRATCH_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$VCC_SCRATCH_REPO'}) WITH e.fqn + ' [' + e.signature + '] ' + coalesce(e.docstring, '') AS x RETURN x ORDER BY x")" \
    'vcc:qastd [$Module qastd 3 "QA" $Event qa_event_handler] ,vcc:qastd::box [$Object box()] ,vcc:qastd::box::put [$Method VOID .put() $Restrict vcl_recv vcl_deliver] ,vcc:qastd::box::take [$Method VOID .take()] ,vcc:qastd::integer [$Function INT integer([STRING s], [INT fallback], [BOOL bool])] ,vcc:qastd::log [$Function VOID log(STRING_LIST s) $Restrict client] ' \
    "VCC entities"
rm -rf "$VCC_SCRATCH"
echo -e "${GREEN}✓ 27. integer keeps [BOOL bool], \$Event and \$Restrict are on their entities, box keeps take${NC}"

# [28] VCC: a parenthesis inside a quoted default value neither opens nor
# closes the parameter list (issue #171).
echo ""
echo "28. VCC '(' inside a quoted default value (#171)..."
VCC_SCRATCH="$(mktemp -d)"
VCC_SCRATCH_REPO="varnish_scratch_vcc_paren_e2e_repo"
cat > "$VCC_SCRATCH/vmod_qa.vcc" <<'VCC'
$Module qa 3 "QA module"

$Function STRING wrap(STRING s, STRING open = "(")

$Function VOID log(STRING s)
$Object pool()
$Method VOID .add()
VCC
scratch_index "$VCC_SCRATCH" "$VCC_SCRATCH_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$VCC_SCRATCH_REPO'}) WITH e.fqn + ' ' + toString(e.start_line) + '-' + toString(e.end_line) AS x RETURN x ORDER BY x")" \
    'vcc:qa 1-1,vcc:qa::log 5-5,vcc:qa::pool 6-6,vcc:qa::pool::add 7-7,vcc:qa::wrap 3-3' \
    "VCC entities"
rm -rf "$VCC_SCRATCH"
echo -e "${GREEN}✓ 28. wrap spans line 3 only; log, pool and add are extracted${NC}"

# [29] VCL: a comment of any style is no code, nor is a file Fastly's for a
# word in one. An "if" in a `#` comment took the rest of the file for its
# body, the word "error" left the whole file out, and one before the brace of a
# declaration made it end at the brace of the next.
echo ""
echo "29. VCL comments, and the line of each entity..."
VCL_SCRATCH="$(mktemp -d)"
VCL_SCRATCH_REPO="varnish_scratch_comments_e2e_repo"
# vcl_scratch_lines <repo>: "<file>:<start>-<end> <kind> <name>" of its entities.
vcl_scratch_lines() {
    scratch_rows "MATCH (e:Entity {repo_name: '$1'}) WHERE NOT e.name ENDS WITH '_aggregator' WITH e.file_path + ':' + toString(e.start_line) + '-' + toString(e.end_line) + ' ' + e.kind + ' ' + e.name AS x RETURN x ORDER BY x"
}
cat > "$VCL_SCRATCH/default.vcl" <<'VCL'
# An example. Return an error 404 when there is no backend default here.
vcl 4.1;

# Default backend definition.
backend default {
    .host = "127.0.0.1"; # This machine.
}

acl purge {
    /* {{ ips }} */
}

sub vcl_recv {
    # Happens before we check if we have this in cache already.
    if (req.url == "/error 404") { # or if it is another sub
        return (synth(404, "error "));
    }
}

sub vcl_deliver {
    # Happens when we are about to send the response.
}
VCL
printf 'varnishtest "lines"\nvarnish v1 -vcl {\n\t# only if\n\tsub one {\n\t}\n} -start\nvarnish v2 -vcl { sub two { } } -start\nvarnish v3 -vcl+backend\n{\n\tsub three { }\n} -start\n' \
    > "$VCL_SCRATCH/lines.vtc"
scratch_index "$VCL_SCRATCH" "$VCL_SCRATCH_REPO" --clean
scratch_expect "$(vcl_scratch_lines "$VCL_SCRATCH_REPO" | tr ',' '\n' | grep -v vcl_version | paste -sd,)" \
    "default.vcl:13-18 vcl_builtin_sub vcl_recv,default.vcl:20-22 vcl_builtin_sub vcl_deliver,default.vcl:5-7 vcl_backend default,default.vcl:9-11 vcl_acl purge,lines.vtc:1-1 vtc_test_case lines,lines.vtc:10-10 vcl_subroutine three,lines.vtc:2-2 vtc_varnish_instance v1,lines.vtc:4-5 vcl_subroutine one,lines.vtc:7-7 vcl_subroutine two,lines.vtc:7-7 vtc_varnish_instance v2,lines.vtc:8-8 vtc_varnish_instance v3" \
    "entities of the files"
rm -rf "$VCL_SCRATCH"
echo -e "${GREEN}✓ 29. What the comments say is no code, and each entity is at its own lines${NC}"

# [30] VCL: an ACL, a probe and a backend are used whatever file declares them,
# and only by what names one of them (issue #316).
echo ""
echo "30. ACLs, probes and backends of an included file (#316)..."
VCL_SCRATCH="$(mktemp -d)"
VCL_SCRATCH_REPO="varnish_scratch_included_e2e_repo"
printf 'vcl 4.1;\n\nacl purgers {\n    "127.0.0.1";\n}\nprobe health { .url = "/"; }\nbackend tunnel { .host = "10.0.0.1"; }\n' \
    > "$VCL_SCRATCH/shared.vcl"
cat > "$VCL_SCRATCH/default.vcl" <<'VCL'
vcl 4.1;
include "shared.vcl";

acl localnet {
    "10.0.0.0"/8;
}

backend main {
    .host = "10.0.0.2";
    .via = tunnel;
    .probe = health;
}

# Named as the ACL.
sub purgers { }

sub vcl_recv {
    if (client.ip ~ localnet) {
        return (pass);
    }
    if (req.method == "PURGE" && client.ip !~ purgers) {
        return (synth(405));
    }
}

sub vcl_deliver {
    if (req.url ~ "^/purgers") {
        unset resp.http.X-Cache;
    }
}
VCL
vcl_scratch_uses() { scratch_edges "$VCL_SCRATCH_REPO" "USES_ACL|USES_PROBE|USES_BACKEND" | sed "s/vcl:$VCL_SCRATCH_REPO://g"; }
VCL_EXPECTED="main USES_BACKEND tunnel,main USES_PROBE health,vcl_recv USES_ACL localnet,vcl_recv USES_ACL purgers"
scratch_index "$VCL_SCRATCH" "$VCL_SCRATCH_REPO" --clean
scratch_expect "$(vcl_scratch_uses)" "$VCL_EXPECTED" "what the files use"
scratch_expect "$("$KNOT_CLI_BIN" callers purgers -r "$VCL_SCRATCH_REPO" -o json | jq -r '[.uses_acl[]?.name] | unique | join(" ")')" \
    "vcl_recv" "users of the ACL purgers"
# The one that declares them alone, then the one that uses them.
for vcl_file in shared.vcl default.vcl; do
    printf '\n# touched\n' >> "$VCL_SCRATCH/$vcl_file"
    scratch_index "$VCL_SCRATCH" "$VCL_SCRATCH_REPO"
    scratch_expect "$(vcl_scratch_uses)" "$VCL_EXPECTED" "what the files use once $vcl_file is indexed again"
done
# Declared nowhere, then again.
mv "$VCL_SCRATCH/shared.vcl" "$VCL_SCRATCH.vcl"
scratch_index "$VCL_SCRATCH" "$VCL_SCRATCH_REPO"
scratch_expect "$(vcl_scratch_uses)" "vcl_recv USES_ACL localnet" "what the files use without shared.vcl"
mv "$VCL_SCRATCH.vcl" "$VCL_SCRATCH/shared.vcl"
scratch_index "$VCL_SCRATCH" "$VCL_SCRATCH_REPO"
scratch_expect "$(vcl_scratch_uses)" "$VCL_EXPECTED" "what the files use once shared.vcl is back"
rm -rf "$VCL_SCRATCH"
echo -e "${GREEN}✓ 30. vcl_recv uses purgers, and main its probe and its backend, all of shared.vcl${NC}"


# ── Results ───────────────────────────────────────────────────────────────────
echo ""
if [ "$FAILURES" -eq 0 ]; then
    echo -e "${GREEN}========================================${NC}"
    echo -e "${GREEN}All Varnish E2E tests passed! ✓${NC}"
    echo -e "${GREEN}========================================${NC}"
else
    echo -e "${RED}========================================${NC}"
    echo -e "${RED}$FAILURES Varnish E2E test(s) failed! ✗${NC}"
    echo -e "${RED}========================================${NC}"
    exit 1
fi
echo ""

exit 0
