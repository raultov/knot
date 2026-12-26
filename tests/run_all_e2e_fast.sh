#!/usr/bin/env bash
# Runs every E2E suite, several at a time.
#
# Usage: ./tests/run_all_e2e_fast.sh
#
# Lanes: the suites run in KNOT_E2E_JOBS lanes (default: half the CPUs, 1 to
# 6, and no more than fit in the free memory at 2.5 GB each). A lane has a
# Neo4j, a Qdrant and a share of the CPUs of its own and runs one suite after
# another on them, taking the next one that no lane has taken. Within a lane
# the databases are not emptied: --clean is repo-scoped in the indexer, so each
# suite only wipes its own repositories and runs among the data of the others.
# KNOT_E2E_JOBS=1 is the sequential run.
#
# Output: one line per suite. That of each suite is in tests/.e2e_logs/, and is
# printed at the end for those that fail.
#
# Databases: by default this script owns them. It starts
# tests/docker-compose.e2e.yml once per lane and removes it at the end, or when
# it is interrupted, under project names and on ports of this checkout alone
# (tests/lib/e2e_db.sh). With KNOT_E2E_EXTERNAL_DB=1 it uses databases that are
# already up on the e2e ports (Neo4j bolt 17687 and HTTP 17474, Qdrant 16333
# and 16334, unless KNOT_E2E_*_PORT name others), in one lane, runs no Docker
# command and leaves them running.
#
# Binaries: built once here, or taken from target/release/ (KNOT_SKIP_BUILD=1)
# or from KNOT_BIN_DIR. See tests/lib/knot_bins.sh.

set -euo pipefail

# Colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m'

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TESTS_DIR="$PROJECT_ROOT/tests"
LOG_DIR="$TESTS_DIR/.e2e_logs"

# Share the ONNX fastembed model cache across all E2E suites
# so only the first suite downloads the model.
export KNOT_FASTEMBED_CACHE_DIR="${KNOT_FASTEMBED_CACHE_DIR:-$HOME/.cache/knot/fastembed_cache}"

# Databases already up (CI service containers, a sandbox...): touch no Docker.
if [ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]; then
    MANAGE_DB=0
else
    MANAGE_DB=1
fi

# Before KNOT_E2E_EXTERNAL_DB is exported: the suites inherit the ports picked here.
# shellcheck source=lib/e2e_db.sh
source "$TESTS_DIR/lib/e2e_db.sh"

# Signal child suites: the databases are managed by this orchestrator; do NOT
# spin up or tear down docker-compose.e2e.yml.
export KNOT_E2E_EXTERNAL_DB=1

# shellcheck source=lib/knot_bins.sh
source "$TESTS_DIR/lib/knot_bins.sh"
# shellcheck source=lib/neo4j_query.sh
source "$TESTS_DIR/lib/neo4j_query.sh"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot E2E Test Suite (Fast)${NC}"
echo -e "${BLUE}========================================${NC}"

# The slowest first: started last, one would keep the others waiting.
SUITES=(
    "run_rust_e2e.sh"
    "run_incremental_e2e.sh"
    "run_index_lifecycle_e2e.sh"
    "run_java_e2e.sh"
    "run_cross_repo_dep_e2e.sh"
    "run_python_e2e.sh"
    "run_kotlin_e2e.sh"
    "run_typescript_e2e.sh"
    "run_web_e2e.sh"
    "run_repo_scope_e2e.sh"
    "run_groovy_e2e.sh"
    "run_http_clients_e2e.sh"
    "run_contains_autolink_index_e2e.sh"
    "run_csharp_e2e.sh"
    "run_build_systems_e2e.sh"
    "run_javascript_e2e.sh"
    "run_cpp_e2e.sh"
    "run_objc_e2e.sh"
    "run_value_calls_e2e.sh"
    "run_config_e2e.sh"
    "run_cross_lang_ref_e2e.sh"
    "run_k8s_helm_e2e.sh"
    "run_rust_reference_resolution_e2e.sh"
    "run_markdown_e2e.sh"
    "run_varnish_e2e.sh"
    "run_rust_test_module_e2e.sh"
)

E2E_PORTS=(
    "$KNOT_E2E_QDRANT_REST_PORT" "$KNOT_E2E_QDRANT_GRPC_PORT"
    "$KNOT_E2E_NEO4J_HTTP_PORT" "$KNOT_E2E_NEO4J_BOLT_PORT"
)

# bash's /dev/tcp: no nc needed.
port_open() {
    (exec 3<>"/dev/tcp/localhost/$1") 2>/dev/null
}

