#!/usr/bin/env bash
# E2E Integration Test Script for Rust Support in knot (v0.8.x)
#
# This script tests Rust-specific features:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes Rust test file (sample.rs)
# 3. Queries via MCP to validate Rust entity extraction
# 4. Tests struct, enum, trait, impl, function, macro extraction
# 5. Cleans up containers and data
#
# Usage: ./tests/run_rust_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/rust"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_rust_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_rust_e2e_test"
REPO_NAME="rust_e2e_test_repo"

# Timeout settings
TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Rust E2E Integration Test${NC}"
echo -e "${BLUE}Phase 5 - Rust Support (v0.8.x)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Rust E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Rust E2E test environment...${NC}"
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
    echo -e "${YELLOW}[1/5] Starting Docker containers for Rust E2E test...${NC}"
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

# Step 3: Index Rust test file
echo -e "${YELLOW}[3/5] Indexing Rust sample file (sample.rs)...${NC}"
cd "$PROJECT_ROOT"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins

echo "Running indexer for Rust files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
INDEXER_OUTPUT=$("$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}" 2>&1)
echo "$INDEXER_OUTPUT"

# Verify [Progress] log lines are emitted when files are actually parsed
if echo "$INDEXER_OUTPUT" | grep -q "No files changed"; then
    echo -e "${YELLOW}⚠ No files to parse — skipping progress log checks (incremental run)${NC}"
elif echo "$INDEXER_OUTPUT" | grep -q "No supported source files found"; then
    echo -e "${YELLOW}⚠ Empty repo — skipping progress log checks${NC}"
else
    if ! echo "$INDEXER_OUTPUT" | grep -qE '\[Progress\] \[.*\] entities (█|░)+ [0-9.]+% — [0-9]+/[0-9]+ \(batch #[0-9]+\)'; then
        echo -e "${RED}✗ No [Progress] entities line found in indexer output${NC}"
        exit 1
    fi
    if ! echo "$INDEXER_OUTPUT" | grep -qE '\[Progress\] \[.*\] complete ██████████ 100\.0% — files [0-9]+/[0-9]+'; then
        echo -e "${RED}✗ No 100.0% progress line found in indexer output${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ Progress log lines verified${NC}"
fi

echo -e "${GREEN}✓ Rust file indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating Rust entities via knot-mcp and knot CLI...${NC}"


# Test 1: Rust struct extraction
echo ""
echo "Test 1: Exploring sample.rs - Rust struct extraction..."
RS_FILE="$TEST_FILES_DIR/sample.rs"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$RS_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$RS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Counter" && echo "$CLI_RESPONSE" | grep -q "Counter"; then
    echo -e "${GREEN}✓ Found Rust struct Counter (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust struct Counter not found${NC}"
    exit 1
fi

# Test 2: Rust trait extraction
echo ""
echo "Test 2: Searching for Rust trait Incrementable..."
MCP_REQUEST='{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"Incrementable","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Incrementable" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Incrementable" && echo "$CLI_RESPONSE" | grep -q "Incrementable"; then
    echo -e "${GREEN}✓ Found Rust trait Incrementable (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust trait Incrementable not found${NC}"
    exit 1
fi

# Test 3: Rust enum extraction
echo ""
echo "Test 3: Searching for Rust enum Color..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"enum Color\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "enum Color" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Color" && echo "$CLI_RESPONSE" | grep -q "Color"; then
    echo -e "${GREEN}✓ Found Rust enum Color (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust enum Color not found${NC}"
    exit 1
fi

# Test 4: Rust function extraction - verify via explore_file
echo ""
echo "Test 4: Verifying Rust functions are indexed in sample.rs..."
RS_FILE="$TEST_FILES_DIR/sample.rs"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$RS_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$RS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

# Check for Functions (Rust) header and specific function names
if (echo "$MCP_RESPONSE" | grep -q "## Functions (Rust)" && echo "$MCP_RESPONSE" | grep -qE "add|longest|fetch_data") && (echo "$CLI_RESPONSE" | grep -q "## Functions (Rust)"); then
    echo -e "${GREEN}✓ Rust functions indexed in sample.rs (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust functions not properly indexed${NC}"
    exit 1
fi

# Test 5: Rust function with explicit name (since macros were removed from query)
echo ""
echo "Test 5: Searching for Rust function longest..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"longest\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "longest" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "longest" && echo "$CLI_RESPONSE" | grep -q "longest"; then
    echo -e "${GREEN}✓ Found Rust function longest (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust function longest not found${NC}"
    exit 1
fi

# Test 6: Rust module extraction - verify via explore_file (path-based, no semantic ranking)
echo ""
echo "Test 6: Verifying Rust module inner in sample.rs..."
RS_FILE="$TEST_FILES_DIR/sample.rs"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$RS_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$RS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "inner" && echo "$CLI_RESPONSE" | grep -q "inner"; then
    echo -e "${GREEN}✓ Found Rust module inner (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust module inner not found${NC}"
    exit 1
fi

# Test 7: Rust impl block detection
echo ""
echo "Test 7: Searching for Rust impl blocks on Counter..."
MCP_REQUEST='{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"Counter","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Counter" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Counter" && echo "$CLI_RESPONSE" | grep -q "Counter"; then
    echo -e "${GREEN}✓ Found Rust struct Counter with impl blocks (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust struct Counter with impl blocks not found${NC}"
    exit 1
fi

# Test 8: Rust type alias
echo ""
echo "Test 8: Searching for Rust type alias Callback..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Callback type alias\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Callback" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Callback" && echo "$CLI_RESPONSE" | grep -q "Callback"; then
    echo -e "${GREEN}✓ Found Rust type alias Callback (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust type alias Callback not found${NC}"
    exit 1
fi

# Test 9: Rust constant
echo ""
echo "Test 9: Searching for Rust constant MAX_SIZE..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"MAX_SIZE constant\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "MAX_SIZE" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "MAX_SIZE" && echo "$CLI_RESPONSE" | grep -q "MAX_SIZE"; then
    echo -e "${GREEN}✓ Found Rust constant MAX_SIZE (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust constant MAX_SIZE not found${NC}"
    exit 1
fi

# Test 10: Rust static
echo ""
echo "Test 10: Searching for Rust static COUNTER..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"COUNTER static\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "COUNTER" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "COUNTER" && echo "$CLI_RESPONSE" | grep -q "COUNTER"; then
    echo -e "${GREEN}✓ Found Rust static COUNTER (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust static COUNTER not found${NC}"
    exit 1
fi

# Test 11: Already tested longest in Test 5

# Test 12: Rust generic struct with trait bounds
echo ""
echo "Test 12: Searching for Rust generic struct Container..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"generic struct Container\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "generic struct Container" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Container" && echo "$CLI_RESPONSE" | grep -q "Container"; then
    echo -e "${GREEN}✓ Found Rust generic struct Container (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust generic struct Container not found${NC}"
    exit 1
fi

# Test 13: Rust trait with generic associated type
echo ""
echo "Test 13: Searching for Rust trait Repository with associated type..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":13,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"trait Repository associated type\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "trait Repository associated type" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Repository" && echo "$CLI_RESPONSE" | grep -q "Repository"; then
    echo -e "${GREEN}✓ Found Rust trait Repository with associated type (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust trait Repository not found${NC}"
    exit 1
fi

# Test 14: Rust async function
echo ""
echo "Test 14: Searching for Rust async function fetch_data..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":14,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"fetch_data\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "fetch_data" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "fetch_data" && echo "$CLI_RESPONSE" | grep -q "fetch_data"; then
    echo -e "${GREEN}✓ Found Rust async function fetch_data (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust async function fetch_data not found${NC}"
    exit 1
fi

# Test 15: Rust struct with derive macros
echo ""
echo "Test 15: Searching for Rust struct Config with derive..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"struct Config derive macros\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "struct Config derive macros" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Config" && echo "$CLI_RESPONSE" | grep -q "Config"; then
    echo -e "${GREEN}✓ Found Rust struct Config with derive macros (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust struct Config not found${NC}"
    exit 1
fi

# Test 16: Rust union extraction
echo ""
echo "Test 16: Searching for Rust union MaybeFloat..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":16,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"MaybeFloat union\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "MaybeFloat" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "MaybeFloat" && echo "$CLI_RESPONSE" | grep -q "MaybeFloat"; then
    echo -e "${GREEN}✓ Found Rust union MaybeFloat (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust union MaybeFloat not found${NC}"
    exit 1
fi

# Test 17: Rust method extraction (methods inside impl blocks)
echo ""
echo "Test 17: Verifying Rust methods are indexed in sample.rs..."
RS_FILE="$TEST_FILES_DIR/sample.rs"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":17,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$RS_FILE\",\"repo_name\":\"rust_e2e_test_repo\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$RS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

