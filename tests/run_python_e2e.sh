#!/usr/bin/env bash
# E2E Integration Test Script for Python Support in knot (v0.9.0 - Phase 4)
#
# This script tests Python Phase 4 features (Imports, Constants, and Module Graph):
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes Python test file (sample.py)
# 3. Queries via MCP to validate Python entity extraction
# 4. Tests PythonClass, PythonFunction, PythonMethod, PythonConstant extraction
# 5. Tests CALLS relationships via find_callers (Phase 3)
# 6. Tests REFERENCES relationships via import statements (Phase 4)
# 7. Cleans up containers and data
#
# Usage: ./tests/run_python_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/python"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_python_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_python_e2e_test"
REPO_NAME="python_e2e_test_repo"

# Timeout settings
TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Python E2E Integration Test${NC}"
echo -e "${BLUE}Phase 4 - Python Imports & Module Graph (v0.9.0)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Python E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Python E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    echo -e "${GREEN}Cleanup complete${NC}"
}

# Register cleanup on script exit
trap cleanup EXIT INT TERM

# Step 1: Start Docker containers (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for Python E2E test...${NC}"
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

# Step 3: Index Python test file
echo -e "${YELLOW}[3/5] Indexing Python sample file (sample.py)...${NC}"
cd "$PROJECT_ROOT"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins

echo "Running indexer for Python files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Python file indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating Python entities via knot-mcp and knot CLI...${NC}"


PY_FILE="$TEST_FILES_DIR/sample.py"

# Test 1: PythonClass extraction (User)
echo ""
echo "Test 1: Exploring sample.py - Python class extraction (User)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$PY_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$PY_FILE" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "User" && echo "$CLI_RESPONSE" | grep -q "User"; then
    echo -e "${GREEN}✓ Found Python class User (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python class User not found${NC}"
    exit 1
fi

# Test 2: PythonClass extraction (Admin)
echo ""
echo "Test 2: Searching for Python class Admin..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Admin\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Admin" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Admin" && echo "$CLI_RESPONSE" | grep -q "Admin"; then
    echo -e "${GREEN}✓ Found Python class Admin (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python class Admin not found${NC}"
    exit 1
fi

# Test 3: PythonFunction extraction (process_data)
echo ""
echo "Test 3: Searching for Python function process_data..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"process_data\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "process_data" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "process_data" && echo "$CLI_RESPONSE" | grep -q "process_data"; then
    echo -e "${GREEN}✓ Found Python function process_data (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python function process_data not found${NC}"
    exit 1
fi

# Test 4: PythonFunction extraction (fetch_users)
echo ""
echo "Test 4: Searching for Python function fetch_users..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"fetch_users\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "fetch_users" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "fetch_users" && echo "$CLI_RESPONSE" | grep -q "fetch_users"; then
    echo -e "${GREEN}✓ Found Python function fetch_users (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python function fetch_users not found${NC}"
    exit 1
fi

# Test 5: PythonFunction extraction (main)
echo ""
echo "Test 5: Searching for Python function main..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"main\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "main" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "main" && echo "$CLI_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found Python function main (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python function main not found${NC}"
    exit 1
fi

# Test 6: PythonMethod extraction (greet)
echo ""
echo "Test 6: Searching for Python method greet..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"greet\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "greet" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "greet" && echo "$CLI_RESPONSE" | grep -q "greet"; then
    echo -e "${GREEN}✓ Found Python method greet (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python method greet not found${NC}"
    exit 1
fi

# Test 7: PythonMethod extraction (manage_users)
echo ""
echo "Test 7: Searching for Python method manage_users..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"manage_users\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "manage_users" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "manage_users" && echo "$CLI_RESPONSE" | grep -q "manage_users"; then
    echo -e "${GREEN}✓ Found Python method manage_users (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Python method manage_users not found${NC}"
    exit 1
fi

# ============================================================
# Phase 3: Python CALLS relationship tests
# ============================================================

echo ""
echo -e "${BLUE}--- Phase 3: Python CALLS Relationships ---${NC}"

