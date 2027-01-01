#!/usr/bin/env bash
# E2E Integration Test Script for Configuration File Support in knot (v1.2.6)
#
# This script tests YAML, JSON, .properties, and package.json extraction:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes sample YAML, JSON, .properties, and package.json fixtures
# 3. Queries via MCP and CLI to validate ConfigProperty and BuildDependency extraction
# 4. Cleans up containers and data
#
# Usage: ./tests/run_config_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/config"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_config_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_config_e2e_test"
REPO_NAME="config_e2e_test_repo"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Configuration Files E2E Test${NC}"
echo -e "${BLUE}Phase B — YAML, JSON, .properties, package.json${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?

    # Always tear down containers: every run starts its own.
    if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        cd "$SCRIPT_DIR"
        docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    fi

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Config E2E tests failed!${NC}"
        echo -e "${YELLOW}Test data preserved at $E2E_DATA_DIR for inspection.${NC}"
        echo -e "${YELLOW}Manual cleanup:  sudo rm -rf $E2E_DATA_DIR${NC}"
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Config E2E test environment...${NC}"
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

trap cleanup EXIT INT TERM

# Step 1: Start Docker containers (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers for Config E2E test...${NC}"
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

echo -e "${YELLOW}[3/5] Phase A — Indexing WITHOUT --include-config-files (skip mode)...${NC}"
cd "$PROJECT_ROOT"

# Ensure tsconfig.json is NOT present (otherwise it would be indexed as build-system)
rm -f "$TEST_FILES_DIR/tsconfig.json"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins

echo "Running indexer WITHOUT --include-config-files (config files should be skipped)..."
INDEXER_FLAGS=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Phase A indexing complete (config files skipped by default)${NC}"

echo -e "${YELLOW}[3b/5] Validating skip-mode — config files NOT indexed, build-system files ARE...${NC}"


# Test A1: Search for YAML config property — should NOT be found
echo ""
echo "Test A1: Searching for YAML property 'datasource url' (should NOT be found)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":101,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"datasource url\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "datasource url" -r "$REPO_NAME" -m 10 2>/dev/null || true)

# YAML entities should NOT appear since --include-config-files was not passed
if echo "$MCP_RESPONSE" | grep -qE "datasource|spring\.datasource" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: YAML config property was indexed (should have been skipped)${NC}"
    echo "MCP: $MCP_RESPONSE"
    exit 1
fi
if echo "$CLI_RESPONSE" | grep -qE "application\.yml" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: YAML config file appears in CLI results (should have been skipped)${NC}"
    exit 1
fi
echo -e "${GREEN}✓ YAML config properties correctly skipped${NC}"

# Test A2: Search for .properties entry — should NOT be found
echo ""
echo "Test A2: Searching for properties 'app.name' (should NOT be found)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":102,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"app.name MyApplication\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -qi "MyApplication" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: .properties config was indexed (should have been skipped)${NC}"
    exit 1
fi
echo -e "${GREEN}✓ .properties config correctly skipped${NC}"

# Test A3: Search for generic JSON config — should NOT be found
echo ""
echo "Test A3: Searching for generic JSON 'compilerOptions' (should NOT be found)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":103,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"compilerOptions\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "compilerOptions" -r "$REPO_NAME" -m 10 2>/dev/null || true)

if echo "$MCP_RESPONSE" | grep -qi "compilerOptions" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: generic JSON config was indexed (should have been skipped)${NC}"
    exit 1
fi
if echo "$CLI_RESPONSE" | grep -qi "compilerOptions" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: generic JSON config in CLI results${NC}"
    exit 1
fi
echo -e "${GREEN}✓ Generic JSON config correctly skipped${NC}"

# Test A4: Search for package.json dependency — MUST be found (build-system, always indexed)
echo ""
echo "Test A4: Searching for npm dependency 'express' (MUST be found — build-system)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":104,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"express dependency\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "express" -r "$REPO_NAME" -m 10 2>/dev/null || true)

if echo "$MCP_RESPONSE" | grep -qi "express" 2>/dev/null; then
    echo -e "${GREEN}✓ package.json dependency found (build-system files always indexed)${NC}"
else
    echo -e "${RED}✗ package.json dependency NOT found (build-system files should always be indexed)${NC}"
    exit 1
fi

# Test A5: Explore package.json — should show entities
echo ""
echo "Test A5: Exploring package.json (should show entities)..."
PKG_FILE="$TEST_FILES_DIR/package.json"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":105,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$PKG_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$PKG_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null || true)

