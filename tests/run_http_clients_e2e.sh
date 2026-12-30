#!/usr/bin/env bash
# E2E Integration Test Script for HTTP client → endpoint linking (issue #46)
#
# Three repositories with no build dependency between them
# (testing_files/http_clients/): `shop-client` calls `items-server` and
# `billing-server` through declarative HTTP clients (OpenFeign, MicroProfile
# REST Client, Spring HTTP interface). The client is indexed FIRST, so the
# HTTP_CALLS edges must appear when the servers are indexed later.
#
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes shop-client, then items-server, then billing-server
# 3. Verifies `find_callers` on each handler lists its HTTP callers (CLI + MCP)
# 4. Verifies ambiguous and unrelated endpoints get no HTTP caller
# 5. Re-indexes the client (no changes) and verifies the links are stable
# 6. Re-indexes the three repositories concurrently and verifies the links converge
# 7. Edits only a server's application.yml and verifies an unchanged run relinks
#
# Usage: ./tests/run_http_clients_e2e.sh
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
FIXTURES_DIR="$SCRIPT_DIR/testing_files/http_clients"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_http_clients_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_http_clients_e2e_test"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot HTTP client linking E2E Test (#46)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?

    # The watcher of Test 404, when a check stopped the suite.
    if [ -n "${EPW_WATCH_PID:-}" ]; then
        kill "$EPW_WATCH_PID" 2>/dev/null || true
    fi

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}HTTP client E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up HTTP client E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

trap cleanup EXIT INT TERM

if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/6] Starting Docker containers...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    docker compose -f "$COMPOSE_FILE" up -d
else
    echo -e "${YELLOW}[1/6] Skipping Docker start (KNOT_E2E_EXTERNAL_DB set; expecting shared DB)${NC}"
fi

if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[2/6] Skipping wait (KNOT_E2E_EXTERNAL_DB set; orchestrator manages readiness)${NC}"
else
    echo -e "${YELLOW}[2/6] Waiting for services to be ready...${NC}"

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

cd "$PROJECT_ROOT"
knot_build_bins

index_repo() {
    local repo=$1
    shift
    echo "Indexing $repo..."
    KNOT_REPO_PATH="$FIXTURES_DIR/$repo" KNOT_REPO_NAME="$repo" \
        "$KNOT_INDEXER_BIN" "$@" > /dev/null 2>&1
    echo -e "${GREEN}✓ $repo indexed${NC}"
}

# The client goes first: the links must appear once the servers exist.
echo -e "${YELLOW}[3/6] Indexing shop-client, items-server, billing-server...${NC}"
index_repo shop-client --clean
index_repo items-server --clean
index_repo billing-server --clean

# `<handler FQN>` → its HTTP callers, as `<client file>:<client call name>`.
http_callers_cli() {
    "$KNOT_CLI_BIN" callers "$1" -r all -o json 2>/dev/null \
        | jq -r '(.http_calls // [])[] | "\(.file_path | split("/") | last):\(.name)"' \
        | LC_ALL=C sort -u | paste -sd, -
}

http_callers_mcp() {
    local request="{\"jsonrpc\":\"2.0\",\"id\":$2,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$1\",\"repo_name\":\"all\"}}}"
    echo "$request" | KNOT_REPO_PATH="$FIXTURES_DIR/shop-client" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 \
        | jq -r '.result.content[0].text' \
        | awk '/^## /{ on = ($0 ~ /^## HTTP callers/) } on && /^- \*\*`/' \
        | sed -E 's/^- \*\*`([^`]*)`.* at `([^`:]*\/)?([^`/:]*):[0-9]+`.*/\3:\1/' \
        | LC_ALL=C sort -u | paste -sd, -
}

assert_http_callers() {
    local id=$1
    local fqn=$2
    local expected=$3
    local description=$4

    echo ""
    echo "Test $id: $description ($fqn HTTP callers exactly [$expected])..."
    local cli_actual
    cli_actual=$(http_callers_cli "$fqn")
    if [ "$cli_actual" != "$expected" ]; then
        echo -e "${RED}✗ CLI: expected [$expected], got [$cli_actual]${NC}"
        "$KNOT_CLI_BIN" callers "$fqn" -r all -o markdown 2>/dev/null || true
        exit 1
    fi
    echo -e "${GREEN}✓ CLI: [$cli_actual]${NC}"
    local mcp_actual
    mcp_actual=$(http_callers_mcp "$fqn" "$id")
    if [ "$mcp_actual" != "$expected" ]; then
        echo -e "${RED}✗ MCP: expected [$expected], got [$mcp_actual]${NC}"
        exit 1
    fi
    echo -e "${GREEN}✓ MCP: [$mcp_actual]${NC}"
}

