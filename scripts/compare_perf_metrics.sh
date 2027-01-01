#!/usr/bin/env bash
# compare_perf_metrics.sh — Tell whether the new build is slower, or takes more
# memory, than the base, from the metrics of tests/benchmark_e2e.sh --base.
#
# The two runs of a round were made one after the other, so they are compared
# with each other, and a suite is judged by the median of its rounds. It is over
# the tolerances of .perf_metrics/threshold_tolerances.json when both the
# percentage and the difference are: a run of a second varies by a large
# percentage.
#
# Usage:
#   ./scripts/compare_perf_metrics.sh <metrics_dir>
#
# Exit codes:
#   0 — Every suite was compared and is within the tolerances
#   1 — A suite is slower or takes more memory
#   2 — Nothing to compare, or a suite has no data

set -euo pipefail
export LC_ALL=C # printf takes 1.5, not 1,5

TOLERANCES="$(dirname "${BASH_SOURCE[0]}")/../.perf_metrics/threshold_tolerances.json"
METRICS="${1:-}/metrics.json"

not_compared() {
    echo "NOT COMPARED: $1" >&2
    exit 2
}

[ -f "$METRICS" ] || not_compared "no $METRICS (./tests/benchmark_e2e.sh --base <dir> writes it)"

# A line for each suite: its name, its rounds, the verdict and the columns of
# the table. A suite has no data when a round lacks the run of a build.
rows=$(jq -r --slurpfile tolerances "$TOLERANCES" '
    def median: sort | (.[(length - 1) / 2 | floor] + .[length / 2 | floor]) / 2;
    def of($build; $metric): map(.[$build][$metric]) | median;
    def ratios($metric): map(.new[$metric] / .base[$metric]);
    def columns($metric): of("base"; $metric), of("new"; $metric), (ratios($metric) | median, min, max);
    def over($metric): $tolerances[0][$metric] as $tolerance
        | (ratios($metric) | median) > 1 + $tolerance.percent / 100
        and (map(.new[$metric] - .base[$metric]) | median) > $tolerance.difference;
    def verdict: [if over("time_s") then "slower" else empty end,
                  if over("memory_mib") then "more memory" else empty end]
        | if . == [] then "ok" else join(", ") end;
    .suites | to_entries[] | .key as $suite
    | .value | group_by(.round) | map(INDEX(.build))
    | if length > 0 and all(.base and .new) then
        [$suite, length, verdict, of("base"; "entities"), of("new"; "entities"), columns("time_s"), columns("memory_mib")]
      else [$suite, length, "no data"] end
    | @tsv' "$METRICS") || not_compared "$METRICS cannot be read"
[ -n "$rows" ] || not_compared "no suite in $METRICS"

jq -r '"base: \(.builds.base)   new: \(.builds.new), commit \(.commit)   \(.cpus) CPUs\n"' "$METRICS"
echo "                   entities         time in s                          memory in MiB"
echo "suite   rounds    base    new      base     new  new/base (range)      base     new  new/base (range)"
missing="" worse=""
while IFS=$'\t' read -r suite rounds verdict columns; do
    if [ "$verdict" = "no data" ]; then
        printf '%-7s %6d  no data\n' "$suite" "$rounds"
        missing="$missing${missing:+, }$suite"
        continue
    fi
    # shellcheck disable=SC2086 # the columns are numbers
    printf '%-7s %6d  %6.0f %6.0f  %8.1f %7.1f  %5.2f (%.2f-%.2f)  %8.0f %7.0f  %5.2f (%.2f-%.2f)   %s\n' \
        "$suite" "$rounds" $columns "$verdict"
    [ "$verdict" = ok ] || worse="$worse${worse:+, }$suite"
done <<<"$rows"
echo

[ -z "$missing" ] || not_compared "$missing: a round needs a run of each build"
tolerances=$(jq -r '"time \(.time_s.percent)% and \(.time_s.difference) s, memory \(.memory_mib.percent)% and \(.memory_mib.difference) MiB"' "$TOLERANCES")
if [ -n "$worse" ]; then
    echo "FAIL: over the tolerances ($tolerances): $worse"
    exit 1
fi
echo "PASS: every suite is within the tolerances ($tolerances)"