if echo "$MCP_RESPONSE" | grep -qE "express|jest" 2>/dev/null && echo "$CLI_RESPONSE" | grep -qE "express|jest|configuration" 2>/dev/null; then
    echo -e "${GREEN}✓ package.json entities found via explore (build-system always indexed)${NC}"
else
    echo -e "${RED}✗ package.json entities not found${NC}"
    exit 1
fi

# Test A6: Explore application.yml — should return empty or not be listed
echo ""
echo "Test A6: Exploring application.yml (should NOT show config entities)..."
YML_FILE="$TEST_FILES_DIR/application.yml"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":106,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$YML_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

if echo "$MCP_RESPONSE" | grep -qE "port|datasource|config_property" 2>/dev/null; then
    echo -e "${RED}✗ UNEXPECTED: YAML config entities found (should have been skipped)${NC}"
    exit 1
fi
echo -e "${GREEN}✓ YAML config entities correctly skipped in explore${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}Phase A passed — config files skipped by default${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""

# Now re-index with --include-config-files for the full suite
echo -e "${YELLOW}[3c/5] Phase B — Re-indexing WITH --include-config-files...${NC}"

# Add tsconfig.json to test build-system recognition
cp "$TEST_FILES_DIR/config.json" "$TEST_FILES_DIR/tsconfig.json"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"

