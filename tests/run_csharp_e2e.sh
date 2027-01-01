#!/usr/bin/env bash
# E2E Integration Test Script for C# Language Support in knot
#
# 48 assertions as specified in docs/specs/csharp_reference_extraction_fix_plan.md §5.3 and find_callers_target_resolution_plan.md.
# Tests class/interface/struct/record/enum/method/property/delegate/event/indexer/
# operator/local-function/constructor extraction, FQN construction across
# file-scoped and block-form namespaces, EXTENDS/IMPLEMENTS/CALLS/REFERENCES/
# CONTAINS/OVERRIDES edges, XML doc comments, attributes, semantic search, and
# find_callers impact analysis.
#
# Usage: ./tests/run_csharp_e2e.sh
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
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/csharp"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_csharp_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_csharp_e2e_test"
REPO_NAME="csharp_e2e_test_repo"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export NEO4J_URI
export NEO4J_USER
export NEO4J_PASSWORD

source "$SCRIPT_DIR/lib/assert_neo4j_relationships.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot C# E2E Integration Test${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?
    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}C# E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi
    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi
    echo -e "\n${YELLOW}Cleaning up C# E2E test environment...${NC}"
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
    echo -e "${YELLOW}[1/5] Starting Docker containers for C# E2E test...${NC}"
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
echo -e "${YELLOW}[3/5] Indexing C# fixture files...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

echo "Running indexer for C# files..."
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

echo -e "${GREEN}✓ C# files indexed${NC}"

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

# Helper for MCP invocation (returns last line of stdout)
invoke_mcp() {
    local request="$1"
    echo "$request" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1
}

# Helper for CLI invocation
invoke_cli() {
    "$KNOT_CLI_BIN" "$@" 2>/dev/null
}

