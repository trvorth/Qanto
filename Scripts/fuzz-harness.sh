#!/usr/bin/env bash
# =============================================================================
# Qanto Fuzz Harness - scripts/fuzz-harness.sh
# =============================================================================
# Manages fuzzing targets for the Qanto protocol.
# Supports running, building, and listing fuzz targets.
# =============================================================================

set -euo pipefail

WORKSPACE_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$WORKSPACE_ROOT"

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m'

log_info() { echo -e "${BLUE}[INFO]${NC} $*"; }
log_warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
log_error() { echo -e "${RED}[ERROR]${NC} $*"; }
log_success() { echo -e "${GREEN}[PASS]${NC} $*"; }

# Default configuration
MAX_TIME=60
RSS_LIMIT=4096
CORPUS_DIR=""
TARGET=""
CRATE="qanto-node"
CRATE_DIR="Protocol_Core/$CRATE"

# Known fuzz targets
declare -A FUZZ_TARGETS
FUZZ_TARGETS["fuzz_tx_parsing"]="Transaction parsing fuzz target"
FUZZ_TARGETS["fuzz_bridge_proofs"]="Bridge proof validation fuzz target"

usage() {
    echo "Usage: $0 <COMMAND> [OPTIONS]"
    echo ""
    echo "Commands:"
    echo "  run       Run a specific fuzz target"
    echo "  build     Build fuzz targets"
    echo "  list      List available fuzz targets"
    echo "  corpus    Run with corpus minimization"
    echo ""
    echo "Options:"
    echo "  --target NAME     Target to run (fuzz_tx_parsing, fuzz_bridge_proofs)"
    echo "  --max-time SECS   Maximum time per run (default: 60)"
    echo "  --rss-limit MB    RSS memory limit (default: 4096)"
    echo "  --corpus DIR      Custom corpus directory"
    echo "  --help            Show this help message"
    exit 0
}

list_targets() {
    log_info "Available fuzz targets:"
    for target in "${!FUZZ_TARGETS[@]}"; do
        echo "  - $target: ${FUZZ_TARGETS[$target]}"
    done
}

build_targets() {
    log_info "Building fuzz targets in $CRATE_DIR..."
    cd "$CRATE_DIR"
    if command -v cargo-fuzz &> /dev/null; then
        cargo fuzz build
    else
        cargo install cargo-fuzz
        cargo fuzz build
    fi
    log_success "Fuzz targets built"
}

run_target() {
    if [ -z "$TARGET" ]; then
        log_error "No target specified. Use --target NAME"
        list_targets
        exit 1
    fi

    if [ -z "${FUZZ_TARGETS[$TARGET]+x}" ]; then
        log_error "Unknown target: $TARGET"
        list_targets
        exit 1
    fi

    log_info "Running fuzz target: $TARGET"
    log_info "Max time: ${MAX_TIME}s, RSS limit: ${RSS_LIMIT}MB"
    
    cd "$CRATE_DIR"
    
    FUZZ_CMD="cargo fuzz run $TARGET -- -max_total_time=$MAX_TIME -rss_limit_mb=$RSS_LIMIT"
    [ -n "$CORPUS_DIR" ] && FUZZ_CMD="$FUZZ_CMD $CORPUS_DIR"
    
    log_info "Command: $FUZZ_CMD"
    FUZZ_START=$(date +%s)
    if $FUZZ_CMD; then
        FUZZ_EXIT=0
    else
        FUZZ_EXIT=$?
    fi
    FUZZ_END=$(date +%s)

    if [ $FUZZ_EXIT -eq 0 ]; then
        log_success "Fuzzing completed in $((FUZZ_END - FUZZ_START))s (no crashes)"
    else
        log_error "Fuzzing found issues (exit code: $FUZZ_EXIT)"
    fi

    exit $FUZZ_EXIT
}

run_corpus_minimization() {
    if [ -z "$TARGET" ]; then
        log_error "No target specified. Use --target NAME"
        exit 1
    fi

    log_info "Minimizing corpus for: $TARGET"
    cd "$CRATE_DIR"
    cargo fuzz cmin "$TARGET"
    log_success "Corpus minimized"
}

# Parse command
COMMAND="${1:-help}"
shift || true

# Parse options
while [[ $# -gt 0 ]]; do
    case $1 in
        --target) TARGET="$2"; shift ;;
        --max-time) MAX_TIME="$2"; shift ;;
        --rss-limit) RSS_LIMIT="$2"; shift ;;
        --corpus) CORPUS_DIR="$2"; shift ;;
        --help) usage ;;
        *) log_error "Unknown option: $1"; usage ;;
    esac
    shift
done

case "$COMMAND" in
    run) run_target ;;
    build) build_targets ;;
    list) list_targets ;;
    corpus) run_corpus_minimization ;;
    help|--help|-h) usage ;;
    *) log_error "Unknown command: $COMMAND"; usage ;;
esac
