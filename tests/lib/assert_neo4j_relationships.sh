#!/usr/bin/env bash
# Helper functions for asserting Neo4j relationships in E2E tests.
#
# Queries go through Neo4j's HTTP API (tests/lib/neo4j_query.sh), configured
# by NEO4J_HTTP_URL, NEO4J_USER and NEO4J_PASSWORD.
#
# Functions:
#   assert_no_edge       <source_fqn>  <target_fqn>  <rel_type>
#   assert_edge_exists   <source_fqn>  <target_fqn>  <rel_type>
#   assert_edge_count    <source_fqn>  <rel_type>    <expected_count>
#
# All functions return 0 on success and 1 on failure, printing the query and
# what came back on failure.

set -u

# shellcheck source=neo4j_query.sh
source "$(dirname "${BASH_SOURCE[0]}")/neo4j_query.sh"

# Run a Cypher query and return the value of the first column of the first row.
_run_cypher_value() {
    neo4j_query_value "$1"
}

# Escape single quotes for safe embedding in Cypher string literals.
_escape_cypher_string() {
    local s="$1"
    s="${s//\'/\'\'}"
    printf '%s' "$s"
}

# Assert that NO relationship of <rel_type> exists from <source_fqn> to <target_fqn>.
#
# If KNOT_REPO_NAME is set, the query is scoped to that repository for both nodes.
#
# Args:
#   source_fqn  - Fully-qualified name (or unique identifier) of the source node
#   target_fqn  - Fully-qualified name of the target node
#   rel_type    - Relationship type (e.g. REFERENCES, CALLS)
assert_no_edge() {
    local source_name
    local target_name
    local rel_type="$3"
    source_name=$(_escape_cypher_string "$1")
    target_name=$(_escape_cypher_string "$2")

    local repo_filter=""
    if [[ -n "${KNOT_REPO_NAME:-}" ]]; then
        repo_filter=" AND a.repo_name = '${KNOT_REPO_NAME}' AND b.repo_name = '${KNOT_REPO_NAME}'"
    fi

    local query="MATCH (a)-[r:${rel_type}]->(b) WHERE a.fqn = '${source_name}' AND b.fqn = '${target_name}'${repo_filter} RETURN count(r) AS cnt;"
    local result
    result=$(_run_cypher_value "$query") || return 1

    # Default to 0 when the query returned no value
    if [ -z "$result" ]; then
        result="0"
    fi

    if [ "$result" != "0" ]; then
        echo "ASSERTION FAILED: Expected no ${rel_type} edge from '${1}' to '${2}' (repo: ${KNOT_REPO_NAME:-all}), but found ${result}" >&2
        echo "  query: ${query}" >&2
        return 1
    fi
}

# Assert that AT LEAST one relationship of <rel_type> exists from <source_fqn> to <target_fqn>.
#
# If KNOT_REPO_NAME is set, the query is scoped to that repository for both nodes.
#
# Args:
#   source_fqn  - Fully-qualified name of the source node
#   target_fqn  - Fully-qualified name of the target node
#   rel_type    - Relationship type (e.g. CALLS, REFERENCES)
assert_edge_exists() {
    local source_name
    local target_name
    local rel_type="$3"
    source_name=$(_escape_cypher_string "$1")
    target_name=$(_escape_cypher_string "$2")

    local repo_filter=""
    if [[ -n "${KNOT_REPO_NAME:-}" ]]; then
        repo_filter=" AND a.repo_name = '${KNOT_REPO_NAME}' AND b.repo_name = '${KNOT_REPO_NAME}'"
    fi

    local query="MATCH (a)-[r:${rel_type}]->(b) WHERE a.fqn = '${source_name}' AND b.fqn = '${target_name}'${repo_filter} RETURN count(r) AS cnt;"
    local result
    result=$(_run_cypher_value "$query") || return 1

    if [ -z "$result" ]; then
        result="0"
    fi

    if [ "$result" = "0" ]; then
        echo "ASSERTION FAILED: Expected at least one ${rel_type} edge from '${1}' to '${2}' (repo: ${KNOT_REPO_NAME:-all}), but found none" >&2
        echo "  query: ${query}" >&2
        return 1
    fi
}

# Assert that the number of outgoing <rel_type> relationships from <source_fqn>
# matches <expected_count> exactly.
#
# If KNOT_REPO_NAME is set, the query is scoped to that repository.
#
# Args:
#   source_fqn       - Fully-qualified name of the source node
#   rel_type         - Relationship type (e.g. CALLS, REFERENCES)
#   expected_count   - Expected number of outgoing edges (integer)
assert_edge_count() {
    local source_name
    local rel_type="$2"
    local expected_count="$3"
    source_name=$(_escape_cypher_string "$1")

    local repo_filter=""
    if [[ -n "${KNOT_REPO_NAME:-}" ]]; then
        repo_filter=" AND a.repo_name = '${KNOT_REPO_NAME}'"
    fi

    local query="MATCH (a)-[r:${rel_type}]->() WHERE a.fqn = '${source_name}'${repo_filter} RETURN count(r) AS cnt;"
    local result
    result=$(_run_cypher_value "$query") || return 1

    if [ -z "$result" ]; then
        result="0"
    fi

    if [ "$result" != "$expected_count" ]; then
        echo "ASSERTION FAILED: Expected exactly ${expected_count} ${rel_type} edge(s) from '${1}' (repo: ${KNOT_REPO_NAME:-all}), but found ${result}" >&2
        echo "  query: ${query}" >&2
        return 1
    fi
}
