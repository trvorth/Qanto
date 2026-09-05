# State Sustainability Model

**Version**: 1.0
**Date**: 2026-09-05
**Status**: Draft — Guidance for Node Operators and Protocol Designers

---

## 1. Overview

Qanto's state (UTXO set, contract storage, account balances) grows with every
transaction. Without intervention, state growth would eventually make full-node
operation prohibitively expensive, undermining decentralization. This document
defines the state growth model, the pruning architecture, and the economic mechanisms
that keep state bounded over a 5-year horizon.

The protocol targets **10.2M TPS** peak throughput. At that rate, naive state
accumulation would exceed **petabytes per year**. The sustainability framework
combines **pruning**, **state rent**, **archival nodes**, and **light clients** to
ensure the network remains viable at every scale.

---

## 2. State Growth Model

### 2.1 Per-Transaction State Cost

Each transaction in Qanto creates or modifies state. The average state delta per
transaction depends on the transaction type:

| Transaction Type | State Delta (bytes) | Notes |
|-----------------|---------------------|-------|
| Simple transfer (1-in, 2-out) | ~400 | UTXO creation + destruction |
| Multi-sig transfer (2-of-3) | ~800 | Additional signature data |
| Contract deployment (10 KB) | ~12,000 | Bytecode + storage slots |
| Contract call (state-modifying) | ~2,000 | Storage slot updates |
| Cross-chain transfer | ~1,500 | Bridge proof metadata |
| Privacy (ZK) transfer | ~3,500 | ZK proof + nullifier |

**Weighted average at mixed load**: ~1,200 bytes/tx (conservative estimate).

### 2.2 Growth Projections by TPS

State growth rate = TPS × state delta × 86,400 seconds/day.

| TPS | Bytes/Tx | Growth Rate | Daily Growth | Annual Growth |
|-----|----------|-------------|--------------|---------------|
| 10 | 1,200 | 12 KB/s | 1.0 GB | 365 GB |
| 100 | 1,200 | 120 KB/s | 10 GB | 3.65 TB |
| 1,000 | 1,200 | 1.2 MB/s | 100 GB | 36.5 TB |
| 10,000 | 1,200 | 12 MB/s | 1.0 TB | 365 TB |
| 100,000 | 1,200 | 120 MB/s | 10 TB | 3.65 PB |
| 1,000,000 | 1,200 | 1.2 GB/s | 100 TB | 36.5 PB |

### 2.3 UTXO Set Size

The UTXO set is the subset of state that must be held in memory for fast validation.
It grows with the number of unspent outputs and shrinks when outputs are consumed.

**Steady-state UTXO set size** (assuming average UTXO lifetime of 30 days):

| TPS | Avg UTXOs | UTXO Set Size |
|-----|-----------|---------------|
| 10 | 2.6M | ~1 GB |
| 100 | 26M | ~10 GB |
| 1,000 | 260M | ~100 GB |
| 10,000 | 2.6B | ~1.0 TB |
| 100,000 | 26B | ~10 TB |

At 10K+ TPS, the UTXO set exceeds the RAM of commodity hardware. This is the primary
motivation for state rent and pruning.

---

## 3. Pruning Architecture

### 3.1 Pruning Layers

Qanto implements a three-tier pruning system:

```
┌─────────────────────────────────────────────────────────────┐
│  TIER 1: Hot State (RAM + NVMe)                             │
│  - UTXO set for current epoch                               │
│  - Recent blocks (last 10,000)                              │
│  - Contract storage for active contracts                    │
│  Target: < 1 TB at 10K TPS                                  │
├─────────────────────────────────────────────────────────────┤
│  TIER 2: Warm State (NVMe + HDD)                            │
│  - Pruned state with Merkle proofs                          │
│  - Historical blocks (last 1M)                              │
│  - Archived contract storage                                │
│  Target: < 10 TB at 10K TPS                                 │
├─────────────────────────────────────────────────────────────┤
│  TIER 3: Cold State (HDD / Object Storage)                  │
│  - Full historical state                                    │
│  - Genesis to current tip                                   │
│  - Archived by archival nodes only                          │
│  Target: Unbounded (archival nodes only)                    │
└─────────────────────────────────────────────────────────────┘
```

### 3.2 Pruning Policy

**State slots are pruned when:**

