#!/usr/bin/env bash
# What scripts/compare_perf_metrics.sh says of metrics written by hand: a build
# within the tolerances passes, and nothing else does (issue #312). No database
# or build needed; tests/lint_e2e_scripts.sh runs it.
#
# Usage: ./tests/test_compare_perf_metrics.sh

set -uo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK_DIR=$(mktemp -d)
trap 'rm -rf "$WORK_DIR"' EXIT
status=0

# runs <round>...: the runs of a suite. A round is "<s> <MiB> <s> <MiB>", the
# base's and the new build's.
runs() {
    jq -cn '[$ARGS.positional | to_entries[] | .key as $round | (.value | split(" ") | map(tonumber)) as $run
        | {round: $round, build: "base", time_s: $run[0], memory_mib: $run[1], entities: 100},
          {round: $round, build: "new", time_s: $run[2], memory_mib: $run[3], entities: 120}]' --args "$@"
}

# expect <exit code> <words of the output> <case> [suites]: compare those
# suites, or what the directory holds already.
expect() {
    local output code=0
    [ $# -lt 4 ] || printf '{"commit": "abc", "cpus": 4, "builds": {"base": "1.0", "new": "1.1"}, "suites": %s}' "$4" \
        > "$WORK_DIR/metrics.json"
    output=$("$PROJECT_ROOT/scripts/compare_perf_metrics.sh" "$WORK_DIR" 2>&1) || code=$?
    if [ "$code" -ne "$1" ] || ! grep -q -- "$2" <<<"$output"; then
        echo "✗ $3: expected exit $1 and \"$2\", got exit $code and:" >&2
        echo "$output" >&2
        status=1
    fi
}

same=$(runs "20 1000 20.1 1005" "20 1000 19.9 995" "20 1000 20.05 1000")
slower=$(runs "20 1000 40 1000" "20 1000 41 1000" "20 1000 20 1000")
larger=$(runs "20 1000 20 3000" "20 1000 20 3100" "20 1000 20 1000")

expect 2 "NOT COMPARED" "an empty directory"
expect 0 "PASS" "two suites within the tolerances" "{\"java\": $same, \"knot\": $same}"
expect 0 "PASS" "a faster build that takes less memory" "{\"knot\": $(runs "40 3000 20 1000")}"
expect 1 "^knot .* slower$" "a slower suite among others" "{\"java\": $same, \"knot\": $slower}"
expect 1 "^knot .* more memory$" "a suite that takes more memory" "{\"knot\": $larger, \"java\": $same}"
expect 0 "PASS" "one slow round of three" "{\"knot\": $(runs "20 1000 60 5000" "20 1000 20 1000" "20 1000 20 1000")}"
# The runs of a round are compared with each other: the machine was busier in the last two.
expect 1 "^knot .* slower$" "a build slower in each round" "{\"knot\": $(runs "10 1000 20 1000" "30 1000 60 1000" "40 1000 80 1000")}"
expect 0 "PASS" "a short suite, over the percentages alone" "{\"rust\": $(runs "0.1 10 0.15 15")}"
expect 1 "100 *120" "the entities of both builds" "{\"knot\": $slower}"
expect 2 "NOT COMPARED: java" "a suite without runs" "{\"java\": [], \"knot\": $same}"
expect 2 "NOT COMPARED: java" "a suite without runs beside a slower one" "{\"java\": [], \"knot\": $slower}"
expect 2 "NOT COMPARED: knot" "one build alone" "{\"knot\": $(jq -c 'map(select(.build == "new"))' <<<"$same")}"
expect 2 "NOT COMPARED: knot" "a round without its new build" "{\"knot\": $(jq -c '.[:-1]' <<<"$same")}"
expect 2 "NOT COMPARED" "no suite" "{}"
expect 2 "NOT COMPARED" "a base that took no time" "{\"java\": $same, \"knot\": $(runs "0 0 20 1000")}"
printf '{"suites": ' > "$WORK_DIR/metrics.json"
expect 2 "NOT COMPARED" "a file cut short"

[ "$status" -ne 0 ] || echo "✓ compare_perf_metrics.sh: it passes only when every suite was compared and is within the tolerances"
exit "$status"