run_link_assertions() {
    assert_http_callers "${1}01" "com.example.items.ItemsController.read" \
        "ItemsClient.java:GET /api/items/{id}" \
        "Feign client found by service name, context path read from application.yml"
    assert_http_callers "${1}02" "com.example.items.ItemsController.create" \
        "ItemsRestClient.java:POST /api/items" \
        "MicroProfile client whose base URL comes from the configuration"
    assert_http_callers "${1}03" "com.example.billing.BillingController.createInvoice" \
        "BillingClient.java:POST /billing/invoices" \
        "Feign url placeholder resolved; context path read from application.properties"
    assert_http_callers "${1}04" "com.example.items.HealthController.health" "" \
        "An endpoint served by two services gets no link"
    assert_http_callers "${1}05" "com.example.billing.BillingController.health" "" \
        "The other side of the ambiguous call gets no link either"
    assert_http_callers "${1}06" "com.example.items.ItemsController.export" "" \
        "A more specific sibling endpoint never steals the call"
    assert_http_callers "${1}07" "com.example.items.ItemsController.stock" \
        "StockGateway.java:GET /api/items/{id}/stock" \
        "RestTemplate URL built on an @Value field; the test file's call is not linked"
    assert_http_callers "${1}08" "com.example.items.ItemsController.delete" \
        "StockGateway.java:DELETE /api/items/{id}" \
        "RestTemplate.delete with a variable segment"
    assert_http_callers "${1}09" "com.example.items.ItemsController.update" \
        "InventoryClient.kt:PUT /api/items/{id}" \
        "Kotlin RestClient whose unknown base URL is treated as the host"
    assert_http_callers "${1}10" "com.example.billing.BillingController.readInvoice" \
        "BillingWebClient.java:GET /billing/invoices/{number}" \
        "WebClient base URL read from the builder of the same file"
    assert_http_callers "${1}11" "com.example.billing.BillingController.refund" \
        "BillingWebClient.java:POST /billing/refunds" \
        "WebClient URI built by a uriBuilder lambda"
}

echo -e "${YELLOW}[4/6] Validating HTTP callers...${NC}"
run_link_assertions 1

echo ""
echo "Test 401: the client method keeps its own callers; explore_file lists the client calls..."
CHECKOUT=$("$KNOT_CLI_BIN" callers "com.example.shop.ItemsClient.fetch" -r all -o json 2>/dev/null \
    | jq -r '[.calls[]?.name] | join(",")')
if [ "$CHECKOUT" != "checkout" ]; then
    echo -e "${RED}✗ CLI: ItemsClient.fetch callers expected [checkout], got [$CHECKOUT]${NC}"
    exit 1
fi
EXPLORE=$("$KNOT_CLI_BIN" explore "src/main/java/com/example/shop/ItemsClient.java" -r shop-client -o markdown 2>/dev/null)
if ! echo "$EXPLORE" | grep -q "## HTTP Client Calls" || ! echo "$EXPLORE" | grep -qF 'GET /api/items/{id}'; then
    echo -e "${RED}✗ CLI: explore_file misses the HTTP Client Calls section:${NC}"
    echo "$EXPLORE"
    exit 1
fi
echo -e "${GREEN}✓ CLI: checkout → ItemsClient.fetch; ItemsClient.java lists GET /api/items/{id}${NC}"

echo ""
echo "Test 402: imperative calls are listed in their file; Map.put / Map.remove are not HTTP calls..."
STOCK_CALLS=$("$KNOT_CLI_BIN" explore "src/main/java/com/example/shop/StockGateway.java" -r shop-client -o json 2>/dev/null \
    | jq -r '[.. | objects | select(.kind? == "http_client_call") | .name] | sort | join(",")')
if [ "$STOCK_CALLS" != "DELETE /api/items/{id},GET /api/items/{id}/stock" ]; then
    echo -e "${RED}✗ CLI: StockGateway.java client calls expected [DELETE /api/items/{id},GET /api/items/{id}/stock], got [$STOCK_CALLS]${NC}"
    "$KNOT_CLI_BIN" explore "src/main/java/com/example/shop/StockGateway.java" -r shop-client -o markdown 2>/dev/null || true
    exit 1
fi
echo -e "${GREEN}✓ CLI: [$STOCK_CALLS]${NC}"

echo -e "${YELLOW}[5/6] Re-indexing shop-client (no changes): links must be stable...${NC}"
index_repo shop-client
run_link_assertions 2

# Every run recomputes the links of the whole graph: concurrent runs (cluster
# nodes sharing Neo4j) must serialize, so the last one sees every repository.
echo -e "${YELLOW}[6/6] Re-indexing the three repositories concurrently (--clean): links must converge...${NC}"
for round in 1 2; do
    index_repo shop-client --clean &
    client_pid=$!
    index_repo items-server --clean &
    items_pid=$!
    index_repo billing-server --clean &
    billing_pid=$!
    wait "$client_pid" "$items_pid" "$billing_pid"
    echo "Round $round done"
done
run_link_assertions 3

echo ""
echo "Test 403: an unchanged run relinks the calls after a server's application.yml changes its context path (#141)..."
EPU_DIR=$(mktemp -d)
mkdir -p "$EPU_DIR/srv/src/main/java/qa/inv" "$EPU_DIR/srv/src/main/resources" "$EPU_DIR/cli/src/main/java/qa/shop"
EPU_YML="$EPU_DIR/srv/src/main/resources/application.yml"
EPU_NAME='spring:\n  application:\n    name: qa-epu-inv\n'
# shellcheck disable=SC2059
printf "$EPU_NAME" > "$EPU_YML"
printf 'package qa.inv;\n\n@RestController\n@RequestMapping("/qa-epu/items")\npublic class ItemsController {\n    @GetMapping("/{id}")\n    public String read(@PathVariable long id) {\n        return "x";\n    }\n}\n' \
    > "$EPU_DIR/srv/src/main/java/qa/inv/ItemsController.java"
