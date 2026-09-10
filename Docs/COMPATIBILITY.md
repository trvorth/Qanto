# Qanto Protocol — Compatibility Matrix

**Document Version:** 1.0  
**Last Updated:** 2026-09-10  
**Branch:** `audit/qanto-continuous-remediation`

---

## 1. Platform Support

### 1.1 Tier 1 — Fully Supported

| Platform | Architecture | Status | Notes |
|---|---|---|---|
| **macOS** | ARM64 (Apple Silicon) | **Supported** | Development target; all features tested |
| **macOS** | x86_64 (Intel) | **Supported** | Compatible; CI tested |
| **Linux** | x86_64 | **Supported** | Production target; primary deployment platform |
| **Linux** | aarch64 (ARM64) | **Supported** | Compatible; limited testing |

### 1.2 Tier 2 — Community Supported

| Platform | Architecture | Status | Notes |
|---|---|---|---|
| **Windows** | x86_64 | **Compatible** | Conditional compilation exists; limited automated testing |
| **Windows** | aarch64 | **Untested** | Not actively tested; community builds only |
| **FreeBSD** | x86_64 | **Untested** | No known blockers; community builds only |
| **OpenBSD** | x86_64 | **Untested** | No known blockers; community builds only |

### 1.3 Platform-Specific Code Paths

| Component | Linux | macOS | Windows |
|---|---|---|---|
| IPC Server (`ipc_server.rs`) | ✅ Unix domain sockets | ✅ Unix domain sockets | ❌ Named pipes not implemented |
| Resource Cleanup (`resource_cleanup.rs`) | ✅ SIGTERM/SIGHUP | ✅ SIGTERM/SIGHUP | ✅ Console control handler |
| Telemetry (`telemetry.rs`) | ✅ journald integration | ✅ OS log | ❌ Event log not implemented |
| Shutdown (`shutdown.rs`) | ✅ POSIX signals | ✅ POSIX signals | ✅ Ctrl+C handler |
| Production IPC (`production_ipc.rs`) | ✅ Unix domain sockets | ✅ Unix domain sockets | ❌ Not implemented |
| GPU Mining (`myblockchain`) | ✅ CUDA/OpenCL | ✅ Metal | ⚠️ CUDA only |

### 1.4 Platform Requirements

#### Linux

| Requirement | Minimum | Recommended |
|---|---|---|
| Kernel version | 5.4+ (Ubuntu 20.04) | 6.1+ (Ubuntu 22.04+) |
| glibc | 2.31+ | 2.35+ |
| libgcc | 10+ | 12+ |
| OpenSSL | 1.1.1+ | 3.0+ |

#### macOS

| Requirement | Minimum | Recommended |
|---|---|---|
| macOS version | 11 (Big Sur) | 14 (Sonoma)+ |
| Xcode Command Line Tools | 13+ | 15+ |
| Architecture | x86_64 | ARM64 |

#### Windows

| Requirement | Minimum | Recommended |
|---|---|---|
| Windows version | Windows 10 (1903+) | Windows 11 |
| MSVC toolset | Visual Studio 2019 | Visual Studio 2022 |
| Windows SDK | 10.0.19041+ | 10.0.22621+ |

---

## 2. Minimum Hardware Requirements

### 2.1 Full Node (Archive)

| Resource | Minimum | Recommended | Optimal |
|---|---|---|---|
| CPU cores | 4 | 8 | 16 |
| RAM | 8 GB | 16 GB | 32 GB |
| Storage (SSD) | 500 GB | 1 TB NVMe | 2 TB NVMe |
| Network bandwidth | 10 Mbps | 100 Mbps | 1 Gbps |
| GPU (optional) | — | NVIDIA GTX 1660+ | NVIDIA RTX 3080+ |

### 2.2 Validator Node

| Resource | Minimum | Recommended | Optimal |
|---|---|---|---|
| CPU cores | 8 | 16 | 32 |
| RAM | 16 GB | 32 GB | 64 GB |
| Storage (SSD) | 1 TB NVMe | 2 TB NVMe | 4 TB NVMe |
| Network bandwidth | 100 Mbps | 1 Gbps | 10 Gbps |
| Uptime | 99% | 99.9% | 99.99% |

### 2.3 Light Client / RPC Node

| Resource | Minimum | Recommended |
|---|---|---|
| CPU cores | 2 | 4 |
| RAM | 4 GB | 8 GB |
| Storage (SSD) | 100 GB | 250 GB |
| Network bandwidth | 5 Mbps | 25 Mbps |

### 2.4 Desktop Wallet

| Resource | Minimum | Recommended |
|---|---|---|
| CPU cores | 2 | 4 |
| RAM | 4 GB | 8 GB |
| Storage | 500 MB | 1 GB |
| Display | 1280x720 | 1920x1080 |

---

## 3. Rust Version Support

### 3.1 Supported Rust Versions