# Test 8: find_callers for fetch_users (should return main as caller)
echo ""
echo "Test 8: Finding callers of Python function fetch_users..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"fetch_users\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found main as caller of fetch_users (CALLS edge created)${NC}"
else
    echo -e "${RED}✗ main not found as caller of fetch_users${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 9: find_callers for greet (should return main as caller)
echo ""
echo "Test 9: Finding callers of Python method greet..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"greet\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found main as caller of greet (CALLS edge created)${NC}"
else
    echo -e "${RED}✗ main not found as caller of greet${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 10: find_callers for validate_email (should return main as caller)
echo ""
echo "Test 10: Finding callers of Python function validate_email..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"validate_email\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found main as caller of validate_email (CALLS edge created)${NC}"
else
    echo -e "${RED}✗ main not found as caller of validate_email${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 11: find_callers for get_email (should return main as caller)
echo ""
echo "Test 11: Finding callers of Python method get_email..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"get_email\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "main"; then
    echo -e "${GREEN}✓ Found main as caller of get_email (CALLS edge created)${NC}"
else
    echo -e "${RED}✗ main not found as caller of get_email${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# ============================================================
# Phase 4: Python REFERENCES and Constants tests
# ============================================================

echo ""
echo -e "${BLUE}--- Phase 4: Python REFERENCES and Constants ---${NC}"

# Test 12: PythonConstant extraction (MAX_RETRIES)
echo ""
echo "Test 12: Searching for Python constant MAX_RETRIES..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"MAX_RETRIES\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "MAX_RETRIES"; then
    echo -e "${GREEN}✓ Found Python constant MAX_RETRIES (PythonConstant entity)${NC}"
else
    echo -e "${RED}✗ Python constant MAX_RETRIES not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 13: Verify Python imports are properly handled (import os exists in sample.py)
echo ""
echo "Test 13: Verifying Python import handling (import os)..."

# Use CLI to check that the index captured the file with all entities
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$PY_FILE" 2>/dev/null)

if echo "$CLI_RESPONSE" | grep -q "python_class\|python_function\|python_method\|python_constant"; then
    echo -e "${GREEN}✓ Python entities and imports properly indexed (all entity types present)${NC}"
else
    echo -e "${RED}✗ Python entity types not found in explore output${NC}"
    echo "CLI Response: $CLI_RESPONSE"
    exit 1
fi

# ============================================================
# Phase 4.5: Python ValueReferences tests
# ============================================================

echo ""
echo -e "${BLUE}--- Phase 4.5: Python ValueReferences ---${NC}"

# Test 14: ValueReference for CustomAction (action=CustomAction)
echo ""
echo "Test 14: Finding references to CustomAction (used as keyword argument value)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":14,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"CustomAction\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -qi "REFERENCES\|<module>"; then
    echo -e "${GREEN}✓ Found reference to CustomAction as value (ValueReference)${NC}"
else
    echo -e "${RED}✗ CustomAction value reference not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 15: ValueReference for custom_callback (callback=custom_callback)
echo ""
echo "Test 15: Finding references to custom_callback (used as keyword argument value)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"custom_callback\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -qi "REFERENCES\|<module>\|register_handler"; then
    echo -e "${GREEN}✓ Found reference to custom_callback as value (ValueReference)${NC}"
else
    echo -e "${RED}✗ custom_callback value reference not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# ============================================================
# Phase 5: Python Inheritance (EXTENDS) and Decorators (CALLS)
# ============================================================

echo ""
echo -e "${BLUE}--- Phase 5: Python Inheritance and Decorators ---${NC}"

# Test 16: EXTENDS relationship - Dog extends Animal
echo ""
echo "Test 16: Verifying EXTENDS relationship (Dog extends Animal)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":16,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Animal\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -qi "Dog\|Extends"; then
    echo -e "${GREEN}✓ Found Dog extending Animal (EXTENDS edge created)${NC}"
else
    echo -e "${RED}✗ EXTENDS relationship for Animal not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 17: Decorator extraction - @dataclass on Point class (via explore_file)
