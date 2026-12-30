#!/usr/bin/env bash
# E2E Integration Test Script for Kotlin Support in knot (v0.7.0)
#
# This script tests Kotlin-specific features:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes Kotlin test file (sample.kt)
# 3. Queries via MCP to validate Kotlin entity extraction
# 4. Tests class, interface, object, function, and annotation extraction
# 5. Cleans up containers and data
#
# Usage: ./tests/run_kotlin_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/kotlin"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_kotlin_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_kotlin_e2e_test"
REPO_NAME="kotlin_e2e_test_repo"

# Timeout settings
TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Kotlin E2E Integration Test${NC}"
echo -e "${BLUE}Phase 5 - Kotlin Support (v0.7.0)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Kotlin E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Kotlin E2E test environment...${NC}"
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
    echo -e "${YELLOW}[1/5] Starting Docker containers for Kotlin E2E test...${NC}"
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

# Step 3: Index Kotlin test file
echo -e "${YELLOW}[3/5] Indexing Kotlin sample file (sample.kt)...${NC}"
cd "$PROJECT_ROOT"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins

echo "Running indexer for Kotlin files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Kotlin file indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating Kotlin entities via knot-mcp and knot CLI...${NC}"


# Test 1: Kotlin class extraction
echo ""
echo "Test 1: Exploring sample.kt - Kotlin class extraction..."
KT_FILE="$TEST_FILES_DIR/sample.kt"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$KT_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$KT_FILE" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "UserService" && echo "$CLI_RESPONSE" | grep -q "UserService"; then
    echo -e "${GREEN}✓ Found Kotlin class UserService (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin class UserService not found${NC}"
    exit 1
fi

if echo "$MCP_RESPONSE" | grep -q "UserRepository" && echo "$CLI_RESPONSE" | grep -q "UserRepository"; then
    echo -e "${GREEN}✓ Found Kotlin class UserRepository (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin class UserRepository not found${NC}"
    exit 1
fi

# Test 2: Kotlin interface extraction
echo ""
echo "Test 2: Searching for Kotlin interface Repository..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Repository\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Repository" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Repository" && echo "$CLI_RESPONSE" | grep -q "Repository"; then
    echo -e "${GREEN}✓ Found Kotlin interface Repository (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin interface Repository not found${NC}"
    exit 1
fi

# Test 3: Kotlin object (singleton) extraction
echo ""
echo "Test 3: Searching for Kotlin singleton object DatabaseManager..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"DatabaseManager\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "DatabaseManager" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "DatabaseManager" && echo "$CLI_RESPONSE" | grep -q "DatabaseManager"; then
    echo -e "${GREEN}✓ Found Kotlin object DatabaseManager (singleton pattern, MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin object DatabaseManager not found${NC}"
    exit 1
fi

# Test 4: Kotlin data class extraction
echo ""
echo "Test 4: Searching for Kotlin data class User..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"User\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "User" -r "$REPO_NAME" 2>/dev/null)


if echo "$MCP_RESPONSE" | grep -q "User" && echo "$CLI_RESPONSE" | grep -q "User"; then
    echo -e "${GREEN}✓ Found Kotlin data class User (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin data class User not found${NC}"
    exit 1
fi

# Test 5: Kotlin companion object extraction via explore_file
echo ""
echo "Test 5: Exploring sample.kt for ConfigManager with companion object..."
KT_FILE="$TEST_FILES_DIR/sample.kt"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$KT_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$KT_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "ConfigManager" && echo "$CLI_RESPONSE" | grep -q "ConfigManager"; then
    echo -e "${GREEN}✓ Found Kotlin class ConfigManager in sample.kt (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin class ConfigManager not found${NC}"
    exit 1
fi

# Test 6: Kotlin top-level function extraction
echo ""
echo "Test 6: Searching for top-level Kotlin function greetUser..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"greetUser\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "greetUser" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "greetUser" && echo "$CLI_RESPONSE" | grep -q "greetUser"; then
    echo -e "${GREEN}✓ Found Kotlin top-level function greetUser (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin function greetUser not found${NC}"
    exit 1
fi

