#!/usr/bin/env bash
# E2E Integration Test Script for incremental re-indexing (issue #53)
#
# A copy of testing_files/incremental/v1 is indexed, then replaced by v2 and
# re-indexed incrementally (no --clean). In v2, Ledger.post moved down a few
# lines, Ledger.audit was removed and Obsolete.java was deleted. Every entity
# of a modified file must be replaced, never left next to its new copy, and
# the edges from unchanged files (Invoicer.bill → post) must follow it, while
# those into removed entities (Auditor.check → audit) disappear.
#
# 1. Spins up isolated Neo4j and Qdrant instances on free ports
# 2. Indexes v1 (full run)
# 3. Replaces the tree with v2 and re-indexes incrementally
# 4. Verifies explore_file, find_callers (CLI + MCP) and search see one copy
#    of each entity, and none of the removed ones
# 5. Wipes the repository from both databases and re-indexes without --clean:
#    the state file left on disk must not stop a full index (issue #57)
# 6. Re-indexes a class alone: its OVERRIDES edge to the unchanged interface
#    it implements must survive (issue #61)
# 7. Same for a C# class: its EXTENDS, IMPLEMENTS and OVERRIDES edges to an
#    unchanged base class (with a same-named constructor) and interface
#    must survive (issue #67)
# 8. An endpoint path built from a constant of another file follows an edit,
#    a deletion and a re-creation of that file alone (Java class constant,
#    Kotlin object constant; issue #74)
# 9. Moving a C file or a Kotlin file (same package) to another directory
#    keeps the CALLS edges from unchanged callers (issue #76)
# 10. Same as 8 for a Kotlin top-level const val of another file of the
#     package (issues #74 and #79)
# 11. Same for Java constants taken from `import static`, single and on
#     demand (issue #80)
# 12. A Kotlin top-level const val that resolved nowhere is picked up once a
#     file added to the package declares it (issue #81)
# 13. A JavaScript file re-indexed alone keeps its edges to the HTML id and
#     CSS class of unchanged files (issue #88)
# 14. A TypeScript subclass re-indexed alone keeps this.m() bound to the
#     method of its grandparent, not to a homonym (issue #89)
# 15. Kotlin routes keep the constants of a file outside their package
#     directory when only the controllers are re-indexed (issue #90)
# 19. A Python caller re-indexed alone keeps ClassName() bound to the
#     __init__ of a class of an unchanged file, inherited or not (issue #103)
# 20. A Kotlin top-level const val, or a Java constants class, added later
#     in another directory than the controller's is picked up (issue #105)
# 21. A C++ caller re-indexed alone keeps its calls to the overloads an
#     unchanged header declares, each by its arity (issue #112)
# 22. The aggregator of a Varnish built-in sub stays single when one of its
#     files is edited, and moves when its owner is deleted (issue #114)
# 25. A caller, or a subclass, indexed before what it refers to is linked by
#     the run that adds it (issue #192)
# 26. A signature edited keeps its unchanged callers, those of another
#     repository included (issue #193)
# 27. What an unchanged file refers to follows the other files as a full run
#     would: superclasses, homonyms, default exports, a run cut short
# 28. A reference to what several files declare under one FQN always goes to
#     the same one, whatever files a run re-indexes (issue #195)
# 29. The traits of a Rust type follow the impl blocks of the other files
#     (issue #198)
# 30. Calls follow a C function that becomes static, or visible again
#     (issue #200)
# 31. A VCL file added after the files including it is linked to them
#     (issue #203)
# 40. Java routes built from the constants of a Kotlin file follow its edits,
#     the name it gives its class and the directory it is in (issue #274)
# 41. Same for the constants of a type nested in another file, and for those
#     inherited from it (issues #283 and #284)
# 42. Same for those built from the constants of a third file (issue #286)
# 43. A route follows the constants its own module declares, added after those
#     of another one or edited with them (issue #287)
# 44. Calls follow the classes their own module or project declares, added
#     after those of another one, edited and removed, and a C# project added
#     around the part of a class (issue #289)
# 45. Rust callers follow the re-exports their names come through, one glob
#     behind another, and the private imports of the module around (issue #303)
# 46. Rust callers follow the traits of the type their value is named after:
#     gained, lost or replaced, in any file, for what the type is used as, for
#     `str` or for any type (issue #308)
# 47. Callers follow the superclass of the type their value is named after, in
#     every other language: replaced, removed, added, or edited a level up, and
#     so for the type itself, deleted and added (issue #313)
# 48. Calls follow a superclass that everything of a module brings, one of a
#     class exported without a name, one of a library, and one replaced by
#     another of the same name
#
# Usage: ./tests/run_incremental_e2e.sh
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
FIXTURES_DIR="$SCRIPT_DIR/testing_files/incremental"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_incremental_data"
WORK_DIR="$(mktemp -d)"
REPO_NAME="incremental_e2e_repo"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_REST_URL="$E2E_QDRANT_REST_URL"
QDRANT_COLLECTION="knot_incremental_e2e_test"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot incremental re-index E2E Test (#53)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?
    rm -rf "$WORK_DIR"

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Incremental E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up incremental E2E test environment...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}

trap cleanup EXIT INT TERM

if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/4] Starting Docker containers...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    docker compose -f "$COMPOSE_FILE" up -d
else
    echo -e "${YELLOW}[1/4] Skipping Docker start (KNOT_E2E_EXTERNAL_DB set; expecting shared DB)${NC}"
fi

if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[2/4] Skipping wait (KNOT_E2E_EXTERNAL_DB set; orchestrator manages readiness)${NC}"
else
    echo -e "${YELLOW}[2/4] Waiting for services to be ready...${NC}"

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

LEDGER_FQN="com.example.knot.incr.Ledger"
LEDGER_FILE="src/main/java/com/example/knot/incr/Ledger.java"

index_work_tree() {
    KNOT_REPO_PATH="$WORK_DIR" KNOT_REPO_NAME="$REPO_NAME" "$KNOT_INDEXER_BIN" "$@" > /dev/null 2>&1
}

echo -e "${YELLOW}[3/4] Indexing v1, then v2 incrementally...${NC}"
cp -r "$FIXTURES_DIR/v1/." "$WORK_DIR/"
index_work_tree --clean
echo -e "${GREEN}✓ v1 indexed${NC}"
auditor_audit_refs() {
    "$KNOT_CLI_BIN" explore "src/main/java/com/example/knot/incr/Auditor.java" -r "$REPO_NAME" -o json 2>/dev/null \
        | jq -r '[.outgoing_references[]? | tostring | select(test("audit"))] | length'
}
V1_AUDIT_REFS=$(auditor_audit_refs)
if [ "$V1_AUDIT_REFS" -lt 1 ]; then
    echo -e "${RED}✗ v1: Auditor.check must reference Ledger.audit before the change${NC}"
    exit 1
fi
rm -rf "$WORK_DIR/src"
cp -r "$FIXTURES_DIR/v2/." "$WORK_DIR/"
index_work_tree
echo -e "${GREEN}✓ v2 indexed incrementally${NC}"

fail() {
    echo -e "${RED}✗ $1${NC}"
    shift
    for detail in "$@"; do echo "$detail"; done
    exit 1
}

# Distinct start lines of the entities whose `$2` field is `$3` in the JSON
# answer `$1` (explore_file rows carry `name`, search rows `fqn`).
start_lines() {
    echo "$1" | jq -r --arg field "$2" --arg value "$3" \
        '[.. | objects | select(.[$field]? == $value and .start_line? != null) | .start_line] | unique | map(tostring) | join(",")'
}

echo -e "${YELLOW}[4/4] Validating the index after the incremental run...${NC}"

echo ""
echo "Test 1: explore_file lists each entity of the modified file once, and not the removed one..."
EXPLORE=$("$KNOT_CLI_BIN" explore "$LEDGER_FILE" -r "$REPO_NAME" -o json 2>/dev/null)
CLASS_LINES=$(start_lines "$EXPLORE" name "Ledger")
POST_LINES=$(start_lines "$EXPLORE" name "post")
AUDIT_LINES=$(start_lines "$EXPLORE" name "audit")
[ "$CLASS_LINES" = "4" ] || fail "explore: class Ledger expected at line [4] only, got [$CLASS_LINES]" "$EXPLORE"
[ "$POST_LINES" = "8" ] || fail "explore: Ledger.post expected at line [8] only, got [$POST_LINES]" "$EXPLORE"
[ -z "$AUDIT_LINES" ] || fail "explore: the removed Ledger.audit is still indexed at [$AUDIT_LINES]" "$EXPLORE"
echo -e "${GREEN}✓ CLI: Ledger once (line 4), Ledger.post once (line 8), Ledger.audit gone${NC}"