| Rust Version | Status | Notes |
|---|---|---|
| 1.85.0+ (MSRV) | **Minimum Supported** | Officially supported; CI tested |
| 1.86.0+ | **Supported** | Stable channel |
| 1.87.0+ | **Supported** | Stable channel |
| 1.88.0+ | **Supported** | Stable channel |
| 1.89.0+ | **Supported** | Stable channel |
| 1.90.0+ | **Supported** | Stable channel |
| nightly | **Compatible** | Development builds only; not for production |

### 3.2 Build Toolchain Requirements

| Tool | Minimum Version | Purpose |
|---|---|---|
| `cargo` | 1.85.0+ | Package manager and build system |
| `rustc` | 1.85.0+ | Compiler |
| `rustfmt` | 1.85.0+ | Code formatting (enforced in CI) |
| `clippy` | 1.85.0+ | Linting (warnings denied in CI) |
| `cargo-audit` | 0.21+ | Security advisory scanning |
| `cargo-tarpaulin` | 0.27+ | Code coverage (optional) |

### 3.3 Cargo Features

| Feature | Default | Description |
|---|---|---|
| `default` | Yes | Standard node with all production features |
| `zk` | No | Zero-knowledge proof support (bridge) |
| `gpu` | No | GPU mining backend (CUDA/Metal/OpenCL) |
| `monitoring` | Yes | Prometheus metrics and Grafana integration |
| `testing` | No | Test-only utilities and fuzzing hooks |

---

## 4. Dependency Versions

### 4.1 Core Dependencies (Workspace-Level)

| Crate | Version | Purpose |
|---|---|---|
| `tokio` | 1.40+ | Async runtime |
| `tracing-subscriber` | 0.3.23+ | Structured logging |
| `mimalloc` | 0.1+ | Memory allocator |
| `ahash` | 0.8+ | Fast hashing (with serde) |
| `serde` | 1.0+ | Serialization framework |
| `serde_json` | 1.0+ | JSON support |

### 4.2 Security-Critical Dependencies (Patched)

| Crate | Minimum Version | RUSTSEC | Notes |
|---|---|---|---|
| `quick-xml` | 0.41.0 | RUSTSEC-2026-0108+ | XML parsing |
| `quinn-proto` | 0.11.15 | RUSTSEC-2026-0151+ | QUIC protocol |
| `rustls-webpki` | 0.103.13 | RUSTSEC-2026-0188+ | TLS certificate validation |
| `ring` | 0.17.12 | RUSTSEC-2026-0204+ | Cryptographic primitives |
| `hickory-proto` | 0.26.1 | RUSTSEC-2026-0223+ | DNS resolution |
| `hickory-resolver` | 0.26.1 | RUSTSEC-2026-0223+ | DNS resolver |
| `rustls` | 0.23 | — | TLS implementation |
| `h2` | 0.4.16 | RUSTSEC-2026-0258 | HTTP/2 protocol |

### 4.3 Post-Quantum Cryptography

| Crate | Version | Algorithm | Status |
|---|---|---|---|
| `pqcrypto-dilithium` | (custom wrapper) | ML-DSA-65 (FIPS 204) | Active |
| `ed25519-dalek` | 2.1+ | Ed25519 | Active |
| `p256` | 0.13+ | NIST P-256 (ECDSA) | Active |
| `sha3` | 0.10+ | SHA-3 (Keccak) | Active |
| `blake3` | 1.5+ | BLAKE3 | Active |

**Note:** `pqcrypto-mldsa` was removed from workspace (unmaintained; RUSTSEC-2026-016x). Active Dilithium wrapper used instead.

### 4.4 Networking & RPC

| Crate | Version | Purpose |
|---|---|---|
| `tonic` | 0.12+ | gRPC server |
| `prost` | 0.13+ | Protocol Buffers |
| `hyper` | 1.4+ | HTTP server |
| `axum` | 0.7+ | HTTP API framework |
| `quinn` | 0.11+ | QUIC transport |
| `libp2p` | 0.54+ | P2P networking |

### 4.5 Storage & State

| Crate | Version | Purpose |
|---|---|---|
| `rocksdb` | 0.22+ | Persistent key-value store |
| `sled` | (removed) | — Replaced by RocksDB |
| `dashmap` | 6.0+ | Concurrent HashMap |
| `crossbeam` | 0.8+ | Concurrent data structures |

### 4.6 Smart Contract Dependencies (Solidity)

| Tool | Version | Purpose |
|---|---|---|
| `solc` | 0.8.24+ | Solidity compiler |
| `hardhat` | 2.22+ | Development framework |
| `@openzeppelin/contracts` | 5.0+ | Security-audited contracts |
| `@nomicfoundation/hardhat-toolbox` | 4.0+ | Testing utilities |

---

## 5. Network Protocol Versions

### 5.1 Protocol Versions

