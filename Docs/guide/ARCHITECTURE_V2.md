# Qanto Architecture V2 — Next-Generation Design

**Version:** 2.0-draft
**Last Updated:** 2026-09-10
**Scope:** Protocol V2 Architecture (post-V2 genesis activation)
**Audience:** Protocol engineers, researchers, node operators

---

## Table of Contents

1. [Overview](#overview)
2. [DAG-Based Mempool](#dag-based-mempool)
3. [Sharded State Architecture](#sharded-state-architecture)
4. [ZK-SNARK Integration](#zk-snark-integration)
5. [Cross-Chain Interoperability](#cross-chain-interoperability)
6. [Decentralized Sequencer](#decentralized-sequencer)
7. [Light Client Protocol](#light-client-protocol)
8. [Migration from V1](#migration-from-v1)

---

## Overview

Qanto V2 introduces a next-generation architecture designed to address the scalability, privacy, and interoperability limitations of the V1 prototype. While V1 establishes the core consensus primitives and post-quantum security foundation, V2 builds upon this base to enable:

- **Higher throughput** via DAG-based mempool and parallel execution
- **Horizontal scalability** via state sharding
- **Privacy-preserving transactions** via ZK-SNARKs
- **Seamless cross-chain communication** via standardized protocols
- **Decentralized sequencing** via distributed sequencer network
- **Resource-efficient verification** via light clients

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                         QANTO V2 ARCHITECTURE                               │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  ┌─────────────────────────────────────────────────────────────────────┐   │
│  │                     APPLICATION LAYER                               │   │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────────────┐  │   │
│  │  │ Wallet   │  │ dApps    │  │ Bridge   │  │ Governance       │  │   │
│  │  └──────────┘  └──────────┘  └──────────┘  └──────────────────┘  │   │
│  └─────────────────────────────────────────────────────────────────────┘   │
│                                                                             │
│  ┌─────────────────────────────────────────────────────────────────────┐   │
│  │                     EXECUTION LAYER                                 │   │
│  │  ┌──────────────────┐  ┌──────────────────┐  ┌────────────────┐  │   │
│  │  │ DAG Mempool      │  │ Sharded State    │  │ ZK Circuits    │  │   │
│  │  │ (parallel TX     │  │ (horizontal      │  │ (privacy       │  │   │
│  │  │  ordering)       │  │  scaling)        │  │  proofs)       │  │   │
│  │  └──────────────────┘  └──────────────────┘  └────────────────┘  │   │
│  └─────────────────────────────────────────────────────────────────────┘   │
│                                                                             │
│  ┌─────────────────────────────────────────────────────────────────────┐   │
│  │                     CONSENSUS LAYER                                 │   │
│  │  ┌──────────────────┐  ┌──────────────────┐  ┌────────────────┐  │   │
│  │  │ PoW Mining       │  │ BFT Finality     │  │ Sequencer      │  │   │
│  │  │ (block           │  │ (deterministic   │  │ (decentralized │  │   │
│  │  │  production)     │  │  finality)       │  │  ordering)     │  │   │
│  │  └──────────────────┘  └──────────────────┘  └────────────────┘  │   │
│  └─────────────────────────────────────────────────────────────────────┘   │
│                                                                             │
│  ┌─────────────────────────────────────────────────────────────────────┐   │
│  │                     NETWORK LAYER                                   │   │
│  │  ┌──────────────────┐  ┌──────────────────┐  ┌────────────────┐  │   │
│  │  │ libp2p (gossip,  │  │ Light Client     │  │ Cross-Chain    │  │   │
│  │  │ kad, request-    │  │ Protocol         │  │ Protocol       │  │   │
│  │  │ response)        │  │ (efficient sync) │  │ (IBC-like)     │  │   │
│  │  └──────────────────┘  └──────────────────┘  └────────────────┘  │   │
│  └─────────────────────────────────────────────────────────────────────┘   │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## DAG-Based Mempool

### Design Rationale

The current mempool implementation uses a priority queue ordered by fee rate. This creates a serialization bottleneck: all transactions are ordered linearly, preventing parallel execution even when transactions are independent.

V2 introduces a **DAG-based mempool** that tracks transaction dependencies explicitly, enabling:

1. **Parallel validation** of independent transactions
2. **Optimal transaction ordering** for maximum throughput
3. **Congestion-aware fee estimation** based on DAG depth
4. **Conflict detection** before block inclusion

### Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                     DAG MEMPOOL                                  │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│   Incoming TXs                                                   │
│        │                                                         │
│        ▼                                                         │
│   ┌──────────┐     ┌─────────────────────────────────────┐     │
│   │ Parser   │────▶│ Dependency Graph Builder            │     │
│   │ & Verify │     │                                     │     │
│   └──────────┘     │  1. Parse inputs/outputs            │     │
│                    │  2. Identify UTXO dependencies      │     │
│                    │  3. Identify account nonce deps      │     │
│                    │  4. Build dependency edges           │     │
│                    └───────────────┬─────────────────────┘     │
│                                    │                             │
│                                    ▼                             │
│                    ┌─────────────────────────────────────┐     │
│                    │ Topological Partitioner              │     │
│                    │                                     │     │
│                    │  ┌─────┐  ┌─────┐  ┌─────┐       │     │
│                    │  │Shard│  │Shard│  │Shard│       │     │
│                    │  │  A  │  │  B  │  │  C  │       │     │
│                    │  └──┬──┘  └──┬──┘  └──┬──┘       │     │
│                    │     │        │        │            │     │
│                    │     ▼        ▼        ▼            │     │
│                    │  Independent TX batches             │     │
│                    └───────────────┬─────────────────────┘     │
│                                    │                             │
│                                    ▼                             │
│                    ┌─────────────────────────────────────┐     │
│                    │ Parallel Validator (rayon)           │     │
│                    │                                     │     │
│                    │  Thread 1: Validate batch A         │     │
│                    │  Thread 2: Validate batch B         │     │
│                    │  Thread 3: Validate batch C         │     │
│                    └───────────────┬─────────────────────┘     │
│                                    │                             │
│                                    ▼                             │
│                    ┌─────────────────────────────────────┐     │
│                    │ Block Template Assembler             │     │
│                    │ (maximize fees, minimize conflicts)  │     │
│                    └─────────────────────────────────────┘     │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Key Data Structures

```rust
/// DAG-based mempool entry
pub struct DAGE(memPoolEntry {
    tx: Transaction,
    tx_id: TxId,
    dependencies: Vec<TxId>,    // TXs this depends on
    dependents: Vec<TxId>,      // TXs that depend on this
    shard_assignment: ShardId,
    fee_rate: u64,              // Fee per weight unit
    dag_depth: u32,             // Longest path from roots
    validation_state: ValidationState,
}

/// Dependency graph
pub struct DependencyGraph {
    // Adjacency list representation
    edges: HashMap<TxId, Vec<TxId>>,
    // Reverse edges for topological sort
    reverse_edges: HashMap<TxId, Vec<TxId>>,
    // Roots (no dependencies)
    roots: BTreeSet<TxId>,
    // Ready for validation (all deps validated)
    ready_queue: VecDeque<TxId>,
}

/// Shard assignment for parallel validation
pub struct ShardAssignment {
    shard_id: ShardId,
    // Shard determined by sender address prefix
    // Ensures same-sender TXs go to same shard (nonce ordering)
    address_prefix: u8,
}
```

### Performance Targets

| Metric | Current (V1) | Target (V2) |
|--------|-------------|-------------|
| Mempool capacity | 100,000 TXs | 1,000,000 TXs |
| Validation throughput | ~12K sig/s | ~200K sig/s (parallel) |
| Block assembly time | O(n log n) | O(n/p + log p) parallel |
| Conflict detection | O(n²) | O(1) average (DAG lookup) |
| Memory overhead | ~500 MB | ~2 GB (with DAG) |

---

## Sharded State Architecture

### Design Rationale

As the UTXO set grows, a single node must store and process the entire state. This limits throughput and increases hardware requirements, threatening decentralization.

V2 introduces **state sharding** to partition the UTXO set across multiple shards, each maintained by a subset of validators.

### Shard Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                         SHARDED STATE ARCHITECTURE                          │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   ┌─────────────┐                                                           │
│   │ Beacon Chain│  (coordinates shards, manages validator assignments)      │
│   │             │                                                           │
│   │ - Validator │                                                           │
│   │   registry  │                                                           │
│   │ - Shard     │                                                           │
│   │   assignments│                                                          │
│   │ - Cross-shard│                                                          │
│   │   receipts  │                                                           │
│   └──────┬──────┘                                                           │
│          │                                                                  │
│          ├──────────────┬──────────────┬──────────────┐                    │
│          │              │              │              │                    │
│          ▼              ▼              ▼              ▼                    │
│   ┌─────────────┐┌─────────────┐┌─────────────┐┌─────────────┐          │
│   │  Shard 0    ││  Shard 1    ││  Shard 2    ││  Shard 3    │          │
│   │             ││             ││             ││             │          │
│   │ Address     ││ Address     ││ Address     ││ Address     │          │
│   │ prefix 0x00 ││ prefix 0x40 ││ prefix 0x80 ││ prefix 0xC0 │          │
│   │             ││             ││             ││             │          │
│   │ - UTXO set ││ - UTXO set ││ - UTXO set ││ - UTXO set │          │
│   │ - Nonce    ││ - Nonce    ││ - Nonce    ││ - Nonce    │          │
│   │   tracking ││   tracking ││   tracking ││   tracking │          │
│   │ - Account  ││ - Account  ││ - Account  ││ - Account  │          │
│   │   states   ││   states   ││   states   ││   states   │          │
│   └─────────────┘└─────────────┘└─────────────┘└─────────────┘          │
│                                                                             │
│   Cross-Shard Transaction Flow:                                             │
│   ┌─────────┐                              ┌─────────┐                   │
│   │ Shard 0 │── Lock UTXO ──▶ Receipt ──▶│ Shard 1 │                   │
│   │         │◀── Receipt ─── Mint UTXO ──│         │                   │
│   └─────────┘                              └─────────┘                   │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

### Shard Assignment

```rust
/// Shard ID derived from address
pub fn shard_for_address(address: &Address, num_shards: u16) -> ShardId {
    let prefix = address.as_bytes()[0];
    (prefix as u16 * num_shards) / 256
}

/// Validator assignment to shard
pub struct ValidatorAssignment {
    validator_id: ValidatorId,
    shard_id: ShardId,
    // Rotated periodically for security
    rotation_epoch: Epoch,
}
```

### Cross-Shard Transactions

| Approach | Pros | Cons | Status |
|----------|------|------|--------|
| Atomic lock-mint | Simple, provable | Higher latency | **V2.1** |
| Optimistic cross-shard | Low latency | Requires fraud proofs | **V2.2** |
| Synchronous composability | Single-shard atomicity | Complex, requires same-shard | **V2.3** |

### Beacon Chain Responsibilities

1. **Validator registry:** Track active validators, stakes, and assignments
2. **Shard coordination:** Manage shard membership and rotation
3. **Cross-shard receipts:** Finalize cross-shard transaction outcomes
4. **Randomness generation:** Secure shard assignment via VRF
5. **Checkpointing:** Periodic state snapshots per shard

---

## ZK-SNARK Integration

### Design Rationale

Privacy is essential for many financial applications. ZK-SNARKs enable:

1. **Private transactions:** Hide sender, receiver, and amount
2. **Bridge verification:** Prove lock events on source chain
3. **Identity proofs:** Prove attributes without revealing identity
4. **Compliance proofs:** Prove regulatory compliance privately

### ZK Circuit Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                     ZK-SNARK ARCHITECTURE                        │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌─────────────────────────────────────────────────────────┐   │
│  │              Circuit Registry                            │   │
│  │                                                          │   │
│  │  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐ │   │
│  │  │ Transfer     │  │ Bridge       │  │ Compliance   │ │   │
│  │  │ Circuit      │  │ Circuit      │  │ Circuit      │ │   │
│  │  │              │  │              │  │              │ │   │
│  │  │ Proves:      │  │ Proves:      │  │ Proves:      │ │   │
│  │  │ - Input      │  │ - Lock event │  │ - KYC/AML    │ │   │
│  │  │   existence  │  │   on source  │  │   status     │ │   │
│  │  │ - Balance    │  │   chain      │  │ - Accredited │ │   │
│  │  │   conservation│ │ - Amount     │  │   investor   │ │   │
│  │  │ - No double  │  │   matches    │  │ - Jurisdiction│ │   │
│  │  │   spend      │  │ - Nullifier  │  │              │ │   │
│  │  │              │  │   unused     │  │              │ │   │
│  │  └──────────────┘  └──────────────┘  └──────────────┘ │   │
│  └─────────────────────────────────────────────────────────┘   │
│                                                                  │
│  ┌─────────────────────────────────────────────────────────┐   │
│  │              Proof Generation                            │   │
│  │                                                          │   │
│  │  Client-side (wallet):                                   │   │
│  │  1. Select circuit based on transaction type            │   │
│  │  2. Provide witness (private inputs)                    │   │
│  │  3. Generate proof using proving key                    │   │
│  │  4. Submit transaction with proof + public inputs       │   │
│  │                                                          │   │
│  │  Target: <5 seconds for transfer proof                  │   │
│  └─────────────────────────────────────────────────────────┘   │
│                                                                  │
│  ┌─────────────────────────────────────────────────────────┐   │
│  │              Proof Verification                            │   │
│  │                                                          │   │
│  │  Node-side (consensus):                                  │   │
│  │  1. Verify proof against verification key               │   │
│  │  2. Check public inputs match transaction               │   │
│  │  3. Verify nullifier not in spent set                   │   │
│  │  4. Accept or reject transaction                        │   │
│  │                                                          │   │
│  │  Target: <10ms per proof (Groth16)                      │   │
│  └─────────────────────────────────────────────────────────┘   │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Circuit Specifications

| Circuit | Backend | Proof Size | Verification Time | Status |
|---------|---------|------------|-------------------|--------|
| Private Transfer | Groth16 (BN254) | 192 bytes | ~3ms | **V2.1** |
| Bridge Proof | Groth16 (BLS12-381) | 288 bytes | ~5ms | **V2.1** |
| Compliance | PLONK (Universal) | 400 bytes | ~8ms | **V2.2** |
| Identity | Halo 2 (no trusted setup) | ~1KB | ~50ms | **V2.3** |

### Trusted Setup Ceremony

For Groth16 circuits, a trusted setup ceremony is required:
1. **Phase 1 (Powers of Tau):** Universal, reusable across circuits
2. **Phase 2 (Circuit-specific):** Unique per circuit

**Ceremony Design:**
- Minimum 100 participants
- At least 1 honest participant required for security
- Transparent on-chain recording of contributions
- Ceremony completion required before V2.1 activation

---

## Cross-Chain Interoperability

### Design Rationale

Qanto must communicate with other blockchains to enable asset transfers and cross-chain applications. The V2 interoperability layer provides:

1. **Standardized messaging** via IBC-like protocol
2. **Asset bridges** with cryptographic security
3. **Light client verification** of remote chains
4. **Cross-chain contract calls**

### Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                    CROSS-CHAIN INTEROPERABILITY                              │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   Qanto Chain                    Target Chain (Ethereum/BSC/etc)            │
│   ┌──────────────┐              ┌──────────────────────────┐               │
│   │              │              │                          │               │
│   │  IBC Module  │              │  Bridge Smart Contract   │               │
│   │              │              │  ┌────────────────────┐  │               │
│   │  ┌────────┐  │              │  │ Lock()             │  │               │
│   │  │ Light  │  │◀─ Headers ─▶│  │ Release()          │  │               │
│   │  │ Client │  │              │  │ VerifyProof()      │  │               │
│   │  └────────┘  │              │  └────────────────────┘  │               │
│   │  ┌────────┐  │              │                          │               │
│   │  │Relayer │──┼── Messages ──┼──▶ IBC Module           │               │
│   │  └────────┘  │              │                          │               │
│   └──────────────┘              └──────────────────────────┘               │
│                                                                             │
│   Message Flow:                                                              │
│   1. User initiates cross-chain transfer on source chain                   │
│   2. Source chain locks assets, emits event                                │
│   3. Relayer observes event, generates ZK proof                           │
│   4. Relayer submits proof to target chain                                 │
│   5. Target chain verifies proof, mints/releases assets                   │
│   6. Reverse flow for returning assets                                     │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

### IBC Compatibility

V2 implements a subset of the Inter-Blockchain Communication Protocol (IBC) standard:

| IBC Module | Description | Status |
|------------|-------------|--------|
| `ics-002` | Client (light client verification) | **V2.1** |
| `ics-003` | Connection handshake | **V2.1** |
| `ics-004` | Channel (ordered/unordered) | **V2.1** |
| `ics-020` | Fungible token transfer | **V2.1** |
| `ics-005` | Port allocation | **V2.2** |
| `ics-023` | Vector commitment scheme | **V2.2** |

### Bridge Security Model

| Layer | Mechanism | Guarantee |
|-------|-----------|-----------|
| Cryptographic | ZK-SNARK proof of lock event | Only valid locks produce proofs |
| Economic | Relayer collateral + slashing | Malicious relayers lose stake |
| Governance | Emergency pause + asset caps | Limited exposure during incidents |
| Operational | Multi-relayer quorum | No single point of failure |

---

## Decentralized Sequencer

### Design Rationale

A single sequencer (block producer) creates centralization risk. V2 distributes sequencing across a decentralized network using:

1. **Leader rotation** via verifiable random function (VRF)
2. **Distributed ordering** via consensus on transaction sequence
3. **MEV mitigation** via encrypted mempool and fair ordering
4. **Liveness guarantees** via fallback leaders

### Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                 DECENTRALIZED SEQUENCER                          │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│   Epoch N                                                        │
│   ┌─────────────────────────────────────────────────────────┐  │
│   │ Leader Schedule (VRF-based)                              │  │
│   │                                                          │  │
│   │  Slot 1: Validator A (VRF seed from epoch randomness)   │  │
│   │  Slot 2: Validator B                                     │  │
│   │  Slot 3: Validator C                                     │  │
│   │  ...                                                     │  │
│   │  Slot N: Validator Z                                     │  │
│   │                                                          │  │
│   │  Each slot: 3 seconds                                    │  │
│   │  Each epoch: 100 slots (5 minutes)                      │  │
│   └─────────────────────────────────────────────────────────┘  │
│                                                                  │
│   MEV Mitigation:                                                │
│   ┌─────────────────────────────────────────────────────────┐  │
│   │                                                          │  │
│   │  1. Encrypted Mempool (Threshold Encryption)             │  │
│   │     - Transactions encrypted until block proposal        │  │
│   │     - Decrypted after inclusion (reveal phase)          │  │
│   │                                                          │  │
│   │  2. Fair Ordering (FIFO within shard)                    │  │
│   │     - Transactions ordered by arrival time              │  │
│   │     - No priority gas auction (first-come-first-served) │  │
│   │                                                          │  │
│   │  3. Commit-Reveal Scheme                                 │  │
│   │     - Block proposer commits to ordering                 │  │
│   │     - Ordering revealed after block finality             │  │
│   │                                                          │  │
│   └─────────────────────────────────────────────────────────┘  │
│                                                                  │
│   Fallback Mechanism:                                            │
│   ┌─────────────────────────────────────────────────────────┐  │
│   │                                                          │  │
│   │  If leader is unresponsive:                              │  │
│   │  1. Wait for slot timeout (5 seconds)                   │  │
│   │  2. Next leader in schedule proposes empty block        │  │
│   │  3. Original leader marked as offline                   │  │
│   │  4. Repeated failures trigger validator penalty          │  │
│   │                                                          │  │
│   └─────────────────────────────────────────────────────────┘  │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### VRF-Based Leader Election

```rust
/// VRF-based leader election
pub fn elect_leader(
    epoch_randomness: &[u8; 32],
    slot: u64,
    validators: &[Validator],
) -> Option<ValidatorId> {
    // Compute VRF for each validator
    let mut candidates: Vec<(ValidatorId, VRFOutput)> = validators
        .iter()
        .map(|v| {
            let output = v.vrf_sign(&[epoch_randomness, &slot.to_le_bytes()].concat());
            (v.id, output)
        })
        .collect();
    
    // Select validator with lowest VRF output as leader
    candidates.sort_by_key(|(_, output)| output.to_bytes());
    candidates.first().map(|(id, _)| *id)
}
```

---

## Light Client Protocol

### Design Rationale

Full nodes require significant resources (storage, bandwidth, computation). Light clients enable:

1. **Mobile wallets** with minimal resource usage
2. **Browser-based dApps** without full node requirements
3. **Cross-chain verification** via compact proofs
4. **Decentralized access** without trusted intermediaries

### Protocol Design

```
┌─────────────────────────────────────────────────────────────────┐
│                    LIGHT CLIENT PROTOCOL                         │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│   Full Node                                         Light Client │
│   ┌──────────┐                                     ┌──────────┐ │
│   │          │── Block Headers + Signatures ──────▶│          │ │
│   │ Full     │                                     │ Compact  │ │
│   │ State    │◀── Header Sync Request ─────────────│ State    │ │
│   │          │                                     │          │ │
│   │          │── Merkle Proofs ──────────────────▶│          │ │
│   │          │                                     │ Verify:  │ │
│   │          │◀── Proof Request ───────────────────│ - Header │ │
│   └──────────┘                                     │   chain  │ │
│                                                    │ - BFT    │ │
│                                                    │   sigs   │ │
│                                                    │ - Merkle │ │
│                                                    │   proofs │ │
│                                                    └──────────┘ │
│                                                                  │
│   Security Model:                                                │
│   - Verify BFT finality signatures (2/3+1 stake)               │
│   - Verify block header chain continuity                        │
│   - Verify Merkle proofs for transaction inclusion              │
│   - Sync only headers (~100 bytes each) not full blocks        │
│   - Trust assumption: ≥1 honest full node for data             │
│                                                                  │
│   Resource Requirements:                                         │
│   - Storage: ~10 MB per year of headers                        │
│   - Bandwidth: ~100 KB/s initial sync, ~1 KB/s steady state   │
│   - CPU: Negligible (signature verification only)              │
│   - Memory: ~50 MB                                              │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Sync Protocols

| Sync Type | Data Required | Use Case | Bandwidth |
|-----------|--------------|----------|-----------|
| Header sync | Block headers only | Light client startup | ~10 MB |
| Full header sync | All headers + signatures | High assurance | ~100 MB |
| State sync | Recent state snapshot | Fast full node startup | ~1 GB |
| Warp sync | Snapshot + recent blocks | Ultra-fast sync | ~500 MB |
| Light sync | Headers + requested proofs | Minimal client | ~1 MB |

### Light Client API

```rust
/// Light client state
pub struct LightClientState {
    latest_header: BlockHeader,
    finalized_header: BlockHeader,
    current_validator_set: ValidatorSet,
    next_validator_set: Option<ValidatorSet>,
    synced_height: u64,
}

/// Verify block header
pub fn verify_header(
    state: &LightClientState,
    header: &BlockHeader,
    signatures: &FinalitySignatures,
) -> Result<(), LightClientError> {
    // Verify height continuity
    if header.height != state.latest_header.height + 1 {
        return Err(HeightMismatch);
    }
    
    // Verify parent hash
    if header.parent_hash != state.latest_header.hash() {
        return Err(ParentMismatch);
    }
    
    // Verify BFT signatures (2/3+1 stake)
    verify_bft_signatures(&state.current_validator_set, signatures)?;
    
    Ok(())
}
```

---

## Migration from V1

### Upgrade Path

```
┌─────────────────────────────────────────────────────────────────┐
│                    V1 → V2 MIGRATION PATH                       │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Phase 1: V2 Genesis Activation (QCP-017)                        │
│  - New genesis with corrected emission                          │
│  - V2 transaction format active                                 │
│  - PQ identity binding enforced                                 │
│                                                                  │
│  Phase 2: BFT Finality (QCP-019)                                 │
│  - Deterministic finality (6-9 seconds)                         │
│  - Validator set bootstrap                                      │
│  - Slashing conditions active                                   │
│                                                                  │
│  Phase 3: DAG Mempool + ZK (V2.1)                                │
│  - Parallel transaction validation                              │
│  - Private transaction support                                  │
│  - Bridge ZK verification                                       │
│                                                                  │
│  Phase 4: Sharding (V2.2)                                        │
│  - State partitioned across shards                              │
│  - Cross-shard transactions                                     │
│  - Beacon chain coordination                                    │
│                                                                  │
│  Phase 5: Decentralized Sequencer (V2.3)                         │
│  - VRF-based leader rotation                                    │
│  - MEV mitigation (encrypted mempool)                           │
│  - Light client network                                         │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Backward Compatibility

| Component | V1 Support | V2 Support | Migration |
|-----------|-----------|-----------|-----------|
| Transaction format | V1 legacy | V2 canonical | V1 deprecated after V2 genesis |
| Signature scheme | Ed25519 | ML-DSA-65 | Hybrid supported during transition |
| Block structure | Multi-parent | Single-parent + state_parent | V2 activates at genesis |
| RPC API | JSON-RPC | JSON-RPC + gRPC | Backward compatible |
| Wallet format | V1 keystore | V2 keystore | Migration tooling provided |

---

*This document is a living reference. Update as V2 design decisions are finalized and implementation begins.*