# External databases: every e2e port open and Neo4j answering Cypher over HTTP.
wait_for_external_db() {
    local elapsed=0
    local timeout=120
    local port

    echo -n "Waiting for ports ${E2E_PORTS[*]} and a Neo4j query"
    while [ $elapsed -lt $timeout ]; do
        local ready=1
        for port in "${E2E_PORTS[@]}"; do
            port_open "$port" || ready=0
        done
        if [ "$ready" -eq 1 ] && [ "$(neo4j_query_value 'RETURN 1' 2>/dev/null)" = "1" ]; then
            echo ""
            echo -e "${GREEN}✓ Neo4j and Qdrant are ready${NC}"
            return 0
        fi
        sleep 2
        elapsed=$((elapsed + 2))
        echo -n "."
    done
    echo ""
    for port in "${E2E_PORTS[@]}"; do
        port_open "$port" || echo -e "${RED}ERROR: nothing listens on localhost:$port${NC}"
    done
    neo4j_query_value 'RETURN 1' >/dev/null || true
    return 1
}

CPUS=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
JOBS="${KNOT_E2E_JOBS:-}"
if [ -z "$JOBS" ]; then
    JOBS=$((CPUS / 2))
    [ "$JOBS" -le 6 ] || JOBS=6
    # Linux only; elsewhere KNOT_E2E_JOBS is the way to ask for fewer.
    FREE_KB=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo 2>/dev/null || true)
    [ -z "$FREE_KB" ] || [ "$JOBS" -le $((FREE_KB / 2500000)) ] || JOBS=$((FREE_KB / 2500000))
    [ "$JOBS" -ge 1 ] || JOBS=1
fi
if ! [[ "$JOBS" =~ ^[1-9][0-9]*$ ]]; then
    echo -e "${RED}ERROR: KNOT_E2E_JOBS must be a positive number, not '$JOBS'${NC}" >&2
    exit 1