# Helper to retry search until Qdrant returns the expected token
retry_match() {
    local expected="$1"; shift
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

# ─────────────────────────────────────────────────────────────────────────────
# A · Entity extraction
# ─────────────────────────────────────────────────────────────────────────────

# A1: csharp_class UserService found in Services/UserService.cs
echo ""
echo "A1. csharp_class UserService in Services/UserService.cs..."
A1_FILE="Services/UserService.cs"
A1_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$A1_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"
A1_MCP=$(invoke_mcp "$A1_REQUEST")
A1_CLI=$(invoke_cli explore "$A1_FILE" -r "$REPO_NAME")
if echo "$A1_MCP" | grep -q "UserService" && echo "$A1_CLI" | grep -q "UserService"; then
    echo -e "${GREEN}✓ A1. csharp_class UserService found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ A1. csharp_class UserService not found${NC}"
    FAILURES=$((FAILURES + 1))
fi

# A2: csharp_interface IRepository found in Domain/IRepository.cs
echo ""
echo "A2. csharp_interface IRepository in Domain/IRepository.cs..."
A2_FILE="Domain/IRepository.cs"
A2_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$A2_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"
A2_MCP=$(invoke_mcp "$A2_REQUEST")
A2_CLI=$(invoke_cli explore "$A2_FILE" -r "$REPO_NAME")
if echo "$A2_MCP" | grep -q "IRepository" && echo "$A2_CLI" | grep -q "IRepository"; then
    echo -e "${GREEN}✓ A2. csharp_interface IRepository found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ A2. csharp_interface IRepository not found${NC}"
    FAILURES=$((FAILURES + 1))
fi

# A3: csharp_method GetUserAsync found
echo ""
echo "A3. csharp_method GetUserAsync found..."
assert_cypher_exists "A3. csharp_method GetUserAsync" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_method' AND e.name = 'GetUserAsync' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A4: csharp_property ServiceLabel found, and not reported as a field
echo ""
echo "A4. csharp_property ServiceLabel (not reported as field)..."
assert_cypher_exists "A4a. csharp_property ServiceLabel exists" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_property' AND e.name = 'ServiceLabel' AND e.repo_name = '$REPO_NAME' RETURN count(e)"
assert_cypher_count "A4b. No csharp_field ServiceLabel" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_field' AND e.name = 'ServiceLabel' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "0"

# A5: csharp_record UserDto found
echo ""
echo "A5. csharp_record UserDto..."
assert_cypher_exists "A5. csharp_record UserDto" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_record' AND e.name = 'UserDto' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A6: csharp_struct Point found
echo ""
echo "A6. csharp_struct Point..."
assert_cypher_exists "A6. csharp_struct Point" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_struct' AND e.name = 'Point' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A7: csharp_enum UserStatus found
echo ""
echo "A7. csharp_enum UserStatus..."
assert_cypher_exists "A7. csharp_enum UserStatus" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_enum' AND e.name = 'UserStatus' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A8: csharp_delegate Notifier and csharp_event OnNotify found in Legacy/OldStyle.cs
echo ""
echo "A8. csharp_delegate Notifier and csharp_event OnNotify in Legacy/OldStyle.cs..."
A8_FILE="Legacy/OldStyle.cs"
A8_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$A8_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"
A8_MCP=$(invoke_mcp "$A8_REQUEST")
A8_CLI=$(invoke_cli explore "$A8_FILE" -r "$REPO_NAME")
if echo "$A8_MCP" | grep -q "Notifier" && echo "$A8_CLI" | grep -q "Notifier"; then
    echo -e "${GREEN}✓ A8a. csharp_delegate Notifier found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ A8a. csharp_delegate Notifier not found${NC}"
    FAILURES=$((FAILURES + 1))
fi
if echo "$A8_MCP" | grep -q "OnNotify" && echo "$A8_CLI" | grep -q "OnNotify"; then
    echo -e "${GREEN}✓ A8b. csharp_event OnNotify found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ A8b. csharp_event OnNotify not found${NC}"
    FAILURES=$((FAILURES + 1))
fi

# A9: csharp_indexer and csharp_operator found in OldStyle
echo ""
echo "A9. csharp_indexer and csharp_operator in OldStyle..."
assert_cypher_exists "A9a. csharp_indexer in OldStyle.cs" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_indexer' AND e.file_path ENDS WITH 'OldStyle.cs' AND e.repo_name = '$REPO_NAME' RETURN count(e)"
assert_cypher_exists "A9b. csharp_operator in OldStyle.cs" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_operator' AND e.file_path ENDS WITH 'OldStyle.cs' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A10: csharp_class StringExtensions + csharp_method Slugify + csharp_local_function Normalize
echo ""
echo "A10. csharp_class StringExtensions, csharp_method Slugify, csharp_local_function Normalize..."
assert_cypher_exists "A10a. csharp_class StringExtensions" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_class' AND e.name = 'StringExtensions' AND e.repo_name = '$REPO_NAME' RETURN count(e)"
assert_cypher_exists "A10b. csharp_method Slugify" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_method' AND e.name = 'Slugify' AND e.repo_name = '$REPO_NAME' RETURN count(e)"
assert_cypher_exists "A10c. csharp_local_function Normalize" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_local_function' AND e.name = 'Normalize' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A11: csharp_constructor for UserService
echo ""
echo "A11. csharp_constructor for UserService..."
assert_cypher_exists "A11. csharp_constructor UserService" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_constructor' AND e.name = 'UserService' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# A12: Exact per-kind counts via assert_cypher_count — guards against double extraction
echo ""
echo "A12. Per-kind exact counts..."
assert_cypher_count "A12a. csharp_interface count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_interface' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "5"
assert_cypher_count "A12b. csharp_class count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_class' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "19"
assert_cypher_count "A12c. csharp_record count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_record' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "5"
assert_cypher_count "A12d. csharp_struct count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_struct' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12e. csharp_enum count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_enum' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "2"
assert_cypher_count "A12f. csharp_delegate count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_delegate' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12g. csharp_event count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_event' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12h. csharp_indexer count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_indexer' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12i. csharp_operator count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_operator' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12j. csharp_local_function count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_local_function' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "1"
assert_cypher_count "A12k. csharp_constructor count" \
    "MATCH (e:Entity) WHERE e.kind = 'csharp_constructor' AND e.repo_name = '$REPO_NAME' RETURN count(e) AS cnt" \
    "3"

# ─────────────────────────────────────────────────────────────────────────────
# B · FQN and namespaces
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "B13. fqn = 'MyApp.Services.UserService'..."
assert_cypher_exists "B13. file-scoped namespace FQN" \
    "MATCH (e:Entity) WHERE e.fqn = 'MyApp.Services.UserService' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

echo ""
echo "B14. fqn = 'MyApp.Services.UserService.GetUserAsync'..."
assert_cypher_exists "B14. method FQN under file-scoped namespace" \
    "MATCH (e:Entity) WHERE e.fqn = 'MyApp.Services.UserService.GetUserAsync' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

echo ""
echo "B15. fqn = 'MyApp.Legacy.Deep.OldStyle.Inner'..."
assert_cypher_exists "B15. nested block namespace + nested type FQN" \
    "MATCH (e:Entity) WHERE e.fqn = 'MyApp.Legacy.Deep.OldStyle.Inner' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

echo ""
echo "B16. fqn = 'MyApp.Domain.Container.Nested'..."
assert_cypher_exists "B16. type nested in type FQN" \
    "MATCH (e:Entity) WHERE e.fqn = 'MyApp.Domain.Container.Nested' AND e.repo_name = '$REPO_NAME' RETURN count(e)"

# ─────────────────────────────────────────────────────────────────────────────
# C · Relationships
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "C17. UserService -[:EXTENDS]-> BaseService..."
if assert_edge_exists "MyApp.Services.UserService" "MyApp.Services.BaseService" "EXTENDS"; then
    echo -e "${GREEN}✓ C17. UserService EXTENDS BaseService${NC}"
else
    echo -e "${RED}✗ C17. UserService EXTENDS BaseService missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C18. UserService -[:IMPLEMENTS]-> IUserService..."
if assert_edge_exists "MyApp.Services.UserService" "MyApp.Domain.IUserService" "IMPLEMENTS"; then
    echo -e "${GREEN}✓ C18. UserService IMPLEMENTS IUserService${NC}"
else
    echo -e "${RED}✗ C18. UserService IMPLEMENTS IUserService missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C19. UserRepository -[:IMPLEMENTS]-> IRepository (generic argument stripped)..."
if assert_edge_exists "MyApp.Infrastructure.UserRepository" "MyApp.Domain.IRepository" "IMPLEMENTS"; then
    echo -e "${GREEN}✓ C19. UserRepository IMPLEMENTS IRepository${NC}"
else
    echo -e "${RED}✗ C19. UserRepository IMPLEMENTS IRepository missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C20. IAdminRepository -[:EXTENDS]-> IRepository..."
if assert_edge_exists "MyApp.Domain.IAdminRepository" "MyApp.Domain.IRepository" "EXTENDS"; then
    echo -e "${GREEN}✓ C20. IAdminRepository EXTENDS IRepository${NC}"
else
    echo -e "${RED}✗ C20. IAdminRepository EXTENDS IRepository missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C21. Point (struct) never extends — zero outgoing EXTENDS edges..."
# The base entry `IEquatable<Point>` resolves to a .NET BCL type that is not
# an entity in the fixture graph, so no IMPLEMENTS edge can be materialised
# (edges only exist between indexed entities). The §3.3 heuristic's testable
# contract here is the negative half: a struct_declaration maps every base
# entry to IMPLEMENTS and none to EXTENDS. Positive IMPLEMENTS coverage for
# in-repo interfaces is asserted by C19/C20.
POINT_EXTENDS_COUNT=$(neo4j_query_rows \
    "MATCH (a:Entity)-[:EXTENDS]->(b) WHERE a.fqn = 'MyApp.Domain.Point' AND a.repo_name = '$REPO_NAME' RETURN count(b)" | tr -d ' "')
POINT_EXTENDS_COUNT=${POINT_EXTENDS_COUNT:-0}
if [ "$POINT_EXTENDS_COUNT" = "0" ]; then
    echo -e "${GREEN}✓ C21. Point has zero EXTENDS edges (struct never extends)${NC}"
else
    echo -e "${RED}✗ C21. Point has $POINT_EXTENDS_COUNT EXTENDS edges — struct must never extend${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C22. UserService.GetUserAsync -[:CALLS]-> UserRepository.FindByIdAsync..."
if assert_edge_exists "MyApp.Services.UserService.GetUserAsync" "MyApp.Infrastructure.UserRepository.FindByIdAsync" "CALLS"; then
    echo -e "${GREEN}✓ C22. UserService.GetUserAsync CALLS UserRepository.FindByIdAsync${NC}"
else
    echo -e "${RED}✗ C22. UserService.GetUserAsync CALLS UserRepository.FindByIdAsync missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C23. new UserDto(...) redirects to constructor..."
# The CALLS target should be the UserDto constructor (resolved via
# redirect_class_call_to_constructor). Without the fixture project we expect
# the constructor to exist (A11 covers a different ctor; we assert here that
# at least one CALLS edge from GetUserAsync targets a UserDto constructor or
# record candidate).
USERDTO_CTOR_COUNT=$(neo4j_query_rows \
    "MATCH (a:Entity)-[:CALLS]->(b:Entity) WHERE a.fqn = 'MyApp.Services.UserService.GetUserAsync' AND (b.kind = 'csharp_constructor' AND b.name = 'UserDto' OR b.kind = 'csharp_record' AND b.name = 'UserDto') AND a.repo_name = '$REPO_NAME' RETURN count(b)" | tr -d ' "')
USERDTO_CTOR_COUNT=${USERDTO_CTOR_COUNT:-0}
if [ "$USERDTO_CTOR_COUNT" -gt 0 ]; then
    echo -e "${GREEN}✓ C23. new UserDto(...) redirected to constructor ($USERDTO_CTOR_COUNT)${NC}"
else
    echo -e "${RED}✗ C23. new UserDto(...) did not resolve to a constructor${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C24. UserService.GetUserAsync -[:REFERENCES]-> UserDto..."
if assert_edge_exists "MyApp.Services.UserService.GetUserAsync" "MyApp.Domain.UserDto" "REFERENCES"; then
    echo -e "${GREEN}✓ C24. UserService.GetUserAsync REFERENCES UserDto${NC}"
else
    echo -e "${RED}✗ C24. UserService.GetUserAsync REFERENCES UserDto missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "C25. UserService -[:CONTAINS]-> UserService.GetUserAsync..."
if assert_edge_exists "MyApp.Services.UserService" "MyApp.Services.UserService.GetUserAsync" "CONTAINS"; then
    echo -e "${GREEN}✓ C25. UserService CONTAINS UserService.GetUserAsync${NC}"
else
    echo -e "${RED}✗ C25. UserService CONTAINS UserService.GetUserAsync missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ─────────────────────────────────────────────────────────────────────────────
# D · OVERRIDES
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "D26. UserRepository.FindByIdAsync -[:OVERRIDES]-> IRepository.FindByIdAsync..."
if assert_edge_exists "MyApp.Infrastructure.UserRepository.FindByIdAsync" "MyApp.Domain.IRepository.FindByIdAsync" "OVERRIDES"; then
    echo -e "${GREEN}✓ D26. UserRepository.FindByIdAsync OVERRIDES IRepository.FindByIdAsync${NC}"
else
    echo -e "${RED}✗ D26. UserRepository.FindByIdAsync OVERRIDES IRepository.FindByIdAsync missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "D27. UserService.Process -[:OVERRIDES]-> BaseService.Process..."
if assert_edge_exists "MyApp.Services.UserService.Process" "MyApp.Services.BaseService.Process" "OVERRIDES"; then
    echo -e "${GREEN}✓ D27. UserService.Process OVERRIDES BaseService.Process${NC}"
else
    echo -e "${RED}✗ D27. UserService.Process OVERRIDES BaseService.Process missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

# D27b-c: overloads share their FQN, so each OVERRIDES edge is identified by
# the `<override signature> -> <supertype signature>` pair (issue #30).
assert_override_pairs() {
    local label="$1" fqn="$2" expected="$3"
    local actual
    actual=$(neo4j_query_rows \
        "MATCH (a:Entity)-[:OVERRIDES]->(b:Entity) WHERE a.fqn = '$fqn' AND a.repo_name = '$REPO_NAME' RETURN a.signature + ' -> ' + b.signature AS pair ORDER BY pair" \
        | tr -d '"' | paste -sd'|' -)
    echo ""
    echo "$label..."
    if [ "$actual" = "$expected" ]; then
        echo -e "${GREEN}✓ $label${NC}"
    else
        echo -e "${RED}✗ $label: expected '$expected', got '$actual'${NC}"
        FAILURES=$((FAILURES + 1))
    fi
}

assert_override_pairs "D27b. EmailNotifier.Notify overloads override only their own declaration" \
    "MyApp.Overloads.EmailNotifier.Notify" \
    "(int code) -> (int code)|(string message) -> (string message)|(string message, int priority) -> (string message, int priority)"
assert_override_pairs "D27c. CounterStore.Put overloads match type parameters of IEntryStore<T>" \
    "MyApp.Overloads.CounterStore.Put" \
    "(List<int> entries) -> (List<T> entries)|(int entry) -> (T entry)|(string key, int entry) -> (string key, T entry)"

# D27d-g: overload calls bind within the receiver class and its supertypes,
# never to a same-name/same-arity method of another class (issue #35). Each
# CALLS edge is identified by the target's `<fqn><signature>`.
assert_call_targets() {
    local label="$1" caller="$2" method="$3" expected="$4"
    local actual
    actual=$(neo4j_query_rows \
        "MATCH (a:Entity)-[:CALLS]->(b:Entity) WHERE a.fqn = '$caller' AND a.repo_name = '$REPO_NAME' AND b.name = '$method' RETURN b.fqn + b.signature AS target ORDER BY target" \
        | tr -d '"' | paste -sd'|' -)
    echo ""
    echo "$label..."
    if [ "$actual" = "$expected" ]; then
        echo -e "${GREEN}✓ $label${NC}"
    else
        echo -e "${RED}✗ $label: expected '$expected', got '$actual'${NC}"
        FAILURES=$((FAILURES + 1))
    fi
}

assert_call_targets "D27d. Report.Wide calls the two-parameter Formatter.Format" \
    "MyApp.Overloads.Calls.Report.Wide" "Format" \
    "MyApp.Overloads.Calls.Formatter.Format(string text, int width)"
assert_call_targets "D27e. Report.Narrow calls the one-parameter Formatter.Format" \
    "MyApp.Overloads.Calls.Report.Narrow" "Format" \
    "MyApp.Overloads.Calls.Formatter.Format(string text)"
assert_call_targets "D27f. Report.ScalePair calls the inherited BaseScaler.Scale" \
    "MyApp.Overloads.Calls.Report.ScalePair" "Scale" \
    "MyApp.Overloads.Calls.BaseScaler.Scale(int a, int b)"

echo ""
echo "D27g. OtherFormatter (same names and arities) has no caller..."
OTHER_CALLERS=$(neo4j_query_rows \
    "MATCH (a:Entity)-[:CALLS]->(b:Entity) WHERE b.fqn STARTS WITH 'MyApp.Overloads.Other.OtherFormatter.' AND b.repo_name = '$REPO_NAME' RETURN count(a)" | tr -d '"')
if [ "$OTHER_CALLERS" = "0" ]; then
    echo -e "${GREEN}✓ D27g. OtherFormatter has no caller${NC}"
else
    echo -e "${RED}✗ D27g. OtherFormatter has $OTHER_CALLERS caller(s)${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ─────────────────────────────────────────────────────────────────────────────
# E · Comments and attributes
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "E28. XML doc summary of IRepository in explore_file output..."
E28_FILE="Domain/IRepository.cs"
E28_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$E28_FILE\",\"repo_name\":\"$REPO_NAME\"}}}"
E28_MCP=$(invoke_mcp "$E28_REQUEST")
E28_CLI=$(invoke_cli explore "$E28_FILE" -r "$REPO_NAME")
if echo "$E28_MCP" | grep -qiE "Generic persistence abstraction" && echo "$E28_CLI" | grep -qiE "Generic persistence abstraction"; then
    echo -e "${GREEN}✓ E28. XML doc summary present in IRepository explore_file (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ E28. XML doc summary of IRepository missing from explore_file${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "E29. [Obsolete] present in decorators of UserService..."
assert_cypher_exists "E29. Obsolete attribute captured" \
    "MATCH (e:Entity) WHERE e.fqn = 'MyApp.Services.UserService' AND e.repo_name = '$REPO_NAME' AND any(d IN e.decorators WHERE d CONTAINS 'Obsolete') RETURN count(e)"

# ─────────────────────────────────────────────────────────────────────────────
# F · Semantic search
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "F30. search_hybrid_context 'user repository data access' returns UserRepository..."
F30_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"user repository data access\",\"repo_name\":\"$REPO_NAME\"}}}"
F30_MCP=$(invoke_mcp "$F30_REQUEST")
F30_CLI=$(invoke_cli search "user repository data access" -r "$REPO_NAME")
if retry_match "UserRepository" invoke_cli search "user repository data access" -r "$REPO_NAME"; then
    echo -e "${GREEN}✓ F30a. CLI semantic search returns UserRepository${NC}"
else
    echo -e "${RED}✗ F30a. CLI semantic search did not return UserRepository${NC}"
    FAILURES=$((FAILURES + 1))
fi
if echo "$F30_MCP" | grep -q "UserRepository"; then
    echo -e "${GREEN}✓ F30b. MCP semantic search returns UserRepository${NC}"
else
    echo -e "${RED}✗ F30b. MCP semantic search did not return UserRepository${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ─────────────────────────────────────────────────────────────────────────────
# G · find_callers
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "G31. find_callers FindByIdAsync lists UserService.GetUserAsync under Calls and UserRepository.FindByIdAsync under Overridden by..."
G31_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"FindByIdAsync\",\"repo_name\":\"$REPO_NAME\"}}}"
G31_MCP=$(invoke_mcp "$G31_REQUEST")
G31_CLI=$(invoke_cli callers "FindByIdAsync" -r "$REPO_NAME")
if echo "$G31_MCP" | grep -q "UserService" && echo "$G31_CLI" | grep -q "UserService"; then
    echo -e "${GREEN}✓ G31a. find_callers lists UserService.GetUserAsync under Calls (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ G31a. find_callers missing UserService.GetUserAsync under Calls${NC}"
    FAILURES=$((FAILURES + 1))
fi
if echo "$G31_MCP" | grep -qiE "Overridden by" && echo "$G31_MCP" | grep -q "UserRepository"; then
    echo -e "${GREEN}✓ G31b. find_callers lists UserRepository.FindByIdAsync under Overridden by (MCP)${NC}"
else
    echo -e "${RED}✗ G31b. find_callers missing UserRepository.FindByIdAsync under Overridden by (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ─────────────────────────────────────────────────────────────────────────────
# H · Qualified References & False Positives (F32 - F39)
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "F32. assert_edge_exists MyApp.Gestures.GestureConfig.GesturesEnabled MyApp.Gestures.GestureOwner.Off REFERENCES..."
if assert_edge_exists "MyApp.Gestures.GestureConfig.GesturesEnabled" "MyApp.Gestures.GestureOwner.Off" "REFERENCES"; then
    echo -e "${GREEN}✓ F32. GesturesEnabled REFERENCES GestureOwner.Off${NC}"
else
    echo -e "${RED}✗ F32. GesturesEnabled REFERENCES GestureOwner.Off missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F33. assert_edge_exists MyApp.Gestures.GestureConfig.OwnerOf MyApp.Gestures.GestureOwner.Off REFERENCES..."
if assert_edge_exists "MyApp.Gestures.GestureConfig.OwnerOf" "MyApp.Gestures.GestureOwner.Off" "REFERENCES"; then
    echo -e "${GREEN}✓ F33. OwnerOf REFERENCES GestureOwner.Off${NC}"
else
    echo -e "${RED}✗ F33. OwnerOf REFERENCES GestureOwner.Off missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F34. assert_edge_exists MyApp.Gestures.GestureConfig.Disable MyApp.Gestures.GestureOwner.OffValue REFERENCES..."
if assert_edge_exists "MyApp.Gestures.GestureConfig.Disable" "MyApp.Gestures.GestureOwner.OffValue" "REFERENCES"; then
    echo -e "${GREEN}✓ F34. Disable REFERENCES GestureOwner.OffValue${NC}"
else
    echo -e "${RED}✗ F34. Disable REFERENCES GestureOwner.OffValue missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F35. assert_no_edge MyApp.ViewModels.LightingEffect MyApp.Gestures.GestureOwner.Off REFERENCES..."
if assert_no_edge "MyApp.ViewModels.LightingEffect" "MyApp.Gestures.GestureOwner.Off" "REFERENCES"; then
    echo -e "${GREEN}✓ F35. LightingEffect does not REFERENCE GestureOwner.Off${NC}"
else
    echo -e "${RED}✗ F35. LightingEffect spurious REFERENCE to GestureOwner.Off exists${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F36. assert_cypher_count outgoing REFERENCES from LightingEffect == 0..."
assert_cypher_count "F36. LightingEffect has 0 outgoing REFERENCES" \
    "MATCH (a:Entity)-[:REFERENCES]->(b:Entity) WHERE a.fqn = 'MyApp.ViewModels.LightingEffect' AND a.repo_name = '$REPO_NAME' RETURN count(b) AS cnt" \
    "0"

echo ""
echo "F37. assert_edge_exists MyApp.Gestures.GestureOwner.Off MyApp.Gestures.GestureOwner EXTENDS..."
if assert_edge_exists "MyApp.Gestures.GestureOwner.Off" "MyApp.Gestures.GestureOwner" "EXTENDS"; then
    echo -e "${GREEN}✓ F37. Off EXTENDS GestureOwner${NC}"
else
    echo -e "${RED}✗ F37. Off EXTENDS GestureOwner missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F38. assert_no_edge MyApp.Gestures.GestureOwner MyApp.Gestures.GestureOwner.Off REFERENCES..."
if assert_no_edge "MyApp.Gestures.GestureOwner" "MyApp.Gestures.GestureOwner.Off" "REFERENCES"; then
    echo -e "${GREEN}✓ F38. GestureOwner does not REFERENCE GestureOwner.Off${NC}"
else
    echo -e "${RED}✗ F38. GestureOwner spurious REFERENCE to GestureOwner.Off exists${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "F39. assert_edge_exists MyApp.Gestures.GestureConfig.Select MyApp.Gestures.GestureOwner.Button CALLS..."
if assert_edge_exists "MyApp.Gestures.GestureConfig.Select" "MyApp.Gestures.GestureOwner.Button" "CALLS"; then
    echo -e "${GREEN}✓ F39. Select CALLS GestureOwner.Button${NC}"
else
    echo -e "${RED}✗ F39. Select CALLS GestureOwner.Button missing${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ─────────────────────────────────────────────────────────────────────────────
# H · find_callers Target Resolution (H40 - H48)
# ─────────────────────────────────────────────────────────────────────────────

echo ""
echo "H40-H43. find_callers(\"Off\") should resolve to exactly GestureOwner.Off without noise (OfflineSlot, IsEligible) and disclose exact name match"
H40_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Off\",\"repo_name\":\"$REPO_NAME\"}}}"
H40_MCP=$(invoke_mcp "$H40_REQUEST")
H40_CLI=$(invoke_cli callers "Off" -r "$REPO_NAME")

if echo "$H40_MCP" | grep -q "GestureOwner.Off"; then
    echo -e "${GREEN}✓ H40. find_callers(\"Off\") contains GestureOwner.Off (MCP)${NC}"
else
    echo -e "${RED}✗ H40. find_callers(\"Off\") missing GestureOwner.Off (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

if ! echo "$H40_MCP" | grep -q "OfflineSlot"; then
    echo -e "${GREEN}✓ H41. find_callers(\"Off\") does not contain OfflineSlot (MCP)${NC}"
else
    echo -e "${RED}✗ H41. find_callers(\"Off\") contains OfflineSlot (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

if ! echo "$H40_MCP" | grep -q "IsEligible"; then
    echo -e "${GREEN}✓ H42. find_callers(\"Off\") does not contain IsEligible (MCP)${NC}"
else
    echo -e "${RED}✗ H42. find_callers(\"Off\") contains IsEligible (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

if echo "$H40_MCP" | grep -q "exact name match" && ! echo "$H40_MCP" | grep -qi "Fuzzy match"; then
    echo -e "${GREEN}✓ H43. find_callers(\"Off\") has correct tier disclosure (MCP)${NC}"
else
    echo -e "${RED}✗ H43. find_callers(\"Off\") incorrect/missing tier disclosure (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H44. find_callers(\"GestureOwner.Off\") should resolve via FQN suffix"
H44_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"GestureOwner.Off\",\"repo_name\":\"$REPO_NAME\"}}}"
H44_MCP=$(invoke_mcp "$H44_REQUEST")
if echo "$H44_MCP" | grep -q "GestureOwner.Off" && ! echo "$H44_MCP" | grep -q "OfflineSlot"; then
    echo -e "${GREEN}✓ H44. find_callers(\"GestureOwner.Off\") resolved via FQN suffix (MCP)${NC}"
else
    echo -e "${RED}✗ H44. find_callers(\"GestureOwner.Off\") failed (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H45. find_callers(\"MyApp.Gestures.GestureOwner.Off\") should resolve via exact FQN"
H45_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"MyApp.Gestures.GestureOwner.Off\",\"repo_name\":\"$REPO_NAME\"}}}"
H45_MCP=$(invoke_mcp "$H45_REQUEST")
if echo "$H45_MCP" | grep -q "GestureOwner.Off" && ! echo "$H45_MCP" | grep -q "OfflineSlot"; then
    echo -e "${GREEN}✓ H45. find_callers(\"MyApp.Gestures.GestureOwner.Off\") resolved via exact FQN (MCP)${NC}"
else
    echo -e "${RED}✗ H45. find_callers(\"MyApp.Gestures.GestureOwner.Off\") failed (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H46. find_callers(\"IsEligible(DateTimeOffset\") should resolve via signature-prefix"
H46_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"IsEligible(DateTimeOffset\",\"repo_name\":\"$REPO_NAME\"}}}"
H46_MCP=$(invoke_mcp "$H46_REQUEST")
if echo "$H46_MCP" | grep -q "IsEligible" && ! echo "$H46_MCP" | grep -q "GestureOwner.Off"; then
    echo -e "${GREEN}✓ H46. find_callers(\"IsEligible(DateTimeOffset\") resolved via signature-prefix (MCP)${NC}"
else
    echo -e "${RED}✗ H46. find_callers(\"IsEligible(DateTimeOffset\") failed (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H47. find_callers(\"Offlin\") should fall back to fuzzy match"
H47_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Offlin\",\"repo_name\":\"$REPO_NAME\"}}}"
H47_MCP=$(invoke_mcp "$H47_REQUEST")
if echo "$H47_MCP" | grep -qi "Fuzzy match" && echo "$H47_MCP" | grep -q "OfflineSlot"; then
    echo -e "${GREEN}✓ H47. find_callers(\"Offlin\") correct fuzzy match disclosure (MCP)${NC}"
else
    echo -e "${RED}✗ H47. find_callers(\"Offlin\") failed (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H48. CLI and MCP find_callers(\"Off\") should output parity"
# Compare the set of target entities listed (occurrence counts differ because
# the CLI renders a table and the MCP tool renders Markdown).
H48_CLI_TARGETS=$(echo "$H40_CLI" | grep -oE "[A-Za-z.]*GestureOwner\.Off" | sort -u)
H48_MCP_TARGETS=$(echo "$H40_MCP" | grep -oE "[A-Za-z.]*GestureOwner\.Off" | sort -u)
if [ "$H48_CLI_TARGETS" = "$H48_MCP_TARGETS" ] && [ -n "$H48_CLI_TARGETS" ]; then
    echo -e "${GREEN}✓ H48. CLI/MCP parity on targets for \"Off\"${NC}"
else
    echo -e "${RED}✗ H48. CLI/MCP parity failed for \"Off\"${NC}"
    FAILURES=$((FAILURES + 1))
fi

echo ""
echo "H49-H52. find_callers(\"Ges\") short query prefix match (H49-H52)"
H49_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"Ges\",\"repo_name\":\"$REPO_NAME\"}}}"
H49_MCP=$(invoke_mcp "$H49_REQUEST")
H49_CLI=$(invoke_cli callers "Ges" -r "$REPO_NAME")

if echo "$H49_MCP" | grep -q "GestureOwner" && echo "$H49_MCP" | grep -q "GestureConfig"; then
    echo -e "${GREEN}✓ H49. find_callers(\"Ges\") resolves prefix targets GestureOwner and GestureConfig (MCP)${NC}"
else
    echo -e "${RED}✗ H49. find_callers(\"Ges\") missing prefix targets (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

if echo "$H49_MCP" | grep -q "name prefix match" && ! echo "$H49_MCP" | grep -qi "Fuzzy match"; then
    echo -e "${GREEN}✓ H50. find_callers(\"Ges\") surfaces name prefix match disclosure without fuzzy caveat (MCP)${NC}"
else
    echo -e "${RED}✗ H50. find_callers(\"Ges\") tier disclosure incorrect (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

if ! echo "$H49_MCP" | grep -q "IsEligible" && ! echo "$H49_MCP" | grep -q "OfflineSlot"; then
    echo -e "${GREEN}✓ H51. find_callers(\"Ges\") does not pull in non-prefix entities (MCP)${NC}"
else
    echo -e "${RED}✗ H51. find_callers(\"Ges\") pulled in non-prefix entities (MCP)${NC}"
    FAILURES=$((FAILURES + 1))
fi

H52_CLI_TARGETS=$(echo "$H49_CLI" | grep -oE "Gesture(Owner|Config)" | sort -u)
H52_MCP_TARGETS=$(echo "$H49_MCP" | grep -oE "Gesture(Owner|Config)" | sort -u)
if [ "$H52_CLI_TARGETS" = "$H52_MCP_TARGETS" ] && [ -n "$H52_CLI_TARGETS" ]; then
    echo -e "${GREEN}✓ H52. CLI/MCP parity on targets for short query \"Ges\"${NC}"
else
    echo -e "${RED}✗ H52. CLI/MCP parity failed for short query \"Ges\"${NC}"
    FAILURES=$((FAILURES + 1))
fi

# ── Scratch repository: implicit this, this.field, nested types ──────────────
# Issues #101, #102 and #104, each with a same-named method on an unrelated
# type that must get no caller. The classes sit in separate files, and the
# calling files are then re-indexed alone: both runs must give the same
# callers.
echo ""
echo "Scratch: C# calls through the enclosing type's hierarchy and field types (#101, #102, #104)..."
CS_SCRATCH="$(mktemp -d)"
CS_SCRATCH_REPO="csharp_scratch_e2e_repo"
mkdir -p "$CS_SCRATCH/Web" "$CS_SCRATCH/Store" "$CS_SCRATCH/Jobs"
printf 'namespace Qa.Web;\n\npublic class MidPage\n{\n    public string Title() { return "t"; }\n}\n' > "$CS_SCRATCH/Web/MidPage.cs"
printf 'namespace Qa.Web;\n\npublic class Frame\n{\n    public string Title() { return "f"; }\n}\n' > "$CS_SCRATCH/Web/Frame.cs"
printf 'namespace Qa.Web;\n\npublic class CdpPage : MidPage\n{\n    public string Head() { return Title(); }\n    public string Head2() { return this.Title(); }\n}\n' > "$CS_SCRATCH/Web/CdpPage.cs"
printf 'namespace Qa.Store;\n\npublic class UserRepository\n{\n    public string FindById(int id) { return "u"; }\n}\n\npublic class OrderRepository\n{\n    public string FindById(int id) { return "o"; }\n}\n' > "$CS_SCRATCH/Store/Repos.cs"
printf 'namespace Qa.Store;\n\npublic class UserService\n{\n    private readonly UserRepository store;\n\n    public string Plain(int id) { return store.FindById(id); }\n\n    public string Qualified(int id) { return this.store.FindById(id); }\n}\n' > "$CS_SCRATCH/Store/UserService.cs"
printf 'namespace Qa.Jobs;\n\npublic class OuterBase\n{\n    public virtual void Run() { }\n    public void Log() { }\n}\n\npublic class WorkerBase\n{\n    public virtual void Run() { }\n    public void Log() { }\n}\n' > "$CS_SCRATCH/Jobs/Bases.cs"
printf 'namespace Qa.Jobs;\n\npublic class Outer : OuterBase\n{\n    public class Worker : WorkerBase\n    {\n        public void Execute()\n        {\n            base.Run();\n            this.Log();\n        }\n    }\n}\n' > "$CS_SCRATCH/Jobs/Outer.cs"
# "<entity>=<callers>" for every method the three issues are about.
cs_scratch_callers() {
    local entity
    for entity in Qa.Web.MidPage.Title Qa.Web.Frame.Title \
        Qa.Store.UserRepository.FindById Qa.Store.OrderRepository.FindById \
        Qa.Jobs.WorkerBase.Run Qa.Jobs.OuterBase.Run Qa.Jobs.WorkerBase.Log Qa.Jobs.OuterBase.Log; do
        echo -n "${entity#Qa.}=$(scratch_callers "$entity" "$CS_SCRATCH_REPO") "
    done
}
CS_SCRATCH_EXPECTED="Web.MidPage.Title=Head,Head2 Web.Frame.Title= Store.UserRepository.FindById=Plain,Qualified Store.OrderRepository.FindById= Jobs.WorkerBase.Run=Execute Jobs.OuterBase.Run= Jobs.WorkerBase.Log=Execute Jobs.OuterBase.Log= "
scratch_index "$CS_SCRATCH" "$CS_SCRATCH_REPO" --clean
scratch_expect "$(cs_scratch_callers)" "$CS_SCRATCH_EXPECTED" "full index"
for touched in Web/CdpPage.cs Store/UserService.cs Jobs/Outer.cs; do
    printf '\n// touched\n' >> "$CS_SCRATCH/$touched"
done
scratch_index "$CS_SCRATCH" "$CS_SCRATCH_REPO"
scratch_expect "$(cs_scratch_callers)" "$CS_SCRATCH_EXPECTED" "after re-indexing the calling files alone"
rm -rf "$CS_SCRATCH"
echo -e "${GREEN}✓ Bare inherited calls, this.field receivers and nested-type base/this calls reach their own type, never the homonym${NC}"

# Two namespaces each declare Base and Page : Base (issue #118): each Page
# extends and calls the Base of its own namespace, on a full index and once
# the pages are re-indexed alone.
echo ""
echo "Scratch: C# base classes resolve in the caller's own namespace (#118)..."
CS_NS="$(mktemp -d)"
CS_NS_REPO="csharp_scratch_namespaces_e2e_repo"
for p in One Two; do
    mkdir -p "$CS_NS/$p"
    printf 'namespace Qa.%s\n{\n    public class Base\n    {\n        public string Title() { return "b"; }\n    }\n}\n' $p > "$CS_NS/$p/Base.cs"
    printf 'namespace Qa.%s\n{\n    public class Page : Base\n    {\n        public string Head() { return Title(); }\n    }\n}\n' $p > "$CS_NS/$p/Page.cs"
done
cs_ns_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: '$CS_NS_REPO'})-[r:CALLS|EXTENDS]->(b:Entity) WITH a.fqn + ' ' + type(r) + ' ' + b.fqn AS x RETURN x ORDER BY x"
}
CS_NS_EXPECTED="Qa.One.Page EXTENDS Qa.One.Base,Qa.One.Page.Head CALLS Qa.One.Base.Title,Qa.Two.Page EXTENDS Qa.Two.Base,Qa.Two.Page.Head CALLS Qa.Two.Base.Title"
scratch_index "$CS_NS" "$CS_NS_REPO" --clean
scratch_expect "$(cs_ns_edges)" "$CS_NS_EXPECTED" "full index"
printf '\n// touched\n' >> "$CS_NS/One/Page.cs"
printf '\n// touched\n' >> "$CS_NS/Two/Page.cs"
scratch_index "$CS_NS" "$CS_NS_REPO"
scratch_expect "$(cs_ns_edges)" "$CS_NS_EXPECTED" "after re-indexing the pages alone"
rm -rf "$CS_NS"
echo -e "${GREEN}✓ Each Page extends and calls the Base of its own namespace${NC}"

