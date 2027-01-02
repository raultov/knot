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
# 7. A file deleted or edited while the run embeds neither fails the run nor
#    hides the change from the next one (issue #66)
# 8. An unreadable state file leads to a full index with a warning (issue #70)
# 9. --watch follows a directory moved out of the repository or renamed
#    inside it (issue #69)
# 10. explore/files resolve an absolute path under a symlinked KNOT_REPO_PATH
#     from an ancestor directory, and a filename with an apostrophe gets its
#     "did you mean" candidate (issue #71); with KNOT_REPO_PATH unset, an
#     absolute glob under the CWD and the absolute path of a file deleted
#     since it was indexed resolve against the CWD (issue #128), and the root
#     itself, `.` or absolute, restricts neither files nor search (issue
#     #255); with KNOT_REPO_PATH set, the CWD is no root (issue #266)
# 11. An unreadable source file is skipped with a warning: the incremental
#     run indexes the other changes and exits 0 (issue #73), and the next
#     run, with nothing else changed, has nothing to do (issue #82)
# 12. --watch indexes a file saved during its initial run (issue #77)
# 13. Nothing from a gitignored file reaches the index: neither a route
#     constant (Java layout path, Kotlin package directory) nor application
#     configuration (issue #85)
# 14. Nothing read through a symlink reaches the index: neither a linked
#     constants file nor a linked Kotlin package directory (issue #86)
# 15. A Rust crate with two directory links to itself is indexed in
#     seconds (issue #87)
# 19. --clean on a repository with no supported file left deletes its
#     entities (issue #117)
# 20. A --repo-path that does not exist or is not a directory stops the run
#     with an error naming it, the index left as it was (issue #121)
# 21. knot and knot-mcp report a configuration error as "Error: ..." with
#     exit code 1, not a panic (issue #120)
# 23. A ':' in a repository name or a file path never gives two
#     repositories the same entities: indexing or cleaning one leaves the
#     other's in Neo4j and Qdrant (issue #133)
# 24. A batch size or an ingestion concurrency of 0 stops the run at
#     startup, naming the option, with the index left as it was (issue #134)
# 25. A run with no file changed records the model marker of a legacy
#     index, and leaves the marker of another model as it is (issue #137)
# 27. A tree without a .git directory follows its own .gitignore files, and
#     none from above it (issue #188)
# 39. In a git work tree, no ignore file above its root counts, be it a
#     .gitignore or an .ignore; those from the root down do, for a directory
#     inside it too (issue #295)
# 28. --watch keeps every readable directory watched when one cannot be read
#     (issue #189)
# 29. KNOT_FASTEMBED_CACHE_DIR=~/… names a directory below the home directory
#     (issue #191)
# 31. The files a failed run was indexing are indexed by the next one, even
#     reverted or restored to what the state file knew (issue #210)
# 32. A repository whose last file is gone is emptied by a run into other
#     databases (issue #214)
# 33. Only `knot search` needs the embedding model and Qdrant (issue #215)
# 34. Several first runs share a new Qdrant collection (issue #241)
# 35. The runs of a directory wait for one another, and go by the state the
#     last one left: one stopped after its wipe loses nothing (issue #290)
# 36. A name longer than the indexes of Neo4j hold is shortened, with a
#     warning naming its file, and the run indexes the rest (issue #291). It
#     is still one name for what refers to it (issue #305)
# 37. The BGE runbook works with the .env.example that the README installs
#     (issue #292)
# 38. RUST_LOG is read from the .env file too (issue #293)
# 40. A model download that is cut off goes on where it stopped, in the same
#     run, and on Linux one from a server with a certificate of a private CA
#     works with KNOT_CUSTOM_CA_CERTS, cut off too (issue #319)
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
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
E2E_DATA_DIR="$SCRIPT_DIR/.e2e_lifecycle_data"
WORK_ROOT="$(mktemp -d)"

NEO4J_URI="$E2E_NEO4J_URI"
NEO4J_USER="neo4j"
NEO4J_PASSWORD="e2e_test_password"
QDRANT_URL="$E2E_QDRANT_URL"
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
echo -e "${BLUE}knot index lifecycle E2E Test (#58-#71)${NC}"
echo -e "${BLUE}========================================${NC}"
echo ""

WATCH_PID=""
# The runs of Test 35, one of which it pauses.
FIRST_PID=""
SECOND_PID=""
# The server of Test 40.
HUB_PID=""

cleanup() {
    local exit_code=$?
    if [ -n "$WATCH_PID" ]; then
        kill "$WATCH_PID" 2>/dev/null || true
        wait "$WATCH_PID" 2>/dev/null || true
    fi
    for pid in $FIRST_PID $SECOND_PID $HUB_PID; do
        kill -KILL "$pid" 2>/dev/null || true
    done
    chmod -R u+rwx "$WORK_ROOT" 2>/dev/null || true
    rm -rf "$WORK_ROOT"

    if [ $exit_code -ne 0 ]; then
        echo -e "\n${RED}Index lifecycle E2E tests failed!${NC}"
        echo -e "${YELLOW}To clean up manually:${NC}"
        echo "  $SCRIPT_DIR/e2e_db.sh down"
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

    wait_for_port "$KNOT_E2E_NEO4J_BOLT_PORT" "Neo4j" "$E2E_NEO4J_CONTAINER"
    wait_for_port "$KNOT_E2E_QDRANT_GRPC_PORT" "Qdrant" "$E2E_QDRANT_CONTAINER"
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
            # A shell function runs in a subshell: its indexer is a child.
            pkill -P "$pid" 2>/dev/null || true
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

# many_files <dir>: 600 small Python files, so a run spends several seconds
# embedding after it has parsed everything.
many_files() {
    mkdir -p "$1/gen"
    local i
    for i in $(seq 1 600); do
        printf 'def gen_a_%d(x):\n    return x + %d\n\n\ndef gen_b_%d(x):\n    return x * %d\n' "$i" "$i" "$i" "$i" > "$1/gen/m_$i.py"
    done
}

# index_and_meanwhile <dir> <name> <command...>: indexes with --clean, runs
# the command once the run has parsed every file and started ingesting, and
# returns the indexer's exit code (2 when the run ended before that point).
index_and_meanwhile() {
    local dir=$1 name=$2
    shift 2
    # On a busy machine the loop may look before the run has emptied the log,
    # which would then tell of the run before.
    : > "$INDEX_LOG"
    RUST_LOG=info KNOT_BATCH_SIZE=32 KNOT_REPO_PATH="$dir" KNOT_REPO_NAME="$name" \
        "$KNOT_INDEXER_BIN" --clean > "$INDEX_LOG" 2>&1 &
    local pid=$! acted=0
    while kill -0 "$pid" 2>/dev/null; do
        if grep -q "Updating index state" "$INDEX_LOG"; then
            break
        fi
        if grep -q "Ingesting batch #1 " "$INDEX_LOG"; then
            "$@"
            acted=1
            break
        fi
        sleep 0.05
    done
    local rc=0
    wait "$pid" || rc=$?
    if [ "$acted" = "0" ]; then
        echo "the run reached its state update before the change could be made"
        return 2
    fi
    return "$rc"
}

echo ""
echo "Test 7: a file deleted or edited while the run embeds is handled on the next run (#66)..."
REPO_NAME="lifecycle_mid_run_e2e"
REPO=$(new_dir)
many_files "$REPO"
printf 'def doomed_fn():\n    return 3\n' > "$REPO/doomed.py"
printf 'def edited_fn():\n    return 4\n' > "$REPO/edited.py"
RC=0
index_and_meanwhile "$REPO" "$REPO_NAME" rm "$REPO/doomed.py" || RC=$?
[ "$RC" = "0" ] || fail "the run during which doomed.py was deleted exited $RC" "$(grep -E 'Error|Caused|ERROR' "$INDEX_LOG")"
index "$REPO" "$REPO_NAME" || fail "the next incremental run failed" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME" "e.name = 'doomed_fn'")" = "0" ] \
    || fail "the next run left the deleted doomed.py's entities" "$(grep 'File classification' "$INDEX_LOG")"
add_late_fn() { printf '\ndef late_fn():\n    return 5\n' >> "$REPO/edited.py"; }
RC=0
index_and_meanwhile "$REPO" "$REPO_NAME" add_late_fn || RC=$?
[ "$RC" = "0" ] || fail "the run during which edited.py was edited exited $RC" "$(grep -E 'Error|Caused|ERROR' "$INDEX_LOG")"
index "$REPO" "$REPO_NAME" || fail "the incremental run after the edit failed" "$(cat "$INDEX_LOG")"
LATE=$(entity_count "$REPO_NAME" "e.name = 'late_fn'")
[ "$LATE" = "1" ] || fail "late_fn, added while the run embedded, expected once after the next run, got $LATE" \
    "$(grep 'File classification' "$INDEX_LOG")"
echo -e "${GREEN}✓ The run exits 0; the next run removes the deleted file and indexes the edit${NC}"

echo ""
echo "Test 8: an unreadable state file leads to a full index, not an error (#70)..."
REPO_NAME="lifecycle_corrupt_state_e2e"
REPO=$(new_dir)
printf 'def state_base():\n    return 1\n' > "$REPO/a.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
STATE="$REPO/.knot/index_state.json"
head -c 20 "$STATE" > "$WORK_ROOT/truncated" && mv "$WORK_ROOT/truncated" "$STATE"
index "$REPO" "$REPO_NAME" || fail "the run with a truncated state file failed" "$(cat "$INDEX_LOG")"
grep -q "index_state.json" "$INDEX_LOG" || fail "the run did not report the unreadable state file" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME" "e.name = 'state_base'")" = "1" ] || fail "state_base expected once after the full index"
jq -e '.file_hashes["a.py"]' "$STATE" >/dev/null || fail "the run did not write a valid state file" "$(cat "$STATE")"
echo -e "${GREEN}✓ The run warns, indexes every file and writes a valid state file${NC}"

echo ""
echo "Test 9: --watch follows directories moved out of the repository and renamed inside it (#69)..."
REPO_NAME="lifecycle_watch_dirs_e2e"
REPO=$(new_dir)
mkdir -p "$REPO/src/pkg" "$REPO/src/lib"
printf 'def watch_alpha():\n    return 1\n' > "$REPO/src/pkg/mod_a.py"
printf 'def watch_beta():\n    return 2\n' > "$REPO/src/pkg/mod_b.py"
printf 'def watch_util():\n    return 3\n' > "$REPO/src/lib/util.py"
printf 'def watch_keep():\n    return 0\n' > "$REPO/src/keep.py"
WATCH_LOG="$WORK_ROOT/watch.log"
RUST_LOG=info KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" "$KNOT_INDEXER_BIN" --clean --watch > "$WATCH_LOG" 2>&1 &
WATCH_PID=$!
# wait_for_watch_loop: waits until the initial run is over and the watcher
# handles events.
wait_for_watch_loop() {
    for _ in $(seq 1 600); do
        grep -q "Watch mode enabled" "$WATCH_LOG" && return 0
        kill -0 "$WATCH_PID" 2>/dev/null || fail "the watcher exited" "$(cat "$WATCH_LOG")"
        sleep 0.5
    done
    fail "the watcher did not start" "$(cat "$WATCH_LOG")"
}
wait_for_watch_loop
sleep 2
# wait_for_files <expected>: waits up to 30 s for the indexed files.
wait_for_files() {
    local files=""
    for _ in $(seq 1 60); do
        files=$(indexed_files "$REPO_NAME")
        [ "$files" = "$1" ] && return 0
        sleep 0.5
    done
    fail "expected the indexed files [$1] within 30 s, got [$files]" "$(tail -n 20 "$WATCH_LOG")"
}
wait_for_files "src/keep.py,src/lib/util.py,src/pkg/mod_a.py,src/pkg/mod_b.py"
mv "$REPO/src/pkg" "$WORK_ROOT/moved_out"
wait_for_files "src/keep.py,src/lib/util.py"
mv "$REPO/src/lib" "$REPO/src/lib2"
wait_for_files "src/keep.py,src/lib2/util.py"
kill "$WATCH_PID" 2>/dev/null || true
wait "$WATCH_PID" 2>/dev/null || true
WATCH_PID=""
echo -e "${GREEN}✓ A directory moved out leaves the index; a renamed one is indexed under its new path${NC}"

