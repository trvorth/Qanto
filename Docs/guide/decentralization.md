# Decentralization Framework

**Version**: 1.0
**Date**: 2026-09-05
**Status**: Draft — Guidance for Node Operators and Governance

---

## 1. Overview

Qanto's decentralization is not a property of the protocol alone — it emerges from the
choices operators make about hardware, geography, and software diversity. This guide
defines the node categories the network relies on, the hardware and bandwidth each
requires, and the geographic and software-diversity targets that make governance
capture economically infeasible.

The protocol targets **10.2M TPS** with **31ms finality** at peak load, but
sustainable decentralization requires that a meaningful fraction of the network runs
on commodity hardware that a non-specialist can provision and maintain.

---

## 2. Node Types and Hardware Requirements

### 2.1 Minimum Full Node

**Purpose**: Validate all blocks and transactions, relay gossip, serve RPC to local
clients. Does not mine or produce blocks.

| Requirement | Minimum |
|-------------|---------|
| CPU | 4 cores (x86_64 or aarch64), 2.0 GHz |
| RAM | 8 GB |
| Storage | 2 TB NVMe SSD (3000+ IOPS), with 20% free headroom |
| Network | 100 Mbps symmetric, 1 TB/month data cap |
| Uptime | 95% (24/7 operation recommended) |
| OS | Linux (Ubuntu LTS, Debian, Arch), macOS, Windows (WSL2) |

**Expected sync time**: < 24 hours from genesis snapshot to current tip on a fresh NVMe
at 1K TPS network load.

**Storage ledger**: Full UTXO set + recent blocks. At 1K TPS network load, this grows
by ~24 GB/day before pruning.

### 2.2 Recommended Validator

**Purpose**: Mine blocks, produce and validate, participate in BFT finality (Phase 2+).

| Requirement | Minimum |
|-------------|---------|
| CPU | 8 cores (x86_64 or aarch64), 3.0 GHz |
| RAM | 32 GB |
| Storage | 4 TB NVMe SSD (6000+ IOPS) |
| Network | 1 Gbps symmetric, unmetered |
| Uptime | 99.5% |
| Stake | 100,000 QANTO (testnet threshold; TBD for mainnet) |

**Rationale**: The validator must handle the full mempool, execute the consensus DAG
vertex selection algorithm, and serve attestation traffic from peers. 8 cores handle
peak loads at 100K TPS; 32 GB covers the UTXO set plus transaction DAG working set.

### 2.3 High-Performance Validator

**Purpose**: Mine at the upper throughput tier, serve as archival RPC endpoint.

| Requirement | Minimum |
|-------------|---------|
| CPU | 16 cores (AMD EPYC / Intel Xeon), 3.5 GHz+ |
| RAM | 128 GB |
| Storage | 8 TB NVMe SSD (10000+ IOPS, RAID-10 recommended) |
| Network | 10 Gbps symmetric, unmetered, < 5ms median latency to peers |
| Uptime | 99.9% |
| Power | Redundant PSU, UPS backup |
| Stake | 1,000,000 QANTO |

**Rationale**: At 1M+ TPS the UTXO working set exceeds 64 GB. High-performance nodes
archive historical state for light clients and serve as bootstrap targets for new nodes.

### 2.4 Archival Node

**Purpose**: Retain full state history indefinitely. Required for historical Merkle-proof
verification, light-client bootstrap, and governance audits.

| Requirement | Minimum |
|-------------|---------|
| CPU | 4 cores (sufficient for read-only serving) |
| RAM | 64 GB (for serving large historical queries) |
| Storage | 100 TB+ HDD-backed with NVMe cache tier (50 TB NVMe for hot state) |
| Network | 10 Gbps symmetric, unmetered |
| Uptime | 99.0% |

**Projected archival storage** (5-year horizon at 1M TPS):

| Year | Cumulative Storage |
|------|-------------------|
| 1 | ~80 TB |
| 2 | ~160 TB |
| 3 | ~240 TB |
| 4 | ~320 TB |
| 5 | ~400 TB |

Archival nodes are compensated via state-rent recovery and treasury grants (QCP-015).

---

## 3. Geographic Distribution Targets

The protocol assumes adversarial nation-state actors. Geographic distribution must satisfy
three independent thresholds simultaneously:

### 3.1 Jurisdictional Threshold

No single legal jurisdiction may contain more than **33%** of active validators. This
prevents a single regulatory order from halting finality (requires 2/3+1 honest stake
per QCP-013 BFT gadget).

### 3.2 Continent Threshold

At least **4 of 6** inhabited continents (NA, SA, EU, AF, AS, OC) must each hold at
least **5%** of active validators. This prevents continental-level network partitions
from isolating a majority of stake.

### 3.3 ASN Threshold

No single autonomous system number (ASN) may host more than **10%** of active
validators. This prevents BGP hijacks or hosting-provider outages from taking down a
significant fraction of the network.

### 3.4 Enforcement

The protocol does not enforce these thresholds at consensus level. Instead:

