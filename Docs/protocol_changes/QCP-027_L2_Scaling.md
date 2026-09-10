# QCP-027: Layer 2 Scaling Architecture

**Status:** DRAFT — For Governance Review
**Created:** 2026-09-10
**Author:** Protocol Engineering
**Severity:** High (throughput, user experience)
**Category:** Scalability / Layer 2

---

## 1. Abstract

This proposal defines the **Layer 2 Scaling Architecture** for Qanto, combining optimistic rollups, ZK-rollups, state channels, and Validium to achieve 100,000+ TPS while maintaining the security guarantees of the Qanto Layer-0 base chain. The architecture is designed as a modular, interoperable system where users can choose the scaling solution that best fits their use case.

---

## 2. Motivation

### 2.1 Scalability Trilemma

The Qanto base layer (Layer-0) prioritizes security and decentralization, sacrificing throughput. Current network capabilities:

| Metric | Layer-0 Current | Target L2 | Improvement |
|--------|-----------------|-----------|-------------|
| **TPS** | ~1,000 | 100,000+ | **100x** |
| **Finality** | 6-9 seconds | < 1 second (soft) | **6-9x** |
| **Transaction Cost** | 0.0001 QANTO | 0.000001 QANTO | **100x** |
| **Data Availability** | On-chain | On/off-chain (modular) | Flexible |
| **Privacy** | Transparent | Optional (ZK) | Enhanced |

### 2.2 Design Goals

| Goal | Description | Metric |
|------|-------------|--------|
| **Throughput** | Support mass adoption use cases | 100,000+ TPS aggregate |
| **Security** | Inherit L0 security guarantees | < 10s challenge period |
| **Cost** | Make microtransactions viable | 99% cost reduction |
| **Composability** | Seamless L2-to-L2 interactions | Atomic cross-rollup |
| **Privacy** | Optional transaction privacy | ZK-based shielding |
| **Modularity** | Support multiple L2 solutions | 4 distinct architectures |

---

## 3. Architecture Overview

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                       Qanto Layer 2 Architecture                             │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│  Layer 0: Qanto Base Chain                                                   │
│  ┌─────────────────────────────────────────────────────────────────────────┐ │
│  │  - Consensus (Qanhash PoW + DPoS finality)                             │ │
│  │  - Data Availability (DA) layer                                         │ │
│  │  - L2 Bridge Contracts (canonical messaging)                            │ │
│  │  - Settlement (L2 state root verification)                              │ │
│  └─────────────────────────────────────────────────────────────────────────┘ │
│                                       │                                      │
│                          ┌────────────┼────────────┐                         │
│                          │            │            │                          │
│                 ┌────────▼───┐  ┌────▼─────┐  ┌───▼────────┐               │
│                 │ Optimistic │  │ ZK-Rollup│  │  State     │               │
│                 │ Rollup     │  │ (zkQanto)│  │  Channels  │               │
│                 │ (ORU)      │  │          │  │  (QSC)     │               │
│                 └────────┬───┘  └────┬─────┘  └───┬────────┘               │
│                          │           │            │                          │
│                          └────────────┼────────────┘                         │
│                                       │                                      │
│                              ┌────────▼────────┐                            │
│                              │   Validium       │                            │
│                              │   (Off-chain DA) │                            │
│                              └─────────────────┘                            │
│                                                                              │
│  Cross-Rollup Communication:                                                 │
│  ┌─────────────────────────────────────────────────────────────────────────┐ │
│  │  L2 Message Bus                                                         │ │
│  │  ┌─────┐    ┌─────────┐    ┌─────┐    ┌─────────┐    ┌─────┐          │ │
│  │  │ ORU │◄──►│ ZK-Roll │◄──►│ QSC │◄──►│Validium │◄──►│ ORU │          │ │
│  │  │  A  │    │    B    │    │  C  │    │    D    │    │  E  │          │ │
│  │  └─────┘    └─────────┘    └─────┘    └─────────┘    └─────┘          │ │
│  └─────────────────────────────────────────────────────────────────────────┘ │
│                                                                              │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. Optimistic Rollup Design

### 4.1 Overview

Optimistic rollups (ORU) execute transactions off-chain and post compressed transaction data to L0. They assume transactions are valid by default (optimistic) and rely on a challenge period during which fraud proofs can be submitted.