echo ""
echo "Test 10: explore and files resolve paths under a symlinked KNOT_REPO_PATH, and odd filenames (#71)..."
REPO_NAME="lifecycle_symlink_root_e2e"
BASE=$(new_dir)
mkdir -p "$BASE/real/src/pkg"
ln -s real "$BASE/link"
printf 'def path_probe_fn():\n    return 1\n' > "$BASE/real/src/pkg/mod.py"
printf "def quote_probe_fn():\n    return 2\n" > "$BASE/real/src/pkg/it's_util.py"
index "$BASE/real" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
EXPLORE=$(cd "$BASE" && KNOT_REPO_PATH="$BASE/link" "$KNOT_CLI_BIN" explore "$BASE/link/src/pkg/mod.py" -r "$REPO_NAME" -o json 2>/dev/null || true)
echo "$EXPLORE" | grep -q path_probe_fn || fail "explore of an absolute path under the symlinked root found nothing" "$EXPLORE"
FILES=$(cd "$BASE" && KNOT_REPO_PATH="$BASE/link" indexed_files "$REPO_NAME" --path "$BASE/link/src/pkg")
[ "$FILES" = "src/pkg/it's_util.py,src/pkg/mod.py" ] \
    || fail "files --path under the symlinked root expected [src/pkg/it's_util.py,src/pkg/mod.py], got [$FILES]"
QUOTED=$(cd "$BASE" && "$KNOT_CLI_BIN" explore "it's_util.py" -r "$REPO_NAME" -o json 2>/dev/null || true)
echo "$QUOTED" | jq -e '[.ambiguous_path_candidates[]?.file_path] | index("src/pkg/it'"'"'s_util.py")' >/dev/null \
    || fail "explore of a filename with an apostrophe offered no candidate" "$QUOTED"
# Issue #128: with KNOT_REPO_PATH unset, an absolute glob under the CWD, or
# the absolute path of a file deleted since it was indexed, never exists on
# disk; it resolves against the CWD like an existing path, through the
# symlinked directory as well.
for dir in real link; do
    FILES=$(cd "$BASE/$dir" && unset KNOT_REPO_PATH && indexed_files "$REPO_NAME" --path "$BASE/$dir/src/pkg/*.py")
    [ "$FILES" = "src/pkg/it's_util.py,src/pkg/mod.py" ] \
        || fail "files --path $BASE/$dir/src/pkg/*.py from $dir expected [src/pkg/it's_util.py,src/pkg/mod.py], got [$FILES] (#128)"
done
# Issue #255: the root itself restricts nothing, however it is written.
for path in . ./ "$BASE/real" "$BASE/real/"; do
    FILES=$(cd "$BASE/real" && unset KNOT_REPO_PATH && indexed_files "$REPO_NAME" --path "$path")
    [ "$FILES" = "src/pkg/it's_util.py,src/pkg/mod.py" ] \
        || fail "files --path $path from the root expected every file, got [$FILES] (#255)"
    FOUND=$(cd "$BASE/real" && unset KNOT_REPO_PATH && "$KNOT_CLI_BIN" search path_probe_fn -r "$REPO_NAME" --path "$path" -o json 2>/dev/null || true)
    echo "$FOUND" | jq -e '[.. | objects | .file_path?] | index("src/pkg/mod.py")' > /dev/null \
        || fail "search --path $path from the root found nothing (#255)" "$FOUND"
done
# Issue #266: a path under the CWD names nothing of a checkout that is
# elsewhere, though it has directories and files of the same names.
mkdir -p "$BASE/elsewhere/src/pkg"
touch "$BASE/elsewhere/src/pkg/mod.py"
for path in "$BASE/elsewhere" "$BASE/elsewhere/src" "$BASE/elsewhere/src/pkg/*.py" "$BASE/elsewhere/src/pkg/mod.py"; do
    FILES=$(cd "$BASE/elsewhere" && KNOT_REPO_PATH="$BASE/real" indexed_files "$REPO_NAME" --path "$path")
    [ -z "$FILES" ] || fail "files --path $path, outside the checkout, expected no file, got [$FILES] (#266)"
    FOUND=$(cd "$BASE/elsewhere" && KNOT_REPO_PATH="$BASE/real" "$KNOT_CLI_BIN" search path_probe_fn -r "$REPO_NAME" --path "$path" -o json 2>/dev/null || true)
    echo "$FOUND" | grep -q "src/pkg/mod.py" && fail "search --path $path, outside the checkout, found its files (#266)" "$FOUND"
