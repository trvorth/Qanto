# Frequently Asked Questions (FAQ)

**Last Updated:** 2026-09-10
**Version:** 2.0
**Status:** Active (replaces previous FAQ)

---

## Table of Contents

1. [General](#general)
2. [Technology](#technology)
3. [Cryptography & Security](#cryptography--security)
4. [Staking & Validation](#staking--validation)
5. [Rewards & Tokenomics](#rewards--tokenomics)
6. [Performance](#performance)
7. [Building & Development](#building--development)
8. [Testnet](#testnet)
9. [Governance](#governance)
10. [Getting Help](#getting-help)

---

## General

### What is Qanto?

Qanto is an experimental **Layer-0 blockchain research prototype** built in Rust. It combines a **Directed Acyclic Graph (DAG)** ledger structure with **Proof-of-Work (PoW)** consensus, secured by **post-quantum cryptography** (ML-DSA-65, ML-KEM-768).

Unlike conventional blockchains where each block references exactly one parent, Qanto blocks reference parent blocks via a selected-state-parent mechanism, enabling parallel block production and state root commitments.

**Current status:** Qanto is a research prototype in active development. It is **NOT SAFE FOR MAINNET** with real economic value. BFT finality, bridge verification, and several other mainnet requirements are in development.

### What is the native token?

| Property | Value |
|----------|-------|
| Symbol | QNTO |
| Native Decimals | 9 (1 QAN = 1,000,000,000 base units) |
| Max Supply | 21,000,000,000 QANTO |
| Chain ID | `1234` (`0x4D2`) |
| Target Block Time | 3 seconds (configurable) |
| Halving Period | ~97.2 days (8,400,000 seconds) |
| Halving Factor | 0.999 (0.1% reduction per period) |

### What consensus mechanism does Qanto use?

Qanto uses a **hybrid PoW/PoS consensus model**:

- **PoW Layer:** Miners compete via the QanHash algorithm to produce blocks. This provides Sybil resistance and permissionless block production.
- **PoS Layer (planned):** Validators stake QANTO and participate in BFT finality voting. 2/3+1 stake-weighted quorum provides deterministic finality.

**Current status:** PoW is active. BFT finality (QCP-019) is in development with deterministic finality targeted for V2 activation.

### What makes Qanto different from other blockchains?

1. **Post-quantum cryptography:** Native ML-DSA-65 signing (FIPS 204) provides quantum-resistant transaction and block signatures.
2. **DAG ledger:** Selected-state-parent mechanism enables state root commitments while maintaining DAG parallelism.
3. **Deterministic consensus:** Fixed-point arithmetic throughout consensus path (no f64 in consensus).
4. **Cryptographic agility:** Extensible algorithm identifiers enable future PQC algorithm upgrades.
5. **Memory-hard PoW:** QanHash algorithm designed for ASIC resistance and GPU compatibility.
6. **Hybrid security:** Classical (Ed25519) + post-quantum (ML-DSA-65) during transition period.

### Is Qanto a good investment?

**We cannot and will not provide investment advice.** Qanto is a research prototype with known limitations. The token has no economic value, and the protocol is not ready for mainnet deployment. Any decisions to acquire or hold QANTO tokens should be based on your own research and risk assessment.

---

## Technology

### What programming language is Qanto built in?

Qanto is built in **Rust**, with the following language breakdown:

| Language | Usage | Approximate LOC |
|----------|-------|-----------------|
| Rust | Core protocol, node, wallet, SDKs | ~122,000 |
| Solidity | Smart contracts | ~5,000 |
| TypeScript | Wallet frontend, dApps | ~10,000 |
| Python | SDK, tooling | ~2,000 |

Rust was chosen for its memory safety guarantees, performance, and strong type system — critical properties for blockchain infrastructure.

### What is the architecture?

Qanto follows a modular workspace architecture:

```
qanto (workspace)
├── qanto-node          # Main node executable & orchestrator
├── qanto-core          # Core primitives (crypto, storage, networking)
├── qanto-consensus-primitives  # V2 protocol primitives (deterministic)
├── qanto-rpc           # gRPC/JSON-RPC server
├── qanto-relayer       # Cross-chain bridge relayer
├── qanto-zk-sdk        # Zero-knowledge proof SDK
├── myblockchain        # QanHash PoW + mining backends
└── qanto-desktop-wallet # Desktop wallet (Tauri + React)
```

See [Architecture Reference](./ARCHITECTURE.md) and [V2 Architecture](./guide/ARCHITECTURE_V2.md) for details.

### What is QanHash?

QanHash is Qanto's custom Proof-of-Work algorithm:

- **Type:** Memory-hard, multi-round mixing
- **Design goal:** ASIC resistance with GPU compatibility
- **DAG-based:** Precomputed per epoch (height // 2016), cached globally
- **Backends:** CPU (AVX2), NVIDIA CUDA, Apple Metal
- **Verification:** Deterministic integer arithmetic, no floating point
- **Target calculation:** `(2^256 - 1) / difficulty`

### What is SAGA?

SAGA is an **adaptive controller** that provides:

- Validator behavior classification (Beneficial/Neutral/Malicious)
- Carbon impact estimation per transaction
- Governance proposal management
- Analytics dashboard metrics

**Important:** SAGA is explicitly isolated from consensus. Its outputs are advisory only and do not affect block validation or emission. This isolation prevents AI nondeterminism from affecting consensus safety.

### What is ΩMEGA?

ΩMEGA is a global telemetry and monitoring system that tracks:

- Network health metrics
- Validator performance statistics
- Transaction throughput and latency
- Resource utilization (CPU, memory, disk)

ΩMEGA state uses deterministic u128 fixed-point arithmetic (no f64) to ensure all honest nodes compute identical values.

### What are the hardware requirements?

| Resource | Minimum | Recommended | Validator |
|----------|---------|-------------|-----------|
| RAM | 8 GB | 16 GB | 32 GB |
| Storage | 50 GB SSD | 100 GB+ SSD | 500 GB+ NVMe |
| CPU | 4 cores | 8+ cores | 16+ cores |
| GPU | Optional (CUDA/Metal) | For mining research | Not required |
| Network | 10 Mbps | 100+ Mbps | 1+ Gbps |
| OS | Linux, macOS, Windows | Ubuntu 22.04+ | Ubuntu 22.04+ |

**Prerequisites:** Rust (nightly in `rust-toolchain.toml`), Node.js (v20+), pkg-config, protobuf-compiler.

---

## Cryptography & Security

### Is Qanto post-quantum secure?

**Partially, with a clear path to full PQ security.**

**Currently active:**
- ML-DSA-65 (FIPS 204) signatures for transactions and blocks
- ML-KEM-768 key encapsulation (limited integration)
- Domain-separated V2 hashing (SHA3-256 with frame header)

**Still classical:**
- Ed25519 for wallet and P2P identity
- P-256 custom scheme (deprecated, scheduled for removal)

**Migration plan:** See [QCP-025](./protocol_changes/QCP-025_PQC_Migration.md) for the full migration timeline from hybrid to PQ-only operations.

### How are post-quantum keys managed?

1. **Key generation:** ML-DSA-65 keypair generated from 32-byte cryptographically random seed (OsRng)
2. **Address derivation:** `AccountIdV2 = hash_v2(Domain::AccountId, chain_id, schema, canonical_record(pubkey))`
3. **Storage:** Private keys encrypted with AES-256-GCM, zeroized on drop
4. **Verification:** Constant-time comparison via `subtle::ConstantTimeEq`

### What about side-channel attacks?

Qanto mitigates side-channel risks through:
- Constant-time comparison for signature verification
- Zeroization of private key material on drop
- Domain-separated hashing to prevent cross-domain attacks
- Memory-safe Rust implementation (no buffer overflows)

Formal constant-time verification is planned but not yet complete.

### Is the codebase audited?

Yes, multiple audits have been conducted:

| Audit | Scope | Status | Evidence |
|-------|-------|--------|----------|
| Internal A-Z Engineering Audit | Full codebase | **COMPLETE** | `AUDIT_LEDGER.md` |
| Crypto Primitive Audit | ML-DSA-65, Ed25519, P-256, HMAC | **COMPLETE** | `CRYPTO_AUDIT_REPORT.md` |
| PQC Assessment | Post-quantum readiness | **COMPLETE** | `phase4_pqc_assessment.md` |
| CertiK-Style Scoring | 15-component assessment | **COMPLETE** | `SCORING_REMEDIATION.md` |
| External Independent Audit | Third-party review | **OPEN** | TBD |
| Formal Verification | Consensus safety proofs | **OPEN** | TBD |

**Overall verdict:** Public testnet ready with blockers. Mainnet readiness requires resolution of all P0 findings.

### How are vulnerabilities reported?

Submit security vulnerabilities privately:

1. Use [GitHub private vulnerability report](https://github.com/trvorth/qanto/security/advisories/new)
2. Do **not** open public issues with vulnerability details
3. Provide sufficient technical detail for assessment

**Response timeline:**

| Phase | Target |
|-------|--------|
| Acknowledgment | 48 hours |
| Initial Assessment | 7 calendar days |
| Status Updates | Every 7 days until remediation |
| Resolution | Next development milestone |

---

## Staking & Validation

### How do I stake QANTO?

Live staking is not yet implemented. During the testnet phase, you can participate by:

1. **Run a node:** `cargo run --release --bin qanto -- start --config config.toml`
2. **Mine blocks:** Set `mining_enabled = true` in config
3. **Join as validator:** Once BFT finality activates (QCP-019), validators will be able to stake and participate in finality voting

### How do I become a validator?

The validator system is under development. Requirements will include:

- Identity binding: PQ keys bound to validator identity (QIP-001)
- Minimum stake: TBD by governance
- Hardware: Meet recommended specifications
- BFT finality: Participate in prevote/precommit rounds

See [Validator Guide](./guide/VALIDATOR_GUIDE.md) for current status.

### What are the slashing conditions?

Slashing conditions are defined for the planned BFT finality system:

- **Double-voting:** Two conflicting pre-commits at same height → 100% stake slashed
- **Surround votes:** Pre-commiting a conflicting chain → stake slashed
- **Extended downtime:** >1 hour offline → 1% of stake per hour

These will be activated with QCP-019 BFT Finality.

---

## Rewards & Tokenomics

### What are the mining rewards?

The configured initial block reward is **50 QNTO per block** (50,000,000,000 base units), with a 0.999 halving factor per ~97.2-day period.

**Important caveats:**
- The emission schedule is not economically validated
- The genesis allocation currently distributes the full 21B supply
- Mining rewards on the testnet have no economic value
- The economic model is under review and subject to change

See [Tokenomics](./guide/TOKENOMICS.md) for details.

### What is the fee model?

Qanto uses a tiered fee structure:

| Transaction Amount | Fee Rate |
|-------------------|----------|
| < 1M QAN | 0% (minimum fee only) |
| 1M - 10M QAN | 1% |
| 10M - 100M QAN | 2% |
| > 100M QAN | 3% |

Minimum transaction fee: 100 base units (0.0000001 QAN)
Minimum transaction gas: 21,000

Fee calculations use deterministic u128 fixed-point arithmetic (no f64).

### How is the supply cap enforced?

The 21B QANTO supply cap is enforced at multiple levels:

1. **Compile-time assertions:** `const MAX_SUPPLY: u128 = 21_000_000_000 * Q_SCALE`
2. **Runtime checks:** `total_supply_never_exceeds_max` invariant test
3. **Emission validation:** `Emission::next_block_reward(height)` clamps to remaining supply
4. **Invariant tests:** Property-based tests verify supply conservation

---

## Performance

### How fast is Qanto?

**The responsible answer: not yet measured under realistic conditions.**

| Metric | Target | Current Status |
|--------|--------|----------------|
| Sustained TPS (simple transfers) | ≥10,000 | Unmeasured |
| Block time | 3 seconds | Variable |
| Finality latency | ≤10 seconds | N/A (finality disabled) |
| Block propagation | <2s (p99) | Unmeasured |
| PQ signature verification | ≥100K/s | ~12K/s single, ~1.5M/s parallel |

A valid performance result must separately report offered, parsed, signature-valid, state-valid, accepted, persisted, propagated, and finalized rates. No comprehensive WAN throughput data exists yet.

### What is the target block time?

The target block time is **3 seconds** (configurable from 1-10 seconds via governance). Current block times depend on network conditions, mining difficulty, and peer connectivity.

### What is the expected finality time?

**Automatic finality is currently disabled.** The protocol provides only probabilistic finality. Under normal conditions, 6 confirmations (~18 seconds) provide approximately 99.9% settlement assurance, but this is never absolute.

The proposed BFT Finality Gadget (QCP-019) would provide deterministic finality in **6-9 seconds** once activated.

### What are the scalability plans?

V2 introduces several scalability enhancements:

1. **DAG-based mempool:** Parallel transaction validation and conflict detection
2. **State sharding:** Horizontal scaling via UTXO set partitioning
3. **ZK-SNARKs:** Privacy-preserving proofs with efficient verification
4. **Decentralized sequencer:** Distributed block production via VRF leader rotation
5. **Light clients:** Efficient verification for resource-constrained devices

See [Architecture V2](./guide/ARCHITECTURE_V2.md) for details.

---

## Building & Development

### How do I build Qanto?

```bash
# Clone repository
git clone https://github.com/trvorth/Qanto.git && cd Qanto

# Build (default features)
cargo build --release

# Build with all features
cargo build --release --features infinite-strata,zk

# Run tests
cargo test --workspace

# Generate wallet
cargo run --release --bin qantowallet -- gen

# Start node
cargo run --release --bin qanto -- start --config config.toml --wallet wallet.key --clean
```

### What API interfaces are available?

| Interface | Endpoint | Protocol |
|-----------|----------|----------|
| REST API | `http://localhost:8080/api/v1/` | HTTP/JSON |
| JSON-RPC | `http://localhost:8080/rpc` | HTTP/JSON |
| gRPC | `localhost:50051` | HTTP/2 + Protobuf |
| GraphQL | `http://localhost:8080/graphql` | HTTP/JSON |
| WebSocket | `ws://localhost:8080/ws` | WebSocket |
| Prometheus | `http://localhost:8080/metrics/prometheus` | Text exposition |

See [API Reference](./guide/api-reference.md) and [RPC API](./guide/RPC_API.md) for documentation.

### What smart contracts are available?

| Contract | Status | Purpose |
|----------|--------|---------|
| WQNTO | Active | ERC-20 wrapped native token |
| QUSD | Incomplete | Stablecoin (no peg mechanism) |
| QantoSwap | Stub | AMM (intentionally reverts) |
| QantoDrop | Basic | NFT airdrop (limited controls) |
| QantoGovernor | Incompatible | Governance (parameters misconfigured) |

**Production integration is blocked.** No production WQNTO address is published, and bridge claims fail closed.

### What SDKs are available?

| Language | Package | Status |
|----------|---------|--------|
| JavaScript/TypeScript | `sdk/javascript/` | ethers.js-compatible, research-grade |
| Python | `sdk/python/` | REST/gRPC client, research-grade |

These are research-grade SDKs and should not be used for production value transfers.

---

## Testnet

### How do I join the testnet?

See [Join Testnet Guide](./guide/join-testnet-guide.md) for step-by-step instructions.

**Quick start:**
```bash
git clone https://github.com/trvorth/Qanto.git && cd Qanto
cargo build --release --features infinite-strata
cargo run --release --bin qantowallet -- gen
cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key --clean
```

### Is there a testnet token faucet?

A faucet contract exists in the Solidity suite for testing purposes. It is not deployed to any public network with economic value. Testnet QNTO has no real-world value.

### Can I add Qanto Testnet to MetaMask?

```json
{
  "chainId": "0x4D2",
  "chainName": "QANTO Testnet",
  "nativeCurrency": { "name": "QNTO", "symbol": "QNTO", "decimals": 9 },
  "rpcUrls": ["https://trvorth-qanto-testnet.hf.space/rpc"],
  "blockExplorerUrls": ["https://qanto.org/public/explorer/index.html"]
}
```

**Note:** Testnet endpoints are legacy metadata. No active public testnet with value is confirmed running.

---

## Governance

### How does governance work?

Qanto uses a stake-weighted on-chain governance system:

1. **Proposal submission:** Any stakeholder can submit a governance proposal
2. **Discussion period:** 7-day community discussion
3. **Voting period:** 5-day voting period with stake-weighted votes
4. **Timelock:** 7-day timelock before execution
5. **Execution:** Automatic execution after timelock

See [Governance Guide](./guide/GOVERNANCE.md) for details.

### What are the QCPs?

**Qanto Change Proposals (QCPs)** are formal proposals for protocol changes. They follow a standardized format:

| QCP | Title | Status |
|-----|-------|--------|
| QCP-011 | V2 Genesis Activation | Approved |
| QCP-012 | Genesis Difficulty Calibration | Approved |
| QCP-013 | BFT Finality Gadget | Draft |
| QCP-014 | State Rent & Storage Bonds | Approved |
| QCP-015 | OnChain Treasury | Approved |
| QCP-016 | State Rent | Approved |
| QCP-017 | V2 Genesis Fair Launch | Approved |
| QCP-018 | Bridge Verifier Activation | Proposed |
| QCP-019 | BFT Finality Activation | Proposed |
| QCP-020 | Continuous Remediation | Active |
| QCP-021 | Testnet Launch | Approved |
| QCP-022 | EVM Compatibility | Proposed |
| QCP-023 | Onchain Governance | Phase-1 wiring implemented (2026-12-12); activation Pending |
| QCP-024 | Mainnet Readiness | Draft |
| QCP-025 | PQC Migration | Draft |

See [Protocol Change Proposals](./protocol_changes/) for full details.

---

## Getting Help

### Where can I get support?

- [Discord](https://discord.gg/curfp5FKWV) — #support channel
- [GitHub Issues](https://github.com/trvorth/Qanto/issues) — for bugs
- [GitHub Discussions](https://github.com/trvorth/Qanto/discussions) — for questions

### How do I contribute?

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/my-feature`)
3. Run checks documented in `CONTRIBUTING.md`
4. Submit a Pull Request

See `CONTRIBUTING.md` for detailed guidelines.

### Where is the whitepaper?

[Qanto Whitepaper](./whitepaper/Qanto-whitepaper.pdf) — academic whitepaper describing the protocol design.

### Where is the roadmap?

[Roadmap](./ROADMAP.md) — development roadmap and milestone tracking.

### Where can I read the security audit?

The master A-to-Z engineering audit is available at `Docs/audits/2026-08-08-master-a-z/`. See `AUDIT_LEDGER.md` for the current status.

### Where can I find protocol specifications?

- [Architecture Reference](./ARCHITECTURE.md) — V1 architecture
- [Architecture V2](./guide/ARCHITECTURE_V2.md) — Next-generation design
- [Protocol Changes](./protocol_changes/) — QCP proposals
- [API Reference](./guide/api-reference.md) — API documentation
- [RPC API](./guide/RPC_API.md) — RPC endpoints

---

*This FAQ is updated regularly. For the latest information, check the [Qanto GitHub repository](https://github.com/trvorth/Qanto).*