### 4.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                  Optimistic Rollup Architecture                  │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Sequencer Layer:                                                │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────┐              │    │
│  │  │  User    │  │  User    │  │  User    │              │    │
│  │  │  Tx 1    │  │  Tx 2    │  │  Tx N    │              │    │
│  │  └────┬─────┘  └────┬─────┘  └────┬─────┘              │    │
│  │       └──────────────┼──────────────┘                    │    │
│  │                      ▼                                   │    │
│  │  ┌──────────────────────────────────────────────────┐   │    │
│  │  │            Sequencer (Block Builder)             │   │    │
│  │  │  - Order transactions                           │   │    │
│  │  │  - Execute EVM/QEVM transactions                │   │    │
│  │  │  - Generate state root                          │   │    │
│  │  │  - Batch transactions for L1 submission        │   │    │
│  │  └──────────────────────┬───────────────────────────┘   │    │
│  └─────────────────────────┼───────────────────────────────┘    │
│                            │                                     │
│  Compression Layer:        ▼                                     │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  Batch Compressor                                       │    │
│  │  - Compress calldata (~90% reduction)                   │    │
│  │  - Merkle-ize state diffs                              │    │
│  │  - Generate L1 submission payload                      │    │
│  └──────────────────────┬──────────────────────────────────┘    │
│                         │                                        │
│  L1 Settlement:         ▼                                        │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  ORU Bridge Contract (on Qanto L0)                      │    │
│  │  - Store compressed batches                            │    │
│  │  - Track state roots                                   │    │
│  │  - Manage challenge period                             │    │
│  │  - Process fraud proofs                                 │    │
│  │  - Finalize valid state roots                          │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  Fraud Proof Layer:                                              │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  Verifier Network                                       │    │
│  │  - Monitor submitted batches                            │    │
│  │  - Re-execute suspicious transactions                   │    │
│  │  - Submit fraud proofs during challenge period          │    │
│  │  - Earn bounty for successful challenges                │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 4.3 Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Block Time** | 2 seconds | L2 block production interval |
| **Batch Size** | 500-2000 transactions | Per L1 submission |
| **Challenge Period** | 7 days | Window for fraud proofs |
| **Compression Ratio** | ~90% | Calldata reduction |
| **Sequencer Set** | 7-21 nodes | Rotating, stake-weighted |
| **Finality (soft)** | ~2 seconds | Sequencer confirmation |
| **Finality (hard)** | ~7 days | After challenge period |

### 4.4 Fraud Proof Protocol

```
Challenge Flow:
┌─────────┐         ┌─────────────┐         ┌──────────────┐
│ Batch   │────────▶│  Challenge   │────────▶│  Fraud Proof │
│ Posted  │         │  Period (7d) │         │  Submitted   │
└─────────┘         └─────────────┘         └──────┬───────┘
                           │                       │
                           │ No challenge          │ Valid proof
                           ▼                       ▼
                    ┌──────────────┐        ┌──────────────┐
                    │  Finalized   │        │  Batch       │
                    │  (valid)     │        │  Reverted    │
                    └──────────────┘        └──────────────┘

Interactive Fraud Proof:
1. Challenger identifies invalid state transition
2. Binary search narrows dispute to single opcode
3. Single-step proof submitted to L1 contract
4. Contract verifies opcode execution
5. If invalid: batch reverted, sequencer slashed
6. If valid: challenger loses bond
```

### 4.5 Performance

| Metric | Value | Notes |
|--------|-------|-------|
| **Throughput** | 10,000 TPS | Single sequencer |
| **With multiple ORUs** | 50,000 TPS | 5 parallel rollups |
| **Cost per tx** | ~0.00001 QANTO | 99% cheaper than L0 |
| **Time to soft finality** | ~2 seconds | Sequencer confirmation |
| **Time to hard finality** | ~7 days | After challenge period |
| **Capital efficiency** | 7-day withdrawal | Fast bridge with liquidity providers |

---

## 5. ZK-Rollup Integration

### 5.1 Overview

ZK-rollups use zero-knowledge proofs to cryptographically verify the correctness of off-chain transactions. Unlike optimistic rollups, they provide immediate finality without a challenge period.