done
LISTED=$(cd "$BASE/elsewhere" && printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/call\",\"params\":{\"name\":\"list_files\",\"arguments\":{\"repo_name\":\"$REPO_NAME\",\"path\":\"$BASE/elsewhere\"}}}" \
    | KNOT_REPO_PATH="$BASE/real" "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1 | jq -r '.result.content[0].text')
echo "$LISTED" | grep -q "No indexed files matched" || fail "list_files of a directory outside the checkout (#266)" "$LISTED"
FILES=$(cd "$BASE/elsewhere" && KNOT_REPO_PATH="$BASE/real" indexed_files "$REPO_NAME" --path "$BASE/real/src/pkg/mod.py")
[ "$FILES" = "src/pkg/mod.py" ] || fail "files --path of a file of the checkout, from elsewhere, got [$FILES] (#266)"
rm "$BASE/real/src/pkg/mod.py"
DELETED=$(cd "$BASE/real" && unset KNOT_REPO_PATH && "$KNOT_CLI_BIN" explore "$BASE/real/src/pkg/mod.py" -r "$REPO_NAME" -o json 2>/dev/null || true)
echo "$DELETED" | grep -q path_probe_fn \
    || fail "explore of the absolute path of an indexed file deleted on disk found nothing (#128)" "$DELETED"
echo -e "${GREEN}✓ The symlinked root resolves; a filename with an apostrophe gets its candidate; absolute globs, deleted files and the root resolve against the CWD, unless KNOT_REPO_PATH is set${NC}"

echo ""
echo "Test 11: an unreadable source file is skipped, the run indexes the other changes (#73) and the next has nothing to do (#82)..."
REPO_NAME="lifecycle_unreadable_file_e2e"
REPO=$(new_dir)
printf 'def alpha_kept():\n    return 1\n' > "$REPO/a.py"
printf 'def unreadable_beta():\n    return 2\n' > "$REPO/b.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
chmod 000 "$REPO/b.py"
if [ -r "$REPO/b.py" ]; then
    chmod 644 "$REPO/b.py"
    echo -e "${YELLOW}⚠ Skipped: this user can read a mode-000 file (root)${NC}"
else
    printf '\n\ndef alpha_two():\n    return 3\n' >> "$REPO/a.py"
    RC=0
    index "$REPO" "$REPO_NAME" || RC=$?
    [ "$RC" = "0" ] || fail "the incremental run with an unreadable b.py exited $RC" "$(grep -E 'Error|Caused|ERROR' "$INDEX_LOG")"
    grep -q "Skipping .*b.py" "$INDEX_LOG" || fail "the run did not warn about the unreadable b.py" "$(cat "$INDEX_LOG")"
    # Issue #82: while b.py stays unreadable, nothing else changed.
    RC=0
    index "$REPO" "$REPO_NAME" || RC=$?
    chmod 644 "$REPO/b.py"
    [ "$RC" = "0" ] || fail "the second run with an unreadable b.py exited $RC" "$(grep -E 'Error|Caused|ERROR' "$INDEX_LOG")"
    grep -q "No files changed" "$INDEX_LOG" \
        || fail "the second run with b.py still unreadable expected \"No files changed\" (#82)" "$(grep -E 'File classification|Skipping' "$INDEX_LOG")"
    grep -q "Skipping .*b.py" "$INDEX_LOG" || fail "the second run did not warn about the unreadable b.py" "$(cat "$INDEX_LOG")"
    [ "$(entity_count "$REPO_NAME" "e.name = 'alpha_two'")" = "1" ] || fail "the edit of a.py was not indexed"
    [ "$(entity_count "$REPO_NAME" "e.name = 'unreadable_beta'")" = "0" ] \
        || fail "the unreadable b.py keeps its entities, unlike after a --clean run"
    index "$REPO" "$REPO_NAME" || fail "the run after b.py became readable failed" "$(cat "$INDEX_LOG")"
    [ "$(entity_count "$REPO_NAME" "e.name = 'unreadable_beta'")" = "1" ] \
        || fail "b.py readable again: unreadable_beta expected once" "$(grep 'File classification' "$INDEX_LOG")"
    echo -e "${GREEN}✓ The run warns, exits 0 and indexes a.py; the next run has nothing to do; b.py is indexed again once readable${NC}"
fi

echo ""
echo "Test 12: --watch indexes a file saved during its initial run (#77)..."
REPO_NAME="lifecycle_watch_initial_e2e"
REPO=$(new_dir)
many_files "$REPO"
printf 'def early_fn():\n    return 1\n' > "$REPO/aaa_target.py"
WATCH_LOG="$WORK_ROOT/watch_initial.log"
RUST_LOG=info KNOT_BATCH_SIZE=32 KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
    "$KNOT_INDEXER_BIN" --clean --watch > "$WATCH_LOG" 2>&1 &
WATCH_PID=$!
EDITED=0
for _ in $(seq 1 2400); do
    grep -q "Watch mode enabled" "$WATCH_LOG" && break
    if grep -q "Ingesting batch #1 " "$WATCH_LOG"; then
        printf '\n\ndef late_initial_fn():\n    return 9\n' >> "$REPO/aaa_target.py"
        EDITED=1
        break
    fi
    kill -0 "$WATCH_PID" 2>/dev/null || fail "the watcher exited" "$(cat "$WATCH_LOG")"
    sleep 0.05
done
[ "$EDITED" = "1" ] || fail "the initial run ended before the edit could be made" "$(tail -n 20 "$WATCH_LOG")"
LATE=0
for _ in $(seq 1 240); do
    LATE=$(entity_count "$REPO_NAME" "e.name = 'late_initial_fn'")
    [ "$LATE" = "1" ] && break
    kill -0 "$WATCH_PID" 2>/dev/null || fail "the watcher exited" "$(cat "$WATCH_LOG")"
    sleep 0.5
done
kill "$WATCH_PID" 2>/dev/null || true
wait "$WATCH_PID" 2>/dev/null || true
WATCH_PID=""
[ "$LATE" = "1" ] || fail "late_initial_fn, saved during the initial run, expected once within 120 s, got $LATE" \
    "$(grep -E 'Change|classification|Watch mode' "$WATCH_LOG")"
echo -e "${GREEN}✓ The edit saved during the initial run is indexed once the run ends${NC}"

# Sorted endpoint paths of repository $1.
endpoint_paths() {
    "$KNOT_CLI_BIN" endpoints -r "$1" -o json 2>/dev/null | jq -r '[.endpoints[].path] | sort | join(",")'
}
# Number of entities of repository $1 whose text holds $2.
entities_holding() {
    entity_count "$1" "(e.name + coalesce(e.fqn, '') + coalesce(e.signature, '') + coalesce(e.docstring, '') + coalesce(e.embed_text, '')) CONTAINS '$2'"
}

echo ""
echo "Test 13: nothing from a gitignored file reaches the index: route constants, configuration (#85)..."
REPO_NAME="lifecycle_gitignored_reads_e2e"
REPO=$(new_dir)
git -C "$REPO" init -q
IGN_JAVA="$REPO/src/main/java/com/qa/ign"
IGN_KOTLIN="$REPO/src/main/kotlin/com/qa/ign"
mkdir -p "$IGN_JAVA/web" "$IGN_KOTLIN" "$REPO/src/main/resources"
printf 'src/main/java/com/qa/ign/ApiPaths.java\nsrc/main/kotlin/com/qa/ign/Routes.kt\nsrc/main/resources/application-local.yml\n' > "$REPO/.gitignore"
printf 'package com.qa.ign;\n\npublic final class ApiPaths {\n    public static final String BASE = "/ignored-java-marker";\n}\n' > "$IGN_JAVA/ApiPaths.java"
printf 'package com.qa.ign.web;\n\nimport com.qa.ign.ApiPaths;\n\n@RestController\n@RequestMapping(ApiPaths.BASE)\npublic class OrderController {\n    @GetMapping("/x")\n    public String read() {\n        return "";\n    }\n}\n' > "$IGN_JAVA/web/OrderController.java"
printf 'package com.qa.ign;\n\n@FeignClient(name = "billing", url = "${billing.url}")\npublic interface BillingClient {\n    @GetMapping("/invoices")\n    String invoices();\n}\n' > "$IGN_JAVA/BillingClient.java"
printf 'package com.qa.ign\n\nconst val VERSION = "ignored-kotlin-marker"\n' > "$IGN_KOTLIN/Routes.kt"
printf 'package com.qa.ign\n\n@RestController\nclass StatusController {\n    @GetMapping("/k/$VERSION")\n    fun status(): String = ""\n}\n' > "$IGN_KOTLIN/StatusController.kt"
printf 'billing:\n  url: https://ignored-config-marker.internal/v9\n' > "$REPO/src/main/resources/application-local.yml"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
FILES=$(indexed_files "$REPO_NAME")
EXPECTED_FILES="src/main/java/com/qa/ign/BillingClient.java,src/main/java/com/qa/ign/web/OrderController.java,src/main/kotlin/com/qa/ign/StatusController.kt"
[ "$FILES" = "$EXPECTED_FILES" ] || fail "files: expected [$EXPECTED_FILES], got [$FILES]"
PATHS=$(endpoint_paths "$REPO_NAME")
[ "$PATHS" = "/<ApiPaths.BASE>/x,/k/<VERSION>" ] || fail "endpoints: expected [/<ApiPaths.BASE>/x,/k/<VERSION>], got [$PATHS]"
LEAKED=$(entities_holding "$REPO_NAME" "-marker")
[ "$LEAKED" = "0" ] || fail "graph: $LEAKED entities hold text of the gitignored files"
echo -e "${GREEN}✓ The routes keep their placeholders and no entity holds the ignored constants or configuration${NC}"

echo ""
echo "Test 14: nothing read through a symlink reaches the index: route constants, package directory (#86)..."
REPO_NAME="lifecycle_symlinked_reads_e2e"
OUTSIDE=$(new_dir)
REPO=$(new_dir)
SYM_JAVA="$REPO/src/main/java/com/qa/sym"
SYM_KOTLIN="$REPO/src/main/kotlin/com/qa"
mkdir -p "$SYM_JAVA/web" "$SYM_KOTLIN/api" "$OUTSIDE/shared"
printf 'package com.qa.sym;\n\npublic final class ApiPaths {\n    public static final String BASE = "/outside-java-marker";\n}\n' > "$OUTSIDE/ApiPaths.java"
ln -s "$OUTSIDE/ApiPaths.java" "$SYM_JAVA/ApiPaths.java"
printf 'package com.qa.sym.web;\n\nimport com.qa.sym.ApiPaths;\n\n@RestController\n@RequestMapping(ApiPaths.BASE)\npublic class OrderController {\n    @GetMapping("/x")\n    public String read() {\n        return "";\n    }\n}\n' > "$SYM_JAVA/web/OrderController.java"
printf 'package com.qa.shared\n\nconst val SHARED = "outside-kotlin-marker"\n' > "$OUTSIDE/shared/Shared.kt"
ln -s "$OUTSIDE/shared" "$SYM_KOTLIN/shared"
printf 'package com.qa.api\n\nimport com.qa.shared.SHARED\n\n@RestController\nclass SharedController {\n    @GetMapping("/k/$SHARED")\n    fun shared(): String = ""\n}\n' > "$SYM_KOTLIN/api/SharedController.kt"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
PATHS=$(endpoint_paths "$REPO_NAME")
[ "$PATHS" = "/<ApiPaths.BASE>/x,/k/<SHARED>" ] || fail "endpoints: expected [/<ApiPaths.BASE>/x,/k/<SHARED>], got [$PATHS]"
LEAKED=$(entities_holding "$REPO_NAME" "-marker")
[ "$LEAKED" = "0" ] || fail "graph: $LEAKED entities hold text of the files outside the repository"
echo -e "${GREEN}✓ The routes keep their placeholders and no entity holds the outside constants${NC}"

echo ""
echo "Test 15: a Rust crate with two directory links to itself is indexed in seconds (#87)..."
REPO_NAME="lifecycle_rust_self_links_e2e"
REPO=$(new_dir)
mkdir -p "$REPO/src"
printf '[package]\nname = "loopy"\nversion = "0.1.0"\nedition = "2021"\n' > "$REPO/Cargo.toml"
printf 'pub fn probe() -> u32 {\n    1\n}\n' > "$REPO/src/lib.rs"
ln -s . "$REPO/linka"
ln -s . "$REPO/linkb"
RUST_LOG=info KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" "$KNOT_INDEXER_BIN" --clean > "$INDEX_LOG" 2>&1 &
LOOP_PID=$!
for _ in $(seq 1 600); do
    kill -0 "$LOOP_PID" 2>/dev/null || break
    sleep 0.1
done
if kill -0 "$LOOP_PID" 2>/dev/null; then
    kill -9 "$LOOP_PID" 2>/dev/null || true
    wait "$LOOP_PID" 2>/dev/null || true
    fail "the indexer was still running after 60 s" "$(tail -n 5 "$INDEX_LOG")"
fi
wait "$LOOP_PID" || fail "indexer failed" "$(cat "$INDEX_LOG")"
PROBE=$(entity_count "$REPO_NAME" "e.fqn = 'loopy::probe'")
[ "$PROBE" = "1" ] || fail "loopy::probe expected once, got $PROBE"
echo -e "${GREEN}✓ The links are not walked: src/lib.rs is indexed as loopy::probe${NC}"

# The NuGet dependencies of repository $1, sorted, comma-separated.
nuget_dependencies() {
    neo4j_query_rows "MATCH (e:Entity {repo_name: '$1', kind: 'build_dependency'}) RETURN e.name ORDER BY e.name" | paste -sd, -
}
# write_props <file> <version>: a Directory.Packages.props pinning Newtonsoft.Json.
write_props() {
    printf '<Project>\n  <ItemGroup>\n    <PackageVersion Include="Newtonsoft.Json" Version="%s" />\n  </ItemGroup>\n</Project>\n' "$2" > "$1"
}
# A C# project at src/App of repository directory $1 with a versionless reference.
write_cpm_project() {
    mkdir -p "$1/src/App"
    printf '<Project Sdk="Microsoft.NET.Sdk">\n  <ItemGroup>\n    <PackageReference Include="Newtonsoft.Json" />\n  </ItemGroup>\n</Project>\n' > "$1/src/App/App.csproj"
    printf 'class Program { static void Main() {} }\n' > "$1/src/App/Program.cs"
}

echo ""
echo "Test 16: Directory.Packages.props is read neither through a symlink nor when gitignored (#94)..."
REPO_NAME="lifecycle_props_symlink_e2e"
OUTSIDE=$(new_dir)
REPO=$(new_dir)
git -C "$REPO" init -q
write_cpm_project "$REPO"
write_props "$OUTSIDE/Directory.Packages.props" "9.9.9-outside-marker"
ln -s "$OUTSIDE/Directory.Packages.props" "$REPO/Directory.Packages.props"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
DEPS=$(nuget_dependencies "$REPO_NAME")
[ "$DEPS" = "nuget:Newtonsoft.Json:unknown" ] || fail "symlinked props: expected [nuget:Newtonsoft.Json:unknown], got [$DEPS]"
REPO_NAME="lifecycle_props_gitignored_e2e"
REPO=$(new_dir)
git -C "$REPO" init -q
write_cpm_project "$REPO"
write_props "$REPO/Directory.Packages.props" "1.0.0"
write_props "$REPO/src/App/Directory.Packages.props" "9.9.9-ignored-marker"
printf 'src/App/Directory.Packages.props\n' > "$REPO/.gitignore"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
DEPS=$(nuget_dependencies "$REPO_NAME")
[ "$DEPS" = "nuget:Newtonsoft.Json:1.0.0" ] || fail "gitignored props: expected the root props' [nuget:Newtonsoft.Json:1.0.0], got [$DEPS]"
for NAME in lifecycle_props_symlink_e2e lifecycle_props_gitignored_e2e; do
    LEAKED=$(entities_holding "$NAME" "-marker")
    [ "$LEAKED" = "0" ] || fail "graph: $LEAKED entities of $NAME hold a version of the unlisted props"
done
echo -e "${GREEN}✓ A linked props file leaves the version unknown; a gitignored one gives way to the root props${NC}"

echo ""
echo "Test 17: Rust crates are discovered once per run, from the manifests discovery lists (#95)..."
REPO_NAME="lifecycle_rust_crate_walk_e2e"
REPO=$(new_dir)
git -C "$REPO" init -q
mkdir -p "$REPO/src" "$REPO/tools/gen/src"
printf '[package]\nname = "walky"\nversion = "0.1.0"\nedition = "2021"\n' > "$REPO/Cargo.toml"
printf '[package]\nname = "ignored_gen"\nversion = "0.1.0"\nedition = "2021"\n' > "$REPO/tools/gen/Cargo.toml"
printf 'tools/gen/Cargo.toml\n' > "$REPO/.gitignore"
printf 'pub fn generate() -> u32 {\n    7\n}\n' > "$REPO/tools/gen/src/lib.rs"
RUST_FILES=40
EXTRA_DIRS=400
: > "$REPO/src/lib.rs"
for i in $(seq 1 "$RUST_FILES"); do
    printf 'pub mod m%s;\n' "$i" >> "$REPO/src/lib.rs"
    printf 'pub fn f%s() -> u32 {\n    %s\n}\n' "$i" "$i" > "$REPO/src/m$i.rs"
done
for i in $(seq 1 "$EXTRA_DIRS"); do
    mkdir -p "$REPO/assets/d$i"
    : > "$REPO/assets/d$i/note.txt"
done
if command -v strace > /dev/null 2>&1; then
    STRACE_OUT="$WORK_ROOT/strace_getdents.txt"
    RUST_LOG=info KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
        strace -f -e trace=getdents64 -c -o "$STRACE_OUT" "$KNOT_INDEXER_BIN" --clean > "$INDEX_LOG" 2>&1 \
        || fail "indexer failed" "$(cat "$INDEX_LOG")"
    GETDENTS=$(awk '/getdents64/ {print $4}' "$STRACE_OUT")
    # A walk per Rust file reads every directory once per file (about
    # RUST_FILES * EXTRA_DIRS * 2 calls); a few walks per run stay far below.
    LIMIT=$((EXTRA_DIRS * 10))
    [ -n "$GETDENTS" ] && [ "$GETDENTS" -le "$LIMIT" ] \
        || fail "expected at most $LIMIT directory reads for $EXTRA_DIRS directories, got [$GETDENTS]" "$(cat "$STRACE_OUT")"
    echo -e "${GREEN}✓ $GETDENTS directory reads for $EXTRA_DIRS directories and $((RUST_FILES + 2)) Rust files${NC}"
else
    echo -e "${YELLOW}! strace is not installed: directory reads not counted${NC}"
    index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
fi
F1=$(entity_count "$REPO_NAME" "e.fqn = 'walky::m1::f1'")
[ "$F1" = "1" ] || fail "walky::m1::f1 expected once, got $F1"
GENERATE=$(entity_count "$REPO_NAME" "e.name = 'generate'")
[ "$GENERATE" = "1" ] || fail "generate expected once, got $GENERATE"
LEAKED=$(entities_holding "$REPO_NAME" "ignored_gen")
[ "$LEAKED" = "0" ] || fail "graph: $LEAKED entities are qualified by the crate of the gitignored manifest"
echo -e "${GREEN}✓ Rust FQNs anchor at walky; the gitignored manifest's crate name reaches no entity${NC}"

echo ""
echo "Test 18: --watch reads an edited Directory.Packages.props anew (#99)..."
REPO_NAME="lifecycle_watch_props_e2e"
REPO=$(new_dir)
write_cpm_project "$REPO"
write_props "$REPO/Directory.Packages.props" "1.0.0"
WATCH_LOG="$WORK_ROOT/watch_props.log"
RUST_LOG=info KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" "$KNOT_INDEXER_BIN" --clean --watch > "$WATCH_LOG" 2>&1 &
WATCH_PID=$!
wait_for_watch_loop
DEPS=$(nuget_dependencies "$REPO_NAME")
[ "$DEPS" = "nuget:Newtonsoft.Json:1.0.0" ] || fail "initial run: expected [nuget:Newtonsoft.Json:1.0.0], got [$DEPS]"
sleep 2
write_props "$REPO/Directory.Packages.props" "2.0.0"
for _ in $(seq 1 120); do
    DEPS=$(nuget_dependencies "$REPO_NAME")
    [ "$DEPS" = "nuget:Newtonsoft.Json:2.0.0" ] && break
    kill -0 "$WATCH_PID" 2>/dev/null || fail "the watcher exited" "$(cat "$WATCH_LOG")"
    sleep 0.5
done
kill "$WATCH_PID" 2>/dev/null || true
wait "$WATCH_PID" 2>/dev/null || true
WATCH_PID=""
[ "$DEPS" = "nuget:Newtonsoft.Json:2.0.0" ] \
    || fail "after editing the props: expected [nuget:Newtonsoft.Json:2.0.0] within 60 s, got [$DEPS]" \
        "$(grep -E 'Change|classification|Saved index state' "$WATCH_LOG")"
echo -e "${GREEN}✓ The watch run re-parses the project and reads the edited props, not the copy of the initial run${NC}"

echo ""
echo "Test 19: --clean on a repository with no supported file left deletes its entities (#117)..."
REPO_NAME="lifecycle_clean_empty_e2e"
REPO=$(new_dir)
printf 'def alpha_clean(x):\n    return x\n' > "$REPO/a.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME" "e.name = 'alpha_clean'")" = "1" ] || fail "alpha_clean was not indexed"
# A fresh checkout of the emptied repository: no file, no state.
rm -rf "$REPO/a.py" "$REPO/.knot"
index "$REPO" "$REPO_NAME" --clean || fail "the --clean run on the empty tree failed" "$(cat "$INDEX_LOG")"
grep -q "No supported source files found" "$INDEX_LOG" || fail "expected the empty-tree message" "$(cat "$INDEX_LOG")"
LEFT=$(entity_count "$REPO_NAME")
[ "$LEFT" = "0" ] || fail "--clean left $LEFT entities in Neo4j" "$(cat "$INDEX_LOG")"
FILES=$(indexed_files "$REPO_NAME")
[ -z "$FILES" ] || fail "files still lists [$FILES]"
SEARCH=$("$KNOT_CLI_BIN" search alpha_clean -r "$REPO_NAME" -o json 2>/dev/null || true)
! echo "$SEARCH" | grep -q '"alpha_clean"' || fail "search still returns alpha_clean (Qdrant)" "$SEARCH"
echo -e "${GREEN}✓ --clean empties the repository in Neo4j and Qdrant when no file is left${NC}"