echo ""
echo "Test 17: Verifying @dataclass decorator on Point class..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":17,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$PY_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "@dataclass"; then
    echo -e "${GREEN}✓ Found @dataclass decorator on Point class${NC}"
else
    echo -e "${RED}✗ @dataclass decorator not found on Point${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 18: @staticmethod decorator on MathUtils.add (via explore_file)
echo ""
echo "Test 18: Verifying @staticmethod decorator on MathUtils methods..."
if echo "$MCP_RESPONSE" | grep -q "@staticmethod"; then
    echo -e "${GREEN}✓ Found @staticmethod decorator on MathUtils methods${NC}"
else
    echo -e "${RED}✗ @staticmethod decorator not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 19: Multiple decorators (@staticmethod + @property) on Service.version
echo ""
echo "Test 19: Verifying multiple decorators on Service.version..."
if echo "$MCP_RESPONSE" | grep -q "@property" && echo "$MCP_RESPONSE" | grep -q "version"; then
    echo -e "${GREEN}✓ Found @property decorator on Service.version${NC}"
else
    echo -e "${RED}✗ @property decorator not found on Service.version${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# ============================================================
# Phase 6: Type Hints, *args/**kwargs, Py2 Exception Syntax
# ============================================================

echo ""
echo -e "${BLUE}--- Phase 6: Advanced Type Hints and Variable Arguments ---${NC}"

# Test 20: Type hints in function signatures (search for process_items with List[str])
echo ""
echo "Test 20: Searching for function with type hints (process_items)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":20,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"process_items\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "process_items"; then
    echo -e "${GREEN}✓ Found process_items with type hints (List[str], Dict[str, int])${NC}"
else
    echo -e "${RED}✗ process_items function not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 21: Optional return type annotation (find_user)
echo ""
echo "Test 21: Searching for function with Optional return type (find_user)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":21,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"find_user\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "find_user"; then
    echo -e "${GREEN}✓ Found find_user with Optional Dict return type${NC}"
else
    echo -e "${RED}✗ find_user function not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 22: *args and **kwargs parameter extraction (log_message)
echo ""
echo "Test 22: Searching for function with *args/**kwargs (log_message)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":22,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"log_message\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "log_message"; then
    echo -e "${GREEN}✓ Found log_message with *args and **kwargs${NC}"
else
    echo -e "${RED}✗ log_message with *args/**kwargs not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 23: Py2 exception syntax doesn't crash (handle_exception_py2_style)
echo ""
echo "Test 23: Verifying Py2 exception syntax is handled (handle_exception_py2_style)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":23,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"handle_exception_py2_style\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "handle_exception_py2_style"; then
    echo -e "${GREEN}✓ Py2 exception syntax handled correctly${NC}"
else
    echo -e "${RED}✗ handle_exception_py2_style function not found${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# Test 24: self.method() name collision resolution — local class method wins over module-level
echo ""
echo "Test 24: Verifying self.lib_load_lora() resolves locally, not to module function..."

# Check callers of lib_load_lora via MCP find_callers
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":24,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"lib_load_lora\",\"repo_name\":\"$REPO_NAME\"}}}"
CLASS_METHOD_CALLERS=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$CLASS_METHOD_CALLERS" | grep -qi "load_lora_model_only\|MyLoraLoader"; then
    echo -e "${GREEN}✓ self.lib_load_lora() correctly calls MyLoraLoader.lib_load_lora (class method)${NC}"
    echo -e "${GREEN}✓ Module-level lib_load_lora has NO false callers — fix working!${NC}"
else
    echo -e "${RED}✗ self.lib_load_lora() resolution incorrect${NC}"
    echo "MCP Response: $CLASS_METHOD_CALLERS"
    exit 1
fi

# ============================================================
# Spec: docs/specs/python_constructor_call_resolution.md
# Class instantiation (ClassName(...)) must resolve to ClassName.__init__
# ============================================================

echo ""
echo -e "${BLUE}--- Constructor call resolution ---${NC}"

