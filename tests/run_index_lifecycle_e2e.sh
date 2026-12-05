#!/usr/bin/env bash
# E2E Integration Test Script for what an indexer run reads and leaves behind
#
# Each test indexes its own temporary repository under its own name:
# 1. A symlink to a file outside the repository is not indexed (issue #58)
# 2. A --clean run failing after its wipe leaves no state for the next run
#    to trust: that run indexes every file again (issue #59)
# 3. --include-config-files never indexes knot's own .knot/ directory, so an
#    unchanged repository stays up to date (issue #60)
# 4. Deleting files, the last one included, removes their entities; the
#    classification is logged once, with the right counts (issue #62)
# 5. Two repository names indexed from one directory each receive the edits
#    indexed under the other (issue #64)
# 6. `knot files --path` with many `**` against a deep path answers at once
#    (issue #63)
#
# Usage: ./tests/run_index_lifecycle_e2e.sh
# Requirements: docker, docker-compose, curl, jq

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
source "$SCRIPT_DIR/lib/neo4j_query.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_lifecycle_data"
WORK_ROOT="$(mktemp -d)"

NEO4J_URI="bolt://localhost:17687"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="http://localhost:16334"
QDRANT_COLLECTION="knot_lifecycle_e2e_test"

TIMEOUT_SECONDS=60
HEALTH_CHECK_INTERVAL=2

export KNOT_NEO4J_URI="$NEO4J_URI"
export KNOT_NEO4J_USER="$NEO4J_USER"
export KNOT_NEO4J_PASSWORD="$NEO4J_PASSWORD"
export KNOT_QDRANT_URL="$QDRANT_URL"
export KNOT_QDRANT_COLLECTION="$QDRANT_COLLECTION"
export KNOT_FASTEMBED_CACHE_DIR="${KNOT_FASTEMBED_CACHE_DIR:-$HOME/.cache/knot/fastembed_cache}"

echo -e "${BLUE}========================================${NC}"
echo -e "${BLUE}knot index lifecycle E2E Test (#58-#64)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