echo ""
echo "Test 20: a --repo-path that does not exist or is not a directory stops the run (#121)..."
REPO_NAME="lifecycle_bad_path_e2e"
REPO=$(new_dir)
printf 'def kept_value():\n    return 1\n' > "$REPO/kept.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
MISSING="$REPO/no_such_dir"
for flags in "" "--clean"; do
    # shellcheck disable=SC2086
    if index "$MISSING" "$REPO_NAME" $flags; then
        fail "a missing --repo-path ($flags) exited 0" "$(cat "$INDEX_LOG")"
    fi
    grep -qF "Error: Repository path '$MISSING' does not exist" "$INDEX_LOG" \
        || fail "expected the missing path to be named ($flags)" "$(cat "$INDEX_LOG")"
    ! grep -qF "] complete ██████████" "$INDEX_LOG" || fail "the run reported completion ($flags)" "$(cat "$INDEX_LOG")"
done
if index "$REPO/kept.py" "$REPO_NAME" --clean; then
    fail "a regular file as --repo-path exited 0" "$(cat "$INDEX_LOG")"
fi
grep -qF "is not a directory" "$INDEX_LOG" || fail "expected 'is not a directory'" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME" "e.name = 'kept_value'")" = "1" ] || fail "the index of the repository changed"
echo -e "${GREEN}✓ Both runs stop with exit 1 and name the path; the index is left as it was${NC}"

echo ""
echo "Test 21: knot and knot-mcp report configuration errors without a panic (#120)..."
NO_ENV_DIR=$(new_dir)
CONFIG_ERR="$WORK_ROOT/config_err.log"
# expect_config_error <what> <message> <command...>
expect_config_error() {
    local what=$1 message=$2 rc=0
    shift 2
    "$@" < /dev/null > "$CONFIG_ERR" 2>&1 || rc=$?
    [ "$rc" = "1" ] || fail "$what: expected exit 1, got $rc" "$(cat "$CONFIG_ERR")"
    ! grep -q "panicked" "$CONFIG_ERR" || fail "$what: panicked" "$(cat "$CONFIG_ERR")"
    grep -qF "Error: $message" "$CONFIG_ERR" || fail "$what: expected 'Error: $message'" "$(cat "$CONFIG_ERR")"
}
expect_config_error "knot, unknown model" "Unknown embedding model 'BGESmallENV15'" \
    env KNOT_CONFIG_DIR="$NO_ENV_DIR" KNOT_EMBED_MODEL=BGESmallENV15 "$KNOT_CLI_BIN" repos
expect_config_error "knot-mcp, unknown model" "Unknown embedding model 'BGESmallENV15'" \
    env KNOT_CONFIG_DIR="$NO_ENV_DIR" KNOT_EMBED_MODEL=BGESmallENV15 "$KNOT_MCP_BIN"
expect_config_error "knot, no password" "Neo4j password is required" \
    env -u KNOT_NEO4J_PASSWORD KNOT_CONFIG_DIR="$NO_ENV_DIR" "$KNOT_CLI_BIN" repos
expect_config_error "knot-mcp, contradicting KNOT_EMBED_DIM" "KNOT_EMBED_DIM (999) contradicts" \
    env KNOT_CONFIG_DIR="$NO_ENV_DIR" KNOT_EMBED_DIM=999 "$KNOT_MCP_BIN"
echo -e "${GREEN}✓ knot and knot-mcp print 'Error: ...' and exit 1${NC}"

echo ""
echo "Test 22: [Progress] gives each stage its own 0-100%, counts entities once written, and the per-batch writes log at DEBUG (#124)..."
REPO_NAME="lifecycle_progress_e2e"
REPO=$(new_dir)
for f in 1 2 3; do
    {
        printf 'class Base%s:\n    def run(self):\n        return %s\n\n' "$f" "$f"
        printf 'class Worker%s(Base%s):\n    def go(self):\n        return self.run()\n\n' "$f" "$f"
        for i in 1 2 3 4 5 6 7 8; do
            printf 'def step_%s_%s():\n    return Worker%s().go()\n\n' "$f" "$i" "$f"
        done
    } > "$REPO/mod$f.py"
done
# Batches of 8 entities, so that the entities stage reports several lines.
KNOT_BATCH_SIZE=8 index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
N=$(entity_count "$REPO_NAME")
BATCHES=$(((N + 7) / 8))
[ "$BATCHES" -ge 3 ] || fail "expected several batches, got $N entities"
# progress_lines <log> <stage>: the [Progress] lines of the stage, from "[Progress]" on.
progress_lines() {
    grep -F "[Progress] [$REPO_NAME] $2 " "$1" | sed 's/^.*\[Progress\]/[Progress]/'
}
# Lines whose percentage is not the one of their "done/total" counts.
wrong_percentages() {
    LC_ALL=C awk '{ split($7, c, "/"); want = sprintf("%.1f%%", c[1] * 100 / c[2]); if ($5 != want) print }'
}
P="[Progress] [$REPO_NAME]"
[ "$(progress_lines "$INDEX_LOG" parsing)" = "$P parsing ██████████ 100.0% — files 3/3, $N entities extracted" ] \
    || fail "expected one parsing line at 100% with the $N entities" "$(grep -F '[Progress]' "$INDEX_LOG")"
ENTITY_LINES=$(progress_lines "$INDEX_LOG" entities)
[ "$(echo "$ENTITY_LINES" | wc -l)" -eq "$BATCHES" ] || fail "expected one entities line per batch ($BATCHES)" "$ENTITY_LINES"
[ "$(echo "$ENTITY_LINES" | grep -oE '#[0-9]+\)$' | sort -u | wc -l)" -eq "$BATCHES" ] \
    || fail "expected each batch number once" "$ENTITY_LINES"
[ -z "$(echo "$ENTITY_LINES" | wrong_percentages)" ] \
    || fail "entities percentages do not match their counts" "$(echo "$ENTITY_LINES" | wrong_percentages)"
echo "$ENTITY_LINES" | grep -qE "^\[Progress\] \[$REPO_NAME\] entities ██████████ 100\.0% — $N/$N \(batch #[0-9]+\)$" \
    || fail "expected the entities stage to reach 100.0% at $N/$N" "$ENTITY_LINES"
REL_LINES=$(progress_lines "$INDEX_LOG" relationships)
[ "$(echo "$REL_LINES" | head -1)" = "$P relationships ░░░░░░░░░░ 0.0% — resolving references…" ] \
    || fail "expected the relationships stage to start at 0%" "$REL_LINES"
REL_CHUNKS=$(echo "$REL_LINES" | tail -n +2)
[ -n "$REL_CHUNKS" ] || fail "expected relationships progress lines" "$REL_LINES"
[ -z "$(echo "$REL_CHUNKS" | wrong_percentages)" ] \
    || fail "relationships percentages do not match their counts" "$(echo "$REL_CHUNKS" | wrong_percentages)"
T=$(echo "$REL_CHUNKS" | tail -1 | awk '{ split($7, c, "/"); print c[2] }')
EDGES=$(neo4j_query_value "MATCH (a:Entity {repo_name: '$REPO_NAME'})-[r]->(:Entity) WHERE type(r) <> 'CONTAINS' RETURN count(r)")
[ "$T" = "$EDGES" ] || fail "expected $EDGES relationships to create, the lines count $T" "$REL_CHUNKS"
echo "$REL_CHUNKS" | tail -1 | grep -qE "^\[Progress\] \[$REPO_NAME\] relationships ██████████ 100\.0% — $T/$T \([A-Z_]+\)$" \
    || fail "expected the relationships stage to end at 100.0% ($T/$T)" "$REL_LINES"
[ "$(grep -F '[Progress]' "$INDEX_LOG" | tail -1 | sed 's/^.*\[Progress\]/[Progress]/')" \
    = "$P complete ██████████ 100.0% — files 3/3, entities $N/$N, relationships $T/$T" ] \
    || fail "expected the last [Progress] line to report completion" "$(grep -F '[Progress]' "$INDEX_LOG")"
for line in "Upserted [0-9]+ vectors into Qdrant" "Upserted [0-9]+ entity nodes into Neo4j" \
    "Ingesting batch of" "Batch ingestion complete" "Embedding [0-9]+ entities \(batch_size" "Embedding complete —"; do
    ! grep -qE "$line" "$INDEX_LOG" || fail "'$line' is still logged at INFO" "$(grep -E "$line" "$INDEX_LOG" | head -3)"
done
# With knot at DEBUG the per-batch writes come back, and every one of them
# precedes the line that counts the last entity.
DEBUG_LOG="$WORK_ROOT/progress_debug.log"
RUST_LOG=info,knot=debug KNOT_BATCH_SIZE=8 KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
    "$KNOT_INDEXER_BIN" --clean > "$DEBUG_LOG" 2>&1 || fail "indexer failed at DEBUG" "$(tail -20 "$DEBUG_LOG")"
for line in "Upserted [0-9]+ vectors into Qdrant" "Upserted [0-9]+ entity nodes into Neo4j" "Ingesting batch of"; do
    [ "$(grep -cE "$line" "$DEBUG_LOG")" -eq "$BATCHES" ] \
        || fail "expected '$line' once per batch at DEBUG" "$(grep -E "$line" "$DEBUG_LOG")"