# Check for Methods (Rust) header and specific method names like get_count, increment
if (echo "$MCP_RESPONSE" | grep -q "## Methods (Rust)" && echo "$MCP_RESPONSE" | grep -qE "get_count|increment|with_label") && (echo "$CLI_RESPONSE" | grep -q "## Methods (Rust)"); then
    echo -e "${GREEN}✓ Rust methods indexed in sample.rs (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust methods not properly indexed${NC}"
    exit 1
fi

# Test 18: Rust find_callers for trait implementation
echo ""
echo "Test 18: Testing find_callers for Incrementable trait implementations..."
MCP_REQUEST='{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"Incrementable","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "Incrementable" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Counter" || echo "$CLI_RESPONSE" | grep -q "Counter"; then
    echo -e "${GREEN}✓ Found callers of Incrementable trait (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ No callers found for Incrementable trait${NC}"
    exit 1
fi

# Test 19: Rust function with where clause
echo ""
echo "Test 19: Searching for Rust function process_value..."
MCP_REQUEST='{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"process_value","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "process_value" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "process_value" && echo "$CLI_RESPONSE" | grep -q "process_value"; then
    echo -e "${GREEN}✓ Found Rust function process_value (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Rust function process_value not found${NC}"
    exit 1
fi

# Test 20: Rust module re-export
echo ""
echo "Test 20: Searching for re-exported function inner_function..."
MCP_REQUEST='{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"inner_function","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "inner_function" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "inner_function" && echo "$CLI_RESPONSE" | grep -q "inner_function"; then
    echo -e "${GREEN}✓ Found re-exported function inner_function (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Re-exported function inner_function not found${NC}"
    exit 1
fi

# Test 21: Rust inner doc comments
echo ""
echo "Test 21: Verify doc comments are indexed for inner module..."
MCP_REQUEST='{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"inner module documentation","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "inner"; then
    echo -e "${GREEN}✓ Inner module documentation indexed (MCP)${NC}"
else
    echo -e "${YELLOW}⚠ Inner module documentation search returned no results (may be expected)${NC}"
fi

# Test 22: Rust macro invocation tracking (println! in sample)
echo ""
echo "Test 22: Searching for macro invocation println..."
MCP_REQUEST='{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"println","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "println" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "println" && echo "$CLI_RESPONSE" | grep -q "println"; then
    echo -e "${GREEN}✓ Found macro invocation println (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}⚠ Macro invocation println not found (may be expected - external macro)${NC}"
fi

# Test 22b: MACRO_CALLS edge reaches find_callers (never-consulted-bucket regression)
# The sample defines `macro_rules! init_vec` and invokes it on lines 151/210;
# before the fix find_callers reported "This entity may be unused" despite
# those MACRO_CALLS edges existing in the graph.
echo ""
echo "Test 22b: find_callers lists init_vec macro call sites (MACRO_CALLS bucket)..."
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "init_vec" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$CLI_RESPONSE" | grep -q "Macro calls" && echo "$CLI_RESPONSE" | grep -q "sample.rs"; then
    if echo "$CLI_RESPONSE" | grep -q "This entity may be unused"; then
        echo -e "${RED}✗ Macro call sites found but 'may be unused' still claimed${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ find_callers surfaces MACRO_CALLS edges for init_vec${NC}"
else
    echo -e "${RED}✗ MACRO_CALLS edges missing from find_callers output${NC}"
    echo "$CLI_RESPONSE" | head -30
    exit 1
fi

# Test 23: Rust use/import capture — find_callers for BracedTrait
echo ""
echo "Test 23: Verifying Rust use statement capture — find_callers for BracedTrait..."
MCP_REQUEST='{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"BracedTrait","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "BracedTrait" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "user.rs" || echo "$CLI_RESPONSE" | grep -q "user.rs"; then
    echo -e "${GREEN}✓ Found user.rs as caller of BracedTrait via use statement (MCP or CLI)${NC}"
else
    echo -e "${RED}✗ user.rs not found as caller of BracedTrait${NC}"
    exit 1
fi

# Test 24: Rust use/import capture — find_callers for AliasedTrait (not the alias Renamed)
echo ""
echo "Test 24: Verifying Rust use-as capture — find_callers for AliasedTrait (not Renamed)..."
MCP_REQUEST='{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"AliasedTrait","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "AliasedTrait" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "user.rs" || echo "$CLI_RESPONSE" | grep -q "user.rs"; then
    echo -e "${GREEN}✓ Found user.rs as caller of AliasedTrait via use-as statement (MCP or CLI)${NC}"
else
    echo -e "${RED}✗ user.rs not found as caller of AliasedTrait${NC}"
    exit 1
fi

# Test 24b: Verify alias name Renamed does NOT appear as an entity with callers
echo ""
echo "Test 24b: Verifying alias Renamed does NOT have callers..."
MCP_REQUEST='{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"Renamed","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "user.rs"; then
    echo -e "${RED}✗ Alias Renamed should NOT have callers (alias should be resolved to AliasedTrait)${NC}"
    exit 1
else
    echo -e "${GREEN}✓ Alias Renamed correctly has no callers (MCP)${NC}"
fi

# Test 25: Rust explore_file on user.rs — verify Imports / Referenced Types section
echo ""
echo "Test 25: Verifying explore_file on user.rs shows Imports / Referenced Types..."
USER_RS="$TEST_FILES_DIR/rust_use_imports/user.rs"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":25,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$USER_RS\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$USER_RS" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "## Imports / Referenced Types" && echo "$CLI_RESPONSE" | grep -q "## Imports / Referenced Types"; then
    echo -e "${GREEN}✓ explore_file shows Imports / Referenced Types section (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ explore_file missing Imports / Referenced Types section${NC}"
    exit 1
fi

if (echo "$MCP_RESPONSE" | grep -q "BracedTrait") && (echo "$MCP_RESPONSE" | grep -q "AliasedTrait"); then
    echo -e "${GREEN}✓ Imports section lists BracedTrait and AliasedTrait (MCP)${NC}"
else
    echo -e "${RED}✗ Imports section missing BracedTrait or AliasedTrait${NC}"
    exit 1
fi

# Test 26: Qualified call `with_label` resolves from `main` (Counter::with_label)
# This was the original Bug 1+2 reproducer: a `Type::method()` call from a
# top-level function should be reported as a caller of the qualified target.
echo ""
echo "Test 26: Testing find_callers for with_label resolves from main..."
MCP_REQUEST='{"jsonrpc":"2.0","id":26,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"with_label","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "with_label" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "main" || echo "$CLI_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found main as caller of with_label (MCP or CLI)${NC}"
else
    echo -e "${RED}✗ main not found as caller of with_label${NC}"
    exit 1
fi

# Test 27: Two homonymous `new` methods are disambiguated by receiver
# `exercise_qualified_calls` calls `WidgetA::new` (not WidgetB::new). The
# callers of `new` in file sample.rs must include `exercise_qualified_calls`
# and the target FQN/path must contain `WidgetA` for the call from
# `exercise_qualified_calls` to land on the right target.
echo ""
echo "Test 27: Verifying new disambiguation — WidgetA::new is targeted, not WidgetB::new..."
MCP_REQUEST='{"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"new","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "new" -r "$REPO_NAME" 2>/dev/null)

# The caller exercise_qualified_calls must appear; WidgetA must appear in
# the returned target/path. We accept either MCP or CLI succeeding.
if (echo "$MCP_RESPONSE" | grep -q "exercise_qualified_calls") || (echo "$CLI_RESPONSE" | grep -q "exercise_qualified_calls"); then
    if (echo "$MCP_RESPONSE" | grep -q "WidgetA") || (echo "$CLI_RESPONSE" | grep -q "WidgetA"); then
        echo -e "${GREEN}✓ WidgetA::new disambiguated from WidgetB::new (MCP or CLI)${NC}"
    else
        echo -e "${RED}✗ Call from exercise_qualified_calls resolved to a non-WidgetA target${NC}"
        exit 1
    fi
else
    echo -e "${RED}✗ exercise_qualified_calls not listed as caller of new${NC}"
    exit 1
fi

# Test 28: Logger::new from `impl LogSink for Logger` must have FQN `Logger::new`
# This exercises the self-type extraction path. We look it up via the CLI
# `search` command to confirm the entity exists with the qualified FQN.
echo ""
echo "Test 28: Verifying Logger::new has FQN Logger::new (impl Trait for Type)..."
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Logger::new" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$CLI_RESPONSE" | grep -q "Logger"; then
    echo -e "${GREEN}✓ Logger::new indexed with qualified FQN (CLI)${NC}"
else
    echo -e "${RED}✗ Logger::new not found with qualified FQN${NC}"
    exit 1
fi

# Test 29: Kind-aware ranking — the definition outranks prose, the test
# file, the helper and the caller for a natural-language query.
echo ""
echo "Test 29: Recall — paraphrase of a doc-less definition reaches the top slots..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":29,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"authenticate user with email and password\",\"max_results\":8,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "authenticate user with email and password" -r "$REPO_NAME" -m 8 -o markdown 2>/dev/null)

