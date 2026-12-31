#!/usr/bin/env bash
# The knot binaries under test, shared by every E2E suite (issue #55).
#
# Sourcing this file exports:
#   KNOT_BIN_DIR       directory holding the binaries
#                      (default: ${CARGO_TARGET_DIR:-<repo>/target}/release)
#   KNOT_INDEXER_BIN   $KNOT_BIN_DIR/knot-indexer
#   KNOT_CLI_BIN       $KNOT_BIN_DIR/knot
#   KNOT_MCP_BIN       $KNOT_BIN_DIR/knot-mcp
#   NO_COLOR           1: a coloured log splits the text a test looks for
#                      (` name="open" `), and only some shells set it
#
# knot_build_bins builds the three binaries with `cargo build --release`,
# unless KNOT_SKIP_BUILD=1 or the caller set KNOT_BIN_DIR, and then checks
# that all three are there. Suites run the binaries through the variables
# above and never call cargo themselves, so binaries built elsewhere (CI
# artifacts, `--features ort-load-dynamic`) are the ones tested.

_KNOT_BINS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [ -n "${KNOT_BIN_DIR:-}" ]; then
    _KNOT_BINS_PROVIDED=1
else
    _KNOT_BINS_PROVIDED=0
    KNOT_BIN_DIR="${CARGO_TARGET_DIR:-target}"
    case "$KNOT_BIN_DIR" in
        /*) ;;
        *) KNOT_BIN_DIR="$_KNOT_BINS_ROOT/$KNOT_BIN_DIR" ;;
    esac
    KNOT_BIN_DIR="$KNOT_BIN_DIR/release"
fi

export KNOT_BIN_DIR
export KNOT_INDEXER_BIN="$KNOT_BIN_DIR/knot-indexer"
export KNOT_CLI_BIN="$KNOT_BIN_DIR/knot"
export KNOT_MCP_BIN="$KNOT_BIN_DIR/knot-mcp"
export NO_COLOR=1

knot_build_bins() {
    if [ "${KNOT_SKIP_BUILD:-0}" = "1" ]; then
        echo "KNOT_SKIP_BUILD=1 — using the pre-built binaries in $KNOT_BIN_DIR"
    elif [ "$_KNOT_BINS_PROVIDED" = "1" ]; then
        echo "KNOT_BIN_DIR set — using the pre-built binaries in $KNOT_BIN_DIR"
    else
        echo "Building knot-indexer, knot and knot-mcp (release)..."
        if ! (
            set -o pipefail
            cd "$_KNOT_BINS_ROOT" &&
                cargo build --release --bin knot-indexer --bin knot --bin knot-mcp 2>&1 |
                { grep -E "(Compiling knot|Finished|error|warning)" || true; }
        ); then
            echo "ERROR: cargo build failed; run 'cargo build --release' for the full output" >&2
            return 1
        fi
    fi

    local bin
    for bin in "$KNOT_INDEXER_BIN" "$KNOT_CLI_BIN" "$KNOT_MCP_BIN"; do
        if [ ! -x "$bin" ]; then
            echo "ERROR: $bin is missing or not executable." >&2
            echo "       Build it with 'cargo build --release', or point KNOT_BIN_DIR at the binaries." >&2
            return 1
        fi
    done
}