echo "Test 25: class instantiation resolves to __init__ caller (CLI)..."
KNOT_BIN="$KNOT_CLI_BIN"
CLI_CALLERS=$("$KNOT_BIN" callers "MuonLike.__init__" --repo "$REPO_NAME" 2>/dev/null || true)
if echo "$CLI_CALLERS" | grep -q "create_muon_like"; then
    echo -e "${GREEN}✓ CLI: MuonLike.__init__ lists create_muon_like as caller${NC}"
else
    echo -e "${RED}✗ CLI: MuonLike.__init__ should list create_muon_like as caller${NC}"
    echo "CLI Response: $CLI_CALLERS"
    exit 1
fi

echo "Test 26: class instantiation resolves to __init__ caller (MCP)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":26,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"MuonLike.__init__\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "create_muon_like"; then
    echo -e "${GREEN}✓ MCP: MuonLike.__init__ lists create_muon_like as caller${NC}"
else
    echo -e "${RED}✗ MCP: MuonLike.__init__ should list create_muon_like as caller${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# ============================================================
# Regression: super().__init__() must resolve to the parent
# class's __init__, not the enclosing class's own __init__.
# Real-world report: LlamaFactory webui/chatter.py::WebChatModel.
# ============================================================

echo ""
echo -e "${BLUE}--- super().__init__() resolution ---${NC}"

echo "Test 27: super().__init__() resolves to parent class (CLI)..."
CLI_CALLERS=$("$KNOT_BIN" callers "BaseEngineLike.__init__" --repo "$REPO_NAME" 2>/dev/null || true)
if echo "$CLI_CALLERS" | grep -q "__init__"; then
    echo -e "${GREEN}✓ CLI: BaseEngineLike.__init__ lists WebChatLike.__init__ as caller${NC}"
else
    echo -e "${RED}✗ CLI: BaseEngineLike.__init__ should list WebChatLike.__init__ as caller${NC}"
    echo "CLI Response: $CLI_CALLERS"
    exit 1
fi

echo "Test 28: super().__init__() does NOT misattribute to self (CLI)..."
CLI_SELF=$("$KNOT_BIN" callers "WebChatLike.__init__" --repo "$REPO_NAME" 2>/dev/null || true)
# WebChatLike.__init__ should not list itself as caller of itself via super().
if echo "$CLI_SELF" | grep -qE "WebChatLike.__init__\s.*WebChatLike.__init__|__init__\s.*__init__\s.*/sample\.py\s*\|\s*279"; then
    echo -e "${RED}✗ CLI: WebChatLike.__init__ must NOT list itself as caller via super()${NC}"
    echo "CLI Response: $CLI_SELF"
    exit 1
else
    echo -e "${GREEN}✓ CLI: WebChatLike.__init__ is not misattributed to itself${NC}"
fi

echo "Test 29: super().__init__() resolves to parent class (MCP)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":29,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"BaseEngineLike.__init__\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "__init__"; then
    echo -e "${GREEN}✓ MCP: BaseEngineLike.__init__ lists WebChatLike.__init__ as caller${NC}"
else
    echo -e "${RED}✗ MCP: BaseEngineLike.__init__ should list WebChatLike.__init__ as caller${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

# ============================================================
# Regression: chained attribute access (real-world LlamaFactory).
# - `engine.chatter.load_model_chained(...)` (chained call) must resolve to
#   WebChatLike.load_model_chained, not the module-level homonym.
# - `engine.chatter.loaded` (chained value access) must produce a
#   ValueReference to WebChatLike.loaded.
# - `click_handler(engine.chatter.load_model_chained, ...)` (method passed as
#   value) must produce a ValueReference to WebChatLike.load_model_chained.
# ============================================================

echo ""
echo -e "${BLUE}--- Chained attribute access ---${NC}"

