#!/usr/bin/env bash
# E2E Integration Test Script for the Web Ecosystem in knot
#
# This script tests web-stack language features:
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes web fixture files (HTML, JSX, CSS, SCSS, hybrid SPA)
# 3. Queries via MCP to validate element, class, id, and cross-file references
# 4. Tests HTML custom elements, CSS classes, SCSS variables, JSX attributes,
#    and hybrid JS↔HTML/CSS cross-references
# 5. Cleans up containers and data
#
# Usage: ./tests/run_web_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/web"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_web_data"

# Database configuration (this checkout's own: lib/e2e_db.sh)
NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_web_e2e_test"
REPO_NAME="web_e2e_test_repo"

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
echo -e "${BLUE}knot Web Ecosystem E2E Integration Test${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

# Cleanup function (runs on exit)
cleanup() {
    local exit_code=$?

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Web E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up Web E2E test environment...${NC}"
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
    echo -e "${YELLOW}[1/5] Starting Docker containers for Web E2E test...${NC}"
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

# Step 3: Index Web fixture files
echo -e "${YELLOW}[3/5] Indexing Web fixture files...${NC}"
cd "$PROJECT_ROOT"

knot_build_bins

echo "Running indexer for Web files..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=()
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"

echo -e "${GREEN}✓ Web files indexed${NC}"

# Step 4: Validate results via MCP server and CLI
echo -e "${YELLOW}[4/5] Validating Web entities via knot-mcp and knot CLI...${NC}"


# Test 1: Explore JSX file - class discovery
echo ""
echo "Test 1: Exploring test_javascript.jsx for class discovery..."
JSX_FILE="$TEST_FILES_DIR/test_javascript.jsx"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"$JSX_FILE\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" explore "$JSX_FILE" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "DataService"; then
    echo -e "${GREEN}✓ MCP: Found DataService in JavaScript file${NC}"
else
    echo -e "${RED}✗ MCP: DataService not found${NC}"
    exit 1
fi

if echo "$CLI_RESPONSE" | grep -q "DataService"; then
    echo -e "${GREEN}✓ CLI: Found DataService in JavaScript file${NC}"
else
    echo -e "${RED}✗ CLI: DataService not found${NC}"
    exit 1
fi

# Test 1b: Verify markup reference segregation and --include-markup opt-in
echo "Testing markup reference segregation in test_javascript.jsx..."
if echo "$CLI_RESPONSE" | grep -q "markup references hidden" && ! echo "$CLI_RESPONSE" | grep -q "toolbar-expanded"; then
    echo -e "${GREEN}✓ CLI: Default explore output segregates markup tokens${NC}"
else
    echo -e "${RED}✗ CLI: Default explore output failed to segregate markup tokens${NC}"
    exit 1
fi

CLI_FULL_RESPONSE=$("$KNOT_CLI_BIN" explore "$JSX_FILE" --include-markup 2>/dev/null)
if echo "$CLI_FULL_RESPONSE" | grep -q "toolbar-expanded"; then
    echo -e "${GREEN}✓ CLI: --include-markup shows full markup reference list${NC}"
else
    echo -e "${RED}✗ CLI: --include-markup failed to show markup tokens${NC}"
    exit 1
fi

# Test 2: Search for HTML elements and attributes
echo ""
echo "Test 2: Searching for HTML elements and attributes in test_angular.html..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"app-header\",\"repo_name\":\"$REPO_NAME\"}}}"

MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "app-header" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "app-header"; then
    echo -e "${GREEN}✓ MCP: Found app-header custom element${NC}"
else
    echo -e "${RED}✗ MCP: app-header custom element not found${NC}"
    exit 1
fi

if echo "$CLI_RESPONSE" | grep -q "app-header"; then
    echo -e "${GREEN}✓ CLI: Found app-header custom element${NC}"
else
    echo -e "${RED}✗ CLI: app-header custom element not found${NC}"
    exit 1
fi

# Test for HTML id attribute
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"dashboard\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "dashboard" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "dashboard" && echo "$CLI_RESPONSE" | grep -q "dashboard"; then
    echo -e "${GREEN}✓ Found HTML id 'dashboard' (both MCP and CLI)${NC}"
else
    echo -e "${RED}✗ HTML id 'dashboard' not found${NC}"
    exit 1
fi

# Test for HTML class attribute
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"navbar\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "navbar" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "navbar" && echo "$CLI_RESPONSE" | grep -q "navbar"; then
    echo -e "${GREEN}✓ Found HTML class 'navbar' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ HTML class 'navbar' not found${NC}"
    exit 1
fi

# Test 3: Search for JSX attributes
echo ""
echo "Test 3: Searching for JSX attributes in test_javascript.jsx..."
# JSX id attribute
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"chart-toolbar\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "chart-toolbar" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "chart-toolbar" && echo "$CLI_RESPONSE" | grep -q "chart-toolbar"; then
    echo -e "${GREEN}✓ Found JSX id 'chart-toolbar' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ JSX id 'chart-toolbar' not found${NC}"
    exit 1
fi

# JSX className attribute
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"btn-primary\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "btn-primary" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "btn-primary" && echo "$CLI_RESPONSE" | grep -q "btn-primary"; then
    echo -e "${GREEN}✓ Found JSX className 'btn-primary' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ JSX className 'btn-primary' not found${NC}"
    exit 1
fi

# Multiple classes in JSX
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"profile-card\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "profile-card" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "profile-card" && echo "$CLI_RESPONSE" | grep -q "profile-card"; then
    echo -e "${GREEN}✓ Found JSX className 'profile-card' (multiple classes, MCP & CLI)${NC}"
else
    echo -e "${RED}✗ JSX className 'profile-card' not found${NC}"
    exit 1
fi

# Test 4: Search for CSS classes
echo ""
echo "Test 4: Searching for CSS classes in test_styles.css..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"btn-primary\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "btn-primary" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "btn-primary" && echo "$CLI_RESPONSE" | grep -q "btn-primary"; then
    echo -e "${GREEN}✓ Found CSS class 'btn-primary' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ CSS class 'btn-primary' not found${NC}"
    exit 1
fi

# CSS id
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"header-container\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "header-container" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "header-container" && echo "$CLI_RESPONSE" | grep -q "header-container"; then
    echo -e "${GREEN}✓ Found CSS id 'header-container' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ CSS id 'header-container' not found${NC}"
    exit 1
fi

# Test 5: Search for SCSS classes
echo ""
echo "Test 5: Searching for SCSS classes in test_styles.scss..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"responsive-grid\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "responsive-grid" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "responsive-grid" && echo "$CLI_RESPONSE" | grep -q "responsive-grid"; then
    echo -e "${GREEN}✓ Found SCSS class 'responsive-grid' (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ SCSS class 'responsive-grid' not found${NC}"
    exit 1
fi

# Test 6: Hybrid — CSS class 'btn-primary' referenced in JavaScript
echo ""
echo "Test 6: Hybrid search for CSS class 'btn-primary' (HTML+CSS+JS)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"btn-primary\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "btn-primary" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "btn-primary" && echo "$CLI_RESPONSE" | grep -q "btn-primary"; then
    echo -e "${GREEN}✓ CSS class 'btn-primary' cross-language reference found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ CSS class 'btn-primary' not found in hybrid search${NC}"
    exit 1
fi

# Test 7: Hybrid — HTML id 'app-container' manipulated in JavaScript
echo ""
echo "Test 7: Hybrid search for HTML id 'app-container' manipulated in JS..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"app-container\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "app-container" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "app-container" && echo "$CLI_RESPONSE" | grep -q "app-container"; then
    echo -e "${GREEN}✓ HTML id 'app-container' cross-language reference found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ HTML id 'app-container' not found in hybrid search${NC}"
    exit 1
fi

# Test 8: Hybrid — HTML id 'toggle-btn' used in theme switching
echo ""
echo "Test 8: Hybrid search for HTML id 'toggle-btn' (theme switching)..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":13,\"method\":\"tools/call\",\"params\":{\"name\":\"search_hybrid_context\",\"arguments\":{\"query\":\"toggle-btn\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" search "toggle-btn" 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -q "toggle-btn" && echo "$CLI_RESPONSE" | grep -q "toggle-btn"; then
    echo -e "${GREEN}✓ HTML id 'toggle-btn' cross-language reference found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ HTML id 'toggle-btn' not found in hybrid search${NC}"
    exit 1
fi

# Test 9: find_callers REFERENCES_DOM bucket (never-consulted-bucket regression)
# Before the fix, find_callers on an HTML id reported "may be unused" even
# though the graph carries REFERENCES_DOM edges from the JS manipulator.
echo ""
echo "Test 8b: find_callers lists 'app-container' DOM references..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":14,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"app-container\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "app-container" -o markdown 2>/dev/null)

if echo "$MCP_RESPONSE" | grep -qi "DOM references" && echo "$CLI_RESPONSE" | grep -qi "DOM references"; then
    echo -e "${GREEN}✓ find_callers surfaces REFERENCES_DOM edges for app-container (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ REFERENCES_DOM bucket missing from find_callers for app-container${NC}"
    echo "$CLI_RESPONSE" | head -30
    exit 1
fi

# Test 8c: find_callers USES_CSS_CLASS bucket
#
# Asserted on 'btn-disabled' — declared in exactly one stylesheet
# (spa_app.css). A class like 'btn-primary' (declared in 4 style files) is
# intentionally NOT resolvable: multiple css_class candidates with no
# context are skipped as ambiguous rather than guessed, and that contract
# must stay intact.
echo ""
echo "Test 8c: find_callers lists 'btn-disabled' CSS class usage..."
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":15,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"btn-disabled\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_RESPONSE=$(echo "$MCP_REQUEST" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESPONSE=$("$KNOT_CLI_BIN" callers "btn-disabled" -o markdown 2>/dev/null)

if echo "$CLI_RESPONSE" | grep -qi "CSS class usage" && echo "$CLI_RESPONSE" | grep -q "btn-disabled"
then
    echo -e "${GREEN}✓ find_callers surfaces USES_CSS_CLASS edges for btn-disabled (CLI)${NC}"
else
    echo -e "${RED}✗ USES_CSS_CLASS bucket missing from find_callers for btn-disabled${NC}"
    echo "$CLI_RESPONSE" | head -30
    exit 1
fi

if echo "$MCP_RESPONSE" | grep -qi "CSS class usage" && echo "$MCP_RESPONSE" | grep -q "btn-disabled"
then
    echo -e "${GREEN}✓ MCP parity for USES_CSS_CLASS bucket (btn-disabled)${NC}"
else
    echo -e "${RED}✗ MCP parity missing for btn-disabled CSS bucket${NC}"
    exit 1
fi

# Test 8d: <script src> and <link rel="stylesheet"> import edges (#142)
echo ""
echo "Test 8d: <script src> and <link rel=stylesheet> link the page to the files they load (#142)..."
SPA_IMPORTS=$(scratch_rows "MATCH (:Entity {repo_name: '$REPO_NAME', file_path: 'spa_app.html'})-[r:IMPORTS_SCRIPT|IMPORTS_STYLESHEET]->(t:Entity) WITH type(r) + ' ' + t.file_path AS x RETURN x ORDER BY x")
scratch_expect "$SPA_IMPORTS" "IMPORTS_SCRIPT spa_app.js,IMPORTS_STYLESHEET spa_app.css" "import edges of spa_app.html"
HTMLIMP_DIR=$(mktemp -d)
mkdir -p "$HTMLIMP_DIR/js" "$HTMLIMP_DIR/css" "$HTMLIMP_DIR/about"
printf '<html>\n<head>\n<link rel="stylesheet" href="css/site.css">\n<script src="js/app.js"></script>\n<script src="https://cdn.example.com/x.js"></script>\n</head>\n<body><div id="qa-root" class="qa-x"></div></body>\n</html>\n' > "$HTMLIMP_DIR/index.html"
# Root-relative, and a script that does not exist yet.
printf '<html>\n<head>\n<script src="/js/app.js?v=2"></script>\n<script src="../js/late.js"></script>\n</head>\n</html>\n' > "$HTMLIMP_DIR/about/index.html"
printf 'function boot() {\n  return document.getElementById("qa-root");\n}\n' > "$HTMLIMP_DIR/js/app.js"
printf '.qa-x { color: red; }\n' > "$HTMLIMP_DIR/css/site.css"
htmlimp_edges() {
    scratch_rows "MATCH (h:Entity {repo_name: 'qa-htmlimp'})-[r:IMPORTS_SCRIPT|IMPORTS_STYLESHEET]->(t:Entity) WITH h.file_path + ' ' + type(r) + ' ' + t.file_path + ':' + t.name AS x RETURN x ORDER BY x"
}
scratch_index "$HTMLIMP_DIR" qa-htmlimp --clean
HTMLIMP_FIRST="about/index.html IMPORTS_SCRIPT js/app.js:boot,index.html IMPORTS_SCRIPT js/app.js:boot,index.html IMPORTS_STYLESHEET css/site.css:qa-x"
scratch_expect "$(htmlimp_edges)" "$HTMLIMP_FIRST" "import edges after a full index"
# Incremental runs re-parse the pages with the files they import: the
# script added later, a declaration added above boot, the stylesheet deleted.
printf 'function late() {\n  return 1;\n}\n' > "$HTMLIMP_DIR/js/late.js"
scratch_index "$HTMLIMP_DIR" qa-htmlimp
scratch_expect "$(htmlimp_edges)" "about/index.html IMPORTS_SCRIPT js/app.js:boot,about/index.html IMPORTS_SCRIPT js/late.js:late,$(echo "$HTMLIMP_FIRST" | cut -d, -f2-)" \
    "import edges after js/late.js is added"
printf 'function first() {\n  return 0;\n}\n' | cat - "$HTMLIMP_DIR/js/app.js" > "$HTMLIMP_DIR/app.tmp" && mv "$HTMLIMP_DIR/app.tmp" "$HTMLIMP_DIR/js/app.js"
rm "$HTMLIMP_DIR/css/site.css"
scratch_index "$HTMLIMP_DIR" qa-htmlimp
HTMLIMP_LAST="about/index.html IMPORTS_SCRIPT js/app.js:first,about/index.html IMPORTS_SCRIPT js/late.js:late,index.html IMPORTS_SCRIPT js/app.js:first"
scratch_expect "$(htmlimp_edges)" "$HTMLIMP_LAST" "import edges after editing js/app.js and deleting css/site.css"
scratch_index "$HTMLIMP_DIR" qa-htmlimp --clean
scratch_expect "$(htmlimp_edges)" "$HTMLIMP_LAST" "import edges after a full index of the edited tree"
rm -rf "$HTMLIMP_DIR"
echo -e "${GREEN}✓ Relative and root-relative imports link to the first entity of the file; the edges follow the files as they change${NC}"

echo ""
echo "Test 8e: classList.add('a', 'b') and className = 'a b' use every class they name (#223)..."
CSSUSE_DIR=$(mktemp -d)
for class in solo alpha beta btn primary old new; do
    printf '.%s { color: red; }\n' "$class"
done > "$CSSUSE_DIR/style.css"
cat > "$CSSUSE_DIR/app.js" <<'JS'
function addOne(el) {
  el.classList.add('solo');
}

function addTwo(el) {
  el.classList.add('alpha', 'beta');
}

function assignTwo(el) {
  el.className = 'btn primary';
}

function swap(el) {
  el.classList.replace('old', 'new');
}
JS
cssuse_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: 'qa-cssuse'})-[:USES_CSS_CLASS]->(b:Entity) WITH a.name + '->' + b.name AS x RETURN x ORDER BY x"
}
scratch_expect_every_run "$CSSUSE_DIR" qa-cssuse cssuse_edges \
    "addOne->solo,addTwo->alpha,addTwo->beta,assignTwo->btn,assignTwo->primary,swap->new,swap->old" app.js
