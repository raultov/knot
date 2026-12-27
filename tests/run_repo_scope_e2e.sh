#!/usr/bin/env bash
# E2E Integration Test Script for Repository Scope Selection (issue #19)
#
# Phase 0 BDD suite — written FIRST, must be RED before any production
# change lands. Maps 1:1 to §5 Gherkin scenarios in
# docs/specs/repo_scope_selection_plan.md.
#
# Group A — Sentinel:  all / ALL / * / omitted
# Group B — List:      union / restriction / whitespace / unknown / duplicates
# Group C — find_callers: all + list resolve both callers; single-repo guard
#             + reference repo attribution C4-C8 (v1.8.1; C9 = C1-C3 guards)
# Group D — explore_file: ambiguity without scope; resolution with scope
# Group E — JSON array form (MCP only)
# Group F — CLI parity:  --repo list / all / single / default
# Group G — Output labeling: every result row carries (repo: ...)
# Group H — MCP contract: repo_name declared as a name or an array (#131),
#             the handshake's websiteUrl (#129), integral-float and huge
#             max_results / max_targets / max_depth clamped (#130)
#
# Expected red: groups A / B / C (sentinel+list) / D (sentinel/array cases) /
# E / F (list/all cases) / G FAIL — current code treats "scope_alpha,scope_beta"
# and "all" as one literal repo name → 0 hits. Regression-guard scenarios
# (single repo, omitted repo) PASS — that documents current behavior.
#
# Usage: ./tests/run_repo_scope_e2e.sh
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
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
FIXTURE_ROOT="$SCRIPT_DIR/testing_files/repo_scope"

# Per-repo source paths (each indexer run uses one of these as KNOT_REPO_PATH)
ALPHA_REPO_DIR="$FIXTURE_ROOT/scope_alpha"
BETA_REPO_DIR="$FIXTURE_ROOT/scope_beta"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_repo_scope_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_repo_scope_e2e"

ALPHA_REPO_NAME="scope_alpha"
BETA_REPO_NAME="scope_beta"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Repository Scope E2E (Phase 0 BDD)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

FAILURES=0
PASSES=0