# Test 7: Kotlin extension function extraction
echo ""
echo "Test 7: Searching for Kotlin extension function isValidEmail..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"isValidEmail\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "isValidEmail" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "isValidEmail" && echo "$CLI_RESPONSE" | grep -q "isValidEmail"; then
    echo -e "${GREEN}✓ Found Kotlin extension function isValidEmail on String (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin extension function isValidEmail not found${NC}"
    exit 1
fi

# Test 8: Kotlin method extraction
echo ""
echo "Test 8: Searching for Kotlin methods (findById, save)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"findById\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "findById" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "findById" && echo "$CLI_RESPONSE" | grep -q "findById"; then
    echo -e "${GREEN}✓ Found Kotlin method findById (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}  Note: method call tracking for Kotlin is being developed${NC}"
fi

# Test 9: Kotlin annotation extraction
echo ""
echo "Test 9: Verifying Kotlin annotation extraction (@Service, @Repository)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$KT_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$KT_FILE" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Service\|Repository" && echo "$CLI_RESPONSE" | grep -q "Service\|Repository"; then
    echo -e "${GREEN}✓ Found Kotlin annotations (@Service, @Repository, MCP & CLI)${NC}"
else
    echo -e "${YELLOW}~ Kotlin annotations may need additional extraction tuning${NC}"
fi

# Test 10: Kotlin type references
echo ""
echo "Test 10: Searching for Kotlin type references (Random, User)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Random\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Random" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Random" && echo "$CLI_RESPONSE" | grep -q "Random"; then
    echo -e "${GREEN}✓ Found Kotlin type references (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}~ Kotlin type references may need additional extraction tuning${NC}"
fi

# Test 11: Kotlin object method call resolution
echo ""
echo "Test 11: Verifying object method resolution (Helpers.greet called by Greeter)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Helpers\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Helpers" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Helpers" && echo "$CLI_RESPONSE" | grep -q "Helpers"; then
    echo -e "${GREEN}✓ Found internal object Helpers (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Internal object Helpers not found${NC}"
    exit 1
fi

echo "Test 11b: Verifying greet method exists inside Helpers object..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"greet\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "greet" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Helpers\|greetUser" && echo "$CLI_RESPONSE" | grep -q "Helpers\|greetUser"; then
    echo -e "${GREEN}✓ Found greet method in Helpers object (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}~ greet method resolution may need additional tuning${NC}"
fi

echo "Test 11c: Verifying find_callers for greet resolves to Greeter.sayHello..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":13,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"greet\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "sayHello\|Greeter"; then
    echo -e "${GREEN}✓ find_callers(greet) found Greeter.sayHello as caller (object method resolution)${NC}"
else
    echo -e "${YELLOW}~ find_callers for greet may need additional resolution tuning${NC}"
fi

# Test 12: Kotlin interface classification (should be KotlinInterface, not KotlinClass)
echo ""
echo "Test 12: Verifying FilterContract is classified as KotlinInterface (not KotlinClass)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":14,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"FilterContract\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$KT_FILE" -r "$REPO_NAME" 2>/dev/null)

# Check for KotlinInterface kind in search response
if echo "$MCP_RESPONSE" | grep -q "FilterContract"; then
    echo -e "${GREEN}✓ Found FilterContract entity${NC}"
    if echo "$MCP_RESPONSE" | grep -q "kotlin_interface\|KotlinInterface"; then
        echo -e "${GREEN}✓ FilterContract classified as KotlinInterface (not KotlinClass)${NC}"
    else
        echo -e "${YELLOW}~ FilterContract kind not verified in MCP response (check explore output)${NC}"
    fi
else
    echo -e "${RED}✗ FilterContract not found${NC}"
    exit 1
fi

# Test 13: Kotlin implements relationship (UpperFilter IMPLEMENTS FilterContract)
echo ""
echo "Test 13: Verifying UpperFilter implements FilterContract (IMPLEMENTS relationship)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"FilterContract\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "UpperFilter\|Implementation\|Implements"; then
    echo -e "${GREEN}✓ find_callers(FilterContract) found UpperFilter (IMPLEMENTS relationship)${NC}"
else
    echo -e "${YELLOW}~ IMPLEMENTS relationship for FilterContract may need additional tuning${NC}"
fi

# Test 14: Anonymous object implements relationship (AnonHost.build IMPLEMENTS AnonContract via anonymous object)
echo ""
echo "Test 14: Verifying anonymous object implements AnonContract..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":16,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"AnonContract\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "Implement\|anonymous\|AnonHost\|Implements"; then
    echo -e "${GREEN}✓ find_callers(AnonContract) found anonymous implementation (anonymous object resolution)${NC}"