### 5.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    ZK-Rollup Architecture                         │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Prover Layer:                                                   │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────┐              │    │
│  │  │  User    │  │  User    │  │  User    │              │    │
│  │  │  Tx 1    │  │  Tx 2    │  │  Tx N    │              │    │
│  │  └────┬─────┘  └────┬─────┘  └────┬─────┘              │    │
│  │       └──────────────┼──────────────┘                    │    │
│  │                      ▼                                   │    │
│  │  ┌──────────────────────────────────────────────────┐   │    │
│  │  │            Aggregator (Prover)                   │   │    │
│  │  │  - Execute transactions                         │   │    │
│  │  │  - Generate witness data                        │   │    │
│  │  │  - Create ZK proof (PLONK/STARK)               │   │    │
│  │  │  - Compress to constant-size proof              │   │    │
│  │  └──────────────────────┬───────────────────────────┘   │    │
│  └─────────────────────────┼───────────────────────────────┘    │
│                            │                                     │
│  Proof Generation:         ▼                                     │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  ZK Proof Engine                                        │    │
│  │  ┌─────────────┐  ┌─────────────┐  ┌─────────────┐     │    │
│  │  │  PLONK      │  │  STARK      │  │  Halo2      │     │    │
│  │  │  (Fast)     │  │  (Scalable) │  │  (Recursive)│     │    │
│  │  └─────────────┘  └─────────────┘  └─────────────┘     │    │
│  │                                                         │    │
│  │  Features:                                              │    │
│  │  - Universal SRS (Structured Reference String)          │    │
│  │  - Recursive proof composition                          │    │
│  │  - Hardware acceleration (GPU/FPGA)                     │    │
│  │  - Post-quantum secure (STARK)                          │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  L1 Verification:                                                │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  ZK Verifier Contract (on Qanto L0)                     │    │
│  │  - Verify ZK proof (~200k gas)                         │    │
│  │  - Accept proof = accept entire batch                  │    │
│  │  - No challenge period needed                          │    │
│  │  - Immediate finality                                  │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 5.3 ZK Proof System Comparison

| System | Proof Size | Verification Time | Trust Setup | Post-Quantum | Use Case |
|--------|-----------|-------------------|-------------|--------------|----------|
| **PLONK** | ~400 bytes | ~3ms | Universal | No | General purpose |
| **STARK** | ~50 KB | ~10ms | Transparent | Yes | High security |
| **Halo2** | ~500 bytes | ~5ms | None | No | Recursive proofs |
| **Groth16** | ~200 bytes | ~1.5ms | Circuit-specific | No | Single-use circuits |

**Recommendation:** Use **STARK** for maximum security (post-quantum) and **PLONK** for general-purpose operations with smaller proofs.

### 5.4 Privacy Features

ZK-rollups natively support privacy-preserving transactions:

```
Shielded Transaction Flow:
┌──────────┐                              ┌──────────┐
│  Sender  │                              │ Receiver │
└────┬─────┘                              └────▲─────┘
     │                                         │
     │  1. Create shielded note               │
     │  2. Generate ZK proof of validity     │
     │  3. Submit to ZK-rollup               │
     │                                         │
     ▼                                         │
┌─────────────────────────────────────────────┐
│           ZK-Rollup Contract                 │
│  - Verify ZK proof                          │
│  - Update encrypted state                   │
│  - Emit encrypted event                     │
│  - Receiver scans with viewing key          │
└─────────────────────────────────────────────┘
```

### 5.5 Performance

| Metric | Value | Notes |
|--------|-------|-------|
| **Throughput** | 5,000 TPS | Single prover |
| **With multiple ZK-rollups** | 25,000 TPS | 5 parallel rollups |
| **Cost per tx** | ~0.000005 QANTO | 99.5% cheaper than L0 |
| **Proof generation** | ~30 seconds | Per batch (GPU) |
| **Verification** | ~10ms | On L1 |
| **Time to finality** | ~30 seconds | After proof generated |
| **Capital efficiency** | Instant withdrawal | No challenge period |

---

## 6. State Channels

### 6.1 Overview

State channels enable instant, fee-free transactions between participants, with only the final state settled on L0. Ideal for micropayments, gaming, and high-frequency trading.

### 6.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
<longcat_arg_value>