printf 'package qa.shop;\n\n@FeignClient(name = "qa-epu-inv", path = "/edge/qa-epu/items")\npublic interface ItemsClient {\n    @GetMapping("/{id}")\n    String fetch(@PathVariable("id") long id);\n}\n' \
    > "$EPU_DIR/cli/src/main/java/qa/shop/ItemsClient.java"
scratch_index "$EPU_DIR/srv" qa-epu-srv --clean
scratch_index "$EPU_DIR/cli" qa-epu-cli --clean
epu_links() {
    scratch_rows "MATCH (:Entity {repo_name: 'qa-epu-cli'})-[h:HTTP_CALLS]->(:Entity {repo_name: 'qa-epu-srv'}) RETURN count(h)"
}
# A run of the server in which no indexed file changed.
epu_unchanged_run() {
    KNOT_REPO_PATH="$EPU_DIR/srv" KNOT_REPO_NAME=qa-epu-srv "$KNOT_INDEXER_BIN" > "$EPU_DIR/run.log" 2>&1 \
        || scratch_fail "indexer failed on qa-epu-srv: $(cat "$EPU_DIR/run.log")"
    grep -q "No files changed" "$EPU_DIR/run.log" \
        || scratch_fail "the run of qa-epu-srv re-indexed files: $(cat "$EPU_DIR/run.log")"
}
scratch_expect "$(epu_links)" "0" "HTTP_CALLS before the server serves under /edge"
# shellcheck disable=SC2059
printf "${EPU_NAME}server:\n  servlet:\n    context-path: /edge\n" > "$EPU_YML"
epu_unchanged_run
grep -q "Linked .* HTTP client call" "$EPU_DIR/run.log" \
    || scratch_fail "the unchanged run did not relink the calls: $(cat "$EPU_DIR/run.log")"
scratch_expect "$(epu_links)" "1" "HTTP_CALLS after an unchanged run of the server gains context-path /edge"
# Nothing changed since: the links are left as they are, not recomputed.
epu_unchanged_run
if grep -q "Linked .* HTTP client call" "$EPU_DIR/run.log"; then
    scratch_fail "an unchanged run with the same HTTP facts recomputed the links: $(cat "$EPU_DIR/run.log")"
fi
scratch_expect "$(epu_links)" "1" "HTTP_CALLS after a second unchanged run"
# shellcheck disable=SC2059
printf "$EPU_NAME" > "$EPU_YML"
epu_unchanged_run
scratch_expect "$(epu_links)" "0" "HTTP_CALLS after an unchanged run of the server drops the context path"
rm -rf "$EPU_DIR"
echo -e "${GREEN}✓ The unchanged run that follows each edit of application.yml relinks the call; one with no edit leaves the links${NC}"

echo ""
echo "Test 404: --watch relinks the calls when only the server's application.yml is saved (#148)..."
EPW_DIR=$(mktemp -d)
mkdir -p "$EPW_DIR/srv/src/main/java/qa/inv" "$EPW_DIR/srv/src/main/resources" "$EPW_DIR/cli/src/main/java/qa/shop"
EPW_YML="$EPW_DIR/srv/src/main/resources/application.yml"
EPW_NAME='spring:\n  application:\n    name: qa-epw-inv\n'
# shellcheck disable=SC2059
printf "$EPW_NAME" > "$EPW_YML"
printf 'package qa.inv;\n\n@RestController\n@RequestMapping("/qa-epw/items")\npublic class ItemsController {\n    @GetMapping("/{id}")\n    public String read(@PathVariable long id) {\n        return "x";\n    }\n}\n' \
    > "$EPW_DIR/srv/src/main/java/qa/inv/ItemsController.java"
printf 'package qa.shop;\n\n@FeignClient(name = "qa-epw-inv", path = "/edge/qa-epw/items")\npublic interface ItemsClient {\n    @GetMapping("/{id}")\n    String fetch(@PathVariable("id") long id);\n}\n' \
    > "$EPW_DIR/cli/src/main/java/qa/shop/ItemsClient.java"
