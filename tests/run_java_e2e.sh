#!/usr/bin/env bash
# E2E Integration Test Script for Java Support in knot
#
# This script tests Java-specific features:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes Java test file (test_java.java)
# 3. Queries via MCP to validate Java entity extraction
# 4. Tests class, interface, annotation, FQN resolution, and inheritance
# 5. Cleans up containers and data
#
# Usage: ./tests/run_java_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/java"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_java_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_java_e2e_test"
REPO_NAME="java_e2e_test_repo"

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
echo -e "${BLUE}knot Java E2E Integration Test${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Java E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Java E2E test environment...${NC}"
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
    echo -e "${YELLOW}[1/5] Starting Docker containers for Java E2E test...${NC}"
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

# Step 3: Index Java test file
echo -e "${YELLOW}[3/5] Indexing Java test file (test_java.java)...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

echo "Running indexer for Java files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Java file indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating Java entities via knot-mcp and knot CLI...${NC}"


# Test 1: Search for UserService in Java
echo ""
echo "Test 1: Searching for UserService in Java files..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"UserService\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "UserService" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "UserService"; then
    echo -e "${GREEN}✓ MCP: Found UserService in search results${NC}"
else
    echo -e "${RED}✗ MCP: UserService not found${NC}"
    exit 1
fi

if echo "$CLI_RESPONSE" | grep -q "UserService"; then
    echo -e "${GREEN}✓ CLI: Found UserService in search results${NC}"
else
    echo -e "${RED}✗ CLI: UserService not found${NC}"
    exit 1
fi

# Test 2: Java package FQN resolution
echo ""
echo "Test 2: Verifying Java FQN includes package name..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"UserService\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "com.example.knot.test.UserService"; then
    echo -e "${GREEN}✓ FQN includes package prefix com.example.knot.test${NC}"
else
    echo -e "${RED}✗ FQN missing package prefix${NC}"
    exit 1
fi

# Test 3: Java field_access and FQN resolution for method calls
echo ""
echo "Test 3: Searching for callers of ChatMemory.add..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"ChatMemory.add\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "ChatMemory.add" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "before" || echo "$CLI_RESPONSE" | grep -q "before"; then
    echo -e "${GREEN}✓ Found ChatMemoryAdvisor.before calling ChatMemory.add${NC}"
else
    echo -e "${RED}✗ ChatMemoryAdvisor.before calling ChatMemory.add not found${NC}"
    exit 1
fi

# Test 4: Java method signature search with parameter types
echo ""
echo "Test 4: Searching for Java method by full signature registerUser(String..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"registerUser(String\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "registerUser(String" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "createUser" || echo "$CLI_RESPONSE" | grep -q "createUser"; then
    echo -e "${GREEN}✓ Found callers of registerUser by signature${NC}"
else
    echo -e "${RED}✗ Signature-based search for registerUser failed${NC}"
    exit 1
fi

# Test 5: Java inheritance — IMPLEMENTS edge (LoggingHandler → MessageHandler)
echo ""
echo "Test 5: Verifying Java IMPLEMENTS edge for LoggingHandler → MessageHandler..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"MessageHandler\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "MessageHandler" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "LoggingHandler" || echo "$CLI_RESPONSE" | grep -q "LoggingHandler"; then
    echo -e "${GREEN}✓ Found IMPLEMENTS edge LoggingHandler → MessageHandler${NC}"
else
    echo -e "${RED}✗ Missing IMPLEMENTS edge LoggingHandler → MessageHandler${NC}"
    exit 1
fi

# Test 6: Java inheritance — IMPLEMENTS edge (UserRepository → Repository)
echo ""
echo "Test 6: Verifying Java IMPLEMENTS edge for UserRepository → Repository..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Repository\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "Repository" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "UserRepository" || echo "$CLI_RESPONSE" | grep -q "UserRepository"; then
    echo -e "${GREEN}✓ Found IMPLEMENTS edge UserRepository → Repository${NC}"
else
    echo -e "${RED}✗ Missing IMPLEMENTS edge UserRepository → Repository${NC}"
    exit 1
fi

# Test 7: Java inheritance — EXTENDS edge (AdminUser → User)
echo ""
echo "Test 7: Verifying Java EXTENDS edge for AdminUser → User..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"User\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "User" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "AdminUser" || echo "$CLI_RESPONSE" | grep -q "AdminUser"; then
    echo -e "${GREEN}✓ Found EXTENDS edge AdminUser → User${NC}"
else
    echo -e "${RED}✗ Missing EXTENDS edge AdminUser → User${NC}"
    exit 1
fi

# Test 8: Java interface extending interface (AuditableRepository → Repository)
echo ""
echo "Test 8: Verifying Java interface EXTENDS edge AuditableRepository → Repository..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Repository\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "Repository" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "AuditableRepository" || echo "$CLI_RESPONSE" | grep -q "AuditableRepository"; then
    echo -e "${GREEN}✓ Found EXTENDS edge AuditableRepository → Repository${NC}"
else
    echo -e "${RED}✗ Missing EXTENDS edge AuditableRepository → Repository${NC}"
    exit 1
fi

# Test 9: Java anonymous class implements interface (handle invocation)
echo ""
echo "Test 9: Verifying anonymous class implementing interface (EventBroadcaster calls handle on MessageHandler)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"handle\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "handle" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "sendMessage" || echo "$CLI_RESPONSE" | grep -q "sendMessage"; then
    echo -e "${GREEN}✓ Found caller sendMessage invoking handle on anonymous MessageHandler${NC}"
else
    echo -e "${RED}✗ Anonymous class handle() invocation not tracked${NC}"
    exit 1
fi

# Test 10: Java search_hybrid_context finds MessageHandler interface
echo ""
echo "Test 10: Verifying MessageHandler interface is searchable..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"MessageHandler\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
if echo "$MCP_RESPONSE" | grep -q "MessageHandler"; then
    echo -e "${GREEN}✓ MessageHandler interface found in search results${NC}"
else
    echo -e "${RED}✗ MessageHandler interface not found in search${NC}"
    exit 1
fi

# Test 11: Kind-aware ranking — the login method definition outranks the
# class, the helper and the markdown doc for a natural-language query.
echo ""
echo "Test 11: Recall — paraphrase of a doc-less definition reaches the top slots..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"authenticate user with email and password\",\"max_results\":8,\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "authenticate user with email and password" -r "$REPO_NAME" -m 8 -o markdown 2>/dev/null)

# The `login` method definition must appear within the leading result
# slots (recall contract). Naming `login` verbatim keeps it at #1.
MCP_HEADERS=$(echo "$MCP_RESPONSE" | grep -o '## `[^`]*`' | head -5)
CLI_HEADERS=$(echo "$CLI_RESPONSE" | grep -o '## `[^`]*`' | head -5)

if echo "$MCP_HEADERS" | grep -q '`login`'; then
    echo -e "${GREEN}✓ MCP: login method definition reaches the top slots${NC}"
else
    echo -e "${RED}✗ MCP: expected login within top-5, got: $MCP_HEADERS${NC}"
    echo "Response was: $MCP_RESPONSE"
    exit 1
fi

if echo "$CLI_HEADERS" | grep -q '`login`'; then
    echo -e "${GREEN}✓ CLI: login method definition reaches the top slots${NC}"
else
    echo -e "${RED}✗ CLI: expected login within top-5, got: $CLI_HEADERS${NC}"
    exit 1
fi

# Tests 12-17: calls through interface-typed fields (issue #28).
# Fixture: testing_files/java/interface_fields/. Every caller name is unique
# in the repository, so its presence in the find_callers output of the
# interface method proves the CALLS edge was created against the interface.
assert_interface_field_caller() {
    local id=$1
    local entity=$2
    local caller=$3
    local description=$4

    echo ""
    echo "Test $id: $description ($caller → $entity)..."
    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$entity\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_response
    local cli_response
    mcp_response=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
    cli_response=$("$KNOT_CLI_BIN" callers "$entity" 2>/dev/null)

    if echo "$mcp_response" | grep -q "\*\*\`$caller\`\*\*"; then
        echo -e "${GREEN}✓ MCP: $caller listed as caller of $entity${NC}"
    else
        echo -e "${RED}✗ MCP: $caller missing from callers of $entity${NC}"
        echo "Response was: $mcp_response"
        exit 1
    fi

    if echo "$cli_response" | grep "Calls" | grep -q "$caller"; then
        echo -e "${GREEN}✓ CLI: $caller listed as caller of $entity${NC}"
    else
        echo -e "${RED}✗ CLI: $caller missing from callers of $entity${NC}"
        echo "Response was: $cli_response"
        exit 1
    fi
}

assert_interface_field_caller 12 "CatalogProvider.fetchItems" "buildWithMatchingField" \
    "Interface-typed field named after its type"
assert_interface_field_caller 13 "PreferenceService.store" "storeViaMatchingField" \
    "this.-qualified interface-typed field named after its type, default overload"
assert_interface_field_caller 14 "CatalogProvider.fetchItems" "buildWithRenamedField" \
    "Interface-typed field whose name differs from its type"
assert_interface_field_caller 15 "CatalogProvider.fetchItems" "buildWithThisRenamedField" \
    "this.-qualified interface-typed field whose name differs from its type"
assert_interface_field_caller 16 "CatalogProvider.fetchGroups" "scheduleGroupsViaMethodRef" \
    "Method reference on an interface-typed field"
assert_interface_field_caller 17 "PreferenceService.store" "storeViaRenamedField" \
    "Default overload called through a renamed interface-typed field"

# Test 18: Concrete implementation must NOT receive interface calls as direct Calls edges
echo ""
echo "Test 18: Verifying concrete implementation does not receive interface calls as direct Calls edges..."
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "HttpCatalogProvider.fetchItems" 2>/dev/null)
if echo "$CLI_RESPONSE" | grep "Calls" | grep -q "buildWithRenamedField"; then
    echo -e "${RED}✗ CLI: HttpCatalogProvider.fetchItems erroneously listed interface caller buildWithRenamedField under Calls${NC}"
    echo "Response was: $CLI_RESPONSE"
    exit 1
else
    echo -e "${GREEN}✓ CLI: HttpCatalogProvider.fetchItems does not claim interface caller under Calls${NC}"
fi

# Tests 19-27: interface dispatch on annotated Spring-style types (issue #29).
# Fixture: testing_files/java/interface_dispatch/. `DefaultLookupGateway`
# shares its package with `LookupGateway` and contains its name, so a loose
# substring match on `LookupGateway.listOptions` also hits the implementation.
assert_not_direct_caller() {
    local id=$1
    local entity=$2
    local caller=$3
    local description=$4

    echo ""
    echo "Test $id: $description ($caller must not call $entity directly)..."
    local cli_response
    cli_response=$("$KNOT_CLI_BIN" callers "$entity" 2>/dev/null)
    if echo "$cli_response" | grep "Calls " | grep -q "$caller"; then
        echo -e "${RED}✗ CLI: $entity erroneously lists $caller under Calls${NC}"
        echo "Response was: $cli_response"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: $entity does not list $caller under Calls${NC}"
}

assert_override_relationship() {
    local id=$1
    local entity=$2
    local label=$3
    local related=$4
    local description=$5

    echo ""
    echo "Test $id: $description ($entity $label $related)..."
    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$entity\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_response
    local cli_response
    mcp_response=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
    cli_response=$("$KNOT_CLI_BIN" callers "$entity" 2>/dev/null)

    if echo "$cli_response" | grep "$label" | grep -q "$related"; then
        echo -e "${GREEN}✓ CLI: $entity $label $related${NC}"
    else
        echo -e "${RED}✗ CLI: missing '$label' row for $related on $entity${NC}"
        echo "Response was: $cli_response"
        exit 1
    fi

    if echo "$mcp_response" | grep -q "$label" && echo "$mcp_response" | grep -q "$related"; then
        echo -e "${GREEN}✓ MCP: $entity $label $related${NC}"
    else
        echo -e "${RED}✗ MCP: missing '$label' entry for $related on $entity${NC}"
        echo "Response was: $mcp_response"
        exit 1
    fi
}