echo ""
echo "Test 2: find_callers resolves the moved method to one target with one caller..."
CALLERS=$("$KNOT_CLI_BIN" callers "$LEDGER_FQN.post" -r "$REPO_NAME" -o json 2>/dev/null)
TARGETS=$(echo "$CALLERS" | jq -r '[.resolution.targets[].start_line] | map(tostring) | join(",")')
CALLS=$(echo "$CALLERS" | jq -r '[.calls[].name] | join(",")')
[ "$TARGETS" = "8" ] || fail "callers: Ledger.post expected one target at line [8], got [$TARGETS]" "$CALLERS"
[ "$CALLS" = "bill" ] || fail "callers: Ledger.post expected callers [bill], got [$CALLS]" "$CALLERS"
echo -e "${GREEN}✓ CLI: one target (line 8), callers [bill]${NC}"
MCP_REQUEST="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"find_callers\",\"arguments\":{\"entity_name\":\"$LEDGER_FQN.post\",\"repo_name\":\"$REPO_NAME\"}}}"
MCP_TEXT=$(echo "$MCP_REQUEST" | KNOT_REPO_PATH="$WORK_DIR" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
echo "$MCP_TEXT" | grep -q "^Resolved to 1 target" || fail "MCP: Ledger.post must resolve to one target" "$MCP_TEXT"
MCP_ROWS=$(echo "$MCP_TEXT" | grep -c '^- \*\*`bill`' || true)
[ "$MCP_ROWS" = "1" ] || fail "MCP: expected one bill row, got $MCP_ROWS" "$MCP_TEXT"
echo -e "${GREEN}✓ MCP: one target, one caller row${NC}"

echo ""
echo "Test 3: the removed method and the deleted file are gone..."
AUDIT_TARGETS=$("$KNOT_CLI_BIN" callers "$LEDGER_FQN.audit" -r "$REPO_NAME" -o json 2>/dev/null \
    | jq -r '[.resolution.targets[]?] | length')
[ "$AUDIT_TARGETS" = "0" ] || fail "callers: the removed Ledger.audit still resolves to $AUDIT_TARGETS target(s)"
CHECK_CALLS=$(auditor_audit_refs)
[ "$CHECK_CALLS" = "0" ] || fail "explore: the unchanged Auditor.check still points at the removed Ledger.audit"
OBSOLETE=$("$KNOT_CLI_BIN" explore "src/main/java/com/example/knot/incr/Obsolete.java" -r "$REPO_NAME" -o json 2>/dev/null)
OBSOLETE_LINES=$(start_lines "$OBSOLETE" name "retire")
[ -z "$OBSOLETE_LINES" ] || fail "explore: Obsolete.retire of the deleted file is still indexed" "$OBSOLETE"
echo -e "${GREEN}✓ CLI: Ledger.audit, its edge from the unchanged Auditor and Obsolete.java are gone${NC}"

echo ""
echo "Test 4: the vector index holds one copy of the moved method..."
SEARCH=$("$KNOT_CLI_BIN" search "ledger post records one entry" -r "$REPO_NAME" -m 20 -o json 2>/dev/null)
SEARCH_LINES=$(start_lines "$SEARCH" fqn "$LEDGER_FQN.post")
[ "$SEARCH_LINES" = "8" ] || fail "search: Ledger.post expected at line [8] only, got [$SEARCH_LINES]" "$SEARCH"
SEARCH_AUDIT=$(start_lines "$SEARCH" fqn "$LEDGER_FQN.audit")
[ -z "$SEARCH_AUDIT" ] || fail "search: the removed Ledger.audit is still in the vector index at [$SEARCH_AUDIT]" "$SEARCH"
echo -e "${GREEN}✓ CLI: search returns Ledger.post once (line 8), no Ledger.audit${NC}"

echo ""
echo "Test 5: a repository wiped from the databases is indexed in full again despite its state file (#57)..."
[ -f "$WORK_DIR/.knot/index_state.json" ] || fail "the incremental run left no state file to test with"
neo4j_query_rows "MATCH (n) WHERE n.repo_name = '$REPO_NAME' DETACH DELETE n" >/dev/null
neo4j_query_rows "MATCH (r:Repository {name: '$REPO_NAME'}) DETACH DELETE r" >/dev/null
curl -sS -X DELETE "$QDRANT_REST_URL/collections/$QDRANT_COLLECTION" >/dev/null
WIPED=$("$KNOT_CLI_BIN" explore "$LEDGER_FILE" -r "$REPO_NAME" -o json 2>/dev/null || true)
[ -z "$(start_lines "$WIPED" name "post")" ] || fail "wipe: Ledger.post is still in the graph" "$WIPED"
index_work_tree
EXPLORE=$("$KNOT_CLI_BIN" explore "$LEDGER_FILE" -r "$REPO_NAME" -o json 2>/dev/null)
POST_LINES=$(start_lines "$EXPLORE" name "post")
[ "$POST_LINES" = "8" ] || fail "re-index: Ledger.post expected at line [8], got [$POST_LINES]; the run trusted the state file and skipped every file" "$EXPLORE"
SEARCH=$("$KNOT_CLI_BIN" search "ledger post records one entry" -r "$REPO_NAME" -m 20 -o json 2>/dev/null)
SEARCH_LINES=$(start_lines "$SEARCH" fqn "$LEDGER_FQN.post")
[ "$SEARCH_LINES" = "8" ] || fail "re-index: search expected Ledger.post at line [8], got [$SEARCH_LINES]" "$SEARCH"
echo -e "${GREEN}✓ Every file indexed again: explore and search return Ledger.post (line 8)${NC}"

echo ""
echo "Test 6: re-indexing only an implementing class keeps its OVERRIDES edge to the unchanged interface (#61)..."
OVR_DIR="$WORK_DIR/overrides"
OVR_REPO="incremental_overrides_e2e_repo"
OVR_PKG="$OVR_DIR/src/com/qa/ovr"
mkdir -p "$OVR_PKG"
printf 'package com.qa.ovr;\npublic interface Shape {\n    double area();\n}\n' > "$OVR_PKG/Shape.java"
printf 'package com.qa.ovr;\npublic class Square implements Shape {\n    @Override\n    public double area() { return 4.0; }\n}\n' > "$OVR_PKG/Square.java"
printf 'package com.qa.ovr;\npublic class Report {\n    public double total(Shape s) { return s.area(); }\n}\n' > "$OVR_PKG/Report.java"
overrides_count() {
    neo4j_query_value "MATCH (m:Entity {repo_name: '$OVR_REPO', fqn: 'com.qa.ovr.Square.area'})-[r:OVERRIDES]->(:Entity {fqn: 'com.qa.ovr.Shape.area'}) RETURN count(r)"
}
KNOT_REPO_PATH="$OVR_DIR" KNOT_REPO_NAME="$OVR_REPO" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
[ "$(overrides_count)" = "1" ] || fail "full index: Square.area expected one OVERRIDES edge to Shape.area, got $(overrides_count)"
printf '// edited\n' >> "$OVR_PKG/Square.java"
KNOT_REPO_PATH="$OVR_DIR" KNOT_REPO_NAME="$OVR_REPO" "$KNOT_INDEXER_BIN" > /dev/null 2>&1
[ "$(overrides_count)" = "1" ] || fail "incremental: Square.area expected one OVERRIDES edge to Shape.area, got $(overrides_count)"
OVR_CALLERS=$("$KNOT_CLI_BIN" callers com.qa.ovr.Square.area -r "$OVR_REPO" -o markdown 2>/dev/null)
echo "$OVR_CALLERS" | grep -q "Overrides" || fail "callers: Square.area lost its Overrides group" "$OVR_CALLERS"
echo -e "${GREEN}✓ Square.area still overrides Shape.area after Square.java alone was re-indexed${NC}"

echo ""
echo "Test 7: re-indexing only a C# class keeps its edges to the unchanged base class and interface (#67)..."
CS_DIR="$WORK_DIR/csharp_overrides"
CS_REPO="incremental_csharp_overrides_e2e_repo"
mkdir -p "$CS_DIR"
printf 'namespace Qa.Cs\n{\n    public interface IShape\n    {\n        double Area();\n    }\n}\n' > "$CS_DIR/IShape.cs"
printf 'namespace Qa.Cs\n{\n    public abstract class ShapeBase\n    {\n        protected ShapeBase() { }\n        public abstract string Label();\n    }\n}\n' > "$CS_DIR/ShapeBase.cs"
printf 'namespace Qa.Cs\n{\n    public class Circle : ShapeBase, IShape\n    {\n        public double Area() { return 3.0; }\n        public override string Label() { return "circle"; }\n    }\n}\n' > "$CS_DIR/Circle.cs"
# "<EXTENDS>,<IMPLEMENTS>,<OVERRIDES of Area>,<OVERRIDES of Label>" edge counts.
cs_edges() {
    neo4j_query_value "MATCH (c:Entity {repo_name: '$CS_REPO', fqn: 'Qa.Cs.Circle'})
        WHERE c.kind = 'csharp_class'
        OPTIONAL MATCH (c)-[x:EXTENDS]->(:Entity {fqn: 'Qa.Cs.ShapeBase', kind: 'csharp_class'})
        WITH c, count(x) AS ext
        OPTIONAL MATCH (c)-[i:IMPLEMENTS]->(:Entity {fqn: 'Qa.Cs.IShape'})
        WITH ext, count(i) AS impl
        OPTIONAL MATCH (:Entity {repo_name: '$CS_REPO', fqn: 'Qa.Cs.Circle.Area'})-[a:OVERRIDES]->(:Entity {fqn: 'Qa.Cs.IShape.Area'})
        WITH ext, impl, count(a) AS area
        OPTIONAL MATCH (:Entity {repo_name: '$CS_REPO', fqn: 'Qa.Cs.Circle.Label'})-[l:OVERRIDES]->(:Entity {fqn: 'Qa.Cs.ShapeBase.Label'})
        WITH ext, impl, area, count(l) AS label
        RETURN toString(ext) + ',' + toString(impl) + ',' + toString(area) + ',' + toString(label)"
}
KNOT_REPO_PATH="$CS_DIR" KNOT_REPO_NAME="$CS_REPO" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1
[ "$(cs_edges)" = "1,1,1,1" ] || fail "full index: expected EXTENDS,IMPLEMENTS,OVERRIDES(Area),OVERRIDES(Label) = 1,1,1,1, got $(cs_edges)"
printf '// edited\n' >> "$CS_DIR/Circle.cs"
KNOT_REPO_PATH="$CS_DIR" KNOT_REPO_NAME="$CS_REPO" "$KNOT_INDEXER_BIN" > /dev/null 2>&1
[ "$(cs_edges)" = "1,1,1,1" ] || fail "incremental: expected EXTENDS,IMPLEMENTS,OVERRIDES(Area),OVERRIDES(Label) = 1,1,1,1, got $(cs_edges)"
CS_CALLERS=$("$KNOT_CLI_BIN" callers Qa.Cs.IShape.Area -r "$CS_REPO" -o markdown 2>/dev/null)
echo "$CS_CALLERS" | grep -q "Overridden by" || fail "callers: IShape.Area lost its implementation" "$CS_CALLERS"
echo -e "${GREEN}✓ Circle still extends ShapeBase, implements IShape and overrides both after Circle.cs alone was re-indexed${NC}"

echo ""
echo "Test 8: an endpoint path built from another file's constant follows that file alone (#74)..."
EP_DIR="$WORK_DIR/endpoint_constants"
EP_REPO="incremental_endpoint_constants_e2e_repo"
EP_JAVA="$EP_DIR/src/main/java/com/qa/epc"
EP_KOTLIN="$EP_DIR/src/main/kotlin/com/qa/kepc"
mkdir -p "$EP_JAVA/web" "$EP_KOTLIN"
api_paths() {
    printf 'package com.qa.epc;\n\npublic final class ApiPaths {\n    public static final String BASE = "/api/%s";\n}\n' "$1" > "$EP_JAVA/ApiPaths.java"
}
kotlin_routes() {
    printf 'package com.qa.kepc\n\nobject Routes {\n    const val VERSION = "%s"\n}\n' "$1" > "$EP_KOTLIN/Routes.kt"
}
api_paths v1
kotlin_routes k1
printf 'package com.qa.epc.web;\n\nimport com.qa.epc.ApiPaths;\n\n@RestController\n@RequestMapping(ApiPaths.BASE + "/orders")\npublic class OrderController {\n    @GetMapping("/{id}")\n    public String read(@PathVariable long id) {\n        return "";\n    }\n}\n' > "$EP_JAVA/web/OrderController.java"
printf 'package com.qa.kepc\n\n@RestController\n@RequestMapping("/meta")\nclass VersionController {\n    @GetMapping("/${Routes.VERSION}/info")\n    fun info(): String = ""\n}\n' > "$EP_KOTLIN/VersionController.kt"
endpoint_paths() {
    "$KNOT_CLI_BIN" endpoints -r "$EP_REPO" -o json 2>/dev/null | jq -r '[.endpoints[].path] | sort | join(",")'
}
index_endpoints() {
    KNOT_REPO_PATH="$EP_DIR" KNOT_REPO_NAME="$EP_REPO" "$KNOT_INDEXER_BIN" "$@" > /dev/null 2>&1 \
        || fail "indexer failed on the endpoint repository"
}
expect_endpoints() {
    local actual
    actual=$(endpoint_paths)
    [ "$actual" = "$1" ] || fail "$2: expected endpoints [$1], got [$actual]"
}
index_endpoints --clean
expect_endpoints "/api/v1/orders/{id},/meta/k1/info" "full index"
api_paths v2
kotlin_routes k2
index_endpoints
expect_endpoints "/api/v2/orders/{id},/meta/k2/info" "after editing ApiPaths.java and Routes.kt alone"
rm "$EP_JAVA/ApiPaths.java"
index_endpoints
expect_endpoints "/<ApiPaths.BASE>/orders/{id},/meta/k2/info" "after deleting ApiPaths.java"
api_paths v3
index_endpoints
expect_endpoints "/api/v3/orders/{id},/meta/k2/info" "after creating ApiPaths.java again"
echo -e "${GREEN}✓ The endpoints follow edits, the deletion and the re-creation of the constants files${NC}"

echo ""
echo "Test 9: moving a file to another directory keeps the edges from unchanged callers (#76)..."
MV_DIR="$WORK_DIR/moved_files"
MV_REPO="incremental_moved_files_e2e_repo"
MV_KOTLIN="$MV_DIR/src/main/kotlin/com/qa/mv"
mkdir -p "$MV_DIR/src" "$MV_DIR/lib" "$MV_KOTLIN/util"
printf 'int util_add(int a, int b) {\n    return a + b;\n}\n' > "$MV_DIR/src/util.c"
printf 'int util_add(int a, int b);\n\nint main(void) {\n    return util_add(1, 2);\n}\n' > "$MV_DIR/src/main.c"
printf 'package com.qa.mv\n\nclass Fmt {\n    fun pad(text: String): String = " " + text\n}\n' > "$MV_KOTLIN/Fmt.kt"
printf 'package com.qa.mv\n\nclass Caller {\n    fun run(fmt: Fmt): String = fmt.pad("x")\n}\n' > "$MV_KOTLIN/Caller.kt"
# "<caller>-><callee file>" of the CALLS edges into util_add and Fmt.pad.
moved_calls() {
    neo4j_query_value "MATCH (s:Entity {repo_name: '$MV_REPO'})-[:CALLS]->(t:Entity {repo_name: '$MV_REPO'})
        WHERE t.fqn IN ['util_add', 'com.qa.mv.Fmt.pad']
        WITH s.name + '->' + t.file_path AS edge ORDER BY edge
        RETURN reduce(acc = '', e IN collect(edge) | acc + e + ';')"
}
KNOT_REPO_PATH="$MV_DIR" KNOT_REPO_NAME="$MV_REPO" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1 || fail "indexer failed"
BEFORE="main->src/util.c;run->src/main/kotlin/com/qa/mv/Fmt.kt;"
[ "$(moved_calls)" = "$BEFORE" ] || fail "full index: expected CALLS [$BEFORE], got [$(moved_calls)]"
mv "$MV_DIR/src/util.c" "$MV_DIR/lib/util.c"
mv "$MV_KOTLIN/Fmt.kt" "$MV_KOTLIN/util/Fmt.kt"
KNOT_REPO_PATH="$MV_DIR" KNOT_REPO_NAME="$MV_REPO" "$KNOT_INDEXER_BIN" > /dev/null 2>&1 || fail "indexer failed after the moves"
AFTER="main->lib/util.c;run->src/main/kotlin/com/qa/mv/util/Fmt.kt;"
[ "$(moved_calls)" = "$AFTER" ] || fail "after the moves: expected CALLS [$AFTER], got [$(moved_calls)]"
MV_CALLERS=$("$KNOT_CLI_BIN" callers util_add -r "$MV_REPO" -o markdown 2>/dev/null)
echo "$MV_CALLERS" | grep -q '`main`' || fail "callers: util_add lost its caller main" "$MV_CALLERS"
echo -e "${GREEN}✓ main still calls util_add in lib/util.c, Caller.run still calls Fmt.pad in util/Fmt.kt${NC}"

echo ""
echo "Test 10: an endpoint path built from a Kotlin top-level const val of another file follows it (#74, #79)..."
TL_DIR="$WORK_DIR/kotlin_top_level_constants"
TL_REPO="incremental_kotlin_top_level_e2e_repo"
TL_PKG="$TL_DIR/src/main/kotlin/com/qa/ktl"
mkdir -p "$TL_PKG"
top_level_routes() {
    printf 'package com.qa.ktl\n\nconst val API_VERSION = "%s"\n' "$1" > "$TL_PKG/Routes.kt"
}
top_level_routes t1
printf 'package com.qa.ktl\n\n@RestController\n@RequestMapping("/status")\nclass StatusController {\n    @GetMapping("/$API_VERSION/health")\n    fun health(): String = ""\n}\n' > "$TL_PKG/StatusController.kt"
tl_paths() {
    "$KNOT_CLI_BIN" endpoints -r "$TL_REPO" -o json 2>/dev/null | jq -r '[.endpoints[].path] | sort | join(",")'
}
KNOT_REPO_PATH="$TL_DIR" KNOT_REPO_NAME="$TL_REPO" "$KNOT_INDEXER_BIN" --clean > /dev/null 2>&1 || fail "indexer failed"
[ "$(tl_paths)" = "/status/t1/health" ] || fail "full index: expected [/status/t1/health], got [$(tl_paths)]"
top_level_routes t2
KNOT_REPO_PATH="$TL_DIR" KNOT_REPO_NAME="$TL_REPO" "$KNOT_INDEXER_BIN" > /dev/null 2>&1 || fail "indexer failed"
[ "$(tl_paths)" = "/status/t2/health" ] || fail "after editing Routes.kt alone: expected [/status/t2/health], got [$(tl_paths)]"
echo -e "${GREEN}✓ The endpoint follows an edit of the top-level constant's file${NC}"

# Index directory $1 as repository $2 (extra arguments go to the indexer).
index_repo() {
    local dir=$1 name=$2
    shift 2
    KNOT_REPO_PATH="$dir" KNOT_REPO_NAME="$name" "$KNOT_INDEXER_BIN" "$@" > /dev/null 2>&1 \
        || fail "indexer failed on $name"
}
# Sorted endpoint paths of repository $1.
repo_paths() {
    "$KNOT_CLI_BIN" endpoints -r "$1" -o json 2>/dev/null | jq -r '[.endpoints[].path] | sort | join(",")'
}

echo ""
echo "Test 11: endpoint paths built from statically imported Java constants follow their file (#80)..."
ST_DIR="$WORK_DIR/java_static_imports"
ST_REPO="incremental_java_static_imports_e2e_repo"
ST_PKG="$ST_DIR/src/main/java/com/qa/st"
mkdir -p "$ST_PKG/web"
static_paths() {
    printf 'package com.qa.st;\n\npublic final class ApiPaths {\n    public static final String BASE = "/api/%s";\n    public static final String ITEMS = "/items/%s";\n}\n' "$1" "$1" > "$ST_PKG/ApiPaths.java"
}
static_paths v1
printf 'package com.qa.st.web;\n\nimport static com.qa.st.ApiPaths.BASE;\n\n@RestController\n@RequestMapping(BASE + "/orders")\npublic class OrderController {\n    @GetMapping("/{id}")\n    public String read(@PathVariable long id) {\n        return "";\n    }\n}\n' > "$ST_PKG/web/OrderController.java"
printf 'package com.qa.st.web;\n\nimport static com.qa.st.ApiPaths.*;\n\n@RestController\n@RequestMapping(ITEMS)\npublic class ItemController {\n    @GetMapping\n    public String list() {\n        return "";\n    }\n}\n' > "$ST_PKG/web/ItemController.java"
index_repo "$ST_DIR" "$ST_REPO" --clean
[ "$(repo_paths "$ST_REPO")" = "/api/v1/orders/{id},/items/v1" ] \
    || fail "full index: expected [/api/v1/orders/{id},/items/v1], got [$(repo_paths "$ST_REPO")]"
static_paths v2
index_repo "$ST_DIR" "$ST_REPO"
[ "$(repo_paths "$ST_REPO")" = "/api/v2/orders/{id},/items/v2" ] \
    || fail "after editing ApiPaths.java alone: expected [/api/v2/orders/{id},/items/v2], got [$(repo_paths "$ST_REPO")]"
echo -e "${GREEN}✓ Single and on-demand static imports resolve, and follow an edit of ApiPaths.java${NC}"

echo ""
echo "Test 12: a Kotlin top-level const val declared in a file added later is picked up (#81)..."
LA_DIR="$WORK_DIR/kotlin_const_added_later"
LA_REPO="incremental_kotlin_const_added_e2e_repo"
LA_PKG="$LA_DIR/src/main/kotlin/com/qa/kadd"
mkdir -p "$LA_PKG"
printf 'package com.qa.kadd\n\n@RestController\n@RequestMapping("/meta")\nclass VersionController {\n    @GetMapping("/$VERSION/info")\n    fun info(): String = ""\n}\n' > "$LA_PKG/VersionController.kt"
index_repo "$LA_DIR" "$LA_REPO" --clean
[ "$(repo_paths "$LA_REPO")" = "/meta/<VERSION>/info" ] \
    || fail "full index: expected [/meta/<VERSION>/info], got [$(repo_paths "$LA_REPO")]"
printf 'package com.qa.kadd\n\nconst val VERSION = "v3"\n' > "$LA_PKG/Routes.kt"
index_repo "$LA_DIR" "$LA_REPO"
[ "$(repo_paths "$LA_REPO")" = "/meta/v3/info" ] \
    || fail "after adding Routes.kt: expected [/meta/v3/info], got [$(repo_paths "$LA_REPO")]"
echo -e "${GREEN}✓ The endpoint resolves once a file of its package declares the constant${NC}"

echo ""
echo "Test 13: re-indexing only a JavaScript file keeps its HTML id and CSS class edges (#88)..."
WEB_DIR="$WORK_DIR/web_dom_css"
WEB_REPO="incremental_web_dom_css_e2e_repo"
mkdir -p "$WEB_DIR"
printf '<div id="app-root"></div>\n' > "$WEB_DIR/index.html"
printf '.is-hidden { display: none; }\n' > "$WEB_DIR/style.css"
printf 'function hideApp() {\n  const el = document.getElementById("app-root");\n  el.classList.add("is-hidden");\n}\n' > "$WEB_DIR/app.js"
# "<relationship>:<caller>@<file>" of every caller of $1.
web_callers() {
    "$KNOT_CLI_BIN" callers "$1" -r "$WEB_REPO" -o json 2>/dev/null \
        | jq -r '[to_entries[] | select(.key != "resolution" and (.value | type) == "array")
                  | .key as $k | .value[] | "\($k):\(.name)@\(.file_path)"] | join(",")'
}
expect_web_callers() {
    [ "$(web_callers app-root)" = "references_dom:hideApp@app.js" ] \
        || fail "$1: app-root expected [references_dom:hideApp@app.js], got [$(web_callers app-root)]"
    [ "$(web_callers is-hidden)" = "uses_css_class:hideApp@app.js" ] \
        || fail "$1: is-hidden expected [uses_css_class:hideApp@app.js], got [$(web_callers is-hidden)]"
}
index_repo "$WEB_DIR" "$WEB_REPO" --clean
expect_web_callers "full index"
printf '// edit\n' >> "$WEB_DIR/app.js"
index_repo "$WEB_DIR" "$WEB_REPO"
expect_web_callers "after editing app.js alone"
echo -e "${GREEN}✓ hideApp still references #app-root and uses .is-hidden after app.js alone was re-indexed${NC}"

echo ""
echo "Test 14: re-indexing only a TypeScript subclass keeps this.m() bound to its grandparent (#89)..."
TS_DIR="$WORK_DIR/ts_grandparent"
TS_REPO="incremental_ts_grandparent_e2e_repo"
mkdir -p "$TS_DIR/src"
printf 'export class Page {\n  url(): string {\n    return "about:blank";\n  }\n}\n' > "$TS_DIR/src/Page.ts"
printf 'import { Page } from "./Page";\n\nexport class MidPage extends Page {\n}\n' > "$TS_DIR/src/MidPage.ts"
printf 'import { MidPage } from "./MidPage";\n\nexport class CdpPage extends MidPage {\n  run(): string {\n    return this.url();\n  }\n}\n' > "$TS_DIR/src/CdpPage.ts"
printf 'export class Frame {\n  url(): string {\n    return "about:frame";\n  }\n}\n' > "$TS_DIR/src/Frame.ts"
# "<callers of Page.url>|<callers of Frame.url>".
ts_callers() {
    local page frame
    page=$("$KNOT_CLI_BIN" callers Page.url -r "$TS_REPO" -o json 2>/dev/null | jq -r '[.calls[]?.name] | join(",")')
    frame=$("$KNOT_CLI_BIN" callers Frame.url -r "$TS_REPO" -o json 2>/dev/null | jq -r '[.calls[]?.name] | join(",")')
    echo "$page|$frame"
}
index_repo "$TS_DIR" "$TS_REPO" --clean
[ "$(ts_callers)" = "run|" ] || fail "full index: expected Page.url callers [run] and none for Frame.url, got [$(ts_callers)]"
printf '\n// touched\n' >> "$TS_DIR/src/CdpPage.ts"
index_repo "$TS_DIR" "$TS_REPO"
[ "$(ts_callers)" = "run|" ] || fail "after editing CdpPage.ts alone: expected Page.url callers [run] and none for Frame.url, got [$(ts_callers)]"
echo -e "${GREEN}✓ CdpPage.run still calls Page.url, through the unchanged MidPage, not Frame.url${NC}"

echo ""
echo "Test 15: Kotlin routes keep constants of files outside their package directory (#90)..."
FL_DIR="$WORK_DIR/kotlin_flat_layout"
FL_REPO="incremental_kotlin_flat_layout_e2e_repo"
FL_SRC="$FL_DIR/src/main/kotlin"
mkdir -p "$FL_SRC/api" "$FL_SRC/web"
flat_routes() {
    printf 'package com.qa.flat\n\nconst val VERSION = "%s"\n\nobject Paths {\n    const val BASE = "/base"\n}\n' "$1" > "$FL_SRC/Routes.kt"
}
flat_routes v3
printf 'package com.qa.flat\n\n@RestController\n@RequestMapping("/status")\nclass StatusController {\n    @GetMapping("/$VERSION")\n    fun status(): String = ""\n}\n' > "$FL_SRC/api/StatusController.kt"
printf 'package com.qa.web\n\nimport com.qa.flat.VERSION\nimport com.qa.flat.Paths\n\n@RestController\n@RequestMapping(Paths.BASE)\nclass DetailsController {\n    @GetMapping("/$VERSION/details")\n    fun details(): String = ""\n}\n' > "$FL_SRC/web/DetailsController.kt"
index_repo "$FL_DIR" "$FL_REPO" --clean
[ "$(repo_paths "$FL_REPO")" = "/base/v3/details,/status/v3" ] \
    || fail "full index: expected [/base/v3/details,/status/v3], got [$(repo_paths "$FL_REPO")]"