done
LAST_WRITE=$(grep -nE "Upserted [0-9]+ (vectors into Qdrant|entity nodes into Neo4j)" "$DEBUG_LOG" | tail -1 | cut -d: -f1)
ALL_COUNTED=$(grep -nF "] entities ██████████ 100.0% — $N/$N " "$DEBUG_LOG" | head -1 | cut -d: -f1)
[ -n "$ALL_COUNTED" ] && [ "$LAST_WRITE" -lt "$ALL_COUNTED" ] \
    || fail "the last entities were counted (line ${ALL_COUNTED:-none}) before the last write (line $LAST_WRITE)" \
        "$(grep -nE 'Upserted|\] entities ' "$DEBUG_LOG")"
echo -e "${GREEN}✓ parsing, entities ($N in $BATCHES batches) and relationships ($T) each reach 100.0%; the writes log at DEBUG, before they are counted${NC}"
# The model runs at most 16 entities of a batch at a time, those of like
# length together, and each keeps its own vector (issue #306).
# save_vectors <file>: the points of the repository with their vectors, by ID.
save_vectors() {
    curl -s -X POST -H 'Content-Type: application/json' \
        -d "{\"limit\":1000,\"with_vector\":true,\"filter\":{\"must\":[{\"key\":\"repo_name\",\"match\":{\"value\":\"$REPO_NAME\"}}]}}" \
        "$E2E_QDRANT_REST_URL/collections/$QDRANT_COLLECTION/points/scroll" \
        | jq '[.result.points[] | {id, vector}] | sort_by(.id)' > "$1"
}
grep -qF "Embedding 8 entities (batch_size=8)" "$DEBUG_LOG" || fail "a batch of 8 is not embedded as one" "$(grep -F 'Embedding ' "$DEBUG_LOG")"
save_vectors "$WORK_ROOT/vectors_by_8.json"
RUST_LOG=info,knot=debug KNOT_BATCH_SIZE=128 KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
    "$KNOT_INDEXER_BIN" --clean > "$DEBUG_LOG" 2>&1 || fail "indexer failed with one batch" "$(tail -20 "$DEBUG_LOG")"
grep -qF "Embedding $N entities (batch_size=16)" "$DEBUG_LOG" \
    || fail "expected the batch of $N entities to be embedded 16 at a time" "$(grep -F 'Embedding ' "$DEBUG_LOG")"
save_vectors "$WORK_ROOT/vectors_by_16.json"
MOVED=$(jq -n --slurpfile a "$WORK_ROOT/vectors_by_8.json" --slurpfile b "$WORK_ROOT/vectors_by_16.json" \
    '[$a[0], $b[0]] | transpose | map(select(.[0].id != .[1].id or ([.[0].vector, .[1].vector] | transpose | map(.[0] - .[1] | fabs) | max) > 1e-5)) | "\($a[0] | length) \(length)"' -r)
[ "$MOVED" = "$N 0" ] || fail "expected the $N vectors to stay the same in larger batches, got (points, changed): $MOVED"
echo -e "${GREEN}✓ a batch of $N entities is embedded 16 at a time, and each keeps the vector it has in batches of 8${NC}"

echo ""
echo "Test 23: a ':' in a repository name or a path never gives two repositories one entity (#133)..."
COLON_REPO="lifecycle_rcol_e2e"
ONE=$(new_dir)
TWO=$(new_dir)
printf 'int collide_fn(void) { return 1; }\nint other_fn(void) { return collide_fn(); }\n' > "$ONE/x:a.c"
cp "$ONE/x:a.c" "$TWO/a.c"
# qdrant_count <repo> [collection]: the repository's points in Qdrant.
qdrant_count() {
    curl -s -X POST -H 'Content-Type: application/json' \
        -d "{\"exact\":true,\"filter\":{\"must\":[{\"key\":\"repo_name\",\"match\":{\"value\":\"$1\"}}]}}" \
        "$E2E_QDRANT_REST_URL/collections/${2:-$QDRANT_COLLECTION}/points/count" | jq -r '.result.count'
}
index "$ONE" "$COLON_REPO" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
N=$(entity_count "$COLON_REPO")
[ "$N" -ge 2 ] || fail "expected the two functions of x:a.c, got $N entities"
[ "$(qdrant_count "$COLON_REPO")" = "$N" ] || fail "expected $N points in Qdrant, got $(qdrant_count "$COLON_REPO")"
for run in "the first run" "a --clean run"; do
    index "$TWO" "$COLON_REPO:x" --clean || fail "indexer failed on $COLON_REPO:x" "$(cat "$INDEX_LOG")"
    [ "$(entity_count "$COLON_REPO")|$(qdrant_count "$COLON_REPO")" = "$N|$N" ] \
        || fail "$run of $COLON_REPO:x left $COLON_REPO with $(entity_count "$COLON_REPO") entities and $(qdrant_count "$COLON_REPO") points instead of $N"
    [ "$(entity_count "$COLON_REPO:x")|$(qdrant_count "$COLON_REPO:x")" = "$N|$N" ] \
        || fail "$run of $COLON_REPO:x gave it $(entity_count "$COLON_REPO:x") entities and $(qdrant_count "$COLON_REPO:x") points instead of $N"
done
echo -e "${GREEN}✓ $COLON_REPO (x:a.c) and $COLON_REPO:x (a.c) keep $N entities each, through a --clean of the second${NC}"

echo ""
echo "Test 24: a batch size, an ingestion concurrency or rayon threads out of range stop the run at startup (#134, #139, #145)..."
REPO_NAME="lifecycle_zero_limits_e2e"
REPO=$(new_dir)
printf 'def kept_zero():\n    return 1\n' > "$REPO/a.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
# Modified: a run going on would delete its entities before failing.
printf 'def kept_zero():\n    return 2\n' > "$REPO/a.py"
# 0 (#134, #145), 2^61 and 2^62: more than a tokio semaphore grants or a tokio
# channel of four batches holds (#139), and more threads than a rayon pool
# runs (65535 on 64-bit targets).
for limit in "--ingest-concurrency 0" "--batch-size 0" KNOT_INGEST_CONCURRENCY=0 KNOT_BATCH_SIZE=0 \
    "--ingest-concurrency 2305843009213693952" "--batch-size 4611686018427387904" \
    KNOT_INGEST_CONCURRENCY=2305843009213693952 KNOT_BATCH_SIZE=4611686018427387904 \
    "--rayon-threads 0" KNOT_RAYON_THREADS=0 "--rayon-threads 65536" \
    KNOT_RAYON_THREADS=18446744073709551615; do
    rc=0
    case "$limit" in
        # shellcheck disable=SC2086
        --*) within_seconds 30 index "$REPO" "$REPO_NAME" $limit || rc=$? ;;
        *)
            export "${limit?}"
            within_seconds 30 index "$REPO" "$REPO_NAME" || rc=$?
            unset "${limit%%=*}"
            ;;
    esac
    [ "$rc" != "124" ] || fail "$limit: the run still runs after 30 s" "$(tail -5 "$INDEX_LOG")"
    [ "$rc" != "0" ] || fail "$limit: the run exited 0" "$(tail -5 "$INDEX_LOG")"
    ! grep -q "panicked" "$INDEX_LOG" || fail "$limit: panicked" "$(cat "$INDEX_LOG")"
    value=${limit##*[ =]}
    option=$(echo "${limit%%[ =]*}" | sed -e 's/^KNOT_/--/' -e 's/_/-/g' | tr 'A-Z' 'a-z')
    case "$value" in
        0) bound="must be at least 1" ;;
        *) bound="must be at most" ;;
    esac
    grep -qF "invalid value '$value' for '$option" "$INDEX_LOG" && grep -qF "$bound" "$INDEX_LOG" \
        || fail "$limit: expected '$option' to be named with '$bound'" "$(cat "$INDEX_LOG")"
done
[ "$(entity_count "$REPO_NAME" "e.name = 'kept_zero'")" = "1" ] || fail "the index of the repository changed"
# The smallest values accepted run to the end.
within_seconds 60 index "$REPO" "$REPO_NAME" --rayon-threads 1 --batch-size 1 --ingest-concurrency 1 \
    || fail "--rayon-threads 1 --batch-size 1 --ingest-concurrency 1: the run failed" "$(tail -5 "$INDEX_LOG")"
grep -q "1 modified" "$INDEX_LOG" || fail "the run did not re-index a.py" "$(cat "$INDEX_LOG")"
[ "$(entity_count "$REPO_NAME" "e.name = 'kept_zero'")" = "1" ] || fail "kept_zero is not indexed once"
echo -e "${GREEN}✓ Each run exits at startup naming the option; the index is left as it was; 1 runs to the end${NC}"

echo ""
echo "Test 25: an unchanged run records a legacy index's model marker, and leaves another model's (#137)..."
REPO_NAME="lifecycle_marker_e2e"
REPO=$(new_dir)
printf 'def legacy_one():\n    return 1\n' > "$REPO/l.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
marker() {
    neo4j_query_value "MATCH (r:Repository {name: '$REPO_NAME'}) RETURN coalesce(r.embed_model, 'NONE') + '|' + coalesce(toString(r.embed_dim), 'NONE') + '|' + coalesce(r.qdrant_collection, 'NONE')"
}
[ "$(marker)" = "AllMiniLML6V2|384|$QDRANT_COLLECTION" ] || fail "unexpected marker after the first run: $(marker)"
# An index written before markers existed.
neo4j_query_rows "MATCH (r:Repository {name: '$REPO_NAME'}) REMOVE r.embed_model, r.embed_dim, r.qdrant_collection" > /dev/null
index "$REPO" "$REPO_NAME" || fail "the unchanged run failed" "$(cat "$INDEX_LOG")"
grep -q "No files changed" "$INDEX_LOG" || fail "expected no file to have changed" "$(cat "$INDEX_LOG")"
[ "$(marker)" = "AllMiniLML6V2|384|$QDRANT_COLLECTION" ] || fail "the unchanged run left the marker $(marker)"
neo4j_query_rows "MATCH (r:Repository {name: '$REPO_NAME'}) SET r.embed_model = 'BGEBaseENV15', r.embed_dim = 768" > /dev/null
index "$REPO" "$REPO_NAME" || fail "the unchanged run failed on another model's marker" "$(cat "$INDEX_LOG")"
[ "$(marker)" = "BGEBaseENV15|768|$QDRANT_COLLECTION" ] || fail "the unchanged run replaced another model's marker: $(marker)"
echo -e "${GREEN}✓ The legacy marker is written back; another model's is left as it was${NC}"

echo ""
echo "Test 26: knot exits quietly when the reader of its output has gone (#168)..."
PIPE_ERR="$WORK_ROOT/pipe_err.log"
PIPE_RC="$WORK_ROOT/pipe_rc"
for args in "repos" "files --repo $REPO_NAME" "deps $REPO_NAME -o json"; do
    # The reader exits at once; the sleep lets it go before knot writes.
    # shellcheck disable=SC2086
    { sleep 0.5; rc=0; "$KNOT_CLI_BIN" $args 2> "$PIPE_ERR" || rc=$?; echo "$rc" > "$PIPE_RC"; } | true
    [ "$(cat "$PIPE_RC")" = "0" ] || fail "knot $args: expected exit 0 on a closed pipe, got $(cat "$PIPE_RC")" "$(cat "$PIPE_ERR")"
    ! grep -q "panicked" "$PIPE_ERR" || fail "knot $args panicked on a closed pipe" "$(cat "$PIPE_ERR")"
done
echo -e "${GREEN}✓ knot repos, files and deps -o json exit 0 without a panic${NC}"

echo ""
echo "Test 27: a tree without a .git directory follows its .gitignore files (#188)..."
REPO_NAME="lifecycle_gitless_e2e"
GITLESS_ROOT="$(new_dir)"
! git -C "$GITLESS_ROOT" rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "$GITLESS_ROOT is inside a git work tree"
REPO="$GITLESS_ROOT/export"
mkdir -p "$REPO/src" "$REPO/secrets" "$REPO/sub/out"
# A home directory's .gitignore above the tree is not the tree's.
printf '*\n' > "$GITLESS_ROOT/.gitignore"
printf 'secrets/\nLocal*.java\n' > "$REPO/.gitignore"
printf '/out/\n' > "$REPO/sub/.gitignore"
for file in src/App src/LocalKeys secrets/Keys sub/Main sub/out/Gen; do
    printf 'package qa;\n\npublic class %s {\n    public String gitless%s() { return "x"; }\n}\n' "${file##*/}" "${file##*/}" > "$REPO/$file.java"
