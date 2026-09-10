#!/usr/bin/env bash
# =============================================================================
# Qanto Test Runner - scripts/run-tests.sh
# =============================================================================
# Runs the full test suite with proper configuration for the Qanto workspace.
# Supports filtering, parallelism control, and both cargo test and cargo nextest.
# =============================================================================

set -euo pipefail

# Configuration
WORKSPACE_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$WORKSPACE_ROOT"

# Colors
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
FEATURES="--all-features"
LOCKED=""
PROFILE="default"
JOBS=""

usage() {
    echo "Usage: $0 [OPTIONS]"
    echo ""
    echo "Options:"
    echo "  --no-features    Don't enable all features"
    echo "  --locked         Use --locked (fail on Cargo.lock drift)"
    echo "  --jobs N         Limit parallelism to N jobs"
    echo "  --profile NAME   Use specific nextest profile"
    echo "  --quick          Run only fast unit tests"
    echo "  --help           Show this help message"
    exit 0
}

while [[ $# -gt 0 ]]; do
    case $1 in
        --no-features) FEATURES="" ;;
        --locked) LOCKED="--locked" ;;
        --jobs) JOBS="--jobs $2"; shift ;;
        --profile) PROFILE="$2"; shift ;;
        --quick) FEATURES="--lib"; log_warn "Quick mode: unit tests only" ;;
        --help) usage ;;
        *) log_error "Unknown option: $1"; usage ;;
    esac
    shift
done

log_info "Running Qanto test suite..."
log_info "Workspace: $WORKSPACE_ROOT"
log_info "Features: ${FEATURES:-none}"
log_info "Profile: $PROFILE"

# Check for nextest
HAS_NEXTEST=false
if command -v cargo-nextest &> /dev/null; then
    HAS_NEXTEST=true
    log_info "Using cargo-nextest for test execution"
else
    log_info "cargo-nextest not found, falling back to cargo test"
fi

# Run tests
TEST_START=$(date +%s)

if [ "$HAS_NEXTEST" = true ]; then
    NEXTEST_CMD="cargo nextest run --workspace $LOCKED $FEATURES $JOBS --profile $PROFILE"
    log_info "Running: $NEXTEST_CMD"
    if $NEXTEST_CMD; then
        TEST_EXIT=0
    else
        TEST_EXIT=$?
    fi
else
    TEST_CMD="cargo test --workspace $LOCKED $FEATURES $JOBS"
    log_info "Running: $TEST_CMD"
    if $TEST_CMD; then
        TEST_EXIT=0
    else
        TEST_EXIT=$?
    fi
fi

TEST_END=$(date +%s)
TEST_DURATION=$((TEST_END - TEST_START))

if [ $TEST_EXIT -eq 0 ]; then
    log_success "All tests passed in ${TEST_DURATION}s"
else
    log_error "Tests failed with exit code $TEST_EXIT (${TEST_DURATION}s)"
fi

exit $TEST_EXIT
