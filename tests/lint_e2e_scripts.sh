#!/usr/bin/env bash
# Static checks on the E2E scripts; no database or build needed.
#
#   1. Every script parses (bash -n).
#   2. No suite calls cargo: suites run the binaries from tests/lib/knot_bins.sh,
#      so KNOT_SKIP_BUILD=1 / KNOT_BIN_DIR decide what is tested (issue #55).
#   3. No script queries Neo4j with `docker exec`: graph assertions go through
#      tests/lib/neo4j_query.sh, so they also run against databases this
#      repository does not manage (issue #56).
#   4. No script fixes the port or the name of a database container, nor stops
#      containers by name: both come from tests/lib/e2e_db.sh, so that two
#      checkouts, or knot-server's suites, never share or remove each other's.
#   5. The comparison of the performance job fails when it has to
#      (tests/test_compare_perf_metrics.sh, issue #312).
#
# Usage: ./tests/lint_e2e_scripts.sh

set -uo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$TESTS_DIR" || exit 1

status=0

for script in run_*_e2e.sh run_all_e2e_fast.sh benchmark_e2e.sh e2e_db.sh lib/*.sh; do
    if ! bash -n "$script"; then
        echo "✗ $script does not parse" >&2
        status=1
    fi
done

if cargo_calls=$(grep -nE 'cargo (build|run)' run_*_e2e.sh benchmark_e2e.sh); then
    echo "✗ Suites must not call cargo; use knot_build_bins and \$KNOT_INDEXER_BIN / \$KNOT_CLI_BIN / \$KNOT_MCP_BIN (tests/lib/knot_bins.sh):" >&2
    echo "$cargo_calls" >&2
    status=1
fi

if docker_exec=$(grep -nE 'docker exec' run_*_e2e.sh run_all_e2e_fast.sh lib/*.sh); then
    echo "✗ Query Neo4j with tests/lib/neo4j_query.sh, not docker exec:" >&2
    echo "$docker_exec" >&2
    status=1
fi

if fixed=$(grep -nE 'localhost:[0-9]|wait_for_port [0-9]|container_name: [^$]|- "[0-9]+:[0-9]+"|docker (stop|kill|rm) ' \
    run_*_e2e.sh run_all_e2e_fast.sh benchmark_e2e.sh docker-compose.e2e.yml); then
    echo "✗ Take the addresses and containers of the databases from tests/lib/e2e_db.sh:" >&2
    echo "$fixed" >&2
    status=1
fi

./test_compare_perf_metrics.sh || status=1

if [ "$status" -eq 0 ]; then
    echo "✓ E2E scripts: syntax OK, no cargo calls in suites, no docker exec, no fixed database port or container"
fi
exit "$status"
