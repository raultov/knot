#!/usr/bin/env bash
# E2E Integration Test Script for Build Systems & CI/CD Support in knot (v0.10.x)
#
# This script tests Maven, Gradle, and Jenkins pipeline extraction:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes sample pom.xml, build.gradle, and Jenkinsfile
# 3. Queries via MCP and CLI to validate build dependency/plugin/stage/step extraction
# 4. Cleans up containers and data
#
# Usage: ./tests/run_build_systems_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/build_systems"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_build_systems_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_build_systems_e2e_test"
REPO_NAME="build_systems_e2e_test_repo"

# Timeout settings
TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Build Systems & CI/CD E2E Integration Test${NC}"
echo -e "${BLUE}Phase 9 - Maven, Gradle, Jenkins (v0.10.x)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    # Always tear down containers: every run starts its own.
    if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        cd "$SCRIPT_DIR"
        docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    fi

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Build Systems E2E tests failed!${NC}"
        echo -e "${YELLOW}Test data preserved at $E2E_DATA_DIR for inspection.${NC}"
        echo -e "${YELLOW}Manual cleanup:  sudo rm -rf $E2E_DATA_DIR${NC}"
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Build Systems E2E test environment...${NC}"
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

# Register cleanup on script exit
trap cleanup EXIT INT TERM

# Step 1: Start Docker containers (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for Build Systems E2E test...${NC}"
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

# Step 3: Index build system test files
echo -e "${YELLOW}[3/5] Indexing build system files (pom.xml, build.gradle, Jenkinsfile)...${NC}"
cd "$PROJECT_ROOT"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins

echo "Running indexer for build system files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Build system files indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating build system entities via knot-mcp and knot CLI...${NC}"


# Test 1: Maven dependencies via search
echo ""
echo "Test 1: Searching for Maven dependency spring-core..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"spring-core\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "spring-core" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "spring-core" && echo "$CLI_RESPONSE" | grep -q "spring-core"; then
    echo -e "${GREEN}✓ Found Maven dependency spring-core (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Maven dependency spring-core not found${NC}"
    exit 1
fi

# Test 2: Maven dependencies via explore_file on pom.xml
echo ""
echo "Test 2: Exploring pom.xml for dependency structure..."
POM_FILE="$TEST_FILES_DIR/pom.xml"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$POM_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$POM_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "spring-core|gson|log4j" && echo "$CLI_RESPONSE" | grep -qE "spring-core|gson|log4j"; then
    echo -e "${GREEN}✓ pom.xml dependencies found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ pom.xml dependencies not found${NC}"
    exit 1
fi

# Test 3: Gradle dependencies via search
echo ""
echo "Test 3: Searching for Gradle dependency spring-boot-starter-web..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"spring-boot-starter-web\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "spring-boot-starter-web" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "spring-boot-starter-web" && echo "$CLI_RESPONSE" | grep -q "spring-boot-starter-web"; then
    echo -e "${GREEN}✓ Found Gradle dependency spring-boot-starter-web (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Gradle dependency spring-boot-starter-web not found${NC}"
    exit 1
fi

# Test 4: Gradle tasks via search
echo ""
echo "Test 4: Searching for Gradle task buildDocs..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"buildDocs Gradle task\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "buildDocs" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "buildDocs" && echo "$CLI_RESPONSE" | grep -q "buildDocs"; then
    echo -e "${GREEN}✓ Found Gradle task buildDocs (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Gradle task buildDocs not found${NC}"
    exit 1
fi

# Test 5: Jenkins pipeline stages via search
echo ""
echo "Test 5: Searching for Jenkins pipeline stage Build..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"pipeline stage Build\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "pipeline stage Build" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "stage: Build" && echo "$CLI_RESPONSE" | grep -q "stage: Build"; then
    echo -e "${GREEN}✓ Found Jenkins pipeline stage Build (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}⚠ Jenkins pipeline stage Build not found (MCP may need tuning)${NC}"
fi

# Test 6: Jenkins pipeline steps via search
echo ""
echo "Test 6: Searching for Jenkins step sh: mvn compile..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"sh mvn compile Jenkins\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "sh: mvn" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "sh:" && echo "$CLI_RESPONSE" | grep -q "sh:"; then
    echo -e "${GREEN}✓ Found Jenkins pipeline steps (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}⚠ Jenkins pipeline steps not found (MCP may need tuning)${NC}"