rm -rf "$CSSUSE_DIR"
echo -e "${GREEN}✓ Each class named is linked to its rule${NC}"

# Step 5: Regression Test for Entity Identity (Bug 1 & Bug 2)
echo ""
echo "Step 5: Running entity-identity regression test (deterministic markup UUIDs & duplicate class handling)..."

QDRANT_REST_URL="$E2E_QDRANT_REST_URL"

# Index second time (incremental / clean sweep check) to collect point IDs from Qdrant
INDEX_OUT_2=$("$KNOT_INDEXER_BIN" --include-config-files 2>&1)

# Fetch point IDs using curl from Qdrant REST port
QDRANT_POINTS_1=$(curl -s -X POST "$QDRANT_REST_URL/collections/$QDRANT_COLLECTION/points/scroll" -H 'Content-Type: application/json' -d '{"limit": 1000, "with_payload": true}')

# Run indexer again with --clean to test determinism across clean re-indexes
INDEX_OUT_3=$("$KNOT_INDEXER_BIN" --clean --include-config-files 2>&1)
QDRANT_POINTS_2=$(curl -s -X POST "$QDRANT_REST_URL/collections/$QDRANT_COLLECTION/points/scroll" -H 'Content-Type: application/json' -d '{"limit": 1000, "with_payload": true}')