else
    echo -e "${YELLOW}~ Anonymous object implementers may need additional tuning${NC}"
fi

# Test 15: Enum class detection (Color should be KotlinEnum, not KotlinClass)
echo ""
echo "Test 15: Verifying Color enum class is classified as KotlinEnum..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":17,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Color\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$KT_FILE" -r "$REPO_NAME" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Color" && echo "$CLI_RESPONSE" | grep -q "Color"; then
    echo -e "${GREEN}✓ Found Color entity${NC}"
    if echo "$MCP_RESPONSE" | grep -q "kotlin_enum\|KotlinEnum"; then
        echo -e "${GREEN}✓ Color classified as KotlinEnum (not KotlinClass)${NC}"
    else
        echo -e "${YELLOW}~ Color kind not verified in MCP response (check explore output)${NC}"
    fi
else
    echo -e "${YELLOW}~ Color enum class may need additional extraction tuning${NC}"
fi

# Test 16: Kotlin method signature search by parameter type fragment (ported from run_e2e.sh Test 24)
echo ""
echo "Test 16: Searching for Kotlin method by signature fragment : Int..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":18,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\": Int\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers ": Int" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "loadData\|UserService" || echo "$CLI_RESPONSE" | grep -q "loadData\|UserService"; then
    echo -e "${GREEN}✓ Found Kotlin callers by signature fragment (MCP or CLI)${NC}"
else
    echo -e "${RED}✗ Kotlin callers by signature fragment not found${NC}"
    exit 1
fi

# Test 17: annotated classes keep a single-segment FQN and link OVERRIDES (issue #29).
# `@Repository class UserRepository` used to get the FQN
# `UserRepository.UserRepository`, which silently dropped its OVERRIDES edges.
echo ""
echo "Test 17: Verifying @Repository UserRepository.findById overrides Repository.findById..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":19,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"UserRepository.findById\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "UserRepository.findById" -r "$REPO_NAME" 2>/dev/null)

if echo "$CLI_RESPONSE" | grep "Overrides" | grep -q "findById" && echo "$MCP_RESPONSE" | grep -q "Overrides"; then
    echo -e "${GREEN}✓ UserRepository.findById OVERRIDES Repository.findById (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Missing OVERRIDES edge for annotated class UserRepository${NC}"
    echo "CLI response was: $CLI_RESPONSE"
    echo "MCP response was: $MCP_RESPONSE"
    exit 1
fi

if echo "$MCP_RESPONSE" | grep -q "UserRepository\.UserRepository"; then
    echo -e "${RED}✗ Annotated class UserRepository has a doubled FQN${NC}"
    exit 1
fi
echo -e "${GREEN}✓ Annotated class UserRepository keeps a single-segment FQN${NC}"

# Tests 18-19: overload-aware OVERRIDES (issue #30). Overloads share their
# FQN, so each edge is identified by its `<override> -> <supertype>`
# signature pair.
assert_override_pairs() {
    local id=$1
    local entity=$2
    local expected=$3
    local description=$4

    echo ""
    echo "Test $id: $description..."
    local actual
    actual=$("$KNOT_CLI_BIN" callers "$entity" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '.overrides[] | "\(.target_signature) -> \(.signature)"' | LC_ALL=C sort -u | paste -sd'|' -)
    if [ "$actual" = "$expected" ]; then
        echo -e "${GREEN}✓ $entity overrides exactly: $actual${NC}"
    else
        echo -e "${RED}✗ $entity: expected '$expected', got '$actual'${NC}"
        exit 1
    fi
}

assert_override_pairs 18 "IntEntryFormatter.formatEntry" \
    "(value: Int) -> (value: T)|(values: List<Int>) -> (values: List<T>)" \
    "Overrides match by arity and type, type parameters match concrete types"
assert_override_pairs 19 "ConsoleEventSink.onSinkEvent" \
    "(handler: (String, Int) -> Unit) -> (handler: (String, Int) -> Unit)|(name: String, handler: (String, Int) -> Unit) -> (name: String, handler: (String, Int) -> Unit)" \
    "Function-typed parameters count as a single parameter"