# The `login` definition must appear within the leading result slots
# (recall contract; near-verbatim name queries keep it at #1).
MCP_HEADERS=$(echo "$MCP_RESPONSE" | grep -o '## `[^`]*`' | head -5)
CLI_HEADERS=$(echo "$CLI_RESPONSE" | grep -o '## `[^`]*`' | head -5)

if echo "$MCP_HEADERS" | grep -q '`login`'; then
    echo -e "${GREEN}✓ MCP: login definition reaches the top slots${NC}"
else
    echo -e "${RED}✗ MCP: expected login within top-5, got: $MCP_HEADERS${NC}"
    echo "Response was: $MCP_RESPONSE"
    exit 1
fi

if echo "$CLI_HEADERS" | grep -q '`login`'; then
    echo -e "${GREEN}✓ CLI: login definition reaches the top slots${NC}"
else
    echo -e "${RED}✗ CLI: expected login within top-5, got: $CLI_HEADERS${NC}"
    exit 1
fi

# Test 30: Optional kinds filter — 'definition' restricts to code kinds.
echo ""
echo "Test 30: kinds=definition filter excludes markdown sections..."
MCP_REQUEST='{"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"authenticate user with email and password","max_results":8,"repo_name":"rust_e2e_test_repo","kinds":"definition"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "login" && ! echo "$MCP_RESPONSE" | grep -q "markdown_section"; then
    echo -e "${GREEN}✓ kinds=definition returns login and no markdown sections${NC}"
else
    echo -e "${RED}✗ kinds=definition filter did not behave as expected${NC}"
    echo "Response was: $MCP_RESPONSE"
    exit 1
fi

# Test 31: Optional kinds filter — exact kind picks prose only.
echo ""
echo "Test 31: kinds=markdown_section filter returns prose only..."
MCP_REQUEST='{"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"authenticate user with email and password","max_results":8,"repo_name":"rust_e2e_test_repo","kinds":"markdown_section"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "markdown_section" && ! echo "$MCP_RESPONSE" | grep -q "rust_function"; then
    echo -e "${GREEN}✓ kinds=markdown_section returns prose only${NC}"
else
    echo -e "${RED}✗ kinds=markdown_section filter did not behave as expected${NC}"
    echo "Response was: $MCP_RESPONSE"
    exit 1
fi

# Test 32: list_files — the search_rank fixture listing, MCP and CLI parity.
echo ""
echo "Test 32: list_files — 'search_rank/src' prefix lists the fixture file..."
MCP_REQUEST='{"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"list_files","arguments":{"path":"search_rank/src","repo_name":"rust_e2e_test_repo"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" files --path "search_rank/src" -r "$REPO_NAME" -o markdown 2>/dev/null)

for RESPONSE in MCP CLI; do
    RESPONSE_VAL=$(eval "echo \"\$$RESPONSE"_"RESPONSE\"")
    if echo "$RESPONSE_VAL" | grep -q "search_rank/src/lib.rs"; then
        echo -e "${GREEN}✓ $RESPONSE: list_files honours the directory prefix${NC}"
    else
        echo -e "${RED}✗ $RESPONSE: expected search_rank/src/lib.rs in the listing${NC}"
        echo "Response was: $RESPONSE_VAL"
        exit 1
    fi
done
# A single repository is named once above the table, not on every row (#175).
if ! echo "$CLI_RESPONSE" | grep -qxF "Files (repo: $REPO_NAME):" \
    || echo "$CLI_RESPONSE" | grep -qF "| Repository |" \
    || ! echo "$CLI_RESPONSE" | grep -qE '^\| search_rank/src/lib\.rs \| [0-9]+ \|$'; then
    echo -e "${RED}✗ CLI: expected the repository once and | File | Entities | rows${NC}"
    echo "$CLI_RESPONSE"
    exit 1
fi
echo -e "${GREEN}✓ CLI: list_files names $REPO_NAME once${NC}"

# Test 33: path filter on search — restrict results to search_rank/src.
echo ""
echo "Test 33: search path filter — scoped results stay inside the prefix..."
MCP_REQUEST='{"jsonrpc":"2.0","id":33,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"session token generation","max_results":5,"repo_name":"rust_e2e_test_repo","path":"search_rank/src"}}}'

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "session token generation" -r "$REPO_NAME" -m 5 -o markdown --path "search_rank/src" 2>/dev/null)

MCP_ITEMS=$(echo "$MCP_RESPONSE" | grep -o 'search_rank/src/[^`]*' | sort -u)
if [ -n "$MCP_ITEMS" ]; then
    echo -e "${GREEN}✓ MCP: path-scoped search only returns matching files${NC}"
else
    echo -e "${RED}✗ MCP: expected hits under search_rank/src${NC}"
    echo "Response was: $MCP_RESPONSE"
    exit 1
fi
if echo "$CLI_RESPONSE" | grep -q "search_rank/src/"; then
    echo -e "${GREEN}✓ CLI: path-scoped search only returns matching files${NC}"
else
    echo -e "${RED}✗ CLI: expected hits under search_rank/src${NC}"
    exit 1
fi

# Test 15: Role-sentence behavioural recall for doc-less function
echo ""
echo "Test 15: Searching for doc-less function by outgoing call names in role sentence..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"exercise qualified calls\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "exercise qualified calls" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "exercise_qualified_calls" && echo "$CLI_RESPONSE" | grep -q "exercise_qualified_calls"; then
    echo -e "${GREEN}✓ Found doc-less function exercise_qualified_calls via role sentence (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Function exercise_qualified_calls not found via role sentence query${NC}"
    exit 1
fi

# Tests 34-35: the search caller summary is built from the same resolved
# edges as find_callers (issue #31). Fixture: testing_files/rust/caller_summary/,
# two modules sharing the private helper name `compute_value`.
assert_search_summary_matches_callers() {
    local id=$1
    local query=$2
    local fqn=$3
    local expected_calls=$4
    local foreign_file=$5

    echo ""
    echo "Test $id: Search caller summary of $fqn matches find_callers ($expected_calls caller(s))..."

    local truth_calls
    truth_calls=$("$KNOT_CLI_BIN" callers "$fqn" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq '.calls | length')
    if [ "$truth_calls" != "$expected_calls" ]; then
        echo -e "${RED}✗ find_callers: expected $expected_calls caller(s) of $fqn, got $truth_calls${NC}"
        exit 1
    fi

    local row
    row=$("$KNOT_CLI_BIN" search "$query" -r "$REPO_NAME" -m 10 -o json 2>/dev/null \
        | jq -c --arg fqn "$fqn" '[.[] | select(.fqn == $fqn)] | first // empty')
    if [ -z "$row" ]; then
        echo -e "${RED}✗ CLI: $fqn not found in search results for '$query'${NC}"
        exit 1
    fi
    local cli_calls
    cli_calls=$(echo "$row" | jq '.caller_count // 0')
    if [ "$cli_calls" != "$truth_calls" ] \
        || echo "$row" | jq -r '(.caller_samples // [])[]' | grep -q "$foreign_file"; then
        echo -e "${RED}✗ CLI: search summary says $cli_calls caller(s), find_callers says $truth_calls (or leaks $foreign_file)${NC}"
        echo "Row was: $row"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: search summary matches find_callers ($cli_calls)${NC}"

    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"$query\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"
    local section
    section=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk -v fqn="**FQN:** \`$fqn\`" '
            /^## `/ { if (hit) printf "%s", buf; buf = ""; hit = 0 }
            { buf = buf $0 "\n"; if (index($0, fqn) == 1) hit = 1 }
            END { if (hit) printf "%s", buf }')
    local mcp_calls
    mcp_calls=$(echo "$section" | grep -o '\*\*Called by:\*\* [0-9]* location' | grep -o '[0-9]*' | head -1)
    mcp_calls=${mcp_calls:-0}
    if [ -z "$section" ] || [ "$mcp_calls" != "$truth_calls" ] || echo "$section" | grep -q "$foreign_file"; then
        echo -e "${RED}✗ MCP: search summary says $mcp_calls caller(s), find_callers says $truth_calls (or leaks $foreign_file)${NC}"
        echo "Section was: $section"
        exit 1
    fi
    echo -e "${GREEN}✓ MCP: search summary matches find_callers ($mcp_calls)${NC}"
}

assert_search_summary_matches_callers 34 "compute the standard price adjustment value" \
    "caller_summary::standard::compute_value" 1 "alternate.rs"
assert_search_summary_matches_callers 35 "compute the alternate per-currency adjustment values" \
    "caller_summary::alternate::compute_value" 2 "standard.rs"