1. The storage bond is exhausted (rent reaches zero) — see QCP-014/QCP-016.
2. The slot has been inactive for > 100 epochs (~100 weeks) AND the owner has not
   renewed the bond.
3. The slot is a dust UTXO (< 1,000 base units) older than 10,000 blocks.

**Pruning process:**

1. Slot is marked `PRUNING_CANDIDATE` in the state trie.
2. A 100-epoch grace period begins (owner can renew bond to prevent pruning).
3. After grace period, slot data is removed from hot/warm state.
4. A Merkle proof of the pruned slot is retained in the block header's
   `pruned_state_root` for historical verification.
5. Remaining bond (if any) is returned to the slot owner.

### 3.3 Pruning Implementation

The pruning service (`production_state_pruning.rs`) runs as a background task:

```rust
pub struct PruningConfig {
    /// Interval between pruning passes
    pub pruning_interval: Duration,  // Default: 100 seconds
    /// Maximum slots to prune per pass
    pub max_slots_per_pass: u64,     // Default: 10,000
    /// Grace period before pruning (epochs)
    pub grace_period_epochs: u64,    // Default: 100
}
```

---

## 4. State Snapshots

### 4.1 Snapshot Types

| Type | Frequency | Size (at 1K TPS) | Use Case |
|------|-----------|-------------------|----------|
| Incremental | Every 1,000 blocks | ~10 MB | Fast sync for new nodes |
| Full | Every 10,000 blocks | ~100 GB | Bootstrap archival nodes |
| Emergency | On demand | Variable | Disaster recovery |

### 4.2 Snapshot Distribution

- Snapshots are generated by high-performance validators and archival nodes.
- Distributed via BitTorrent-like protocol over libp2p (Kademlia DHT).
- Snapshots are signed by the generating validator and verified against the
  `state_root` in the corresponding block header.
- Light clients download only incremental snapshots.

### 4.3 Snapshot Verification

```rust
pub fn verify_snapshot(
    snapshot: &StateSnapshot,
    expected_root: &Hash,
    validator_sig: &Signature,
) -> Result<(), SnapshotError> {
    // 1. Verify validator signature
    verify(validator_sig, snapshot.hash(), snapshot.validator_pubkey())?;
    // 2. Verify state root matches block header
    snapshot.state_root().verify_against(expected_root)?;
    // 3. Verify Merkle proofs for all included state slots
    snapshot.verify_proofs()?;
    Ok(())
}
```

---

## 5. Archival Nodes

### 5.1 Role

Archival nodes retain the full state history from genesis to current tip. They serve
as:

- **Historical query endpoints** for explorers and analytics.
- **Snapshot sources** for new nodes joining the network.
- **Audit trails** for governance and compliance.

### 5.2 Incentive Model

Archival nodes incur significant storage costs. They are compensated via:

1. **State rent recovery**: When state is pruned, a fraction of the remaining bond
   (10%) is routed to archival nodes that retain the pruned data.
2. **Treasury grants**: QCP-015 allocates a portion of treasury disbursements to
   archival node operators.
3. **Query fees**: Archival nodes can charge micro-fees for historical queries
   (off-chain, via payment channels).

### 5.3 Storage Projections

At 1M TPS with 1,200 bytes/tx average:

| Year | Cumulative Storage | Hot State | Warm State | Cold State |
|------|-------------------|-----------|------------|------------|
| 1 | 36.5 PB | 1 TB | 10 TB | 36.5 PB |
| 2 | 73 PB | 1 TB | 10 TB | 73 PB |
| 3 | 109.5 PB | 1 TB | 10 TB | 109.5 PB |
| 4 | 146 PB | 1 TB | 10 TB | 146 PB |
| 5 | 182.5 PB | 1 TB | 10 TB | 182.5 PB |

Hot and warm state remain bounded by pruning; only cold state grows unbounded.

---

## 6. Light Clients

### 6.1 Design

Light clients sync only block headers (~200 bytes/block) and verify transactions via
Merkle proofs from full nodes or archival nodes.

**Storage requirement**: ~200 MB/year at 1 block/min (regardless of TPS).

### 6.2 Verification

Light clients verify:

1. **Block header chain**: Each header references the previous header hash.
2. **BFT finality**: 2/3+1 validator signatures on finalized blocks (QCP-013).
3. **Transaction inclusion**: Merkle proof that a transaction is in a block.
4. **State proofs**: Merkle-Patricia proofs for account balances and UTXOs.

