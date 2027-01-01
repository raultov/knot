#!/usr/bin/env bash
# benchmark_e2e.sh — Time and peak memory of full indexes, with one build of
# knot-indexer against another (issue #312).
#
# Both builds index the same trees into the same databases, started once, and
# take turns: base, new, new, base... A change of the load of the machine then
# falls on both. Every run is a full index, under a repository name of its own.
# scripts/compare_perf_metrics.sh tells from the metrics whether the new build
# is slower.
#
# Usage:
#   ./tests/benchmark_e2e.sh [--base <dir>] [--focus <suite>] [--output-dir <dir>]
#
# Options:
#   --base <dir>        Directory of the knot-indexer to compare with. Without
#                       it one build is measured and nothing is compared
#   --focus <suite>     Only measure this suite
#   --output-dir <dir>  Directory for metrics.json and the log of each run
#                       (default: /tmp/perf_results)
#
# Suites:
#   rust, java, kotlin, python   The E2E fixtures of the language: a run of a few
#                                seconds
#   knot                         A part of knot's own sources and docs, about 1,250
#                                entities: a run long enough for a slowdown to
#                                stand out from the noise
#
# Environment variables:
#   PERF_ROUNDS                    Runs of each build on each suite (default: 3)
#   KNOT_BIN_DIR, KNOT_SKIP_BUILD  The build to measure: see tests/lib/knot_bins.sh
#
# Requirements: docker, jq, GNU time

set -euo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$TESTS_DIR")"
SUITES=(rust java kotlin python knot)
ROUNDS="${PERF_ROUNDS:-3}"
OUTPUT_DIR="/tmp/perf_results"
BASE_DIR=""

fail() {
    echo "ERROR: $1" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --base) BASE_DIR="$2" ;;
        --focus)
            [[ " ${SUITES[*]} " == *" $2 "* ]] || fail "no suite '$2': there are ${SUITES[*]}"
            SUITES=("$2")
            ;;
        --output-dir) OUTPUT_DIR="$2" ;;
        *) fail "unknown option '$1'" ;;
    esac
    shift 2
done

GNU_TIME=$(command -v gtime || command -v /usr/bin/time) \
    || fail "GNU time is required (sudo apt-get install time, or brew install gnu-time)"

# knot's default options and databases of its own, whatever the shell of the
# developer exports: KNOT_BATCH_SIZE alone changes the time and the memory.
for variable in ${!KNOT_*}; do
    case "$variable" in
        KNOT_BIN_DIR | KNOT_SKIP_BUILD | KNOT_FASTEMBED_CACHE_DIR | KNOT_CUSTOM_CA_CERTS) ;;
        *) unset "$variable" ;;
    esac
done
# shellcheck source=lib/e2e_db.sh
source "$TESTS_DIR/lib/e2e_db.sh"

# Now that no other run of this checkout is going on: if this one fails, the
# metrics of an earlier one are not compared in its place.
mkdir -p "$OUTPUT_DIR"
METRICS="$OUTPUT_DIR/metrics.json"
rm -f "$METRICS"

# shellcheck source=lib/knot_bins.sh
source "$TESTS_DIR/lib/knot_bins.sh"
knot_build_bins