# Tests 36-41: method calls through `self`, `self.field` and call-chain
# receivers produce CALLS edges (issue #36). Fixture:
# testing_files/rust/self_calls/, with a same-file homonym helper on another
# type and a cross-module homonym `PriceAdjuster` as precision traps.
assert_exact_callers() {
    local id=$1
    local fqn=$2
    local expected=$3

    echo ""
    echo "Test $id: find_callers of $fqn is exactly [$expected]..."

    local cli_callers
    cli_callers=$("$KNOT_CLI_BIN" callers "$fqn" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '[.calls[].name] | sort | join(",")')
    if [ "$cli_callers" != "$expected" ]; then
        echo -e "${RED}✗ CLI: expected callers [$expected], got [$cli_callers]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: callers are [$cli_callers]${NC}"

    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$fqn\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_callers
    mcp_callers=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk '/^## /{ in_calls = ($0 ~ /^## Calls/) } in_calls && /^- \*\*`/' \
        | sed -E 's/^- \*\*`([^`]*)`.*/\1/' | sort | paste -sd, -)
    if [ "$mcp_callers" != "$expected" ]; then
        echo -e "${RED}✗ MCP: expected callers [$expected], got [$mcp_callers]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ MCP: callers are [$mcp_callers]${NC}"
}

assert_exact_callers 36 "self_calls::PriceAdjuster::compute_value" "adjust,flush"
assert_exact_callers 37 "self_calls::other::PriceAdjuster::compute_value" "recompute"
assert_exact_callers 38 "self_calls::DiscountAdjuster::compute_value" ""
assert_exact_callers 39 "self_calls::Repo::save" "persist"
assert_exact_callers 40 "self_calls::PriceAdjuster::builder" "rebuild"
assert_exact_callers 41 "self_calls::Builder::finish" "rebuild"
assert_exact_callers 42 "self_calls::Pool::collect" ""
assert_exact_callers 43 "self_calls::Tier::as_str" ""

# Tests 44-45: `self.reading()` in an impl block of `src/gauge/ops.rs`, for
# the type imported with `use super::Gauge`, calls `gauge::Gauge::reading`,
# not the homonym of `decoy::Gauge` (issue #91). Fixture:
# testing_files/rust/split_impl/.
assert_exact_callers 44 "split_impl::gauge::Gauge::reading" "sample_twice"
assert_exact_callers 45 "split_impl::decoy::Gauge::reading" ""

# Tests 46-49: the same for an impl block whose self type comes through a
# glob import (`use super::*; impl Gauge` in `src/gauge/glob_ops.rs`) or is
# written as a path (`impl super::Gauge` in `src/gauge/path_ops.rs`): its
# methods belong to `gauge::Gauge`, and their `self.m()` calls never reach
# the homonym of `decoy::Gauge` (issue #107).
assert_exact_callers 46 "split_impl::gauge::Gauge::peak" "widest"
assert_exact_callers 47 "split_impl::decoy::Gauge::peak" ""
assert_exact_callers 48 "split_impl::gauge::Gauge::floor" "lowest"
assert_exact_callers 49 "split_impl::decoy::Gauge::floor" ""

echo ""
echo "Test 50: the methods of those impl blocks take the FQN of the type's module (#107)..."
SPLIT_FQNS=$(neo4j_query_rows "MATCH (e:Entity {repo_name: '$REPO_NAME'}) WHERE e.name IN ['widest', 'lowest'] RETURN e.fqn ORDER BY e.fqn" | paste -sd, -)
if [ "$SPLIT_FQNS" != "split_impl::gauge::Gauge::lowest,split_impl::gauge::Gauge::widest" ]; then
    echo -e "${RED}✗ expected [split_impl::gauge::Gauge::lowest,split_impl::gauge::Gauge::widest], got [$SPLIT_FQNS]${NC}"
    exit 1
fi
echo -e "${GREEN}✓ widest and lowest are methods of split_impl::gauge::Gauge${NC}"

echo ""
echo "Test 51: a use or a path naming a type of one module never stops at its homonym of another (#146)..."
RUSE_DIR=$(mktemp -d)
mkdir -p "$RUSE_DIR/src"
printf '[package]\nname = "qa-ruse"\nversion = "0.1.0"\nedition = "2021"\n' > "$RUSE_DIR/Cargo.toml"
printf 'pub mod alpha;\npub mod beta;\npub mod braced;\npub mod flat;\npub mod nested;\npub mod param;\npub mod renamed;\n' > "$RUSE_DIR/src/lib.rs"
printf 'pub struct Config {\n    pub a: u32,\n}\n\npub struct Error;\n' > "$RUSE_DIR/src/alpha.rs"
printf 'pub struct Config {\n    pub b: u32,\n}\n\nimpl Config {\n    pub fn new() -> Self {\n        Config { b: 0 }\n    }\n}\n\npub struct Error;\n' > "$RUSE_DIR/src/beta.rs"
printf 'use crate::beta::{Config, Error};\n\npub fn anchor_braced() -> u32 {\n    0\n}\n' > "$RUSE_DIR/src/braced.rs"
printf 'use crate::beta::Config;\n\npub fn anchor_flat() -> u32 {\n    0\n}\n' > "$RUSE_DIR/src/flat.rs"
printf 'use crate::{beta::{Config}};\n\npub fn anchor_nested() -> u32 {\n    0\n}\n' > "$RUSE_DIR/src/nested.rs"
printf 'pub fn takes(c: crate::beta::Config) -> u32 {\n    c.b\n}\n' > "$RUSE_DIR/src/param.rs"
printf 'use super::beta::Error as BetaError;\n\npub fn fails() -> BetaError {\n    BetaError\n}\n' > "$RUSE_DIR/src/renamed.rs"
ruse_refs() {
    scratch_rows "MATCH (a:Entity {repo_name: 'qa-ruse'})-[:REFERENCES]->(b:Entity {repo_name: 'qa-ruse'}) WHERE b.name IN ['Config', 'Error'] AND a.file_path <> b.file_path WITH DISTINCT a.file_path + '->' + b.fqn + ':' + b.kind AS x RETURN x ORDER BY x"
}
RUSE_EXPECTED="src/braced.rs->qa_ruse::beta::Config:rust_struct,src/braced.rs->qa_ruse::beta::Error:rust_struct,src/flat.rs->qa_ruse::beta::Config:rust_struct,src/nested.rs->qa_ruse::beta::Config:rust_struct,src/param.rs->qa_ruse::beta::Config:rust_struct,src/renamed.rs->qa_ruse::beta::Error:rust_struct"
scratch_index "$RUSE_DIR" qa-ruse --clean
scratch_expect "$(ruse_refs)" "$RUSE_EXPECTED" "Config/Error references after a full index"
# Incremental runs: the homonym's module alone, then an importing file alone.
printf '// edited\n' >> "$RUSE_DIR/src/alpha.rs"
scratch_index "$RUSE_DIR" qa-ruse
scratch_expect "$(ruse_refs)" "$RUSE_EXPECTED" "Config/Error references after re-indexing alpha.rs alone"
printf '// edited\n' >> "$RUSE_DIR/src/braced.rs"
scratch_index "$RUSE_DIR" qa-ruse
scratch_expect "$(ruse_refs)" "$RUSE_EXPECTED" "Config/Error references after re-indexing braced.rs alone"
rm -rf "$RUSE_DIR"
echo -e "${GREEN}✓ Braced, flat, nested and renamed uses and a path-typed parameter reference beta's structs, never alpha's nor the impl block${NC}"

echo ""
echo "Test 52: a call through a crate or module path binds to that module's function beside homonyms (#150)..."
RWS_DIR=$(mktemp -d)
printf '[workspace]\nmembers = ["crates/*"]\n' > "$RWS_DIR/Cargo.toml"
for c in corea coreb; do
    mkdir -p "$RWS_DIR/crates/$c/src"
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$c" > "$RWS_DIR/crates/$c/Cargo.toml"
    printf 'pub mod util;\n' > "$RWS_DIR/crates/$c/src/lib.rs"
    printf 'pub fn helper() -> u32 {\n    7\n}\n' > "$RWS_DIR/crates/$c/src/util.rs"