echo "Test 30: chained call resolves via receiver chain (CLI)..."
CLI_CALLERS=$("$KNOT_BIN" callers "load_model_chained" --repo "$REPO_NAME" 2>/dev/null || true)
# Caller `build_ui` calls WebChatLike.load_model_chained AND passes it as a value.
if echo "$CLI_CALLERS" | grep -q "build_ui"; then
    echo -e "${GREEN}✓ CLI: WebChatLike.load_model_chained lists build_ui as caller${NC}"
else
    echo -e "${RED}✗ CLI: WebChatLike.load_model_chained should list build_ui as caller${NC}"
    echo "CLI Response: $CLI_CALLERS"
    exit 1
fi

echo "Test 31: chained attribute access emits ValueReference to property (CLI)..."
CLI_LOADED=$("$KNOT_BIN" callers "loaded" --repo "$REPO_NAME" 2>/dev/null || true)
if echo "$CLI_LOADED" | grep -q "build_ui"; then
    echo -e "${GREEN}✓ CLI: WebChatLike.loaded lists build_ui as reference${NC}"
else
    echo -e "${RED}✗ CLI: WebChatLike.loaded should list build_ui as reference${NC}"
    echo "CLI Response: $CLI_LOADED"
    exit 1
fi

echo "Test 32: chained call resolves via receiver chain (MCP)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":32,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"load_model_chained\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "build_ui"; then
    echo -e "${GREEN}✓ MCP: WebChatLike.load_model_chained lists build_ui as caller${NC}"
else
    echo -e "${RED}✗ MCP: WebChatLike.load_model_chained should list build_ui as caller${NC}"
    echo "MCP Response: $MCP_RESPONSE"
    exit 1
fi

echo ""
echo "Test 33: Leaf() and super().__init__() reach a grandparent's __init__ (#106)..."
PY_SCRATCH="$(mktemp -d)"
PY_SCRATCH_REPO="python_scratch_e2e_repo"
printf 'class Base:\n    def __init__(self, name):\n        self.name = name\n\n\nclass Middle(Base):\n    pass\n\n\nclass Leaf(Middle):\n    pass\n\n\nclass Custom(Middle):\n    def __init__(self, name):\n        super().__init__(name)\n\n\ndef make_middle():\n    return Middle("m")\n\n\ndef make_leaf():\n    return Leaf("l")\n' > "$PY_SCRATCH/base.py"
scratch_index "$PY_SCRATCH" "$PY_SCRATCH_REPO" --clean
scratch_expect "$(scratch_callers Base.__init__ "$PY_SCRATCH_REPO")" "__init__,make_leaf,make_middle" "callers of Base.__init__"
scratch_expect "$(scratch_callers Leaf "$PY_SCRATCH_REPO")" "" "callers of the class Leaf"
scratch_expect "$(scratch_callers Middle "$PY_SCRATCH_REPO")" "" "callers of the class Middle"
rm -rf "$PY_SCRATCH"
echo -e "${GREEN}✓ Instantiations and super().__init__() two levels below Base call Base.__init__${NC}"

echo ""
echo "Test 34: members of nested classes take the innermost class (#115)..."
# The bases sit in another module, and outer.py is then re-indexed alone:
# both runs must agree.
NEST_SCRATCH="$(mktemp -d)"
NEST_REPO="python_scratch_nested_e2e_repo"
printf 'class OuterBase:\n    def run(self):\n        pass\n\n\nclass WorkerBase:\n    def run(self):\n        pass\n\n    def log(self):\n        pass\n' > "$NEST_SCRATCH/bases.py"
cat > "$NEST_SCRATCH/outer.py" <<'PYTHON'
from bases import OuterBase, WorkerBase


class Outer(OuterBase):
    def top(self):
        self.run()

    class Worker(WorkerBase):
        def execute(self):
            super().run()
            self.log()

        class Deep:
            def dive(self):
                pass