printf '// edit\n' >> "$FL_SRC/api/StatusController.kt"
printf '// edit\n' >> "$FL_SRC/web/DetailsController.kt"
index_repo "$FL_DIR" "$FL_REPO"
[ "$(repo_paths "$FL_REPO")" = "/base/v3/details,/status/v3" ] \
    || fail "after editing the controllers alone: expected [/base/v3/details,/status/v3], got [$(repo_paths "$FL_REPO")]"
flat_routes v4
index_repo "$FL_DIR" "$FL_REPO"
[ "$(repo_paths "$FL_REPO")" = "/base/v4/details,/status/v4" ] \
    || fail "after editing Routes.kt alone: expected [/base/v4/details,/status/v4], got [$(repo_paths "$FL_REPO")]"
echo -e "${GREEN}✓ Same-package and imported constants of src/main/kotlin/Routes.kt resolve after an incremental run, and follow its edits${NC}"

# "<relationship>:<caller>" of every caller of $1 in repository $2.
caller_edges() {
    "$KNOT_CLI_BIN" callers "$1" -r "$2" -o json 2>/dev/null \
        | jq -r '[to_entries[] | select(.key != "resolution" and (.value | type) == "array")
                  | .key as $k | .value[] | "\($k):\(.name)"] | join(",")'
}

echo ""
echo "Test 16: re-indexing only a TypeScript file keeps its method reference to an inherited method a call (#96)..."
MR_DIR="$WORK_DIR/ts_method_reference"
MR_REPO="incremental_ts_method_reference_e2e_repo"
mkdir -p "$MR_DIR/src"
printf 'export class Base {\n  handler(): void {\n  }\n}\n' > "$MR_DIR/src/Base.ts"
printf 'import { Base } from "./Base";\n\nexport class App extends Base {\n  register(app: any): void {\n    app.use(this.handler);\n  }\n}\n' > "$MR_DIR/src/App.ts"
index_repo "$MR_DIR" "$MR_REPO" --clean
[ "$(caller_edges Base.handler "$MR_REPO")" = "calls:register" ] \
    || fail "full index: expected [calls:register], got [$(caller_edges Base.handler "$MR_REPO")]"
printf '\n// touched\n' >> "$MR_DIR/src/App.ts"
index_repo "$MR_DIR" "$MR_REPO"
[ "$(caller_edges Base.handler "$MR_REPO")" = "calls:register" ] \
    || fail "after editing App.ts alone: expected [calls:register], got [$(caller_edges Base.handler "$MR_REPO")]"
echo -e "${GREEN}✓ app.use(this.handler) still calls Base.handler after App.ts alone was re-indexed${NC}"

echo ""
echo "Test 17: re-indexing only a TypeScript caller binds its bare calls to imported names as a full index does (#96)..."
BC_DIR="$WORK_DIR/ts_bare_calls"
BC_REPO="incremental_ts_bare_calls_e2e_repo"
mkdir -p "$BC_DIR/src"
printf 'declare function debounce(f: any): any;\nexport const debounced = debounce(1);\nexport const arrow = (x: number) => x;\n' > "$BC_DIR/src/lib.ts"
printf 'import { debounced, arrow } from "./lib";\n\nexport function run(): void {\n  debounced();\n  arrow(1);\n}\n' > "$BC_DIR/src/app.ts"
# "<callers of debounced>|<callers of arrow>".
bare_call_edges() {
    echo "$(caller_edges debounced "$BC_REPO")|$(caller_edges arrow "$BC_REPO")"
}
index_repo "$BC_DIR" "$BC_REPO" --clean
[ "$(bare_call_edges)" = "calls:run|calls:run" ] \
    || fail "full index: expected [calls:run|calls:run], got [$(bare_call_edges)]"
printf '\n// touched\n' >> "$BC_DIR/src/app.ts"
index_repo "$BC_DIR" "$BC_REPO"
[ "$(bare_call_edges)" = "calls:run|calls:run" ] \
    || fail "after editing app.ts alone: expected [calls:run|calls:run], got [$(bare_call_edges)]"
echo -e "${GREEN}✓ run() calls the arrow function and the constant it imports after app.ts alone was re-indexed${NC}"

echo ""
echo "Test 18: a .csproj follows its Directory.Packages.props: edited, added nearer, deleted (#98)..."
CPM_DIR="$WORK_DIR/csharp_cpm"
CPM_REPO="incremental_csharp_cpm_e2e_repo"
mkdir -p "$CPM_DIR/src/App"
# write_props <file> <version>: a props file pinning Newtonsoft.Json.
write_props() {
    printf '<Project>\n  <ItemGroup>\n    <PackageVersion Include="Newtonsoft.Json" Version="%s" />\n  </ItemGroup>\n</Project>\n' "$2" > "$1"
}
write_props "$CPM_DIR/Directory.Packages.props" "1.0.0"
printf '<Project Sdk="Microsoft.NET.Sdk">\n  <ItemGroup>\n    <PackageReference Include="Newtonsoft.Json" />\n  </ItemGroup>\n</Project>\n' > "$CPM_DIR/src/App/App.csproj"
cpm_dependencies() {
    neo4j_query_rows "MATCH (e:Entity {repo_name: '$CPM_REPO', kind: 'build_dependency'}) RETURN e.name ORDER BY e.name" | paste -sd, -
}
# expect_cpm <version> <step>
expect_cpm() {
    [ "$(cpm_dependencies)" = "nuget:Newtonsoft.Json:$1" ] \
        || fail "$2: expected [nuget:Newtonsoft.Json:$1], got [$(cpm_dependencies)]"
}
index_repo "$CPM_DIR" "$CPM_REPO" --clean
expect_cpm "1.0.0" "full index"
write_props "$CPM_DIR/Directory.Packages.props" "2.0.0"
index_repo "$CPM_DIR" "$CPM_REPO"
expect_cpm "2.0.0" "after editing the root props alone"
write_props "$CPM_DIR/src/App/Directory.Packages.props" "3.0.0"
index_repo "$CPM_DIR" "$CPM_REPO"
expect_cpm "3.0.0" "after adding a props next to the project"
rm "$CPM_DIR/src/App/Directory.Packages.props"
index_repo "$CPM_DIR" "$CPM_REPO"
expect_cpm "2.0.0" "after deleting the props next to the project"
echo -e "${GREEN}✓ The project's version follows the edit, addition and deletion of its props files${NC}"

# Sorted names of the callers (CALLS) of $1 in repository $2.
call_names() {
    "$KNOT_CLI_BIN" callers "$1" -r "$2" -o json 2>/dev/null | jq -r '[.calls[]?.name] | sort | join(",")'
}

echo ""
echo "Test 19: re-indexing only a Python caller keeps ClassName() bound to __init__ (#103)..."
PI_DIR="$WORK_DIR/python_init_redirect"
PI_REPO="incremental_python_init_e2e_repo"
mkdir -p "$PI_DIR/pkg"
printf 'class Engine:\n    def __init__(self, size):\n        self.size = size\n\n\nclass Turbo(Engine):\n    pass\n' > "$PI_DIR/pkg/models.py"
printf 'from pkg.models import Engine, Turbo\n\n\ndef build_engine():\n    return Engine(4)\n\n\ndef build_turbo():\n    return Turbo(8)\n' > "$PI_DIR/app.py"
# "<callers of Engine.__init__>|<callers of the class Engine>|<of the class Turbo>".
init_callers() {
    echo "$(call_names Engine.__init__ "$PI_REPO")|$(call_names Engine "$PI_REPO")|$(call_names Turbo "$PI_REPO")"
}
index_repo "$PI_DIR" "$PI_REPO" --clean
[ "$(init_callers)" = "build_engine,build_turbo||" ] \
    || fail "full index: expected [build_engine,build_turbo||], got [$(init_callers)]"
printf '\n# touched\n' >> "$PI_DIR/app.py"
index_repo "$PI_DIR" "$PI_REPO"
[ "$(init_callers)" = "build_engine,build_turbo||" ] \
    || fail "after editing app.py alone: expected [build_engine,build_turbo||], got [$(init_callers)]"
echo -e "${GREEN}✓ Engine(4) and Turbo(8) still call Engine.__init__ after app.py alone was re-indexed${NC}"

echo ""
echo "Test 20: a constant declared later in another directory of the package is picked up (#105)..."
FA_DIR="$WORK_DIR/jvm_const_added_elsewhere"
FA_REPO="incremental_jvm_const_added_elsewhere_e2e_repo"
FA_KT="$FA_DIR/src/main/kotlin"
FA_JAVA="$FA_DIR/src/main/java"
mkdir -p "$FA_KT/api" "$FA_JAVA/web" "$FA_JAVA/shared"
printf 'package com.qa.flatadd\n\n@RestController\n@RequestMapping("/status")\nclass StatusController {\n    @GetMapping("/$VERSION")\n    fun status(): String = ""\n}\n' > "$FA_KT/api/StatusController.kt"
printf 'package com.qa.jflat;\n\n@RestController\n@RequestMapping(Routes.BASE)\npublic class OrderController {\n    @GetMapping("/orders")\n    public String list() {\n        return "";\n    }\n}\n' > "$FA_JAVA/web/OrderController.java"
index_repo "$FA_DIR" "$FA_REPO" --clean
FA_UNRESOLVED=$(repo_paths "$FA_REPO")
case "$FA_UNRESOLVED" in
    *"<VERSION>"*"<Routes.BASE>"* | *"<Routes.BASE>"*"<VERSION>"*) ;;
    *) fail "full index: expected both placeholders, got [$FA_UNRESOLVED]" ;;
esac
# A file of another package changes nothing.
printf 'package com.qa.other\n\nconst val VERSION = "nope"\n' > "$FA_KT/Other.kt"
index_repo "$FA_DIR" "$FA_REPO"
[ "$(repo_paths "$FA_REPO")" = "$FA_UNRESOLVED" ] \
    || fail "after adding a file of another package: expected [$FA_UNRESOLVED], got [$(repo_paths "$FA_REPO")]"
printf 'package com.qa.flatadd\n\nconst val VERSION = "v7"\n' > "$FA_KT/Routes.kt"
printf 'package com.qa.jflat;\n\npublic final class Routes {\n    public static final String BASE = "/api";\n}\n' > "$FA_JAVA/shared/Routes.java"
index_repo "$FA_DIR" "$FA_REPO"
[ "$(repo_paths "$FA_REPO")" = "/api/orders,/status/v7" ] \
    || fail "after adding Routes.kt and Routes.java elsewhere: expected [/api/orders,/status/v7], got [$(repo_paths "$FA_REPO")]"
echo -e "${GREEN}✓ Both routes resolve once files of their packages, in other directories, declare the constants${NC}"

echo ""
echo "Test 21: re-indexing only a C++ caller keeps its calls to the overloads of an unchanged header (#112)..."
OV_DIR="$WORK_DIR/cpp_overloads"
OV_REPO="incremental_cpp_overloads_e2e_repo"
mkdir -p "$OV_DIR"
printf '#pragma once\nclass Motor {\npublic:\n    int probe(int a) { return a; }\n    int probe(int a, int b) { return a + b; }\n};\n' > "$OV_DIR/motor.hpp"
printf '#include "motor.hpp"\nint one_arg(Motor &m) { return m.probe(1); }\nint two_args(Motor &m) { return m.probe(1, 2); }\n' > "$OV_DIR/main.cpp"
overload_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$OV_REPO'})-[:CALLS]->(b:Entity {name: 'probe'}) WITH a.name + '->' + b.signature AS x RETURN x ORDER BY x" | paste -sd, -
}
index_repo "$OV_DIR" "$OV_REPO" --clean
[ "$(overload_calls)" = "one_arg->probe(int a),two_args->probe(int a, int b)" ] \
    || fail "full index: expected each caller on its overload, got [$(overload_calls)]"
printf '// touched\n' >> "$OV_DIR/main.cpp"
index_repo "$OV_DIR" "$OV_REPO"
[ "$(overload_calls)" = "one_arg->probe(int a),two_args->probe(int a, int b)" ] \
    || fail "after editing main.cpp alone: expected each caller on its overload, got [$(overload_calls)]"
echo -e "${GREEN}✓ one_arg and two_args keep their overload of Motor::probe after main.cpp alone was re-indexed${NC}"

echo ""
echo "Test 22: the aggregator of a Varnish built-in sub stays single across edits and deletions (#114)..."
VA_DIR="$WORK_DIR/varnish_aggregator"
VA_REPO="incremental_varnish_aggregator_e2e_repo"
mkdir -p "$VA_DIR"
cp "$SCRIPT_DIR/testing_files/varnish/multi_recv_a.vcl" "$SCRIPT_DIR/testing_files/varnish/multi_recv_b.vcl" "$VA_DIR/"
cp "$SCRIPT_DIR/testing_files/varnish/multi_recv_b.vcl" "$VA_DIR/multi_recv_c.vcl"
aggregator_files() {
    neo4j_query_rows "MATCH (e:Entity {repo_name: '$VA_REPO', name: 'vcl_recv_aggregator'}) RETURN e.file_path ORDER BY e.file_path" | paste -sd, -
}
index_repo "$VA_DIR" "$VA_REPO" --clean
[ "$(aggregator_files)" = "multi_recv_a.vcl" ] || fail "full index: expected [multi_recv_a.vcl], got [$(aggregator_files)]"
printf '// touched\n' >> "$VA_DIR/multi_recv_c.vcl"
index_repo "$VA_DIR" "$VA_REPO"
[ "$(aggregator_files)" = "multi_recv_a.vcl" ] || fail "after editing multi_recv_c.vcl: expected [multi_recv_a.vcl], got [$(aggregator_files)]"
rm "$VA_DIR/multi_recv_a.vcl"
index_repo "$VA_DIR" "$VA_REPO"
[ "$(aggregator_files)" = "multi_recv_b.vcl" ] || fail "after deleting multi_recv_a.vcl: expected [multi_recv_b.vcl], got [$(aggregator_files)]"
index_repo "$VA_DIR" "$VA_REPO" --clean
[ "$(aggregator_files)" = "multi_recv_b.vcl" ] || fail "full index of the remaining files: expected [multi_recv_b.vcl], got [$(aggregator_files)]"
echo -e "${GREEN}✓ One aggregator after an edit, and one, owned by the next file, after its owner is deleted${NC}"