scratch_index "$EPW_DIR/srv" qa-epw-srv --clean
scratch_index "$EPW_DIR/cli" qa-epw-cli --clean
epw_links() {
    scratch_rows "MATCH (:Entity {repo_name: 'qa-epw-cli'})-[h:HTTP_CALLS]->(:Entity {repo_name: 'qa-epw-srv'}) RETURN count(h)"
}
# Waits up to 60 s for the server's watcher to bring the links to $1.
epw_wait_links() {
    local links=""
    for _ in $(seq 1 120); do
        links=$(epw_links)
        [ "$links" = "$1" ] && return 0
        kill -0 "$EPW_WATCH_PID" 2>/dev/null || scratch_fail "the watcher exited: $(cat "$EPW_DIR/watch.log")"
        sleep 0.5
    done
    scratch_fail "$2: expected $1 HTTP_CALLS within 60 s, got $links: $(grep -E 'Change|changed|Linked' "$EPW_DIR/watch.log")"
}
scratch_expect "$(epw_links)" "0" "HTTP_CALLS before the server serves under /edge"
RUST_LOG=info KNOT_REPO_PATH="$EPW_DIR/srv" KNOT_REPO_NAME=qa-epw-srv "$KNOT_INDEXER_BIN" --watch > "$EPW_DIR/watch.log" 2>&1 &
EPW_WATCH_PID=$!
for _ in $(seq 1 120); do
    grep -q "Watch mode enabled" "$EPW_DIR/watch.log" && break
    kill -0 "$EPW_WATCH_PID" 2>/dev/null || scratch_fail "the watcher exited: $(cat "$EPW_DIR/watch.log")"
    sleep 0.5
done
grep -q "Watch mode enabled" "$EPW_DIR/watch.log" || scratch_fail "the watcher did not start: $(cat "$EPW_DIR/watch.log")"
sleep 2
# shellcheck disable=SC2059
printf "${EPW_NAME}server:\n  servlet:\n    context-path: /edge\n" > "$EPW_YML"
epw_wait_links 1 "after saving context-path /edge"
grep -qE "Change detected in: .*application.yml|Changes detected in" "$EPW_DIR/watch.log" \
    || scratch_fail "the watcher did not report the save: $(cat "$EPW_DIR/watch.log")"
# shellcheck disable=SC2059
printf "$EPW_NAME" > "$EPW_YML"
epw_wait_links 0 "after saving application.yml without the context path"
kill "$EPW_WATCH_PID" 2>/dev/null || true
wait "$EPW_WATCH_PID" 2>/dev/null || true
EPW_WATCH_PID=""
rm -rf "$EPW_DIR"
echo -e "${GREEN}✓ Each save of application.yml starts a watch run that relinks the call${NC}"

echo ""
echo "Test 405: client paths built from another file's constant resolve, link and follow it (#190)..."
XF_DIR="$(mktemp -d)"
XF_SRV="$XF_DIR/srv/src/main/java/qa/xf"
XF_CLI="$XF_DIR/cli/src/main/java/qa/xf"
mkdir -p "$XF_SRV" "$XF_CLI"
xf_paths() {
    printf 'package qa.xf;\n\npublic final class ApiPaths {\n    public static final String ITEMS = "%s";\n}\n' "$1"
}
cat > "$XF_SRV/ItemsController.java" <<'JAVA'
package qa.xf;

@RestController
public class ItemsController {
    @GetMapping("/qaxf/items/{id}")
    public String readItem(@PathVariable("id") long id) { return ""; }

    @GetMapping("/qaxf/items/export")
    public String exportItems() { return ""; }
}
JAVA
xf_paths /qaxf/items > "$XF_CLI/ApiPaths.java"
cat > "$XF_CLI/ItemsFeign.java" <<'JAVA'
package qa.xf;

@FeignClient(name = "qa-xf-items", url = "http://qa-xf-items")
public interface ItemsFeign {
    @GetMapping(ApiPaths.ITEMS + "/{id}")
    String read(@PathVariable("id") long id);
}
JAVA
cat > "$XF_CLI/ItemsRest.java" <<'JAVA'
package qa.xf;

public class ItemsRest {
    private final RestTemplate restTemplate;

    public ItemsRest(RestTemplate restTemplate) {
        this.restTemplate = restTemplate;
    }
    public String export() {
        return restTemplate.getForObject("http://qa-xf-items" + ApiPaths.ITEMS + "/export", String.class);
    }
    public String one(long id) {
        return restTemplate.getForObject("http://qa-xf-items" + ApiPaths.ITEMS + "/" + id, String.class);
    }
}
JAVA
xf_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-xf-cli', kind: 'http_client_call'}) RETURN c.fqn ORDER BY c.fqn"
}
xf_links() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-xf-cli'})-[:HTTP_CALLS]->(e:Entity {repo_name: 'qa-xf-srv'}) WITH split(c.fqn, '[')[0] + '->' + e.name AS link RETURN link ORDER BY link"
}
scratch_index "$XF_DIR/srv" qa-xf-srv --clean
scratch_index "$XF_DIR/cli" qa-xf-cli --clean
scratch_expect "$(xf_calls)" \
    "qa.xf.ItemsFeign.read[client GET /qaxf/items/{id}],qa.xf.ItemsRest.export[client GET /qaxf/items/export],qa.xf.ItemsRest.one[client GET /qaxf/items/{id}]" "client calls"
XF_LINKS="qa.xf.ItemsFeign.read->GET /qaxf/items/{id},qa.xf.ItemsRest.export->GET /qaxf/items/export,qa.xf.ItemsRest.one->GET /qaxf/items/{id}"
scratch_expect "$(xf_links)" "$XF_LINKS" "HTTP_CALLS links"
# The constants file edited alone, then back.
xf_paths /qaxf/moved > "$XF_CLI/ApiPaths.java"
scratch_index "$XF_DIR/cli" qa-xf-cli
scratch_expect "$(xf_calls)" \
    "qa.xf.ItemsFeign.read[client GET /qaxf/moved/{id}],qa.xf.ItemsRest.export[client GET /qaxf/moved/export],qa.xf.ItemsRest.one[client GET /qaxf/moved/{id}]" "client calls after editing ApiPaths.java"
