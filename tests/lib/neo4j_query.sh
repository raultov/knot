#!/usr/bin/env bash
# Run Cypher against the E2E Neo4j through its HTTP API (issue #56).
#
# Needs only curl and jq: no Docker container to exec into and no host
# cypher-shell, so the suites also work against databases this repository
# does not manage (KNOT_E2E_EXTERNAL_DB=1).
#
# Connection, defaults matching tests/docker-compose.e2e.yml:
#   NEO4J_HTTP_URL   (default: KNOT_E2E_NEO4J_HTTP_PORT, from e2e_db.sh, on localhost)
#   NEO4J_DATABASE   (default neo4j)
#   NEO4J_USER       (default neo4j)
#   NEO4J_PASSWORD   (default e2e_test_password)
#
# Functions:
#   neo4j_query_value <query>   first column of the first row
#   neo4j_query_rows  <query>   every row on its own line, columns joined by ", "
#   neo4j_query_json  <query>   Neo4j's JSON response
#
# Values print plain: strings without quotes, numbers as they are, booleans
# as true/false, null as an empty string, lists and maps as compact JSON.
# When Neo4j rejects the query or cannot be reached, the function prints the
# query and the error on stderr and returns 1.

# shellcheck disable=SC2016 # jq programs, not shell expansions
_NEO4J_PLAIN='def plain: if type == "string" then . elif . == null then "" elif type == "array" or type == "object" then tojson else tostring end;'

_neo4j_query_fail() {
    {
        echo "Neo4j query failed: $1"
        echo "  $2"
    } >&2
}

neo4j_query_json() {
    local query="$1"
    local url="${NEO4J_HTTP_URL:-http://localhost:${KNOT_E2E_NEO4J_HTTP_PORT:-17474}}/db/${NEO4J_DATABASE:-neo4j}/tx/commit"
    local body response

    body=$(jq -n --arg q "$query" '{statements: [{statement: $q}]}')
    if ! response=$(curl -sS --max-time "${NEO4J_HTTP_TIMEOUT:-60}" \
        -u "${NEO4J_USER:-neo4j}:${NEO4J_PASSWORD:-e2e_test_password}" \
        -H 'Content-Type: application/json' -H 'Accept: application/json' \
        -d "$body" "$url" 2>&1); then
        _neo4j_query_fail "$query" "$response"
        return 1
    fi

    if ! jq -e '(.errors | type) == "array" and (.errors | length) == 0' >/dev/null 2>&1 <<<"$response"; then
        local errors
        errors=$(jq -r '.errors[]? | "\(.code): \(.message)"' 2>/dev/null <<<"$response")
        _neo4j_query_fail "$query" "${errors:-${response:-empty response from $url}}"
        return 1
    fi

    printf '%s\n' "$response"
}

neo4j_query_value() {
    local response
    response=$(neo4j_query_json "$1") || return 1
    jq -r "$_NEO4J_PLAIN"' .results[0].data | if length == 0 then empty else .[0].row[0] | plain end' <<<"$response"
}

neo4j_query_rows() {
    local response
    response=$(neo4j_query_json "$1") || return 1
    jq -r "$_NEO4J_PLAIN"' .results[0].data[].row | map(plain) | join(", ")' <<<"$response"
}