echo "Running indexer WITH --include-config-files..."
INDEXER_FLAGS=("--include-config-files" "--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Config files indexed${NC}"

echo -e "${YELLOW}[4/5] Validating config entities via knot-mcp and knot CLI...${NC}"


# Test 1: Search for YAML property
echo ""
echo "Test 1: Searching for YAML property datasource url..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"datasource url\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "datasource url" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "datasource|url" && echo "$CLI_RESPONSE" | grep -qE "datasource|url"; then
    echo -e "${GREEN}✓ Found YAML config property (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ YAML config property not found${NC}"
    exit 1
fi

# Test 2: Explore application.yml
echo ""
echo "Test 2: Exploring application.yml..."
YML_FILE="$TEST_FILES_DIR/application.yml"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$YML_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$YML_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "port|datasource|config_property" && echo "$CLI_RESPONSE" | grep -qE "Configuration Properties|config_property"; then
    echo -e "${GREEN}✓ application.yml config properties found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ application.yml config properties not found${NC}"
    exit 1
fi

# Test 3: Search for JSON config property (tsconfig)
echo ""
echo "Test 3: Searching for JSON config compilerOptions..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"compilerOptions target\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "compilerOptions" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qi "compilerOptions" && echo "$CLI_RESPONSE" | grep -qi "target"; then
    echo -e "${GREEN}✓ Found JSON config property compilerOptions (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ JSON config property compilerOptions not found${NC}"
    exit 1
fi

# Test 4: Search for npm dependency in package.json
echo ""
echo "Test 4: Searching for npm dependency express..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"express dependency\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "express" -r "$REPO_NAME" -m 10 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qi "express" && echo "$CLI_RESPONSE" | grep -qi "express"; then
    echo -e "${GREEN}✓ Found npm dependency express (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ npm dependency express not found${NC}"
    exit 1
fi

# Test 5: Explore app.properties
echo ""
echo "Test 5: Exploring app.properties..."
PROPS_FILE="$TEST_FILES_DIR/app.properties"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$PROPS_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$PROPS_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "datasource|config_property" && echo "$CLI_RESPONSE" | grep -qE "Configuration Properties|config_property"; then
    echo -e "${GREEN}✓ app.properties config properties found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ app.properties config properties not found${NC}"
    exit 1
fi

# Test 6: Explore package.json — dependencies + scripts
echo ""
echo "Test 6: Exploring package.json for dependencies and scripts..."
PKG_FILE="$TEST_FILES_DIR/package.json"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$PKG_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$PKG_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qE "express|jest" && echo "$CLI_RESPONSE" | grep -qE "express|jest|configuration"; then
    echo -e "${GREEN}✓ package.json dependencies and scripts found via explore (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ package.json entities not found${NC}"
    exit 1
fi

# Test 7: YAML integer keys keep their text in the FQN, and a .properties
# key ends at its first separator, ':' before a later '=' (issue #167).
echo ""
echo "Test 7: YAML integer keys and .properties separators (#167)..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_keys_e2e_repo"
printf 'codes:\n  200:\n    description: qa-ok-listing\n  404:\n    description: qa-missing-listing\n' > "$CFG_SCRATCH/responses.yaml"
printf 'spring.datasource.url: jdbc:mysql://db:3306/shop?useSSL=false\n' > "$CFG_SCRATCH/app.properties"
scratch_index "$CFG_SCRATCH" "$CFG_SCRATCH_REPO" --clean --include-config-files
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO', kind: 'config_property'}) WITH e.fqn + ' = ' + e.signature AS x RETURN x ORDER BY x")" \
    "$CFG_SCRATCH_REPO:app.properties:spring.datasource.url = jdbc:mysql://db:3306/shop?useSSL=false,$CFG_SCRATCH_REPO:responses.yaml:codes.200.description = qa-ok-listing,$CFG_SCRATCH_REPO:responses.yaml:codes.404.description = qa-missing-listing" \
    "config properties"
rm -rf "$CFG_SCRATCH"
echo -e "${GREEN}✓ codes.200/codes.404 keep their keys; spring.datasource.url keeps its whole URL${NC}"

# Test 8: a .properties line continues only on an odd number of trailing
# backslashes, and a comment line never does (issue #170).
echo ""
echo "Test 8: .properties escaped trailing backslashes and comments (#170)..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_backslash_e2e_repo"
printf 'win.path=C:\\\\dir\\\\\nafter.path=kept\n# trailing \\\nnext.key=1\n' > "$CFG_SCRATCH/app.properties"
printf 'def main():\n    return 1\n' > "$CFG_SCRATCH/main.py"
scratch_index "$CFG_SCRATCH" "$CFG_SCRATCH_REPO" --clean --include-config-files
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO', kind: 'config_property'}) WITH e.name + ' = ' + e.signature AS x RETURN x ORDER BY x")" \
    'key = 1,path = C:\\dir\\,path = kept' \
    ".properties after an escaped backslash"
rm -rf "$CFG_SCRATCH"
echo -e "${GREEN}✓ after.path and next.key are their own properties${NC}"

# Test 9: a YAML key that is a number or a boolean has the text it has in the
# file, not that of its value, and two texts of one value are two keys, not an
# error that hides the whole file (issue #233).
echo ""
echo "Test 9: YAML keys keep their written text (#233)..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_key_text_e2e_repo"
printf 'registers:\n  0x1F: hexadecimal\nupper:\n  True: capitalized\nversions:\n  1.10: [{0x0A: nested}]\nplain:\n  200: 0x20\n' > "$CFG_SCRATCH/codes.yml"
printf 'versions:\n  1.1: old\n  1.10: new\nname: app\n' > "$CFG_SCRATCH/twins.yml"
scratch_index "$CFG_SCRATCH" "$CFG_SCRATCH_REPO" --clean --include-config-files
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO', kind: 'config_property'}) WITH replace(e.fqn, '$CFG_SCRATCH_REPO:', '') + ' = ' + e.signature AS x RETURN x ORDER BY x")" \
    "codes.yml:plain.200 = 32,codes.yml:registers.0x1F = hexadecimal,codes.yml:upper.True = capitalized,codes.yml:versions.1.10[0].0x0A = nested,twins.yml:name = app,twins.yml:versions.1.1 = old,twins.yml:versions.1.10 = new" \
    "config properties"
rm -rf "$CFG_SCRATCH"
echo -e "${GREEN}✓ registers.0x1F, upper.True and versions.1.10 are named as written${NC}"

# A value is cut after 200 characters. The cut fell inside a character of
# several bytes, and the run ended with exit code 0 and an empty index.
echo ""
echo "Test 10: a long value with an accent where it is cut..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_long_value_e2e_repo"
CFG_LONG="$(printf 'a%.0s' $(seq 196))é$(printf 'b%.0s' $(seq 10))"
printf 'package qa;\n\npublic class App {\n    void run() {}\n}\n' > "$CFG_SCRATCH/App.java"
printf 'greeting=%s\n' "$CFG_LONG" > "$CFG_SCRATCH/messages.properties"
printf 'greeting: "%s"\n' "$CFG_LONG" > "$CFG_SCRATCH/messages.yml"
printf '{"greeting": "%s"}\n' "$CFG_LONG" > "$CFG_SCRATCH/messages.json"
scratch_index "$CFG_SCRATCH" "$CFG_SCRATCH_REPO" --clean --include-config-files
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO'}) WITH e.file_path + ' ' + e.name + CASE WHEN e.signature ENDS WITH 'é...' THEN ' cut' ELSE '' END AS x RETURN x ORDER BY x")" \
    "App.java App,App.java run,messages.json greeting cut,messages.properties greeting cut,messages.yml greeting cut" \
    "entities of the repository"
rm -rf "$CFG_SCRATCH"
echo -e "${GREEN}✓ The long values are cut between two characters and every file is indexed${NC}"

# The name was what follows the last dot of the FQN (issue #243).
echo ""
echo "Test 11: a key holding a dot is named as a whole (#243)..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_dotted_key_e2e_repo"
printf 'versions:\n  1.10: x\nlabels:\n  app.kubernetes.io/name: web\n' > "$CFG_SCRATCH/app.yml"
printf '{"scopes": {"@qa/db.v2": "y"}}\n' > "$CFG_SCRATCH/app.json"
scratch_index "$CFG_SCRATCH" "$CFG_SCRATCH_REPO" --clean --include-config-files
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO', kind: 'config_property'}) RETURN e.name AS x ORDER BY x")" \
    "1.10,@qa/db.v2,app.kubernetes.io/name" \
    "names of the keys"
rm -rf "$CFG_SCRATCH"
echo -e "${GREEN}✓ 1.10 and app.kubernetes.io/name are names${NC}"

# TypeScript accepts both in this file, and `tsc --init` writes comments.
echo ""
echo "Test 12: a tsconfig.json with comments and trailing commas, without --include-config-files (#315)..."
CFG_SCRATCH="$(mktemp -d)"
CFG_SCRATCH_REPO="config_scratch_tsconfig_e2e_repo"
mkdir "$CFG_SCRATCH"/{plain,comment,trailing,both,broken,empty}
printf '{\n  "compilerOptions": {\n    "target": "es2022"\n  }\n}\n' > "$CFG_SCRATCH/plain/tsconfig.json"
printf '{\n  // Options\n  "compilerOptions": {\n    "target": "es2022"\n  }\n}\n' > "$CFG_SCRATCH/comment/tsconfig.json"
printf '{\n  "compilerOptions": {\n    "target": "es2022",\n  }\n}\n' > "$CFG_SCRATCH/trailing/tsconfig.json"
cat > "$CFG_SCRATCH/both/tsconfig.json" <<'JSON'
{
  /* Visit https://aka.ms/tsconfig */
  "compilerOptions": {
    // "incremental": true,
    "baseUrl": "https://qa.test/a,]", /* no comment in it */
    "paths": { "@/*": ["./src/*", /* and */ ], },
  }, // the end
}
JSON
printf '{\n  "compilerOptions": {\n    "target" "es2022"\n  }\n}\n' > "$CFG_SCRATCH/broken/tsconfig.json"
: > "$CFG_SCRATCH/empty/tsconfig.json"
KNOT_REPO_PATH="$CFG_SCRATCH" KNOT_REPO_NAME="$CFG_SCRATCH_REPO" "$KNOT_INDEXER_BIN" --clean > "$CFG_SCRATCH.log" 2>&1 \
    || scratch_fail "indexer failed on $CFG_SCRATCH_REPO"
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$CFG_SCRATCH_REPO'}) WITH replace(e.fqn, '$CFG_SCRATCH_REPO:', '') + ' = ' + e.signature AS x RETURN x ORDER BY x")" \
    "both/tsconfig.json:compilerOptions.baseUrl = https://qa.test/a,],both/tsconfig.json:compilerOptions.paths.@/*[0] = ./src/*,comment/tsconfig.json:compilerOptions.target = es2022,plain/tsconfig.json:compilerOptions.target = es2022,trailing/tsconfig.json:compilerOptions.target = es2022" \
    "settings of each tsconfig.json"
scratch_expect "$(sed -n 's/.*WARN \(.*tsconfig.json.*\)/\1/p' "$CFG_SCRATCH.log")" \
    "Skipping broken/tsconfig.json: expected \`:\` at line 3 column 14" "warnings on a tsconfig.json"
rm -rf "$CFG_SCRATCH" "$CFG_SCRATCH.log"
echo -e "${GREEN}✓ They are read as TypeScript reads them, and the broken one is named in a warning${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Config Files E2E tests passed!${NC}"
echo -e "${GREEN}========================================${NC}"