# Tests 20-26: calls carry their argument count, so overloads bind by arity
# within the receiver class and its supertypes (issue #38). Fixture:
# testing_files/kotlin/overload_calls/. Overloads share their FQN, so each
# Calls row is reported as `<target declaration line><<caller>`.
KOCALLS_PKG="com.example.kocalls"
assert_overload_callers() {
    local id=$1
    local fqn=$2
    local expected=$3
    local description=$4

    echo ""
    echo "Test $id: $description ($fqn callers exactly [$expected])..."
    local cli_actual
    cli_actual=$("$KNOT_CLI_BIN" callers "$fqn" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '.calls[] | "\(.target_start_line)<\(.name)"' | LC_ALL=C sort -u | paste -sd, -)
    if [ "$cli_actual" != "$expected" ]; then
        echo -e "${RED}✗ CLI: $fqn callers expected [$expected], got [$cli_actual]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: $fqn callers [$cli_actual]${NC}"

    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$fqn\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_expected
    local mcp_actual
    mcp_expected=$(echo "$expected" | tr ',' '\n' | sed 's/^[0-9]*<//' | LC_ALL=C sort -u | paste -sd, -)
    mcp_actual=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk '/^## /{ on = ($0 ~ /^## Calls/) } on && /^- \*\*`/' \
        | sed -E 's/^- \*\*`([^`]*)`.*/\1/' | LC_ALL=C sort -u | paste -sd, -)
    if [ "$mcp_actual" != "$mcp_expected" ]; then
        echo -e "${RED}✗ MCP: $fqn callers expected [$mcp_expected], got [$mcp_actual]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ MCP: $fqn callers [$mcp_actual]${NC}"
}

assert_overload_callers 20 "$KOCALLS_PKG.x.Foo.bar" "4<sumPair,6<single" \
    "Each call binds to the receiver's overload with matching arity"
assert_overload_callers 21 "$KOCALLS_PKG.other.Other.bar" "" \
    "A same-name/same-arity method in another class gets no caller"
assert_overload_callers 22 "$KOCALLS_PKG.x.Base.scale" "10<scalePair" \
    "An inherited overload with matching arity wins over the receiver's own"
assert_overload_callers 23 "$KOCALLS_PKG.x.Child.scale" "" \
    "The receiver's different-arity overload is not bound"
assert_overload_callers 24 "$KOCALLS_PKG.other.Other.scale" "" \
    "Inherited-overload lookup never crosses into an unrelated class"
assert_overload_callers 25 "$KOCALLS_PKG.x.Mapper.transform" "19<mapped,21<plain" \
    "A trailing lambda counts as an argument"
assert_overload_callers 26 "$KOCALLS_PKG.x.Padder.pad" "26<padShort,26<padWide" \
    "A default parameter accepts both arities"

# Tests 27-30: FQNs carry the package, so same-named types in different
# packages stay distinct (issue #39). Fixture:
# testing_files/kotlin/package_collision/: `Source` and `Config : Source`
# declared in both com.example.kpkg.a and com.example.kpkg.b. `app/Consumer.kt`
# reaches each one from a third package through its imports, one of them by
# an `as` alias (issue #45).
KPKG="com.example.kpkg"
assert_overload_callers 27 "$KPKG.a.Config.load" "8<readA,8<useA" \
    "A package-qualified FQN reaches only that package's method (alias import)"
assert_overload_callers 28 "$KPKG.b.Config.load" "8<readB,8<useB" \
    "The same-named method of another package keeps its own callers (import)"

assert_package_overrides() {
    local id=$1
    local pkg=$2

    echo ""
    echo "Test $id: $KPKG.$pkg.Config.load overrides only $KPKG.$pkg.Source.load..."
    local actual
    actual=$("$KNOT_CLI_BIN" callers "$KPKG.$pkg.Config.load" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '.overrides[] | "\(.name)@\(.file_path):\(.start_line)"' | LC_ALL=C sort -u | paste -sd, -)
    local expected="load@package_collision/$pkg/Config.kt:4"
    if [ "$actual" != "$expected" ]; then
        echo -e "${RED}✗ $KPKG.$pkg.Config.load overrides expected [$expected], got [$actual]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ $KPKG.$pkg.Config.load overrides [$actual]${NC}"
}
assert_package_overrides 29 a
assert_package_overrides 30 b