# A call through the null-conditional operator (issue #155) binds like the
# plain call on the same field, `this.`-qualified or as a statement, on a
# full index and once Service.cs is re-indexed alone.
echo ""
echo "Scratch: C# calls through ?. bind to the field type's method (#155)..."
CS_NC="$(mktemp -d)"
CS_NC_REPO="csharp_scratch_null_conditional_e2e_repo"
printf 'namespace Qa;\npublic class Repo\n{\n    public int Find() { return 1; }\n    public int Lookup(int id) { return id; }\n    public void Touch() { }\n}\n' > "$CS_NC/Repo.cs"
cat > "$CS_NC/Service.cs" <<'CS'
namespace Qa;
public class Service
{
    private Repo _repo;
    private Repo? _maybe;
    public int Plain() { return _repo.Find(); }
    public int Conditional() { return _repo?.Find() ?? 0; }
    public int ThisConditional() { return this._maybe?.Lookup(3) ?? 0; }
    public void Statement() { _maybe?.Touch(); }
}
CS
CS_NC_EXPECTED="Qa.Service.Conditional CALLS Qa.Repo.Find,Qa.Service.Plain CALLS Qa.Repo.Find,Qa.Service.Statement CALLS Qa.Repo.Touch,Qa.Service.ThisConditional CALLS Qa.Repo.Lookup"
scratch_index "$CS_NC" "$CS_NC_REPO" --clean
scratch_expect "$(scratch_edges "$CS_NC_REPO" CALLS)" "$CS_NC_EXPECTED" "full index"
scratch_expect "$(scratch_callers Qa.Repo.Find "$CS_NC_REPO")" "Conditional,Plain" "callers of Qa.Repo.Find"
printf '\n// touched\n' >> "$CS_NC/Service.cs"
scratch_index "$CS_NC" "$CS_NC_REPO"
scratch_expect "$(scratch_edges "$CS_NC_REPO" CALLS)" "$CS_NC_EXPECTED" "after re-indexing Service.cs alone"
rm -rf "$CS_NC"
echo -e "${GREEN}✓ _repo?.Find(), this._maybe?.Lookup(3) and _maybe?.Touch() are calls${NC}"

