# Qanto Slashing Conditions

> **Version:** 0.1.0 (Pre-Release)  
> **Last Updated:** 2026-09-06  
> **Status:** Research codebase — slashing enforcement is incomplete

---

## Table of Contents

1. [Overview](#overview)
2. [Slashing Parameters](#slashing-parameters)
3. [Slashing Conditions](#slashing-conditions)
4. [Evidence Requirements](#evidence-requirements)
5. [Penalty Structure](#penalty-structure)
6. [Appeal Process](#appeal-process)
7. [Known Limitations](#known-limitations)
8. [Audit Findings](#audit-findings)

---

## Overview

Qanto's slashing mechanism is designed to penalize validator misbehavior in the hybrid consensus system. The current implementation relies on **SAGA heuristic classification** and **governance-based enforcement**, with several slashing conditions not yet fully enforced at the protocol level.

### Classification System

Validators are classified into three categories based on performance and stake:

```rust
pub enum BehaviorClassification {
    Malicious,   // Low performance + low stake
    Beneficial,  // High performance + high stake + green credentials
    Neutral,     // Default
}

fn classify_validator_behavior(metrics: &ValidatorMetrics) -> BehaviorClassification {
    if metrics.historical_performance < 0.2 && metrics.stake_amount < 50_000 {
        BehaviorClassification::Malicious
    } else if metrics.historical_performance > 0.9 
        && metrics.stake_amount >= 200_000 
        && metrics.has_poco_credentials {
        BehaviorClassification::Beneficial
    } else {
        BehaviorClassification::Neutral
    }
}
```

---

## Slashing Parameters

| Parameter | Value | Source | Description |
|-----------|-------|--------|-------------|
| `STAKE_AVERAGE_BASELINE` | 50,000 QAN | `saga.rs:L192` | Average baseline for classification |
| `STAKE_SIGNIFICANT_THRESHOLD` | 200,000 QAN | `saga.rs:L193` | Threshold for "Beneficial" classification |
| `PERFORMANCE_MALICIOUS_THRESHOLD` | 0.2 (20%) | `saga.rs:L196` | Below this = potential malicious |
| `PERFORMANCE_BENEFICIAL_THRESHOLD` | 0.9 (90%) | `saga.rs:L198` | Above this = potential beneficial |
| `MIN_TX_FEE` | 100 base units | `transaction.rs` | Minimum transaction fee |
| `QANTO_SCALE` | 1,000,000,000 | `lib.rs` | Decimal precision (9 decimals) |
| `BLOCK_REWARD` | 50 QAN | `ARCHITECTURE.md` | Base block reward |
| `BLACKLIST_TTL` | 24 hours | `p2p.rs` | Peer blacklist duration |
| `RECONNECT_BACKOFF_MAX` | 300 seconds | `p2p.rs` | Maximum reconnect backoff |

---

## Slashing Conditions

### 1. Downtime (Missing Heartbeats)

**Description:** Validator fails to submit heartbeats within the expected interval.

**Threshold:** >30 seconds without heartbeat (`MIN_UPTIME_HEARTBEAT_SECS`)

**Evidence:**
- Missing `Heartbeat` messages in P2P gossip
- Timestamp gap in validator activity log
- Peer-reported absence

**Penalty:**
- Reward multiplier reduced (clamped to 0.1x)
- Classification: **Neutral** → **Malicious** if sustained

**Current Status:** ⚠️ Advisory — no automatic stake slashing

---

### 2. Double Signing (Block Equivocation)

**Description:** Validator signs two conflicting blocks at the same height.

**Threshold:** Any instance of conflicting signatures

**Evidence:**
- Two valid `QantoBlock` messages with same `height` but different `id`
- Both signatures verify against validator's ML-DSA-65 public key
- Conflicting `state_root` or `transactions` set

**Penalty:**
- Full stake slashing (not yet enforced)
- Permanent validator removal
- Classification: **Malicious**

**Current Status:** ❌ Not enforced — finality disabled (audit finding PTG-05)

---

### 3. Invalid Block Production

**Description:** Validator produces a block that fails V2 validation.

**Threshold:** Any block failing `is_valid_block_v2()`

**Evidence:**
- Invalid canonical block ID (`block_id_v2()` mismatch)
- Failed ML-DSA-65 signature verification
- `miner != validator` (V2 enforcement)
- Invalid `state_parent` or `state_root`
- Incorrect emission reward
- Transaction signature failure

**Penalty:**
- Block rejected
- Reputation score decrease
- SAGA anomaly score increase

**Current Status:** ✅ Enforced — block rejected at consensus layer

---

### 4. Low Performance Score

**Description:** Validator consistently underperforms in block production or finality signing.

**Threshold:** `historical_performance < 0.2` AND `stake_amount < 50,000 QAN`

**Evidence:**
- SAGA performance metrics below threshold
- Missed block production slots
- Delayed finality signatures

**Penalty:**
- Classification: **Malicious**
- Reward multiplier reduced to 0.1x
- Reduced DPoS weight in finality voting

**Current Status:** ⚠️ Heuristic — no automatic stake slashing

---

### 5. Eclipse Attack Participation

**Description:** Validator attempts to isolate a peer by controlling all its peer connections.

**Threshold:** Fixed topic exploitation, peer flooding

**Evidence:**
- Abnormal peer connection patterns
- GossipSub message flooding
- Fixed topic subscription abuse

**Penalty:**
- Peer blacklist (24h TTL)
- Reduced peer count
- SAGA threat classification: **UnderAttack**

**Current Status:** ⚠️ Partial — blacklist enforced, slashing not automatic

---

### 6. Bridge Claim Forgery

**Description:** Validator submits a bridge claim with forged signature or invalid ZK proof.

**Threshold:** Any invalid bridge claim

**Evidence:**
- Failed signature verification on `BridgeClaim` tx
- Invalid merkle proof
- Nullifier reuse

**Penalty:**
- Transaction rejected
- Validator reputation loss
- Potential stake slashing (governance)

**Current Status:** ❌ Not enforced — bridge verifier missing (`BRIDGE_PROOF_VERIFIER_AVAILABLE = false`)

---

### 7. Governance Violations

**Description:** Validator violates governance proposals or timelock restrictions.

**Threshold:** Any action contrary to active governance edicts

**Evidence:**
- On-chain governance state mismatch
- Timelock bypass attempt

**Penalty:**
- Governance-based slashing (via `QantoGovernor`)
- Stake lockup extension

**Current Status:** ⚠️ Governance only — no automatic enforcement

---

### 8. RPC/WebSocket Abuse

**Description:** Validator node exposes unauthenticated RPC endpoints or allows abuse.

**Threshold:** Unauthenticated access, rate limit violations

**Evidence:**
- Missing API key authentication
- Rate limit exceeded (>50 req/s per peer)

**Penalty:**
- Peer disconnection
- Blacklist (24h)

**Current Status:** ⚠️ Advisory — authentication optional in config

---

## Evidence Requirements

### On-Chain Evidence

| Type | Source | Verification |
|------|--------|--------------|
| Block headers | `QantoDAG.blocks` | Canonical hash verification |
| Signatures | `QuantumResistantSignature` | ML-DSA-65 verify |
| Transactions | `TransactionEnvelopeV2` | PQ signature + UTXO check |
| Stake records | `QantoDAG.validators` | Balance verification |
| Governance | `QantoGovernor` events | Event log inspection |

### Off-Chain Evidence

| Type | Source | Verification |
|------|--------|--------------|
| Heartbeats | P2P gossip | Timestamp validation |
| Peer logs | `p2p.rs` event loop | Connection metrics |
| SAGA telemetry | `AnalyticsDashboard` | Anomaly score |
| Prometheus | `/metrics/prometheus` | Time-series analysis |

### Evidence Submission

1. **Automated:** SAGA detects anomalies and generates reports
2. **Manual:** Any validator can submit evidence via governance proposal
3. **Relayer:** Bridge relayer submits ZK proofs for cross-chain violations

---

## Penalty Structure

### Tier 1: Warning

| Trigger | Action |
|---------|--------|
| First downtime | Log warning, reduce reward multiplier |
| Low performance | SAGA classification: Malicious |
| Rate limit exceeded | Temporary peer disconnect |

### Tier 2: Reputation Loss

| Trigger | Action |
|---------|--------|
| Sustained downtime | Reduced DPoS weight |
| Invalid block | Reputation score decrease |
| Eclipse attempt | 24h peer blacklist |

### Tier 3: Stake Slashing

| Trigger | Action |
|---------|--------|
| Double signing | Full stake slash (not enforced) |
| Bridge forgery | Stake slash (governance) |
| Governance violation | Stake lockup extension |

### Tier 4: Permanent Removal

| Trigger | Action |
|---------|--------|
| Repeated malicious behavior | Permanent validator ban |
| Consensus attack | Full stake forfeiture |

---

## Appeal Process

### Overview

Validators can appeal slashing decisions through the **Qanto Governance System**.

### Process Flow

```
┌─────────────────┐
│  Slashing Event  │
│  Detected        │
└────────┬────────┘
         │
         ▼
┌─────────────────┐
│  Evidence        │
│  Recorded        │
│  (On-Chain)      │
└────────┬────────┘
         │
         ▼
┌─────────────────┐
│  Validator       │
│  Submits Appeal  │
│  (Proposal)      │
└────────┬────────┘
         │
         ▼
┌─────────────────┐
│  QantoTimelock   │
│  48-Hour Review  │
└────────┬────────┘
         │
         ▼
┌─────────────────┐
│  Token Holders   │
│  Vote on Appeal  │
└────────┬────────┘
         │
         ▼
┌─────────────────┐     ┌─────────────────┐
│  Approved        │     │  Rejected        │
│  Stake Restored  │     │  Slashing Stands │
└─────────────────┘     └─────────────────┘
```

### Step-by-Step

1. **Detection:** SAGA or validator detects misbehavior
2. **Evidence:** On-chain evidence recorded in `QantoDAG`
3. **Proposal:** Validator submits appeal via `QantoGovernor.propose()`
4. **Timelock:** 48-hour review period via `QantoTimelock`
5. **Voting:** Token holders vote (quorum: TBD)
6. **Execution:** If approved, stake restored via `QantoTGE`

### Governance Contracts

| Contract | Purpose |
|----------|---------|
| `QantoGovernor` | Proposal submission and voting |
| `QantoTimelock` | Time-delayed execution |
| `QantoTGE` | Token restoration on appeal success |

---

## Known Limitations

### Critical Gaps

| Gap | Impact | Status |
|-----|--------|--------|
| **Finality disabled** | No automatic double-signing enforcement | ❌ PTG-05 |
| **Bridge verifier missing** | Bridge claims not verified | ❌ QIP-007 |
| **P2P HMAC default** | Peer authentication weak | ⚠️ PTG-02 |
| **SAGA f64 nondeterminism** | Telemetry may diverge between nodes | ⚠️ P1 audit |
| **No authenticated state sync** | Peer UTXOs discarded | ⚠️ P1 audit |

### SAGA Isolation

SAGA outputs are **advisory only** and not used in consensus:

| SAGA Output | Consensus Use | Safety |
|-------------|---------------|--------|
| `calculate_dynamic_reward()` | V1 only | Not in V2 |
| `epoch_rules` params | Advisory | Not enforced |
| Threat level | Mining circuit breaker | Not consensus |
| Carbon credentials | Metadata only | Not validated |

---

## Audit Findings

### P0 — Must Fix Before Any Value Network

1. **Finality disabled** — No checkpointing, 100-block reorgs possible
2. **Bridge verifier missing** — `BRIDGE_PROOF_VERIFIER_AVAILABLE = false`
3. **P2P HMAC default secret** — Production MITM trivial
4. **Custom P-256 "signature"** — Actually hash construction, universally forgeable
5. **SAGA f64 nondeterminism** — Consensus-adjacent telemetry uses floats

### P1 — Testnet Hardening

6. `qantodag` blocks_map unbounded growth → OOM risk
7. No authenticated state sync (peer-supplied UTXOs discarded but no replacement)
8. RPC/WS unauthenticated
9. Difficulty retarget not fully wired to consensus (miner local backoff remains)

### P2 — Post-Testnet

10. GPU/Metal mining backends (CPU-oracle KATs required first)
11. ZK bridge verifier (arkworks circuits)
12. SAGA neural components (fully excised — re-implement deterministically if needed)

---

## Attack Test Modules

The following exploit tests exist in the codebase:

| Test File | Vulnerability | Status |
|-----------|---------------|--------|
| `attack_1_single_parent_dag_safety_violation.rs` | Double-spend via parent equivocation | **Fixed** (V2 single-parent) |
| `attack_2_liveness_failure_fixed_difficulty.rs` | Miner backoff ≠ consensus difficulty | **Mitigated** (retarget) |
| `attack_3_finality_absence_reorg_any_depth.rs` | No finality → arbitrary reorg | **Open** |
| `attack_4_evm_raw_tx_bypass_pq.rs` | EVM tx bypasses PQ sig verify | **Fixed** (enforce V2) |
| `attack_5_bridge_claim_forged_signature.rs` | Bridge claim sig forgery | **Open** |
| `attack_6_rpc_ws_unauthenticated.rs` | Unauth RPC/WS | **Open** |
| `attack_7_p2p_eclipse_fixed_topics.rs` | Eclipse via fixed topics | **Partial** |
| `attack_8_miner_reservation_griefing.rs` | Miner reservation DoS | **Fixed** |
| `attack_9_consensus_lock_bottleneck.rs` | Global lock contention | **Fixed** (DashMap) |
| `attack_10_blocks_map_performance.rs` | Blocks Map O(n) growth | **Monitoring** |
| `attack_11_saga_f64_nondeterminism.rs` | f64 in consensus path | **Partial** |
| `attack_12_omega_threat_manipulation.rs` | ΩMEGA telemetry injection | **Isolated** |

---

## Configuration for Slashing

```toml
# config.toml — Slashing-related settings

[network]
# Network ID determines slashing rules
network_id = "qanto-testnet"

[p2p]
# Blacklist TTL for misbehaving peers (seconds)
blacklist_ttl = 86400  # 24 hours

[mempool]
# Maximum transaction age (seconds)
max_age_secs = 3600

[mining]
# Adaptive mining adjusts difficulty based on performance
adaptive_mining_enabled = false
```

---

## See Also

- [Architecture Reference](../../ARCHITECTURE.md)
- [System Overview](../../OVERVIEW.md)
- [Validator Guide](VALIDATOR_GUIDE.md)
- [Developer Guide](DEVELOPER_GUIDE.md)
- [Audit Ledger](../../AUDIT_LEDGER.md)
- [Crypto Audit Report](../../CRYPTO_AUDIT_REPORT.md)