1. Governance proposals (via SAGA) can penalize over-concentrated stake.
2. Staking yields are reduced for validators in saturated jurisdictions/ASNs (encoded
   in `staking_rewards.rs`).
3. Public monitoring dashboards display real-time distribution metrics (Grafana /
   qanto-desktop analytics).

---

## 4. Client Diversity

### 4.1 Reference Implementation

The canonical implementation is the Rust workspace in `Protocol_Core/` (qanto-node,
qanto-core, qanto-consensus, qanto-rpc). This is the **primary client**.

### 4.2 Secondary Clients

A healthy network requires at least **3** independent implementations of the consensus
rules. Current status:

| Client | Language | Status | Compatibility |
|--------|----------|--------|---------------|
| qanto-node | Rust | Production | Canonical |
| qanto-sdk | TypeScript (Wasm) | Beta | RPC client only |
| qanto-light | Go | Experimental | Light client (no mining) |
| qanto-rust-rewrite | Rust (minimal) | Planned | Consensus rules only |

### 4.3 Diversity Threshold

No single client implementation may have more than **66%** market share among
validators. If a bug affects the dominant client, the minority must still be able to
produce 2/3+1 finality.

---

## 5. Governance Capture Resistance

### 5.1 The Capture Problem

Governance capture occurs when a single entity or cartel controls enough voting power
to pass proposals against the broader community's interest. In Qanto, governance votes
are proportional to stake, making the system vulnerable to plutocratic capture if
stake concentrates.

### 5.2 Anti-Capture Mechanisms

#### 5.2.1 Quadratic Voting for Constitutional Proposals

Constitutional proposals (changes to emission, fee model, slashing parameters) use
quadratic voting:

```
voting_power = ⌊√(stake)⌋ × (1 + reputation_score)
```

Where `reputation_score` is a 0.0–0.5 bonus earned by continuous validator uptime
over 1000+ epochs. This dampens the advantage of large holders for high-stakes
decisions.

#### 5.2.2 Proposal Threshold

- **Standard proposals**: Minimum 0.1% of total stake to submit.
- **Constitutional proposals**: Minimum 1% of total stake to submit.
- **Emergency proposals**: Minimum 5% of total stake + 24-hour time-lock.

#### 5.2.3 Cool-down Period

After a proposal passes, there is a **1000-block (~1 week) time-lock** before
execution. During this period, a **veto referendum** can be triggered by 10% of stake
voting against. This prevents flash-loan attacks on governance.

#### 5.2.4 Treasury Diversification

Per QCP-015, the treasury module receives 10% of block rewards. Disbursements require
2/3+1 approval with 10% quorum. The treasury is held in a **multi-signature contract**
requiring signatures from 3 of 5 elected treasury stewards (elected annually by the
community).

#### 5.2.5 Emergency Constitutional Convention

If a single entity exceeds **33% stake**, any 5% of remaining stake can call a
Constitutional Convention — a special governance session that can:

1. Freeze the over-concentrated stake from voting for 1000 epochs.
2. Mandate stake redistribution via algorithmic dilution (emission bias toward
   smaller holders).
3. Activate emergency client diversity requirements (force >50% of stake onto
   minority clients).

### 5.3 Monitoring

Real-time governance health metrics are published via the SAGA analytics dashboard:

- **Nakamoto coefficient**: Minimum entities needed to control 2/3 stake.
- **Gini coefficient** of stake distribution.
- **Voter turnout rate** per proposal.
- **Proposal concentration**: Herfindahl-Hirschman Index of proposal sponsors.

---

## 6. Onboarding Pathways

### 6.1 Non-Technical Operators

1. Run a **minimum full node** via `DevOps/docker/join-testnet.sh` (see
   `Docs/guide/join-testnet-guide.md`).
2. Verify the node syncs and serves RPC.
3. Optionally, delegate stake to a community validator (no hardware upgrade required).

### 6.2 Technical Operators

1. Provision a **recommended validator** instance.
2. Stake 100,000 QANTO (testnet) via `qanto-wallet`.
3. Register as a candidate in the validator set.
4. Monitor via Grafana dashboard.

### 6.3 Institutional Operators

1. Run **high-performance validators** in geographically distributed data centers.
2. Diversify across client implementations.
3. Participate in governance as community stewards.

---

## 7. Glossary

| Term | Definition |
|------|-----------|
| Full node | Validates all blocks/transactions; does not mine |
| Validator | Mines blocks, participates in BFT finality |
| Archival node | Retains full state history |
| Light client | Syncs only block headers; verifies via Merkle proofs |
| Nakamoto coefficient | Minimum entities to control a majority |
| Constitutional proposal | Changes to emission, fee model, or slashing parameters |

---

*Related: [QCP-013 BFT Finality Gadget](../protocol_changes/QCP-013_BFT_Finality_Gadget.md), [QCP-015 On-Chain Treasury](../protocol_changes/QCP-015_OnChain_Treasury.md)*
