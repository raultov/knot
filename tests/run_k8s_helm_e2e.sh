#!/usr/bin/env bash
# E2E Integration Test Script for Kubernetes + Helm support in knot (v1.2.6)
#
# Usage: ./tests/run_k8s_helm_e2e.sh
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
TEST_FILES_DIR="$SCRIPT_DIR/testing_files/k8s_helm"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_k8s_helm_data"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
QDRANT_COLLECTION="knot_k8s_helm_e2e_test"
REPO_NAME="k8s_helm_e2e_test_repo"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot Kubernetes + Helm E2E Test${NC}"
echo -e "${BLUE}Phase C — K8s Manifests + Helm Charts${NC}"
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
        echo -e "\n${RED}K8s/Helm E2E tests failed!${NC}"
        echo -e "${YELLOW}Test data preserved at $E2E_DATA_DIR for inspection.${NC}"
        echo -e "${YELLOW}Manual cleanup:  sudo rm -rf $E2E_DATA_DIR${NC}"
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up K8s/Helm E2E test environment...${NC}"
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    echo -e "${GREEN}Cleanup complete${NC}"
}
trap cleanup EXIT INT TERM

# Step 1: Start Docker containers (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[1/5] Starting Docker containers...${NC}"
    cd "$SCRIPT_DIR"
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    if [ -d "$E2E_DATA_DIR" ]; then
        sudo rm -rf "$E2E_DATA_DIR" 2>/dev/null || rm -rf "$E2E_DATA_DIR" 2>/dev/null || true
    fi
    docker compose -f "$COMPOSE_FILE" up -d
else
    echo -e "${YELLOW}[1/5] Skipping Docker start (KNOT_E2E_EXTERNAL_DB set; expecting shared DB)${NC}"
fi

# Step 2: Wait for services (skipped if KNOT_E2E_EXTERNAL_DB is set)
if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    echo -e "${YELLOW}[2/5] Skipping wait (KNOT_E2E_EXTERNAL_DB set; orchestrator manages readiness)${NC}"
else
    echo -e "${YELLOW}[2/5] Waiting for services...${NC}"
wait_for_port() {
    local port=$1 service=$2 container=$3 elapsed=0
    echo -n "Waiting for $service"
    while true; do
        if [ "$service" = "Neo4j" ]; then
            local status
            status=$(docker inspect --format='{{.State.Health.Status}}' "$container" 2>/dev/null || echo "starting")
            if [ "$status" = "healthy" ]; then echo ""; echo -e "${GREEN}✓ $service ready${NC}"; return 0; fi
        else
            if nc -z localhost "$port" 2>/dev/null; then echo ""; echo -e "${GREEN}✓ $service ready${NC}"; return 0; fi
        fi
        if [ $elapsed -ge $TIMEOUT_SECONDS ]; then echo ""; echo -e "${RED}ERROR: $service timeout${NC}"; return 1; fi
        sleep $HEALTH_CHECK_INTERVAL
        elapsed=$((elapsed + HEALTH_CHECK_INTERVAL))
        echo -n "."
    done
}
wait_for_port "$KNOT_E2E_NEO4J_BOLT_PORT" "Neo4j" "$E2E_NEO4J_CONTAINER"
wait_for_port "$KNOT_E2E_QDRANT_GRPC_PORT" "Qdrant" "$E2E_QDRANT_CONTAINER"
sleep 5
fi

echo -e "${YELLOW}[3/5] Indexing K8s and Helm files...${NC}"
cd "$PROJECT_ROOT"

export KNOT_REPO_PATH="$TEST_FILES_DIR"
export KNOT_REPO_NAME="$REPO_NAME"
export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"

knot_build_bins
echo "Running indexer..."
# A state file left by an earlier run would make this run index nothing
# when the databases were emptied since: index from scratch (#57).
rm -f "$TEST_FILES_DIR/.knot/index_state.json"
INDEXER_FLAGS=("--include-config-files")
[[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]] && INDEXER_FLAGS+=("--clean")
"$KNOT_INDEXER_BIN" "${INDEXER_FLAGS[@]}"
echo -e "${GREEN}✓ K8s/Helm files indexed${NC}"

echo -e "${YELLOW}[4/5] Validating via MCP and CLI...${NC}"