│                    State Channel Architecture                     │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Opening a Channel:                                              │
│  ┌──────────┐                        ┌──────────┐                │
│  │  Alice   │                        │   Bob    │                │
│  │  100     │ ────── Open ──────▶   │   50     │                │
│  │  QANTO   │      Channel          │   QANTO  │                │
│  └────┬─────┘                        └────┬─────┘                │
│       │                                   │                      │
│       └──────────┬────────────────────────┘                      │
│                  │                                                │
│          ┌───────▼───────┐                                       │
│          │  L0 Contract  │                                       │
│          │  - Lock 150   │                                       │
│          │  - Channel ID │                                       │
│          │  - Signers    │                                       │
│          └───────────────┘                                       │
│                                                                  │
│  Off-Chain Transactions (Unlimited, Instant):                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │  Alice → Bob: 10 QANTO    (Alice: 90, Bob: 60)           │  │
│  │  Bob → Alice: 5 QANTO     (Alice: 95, Bob: 55)           │  │
│  │  Alice → Bob: 20 QANTO    (Alice: 75, Bob: 75)           │  │
│  │  ...                                                       │  │
│  │  Final: Alice → Bob: 30    (Alice: 65, Bob: 85)          │  │
│  └───────────────────────────────────────────────────────────┘  │
│                                                                  │
│  Closing the Channel:                                            │
│  ┌──────────┐                        ┌──────────┐                │
│  │  Alice   │                        │   Bob    │                │
│  │  signs   │ ────── Close ──────▶   │  signs   │                │
│  └────┬─────┘                        └────┬─────┘                │
│       └──────────┬────────────────────────┘                      │
│                  │                                                │
│          ┌───────▼───────┐                                       │
│          │  L0 Contract  │                                       │
│          │  - Verify sigs│                                       │
│          │  - Distribute │                                       │
│          │  - Unlock     │                                       │
│          └───────────────┘                                       │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 6.3 Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Channel Capacity** | Unlimited | Limited only by locked funds |
| **Transaction Fee** | 0 QANTO | Off-chain transactions are free |
| **Finality** | Instant | Both parties confirmed |
| **Settlement Time** | ~6s (1 block) | L0 settlement on close |
| **Dispute Window** | 24 hours | Challenge period for uncooperative close |
| **Min Participants** | 2 | Standard payment channel |
| **Max Participants** | Unlimited | Multi-hop routing |

### 6.4 Multi-Hop Routing

State channels support routing through intermediate nodes:

```
Alice → Node1 → Node2 → Bob
   10     10      10     10

Hash Time-Locked Contracts (HTLCs):
1. Alice creates hashlock H with Bob
2. Each hop creates conditional payment
3. Bob reveals preimage to claim from Node2
4. Node2 reveals preimage to claim from Node1
5. Node1 reveals preimage to claim from Alice
6. All settlements complete atomically
```

### 6.5 Use Cases

| Use Case | Throughput | Latency | Cost |
|----------|-----------|---------|------|
| **Micropayments** | Unlimited | Instant | Free |
| **Gaming** | 100,000+ TPS | < 1ms | Free |
| **IoT Data** | Unlimited | Instant | Free |
| **Streaming Payments** | Per-second | Instant | Free |
| **DEX Trading** | High-frequency | < 1ms | Free |

---

## 7. Validium Architecture

### 7.1 Overview

Validium combines ZK-rollup technology with off-chain data availability. It achieves the highest throughput by keeping data off-chain while maintaining cryptographic security through zero-knowledge proofs.