assert_type_fqn() {
    local id=$1
    local type_name=$2
    local expected_fqn=$3

    echo ""
    echo "Test $id: Annotated type $type_name keeps the FQN $expected_fqn..."
    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"$type_name\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_response
    mcp_response=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)

    if echo "$mcp_response" | grep -q "$expected_fqn.$type_name\b"; then
        echo -e "${RED}✗ MCP: $type_name FQN is doubled ($expected_fqn.$type_name)${NC}"
        echo "Response was: $mcp_response"
        exit 1
    fi
    if echo "$mcp_response" | grep -q "\*\*FQN:\*\* \`$expected_fqn\`"; then
        echo -e "${GREEN}✓ MCP: $type_name FQN is $expected_fqn${NC}"
    else
        echo -e "${RED}✗ MCP: FQN $expected_fqn not found for $type_name${NC}"
        echo "Response was: $mcp_response"
        exit 1
    fi
}

assert_type_fqn 19 "DefaultLookupGateway" "com.example.knot.idispatch.service.DefaultLookupGateway"
assert_type_fqn 20 "OrderLedger" "com.example.knot.idispatch.ledger.OrderLedger"
assert_interface_field_caller 21 "LookupGateway.listOptions" "optionsViaThisField" \
    "this.-qualified field on an annotated controller"
assert_interface_field_caller 22 "LookupGateway.listOptions" "optionsViaInheritedField" \
    "Field inherited from a superclass declared in another file"
assert_not_direct_caller 23 "DefaultLookupGateway.listOptions" "optionsViaInheritedField" \
    "Implementation whose name contains the interface name"
assert_interface_field_caller 24 "OrderLedger.appendEntry" "recordLedgerEntry" \
    "Annotated repository interface called through a field"
assert_override_relationship 25 "DefaultLookupGateway.listOptions" "Overrides" "listOptions" \
    "@Service implementation overrides the interface method"
assert_override_relationship 26 "LookupGateway.listOptions" "Overridden by" "listOptions" \
    "Annotated interface method is overridden by its implementation"
assert_override_relationship 27 "OrderLedger.appendEntry" "Overridden by" "appendEntry" \
    "@Repository interface method is overridden by its implementation"

# Tests 28-31: calls that reach the queried method only through dynamic
# dispatch are listed as "Dispatched calls", naming the method they are
# statically bound to; sibling implementations never leak.
assert_dispatched_caller() {
    local id=$1
    local entity=$2
    local caller=$3
    local bound=$4
    local description=$5

    echo ""
    echo "Test $id: $description ($caller reaches $entity via $bound)..."
    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$entity\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_response
    local cli_response
    mcp_response=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
    cli_response=$("$KNOT_CLI_BIN" callers "$entity" 2>/dev/null)

    if echo "$cli_response" | grep "Dispatched call" | grep "\.$bound " | grep -q "$caller"; then
        echo -e "${GREEN}✓ CLI: $caller listed as dispatched caller of $entity (bound to $bound)${NC}"
    else
        echo -e "${RED}✗ CLI: $caller missing from dispatched callers of $entity${NC}"
        echo "Response was: $cli_response"
        exit 1
    fi

    if echo "$mcp_response" | grep -q "Dispatched calls" \
        && echo "$mcp_response" | grep -q "### Target: \`[^\`]*\.$bound\`" \
        && echo "$mcp_response" | grep -q "\*\*\`$caller\`\*\*"; then
        echo -e "${GREEN}✓ MCP: $caller listed as dispatched caller of $entity (bound to $bound)${NC}"
    else
        echo -e "${RED}✗ MCP: $caller missing from dispatched callers of $entity${NC}"
        echo "Response was: $mcp_response"
        exit 1
    fi
}

assert_dispatched_caller 28 "DefaultLookupGateway.listOptions" "optionsViaThisField" \
    "LookupGateway.listOptions" "Implementation reached through its interface"
assert_dispatched_caller 29 "DefaultLookupGateway.listOptions" "optionsViaInheritedField" \
    "LookupGateway.listOptions" "Implementation reached through an inherited interface field"
assert_dispatched_caller 30 "LookupGateway.listOptions" "optionsViaConcreteType" \
    "DefaultLookupGateway.listOptions" "Interface method reached through a concrete-typed call"

echo ""
echo "Test 31: Sibling implementations never leak into dispatched calls..."
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "DefaultLookupGateway.listOptions" 2>/dev/null)
if echo "$CLI_RESPONSE" | grep -q "optionsViaCachedGateway"; then
    echo -e "${RED}✗ CLI: DefaultLookupGateway.listOptions lists optionsViaCachedGateway (bound to a sibling)${NC}"
    echo "Response was: $CLI_RESPONSE"
    exit 1
fi
echo -e "${GREEN}✓ CLI: sibling CachedLookupGateway callers are excluded${NC}"

# Tests 32-37: overload-aware OVERRIDES (issue #30).
# Fixture: testing_files/java/overload_overrides/. Overloads share their FQN,
# so the exact edge set is compared by declaration line: the CLI JSON rows as
# `<queried line>><related file>:<related line>`, the MCP section as the
# `<related file>:<related line>` of each bullet.
assert_override_set() {
    local id=$1
    local entity=$2
    local bucket=$3
    local heading=$4
    local expected=$5
    local description=$6

    echo ""
    echo "Test $id: $description ($entity $heading exactly $expected)..."
    local cli_actual
    cli_actual=$("$KNOT_CLI_BIN" callers "$entity" -o json 2>/dev/null \
        | jq -r ".${bucket}[] | \"\(.target_start_line)>\(.file_path | split(\"/\") | last):\(.start_line)\"" \
        | LC_ALL=C sort -u | paste -sd, -)
    if [ "$cli_actual" = "$expected" ]; then
        echo -e "${GREEN}✓ CLI: $entity $heading $cli_actual${NC}"
    else
        echo -e "${RED}✗ CLI: $entity $heading expected '$expected', got '$cli_actual'${NC}"
        exit 1
    fi

    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$entity\",\"repo_name\":\"$REPO_NAME\"}}}"
    local mcp_expected
    local mcp_actual
    mcp_expected=$(echo "$expected" | tr ',' '\n' | sed 's/^[0-9]*>//' | LC_ALL=C sort -u | paste -sd, -)
    mcp_actual=$(echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk -v h="## $heading" 'index($0, h) == 1 { on = 1; next } /^## / { on = 0 } on && /^- \*\*/' \
        | grep -o '[A-Za-z]*\.java:[0-9]*' | LC_ALL=C sort -u | paste -sd, -)
    if [ "$mcp_actual" = "$mcp_expected" ]; then
        echo -e "${GREEN}✓ MCP: $entity $heading $mcp_actual${NC}"
    else
        echo -e "${RED}✗ MCP: $entity $heading expected '$mcp_expected', got '$mcp_actual'${NC}"
        exit 1
    fi
}

assert_override_set 32 "DefaultSettingsService.applySettings" "overrides" "Overrides" \
    "10>SettingsService.java:14" \
    "Implementation overrides only the overload with matching arity"
assert_override_set 33 "SettingsService.applySettings" "overridden_by" "Overridden by" \
    "10>BaseSettingsService.java:13,14>DefaultSettingsService.java:10,14>TieredSettingsService.java:8" \
    "Each overload is overridden only by implementations with its arity"
assert_override_set 34 "TieredSettingsService.applySettings" "overrides" "Overrides" \
    "8>SettingsService.java:14" \
    "Walks past a supertype declaring only a different-arity overload"
assert_override_set 35 "PlainValueRenderer.renderValue" "overrides" "Overrides" \
    "7>ValueRenderer.java:8" \
    "Same-arity overloads are told apart by parameter type"
assert_override_set 36 "SettingEntryStore.storeEntry" "overrides" "Overrides" \
    "13>EntryStore.java:13,9>EntryStore.java:11" \
    "Type variables match concrete arguments, the most specific overload wins"

echo ""
echo "Test 37: Dispatched calls never cross into a different-arity overload..."
LEAKED=$("$KNOT_CLI_BIN" callers "DefaultSettingsService.applySettings" -o json 2>/dev/null \
    | jq '[.dispatched_calls[] | select((.target_file_path | endswith("/SettingsService.java")) and .target_start_line == 10)] | length')
if [ "$LEAKED" != "0" ]; then
    echo -e "${RED}✗ CLI: DefaultSettingsService.applySettings lists $LEAKED dispatched call(s) bound to the one-parameter default overload${NC}"
    exit 1
fi
echo -e "${GREEN}✓ CLI: no dispatched call is bound to the one-parameter default overload${NC}"

# Tests 38-41: the search caller summary is built from the same resolved
# edges as find_callers (issue #31). Fixture: testing_files/java/caller_summary/.
# Every queried method has a same-named homonym elsewhere in the repository,
# so a name-based summary over-counts and leaks the homonym's callers.
search_row_cli() {
    local query=$1
    local fqn=$2
    "$KNOT_CLI_BIN" search "$query" -r "$REPO_NAME" -m 10 -o json 2>/dev/null \
        | jq -c --arg fqn "$fqn" '[.[] | select(.fqn == $fqn)] | first // empty'
}

search_section_mcp() {
    local id=$1
    local query=$2
    local fqn=$3
    local request="{\"jsonrpc\":\"2.0\",\"id\":$id,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"$query\",\"max_results\":10,\"repo_name\":\"$REPO_NAME\"}}}"
    echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk -v fqn="**FQN:** \`$fqn\`" '
            /^## `/ { if (hit) printf "%s", buf; buf = ""; hit = 0 }
            { buf = buf $0 "\n"; if (index($0, fqn) == 1) hit = 1 }
            END { if (hit) printf "%s", buf }'
}

# Count from a "**<label>:** N location(s)" line; an absent line means 0.
mcp_summary_count() {
    local section=$1
    local label=$2
    local count
    count=$(echo "$section" | grep -o "\*\*$label:\*\* [0-9]* location" | grep -o '[0-9]*' | head -1)
    echo "${count:-0}"
}

assert_search_summary_matches_callers() {
    local id=$1
    local query=$2
    local fqn=$3
    local expected_calls=$4
    local expected_dispatched=$5
    local foreign_file=$6

    echo ""
    echo "Test $id: Search caller summary of $fqn matches find_callers ($expected_calls direct, $expected_dispatched dispatched)..."

    # Ground truth: find_callers on the exact FQN.
    local callers_json
    callers_json=$("$KNOT_CLI_BIN" callers "$fqn" -o json 2>/dev/null)
    local truth_targets truth_calls truth_dispatched
    truth_targets=$(echo "$callers_json" | jq '.resolution.targets | length')
    truth_calls=$(echo "$callers_json" | jq '.calls | length')
    truth_dispatched=$(echo "$callers_json" | jq '.dispatched_calls | length')
    if [ "$truth_targets" != "1" ] || [ "$truth_calls" != "$expected_calls" ] \
        || [ "$truth_dispatched" != "$expected_dispatched" ]; then
        echo -e "${RED}✗ find_callers: expected 1 target / $expected_calls direct / $expected_dispatched dispatched, got $truth_targets / $truth_calls / $truth_dispatched${NC}"
        echo "Response was: $callers_json"
        exit 1
    fi
    echo -e "${GREEN}✓ find_callers: $truth_calls direct, $truth_dispatched dispatched caller(s)${NC}"

    local row
    row=$(search_row_cli "$query" "$fqn")
    if [ -z "$row" ]; then
        echo -e "${RED}✗ CLI: $fqn not found in search results for '$query'${NC}"
        exit 1
    fi
    local cli_calls cli_dispatched
    cli_calls=$(echo "$row" | jq '.caller_count // 0')
    cli_dispatched=$(echo "$row" | jq '.dispatched_caller_count // 0')
    if [ "$cli_calls" != "$truth_calls" ] || [ "$cli_dispatched" != "$truth_dispatched" ]; then
        echo -e "${RED}✗ CLI: search summary says $cli_calls direct / $cli_dispatched dispatched, find_callers says $truth_calls / $truth_dispatched${NC}"
        echo "Row was: $row"
        exit 1
    fi
    if echo "$row" | jq -r '(.caller_samples // []) + (.dispatched_caller_samples // []) | .[]' | grep -q "$foreign_file"; then
        echo -e "${RED}✗ CLI: search summary of $fqn leaks a caller from $foreign_file${NC}"
        echo "Row was: $row"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: search summary matches find_callers, no caller from $foreign_file${NC}"

    local section
    section=$(search_section_mcp "$id" "$query" "$fqn")
    if [ -z "$section" ]; then
        echo -e "${RED}✗ MCP: $fqn not found in search results for '$query'${NC}"
        exit 1
    fi
    local mcp_calls mcp_dispatched
    mcp_calls=$(mcp_summary_count "$section" "Called by")
    mcp_dispatched=$(mcp_summary_count "$section" "Called via dispatch")
    if [ "$mcp_calls" != "$truth_calls" ] || [ "$mcp_dispatched" != "$truth_dispatched" ]; then
        echo -e "${RED}✗ MCP: search summary says $mcp_calls direct / $mcp_dispatched dispatched, find_callers says $truth_calls / $truth_dispatched${NC}"
        echo "Section was: $section"
        exit 1
    fi
    if echo "$section" | grep -q "$foreign_file"; then
        echo -e "${RED}✗ MCP: search summary of $fqn leaks a caller from $foreign_file${NC}"
        echo "Section was: $section"
        exit 1
    fi
    echo -e "${GREEN}✓ MCP: search summary matches find_callers, no caller from $foreign_file${NC}"
}