scratch_expect "$(xf_links)" "" "HTTP_CALLS links after editing ApiPaths.java"
xf_paths /qaxf/items > "$XF_CLI/ApiPaths.java"
scratch_index "$XF_DIR/cli" qa-xf-cli
scratch_expect "$(xf_links)" "$XF_LINKS" "HTTP_CALLS links after restoring ApiPaths.java"
rm -rf "$XF_DIR"
echo -e "${GREEN}✓ Feign and RestTemplate paths take ApiPaths.ITEMS, and follow an edit of its file alone${NC}"

# The configuration of a repository is read on every run. A document YAML
# cannot read was read forever, whatever the repository, and the value Maven
# replaces, `@project.version@`, makes one of an application.yml.
echo ""
echo "Test 406: an application.yml YAML cannot read ends the run, its other documents and Maven tokens read..."
YE_DIR="$(mktemp -d)"
YE_SRC="src/main/java/qa/ye"
mkdir -p "$YE_DIR/srv/$YE_SRC" "$YE_DIR/srv/src/main/resources" "$YE_DIR/cli/$YE_SRC"
printf 'info:\n  version: @project.version@\nserver:\n  servlet:\n    context-path: /qaye\n---\nbroken: [\n' > "$YE_DIR/srv/src/main/resources/application.yml"
printf 'package qa.ye;\n\n@RestController\npublic class Items {\n    @GetMapping("/items/{id}")\n    public String item(@PathVariable long id) { return ""; }\n}\n' > "$YE_DIR/srv/$YE_SRC/Items.java"
printf 'package qa.ye;\n\n@FeignClient(name = "items")\npublic interface ItemsClient {\n    @GetMapping("/qaye/items/{id}")\n    String read(@PathVariable long id);\n}\n' > "$YE_DIR/cli/$YE_SRC/ItemsClient.java"
for ye_repo in srv cli; do
    KNOT_REPO_PATH="$YE_DIR/$ye_repo" KNOT_REPO_NAME="qa-ye-$ye_repo" timeout 120 "$KNOT_INDEXER_BIN" --clean > "$YE_DIR/run.log" 2>&1 \
        || scratch_fail "the run of qa-ye-$ye_repo failed or did not end within 120 s: $(tail -3 "$YE_DIR/run.log")"
done
scratch_expect "$(scratch_rows "MATCH (c:Entity {repo_name: 'qa-ye-cli'})-[:HTTP_CALLS]->(e:Entity {repo_name: 'qa-ye-srv'}) WITH split(c.fqn, '[')[0] + '->' + e.name AS link RETURN link ORDER BY link")" \
    "qa.ye.ItemsClient.read->GET /items/{id}" "HTTP_CALLS links through the context path"
rm -rf "$YE_DIR"
echo -e "${GREEN}✓ The run ends and takes the context path next to @project.version@${NC}"

echo ""
echo "Test 407: a \$ in a path links as any other character, in Java and in Kotlin (#275)..."
OD_DIR="$(mktemp -d)"
mkdir -p "$OD_DIR/srv" "$OD_DIR/ktsrv" "$OD_DIR/cli"
cat > "$OD_DIR/srv/Metadata.java" <<'JAVA'
package qa.od;

@ApplicationPath(/* it's the root */ "/odata/$v4")
public class Metadata extends Application {
}

@Path("/$metadata")
class MetadataResource {
    @GET
    public String read() { return ""; }

    @POST
    @Path("/$batch")
    public String batch() { return ""; }
}
JAVA
# A template of Kotlin, in an annotation read without the constants of its file.
printf 'package qa.od\n\nconst val ROOT = "root"\n\n@ApplicationPath("/\\$v4/$ROOT")\nclass KotlinApp : Application()\n' > "$OD_DIR/ktsrv/KotlinApp.kt"
cat > "$OD_DIR/cli/JavaClient.java" <<'JAVA'
package qa.od;

public class JavaClient {
    private final RestTemplate rest = new RestTemplate();

    public String read() { return rest.getForObject("http://qa-od/odata/$v4/$metadata", String.class); }
}
JAVA
cat > "$OD_DIR/cli/KotlinClient.kt" <<'KOTLIN'
package qa.od

const val METADATA = $$"/odata/$v4/$metadata"

class KotlinClient(private val rest: RestTemplate) {
    fun read(): String? {
        /* it's gone /* nested */ rest.getForObject("http://qa-od/gone", String::class.java) */
        return rest.getForObject("http://qa-od$METADATA", String::class.java)
    }

    fun batch(): String? = rest.postForObject("http://qa-od/odata/\$v4/${'$'}metadata/\$batch", null, String::class.java)
}
KOTLIN
for od_repo in srv ktsrv cli; do
    scratch_index "$OD_DIR/$od_repo" "qa-od-$od_repo" --clean