cleanup() {
    local exit_code=$?
    rm -rf "$WORK_ROOT"

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Index lifecycle E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  cd $SCRIPT_DIR && docker compose -f docker-compose.e2e.yml down -v"
        echo "  sudo rm -rf $E2E_DATA_DIR"
        return 0
    fi

    if [[ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        return 0
    fi

    echo -e "\n${YELLOW}Cleaning up index lifecycle E2E test environment...${NC}"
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

    wait_for_port 17687 "Neo4j" "knot_neo4j_e2e"
    wait_for_port 16334 "Qdrant" "knot_qdrant_e2e"
    sleep 5
fi

cd "$PROJECT_ROOT"
knot_build_bins

fail() {
    echo -e "${RED}✗ $1${NC}"
    shift
    for detail in "$@"; do echo "$detail"; done
    exit 1
}

# A fresh empty directory under WORK_ROOT.
new_dir() {
    mktemp -d "$WORK_ROOT/repo.XXXXXX"
}

# index <repo dir> <repo name> [indexer args...]: indexes and keeps the log
# in $INDEX_LOG; returns the indexer's exit code.
INDEX_LOG="$WORK_ROOT/index.log"
index() {
    local dir=$1 name=$2
    shift 2
    RUST_LOG=info KNOT_REPO_PATH="$dir" KNOT_REPO_NAME="$name" "$KNOT_INDEXER_BIN" "$@" > "$INDEX_LOG" 2>&1
}

# Number of entities of repository $1, optionally restricted by the Cypher
# condition $2 on `e`.
entity_count() {
    neo4j_query_value "MATCH (e:Entity {repo_name: '$1'}) WHERE ${2:-true} RETURN count(e)"
}

# The repository's indexed files, comma-separated.
indexed_files() {
    "$KNOT_CLI_BIN" files -r "$1" "${@:2}" -o json 2>/dev/null | jq -r '[.files[]?.file_path] | sort | join(",")'
}

# Runs "$@" and returns 124 when it takes more than $1 seconds.
within_seconds() {
    local limit=$1
    shift
    "$@" &
    local pid=$! ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        if [ "$ticks" -ge $((limit * 10)) ]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
            return 124
        fi
        sleep 0.1
        ticks=$((ticks + 1))
    done
    wait "$pid"
}

echo -e "${YELLOW}[3/4] Running the index lifecycle tests...${NC}"

echo ""
echo "Test 1: a symlink to a file outside the repository is not indexed (#58)..."
REPO_NAME="lifecycle_symlink_e2e"
OUTSIDE=$(new_dir)
REPO=$(new_dir)
printf 'def leaked_outside_function():\n    return "OUTSIDE_MARKER"\n' > "$OUTSIDE/secret.py"
printf 'def inside_function():\n    return 0\n' > "$REPO/main.py"
ln -s "$OUTSIDE/secret.py" "$REPO/linked.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
FILES=$(indexed_files "$REPO_NAME")
[ "$FILES" = "main.py" ] || fail "files: expected [main.py] only, got [$FILES]"
LEAKED=$(entity_count "$REPO_NAME" "e.name = 'leaked_outside_function'")
[ "$LEAKED" = "0" ] || fail "graph: the outside file's leaked_outside_function was indexed ($LEAKED entities)"
echo -e "${GREEN}✓ Only main.py is indexed; the symlinked outside file is not${NC}"

echo ""
echo "Test 2: a --clean run failing after its wipe leaves the next run indexing every file (#59)..."
REPO_NAME="lifecycle_clean_fail_e2e"
REPO=$(new_dir)
printf 'def alpha_value(x):\n    return x + 1\n' > "$REPO/a.py"
index "$REPO" "$REPO_NAME" --clean || fail "first indexer run failed" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME")" -ge 1 ] || fail "the first run indexed nothing"
NOT_A_DIR="$WORK_ROOT/not-a-dir"
touch "$NOT_A_DIR"
if KNOT_FASTEMBED_CACHE_DIR="$NOT_A_DIR" index "$REPO" "$REPO_NAME" --clean; then
    fail "the --clean run with an unusable model cache was expected to fail" "$(cat "$INDEX_LOG")"
fi
[ "$(entity_count "$REPO_NAME")" = "0" ] || fail "the failed --clean run was expected to fail after its wipe"
index "$REPO" "$REPO_NAME" || fail "the incremental run failed" "$(cat "$INDEX_LOG")"
! grep -q "No files changed" "$INDEX_LOG" || fail "the run after the failed --clean trusted the old state" "$(cat "$INDEX_LOG")"
AFTER=$(entity_count "$REPO_NAME" "e.name = 'alpha_value'")
[ "$AFTER" = "1" ] || fail "alpha_value expected once after the recovery run, got $AFTER"
echo -e "${GREEN}✓ The run after a failed --clean indexes every file again${NC}"

echo ""
echo "Test 3: --include-config-files never indexes knot's own .knot/ directory (#60)..."
REPO_NAME="lifecycle_state_self_e2e"
REPO=$(new_dir)
printf 'def load_settings():\n    return 1\n' > "$REPO/app.py"
printf '{"name": "settings"}\n' > "$REPO/settings.json"
for run in 1 2 3; do
    index "$REPO" "$REPO_NAME" --include-config-files || fail "indexer run $run failed" "$(cat "$INDEX_LOG")"
    if [ "$run" -gt 1 ]; then
        grep -q "No files changed" "$INDEX_LOG" \
            || fail "run $run: an unchanged repository was re-indexed" "$(grep 'File classification' "$INDEX_LOG")"
    fi
done
FILES=$(indexed_files "$REPO_NAME")
[ "$FILES" = "app.py,settings.json" ] || fail "files: expected [app.py,settings.json], got [$FILES]"
STATE_ENTITIES=$(entity_count "$REPO_NAME" "e.file_path STARTS WITH '.knot/'")
[ "$STATE_ENTITIES" = "0" ] || fail "graph: $STATE_ENTITIES entities from .knot/"
echo -e "${GREEN}✓ .knot/ is not indexed and the second and third runs find nothing to do${NC}"

echo ""
echo "Test 4: deleting files, the last one included, removes their entities (#62)..."
REPO_NAME="lifecycle_last_file_e2e"
REPO=$(new_dir)
printf 'def alpha_rate(x):\n    return x * 2\n' > "$REPO/a.py"
printf 'def beta_rate(x):\n    return x * 3\n' > "$REPO/b.py"
printf 'def gamma_rate(x):\n    return x * 4\n' > "$REPO/c.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
rm "$REPO/b.py" "$REPO/c.py"
index "$REPO" "$REPO_NAME" || fail "indexer failed after deleting two files" "$(cat "$INDEX_LOG")"
CLASSIFICATION=$(grep -o 'File classification:.*' "$INDEX_LOG" || true)
[ "$CLASSIFICATION" = "File classification: 1 unchanged, 0 modified, 0 added, 2 deleted" ] \
    || fail "expected one classification line [1 unchanged, 0 modified, 0 added, 2 deleted], got:" "$CLASSIFICATION"
[ "$(entity_count "$REPO_NAME" "e.name IN ['beta_rate', 'gamma_rate']")" = "0" ] \
    || fail "the entities of the two deleted files are still indexed"
rm "$REPO/a.py"
index "$REPO" "$REPO_NAME" || fail "indexer failed after deleting the last file" "$(cat "$INDEX_LOG")"
LEFT=$(entity_count "$REPO_NAME")
[ "$LEFT" = "0" ] || fail "the last file's entities are still indexed ($LEFT)" "$(cat "$INDEX_LOG")"
EXPLORE=$("$KNOT_CLI_BIN" explore a.py -r "$REPO_NAME" -o json 2>/dev/null || true)
! echo "$EXPLORE" | grep -q alpha_rate || fail "explore still returns alpha_rate" "$EXPLORE"
echo -e "${GREEN}✓ Deleted files leave the index, the last one too; one classification line${NC}"

echo ""
echo "Test 5: two repository names on one directory each receive the other's indexed edits (#64)..."
NAME_A="lifecycle_two_names_a_e2e"
NAME_B="lifecycle_two_names_b_e2e"
REPO=$(new_dir)
printf 'def base_fn():\n    return 1\n' > "$REPO/a.py"
index "$REPO" "$NAME_A" --clean || fail "indexing A failed" "$(cat "$INDEX_LOG")"
index "$REPO" "$NAME_B" --clean || fail "indexing B failed" "$(cat "$INDEX_LOG")"
printf '\ndef sentinel_fn():\n    return 7\n' >> "$REPO/a.py"
index "$REPO" "$NAME_B" || fail "re-indexing B failed" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$NAME_B" "e.name = 'sentinel_fn'")" = "1" ] || fail "B did not index the edit"
index "$REPO" "$NAME_A" || fail "re-indexing A failed" "$(cat "$INDEX_LOG")"
SENTINEL_A=$(entity_count "$NAME_A" "e.name = 'sentinel_fn'")
[ "$SENTINEL_A" = "1" ] || fail "A expected sentinel_fn once after its run, got $SENTINEL_A" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$NAME_A" "e.name = 'base_fn'")" = "1" ] || fail "A expected base_fn once"
echo -e "${GREEN}✓ A indexes the edit B indexed first; each name keeps one copy${NC}"