WORK_DIR=$(mktemp -d)
cleanup() {
    e2e_db_down_all 2>/dev/null
    rm -rf "$WORK_DIR"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

export KNOT_NEO4J_URI="$E2E_NEO4J_URI" KNOT_NEO4J_USER="neo4j" KNOT_NEO4J_PASSWORD="e2e_test_password"
export KNOT_QDRANT_URL="$E2E_QDRANT_URL"
export KNOT_FASTEMBED_CACHE_DIR="${KNOT_FASTEMBED_CACHE_DIR:-$HOME/.cache/knot/fastembed_cache}"
export KNOT_CONFIG_DIR="$WORK_DIR" # not the .env of the developer
export RUST_LOG=info

new_version=$("$KNOT_INDEXER_BIN" --version)
base_version="none"
[ -z "$BASE_DIR" ] || base_version=$("$BASE_DIR/knot-indexer" --version)
echo "new:  $new_version in $KNOT_BIN_DIR"
echo "base: $base_version${BASE_DIR:+ in $BASE_DIR}"

# write_tree <suite> <dir>: what the suite indexes, as the commit has it.
write_tree() {
    mkdir "$2"
    case "$1" in
        warmup) git -C "$PROJECT_ROOT" archive HEAD:tests/testing_files rust java kotlin python ;;
        knot) git -C "$PROJECT_ROOT" archive HEAD \
            Cargo.toml src/lib.rs src/bin src/db src/mcp_tools src/models docs/agent-skills ;;
        *) git -C "$PROJECT_ROOT" archive "HEAD:tests/testing_files/$1" ;;
    esac | tar -x -C "$2"
}

# index <build> <tree> <name>: index the tree in full as repository <name> and
# print the metrics of the run.
index() {
    local bin_dir="$KNOT_BIN_DIR" log="$OUTPUT_DIR/$3.log" entities
    [ "$1" = new ] || bin_dir="$BASE_DIR"
    rm -rf "$2/.knot"
    KNOT_REPO_PATH="$2" KNOT_REPO_NAME="$3" "$GNU_TIME" -f '{"time_s": %e, "kib": %M}' -o "$WORK_DIR/usage" \
        "$bin_dir/knot-indexer" > "$log" 2>&1 || { tail -20 "$log" >&2; fail "$3: knot-indexer failed ($log)"; }
    entities=$(sed -n 's/.*Indexing complete: \([0-9]*\) entities.*/\1/p' "$log")
    [ "${entities:-0}" -gt 0 ] || fail "$3: the log tells of no entity indexed ($log)"
    jq -c --argjson entities "$entities" '{time_s, memory_mib: (.kib / 1024 | round), entities: $entities}' "$WORK_DIR/usage"
}

echo "Starting the databases..."
e2e_db_down_all 2>/dev/null
docker compose -f "$TESTS_DIR/docker-compose.e2e.yml" up -d --wait --quiet-pull

# Every suite is named before it runs: one that has no run is not forgotten.
jq -n --arg commit "$(git -C "$PROJECT_ROOT" rev-parse --short HEAD)" --argjson cpus "$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN)" \
    --arg base "$base_version" --arg new "$new_version" \
    '{commit: $commit, cpus: $cpus, builds: {base: $base, new: $new}, suites: ($ARGS.positional | map({(.): []}) | add)}' \
    --args "${SUITES[@]}" > "$METRICS"

# Not counted: Neo4j is slower the first time it sees the queries of a language,
# and a build may have to download its model.
echo "Warming up..."
write_tree warmup "$WORK_DIR/warmup"
for build in ${BASE_DIR:+base} new; do
    index "$build" "$WORK_DIR/warmup" "warmup_$build" > /dev/null
done

for suite in "${SUITES[@]}"; do
    write_tree "$suite" "$WORK_DIR/$suite"
    for ((round = 1; round <= ROUNDS; round++)); do
        turns="${BASE_DIR:+base} new"
        [ $((round % 2)) -eq 1 ] || turns="new ${BASE_DIR:+base}"
        for build in $turns; do
            run=$(index "$build" "$WORK_DIR/$suite" "${suite}_${round}_$build")
            echo "$suite, round $round, $build: $run"
            jq --arg suite "$suite" --argjson round "$round" --arg build "$build" --argjson run "$run" \
                '.suites[$suite] += [{round: $round, build: $build} + $run]' "$METRICS" > "$WORK_DIR/metrics.json"
            mv "$WORK_DIR/metrics.json" "$METRICS"
        done
    done
done

echo "Metrics and logs in $OUTPUT_DIR"
if [ -z "$BASE_DIR" ]; then
    echo "Nothing was compared: one build was measured, and --base <dir> gives the other."
fi