done
scratch_expect "$(scratch_rows "MATCH (c:Entity {repo_name: 'qa-od-cli', kind: 'http_client_call'}) WITH split(c.fqn, '[')[0] + ' ' + c.name AS call RETURN call ORDER BY call")" \
    'qa.od.JavaClient.read GET /odata/$v4/$metadata,qa.od.KotlinClient.batch POST /odata/$v4/$metadata/$batch,qa.od.KotlinClient.read GET /odata/$v4/$metadata' "client calls"
scratch_expect "$(scratch_rows "MATCH (c:Entity {repo_name: 'qa-od-cli'})-[:HTTP_CALLS]->(e:Entity {repo_name: 'qa-od-srv'}) WITH split(c.fqn, '[')[0] + '->' + e.name AS link RETURN link ORDER BY link")" \
    'qa.od.JavaClient.read->GET /$metadata,qa.od.KotlinClient.batch->POST /$metadata/$batch,qa.od.KotlinClient.read->GET /$metadata' "HTTP_CALLS links"
scratch_expect "$(scratch_rows "MATCH (r:Repository) WHERE r.name IN ['qa-od-srv', 'qa-od-ktsrv'] UNWIND r.http_context_paths AS path RETURN path ORDER BY path")" \
    '/$v4/<ROOT>,/odata/$v4' "the paths of the applications"
rm -rf "$OD_DIR"
echo -e "${GREEN}✓ The calls to /\$metadata and /\$batch reach their handlers, through @ApplicationPath(\"/odata/\$v4\")${NC}"

# The clients declare every name of Api too: read from their own file, the
# calls reached the other service.
echo ""
echo "Test 408: a client built from Api.HOST calls that host, whatever its own HOST is (#279)..."
HO_DIR="$(mktemp -d)"
for ho_repo in items other; do
    mkdir -p "$HO_DIR/$ho_repo/src/main/resources"
    printf 'spring.application.name=qa-ho-%s\n' "$ho_repo" > "$HO_DIR/$ho_repo/src/main/resources/application.properties"
    printf 'package qa.ho;\n\n@RestController\npublic class Items {\n    @GetMapping({"/items", "/v1/items"})\n    public String items() { return ""; }\n}\n' > "$HO_DIR/$ho_repo/Items.java"
done
mkdir -p "$HO_DIR/cli"
cat > "$HO_DIR/cli/Api.java" <<'JAVA'
package qa.ho;

public final class Api {
    public static final String SERVICE = "qa-ho-items";
    public static final String HOST = "http://qa-ho-items/v1";
}
JAVA
cat > "$HO_DIR/cli/JavaClient.java" <<'JAVA'
package qa.ho;

public class JavaClient {
    private static final String HOST = "http://qa-ho-other";
    private static final String ITEMS = Api.HOST + "/items";
    private final RestTemplate rest = new RestTemplate();

    public String read() { return rest.getForObject(Api.HOST + "/items", String.class); }

    public String through() { return rest.getForObject(ITEMS, String.class); }

    public String own() { return rest.getForObject(HOST + "/items", String.class); }
}
JAVA
cat > "$HO_DIR/cli/ItemsFeign.java" <<'JAVA'
package qa.ho;

@FeignClient(name = Api.SERVICE)
public interface ItemsFeign {
    String SERVICE = "qa-ho-other";

    @GetMapping("/v1/items")
    String read();
}
JAVA
cat > "$HO_DIR/cli/KotlinClient.kt" <<'KOTLIN'
package qa.ho

class KotlinClient(private val rest: RestTemplate) {
    fun read(): String? = rest.getForObject("${Api.HOST}/items", String::class.java)

    companion object {
        private const val HOST = "http://qa-ho-other"
    }
}
KOTLIN
for ho_repo in items other; do
    scratch_index "$HO_DIR/$ho_repo" "qa-ho-$ho_repo" --clean
done
ho_links() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-ho-cli'})-[:HTTP_CALLS]->(e:Entity) WITH split(c.fqn, '[')[0] + '->' + e.repo_name + ' ' + e.name AS link RETURN link ORDER BY link"
}
scratch_expect_every_run "$HO_DIR/cli" qa-ho-cli ho_links \
    "qa.ho.ItemsFeign.read->qa-ho-items GET /v1/items,qa.ho.JavaClient.own->qa-ho-other GET /items,qa.ho.JavaClient.read->qa-ho-items GET /v1/items,qa.ho.JavaClient.through->qa-ho-items GET /v1/items,qa.ho.KotlinClient.read->qa-ho-items GET /v1/items" \
    JavaClient.java ItemsFeign.java KotlinClient.kt
rm -rf "$HO_DIR"
echo -e "${GREEN}✓ Api.HOST and Api.SERVICE lead to their service, the HOST of the client to its own${NC}"

# Two clients of a file give one name to different hosts: both called that of
# the last one.
echo ""
echo "Test 409: the clients of a file each call their own HOST and url (#283, #284)..."
OH_DIR="$(mktemp -d)"
mkdir -p "$OH_DIR/src/main/resources"
printf 'items.url=http://qa-oh-items\norders.url=http://qa-oh-orders\n' > "$OH_DIR/src/main/resources/application.properties"
cat > "$OH_DIR/Hosts.java" <<'JAVA'
package qa.oh;