### 7.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                      Validium Architecture                        │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Data Availability: OFF-CHAIN                                    │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  Data Availability Committee (DAC)                      │    │
│  │  ┌──────┐ ┌──────┐ ┌──────┐ ┌──────┐ ┌──────┐        │    │
│  │  │ DAC1 │ │ DAC2 │ │ DAC3 │ │ DAC4 │ │ DAC5 │        │    │
│  │  └──────┘ └──────┘ └──────┘ └──────┘ └──────┘        │    │
│  │                                                         │    │
│  │  - Store transaction data off-chain                     │    │
│  │  - Provide DA proofs                                    │    │
│  │  - 3/5 threshold for availability                       │    │
│  │  - Stake slashed for unavailability                     │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  Proof Layer: ON-CHAIN                                           │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  Validium Verifier (L0 Contract)                        │    │
│  │  - Accepts STARK/PLONK proofs                          │    │
│  │  - Verifies state transitions                          │    │
│  │  - Does NOT store transaction data                     │    │
│  │  - Only stores state roots                             │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  Data Availability Modes:                                        │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │                                                         │    │
│  │  Mode 1: DAC (Data Availability Committee)             │    │
│  │  - 5/7 committee stores data                           │    │
│  │  - Higher throughput, some trust assumption            │    │
│  │                                                         │    │
│  │  Mode 2: EigenDA / Celestia                            │    │
│  │  - External DA layer                                   │    │
│  │  - No committee trust needed                           │    │
│  │                                                         │    │
│  │  Mode 3: On-chain DA (fallback)                        │    │
│  │  - Same as ZK-rollup                                   │    │
│  │  - Lower throughput, maximum security                  │    │
│  │                                                         │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 7.3 Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Throughput** | 50,000+ TPS | Highest of all L2 options |
| **Cost per tx** | ~0.0000001 QANTO | Lowest cost |
| **Finality** | ~30 seconds | Proof generation time |
| **Data Availability** | Off-chain (DAC) | DAC or external DA |
| **DAC Threshold** | 3/5 | Data availability quorum |
| **DAC Size** | 5-11 nodes | Smaller than validator set |
| **Exit Window** | 15 minutes | Fast withdrawal to L0 |

### 7.4 Comparison: Rollup vs Validium

| Property | ZK-Rollup | Validium |
|----------|-----------|----------|
| **Data Location** | On-chain | Off-chain |
| **Throughput** | 5,000 TPS | 50,000+ TPS |
| **Cost** | ~0.000005 QANTO | ~0.0000001 QANTO |
| **Security** | Highest (on-chain DA) | High (cryptographic + DAC) |
| **Trust Assumption** | None | DAC honesty (3/5) |
| **Use Case** | High-value DeFi | Gaming, NFTs, high-frequency |

---

## 8. Cross-Rollup Communication

### 8.1 Overview

The L2 Message Bus enables atomic cross-rollup transactions, allowing assets and data to move seamlessly between different L2 solutions.

### 8.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    L2 Message Bus                                │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Layer 0 Message Bus Contract:                                   │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  - Message queue (priority ordered)                     │    │
│  │  - Merkle roots for each L2                            │    │
│  │  - Verification of cross-L2 proofs                     │    │
│  │  - Timeout and refund mechanism                        │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  Message Flow:                                                   │
│  ┌─────┐                              ┌─────┐                   │
│  │ L2A │ ── 1. Lock assets ────────── │ L0  │                   │
│  │     │                              │ Bus │                   │
│  │     │ ◀── 2. Emit event ────────── │     │                   │
│  └─────┘                              └──┬──┘                   │
│                                           │                       │
│                                    3. Relay message             │
│                                           │                       │
│                                       ┌───▼───┐                  │
│                                       │  L2B  │                  │
│                                       │       │                  │
│                                       │ 4. Mint/                │
│                                       │    Release               │
│                                       └───────┘                  │
│                                                                  │
│  Latency: 1-5 minutes (depending on source L2 finality)         │
│  Atomicity: Guaranteed by L0 contract (all-or-nothing)          │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 8.3 Standard Cross-L2 Interface

```rust
struct L2Message {
    source_l2: L2Id,
    destination_l2: L2Id,
    sender: Address,
    recipient: Address,
    payload: Vec<u8>,
    nonce: u64,
    deadline: u64,
    fee: u128,
}

trait L2Bridge {
    fn send_message(msg: L2Message) -> Result<Hash, Error>;
    fn receive_message(proof: L2Proof) -> Result<(), Error>;
    fn cancel_message(nonce: u64) -> Result<(), Error>;
}
```

---

## 9. Implementation Roadmap

| Phase | Component | Duration | Target |
|-------|-----------|----------|--------|
| **Phase 1** | Optimistic Rollup (ORU) | 12 weeks | T+12 weeks |
| **Phase 2** | ZK-Rollup (zkQanto) | 16 weeks | T+16 weeks |
| **Phase 3** | State Channels (QSC) | 8 weeks | T+20 weeks |
| **Phase 4** | Validium | 12 weeks | T+24 weeks |
| **Phase 5** | L2 Message Bus | 8 weeks | T+28 weeks |
| **Phase 6** | Security Audit | 8 weeks | T+36 weeks |
| **Phase 7** | Governance Vote | 4 weeks | T+40 weeks |