CSUMMARY_PKG="com.example.knot.csummary"
assert_search_summary_matches_callers 38 "compute the standard price adjustment value" \
    "$CSUMMARY_PKG.pricing.StandardAdjuster.computeValue" 1 0 "AlternateAdjuster.java"
assert_search_summary_matches_callers 39 "compute the alternate per-currency adjustment values" \
    "$CSUMMARY_PKG.pricing.AlternateAdjuster.computeValue" 2 0 "StandardAdjuster.java"
assert_search_summary_matches_callers 40 "persist a receipt into the long-term archive" \
    "$CSUMMARY_PKG.receipts.ReceiptArchive.persist" 0 1 "DraftCache.java"

# Test 41: the "Calls" list names each callee with its owning type, so the
# private helpers of homonym classes can be told apart.
echo ""
echo "Test 41: Search \"Calls\" list qualifies callees with their owning type..."
ADJUST_ROW=$(search_row_cli "standard adjuster adjust request" "$CSUMMARY_PKG.pricing.StandardAdjuster.adjust")
if [ -z "$ADJUST_ROW" ]; then
    echo -e "${RED}✗ CLI: StandardAdjuster.adjust not found in search results${NC}"
    exit 1
fi
ADJUST_DEPS=$(echo "$ADJUST_ROW" | jq -r '.dependencies | join(",")')
if [ "$ADJUST_DEPS" != "StandardAdjuster.computeValue" ]; then
    echo -e "${RED}✗ CLI: expected dependencies 'StandardAdjuster.computeValue', got '$ADJUST_DEPS'${NC}"
    exit 1
fi
echo -e "${GREEN}✓ CLI: StandardAdjuster.adjust calls StandardAdjuster.computeValue${NC}"

# Tests 42-46: overload disambiguation never crosses classes (issue #35).
# Fixture: testing_files/java/overload_calls/. Overloads share their FQN, so
# each Calls row is reported as `<target declaration line><<caller>`.
OCALLS_PKG="com.example.knot.ocalls"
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

assert_overload_callers 42 "$OCALLS_PKG.x.Foo.bar" "4<sumPair,8<single" \
    "Each call binds to the receiver's overload with matching arity"
assert_overload_callers 43 "$OCALLS_PKG.other.Other.bar" "" \
    "A same-name/same-arity method in another class gets no caller"
assert_overload_callers 44 "$OCALLS_PKG.x.Base.scale" "4<scalePair" \
    "An inherited overload with matching arity wins over the receiver's own"
assert_overload_callers 45 "$OCALLS_PKG.x.Child.scale" "" \
    "The receiver's different-arity overload is not bound"
assert_overload_callers 46 "$OCALLS_PKG.other.Other.scale" "" \
    "Inherited-overload lookup never crosses into an unrelated class"

# Tests 47-50: calls on types outside the indexed repository stay unresolved
# (issue #32). Fixture: testing_files/java/external_calls/. `String` (JDK) and
# `ModelMapper` (third-party) are declared nowhere in the repository, which
# holds exactly one unrelated `map` and one unrelated `valueOf`.
EXT_PKG="com.example.knot.extcalls"
assert_overload_callers 47 "$EXT_PKG.other.SomeEventMapper.map" "" \
    "A call on a field of a third-party type never binds to a repo homonym"
assert_overload_callers 48 "$EXT_PKG.other.SomeFilter.valueOf" "" \
    "A static call on a JDK type never binds to a repo homonym"
assert_overload_callers 49 "$EXT_PKG.codes.CodeTable.lookup" "4<translate" \
    "A call on a repo type still resolves"