# An explicit interface implementation (issue #158) overrides only the
# interface it names, generic or not; a public method of the same name
# beside it implements the other one. Calls through the other interface
# are not dispatched to it. Checked on a full index and once Store.cs is
# re-indexed alone, the interfaces then read from the graph.
echo ""
echo "Scratch: C# explicit interface implementations override the interface they name (#158)..."
CS_EX="$(mktemp -d)"
CS_EX_REPO="csharp_scratch_explicit_impl_e2e_repo"
cat > "$CS_EX/IStore.cs" <<'CS'
namespace Qa;
public interface IStore { void Save(int x); }
public interface IAudit { void Save(int x) { } }
public interface IRepo<T> { void Put(T item, bool flush); }
public interface ILog<T> { void Put(T item, bool flush); }
public class User { }
CS
cat > "$CS_EX/Store.cs" <<'CS'
namespace Qa;
public class Store : IStore, IAudit
{
    void IStore.Save(int x) { }
}
public class Both : IStore, IAudit
{
    public void Save(int x) { }
    void IAudit.Save(int x) { }
}
public class Repo : IRepo<User>, ILog<User>
{
    void IRepo<User>.Put(User item, bool flush) { }
}
public class Client
{
    private IAudit _audit;
    public void Audit() { _audit.Save(1); }
}
CS
cs_ex_overrides() {
    scratch_rows "MATCH (a:Entity {repo_name: '$CS_EX_REPO'})-[:OVERRIDES]->(b:Entity) WITH a.fqn + ' ' + a.signature + ' -> ' + b.fqn AS x RETURN x ORDER BY x"
}
cs_ex_check() {
    scratch_expect "$(cs_ex_overrides)" "Qa.Both.Save (int x) -> Qa.IStore.Save,Qa.Both.Save IAudit.Save(int x) -> Qa.IAudit.Save,Qa.Repo.Put IRepo<User>.Put(User item, bool flush) -> Qa.IRepo.Put,Qa.Store.Save IStore.Save(int x) -> Qa.IStore.Save" "OVERRIDES edges ($1)"
    scratch_expect "$("$KNOT_CLI_BIN" callers Qa.Store.Save -r "$CS_EX_REPO" -o json 2>/dev/null | jq -r '[(.overrides[]? | "overrides \(.file_path):\(.start_line)"), (.dispatched_calls[]? | "dispatched \(.name)")] | join(",")')" \
        "overrides IStore.cs:2" "callers of Qa.Store.Save ($1)"
}
scratch_index "$CS_EX" "$CS_EX_REPO" --clean
cs_ex_check "full index"
printf '\n// touched\n' >> "$CS_EX/Store.cs"
scratch_index "$CS_EX" "$CS_EX_REPO"
cs_ex_check "after re-indexing Store.cs alone"
rm -rf "$CS_EX"
echo -e "${GREEN}✓ IStore.Save, IAudit.Save and IRepo<User>.Put each override their own interface only${NC}"