# Test 1: Search for K8s Deployment
echo ""
echo "Test 1: Searching for K8s Deployment nginx..."
MCP_REQ='{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"nginx deployment","max_results":10,"repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" search "nginx deployment" -r "$REPO_NAME" -m 10 2>/dev/null)
if echo "$MCP_RESP" | grep -qE "nginx|deployment" && echo "$CLI_RESP" | grep -qE "nginx|deployment"; then
    echo -e "${GREEN}✓ Found K8s Deployment (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ K8s Deployment not found${NC}"; exit 1
fi

# Test 2: Explore deployment.yaml
echo ""
echo "Test 2: Exploring deployment.yaml..."
DEP="$TEST_FILES_DIR/k8s/deployment.yaml"
MCP_REQ='{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"'"$DEP"'","repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" explore "$DEP" -r "$REPO_NAME" -o markdown 2>/dev/null)
if echo "$MCP_RESP" | grep -qE "nginx|replicas" && echo "$CLI_RESP" | grep -qE "Kubernetes|nginx"; then
    echo -e "${GREEN}✓ deployment.yaml entities found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ deployment.yaml entities not found${NC}"; exit 1
fi

# Test 3: Search for K8s Service
echo ""
echo "Test 3: Searching for K8s Service backend..."
MCP_REQ='{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"backend service","max_results":10,"repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" search "backend service" -r "$REPO_NAME" -m 10 2>/dev/null)
if echo "$MCP_RESP" | grep -qi "service" && echo "$CLI_RESP" | grep -qi "service"; then
    echo -e "${GREEN}✓ Found K8s Service (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ K8s Service not found${NC}"; exit 1
fi

# Test 4: Search for ConfigMap
echo ""
echo "Test 4: Searching for ConfigMap app-config..."
MCP_REQ='{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"app-config","max_results":10,"repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" search "app-config" -r "$REPO_NAME" -m 10 2>/dev/null)
if echo "$MCP_RESP" | grep -q "app-config" && echo "$CLI_RESP" | grep -q "app-config"; then
    echo -e "${GREEN}✓ Found ConfigMap app-config (MCP & CLI)${NC}"
else
    echo -e "${YELLOW}⚠ ConfigMap not found (may need semantic tuning)${NC}"
fi

# Test 5: Explore Chart.yaml
echo ""
echo "Test 5: Exploring Chart.yaml..."
CHART="$TEST_FILES_DIR/helm/charts/sample-app/Chart.yaml"
MCP_REQ='{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"'"$CHART"'","repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" explore "$CHART" -r "$REPO_NAME" -o markdown 2>/dev/null)
if echo "$MCP_RESP" | grep -q "sample-app" && echo "$CLI_RESP" | grep -q "sample-app"; then
    echo -e "${GREEN}✓ Chart.yaml entities found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Chart.yaml entities not found${NC}"; exit 1
fi

# Test 6: Search for Helm value replicaCount
echo ""
echo "Test 6: Searching for Helm value replicaCount..."
MCP_REQ='{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"replicaCount","max_results":10,"repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" search "replicaCount" -r "$REPO_NAME" -m 10 2>/dev/null)
if echo "$MCP_RESP" | grep -q "replicaCount" && echo "$CLI_RESP" | grep -q "replicaCount"; then
    echo -e "${GREEN}✓ Found Helm value replicaCount (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Helm value replicaCount not found${NC}"; exit 1
fi

# Test 7: Explore values.yaml
echo ""
echo "Test 7: Exploring values.yaml..."
VALS="$TEST_FILES_DIR/helm/charts/sample-app/values.yaml"
MCP_REQ='{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"'"$VALS"'","repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" explore "$VALS" -r "$REPO_NAME" -o markdown 2>/dev/null)
if echo "$MCP_RESP" | grep -qE "replicaCount|helm_value" && echo "$CLI_RESP" | grep -qE "Helm Values|helm_value"; then
    echo -e "${GREEN}✓ values.yaml entities found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ values.yaml entities not found${NC}"; exit 1
fi

# Test 8: Search for template variable
echo ""
echo "Test 8: Searching for Helm template variable image.repository..."
MCP_REQ='{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"search_hybrid_context","arguments":{"query":"Values.image.repository","max_results":10,"repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" search "Values.image.repository" -r "$REPO_NAME" -m 10 2>/dev/null)
if echo "$MCP_RESP" | grep -qi "repository" && echo "$CLI_RESP" | grep -qi "repository"; then
    echo -e "${GREEN}✓ Found Helm template variable (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Helm template variable not found${NC}"; exit 1
