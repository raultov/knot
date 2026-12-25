#!/usr/bin/env bash
# Where the Neo4j and Qdrant of an E2E run are. Each checkout has its own, on
# ports nobody else listens on, so several knot checkouts, knot-server's
# suites and the developer's databases can all be up on one machine.
#
# Sourcing this file exports:
#   COMPOSE_PROJECT_NAME       knot-e2e-<checksum of the checkout's path>: the
#                              only project `docker compose` touches from here
#   KNOT_E2E_NEO4J_HTTP_PORT   their ports on localhost. One already set is
#   KNOT_E2E_NEO4J_BOLT_PORT   kept. The others are free ports or, when the
#   KNOT_E2E_QDRANT_REST_PORT  databases are already up (KNOT_E2E_EXTERNAL_DB=1),
#   KNOT_E2E_QDRANT_GRPC_PORT  17474, 17687, 16333 and 16334
# and sets:
#   E2E_NEO4J_URI  E2E_QDRANT_URL (gRPC)  E2E_QDRANT_REST_URL
#   E2E_NEO4J_CONTAINER  E2E_QDRANT_CONTAINER
# and defines:
#   e2e_db_lane <n>   switch to another set of databases, for lane <n> of
#                     run_all_e2e_fast.sh: the project gets the suffix -<n> and
#                     free ports
#   e2e_db_down_all   remove the databases of this checkout, every lane's too
#
# It exits when another run is using the databases of this checkout: starting
# them again would remove them under it. (Not checked without `flock`, which
# macOS does not ship.)

# shellcheck disable=SC2034 # E2E_* are read by the scripts sourcing this file

_E2E_TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

COMPOSE_PROJECT_NAME="knot-e2e-$(printf '%s' "$_E2E_TESTS_DIR" | cksum | cut -d ' ' -f 1)"
export COMPOSE_PROJECT_NAME
E2E_NEO4J_CONTAINER="$COMPOSE_PROJECT_NAME-neo4j"
E2E_QDRANT_CONTAINER="$COMPOSE_PROJECT_NAME-qdrant"

# The first of four free ports in a row, below those the kernel gives to
# outgoing connections (32768 and up on Linux). Lane <n> looks at the ports
# that are its own in each range of 128, so that no two pick the same ones.
_e2e_free_ports() {
    local lane="${1:-1}" first port
    while :; do
        first=$((20000 + RANDOM % 93 * 128 + lane % 32 * 4))
        for port in 0 1 2 3; do
            (exec 3<>"/dev/tcp/localhost/$((first + port))") 2>/dev/null && continue 2
        done
        echo "$first"
        return
    done
}

e2e_db_lane() {
    local first
    first=$(_e2e_free_ports "$1")
    export COMPOSE_PROJECT_NAME="$COMPOSE_PROJECT_NAME-$1"
    export KNOT_E2E_NEO4J_HTTP_PORT=$first KNOT_E2E_NEO4J_BOLT_PORT=$((first + 1))
    export KNOT_E2E_QDRANT_REST_PORT=$((first + 2)) KNOT_E2E_QDRANT_GRPC_PORT=$((first + 3))
}

e2e_db_down_all() {
    local project
    for project in $(docker compose ls -aq --filter "name=^$COMPOSE_PROJECT_NAME(-[0-9]+)?\$"); do
        # Without a grace period (-t 0): their data goes with them.
        COMPOSE_PROJECT_NAME="$project" docker compose -f "$_E2E_TESTS_DIR/docker-compose.e2e.yml" \
            down -v --remove-orphans -t 0 &
    done
    wait
}

if [ -n "${KNOT_E2E_EXTERNAL_DB:-}" ]; then
    : "${KNOT_E2E_NEO4J_HTTP_PORT:=17474}" "${KNOT_E2E_NEO4J_BOLT_PORT:=17687}"
    : "${KNOT_E2E_QDRANT_REST_PORT:=16333}" "${KNOT_E2E_QDRANT_GRPC_PORT:=16334}"
else
    if command -v flock >/dev/null 2>&1; then
        exec 9>"$_E2E_TESTS_DIR/.e2e.lock"
        if ! flock -n 9; then
            echo "ERROR: another E2E run is using the databases of this checkout ($_E2E_TESTS_DIR)" >&2
            exit 1
        fi
    fi
    _e2e_first=$(_e2e_free_ports)
    : "${KNOT_E2E_NEO4J_HTTP_PORT:=$_e2e_first}" "${KNOT_E2E_NEO4J_BOLT_PORT:=$((_e2e_first + 1))}"
    : "${KNOT_E2E_QDRANT_REST_PORT:=$((_e2e_first + 2))}" "${KNOT_E2E_QDRANT_GRPC_PORT:=$((_e2e_first + 3))}"
fi
export KNOT_E2E_NEO4J_HTTP_PORT KNOT_E2E_NEO4J_BOLT_PORT
export KNOT_E2E_QDRANT_REST_PORT KNOT_E2E_QDRANT_GRPC_PORT

E2E_NEO4J_URI="bolt://localhost:$KNOT_E2E_NEO4J_BOLT_PORT"
E2E_QDRANT_URL="http://localhost:$KNOT_E2E_QDRANT_GRPC_PORT"
E2E_QDRANT_REST_URL="http://localhost:$KNOT_E2E_QDRANT_REST_PORT"