# Two same-named interfaces of different namespaces, written with their
# namespaces (issue #162), are both implemented and both overridden. Checked
# on a full index and once Store.cs is re-indexed alone, the interfaces then
# read from the graph.
echo ""
echo "Scratch: C# homonym interfaces of different namespaces are both implemented (#162)..."
CS_HI="$(mktemp -d)"
CS_HI_REPO="csharp_scratch_homonym_ifaces_e2e_repo"
cat > "$CS_HI/IStore.cs" <<'CS'
namespace Qa.A { public interface IStore { void Save(int x); } }
namespace Qa.B { public interface IStore { void Save(int x); } }
CS
cat > "$CS_HI/Store.cs" <<'CS'
namespace Qa.C
{
    public class Store : Qa.A.IStore, global::Qa.B.IStore
    {
        public void Save(int x) { }
    }
}
CS
CS_HI_EXPECTED="Qa.C.Store IMPLEMENTS Qa.A.IStore,Qa.C.Store IMPLEMENTS Qa.B.IStore,Qa.C.Store.Save OVERRIDES Qa.A.IStore.Save,Qa.C.Store.Save OVERRIDES Qa.B.IStore.Save"
scratch_index "$CS_HI" "$CS_HI_REPO" --clean
scratch_expect "$(scratch_edges "$CS_HI_REPO" 'IMPLEMENTS|OVERRIDES')" "$CS_HI_EXPECTED" "full index"
printf '\n// touched\n' >> "$CS_HI/Store.cs"
scratch_index "$CS_HI" "$CS_HI_REPO"
scratch_expect "$(scratch_edges "$CS_HI_REPO" 'IMPLEMENTS|OVERRIDES')" "$CS_HI_EXPECTED" "after re-indexing Store.cs alone"
rm -rf "$CS_HI"
echo -e "${GREEN}✓ Qa.C.Store implements and overrides Qa.A.IStore and Qa.B.IStore${NC}"