public final class Hosts {
    public static final class Items {
        public static final String URL = "http://qa-oh-items/v1";
    }
}
JAVA
cat > "$OH_DIR/Clients.java" <<'JAVA'
package qa.oh;

class ItemsClient {
    private static final String HOST = "http://qa-oh-items";
    @Value("${items.url}")
    private String url;
    private RestTemplate rest;

    public String byHost() { return rest.getForObject(HOST + "/items", String.class); }

    public String byUrl() { return rest.getForObject(url + "/items", String.class); }

    public String nested() { return rest.getForObject(Hosts.Items.URL + "/items", String.class); }
}

class OrdersClient {
    private static final String HOST = "http://qa-oh-orders";
    @Value("${orders.url}")
    private String url;
    private RestTemplate rest;

    public String byHost() { return rest.getForObject(HOST + "/orders", String.class); }

    public String byUrl() { return rest.getForObject(url + "/orders", String.class); }
}
JAVA
cat > "$OH_DIR/Clients.kt" <<'KOTLIN'
package qa.oh.kt

class ItemsClient(private val rest: RestTemplate) {
    fun byHost(): String? = rest.getForObject("$HOST/items", String::class.java)

    companion object {
        private const val HOST = "http://qa-oh-items"
    }
}

class OrdersClient(private val rest: RestTemplate) {
    fun byHost(): String? = rest.getForObject("$HOST/orders", String::class.java)

    companion object {
        private const val HOST = "http://qa-oh-orders"
    }
}
KOTLIN
own_hosts() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-oh-cli', kind: 'http_client_call'}) WITH split(c.fqn, '[')[0] + ' ' + c.name + ' ' + coalesce(c.signature, '') AS call RETURN call ORDER BY call"
}
scratch_expect_every_run "$OH_DIR" qa-oh-cli own_hosts \
    "qa.oh.ItemsClient.byHost GET /items service: qa-oh-items,qa.oh.ItemsClient.byUrl GET /items service: qa-oh-items,qa.oh.ItemsClient.nested GET /v1/items service: qa-oh-items,qa.oh.OrdersClient.byHost GET /orders service: qa-oh-orders,qa.oh.OrdersClient.byUrl GET /orders service: qa-oh-orders,qa.oh.kt.ItemsClient.byHost GET /items service: qa-oh-items,qa.oh.kt.OrdersClient.byHost GET /orders service: qa-oh-orders" \
    Clients.java Clients.kt
rm -rf "$OH_DIR"
echo -e "${GREEN}✓ HOST and url are those of the client naming them, Hosts.Items.URL that of the other file${NC}"

# A constant of another file is built from that of a third one: the calls were
# lost, or reached the other service.
echo ""
echo "Test 410: a client built from a chain of constants calls the host the last one gives (#286)..."
CC_DIR="$(mktemp -d)"
for cc_server in "items /v1" "shop "; do
    cc_repo=${cc_server%% *}
    mkdir -p "$CC_DIR/$cc_repo/src/main/resources"
    printf 'spring.application.name=qa-cc-%s\n' "$cc_repo" > "$CC_DIR/$cc_repo/src/main/resources/application.properties"
    printf 'package qa.cc;\n\n@RestController\npublic class Orders {\n    @GetMapping("%s/orders")\n    public String orders() { return ""; }\n}\n' "${cc_server#* }" > "$CC_DIR/$cc_repo/Orders.java"
    scratch_index "$CC_DIR/$cc_repo" "qa-cc-$cc_repo" --clean
done
mkdir -p "$CC_DIR/cli/src/main/resources"
printf 'orders.url=http://qa-cc-items/v1\n' > "$CC_DIR/cli/src/main/resources/application.properties"
printf 'package qa.cc;\n\npublic interface Hosts {\n    String ITEMS = "http://qa-cc-items";\n}\n' > "$CC_DIR/cli/Hosts.java"
cat > "$CC_DIR/cli/Urls.java" <<'JAVA'
package qa.cc;

public final class Urls implements Hosts {
    public static final String V1 = Hosts.ITEMS + "/v1";
    public static final String ORDERS = V1 + "/orders";
    public static final String SETTING = "${orders.url}";
}
JAVA
cat > "$CC_DIR/cli/JavaClient.java" <<'JAVA'
package qa.cc;

public class JavaClient {
    private final RestTemplate rest = new RestTemplate();

    public String whole() { return rest.getForObject(Urls.ORDERS, String.class); }

    public String part() { return rest.getForObject(Urls.V1 + "/orders", String.class); }

    public String inherited() { return rest.getForObject(Urls.ITEMS + "/v1/orders", String.class); }
}
JAVA
cat > "$CC_DIR/cli/Declared.java" <<'JAVA'
package qa.cc;

@FeignClient(name = "qa-cc-gateway", url = Urls.V1)
interface ByConstant {
    @GetMapping("/orders")
    String orders();
}

@FeignClient(name = "qa-cc-gateway", url = Urls.SETTING)
interface BySetting {
    @GetMapping("/orders")
    String orders();
}