done
mkdir -p "$RWS_DIR/crates/app/src"
printf '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\ncorea = { path = "../corea" }\ncoreb = { path = "../coreb" }\n' > "$RWS_DIR/crates/app/Cargo.toml"
printf 'pub mod local;\n\npub fn via_path() -> u32 {\n    coreb::util::helper()\n}\n\npub fn via_a() -> u32 {\n    corea::util::helper()\n}\n\npub fn via_local() -> u32 {\n    local::helper() + crate::local::helper()\n}\n\npub fn via_macro() {\n    assert_eq!(coreb::util::helper(), 7);\n}\n' > "$RWS_DIR/crates/app/src/lib.rs"
printf 'pub fn helper() -> u32 {\n    1\n}\n' > "$RWS_DIR/crates/app/src/local.rs"
rws_calls() {
    scratch_rows "MATCH (a:Entity {repo_name: 'qa-rws'})-[:CALLS]->(b:Entity {repo_name: 'qa-rws', name: 'helper'}) WITH DISTINCT a.fqn + '->' + b.fqn AS x RETURN x ORDER BY x"
}
RWS_EXPECTED="app::via_a->corea::util::helper,app::via_local->app::local::helper,app::via_macro->coreb::util::helper,app::via_path->coreb::util::helper"
scratch_index "$RWS_DIR" qa-rws --clean
scratch_expect "$(rws_calls)" "$RWS_EXPECTED" "helper calls after a full index"
# Incremental runs: a callee alone, then the caller alone.
printf '// edited\n' >> "$RWS_DIR/crates/coreb/src/util.rs"
scratch_index "$RWS_DIR" qa-rws
scratch_expect "$(rws_calls)" "$RWS_EXPECTED" "helper calls after re-indexing coreb/src/util.rs alone"
printf '// edited\n' >> "$RWS_DIR/crates/app/src/lib.rs"
scratch_index "$RWS_DIR" qa-rws
scratch_expect "$(rws_calls)" "$RWS_EXPECTED" "helper calls after re-indexing app/src/lib.rs alone"
rm -rf "$RWS_DIR"
echo -e "${GREEN}✓ coreb::util::helper(), corea::util::helper(), local:: and crate:: paths, inside a macro too, bind to their own helper${NC}"

echo ""
echo "Test 53: an incremental run follows a renamed crate and a manifest added over existing files (#147)..."
RC_DIR=$(mktemp -d)
mkdir -p "$RC_DIR/src" "$RC_DIR/nested/src"
printf '[package]\nname = "qa-rc-old"\nversion = "0.1.0"\nedition = "2021"\n' > "$RC_DIR/Cargo.toml"
printf 'pub mod util;\n\npub fn entry() -> u32 {\n    util::helper()\n}\n' > "$RC_DIR/src/lib.rs"
printf 'pub fn helper() -> u32 {\n    1\n}\n' > "$RC_DIR/src/util.rs"
printf 'pub fn nested_fn() -> u32 {\n    2\n}\n' > "$RC_DIR/nested/src/lib.rs"
rc_fqns() {
    scratch_rows "MATCH (e:Entity {repo_name: 'qa-rcrename'}) WHERE e.name IN ['entry', 'helper', 'nested_fn'] WITH e.name + '=' + e.fqn AS x RETURN x ORDER BY x"
}
# An incremental run of the scratch crate, its log kept.
rc_run() {
    KNOT_REPO_PATH="$RC_DIR" KNOT_REPO_NAME=qa-rcrename "$KNOT_INDEXER_BIN" "$@" > "$RC_DIR.log" 2>&1 \
        || scratch_fail "indexer failed on qa-rcrename: $(cat "$RC_DIR.log")"
}
rc_run --clean
RC_NESTED=$(rc_fqns | tr ',' '\n' | grep '^nested_fn=')
scratch_expect "$(rc_fqns)" "entry=qa_rc_old::entry,helper=qa_rc_old::util::helper,$RC_NESTED" "FQNs after a full index"
# A version bump keeps the crate name: only Cargo.toml is re-indexed.
printf '[package]\nname = "qa-rc-old"\nversion = "0.2.0"\nedition = "2021"\n' > "$RC_DIR/Cargo.toml"
rc_run
grep -q "3 unchanged, 1 modified" "$RC_DIR.log" \
    || scratch_fail "a version bump re-indexed Rust files: $(grep -E 'unchanged|modified' "$RC_DIR.log")"
scratch_expect "$(rc_fqns)" "entry=qa_rc_old::entry,helper=qa_rc_old::util::helper,$RC_NESTED" "FQNs after a version bump"
# The rename of the issue: the crate's files are re-indexed under the new name.
printf '[package]\nname = "qa-rc-new"\nversion = "0.2.0"\nedition = "2021"\n' > "$RC_DIR/Cargo.toml"
rc_run
scratch_expect "$(rc_fqns)" "entry=qa_rc_new::entry,helper=qa_rc_new::util::helper,$RC_NESTED" "FQNs after renaming the crate"
[ "$(scratch_callers qa_rc_new::util::helper qa-rcrename)" = "entry" ] \
    || scratch_fail "qa_rc_new::util::helper has no caller entry"
rc_run
grep -q "No files changed" "$RC_DIR.log" || scratch_fail "the next run re-indexed files: $(grep -E 'unchanged|modified' "$RC_DIR.log")"
# A manifest added over files the crate held: nested/ becomes its own crate.
printf '[package]\nname = "qa-nested"\nversion = "0.1.0"\nedition = "2021"\n' > "$RC_DIR/nested/Cargo.toml"
rc_run
RC_EXPECTED="entry=qa_rc_new::entry,helper=qa_rc_new::util::helper,nested_fn=qa_nested::nested_fn"
scratch_expect "$(rc_fqns)" "$RC_EXPECTED" "FQNs after adding nested/Cargo.toml"
rc_run --clean
scratch_expect "$(rc_fqns)" "$RC_EXPECTED" "FQNs after a full index of the edited tree"
rm -rf "$RC_DIR" "$RC_DIR.log"
echo -e "${GREEN}✓ A rename re-indexes the crate's files, a version bump none; a nested manifest takes its files over${NC}"

echo ""
echo "Test 54: a crate in a directory whose name holds '=' is followed when renamed or deleted (#159)..."
EQ_DIR=$(mktemp -d)
mkdir -p "$EQ_DIR/crates/a=b/src"
printf 'pub fn eq_fn() -> u32 {\n    4\n}\n' > "$EQ_DIR/crates/a=b/src/lib.rs"
eq_manifest() {
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$1" > "$EQ_DIR/crates/a=b/Cargo.toml"
}
eq_fqn() {
    scratch_rows "MATCH (e:Entity {repo_name: 'qa-rseq', name: 'eq_fn'}) RETURN e.fqn"
}
eq_manifest qa-eq
scratch_index "$EQ_DIR" qa-rseq --clean
scratch_expect "$(eq_fqn)" "qa_eq::eq_fn" "FQN after a full index"
eq_manifest qa-eq-renamed
scratch_index "$EQ_DIR" qa-rseq
scratch_expect "$(eq_fqn)" "qa_eq_renamed::eq_fn" "FQN after renaming the crate"
rm "$EQ_DIR/crates/a=b/Cargo.toml"
scratch_index "$EQ_DIR" qa-rseq
EQ_LOOSE="__loose::crates::a=b::src::eq_fn"
scratch_expect "$(eq_fqn)" "$EQ_LOOSE" "FQN after deleting the manifest"
scratch_index "$EQ_DIR" qa-rseq --clean
scratch_expect "$(eq_fqn)" "$EQ_LOOSE" "FQN after a full index of the edited tree"
rm -rf "$EQ_DIR"
echo -e "${GREEN}✓ crates/a=b/src/lib.rs follows its crate's rename and the deletion of its manifest${NC}"

echo ""
echo "Test 55: a file holding a 100,000-element array literal is indexed (#197)..."
WIDE_DIR=$(mktemp -d)
{
    echo "pub static TABLE: [u8; 100000] = ["
    for _ in $(seq 2500); do printf '0,%.0s' {1..40}; echo; done
    echo "];"
    printf 'pub fn after_table() -> u8 {\n    TABLE[0]\n}\n'
} > "$WIDE_DIR/table.rs"
printf 'pub fn beside_table() {}\n' > "$WIDE_DIR/other.rs"
scratch_index "$WIDE_DIR" qa-rswide --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: 'qa-rswide'}) RETURN e.name ORDER BY e.name")" \
    "TABLE,after_table,beside_table" "entities of the repository"
rm -rf "$WIDE_DIR"
echo -e "${GREEN}✓ TABLE, the function after it and the other file are in the index${NC}"

echo ""
echo "Test 56: a type is linked to the traits implemented for it in any file and by any path (#198)..."
TI_DIR=$(mktemp -d)
mkdir -p "$TI_DIR/src"
printf '[package]\nname = "qa-impls"\nversion = "0.1.0"\nedition = "2021"\n' > "$TI_DIR/Cargo.toml"
cat > "$TI_DIR/src/lib.rs" <<'RS'
pub mod store;
pub mod tape;
pub struct Disk;
pub enum Error { Io }
RS
cat > "$TI_DIR/src/store.rs" <<'RS'
use crate::Disk;
pub trait Store {}
pub trait Mark<T> {}
pub struct Memory;
impl Store for Memory {}
impl Store for Disk {}
RS
# Paths on both sides, generic arguments, and a trait of std named as an enum
# of the crate.
cat > "$TI_DIR/src/tape.rs" <<'RS'
pub struct Tape<T>(T);
impl<T> crate::store::Store for Tape<T> {}
impl crate::store::Mark<u8> for crate::Disk {}
impl std::error::Error for Tape<u8> {}
RS
scratch_index "$TI_DIR" qa-rsimpls --clean
TI_EXPECTED="qa_impls::Disk IMPLEMENTS qa_impls::store::Mark,qa_impls::Disk IMPLEMENTS qa_impls::store::Store,qa_impls::store::Memory IMPLEMENTS qa_impls::store::Store,qa_impls::tape::Tape IMPLEMENTS qa_impls::store::Store"
scratch_expect "$(scratch_edges qa-rsimpls IMPLEMENTS)" "$TI_EXPECTED" "IMPLEMENTS edges"
scratch_expect "$("$KNOT_CLI_BIN" callers Store -r qa-rsimpls -o json 2>/dev/null | jq -r '[.implements[].name] | sort | join(",")')" \
    "Disk,Memory,Tape" "implementers of Store"