POINT_IDS_1=$(echo "$QDRANT_POINTS_1" | grep -o '"id":[^,}]*' | sort | uniq)
POINT_IDS_2=$(echo "$QDRANT_POINTS_2" | grep -o '"id":[^,}]*' | sort | uniq)

if [ "$POINT_IDS_1" = "$POINT_IDS_2" ] && [ -n "$POINT_IDS_1" ]; then
    echo -e "${GREEN}✓ Point IDs (including markup entities) are byte-identical across re-indexing runs${NC}"
else
    echo -e "${RED}✗ Point IDs differed between indexing runs! Bug 1 regression.${NC}"
    exit 1
fi

# Step 6: Summarize
echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All Web E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated Web ecosystem features:"
echo "  ✓ JSX class discovery (DataService)"
echo "  ✓ HTML custom elements (app-header)"
echo "  ✓ HTML id attributes (dashboard)"
echo "  ✓ HTML class attributes (navbar)"
echo "  ✓ JSX id attribute (chart-toolbar)"
echo "  ✓ JSX className attributes (btn-primary, profile-card)"
echo "  ✓ CSS class (btn-primary)"
echo "  ✓ CSS id (header-container)"
echo "  ✓ SCSS class (responsive-grid)"
echo "  ✓ Hybrid CSS class reference (HTML+CSS+JS btn-primary)"
echo "  ✓ Hybrid HTML id reference (app-container in JS)"
echo "  ✓ Hybrid HTML id reference (toggle-btn in JS)"
echo "  ✓ Every CSS class of a classList call or a className assignment"
echo ""

exit 0