done
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
[ "$(indexed_files "$REPO_NAME")" = "src/App.java,sub/Main.java" ] || fail "expected src/App.java and sub/Main.java, got [$(indexed_files "$REPO_NAME")]"
printf 'secrets/\n' > "$REPO/.gitignore"
index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
[ "$(indexed_files "$REPO_NAME")" = "src/App.java,src/LocalKeys.java,sub/Main.java" ] || fail "after un-ignoring Local*.java, got [$(indexed_files "$REPO_NAME")]"
echo -e "${GREEN}✓ Nothing gitignored is indexed, at the root or below, and the .gitignore above the tree is left aside${NC}"

echo ""
echo "Test 39: no ignore file above a git work tree counts, .gitignore or .ignore (#295)..."
REPO_NAME="lifecycle_ignore_above_e2e"
ABOVE="$(new_dir)"
REPO="$ABOVE/repo"
mkdir -p "$REPO/lib" "$REPO/services/app/lib" "$REPO/services/app/out"
git init -q "$REPO"
for file in main lib/util services/app/main services/app/lib/util services/app/out/built; do
    printf 'def above_%s():\n    return 1\n' "${file##*/}" > "$REPO/$file.py"
done
printf '/services/app/out/\n' > "$REPO/.gitignore"
EXPECTED="lib/util.py,main.py,services/app/lib/util.py,services/app/main.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
[ "$(indexed_files "$REPO_NAME")" = "$EXPECTED" ] || fail "expected [$EXPECTED], got [$(indexed_files "$REPO_NAME")]"
# Each with a rule of its own, so that a missing file tells which one counted.
printf 'main.py\n' > "$ABOVE/.gitignore"
printf 'lib/\nbuilt.py\n' > "$ABOVE/.ignore"
index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
[ "$(indexed_files "$REPO_NAME")" = "$EXPECTED" ] || fail "with ignore files above: expected [$EXPECTED], got [$(indexed_files "$REPO_NAME")]"
# A directory inside the work tree leaves out what the .gitignore of the root
# names; the one that rule names is indexed when it is given itself.
for CASE in "app=lib/util.py,main.py" "app/out=built.py"; do
    index "$REPO/services/${CASE%%=*}" "$REPO_NAME" --clean || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
    [ "$(indexed_files "$REPO_NAME")" = "${CASE#*=}" ] || fail "services/${CASE%%=*}: expected [${CASE#*=}], got [$(indexed_files "$REPO_NAME")]"
done
echo -e "${GREEN}✓ The same files are indexed with and without them, and the rules of the repository apply to its directories${NC}"

echo ""
echo "Test 28: --watch keeps every readable directory watched beside an unreadable one (#189)..."
REPO_NAME="lifecycle_watch_unreadable_e2e"
REPO="$(new_dir)"
UNREADABLE="$REPO/volumes/db"
mkdir -p "$UNREADABLE"
if [ "$(id -u)" = "0" ]; then
    echo -e "${YELLOW}- Skipped: root reads every directory${NC}"
else
    svc() { printf 'package qa;\n\npublic class Svc%s {\n    public int %s() { return 1; }\n}\n' "$1" "$2"; }
    for i in 1 2 3 4 5 6 7 8; do
        mkdir -p "$REPO/d$i/qa"
        svc "$i" alpha > "$REPO/d$i/qa/Svc$i.java"
    done
    chmod 000 "$UNREADABLE"
    WATCH_LOG="$WORK_ROOT/watch_unreadable.log"
    RUST_LOG=info KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" "$KNOT_INDEXER_BIN" --clean --watch > "$WATCH_LOG" 2>&1 &
    WATCH_PID=$!
    wait_for_watch_loop
    sleep 2
    grep -q "Not watching $UNREADABLE" "$WATCH_LOG" || fail "the unreadable directory is not reported" "$(cat "$WATCH_LOG")"
    # wait_for_methods <name> <count>: waits up to 30 s for the entities.
    wait_for_methods() {
        local count=""
        for _ in $(seq 1 60); do
            count=$(entity_count "$REPO_NAME" "e.name = '$1'")
            [ "$count" = "$2" ] && return 0
            sleep 0.5
        done
        fail "expected $2 $1 method(s) within 30 s, got $count" "$(tail -n 20 "$WATCH_LOG")"
    }
    # One directory at a time: a run indexes every change it finds, whichever
    # event started it.
    for i in 1 2 3 4 5 6 7 8; do
        svc "$i" beta > "$REPO/d$i/qa/Svc$i.java"
        wait_for_methods beta "$i"
    done
    # A directory added while watching, then a save inside it.
    mkdir -p "$REPO/added/qa"
    svc 9 gamma > "$REPO/added/qa/Svc9.java"
    wait_for_methods gamma 1
    svc 9 delta > "$REPO/added/qa/Svc9.java"
    wait_for_methods delta 1
    kill "$WATCH_PID" 2>/dev/null || true
    wait "$WATCH_PID" 2>/dev/null || true
    WATCH_PID=""
    chmod 755 "$UNREADABLE"
    echo -e "${GREEN}✓ A save in each directory, one added later included, is indexed${NC}"
fi

echo ""
echo "Test 29: a KNOT_FASTEMBED_CACHE_DIR starting with ~/ is below the home directory (#191)..."
REPO_NAME="lifecycle_tilde_cache_e2e"
REPO="$(new_dir)"
TILDE_HOME="$(new_dir)"
TILDE_CWD="$(new_dir)"
mkdir -p "$TILDE_HOME/.cache"
ln -s "$KNOT_FASTEMBED_CACHE_DIR" "$TILDE_HOME/.cache/models"
# As .env.example writes it: no shell expands the value.
printf 'KNOT_FASTEMBED_CACHE_DIR=~/.cache/models\n' > "$TILDE_HOME/.env"
printf 'def tilde_marker(x):\n    return x\n' > "$REPO/m.py"
(cd "$TILDE_CWD" && env -u KNOT_FASTEMBED_CACHE_DIR HOME="$TILDE_HOME" KNOT_CONFIG_DIR="$TILDE_HOME" \
    RUST_LOG=info "$KNOT_INDEXER_BIN" --repo-path "$REPO" --repo-name "$REPO_NAME" --clean > "$INDEX_LOG" 2>&1) \
    || fail "indexer failed" "$(tail -n 5 "$INDEX_LOG")"
grep -qF "in $TILDE_HOME/.cache/models" "$INDEX_LOG" || fail "the model is not read from the home directory" "$(grep fastembed "$INDEX_LOG")"
[ -z "$(ls -A "$TILDE_CWD")" ] || fail "the working directory got: $(ls -A "$TILDE_CWD")"
echo -e "${GREEN}✓ The model is read from \$HOME/.cache/models, and no ~ directory is created${NC}"

echo ""
echo "Test 30: a collection holding no vector of the repository is filled by the next run (#199)..."
REPO_NAME="lifecycle_lost_vectors_e2e"
REPO="$(new_dir)"
OTHER_COLLECTION="${QDRANT_COLLECTION}_other"
drop_other_collection() {
    curl -s -o /dev/null -X DELETE "$E2E_QDRANT_REST_URL/collections/$OTHER_COLLECTION"
}
drop_other_collection
printf 'def alpha_vectors():\n    return 1\n' > "$REPO/a.py"
printf 'def beta_vectors():\n    return alpha_vectors()\n' > "$REPO/b.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
for change in "last indexed into the Qdrant collection '$QDRANT_COLLECTION'" "holds none of its vectors"; do
    KNOT_QDRANT_COLLECTION="$OTHER_COLLECTION" index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
    grep -qF "$change" "$INDEX_LOG" && grep -q "indexing every file" "$INDEX_LOG" \
        || fail "expected a warning saying '$change'" "$(grep -E 'WARN|No files' "$INDEX_LOG")"
    [ "$(qdrant_count "$REPO_NAME" "$OTHER_COLLECTION")" = "2" ] \
        || fail "expected 2 points, got $(qdrant_count "$REPO_NAME" "$OTHER_COLLECTION")"
    KNOT_QDRANT_COLLECTION="$OTHER_COLLECTION" index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
    grep -q "No files changed" "$INDEX_LOG" || fail "the run after it had nothing to index" "$(cat "$INDEX_LOG")"
    drop_other_collection
done
# No entity, so no vector to miss.
printf '# only a comment\n' > "$REPO/a.py"
rm "$REPO/b.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
grep -q "No files changed" "$INDEX_LOG" || fail "a repository without entities is indexed again" "$(cat "$INDEX_LOG")"
echo -e "${GREEN}✓ A new collection and a deleted one get every vector back, once${NC}"

echo ""
echo "Test 31: what a failed run deleted is indexed again, whatever became of the files (#210)..."
REPO_NAME="lifecycle_failed_revert_e2e"
REPO="$(new_dir)"
BLOCKED_CACHE="$(new_dir)/file"
touch "$BLOCKED_CACHE"
failing_run() { # [indexer args...]
    if KNOT_FASTEMBED_CACHE_DIR="$BLOCKED_CACHE" index "$REPO" "$REPO_NAME" "$@"; then
        fail "a run without its model was expected to fail" "$(cat "$INDEX_LOG")"
    fi
}
expect_files() { # <files> <what>
    index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
    [ "$(indexed_files "$REPO_NAME")" = "$1" ] || fail "$2: expected [$1], got [$(indexed_files "$REPO_NAME")]" "$(cat "$INDEX_LOG")"
}
printf 'def helper():\n    return 1\n' > "$REPO/b.py"
printf 'def other():\n    return 2\n' > "$REPO/c.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
# Edited, then reverted.
printf 'def helper():\n    return 100\n' > "$REPO/b.py"
failing_run
printf 'def helper():\n    return 1\n' > "$REPO/b.py"
expect_files "b.py,c.py" "an edit reverted"
index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
grep -q "No files changed" "$INDEX_LOG" || fail "the run after it had nothing to index" "$(cat "$INDEX_LOG")"
# Deleted, then restored. The run fails for the file added with it.
rm "$REPO/b.py"
printf 'def late():\n    return 3\n' > "$REPO/late.py"
failing_run
printf 'def helper():\n    return 1\n' > "$REPO/b.py"
rm "$REPO/late.py"
expect_files "b.py,c.py" "a deletion undone"
echo -e "${GREEN}✓ A file edited or deleted during a failed run, then as it was, is in the index${NC}"

echo ""
echo "Test 32: the last file deleted leaves the index when the databases are others (#214)..."
REPO_NAME="lifecycle_empty_switch_e2e"
REPO="$(new_dir)"
printf 'def alpha():\n    return 1\n' > "$REPO/a.py"
index "$REPO" "$REPO_NAME" --clean || fail "indexer failed" "$(cat "$INDEX_LOG")"
rm "$REPO/a.py"
for run in first second; do
    KNOT_QDRANT_COLLECTION="$OTHER_COLLECTION" index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
    [ "$(entity_count "$REPO_NAME" "true")" = "0" ] || fail "a.py is still in the index after the $run run" "$(cat "$INDEX_LOG")"
done
drop_other_collection
echo -e "${GREEN}✓ The run into another collection removes what a deleted file declared${NC}"

echo ""
echo "Test 33: knot loads the embedding model for search alone (#215)..."
for command in repos "files -r $REPO_NAME" "deps $REPO_NAME" "callers alpha -r $REPO_NAME" "explore a.py -r $REPO_NAME"; do
    # shellcheck disable=SC2086
    KNOT_FASTEMBED_CACHE_DIR="$BLOCKED_CACHE" KNOT_QDRANT_URL="http://127.0.0.1:1" "$KNOT_CLI_BIN" $command > "$INDEX_LOG" 2>&1 \
        || fail "knot $command needs the model or Qdrant" "$(tail -n 5 "$INDEX_LOG")"