echo ""
echo "Test 50: explore_file lists no repo homonym of an external call in Imports / Referenced Types..."
EXT_FILE="external_calls/com/example/knot/extcalls/app/ExampleResource.java"
EXT_CLI=$("$KNOT_CLI_BIN" explore "$EXT_FILE" -r "$REPO_NAME" -o markdown 2>/dev/null)
EXT_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":50,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$EXT_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"
EXT_MCP=$(echo "$EXT_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
for EXT_SOURCE in CLI MCP; do
    if [ "$EXT_SOURCE" = "CLI" ]; then EXT_OUT="$EXT_CLI"; else EXT_OUT="$EXT_MCP"; fi
    EXT_REFS=$(echo "$EXT_OUT" | awk '/^## /{ on = ($0 ~ /^## Imports/) } on && /^- /')
    if ! echo "$EXT_REFS" | grep -q "extcalls/codes/CodeTable.java"; then
        echo -e "${RED}✗ $EXT_SOURCE: CodeTable missing from Imports / Referenced Types${NC}"
        echo "$EXT_OUT"
        exit 1
    fi
    if echo "$EXT_REFS" | grep -q "extcalls/other/"; then
        echo -e "${RED}✗ $EXT_SOURCE: an external call bound to a repo homonym:${NC}"
        echo "$EXT_REFS"
        exit 1
    fi
    echo -e "${GREEN}✓ $EXT_SOURCE: Imports / Referenced Types lists CodeTable only${NC}"
done

# Tests 51-55: same-named types in different packages resolve through the
# caller's imports and package (issue #45). Fixture:
# testing_files/java/import_homonyms/. `a.Config` and `b.Config` both declare
# `load`; `b.Config` inherits `reset` from `b.Base`, `a.Config` declares its
# own; `ExternalCaller` imports a `Config` no indexed repository declares.
IMP_PKG="com.example.knot.imports"
assert_overload_callers 51 "$IMP_PKG.a.Config.load" "" \
    "A homonym type that no caller imports gets no caller"
assert_overload_callers 52 "$IMP_PKG.b.Config.load" "4<loadImported,4<loadSame,4<loadWildcard" \
    "Explicit import, same package and on-demand import all pick b.Config"
assert_overload_callers 53 "$IMP_PKG.b.Base.reset" "4<resetImported" \
    "The imported type's own supertype supplies an inherited method"
assert_overload_callers 54 "$IMP_PKG.a.Config.reset" "" \
    "Neither an inherited call nor an external import binds the homonym"

echo ""
echo "Test 55: Extends follows the import (ExtendedConfig extends b.Config only)..."
for IMP_TYPE in a b; do
    IMP_EXPECTED=""
    [ "$IMP_TYPE" = "b" ] && IMP_EXPECTED="ExtendedConfig"
    IMP_ACTUAL=$("$KNOT_CLI_BIN" callers "$IMP_PKG.$IMP_TYPE.Config" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '[.extends[]?.name] | unique | join(",")')
    if [ "$IMP_ACTUAL" != "$IMP_EXPECTED" ]; then
        echo -e "${RED}✗ CLI: $IMP_PKG.$IMP_TYPE.Config extended by [$IMP_ACTUAL], expected [$IMP_EXPECTED]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: $IMP_PKG.$IMP_TYPE.Config extended by [$IMP_ACTUAL]${NC}"
done

# Tests 56-62: HTTP endpoint catalogue (issue #33). Fixture:
# testing_files/java/http_endpoints/. JAX-RS ItemsResource (class @Path from
# an interface constant, method @Path from a static final with a regex
# variable, two verbs on one method, a sub-resource locator), Spring
# OwnerController (class @RequestMapping, arrays, @RequestMapping(method)),
# and a @FeignClient interface whose mappings are calls, not endpoints.
HTTP_PKG="com.example.knot.http"
assert_endpoints() {
    local id=$1
    local expected=$2
    local description=$3
    shift 3

    echo ""
    echo "Test $id: $description (endpoints $* exactly [$expected])..."
    local actual
    actual=$("$KNOT_CLI_BIN" endpoints "$@" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '.endpoints[] | "\(.method) \(.path) \(.handler_fqn)"' | paste -sd, -)
    if [ "$actual" != "$expected" ]; then
        echo -e "${RED}✗ CLI: endpoints $* expected [$expected], got [$actual]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: endpoints $* [$actual]${NC}"
}

assert_endpoints 56 "GET /items $HTTP_PKG.ItemsResource.readAll,POST /items $HTTP_PKG.ItemsResource.write,PUT /items $HTTP_PKG.ItemsResource.write,GET /items/{id} $HTTP_PKG.ItemsResource.read" \
    "JAX-RS class and method paths join, constants resolve, locators are skipped" --path /items
assert_endpoints 57 "GET /api/owners $HTTP_PKG.OwnerController.listOwners,GET /api/owners/legacy $HTTP_PKG.OwnerController.legacyOwners,HEAD /api/owners/legacy $HTTP_PKG.OwnerController.legacyOwners,GET /api/owners/{ownerId} $HTTP_PKG.OwnerController.showOwner" \
    "Spring class prefix, path arrays and @RequestMapping(method)" --path /api
assert_endpoints 58 "GET /api/owners/{ownerId} $HTTP_PKG.OwnerController.showOwner" \
    "A concrete URL finds its templated endpoint" --method get --path /api/owners/7
assert_endpoints 59 "" "A @FeignClient interface serves no endpoint" --path /remote

echo ""
echo "Test 60: MCP list_endpoints renders the catalogue..."
HTTP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":60,\"method\":\"tools/call\",\"params\":{\"name\":\"list_endpoints\",\"arguments\":{\"path\":\"/items\",\"repo_name\":\"$REPO_NAME\"}}}"
HTTP_MCP=$(echo "$HTTP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
if ! echo "$HTTP_MCP" | grep -qF "| GET | \`/items/{id}\` | \`ItemsResource.read\` |"; then
    echo -e "${RED}✗ MCP: list_endpoints row for GET /items/{id} missing${NC}"
    echo "$HTTP_MCP"
    exit 1
fi
echo -e "${GREEN}✓ MCP: list_endpoints lists GET /items/{id} → ItemsResource.read${NC}"

echo ""
echo "Test 61: find_callers on a handler lists the endpoint routing to it..."
HTTP_ROUTES=$("$KNOT_CLI_BIN" callers "$HTTP_PKG.ItemsResource.read" -r "$REPO_NAME" -o json 2>/dev/null \
    | jq -r '[.routes_to[]?.name] | join(",")')
if [ "$HTTP_ROUTES" != "GET /items/{id}" ]; then
    echo -e "${RED}✗ CLI: ItemsResource.read routes expected [GET /items/{id}], got [$HTTP_ROUTES]${NC}"
    exit 1
fi
HTTP_CALLERS_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":61,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$HTTP_PKG.ItemsResource.read\",\"repo_name\":\"$REPO_NAME\"}}}"
HTTP_CALLERS_MCP=$(echo "$HTTP_CALLERS_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
if ! echo "$HTTP_CALLERS_MCP" | awk '/^## /{ on = ($0 ~ /^## HTTP routes/) } on' | grep -qF 'GET /items/{id}'; then
    echo -e "${RED}✗ MCP: find_callers misses the HTTP routes section${NC}"
    echo "$HTTP_CALLERS_MCP"
    exit 1
fi
echo -e "${GREEN}✓ CLI & MCP: ItemsResource.read is routed from GET /items/{id}${NC}"

echo ""
echo "Test 62: explore_file groups the endpoints of a resource..."
HTTP_EXPLORE_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":62,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"http_endpoints/com/example/knot/http/ItemsResource.java\",\"repo_name\":\"$REPO_NAME\"}}}"
HTTP_EXPLORE=$(echo "$HTTP_EXPLORE_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
HTTP_SECTION=$(echo "$HTTP_EXPLORE" | awk '/^## /{ on = ($0 ~ /^## HTTP Endpoints/) } on && /^- /' | grep -c '`')
if [ "$HTTP_SECTION" != "4" ]; then
    echo -e "${RED}✗ MCP: explore_file HTTP Endpoints section expected 4 entries, got $HTTP_SECTION${NC}"
    echo "$HTTP_EXPLORE"
    exit 1
fi
echo -e "${GREEN}✓ MCP: explore_file lists the 4 endpoints of ItemsResource${NC}"

# Tests 63-66: one overload is addressable by its parameter list (issue #37).
# Fixture: testing_files/java/overload_calls/ — `Foo.bar(int, int)` (line 4)
# and `Foo.bar(int)` (line 8) share their FQN.
assert_overload_callers 63 "$OCALLS_PKG.x.Foo.bar(int,int)" "4<sumPair" \
    "A parameter list addresses a single overload"
assert_overload_callers 64 "$OCALLS_PKG.x.Foo.bar(int)" "8<single" \
    "The other overload keeps its own callers"
assert_overload_callers 65 "Foo.bar(int, int)" "4<sumPair" \
    "A parameter list also narrows an FQN-suffix query"

echo ""
echo "Test 66: overloads are labelled by parameter list; an unknown one lists the declared overloads..."
overload_mcp() {
    echo "{\"jsonrpc\":\"2.0\",\"id\":66,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$1\",\"repo_name\":\"$REPO_NAME\"}}}" \
        | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text'
}
OVERLOAD_BARE=$(overload_mcp "$OCALLS_PKG.x.Foo.bar")
for label in "$OCALLS_PKG.x.Foo.bar(int, int)" "$OCALLS_PKG.x.Foo.bar(int)"; do
    if ! echo "$OVERLOAD_BARE" | grep -qF "### Target: \`$label\`"; then
        echo -e "${RED}✗ MCP: bare FQN does not label the overload $label:${NC}"
        echo "$OVERLOAD_BARE"
        exit 1
    fi
done
OVERLOAD_MISS=$(overload_mcp "$OCALLS_PKG.x.Foo.bar(String)")
if ! echo "$OVERLOAD_MISS" | grep -qF "No overload of" \
    || ! echo "$OVERLOAD_MISS" | grep -qF "$OCALLS_PKG.x.Foo.bar(int)"; then
    echo -e "${RED}✗ MCP: an unknown parameter list must list the declared overloads:${NC}"
    echo "$OVERLOAD_MISS"
    exit 1
fi
echo -e "${GREEN}✓ MCP: both overloads labelled; Foo.bar(String) lists the declared overloads${NC}"

# Tests 67-69: calls on untyped (`var`) receivers bind by name only with
# evidence (issue #42). Fixture: testing_files/java/untyped_receivers/.
UNTYPED_PKG="com.example.knot.untyped"
assert_overload_callers 67 "$UNTYPED_PKG.other.EventConverter.convertPayload" "" \
    "An untyped receiver never binds to a method of an unrelated, unimported type"
assert_overload_callers 68 "$UNTYPED_PKG.other.LineRenderer.renderLine" "4<render" \
    "var x = new ExternalType() types the receiver, even when a homonym type is imported"
assert_overload_callers 69 "$UNTYPED_PKG.app.ScoreCard.computeScore" "4<score" \
    "An untyped receiver still binds to the only candidate of the caller's package"

# Tests 70-73: compact find_callers answers (issue #52). Fixture:
# testing_files/java/compact_callers/ — Ledger.post is called by Invoicer.bill
# and Refunder.refund, and by two methods of test/…/LedgerTest.java.
CCALLERS_PKG="com.example.knot.ccallers"

callers_md_mcp() {
    local args="{\"entity_name\":\"$1\",\"repo_name\":\"$REPO_NAME\"${2:+,\"include_tests\":$2}}"
    echo "{\"jsonrpc\":\"2.0\",\"id\":70,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":$args}}" \
        | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text'
}

callers_md_cli() {
    "$KNOT_CLI_BIN" callers "$1" -r "$REPO_NAME" -o markdown "${@:2}" 2>/dev/null
}

# Names of the rows listed in bucket `$2` of the Markdown answer `$1`.
bucket_rows() {
    echo "$1" | awk -v bucket="$2" '/^## /{ on = (index($0, "## " bucket) == 1) } on && /^- \*\*`/' \
        | sed -E 's/^- \*\*`([^`]*)`.*/\1/' | LC_ALL=C sort -u | paste -sd, -
}

assert_compact_callers() {
    local id=$1 surface=$2 answer=$3 expected_rows=$4 expect_tests_line=$5
    local rows
    rows=$(bucket_rows "$answer" "Calls")
    if [ "$rows" != "$expected_rows" ]; then
        echo -e "${RED}✗ $surface: Ledger.post rows expected [$expected_rows], got [$rows]${NC}"
        echo "$answer"
        exit 1
    fi
    if ! echo "$answer" | grep -q '^## Calls .*(4)$'; then
        echo -e "${RED}✗ $surface: the Calls bucket must still count all 4 callers${NC}"
        echo "$answer"
        exit 1
    fi
    if [ "$expect_tests_line" = "yes" ] && ! echo "$answer" | grep -qE '^- \+2 in tests'; then
        echo -e "${RED}✗ $surface: missing the '+2 in tests' line${NC}"
        echo "$answer"
        exit 1
    fi
    if [ "$expect_tests_line" = "no" ] && echo "$answer" | grep -qE 'in tests'; then
        echo -e "${RED}✗ $surface: include_tests must list test callers instead of counting them${NC}"
        echo "$answer"
        exit 1
    fi
    if echo "$answer" | grep -E '^- \*\*`' | grep -q '(repo: '; then
        echo -e "${RED}✗ $surface: a single-repository answer must not label every row${NC}"
        echo "$answer"
        exit 1
    fi
    if ! echo "$answer" | grep -E '^Found 4 reference' | grep -qF "(repo: $REPO_NAME)"; then
        echo -e "${RED}✗ $surface: the Found line must carry the repository label once${NC}"
        echo "$answer"
        exit 1
    fi
    local blank_between
    blank_between=$(echo "$answer" | awk '/^## Calls/{ on = 1; next } /^## /{ on = 0 } on { print }' \
        | awk 'NF == 0 { gap = 1; next } /^- / { if (gap && seen) { bad = 1 } seen = 1; gap = 0 } END { print bad + 0 }')
    if [ "$blank_between" != "0" ]; then
        echo -e "${RED}✗ $surface: rows of a bucket must not be separated by blank lines${NC}"
        echo "$answer"
        exit 1
    fi
    echo -e "${GREEN}✓ $surface: rows [$rows], count 4, tests ${expect_tests_line/yes/counted}, one repo label, no blank lines${NC}"
}

echo ""
echo "Test 70: find_callers lists production callers and counts test callers (MCP)..."
assert_compact_callers 70 "MCP" "$(callers_md_mcp "$CCALLERS_PKG.ledger.Ledger.post")" "bill,refund" yes

echo ""
echo "Test 71: include_tests lists the test callers (MCP)..."
assert_compact_callers 71 "MCP include_tests" "$(callers_md_mcp "$CCALLERS_PKG.ledger.Ledger.post" true)" \
    "bill,postsEntry,postsTwice,refund" no

echo ""
echo "Test 72: the CLI Markdown answer matches, and --include-tests lists the test callers..."
assert_compact_callers 72 "CLI" "$(callers_md_cli "$CCALLERS_PKG.ledger.Ledger.post")" "bill,refund" yes
assert_compact_callers 72 "CLI --include-tests" "$(callers_md_cli "$CCALLERS_PKG.ledger.Ledger.post" --include-tests)" \
    "bill,postsEntry,postsTwice,refund" no

echo ""
echo "Test 73: an import row is folded into the other rows of its file..."
LEDGER_REFS=$(callers_md_mcp "$CCALLERS_PKG.ledger.Ledger")
MODULE_ROWS=$(echo "$LEDGER_REFS" | grep -E '^- \*\*`<module>`' | grep -cE 'Invoicer\.java|Refunder\.java' || true)
CLASS_ROWS=$(echo "$LEDGER_REFS" | grep -E '^- \*\*`(Invoicer|Refunder)`' | wc -l)
if [ "$MODULE_ROWS" != "0" ] || [ "$CLASS_ROWS" -lt 2 ]; then
    echo -e "${RED}✗ MCP: Ledger references expected the Invoicer/Refunder rows without their <module> import rows (module=$MODULE_ROWS, class=$CLASS_ROWS)${NC}"
    echo "$LEDGER_REFS"
    exit 1
fi
echo -e "${GREEN}✓ MCP: Invoicer/Refunder listed once each, their import rows folded${NC}"

# Tests 74-76: records are indexed as classes, with their IMPLEMENTS and
# OVERRIDES edges (issue #75). Fixture: testing_files/java/records/.
REC_PKG="com.example.knot.records"
echo ""
echo "Test 74: a record is a class entity of its file..."
REC_TYPES=$("$KNOT_CLI_BIN" explore records/Point.java -r "$REPO_NAME" -o json 2>/dev/null \
    | jq -r '[.entities[] | "\(.kind) \(.name)"] | sort | join(",")')
if [ "$REC_TYPES" != "class Point,method area" ]; then
    echo -e "${RED}✗ explore Point.java: expected [class Point,method area], got [$REC_TYPES]${NC}"
    exit 1
fi
NESTED_KIND=$(neo4j_query_value "MATCH (e:Entity {repo_name: '$REPO_NAME', fqn: '$REC_PKG.Holder.Pair'}) RETURN e.kind")
if [ "$NESTED_KIND" != "class" ]; then
    echo -e "${RED}✗ The record nested in Holder expected as class $REC_PKG.Holder.Pair, got [$NESTED_KIND]${NC}"
    exit 1
fi
echo -e "${GREEN}✓ Point and the nested Holder.Pair are classes${NC}"

echo ""
echo "Test 75: a record IMPLEMENTS its interface and its method OVERRIDES the interface's..."
REC_EDGES=$(neo4j_query_value "MATCH (p:Entity {repo_name: '$REPO_NAME', fqn: '$REC_PKG.Point', kind: 'class'})
    OPTIONAL MATCH (p)-[i:IMPLEMENTS]->(:Entity {repo_name: '$REPO_NAME', fqn: '$REC_PKG.Shape'})
    WITH p, count(i) AS impl
    OPTIONAL MATCH (:Entity {repo_name: '$REPO_NAME', fqn: '$REC_PKG.Point.area'})-[o:OVERRIDES]->(:Entity {repo_name: '$REPO_NAME', fqn: '$REC_PKG.Shape.area'})
    WITH impl, count(o) AS ovr
    RETURN toString(impl) + ',' + toString(ovr)")
if [ "$REC_EDGES" != "1,1" ]; then
    echo -e "${RED}✗ Expected IMPLEMENTS,OVERRIDES = 1,1 for Point, got [$REC_EDGES]${NC}"
    exit 1
fi
echo -e "${GREEN}✓ Point IMPLEMENTS Shape, Point.area OVERRIDES Shape.area${NC}"

echo ""
echo "Test 76: find_callers lists the record's method as an implementation..."
REC_CALLERS=$("$KNOT_CLI_BIN" callers "$REC_PKG.Shape.area" -r "$REPO_NAME" -o markdown 2>/dev/null)
if ! echo "$REC_CALLERS" | grep -q "Overridden by" || ! echo "$REC_CALLERS" | grep -q "Point.java"; then
    echo -e "${RED}✗ callers Shape.area: expected Point.area under Overridden by${NC}"
    echo "$REC_CALLERS"
    exit 1
fi
echo -e "${GREEN}✓ Shape.area is overridden by Point.area${NC}"

# Test 77: route constants taken from `import static`, single and on demand
# (issue #80). Fixture: testing_files/java/static_imports/.
STATIC_PKG="com.example.knot.statics.web"
assert_endpoints 77 "GET /statics/api/v1/orders/{id} $STATIC_PKG.OrderController.read,GET /statics/items $STATIC_PKG.ItemController.list" \
    "Statically imported route constants resolve" --path /statics

# scratch_endpoints <repo> [flags...]: "<method> <path>" of its endpoints.
scratch_endpoints() {
    local repo=$1
    shift
    "$KNOT_CLI_BIN" endpoints -r "$repo" "$@" -o json 2>/dev/null \
        | jq -r '[.endpoints[] | "\(.method) \(.path)"] | sort | join(",")'
}

# A comment is no part of an annotation, whatever it holds (issue #272).
echo ""
echo "Scratch: a comment in a mapping annotation is no part of its path (#272)..."
NOTED_SCRATCH="$(mktemp -d)"
NOTED_REPO="java_scratch_noted_routes_e2e_repo"
cat > "$NOTED_SCRATCH/NotedController.java" <<'JAVA'
package qa.noted;

@RestController
@RequestMapping(/* it's the root */ "/noted")
public class NotedController {
    static final String BASE = "/base" /* it's, one */ + "/x";

    @GetMapping(/* don't cache */ "/owners")
    public String owners() { return ""; }

    @GetMapping({
        "/first", // the main one, kept
        /* "/gone", */
        "/second" // it's (still) used
    })
    public String both() { return ""; }

    @GetMapping("/files/*/meta") // don't
    public String files() { return ""; }

    @GetMapping(BASE)
    public String base() { return ""; }
}
JAVA
printf 'package qa.noted;\n\n@Path(/* it'"'"'s */ "/stock")\npublic class StockResource {\n    @GET\n    @Path("{id}" /* don'"'"'t */)\n    public String read() { return ""; }\n}\n' > "$NOTED_SCRATCH/StockResource.java"
printf 'package qa.noted\n\n@RestController\nclass NestedController {\n    @GetMapping(/* outer /* don'"'"'t */ it'"'"'s still one */ "/nested")\n    fun nested(): String = ""\n}\n' > "$NOTED_SCRATCH/NestedController.kt"
noted_routes() {
    scratch_endpoints "$NOTED_REPO"
}
scratch_expect_every_run "$NOTED_SCRATCH" "$NOTED_REPO" noted_routes \
    "GET /nested,GET /noted/base/x,GET /noted/files/*/meta,GET /noted/first,GET /noted/owners,GET /noted/second,GET /stock/{id}" NotedController.java
rm -rf "$NOTED_SCRATCH"
echo -e "${GREEN}✓ Each path is listed as without the comments, in Spring, JAX-RS and Kotlin${NC}"

# A `$` is one in Java, and in Kotlin where it starts no template (issue #275).
echo ""
echo "Scratch: a literal \$ stays in the path of a route (#275)..."
DOLLAR_SCRATCH="$(mktemp -d)"
DOLLAR_REPO="java_scratch_dollar_routes_e2e_repo"
cat > "$DOLLAR_SCRATCH/ODataController.java" <<'JAVA'
package qa.odata;

@RestController
public class ODataController {
    static final String BATCH = "/$batch";

    @GetMapping("/$metadata")
    public String metadata() { return ""; }

    @PostMapping(BATCH)
    public String batch() { return ""; }

    @GetMapping("${api.base}/configured")
    public String configured() { return ""; }
}
JAVA
printf 'package qa.odata;\n\n@Path("/$meta")\npublic class MetaResource {\n    @GET\n    public String read() { return ""; }\n}\n' > "$DOLLAR_SCRATCH/MetaResource.java"
cat > "$DOLLAR_SCRATCH/KotlinController.kt" <<'KOTLIN'
package qa.odata

const val API = "/k"

@RestController
@RequestMapping("$API/v1")
class KotlinController {
    @GetMapping("/\$escaped")
    fun escaped(): String = ""

    @GetMapping("/${'$'}char")
    fun char(): String = ""

    @GetMapping($$"/$many$$API")
    fun many(): String = ""
}
KOTLIN
dollar_routes() {
    scratch_endpoints "$DOLLAR_REPO"
}
scratch_expect_every_run "$DOLLAR_SCRATCH" "$DOLLAR_REPO" dollar_routes \
    'GET /$meta,GET /$metadata,GET /<api.base>/configured,GET /k/v1/$char,GET /k/v1/$escaped,GET /k/v1/$many/k,POST /$batch' ODataController.java
scratch_expect "$(scratch_endpoints "$DOLLAR_REPO" --path '/$metadata')" 'GET /$metadata' "endpoints --path"
rm -rf "$DOLLAR_SCRATCH"
echo -e "${GREEN}✓ /\$metadata is listed as it is written and found by --path${NC}"

# A constant named by its type is that of the type (issue #279). Each
# controller declares every name of Api too.
echo ""
echo "Scratch: a route built from Api.BASE never takes the BASE of its own file (#279)..."
HOMONYM_SCRATCH="$(mktemp -d)"
HOMONYM_REPO="java_scratch_homonym_constants_e2e_repo"
homonym_api() {
    printf 'package qa.homonym;\n\npublic final class Api {\n    public static final String BASE = "%s";\n    public static final String ITEMS = "/api-items";\n}\n' "$1" > "$HOMONYM_SCRATCH/Api.java"
}
homonym_api /api
cat > "$HOMONYM_SCRATCH/ItemController.java" <<'JAVA'
package qa.homonym;

@RestController
public class ItemController implements Things {
    static final String BASE = "/own";
    static final String ROOT = Api.BASE + "/root";
    static final class Headers { static final String ITEMS = "X-Items"; }

    @GetMapping(Api.BASE + "/x")
    public String x() { return ""; }

    @GetMapping(qa.homonym.Api.BASE + "/packaged")
    public String packaged() { return ""; }

    @GetMapping(Api.ITEMS + "/nested")
    public String nested() { return ""; }

    @GetMapping(ROOT)
    public String root() { return ""; }

    @GetMapping(ItemController.BASE + "/x")
    public String own() { return ""; }

    @GetMapping(ItemController.THINGS)
    public String inherited() { return ""; }
}

interface Things { String THINGS = "/things"; }
JAVA
cat > "$HOMONYM_SCRATCH/KotlinController.kt" <<'KOTLIN'
package qa.homonym

@RestController
@RequestMapping("/k")
class KotlinController {
    @GetMapping(Api.BASE + "/x")
    fun x(): String = ""

    @GetMapping("${Api.BASE}/template")
    fun template(): String = ""

    @GetMapping(Companion.BASE + "/x")
    fun own(): String = ""

    companion object {
        const val BASE = "/own"
    }
}
KOTLIN
homonym_routes() {
    scratch_endpoints "$HOMONYM_REPO"
}
HOMONYM_OWN="GET /k/own/x,GET /own/x,GET /things"
scratch_expect_every_run "$HOMONYM_SCRATCH" "$HOMONYM_REPO" homonym_routes \
    "GET /api-items/nested,GET /api/packaged,GET /api/root,GET /api/x,GET /k/api/template,GET /k/api/x,$HOMONYM_OWN" \
    ItemController.java KotlinController.kt
homonym_api /a2
scratch_index "$HOMONYM_SCRATCH" "$HOMONYM_REPO"
scratch_expect "$(homonym_routes)" \
    "GET /a2/packaged,GET /a2/root,GET /a2/x,GET /api-items/nested,GET /k/a2/template,GET /k/a2/x,$HOMONYM_OWN" \
    "the routes after editing Api.java alone"
rm -rf "$HOMONYM_SCRATCH"
echo -e "${GREEN}✓ Api.BASE is /api in every route, also after an edit of Api.java alone${NC}"

# A type names the constants it declares, or inherits from another file, and
# its annotations those of the file (issue #283).
echo ""
echo "Scratch: each controller of a file takes its own BASE, or the one it inherits (#283)..."
SCOPE_SCRATCH="$(mktemp -d)"
SCOPE_REPO="java_scratch_scoped_constants_e2e_repo"
scope_common() {
    printf 'package qa.scope;\n\npublic class Common {\n    protected static final String BASE = "%s";\n}\n' "$1" > "$SCOPE_SCRATCH/Common.java"
}
scope_common /common
printf 'package qa.scope.api;\n\npublic final class Api {\n    public static final String BASE = "/api";\n    public static final String ITEMS = "/api-items";\n}\n' > "$SCOPE_SCRATCH/Api.java"
cat > "$SCOPE_SCRATCH/Controllers.java" <<'JAVA'
package qa.scope;

import static qa.scope.api.Api.BASE;
import static qa.scope.api.Api.ITEMS;

@RestController
class First {
    static final String BASE = "/first";

    @GetMapping(BASE)
    public String first() { return ""; }
}

@RestController
class Second {
    static final String BASE = "/second";

    @GetMapping(BASE)
    public String second() { return ""; }
}

@RestController
@RequestMapping(BASE)
class Third {
    static final String BASE = "/third";
    static class Headers { static final String ITEMS = "X-Items"; }

    @GetMapping(BASE)
    public String third() { return ""; }

    @GetMapping(ITEMS)
    public String items() { return ""; }
}
JAVA
cat > "$SCOPE_SCRATCH/Heir.java" <<'JAVA'
package qa.scope;

@RestController
class Heir extends Common {
    @GetMapping(BASE + "/heir")
    public String heir() { return ""; }
}

class Unrelated { static final String BASE = "/unrelated"; }
JAVA
cat > "$SCOPE_SCRATCH/Controllers.kt" <<'KOTLIN'
package qa.scope.kt

@RestController
class First {
    @GetMapping(BASE)
    fun first(): String = ""

    companion object { const val BASE = "/kt-first" }
}

@RestController
class Second {
    @GetMapping("$BASE/x")
    fun second(): String = ""

    companion object { const val BASE = "/kt-second" }
}
KOTLIN
scope_routes() {
    scratch_endpoints "$SCOPE_REPO"
}
SCOPE_OWN="GET /first,GET /kt-first,GET /kt-second/x,GET /second"
scratch_expect_every_run "$SCOPE_SCRATCH" "$SCOPE_REPO" scope_routes \
    "GET /api/api-items,GET /api/third,GET /common/heir,$SCOPE_OWN" \
    Controllers.java Heir.java Controllers.kt
scope_common /c2
scratch_index "$SCOPE_SCRATCH" "$SCOPE_REPO"
scratch_expect "$(scope_routes)" "GET /api/api-items,GET /api/third,GET /c2/heir,$SCOPE_OWN" \
    "the routes after editing Common.java alone"
rm -rf "$SCOPE_SCRATCH"
echo -e "${GREEN}✓ BASE is that of each controller, of its superclass, or the imported one${NC}"

# A type nested in another is in the file of that one, however it is named
# (issue #284).
echo ""
echo "Scratch: a constant of a type nested in another file is found in every run (#284)..."
NESTED_SCRATCH="$(mktemp -d)"
NESTED_REPO="java_scratch_nested_constants_e2e_repo"
NESTED_JAVA="src/main/java/qa/nested"
NESTED_KOTLIN="src/main/kotlin/qa/nested"
mkdir -p "$NESTED_SCRATCH/$NESTED_JAVA/api" "$NESTED_SCRATCH/$NESTED_KOTLIN/api"
printf 'package qa.nested.api;\n\npublic final class ApiPaths {\n    public static final class Items {\n        public static final String ALL = "/items";\n    }\n}\n' > "$NESTED_SCRATCH/$NESTED_JAVA/api/ApiPaths.java"
printf 'package qa.nested.api\n\nobject Routes {\n    object Orders {\n        const val ALL = "/orders"\n    }\n}\n' > "$NESTED_SCRATCH/$NESTED_KOTLIN/api/Routes.kt"
cat > "$NESTED_SCRATCH/$NESTED_JAVA/ItemController.java" <<'JAVA'
package qa.nested;

import qa.nested.api.ApiPaths;
import qa.nested.api.ApiPaths.Items;

@RestController
public class ItemController {
    @GetMapping(Items.ALL + "/imported")
    public String imported() { return ""; }

    @GetMapping(ApiPaths.Items.ALL + "/path")
    public String path() { return ""; }

    @GetMapping(qa.nested.api.ApiPaths.Items.ALL + "/packaged")
    public String packaged() { return ""; }
}
JAVA
cat > "$NESTED_SCRATCH/$NESTED_JAVA/StaticController.java" <<'JAVA'
package qa.nested;

import static qa.nested.api.ApiPaths.Items.ALL;

@RestController
public class StaticController {
    @GetMapping(ALL + "/static")
    public String all() { return ""; }
}
JAVA
cat > "$NESTED_SCRATCH/$NESTED_KOTLIN/OrderController.kt" <<'KOTLIN'
package qa.nested

import qa.nested.api.Routes
import qa.nested.api.Routes.Orders

@RestController
class OrderController {
    @GetMapping("${Routes.Orders.ALL}/path")
    fun path(): String = ""

    @GetMapping(Orders.ALL + "/imported")
    fun imported(): String = ""
}
KOTLIN
nested_routes() {
    scratch_endpoints "$NESTED_REPO"
}
scratch_expect_every_run "$NESTED_SCRATCH" "$NESTED_REPO" nested_routes \
    "GET /items/imported,GET /items/packaged,GET /items/path,GET /items/static,GET /orders/imported,GET /orders/path" \
    "$NESTED_JAVA/ItemController.java" "$NESTED_JAVA/StaticController.java" "$NESTED_KOTLIN/OrderController.kt"
rm -rf "$NESTED_SCRATCH"
echo -e "${GREEN}✓ ApiPaths.Items.ALL is /items through any import, also when its controller is indexed alone${NC}"

# A constant may be built from those of a third file, or come to its type from
# it, as the file declaring it names them (issue #286).
echo ""
echo "Scratch: a constant built from those of a third file has its value in every run (#286)..."
CHAIN_SCRATCH="$(mktemp -d)"
CHAIN_REPO="java_scratch_constant_chain_e2e_repo"
mkdir -p "$CHAIN_SCRATCH/base" "$CHAIN_SCRATCH/paths" "$CHAIN_SCRATCH/web"
chain_base() {
    printf 'package qa.chain.base;\n\npublic class Base {\n    public static final String API = "%s";\n\n    public interface Items { String ALL = API + "/all"; }\n}\n' "$1" > "$CHAIN_SCRATCH/base/Base.java"
}
chain_base /api
cat > "$CHAIN_SCRATCH/paths/Paths.java" <<'JAVA'
package qa.chain.paths;

import com.acme.lib.Library;
import qa.chain.base.Base;

public class Paths extends Base {
    public static final String ITEMS = Base.API + "/items";
    public static final String BARE = API + "/bare";
    public static final String SETTING = "${api.base}/setting";
    public static final String LIBRARY = Library.BASE + "/library";
}
JAVA
cat > "$CHAIN_SCRATCH/paths/Routes.kt" <<'KOTLIN'
package qa.chain.paths

const val KOTLIN = "${Paths.ITEMS}/kotlin"

object Routes {
    const val DEEP = "$KOTLIN/deep"
}
KOTLIN
cat > "$CHAIN_SCRATCH/web/ChainController.java" <<'JAVA'
package qa.chain.web;

import qa.chain.paths.Paths;
import qa.chain.paths.Routes;

@RestController
public class ChainController {
    @GetMapping(Paths.ITEMS)
    public String items() { return ""; }

    @GetMapping(Paths.BARE)
    public String bare() { return ""; }

    @GetMapping(Paths.API + "/inherited")
    public String inherited() { return ""; }

    @GetMapping(Paths.SETTING)
    public String setting() { return ""; }

    @GetMapping(Paths.LIBRARY)
    public String library() { return ""; }

    @GetMapping(Routes.DEEP)
    public String deep() { return ""; }
}

@RestController
class HeirController extends Paths {
    @GetMapping(API + "/heir")
    public String heir() { return ""; }

    @GetMapping(Items.ALL)
    public String all() { return ""; }
}

/** Not the one the other files name. */
class Base { static final String API = "/wrong"; }
JAVA
chain_routes() {
    scratch_endpoints "$CHAIN_REPO"
}
chain_expected() {
    printf 'GET /<Library.BASE>/library,GET /<api.base>/setting,GET %s/all,GET %s/bare,GET %s/heir,GET %s/inherited,GET %s/items,GET %s/items/kotlin/deep' "$1" "$1" "$1" "$1" "$1" "$1"
}
scratch_expect_every_run "$CHAIN_SCRATCH" "$CHAIN_REPO" chain_routes "$(chain_expected /api)" \
    web/ChainController.java paths/Paths.java paths/Routes.kt
chain_base /v2
scratch_index "$CHAIN_SCRATCH" "$CHAIN_REPO"
scratch_expect "$(chain_routes)" "$(chain_expected /v2)" "the routes after editing Base.java alone"
rm -rf "$CHAIN_SCRATCH"
echo -e "${GREEN}✓ Paths.ITEMS has the value Base.API gives it, and follows Base.java${NC}"

# Modules may each declare a class of the same name: a route takes the
# constants of its own (issue #287).
echo ""
echo "Scratch: a route takes the constants of its own module (#287)..."
MODULES_SCRATCH="$(mktemp -d)"
MODULES_REPO="java_scratch_modules_e2e_repo"
for module in billing orders; do
    module_src="$MODULES_SCRATCH/$module/src/main"
    mkdir -p "$module_src/java/qa/app/web" "$module_src/kotlin/qa/app/web"
    printf 'package qa.app;\n\npublic class Api {\n    public static final String ITEMS = "/%s/items";\n\n    public static final class Nested {\n        public static final String ALL = ITEMS + "/all";\n    }\n}\n' "$module" > "$module_src/java/qa/app/Api.java"
    # In no file of their name.
    printf 'package qa.app\n\nconst val TOP = "/%s/top"\n\nobject Shared {\n    const val DEEP = "$TOP/deep"\n}\n' "$module" > "$module_src/kotlin/qa/app/Constants.kt"
    cat > "$module_src/java/qa/app/web/JavaController.java" <<'JAVA'
package qa.app.web;

import qa.app.Api;
import qa.app.ConstantsKt;
import qa.app.Shared;

@RestController
@RequestMapping("/java")
public class JavaController {
    @GetMapping(Api.ITEMS)
    public String items() { return ""; }

    @GetMapping(Api.Nested.ALL)
    public String all() { return ""; }

    @GetMapping(ConstantsKt.TOP)
    public String top() { return ""; }

    @GetMapping(Shared.DEEP)
    public String deep() { return ""; }
}

@RestController
@RequestMapping("/heir")
class HeirController extends Api {
    @GetMapping(ITEMS)
    public String items() { return ""; }
}
JAVA
    cat > "$module_src/kotlin/qa/app/web/KotlinController.kt" <<'KOTLIN'
package qa.app.web

import qa.app.Api
import qa.app.Shared
import qa.app.TOP

@RestController
@RequestMapping("/kotlin")
class KotlinController {
    @GetMapping("${Api.ITEMS}/a")
    fun items() = ""

    @GetMapping(TOP)
    fun top() = ""

    @GetMapping(Shared.DEEP)
    fun deep() = ""
}
KOTLIN
done
module_routes() {
    scratch_rows "MATCH (e:Entity {repo_name: '$MODULES_REPO', kind: 'http_endpoint'}) WITH split(e.file_path, '/')[0] + ' ' + split(e.name, ' ')[1] AS route RETURN route ORDER BY route"
}
modules_expected() {
    local module
    for module in "$@"; do
        printf '%s /heir/%s/items,%s /java/%s/items,%s /java/%s/items/all,%s /java/%s/top,%s /java/%s/top/deep,%s /kotlin/%s/items/a,%s /kotlin/%s/top,%s /kotlin/%s/top/deep\n' \
            $(for _ in 1 2 3 4 5 6 7 8; do echo "$module $module"; done)
    done | paste -sd, -
}
MODULES_EXPECTED="$(modules_expected billing orders)"
scratch_expect_every_run "$MODULES_SCRATCH" "$MODULES_REPO" module_routes "$MODULES_EXPECTED" \
    orders/src/main/java/qa/app/web/JavaController.java orders/src/main/kotlin/qa/app/web/KotlinController.kt \
    billing/src/main/java/qa/app/Api.java billing/src/main/kotlin/qa/app/Constants.kt
# The constants of a module are in the same run as the routes of the other.
for file in billing/src/main/java/qa/app/Api.java billing/src/main/kotlin/qa/app/Constants.kt \
    orders/src/main/java/qa/app/web/JavaController.java orders/src/main/kotlin/qa/app/web/KotlinController.kt; do
    printf '// edited\n' >> "$MODULES_SCRATCH/$file"
done
scratch_index "$MODULES_SCRATCH" "$MODULES_REPO"
scratch_expect "$(module_routes)" "$MODULES_EXPECTED" "the routes after editing the constants of a module and the controllers of the other"
rm -rf "$MODULES_SCRATCH"
echo -e "${GREEN}✓ Api.ITEMS, Shared.DEEP and TOP are those of the module of the route${NC}"

# The `<` of a regular expression starts no unknown part of a constant (issue
# #288), even when what follows it is the name of another one (issue #294).
echo ""
echo "Scratch: a route is built from a constant holding a regular expression (#288, #294)..."
REGEX_SCRATCH="$(mktemp -d)"
REGEX_REPO="java_scratch_regex_e2e_repo"
cat > "$REGEX_SCRATCH/Paths.java" <<'JAVA'
package qa.regex;

public final class Paths {
    public static final String FILE = "/files/{path: ((?<=/).*)?}";
    public static final String NUMBER = "/numbers/{id: (?<number>[0-9]+)}" + FILE;
    public static final String PICKED = "/{sel: [<Canary.A>]+}" + Canary.TAIL;
}
JAVA
printf 'package qa.regex;\n\npublic final class Canary {\n    public static final String A = "}/leak";\n    public static final String TAIL = "/{in: <Canary.A>}/of";\n}\n' > "$REGEX_SCRATCH/Canary.java"
cat > "$REGEX_SCRATCH/BrowseResource.java" <<'JAVA'
package qa.regex;

@Path(BrowseResource.URI)
public class BrowseResource {
    private static final String SEGMENT = "{noop: (/)?}{path: ((?<!/).*)?}";
    public static final String URI = "/browse/{name}" + SEGMENT;

    @GET
    public String own() { return ""; }

    @GET
    @Path(Paths.NUMBER + "/of")
    public String foreign() { return ""; }

    @GET
    @Path(Paths.PICKED)
    public String picked() { return ""; }
}
JAVA
printf 'package qa.regex\n\nconst val TAIL = "{tail: (?<=/)[^<>]+}"\n\n@Path("/kotlin/" + TAIL + Paths.FILE)\nclass KotlinResource {\n    @GET\n    fun get() = ""\n}\n' > "$REGEX_SCRATCH/KotlinResource.kt"
regex_routes() {
    scratch_endpoints "$REGEX_REPO"
}
scratch_expect_every_run "$REGEX_SCRATCH" "$REGEX_REPO" regex_routes \
    "GET /browse/{name}{noop}{path},GET /browse/{name}{noop}{path}/numbers/{id}/files/{path}/of,GET /browse/{name}{noop}{path}/{sel}/{in}/of,GET /kotlin/{tail}/files/{path}" \
    BrowseResource.java KotlinResource.kt
rm -rf "$REGEX_SCRATCH"
echo -e "${GREEN}✓ A constant with (?<=/), (?<number>...) or [<Canary.A>] gives the route its path${NC}"

# Test 78: an inherited call binds to the base class of the caller's own
# package (issue #118). Two packages per JVM language declare Base, Mid and
# Page with the same names; each Page.head calls the inherited title(), bare
# and through this. The pages are then re-indexed alone: both runs must give
# the same callers.
echo ""
echo "Test 78: inherited calls bind to the caller's own package, never a same-named base elsewhere (#118)..."
JVM_SCRATCH="$(mktemp -d)"
JVM_SCRATCH_REPO="java_scratch_inherited_e2e_repo"
for p in one two; do
    mkdir -p "$JVM_SCRATCH/java/$p" "$JVM_SCRATCH/kotlin/$p" "$JVM_SCRATCH/groovy/$p"
    printf 'package qa.j%s;\n\npublic class Base {\n    public String title() { return "b"; }\n}\n' $p > "$JVM_SCRATCH/java/$p/Base.java"
    printf 'package qa.j%s;\n\npublic class Mid extends Base {\n}\n' $p > "$JVM_SCRATCH/java/$p/Mid.java"
    printf 'package qa.j%s;\n\npublic class Page extends Mid {\n    public String head() { return title(); }\n    public String head2() { return this.title(); }\n}\n' $p > "$JVM_SCRATCH/java/$p/Page.java"
    printf 'package qa.k%s\n\nopen class Base {\n    fun title(): String = "b"\n}\n' $p > "$JVM_SCRATCH/kotlin/$p/Base.kt"
    printf 'package qa.k%s\n\nclass Page : Base() {\n    fun head(): String = title()\n}\n' $p > "$JVM_SCRATCH/kotlin/$p/Page.kt"
    printf 'package qa.g%s\n\nclass Base {\n    String title() { return "b" }\n}\n' $p > "$JVM_SCRATCH/groovy/$p/Base.groovy"
    printf 'package qa.g%s\n\nclass Page extends Base {\n    String head() { return title() }\n}\n' $p > "$JVM_SCRATCH/groovy/$p/Page.groovy"
done
# "<caller>-><callee>" for every CALLS edge, and "<child>-><parent>" for
# every EXTENDS edge of the scratch repository.
jvm_scratch_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: '$JVM_SCRATCH_REPO'})-[r:$1]->(b:Entity) WITH a.fqn + '->' + b.fqn AS x RETURN x ORDER BY x"
}
JVM_CALLS_EXPECTED="qa.gone.Page.head->qa.gone.Base.title,qa.gtwo.Page.head->qa.gtwo.Base.title,qa.jone.Page.head->qa.jone.Base.title,qa.jone.Page.head2->qa.jone.Base.title,qa.jtwo.Page.head->qa.jtwo.Base.title,qa.jtwo.Page.head2->qa.jtwo.Base.title,qa.kone.Page.head->qa.kone.Base.title,qa.ktwo.Page.head->qa.ktwo.Base.title"
JVM_EXTENDS_EXPECTED="qa.gone.Page->qa.gone.Base,qa.gtwo.Page->qa.gtwo.Base,qa.jone.Mid->qa.jone.Base,qa.jone.Page->qa.jone.Mid,qa.jtwo.Mid->qa.jtwo.Base,qa.jtwo.Page->qa.jtwo.Mid,qa.kone.Page->qa.kone.Base,qa.ktwo.Page->qa.ktwo.Base"
scratch_index "$JVM_SCRATCH" "$JVM_SCRATCH_REPO" --clean
scratch_expect "$(jvm_scratch_edges CALLS)" "$JVM_CALLS_EXPECTED" "CALLS after a full index"
scratch_expect "$(jvm_scratch_edges EXTENDS)" "$JVM_EXTENDS_EXPECTED" "EXTENDS after a full index"
for p in one two; do
    for touched in java/$p/Page.java kotlin/$p/Page.kt groovy/$p/Page.groovy; do
        printf '\n// touched\n' >> "$JVM_SCRATCH/$touched"
    done