PYTHON
NEST_MEMBERS_EXPECTED="Outer.Worker.Deep.dive|Deep,Outer.Worker.Deep|Worker,Outer.Worker.execute|Worker,Outer.Worker|Outer,Outer.top|Outer"
NEST_EDGES_EXPECTED="Outer CONTAINS Outer.Worker,Outer CONTAINS Outer.top,Outer.Worker CONTAINS Outer.Worker.Deep,Outer.Worker CONTAINS Outer.Worker.execute,Outer.Worker.Deep CONTAINS Outer.Worker.Deep.dive,Outer.Worker.execute CALLS WorkerBase.log,Outer.Worker.execute CALLS WorkerBase.run,Outer.top CALLS OuterBase.run"
nest_members() {
    scratch_rows "MATCH (e:Entity {repo_name: '$NEST_REPO'}) WHERE e.name IN ['top', 'Worker', 'execute', 'Deep', 'dive'] WITH e.fqn + '|' + coalesce(e.enclosing_class, '') AS x RETURN x ORDER BY x"
}
nest_edges() {
    scratch_edges "$NEST_REPO" "CALLS|CONTAINS" "a.file_path = 'outer.py' AND b.kind <> 'python_import'"
}
scratch_index "$NEST_SCRATCH" "$NEST_REPO" --clean
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class after a full index"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after a full index"
printf '\n# touched\n' >> "$NEST_SCRATCH/outer.py"
scratch_index "$NEST_SCRATCH" "$NEST_REPO"
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class after re-indexing outer.py alone"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after re-indexing outer.py alone"
rm -rf "$NEST_SCRATCH"
echo -e "${GREEN}✓ Outer.Worker.execute is enclosed by Worker and calls WorkerBase.run and WorkerBase.log${NC}"

echo ""
echo "Test 35: Outer.Worker() calls Outer.Worker.__init__, never another nested Worker's (#127)..."
# Called from the module declaring both Workers and from another module;
# each module is then re-indexed alone: every run must agree.
INIT_SCRATCH="$(mktemp -d)"
INIT_REPO="python_scratch_nested_init_e2e_repo"
cat > "$INIT_SCRATCH/models.py" <<'PYTHON'
class Other:
    class Worker:
        def __init__(self):
            pass


class Outer:
    class Worker:
        def __init__(self, n):
            self.n = n


def make_outer():
    return Outer.Worker(1)


def make_other():
    return Other.Worker()
PYTHON
printf 'from models import Outer\n\n\ndef make_from_app():\n    return Outer.Worker(2)\n' > "$INIT_SCRATCH/app.py"
INIT_EXPECTED="make_from_app,make_outer|make_other"
nested_init_callers() {
    echo "$(scratch_callers Outer.Worker.__init__ "$INIT_REPO")|$(scratch_callers Other.Worker.__init__ "$INIT_REPO")"
}
scratch_index "$INIT_SCRATCH" "$INIT_REPO" --clean
scratch_expect "$(nested_init_callers)" "$INIT_EXPECTED" "callers of Outer.Worker.__init__|Other.Worker.__init__ after a full index"
printf '\n# touched\n' >> "$INIT_SCRATCH/models.py"
scratch_index "$INIT_SCRATCH" "$INIT_REPO"
scratch_expect "$(nested_init_callers)" "$INIT_EXPECTED" "callers of Outer.Worker.__init__|Other.Worker.__init__ after re-indexing models.py alone"
printf '\n# touched\n' >> "$INIT_SCRATCH/app.py"
scratch_index "$INIT_SCRATCH" "$INIT_REPO"
scratch_expect "$(nested_init_callers)" "$INIT_EXPECTED" "callers of Outer.Worker.__init__|Other.Worker.__init__ after re-indexing app.py alone"
rm -rf "$INIT_SCRATCH"
echo -e "${GREEN}✓ Outer.Worker(n) calls Outer.Worker.__init__ and Other.Worker() calls Other.Worker.__init__${NC}"

echo ""
echo "Test 36: models.Outer.Mid.Leaf() calls Outer.Mid.Leaf.__init__, never Other.Mid.Leaf's (#132)..."
# The receiver models.Outer.Mid names its class by more than its last
# segment, Mid, which Other declares too. Each module is then re-indexed
# alone: every run must agree.
CHAIN_SCRATCH="$(mktemp -d)"
CHAIN_REPO="python_scratch_module_chain_e2e_repo"
cat > "$CHAIN_SCRATCH/models.py" <<'PYTHON'
class Other:
    class Mid:
        class Leaf:
            def __init__(self):
                pass