done
if KNOT_FASTEMBED_CACHE_DIR="$BLOCKED_CACHE" "$KNOT_CLI_BIN" search alpha > "$INDEX_LOG" 2>&1; then
    fail "knot search was expected to need the model" "$(cat "$INDEX_LOG")"
fi
echo -e "${GREEN}✓ repos, files, deps, callers and explore run without a model nor Qdrant${NC}"

echo ""
echo "Test 34: several first runs share a Qdrant collection that does not exist yet (#241)..."
SHARED_COLLECTION="${QDRANT_COLLECTION}_shared"
curl -s -o /dev/null -X DELETE "$E2E_QDRANT_REST_URL/collections/$SHARED_COLLECTION"
SHARED_PIDS=()
SHARED_LOGS="$(new_dir)"
for i in 1 2 3 4; do
    REPO="$(new_dir)"
    printf 'def shared_%s():\n    return 1\n' "$i" > "$REPO/a.py"
    KNOT_QDRANT_COLLECTION="$SHARED_COLLECTION" KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="lifecycle_shared_${i}_e2e" \
        "$KNOT_INDEXER_BIN" --clean > "$SHARED_LOGS/$i" 2>&1 &
    SHARED_PIDS+=($!)
done
for i in 1 2 3 4; do
    wait "${SHARED_PIDS[$((i - 1))]}" || fail "run $i failed" "$(cat "$SHARED_LOGS/$i")"
    [ "$(qdrant_count "lifecycle_shared_${i}_e2e" "$SHARED_COLLECTION")" = "1" ] || fail "run $i left no vector"
done
curl -s -o /dev/null -X DELETE "$E2E_QDRANT_REST_URL/collections/$SHARED_COLLECTION"
echo -e "${GREEN}✓ The run that creates it second uses it${NC}"

echo ""
echo "Test 35: the runs of a directory wait for one another (#290)..."
REPO_NAME="lifecycle_overlap_e2e"
REPO="$(new_dir)"
FIRST_LOG="$WORK_ROOT/overlap_first.log"
SECOND_LOG="$WORK_ROOT/overlap_second.log"
for f in $(seq 1 40); do
    for part in 1 2 3; do printf 'def part_%s_%s():\n    return %s\n' "$f" "$part" "$part"; done > "$REPO/m$f.py"
done
# start_run <log> [args...]: a run in the background, whose PID is $!.
start_run() {
    : > "$1"
    RUST_LOG=info KNOT_BATCH_SIZE=16 KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
        "$KNOT_INDEXER_BIN" "${@:2}" >> "$1" 2>&1 &
}
# wait_for_line <pid> <log> <text>: waits until the run logs a text.
wait_for_line() {
    for _ in $(seq 1 1200); do
        grep -qF "$3" "$2" && return 0
        kill -0 "$1" 2>/dev/null || fail "the run ended before it logged '$3'" "$(cat "$2")"
        sleep 0.05
    done
    fail "the run did not log '$3'" "$(cat "$2")"
}
# While a run is paused after its first batch, another one starts.
for second in --clean ""; do
    rm -f "$REPO/.knot/index_state.json"
    start_run "$FIRST_LOG"
    FIRST_PID=$!
    wait_for_line "$FIRST_PID" "$FIRST_LOG" "[Progress] [$REPO_NAME] entities"
    kill -STOP "$FIRST_PID"
    # shellcheck disable=SC2086
    start_run "$SECOND_LOG" $second
    SECOND_PID=$!
    wait_for_line "$SECOND_PID" "$SECOND_LOG" "Another run is indexing $REPO: waiting for it to end"
    sleep 1
    [ "$(entity_count "$REPO_NAME")" -gt 0 ] || fail "the second run did not wait for the first one" "$(cat "$SECOND_LOG")"
    if [ -n "$second" ]; then
        kill -KILL "$SECOND_PID"
        wait "$SECOND_PID" 2>/dev/null || true
    fi
    kill -CONT "$FIRST_PID"
    wait "$FIRST_PID" || fail "the first run failed" "$(cat "$FIRST_LOG")"
    if [ -z "$second" ]; then
        wait "$SECOND_PID" || fail "the second run failed" "$(cat "$SECOND_LOG")"
        grep -q "No files changed" "$SECOND_LOG" || fail "the second run indexed the files again" "$(cat "$SECOND_LOG")"
    fi
    FIRST_PID=""
    SECOND_PID=""
    index "$REPO" "$REPO_NAME" || fail "indexer failed" "$(cat "$INDEX_LOG")"
    grep -q "No files changed" "$INDEX_LOG" || fail "a plain run found files to index" "$(cat "$INDEX_LOG")"
    [ "$(entity_count "$REPO_NAME")" = "120" ] || fail "expected 120 entities, got $(entity_count "$REPO_NAME")"
done
# A watcher is idle while a --clean run fails after its wipe.
WATCH_LOG="$WORK_ROOT/overlap_watch.log"
start_run "$WATCH_LOG" --watch
WATCH_PID=$!
wait_for_watch_loop
failing_run --clean
[ "$(entity_count "$REPO_NAME")" = "0" ] || fail "the failed --clean run did not wipe the repository"
printf 'def part_extra():\n    return 0\n' >> "$REPO/m1.py"
for _ in $(seq 1 120); do
    [ "$(entity_count "$REPO_NAME")" = "121" ] && break
    sleep 0.5
done
[ "$(entity_count "$REPO_NAME")" = "121" ] \
    || fail "the watcher indexed $(entity_count "$REPO_NAME") entities of 121" "$(tail -n 20 "$WATCH_LOG")"
kill "$WATCH_PID" 2>/dev/null || true
wait "$WATCH_PID" 2>/dev/null || true
WATCH_PID=""
echo -e "${GREEN}✓ The second run waits, then has nothing to do; stopped, it takes nothing away. A watcher sees the wipe of another run${NC}"

echo ""
echo "Test 36: a name too long for the indexes of Neo4j is shortened (#291)..."
REPO_NAME="lifecycle_long_names_e2e"
REPO="$(new_dir)"
long_name() { head -c "$1" /dev/zero | tr '\0' "$2"; }
printf "import { %s } from './generated';\n" "$(long_name 9000 g)" > "$REPO/ok.ts"
printf 'export function ok() { return %s(); }\n' "$(long_name 9000 g)" >> "$REPO/ok.ts"
printf 'export function %s() { return 1; }\n' "$(long_name 9000 g)" > "$REPO/generated.ts"
printf '# %s\n' "$(long_name 9000 a)" > "$REPO/notes.md"
printf '# %sb\n# %sc\n' "$(long_name 40000 a)" "$(long_name 40000 a)" > "$REPO/essay.md"
printf '{"name": "%s", "version": "1.0.0"}\n' "$(long_name 9000 p)" > "$REPO/package.json"
{
    printf 'class Api {\n    static final String D0 = "/abc";\n'
    for i in $(seq 0 12); do printf '    static final String D%s = D%s + D%s;\n' "$((i + 1))" "$i" "$i"; done
    printf '    @GetMapping(D13) void a() {}\n}\n'
} > "$REPO/Api.java"
index "$REPO" "$REPO_NAME" || fail "a long name stops the run" "$(sed -n '/^Error/,$p' "$INDEX_LOG" | cut -c1-600)"
for file in Api.java:16 essay.md:1 generated.ts:1 notes.md:1 package.json:1; do
    grep -qE "WARN.* $file: name too long to index, shortened" "$INDEX_LOG" \
        || fail "no warning names $file" "$(grep WARN "$INDEX_LOG" | cut -c1-300)"
done
[ "$(indexed_files "$REPO_NAME")" = "Api.java,essay.md,generated.ts,notes.md,ok.ts,package.json" ] \
    || fail "the index lacks a file: $(indexed_files "$REPO_NAME")"
# The two headings that differ after 40,000 characters are two.
[ "$(entity_count "$REPO_NAME" "e.file_path = 'essay.md' AND e.kind = 'markdown_section'")" = "2" ] \
    || fail "expected the two headings of essay.md"
# A function is still called by its name.
LONG_CALLERS=$(neo4j_query_value "MATCH (c:Entity {repo_name: '$REPO_NAME'})-[:CALLS]->(t {file_path: 'generated.ts'}) RETURN collect(c.name)")
[[ "$LONG_CALLERS" == *ok* ]] || fail "expected the call of the long function, got $LONG_CALLERS"
[[ "$(scratch_callers "$(long_name 9000 g)" "$REPO_NAME")" == *ok* ]] || fail "knot callers does not know the name as it is written"
index "$REPO" "$REPO_NAME" || fail "the second run failed" "$(cut -c1-300 "$INDEX_LOG")"
grep -q "No files changed" "$INDEX_LOG" || fail "the second run found files to index" "$(cut -c1-300 "$INDEX_LOG")"
echo -e "${GREEN}✓ Every file is indexed, and a warning names those with a shortened name${NC}"

# write_tree <dir> <type> <package>: in five languages, a type of that name with
# a method, the code using them, and another type with a method of that name.
write_tree() {
    local dir="$1/src" type=$2 package=$3 namespace=${3//./::}
    mkdir -p "$dir"
    cat > "$dir/long.ts" <<EOF
export class $type {
  helper() { return 1; }
  run() { return this.helper(); }
}
export function made(): $type { return new $type(); }
EOF
    cat > "$dir/app.ts" <<EOF
import { $type, made } from './long';
export function given(it: $type) { return it.helper(); }
export function kept() { const it = made(); return it.helper(); }
export class Child extends $type { own() { return this.helper(); } }
EOF
    echo 'export class Short { helper() { return 2; } }' > "$dir/short.ts"
    cat > "$dir/long.java" <<EOF
package $package;
class $type {
    int helper() { return 1; }
    int run() { return this.helper(); }
}
EOF
    cat > "$dir/app.java" <<EOF
package qa.app;
import $package.$type;
class App { int given($type it) { return it.helper(); } }
class Child extends $type {
    int helper() { return super.helper(); }
}
EOF
    printf 'package %s;\nclass Short { int helper() { return 2; } }\n' "$package" > "$dir/short.java"
    cat > "$dir/long.py" <<EOF
class $type:
    def helper(self):
        return 1
    def run(self):
        return self.helper()
EOF
    cat > "$dir/app.py" <<EOF
from src.long import $type
def given(it: $type):
    return it.helper()
class Child($type):
    def own(self):
        return self.helper()
EOF
    printf 'class Short:\n    def helper(self):\n        return 2\n' > "$dir/short.py"
    printf '[package]\nname = "qa"\n' > "$1/Cargo.toml"
    printf 'mod app;\nmod long;\nmod short;\n' > "$dir/lib.rs"
    cat > "$dir/long.rs" <<EOF
pub struct $type;
impl $type {
    pub fn helper(&self) -> u8 { 1 }
    pub fn run(&self) -> u8 { self.helper() }
}
EOF
    cat > "$dir/app.rs" <<EOF
use crate::long::$type;
pub fn given(it: &$type) -> u8 { it.helper() }
impl $type { pub fn more(&self) -> u8 { self.helper() } }
EOF
    printf 'pub struct Short;\nimpl Short { pub fn helper(&self) -> u8 { 2 } }\n' > "$dir/short.rs"
    cat > "$dir/long.hpp" <<EOF
namespace $namespace {
class $type {
public:
    int helper() { return 1; }
    int run() { return this->helper(); }
};
}
EOF
    cat > "$dir/app.cpp" <<EOF
#include "long.hpp"
int given($namespace::$type &it) { return it.helper(); }
class Child : public $namespace::$type { int own() { return helper(); } };
EOF
    echo 'class Short { public: int helper() { return 2; } };' > "$dir/short.hpp"
}
# The edges of repository $1, by the lines they join: its names aside.
placed_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: '$1'})-[r]->(b:Entity) WITH a.file_path + ':' + a.start_line + ' ' + type(r) + ' ' + b.file_path + ':' + b.start_line AS x RETURN x ORDER BY x"
}
REPO="$(new_dir)"
write_tree "$REPO" Klass qa
scratch_index "$REPO" lifecycle_short_names_e2e --clean
SHORT_EDGES="$(placed_edges lifecycle_short_names_e2e)"
HELPER_CALLS=$(tr ',' '\n' <<< "$SHORT_EDGES" | grep -cE '^src/(app|long)\.\S+ CALLS src/long\.(ts:2|java:3|py:2|rs:3|hpp:4)$' || true)
[ "$HELPER_CALLS" = "16" ] || fail "expected 16 calls of a helper, got $HELPER_CALLS" "$SHORT_EDGES"
# 90 names of 99 bytes and a dot: none of them is long, their path is.
LONG_PACKAGE="$(for i in $(seq 10 99); do printf 'p%s%s.' "$i" "$(long_name 96 a)"; done)"
for long in "$(long_name 9000 G) qa" "Klass ${LONG_PACKAGE%.}"; do
    REPO="$(new_dir)"
    read -r TYPE PACKAGE <<< "$long"
    write_tree "$REPO" "$TYPE" "$PACKAGE"
    WHAT="a type of ${#TYPE} bytes in a package of ${#PACKAGE}"
    scratch_index "$REPO" "$REPO_NAME" --clean
    scratch_expect "$(placed_edges "$REPO_NAME")" "$SHORT_EDGES" "$WHAT, after a full run"
    for edited in long app; do
        for file in "$REPO/src/$edited".*; do
            case "$file" in
                *.py) echo '# touched' >> "$file" ;;
                *) echo '// touched' >> "$file" ;;
            esac
        done
        scratch_index "$REPO" "$REPO_NAME"
        scratch_expect "$(placed_edges "$REPO_NAME")" "$SHORT_EDGES" "$WHAT, after the $edited files alone"
    done