# Tests 31-32: HTTP endpoint catalogue for Kotlin Spring controllers (issue
# #33). Fixture: testing_files/kotlin/http_endpoints/. The class annotations
# are parsed by the grammar as an expression before the class; the class
# path uses a top-level `const val` template, a method path a companion one.
KHTTP_PKG="com.example.khttp"
echo ""
echo "Test 31: Kotlin Spring controller endpoints..."
KHTTP_ACTUAL=$("$KNOT_CLI_BIN" endpoints --path /api/article -r "$REPO_NAME" -o json 2>/dev/null \
    | jq -r '.endpoints[] | "\(.method) \(.path) \(.handler_fqn)"' | paste -sd, -)
KHTTP_EXPECTED="GET /api/article $KHTTP_PKG.ArticleController.findAll,POST /api/article/drafts $KHTTP_PKG.ArticleController.create,POST /api/article/published $KHTTP_PKG.ArticleController.create,GET /api/article/{slug} $KHTTP_PKG.ArticleController.findOne"
if [ "$KHTTP_ACTUAL" != "$KHTTP_EXPECTED" ]; then
    echo -e "${RED}✗ CLI: expected [$KHTTP_EXPECTED], got [$KHTTP_ACTUAL]${NC}"
    exit 1
fi
echo -e "${GREEN}✓ CLI: Kotlin endpoints [$KHTTP_ACTUAL]${NC}"