done
scratch_index "$JVM_SCRATCH" "$JVM_SCRATCH_REPO"
scratch_expect "$(jvm_scratch_edges CALLS)" "$JVM_CALLS_EXPECTED" "CALLS after re-indexing the pages alone"
scratch_expect "$(jvm_scratch_edges EXTENDS)" "$JVM_EXTENDS_EXPECTED" "EXTENDS after re-indexing the pages alone"
for p in one two; do
    for lang in j k g; do
        scratch_expect "$(scratch_callers "qa.$lang$p.Base.title" "$JVM_SCRATCH_REPO")" \
            "$([ $lang = j ] && echo head,head2 || echo head)" "callers of qa.$lang$p.Base.title"
    done
done
rm -rf "$JVM_SCRATCH"
echo -e "${GREEN}✓ Each Page.head calls its own package's Base.title (Java, Kotlin, Groovy; full and incremental)${NC}"

# Test 79: a member of a nested class is enclosed by the innermost class and
# its FQN carries every class around it, so super/this/bare calls walk the
# nested class's own base (issue #115). The bases sit in another file, and
# Outer.java is then re-indexed alone: both runs must agree.
echo ""
echo "Test 79: members of nested classes take the innermost class (#115)..."
NEST_SCRATCH="$(mktemp -d)"
NEST_REPO="java_scratch_nested_e2e_repo"
mkdir -p "$NEST_SCRATCH/qa"
printf 'package qa;\n\nclass OuterBase {\n    void run() { }\n}\n\nclass WorkerBase {\n    void run() { }\n    void log() { }\n}\n' > "$NEST_SCRATCH/qa/Bases.java"
cat > "$NEST_SCRATCH/qa/Outer.java" <<'JAVA'
package qa;