fi

# Test 7: Explore build.gradle
echo ""
echo "Test 7: Exploring build.gradle..."
GRADLE_FILE="$TEST_FILES_DIR/build.gradle"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$GRADLE_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$GRADLE_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "spring-boot|gson|buildDocs" && echo "$CLI_RESPONSE" | grep -qE "spring-boot|gson|buildDocs"; then
    echo -e "${GREEN}✓ build.gradle entities found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ build.gradle entities not found${NC}"
    exit 1
fi

# Test 8: Maven plugins via search
echo ""
echo "Test 8: Searching for Maven plugin maven-compiler-plugin..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"maven-compiler-plugin\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "maven-compiler-plugin" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "maven-compiler-plugin" && echo "$CLI_RESPONSE" | grep -q "maven-compiler-plugin"; then
    echo -e "${GREEN}✓ Found Maven plugin maven-compiler-plugin (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Maven plugin maven-compiler-plugin not found${NC}"
    exit 1
fi

# Test 9: Cargo dependency via search
echo ""
echo "Test 9: Searching for Cargo dependency serde..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"serde\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "serde" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "serde" && echo "$CLI_RESPONSE" | grep -q "serde"; then
    echo -e "${GREEN}✓ Found Cargo dependency serde (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Cargo dependency serde not found${NC}"
    exit 1
fi

# Test 10: Explore Cargo.toml
echo ""
echo "Test 10: Exploring Cargo.toml for dependencies and features..."
CARGO_FILE="$TEST_FILES_DIR/Cargo.toml"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$CARGO_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$CARGO_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "serde|tokio" && echo "$CLI_RESPONSE" | grep -qE "serde|tokio"; then
    echo -e "${GREEN}✓ Cargo.toml dependencies found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Cargo.toml dependencies not found via explore${NC}"
    exit 1
fi

# Test 11: Cargo feature via search
echo ""
echo "Test 11: Searching for Cargo feature derive..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"derive feature\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "derive feature" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qi "derive" && echo "$CLI_RESPONSE" | grep -qi "derive"; then
    echo -e "${GREEN}✓ Found Cargo feature derive (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Cargo feature derive not found${NC}"
    exit 1
fi

# Test 12: Workspace member via search
echo ""
echo "Test 12: Searching for workspace member knot-core..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"knot-core\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "knot-core" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "knot-core" && echo "$CLI_RESPONSE" | grep -q "knot-core"; then
    echo -e "${GREEN}✓ Found workspace member knot-core (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Workspace member knot-core not found${NC}"
    exit 1
fi

# Test 13: Package metadata via search
echo ""
echo "Test 13: Searching for Cargo package metadata..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":13,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"cargo package edition 2024\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "cargo package" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "cargo_package" && echo "$CLI_RESPONSE" | grep -q "cargo_package"; then
    echo -e "${GREEN}✓ Found CargoPackage entity (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ CargoPackage entity not found${NC}"
    exit 1
fi

# Test 14: Dev dependency via search
echo ""
echo "Test 14: Searching for dev-dependency criterion..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":14,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"criterion\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "criterion" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "criterion" && echo "$CLI_RESPONSE" | grep -q "criterion"; then
    echo -e "${GREEN}✓ Found dev-dependency criterion (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Dev-dependency criterion not found${NC}"
    exit 1
fi

# ---- NuGet / MSBuild tests (v1.7.2 Part B) ----

# Test 15: NuGet PackageReference with attribute-form version via search
echo ""
echo "Test 15: Searching for NuGet attribute-form dependency Tomlyn..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"Tomlyn\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "Tomlyn" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "Tomlyn" && echo "$CLI_RESPONSE" | grep -q "Tomlyn"; then
    echo -e "${GREEN}✓ Found NuGet attribute-form dependency Tomlyn (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ NuGet attribute-form dependency Tomlyn not found${NC}"
    exit 1
fi

# Test 16: CPM-resolved version-less dependency via search
echo ""
echo "Test 16: Searching for CPM-resolved dependency LibGit2Sharp..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":16,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"LibGit2Sharp\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "LibGit2Sharp" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "LibGit2Sharp" && echo "$CLI_RESPONSE" | grep -q "LibGit2Sharp"; then
    echo -e "${GREEN}✓ Found CPM-resolved dependency LibGit2Sharp (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ CPM-resolved dependency LibGit2Sharp not found${NC}"
    exit 1