### 6.3 Limitations

- Light clients cannot validate the full state transition function.
- They rely on honest-full-node assumption (at least one connected full node is honest).
- They cannot mine or participate in consensus.

---

## 7. 5-Year Storage Projections

### 7.1 Scenario: Steady 1K TPS

| Node Type | Year 1 | Year 3 | Year 5 |
|-----------|--------|--------|--------|
| Minimum full node | 20 GB | 60 GB | 100 GB |
| Recommended validator | 100 GB | 300 GB | 500 GB |
| High-performance validator | 500 GB | 1.5 TB | 2.5 TB |
| Archival node | 36.5 PB | 109.5 PB | 182.5 PB |
| Light client | 200 MB | 600 MB | 1 GB |

### 7.2 Scenario: Steady 10K TPS

| Node Type | Year 1 | Year 3 | Year 5 |
|-----------|--------|--------|--------|
| Minimum full node | 200 GB | 600 GB | 1.0 TB |
| Recommended validator | 1.0 TB | 3.0 TB | 5.0 TB |
| High-performance validator | 5.0 TB | 15 TB | 25 TB |
| Archival node | 365 PB | 1.1 EB | 1.8 EB |
| Light client | 200 MB | 600 MB | 1 GB |

### 7.3 Scenario: Steady 100K TPS

| Node Type | Year 1 | Year 3 | Year 5 |
|-----------|--------|--------|--------|
| Minimum full node | 2.0 TB | 6.0 TB | 10 TB |
| Recommended validator | 10 TB | 30 TB | 50 TB |
| High-performance validator | 50 TB | 150 TB | 250 TB |
| Archival node | 3.65 EB | 10.95 EB | 18.25 EB |
| Light client | 200 MB | 600 MB | 1 GB |

### 7.4 Mitigation Strategies at Scale

At 100K+ TPS, even pruned state exceeds commodity hardware. Mitigations:

1. **Sharding**: State is partitioned across validator subsets (future work).
2. **ZK-rollups**: Bulk state transitions are proven off-chain; only proofs hit L1.
3. **State expiry**: Inactive state is forcibly pruned after a maximum lifetime
   (regardless of bond balance), with on-chain governance setting the expiry threshold.
4. **UTXO aggregation**: Protocol-level support for UTXO consolidation transactions
   (zero-fee during low-congestion periods).

---

## 8. Economic Sustainability

### 8.1 State Rent Revenue

State rent (QCP-014/QCP-016) creates a continuous revenue stream for validators and
archival nodes. At 10K TPS with 1,200 bytes/tx:

```
Daily state creation = 10,000 × 1,200 × 86,400 = 1.04 TB/day
Daily rent revenue   = 1.04 TB × 100 base units/byte/epoch × (1 epoch/week)
                     ≈ 14.8 billion base units/day
                     ≈ 14,800 QANTO/day
```

This revenue compensates validators for storage costs and funds archival nodes.

### 8.2 Storage Cost Model

| Storage Type | Cost/TB/month | Annual Cost/TB |
|--------------|---------------|----------------|
| NVMe SSD | $50 | $600 |
| HDD | $15 | $180 |
| Object storage (S3) | $23 | $276 |

At 10K TPS, annual storage cost for a high-performance validator:

```
Hot state (1 TB NVMe) = $600/year
Warm state (10 TB NVMe) = $6,000/year
Total = $6,600/year
```

State rent revenue at 10K TPS (14,800 QANTO/day × 365 = 5.4M QANTO/year) far
exceeds storage costs at current prices, providing a comfortable margin.

---

## 9. Glossary

| Term | Definition |
|------|-----------|
| UTXO | Unspent Transaction Output |
| State trie | Merkle-Patricia tree of all state slots |
| Pruning | Removing inactive state while retaining Merkle proofs |
| Snapshot | Point-in-time copy of state for fast sync |
| Hot state | State held in RAM/NVMe for fast validation |
| Warm state | Pruned state with Merkle proofs on NVMe/HDD |
| Cold state | Full historical state on archival nodes |
| Light client | Node that syncs only block headers |

---

*Related: [QCP-014 State Rent and Storage Bonds](../protocol_changes/QCP-014_State_Rent_Storage_Bonds.md), [QCP-016 State Rent (Enhanced)](../protocol_changes/QCP-016_State_Rent.md), [Decentralization Framework](./decentralization.md)*
