#!/usr/bin/env bash
# =============================================================================
# Qanto Development Environment Setup - scripts/dev-setup.sh
# =============================================================================
# Sets up the development environment for the Qanto protocol.
# Installs required Rust toolchains, dependencies, and development tools.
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

usage() {
    echo "Usage: $0 [OPTIONS]"
    echo ""
    echo "Options:"
    echo "  --minimal     Install only essential tools (skip optional ones)"
    echo "  --check       Verify setup without installing"
    echo "  --help        Show this help message"
    exit 0
}

# Parse arguments
MINIMAL=false
CHECK_ONLY=false

while [[ $# -gt 0 ]]; do
    case $1 in
        --minimal) MINIMAL=true ;;
        --check) CHECK_ONLY=true ;;
        --help) usage ;;
        *) log_error "Unknown option: $1"; usage ;;
    esac
    shift
done

# ─── System Dependencies ─────────────────────────────────────────
install_system_deps() {
    log_info "Installing system dependencies..."
    
    if [[ "$(uname)" == "Darwin" ]]; then
        # macOS - check for Homebrew
        if ! command -v brew &> /dev/null; then
            log_warn "Homebrew not found. Install from https://brew.sh"
        else
            brew install openssl pkg-config protobuf 2>/dev/null || true
        fi
    elif [[ "$(uname)" == "Linux" ]]; then
        if command -v apt-get &> /dev/null; then
            sudo apt-get update
            sudo apt-get install -y libssl-dev pkg-config protobuf-compiler build-essential
        elif command -v dnf &> /dev/null; then
            sudo dnf install -y openssl-devel pkgconfig protobuf-compiler gcc-c++
        fi
    fi
    
    log_success "System dependencies ready"
}

# ─── Rust Toolchain ──────────────────────────────────────────────
install_rust_toolchain() {
    log_info "Configuring Rust toolchain..."
    
    # rustup should already be installed (used to install toolchain)
    if ! command -v rustup &> /dev/null; then
        log_error "rustup not found. Install from https://rustup.rs"
        exit 1
    fi
    
    # Install pinned toolchain
    rustup show
    
    # Add components
    rustup component add clippy rustfmt
    
    log_success "Rust toolchain configured"
}

# ─── Cargo Tools ─────────────────────────────────────────────────
install_cargo_tools() {
    log_info "Installing cargo tools..."
    
    # Essential tools
    ESSENTIAL_TOOLS=(
        "cargo-nextest"
        "cargo-audit"
        "cargo-deny"
        "cargo-watch"
    )
    
    # Optional tools (skip in minimal mode)
    OPTIONAL_TOOLS=(
        "cargo-tarpaulin"
        "cargo-flamegraph"
        "cargo-expand"
    )
    
    TOOLS=("${ESSENTIAL_TOOLS[@]}")
    [ "$MINIMAL" = false ] && TOOLS+=("${OPTIONAL_TOOLS[@]}")
    
    for tool in "${TOOLS[@]}"; do
        if command -v "${tool#cargo-}" &> /dev/null; then
            log_info "$tool already installed"
        else
            log_info "Installing $tool..."
            cargo install --locked "$tool" || log_warn "Failed to install $tool"
        fi
    done
    
    log_success "Cargo tools installed"
}

# ─── Git Hooks ───────────────────────────────────────────────────
install_git_hooks() {
    log_info "Installing git hooks..."
    
    HOOKS_DIR="$WORKSPACE_ROOT/.git/hooks"
    
    # Pre-commit hook
    cat > "$HOOKS_DIR/pre-commit" << 'EOF'
#!/bin/bash
# Pre-commit hook for Qanto
set -e

echo "Running pre-commit checks..."

# Format check
echo "  - cargo fmt --check"
if ! cargo fmt --all -- --check 2>/dev/null; then
    echo "ERROR: Formatting issues found. Run 'cargo fmt --all'"
    exit 1
fi

# Quick clippy
echo "  - cargo clippy (lib)"
if ! cargo clippy --lib --bins -- -D warnings 2>/dev/null; then
    echo "ERROR: Clippy warnings found. Run 'cargo clippy --lib --bins'"
    exit 1
fi

echo "Pre-commit checks passed!"
EOF
    
    chmod +x "$HOOKS_DIR/pre-commit"
    log_success "Git hooks installed"
}

# ─── Configuration ───────────────────────────────────────────────
setup_config() {
    log_info "Setting up configuration..."
    
    # .env from template
    if [ ! -f ".env" ] && [ -f ".env.example" ]; then
        cp .env.example .env
        log_warn "Created .env from .env.example - review and update"
    fi
    
    log_success "Configuration ready"
}

# ─── Verify Setup ────────────────────────────────────────────────
verify_setup() {
    log_info "Verifying development environment..."
    
    local exit_code=0
    
    # Check rust
    if command -v rustc &> /dev/null; then
        log_success "rustc: $(rustc --version)"
    else
        log_error "rustc: NOT FOUND"
        exit_code=1
    fi
    
    # Check cargo
    if command -v cargo &> /dev/null; then
        log_success "cargo: $(cargo --version)"
    else
        log_error "cargo: NOT FOUND"
        exit_code=1
    fi
    
    # Check essential tools
    local tools=("cargo-nextest" "cargo-audit" "cargo-deny")
    for tool in "${tools[@]}"; do
        if command -v "${tool#cargo-}" &> /dev/null || command -v "$tool" &> /dev/null; then
            log_success "$tool: installed"
        else
            log_warn "$tool: NOT FOUND"
        fi
    done
    
    # Check system deps
    if command -v protoc &> /dev/null; then
        log_success "protoc: $(protoc --version)"
    else
        log_warn "protoc: NOT FOUND (needed for protobuf)"
    fi
    
    # Quick build check
    log_info "Running cargo check..."
    if cargo check --workspace --locked 2>/dev/null; then
        log_success "cargo check: PASS"
    else
        log_warn "cargo check: FAILED (may need additional dependencies)"
    fi
    
    return $exit_code
}

# ─── Main ────────────────────────────────────────────────────────
main() {
    log_info "Qanto Development Environment Setup"
    log_info "Mode: $([ "$MINIMAL" = true ] && echo "minimal" || echo "full")"
    echo ""
    
    if [ "$CHECK_ONLY" = true ]; then
        verify_setup
        exit $?
    fi
    
    install_system_deps
    install_rust_toolchain
    install_cargo_tools
    install_git_hooks
    setup_config
    
    echo ""
    log_info "Verifying setup..."
    verify_setup
    
    echo ""
    log_success "Development environment ready!"
    log_info "Quick start:"
    log_info "  cargo build --workspace --locked"
    log_info "  cargo test --workspace --locked"
    log_info "  scripts/run-tests.sh"
}

main