public class Outer extends OuterBase {
    void top() { run(); }

    static class Worker extends WorkerBase {
        void execute() {
            super.run();
            this.log();
            log();
        }

        static class Deep {
            void dive() { }
        }
    }
}
JAVA
NEST_MEMBERS_EXPECTED="qa.Outer.Worker.Deep.dive|Deep,qa.Outer.Worker.Deep|Worker,qa.Outer.Worker.execute|Worker,qa.Outer.Worker|Outer,qa.Outer.top|Outer"
NEST_EDGES_EXPECTED="qa.Outer CONTAINS qa.Outer.Worker,qa.Outer CONTAINS qa.Outer.top,qa.Outer.Worker CONTAINS qa.Outer.Worker.Deep,qa.Outer.Worker CONTAINS qa.Outer.Worker.execute,qa.Outer.Worker.Deep CONTAINS qa.Outer.Worker.Deep.dive,qa.Outer.Worker.execute CALLS qa.WorkerBase.log,qa.Outer.Worker.execute CALLS qa.WorkerBase.run,qa.Outer.top CALLS qa.OuterBase.run"
nest_members() {
    scratch_rows "MATCH (e:Entity {repo_name: '$NEST_REPO'}) WHERE e.name IN ['top', 'Worker', 'execute', 'Deep', 'dive'] WITH e.fqn + '|' + coalesce(e.enclosing_class, '') AS x RETURN x ORDER BY x"
}
nest_edges() {
    scratch_edges "$NEST_REPO" "CALLS|CONTAINS" "a.file_path = 'qa/Outer.java'"
}
scratch_index "$NEST_SCRATCH" "$NEST_REPO" --clean
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class after a full index"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after a full index"
printf '\n// touched\n' >> "$NEST_SCRATCH/qa/Outer.java"
scratch_index "$NEST_SCRATCH" "$NEST_REPO"
scratch_expect "$(nest_members)" "$NEST_MEMBERS_EXPECTED" "FQN|enclosing class after re-indexing Outer.java alone"
scratch_expect "$(nest_edges)" "$NEST_EDGES_EXPECTED" "CALLS and CONTAINS after re-indexing Outer.java alone"
rm -rf "$NEST_SCRATCH"
echo -e "${GREEN}✓ Outer.Worker.execute is enclosed by Worker and calls WorkerBase.run and WorkerBase.log${NC}"