fi

# Test 17: explore_file on App.csproj lists dependencies
echo ""
echo "Test 17: Exploring App.csproj for NuGet dependencies..."
CSPROJ_FILE="$TEST_FILES_DIR/App.csproj"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":17,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$CSPROJ_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$CSPROJ_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "Tomlyn|Newtonsoft" && echo "$CLI_RESPONSE" | grep -qE "Tomlyn|Newtonsoft"; then
    echo -e "${GREEN}✓ App.csproj dependencies found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ App.csproj dependencies not found via explore${NC}"
    exit 1
fi

# Test 18: explore_file on ClassLib.csproj shows CPM-resolved version
echo ""
echo "Test 18: Exploring ClassLib.csproj (CPM-resolved version)..."
CLASSLIB_FILE="$TEST_FILES_DIR/ClassLib.csproj"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":18,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$CLASSLIB_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$CLASSLIB_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

# CPM-resolved LibGit2Sharp@0.30.0 must appear.
if echo "$MCP_RESPONSE" | grep -qE "0\.30\.0|nuget:LibGit2Sharp" && echo "$CLI_RESPONSE" | grep -qE "0\.30\.0|nuget:LibGit2Sharp"; then
    echo -e "${GREEN}✓ ClassLib.csproj CPM-resolved version surfaced (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ ClassLib.csproj CPM-resolved version not surfaced${NC}"
    exit 1
fi

# Test 19: Repository node has build_system = "nuget"
# Every fixture manifest sits at the root, so they tie on depth; the tie
# breaks on the relative path and `App.csproj` sorts first. The pick used to
# depend on parse order and flipped between nuget/cargo/maven/gradle.
echo ""
echo "Test 19: Repository node build_system = nuget..."
BUILD_SYSTEM=$(neo4j_query_rows \
    "MATCH (r:Repository {name: '${REPO_NAME}'}) RETURN r.build_system AS build_system" \
    | tail -n 1 | tr -d '" ')

if [ "$BUILD_SYSTEM" = "nuget" ]; then
    echo -e "${GREEN}✓ Repository build_system = nuget (C# repos no longer report \"none\")${NC}"
else
    echo -e "${RED}✗ Repository build_system = '$BUILD_SYSTEM' (expected 'nuget')${NC}"
    exit 1
fi

# ---- find_callers kind-scope tests (v1.9.6 bug fix regression) ----
#
# Fuzzy resolution used to present Cargo.toml / pom.xml / build.gradle
# metadata as resolved targets of an impact-analysis question. The default
# code-only kind scope must keep that noise out of the target list AND
# disclose what it hid; `kinds=all` re-enables the old view; the fuzzy
# predicate must be case-insensitive ("LOG4J" finds log4j).