echo ""
echo "Test 23: a declaration moved out of a file that stays keeps its callers, in one run or two (#176)..."
SPLIT_DIR="$WORK_DIR/split_file"
SPLIT_REPO="incremental_split_file_e2e_repo"
SPLIT_KEEP='package d;\npublic class Util {\n  public static void keep() {}\n}\n'
SPLIT_ARCHIVE='class Archive {\n  public static void save() {}\n}\n'
# "<source fqn> <TYPE> <target fqn> <target file>" of the edges between types
# and methods of different files.
split_edges() {
    neo4j_query_rows "MATCH (s:Entity {repo_name: '$SPLIT_REPO'})-[r:CALLS|IMPLEMENTS|OVERRIDES]->(t:Entity)
        WHERE s.file_path <> t.file_path
        WITH s.fqn + ' ' + type(r) + ' ' + t.fqn + ' ' + t.file_path AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
split_start() {
    rm -rf "$SPLIT_DIR"
    mkdir -p "$SPLIT_DIR/d" "$SPLIT_DIR/cs"
    # shellcheck disable=SC2059
    printf "$SPLIT_KEEP$SPLIT_ARCHIVE" > "$SPLIT_DIR/d/Util.java"
    printf 'package d;\npublic class Users {\n  public void use() { Archive.save(); }\n}\n' > "$SPLIT_DIR/d/Users.java"
    index_repo "$SPLIT_DIR" "$SPLIT_REPO" --clean
    [ "$(split_edges)" = "d.Users.use CALLS d.Archive.save d/Util.java" ] || fail "full index: got [$(split_edges)]"
}
SPLIT_AFTER="d.Users.use CALLS d.Archive.save d/Archive.java"
# shellcheck disable=SC2059
split_cut() { printf "$SPLIT_KEEP" > "$SPLIT_DIR/d/Util.java"; }
# shellcheck disable=SC2059
split_paste() { printf "package d;\n$SPLIT_ARCHIVE" > "$SPLIT_DIR/d/Archive.java"; }
split_start
split_cut
split_paste
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
[ "$(split_edges)" = "$SPLIT_AFTER" ] || fail "moved in one run: expected [$SPLIT_AFTER], got [$(split_edges)]"
split_start
split_paste
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
split_cut
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
[ "$(split_edges)" = "$SPLIT_AFTER" ] || fail "pasted, then cut a run later: expected [$SPLIT_AFTER], got [$(split_edges)]"
split_start
split_cut
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
[ -z "$(split_edges)" ] || fail "cut: expected no edge, got [$(split_edges)]"
split_paste
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
[ "$(split_edges)" = "$SPLIT_AFTER" ] || fail "cut, then pasted a run later: expected [$SPLIT_AFTER], got [$(split_edges)]"
# A C# interface: its callers, implementers and overriding methods follow.
rm -rf "$SPLIT_DIR"
mkdir -p "$SPLIT_DIR"
printf 'namespace Data {\n public interface IStore { void Put(int x); }\n public interface IArchive { void Save(int x); }\n}\n' > "$SPLIT_DIR/Ifaces.cs"
printf 'namespace Data {\n public class FileStore : IArchive { public void Save(int x) { } }\n}\n' > "$SPLIT_DIR/FileStore.cs"
printf 'namespace Data {\n public class Users { public void Use(IArchive a) { a.Save(1); } }\n}\n' > "$SPLIT_DIR/Users.cs"
index_repo "$SPLIT_DIR" "$SPLIT_REPO" --clean
printf 'namespace Data {\n public interface IStore { void Put(int x); }\n}\n' > "$SPLIT_DIR/Ifaces.cs"
printf 'namespace Data {\n public interface IArchive { void Save(int x); }\n}\n' > "$SPLIT_DIR/Archive.cs"
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
SPLIT_INCREMENTAL="$(split_edges)"
index_repo "$SPLIT_DIR" "$SPLIT_REPO" --clean
[ "$SPLIT_INCREMENTAL" = "$(split_edges)" ] || fail "C#: expected the edges of a full index [$(split_edges)], got [$SPLIT_INCREMENTAL]"
echo "$SPLIT_INCREMENTAL" | grep -q "Data.FileStore.Save OVERRIDES Data.IArchive.Save Archive.cs" || fail "C#: the OVERRIDES edge is missing: [$SPLIT_INCREMENTAL]"
# A JavaScript function removed from its module is not its homonym of
# another module, which the run re-indexed too.
rm -rf "$SPLIT_DIR"
mkdir -p "$SPLIT_DIR"
printf 'export function helper() { return 1; }\nexport function other() { return 1; }\n' > "$SPLIT_DIR/a.js"
printf 'export function helper() { return 2; }\n' > "$SPLIT_DIR/b.js"
printf 'import { helper } from "./a.js";\nexport function main() { return helper(); }\n' > "$SPLIT_DIR/app.js"
index_repo "$SPLIT_DIR" "$SPLIT_REPO" --clean
[ "$(split_edges)" = "main CALLS helper a.js" ] || fail "JavaScript full index: got [$(split_edges)]"
printf 'export function other() { return 1; }\n' > "$SPLIT_DIR/a.js"
printf 'export function helper() { return 3; }\n' > "$SPLIT_DIR/b.js"
index_repo "$SPLIT_DIR" "$SPLIT_REPO"
[ -z "$(split_edges)" ] || fail "JavaScript: helper() is bound to another module: [$(split_edges)]"
echo -e "${GREEN}✓ Users.use still calls Archive.save in its new file; helper() never reaches another module's${NC}"

echo ""
echo "Test 24: a file deleted, then restored by a later run, gets its callers back (#182)..."
BACK_DIR="$WORK_DIR/restored_file"
BACK_REPO="incremental_restored_file_e2e_repo"
BACK_LIB="$WORK_DIR/restored_lib"
BACK_LIB_REPO="incremental_restored_lib_e2e_repo"
mkdir -p "$BACK_DIR" "$BACK_LIB"
callers_of() {
    "$KNOT_CLI_BIN" callers "$1" -r "$2" -o json 2>/dev/null | jq -r '[.calls[]?.name] | sort | join(",")'
}
expect_callers() {
    local callers
    callers="$(callers_of "$2" "$3")"
    [ "$callers" = "$1" ] || fail "$4: expected the callers [$1] of $2, got [$callers]"
}
printf 'def helper(x):\n    return x\n' > "$BACK_DIR/util.py"
printf 'from util import helper\n\ndef main():\n    return helper(1)\n\ndef second():\n    return helper(2)\n' > "$BACK_DIR/app.py"
printf 'from util import helper\n\ndef third():\n    return helper(3)\n' > "$BACK_DIR/more.py"
index_repo "$BACK_DIR" "$BACK_REPO" --clean
expect_callers "main,second,third" helper "$BACK_REPO" "full index"
mv "$BACK_DIR/util.py" "$WORK_DIR/util.py.bak"
index_repo "$BACK_DIR" "$BACK_REPO"
expect_callers "" helper "$BACK_REPO" "util.py deleted"
# A caller edited meanwhile no longer calls it.
printf 'def third():\n    return 3\n' > "$BACK_DIR/more.py"
index_repo "$BACK_DIR" "$BACK_REPO"
mv "$WORK_DIR/util.py.bak" "$BACK_DIR/util.py"
index_repo "$BACK_DIR" "$BACK_REPO"
expect_callers "main,second" helper "$BACK_REPO" "util.py restored"
[ "$(neo4j_query_value "MATCH (m:MissingEntity {repo_name: '$BACK_REPO'}) RETURN count(m)")" = "0" ] || fail "the restored edges are still recorded as lost"
# The callers of another repository too, a --clean run of the library in
# between included.
back_pom() {
    printf '<project><modelVersion>4.0.0</modelVersion><groupId>qa.back</groupId><artifactId>%s</artifactId><version>1.0</version>%s</project>\n' "$@"
}
rm -rf "$BACK_DIR"
mkdir -p "$BACK_DIR"
back_pom back-lib "" > "$BACK_LIB/pom.xml"
back_pom back-app "<dependencies><dependency><groupId>qa.back</groupId><artifactId>back-lib</artifactId><version>1.0</version></dependency></dependencies>" > "$BACK_DIR/pom.xml"
printf 'package qa.back;\npublic class Lib {\n  public static void go() {}\n}\n' > "$BACK_LIB/Lib.java"
printf 'package qa.back;\npublic class Other {}\n' > "$BACK_LIB/Other.java"
printf 'package qa.app;\nimport qa.back.Lib;\npublic class App {\n  public void run() { Lib.go(); }\n}\n' > "$BACK_DIR/App.java"
index_repo "$BACK_LIB" "$BACK_LIB_REPO" --clean
index_repo "$BACK_DIR" "$BACK_REPO" --clean
expect_callers "run" qa.back.Lib.go "$BACK_LIB_REPO,$BACK_REPO" "library indexed"
mv "$BACK_LIB/Lib.java" "$WORK_DIR/Lib.java.bak"
index_repo "$BACK_LIB" "$BACK_LIB_REPO"
index_repo "$BACK_LIB" "$BACK_LIB_REPO" --clean
mv "$WORK_DIR/Lib.java.bak" "$BACK_LIB/Lib.java"
index_repo "$BACK_LIB" "$BACK_LIB_REPO"
expect_callers "run" qa.back.Lib.go "$BACK_LIB_REPO,$BACK_REPO" "library file restored"
echo -e "${GREEN}✓ Unchanged callers come back with the file, in the repository and in one depending on it${NC}"

# The edges of a repository, one per line.
edges_of() {
    neo4j_query_rows "MATCH (s:Entity {repo_name: '$1'})-[r]->(t:Entity)
        WITH s.file_path + ' ' + s.fqn + ' ' + type(r) + ' ' + t.file_path + ' ' + t.fqn + coalesce(t.signature, '') AS edge
        RETURN edge ORDER BY edge"
}
# expect_full_index_edges <dir> <repo> <what>: an incremental run gives the
# edges a --clean run gives.
expect_full_index_edges() {
    local incremental full
    index_repo "$1" "$2"
    incremental="$(edges_of "$2")"
    index_repo "$1" "$2" --clean
    full="$(edges_of "$2")"
    [ "$incremental" = "$full" ] || fail "$3: the edges differ from a full index:
$(diff <(echo "$incremental") <(echo "$full") || true)"
}

echo ""
echo "Test 25: what is declared after its users were indexed is linked to them (#192)..."
LATE_DIR="$WORK_DIR/late"
LATE_REPO="incremental_late_e2e_repo"
mkdir -p "$LATE_DIR/d"
printf 'from util import helper\n\ndef main():\n    return helper(1)\n' > "$LATE_DIR/app.py"
printf 'package d;\npublic class App extends Late {\n  public void run() { Late.go(); }\n}\n' > "$LATE_DIR/d/App.java"
printf 'import { late } from "./late";\nexport function start() { return late(); }\n' > "$LATE_DIR/start.ts"
printf 'def other():\n    return 1\n' > "$LATE_DIR/util.py"
index_repo "$LATE_DIR" "$LATE_REPO" --clean
# In a file that was there, and in new ones.
printf 'def other():\n    return 1\n\ndef helper(x):\n    return x\n' > "$LATE_DIR/util.py"
printf 'package d;\npublic class Late {\n  public static void go() {}\n}\n' > "$LATE_DIR/d/Late.java"
printf 'export function late() { return 1; }\n' > "$LATE_DIR/late.ts"
index_repo "$LATE_DIR" "$LATE_REPO"
expect_callers "main" helper "$LATE_REPO" "function added to a file"
expect_callers "run" d.Late.go "$LATE_REPO" "class added in a new file"
expect_callers "start" late "$LATE_REPO" "module added"
[ "$("$KNOT_CLI_BIN" callers d.Late -r "$LATE_REPO" -o json 2>/dev/null | jq -r '[.extends[]?.name] | join(",")')" = "App" ] || fail "App does not extend the superclass added later"
expect_full_index_edges "$LATE_DIR" "$LATE_REPO" "declarations added later"
echo -e "${GREEN}✓ Unchanged callers and subclasses are linked by the run that adds their target${NC}"

echo ""
echo "Test 26: an edited signature keeps its unchanged callers (#193)..."
printf 'def other():\n    return 1\n\ndef helper(x, y=2):\n    return x\n' > "$LATE_DIR/util.py"
printf 'package d;\npublic class Late {\n  public static void go(int... n) {}\n}\n' > "$LATE_DIR/d/Late.java"
printf 'export function late(n = 1) { return n; }\n' > "$LATE_DIR/late.ts"
index_repo "$LATE_DIR" "$LATE_REPO"
expect_callers "main" helper "$LATE_REPO" "parameter added in Python"
expect_callers "run" d.Late.go "$LATE_REPO" "parameter added in Java"
expect_callers "start" late "$LATE_REPO" "parameter added in TypeScript"
expect_full_index_edges "$LATE_DIR" "$LATE_REPO" "edited signatures"
# An overload that suits the call better, added then removed.
OVER_CALL='package d;\npublic class Over {\n  public void call(Late late) { late.put(1); }\n}\n'
OVER_ONE='package d;\npublic class Late {\n  public static void go() {}\n  public void put(int a) {}\n%s}\n'
# shellcheck disable=SC2059
printf "$OVER_CALL" > "$LATE_DIR/d/Over.java"
# shellcheck disable=SC2059
printf "$OVER_ONE" '  public void put(int a, int b) {}\n' > "$LATE_DIR/d/Late.java"
expect_full_index_edges "$LATE_DIR" "$LATE_REPO" "overload added"
# shellcheck disable=SC2059
printf "$OVER_ONE" "" > "$LATE_DIR/d/Late.java"
expect_full_index_edges "$LATE_DIR" "$LATE_REPO" "overload removed"
# The files of a consumer are not at hand: its edge stays on the only
# declaration, and on the overload with the same parameter types.
printf 'package qa.app;\nimport qa.back.Lib;\npublic class App {\n  public void run() { Lib.go(); }\n  public void put(Lib lib) { lib.put(1); }\n}\n' > "$BACK_DIR/App.java"
back_lib() {
    printf 'package qa.back;\npublic class Lib {\n  public static void go(%s) {}\n  public void put(int %s) {}\n  public void put(int a, int b) {}\n}\n' "$@" > "$BACK_LIB/Lib.java"
}
back_lib "" a
index_repo "$BACK_LIB" "$BACK_LIB_REPO" --clean
index_repo "$BACK_DIR" "$BACK_REPO" --clean
consumer_calls() {
    neo4j_query_rows "MATCH (s:Entity {repo_name: '$BACK_REPO'})-[:CALLS]->(t:Entity {repo_name: '$BACK_LIB_REPO'})
        WITH s.name + ' ' + t.name + t.signature AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
[ "$(consumer_calls)" = "put put(int a),run go()" ] || fail "consumer indexed: got [$(consumer_calls)]"
back_lib "int... n" amount
index_repo "$BACK_LIB" "$BACK_LIB_REPO"
[ "$(consumer_calls)" = "put put(int amount),run go(int... n)" ] || fail "signatures of the library edited: got [$(consumer_calls)]"
echo -e "${GREEN}✓ Callers follow an edited signature, in the repository and in one depending on it${NC}"

echo ""
echo "Test 27: what an unchanged file refers to follows the others as in a full index..."
FOLLOW_DIR="$WORK_DIR/follow"
FOLLOW_REPO="incremental_follow_e2e_repo"
mkdir -p "$FOLLOW_DIR"
printf 'class First:\n    def run(self):\n        pass\n' > "$FOLLOW_DIR/first.py"
printf 'class Second:\n    def __init__(self, x):\n        pass\n\n    def run(self):\n        pass\n' > "$FOLLOW_DIR/second.py"
printf 'from first import First\n\nclass Middle(First):\n    pass\n' > "$FOLLOW_DIR/middle.py"
printf 'from middle import Middle\n\nclass Last(Middle):\n    def go(self):\n        self.run()\n' > "$FOLLOW_DIR/last.py"
printf 'from last import Last\n\ndef build():\n    return Last()\n' > "$FOLLOW_DIR/build.py"
printf 'export default function one() { return 1; }\nexport function two() { return 2; }\n' > "$FOLLOW_DIR/lib.js"
printf 'import anything from "./lib.js";\nexport function main() { return anything(); }\n' > "$FOLLOW_DIR/main.js"
index_repo "$FOLLOW_DIR" "$FOLLOW_REPO" --clean
expect_callers "go" First.run "$FOLLOW_REPO" "full index"
# Another superclass: last.py calls the method it inherits now, and
# build.py the constructor.
printf 'from second import Second\n\nclass Middle(Second):\n    pass\n' > "$FOLLOW_DIR/middle.py"
index_repo "$FOLLOW_DIR" "$FOLLOW_REPO"
expect_callers "go" Second.run "$FOLLOW_REPO" "superclass replaced"
expect_callers "build" Second.__init__ "$FOLLOW_REPO" "superclass replaced"
expect_callers "" First.run "$FOLLOW_REPO" "superclass replaced"
expect_full_index_edges "$FOLLOW_DIR" "$FOLLOW_REPO" "superclass replaced"
printf 'export function one() { return 1; }\nexport default function two() { return 2; }\n' > "$FOLLOW_DIR/lib.js"
expect_full_index_edges "$FOLLOW_DIR" "$FOLLOW_REPO" "default export moved"
rm "$FOLLOW_DIR/second.py"
expect_full_index_edges "$FOLLOW_DIR" "$FOLLOW_REPO" "superclass deleted"
# A run cut short once it had written its entities: the next one finds the
# declaration in the graph, and still links its callers.
printf 'def late():\n    return 1\n' > "$FOLLOW_DIR/late.py"
printf 'from late import later\n\ndef early():\n    return later()\n' > "$FOLLOW_DIR/early.py"
index_repo "$FOLLOW_DIR" "$FOLLOW_REPO"
FOLLOW_STATE="$FOLLOW_DIR/.knot/index_state.json"
jq '.unfinished_run = true' "$FOLLOW_STATE" > "$WORK_DIR/unfinished.json"
printf 'def late():\n    return 1\n\ndef later():\n    return 2\n' > "$FOLLOW_DIR/late.py"
index_repo "$FOLLOW_DIR" "$FOLLOW_REPO"
expect_callers "early" later "$FOLLOW_REPO" "function added"
[ "$(jq '.unfinished_run // false' "$FOLLOW_STATE")" = "false" ] || fail "a run that ended is recorded as unfinished"
neo4j_query_value "MATCH (:Entity {repo_name: '$FOLLOW_REPO', name: 'early'})-[r:CALLS]->() DELETE r RETURN count(*)" > /dev/null
cp "$WORK_DIR/unfinished.json" "$FOLLOW_STATE"
index_repo "$FOLLOW_DIR" "$FOLLOW_REPO"
expect_callers "early" later "$FOLLOW_REPO" "run after one cut short"
echo -e "${GREEN}✓ Superclasses, constructors, default exports and unfinished runs are followed${NC}"

echo ""
echo "Test 28: a reference to what several files declare always goes to the same one (#195)..."
SAME_DIR="$WORK_DIR/same_fqn"
SAME_REPO="incremental_same_fqn_e2e_repo"
mkdir -p "$SAME_DIR"
SAME_CART='namespace Shop;\npublic partial class Cart%s {\n  public virtual void Add%s(int x) { }\n}\n'
for part in A B C; do
    printf 'namespace Shop.Models;\npublic class %s { }\n' "$part" > "$SAME_DIR/$part.cs"
    # shellcheck disable=SC2059
    printf "$SAME_CART" "" "$part" > "$SAME_DIR/Cart$part.cs"
    printf 'class Worker:\n    def helper(self):\n        pass\n\n    def run(self):\n        self.helper()\n' > "$SAME_DIR/$part.py"
done
# The part naming the interface is not the one with its method.
# shellcheck disable=SC2059
printf "$SAME_CART" " : IStore" A > "$SAME_DIR/CartA.cs"
printf 'namespace Shop;\npublic interface IStore {\n  void AddB(int x);\n}\n' > "$SAME_DIR/IStore.cs"
printf 'using Shop.Models;\nnamespace Web;\npublic class Page : Shop.Cart {\n  private Shop.Cart _cart;\n  public override void AddC(int x) { }\n}\n' > "$SAME_DIR/Page.cs"
index_repo "$SAME_DIR" "$SAME_REPO" --clean
SAME_EDGES="$(edges_of "$SAME_REPO")"
for edge in \
    "Page.cs Web.Page REFERENCES CartA.cs Shop.Cart" \
    "Page.cs Web.Page EXTENDS CartA.cs Shop.Cart" \
    "Page.cs Web.Page.AddC OVERRIDES CartC.cs Shop.Cart.AddC" \
    "CartB.cs Shop.Cart.AddB OVERRIDES IStore.cs Shop.IStore.AddB" \
    "CartC.cs Shop.Cart CONTAINS CartA.cs Shop.Cart.AddA" \
    "REFERENCES A.cs Shop.Models" \
    "B.py Worker.run CALLS B.py Worker.helper"; do
    echo "$SAME_EDGES" | grep -qF "$edge" || fail "no edge '$edge' among:" "$SAME_EDGES"
done
expect_same_edges() {
    [ "$(edges_of "$SAME_REPO")" = "$SAME_EDGES" ] || fail "$1: the edges changed:" \
        "$(diff <(echo "$SAME_EDGES") <(edges_of "$SAME_REPO") || true)"
}
index_repo "$SAME_DIR" "$SAME_REPO" --clean
expect_same_edges "second --clean run"
# Every member is written in another batch than its class.
index_repo "$SAME_DIR" "$SAME_REPO" --clean --batch-size 1
expect_same_edges "--clean run with batches of one entity"
for part in A B C; do
    # A blank line at the end of the part and of the files referring to it.
    for file in "$part.cs" "Cart$part.cs" "$part.py" Page.cs IStore.cs; do echo >> "$SAME_DIR/$file"; done
    index_repo "$SAME_DIR" "$SAME_REPO"
    expect_same_edges "part $part edited"
done
echo -e "${GREEN}✓ Three full runs and three incremental ones give the same edges${NC}"

echo ""
echo "Test 29: the traits of a Rust type follow the impl blocks of the other files (#198)..."
IMPL_DIR="$WORK_DIR/impls"
IMPL_REPO="incremental_impls_e2e_repo"
IMPL_LIB="$WORK_DIR/impls_lib"
IMPL_LIB_REPO="incremental_impls_lib_e2e_repo"
mkdir -p "$IMPL_DIR/src" "$IMPL_LIB/src"
impl_step() { # <traits of Disk> <what> [indexer flags...]
    local expected=$1 what=$2 traits
    shift 2
    index_repo "$IMPL_DIR" "$IMPL_REPO" "$@"
    traits="$(neo4j_query_rows "MATCH (:Entity {repo_name: '$IMPL_REPO', name: 'Disk'})-[:IMPLEMENTS]->(t:Entity) RETURN t.name ORDER BY t.name" | paste -sd, -)"
    [ "$traits" = "$expected" ] || fail "$what: expected Disk to implement [$expected], got [$traits]"
}
printf '[package]\nname = "qa-impl-lib"\nversion = "0.1.0"\nedition = "2021"\n' > "$IMPL_LIB/Cargo.toml"
printf 'pub mod remote;\npub use remote::Remote;\n' > "$IMPL_LIB/src/lib.rs"
printf 'pub trait Remote {}\n' > "$IMPL_LIB/src/remote.rs"
printf '[package]\nname = "qa-impl"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nqa-impl-lib = "0.1.0"\n' > "$IMPL_DIR/Cargo.toml"
printf 'pub mod disk;\npub mod size;\npub mod store;\npub mod far;\npub mod paths;\n' > "$IMPL_DIR/src/lib.rs"
printf 'pub struct Disk;\n' > "$IMPL_DIR/src/disk.rs"
printf 'use crate::disk::Disk;\nimpl Disk {\n    pub fn size(&self) -> u32 {\n        1\n    }\n}\n' > "$IMPL_DIR/src/size.rs"
printf 'pub trait Store {}\npub trait Mark {}\n' > "$IMPL_DIR/src/store.rs"
printf 'use crate::disk::Disk;\nuse crate::store::Store;\nuse qa_impl_lib::Remote;\nimpl Store for Disk {}\nimpl Remote for Disk {}\n' > "$IMPL_DIR/src/far.rs"
index_repo "$IMPL_LIB" "$IMPL_LIB_REPO" --clean
impl_step "Remote,Store" "full index" --clean
printf '\npub struct Disk;\n' > "$IMPL_DIR/src/disk.rs"
impl_step "Remote,Store" "the type's file edited"
printf '\npub trait Store {}\npub trait Mark {}\n' > "$IMPL_DIR/src/store.rs"
impl_step "Remote,Store" "the trait's file edited"
printf 'impl crate::store::Mark for crate::disk::Disk {}\n' > "$IMPL_DIR/src/paths.rs"
impl_step "Mark,Remote,Store" "an impl written with paths, in a new file"
mv "$IMPL_DIR/src/far.rs" "$WORK_DIR/far.rs.bak"
impl_step "Mark" "a file of impls deleted"
mv "$WORK_DIR/far.rs.bak" "$IMPL_DIR/src/far.rs"
impl_step "Mark,Remote,Store" "the file restored"
printf 'pub trait Mark {}\n' > "$IMPL_DIR/src/store.rs"
impl_step "Mark,Remote" "a trait removed"
printf 'pub trait Mark {}\npub trait Store {}\n' > "$IMPL_DIR/src/store.rs"
impl_step "Mark,Remote,Store" "the trait declared again"
index_repo "$IMPL_LIB" "$IMPL_LIB_REPO" --clean
printf 'use crate::disk::Disk;\nuse qa_impl_lib::Remote;\nimpl Remote for Disk {}\npub fn far(_: &Disk) {}\n' > "$IMPL_DIR/src/far.rs"
impl_step "Mark,Remote" "an impl removed from its file, the library indexed again"
expect_full_index_edges "$IMPL_DIR" "$IMPL_REPO" "impl blocks edited"
echo -e "${GREEN}✓ Disk keeps, loses and gains its traits as the files of their impl blocks change${NC}"

echo ""
echo "Test 30: calls follow a C function that becomes static, or visible again (#200)..."
LINK_DIR="$WORK_DIR/linkage"
LINK_REPO="incremental_linkage_e2e_repo"
mkdir -p "$LINK_DIR"
printf 'int b_run(void) {\n    return scale(2);\n}\n' > "$LINK_DIR/b.c"
printf 'int u_run(void) {\n    return scale(3);\n}\n' > "$LINK_DIR/unity.c"
index_repo "$LINK_DIR" "$LINK_REPO" --clean
link_step() { # <expected callers> <what> [function]
    index_repo "$LINK_DIR" "$LINK_REPO"
    expect_callers "$1" "${3:-scale}" "$LINK_REPO" "$2"
}
printf 'static int scale(int x) {\n    return x;\n}\n' > "$LINK_DIR/a.c"
link_step "" "a static function added after its homonym's callers"
printf 'int scale(int x) {\n    return x;\n}\n' > "$LINK_DIR/a.c"
link_step "b_run,u_run" "no longer static"
printf 'static int scale(int x) {\n    return x;\n}\n' > "$LINK_DIR/a.c"
link_step "" "static again"
printf '#include "a.c"\nint u_run(void) {\n    return scale(3);\n}\n' > "$LINK_DIR/unity.c"
link_step "u_run" "a.c included by a caller"
expect_full_index_edges "$LINK_DIR" "$LINK_REPO" "a.c included by a caller"
# Two files compiled as one by a third, which holds nothing else.
printf 'static int probe(int x) {\n    return x;\n}\n' > "$LINK_DIR/dl.c"
printf 'int rt_run(void) {\n    return probe(4);\n}\n' > "$LINK_DIR/rt.c"
link_step "" "a static function of another file" probe
printf '#include "rt.c"\n#include "dl.c"\n' > "$LINK_DIR/all.c"
link_step "rt_run" "both files included by a third" probe
expect_full_index_edges "$LINK_DIR" "$LINK_REPO" "both files included by a third"
rm "$LINK_DIR/all.c"
link_step "" "no longer included" probe
echo -e "${GREEN}✓ b_run calls scale only while it is visible, the files compiled with a static function always${NC}"

echo ""
echo "Test 31: a VCL file added after the files including it is linked to them (#203)..."
VCL_DIR="$WORK_DIR/vcl_includes"
VCL_REPO="incremental_vcl_includes_e2e_repo"
VCL_ETC="configurations/etc/varnish"
mkdir -p "$VCL_DIR/$VCL_ETC"
# "<including file> <included file>", the entity included being the file's own.
vcl_includes() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$VCL_REPO'})-[:INCLUDES]->(b:Entity)
        WHERE b.fqn = 'vcl:$VCL_REPO:' + b.file_path
        WITH a.file_path + ' ' + b.file_path AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
vcl_step() { # <edges> <what>
    index_repo "$VCL_DIR" "$VCL_REPO"
    [ "$(vcl_includes)" = "$1" ] || fail "$2: expected [$1], got [$(vcl_includes)]"
}
printf 'vcl 4.1;\ninclude "/etc/varnish/extra.vcl";\ninclude "/etc/varnish/plain.vcl";\n' > "$VCL_DIR/configurations/default.vcl"
printf 'vcl 4.1;\ninclude "extra.vcl";\n' > "$VCL_DIR/$VCL_ETC/site.vcl"
index_repo "$VCL_DIR" "$VCL_REPO" --clean
[ -z "$(vcl_includes)" ] || fail "an include is linked to a file that does not exist: [$(vcl_includes)]"
printf 'sub tag_only {\n    set req.http.X-Tag = "1";\n}\n' > "$VCL_DIR/$VCL_ETC/extra.vcl"
VCL_EXTRA="configurations/default.vcl $VCL_ETC/extra.vcl,$VCL_ETC/site.vcl $VCL_ETC/extra.vcl"
vcl_step "$VCL_EXTRA" "extra.vcl added"
# With a version line, the file is an entity named by it.
printf 'vcl 4.1;\nsub plain_tag {\n    set req.http.X-Tag = "2";\n}\n' > "$VCL_DIR/$VCL_ETC/plain.vcl"
VCL_BOTH="configurations/default.vcl $VCL_ETC/extra.vcl,configurations/default.vcl $VCL_ETC/plain.vcl,$VCL_ETC/site.vcl $VCL_ETC/extra.vcl"
vcl_step "$VCL_BOTH" "plain.vcl added"
echo >> "$VCL_DIR/$VCL_ETC/extra.vcl"
echo >> "$VCL_DIR/configurations/default.vcl"
vcl_step "$VCL_BOTH" "a file and an includer edited"
expect_full_index_edges "$VCL_DIR" "$VCL_REPO" "included files added"
[ "$(vcl_includes)" = "$VCL_BOTH" ] || fail "full index: expected [$VCL_BOTH], got [$(vcl_includes)]"
rm "$VCL_DIR/$VCL_ETC/extra.vcl"
vcl_step "configurations/default.vcl $VCL_ETC/plain.vcl" "extra.vcl deleted"
echo -e "${GREEN}✓ default.vcl and site.vcl include the files added later, as in a full index${NC}"

echo ""
echo "Test 32: a file re-indexed alone keeps its edges through an import under another name (#204)..."
ALIAS_DIR="$WORK_DIR/alias"
ALIAS_REPO="incremental_alias_e2e_repo"
mkdir -p "$ALIAS_DIR"
printf 'class Engine {\n  start() { return 1; }\n}\nmodule.exports = Engine;\n' > "$ALIAS_DIR/engine.js"
printf 'function makeEngine() {\n  return 1;\n}\nmodule.exports = makeEngine;\n' > "$ALIAS_DIR/make.js"
printf 'const { Engine: Part } = require("./engine");\nmodule.exports = { Part };\n' > "$ALIAS_DIR/index.js"
printf 'const Motor = require("./engine");\nconst build = require("./make");\nfunction run() {\n  build();\n  return new Motor();\n}\n' > "$ALIAS_DIR/app.js"
printf 'const Base = require("./engine");\nclass Car extends Base {}\n' > "$ALIAS_DIR/car.js"
printf 'export class Pump {}\n' > "$ALIAS_DIR/pump.ts"
printf 'import { Pump as Inlet } from "./pump";\nexport function open(): Inlet {\n  return new Inlet();\n}\n' > "$ALIAS_DIR/open.ts"
index_repo "$ALIAS_DIR" "$ALIAS_REPO" --clean
ALIAS_EDGES="$(edges_of "$ALIAS_REPO")"
for edge in "run CALLS Engine" "run CALLS makeEngine" "Car EXTENDS Engine" "open CALLS Pump" "open REFERENCES Pump"; do
    from=${edge%% *} type=$(echo "$edge" | cut -d' ' -f2) to=${edge##* }
    [ "$(neo4j_query_rows "MATCH (a:Entity {repo_name: '$ALIAS_REPO', name: '$from'})-[:$type]->(b:Entity {name: '$to'}) RETURN count(b) > 0")" = "true" ] \
        || fail "full index: no edge $edge in [$ALIAS_EDGES]"
done
for files in "app.js car.js index.js open.ts" "engine.js pump.ts make.js"; do
    for file in $files; do echo >> "$ALIAS_DIR/$file"; done
    index_repo "$ALIAS_DIR" "$ALIAS_REPO"
    [ "$(edges_of "$ALIAS_REPO")" = "$ALIAS_EDGES" ] || fail "a blank line added to $files changes the edges:
$(diff <(echo "$ALIAS_EDGES") <(edges_of "$ALIAS_REPO") || true)"
done
expect_full_index_edges "$ALIAS_DIR" "$ALIAS_REPO" "importers and modules saved"
echo -e "${GREEN}✓ const Motor = require(\"./engine\") and import { Pump as Inlet } keep their targets${NC}"

echo ""
echo "Test 33: calls follow what the Rust files say of their types, traits and visibility (#205, #206)..."
RSCALL_DIR="$WORK_DIR/rscall"
RSCALL_REPO="incremental_rust_calls_e2e_repo"
mkdir -p "$RSCALL_DIR/src"
printf '[package]\nname = "qa-calls"\nversion = "0.1.0"\nedition = "2021"\n' > "$RSCALL_DIR/Cargo.toml"
printf 'pub mod app;\npub mod disk;\npub mod store;\npub mod tape;\n' > "$RSCALL_DIR/src/lib.rs"
printf 'use crate::disk::Disk;\nuse crate::store::Store;\npub fn sized(d: &Disk) { d.size(); }\npub fn described(d: &Disk) { d.describe(); }\npub fn looped() { for x in all() { x.spin(); } }\npub fn native() { unsafe { c_probe(1) } }\n' > "$RSCALL_DIR/src/app.rs"
printf 'pub struct Disk;\nimpl Disk {\n    pub fn size(&self) {}\n}\n' > "$RSCALL_DIR/src/disk.rs"
printf 'pub trait Store {\n    fn describe(&self) {}\n}\n' > "$RSCALL_DIR/src/store.rs"
printf 'pub struct Tape;\nimpl Tape {\n    fn spin(&self) {}\n}\n' > "$RSCALL_DIR/src/tape.rs"
printf 'int c_probe(int x) {\n    return x;\n}\n' > "$RSCALL_DIR/probe.c"
rust_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$RSCALL_REPO'})-[:CALLS]->(b:Entity)
        WITH a.name + ' ' + b.fqn AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
rust_step() { # <calls> <what>
    index_repo "$RSCALL_DIR" "$RSCALL_REPO"
    [ "$(rust_calls)" = "$1" ] || fail "$2: expected [$1], got [$(rust_calls)]"
}
SIZED="sized qa_calls::disk::Disk::size"
index_repo "$RSCALL_DIR" "$RSCALL_REPO" --clean
[ "$(rust_calls)" = "$SIZED" ] || fail "full index: expected [$SIZED], got [$(rust_calls)]"
# app.rs, unchanged, calls what each edit gives it.
printf 'pub trait Store {\n    fn describe(&self) {}\n}\nimpl Store for crate::disk::Disk {}\n' > "$RSCALL_DIR/src/store.rs"
DESCRIBED="described qa_calls::store::Store::describe,$SIZED"
rust_step "$DESCRIBED" "the trait implemented for Disk"
printf 'pub struct Tape;\nimpl Tape {\n    pub fn spin(&self) {}\n}\n' > "$RSCALL_DIR/src/tape.rs"
rust_step "described qa_calls::store::Store::describe,looped qa_calls::tape::Tape::spin,$SIZED" "a method made public"
printf 'pub mod app;\npub mod disk;\npub mod store;\npub mod tape;\nextern "C" {\n    fn c_probe(x: i32) -> i32;\n}\n' > "$RSCALL_DIR/src/lib.rs"
rust_step "described qa_calls::store::Store::describe,looped qa_calls::tape::Tape::spin,native c_probe,$SIZED" "a C function declared"
expect_full_index_edges "$RSCALL_DIR" "$RSCALL_REPO" "a trait implemented, a method made public and a C function declared"
echo -e "${GREEN}✓ An unchanged caller is bound again when a trait, a visibility or an extern block changes${NC}"

echo ""
echo "Test 34: calls follow what a module takes from another one..."
GIVEN_DIR="$WORK_DIR/given"
GIVEN_REPO="incremental_given_names_e2e_repo"
mkdir -p "$GIVEN_DIR/app" "$GIVEN_DIR/web/pkg" "$GIVEN_DIR/packages/database/src"
printf 'def add(x):\n    pass\n\ndef helper():\n    pass\n' > "$GIVEN_DIR/app/gen.py"
printf 'def add(x):\n    pass\n\ndef deepest():\n    pass\n' > "$GIVEN_DIR/app/extra.py"
printf 'from app.gen import add, helper as assist\n' > "$GIVEN_DIR/app/cg.py"
printf 'from app.cg import assist as plus\n' > "$GIVEN_DIR/app/facade.py"
printf 'import app.cg as cg\nfrom app.facade import plus\n\ndef go():\n    cg.add(1)\n    plus()\n    cg.deepest()\n' > "$GIVEN_DIR/app/use.py"
printf 'export function save() {}\nexport default function main() {}\n' > "$GIVEN_DIR/web/store.ts"
printf 'export function save() {}\nexport function later() {}\n' > "$GIVEN_DIR/web/more.ts"
printf 'export * from "../store";\n' > "$GIVEN_DIR/web/pkg/index.ts"
printf 'import { save } from "./pkg";\nimport * as all from "./pkg";\nimport start from "./store";\nexport function run() { save(); all.later(); start(); }\n' > "$GIVEN_DIR/web/use.ts"
printf '{ "name": "@qa/db", "version": "1.0.0" }\n' > "$GIVEN_DIR/packages/database/package.json"
printf 'export function open() {}\n' > "$GIVEN_DIR/packages/database/src/pool.ts"
printf 'export * from "./pool";\n' > "$GIVEN_DIR/packages/database/src/index.ts"
printf 'import { open } from "@qa/db";\nexport function connect() { open(); }\n' > "$GIVEN_DIR/web/connect.ts"
printf 'export function open() {}\n' > "$GIVEN_DIR/web/other.ts"
given_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$GIVEN_REPO'})-[:CALLS]->(b:Entity)
        WITH a.name + ' ' + b.file_path + '#' + b.name AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
given_step() { # <calls> <what>
    index_repo "$GIVEN_DIR" "$GIVEN_REPO"
    [ "$(given_calls)" = "$1" ] || fail "$2: expected [$1], got [$(given_calls)]"
}
GIVEN_OPEN="connect packages/database/src/pool.ts#open"
GIVEN_GO="go app/gen.py#add,go app/gen.py#helper"
GIVEN_RUN="run web/store.ts#main,run web/store.ts#save"
index_repo "$GIVEN_DIR" "$GIVEN_REPO" --clean
[ "$(given_calls)" = "$GIVEN_OPEN,$GIVEN_GO,$GIVEN_RUN" ] || fail "full index: got [$(given_calls)]"
# use.py and use.ts, unchanged, call what each edit gives them.
printf 'from app.gen import add, helper as assist\nfrom .extra import *\n' > "$GIVEN_DIR/app/cg.py"
given_step "$GIVEN_OPEN,go app/extra.py#deepest,$GIVEN_GO,$GIVEN_RUN" "every name of extra.py taken"
printf 'from app.extra import *\nfrom app.gen import helper as assist\n' > "$GIVEN_DIR/app/cg.py"
GIVEN_GO="go app/extra.py#add,go app/extra.py#deepest,go app/gen.py#helper"
given_step "$GIVEN_OPEN,$GIVEN_GO,$GIVEN_RUN" "add taken from another module"
printf 'def add(x):\n    pass\n\ndef helper(x=1):\n    pass\n' > "$GIVEN_DIR/app/gen.py"
given_step "$GIVEN_OPEN,$GIVEN_GO,$GIVEN_RUN" "signature of a function given two other names"
printf 'export * from "../more";\n' > "$GIVEN_DIR/web/pkg/index.ts"
given_step "$GIVEN_OPEN,$GIVEN_GO,run web/more.ts#later,run web/more.ts#save,run web/store.ts#main" "export * from another module"
printf 'export function save() {}\nexport default function main(x?: number) {}\n' > "$GIVEN_DIR/web/store.ts"
given_step "$GIVEN_OPEN,$GIVEN_GO,run web/more.ts#later,run web/more.ts#save,run web/store.ts#main" "signature of a default export"
printf '{ "name": "@qa/pool", "version": "1.0.0" }\n' > "$GIVEN_DIR/packages/database/package.json"
given_step "$GIVEN_GO,run web/more.ts#later,run web/more.ts#save,run web/store.ts#main" "package renamed"
expect_full_index_edges "$GIVEN_DIR" "$GIVEN_REPO" "modules given other names"
echo -e "${GREEN}✓ An unchanged caller follows the modules its names come through${NC}"

echo ""
echo "Test 35: a function declared in another one is called from there alone, in any run..."
LOCAL_DIR="$WORK_DIR/locals"
LOCAL_REPO="incremental_local_functions_e2e_repo"
mkdir -p "$LOCAL_DIR"
printf 'export function save() {}\nexport function outer() {\n  function save() {}\n  function inner() { save(); }\n  inner();\n}\nexport function other() { save(); }\n' > "$LOCAL_DIR/a.ts"
printf 'import { save } from "./a";\nexport function go() { save(); }\n' > "$LOCAL_DIR/b.ts"
printf 'def outer():\n    def step():\n        pass\n    step()\n\ndef step():\n    pass\n\ndef other():\n    step()\n' > "$LOCAL_DIR/c.py"
printf 'from c import step\n\ndef go_py():\n    step()\n' > "$LOCAL_DIR/d.py"
local_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$LOCAL_REPO'})-[:CALLS]->(b:Entity)
        WITH a.name + ' ' + b.name + ':' + toString(b.start_line) AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
LOCAL_CALLS="go save:1,go_py step:6,inner save:3,other save:1,other step:6,outer inner:4,outer save:3,outer step:2"
index_repo "$LOCAL_DIR" "$LOCAL_REPO" --clean
[ "$(local_calls)" = "$LOCAL_CALLS" ] || fail "full index: expected [$LOCAL_CALLS], got [$(local_calls)]"
for file in b.ts d.py a.ts c.py; do
    echo >> "$LOCAL_DIR/$file"
    index_repo "$LOCAL_DIR" "$LOCAL_REPO"
    [ "$(local_calls)" = "$LOCAL_CALLS" ] || fail "$file edited: expected [$LOCAL_CALLS], got [$(local_calls)]"
done
echo -e "${GREEN}✓ Each call keeps the function its block declares, or the one of the file${NC}"

echo ""
echo "Test 36: a method given to another factory changes who calls it (#242)..."
FACTORY_DIR="$WORK_DIR/factories"
FACTORY_REPO="incremental_factories_e2e_repo"
mkdir -p "$FACTORY_DIR"
printf 'export function makeA() { return { open() {} }; }\nexport function makeB() { return { close() {} }; }\n' > "$FACTORY_DIR/make.ts"
printf "import { makeA, makeB } from './make';\nexport function useA() { makeA().open(); }\nexport function useB() { makeB().open(); }\n" > "$FACTORY_DIR/use.ts"
callers_of_open() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$FACTORY_REPO'})-[:CALLS]->(b:Entity {name: 'open'})
        RETURN a.name AS name ORDER BY name" | paste -sd, -
}
index_repo "$FACTORY_DIR" "$FACTORY_REPO" --clean
[ "$(callers_of_open)" = "useA" ] || fail "full index: expected [useA], got [$(callers_of_open)]"
printf 'export function makeA() { return { close() {} }; }\nexport function makeB() { return { open() {} }; }\n' > "$FACTORY_DIR/make.ts"
index_repo "$FACTORY_DIR" "$FACTORY_REPO"
[ "$(callers_of_open)" = "useB" ] || fail "open given to makeB: expected [useB], got [$(callers_of_open)]"
expect_full_index_edges "$FACTORY_DIR" "$FACTORY_REPO" "a method given to another factory"
echo -e "${GREEN}✓ useB calls open once makeB gives it${NC}"

echo ""
echo "Test 37: calls follow the types other files write (#235, #240)..."
TYPES_DIR="$WORK_DIR/types"
TYPES_REPO="incremental_value_types_e2e_repo"
mkdir -p "$TYPES_DIR"
printf 'package qa;\npublic class Usage { public int total() { return 0; } }\n' > "$TYPES_DIR/Usage.java"
printf 'package qa;\npublic class Other { public int total() { return 0; } }\n' > "$TYPES_DIR/Other.java"
java_reply() { printf 'package qa;\npublic class Reply { private %s usage; public %s getUsage() { return usage; } public int size() { return %s; } }\n' "$1" "$1" "${2:-0}" > "$TYPES_DIR/Reply.java"; }
java_reply Usage
printf 'package qa;\nclass Use { int go(Reply r) { return r.getUsage().total(); } }\n' > "$TYPES_DIR/Use.java"
printf 'export class A { info() {} }\n' > "$TYPES_DIR/a.ts"
printf 'export class B { info() {} }\n' > "$TYPES_DIR/b.ts"
ts_types() { printf 'import { %s as Logger } from "./%s";\nexport interface Options { log: Logger }\nexport const make = () => new Logger();\n' "$1" "$2" > "$TYPES_DIR/types.ts"; }
ts_types A a
printf 'import { make } from "./types";\nexport const again = make();\n' > "$TYPES_DIR/again.ts"
printf 'import { Options } from "./types";\nimport { again } from "./again";\nexport function viaField(o: Options) { o.log.info(); }\nexport function viaOther() { again.info(); }\n' > "$TYPES_DIR/use.ts"
printf 'class Motor { public: void start(); };\nclass Pump { public: void start(); };\n' > "$TYPES_DIR/types.h"
printf '#include "types.h"\ntypedef Motor engine_t;\n' > "$TYPES_DIR/engine.h"
printf '#include "engine.h"\nvoid spin(engine_t *e) { e->start(); }\n' > "$TYPES_DIR/spin.cpp"
type_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$TYPES_REPO'})-[:CALLS]->(b:Entity)
        WHERE b.name IN ['total', 'info', 'start']
        WITH a.name + ' ' + b.fqn + '@' + b.file_path AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
type_step() { # <calls> <what>
    index_repo "$TYPES_DIR" "$TYPES_REPO"
    [ "$(type_calls)" = "$1" ] || fail "$2: expected [$1], got [$(type_calls)]"
}
JAVA_GO="go qa.Usage.total@Usage.java"
CPP_SPIN="spin Motor::start@types.h"
TS_VIA="viaField A.info@a.ts,viaOther A.info@a.ts"
index_repo "$TYPES_DIR" "$TYPES_REPO" --clean
[ "$(type_calls)" = "$JAVA_GO,$CPP_SPIN,$TS_VIA" ] || fail "full index: got [$(type_calls)]"
# The files calling the methods stay as they are.
java_reply Other
JAVA_GO="go qa.Other.total@Other.java"
type_step "$JAVA_GO,$CPP_SPIN,$TS_VIA" "a getter of another type"
ts_types B b
TS_VIA="viaField B.info@b.ts,viaOther B.info@b.ts"
type_step "$JAVA_GO,$CPP_SPIN,$TS_VIA" "a type imported from another module"
printf '#include "types.h"\ntypedef Pump engine_t;\n' > "$TYPES_DIR/engine.h"
CPP_SPIN="spin Pump::start@types.h"
type_step "$JAVA_GO,$CPP_SPIN,$TS_VIA" "a typedef of another type"
expect_full_index_edges "$TYPES_DIR" "$TYPES_REPO" "values of other types"
java_reply Other 1
type_step "$JAVA_GO,$CPP_SPIN,$TS_VIA" "a body edited alone"
echo -e "${GREEN}✓ An unchanged caller is bound again when the type of what it reads changes${NC}"

echo ""
echo "Test 38: calls follow what an object and a prototype are made of (#246)..."
PARTS_DIR="$WORK_DIR/parts"
PARTS_REPO="incremental_parts_e2e_repo"
mkdir -p "$PARTS_DIR"
printf 'export const a = { run() {} };\n' > "$PARTS_DIR/a.ts"
printf 'export const b = { run() {} };\n' > "$PARTS_DIR/b.ts"
parts_of() { printf 'import { a } from "./a";\nimport { b } from "./b";\nexport const api = { %s };\n' "$1" > "$PARTS_DIR/api.ts"; }
parts_of '...a'
printf 'import { api } from "./api";\nexport function go() { api.run(); }\n' > "$PARTS_DIR/use.ts"
printf 'export function A() {}\nA.prototype.spin = function () {};\nexport function B() {}\nB.prototype.spin = function () {};\n' > "$PARTS_DIR/kinds.js"
proto_of() { printf 'import { A, B } from "./kinds";\nexport function C() {}\nC.prototype = Object.create(%s.prototype);\n' "$1" > "$PARTS_DIR/proto.js"; }
proto_of A
printf 'import { C } from "./proto";\nexport function turn() { new C().spin(); }\n' > "$PARTS_DIR/turn.js"
parts_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$PARTS_REPO'})-[:CALLS]->(b:Entity)
        WHERE b.name IN ['run', 'spin']
        WITH a.name + ' ' + b.fqn + '@' + b.file_path AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
parts_step() { # <calls> <what>
    index_repo "$PARTS_DIR" "$PARTS_REPO"
    [ "$(parts_calls)" = "$1" ] || fail "$2: expected [$1], got [$(parts_calls)]"
}
index_repo "$PARTS_DIR" "$PARTS_REPO" --clean
[ "$(parts_calls)" = "go run@a.ts,turn A.spin@kinds.js" ] || fail "full index: got [$(parts_calls)]"
# The files calling the methods stay as they are.
parts_of '...b'
parts_step "go run@b.ts,turn A.spin@kinds.js" "an object made of another"
proto_of B
parts_step "go run@b.ts,turn B.spin@kinds.js" "a prototype made of another"
parts_of '...b, ...a'
parts_step "go run@a.ts,turn B.spin@kinds.js" "an object made of two"
parts_of '...a, ...b'
parts_step "go run@b.ts,turn B.spin@kinds.js" "of the same two the other way round"
parts_of '...b'
printf 'export const b = { walk() {} };\n' > "$PARTS_DIR/b.ts"
parts_step "turn B.spin@kinds.js" "a method taken from the object spread"
expect_full_index_edges "$PARTS_DIR" "$PARTS_REPO" "objects made of others"
echo -e "${GREEN}✓ An unchanged caller is bound again when an object is made of something else${NC}"

echo ""
echo "Test 39: methods that share a name stay those of their object (#253)..."
TWINS_DIR="$WORK_DIR/twins"
TWINS_REPO="incremental_twins_e2e_repo"
mkdir -p "$TWINS_DIR"
twin_object() { printf 'export const %s = {\n  open() {},\n};\n' "$1"; }
twin_function() { printf 'export function %s() {}\n%s.prototype = {\n  %s() {},\n};\n' "$1" "$1" "$2"; }
{ twin_object pump; twin_object valve; twin_function Kid shut; twin_function Imp shut; } > "$TWINS_DIR/twins.js"
cat > "$TWINS_DIR/use.js" <<'SRC'
import { pump, valve, Kid, Imp } from "./twins";
export function usePump() { pump.open(); }
export function useValve() { valve.open(); }
export function useKid() { new Kid().shut(); }
export function useImp() { new Imp().shut(); }
SRC
twin_calls() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$TWINS_REPO'})-[:CALLS]->(b:Entity)
        WHERE b.name IN ['open', 'shut']
        WITH a.name + ' ' + b.name + ':' + toString(b.start_line) AS edge RETURN edge ORDER BY edge" | paste -sd, -
}
twin_step() { # <calls> <what>
    index_repo "$TWINS_DIR" "$TWINS_REPO"
    [ "$(twin_calls)" = "$1" ] || fail "$2: expected [$1], got [$(twin_calls)]"
}
index_repo "$TWINS_DIR" "$TWINS_REPO" --clean
[ "$(twin_calls)" = "useImp shut:13,useKid shut:9,usePump open:2,useValve open:5" ] \
    || fail "full index: got [$(twin_calls)]"
# use.js stays as it is.
{ printf '// One.\n// Two.\n// Three.\n'; cat "$TWINS_DIR/twins.js"; } > "$TWINS_DIR/moved" && mv "$TWINS_DIR/moved" "$TWINS_DIR/twins.js"
twin_step "useImp shut:16,useKid shut:12,usePump open:5,useValve open:8" "lines inserted above"
{ twin_object valve; twin_object pump; twin_function Imp shut; twin_function Kid shut; } > "$TWINS_DIR/twins.js"
twin_step "useImp shut:9,useKid shut:13,usePump open:5,useValve open:2" "objects that changed places"
{ twin_object valve; twin_object pump; twin_function Imp shut; twin_function Kid 'doors: { shut() {} }, lock'; } > "$TWINS_DIR/twins.js"
twin_step "useImp shut:9,usePump open:5,useValve open:2" "a method put in an object of its prototype"
{ twin_object valve; twin_object pump; twin_function Imp shut; twin_function Kid 'lock() {}, shut'; } > "$TWINS_DIR/twins.js"
twin_step "useImp shut:9,useKid shut:13,usePump open:5,useValve open:2" "and out of it"
{ twin_object valve; twin_object pump; twin_function Imp shut; twin_function Kid close; } > "$TWINS_DIR/twins.js"
twin_step "useImp shut:9,usePump open:5,useValve open:2" "a method renamed in one prototype"
expect_full_index_edges "$TWINS_DIR" "$TWINS_REPO" "methods that share a name"
echo -e "${GREEN}✓ An unchanged caller keeps the method of its object wherever the object moves${NC}"

echo ""
echo "Test 40: Java routes built from the constants of a Kotlin file follow it (#274)..."
KF_DIR="$WORK_DIR/kotlin_file_constants"
KF_REPO="incremental_kotlin_file_constants_e2e_repo"
KF_KT="$KF_DIR/src/main/kotlin/com/qa/kfc"
KF_JAVA="$KF_DIR/src/main/java/com/qa/kfc"
mkdir -p "$KF_KT" "$KF_DIR/shared" "$KF_JAVA/web"
file_constants() {
    printf '%spackage com.qa.kfc\n\nconst val ITEMS = "/items/%s"\nconst val ORDERS = "/orders/%s"\n' "${2:-}" "$1" "$1"
}
expect_file_constants() {
    index_repo "$KF_DIR" "$KF_REPO"
    [ "$(repo_paths "$KF_REPO")" = "$1" ] || fail "$2: expected [$1], got [$(repo_paths "$KF_REPO")]"
}
printf 'package com.qa.kfc;\n\n@RestController\npublic class ItemController {\n    @GetMapping(RoutesKt.ITEMS)\n    public String list() {\n        return "";\n    }\n}\n' > "$KF_JAVA/ItemController.java"
printf 'package com.qa.kfc.web;\n\nimport static com.qa.kfc.RoutesKt.ORDERS;\n\n@RestController\npublic class OrderController {\n    @GetMapping(ORDERS)\n    public String list() {\n        return "";\n    }\n}\n' > "$KF_JAVA/web/OrderController.java"
expect_file_constants "/<ORDERS>,/<RoutesKt.ITEMS>" "without Routes.kt"
file_constants v1 > "$KF_KT/Routes.kt"
expect_file_constants "/items/v1,/orders/v1" "after adding Routes.kt"
file_constants v2 > "$KF_KT/Routes.kt"
expect_file_constants "/items/v2,/orders/v2" "after editing Routes.kt alone"
printf '// edited\n' >> "$KF_JAVA/ItemController.java"
printf '// edited\n' >> "$KF_JAVA/web/OrderController.java"
expect_file_constants "/items/v2,/orders/v2" "after editing the controllers alone"
# The file gives its class another name.
file_constants v2 $'@file:JvmName("Paths")\n' > "$KF_KT/Routes.kt"
expect_file_constants "/<ORDERS>,/<RoutesKt.ITEMS>" "after naming the class of Routes.kt"
rm "$KF_KT/Routes.kt"
file_constants v3 > "$KF_DIR/shared/routes.kt"
expect_file_constants "/items/v3,/orders/v3" "after moving the constants to a file of another directory"
echo -e "${GREEN}✓ RoutesKt.ITEMS, and ORDERS imported from it, follow the edits, the name and the place of the file${NC}"

echo ""
echo "Test 41: routes built from a nested type or a superclass of another file follow it (#283, #284)..."
NC_DIR="$WORK_DIR/nested_constants"
NC_REPO="incremental_nested_constants_e2e_repo"
NC_JAVA="$NC_DIR/src/main/java/com/qa/nc"
mkdir -p "$NC_DIR/shared" "$NC_JAVA/web"
nested_constants() {
    printf 'package com.qa.nc;\n\npublic class ApiPaths {\n    protected static final String ROOT = "/root/%s";\n\n    public static final class Items {\n        public static final String ALL = "/items/%s";\n    }\n}\n' "$1" "$1"
}
expect_nested_constants() {
    index_repo "$NC_DIR" "$NC_REPO"
    [ "$(repo_paths "$NC_REPO")" = "$1" ] || fail "$2: expected [$1], got [$(repo_paths "$NC_REPO")]"
}
printf 'package com.qa.nc.web;\n\nimport com.qa.nc.ApiPaths;\n\n@RestController\npublic class ItemController extends ApiPaths {\n    @GetMapping(ROOT)\n    public String root() {\n        return "";\n    }\n\n    @GetMapping(ApiPaths.Items.ALL)\n    public String all() {\n        return "";\n    }\n}\n' > "$NC_JAVA/web/ItemController.java"
expect_nested_constants "/<ApiPaths.Items.ALL>,/<ROOT>" "without ApiPaths.java"
nested_constants v1 > "$NC_JAVA/ApiPaths.java"
expect_nested_constants "/items/v1,/root/v1" "after adding ApiPaths.java"
nested_constants v2 > "$NC_JAVA/ApiPaths.java"
expect_nested_constants "/items/v2,/root/v2" "after editing ApiPaths.java alone"
printf '// edited\n' >> "$NC_JAVA/web/ItemController.java"
expect_nested_constants "/items/v2,/root/v2" "after editing the controller alone"
rm "$NC_JAVA/ApiPaths.java"
expect_nested_constants "/<ApiPaths.Items.ALL>,/<ROOT>" "after deleting ApiPaths.java"
nested_constants v3 > "$NC_DIR/shared/ApiPaths.java"
expect_nested_constants "/items/v3,/root/v3" "after creating it again in another directory"
echo -e "${GREEN}✓ ApiPaths.Items.ALL, and ROOT inherited from ApiPaths, follow the edits, the deletion and the place of the file${NC}"

echo ""
echo "Test 42: a route and a client built from a third file through another one follow it (#286)..."
CH_DIR="$WORK_DIR/constant_chain"
CH_REPO="incremental_constant_chain_e2e_repo"
CH_JAVA="$CH_DIR/src/main/java/com/qa/ch"
mkdir -p "$CH_DIR/shared" "$CH_JAVA/web"
chain_base() {
    printf 'package com.qa.ch;\n\npublic interface Base {\n    String API = "/api/%s";\n    String HOST = "http://host-%s";\n}\n' "$1" "$1"
}
expect_chain() {
    index_repo "$CH_DIR" "$CH_REPO"
    local calls
    calls="$(repo_paths "$CH_REPO") $(neo4j_query_rows "MATCH (c:Entity {repo_name: '$CH_REPO', kind: 'http_client_call'}) RETURN c.name + ' ' + coalesce(c.signature, '')")"
    [ "$calls" = "$1" ] || fail "$2: expected [$1], got [$calls]"
}
printf 'package com.qa.ch;\n\npublic final class Paths implements Base {\n    public static final String ITEMS = Base.API + "/items";\n    public static final String URL = Base.HOST + ITEMS;\n}\n' > "$CH_JAVA/Paths.java"
printf 'package com.qa.ch.web;\n\nimport com.qa.ch.Paths;\n\n@RestController\npublic class ItemController {\n    @GetMapping(Paths.ITEMS)\n    public String items() {\n        return "";\n    }\n\n    @GetMapping(Paths.API)\n    public String root() {\n        return "";\n    }\n}\n' > "$CH_JAVA/web/ItemController.java"
printf 'package com.qa.ch.web;\n\nimport com.qa.ch.Paths;\n\npublic class ItemClient {\n    private RestTemplate rest;\n\n    public String items() {\n        return rest.getForObject(Paths.URL, String.class);\n    }\n}\n' > "$CH_JAVA/web/ItemClient.java"
expect_chain "/<Base.API>/items,/<Paths.API> GET /items " "without Base.java"
chain_base v1 > "$CH_JAVA/Base.java"
expect_chain "/api/v1,/api/v1/items GET /api/v1/items service: host-v1" "after adding Base.java"
chain_base v2 > "$CH_JAVA/Base.java"
expect_chain "/api/v2,/api/v2/items GET /api/v2/items service: host-v2" "after editing Base.java alone"
printf '// edited\n' | tee -a "$CH_JAVA/web/ItemController.java" >> "$CH_JAVA/web/ItemClient.java"
expect_chain "/api/v2,/api/v2/items GET /api/v2/items service: host-v2" "after editing the controller and the client alone"
sed -i 's|"/items"|"/things"|' "$CH_JAVA/Paths.java"
expect_chain "/api/v2,/api/v2/things GET /api/v2/things service: host-v2" "after editing Paths.java alone"
rm "$CH_JAVA/Base.java"
expect_chain "/<Base.API>/things,/<Paths.API> GET /things " "after deleting Base.java"
chain_base v3 > "$CH_DIR/shared/Base.java"
expect_chain "/api/v3,/api/v3/things GET /api/v3/things service: host-v3" "after creating it again in another directory"
echo -e "${GREEN}✓ Paths.ITEMS and Paths.URL follow the edits, the deletion and the place of Base.java${NC}"

echo ""
echo "Test 43: a route follows the constants of its own module, and those of the nearest while it has none (#287)..."
MD_DIR="$WORK_DIR/modules"
MD_REPO="incremental_modules_e2e_repo"
MD_ORDERS="$MD_DIR/shop/orders/src/main"
mkdir -p "$MD_ORDERS/java/com/qa/md/web" "$MD_ORDERS/kotlin/com/qa/md"
module_constants() { # <module> <value>
    mkdir -p "$MD_DIR/$1/src/main/java/com/qa/md" "$MD_DIR/$1/src/main/kotlin/com/qa/md"
    printf 'package com.qa.md;\n\npublic final class Api {\n    public static final String ITEMS = "/%s/items";\n}\n' "$2" > "$MD_DIR/$1/src/main/java/com/qa/md/Api.java"
    printf 'package com.qa.md\n\nconst val TOP = "/%s/top"\n' "$2" > "$MD_DIR/$1/src/main/kotlin/com/qa/md/Top.kt"
}
expect_module() {
    index_repo "$MD_DIR" "$MD_REPO"
    [ "$(repo_paths "$MD_REPO")" = "$1" ] || fail "$2: expected [$1], got [$(repo_paths "$MD_REPO")]"
}
printf 'package com.qa.md.web;\n\nimport com.qa.md.Api;\n\n@RestController\npublic class ItemController {\n    @GetMapping(Api.ITEMS)\n    public String items() {\n        return "";\n    }\n}\n' > "$MD_ORDERS/java/com/qa/md/web/ItemController.java"
printf 'package com.qa.md\n\n@RestController\nclass TopController {\n    @GetMapping(TOP)\n    fun top() = ""\n}\n' > "$MD_ORDERS/kotlin/com/qa/md/TopController.kt"
module_constants billing billing
module_constants shop/api api
expect_module "/api/items,/api/top" "while orders has no constants, which the module beside it has"
module_constants shop/orders orders
expect_module "/orders/items,/orders/top" "after adding those of orders"
module_constants billing v2
expect_module "/orders/items,/orders/top" "after editing those of billing alone"
module_constants billing v3
printf '// edited\n' | tee -a "$MD_ORDERS/java/com/qa/md/web/ItemController.java" >> "$MD_ORDERS/kotlin/com/qa/md/TopController.kt"
expect_module "/orders/items,/orders/top" "after editing those of billing and the controllers"
rm "$MD_ORDERS/java/com/qa/md/Api.java" "$MD_ORDERS/kotlin/com/qa/md/Top.kt"
expect_module "/api/items,/api/top" "after deleting those of orders"
echo -e "${GREEN}✓ Api.ITEMS and TOP are those of orders as soon as it declares them${NC}"

echo ""
echo "Test 44: calls follow the classes of their own module or project (#289)..."
MC_DIR="$WORK_DIR/module_classes"
MC_REPO="incremental_module_classes_e2e_repo"
mkdir -p "$MC_DIR/billing/src" "$MC_DIR/orders/src"
module_service() { # <module> <superclass of its Service>
    printf 'package com.qa.mc;\n\npublic class %s {\n    public void refresh() { }\n}\n' "$2" > "$MC_DIR/$1/src/$2.java"
    printf 'package com.qa.mc;\n\npublic class Service extends %s {\n    public void save() { }\n}\n' "$2" > "$MC_DIR/$1/src/Service.java"
}
# The targets of the calls of orders, as "<file>#<name>". Menu.java names
# neither Service nor what it extends.
expect_module_calls() { # <expected> <what>
    local calls
    index_repo "$MC_DIR" "$MC_REPO"
    calls="$(neo4j_query_rows "MATCH (a:Entity {repo_name: '$MC_REPO'})-[:CALLS]->(b:Entity) WHERE a.file_path STARTS WITH 'orders/' WITH a.name + ' ' + b.file_path + '#' + b.name AS x RETURN x ORDER BY x" | paste -sd, -)"
    [ "$calls" = "$1" ] || fail "$2: expected [$1], got [$calls]"
    expect_full_index_edges "$MC_DIR" "$MC_REPO" "$2"
}
module_service billing BillingBase
printf 'package com.qa.mc;\n\npublic class Page {\n    private Service service;\n\n    Service current() { return service; }\n\n    void save() { service.save(); }\n}\n' > "$MC_DIR/orders/src/Page.java"
printf 'package com.qa.mc;\n\npublic class Menu {\n    private Page page;\n\n    void reload() { page.current().refresh(); }\n}\n' > "$MC_DIR/orders/src/Menu.java"
printf 'package com.qa.mc\n\nclass Widget(private val service: Service) {\n    fun show() { service.save() }\n}\n' > "$MC_DIR/orders/src/Widget.kt"
MC_CURRENT="reload orders/src/Page.java#current"
MC_OF_BILLING="reload billing/src/BillingBase.java#refresh,$MC_CURRENT,save billing/src/Service.java#save,show billing/src/Service.java#save"
expect_module_calls "$MC_OF_BILLING" "while orders has no Service"
module_service orders OrdersBase
expect_module_calls "reload orders/src/OrdersBase.java#refresh,$MC_CURRENT,save orders/src/Service.java#save,show orders/src/Service.java#save" "after adding the Service of orders"
module_service billing BillingRoot
expect_module_calls "reload orders/src/OrdersBase.java#refresh,$MC_CURRENT,save orders/src/Service.java#save,show orders/src/Service.java#save" "after editing that of billing"
module_service orders OrdersRoot
expect_module_calls "reload orders/src/OrdersRoot.java#refresh,$MC_CURRENT,save orders/src/Service.java#save,show orders/src/Service.java#save" "after giving that of orders another superclass"
rm "$MC_DIR/orders/src/Service.java"
expect_module_calls "${MC_OF_BILLING/BillingBase/BillingRoot}" "after deleting that of orders"
# The parts of a C# class are one until a project holds some of them only.
PJ_DIR="$WORK_DIR/csharp_projects"
PJ_REPO="incremental_csharp_projects_e2e_repo"
mkdir -p "$PJ_DIR/tools"
expect_project_edges() { # <callers of Load> <files whose Cart holds Load> <what>
    local holders
    index_repo "$PJ_DIR" "$PJ_REPO"
    expect_callers "$1" Qa.Cart.Load "$PJ_REPO" "$3"
    holders="$(neo4j_query_rows "MATCH (c:Entity {repo_name: '$PJ_REPO', name: 'Cart'})-[:CONTAINS]->(:Entity {name: 'Load'}) WITH c.file_path AS x RETURN x ORDER BY x" | paste -sd, -)"
    [ "$holders" = "$2" ] || fail "$3: expected Load in the Cart of [$2], got [$holders]"
    expect_full_index_edges "$PJ_DIR" "$PJ_REPO" "$3"
}
printf '<Project Sdk="Microsoft.NET.Sdk"></Project>\n' > "$PJ_DIR/Shop.csproj"
printf 'namespace Qa;\n\npublic partial class Cart\n{\n    public void Save() { }\n}\n' > "$PJ_DIR/Cart.cs"
printf 'namespace Qa;\n\npublic partial class Cart\n{\n    public void Load() { }\n}\n' > "$PJ_DIR/tools/Cart.cs"
printf 'namespace Qa;\n\npublic class Page\n{\n    public void Open(Cart cart) { cart.Save(); cart.Load(); }\n}\n' > "$PJ_DIR/Page.cs"
expect_project_edges "Open" "Cart.cs,tools/Cart.cs" "in one project"
printf '<Project Sdk="Microsoft.NET.Sdk"></Project>\n' > "$PJ_DIR/tools/Tools.csproj"
expect_project_edges "" "tools/Cart.cs" "after adding a project around tools/Cart.cs"
rm "$PJ_DIR/tools/Tools.csproj"
expect_project_edges "Open" "Cart.cs,tools/Cart.cs" "after deleting that project"
echo -e "${GREEN}✓ Every run gives the edges of a full index as modules and projects gain and lose their classes${NC}"

echo ""
echo "Test 45: Rust callers follow the globs their names come through, at any depth (#303)..."
GLOB_DIR="$WORK_DIR/rust_globs"
GLOB_REPO="incremental_rust_globs_e2e_repo"
mkdir -p "$GLOB_DIR/src/below" "$GLOB_DIR/tool/src"
printf '[package]\nname = "qa"\nversion = "0.1.0"\n' > "$GLOB_DIR/Cargo.toml"
printf '[package]\nname = "tool"\nversion = "0.1.0"\n\n[dependencies]\nqa = { path = ".." }\n' > "$GLOB_DIR/tool/Cargo.toml"
printf 'pub mod alpha;\npub mod beta;\npub mod below;\nmod by_glob;\nmod by_name;\nmod by_type;\npub mod inner;\npub mod prelude;\npub use prelude::*;\n' > "$GLOB_DIR/src/lib.rs"
printf 'pub use crate::inner::*;\n' > "$GLOB_DIR/src/prelude.rs"
for module in alpha beta; do
    printf 'pub fn open() {}\npub struct Disk;\nimpl Disk {\n    pub fn spin(&self) {}\n}\npub trait Store {\n    fn load(&self) {}\n}\n' > "$GLOB_DIR/src/$module.rs"
done
# None of them names `inner`, nor the module the names come from.
printf 'use crate::*;\n\npub fn by_glob() {\n    open();\n}\n' > "$GLOB_DIR/src/by_glob.rs"
printf 'use crate::open as start;\n\npub fn by_name() {\n    start();\n}\n' > "$GLOB_DIR/src/by_name.rs"
printf 'use super::*;\n\npub struct Tape;\n\nimpl Store for Tape {}\n\npub fn by_type(disk: &Disk) {\n    disk.spin();\n}\n' > "$GLOB_DIR/src/by_type.rs"
printf 'use qa::prelude::*;\n\npub fn by_crate() {\n    open();\n}\n' > "$GLOB_DIR/tool/src/lib.rs"
# A private import is seen from the files below its module.
printf 'mod leaf;\nuse crate::alpha::*;\n' > "$GLOB_DIR/src/below/mod.rs"
printf 'use super::*;\n\npub fn by_parent() {\n    open();\n}\n' > "$GLOB_DIR/src/below/leaf.rs"
# The two modules bring each other in.
printf 'pub use crate::alpha::*;\npub use crate::prelude::*;\n' > "$GLOB_DIR/src/inner.rs"
index_repo "$GLOB_DIR" "$GLOB_REPO" --clean
expect_callers "by_crate,by_glob,by_name,by_parent" qa::alpha::open "$GLOB_REPO" "a full index"
expect_callers "by_type" qa::alpha::Disk::spin "$GLOB_REPO" "a full index"

printf 'pub use crate::beta::*;\npub use crate::prelude::*;\n' > "$GLOB_DIR/src/inner.rs"
index_repo "$GLOB_DIR" "$GLOB_REPO"
expect_callers "by_crate,by_glob,by_name" qa::beta::open "$GLOB_REPO" "after re-exporting another module"
expect_callers "by_type" qa::beta::Disk::spin "$GLOB_REPO" "after re-exporting another module"
expect_callers "by_parent" qa::alpha::open "$GLOB_REPO" "after re-exporting another module"
expect_full_index_edges "$GLOB_DIR" "$GLOB_REPO" "another module re-exported"
printf 'pub use crate::prelude::*;\n' > "$GLOB_DIR/src/inner.rs"
index_repo "$GLOB_DIR" "$GLOB_REPO"
expect_callers "" qa::beta::open "$GLOB_REPO" "after deleting the re-export"
expect_full_index_edges "$GLOB_DIR" "$GLOB_REPO" "a re-export deleted"
printf 'pub(crate) use crate::alpha::{open, Disk, Store};\n' > "$GLOB_DIR/src/inner.rs"
index_repo "$GLOB_DIR" "$GLOB_REPO"
expect_callers "by_crate,by_glob,by_name,by_parent" qa::alpha::open "$GLOB_REPO" "after re-exporting names"
expect_full_index_edges "$GLOB_DIR" "$GLOB_REPO" "names re-exported"
printf 'mod leaf;\nuse crate::beta::*;\n' > "$GLOB_DIR/src/below/mod.rs"
index_repo "$GLOB_DIR" "$GLOB_REPO"
expect_callers "by_parent" qa::beta::open "$GLOB_REPO" "after editing a private import"
expect_full_index_edges "$GLOB_DIR" "$GLOB_REPO" "another private import"
# The same names by another path: no other file is read again.
printf 'mod leaf;\nuse super::beta::*;\n' > "$GLOB_DIR/src/below/mod.rs"
GLOB_LOG="$(RUST_LOG=info KNOT_REPO_PATH="$GLOB_DIR" KNOT_REPO_NAME="$GLOB_REPO" "$KNOT_INDEXER_BIN" 2>&1)" \
    || fail "indexer failed on $GLOB_REPO"
! grep -q "Binding again" <<<"$GLOB_LOG" || fail "the same names by another path bind files again: $(grep "Binding again" <<<"$GLOB_LOG")"
expect_full_index_edges "$GLOB_DIR" "$GLOB_REPO" "the same names by another path"
echo -e "${GREEN}✓ Unchanged callers follow a glob, a name or a private import edited two modules away${NC}"

echo ""
echo "Test 46: Rust callers follow the traits of the type their value is named after (#308)..."
NAMED_DIR="$WORK_DIR/rust_named_values"
NAMED_REPO="incremental_rust_named_values_e2e_repo"
mkdir -p "$NAMED_DIR/src"
printf '[package]\nname = "qa"\nversion = "0.1.0"\n' > "$NAMED_DIR/Cargo.toml"
printf 'pub mod %s;\n' alias by_alias by_deref by_text by_trait deep film load ops prelude run save store tape typed > "$NAMED_DIR/src/lib.rs"
printf 'pub trait Load {\n    fn fetch(&self) {}\n}\n' > "$NAMED_DIR/src/load.rs"
printf 'pub trait Save {\n    fn fetch(&self) {}\n}\n' > "$NAMED_DIR/src/save.rs"
printf 'pub use crate::load::Load;\npub use crate::save::Save;\n' > "$NAMED_DIR/src/prelude.rs"
printf 'pub type Reel = crate::store::Disk;\n' > "$NAMED_DIR/src/alias.rs"
printf 'pub struct Tape;\n\nimpl Tape {\n    pub fn fetch(&self) {}\n}\n' > "$NAMED_DIR/src/tape.rs"
# None of them names a trait, and `typed` alone names the type.
named_caller() { # <name> <parameters> <body>
    printf 'use crate::prelude::*;\n\npub fn %s(%s) {\n    %s\n}\n' "$1" "$2" "$3" > "$NAMED_DIR/src/$1.rs"
}
named_caller run "" "let disk = crate::store::open(); disk.fetch();"
named_caller typed "disk: &crate::store::Disk" "disk.fetch();"
named_caller by_alias "" "let reel = crate::store::open(); reel.fetch();"
named_caller by_deref "" "let film = crate::store::open(); film.fetch();"
named_caller by_trait "" "let deep = crate::store::open(); deep.fetch();"
named_caller by_text "name: String" "name.fetch();"
disk_with() { printf 'pub struct Disk;\n\npub fn open() -> Disk {\n    Disk\n}\n\n%s\n' "$1" > "$NAMED_DIR/src/store.rs"; }
film_of() { printf 'pub struct Film;\n\nimpl std::ops::Deref for Film {\n    type Target = %s;\n\n    fn deref(&self) -> &Self::Target {\n        todo!()\n    }\n}\n' "$1" > "$NAMED_DIR/src/film.rs"; }
deep_of() { printf 'pub trait Deep: %s {}\n' "$1" > "$NAMED_DIR/src/deep.rs"; }
named_step() { # <callers of Load::fetch> <callers of Save::fetch> <what>
    expect_full_index_edges "$NAMED_DIR" "$NAMED_REPO" "$3"
    expect_callers "$1" qa::load::Load::fetch "$NAMED_REPO" "$3"
    expect_callers "$2" qa::save::Save::fetch "$NAMED_REPO" "$3"
}
disk_with "impl crate::load::Load for Disk {}"
film_of crate::store::Disk
deep_of crate::load::Load
printf 'impl crate::load::Load for str {}\n' > "$NAMED_DIR/src/ops.rs"
named_step "by_alias,by_deref,by_text,by_trait,run,typed" "" "a full index"
disk_with "impl crate::save::Save for Disk {}"
named_step "by_text,by_trait" "by_alias,by_deref,run,typed" "another trait for the type"
disk_with "impl crate::load::Load for Disk {}"
named_step "by_alias,by_deref,by_text,by_trait,run,typed" "" "the first trait again"
disk_with ""
named_step "by_text,by_trait" "" "no trait for the type"
printf 'impl crate::save::Save for crate::store::Disk {}\nimpl crate::save::Save for str {}\n' > "$NAMED_DIR/src/ops.rs"
named_step "by_trait" "by_alias,by_deref,by_text,run,typed" "a trait in another file than the type"
film_of crate::tape::Tape
deep_of crate::save::Save
named_step "" "by_alias,by_text,by_trait,run,typed" "another Deref target and another supertrait"
expect_callers "by_deref" qa::tape::Tape::fetch "$NAMED_REPO" "another Deref target"
printf 'impl<T> crate::load::Load for T {}\n' > "$NAMED_DIR/src/ops.rs"
named_step "by_alias,by_text,run,typed" "by_trait" "a trait for any type"
printf 'impl<T> crate::save::Save for T {}\n' > "$NAMED_DIR/src/ops.rs"
named_step "" "by_alias,by_text,by_trait,run,typed" "another trait for any type"
echo -e "${GREEN}✓ Every edit of an impl block, a Deref or a supertrait gives the callers of a full index${NC}"

echo ""
echo "Test 47: callers follow the superclass of the type their value is named after, in every language (#313)..."
VALUE_DIR="$WORK_DIR/named_values"
VALUE_TEXTS="$WORK_DIR/named_values_texts"
VALUE_REPO="incremental_named_values_e2e_repo"
mkdir -p "$VALUE_TEXTS"
# value_language <prefix of its classes> <extension> <a class with a fetch>
#   <a class, with what a superclass adds between ~> <a caller naming no class>
#   [<extension of the caller>]
value_language() {
    mkdir -p "$VALUE_DIR/$1"
    printf '%b\n' "${3//NAME/$1Load}" > "$VALUE_DIR/$1/Load.$2"
    printf '%b\n' "${3//NAME/$1Save}" > "$VALUE_DIR/$1/Save.$2"
    printf '%b\n' "$4" > "$VALUE_TEXTS/$1.$2"
    printf '%b\n' "$5" > "$VALUE_DIR/$1/App.${6:-$2}"
}
# value_classes <name> [<superclass>]: that class, in each language.
value_classes() {
    local text language
    for text in "$VALUE_TEXTS"/*; do
        language="$(basename "${text%.*}")"
        sed "$([ -n "${2:-}" ] || echo 's/~[^~]*~//g;') s/~//g; s/NAME/$language$1/g; s/SUPER/$language${2:-}/g; s/FILE/${2:-}/g" \
            "$text" > "$VALUE_DIR/$language/$1.${text##*.}"
    done
}
# expect_value_calls <class, or nothing> <what>: every language calls its
# method, after an incremental run as after a full one.
expect_value_calls() {
    local expected="" calls
    expect_full_index_edges "$VALUE_DIR" "$VALUE_REPO" "$2"
    [ -z "$1" ] || expected="$(for text in "$VALUE_TEXTS"/*; do echo "$(basename "${text%.*}") $1"; done | sort)"
    calls="$(neo4j_query_rows "MATCH (s:Entity {repo_name: '$VALUE_REPO'})-[:CALLS]->(t:Entity {name: 'fetch'})
        RETURN DISTINCT split(s.file_path, '/')[0] + ' ' + split(split(t.file_path, '/')[1], '.')[0]" | sort)"
    [ "$calls" = "$expected" ] || fail "$2: expected every language to call [$1], got:
$calls"
}
value_language Ts ts 'export class NAME { fetch() {} }' '~import { SUPER } from "./FILE";~\nexport class NAME ~extends SUPER~ { }' \
    'export function run(c: any) { const tsDisk = c.get(); tsDisk.fetch(); }'
value_language Js js 'export class NAME { fetch() {} }' '~import { SUPER } from "./FILE";~\nexport class NAME ~extends SUPER~ { }' \
    'export class App { run() { this.jsDisk.fetch(); } }'
value_language Py py 'class NAME:\n    def fetch(self): pass' '~from FILE import SUPER~\nclass NAME~(SUPER)~: pass' \
    'def run(c):\n    py_disk = c.get()\n    py_disk.fetch()'
value_language Java java 'package q; public class NAME { public void fetch() {} }' 'package q; public class NAME ~extends SUPER~ { }' \
    'package q; public class JavaApp { void run(Ctx c) { var javaDisk = c.get(); javaDisk.fetch(); } }'
value_language Kt kt 'package q\nopen class NAME { fun fetch() {} }' 'package q\nopen class NAME ~: SUPER()~' \
    'package q\nfun run(c: Ctx) { val ktDisk = c.get(); ktDisk.fetch() }'
value_language Groovy groovy 'package q\nclass NAME { void fetch() {} }' 'package q\nclass NAME ~extends SUPER~ { }' \
    'package q\nclass GroovyApp { void run(c) { def groovyDisk = c.get(); groovyDisk.fetch() } }'
value_language Cs cs 'namespace Q; public class NAME { public void fetch() {} }' 'namespace Q; public class NAME ~: SUPER~ { }' \
    'namespace Q; public class CsApp { void Run(Ctx c) { var _csDisk = c.Get(); _csDisk.fetch(); } }'
value_language Cpp h 'class NAME { public: void fetch() {} };' '~#include "FILE.h"~\nclass NAME ~: public SUPER~ { };' \
    '#include "Disk.h"\nvoid run(Ctx *c) { auto m_cpp_disk = c->get(); m_cpp_disk->fetch(); }' cpp
value_language Objc m '@interface NAME : NSObject\n- (void)fetch;\n@end\n@implementation NAME\n- (void)fetch {}\n@end' '@interface NAME ~: SUPER~\n@end' \
    '@interface ObjcApp : NSObject\n@end\n@implementation ObjcApp\n- (void)run:(id)c { id objcDisk = [c get]; [objcDisk fetch]; }\n@end'
value_classes Mid Save
value_classes Disk Load
expect_value_calls Load "a full index"
value_classes Disk Save
expect_value_calls Save "another superclass"
value_classes Disk
expect_value_calls "" "no superclass"
value_classes Disk Load
expect_value_calls Load "a superclass"
rm "$VALUE_DIR"/*/Disk.*
expect_value_calls "" "the class deleted"
value_classes Disk Mid
expect_value_calls Save "the class added"
value_classes Mid Load
expect_value_calls Load "another superclass a level up"
echo -e "${GREEN}✓ Every edit of a superclass, and of the class itself, gives the callers of a full index${NC}"

echo ""
echo "Test 48: calls follow the superclasses of whole modules, of classes without a name, of libraries and of the same name..."
THROUGH_DIR="$WORK_DIR/through"
THROUGH_LIB="$WORK_DIR/through_lib"
THROUGH_REPO="incremental_through_e2e_repo"
mkdir -p "$THROUGH_DIR/star" "$THROUGH_DIR/unnamed" "$THROUGH_DIR/shop" "$THROUGH_LIB"
for module in load save; do
    printf 'export class Base { fetch() {} }\n' > "$THROUGH_DIR/star/$module.ts"
    printf 'export class Of_%s { drain() {} }\n' "$module" > "$THROUGH_DIR/unnamed/$module.js"
    printf 'class Base:\n    def pull(self): pass\n' > "$THROUGH_DIR/shop/$module.py"
    mkdir -p "$THROUGH_DIR/vats/$module"
    printf 'package qa.%s;\npublic class Vat {\n  public void pour() {}\n}\n' "$module" > "$THROUGH_DIR/vats/$module/Vat.java"
done
printf 'import { Base } from "./kinds";\nexport class Disk extends Base {}\n' > "$THROUGH_DIR/star/disk.ts"
printf 'import { Disk } from "./disk";\nexport function star(d: Disk) { d.fetch(); }\n' > "$THROUGH_DIR/star/app.ts"
printf 'import Mid from "./mid";\nexport class Valve extends Mid { unnamed() { this.drain(); } }\n' > "$THROUGH_DIR/unnamed/valve.js"
printf 'import shop\n\nclass Crate(shop.Base):\n    pass\n' > "$THROUGH_DIR/crates.py"
printf 'from crates import Crate\n\nclass Big(Crate):\n    def package(self): self.pull()\n' > "$THROUGH_DIR/big.py"
back_pom through-lib "" > "$THROUGH_LIB/pom.xml"
back_pom through-app "<dependencies><dependency><groupId>qa.back</groupId><artifactId>through-lib</artifactId><version>1.0</version></dependency></dependencies>" > "$THROUGH_DIR/pom.xml"
printf 'package qa.back;\npublic class Tank {\n  public void flow() {}\n}\n' > "$THROUGH_LIB/Tank.java"
printf 'package qa.app;\npublic class Typed {\n  public void typed(Hose h) { h.flow(); }\n}\n' > "$THROUGH_DIR/Typed.java"
printf 'package qa.app;\npublic class Named {\n  public void named(Ctx c) { var hose = c.get(); hose.flow(); }\n}\n' > "$THROUGH_DIR/Named.java"
printf 'package qa.app;\npublic class SmallJar extends Jar {\n  public void small() { pour(); }\n}\n' > "$THROUGH_DIR/SmallJar.java"
printf 'package qa.app;\npublic class Cellar {\n  public void cellar(Ctx c) { var jar = c.get(); jar.pour(); }\n}\n' > "$THROUGH_DIR/Cellar.java"
through_modules() { # <load or save> <what the class of the library's one extends>
    printf 'export * from "./%s";\n' "$1" > "$THROUGH_DIR/star/kinds.ts"
    printf 'import { Of_%s } from "./%s";\nexport default class extends Of_%s {}\n' "$1" "$1" "$1" > "$THROUGH_DIR/unnamed/mid.js"
    printf 'from .%s import *\n' "$1" > "$THROUGH_DIR/shop/__init__.py"
    printf 'package qa.app;\nimport qa.back.Tank;\npublic class Hose %s{}\n' "$2" > "$THROUGH_DIR/Hose.java"
    printf 'package qa.app;\nimport qa.%s.Vat;\npublic class Jar extends Vat {}\n' "$1" > "$THROUGH_DIR/Jar.java"
}
# The file each of the calls goes to.
through_calls() {
    neo4j_query_rows "MATCH (s:Entity {repo_name: '$THROUGH_REPO'})-[:CALLS]->(t:Entity)
        RETURN s.name + ' ' + t.file_path AS call ORDER BY call"
}
index_repo "$THROUGH_LIB" "$THROUGH_REPO-lib" --clean
through_modules load ""
expect_full_index_edges "$THROUGH_DIR" "$THROUGH_REPO" "a full index"
[ "$(through_calls)" = "cellar vats/load/Vat.java
package shop/load.py
small vats/load/Vat.java
star star/load.ts
unnamed unnamed/load.js" ] || fail "a full index: got the calls" "$(through_calls)"
through_modules save "extends Tank "
expect_full_index_edges "$THROUGH_DIR" "$THROUGH_REPO" "other superclasses"
[ "$(through_calls)" = "cellar vats/save/Vat.java
named Tank.java
package shop/save.py
small vats/save/Vat.java
star star/save.ts
typed Tank.java
unnamed unnamed/save.js" ] || fail "other superclasses: got the calls" "$(through_calls)"
echo -e "${GREEN}✓ A superclass is followed through modules, classes without a name, libraries and its namesakes${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All incremental E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated incremental re-indexing:"
echo "  ✓ Entities of a modified file are replaced, not duplicated (graph and vectors)"
echo "  ✓ Entities removed from a modified file and deleted files disappear"
echo "  ✓ A repository wiped from the databases is indexed in full despite its state file"
echo "  ✓ A class re-indexed alone keeps its OVERRIDES edge to an unchanged interface"
echo "  ✓ A C# class re-indexed alone keeps its EXTENDS, IMPLEMENTS and OVERRIDES edges"
echo "  ✓ Endpoints built from another file's constants follow that file (#74)"
echo "  ✓ A file moved to another directory keeps its callers (#76)"
echo "  ✓ Endpoints built from a Kotlin top-level constant follow its file (#74, #79)"
echo "  ✓ Endpoints built from statically imported Java constants follow their file (#80)"
echo "  ✓ A Kotlin top-level constant declared in a file added later is picked up (#81)"
echo "  ✓ A JavaScript file re-indexed alone keeps its HTML id and CSS class edges (#88)"
echo "  ✓ A TypeScript subclass re-indexed alone keeps this.m() bound to its grandparent (#89)"
echo "  ✓ Kotlin constants of files outside their package directory resolve incrementally (#90)"
echo "  ✓ Method references and bare calls into unchanged files keep their full-index edges (#96)"
echo "  ✓ A .csproj follows the edit, addition and deletion of its Directory.Packages.props (#98)"
echo "  ✓ A Python caller re-indexed alone keeps ClassName() bound to __init__ (#103)"
echo "  ✓ A constant declared later in another directory of its package is picked up (#105)"
echo "  ✓ A C++ caller re-indexed alone keeps its calls to overloads of an unchanged header (#112)"
echo "  ✓ A Varnish built-in sub keeps one aggregator across edits and deletions (#114)"
echo "  ✓ A declaration moved out of a file that stays keeps its callers (#176)"
echo "  ✓ A file deleted then restored gets its unchanged callers back (#182)"
echo "  ✓ What is declared after its users were indexed is linked to them (#192)"
echo "  ✓ An edited signature keeps its unchanged callers, other repositories included (#193)"
echo "  ✓ Superclasses, default exports and unfinished runs are followed as in a full index"
echo "  ✓ A reference to what several files declare always goes to the same one (#195)"
echo "  ✓ The traits of a Rust type follow the impl blocks of the other files (#198)"
echo "  ✓ Calls follow a C function that becomes static, or visible again (#200)"
echo "  ✓ A VCL file added after the files including it is linked to them (#203)"
echo "  ✓ JavaScript and TypeScript imports under another name keep their targets (#204)"
echo "  ✓ Calls follow the traits, visibility and extern blocks of other Rust files (#205, #206)"
echo "  ✓ Calls follow what a Python, JavaScript or TypeScript module takes from another one"
echo "  ✓ A function declared in another one is called from there alone, in any run"
echo "  ✓ A method given to another factory of its file changes its callers (#242)"
echo "  ✓ Calls follow the types and the typedefs other files write (#235, #240)"
echo "  ✓ Calls follow what the objects and the prototypes of other files are made of (#246)"
echo "  ✓ Methods that share a name stay those of their object when it moves (#253)"
echo "  ✓ Java routes built from the constants of a Kotlin file follow it (#274)"
echo "  ✓ Routes built from a nested type or a superclass of another file follow it (#283, #284)"
echo "  ✓ Routes and clients follow the third file their constants are built from (#286)"
echo "  ✓ Routes follow the constants of their own module (#287)"
echo "  ✓ Calls and members follow the classes of their own module or project (#289)"
echo "  ✓ Rust callers follow the globs their names come through, at any depth (#303)"
echo "  ✓ Rust callers follow the traits of the type their value is named after (#308)"
echo "  ✓ Callers follow the superclass of the type their value is named after, in every language (#313)"
echo "  ✓ Calls follow the superclasses that whole modules, classes without a name and libraries give, or one of the same name"
echo ""

exit 0