# Test 80: a receiver typed Outer.Zeta binds within the member type of the
# Outer the caller imports, never a same-named Outer.Zeta of another package
# (issue #126): a field, a var initialized by `new Outer.Zeta()`, a call
# on `new Outer.Zeta()` itself (knot-server#55), and a method only the
# other package's Zeta declares; `extends Outer.Zeta` likewise. The caller, then the imported Outer, are re-indexed alone:
# every run must agree.
echo ""
echo "Test 80: a receiver typed Outer.Zeta binds through the imported Outer (#126)..."
MEMBER_SCRATCH="$(mktemp -d)"
MEMBER_REPO="java_scratch_member_type_e2e_repo"
mkdir -p "$MEMBER_SCRATCH/qa/alpha" "$MEMBER_SCRATCH/qa/zed" "$MEMBER_SCRATCH/qa/client"
printf 'package qa.alpha;\n\npublic class Outer {\n    public static class Zeta {\n        public void execute() { }\n\n        public void stop() { }\n    }\n}\n' > "$MEMBER_SCRATCH/qa/alpha/Outer.java"
printf 'package qa.zed;\n\npublic class Outer {\n    public static class Zeta {\n        public void execute() { }\n    }\n}\n' > "$MEMBER_SCRATCH/qa/zed/Outer.java"
cat > "$MEMBER_SCRATCH/qa/client/Client.java" <<'JAVA'
package qa.client;

import qa.zed.Outer;

public class Client {
    private Outer.Zeta zeta;

    public void viaField() { zeta.execute(); }

    public void viaVar() {
        var z = new Outer.Zeta();
        z.execute();
    }

    public void viaNew() { new Outer.Zeta().execute(); }

    public void viaMissing() { zeta.stop(); }
}
JAVA
printf 'package qa.client;\n\nimport qa.zed.Outer;\n\npublic class Sub extends Outer.Zeta {\n}\n' > "$MEMBER_SCRATCH/qa/client/Sub.java"
MEMBER_EXPECTED="qa.client.Client.viaField CALLS qa.zed.Outer.Zeta.execute,qa.client.Client.viaNew CALLS qa.zed.Outer.Zeta,qa.client.Client.viaNew CALLS qa.zed.Outer.Zeta.execute,qa.client.Client.viaVar CALLS qa.zed.Outer.Zeta,qa.client.Client.viaVar CALLS qa.zed.Outer.Zeta.execute,qa.client.Sub EXTENDS qa.zed.Outer.Zeta"
member_calls() {
    scratch_edges "$MEMBER_REPO" "CALLS|EXTENDS" "a.file_path STARTS WITH 'qa/client/'"
}
scratch_index "$MEMBER_SCRATCH" "$MEMBER_REPO" --clean
scratch_expect "$(member_calls)" "$MEMBER_EXPECTED" "CALLS and EXTENDS from qa/client after a full index"
printf '\n// touched\n' >> "$MEMBER_SCRATCH/qa/client/Client.java"
scratch_index "$MEMBER_SCRATCH" "$MEMBER_REPO"
scratch_expect "$(member_calls)" "$MEMBER_EXPECTED" "CALLS and EXTENDS from qa/client after re-indexing Client.java alone"
printf '\n// touched\n' >> "$MEMBER_SCRATCH/qa/zed/Outer.java"
scratch_index "$MEMBER_SCRATCH" "$MEMBER_REPO"
scratch_expect "$(member_calls)" "$MEMBER_EXPECTED" "CALLS and EXTENDS from qa/client after re-indexing qa/zed/Outer.java alone"
scratch_expect "$(scratch_callers qa.zed.Outer.Zeta.execute "$MEMBER_REPO")" "viaField,viaNew,viaVar" "callers of qa.zed.Outer.Zeta.execute"
scratch_expect "$(scratch_callers qa.alpha.Outer.Zeta.execute "$MEMBER_REPO")" "" "callers of qa.alpha.Outer.Zeta.execute"
rm -rf "$MEMBER_SCRATCH"
echo -e "${GREEN}✓ zeta.execute() and new Outer.Zeta().execute() call qa.zed.Outer.Zeta.execute, new Outer.Zeta() creates a qa.zed.Outer.Zeta, zeta.stop() binds to nothing, Sub extends qa.zed.Outer.Zeta${NC}"