# A call through a parameter typed by an interface binds within that
# interface, never to the same-named method of another interface that one
# class implements explicitly beside it (#172).
echo ""
echo "Scratch: a call through an interface parameter binds to that interface (#172)..."
CS_IP="$(mktemp -d)"
CS_IP_REPO="csharp_scratch_interface_param_e2e_repo"
cat > "$CS_IP/Store.cs" <<'CS'
namespace Data {
 public interface IStore { void Save(int x); }
 public interface IArchive { void Save(int x); }
 public class FileStore : IStore, IArchive {
  void IStore.Save(int x) { }
  void IArchive.Save(int x) { }
 }
 public class Users {
  public void UseStore(IStore s) { s.Save(1); }
  public void UseArchive(IArchive a) { a.Save(2); }
 }
}
CS
scratch_index "$CS_IP" "$CS_IP_REPO" --clean
scratch_expect "$(scratch_edges "$CS_IP_REPO" 'CALLS')" \
    "Data.Users.UseArchive CALLS Data.IArchive.Save,Data.Users.UseStore CALLS Data.IStore.Save" "CALLS edges"
rm -rf "$CS_IP"
echo -e "${GREEN}✓ UseStore calls IStore.Save and UseArchive calls IArchive.Save${NC}"

# Every variable of a method is a local, visible in its own scope, and
# `this.x` is always the field (#178).
echo ""
echo "Scratch: foreach, pattern, out and sibling-block variables take their own type (#178)..."
CS_LV="$(mktemp -d)"
CS_LV_REPO="csharp_scratch_local_scopes_e2e_repo"
cat > "$CS_LV/Store.cs" <<'CS'
using System.Collections.Generic;
namespace Data {
 public interface IStore { void Save(int x); void SaveFirst(); void SaveSecond(); }
 public interface IArchive { void Save(int x); void SaveFirst(); void SaveSecond(); }
 public class Users {
  private IStore a;
  public void UseField() { a.Save(0); }
  public void UseForeach(List<IArchive> xs) { foreach (IArchive a in xs) { a.Save(1); } }
  public void UsePattern(object o) { if (o is IArchive a) { a.Save(2); } }
  public void UseTypedOut(Dictionary<int, IArchive> d) { if (d.TryGetValue(1, out IArchive a)) { a.Save(3); } }
  public void UseBlocks(IStore st, IArchive ar) { { IStore x = st; x.SaveFirst(); } { IArchive x = ar; x.SaveSecond(); } }
  public void UseShadow(IArchive a) { this.a.SaveSecond(); }
 }
}
CS
scratch_index "$CS_LV" "$CS_LV_REPO" --clean
for pair in \
    "IStore.Save:UseField" "IStore.SaveFirst:UseBlocks" "IStore.SaveSecond:UseShadow" \
    "IArchive.Save:UseForeach,UsePattern,UseTypedOut" "IArchive.SaveFirst:" "IArchive.SaveSecond:UseBlocks"; do
    scratch_expect "$(scratch_callers "Data.${pair%%:*}" "$CS_LV_REPO")" "${pair#*:}" "callers of ${pair%%:*}"