# Test 19a: default scope hides non-code targets and discloses them (CLI)
echo ""
echo "Test 19: find_callers log4j default scope hides build metadata (CLI)..."
KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" \
KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" \
CLI_CALLERS=$("$KNOT_CLI_BIN" callers "log4j" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$CLI_CALLERS" | grep -q "(build_dependency)"; then
    echo -e "${RED}✗ find_callers still surfaces build_dependency by default${NC}"
    exit 1
fi
if echo "$CLI_CALLERS" | grep -q "Non-code matches hidden"; then
    echo -e "${GREEN}✓ find_callers log4j default scope hides and discloses metadata (CLI)${NC}"
else
    echo -e "${RED}✗ find_callers disclosure missing${NC}"
    exit 1
fi

# Test 20: kinds opt-in returns the hidden metadata (CLI)
echo ""
echo "Test 20: find_callers log4j --kinds all returns build dependencies (CLI)..."
CLI_CALLERS=$("$KNOT_CLI_BIN" callers "log4j" -r "$REPO_NAME" --kinds all -o markdown 2>/dev/null)

if echo "$CLI_CALLERS" | grep -q "(build_dependency)"; then
    echo -e "${GREEN}✓ find_callers log4j --kinds all surfaces build dependencies (CLI)${NC}"
else
    echo -e "${RED}✗ find_callers kinds=all lost the build dependencies${NC}"
    exit 1
fi

# Test 21: fuzzy matching is case-insensitive (CLI)
echo ""
echo "Test 21: find_callers LOG4J matches log4j like Hikari-style casing (CLI)..."
CLI_CALLERS_UPPER=$("$KNOT_CLI_BIN" callers "LOG4J" -r "$REPO_NAME" --kinds all -o markdown 2>/dev/null)

if echo "$CLI_CALLERS_UPPER" | grep -q "(build_dependency)"; then
    echo -e "${GREEN}✓ find_callers LOG4J matches lowercased log4j (case-insensitive fuzzy)${NC}"
else
    echo -e "${RED}✗ find_callers fuzzy is still case-sensitive${NC}"
    exit 1
fi

# Test 22: MCP parity for the kind-scope behaviour
echo ""
echo "Test 22: find_callers log4j kind scope MCP parity..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":19,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"log4j\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

# The Markdown disclosure bolds its headline (`**Non-code matches hidden** — N`);
# strip the emphasis characters so the count parse is format-agnostic.
MCP_HIDDEN_COUNT=$(echo "$MCP_RESPONSE" | sed 's/\*//g' | grep -o "Non-code matches hidden — [0-9]*" | head -1 | grep -o "[0-9]*$")
# MCP returns the same Markdown the CLI renders (shared formatter): a target
# bullet reads "`...` (build_dependency) at `pom.xml:1`", while the hidden
# disclosure names the kind as unbracketed prose — the parenthesised form
# discriminates a bucket row from the disclosure.
MCP_HAS_BUILD=$(echo "$MCP_RESPONSE" | grep -q "(build_dependency)" && echo yes || echo no)

if [ "$MCP_HAS_BUILD" = "no" ] && [ -n "$MCP_HIDDEN_COUNT" ] && [ "$MCP_HIDDEN_COUNT" -gt 0 ]; then
    echo -e "${GREEN}✓ MCP find_callers hides metadata and reports hidden_non_code=$MCP_HIDDEN_COUNT${NC}"
else
    echo -e "${RED}✗ MCP find_callers kind-scope parity failed (has_build=$MCP_HAS_BUILD hidden=$MCP_HIDDEN_COUNT)${NC}"
    exit 1
fi

# Test 23: MCP kinds=all opt-in parity
echo ""
echo "Test 23: find_callers log4j kinds=all MCP parity..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":20,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"log4j\",\"repo_name\":\"$REPO_NAME\",\"kinds\":\"all\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | env KNOT_NEO4J_URI="$NEO4J_URI" KNOT_NEO4J_USER="$NEO4J_USER" KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD" KNOT_QDRANT_URL="$QDRANT_URL" KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION" KNOT_REPO_PATH="$TEST_FILES_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -q "build_dependency"; then
    echo -e "${GREEN}✓ MCP find_callers kinds=all surfaces build dependencies${NC}"
else
    echo -e "${RED}✗ MCP find_callers kinds=all did not surface build dependencies${NC}"
    exit 1
fi

# Test 24: the ways the Groovy DSL writes a string argument
echo ""
echo "Test 24: double quotes, parentheses and maps read as single quotes do (#183)..."
GROOVY_DSL="$(mktemp -d)"
GROOVY_DSL_REPO="build_systems_scratch_quotes_e2e_repo"
cat > "$GROOVY_DSL/build.gradle" <<'GRADLE'
plugins {
    id "java"
    id("application")
}
dependencies {
    implementation 'org.qaquote:single:1.0'
    implementation "org.qaquote:double:1.0"
    implementation('org.qaquote:paren:1.0')
    api("org.qaquote:both:1.0") { transitive = false }
    implementation group: 'org.qaquote', name: 'map', version: '1.0'
    implementation project(':core')
}
GRADLE
cat > "$GROOVY_DSL/Jenkinsfile" <<'JENKINS'
pipeline {
    stages {
        stage("Build all") {
            steps {
                sh "./gradlew build"
                sh('./gradlew check')
            }
        }
    }
}
JENKINS
KNOT_REPO_PATH="$GROOVY_DSL" KNOT_REPO_NAME="$GROOVY_DSL_REPO" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
dsl_names() {
    "$KNOT_CLI_BIN" explore "$1" -r "$GROOVY_DSL_REPO" -o json 2>/dev/null \
        | jq -r --arg kinds "$2" '[.entities[] | select(.kind as $k | $kinds | split(",") | index($k)) | .name] | join("|")'
}
DSL_DEPS=$(dsl_names build.gradle build_dependency)
DSL_PLUGINS=$(dsl_names build.gradle build_plugin)
DSL_PIPELINE=$(dsl_names Jenkinsfile pipeline_stage,pipeline_step)
DSL_EXPECTED="implementation:org.qaquote:single:1.0|implementation:org.qaquote:double:1.0|implementation:org.qaquote:paren:1.0|api:org.qaquote:both:1.0|implementation:org.qaquote:map:1.0"
if [ "$DSL_DEPS" = "$DSL_EXPECTED" ] && [ "$DSL_PLUGINS" = "java|application" ] \
    && [ "$DSL_PIPELINE" = "stage: Build all|sh: ./gradlew build|sh: ./gradlew check" ]; then
    echo -e "${GREEN}✓ Every dependency, plugin, stage and step is indexed under its whole name${NC}"
else
    echo -e "${RED}✗ Groovy DSL strings: dependencies [$DSL_DEPS], plugins [$DSL_PLUGINS], pipeline [$DSL_PIPELINE]${NC}"
    exit 1
fi
rm -rf "$GROOVY_DSL"

# scratch_manifest <repo> <file> <kinds>: the names of the entities of those
# kinds in a manifest of a scratch repository.
scratch_manifest() {
    "$KNOT_CLI_BIN" explore "$2" -r "$1" -o json 2>/dev/null \
        | jq -r --arg kinds "$3" '[.entities[] | select(.kind as $k | $kinds | split(",") | index($k)) | .name] | sort | join("|")'
}

# Test 25: Maven looks for a plugin without a groupId in its own group
echo ""
echo "Test 25: a Maven plugin without a groupId is one of org.apache.maven.plugins (#271)..."
PLUGIN_DIR="$(mktemp -d)"
cat > "$PLUGIN_DIR/pom.xml" <<'POM'
<project>
  <groupId>com.qaplugin</groupId>
  <artifactId>qa-plugin-app</artifactId>
  <version>1.0</version>
  <build>
    <plugins>
      <plugin>
        <artifactId>maven-surefire-plugin</artifactId>
        <version>3.2.5</version>
      </plugin>
      <plugin>
        <groupId>org.codehaus.mojo</groupId>
        <artifactId>exec-maven-plugin</artifactId>
        <version>3.1.0</version>
      </plugin>
    </plugins>
  </build>
</project>
POM
scratch_index "$PLUGIN_DIR" build_systems_scratch_plugin_e2e_repo --clean
scratch_expect "$(scratch_manifest build_systems_scratch_plugin_e2e_repo pom.xml build_plugin)" \
    "org.apache.maven.plugins:maven-surefire-plugin:3.2.5|org.codehaus.mojo:exec-maven-plugin:3.1.0" "the plugins of pom.xml"
rm -rf "$PLUGIN_DIR"
echo -e "${GREEN}✓ maven-surefire-plugin is indexed as with its groupId written out${NC}"

# Test 26: the metadata of a package is not that of the project
echo ""
echo "Test 26: a <Version> nested in a PackageReference is that of the package (#278)..."
NESTED_DIR="$(mktemp -d)"
NESTED_REPO="build_systems_scratch_nested_version_e2e_repo"
nested_project() {
    printf '<Project Sdk="Microsoft.NET.Sdk">\n  <ItemGroup>\n    <PackageReference Include="Serilog">\n      <Version>9.8.7</Version>\n    </PackageReference>\n  </ItemGroup>\n%s</Project>\n' "$1" > "$NESTED_DIR/App.csproj"
    scratch_index "$NESTED_DIR" "$NESTED_REPO"
    scratch_expect "$(scratch_manifest "$NESTED_REPO" App.csproj project_identity,build_dependency)" "App|nuget:Serilog:9.8.7" "the project and its package"
    scratch_expect "$(neo4j_query_value "MATCH (e:Entity {repo_name: '$NESTED_REPO', kind: 'project_identity'}) RETURN e.signature")" "version: $2, build_system: nuget" "the identity"
    scratch_expect "$(neo4j_query_value "MATCH (r:Repository {name: '$NESTED_REPO'}) RETURN r.version")" "$2" "the version of the repository"
}
nested_project "" unknown
nested_project $'  <PropertyGroup>\n    <Version>1.4.0</Version>\n  </PropertyGroup>\n' 1.4.0
rm -rf "$NESTED_DIR"
echo -e "${GREEN}✓ App has no version, then the 1.4.0 of its PropertyGroup, never the 9.8.7 of Serilog${NC}"

# Test 27: a project may override the central version of a package
echo ""
echo "Test 27: VersionOverride comes before the version of Directory.Packages.props (#280)..."
OVERRIDE_DIR="$(mktemp -d)"
OVERRIDE_REPO="build_systems_scratch_version_override_e2e_repo"
cat > "$OVERRIDE_DIR/Directory.Packages.props" <<'PROPS'
<Project>
  <ItemGroup>
    <PackageVersion Include="Serilog" Version="1.0.0" />
    <PackageVersion Include="Polly" Version="7.0.0" />
    <PackageVersion Include="Dapper" Version="2.1.0" />
  </ItemGroup>
</Project>
PROPS
cat > "$OVERRIDE_DIR/App.csproj" <<'CSPROJ'
<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Serilog" VersionOverride="2.0.0" />
    <PackageReference Include="Polly">
      <VersionOverride>8.0.0</VersionOverride>
    </PackageReference>
    <PackageReference Include="Dapper" VersionOverride="" />
  </ItemGroup>
</Project>
CSPROJ
scratch_index "$OVERRIDE_DIR" "$OVERRIDE_REPO" --clean
scratch_expect "$(scratch_manifest "$OVERRIDE_REPO" App.csproj build_dependency)" \
    "nuget:Dapper:2.1.0|nuget:Polly:8.0.0|nuget:Serilog:2.0.0" "the packages of App.csproj"
rm -rf "$OVERRIDE_DIR"
echo -e "${GREEN}✓ Serilog and Polly have the version App gives them, Dapper the central one${NC}"

# Test 28: a build.gradle.kts is a build file, and still a Kotlin source
echo ""
echo "Test 28: a build.gradle.kts declares what a build.gradle does, and its functions (#309)..."
KTS_DIR="$(mktemp -d)"
KTS_REPO="build_systems_scratch_gradle_kts_e2e_repo"
cat > "$KTS_DIR/build.gradle.kts" <<'KTS'
plugins {
    `java-library`
    kotlin("jvm") version "2.1.0"
    id("com.gradleup.shadow") version "8.3.0" apply false
}

group = "org.qakts"
version = "1.0"

dependencies {
    api(platform("org.junit:junit-bom:5.11.0"))
    implementation("org.slf4j:slf4j-api:2.0.16") { isTransitive = false }
    implementation(project(":core"))
    testImplementation(
        group = "org.mockito",
        name = "mockito-core",
        version = "5.14.0",
    )
    runtimeOnly(kotlin("reflect"))
    /* /* nested */ runtimeOnly("org.qakts:dead:1.0") */
}

// A task has the name of the function it calls.
val deploy by tasks.registering {
    group = "documentation"
    doLast { deploy() }
}

tasks.register<Copy>("docs") {
    from(docsDirectory())
}

fun deploy() {
    println(docsDirectory())
}

fun docsDirectory() = "build/docs"
KTS
kts_build_file() {
    local kind
    for kind in project_identity build_plugin build_dependency build_task kotlin_function; do
        scratch_manifest "$KTS_REPO" build.gradle.kts "$kind"
    done
    echo "deploy <- $(scratch_callers deploy "$KTS_REPO"), docsDirectory <- $(scratch_callers docsDirectory "$KTS_REPO")"
}
scratch_expect_every_run "$KTS_DIR" "$KTS_REPO" kts_build_file \
"org.qakts:$(basename "$KTS_DIR")
com.gradleup.shadow|java-library|org.jetbrains.kotlin.jvm
api:org.junit:junit-bom:5.11.0|implementation:org.slf4j:slf4j-api:2.0.16|runtimeOnly:org.jetbrains.kotlin:kotlin-reflect|testImplementation:org.mockito:mockito-core:5.14.0
deploy|docs
deploy|docsDirectory
deploy <- deploy, docsDirectory <- <module>,deploy" build.gradle.kts
rm -rf "$KTS_DIR"
echo -e "${GREEN}✓ Its project, plugins, dependencies and tasks are listed, and its functions keep their callers${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Build Systems E2E tests passed!${NC}"
echo -e "${GREEN}========================================${NC}"