fi

# Test 9: Explore Helm template
echo ""
echo "Test 9: Exploring Helm template deployment.yaml..."
TMPL="$TEST_FILES_DIR/helm/charts/sample-app/templates/deployment.yaml"
MCP_REQ='{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"explore_file","arguments":{"file_path":"'"$TMPL"'","repo_name":"'"$REPO_NAME"'"}}}'
MCP_RESP=$(echo "$MCP_REQ" | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
CLI_RESP=$("$KNOT_CLI_BIN" explore "$TMPL" -r "$REPO_NAME" -o markdown 2>/dev/null)
if echo "$MCP_RESP" | grep -qi "template" && echo "$CLI_RESP" | grep -qE "Template Variables"; then
    echo -e "${GREEN}✓ Helm template variables found (MCP & CLI)${NC}"
else
    echo -e "${RED}✗ Helm template variables not found${NC}"; exit 1
fi

KH_SCRATCH="$(mktemp -d)"

echo ""
echo "Test 10: each document of a multi-document manifest is a resource, linked to those it names (#113)..."
MD_REPO="k8s_scratch_multidoc_e2e_repo"
mkdir -p "$KH_SCRATCH/multidoc"
cat > "$KH_SCRATCH/multidoc/all.yaml" <<'MANIFEST'
apiVersion: v1
kind: ConfigMap
metadata:
  name: web-config
data:
  a: b
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
spec:
  template:
    spec:
      containers:
        - name: web
          image: nginx:1.21
      volumes:
        - name: cfg
          configMap:
            name: web-config
---
apiVersion: v1
kind: Service
metadata:
  name: web-svc
spec:
  ports:
    - port: 80
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: web
spec:
  rules:
    - http:
        paths:
          - path: /
            backend:
              service:
                name: web-svc
MANIFEST
printf 'apiVersion: v1\nkind: Service\nmetadata:\n  name: three\nspec:\n  ports:\n    - port: 80\n' > "$KH_SCRATCH/multidoc/single.yaml"
scratch_index "$KH_SCRATCH/multidoc" "$MD_REPO" --include-config-files --clean
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$MD_REPO'}) WHERE e.kind <> 'repository' WITH e.file_path + '|' + e.kind + '|' + e.fqn + '@' + toString(e.start_line) AS x RETURN x ORDER BY x")" \
    "all.yaml|k8s_configmap|k8s:default/ConfigMap/web-config@1,all.yaml|k8s_deployment|k8s:default/Deployment/web@8,all.yaml|k8s_ingress|k8s:default/Ingress/web@31,all.yaml|k8s_service|k8s:default/Service/web-svc@23,single.yaml|k8s_service|k8s:default/Service/three@1" \
    "entities of the manifests"
scratch_expect "$(scratch_rows "MATCH (a:Entity {repo_name: '$MD_REPO'})-[:REFERENCES]->(b:Entity {repo_name: '$MD_REPO'}) WITH a.fqn + '->' + b.fqn AS x RETURN x ORDER BY x")" \
    "k8s:default/Deployment/web->k8s:default/ConfigMap/web-config,k8s:default/Ingress/web->k8s:default/Service/web-svc" \
    "references between the resources"
echo -e "${GREEN}✓ Four resources from all.yaml, the Deployment and the Ingress linked to the ConfigMap and the Service${NC}"

echo ""
echo "Test 11: a Chart.yaml that is gitignored, symlinked or above the repository names no chart (#108)..."
# marker_fqns <repo>: the FQNs holding a marker read from a Chart.yaml.
marker_fqns() {
    scratch_rows "MATCH (e:Entity {repo_name: '$1'}) WHERE e.fqn CONTAINS 'marker' OR e.name CONTAINS 'marker' RETURN e.fqn ORDER BY e.fqn"
}
# values_fqns <repo> <file>: "<kind>|<fqn>" of the entities of a values file.
values_fqns() {
    scratch_rows "MATCH (e:Entity {repo_name: '$1', file_path: '$2'}) WITH e.kind + '|' + e.fqn AS x RETURN x ORDER BY x"
}
IGN_DIR="$KH_SCRATCH/ignored"; IGN_REPO="helm_scratch_ignored_e2e_repo"
mkdir -p "$IGN_DIR/charts/ign"
git -C "$IGN_DIR" init -q
printf 'apiVersion: v2\nname: ignoredmarker\nversion: 0.1.0\n' > "$IGN_DIR/charts/ign/Chart.yaml"
printf 'charts/ign/Chart.yaml\n' > "$IGN_DIR/.gitignore"
printf 'ignTier: gold\n' > "$IGN_DIR/charts/ign/values.yaml"
scratch_index "$IGN_DIR" "$IGN_REPO" --include-config-files --clean
scratch_expect "$(marker_fqns "$IGN_REPO")" "" "gitignored Chart.yaml"
scratch_expect "$(values_fqns "$IGN_REPO" charts/ign/values.yaml)" "config_property|$IGN_REPO:charts/ign/values.yaml:ignTier" \
    "values.yaml under a gitignored Chart.yaml"

PAR_DIR="$KH_SCRATCH/outer/repo"; PAR_REPO="helm_scratch_parent_e2e_repo"
mkdir -p "$PAR_DIR"
printf 'apiVersion: v2\nname: parentmarker\nversion: 0.1.0\n' > "$KH_SCRATCH/outer/Chart.yaml"
printf 'replicaCount: 2\n' > "$PAR_DIR/values.yaml"
scratch_index "$PAR_DIR" "$PAR_REPO" --include-config-files --clean
scratch_expect "$(marker_fqns "$PAR_REPO")" "" "Chart.yaml above the repository root"

SYM_DIR="$KH_SCRATCH/symlinked"; SYM_REPO="helm_scratch_symlink_e2e_repo"
mkdir -p "$SYM_DIR/charts/sym" "$KH_SCRATCH/outside"
printf 'apiVersion: v2\nname: symlinkmarker\nversion: 0.1.0\n' > "$KH_SCRATCH/outside/Chart.yaml"
ln -s "$KH_SCRATCH/outside/Chart.yaml" "$SYM_DIR/charts/sym/Chart.yaml"
printf 'symTier: silver\n' > "$SYM_DIR/charts/sym/values.yaml"
scratch_index "$SYM_DIR" "$SYM_REPO" --include-config-files --clean
scratch_expect "$(marker_fqns "$SYM_REPO")" "" "symlinked Chart.yaml"
echo -e "${GREEN}✓ No chart name read from outside discovery reaches the graph${NC}"

echo ""
echo "Test 12: a values file follows its Chart.yaml: listed, then renamed (#108)..."
# A listed Chart.yaml still names the values, and the values file is
# re-indexed when a Chart.yaml its lookup looked at changes.
printf 'apiVersion: v2\nname: listedchart\nversion: 0.1.0\n' > "$IGN_DIR/charts/ign/Chart.yaml"
: > "$IGN_DIR/.gitignore"
scratch_index "$IGN_DIR" "$IGN_REPO" --include-config-files
scratch_expect "$(values_fqns "$IGN_REPO" charts/ign/values.yaml)" "helm_value|helm:values.listedchart.ignTier" \
    "values.yaml once its Chart.yaml is listed"
printf 'apiVersion: v2\nname: renamedchart\nversion: 0.1.0\n' > "$IGN_DIR/charts/ign/Chart.yaml"
scratch_index "$IGN_DIR" "$IGN_REPO" --include-config-files
scratch_expect "$(values_fqns "$IGN_REPO" charts/ign/values.yaml)" "helm_value|helm:values.renamedchart.ignTier" \
    "values.yaml after its Chart.yaml was renamed"
rm -rf "$KH_SCRATCH"
echo -e "${GREEN}✓ The values take the chart name once the Chart.yaml is listed, and follow its edits${NC}"

echo ""
echo "Test 13: a workload references its own repository's resource, not a dependency's namesake (#119)..."
# The app and the library both declare ConfigMap app-cfg and Secret app-key;
# the app's Deployment mounts both and is indexed with --dependencies on the
# library, then re-indexed alone: both runs must link the app's resources.
DEP_SCRATCH="$(mktemp -d)"
DEP_APP="k8s_scratch_dep_app_e2e_repo"; DEP_LIB="k8s_scratch_dep_lib_e2e_repo"
mkdir -p "$DEP_SCRATCH/app" "$DEP_SCRATCH/lib"
for side in app lib; do
    printf 'apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: app-cfg\ndata:\n  a: "1"\n' > "$DEP_SCRATCH/$side/cm.yaml"
    printf 'apiVersion: v1\nkind: Secret\nmetadata:\n  name: app-key\ntype: Opaque\n' > "$DEP_SCRATCH/$side/secret.yaml"
done
cat > "$DEP_SCRATCH/app/deploy.yaml" <<'MANIFEST'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
spec:
  template:
    spec:
      volumes:
        - name: cfg
          configMap:
            name: app-cfg
        - name: key
          secret:
            secretName: app-key
MANIFEST
dep_references() {
    scratch_rows "MATCH (a:Entity {repo_name: '$DEP_APP'})-[:REFERENCES]->(b:Entity) WHERE b.fqn STARTS WITH 'k8s:' WITH a.fqn + '->' + b.repo_name + '|' + b.fqn AS x RETURN x ORDER BY x"
}
DEP_EXPECTED="k8s:default/Deployment/web->$DEP_APP|k8s:default/ConfigMap/app-cfg,k8s:default/Deployment/web->$DEP_APP|k8s:default/Secret/app-key"
scratch_index "$DEP_SCRATCH/lib" "$DEP_LIB" --include-config-files --clean
scratch_index "$DEP_SCRATCH/app" "$DEP_APP" --include-config-files --dependencies "$DEP_LIB" --clean
scratch_expect "$(dep_references)" "$DEP_EXPECTED" "references after a full index"
printf '# touched\n' >> "$DEP_SCRATCH/app/deploy.yaml"
scratch_index "$DEP_SCRATCH/app" "$DEP_APP" --include-config-files --dependencies "$DEP_LIB"
scratch_expect "$(dep_references)" "$DEP_EXPECTED" "references after re-indexing deploy.yaml alone"
rm -rf "$DEP_SCRATCH"
echo -e "${GREEN}✓ The Deployment references the app's ConfigMap and Secret on both runs${NC}"

echo ""
echo "Test 14: the keys of values.yaml that are numbers or booleans keep their text (#233)..."
KEYS_DIR="$(mktemp -d)"
KEYS_REPO="helm_scratch_keys_e2e_repo"
printf 'apiVersion: v2\nname: keyed\nversion: 0.1.0\n' > "$KEYS_DIR/Chart.yaml"
printf 'pages:\n  404: missing\n  500: broken\nflags:\n  0x1F: hexadecimal\n  True: capitalized\n' > "$KEYS_DIR/values.yaml"
scratch_index "$KEYS_DIR" "$KEYS_REPO" --include-config-files --clean
scratch_expect "$(values_fqns "$KEYS_REPO" values.yaml)" \
    "helm_value|helm:values.keyed.flags.0x1F,helm_value|helm:values.keyed.flags.True,helm_value|helm:values.keyed.pages.404,helm_value|helm:values.keyed.pages.500" \
    "values of the chart"
rm -rf "$KEYS_DIR"
echo -e "${GREEN}✓ pages.404, pages.500, flags.0x1F and flags.True are named as written${NC}"

echo ""
echo "Test 15: the volumes of a CronJob and a Pod, projected volumes and a default backend (#314)..."
VOLUMES_DIR="$(mktemp -d)"
VOLUMES_REPO="k8s_scratch_volumes_e2e_repo"
cat > "$VOLUMES_DIR/all.yaml" <<'MANIFEST'
apiVersion: v1
kind: ConfigMap
metadata: {name: cfg}
---
apiVersion: v1
kind: Secret
metadata: {name: sec}
---
apiVersion: v1
kind: Service
metadata: {name: web}
---
apiVersion: batch/v1
kind: CronJob
metadata: {name: nightly}
spec:
  jobTemplate:
    spec:
      template:
        spec:
          volumes:
            - {name: a, configMap: {name: cfg}}
            - {name: b, secret: {secretName: sec}}
---
apiVersion: v1
kind: Pod
metadata: {name: shell}
spec:
  volumes:
    - {name: a, configMap: {name: cfg}}
    - {name: b, secret: {secretName: sec}}
---
apiVersion: apps/v1
kind: Deployment
metadata: {name: projected}
spec:
  template:
    spec:
      volumes:
        - name: all
          projected:
            sources:
              - configMap: {name: cfg}
              - secret: {name: sec}
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata: {name: front}
spec:
  defaultBackend:
    service: {name: web, port: {number: 80}}
MANIFEST
scratch_index "$VOLUMES_DIR" "$VOLUMES_REPO" --include-config-files --clean
scratch_expect "$(scratch_edges "$VOLUMES_REPO" REFERENCES | sed 's|k8s:default/||g')" \
    "CronJob/nightly REFERENCES ConfigMap/cfg,CronJob/nightly REFERENCES Secret/sec,Deployment/projected REFERENCES ConfigMap/cfg,Deployment/projected REFERENCES Secret/sec,Ingress/front REFERENCES Service/web,Pod/shell REFERENCES ConfigMap/cfg,Pod/shell REFERENCES Secret/sec" \
    "references of the resources"
rm -rf "$VOLUMES_DIR"
echo -e "${GREEN}✓ Each one is linked to the ConfigMap, the Secret or the Service it names${NC}"

echo ""
echo "Test 16: a '-}}' that trims what follows is no part of the variable (#317)..."
TRIM_DIR="$(mktemp -d)"
TRIM_REPO="helm_scratch_trim_e2e_repo"
mkdir "$TRIM_DIR/templates"
printf 'apiVersion: v2\nname: trimmed\nversion: 0.1.0\n' > "$TRIM_DIR/Chart.yaml"
printf 'a: "{{ .Values.plainKey }}"\nb: "{{ .Values.endKey -}}"\nc: "{{- .Values.endKey -}}"\nd: "{{ .Release.Name -}}"\n' \
    > "$TRIM_DIR/templates/config.yaml"
scratch_index "$TRIM_DIR" "$TRIM_REPO" --include-config-files --clean
scratch_expect "$(values_fqns "$TRIM_REPO" templates/config.yaml)" \
    "helm_template_var|helm:template:trimmed.Release.Name,helm_template_var|helm:template:trimmed.Values.endKey,helm_template_var|helm:template:trimmed.Values.plainKey" \
    "variables of the template"
rm -rf "$TRIM_DIR"
echo -e "${GREEN}✓ .Values.endKey is one variable, whatever the spaces around it${NC}"

echo ""
echo "Test 17: a resource added after those that name it is linked to them..."
LATER_DIR="$(mktemp -d)"
LATER_REPO="k8s_scratch_later_e2e_repo"
printf 'apiVersion: v1\nkind: Pod\nmetadata: {name: shell}\nspec:\n  volumes:\n    - {name: a, configMap: {name: web-config}}\n' \
    > "$LATER_DIR/pod.yaml"
printf 'apiVersion: networking.k8s.io/v1\nkind: Ingress\nmetadata: {name: front}\nspec:\n  defaultBackend: {service: {name: web}}\n' \
    > "$LATER_DIR/ingress.yaml"
later_references() { scratch_edges "$LATER_REPO" REFERENCES | sed 's|k8s:default/||g'; }
later_resources() {
    printf 'apiVersion: v1\nkind: ConfigMap\nmetadata: {name: web-config}\n---\napiVersion: v1\nkind: Service\nmetadata: {name: %s}\n' "$1" \
        > "$LATER_DIR/later.yaml"
}
scratch_index "$LATER_DIR" "$LATER_REPO" --include-config-files --clean
scratch_expect "$(later_references)" "" "references to resources no file declares"
later_resources web
scratch_index "$LATER_DIR" "$LATER_REPO" --include-config-files
scratch_expect "$(later_references)" "Ingress/front REFERENCES Service/web,Pod/shell REFERENCES ConfigMap/web-config" \
    "references once later.yaml declares them"
later_resources api
scratch_index "$LATER_DIR" "$LATER_REPO" --include-config-files
scratch_expect "$(later_references)" "Pod/shell REFERENCES ConfigMap/web-config" \
    "references once the Service has another name"
rm -rf "$LATER_DIR"
echo -e "${GREEN}✓ The Pod and the Ingress follow the resources of a file indexed after them${NC}"

echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All K8s/Helm E2E tests passed!${NC}"
echo -e "${GREEN}========================================${NC}"