done
echo -e "${GREEN}✓ What refers to a shortened name is bound as under a short one, in every run${NC}"

# with_env_file <file> <command...>: runs a program with the settings of a
# .env file and what the command sets, those of this script aside. The ports of
# the databases are closed: the settings are read before they are contacted.
with_env_file() {
    local dir
    dir="$(new_dir)"
    cp "$1" "$dir/.env"
    env -i PATH="$PATH" HOME="$HOME" KNOT_CONFIG_DIR="$dir" KNOT_REPO_PATH="$REPO" \
        KNOT_NEO4J_URI=bolt://127.0.0.1:1 KNOT_QDRANT_URL=http://127.0.0.1:1 "${@:2}" < /dev/null > "$INDEX_LOG" 2>&1 || true
}

echo ""
echo "Test 37: the BGE runbook works with the .env.example of the README (#292)..."
REPO="$(new_dir)"
printf 'def runbook():\n    return 1\n' > "$REPO/a.py"
with_env_file "$PROJECT_ROOT/.env.example" KNOT_EMBED_MODEL=BGEBaseENV15 "$KNOT_INDEXER_BIN" --clean
grep -qE "Qdrant +: .* / knot_entities_bge768$" "$INDEX_LOG" || fail "the runbook does not reach its collection" "$(cat "$INDEX_LOG")"
with_env_file "$PROJECT_ROOT/.env.example" "$KNOT_INDEXER_BIN" --clean
grep -qE "Qdrant +: .* / knot_entities$" "$INDEX_LOG" || fail "the default model does not use knot_entities" "$(cat "$INDEX_LOG")"
echo -e "${GREEN}✓ Each model gets its own collection, with no setting to remove${NC}"

echo ""
echo "Test 38: RUST_LOG is read from the .env file (#293)..."
ENV_FILE="$WORK_ROOT/log_level.env"
# expect_info <yes|no> <RUST_LOG of the file> <command...>
expect_info() {
    local expected=$1 found=no
    printf 'KNOT_NEO4J_PASSWORD=x\n%s\n' "$2" > "$ENV_FILE"
    with_env_file "$ENV_FILE" "${@:3}"
    ! grep -q " INFO" "$INDEX_LOG" || found=yes
    [ "$found" = "$expected" ] || fail "'$2' in the file, ${*:3}: INFO lines $found, expected $expected" "$(cat "$INDEX_LOG")"
}
expect_info no "" "$KNOT_CLI_BIN" embed-model
expect_info yes "RUST_LOG=info" "$KNOT_CLI_BIN" embed-model
expect_info no "RUST_LOG=info" RUST_LOG=error "$KNOT_CLI_BIN" embed-model
expect_info yes "" "$KNOT_INDEXER_BIN"
grep -q "Loaded env from" "$INDEX_LOG" || fail "the .env file read is not logged" "$(cat "$INDEX_LOG")"
expect_info no "RUST_LOG=error" "$KNOT_INDEXER_BIN"
expect_info yes "" "$KNOT_MCP_BIN" --dry-run
expect_info no "RUST_LOG=error" "$KNOT_MCP_BIN" --dry-run
echo -e "${GREEN}✓ The three programs take their level from it, unless the shell sets one${NC}"

echo ""
echo "Test 40: a cut model download goes on, and one over a private CA works with it (#319)..."
if command -v python3 > /dev/null 2>&1 && command -v openssl > /dev/null 2>&1; then
    REPO_NAME="lifecycle_download_e2e"
    REPO="$(new_dir)"
    HUB_DIR="$(new_dir)"
    HUB_LOG="$HUB_DIR/requests"
    # The cache the other tests filled.
    MODELS="${HF_HOME:-$KNOT_FASTEMBED_CACHE_DIR}"
    MINILM="models--Qdrant--all-MiniLM-L6-v2-onnx"
    MODEL_FILE="$MINILM/snapshots/$(cat "$MODELS/$MINILM/refs/main")/model.onnx"
    printf 'def downloaded():\n    return 1\n' > "$REPO/a.py"
    # A run that downloads its model from a hub of its own: download <hub option...> -- [VAR=value...]
    download() {
        local options=() port scheme=http code=0
        while [ "$1" != -- ]; do options+=("$1"); shift; done
        shift
        [[ " ${options[*]} " != *" --cert "* ]] || scheme=https
        rm -rf "$HUB_DIR/cache" "$HUB_LOG" "$HUB_DIR/port"
        python3 "$SCRIPT_DIR/lib/model_hub.py" "$MODELS" "$HUB_LOG" "${options[@]}" > "$HUB_DIR/port" &
        HUB_PID=$!
        for _ in $(seq 100); do [ ! -s "$HUB_DIR/port" ] || break; sleep 0.1; done
        port=$(cat "$HUB_DIR/port")
        env -u HF_HOME -u SSL_CERT_FILE -u KNOT_CUSTOM_CA_CERTS -u http_proxy -u https_proxy -u all_proxy \
            -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY "$@" HF_ENDPOINT="$scheme://localhost:$port" \
            RUST_LOG=info KNOT_FASTEMBED_CACHE_DIR="$HUB_DIR/cache" KNOT_REPO_PATH="$REPO" KNOT_REPO_NAME="$REPO_NAME" \
            "$KNOT_INDEXER_BIN" --clean > "$INDEX_LOG" 2>&1 || code=$?
        kill "$HUB_PID" 2>/dev/null || true
        wait "$HUB_PID" 2>/dev/null || true
        HUB_PID=""
        return $code
    }
    expect_model() { # <what>
        cmp -s "$HUB_DIR/cache/$MODEL_FILE" "$MODELS/$MODEL_FILE" \
            || fail "$1: the model is not the one the server has" "$(cat "$HUB_LOG")"
        [ "$(entity_count "$REPO_NAME")" = "1" ] || fail "$1: nothing was indexed" "$(cat "$INDEX_LOG")"
    }
    download --cut model.onnx -- || fail "a download cut once: the run failed" "$(tail -n 8 "$INDEX_LOG")"
    grep -qE '^206 bytes=[1-9][0-9]*- .*/model.onnx$' "$HUB_LOG" \
        || fail "the download did not go on from where it was cut" "$(cat "$HUB_LOG")"
    expect_model "a download cut once"
    echo -e "${GREEN}✓ The model is whole after a cut${NC}"

    # macOS reads the certificates of its own store alone.
    if [ "$(uname)" = Linux ]; then
        (
            cd "$HUB_DIR"
            printf 'subjectAltName=DNS:localhost\n' > names
            openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Private CA" -keyout ca.key -out ca.pem
            openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout hub.key -out hub.csr
            openssl x509 -req -days 2 -in hub.csr -CA ca.pem -CAkey ca.key -CAcreateserial -extfile names -out hub.pem
        ) > "$INDEX_LOG" 2>&1 || fail "no certificates" "$(cat "$INDEX_LOG")"
        PRIVATE_HUB=(--cert "$HUB_DIR/hub.pem" --key "$HUB_DIR/hub.key")
        if download "${PRIVATE_HUB[@]}" --; then
            fail "the certificate of an unknown CA was trusted" "$(cat "$INDEX_LOG")"
        fi
        grep -q "set KNOT_CUSTOM_CA_CERTS" "$INDEX_LOG" || fail "the error does not name the setting" "$(tail -n 8 "$INDEX_LOG")"
        download "${PRIVATE_HUB[@]}" --cut model.onnx -- KNOT_CUSTOM_CA_CERTS="$HUB_DIR/ca.pem" \
            || fail "a download with KNOT_CUSTOM_CA_CERTS: the run failed" "$(tail -n 8 "$INDEX_LOG")"
        expect_model "a download with KNOT_CUSTOM_CA_CERTS"
        echo -e "${GREEN}✓ A private CA is trusted once it is given, and a cut does not stop that download either${NC}"
    fi
else
    echo -e "${YELLOW}! python3 or openssl is not installed: downloads not tested${NC}"
fi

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
echo "  ✓ Files deleted or edited during a run are handled on the next one (#66)"
echo "  ✓ An unreadable state file leads to a full index (#70)"
echo "  ✓ --watch follows moved and renamed directories (#69)"
echo "  ✓ Paths under a symlinked root and quoted filenames resolve (#71)"
echo "  ✓ Absolute globs and deleted files resolve against the CWD (#128)"
echo "  ✓ The root itself restricts neither files nor search (#255)"
echo "  ✓ A path under the CWD is none of a checkout elsewhere (#266)"
echo "  ✓ An unreadable source file is skipped, the other changes indexed (#73), and not re-run while unreadable (#82)"
echo "  ✓ --watch indexes a file saved during its initial run (#77)"
echo "  ✓ Nothing from a gitignored file reaches the index (#85)"
echo "  ✓ Nothing read through a symlink reaches the index (#86)"
echo "  ✓ Directory links to the root do not stall a Rust repository (#87)"
echo "  ✓ Directory.Packages.props is read neither through a symlink nor when gitignored (#94)"
echo "  ✓ Rust crates are discovered once per run, from discovered manifests (#95)"
echo "  ✓ --watch reads an edited Directory.Packages.props anew (#99)"
echo "  ✓ --clean empties a repository with no supported file left (#117)"
echo "  ✓ A missing or non-directory --repo-path stops the run (#121)"
echo "  ✓ knot and knot-mcp report configuration errors without a panic (#120)"
echo "  ✓ [Progress] gives each stage its own percentage and counts entities once written (#124)"
echo "  ✓ knot exits quietly when the reader of its output has gone (#168)"
echo "  ✓ A tree without .git follows its own .gitignore files (#188)"
echo "  ✓ No ignore file above a git work tree counts (#295)"
echo "  ✓ --watch keeps every readable directory watched beside an unreadable one (#189)"
echo "  ✓ KNOT_FASTEMBED_CACHE_DIR=~/… is below the home directory (#191)"
echo "  ✓ A new or deleted Qdrant collection is filled by the next run (#199)"
echo "  ✓ What a failed run deleted is indexed again by the next one (#210)"
echo "  ✓ The last file deleted leaves the index when the databases are others (#214)"
echo "  ✓ knot loads the embedding model for search alone (#215)"
echo "  ✓ Several first runs share a new Qdrant collection (#241)"
echo "  ✓ The runs of a directory wait for one another (#290)"
echo "  ✓ A name too long for Neo4j is shortened, the rest indexed (#291), and is one name for what refers to it (#305)"
echo "  ✓ The BGE runbook works with the shipped .env.example (#292)"
echo "  ✓ RUST_LOG is read from the .env file (#293)"
echo "  ✓ A cut model download goes on, and one over a private CA works with it (#319)"
echo ""

exit 0