@HttpExchange(Urls.V1)
interface Exchange {
    @GetExchange("/orders")
    String orders();
}
JAVA
printf 'package qa.cc\n\nclass KotlinClient(private val rest: RestTemplate) {\n    fun part(): String? = rest.getForObject("${Urls.V1}/orders", String::class.java)\n}\n' > "$CC_DIR/cli/KotlinClient.kt"
cc_calls() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-cc-cli', kind: 'http_client_call'}) OPTIONAL MATCH (c)-[:HTTP_CALLS]->(e:Entity) WITH split(c.fqn, '[')[0] + ' ' + c.name + ' ' + coalesce(c.signature, '') + ' -> ' + coalesce(e.repo_name, 'none') AS call RETURN call ORDER BY call"
}
CC_ORDERS="GET /v1/orders service:"
scratch_expect_every_run "$CC_DIR/cli" qa-cc-cli cc_calls \
    "qa.cc.ByConstant.orders $CC_ORDERS qa-cc-gateway | qa-cc-items -> qa-cc-items,qa.cc.BySetting.orders $CC_ORDERS qa-cc-gateway | qa-cc-items -> qa-cc-items,qa.cc.Exchange.orders $CC_ORDERS qa-cc-items -> qa-cc-items,qa.cc.JavaClient.inherited $CC_ORDERS qa-cc-items -> qa-cc-items,qa.cc.JavaClient.part $CC_ORDERS qa-cc-items -> qa-cc-items,qa.cc.JavaClient.whole $CC_ORDERS qa-cc-items -> qa-cc-items,qa.cc.KotlinClient.part $CC_ORDERS qa-cc-items -> qa-cc-items" \
    JavaClient.java Declared.java KotlinClient.kt Urls.java
rm -rf "$CC_DIR"
echo -e "${GREEN}✓ Urls.ORDERS, built from Hosts.ITEMS, leads every client to its service${NC}"

# Each module of the clients has a Hosts of its own.
echo ""
echo "Test 411: a client calls the host its own module declares (#287)..."
MH_DIR="$(mktemp -d)"
for mh_server in billing orders; do
    mkdir -p "$MH_DIR/$mh_server/src/main/resources"
    printf 'spring.application.name=qa-mh-%s\n' "$mh_server" > "$MH_DIR/$mh_server/src/main/resources/application.properties"
    printf 'package qa.mh;\n\n@RestController\npublic class Server {\n    @GetMapping("/v1/list")\n    public String list() { return ""; }\n}\n' > "$MH_DIR/$mh_server/Server.java"
    scratch_index "$MH_DIR/$mh_server" "qa-mh-$mh_server" --clean
    mh_src="$MH_DIR/cli/$mh_server/src/main/java/qa/mh"
    mkdir -p "$mh_src"
    printf 'package qa.mh;\n\npublic final class Hosts {\n    public static final String LIST = "http://qa-mh-%s/v1/list";\n}\n' "$mh_server" > "$mh_src/Hosts.java"
    printf 'package qa.mh;\n\npublic class Client {\n    private RestTemplate rest;\n\n    public String list() { return rest.getForObject(Hosts.LIST, String.class); }\n}\n' > "$mh_src/Client.java"
done
mh_links() {
    scratch_rows "MATCH (c:Entity {repo_name: 'qa-mh-cli', kind: 'http_client_call'}) OPTIONAL MATCH (c)-[:HTTP_CALLS]->(e:Entity) WITH split(c.file_path, '/')[0] + ' ' + c.name + ' -> ' + coalesce(e.repo_name, 'none') AS call RETURN call ORDER BY call"
}
scratch_expect_every_run "$MH_DIR/cli" qa-mh-cli mh_links \
    "billing GET /v1/list -> qa-mh-billing,orders GET /v1/list -> qa-mh-orders" \
    orders/src/main/java/qa/mh/Client.java billing/src/main/java/qa/mh/Hosts.java
rm -rf "$MH_DIR"
echo -e "${GREEN}✓ Hosts.LIST is that of the module of the client${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All HTTP client E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated HTTP client linking features:"
echo "  ✓ OpenFeign, MicroProfile REST Client and Spring HTTP interfaces"
echo "  ✓ RestTemplate, WebClient and RestClient calls (Java and Kotlin), test code excluded"
echo "  ✓ Base URLs and placeholders resolved from application.yml / .properties"
echo "  ✓ Context paths read from the server configuration (optional in the client path)"
echo "  ✓ Service-name narrowing; ambiguous calls are not linked"
echo "  ✓ Links independent of indexing order and stable on re-index"
echo "  ✓ Concurrent indexer runs converge to the same links"
echo "  ✓ An unchanged run relinks after a server's configuration changes"
echo "  ✓ --watch relinks when only a server's application.yml is saved"
echo "  ✓ Paths built from constants of other files resolve and follow them"
echo "  ✓ A configuration file with an error is read once, its other documents kept"
echo "  ✓ A \$ that starts no template stays in the paths of clients and servers"
echo "  ✓ A constant named by its type is never one the client declares under that name"
echo "  ✓ The clients of a file each have constants and @Value fields of their own (#283)"
echo "  ✓ A constant built from those of a third file has its host and its path (#286)"
echo "  ✓ A client calls the host its own module declares (#287)"
echo ""

exit 0