done
rm -rf "$CS_LV"
echo -e "${GREEN}✓ Each receiver binds within the type of the variable in scope${NC}"

# `int?` is Nullable<int>, another type than int (#180).
echo ""
echo "Scratch: overloads on int? and int are addressed apart (#180)..."
CS_NV="$(mktemp -d)"
CS_NV_REPO="csharp_scratch_nullable_overloads_e2e_repo"
printf 'namespace Qa.Ov {\n public class Calc {\n  public int? Max(int? a) { return a; }\n  public int Max(int a) { return a; }\n  public int Min(int? a) { return 0; }\n }\n}\n' > "$CS_NV/Calc.cs"
scratch_index "$CS_NV" "$CS_NV_REPO" --clean
for pair in "Max(int?):3" "Max(int):4" "Max:3,4" "Min(int):5"; do
    scratch_expect "$("$KNOT_CLI_BIN" callers "Qa.Ov.Calc.${pair%%:*}" -r "$CS_NV_REPO" -o json 2>/dev/null | jq -r '[.resolution.targets[]?.start_line] | sort | map(tostring) | join(",")')" \
        "${pair#*:}" "target lines of ${pair%%:*}"
done
rm -rf "$CS_NV"
echo -e "${GREEN}✓ Max(int?) and Max(int) resolve one overload each${NC}"

# A project is what the directory of a .csproj holds: the parts of its Cart
# are one class, apart from the Cart of another project. An extension method is
# called without naming its class, so StoreExtensions hides nothing (#289).
echo ""
echo "Scratch: a project uses the class it declares, not that of another project with its name (#289)..."
CS_PJ="$(mktemp -d)"
CS_PJ_REPO="csharp_scratch_projects_e2e_repo"
CS_PJ_USES=""
CS_PJ_MEMBERS=""
mkdir -p "$CS_PJ"/{Core,App,Tools}
for project in Core App Tools; do
    printf '<Project Sdk="Microsoft.NET.Sdk"></Project>\n' > "$CS_PJ/$project/$project.csproj"
    printf 'namespace Qa;\n\npublic static class StoreExtensions\n{\n    public static void Add%s(this IStore store) { }\n}\n' "$project" > "$CS_PJ/$project/StoreExtensions.cs"
done
printf 'namespace Qa;\n\npublic interface IStore\n{\n    void Save();\n}\n' > "$CS_PJ/Core/IStore.cs"
for project in App Tools; do
    printf 'namespace Qa;\n\npublic partial class Cart : IStore\n{\n    public void Save() { }\n}\n' > "$CS_PJ/$project/Cart.cs"
    printf 'namespace Qa;\n\npublic partial class Cart\n{\n    public void Load() { }\n}\n' > "$CS_PJ/$project/CartLoad.cs"
    printf 'namespace Qa;\n\npublic class Page\n{\n    public void Save(Cart cart) { cart.Save(); }\n    public void Load(Cart cart) { cart.Load(); }\n    public void Add(IStore store) { store.AddCore(); store.Add%s(); }\n}\n' "$project" > "$CS_PJ/$project/Page.cs"
    CS_PJ_USES+="$project/Cart.cs#Cart IMPLEMENTS Core/IStore.cs#IStore,"
    CS_PJ_USES+="$project/Cart.cs#Save OVERRIDES Core/IStore.cs#Save,"
    CS_PJ_USES+="$project/Page.cs#Add CALLS $project/StoreExtensions.cs#Add$project,"
    CS_PJ_USES+="$project/Page.cs#Add CALLS Core/StoreExtensions.cs#AddCore,"
    CS_PJ_USES+="$project/Page.cs#Load CALLS $project/CartLoad.cs#Load,"
    CS_PJ_USES+="$project/Page.cs#Save CALLS $project/Cart.cs#Save,"
    for part in Cart CartLoad; do
        CS_PJ_MEMBERS+="$project/$part.cs#Cart CONTAINS $project/Cart.cs#Save,"
        CS_PJ_MEMBERS+="$project/$part.cs#Cart CONTAINS $project/CartLoad.cs#Load,"
    done
done
cs_pj_edges() {
    scratch_file_edges "$CS_PJ_REPO" "CALLS|EXTENDS|IMPLEMENTS|OVERRIDES" | tr , '\n' | LC_ALL=C sort | paste -sd, -
    scratch_file_edges "$CS_PJ_REPO" CONTAINS "a.name = 'Cart'"
}
scratch_expect_every_run "$CS_PJ" "$CS_PJ_REPO" cs_pj_edges \
    "$(tr , '\n' <<<"${CS_PJ_USES%,}" | LC_ALL=C sort | paste -sd, -)"$'\n'"${CS_PJ_MEMBERS%,}" \
    App/Page.cs App/Cart.cs Tools/CartLoad.cs
rm -rf "$CS_PJ"
echo -e "${GREEN}✓ The parts of Cart are those of the project, and the extensions of every StoreExtensions are called${NC}"

# `using Topology;` in Qa.Two.Setup is that of Qa.Two. Another part of Cart than
# the first names its superclass, and IStore tells what an IStore<T> is, so that
# Save and Add override in any run. Nothing tells whose IBuilder App means.
echo ""
echo "Scratch: a using is read from its namespace, and a class inherits what each of its parts does..."
CS_US="$(mktemp -d)"
CS_US_REPO="csharp_scratch_usings_e2e_repo"
printf 'namespace Qa;\n\npublic class Basket\n{\n    public virtual void Add() { }\n}\n' > "$CS_US/Basket.cs"
printf 'namespace Qa;\n\npublic partial class Cart\n{\n    public void Load() { }\n}\n' > "$CS_US/Cart.A.cs"
printf 'namespace Qa;\n\npublic partial class Cart : Basket\n{\n}\n' > "$CS_US/Cart.B.cs"
printf 'namespace Qa;\n\npublic class BigCart : Cart\n{\n    public override void Add() { }\n}\n' > "$CS_US/BigCart.cs"
printf 'namespace Qa;\n\npublic interface ISaver { void Save(); }\n\npublic interface IOther { void MakeTwo(); }\n' > "$CS_US/ISaver.cs"
printf 'namespace Qa;\n\npublic interface IStore<T> : IStore { }\n\npublic interface IStore : ISaver { }\n' > "$CS_US/IStore.cs"
printf 'namespace Qa;\n\npublic class Repo : IStore<int>\n{\n    public void Save() { }\n}\n' > "$CS_US/Repo.cs"
for part in One Two; do
    printf 'namespace Qa.%s.Topology;\n\npublic interface IMaker { void Make%s(); }\n\npublic interface IBuilder : IMaker { }\n' "$part" "$part" > "$CS_US/$part.cs"