### 9.1 Phase 1: Optimistic Rollup

| Task | Duration | Dependencies |
|------|----------|--------------|
| Sequencer implementation | 4 weeks | None |
| Batch compressor | 2 weeks | Sequencer |
| Fraud proof contract | 4 weeks | None |
| L1 bridge contract | 3 weeks | None |
| Testing & optimization | 3 weeks | All components |

### 9.2 Phase 2: ZK-Rollup

| Task | Duration | Dependencies |
|------|----------|--------------|
| PLONK prover integration | 6 weeks | None |
| STARK prover integration | 6 weeks | None |
| Verifier contract (L1) | 4 weeks | Provers |
| Proof aggregation | 4 weeks | None |
| Hardware acceleration | 4 weeks | None |

### 9.3 Phase 3: State Channels

| Task | Duration | Dependencies |
|------|----------|--------------|
| Channel open/close contracts | 3 weeks | None |
| Off-chain state manager | 2 weeks | None |
| HTLC routing | 3 weeks | Channel contracts |
| Channel factory | 2 weeks | All above |

### 9.4 Phase 4: Validium

| Task | Duration | Dependencies |
|------|----------|--------------|
| DAC implementation | 4 weeks | None |
| Data availability proofs | 4 weeks | DAC |
| Validium bridge contract | 3 weeks | None |
| DAC staking/slashing | 3 weeks | None |

### 9.5 Phase 5: L2 Message Bus

| Task | Duration | Dependencies |
|------|----------|--------------|
| Message queue contract | 3 weeks | None |
| Cross-L2 relay network | 3 weeks | All L2s |
| Timeout/refund mechanism | 2 weeks | None |

---

## 10. Security Considerations

| Risk | Probability | Impact | Mitigation |
|------|-------------|--------|------------|
| Sequencer centralization | Medium | High | Decentralized sequencer set, forced inclusion |
| ZK proof bug | Low | Critical | Multiple prover implementations, formal verification |
| DAC data withholding | Low | High | External DA fallback, forced exit |
| Cross-L2 bridge exploit | Low | Critical | Formal verification, timelock, rate limiting |
| Fraud proof griefing | Medium | Medium | Bond requirements, batch compression |
| Smart contract bug | Low | Critical | Multiple audits, formal verification, bug bounty |

### 10.1 Emergency Procedures

| Scenario | Response | Recovery |
|----------|----------|----------|
| Sequencer halt | Force inclusion via L1 | Users submit directly to L1 |
| Invalid batch | Fraud proof + revert | State rolled back to valid root |
| DAC unavailability | Exit to L1 | Users can force-exit with on-chain data |
| Cross-L2 bridge exploit | Pause bridge + revert | Governance intervention |
| ZK prover bug | Pause ZK-rollup | Fallback to ORU mode |

---

## 11. Economic Model

### 11.1 Fee Distribution

| Fee Type | L2 Sequencer/Prover | L0 Validators | L2 Treasury |
|----------|---------------------|---------------|-------------|
| ORU Transaction | 60% | 30% | 10% |
| ZK-Rollup Transaction | 50% | 40% | 10% |
| State Channel (open/close) | 0% | 90% | 10% |
| Validium Transaction | 40% | 50% | 10% |

### 11.2 L2 Sequencer Economics

| Parameter | Value | Description |
|-----------|-------|-------------|
| Minimum Stake | 100,000 QANTO | Sequencer entry requirement |
| Reward Share | 60% of L2 tx fees | Sequencer compensation |
| Slashing | 100% for invalid batch | Economic deterrent |
| Rotation | Every 1,000 L0 blocks | Decentralized sequencer set |

---

## 12. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Scalability Team | — | Pending |
| Security Team | — | Pending |
| Economics Team | — | Pending |
| Governance | — | Pending |

---

*Related: [QCP-022 EVM Compatibility](../protocol_changes/QCP-022_EVM_Compatibility.md) | [QCP-024 Mainnet Readiness](../protocol_changes/QCP-024_Mainnet_Readiness.md) | [QCP-026 Staking V2](QCP-026_Staking_V2.md) | [QCP-019 BFT Finality](../protocol_changes/QCP-019_BFT_Finality_Activation.md)*