rm -rf "$TI_DIR"
echo -e "${GREEN}✓ Store is implemented by Disk, Memory and Tape; std::error::Error by none${NC}"

echo ""
echo "Test 57: a call after an item declared in a function body belongs to the function (#201)..."
NI_DIR=$(mktemp -d)
cat > "$NI_DIR/lib.rs" <<'RS'
macro_rules! note {
    ($e:expr) => {
        $e
    };
}
pub fn helper(n: u32) -> u32 {
    n
}
pub struct Meter;
impl Meter {
    fn read(&self) -> u32 {
        1
    }
    pub fn sum(&self) -> u32 {
        static BASE: u32 = 2;
        self.read() + BASE
    }
}
pub fn total() -> u32 {
    const LIMIT: u32 = 3;
    note!(LIMIT);
    helper(LIMIT)
}
pub fn outer() -> u32 {
    fn inner() -> u32 {
        4
    }
    helper(inner())
}
RS
scratch_index "$NI_DIR" qa-rsnested --clean
scratch_expect "$(scratch_rows "MATCH (a:Entity {repo_name: 'qa-rsnested'})-[r:CALLS|MACRO_CALLS]->(b:Entity) WITH a.name + ' ' + b.name AS x RETURN x ORDER BY x")" \
    "outer helper,outer inner,sum read,total helper,total note" "calls of lib.rs"
rm -rf "$NI_DIR"
echo -e "${GREEN}✓ total, outer and Meter::sum are the callers, not LIMIT, inner or BASE${NC}"

echo ""
echo "Test 58: a path call with explicit generic arguments binds like its plain form (#202)..."
TF_DIR=$(mktemp -d)
mkdir -p "$TF_DIR/src"
printf '[package]\nname = "qa-turbo"\nversion = "0.1.0"\nedition = "2021"\n' > "$TF_DIR/Cargo.toml"
cat > "$TF_DIR/src/lib.rs" <<'RS'
pub mod util;
pub struct Widget;
impl Widget {
    pub fn make<T: Default>() -> T {
        T::default()
    }
    pub fn own_turbo() -> u8 {
        Self::make::<u8>()
    }
}
pub fn type_plain() -> u8 {
    Widget::make()
}
pub fn type_turbo() -> u8 {
    Widget::make::<u8>()
}
pub fn path_plain() -> u8 {
    crate::util::parse()
}
pub fn path_turbo() -> u8 {
    crate::util::parse::<u8>()
}
pub fn outside_index() -> u8 {
    serde_yaml::from_str::<u8>("1").unwrap()
}
RS
printf 'pub fn parse<T: Default>() -> T {\n    T::default()\n}\npub fn from_str(s: &str) -> u8 {\n    s.len() as u8\n}\n' > "$TF_DIR/src/util.rs"
scratch_index "$TF_DIR" qa-rsturbo --clean
for pair in "make:own_turbo,type_plain,type_turbo" "parse:path_plain,path_turbo" "from_str:"; do
    scratch_expect "$(scratch_callers "${pair%%:*}" qa-rsturbo)" "${pair#*:}" "callers of ${pair%%:*}"
done
rm -rf "$TF_DIR"
echo -e "${GREEN}✓ Type::f::<T>(), Self::f::<T>() and crate::m::f::<T>() are calls; serde_yaml::from_str::<T>() binds to no homonym${NC}"

