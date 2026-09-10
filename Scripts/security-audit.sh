#!/usr/bin/env bash
# =============================================================================
# Qanto Security Audit - scripts/security-audit.sh
# =============================================================================
# Runs comprehensive security checks including:
# - cargo audit (RustSec advisories)
# - cargo deny (license, ban, source checks)
# - clippy with security lints
# - unsafe code inventory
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
STRICT=false
QUICK=false

usage() {
    echo "Usage: $0 [OPTIONS]"
    echo ""
    echo "Options:"
    echo "  --strict    Treat warnings as errors (non-zero exit)"
    echo "  --quick     Skip slow checks (cargo-deny)"
    echo "  --help      Show this help message"
    exit 0
}

while [[ $# -gt 0 ]]; do
    case $1 in
        --strict) STRICT=true ;;
        --quick) QUICK=true ;;
        --help) usage ;;
        *) log_error "Unknown option: $1"; usage ;;
    esac
    shift
done

EXIT_CODE=0

# ─── 1. Cargo Audit (RustSec Advisories) ─────────────────────────
run_cargo_audit() {
    log_info "=== Cargo Audit (RustSec Advisories) ==="
    if ! command -v cargo-audit &> /dev/null; then
        log_warn "Installing cargo-audit..."
        cargo install cargo-audit
    fi
    if cargo audit --deny warnings; then
        log_success "No RustSec advisories found"
    else
        log_error "RustSec advisories found"
        EXIT_CODE=1
    fi
    echo ""
}

# ─── 2. Cargo Deny (Licenses, Bans, Sources) ─────────────────────
run_cargo_deny() {
    if [ "$QUICK" = true ]; then
        log_info "Skipping cargo-deny in quick mode"
        return
    fi
    log_info "=== Cargo Deny ==="
    if ! command -v cargo-deny &> /dev/null; then
        log_warn "Installing cargo-deny..."
        cargo install cargo-deny
    fi
    DENY_EXIT=0
    cargo deny check advisories || DENY_EXIT=$?
    cargo deny check licenses || DENY_EXIT=$?
    cargo deny check bans || DENY_EXIT=$?
    cargo deny check sources || DENY_EXIT=$?
    if [ $DENY_EXIT -eq 0 ]; then
        log_success "Cargo deny checks passed"
    else
        log_error "Cargo deny checks failed"
        EXIT_CODE=1
    fi
    echo ""
}

# ─── 3. Clippy Security Lints ────────────────────────────────────
run_clippy_security() {
    log_info "=== Clippy Security Lints ==="
    CLIPPY_FLAGS="-W clippy::all -W clippy::pedantic -W clippy::cargo -W clippy::unwrap_used -W clippy::expect_used"
    if cargo clippy --workspace --locked --all-targets --all-features -- $CLIPPY_FLAGS; then
        log_success "Clippy security lints passed"
    else
        if [ "$STRICT" = true ]; then
            log_error "Clippy lints failed"
            EXIT_CODE=1
        else
            log_warn "Clippy lints found issues (non-strict mode)"
        fi
    fi
    echo ""
}

# ─── 4. Unsafe Code Inventory ────────────────────────────────────
run_unsafe_audit() {
    log_info "=== Unsafe Code Inventory ==="
    TOTAL_UNSAFE=0
    TOTAL_FILES=0
    for crate_dir in Protocol_Core/*/; do
        if [ -d "$crate_dir/src" ]; then
            FILE_COUNT=$(find "$crate_dir/src" -name "*.rs" 2>/dev/null | wc -l)
            UNSAFE_COUNT=$(find "$crate_dir/src" -name "*.rs" -exec grep -c "unsafe" {} + 2>/dev/null | awk '{sum+=$1} END {print sum+0}')
            if [ "$UNSAFE_COUNT" -gt 0 ]; then
                log_warn "$crate_dir: $UNSAFE_COUNT unsafe blocks in $FILE_COUNT files"
                TOTAL_UNSAFE=$((TOTAL_UNSAFE + UNSAFE_COUNT))
                TOTAL_FILES=$((TOTAL_FILES + FILE_COUNT))
            fi
        fi
    done
    if [ "$TOTAL_UNSAFE" -gt 0 ]; then
        log_info "Total: $TOTAL_UNSAFE unsafe blocks across $TOTAL_FILES files"
    else
        log_success "No unsafe code found"
    fi
    echo ""
}

# ─── 5. Dependency Tree Check ────────────────────────────────────
run_dep_check() {
    log_info "=== Dependency Tree Check ==="
    TOTAL_DEPS=$(cargo tree --workspace --locked --all-features -e normal 2>/dev/null | wc -l)
    log_info "Total dependency edges: $TOTAL_DEPS"
    log_success "Dependency tree check complete"
    echo ""
}

# ─── Run All Checks ──────────────────────────────────────────────
main() {
    log_info "Starting Qanto Security Audit..."
    log_info "Strict mode: $STRICT"
    echo ""

    run_cargo_audit
    run_cargo_deny
    run_clippy_security
    run_unsafe_audit
    run_dep_check

    if [ $EXIT_CODE -eq 0 ]; then
        log_success "=== All Security Checks Passed ==="
    else
        log_error "=== Some Security Checks Failed ==="
    fi

    exit $EXIT_CODE
}

main
