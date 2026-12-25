#!/usr/bin/env bash
# The E2E databases of this checkout, started by hand: for the ignored tests,
# for a suite run several times, or for the steps of an issue.
#
# Usage:
#   eval "$(./tests/e2e_db.sh up)"   start them and export their addresses
#   ./tests/e2e_db.sh down           remove them
#
# `up` prints only `export` lines on stdout, so a file can keep them for other
# shells: ./tests/e2e_db.sh up > /tmp/knot-e2e.env. It exports what the ignored
# tests read (KNOT_TEST_*) and the ports of tests/lib/e2e_db.sh (KNOT_E2E_*),
# which KNOT_E2E_EXTERNAL_DB=1 ./tests/run_rust_e2e.sh then uses.

set -euo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
unset KNOT_E2E_EXTERNAL_DB # these are started here, not already up
# shellcheck source=lib/e2e_db.sh
source "$TESTS_DIR/lib/e2e_db.sh"

compose() {
    docker compose -f "$TESTS_DIR/docker-compose.e2e.yml" "$@" >&2
}

case "${1:-}" in
    up)
        compose down -v
        compose up -d --wait
        cat <<EOF
export KNOT_E2E_NEO4J_HTTP_PORT=$KNOT_E2E_NEO4J_HTTP_PORT KNOT_E2E_NEO4J_BOLT_PORT=$KNOT_E2E_NEO4J_BOLT_PORT
export KNOT_E2E_QDRANT_REST_PORT=$KNOT_E2E_QDRANT_REST_PORT KNOT_E2E_QDRANT_GRPC_PORT=$KNOT_E2E_QDRANT_GRPC_PORT
export KNOT_TEST_NEO4J_URI=$E2E_NEO4J_URI KNOT_TEST_NEO4J_PASSWORD=e2e_test_password
export KNOT_TEST_QDRANT_URL=$E2E_QDRANT_URL
EOF
        ;;
    down)
        e2e_db_down_all >&2 # those of an interrupted run_all_e2e_fast.sh too
        ;;
    *)
        echo "Usage: $0 up|down" >&2
        exit 2
        ;;
esac