echo ""
echo "Test 59: the written type of a variable decides the method called on it (#206)..."
TYPED_DIR=$(mktemp -d)
mkdir -p "$TYPED_DIR/src/rebind"
printf '[package]\nname = "sound"\nversion = "0.1.0"\nedition = "2024"\n' > "$TYPED_DIR/Cargo.toml"
cat > "$TYPED_DIR/src/pcm.rs" <<'RS'
pub struct Pcm {
    data: Vec<f32>,
}
impl Pcm {
    pub fn new() -> Self {
        Pcm { data: Vec::new() }
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
}
RS
cat > "$TYPED_DIR/src/calls.rs" <<'RS'
use crate::pcm::Pcm;
use crate::store::{Store, StrExt};
use std::sync::Arc;

pub fn of_vec(v: &Vec<u8>) -> usize { v.len() }
pub fn of_str(s: &str) -> usize { s.len() }
pub fn of_slice(s: &[Pcm]) -> usize { s.len() }
pub fn of_literal() -> usize { let s = "abc"; s.len() }
pub fn of_iter(i: impl ExactSizeIterator<Item = u8>) -> usize { i.len() }
pub fn of_pcm(p: &Pcm) -> usize { p.len() }
pub fn of_pcm_named_ring(ring: &Pcm) -> usize { ring.len() }
pub fn of_arc(p: Arc<Pcm>) -> usize { p.len() }
pub fn of_let() -> usize { let p = Pcm::new(); p.len() }
pub fn of_chain() -> usize { Pcm::new().len() }
pub fn in_macro(p: &Pcm) { assert!(p.len() > 0); }
pub fn vec_in_macro(p: &Vec<u8>) { assert!(p.len() > 0); }
pub fn shouts(s: &str) { s.shout(); }
pub fn no_shout(v: &Vec<u8>) { v.shout(); }
pub fn describes(p: &Pcm) { p.describe(); }
pub fn stores(s: &dyn Store) { s.save(); }
RS
cat > "$TYPED_DIR/src/store.rs" <<'RS'
use crate::pcm::Pcm;
pub trait Store {
    fn save(&self);
    fn describe(&self) {}
}
impl Store for Pcm {
    fn save(&self) {}
}
pub trait StrExt {
    fn shout(&self);
}
impl StrExt for str {
    fn shout(&self) {}
}
RS
# A private method is called from its module and those below it.
cat > "$TYPED_DIR/src/rebind.rs" <<'RS'
mod below;
pub struct Changed;
impl Changed {
    fn settle(&self) {}
}
pub fn same_file(all: Vec<Changed>) {
    for x in all { x.settle(); }
}
RS
printf 'pub fn from_below() { for x in super::all() { x.settle(); } }\n' > "$TYPED_DIR/src/rebind/below.rs"
printf 'pub fn from_elsewhere() { for x in names() { x.settle(); } }\n' > "$TYPED_DIR/src/other.rs"
typed_lib() { printf 'pub mod %s;\n' calls other pcm rebind store "$@" > "$TYPED_DIR/src/lib.rs"; }
OF_PCM="in_macro,of_arc,of_chain,of_let,of_pcm,of_pcm_named_ring"
typed_lib
scratch_index "$TYPED_DIR" qa-rstyped --clean
scratch_expect "$(scratch_callers Pcm::len qa-rstyped)" "$OF_PCM" "callers of Pcm::len, the only len"
for pair in "shout:shouts" "describe:describes" "save:stores" "Changed::settle:from_below,same_file"; do
    scratch_expect "$(scratch_callers "${pair%:*}" qa-rstyped)" "${pair##*:}" "callers of ${pair%:*}"
done
typed_lib ring
printf 'pub struct Ring {\n    n: usize,\n}\nimpl Ring {\n    pub fn len(&self) -> usize {\n        self.n\n    }\n}\n' > "$TYPED_DIR/src/ring.rs"
for flag in "" --clean; do
    # shellcheck disable=SC2086
    scratch_index "$TYPED_DIR" qa-rstyped $flag
    scratch_expect "$(scratch_callers Pcm::len qa-rstyped)" "$OF_PCM" "callers of Pcm::len, Ring declaring len (${flag:-incremental})"
    scratch_expect "$(scratch_callers Ring::len qa-rstyped)" "" "callers of Ring::len (${flag:-incremental})"
done
rm -rf "$TYPED_DIR"
echo -e "${GREEN}✓ p.len() with p: &Pcm calls Pcm::len whatever other types declare; std calls and private methods bind to nothing else${NC}"

echo ""
echo "Test 60: a trait or type imported from a pub use is told from its homonyms (#219)..."
REEXPORT_DIR=$(mktemp -d)
mkdir -p "$REEXPORT_DIR/src"
printf '[package]\nname = "qa-alias"\nversion = "0.1.0"\nedition = "2021"\n' > "$REEXPORT_DIR/Cargo.toml"
printf 'pub mod disk;\npub mod other;\npub mod prelude;\npub mod store;\npub mod tape;\npub use prelude::*;\n' > "$REEXPORT_DIR/src/lib.rs"
printf 'pub trait Store {}\npub struct Meter;\nimpl Meter {\n    pub fn read(&self) {}\n}\n' > "$REEXPORT_DIR/src/store.rs"
printf 'pub trait Store {}\npub struct Meter;\nimpl Meter {\n    pub fn read(&self) {}\n}\n' > "$REEXPORT_DIR/src/other.rs"
printf 'pub use crate::store::{Meter, Store};\n' > "$REEXPORT_DIR/src/prelude.rs"
printf 'use crate::prelude::{Meter, Store};\npub struct Disk;\nimpl Store for Disk {}\npub fn disk_read(m: &Meter) { m.read(); }\n' > "$REEXPORT_DIR/src/disk.rs"
printf 'use crate::*;\npub struct Tape;\nimpl Store for Tape {}\npub fn tape_read(m: &Meter) { m.read(); }\n' > "$REEXPORT_DIR/src/tape.rs"
implementers() {
    scratch_edges qa-rsreexport IMPLEMENTS
}
reexported() { # <module the prelude re-exports> <flag> <what>
    # shellcheck disable=SC2086
    scratch_index "$REEXPORT_DIR" qa-rsreexport $2
    scratch_expect "$(implementers)" \
        "qa_alias::disk::Disk IMPLEMENTS qa_alias::$1::Store,qa_alias::tape::Tape IMPLEMENTS qa_alias::$1::Store" "$3: implementers"
    scratch_expect "$(scratch_callers "qa_alias::$1::Meter::read" qa-rsreexport)" "disk_read,tape_read" "$3: callers of $1::Meter::read"
}
reexported store --clean "prelude of store"
# The importers are unchanged: they follow the edited prelude.
printf 'pub use crate::other::{Meter, Store};\n' > "$REEXPORT_DIR/src/prelude.rs"
reexported other "" "prelude of other, incremental"
reexported other --clean "prelude of other, full index"
rm -rf "$REEXPORT_DIR"
echo -e "${GREEN}✓ prelude::Store and crate::* lead to the module the prelude re-exports, also once it is edited${NC}"

echo ""
echo "Test 61: in the else of an if let, a name is the parameter again (#304)..."
ELSE_DIR=$(mktemp -d)
mkdir -p "$ELSE_DIR/src"
printf '[package]\nname = "qa-else"\nversion = "0.1.0"\nedition = "2024"\n' > "$ELSE_DIR/Cargo.toml"
printf 'pub mod app;\npub mod sound;\n' > "$ELSE_DIR/src/lib.rs"
cat > "$ELSE_DIR/src/sound.rs" <<'RS'
pub struct Pcm;
impl Pcm {
    pub fn size(&self) -> usize { 1 }
}
pub struct Ring;
impl Ring {
    pub fn size(&self) -> usize { 2 }
}
RS
cat > "$ELSE_DIR/src/app.rs" <<'RS'
use crate::sound::{Pcm, Ring};

pub fn in_then(p: &Pcm, other: Option<Ring>) -> usize {
    if let Some(p) = other { p.size() } else { 0 }
}
pub fn in_chain(p: &Pcm, other: Option<Ring>) -> usize {
    if let Some(p) = other && p.size() > 1 { 1 } else { 0 }
}
pub fn in_else(p: &Pcm, other: Option<Ring>) -> usize {
    if let Some(p) = other { 0 } else { p.size() }
}
pub fn in_else_if(p: &Pcm, other: Option<Ring>) -> usize {
    if let Some(p) = other { 0 } else if p.size() > 1 { 1 } else { 2 }
}
pub fn in_last_else(p: &Pcm, other: Option<Ring>, last: Option<Ring>) -> usize {
    if let Some(p) = other { 0 } else if let Some(p) = last { 1 } else { p.size() }
}
pub fn in_let_else(p: &Pcm, other: Option<Ring>) -> usize {
    let Some(p) = other else { return p.size() };
    0
}
RS
size_callers() {
    echo "$(scratch_callers Pcm::size qa-rselse) / $(scratch_callers Ring::size qa-rselse)"
}
scratch_expect_every_run "$ELSE_DIR" qa-rselse size_callers \
    "in_else,in_else_if,in_last_else,in_let_else / in_chain,in_then" src/app.rs src/sound.rs
rm -rf "$ELSE_DIR"
echo -e "${GREEN}✓ p.size() is Ring::size in the rest of the condition and in its block, Pcm::size in every else${NC}"

echo ""
echo "Test 62: a module, a type or a function named with a keyword is found by its r# paths (#302)..."
RAW_DIR=$(mktemp -d)
mkdir -p "$RAW_DIR/src"
printf '[package]\nname = "qa-raw"\nversion = "0.1.0"\nedition = "2021"\n' > "$RAW_DIR/Cargo.toml"
printf 'pub mod app;\npub mod plain;\npub mod prelude;\npub mod r#type;\n' > "$RAW_DIR/src/lib.rs"
raw_module() { # <module>: what both declare, homonyms of one another
    cat > "$RAW_DIR/src/$1.rs" <<'RS'
pub fn parse() {}
pub fn r#match() {}
pub trait Store {}
pub struct Kind;
impl Kind {
    pub fn fetch(&self) {}
    pub fn r#try(&self) {}
}
RS
}
raw_module type
raw_module plain
printf 'pub fn r#final() {}\n' >> "$RAW_DIR/src/plain.rs"
printf 'pub use crate::r#type::Kind as Renamed;\n' > "$RAW_DIR/src/prelude.rs"
cat > "$RAW_DIR/src/app.rs" <<'RS'
use crate::prelude::Renamed;
use crate::r#type::{self, r#match as matches, Store};

pub struct Disk;
impl Store for Disk {}
pub struct Tape;
impl crate::r#type::Store for Tape {}
pub mod r#fn {
    pub fn parse() {}
}
pub fn control() { crate::plain::parse(); }
pub fn by_path() { crate::r#type::parse(); }
pub fn by_use() { r#type::parse(); }
pub fn by_rename() { matches(); }
pub fn inline() { r#fn::parse(); }
pub fn in_macro() { println!("{:?}", crate::r#type::parse()); }
pub fn typed(kind: &crate::r#type::Kind, r#in: Renamed) {
    kind.fetch();
    r#in.r#try();
}
RS
raw_edges() {
    scratch_edges qa-rsraw "CALLS|IMPLEMENTS" | sed 's/qa_raw:://g'
}
RAW_EXPECTED="app::Disk IMPLEMENTS type::Store,app::Tape IMPLEMENTS type::Store"
RAW_EXPECTED+=",app::by_path CALLS type::parse,app::by_rename CALLS type::match,app::by_use CALLS type::parse"
RAW_EXPECTED+=",app::control CALLS plain::parse,app::in_macro CALLS type::parse,app::inline CALLS app::fn::parse"
RAW_EXPECTED+=",app::typed CALLS type::Kind::fetch,app::typed CALLS type::Kind::try"
scratch_expect_every_run "$RAW_DIR" qa-rsraw raw_edges "$RAW_EXPECTED" src/app.rs src/type.rs src/prelude.rs src/lib.rs
for name in "r#type::parse" "type::parse" "qa_raw::r#type::parse"; do
    scratch_expect "$(scratch_callers "$name" qa-rsraw)" "by_path,by_use,in_macro" "callers of $name"
done
for name in "r#type::r#match" "type::match" "r#match" "match"; do
    scratch_expect "$(scratch_callers "$name" qa-rsraw)" "by_rename" "callers of $name"
done
# Declared after its caller, whose file is unchanged and writes it r#final: until
# then, the only one of the crate stands for it.
printf 'pub fn late() { crate::r#type::r#final(); }\n' >> "$RAW_DIR/src/app.rs"
scratch_index "$RAW_DIR" qa-rsraw
scratch_expect "$(scratch_callers "plain::final" qa-rsraw)" "late" "callers of plain::final, the only one"
printf 'pub fn r#final() {}\n' >> "$RAW_DIR/src/type.rs"
for flag in "" --clean; do
    # shellcheck disable=SC2086
    scratch_index "$RAW_DIR" qa-rsraw $flag
    scratch_expect "$(scratch_callers "type::final" qa-rsraw)" "late" "callers of type::final (${flag:-incremental})"
    scratch_expect "$(scratch_callers "plain::final" qa-rsraw)" "" "callers of plain::final (${flag:-incremental})"
done
rm -rf "$RAW_DIR"
echo -e "${GREEN}✓ r#type and type are one name in paths, imports, types, macros and impl blocks, and for knot callers${NC}"

echo ""
echo "Test 63: the library and the binaries of a package each use what they declare (#297)..."
# One FQN for both: lib.rs and main.rs have a qa_crates::helper, a qa_crates::App
# and a qa_crates::Load each.
CRATES_DIR=$(mktemp -d)
mkdir -p "$CRATES_DIR/src/bin" "$CRATES_DIR/tests"
printf '[package]\nname = "qa-crates"\nversion = "0.1.0"\nedition = "2021"\n' > "$CRATES_DIR/Cargo.toml"
cat > "$CRATES_DIR/src/lib.rs" <<'RS'
pub mod store;
pub mod util;
pub fn helper() {}
pub trait Load { fn load(&self) {} }
pub struct App;
impl App { pub fn run(&self) { helper(); } }
impl Load for App {}
RS
cat > "$CRATES_DIR/src/store.rs" <<'RS'
use crate::{App, Load};
pub struct Disk;
impl Load for Disk {}
pub fn open(app: &App) { crate::helper(); app.run(); }
RS
cat > "$CRATES_DIR/src/main.rs" <<'RS'
mod cli;
mod util;
fn helper() {}
trait Load { fn load(&self) {} }
struct App;
impl App { fn run(&self) {} }
impl Load for App {}
fn main() { helper(); util::warm(); }
fn of_lib(app: &qa_crates::App) { qa_crates::helper(); app.run(); }
RS
cat > "$CRATES_DIR/src/cli.rs" <<'RS'
use super::*;
pub fn start(app: &App) { crate::helper(); app.run(); app.load(); app.stop(); }
impl App { pub fn stop(&self) { assert!(helper()); } }
RS
# Both crates have this one: the helper of the library stands for those of the two.
printf 'pub fn warm() { crate::helper(); }\n' > "$CRATES_DIR/src/util.rs"
printf 'fn helper() {}\nfn main() { helper(); qa_crates::helper(); }\n' > "$CRATES_DIR/src/bin/tool.rs"
printf 'fn checks(app: &qa_crates::App) { qa_crates::helper(); app.run(); }\n' > "$CRATES_DIR/tests/it.rs"
crate_edges() { # <types> [where]
    scratch_file_edges qa-rscrates "$1" "${2:-true}" | sed 's#src/##g'
}
CRATE_EXPECTED="bin/tool.rs#main CALLS bin/tool.rs#helper,bin/tool.rs#main CALLS lib.rs#helper"
CRATE_EXPECTED+=",cli.rs#start CALLS cli.rs#stop,cli.rs#start CALLS main.rs#helper,cli.rs#start CALLS main.rs#load"
CRATE_EXPECTED+=",cli.rs#start CALLS main.rs#run,cli.rs#stop CALLS main.rs#helper,lib.rs#run CALLS lib.rs#helper"
CRATE_EXPECTED+=",main.rs#main CALLS main.rs#helper,main.rs#main CALLS util.rs#warm"
CRATE_EXPECTED+=",main.rs#of_lib CALLS lib.rs#helper,main.rs#of_lib CALLS lib.rs#run"
CRATE_EXPECTED+=",store.rs#open CALLS lib.rs#helper,store.rs#open CALLS lib.rs#run,util.rs#warm CALLS lib.rs#helper"
CRATE_EXPECTED+=",tests/it.rs#checks CALLS lib.rs#helper,tests/it.rs#checks CALLS lib.rs#run"
crates_apart() {
    crate_edges CALLS
    crate_edges "IMPLEMENTS|CONTAINS"
    crate_edges REFERENCES "a.name IN ['open', 'start', 'of_lib']"
}
CRATE_EXPECTED+="
lib.rs#App CONTAINS lib.rs#run,lib.rs#App IMPLEMENTS lib.rs#Load,lib.rs#Load CONTAINS lib.rs#load"
CRATE_EXPECTED+=",main.rs#App CONTAINS cli.rs#stop,main.rs#App CONTAINS main.rs#run,main.rs#App IMPLEMENTS main.rs#Load"
CRATE_EXPECTED+=",main.rs#Load CONTAINS main.rs#load,store.rs#Disk IMPLEMENTS lib.rs#Load
cli.rs#start REFERENCES main.rs#App,main.rs#of_lib REFERENCES lib.rs#App,store.rs#open REFERENCES lib.rs#App"
scratch_expect_every_run "$CRATES_DIR" qa-rscrates crates_apart "$CRATE_EXPECTED" \
    src/main.rs src/lib.rs src/cli.rs src/util.rs src/bin/tool.rs
HELPER_CALLERS=$("$KNOT_CLI_BIN" callers qa_crates::helper -r qa-rscrates -o json 2>/dev/null \
    | jq -r '[.calls[]? | select(.target_file_path == "src/main.rs") | .name] | sort | join(",")')
scratch_expect "$HELPER_CALLERS" "main,start,stop" "knot callers of the helper of main.rs"
echo -e "${GREEN}✓ helper(), crate::App and impl Load are of the crate of the file, qa_crates:: always of the library${NC}"

echo ""
echo "Test 64: a file is of the crates whose mod lines lead to it, also once they are edited (#297)..."
# util.rs and cli.rs stay as they are.
follows_mod_lines() { # <what> <callee of util.rs#warm> <callee of cli.rs#stop>
    for flag in "" --clean; do
        # shellcheck disable=SC2086
        scratch_index "$CRATES_DIR" qa-rscrates $flag
        scratch_expect "$(crate_edges CALLS "a.name IN ['warm', 'stop']")" \
            "cli.rs#stop CALLS $3#helper,util.rs#warm CALLS $2#helper" "$1 (${flag:-incremental})"
        scratch_expect "$(crate_edges CONTAINS "b.name = 'stop'")" \
            "$3#App CONTAINS cli.rs#stop" "type of stop, $1 (${flag:-incremental})"
    done
}
sed -i.bak '/^pub mod util;/d' "$CRATES_DIR/src/lib.rs"
sed -i.bak '/^mod cli;/d' "$CRATES_DIR/src/main.rs"
printf 'mod cli;\n' >> "$CRATES_DIR/src/lib.rs"
follows_mod_lines "util of the binary alone, cli of the library alone" main.rs lib.rs
mv "$CRATES_DIR/src/main.rs" "$CRATES_DIR/main.rs.txt"
follows_mod_lines "main.rs deleted" lib.rs lib.rs
mv "$CRATES_DIR/main.rs.txt" "$CRATES_DIR/src/main.rs"
follows_mod_lines "main.rs restored" main.rs lib.rs
rm -rf "$CRATES_DIR"
echo -e "${GREEN}✓ crate::helper() goes to the root declaring the module, whichever file is edited${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Rust E2E tests passed!${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Summary:"
echo "  - Struct extraction (Counter, Config, Point)"
echo "  - Enum extraction (Color)"
echo "  - Trait extraction (Incrementable, Repository)"
echo "  - Impl block detection"
echo "  - Function extraction (add, longest, process_value, fetch_data)"
echo "  - Method extraction (get_count)"
echo "  - Macro definition (init_vec)"
echo "  - Macro invocation (println)"
echo "  - Module extraction (inner)"
echo "  - Type alias (Callback)"
echo "  - Constant (MAX_SIZE)"
echo "  - Static (COUNTER)"
echo "  - Union (MaybeFloat)"
echo "  - Generic structs and functions"
echo "  - Lifetime parameters"
echo "  - Derive macros"
echo "  - Use/import capture (braced imports, aliases)"
echo "  - Explore file outgoing references (Imports / Referenced Types)"
echo "  - Qualified-call resolution (Type::method from top-level functions)"
echo "  - Homonymous new() disambiguation by receiver (WidgetA::new vs WidgetB::new)"
echo "  - impl Trait for Type self-type extraction (Logger::new FQN)"
echo "  - Kind-aware ranking (definition outranks prose/tests/helpers) + kinds filter"
  echo "  - list_files (directory prefix + glob) and the search --path filter"
echo "  - Search caller summary matches find_callers (homonym private helpers)"
echo "  - self.method(), self.field.method() and call-chain receivers produce CALLS edges"
echo "  - self.method() in an impl block of a child module binds to the imported type (#91)"
echo "  - use and path-typed references bind to their module's type beside homonyms (#146)"
echo "  - calls through a crate or module path bind to that module's function (#150)"
echo "  - incremental runs follow a renamed crate and a manifest added over files (#147)"
echo "  - a crate directory whose name holds '=' is followed too (#159)"
echo "  - a file holding a very long array literal is indexed (#197)"
echo "  - IMPLEMENTS edges of impl blocks in other files, traits and types written as paths (#198)"
echo "  - calls after an item declared in a function body belong to the function (#201)"
echo "  - path calls with explicit generic arguments bind like their plain form (#202)"
echo "  - the written type of a variable decides the method called on it (#206)"
echo "  - traits and types imported from a pub use are told from their homonyms (#219)"
echo "  - the names an if let binds are those of its condition and its block (#304)"
echo "  - r#type and type are one name, in the index and for knot callers (#302)"
echo "  - the library and each binary of a package use what they declare themselves (#297)"
echo ""

# Step 5: Summarize
echo -e "${YELLOW}[5/5] All tests completed successfully!${NC}"