| Protocol | Version | Status | Notes |
|---|---|---|---|
| Qanto Wire Protocol | v1 (legacy), v2 (canonical) | Active | V2 is default; V1 deprecated |
| Qanto Consensus | V2 (fixed-point) | Active | Deterministic arithmetic only |
| Qanto DAG | Multi-parent, BFT-finality (pending) | Active | Finality gadget in development |
| Qanto RPC | JSON-RPC 2.0, gRPC | Active | Full API coverage |
| Qanto P2P | GossipSub 1.2 | Active | With HMAC-SHA-256 authentication |

### 5.2 Chain IDs

| Network | Chain ID | Status |
|---|---|---|
| Mainnet | TBD | Pre-launch |
| Testnet | TBD | Pre-launch |
| Local Development | 1337 | Active |
| EVM Compatibility | 1 (Ethereum) — restricted | Guarded |

### 5.3 Serialization Formats

| Format | Usage | Version |
|---|---|---|
| SCALE | Default serialization (Rust) | 2.0 |
| JSON | RPC responses | RFC 8259 |
| Protocol Buffers | gRPC services | proto3 |
| Borsh | Account state | 1.0 |
| RLP | EVM compatibility | Legacy |

---

## 6. Compiler Flags & Build Configuration

### 6.1 Required Build Flags

```toml
# .cargo/config.toml (excerpt)
[build]
target-dir = "target"

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true

[profile.production]
inherits = "release"
debug = false
```

### 6.2 Conditional Compilation

| Flag | Targets | Purpose |
|---|---|---|
| `unix` | Linux, macOS, *BSD | POSIX-specific code |
| `windows` | Windows | Win32-specific code |
| `target_arch = "aarch64"` | ARM64 | ARM-specific optimizations |
| `target_arch = "x86_64"` | x86_64 | x86-specific optimizations |
| `feature = "gpu"` | Linux, macOS | GPU mining support |
| `feature = "zk"` | All | ZK proof verification |

---

## 7. External Integrations

### 7.1 Supported Wallets

| Wallet | Type | Status |
|---|---|---|
| Qanto Desktop Wallet | Native (Tauri v2) | Supported |
| CLI Wallet | Command-line | Supported |
| Hardware Ledger | USB | Planned (T+24 weeks) |

### 7.2 Supported Browsers (Desktop Wallet)

| Browser | Version | Status |
|---|---|---|
| Chrome | 120+ | Supported |
| Firefox | 121+ | Supported |
| Safari | 17+ | Supported |
| Edge | 120+ | Supported |

### 7.3 Monitoring & Observability

| Tool | Version | Status |
|---|---|---|
| Prometheus | 2.50+ | Supported |
| Grafana | 10.0+ | Supported (stub dashboards) |
| Loki | 3.0+ | Planned |
| OpenTelemetry | 1.25+ | Planned |

### 7.4 Infrastructure

| Tool | Version | Status |
|---|---|---|
| Docker | 24+ | Supported |
| Kubernetes | 1.28+ | Partial (Helm charts exist) |
| Terraform | 1.6+ | Planned |
| Ansible | 2.15+ | Supported |

---

## 8. Known Incompatibilities

### 8.1 Known Issues

| Issue | Affected Platforms | Workaround |
|---|---|---|
| Unix domain sockets unavailable | Windows | Use TCP transport instead |
| GPU mining (Metal) limited | macOS | Use CUDA on Linux for production |
| journald logging unavailable | macOS, Windows | Use stdout/file logging |
| SCALE serialization vs RLP | EVM compatibility | Use EVM gateway for cross-chain |

### 8.2 Removed/Deprecated Features

| Feature | Status | Replacement |
|---|---|---|
| `pqcrypto-mldsa` crate | Removed | Active Dilithium wrapper |
| `sled` database | Removed | RocksDB |
| V1 Genesis (100% prefund) | Deprecated | V2 Genesis (QCP-011) |
| Probabilistic-only finality | Deprecated | BFT Finality (QCP-019) |

---

## 9. Build Verification

### 9.1 CI Test Matrix

| Platform | Rust | Status |
|---|---|---|
| macOS ARM64 | stable, nightly | ✅ Pass |
| Linux x86_64 | stable, MSRV (1.85) | ✅ Pass |
| Windows x86_64 | stable | ⚠️ Compatible (limited CI) |

### 9.2 Verification Commands

```bash
# Verify MSRV compatibility
cargo +1.85.0 check --workspace

# Run full test suite
cargo test --workspace

# Verify security audit status
cargo audit

# Check formatting
cargo fmt --all --check

# Run clippy (warnings denied)
cargo clippy --workspace -- -D warnings
```

---

## 10. References

- `Docs/ARCHITECTURE.md` — System architecture
- `Docs/DEPLOYMENT_GUIDE.md` — Deployment procedures
- `Cargo.toml` — Workspace configuration
- `.github/workflows/` — CI/CD pipeline definitions
- `DevOps/docker/` — Container configurations
- `DevOps/helm/` — Kubernetes deployment manifests