cleanup() {
    local exit_code=$?
    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Repo scope E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi
    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi
    echo -e "\n${YELLOW}Cleaning up repo scope E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

trap cleanup EXIT INT TERM

pass() {
    local label="$1"
    echo -e "${GREEN}✓ $label${NC}"
    PASSES=$((PASSES + 1))
}

fail() {
    local label="$1"
    echo -e "${RED}✗ $label${NC}"
    FAILURES=$((FAILURES + 1))
}

assert_pass() {
    local label="$1" expected="$2"
    shift 2
    if "$@" | grep -qiE "$expected"; then
        pass "$label"
    else
        fail "$label (no match for /$expected/)"
    fi
}

assert_fail() {
    local label="$1" forbidden="$2"
    shift 2
    if "$@" | grep -qiE "$forbidden"; then
        fail "$label (forbidden match /$forbidden/ found)"
    else
        pass "$label"
    fi
}

# ── Start Docker ─────────────────────────────────────────────────────────────
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for repo scope E2E test...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    # Also wipe any stale .knot state inside the fixtures
    rm -rf "$ALPHA_REPO_DIR/.knot" "$BETA_REPO_DIR/.knot" 2>/dev/null || true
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

# ── Build binaries ───────────────────────────────────────────────────────────
echo -e "${YELLOW}[3/5] Building knot binaries...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

# ── Helpers (copied from run_groovy_e2e.sh L137-198) ─────────────────────────
run_indexer() {
    local repo="$1" repo_dir="$2" clean_flag="${3:-}"
    echo -n "Indexing $repo... "
    env \
        KNOT_REPO_PATH="$repo_dir" \
        KNOT_REPO_NAME="$repo" \
        KNOT_NEO4J_URI="$NEO4J_URI" \
        KNOT_NEO4J_USER="$NEO4J_USER" \
        KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" \
        KNOT_QDRANT_URL="$QDRANT_URL" \
        KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" \
        "$KNOT_INDEXER_BIN" $clean_flag 2>/dev/null
    echo -e "${GREEN}✓${NC}"
}

call_mcp() {
    local request="$1"
    echo "$request" | env \
        KNOT_NEO4J_URI="$NEO4J_URI" \
        KNOT_NEO4J_USER="$NEO4J_USER" \
        KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" \
        KNOT_QDRANT_URL="$QDRANT_URL" \
        KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" \
        "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1
}

call_cli() {
    local cwd="$1"
    shift
    ( cd "$cwd" && env \
        KNOT_NEO4J_URI="$NEO4J_URI" \
        KNOT_NEO4J_USER="$NEO4J_USER" \
        KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" \
        KNOT_QDRANT_URL="$QDRANT_URL" \
        KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" \
        "$KNOT_CLI_BIN" "$@" ) 2>/dev/null
}

# Helper for eventually consistent searches (Qdrant)
retry_match() {
    local expected="$1"
    shift
    local max_attempts=10
    local attempt=1
    while [ $attempt -le $max_attempts ]; do
        if "$@" | grep -qiE "$expected"; then
            return 0
        fi
        sleep 1
        attempt=$((attempt + 1))
    done
    return 1
}

# ── Index both repos into the SAME collection ────────────────────────────────
echo -e "${YELLOW}[4/5] Indexing scope_alpha and scope_beta into shared collection...${NC}"

INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
run_indexer "$ALPHA_REPO_NAME" "$ALPHA_REPO_DIR" "${INDEXER_FLAGS[*]}"

# Reset INDEXER_FLAGS for second index (no --clean on subsequent repo)
run_indexer "$BETA_REPO_NAME" "$BETA_REPO_DIR" ""

# Single sleep after the second indexing for graph eventual consistency
sleep 5

# ── Assertions (groups A through G) ──────────────────────────────────────────
echo -e "${YELLOW}[5/5] Running assertions...${NC}"

# Assertion block must not abort on first failure — the FAILURES counter
# drives the exit code. The CLI may legitimately return non-zero (e.g.
# argument errors when --repo is passed an unrecognized literal), and we
# want each assertion to be evaluated independently.
set +e

echo ""
echo -e "${BLUE}── Group A: Sentinel (all / ALL / * / omitted) ──${NC}"

# Discriminator: BetaSearchService is unique to scope_beta. Each sentinel
# scenario expects BetaSearchService to appear when the scope widens to
# include scope_beta; with the current code it doesn't (the literal token
# is treated as a repo name → 0 hits), so these scenarios go RED.

# A1: search "BetaSearchService" with repo_name "all" → must appear
REQUEST_ALL='{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"all"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_ALL"; then
    pass "A1. MCP search with repo_name 'all' finds BetaSearchService (scope_beta)"
else
    fail "A1. MCP search with repo_name 'all' (expected BetaSearchService from scope_beta)"
fi

# A2: case-insensitive "ALL"
REQUEST_ALL_UPPER='{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"ALL"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_ALL_UPPER"; then
    pass "A2. MCP search with repo_name 'ALL' (case-insensitive) finds BetaSearchService"
else
    fail "A2. MCP search with repo_name 'ALL' (expected BetaSearchService)"
fi

# A3: star sentinel "*"
REQUEST_STAR='{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"*"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_STAR"; then
    pass "A3. MCP search with repo_name '*' (star sentinel) finds BetaSearchService"
else
    fail "A3. MCP search with repo_name '*' (expected BetaSearchService)"
fi

# A4: star wins over list ("scope_alpha,*")
REQUEST_STAR_LIST='{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"scope_alpha,*"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_STAR_LIST"; then
    pass "A4. MCP search with 'scope_alpha,*' (star wins) finds BetaSearchService"
else
    fail "A4. MCP search with 'scope_alpha,*' (star wins, expected BetaSearchService)"
fi

# A5: omitted repo_name searches across all repos (regression guard — passes today)
REQUEST_OMITTED='{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_OMITTED"; then
    pass "A5. MCP search without repo_name finds BetaSearchService (regression guard)"
else
    fail "A5. MCP search without repo_name (regression guard, expected BetaSearchService)"
fi

echo ""
echo -e "${BLUE}── Group B: Comma-separated list ──${NC}"

# B1: comma list unions the listed repos — search for BetaSearchService
REQUEST_LIST='{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"scope_alpha,scope_beta"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_LIST"; then
    pass "B1. MCP search with 'scope_alpha,scope_beta' list finds BetaSearchService"
else
    fail "B1. MCP search with 'scope_alpha,scope_beta' list (expected BetaSearchService)"
fi

# B2: single repo "scope_alpha" — must NOT include BetaSearchService (regression guard)
REQUEST_ALPHA_ONLY='{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"scope_alpha"}}}'
RESP_ALPHA_ONLY=$(call_mcp "$REQUEST_ALPHA_ONLY")
if echo "$RESP_ALPHA_ONLY" | grep -qiE "BetaSearchService"; then
    fail "B2. MCP search 'BetaSearchService' with 'scope_alpha' must NOT include BetaSearchService (regression guard)"
else
    pass "B2. MCP search 'BetaSearchService' with 'scope_alpha' excludes scope_beta (regression guard)"
fi

# B3: whitespace around tokens tolerated (" scope_alpha , scope_beta ")
REQUEST_WS='{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":" scope_alpha , scope_beta "}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_WS"; then
    pass "B3. MCP search with whitespace-padded list finds BetaSearchService"
else
    fail "B3. MCP search with whitespace-padded list (expected BetaSearchService)"
fi

# B4: unknown repo in list degrades gracefully (BetaSearchService must be excluded)
REQUEST_UNKNOWN='{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"scope_alpha,scope_gamma"}}}'
RESP_UNKNOWN=$(call_mcp "$REQUEST_UNKNOWN")
if echo "$RESP_UNKNOWN" | grep -qiE "BetaSearchService"; then
    fail "B4. MCP search with unknown repo must NOT include BetaSearchService"
else
    pass "B4. MCP search with unknown repo excludes scope_beta"
fi

# B5: duplicate tokens collapse ("scope_beta,scope_beta") — finds BetaSearchService
REQUEST_DUP='{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":"scope_beta,scope_beta"}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_DUP"; then
    pass "B5. MCP search with duplicate tokens finds BetaSearchService"
else
    fail "B5. MCP search with duplicate tokens (expected BetaSearchService)"
fi

echo ""
echo -e "${BLUE}── Group C: find_callers across scopes ──${NC}"

# C1: find_callers "SharedUtil.work" with repo_name "all" → both callers
REQUEST_C_ALL='{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"SharedUtil.work","repo_name":"all"}}}'
RESP_C_ALL=$(call_mcp "$REQUEST_C_ALL")
if echo "$RESP_C_ALL" | grep -q "alphaCaller"; then
    pass "C1. find_callers SharedUtil.work 'all' includes alphaCaller"
else
    fail "C1. find_callers SharedUtil.work 'all' (expected alphaCaller)"
fi
if echo "$RESP_C_ALL" | grep -q "betaCaller"; then
    pass "C1. find_callers SharedUtil.work 'all' includes betaCaller"
else
    fail "C1. find_callers SharedUtil.work 'all' (expected betaCaller)"
fi

# C2: find_callers "SharedUtil.work" with two-repo list
REQUEST_C_LIST='{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"SharedUtil.work","repo_name":"scope_alpha,scope_beta"}}}'
RESP_C_LIST=$(call_mcp "$REQUEST_C_LIST")
if echo "$RESP_C_LIST" | grep -q "alphaCaller" && echo "$RESP_C_LIST" | grep -q "betaCaller"; then
    pass "C2. find_callers SharedUtil.work with list includes both callers"
else
    fail "C2. find_callers SharedUtil.work with list (expected both callers)"
fi

# C3: single-repo guard — find_callers with scope_alpha shows alphaCaller only
REQUEST_C_ALPHA='{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"SharedUtil.work","repo_name":"scope_alpha"}}}'
RESP_C_ALPHA=$(call_mcp "$REQUEST_C_ALPHA")
if echo "$RESP_C_ALPHA" | grep -q "alphaCaller"; then
    pass "C3. find_callers SharedUtil.work 'scope_alpha' includes alphaCaller (regression guard)"
else
    fail "C3. find_callers SharedUtil.work 'scope_alpha' (regression guard, expected alphaCaller)"
fi
if echo "$RESP_C_ALPHA" | grep -q "betaCaller"; then
    fail "C3. find_callers SharedUtil.work 'scope_alpha' must NOT include betaCaller (regression guard)"
else
    pass "C3. find_callers SharedUtil.work 'scope_alpha' excludes betaCaller (regression guard)"
fi

# ── Reference repo attribution (v1.8.1) ──
# C4: MCP find_callers with scope "all" labels each caller with its repo.
if echo "$RESP_C_ALL" | grep -q "(repo: scope_alpha)" && echo "$RESP_C_ALL" | grep -q "(repo: scope_beta)"; then
    pass "C4. find_callers 'SharedUtil.work' 'all' labels callers (repo: scope_alpha) and (repo: scope_beta)"
else
    fail "C4. find_callers 'SharedUtil.work' 'all' missing per-repo labels (expected (repo: scope_alpha) and (repo: scope_beta))"
fi

# C5: CLI parity — knot callers "SharedUtil.work" --repo all labels both repos.
CLI_C5=$(call_cli "$PROJECT_ROOT" callers "SharedUtil.work" --repo all)
if echo "$CLI_C5" | grep -q "(repo: scope_alpha)" && echo "$CLI_C5" | grep -q "(repo: scope_beta)"; then
    pass "C5. CLI callers --repo all labels both (repo: scope_alpha) and (repo: scope_beta)"
else
    fail "C5. CLI callers --repo all missing per-repo labels (expected both repos)"
fi

# C6: JSON output carries the raw fields — every row of every non-empty bucket
# has a non-null "repo_name", and both repos appear as values.
CLI_C6=$(call_cli "$PROJECT_ROOT" callers "SharedUtil.work" --repo all --output json)
REPO_FIELDS=$(echo "$CLI_C6" | grep -c '"repo_name"' || true)
NULL_REPOS=$(echo "$CLI_C6" | grep -c '"repo_name": null' || true)
if [ "$REPO_FIELDS" -ge 2 ] && [ "$NULL_REPOS" -eq 0 ]; then
    pass "C6. callers JSON carries non-null repo_name fields ($REPO_FIELDS fields, $NULL_REPOS nulls)"
else
    fail "C6. callers JSON attribution broken ($REPO_FIELDS repo_name fields, $NULL_REPOS nulls, expected >= 2 fields / 0 nulls)"
fi
if echo "$CLI_C6" | grep -q '"repo_name": "scope_alpha"' && echo "$CLI_C6" | grep -q '"repo_name": "scope_beta"'; then
    pass "C6. callers JSON rows name both scope_alpha and scope_beta"
else
    fail "C6. callers JSON rows missing per-repo values (expected scope_alpha and scope_beta)"
fi

# C7: resolution targets are labeled — the resolution block lists 2 targets,
# each bullet carrying a distinct (repo: ...) annotation.
CLI_C7=$(call_cli "$PROJECT_ROOT" callers "SharedUtil.work" --repo all --output markdown)
RES_BLOCK=$(echo "$CLI_C7" | sed -n '/^Resolved to/,/^## /p')
if echo "$RES_BLOCK" | grep -q "Resolved to 2 targets" \
   && echo "$RES_BLOCK" | grep -q "(repo: scope_alpha)" \
   && echo "$RES_BLOCK" | grep -q "(repo: scope_beta)"; then
    pass "C7. resolution block lists 2 targets labeled with distinct repos"
else
    fail "C7. resolution block missing labeled targets (expected 2 targets with distinct (repo: ...) annotations)"
fi

# C8 (regression guard): single-repo scope still labels, and only its own repo.
if echo "$RESP_C_ALPHA" | grep -q "(repo: scope_alpha)" && ! echo "$RESP_C_ALPHA" | grep -q "(repo: scope_beta)"; then
    pass "C8. find_callers 'scope_alpha' labels with scope_alpha only (regression guard)"
else
    fail "C8. find_callers 'scope_alpha' label guard failed (expected only (repo: scope_alpha), never scope_beta)"
fi

# C9 (regression guard): existing Group C row assertions (C1/C2/C3) remain
# green — alphaCaller/betaCaller presence and single-repo exclusion above.

echo ""
echo -e "${BLUE}── Group D: explore_file ambiguity & resolution ──${NC}"

# D1: explore_file "src/index.ts" with no repo_name → ambiguous_path_candidates has 2 entries
REQUEST_D1='{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"src/index.ts"}}}'
RESP_D1=$(call_mcp "$REQUEST_D1")
if echo "$RESP_D1" | grep -q "ambiguous_path_candidates"; then
    pass "D1. explore_file 'src/index.ts' without scope returns ambiguous_path_candidates"
else
    fail "D1. explore_file 'src/index.ts' without scope (expected ambiguous_path_candidates)"
fi
# Count the repo_name keys of the candidates listed in the text result (each
# entry has one; inside the JSON-RPC string its quotes are escaped)
CAND_COUNT=$(echo "$RESP_D1" | grep -oE 'repo_name\\?"' | wc -l)
if [ "$CAND_COUNT" -ge 2 ]; then
    pass "D1. ambiguous_path_candidates contains >= 2 entries"
else
    fail "D1. ambiguous_path_candidates contains only $CAND_COUNT entries (expected >= 2)"
fi
# A partial structuredContent hid the outline from clients that prefer it
# (knot-server#12): the result must be text only.
if echo "$RESP_D1" | grep -q "structuredContent"; then
    fail "D1. explore_file must not return structuredContent"
else
    pass "D1. explore_file returns text only (no structuredContent)"
fi

# D2: explore_file "src/index.ts" with repo_name "scope_beta" → resolves without ambiguity
REQUEST_D2='{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"src/index.ts","repo_name":"scope_beta"}}}'
RESP_D2=$(call_mcp "$REQUEST_D2")
if echo "$RESP_D2" | grep -q "BetaSearchService"; then
    pass "D2. explore_file 'src/index.ts' with 'scope_beta' resolves to beta fixture"
else
    fail "D2. explore_file 'src/index.ts' with 'scope_beta' (expected BetaSearchService)"
fi
if echo "$RESP_D2" | grep -q "ambiguous_path_candidates"; then
    fail "D2. explore_file with scope should NOT be ambiguous"
else
    pass "D2. explore_file with scope resolves without ambiguity"
fi

echo ""
echo -e "${BLUE}── Group E: JSON array form ──${NC}"

# E1: repo_name as JSON array
REQUEST_E1='{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"BetaSearchService","repo_name":["scope_alpha","scope_beta"]}}}'
if retry_match "BetaSearchService" call_mcp "$REQUEST_E1"; then
    pass "E1. MCP search with repo_name JSON array finds BetaSearchService"
else
    fail "E1. MCP search with repo_name JSON array (expected BetaSearchService)"
fi

echo ""
echo -e "${BLUE}── Group F: CLI parity ──${NC}"

# F1: knot search "BetaSearchService" --repo "scope_alpha,scope_beta"
CLI_F1=$(call_cli "$PROJECT_ROOT" search "BetaSearchService" --repo "scope_alpha,scope_beta")
if echo "$CLI_F1" | grep -qiE "BetaSearchService"; then
    pass "F1. CLI search --repo list finds BetaSearchService"
else
    fail "F1. CLI search --repo list (expected BetaSearchService)"
fi

# F2: knot search "BetaSearchService" --repo all
CLI_F2=$(call_cli "$PROJECT_ROOT" search "BetaSearchService" --repo all)
if echo "$CLI_F2" | grep -qiE "BetaSearchService"; then
    pass "F2. CLI search --repo all finds BetaSearchService (scope_beta)"
else
    fail "F2. CLI search --repo all (expected BetaSearchService)"
fi

# F3: knot search "SharedUtil" --repo scope_beta (regression guard)
CLI_F3=$(call_cli "$PROJECT_ROOT" search "SharedUtil" --repo scope_beta)
if echo "$CLI_F3" | grep -qiE "SharedUtil"; then
    pass "F3. CLI search --repo scope_beta (regression guard, single-repo)"
else
    fail "F3. CLI search --repo scope_beta (regression guard, expected SharedUtil)"
fi

# F4: knot search "SharedUtil" from scope_alpha's dir — auto-detect default
CLI_F4=$(call_cli "$ALPHA_REPO_DIR" search "SharedUtil")
if echo "$CLI_F4" | grep -qiE "SharedUtil"; then
    pass "F4. CLI search without --repo (auto-detected default, regression guard)"
else
    fail "F4. CLI search without --repo (regression guard, expected SharedUtil from scope_alpha)"
fi

echo ""
echo -e "${BLUE}── Group G: Output labeling ──${NC}"

# G1: every result row in MCP multi-repo search carries (repo: scope_alpha|scope_beta)
REQUEST_G1='{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"SharedUtil","repo_name":"all","max_results":10}}}'
RESP_G1=$(call_mcp "$REQUEST_G1")
REPO_TAGS=$(echo "$RESP_G1" | grep -oE '\(repo: [^)]+\)' | wc -l)
if [ "$REPO_TAGS" -ge 2 ]; then
    pass "G1. Multi-repo MCP results carry (repo: ...) annotation ($REPO_TAGS tags)"
else
    fail "G1. Multi-repo MCP results missing (repo: ...) annotation (found $REPO_TAGS)"
fi
if echo "$RESP_G1" | grep -q "(repo: scope_alpha)" && echo "$RESP_G1" | grep -q "(repo: scope_beta)"; then
    pass "G1. (repo: ...) annotation names both scope_alpha and scope_beta"
else
    fail "G1. (repo: ...) annotation does not name both repos"
fi

# G2: CLI multi-repo search also labels every row
CLI_G2=$(call_cli "$PROJECT_ROOT" search "SharedUtil" --repo all)
REPO_TAGS_CLI=$(echo "$CLI_G2" | grep -oE '\(repo: [^)]+\)' | wc -l)
if [ "$REPO_TAGS_CLI" -ge 2 ]; then
    pass "G2. Multi-repo CLI results carry (repo: ...) annotation ($REPO_TAGS_CLI tags)"
else
    fail "G2. Multi-repo CLI results missing (repo: ...) annotation (found $REPO_TAGS_CLI)"
fi

echo ""
echo -e "${BLUE}── Group H: MCP schema, handshake and integer arguments ──${NC}"

# H1 (#131): every tool taking a repository scope declares repo_name as a
# name, an array of names or null; list_repo_dependencies takes one name.
REPO_NAME_FORMS=$(call_mcp '{"jsonrpc":"2.0","id":30,"method":"tools/list"}' \
    | jq -c '[.result.tools[] | select(.inputSchema.properties.repo_name) | {(.name): ([.inputSchema.properties.repo_name.anyOf[]?.type] + [.inputSchema.properties.repo_name.type // empty])}] | add')
SCOPE_FORMS='["string","array","null"]'
EXPECTED_FORMS="{\"search_hybrid_context\":$SCOPE_FORMS,\"find_callers\":$SCOPE_FORMS,\"explore_file\":$SCOPE_FORMS,\"list_files\":$SCOPE_FORMS,\"list_endpoints\":$SCOPE_FORMS,\"list_repo_dependencies\":[\"string\"]}"
if [ "$REPO_NAME_FORMS" = "$EXPECTED_FORMS" ]; then
    pass "H1. tools/list declares repo_name as a name, an array of names or null (#131)"
else
    fail "H1. tools/list repo_name forms: expected $EXPECTED_FORMS, got $REPO_NAME_FORMS"
fi

# H2 (#129): the handshake advertises the project's repository.
WEBSITE=$(call_mcp '{"jsonrpc":"2.0","id":31,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}' \
    | jq -r '.result.serverInfo.websiteUrl')
if [ "$WEBSITE" = "https://github.com/raultov/knot" ]; then
    pass "H2. initialize advertises websiteUrl https://github.com/raultov/knot (#129)"
else
    fail "H2. initialize websiteUrl: expected https://github.com/raultov/knot, got $WEBSITE"
fi

# H3-H5 (#130): an integral float (1000.0) or an integer beyond i64 is a
# request like any other, clamped with a notice, never taken for an absent
# one. 30 functions named func_NN give more results than the default of 5
# and more targets than the default of 25.
MANY_DIR=$(mktemp -d)
for i in $(seq -w 0 29); do
    printf 'def func_%s():\n    return %d\n\n\n' "$i" "$((10#$i))" >> "$MANY_DIR/funcs.py"
done
run_indexer "scope_many" "$MANY_DIR" --clean
mcp_text() {
    call_mcp "{\"jsonrpc\":\"2.0\",\"id\":32,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}" \
        | jq -r '.result.content[0].text'
}
for raw in 1000.0 18446744073709551615; do
    TEXT=$(mcp_text search_hybrid_context "{\"query\":\"func_\",\"repo_name\":\"scope_many\",\"detail\":\"brief\",\"max_results\":$raw}")
    RESULTS=$(echo "$TEXT" | grep -c '`func_' || true)
    if echo "$TEXT" | grep -qF "\`max_results\` was clamped from ${raw%.0} to the advertised maximum of 100" \
        && [ "$RESULTS" -gt 5 ]; then
        pass "H3. max_results $raw is clamped to 100 with a notice ($RESULTS results) (#130)"
    else
        fail "H3. max_results $raw: expected the clamp notice and more than 5 results, got $RESULTS results"
    fi
done
CALLERS_DEFAULT=$(mcp_text find_callers '{"entity_name":"func_","repo_name":"scope_many"}')
CALLERS_FLOAT=$(mcp_text find_callers '{"entity_name":"func_","repo_name":"scope_many","max_targets":500.0}')
if echo "$CALLERS_DEFAULT" | grep -qF "showing the first 25" && ! echo "$CALLERS_FLOAT" | grep -qF "Truncated"; then
    pass "H4. max_targets 500.0 lifts the default cap of 25 targets (#130)"
else
    fail "H4. max_targets 500.0 still truncated, or the default no longer truncates 30 targets"
fi
DEPTH_TEXT=$(mcp_text list_repo_dependencies '{"repo_name":"scope_many","max_depth":1000.0}')
if echo "$DEPTH_TEXT" | grep -qF '`max_depth` was clamped from 1000.0 to the advertised maximum of'; then
    pass "H5. max_depth 1000.0 is clamped with a notice (#130)"
else
    fail "H5. max_depth 1000.0 got no clamp notice: $DEPTH_TEXT"
fi
# H6 (#216): a scope of a type the schema forbids is an error, never every
# repository. An absent or null one is every repository.
MANY_FOUND='any(.result.content[]?.text; contains("func_"))'
scope_search() {
    call_mcp "{\"jsonrpc\":\"2.0\",\"id\":33,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}
WIDENED=""
for value in '[]' '[42]' '["scope_many",42]' 42 true '{"name":"scope_many"}'; do
    for call in "search_hybrid_context|{\"query\":\"func_\",\"repo_name\":$value}" \
        "find_callers|{\"entity_name\":\"func_\",\"repo_name\":$value}" "list_files|{\"repo_name\":$value}"; do
        RESP=$(scope_search "${call%%|*}" "${call#*|}")
        [ "$(echo "$RESP" | jq -r '.result.isError')" = "true" ] && echo "$RESP" | grep -q "Invalid 'repo_name'" \
            || WIDENED="$WIDENED ${call%%|*}:$value"
    done
done
if [ -z "$WIDENED" ]; then
    pass "H6. a repo_name of a wrong type is refused by every tool (#216)"
else
    fail "H6. repo_name accepted:$WIDENED"
fi
if [ "$(scope_search search_hybrid_context '{"query":"func_","repo_name":["scope_many"]}' | jq "$MANY_FOUND")" = "true" ] \
    && [ "$(scope_search search_hybrid_context '{"query":"func_","repo_name":null}' | jq -r '.result.isError // false')" = "false" ]; then
    pass "H7. an array of names and null are still scopes (#216)"
else
    fail "H7. an array of names or null is refused"
fi
rm -rf "$MANY_DIR"

# ── Group I: same-layout repositories ────────────────────────────────────────
echo ""
echo -e "${YELLOW}Group I: repositories with the same paths (#179, #181)${NC}"
TWIN_DIR="$(mktemp -d)"
for twin in a b; do
    mkdir -p "$TWIN_DIR/$twin"
    printf 'def normalize(x):\n    return x\n' > "$TWIN_DIR/$twin/util.py"
    printf 'from util import normalize\n\n\ndef run_%s():\n    return normalize(1)\n' "$twin" > "$TWIN_DIR/$twin/app.py"
    KNOT_REPO_PATH="$TWIN_DIR/$twin" KNOT_REPO_NAME="scope_twin_$twin" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
done
TWIN_MD=$("$KNOT_CLI_BIN" callers normalize -r scope_twin_a,scope_twin_b -o markdown 2>/dev/null)
# "<repo of the header>:<caller>" of each row under its ### Target: header.
TWIN_ROWS=$(echo "$TWIN_MD" | awk '/^### Target:/ { repo = $NF; sub(/\)$/, "", repo) } /^- \*\*`run_/ { split($0, part, "`"); print repo ":" part[2] }' | paste -sd, -)
if [ "$TWIN_ROWS" = "scope_twin_a:run_a,scope_twin_b:run_b" ]; then
    pass "I1. callers of same-path homonyms are listed under their own repository's target (#179)"
else
    fail "I1. expected run_a under scope_twin_a and run_b under scope_twin_b, got [$TWIN_ROWS]"
fi
mkdir -p "$TWIN_DIR/c/src" "$TWIN_DIR/d/lib/src"
printf 'package qa;\npublic class Util {\n  public void alpha() {}\n}\n' > "$TWIN_DIR/c/src/Util.java"
printf 'package qa.lib;\npublic class Util {\n  public void delta() {}\n}\n' > "$TWIN_DIR/d/lib/src/Util.java"
for twin in c d; do
    KNOT_REPO_PATH="$TWIN_DIR/$twin" KNOT_REPO_NAME="scope_twin_$twin" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
done
explore_candidates() {
    "$KNOT_CLI_BIN" explore "$1" -r "$2" -o json 2>/dev/null \
        | jq -r '"\(.file_matched) \([.ambiguous_path_candidates[]? | "\(.repo_name):\(.file_path)"] | sort | join(","))"'
}
TWIN_EXACT=$(explore_candidates src/Util.java scope_twin_c,scope_twin_d)
TWIN_SUFFIX=$(explore_candidates Util.java scope_twin_c,scope_twin_d)
TWIN_BOTH=$(explore_candidates util.py scope_twin_a,scope_twin_b)
if [ "$TWIN_EXACT" = "true " ] \
    && [ "$TWIN_SUFFIX" = "true scope_twin_c:src/Util.java,scope_twin_d:lib/src/Util.java" ] \
    && [ "$TWIN_BOTH" = "true scope_twin_a:util.py,scope_twin_b:util.py" ]; then
    pass "I2. an exact path of one repository is not ambiguous; a suffix or a shared path is (#181)"
else
    fail "I2. ambiguous candidates: exact [$TWIN_EXACT], suffix [$TWIN_SUFFIX], shared [$TWIN_BOTH]"
fi
rm -rf "$TWIN_DIR"

# ══════════════════════════════════════════════════════════════════════════════
# Group J — Arguments that would widen an answer, and names holding a '|'
# ══════════════════════════════════════════════════════════════════════════════
PIPE_DIR=$(mktemp -d)
mkdir -p "$PIPE_DIR/api" "$PIPE_DIR/core"
printf 'def pipe_alpha(): pass\n' > "$PIPE_DIR/api/a|b.py"
printf 'def pipe_beta(): pass\n' > "$PIPE_DIR/core/b.py"
KNOT_REPO_PATH="$PIPE_DIR" KNOT_REPO_NAME="scope|pipe" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
# "<isError> <text>" of a call of the tool $1 with the arguments $2.
tool_answer() {
    call_mcp "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}" \
        | jq -r 'select(.id == 1) | "\(.result.isError // false) \(.result.content[0].text)"'
}
WIDENED=""
for scope in '[]' '[""]' '[" "]' '[","]' '""' '" , "'; do
    ANSWER=$(tool_answer explore_file "{\"file_path\":\"core/b.py\",\"repo_name\":$scope}")
    [[ "$ANSWER" == "true "*"Invalid 'repo_name'"* && "$ANSWER" != *pipe_beta* ]] || WIDENED="$WIDENED $scope"
done
if [ -z "$WIDENED" ]; then
    pass "J1. a repo_name without any name is refused (#249)"
else
    fail "J1. a repo_name without any name answered:$WIDENED"
fi
UNFILTERED=""
for call in 'list_files path {"path":["api"]}' 'list_endpoints method {"method":["GET"]}' \
    'list_endpoints path {"path":1}' 'list_repositories filter {"filter":["x"]}' \
    'find_callers kinds {"entity_name":"pipe_beta","kinds":["callable"]}' \
    'search_hybrid_context kinds {"query":"pipe","kinds":["callable"]}' \
    'search_hybrid_context path {"query":"pipe","path":["api"]}'; do
    read -r tool argument arguments <<<"$call"
    ANSWER=$(tool_answer "$tool" "$arguments")
    [[ "$ANSWER" == "true "*"Invalid '$argument'"* ]] || UNFILTERED="$UNFILTERED $tool.$argument"
done
FILTERED=$(tool_answer list_files '{"repo_name":"scope|pipe","path":"core"}')
if [ -z "$UNFILTERED" ] && [[ "$FILTERED" == "false "*"core/b.py"* && "$FILTERED" != *api* ]]; then
    pass "J2. a filter that is no string is refused, never ignored (#250)"
else
    fail "J2. filters ignored:$UNFILTERED; path 'core' gave [$FILTERED]"
fi
ANSWERED=""
for name in '""' '" "' '["scope|pipe"]' 1; do
    ANSWER=$(tool_answer list_repo_dependencies "{\"repo_name\":$name}")
    [[ "$ANSWER" == "true Invalid 'repo_name'"* ]] || ANSWERED="$ANSWERED $name"
done
NAMED=$(tool_answer list_repo_dependencies '{"repo_name":"scope|pipe"}')
if [ -z "$ANSWERED" ] && [[ "$NAMED" == "false "* && "$NAMED" != *"not indexed"* ]]; then
    pass "J3. list_repo_dependencies refuses a value that is no name (#256)"
else
    fail "J3. list_repo_dependencies answered:$ANSWERED; for a name: [$NAMED]"
fi
PIPE_REPOS=$("$KNOT_CLI_BIN" repos --filter 'scope|pipe' -o markdown 2>/dev/null)
PIPE_FILES=$("$KNOT_CLI_BIN" files -r 'scope|pipe' -o markdown 2>/dev/null)
if grep -qF '| scope\|pipe | none | python | 2 | 2 |' <<<"$PIPE_REPOS" \
    && grep -qF '| api/a\|b.py | 1 |' <<<"$PIPE_FILES"; then
    pass "J4. a '|' in a name stays in its cell of a Markdown table (#248)"
else
    fail "J4. Markdown tables: [$PIPE_REPOS] [$PIPE_FILES]"
fi
rm -rf "$PIPE_DIR"

# ── Summary ───────────────────────────────────────────────────────────────────
echo ""
echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}Repo Scope E2E Summary${NC}"
echo -e "${BLUE}========================================${NC}"
echo -e "${GREEN}Passed: $PASSES${NC}"
echo -e "${RED}Failed: $FAILURES${NC}"
echo ""

if [ "$FAILURES" -eq 0 ]; then
    echo -e "${GREEN}All repo scope E2E tests passed! ✓${NC}"
    exit 0
else
    echo -e "${RED}$FAILURES repo scope E2E test(s) failed — see red flags above. ✗${NC}"
    echo -e "${YELLOW}Phase 0 red criterion: groups A/B/E/F/G and parts of C/D should FAIL${NC}"
    echo -e "${YELLOW}until the production RepoScope model + DB-layer IN filter lands.${NC}"
    exit 1
fi