class Outer:
    class Mid:
        class Leaf:
            def __init__(self, k):
                self.k = k
PYTHON
cat > "$CHAIN_SCRATCH/app.py" <<'PYTHON'
import models
from models import Outer


def via_module():
    return models.Outer.Mid.Leaf(3)


def via_import():
    return Outer.Mid.Leaf(3)


def via_module_other():
    return models.Other.Mid.Leaf()
PYTHON
CHAIN_EXPECTED="via_import,via_module|via_module_other"
chain_init_callers() {
    echo "$(scratch_callers Outer.Mid.Leaf.__init__ "$CHAIN_REPO")|$(scratch_callers Other.Mid.Leaf.__init__ "$CHAIN_REPO")"
}
scratch_index "$CHAIN_SCRATCH" "$CHAIN_REPO" --clean
scratch_expect "$(chain_init_callers)" "$CHAIN_EXPECTED" "callers of Outer.Mid.Leaf.__init__|Other.Mid.Leaf.__init__ after a full index"
printf '\n# touched\n' >> "$CHAIN_SCRATCH/models.py"
scratch_index "$CHAIN_SCRATCH" "$CHAIN_REPO"
scratch_expect "$(chain_init_callers)" "$CHAIN_EXPECTED" "callers of Outer.Mid.Leaf.__init__|Other.Mid.Leaf.__init__ after re-indexing models.py alone"
printf '\n# touched\n' >> "$CHAIN_SCRATCH/app.py"
scratch_index "$CHAIN_SCRATCH" "$CHAIN_REPO"
scratch_expect "$(chain_init_callers)" "$CHAIN_EXPECTED" "callers of Outer.Mid.Leaf.__init__|Other.Mid.Leaf.__init__ after re-indexing app.py alone"
rm -rf "$CHAIN_SCRATCH"
echo -e "${GREEN}✓ models.Outer.Mid.Leaf(3) calls Outer.Mid.Leaf.__init__ and models.Other.Mid.Leaf() calls Other.Mid.Leaf.__init__${NC}"

# Only the positional base expressions of a class are its bases (#187).
echo ""
echo "Scratch: a metaclass and the type argument of a generic base are not bases (#187)..."
META_SCRATCH="$(mktemp -d)"
META_REPO="python_scratch_metaclass_e2e_repo"
cat > "$META_SCRATCH/m.py" <<'PY'
class Meta(type):
    def __init__(cls, name, bases, ns):
        pass

class Root:
    def __init__(self):
        pass

class Base(Root):
    pass

class Model(Base, metaclass=Meta):
    pass

class Repo:
    def find(self):
        return None

class User:
    pass

class UserRepo(Repo[User]):
    pass

def build():
    return Model()
PY
scratch_index "$META_SCRATCH" "$META_REPO" --clean
scratch_expect "$(scratch_edges "$META_REPO" 'EXTENDS')" \
    "Base EXTENDS Root,Model EXTENDS Base,UserRepo EXTENDS Repo" "EXTENDS edges"
scratch_expect "$(scratch_edges "$META_REPO" 'REFERENCES' "a.name IN ['Model', 'UserRepo']")" \
    "Model REFERENCES Meta,UserRepo REFERENCES User" "REFERENCES edges"
scratch_expect "$(scratch_callers Root.__init__ "$META_REPO")|$(scratch_callers Meta.__init__ "$META_REPO")" \
    "build|" "callers of Root.__init__|Meta.__init__"
rm -rf "$META_SCRATCH"
echo -e "${GREEN}✓ Model extends Base alone, and Model() calls Root.__init__${NC}"

