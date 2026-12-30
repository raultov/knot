#!/usr/bin/env bash
# Scratch repositories for E2E tests: a small tree the test writes itself,
# indexed under its own repository name, next to the suite's fixtures.
#
# A test that needs a precise layout (a file ignored, a class split over
# files, a file edited between two runs) writes it with printf / heredocs
# under "$(mktemp -d)" and indexes it with scratch_index, instead of adding
# files to tests/testing_files and to every assertion counting them.
#
# Needs $KNOT_INDEXER_BIN and $KNOT_CLI_BIN (tests/lib/knot_bins.sh), the
# KNOT_NEO4J_* / KNOT_QDRANT_* variables of the suite, and jq. scratch_rows
# also needs tests/lib/neo4j_query.sh.
#
# Functions:
#   scratch_fail <message>                    print the failure and exit 1
#   scratch_index <dir> <repo> [flags...]     index <dir> as repository <repo>
#   scratch_callers <entity> <repo>           callers (CALLS), sorted, joined by ","
#   scratch_rows <cypher>                     rows of the query, joined by ","
#   scratch_edges <repo> <types> [where]      "<from fqn> <TYPE> <to fqn>" of the edges of
#                                             <types> (`CALLS|EXTENDS`) leaving entities of
#                                             <repo> that match [where] (on `a`), sorted
#   scratch_file_edges <repo> <types> [where] "<from file>#<name> <TYPE> <to file>#<name>" of the
#                                             same edges, for one FQN declared in several files
#   scratch_expect <actual> <expected> <what> fail unless both are equal
#   scratch_expect_every_run <dir> <repo> <probe> <expected> [file...]
#                                             index <dir> in full, then with each <file> alone
#                                             edited (a comment is appended): the function
#                                             <probe> prints <expected> after every run

scratch_fail() {
    echo -e "\033[0;31m✗ $1\033[0m"
    exit 1
}

# The binaries fall back to the developer's configuration: a suite that does
# not export the databases of the run would index into theirs.
_scratch_check_databases() {
    [ "${KNOT_NEO4J_URI:-}" = "$E2E_NEO4J_URI" ] && [ "${KNOT_QDRANT_URL:-}" = "$E2E_QDRANT_URL" ] \
        || scratch_fail "export KNOT_NEO4J_URI and KNOT_QDRANT_URL with the databases of the E2E run first"
}

scratch_index() {
    local dir=$1 name=$2
    shift 2
    _scratch_check_databases
    KNOT_REPO_PATH="$dir" KNOT_REPO_NAME="$name" "$KNOT_INDEXER_BIN" "$@" > /dev/null 2>&1 \
        || scratch_fail "indexer failed on $name"
}

scratch_callers() {
    _scratch_check_databases
    "$KNOT_CLI_BIN" callers "$1" -r "$2" -o json 2>/dev/null \
        | jq -r '[.calls[]?.name] | sort | join(",")'
}

scratch_rows() {
    local rows
    # Not an empty answer, which some tests expect.
    rows=$(neo4j_query_rows "$1") || { echo "the query failed"; return; }
    [ -z "$rows" ] || paste -sd, - <<<"$rows"
}

scratch_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: '$1'})-[r:$2]->(b:Entity) WHERE ${3:-true} WITH a.fqn + ' ' + type(r) + ' ' + b.fqn AS x RETURN x ORDER BY x"
}

scratch_file_edges() {
    scratch_rows "MATCH (a:Entity {repo_name: '$1'})-[r:$2]->(b:Entity) WHERE ${3:-true} WITH a.file_path + '#' + a.name + ' ' + type(r) + ' ' + b.file_path + '#' + b.name AS x RETURN x ORDER BY x"
}

scratch_expect() {
    [ "$1" = "$2" ] || scratch_fail "$3: expected [$2], got [$1]"
}

scratch_expect_every_run() {
    local dir=$1 name=$2 probe=$3 expected=$4 file
    shift 4
    scratch_index "$dir" "$name" --clean
    scratch_expect "$("$probe")" "$expected" "$probe after a full index"
    for file in "$@"; do
        case "$file" in
            *.py) printf '\n# touched\n' >> "$dir/$file" ;;
            *) printf '\n// touched\n' >> "$dir/$file" ;;
        esac
        scratch_index "$dir" "$name"
        scratch_expect "$("$probe")" "$expected" "$probe after re-indexing $file alone"
    done
}
