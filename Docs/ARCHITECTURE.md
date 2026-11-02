# Qanto Protocol — Architecture Reference

**Version**: 1.0
**Last Updated**: 2026-09-10
**Scope**: Protocol Core (all workspace crates)
**Audience**: Protocol engineers, security auditors, node operators

---

## Table of Contents

1. [System Overview](#system-overview)
2. [Workspace Architecture](#workspace-architecture)
3. [System Components](#system-components)
4. [Data Flow](#data-flow)
5. [Consensus Mechanism](#consensus-mechanism)
6. [State Management](#state-management)
7. [Network Layer](#network-layer)
8. [Security Architecture](#security-architecture)
9. [Module Reference](#module-reference)
10. [Dependencies](#dependencies)

---

## System Overview

Qanto is a heterogeneous, post-quantum Layer-0 blockchain protocol built in Rust. It uses a Directed Acyclic Graph (DAG) for ledger structure with hybrid Proof-of-Work (PoW) and Proof-of-Stake (PoS) consensus, with post-quantum ML-DSA-65 authorization for all ledger objects (Ed25519 is used only for libp2p transport identity).

### Design Goals

- **10M TPS throughput** via sharded parallel execution
- **Post-quantum security** via native ML-DSA/ML-KEM primitives
- **Deterministic consensus** with fixed-point governance arithmetic
- **Defense in depth** with layered trust boundaries

---

## Workspace Architecture

```
qanto (workspace root)
├── Protocol_Core/
│   ├── qanto-node          # Main node executable & runtime
│   ├── qanto-core          # Core primitives (crypto, storage, networking)
│   ├── qanto-consensus-primitives  # V2 protocol primitives (deterministic)
│   ├── qanto-rpc           # gRPC/JSON-RPC server
│   ├── qanto-relayer       # Cross-chain bridge relayer daemon
│   ├── qanto-zk-sdk        # Zero-knowledge proof SDK
│   └── myblockchain        # QanHash PoW + GPU mining backends
├── qanto-desktop-wallet    # Desktop wallet (Tauri)
├── Scripts/                # Operational scripts
├── Docs/                   # Documentation
└── DevOps/                 # Deployment & infrastructure
```

### Crate Dependency Graph

```
                    ┌─────────────────┐
                    │   qanto-node    │
                    │  (orchestrator) │
                    └───────┬─────────┘
                            │ depends on
        ┌───────────────────┼───────────────────┐
        │                   │                   │
        ▼                   ▼                   ▼
┌───────────────┐  ┌────────────────┐  ┌───────────────┐
│  qanto-core   │  │ qanto-consensus│  │   qanto-rpc   │
│ (crypto,net,  │  │  -primitives   │  │   (gRPC API)  │
│  storage)     │  └────────────────┘  └───────────────┘
└───────┬───────┘
        │
        ▼
┌───────────────┐  ┌────────────────┐  ┌───────────────┐
│ myblockchain  │  │ qanto-relayer  │  │  qanto-zk-sdk │
│ (PoW, GPU)   │  │  (bridge)      │  │  (zk proofs)  │
└───────────────┘  └────────────────┘  └───────────────┘
```

---

## System Components

### 1. qanto-node (Main Runtime)

The primary node executable. Orchestrates all subsystems via tokio async runtime.

**Key Modules:**

| Module | Purpose | Lines |
|--------|---------|-------|
| `node.rs` | Node orchestrator (startup, task management, shutdown) | ~800 |
| `qantodag.rs` | DAG ledger implementation | ~5000 |
| `consensus.rs` | Consensus rules & finality logic | ~1500 |
| `miner.rs` | Mining loop & block production | ~1200 |
| `p2p.rs` | libp2p networking (GossipSub, Kademlia) | ~2000 |
| `mempool.rs` | Transaction mempool management | ~1500 |
| `config.rs` | Configuration loading & validation | ~800 |
| `wallet.rs` | Wallet CLI operations | ~600 |
| `emission.rs` | Token emission schedule | ~400 |
| `saga_ai.rs` | SAGA validator scoring | ~1000 |
| `interoperability.rs` | Cross-chain bridge logic | ~800 |
| `post_quantum_crypto.rs` | ML-DSA/ML-KEM integration | ~600 |
| `persistence.rs` | State persistence (RocksDB) | ~1200 |
| `graphql_server.rs` | GraphQL API endpoint | ~800 |
| `websocket_server.rs` | WebSocket push notifications | ~500 |
| `rpc_backend.rs` | gRPC backend implementation | ~1000 |

**Task Topology:**

```
Node::start()
├── API Server (Axum)         → REST + GraphQL + WebSocket on :8080
├── RPC Server (gRPC)         → qanto-rpc on :50051
├── P2P Server (libp2p)       → GossipSub + Kademlia + Request-Response
├── Command Processor         → P2P command handling
├── WebSocket Broadcast       → 1s interval health/block/mempool push
├── Checkpoint Task           → Every 10 minutes, rotation (max 2)
├── Miner Task (if enabled)   → AdaptiveMiningLoop OR DecoupledProducer
└── JoinSet Monitor           → Any task failure → full shutdown
```

**Startup Sequence:**

1. Load/validate `Config` from TOML
2. Load or generate libp2p Ed25519 keypair
3. Initialize SAGA pallet
4. Open QantoStorage (RocksDB)
5. Load/persist genesis state
6. Load or initialize UTXO set
7. Build QantoDAG with genesis config
8. Instantiate Miner with Qanhash backend
9. Start all async services
10. Begin block production (if miner enabled)

**Shutdown:**

1. Broadcast CancellationToken to all tasks
2. 30-second timeout for graceful completion
3. Abort remaining tasks on timeout
4. Persist checkpoint

---

### 2. qanto-core (Core Primitives)

Shared library providing foundational implementations.

**Key Modules:**

| Module | Purpose |
|--------|---------|
| `qanto_native_crypto.rs` | Native Ed25519, ML-DSA, ML-KEM implementations |
| `qanto_serde.rs` | Zero-copy serialization system |
| `qanto_storage.rs` | RocksDB wrapper with WAL and segment files |
| `qanto_net.rs` | Native P2P networking layer |
| `qanto_p2p.rs` | Alternative P2P implementation |
| `qanto_compat.rs` | Compatibility layer for external library replacement |
| `balance_stream.rs` | Real-time balance broadcasting (tokio broadcast) |
| `dag_aware_mempool.rs` | DAG-structure-aware mempool |
| `protocol_identity.rs` | Post-quantum address derivation |
| `docs.rs` | Intra-doc links and module documentation |

---

### 3. qanto-consensus-primitives (V2 Protocol)

Byte-exact, dependency-light building blocks for the V2 protocol. This crate is the **portable correctness oracle** for QIP-002 vectors.

**Key Modules:**

| Module | Purpose |
|--------|---------|
| `hash.rs` | `hash_v2`, domain separation |
| `pow.rs` | PoW verification, target calculation |
| `record.rs` | CanonicalRecord encoding |
| `identity_v2.rs` | `account_id_v2`, `validator_id_v2` |
| `transaction_v2.rs` | `TransactionEnvelopeV2` |
| `block_v2.rs` | V2 block construction and verification |
| `consensus_parameters.rs` | V2 activation heights |
| `state_root_v2.rs` | V2 state root computation |
| `merkle.rs` | Merkle tree implementations |
| `cache.rs` | LRU cache for V2 operations |
| `state.rs` | State primitives |

---

### 4. qanto-rpc (RPC Server)

gRPC-based RPC server for external API access.

**Exported Types:**
- `RpcBackend`: Backend implementation for the node
- `NetworkStats`: Network statistics snapshot
- `start()`: Server entry point

---

### 5. qanto-relayer (Bridge Relayer)

Cross-chain relayer daemon that polls an EVM JSON-RPC endpoint for bridge lock events and forwards validated claim payloads.

**Exported Types:**
- `RelayerConfig`: Configuration from environment
- `RuntimeBuilder`: Async runtime construction
- `RelayerError`, `RelayerResult`: Error types
- `run()`: Entry point

---

### 6. qanto-zk-sdk (Zero-Knowledge SDK)

SNARK/STARK verification SDK for high-throughput zero-knowledge proofs.

**Exported Types:**
- `ZKProof`: Groth16-style proof (a, b, c)
- `PublicInputs`: Root hash and nullifier
- `BridgeEventWitness`: Bridge event witness structure

---

### 7. myblockchain (Mining & Hash)

CPU and GPU mining backends with QanHash proof-of-work.

**Key Modules:**

| Module | Purpose |
|--------|---------|
| `qanhash.rs` | Main QanHash implementation (CPU + AVX2) |
| `qanhash32x.rs` | 32-bit variant |
| `cuda_gpu.rs` | NVIDIA CUDA mining backend |
| `metal_gpu.rs` | Apple Metal GPU mining backend |
| `error.rs` | Error types |

---

## Data Flow

### Transaction Lifecycle

```
┌─────────────────────────────────────────────────────────────────────────┐
│                        TRANSACTION LIFECYCLE                            │
└─────────────────────────────────────────────────────────────────────────┘

User submits TX
        │
        ▼
┌───────────────┐     ┌──────────────┐     ┌────────────────┐
│  API/WS/gRPC  │────▶│   Mempool    │────▶│ Block Producer │
│  (untrusted)  │     │  (validate)  │     │  (assemble)    │
└───────────────┘     └──────────────┘     └───────┬────────┘
                                                   │
                    ┌──────────────────────────────┘
                    ▼
          ┌─────────────────┐
          │   QantoDAG      │
          │  (consensus     │
          │   verification) │
          └────────┬────────┘
                   │
         ┌─────────┴─────────┐
         ▼                   ▼
┌─────────────────┐  ┌─────────────────┐
│  Finalized TX   │  │   Rejected TX   │
│  (UTXO update)  │  │  (mempool drop) │
└────────┬────────┘  └─────────────────┘
         │
         ▼
┌─────────────────┐
│   Persistence   │
│   (RocksDB)     │
└─────────────────┘
```

### Block Production Flow

```
┌─────────────────────────────────────────────────────────────────────┐
│                       BLOCK PRODUCTION                              │
└─────────────────────────────────────────────────────────────────────┘

Miner task triggered
        │
        ▼
┌──────────────────┐     ┌──────────────────┐     ┌────────────────┐
│  Select Parents  │────▶│  Select TXs from │────▶│  Compute PoW   │
│  (DAG tip set)   │     │  Mempool         │     │  (QanHash)     │
└──────────────────┘     └──────────────────┘     └───────┬────────┘
                                                         │
                                ┌────────────────────────┘
                                ▼
                      ┌─────────────────┐
                      │  Construct Block │
                      │  (sign, hash)    │
                      └────────┬────────┘
                               │
                ┌──────────────┴──────────────┐
                ▼                             ▼
      ┌─────────────────┐           ┌─────────────────┐
      │  Local Validate │           │  Broadcast via  │
      │  (consensus)    │           │  GossipSub      │
      └────────┬────────┘           └────────┬────────┘
               │                             │
               └──────────────┬──────────────┘
                              ▼
                    ┌─────────────────┐
                    │  DAG Insertion  │
                    │  (finalize?)    │
                    └─────────────────┘
```

### Bridge Flow (Cross-Chain)

```
Ethereum Lock Event
        │
        ▼
┌──────────────────┐
│  Relayer Daemon  │
│  (poll EVM RPC)  │
└────────┬─────────┘
         │
         ▼
┌──────────────────┐     ┌──────────────────┐
│  Quorum Check    │────▶│  Bridge Claim    │
│  (signatures)    │     │  (mint UTXO)     │
└──────────────────┘     └────────┬─────────┘
                                  │
                                  ▼
                        ┌─────────────────┐
                        │  QantoDAG       │
                        │  (claim verify) │
                        └─────────────────┘
```

---

## Consensus Mechanism

### Hybrid PoW/PoS

Qanto uses a hybrid consensus model combining Proof-of-Work for block production with Proof-of-Stake for finality.

```
┌───────────────────────────────────────────────────────────────────┐
│                     CONSENSUS OVERVIEW                            │
├───────────────────────────────────────────────────────────────────┤
│                                                                   │
│   PoW Layer (Block Production)                                    │
│   ├── Miners compete via QanHash to produce candidate blocks      │
│   ├── Blocks reference DAG parents (selected-state-parent)        │
│   └── Difficulty retargets to maintain target block rate          │
│                                                                   │
│   PoS Layer (Finality)                                            │
│   ├── Validators stake QANTO tokens                              │
│   ├── 2/3 (67%) stake-weighted quorum required for finality       │
│   └── SAGA scoring influences validator classification            │
│                                                                   │
│   Finality Condition                                              │
│   ├── Block receives signatures from validators                   │
│   ├── Total signing stake ≥ 2/3 of active stake                 │
│   └── Once satisfied, block is irreversible                       │
│                                                                   │
└───────────────────────────────────────────────────────────────────┘
```

### QanHash (Proof-of-Work)

Custom PoW hash function designed for ASIC resistance and GPU compatibility.

- **Algorithm**: Multi-round mixing with memory-hard properties
- **Target**: Adjustable difficulty via `difficulty_to_target()`
- **Verification**: `is_solution_valid()` checks hash below target
- **Backends**: CPU (AVX2), NVIDIA CUDA, Apple Metal

### SAGA Scoring

Validator behavior classification system:

| Classification | Criteria | Effect |
|---------------|----------|--------|
| **Beneficial** | High performance (≥0.9) + high stake (≥200K) + PoCo credentials | Priority block production |
| **Neutral** | Default | Standard participation |
| **Malicious** | Low performance (<0.2) + low stake (<50K) | Slashing risk |

### Governance

Stake-weighted voting with fixed-point arithmetic:

```rust
// Fixed-point scale (no f64 in consensus)
const GOVERNANCE_FIXED_POINT_SCALE: i128 = 1_000_000_000;

// Voting power = stake * reputation_multiplier
// Quorum threshold = 2/3 of total_active_stake
```

---

## State Management

### UTXO Model

Qanto uses a UTXO (Unspent Transaction Output) model:

```
┌─────────────────────────────────────────────────────────────────┐
│                       UTXO STATE                                │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│   UTXO Set (in-memory + persisted)                              │
│   ├── Spendable outputs: address + amount + lock script        │
│   ├── Indexed by: OutPoint (tx_hash + output_index)            │
│   └── Pruned by: Transaction consumption                       │
│                                                                 │
│   State Transitions                                             │
│   ├── Block accepted → consumed outputs removed, new added     │
│   ├── Block reverted → outputs restored (reorg handling)       │
│   └── Snapshot → checkpoint at configured intervals            │
│                                                                 │
│   Storage (QantoStorage)                                        │
│   ├── RocksDB backend with column families                     │
│   ├── Write-Ahead Log (WAL) for crash safety                   │
│   └── Periodic compaction                                      │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

### Persistence

| Component | Technology | Purpose |
|-----------|-----------|---------|
| Block storage | RocksDB (LSM-tree) | Persistent block/chain data |
| State (UTXO) | RocksDB + in-memory cache | Fast UTXO lookups |
| Checkpoints | Serialized state snapshots | Recovery & fast sync |
| WAL | Append-only log | Crash safety |

### Emission Schedule

- **Total supply**: 21,000,000,000 QANTO (fixed cap)
- **Halving**: Periodic reduction in block rewards
- **Validation**: `total_supply_never_exceeds_max` test enforces cap

---

## Network Layer

### P2P Stack

```
┌─────────────────────────────────────────────────────────────────┐
│                       P2P STACK                                 │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│   Application Layer                                             │
│   ├── GossipSub (block/tx propagation)                         │
│   ├── Kademlia DHT (peer discovery)                            │
│   └── Request-Response (state sync)                            │
│                                                                 │
│   Security Layer                                                │
│   ├── Noise XX (handshake authentication)                      │
│   └── Yamux (multiplexing)                                     │
│                                                                 │
│   Transport Layer                                               │
│   ├── TCP (primary)                                            │
│   └── WebSocket (browser/bridge)                               │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

### Message Types

| Type | Direction | Purpose |
|------|-----------|---------|
| Block | Bidirectional | Block propagation |
| Transaction | Bidirectional | TX broadcast |
| Ping/Pong | Bidirectional | Liveness check |
| PeerList | Bidirectional | Peer discovery |
| StateRequest/Response | Bidirectional | State sync |

### Connection Management

- **Peer scoring**: GossipSub scoring deprioritizes low-reputation peers
- **Connection limits**: Per-peer and global connection limits
- **Retry with jittered backoff**: Automatic reconnection on failure
- **Atomic peer cache**: Temp file + rename for corruption safety

---

## Security Architecture

### Trust Boundaries

```
┌─────────────────────────────────────────────────────────────────┐
│                     TRUST BOUNDARIES                            │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│   Boundary 1: Network ↔ Node                                    │
│   ├── All inbound blocks/transactions are untrusted             │
│   ├── API endpoints accept arbitrary input                      │
│   └── Mitigation: Full cryptographic verification              │
│                                                                 │
│   Boundary 2: Mempool ↔ Consensus                              │
│   ├── Mempool TXs are syntactically validated only             │
│   ├── Block producers re-validate during construction          │
│   └── Mitigation: State-acceptance checks                      │
│                                                                 │
│   Boundary 3: Bridge ↔ Native Chain                            │
│   ├── Bridge claims originate from external chains             │
│   ├── Relayer signature quorum is the sole trust anchor        │
│   └── Mitigation: Collateral caps, quorum requirements         │
│                                                                 │
│   Boundary 4: Validator ↔ Validator                            │
│   ├── Each validator is assumed independently adversarial       │
│   ├── 2/3 stake-weighted quorum required for safety            │
│   └── Mitigation: Slashing conditions                         │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

### Cryptographic Primitives

| Primitive | Use Case | Status |
|-----------|----------|--------|
| ML-DSA-65 | Transaction/block/finality signatures | Active |
| Ed25519 | libp2p transport identity (no spending authority) | Active |
| ML-KEM (Kyber) | Key encapsulation | Implemented + KAT-tested, not yet wired into transport |
| QanHash | Proof-of-Work | Active |
| QanHash32x | Block hashing + txids/identities (custom) | Active |
| BIP-39/44 | Wallet derivation | Active |
| Noise XX | P2P handshake | Active |

### Code Safety

- **Unsafe code policy**: `#[forbid(unsafe_code)]` on `qanto-consensus-primitives`
- **Unsafe code tracking**: Explicit allowlists where required (GPU, FFI)
- **Clippy enforcement**: `clippy::all` + pedantic/nursery lints

---

## Module Reference

### qanto-node Modules

```
qanto-node/src/
├── adaptive_mining.rs         # SAGA-informed mining loop
├── analytics_dashboard.rs     # Metrics dashboard
├── block_producer.rs          # Block assembly
├── config.rs                  # Configuration loading
├── consensus.rs               # Consensus rules
├── decentralization.rs        # Decentralization metrics
├── decoupled_producer.rs      # High-throughput block production
├── deterministic_mining.rs    # Deterministic PoW verification
├── diagnostics.rs             # Node diagnostics
├── difficulty_retarget.rs     # Difficulty adjustment
├── elite_mempool.rs           # Experimental mempool
├── emission.rs                # Token emission schedule
├── gas_fee_model.rs           # Fee calculation
├── graphql_api.rs             # GraphQL schema
├── graphql_server.rs          # GraphQL endpoint
├── interoperability.rs        # Bridge logic
├── interplanetary.rs          # Future: interplanetary networking
├── mempool.rs                 # Transaction mempool
├── metrics.rs                 # System metrics (CPU, memory)
├── miner.rs                   # Mining orchestrator
├── mining_celebration.rs      # Mining reward utilities
├── mining_metrics.rs          # Mining performance metrics
├── node.rs                    # Node orchestrator
├── omega.rs                   # Omega protocol (future)
├── optimized_qdag.rs          # Optimized DAG operations
├── p2p.rs                     # libp2p networking
├── p2p_mesh.rs                # Mesh networking
├── password_utils.rs          # Password hashing
├── performance_monitoring.rs  # Performance tracking
├── performance_optimizations.rs # Performance enhancements
├── performance_validation.rs  # Performance assertions
├── persistence.rs             # State persistence
├── pipeline.rs                # Transaction pipeline
├── post_quantum_crypto.rs     # ML-DSA/ML-KEM
├── privacy.rs                 # Privacy features
├── protocol.rs                # Protocol definitions
├── resource_cleanup.rs        # Graceful shutdown
├── saga_ai.rs                 # SAGA validator scoring
├── shutdown.rs                # Shutdown procedures
├── telemetry.rs               # Telemetry collection
├── timing.rs                  # Timing utilities
├── absolute_genesis.rs        # Genesis loading
├── config_validation.rs       # Config validation rules
├── sharding.rs                # Sharding (future)
├── zk.rs                      # ZK proof integration
├── derive_genesis_key.rs      # Genesis key derivation
├── generate_wallet.rs         # Wallet generation
├── get_address.rs             # Address derivation
├── import_wallet.rs           # Wallet import
└── metrics_server.rs          # Metrics endpoint
```

---

## Dependencies

### Key Dependencies

| Category | Crate | Purpose |
|----------|-------|---------|
| Async runtime | `tokio` | Async/await runtime |
| Cryptography | `ed25519-dalek` | Ed25519 signatures |
| Cryptography | `sha3` | SHA3-256 hashing |
| Cryptography | `ring` | Cryptographic primitives |
| Cryptography | `aws-lc-rs` | AWS-LC crypto |
| Networking | `libp2p` | P2P networking stack |
| Networking | `quinn` | QUIC transport |
| Serialization | `serde` | Serialization framework |
| Serialization | `bincode` | Binary serialization |
| Storage | `rocksdb` | LSM-tree storage |
| RPC | `tonic` | gRPC framework |
| RPC | `prost` | Protocol buffers |
| API | `axum` | HTTP server framework |
| Logging | `tracing` | Structured logging |
| Logging | `tracing-subscriber` | Log output |
| GPU | `metal` | Apple Metal (GPU) |
| GPU | `cuda` | NVIDIA CUDA (GPU) |
| FFI | `libc` | C library bindings |
| FFI | `rocksdb` | RocksDB bindings |

### Dependency Policy

- **License verification**: `cargo deny` enforces approved licenses
- **Vulnerability scanning**: Advisory database checked on build
- **Version pinning**: Transitive dependencies pinned for security patches
- **Audit**: `audit.toml` configures `cargo-auditable` for SBOM generation

---

## Testing

### Test Infrastructure

- **711+ tests** passing on `main`
- **Property-based tests**: `proptest` for consensus primitives
- **Regression tests**: 116 regression tests for edge cases
- **Integration tests**: Multi-node network tests
- **Exploit tests**: 12 attack scenario tests

### Running Tests

```bash
# All workspace tests
cargo test --workspace

# Specific crate
cargo test -p qanto-core

# Property-based tests
cargo test -p qanto-consensus-primitives --test properties

# Exploit tests
cargo test -p qanto-node --test attack_*
```

---

*This document is a living reference. Update it when adding new modules or changing data flows.*
