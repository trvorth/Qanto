#!/usr/bin/env bash
# =============================================================================
# Qanto Benchmark Runner - scripts/bench-all.sh
# =============================================================================
# Runs all benchmarks for the Qanto workspace.
# Supports filter, baseline comparison, and custom iteration counts.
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

# Parse arguments
FILTER=""
BASELINE=""
SAVE_BASELINE=""
ITERATIONS=""

usage() {
    echo "Usage: $0 [OPTIONS]"
    echo ""
    echo "Options:"
    echo "  --filter PATTERN  Only run benchmarks matching PATTERN"
    echo "  --baseline NAME   Compare against saved baseline"
    echo "  --save NAME       Save results as baseline NAME"
    echo  "  --iterations N    Override default iterations per benchmark"
    echo "  --help            Show this help message"
    exit 0
}

while [[ $# -gt 0 ]]; do
    case $1 in
        --filter) FILTER="$2"; shift ;;
        --baseline) BASELINE="$2"; shift ;;
        --save) SAVE_BASELINE="$2"; shift ;;
        --iterations) ITERATIONS="$2"; shift ;;
        --help) usage ;;
        *) log_error "Unknown option: $1"; usage ;;
    esac
    shift
done

log_info "Running Qanto benchmarks..."

BENCH_CMD="cargo bench --workspace --all-features"
[ -n "$FILTER" ] && BENCH_CMD="$BENCH_CMD $FILTER"
[ -n "$BASELINE" ] && BENCH_CMD="$BENCH_CMD --baseline $BASELINE"
[ -n "$SAVE_BASELINE" ] && BENCH_CMD="$BENCH_CMD --save-baseline $SAVE_BASELINE"
[ -n "$ITERATIONS" ] && BENCH_CMD="$BENCH_CMD --iterations $ITERATIONS"

log_info "Command: $BENCH_CMD"

BENCH_START=$(date +%s)
if eval $BENCH_CMD; then
    BENCH_EXIT=0
else
    BENCH_EXIT=$?
fi
BENCH_END=$(date +%s)

if [ $BENCH_EXIT -eq 0 ]; then
    log_success "All benchmarks completed in $((BENCH_END - BENCH_START))s"
else
    log_error "Benchmarks failed with exit code $BENCH_EXIT"
fi

exit $BENCH_EXIT