fi
[ "$JOBS" -le "${#SUITES[@]}" ] || JOBS=${#SUITES[@]}
if [ "$MANAGE_DB" -eq 0 ]; then
    JOBS=1 # one set of databases
elif [ -z "$(ls -A "$KNOT_FASTEMBED_CACHE_DIR" 2>/dev/null)" ]; then
    echo -e "${YELLOW}No embedding model in $KNOT_FASTEMBED_CACHE_DIR: one lane, so that it is downloaded once${NC}"
    JOBS=1
fi

# Build the binaries once; the suites reuse them.
echo -e "\n${YELLOW}Preparing knot binaries...${NC}"
cd "$PROJECT_ROOT"
knot_build_bins
export KNOT_SKIP_BUILD=1
echo -e "${GREEN}✓ Binaries ready in $KNOT_BIN_DIR${NC}"

echo -e "${YELLOW}Cleaning up stale .knot directories...${NC}"
find "$PROJECT_ROOT/tests" -type d -name ".knot" -exec rm -rf {} + 2>/dev/null || true
rm -rf "$LOG_DIR"
mkdir -p "$LOG_DIR"

if [ "$MANAGE_DB" -eq 1 ]; then
    echo -e "${YELLOW}Removing databases left by an earlier run...${NC}"
    e2e_db_down_all 2>/dev/null
else
    echo -e "\n${YELLOW}KNOT_E2E_EXTERNAL_DB set — using the Neo4j + Qdrant already up on the e2e ports${NC}"
    wait_for_external_db || { echo -e "${RED}External DB not reachable${NC}"; exit 1; }
fi

# What the lanes tell each other and this script: a suite is taken by the lane
# that makes its directory, and done when `status` is in it.
RUN_DIR=$(mktemp -d)
LANE_PIDS=()

# Ctrl-C and SIGTERM reach this script only: each lane is a process group, and
# `timeout` puts the suite it runs in another one. The suites are waited for:
# they stop the servers they started.
finish() {
    local pid suites="" tries=150
    trap - EXIT INT TERM
    for pid in ${LANE_PIDS[@]+"${LANE_PIDS[@]}"}; do
        suites="$suites $(pgrep -P "$pid" || true)"
        kill -TERM -- "-$pid" 2>/dev/null || true
    done
    for pid in $suites; do
        kill -TERM "$pid" 2>/dev/null || true
    done
    for pid in $suites; do
        while kill -0 "$pid" 2>/dev/null && [ "$tries" -gt 0 ]; do
            sleep 0.1
            tries=$((tries - 1))
        done
    done
    if [ "$MANAGE_DB" -eq 1 ]; then
        echo -e "\n${YELLOW}Stopping the databases...${NC}"
        e2e_db_down_all 2>/dev/null
    fi
    rm -rf "$RUN_DIR"
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# A suite that hangs is a failure (exit 124), not a run that never ends. macOS
# has no `timeout`.
TIMEOUT=()
if command -v timeout > /dev/null; then TIMEOUT=(timeout -k 10 1200); fi

# run_lane <lane>: start its databases and run on them the suites nobody took.
run_lane() {
    local suite log status cpu cpus=""
    # The binaries start a thread per CPU they may use: with all of them in
    # every lane, they would spend their time waiting for each other.
    if [ "$JOBS" -gt 1 ] && [ "$JOBS" -le "$CPUS" ] && command -v taskset > /dev/null; then
        for ((cpu = $1 - 1; cpu < CPUS; cpu += JOBS)); do
            cpus="$cpus${cpus:+,}$cpu"
        done
        taskset -cp "$cpus" "$BASHPID" > /dev/null 2>&1 || true
    fi
    if [ "$MANAGE_DB" -eq 1 ]; then
        # The first lane has the ports this script was given, if any.
        [ "$1" -eq 1 ] || e2e_db_lane "$1"
        if ! docker compose -f "$TESTS_DIR/docker-compose.e2e.yml" up -d --wait > "$LOG_DIR/lane_$1.log" 2>&1; then
            echo -e "${RED}✗ Lane $1: the databases did not start (tests/.e2e_logs/lane_$1.log)${NC}"
            return 1
        fi
    fi
    for suite in "${SUITES[@]}"; do
        mkdir "$RUN_DIR/$suite" 2>/dev/null || continue
        log="$LOG_DIR/${suite%.sh}.log"
        status=0
        SECONDS=0
        ${TIMEOUT[@]+"${TIMEOUT[@]}"} "$TESTS_DIR/$suite" > "$log" 2>&1 || status=$?
        echo "$status" > "$RUN_DIR/$suite/status"
        if [ "$status" -eq 0 ]; then
            echo -e "${GREEN}✓ $suite${NC} (${SECONDS} s)"
        else
            echo -e "${RED}✗ $suite${NC} (${SECONDS} s, exit $status)"
        fi
    done
}

echo -e "\n${BLUE}── Running ${#SUITES[@]} suites in $JOBS lane(s) ──${NC}"
STARTED=$SECONDS
set -m # each lane in a process group of its own
for ((lane = 1; lane <= JOBS; lane++)); do
    run_lane "$lane" < /dev/null &
    LANE_PIDS+=("$!")
done
set +m
wait "${LANE_PIDS[@]}" || true
LANE_PIDS=()

# A suite without a status did not run: no lane was left to take it.
PASSED_TESTS=()
FAILED_TESTS=()
for suite in "${SUITES[@]}"; do
    if [ "$(cat "$RUN_DIR/$suite/status" 2>/dev/null)" = "0" ]; then
        PASSED_TESTS+=("$suite")
    else
        FAILED_TESTS+=("$suite")
    fi
done
for suite in ${FAILED_TESTS[@]+"${FAILED_TESTS[@]}"}; do
    echo -e "\n${RED}── Output of $suite ──${NC}"
    cat "$LOG_DIR/${suite%.sh}.log" 2>/dev/null || echo "It did not run."
done

# Summary
echo -e "\n${BLUE}========================================${NC}"
echo -e "${BLUE}E2E Test Suite Summary (Fast): $((SECONDS - STARTED)) s in $JOBS lane(s)${NC}"
echo -e "${BLUE}========================================${NC}"

if [ ${#PASSED_TESTS[@]} -gt 0 ]; then
    echo -e "${GREEN}Passed (${#PASSED_TESTS[@]}):${NC}"
    for test in "${PASSED_TESTS[@]}"; do
        echo -e "  ${GREEN}✓${NC} $test"
    done
fi

if [ ${#FAILED_TESTS[@]} -gt 0 ]; then
    echo -e "\n${RED}Failed (${#FAILED_TESTS[@]}):${NC}"
    for test in "${FAILED_TESTS[@]}"; do
        echo -e "  ${RED}✗${NC} $test"
    done
    echo -e "\n${RED}Some E2E tests failed. Please fix them before committing.${NC}"
    exit 1
else
    echo -e "\n${GREEN}All E2E tests passed!${NC}"
    exit 0
fi