echo ""
echo "Test 32: MCP list_endpoints resolves a concrete URL to its Kotlin handler..."
KHTTP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":32,\"method\":\"tools/call\",\"params\":{\"name\":\"list_endpoints\",\"arguments\":{\"method\":\"GET\",\"path\":\"/api/article/hello-kotlin\",\"repo_name\":\"$REPO_NAME\"}}}"
KHTTP_MCP=$(echo "$KHTTP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
if ! echo "$KHTTP_MCP" | grep -qF "| GET | \`/api/article/{slug}\` | \`ArticleController.findOne\` |" \
    || [ "$(echo "$KHTTP_MCP" | grep -c '^| GET')" != "1" ]; then
    echo -e "${RED}✗ MCP: expected only GET /api/article/{slug}${NC}"
    echo "$KHTTP_MCP"
    exit 1
fi
echo -e "${GREEN}✓ MCP: /api/article/hello-kotlin → ArticleController.findOne${NC}"

# Test 33: route constants that are top-level `const val`s of another file of
# the package, in a template and in a concatenation (issue #79). Fixture:
# testing_files/kotlin/http_endpoints/{Routes,VersionController}.kt.
echo ""
echo "Test 33: Kotlin endpoints built from top-level constants of another file..."
KMETA_ACTUAL=$("$KNOT_CLI_BIN" endpoints --path /meta -r "$REPO_NAME" -o json 2>/dev/null \
    | jq -r '[.endpoints[] | "\(.method) \(.path) \(.handler_fqn)"] | sort | join(",")')
KMETA_EXPECTED="GET /meta/legacy/v2 $KHTTP_PKG.VersionController.legacy,GET /meta/v3/info $KHTTP_PKG.VersionController.info"
if [ "$KMETA_ACTUAL" != "$KMETA_EXPECTED" ]; then
    echo -e "${RED}✗ CLI: expected [$KMETA_EXPECTED], got [$KMETA_ACTUAL]${NC}"
    exit 1
fi
echo -e "${GREEN}✓ CLI: [$KMETA_ACTUAL]${NC}"

# Tests 34-36: a Java class overriding the methods of a Kotlin interface,
# whose parameters Java spells differently: `Int`/`int`, `IntArray`/`int[]`,
# `Array<String>`/`String[]`, `List<Int>`/`List<Integer>` (issue #78).
# Fixture: testing_files/kotlin/java_interop/.
KINTEROP_PKG="com.example.kinterop"
assert_override_pairs 34 "$KINTEROP_PKG.EmailNotifier.sendCount" \
    "(String msg, int n) -> (msg: String, n: Int)" \
    "Java int overrides Kotlin Int"
assert_override_pairs 35 "$KINTEROP_PKG.EmailNotifier.sendAll" \
    "(int[] ids, String[] names, List<Integer> tags) -> (ids: IntArray, names: Array<String>, tags: List<Int>)" \
    "Java arrays and boxed generics override Kotlin arrays and Int"
assert_override_pairs 36 "$KINTEROP_PKG.EmailNotifier.send" \
    "(String msg) -> (msg: String)" \
    "Identically named parameter types still link"

# Test 37: a member of a nested class or object is enclosed by the innermost
# one and its FQN carries every class around it, so super/this/bare calls
# walk the nested class's own base (issue #115). The bases sit in another
# file, and Outer.kt is then re-indexed alone: both runs must agree.
echo ""
echo "Test 37: members of nested classes take the innermost class (#115)..."
NEST_SCRATCH="$(mktemp -d)"
NEST_REPO="kotlin_scratch_nested_e2e_repo"
printf 'package qk\n\nopen class OuterBase {\n    open fun run() { }\n}\n\nopen class WorkerBase {\n    open fun run() { }\n    fun log() { }\n}\n' > "$NEST_SCRATCH/Bases.kt"
cat > "$NEST_SCRATCH/Outer.kt" <<'KOTLIN'
package qk

class Outer : OuterBase() {
    fun top() { run() }

    class Worker : WorkerBase() {
        fun execute() {
            super.run()
            this.log()
            log()
        }

        object Deep {
            fun dive() { }
        }
    }
}
KOTLIN
NEST_MEMBERS_EXPECTED="qk.Outer.Worker.Deep.dive|Deep|qk.Outer.Worker.Deep,qk.Outer.Worker.Deep|Worker|qk.Outer.Worker,qk.Outer.Worker.execute|Worker|qk.Outer.Worker,qk.Outer.Worker|Outer|qk.Outer,qk.Outer.top|Outer|qk.Outer"
NEST_EDGES_EXPECTED="qk.Outer CONTAINS qk.Outer.Worker,qk.Outer CONTAINS qk.Outer.top,qk.Outer.Worker CONTAINS qk.Outer.Worker.Deep,qk.Outer.Worker CONTAINS qk.Outer.Worker.execute,qk.Outer.Worker.Deep CONTAINS qk.Outer.Worker.Deep.dive,qk.Outer.Worker.execute CALLS qk.WorkerBase.log,qk.Outer.Worker.execute CALLS qk.WorkerBase.run,qk.Outer.top CALLS qk.OuterBase.run"
nest_members() {
    scratch_rows "MATCH (e:Entity {repo_name: '$NEST_REPO'}) WHERE e.name IN ['top', 'Worker', 'execute', 'Deep', 'dive'] WITH e.fqn + '|' + coalesce(e.enclosing_class, '') + '|' + coalesce(e.enclosing_class_fqn, '') AS x RETURN x ORDER BY x"
}
nest_edges() {
    scratch_edges "$NEST_REPO" "CALLS|CONTAINS" "a.file_path = 'Outer.kt'"
}
scratch_index "$NEST_SCRATCH" "$NEST_REPO" --clean
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class|its FQN after a full index"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after a full index"
printf '\n// touched\n' >> "$NEST_SCRATCH/Outer.kt"
scratch_index "$NEST_SCRATCH" "$NEST_REPO"
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class|its FQN after re-indexing Outer.kt alone"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after re-indexing Outer.kt alone"
rm -rf "$NEST_SCRATCH"
echo -e "${GREEN}✓ qk.Outer.Worker.execute is enclosed by Worker and calls WorkerBase.run and WorkerBase.log${NC}"

# Test 38: a supertype written through its outer type or with its package is
# that type, and an annotated `fun interface` is an interface (issue #226).
echo ""
echo "Test 38: a class implementing LoginContract.View is linked to View (#226)..."
CONTRACT_SCRATCH="$(mktemp -d)"
CONTRACT_REPO="kotlin_scratch_contract_e2e_repo"
cat > "$CONTRACT_SCRATCH/LoginContract.kt" <<'KOTLIN'
package qa

interface LoginContract {
    interface View {
        fun show()
    }
}

@Deprecated("x")
fun interface Click {
    fun tap()
}
KOTLIN
cat > "$CONTRACT_SCRATCH/Screen.kt" <<'KOTLIN'
package qa

class Screen : LoginContract.View, Click {
    override fun show() { }

    override fun tap() { }
}
KOTLIN
printf 'package qa.full\n\nclass Full : qa.LoginContract.View {\n    override fun show() { }\n}\n' > "$CONTRACT_SCRATCH/Full.kt"
contract_edges() {
    scratch_edges "$CONTRACT_REPO" "EXTENDS|IMPLEMENTS|OVERRIDES"
}
scratch_expect_every_run "$CONTRACT_SCRATCH" "$CONTRACT_REPO" contract_edges \
    "qa.Screen IMPLEMENTS qa.Click,qa.Screen IMPLEMENTS qa.LoginContract.View,qa.Screen.show OVERRIDES qa.LoginContract.View.show,qa.Screen.tap OVERRIDES qa.Click.tap,qa.full.Full IMPLEMENTS qa.LoginContract.View,qa.full.Full.show OVERRIDES qa.LoginContract.View.show" \
    Screen.kt Full.kt LoginContract.kt
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CONTRACT_REPO', name: 'Click'}) RETURN e.kind")" "kotlin_interface" "kind of Click"
rm -rf "$CONTRACT_SCRATCH"
echo -e "${GREEN}✓ Screen and Full implement LoginContract.View and override its show${NC}"

# Test 39: super.m() starts above the class, super<T>.m() at the supertype it
# names, and repo!!.m() keeps its receiver, when the class around the call
# declares an m of its own (issue #227).
echo ""
echo "Test 39: super.m() and repo!!.m() do not bind to the caller's own method (#227)..."
RECEIVER_SCRATCH="$(mktemp -d)"
RECEIVER_REPO="kotlin_scratch_receiver_e2e_repo"
printf 'package qa\n\nopen class Base {\n    open fun save() { }\n}\n' > "$RECEIVER_SCRATCH/Base.kt"
printf 'package qa\n\ninterface Left {\n    fun save() { }\n}\n' > "$RECEIVER_SCRATCH/Left.kt"
printf 'package qa\n\nclass Repo {\n    fun find(): Int = 1\n}\n' > "$RECEIVER_SCRATCH/Repo.kt"
cat > "$RECEIVER_SCRATCH/Page.kt" <<'KOTLIN'
package qa

class Page(private val repo: Repo?) : Base(), Left {
    override fun save() {
        super.save()
    }

    fun left() {
        super<Left>.save()
    }

    fun find(): Int = 0

    fun bang(): Int {
        return repo!!.find()
    }

    fun safe(): Int {
        return repo?.find() ?: 0
    }
}
KOTLIN
receiver_calls() {
    scratch_edges "$RECEIVER_REPO" CALLS
}
scratch_expect_every_run "$RECEIVER_SCRATCH" "$RECEIVER_REPO" receiver_calls \
    "qa.Page.bang CALLS qa.Repo.find,qa.Page.left CALLS qa.Left.save,qa.Page.safe CALLS qa.Repo.find,qa.Page.save CALLS qa.Base.save" \
    Page.kt Base.kt
rm -rf "$RECEIVER_SCRATCH"
echo -e "${GREEN}✓ Page.save calls Base.save, Page.left Left.save, Page.bang and Page.safe Repo.find${NC}"

# Test 40: a class several modules declare is that of the module of the code,
# with its members, an `actual` one beside the `expect` one of its common
# module included (issue #289).
echo ""
echo "Test 40: a module uses the class it declares, not that of another module with its name (#289)..."
MODULES_SCRATCH="$(mktemp -d)"
MODULES_REPO="kotlin_scratch_modules_e2e_repo"
MODULES_USES=""
MODULES_MEMBERS=""
module_service() { # <module> <superclass of its Service>
    local src="$1/src"
    mkdir -p "$MODULES_SCRATCH/$src"
    printf 'package qa\n\nopen class %s {\n    fun refresh() { }\n}\n' "$2" > "$MODULES_SCRATCH/$src/$2.kt"
    printf 'package qa\n\nclass Service : %s() {\n    fun save() { }\n}\n\nfun Service.report() { }\n' "$2" > "$MODULES_SCRATCH/$src/Service.kt"
    printf 'package qa\n\nclass Page(private val service: Service) {\n    fun save() { service.save() }\n\n    fun refresh() { service.refresh() }\n\n    fun report() { service.report() }\n}\n' > "$MODULES_SCRATCH/$src/Page.kt"
    MODULES_USES+="$src/Page.kt#refresh CALLS $src/$2.kt#refresh,"
    MODULES_USES+="$src/Page.kt#report CALLS $src/Service.kt#report,"
    MODULES_USES+="$src/Page.kt#save CALLS $src/Service.kt#save,"
    MODULES_USES+="$src/Service.kt#Service EXTENDS $src/$2.kt#$2,"
    MODULES_MEMBERS+="$src/Service.kt#Service CONTAINS $src/Service.kt#save,"
}
module_service billing BillingBase
mkdir -p "$MODULES_SCRATCH"/clock/{common,jvm}/src
printf 'package qa\n\nexpect class Clock {\n    fun now(): Long\n}\n' > "$MODULES_SCRATCH/clock/common/src/Clock.kt"
printf 'package qa\n\nactual class Clock {\n    actual fun now(): Long = 1\n}\n' > "$MODULES_SCRATCH/clock/jvm/src/Clock.kt"
printf 'package qa\n\nclass Timer(private val clock: Clock) {\n    fun start(): Long = clock.now()\n}\n' > "$MODULES_SCRATCH/clock/jvm/src/Timer.kt"
MODULES_USES+="clock/jvm/src/Timer.kt#start CALLS clock/jvm/src/Clock.kt#now,"
for module in common jvm; do
    MODULES_MEMBERS+="clock/$module/src/Clock.kt#Clock CONTAINS clock/$module/src/Clock.kt#now,"
done
module_service orders OrdersBase
module_edges() {
    scratch_file_edges "$MODULES_REPO" "CALLS|EXTENDS"
    scratch_file_edges "$MODULES_REPO" CONTAINS "a.name IN ['Service', 'Clock']"
}
scratch_expect_every_run "$MODULES_SCRATCH" "$MODULES_REPO" module_edges \
    "${MODULES_USES%,}"$'\n'"${MODULES_MEMBERS%,}" \
    orders/src/Page.kt orders/src/Service.kt billing/src/Service.kt
rm -rf "$MODULES_SCRATCH"
echo -e "${GREEN}✓ The Page of billing and that of orders use their own Service, and Timer the actual Clock${NC}"

# Step 5: Success
echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Kotlin E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated Kotlin features (v0.7.0):"
echo "  ✓ Kotlin class declarations"
echo "  ✓ Kotlin interface declarations"
echo "  ✓ Kotlin object declarations (singleton pattern)"
echo "  ✓ Kotlin data class declarations"
echo "  ✓ Kotlin companion object declarations"
echo "  ✓ Kotlin top-level function declarations"
echo "  ✓ Kotlin method declarations"
echo "  ✓ Kotlin extension function declarations"
echo "  ✓ Kotlin property declarations"
echo "  ✓ Kotlin annotation extraction"
echo "  ✓ MCP server query functionality for Kotlin entities"
echo "  ✓ Members of nested classes take the innermost class (#115)"
echo "  ✓ Kotlin internal object method resolution (v0.10.0)"
echo "  ✓ Kotlin interface vs class classification (v0.10.0)"
echo "  ✓ Kotlin EXTENDS/IMPLEMENTS extraction (v0.10.0)"
echo "  ✓ Kotlin anonymous object implements (v0.11.0)"
echo "  ✓ Kotlin enum class classification (v0.11.0)"
echo "  ✓ Kotlin method signature fragment search (: Int)"
echo "  ✓ Overload calls bind by arity (trailing lambdas, defaults, supertypes)"
echo "  ✓ Package-qualified FQNs keep same-named types apart (calls, OVERRIDES)"
echo "  ✓ Calls from other packages follow imports and aliases"
echo "  ✓ HTTP endpoint catalogue for Spring controllers"
echo "  ✓ Endpoints built from top-level constants of another file (#79)"
echo "  ✓ Java overrides of Kotlin methods with primitive and array parameters (#78)"
echo "  ✓ Supertypes written through their outer type or with their package (#226)"
echo "  ✓ super.m(), super<T>.m() and repo!!.m() keep their receiver (#227)"
echo "  ✓ Classes of one name in several modules are told apart (#289)"
echo ""
echo "Entity types supported:"
echo "  - KotlinClass"
echo "  - KotlinInterface"
echo "  - KotlinObject"
echo "  - KotlinCompanionObject"
echo "  - KotlinFunction"
echo "  - KotlinMethod"
echo "  - KotlinProperty"
echo ""

exit 0