echo ""
echo "Test 6: a --path glob with many ** against a deep path answers at once (#63)..."
REPO_NAME="lifecycle_deep_glob_e2e"
REPO=$(new_dir)
DEEP_DIR="$REPO/$(printf 'd/%.0s' $(seq 1 30))"
mkdir -p "$DEEP_DIR"
printf 'def deep_value():\n    return 42\n' > "$DEEP_DIR/deep.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
DEEP_FILE="$(printf 'd/%.0s' $(seq 1 30))deep.py"
FOUND=$(within_seconds 30 indexed_files "$REPO_NAME" --path '**/deep.py') || fail "the baseline glob did not answer within 30 s"
[ "$FOUND" = "$DEEP_FILE" ] || fail "**/deep.py expected [$DEEP_FILE], got [$FOUND]"
MANY="$(printf '**/%.0s' $(seq 1 12))nomatch.py"
NONE=$(within_seconds 30 indexed_files "$REPO_NAME" --path "$MANY") \
    || fail "a glob with 12 ** did not answer within 30 s"
[ -z "$NONE" ] || fail "the 12-** glob matched [$NONE]"
echo -e "${GREEN}✓ 12 ** against a 30-deep path answers at once, with no match${NC}"

echo -e "${YELLOW}[4/4] Done${NC}"
echo ""
echo -e "${GREEN}========================================${NC}"
echo -e "${GREEN}All index lifecycle E2E tests passed! ✓${NC}"
echo -e "${GREEN}========================================${NC}"
echo ""
echo "Validated:"
echo "  ✓ Symlinks to files outside the repository are not indexed (#58)"
echo "  ✓ A failed --clean run leaves no state to trust (#59)"
echo "  ✓ knot's own .knot/ directory is never indexed (#60)"
echo "  ✓ Deleting the last file removes its entities (#62)"
echo "  ✓ Two names on one directory each see the other's edits (#64)"
echo "  ✓ Many ** in a --path glob answer at once (#63)"
echo ""

exit 0