# A custom annotation type (`public @interface CacheEvict`) is indexed as an
# interface, and the method it annotates references it, so `knot callers`
# answers for "CacheEvict" and "@CacheEvict" alike (issue #161).
echo ""
echo "Scratch: knot callers finds the uses of a custom annotation (#161)..."
ANNOT_SCRATCH="$(mktemp -d)"
ANNOT_REPO="java_scratch_annotation_e2e_repo"
mkdir -p "$ANNOT_SCRATCH/qa"
printf 'package qa;\n\npublic @interface CacheEvict {\n    String value() default "";\n}\n' > "$ANNOT_SCRATCH/qa/CacheEvict.java"
printf 'package qa;\n\npublic class Repo {\n    @CacheEvict("users")\n    public void clearUsers() {\n    }\n}\n' > "$ANNOT_SCRATCH/qa/Repo.java"
scratch_index "$ANNOT_SCRATCH" "$ANNOT_REPO" --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$ANNOT_REPO', name: 'CacheEvict'}) RETURN e.kind + ' ' + e.fqn")" "interface qa.CacheEvict" "the annotation type entity"
for query in CacheEvict @CacheEvict; do
    scratch_expect "$("$KNOT_CLI_BIN" callers "$query" -r "$ANNOT_REPO" -o json 2>/dev/null | jq -r '[.references[]? | "\(.kind) \(.name)"] | sort | join(",")')" \
        "class Repo,method clearUsers" "references of $query"
done
rm -rf "$ANNOT_SCRATCH"
echo -e "${GREEN}✓ knot callers CacheEvict and @CacheEvict list qa.Repo.clearUsers${NC}"

# Test 81: an enum implements its interfaces as a class does (issue #220).
echo ""
echo "Test 81: a Java enum implements its interfaces (#220)..."
ENUM_SCRATCH="$(mktemp -d)"
ENUM_REPO="java_scratch_enum_e2e_repo"
printf 'package qa;\n\npublic interface Priced {\n    int price();\n}\n' > "$ENUM_SCRATCH/Priced.java"
cat > "$ENUM_SCRATCH/Plan.java" <<'JAVA'
package qa;

public enum Plan implements Priced {
    FREE;

    @Override
    public int price() {
        return 1;
    }
}
JAVA
enum_edges() {
    scratch_edges "$ENUM_REPO" "IMPLEMENTS|OVERRIDES"
}
scratch_expect_every_run "$ENUM_SCRATCH" "$ENUM_REPO" enum_edges \
    "qa.Plan IMPLEMENTS qa.Priced,qa.Plan.price OVERRIDES qa.Priced.price" Plan.java Priced.java
rm -rf "$ENUM_SCRATCH"
echo -e "${GREEN}✓ Plan implements Priced and Plan.price overrides Priced.price${NC}"

# Test 82: a super call starts above the class, or at the interface or above
# the enclosing class it names, never at the override around it. One whose
# superclass is not indexed calls nothing, whatever type declares the method
# (issue #221).
echo ""
echo "Test 82: super.m() calls the method above the class (#221)..."
SUPER_SCRATCH="$(mktemp -d)"
SUPER_REPO="java_scratch_super_e2e_repo"
printf 'package qa;\n\npublic class Base {\n    public void save() { }\n}\n' > "$SUPER_SCRATCH/Base.java"
printf 'package qa;\n\npublic class Task {\n    public void save() { }\n}\n' > "$SUPER_SCRATCH/Task.java"
printf 'package qa;\n\npublic class Pipe {\n    public void close() { }\n}\n' > "$SUPER_SCRATCH/Pipe.java"
for side in Left Right; do
    printf 'package qa;\n\npublic interface %s {\n    default void log() { }\n}\n' "$side" > "$SUPER_SCRATCH/$side.java"
done
cat > "$SUPER_SCRATCH/Doc.java" <<'JAVA'
package qa;

public class Doc extends Base implements Left, Right {
    @Override
    public void save() {
        super.save();
    }

    @Override
    public void log() {
        Right.super.log();
    }

    class Row extends Task {
        void flush() {
            super.save();
            Doc.super.save();
        }
    }
}
JAVA
cat > "$SUPER_SCRATCH/Own.java" <<'JAVA'
package qa;

import java.io.FilterInputStream;

public class Own extends FilterInputStream {
    @Override
    public void close() {
        super.close();
    }
}
JAVA
super_calls() {
    scratch_edges "$SUPER_REPO" CALLS
}
scratch_expect_every_run "$SUPER_SCRATCH" "$SUPER_REPO" super_calls \
    "qa.Doc.Row.flush CALLS qa.Base.save,qa.Doc.Row.flush CALLS qa.Task.save,qa.Doc.log CALLS qa.Right.log,qa.Doc.save CALLS qa.Base.save" \
    Doc.java Base.java
rm -rf "$SUPER_SCRATCH"
echo -e "${GREEN}✓ super.save(), Right.super.log() and Doc.super.save() bind above Doc, Own's super.close() to nothing${NC}"

# Test 83: an annotation or a type written with its package is that one, not
# the one of the same name the file imports (issue #229).
echo ""
echo "Test 83: @qa.ann.Audit is not the imported qa.other.Audit (#229)..."
QUAL_SCRATCH="$(mktemp -d)"
QUAL_REPO="java_scratch_qualified_e2e_repo"
mkdir -p "$QUAL_SCRATCH/ann" "$QUAL_SCRATCH/other" "$QUAL_SCRATCH/app"
for package in ann other; do
    printf 'package qa.%s;\n\npublic @interface Audit {\n}\n' "$package" > "$QUAL_SCRATCH/$package/Audit.java"
    printf 'package qa.%s;\n\npublic class User {\n}\n' "$package" > "$QUAL_SCRATCH/$package/User.java"
done
cat > "$QUAL_SCRATCH/app/Jobs.java" <<'JAVA'
package qa.app;

import qa.other.Audit;
import qa.other.User;

public class Jobs {
    @qa.ann.Audit
    void qualified() { }

    @Audit
    void imported() { }

    void typed(qa.ann.User user) { }
}
JAVA
qualified_references() {
    scratch_edges "$QUAL_REPO" REFERENCES "a.kind = 'method'"
}
scratch_expect_every_run "$QUAL_SCRATCH" "$QUAL_REPO" qualified_references \
    "qa.app.Jobs.imported REFERENCES qa.other.Audit,qa.app.Jobs.qualified REFERENCES qa.ann.Audit,qa.app.Jobs.typed REFERENCES qa.ann.User" \
    app/Jobs.java ann/Audit.java
rm -rf "$QUAL_SCRATCH"
echo -e "${GREEN}✓ qualified and typed reference the types of qa.ann, imported the one of qa.other${NC}"

# Test 84: billing, orders and shop/api each declare a qa.Service, over a
# superclass and an interface of their own: the Page of a module uses that of
# its module, and the one of shop/web that of shop/api, the nearest (issue
# #289).
echo ""
echo "Test 84: a module uses the class it declares, not that of another module with its name (#289)..."
MODULES_SCRATCH="$(mktemp -d)"
MODULES_REPO="java_scratch_modules_e2e_repo"
module_page() { # <module>
    mkdir -p "$MODULES_SCRATCH/$1/src"
    printf 'package qa;\n\npublic class Page {\n    private Service service;\n\n    void save() { service.save(); }\n\n    void refresh() { service.refresh(); }\n}\n' > "$MODULES_SCRATCH/$1/src/Page.java"
}
MODULES_EXPECTED=""
for module in billing:BillingBase orders:OrdersBase shop/api:ShopBase; do
    base="${module#*:}"
    module="${module%:*}"
    src="$module/src"
    module_page "$module"
    printf 'package qa;\n\npublic class %s {\n    public void refresh() { }\n}\n' "$base" > "$MODULES_SCRATCH/$src/$base.java"
    printf 'package qa;\n\npublic interface Store {\n    void put();\n}\n' > "$MODULES_SCRATCH/$src/Store.java"
    printf 'package qa;\n\npublic class Service extends %s implements Store {\n    public void save() { }\n\n    public void put() { }\n}\n' "$base" > "$MODULES_SCRATCH/$src/Service.java"
    MODULES_EXPECTED+="$src/Page.java#refresh CALLS $src/$base.java#refresh,"
    MODULES_EXPECTED+="$src/Page.java#save CALLS $src/Service.java#save,"
    MODULES_EXPECTED+="$src/Service.java#Service EXTENDS $src/$base.java#$base,"
    MODULES_EXPECTED+="$src/Service.java#Service IMPLEMENTS $src/Store.java#Store,"
    MODULES_EXPECTED+="$src/Service.java#put OVERRIDES $src/Store.java#put,"
done
module_page shop/web
MODULES_EXPECTED+="shop/web/src/Page.java#refresh CALLS shop/api/src/ShopBase.java#refresh,"
MODULES_EXPECTED+="shop/web/src/Page.java#save CALLS shop/api/src/Service.java#save"
module_edges() {
    scratch_file_edges "$MODULES_REPO" "CALLS|EXTENDS|IMPLEMENTS|OVERRIDES"
}
scratch_expect_every_run "$MODULES_SCRATCH" "$MODULES_REPO" module_edges "$MODULES_EXPECTED" \
    orders/src/Page.java orders/src/Service.java shop/web/src/Page.java
scratch_expect "$("$KNOT_CLI_BIN" callers qa.OrdersBase.refresh -r "$MODULES_REPO" -o json 2>/dev/null | jq -r '[.calls[]?.file_path] | join(",")')" \
    "orders/src/Page.java" "callers of qa.OrdersBase.refresh"
rm -rf "$MODULES_SCRATCH"
echo -e "${GREEN}✓ Each Page calls and each Service extends, implements and overrides what its module declares${NC}"

# Step 5: Summarize
echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Java E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated Java features:"
echo "  ✓ Java class discovery (UserService)"
echo "  ✓ Java package FQN resolution (com.example.knot.test.*)"
echo "  ✓ Java FQN field-access resolution (ChatMemory.add)"
echo "  ✓ Java method signature search (registerUser(String...))"
echo "  ✓ Java class IMPLEMENTS interface (LoggingHandler → MessageHandler)"
echo "  ✓ Java records are classes with IMPLEMENTS and OVERRIDES edges (#75)"
echo "  ✓ Route constants from Java static imports resolve (#80)"
echo "  ✓ Each controller of a file names its own constants, or those it inherits (#283)"
echo "  ✓ Route constants of a type nested in another file resolve (#284)"
echo "  ✓ Route constants built from those of a third file resolve (#286)"
echo "  ✓ A route takes the constants of its own module (#287)"
echo "  ✓ Route constants holding a regular expression resolve (#288, #294)"
echo "  ✓ Java class IMPLEMENTS interface (UserRepository → Repository)"
echo "  ✓ Java class EXTENDS class (AdminUser → User)"
echo "  ✓ Java interface EXTENDS interface (AuditableRepository → Repository)"
echo "  ✓ Java anonymous class interface implementation"
echo "  ✓ Java interface search (MessageHandler)"
echo "  ✓ Recall ranking (doc-less method definition reaches the top slots)"
echo "  ✓ Calls through interface-typed fields (any field name, this., method refs)"
echo "  ✓ Annotated types keep their FQN and link OVERRIDES (@Service, @Repository)"
echo "  ✓ Interface calls never bind to an implementation containing the interface name"
echo "  ✓ Dispatched calls in both directions, siblings excluded"
echo "  ✓ OVERRIDES match overloads by arity and parameter types (generics included)"
echo "  ✓ Search caller summary matches find_callers (homonyms, dispatched calls)"
echo "  ✓ Overload disambiguation stays within the receiver class and its supertypes"
echo "  ✓ Calls on JDK / third-party types never bind to repo homonyms"
echo "  ✓ Same-named types in different packages resolve through imports and package"
echo "  ✓ Inherited calls bind to the base class of the caller's own package (#118)"
echo "  ✓ Members of nested classes take the innermost class (#115)"
echo "  ✓ Receivers typed Outer.Inner bind through the imported Outer (#126)"
echo "  ✓ Enums implement their interfaces (#220)"
echo "  ✓ super.m() calls the method above the class (#221)"
echo "  ✓ Annotations and types written with their package keep it (#229)"
echo "  ✓ Classes of one name in several modules are told apart (#289)"
echo "  ✓ HTTP endpoint catalogue (JAX-RS, Spring MVC) routed to handlers"
echo "  ✓ One overload addressable by its parameter list (Foo.bar(int, int))"
echo "  ✓ Untyped (var) receivers bind by name only with package/import evidence"
echo "  ✓ Compact find_callers answers: test callers counted, include_tests lists them, imports folded"
echo ""

exit 0