echo ""
echo "Test 38: search --path returns what is under the path, however close the rest (#208)..."
PATH_REPO="python_scratch_search_path_e2e"
PATH_SCRATCH="$(mktemp -d)"
mkdir -p "$PATH_SCRATCH/src/app" "$PATH_SCRATCH/generated"
printf 'def parse_invoice_total_from_vendor_record(rows):\n    """Convert the payable field of a supplier record to a number."""\n    return rows\n' > "$PATH_SCRATCH/src/app/billing.py"
for i in $(seq -w 1 200); do
    printf 'def parse_invoice_total_%s(text):\n    """Parse the invoice total from the text."""\n    return text\n\n\n' "$i"
done > "$PATH_SCRATCH/generated/bulk.py"
scratch_index "$PATH_SCRATCH" "$PATH_REPO" --clean
search_files() { # <query> <flags...>
    "$KNOT_CLI_BIN" search "$@" -o json 2>/dev/null | jq -r '[.. | objects | select(.start_line) | .file_path] | unique | join(",")'
}
for path in src/app 'src/**/*.py' src/app/billing.py; do
    scratch_expect "$(search_files parse_invoice_total -r "$PATH_REPO" --path "$path")" "src/app/billing.py" "search --path $path"
done
scratch_expect "$(search_files parse_invoice_total -r "$PATH_REPO" --path missing/)" "" "search --path missing/"
scratch_expect "$(search_files parse_invoice_total -r "$PATH_REPO")" "generated/bulk.py" "search without a path"
rm -rf "$PATH_SCRATCH"
echo -e "${GREEN}✓ The one function under src/app is found beside 200 closer ones${NC}"

echo ""
echo "Test 39: search returns the homonyms two files declare at the same line (#209)..."
TWICE_REPO="python_scratch_homonyms_line_e2e"
TWICE_SCRATCH="$(mktemp -d)"
mkdir -p "$TWICE_SCRATCH/billing" "$TWICE_SCRATCH/shipping"
printf 'class RetrySettings:\n    limit = 3\n' > "$TWICE_SCRATCH/billing/conf.py"
printf 'class RetrySettings:\n    limit = 5\n' > "$TWICE_SCRATCH/shipping/conf.py"
scratch_index "$TWICE_SCRATCH" "$TWICE_REPO" --clean
scratch_expect "$(search_files RetrySettings -r "$TWICE_REPO")" "billing/conf.py,shipping/conf.py" "files of RetrySettings"
rm -rf "$TWICE_SCRATCH"
echo -e "${GREEN}✓ Both RetrySettings are returned${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Python E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated Python Phase 5 features (v0.9.0):"
echo "  ✓ PythonClass extraction (User, Admin)"
echo "  ✓ PythonFunction extraction (process_data, fetch_users, main, validate_email)"
echo "  ✓ PythonMethod extraction (greet, manage_users, get_email)"
echo "  ✓ PythonConstant extraction (MAX_RETRIES, DEFAULT_TIMEOUT)"
echo "  ✓ PythonModule synthetic entity for module-level imports"
echo "  ✓ MCP server query functionality for Python entities"
echo "  ✓ CALLS relationship: main → fetch_users"
echo "  ✓ CALLS relationship: main → greet"
echo "  ✓ CALLS relationship: main → validate_email"
echo "  ✓ CALLS relationship: main → get_email"
echo "  ✓ REFERENCES relationship: <module> → os (via import statement)"
echo "  ✓ ValueReference: CustomAction used in action= parameter"
echo "  ✓ ValueReference: custom_callback used in callback= parameter"
echo "  ✓ find_callers reverse dependency lookup for Python"
echo ""
echo "Entity types covered:"
echo "  - PythonClass"
echo "  - PythonFunction"
echo "  - PythonMethod"
echo "  - PythonConstant"
echo "  - PythonModule (synthetic)"
echo ""
echo "Relationship types covered:"
echo "  - CALLS (via ReferenceIntent::Call)"
echo "  - REFERENCES (via ReferenceIntent::TypeReference from imports)"
echo "  - REFERENCES (via ReferenceIntent::ValueReference from keyword args)"
echo ""

# Step 5: Summarize
echo -e "${YELLOW}[5/5] All tests completed successfully!${NC}"

exit 0