done
printf 'namespace Qa.Two.Setup\n{\n    using Topology;\n\n    public class Use\n    {\n        public void Apply(IBuilder builder) { builder.MakeTwo(); }\n    }\n}\n' > "$CS_US/Setup.cs"
printf 'namespace App;\n\npublic class Use\n{\n    public void Apply(IBuilder builder) { builder.MakeTwo(); }\n}\n' > "$CS_US/App.cs"
cs_us_edges() { scratch_edges "$CS_US_REPO" "CALLS|OVERRIDES"; }
scratch_expect_every_run "$CS_US" "$CS_US_REPO" cs_us_edges \
    "Qa.BigCart.Add OVERRIDES Qa.Basket.Add,Qa.Repo.Save OVERRIDES Qa.ISaver.Save,Qa.Two.Setup.Use.Apply CALLS Qa.Two.Topology.IMaker.MakeTwo" \
    BigCart.cs Repo.cs Setup.cs App.cs Two.cs
rm -rf "$CS_US"
echo -e "${GREEN}✓ Every run gives the calls and the overrides of a full index${NC}"

# Issue #298: `using static Topology.Helpers;` in Qa.Orders.Setup is the class
# of Qa.Orders, whether the files of the others come before or after its own,
# and in App one that the repository does not have. Relative.cs tells the calls
# of Caller.cs which Motor it gives.
echo ""
echo "Scratch: a using static is read from its namespace, and names no class whose path only ends alike..."
CS_ST="$(mktemp -d)"
CS_ST_REPO="csharp_scratch_static_usings_e2e_repo"
cs_st_helpers() {
    printf 'namespace %s.Topology;\n\npublic static class Helpers\n{\n    public static void Link() { }\n    public static Motor Make() => null;\n    public class Motor { public void Open() { } }\n}\n' "$1" > "$CS_ST/$1.cs"
}
cs_st_helpers Other
cs_st_helpers Qa.Orders
cs_st_helpers Zeta
printf 'namespace Qa.Orders.Setup;\n\nusing static Topology.Helpers;\n\npublic class Relative\n{\n    public Motor Run() { Link(); return Make(); }\n}\n' > "$CS_ST/Relative.cs"
printf 'namespace Qa.Orders.Setup;\n\npublic class Caller\n{\n    public void Run(Relative relative) { relative.Run().Open(); }\n}\n' > "$CS_ST/Caller.cs"
printf 'namespace App\n{\n    using static Topology.Helpers;\n\n    public class Use\n    {\n        public void Run() { Link(); }\n    }\n}\n' > "$CS_ST/App.cs"
cs_st_edges() { scratch_edges "$CS_ST_REPO" "CALLS"; }
CS_ST_CALLER="Qa.Orders.Setup.Caller.Run CALLS Qa.Orders.Setup.Relative.Run"
CS_ST_CALLS="$CS_ST_CALLER,Qa.Orders.Setup.Caller.Run CALLS Qa.Orders.Topology.Helpers.Motor.Open,Qa.Orders.Setup.Relative.Run CALLS Qa.Orders.Topology.Helpers.Link,Qa.Orders.Setup.Relative.Run CALLS Qa.Orders.Topology.Helpers.Make"
scratch_expect_every_run "$CS_ST" "$CS_ST_REPO" cs_st_edges "$CS_ST_CALLS" \
    Relative.cs Caller.cs App.cs Qa.Orders.cs Other.cs
rm "$CS_ST/Qa.Orders.cs"
scratch_index "$CS_ST" "$CS_ST_REPO"
scratch_expect "$(cs_st_edges)" "$CS_ST_CALLER" "calls once the class of Qa.Orders is deleted"
cs_st_helpers Qa.Orders
scratch_index "$CS_ST" "$CS_ST_REPO"
scratch_expect "$(cs_st_edges)" "$CS_ST_CALLS" "calls once it is back"
rm -rf "$CS_ST"
echo -e "${GREEN}✓ Every run gives the calls of the class that the namespace leads to, or none${NC}"

# Issue #307: Static.cs has a `using static` of Limits, and Inherited extends
# Gauge: the `Limit` of their patterns is a constant of Limits.cs, and neither
# file uses Qa.Billing. An edit of Limits.cs alone moves them as a full index does.
echo ""
echo "Scratch: a pattern on a constant of another file is linked to it, not to a class of that name (#307)..."
CS_PT="$(mktemp -d)"
CS_PT_REPO="csharp_scratch_constant_patterns_e2e_repo"
cs_pt_limits() {
    printf 'namespace Qa.Shared;\npublic static class Limits { %s }\npublic class Gauge { protected const int Limit = 6; }\n' "$1" > "$CS_PT/Limits.cs"
}
cs_pt_limits "public const int Limit = 5;"
printf 'namespace Qa.Billing;\npublic class Limit { }\n' > "$CS_PT/Billing.cs"
cat > "$CS_PT/Static.cs" <<'CS'
using static Qa.Shared.Limits;
namespace Qa.App;
public class Static
{
    public bool Is(int x) { return x is Limit; }
    public bool Case(int x) { switch (x) { case Limit: return true; default: return false; } }
    public bool Written(int x) { return x is Qa.Shared.Limits.Limit; }
}
CS
printf 'using Qa.Shared;\nnamespace Qa.App;\npublic class Inherited : Gauge { public bool IsNot(int x) { return x is not Limit; } }\n' > "$CS_PT/Inherited.cs"
cs_pt_users() {
    local named users
    for named in Billing.Limit Shared.Limits.Limit Shared.Gauge.Limit; do
        users="$("$KNOT_CLI_BIN" callers "Qa.$named" -r "$CS_PT_REPO" -o json 2>/dev/null \
            | jq -r '[.[] | arrays[] | .name] | unique | join(" ")')"
        echo "$named: $users"
    done
}
cs_pt_edges() { scratch_edges "$CS_PT_REPO" REFERENCES; }
CS_PT_USERS="Billing.Limit: "$'\n'"Shared.Limits.Limit: Case Is Static Written"$'\n'"Shared.Gauge.Limit: Inherited IsNot"
scratch_expect_every_run "$CS_PT" "$CS_PT_REPO" cs_pt_users "$CS_PT_USERS" \
    Limits.cs Billing.cs Static.cs Inherited.cs
CS_PT_EDGES="$(cs_pt_edges)"
cs_pt_limits ""
scratch_index "$CS_PT" "$CS_PT_REPO"
CS_PT_WITHOUT="$(cs_pt_edges)"
[ "$CS_PT_WITHOUT" != "$CS_PT_EDGES" ] || scratch_fail "the references did not follow the constant removed from Limits"
scratch_index "$CS_PT" "$CS_PT_REPO" --clean
scratch_expect "$CS_PT_WITHOUT" "$(cs_pt_edges)" "references once Limits has no constant, as after a full index"
cs_pt_limits "public const int Limit = 5;"
scratch_index "$CS_PT" "$CS_PT_REPO"
scratch_expect "$(cs_pt_edges)" "$CS_PT_EDGES" "references once Limits has its constant again"
rm -rf "$CS_PT"
echo -e "${GREEN}✓ Every run links the patterns to the constant that their class inherits or uses${NC}"

# ── Results ───────────────────────────────────────────────────────────────────
echo ""
if [ "$FAILURES" -eq 0 ]; then
    echo -e "${GREEN}========================================${NC}"
    echo -e "${GREEN}All C# E2E tests passed! ✓${NC}"
    echo -e "${GREEN}========================================${NC}"
else
    echo -e "${RED}========================================${NC}"
    echo -e "${RED}$FAILURES C# E2E test(s) failed! ✗${NC}"
    echo -e "${RED}========================================${NC}"
    exit 1
fi
echo ""

exit 0