# QCP-019: BFT Finality Activation — Resolve F-007 (No BFT Finality)

**Status:** REQUIRES PROTOCOL APPROVAL
**Priority:** P1 — Blocks public testnet launch
**Author:** Hermes Agent (Principal Protocol Architect)
**Date:** 2026-09-06
**Addresses:** F-007 — No BFT finality, probabilistic finality only
**Supersedes:** QCP-013 (original BFT finality gadget draft)

---

## 1. Current Behavior

Qanto currently uses longest-chain Nakamoto consensus without BFT finality:
- `consensus.rs` — `validate_block_reward` is dead code (reward validation is non-consensus)
- `qantodag.rs` — `finality_proof` field exists in block structure but is not verified
- `validate_finality_proof_optional` logs warnings but does not reject blocks
- `CONFIRMATION_DEPTH = 6` is a soft finality parameter (UI hint only, not enforced)
- Reorgs are possible at any depth (probabilistic finality only)

The `finality.rs` module is a stub with no active consensus logic.

## 2. Proven Defect

**Consensus-critical impact:**
- Deep reorgs are always possible under Nakamoto consensus
- Transaction finality is probabilistic — no transaction is ever truly "final"
- Double-spend attacks are possible up to confirmation depth
- Network partitions can cause conflicting histories
- Exchanges/wallets must wait for many confirmations (worse UX)

**Security impact:**
- No slashing conditions for equivocation
- No economic finality guarantee
- 51% attack can reorg arbitrary depth
- No accountable safety (can't punish Byzantine validators)

## 3. Consensus Safety Analysis

### 3.1 Current State (Nakamoto Consensus)
| Property | Status |
|----------|--------|
| Probabilistic finality | Yes |
| Deterministic finality | No |
| Economic finality | No |
| Accountable safety | No |
| Byzantine fault tolerance | <50% (honest majority) |
| Slashing | Not available |

### 3.2 Proposed State (V2 BFT Overlay)
| Property | Status |
|----------|--------|
| Probabilistic finality | Yes (PoW base layer) |
| Deterministic finality | Yes (BFT overlay) |
| Economic finality | Yes (slashing conditions) |
| Accountable safety | Yes (equivocation evidence) |
| Byzantine fault tolerance | <1/3 (Byzantine) |
| Slashing | Double-voting + surround votes |

### 3.3 Safety Proof

**Theorem:** Under V2 BFT with ≥2/3+1 honest stake, conflicting finalized blocks cannot exist.

**Proof sketch:**
1. Assume two conflicting blocks B1 and B2 are both finalized
2. Finalization requires 2/3+1 pre-commits from validators
3. Let Q1 = pre-commits for B1, Q2 = pre-commits for B2
4. |Q1| > 2n/3, |Q2| > 2n/3 where n = total validators
5. |Q1 ∩ Q2| ≥ |Q1| + |Q2| - n > 2n/3 + 2n/3 - n = n/3
6. At least n/3+1 validators signed conflicting pre-commits → equivocation
7. These validators can be slashed, and their stake confiscated
8. Therefore, rational validators will not equivocate

## 4. Liveness Guarantees

### 4.1 Liveness Under Network Partitions

| Scenario | Behavior |
|----------|----------|
| Network heals within timeout | Finality resumes, no forks |
| Network partitioned permanently | Each partition finalizes independently (safety preserved) |
| Partition heals | Merge via LMD-GHOST fork choice, conflicting finalized blocks resolved by stake weight |
| <1/3 validators offline | Finality continues (2/3+1 of remaining = >2/3+1 of total) |
| >1/3 validators offline | Finality halts (safety preserved, no invalid finalization) |

### 4.2 Liveness Recovery

After a network partition:
1. Each partition has its own finalized chain (if ≥2/3+1 stake was present)
2. On reconnection, nodes sync to the chain with higher stake weight
3. Any conflicting finalized blocks from the minority partition are orphaned
4. Validators who equivocated during partition are slashed
5. Finality resumes once network heals

## 5. Proposed Fix: Activate V2 BFT Finality Gadget

### 5.1 Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                     V2 BFT FINALITY ARCHITECTURE                            │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   Block Production (PoW)                                                    │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────┐                                                      │
│   │  PoW Mining     │  ← Unchanged, miners produce blocks                  │
│   └─────────────────┘                                                      │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────────────────────────────────────────────────────┐      │
│   │                     BFT Finality Overlay                         │      │
│   │                                                                  │      │
│   │  ┌─────────────────┐    ┌─────────────────┐                    │      │
│   │  │  Validator Set   │───▶│  Pre-vote Phase  │                   │      │
│   │  │  (stake-weighted)│    │  (propose block) │                   │      │
│   │  └─────────────────┘    └─────────────────┘                    │      │
│   │                                │                                │      │
│   │                                ▼                                │      │
│   │                         ┌─────────────────┐                    │      │
│   │                         │  Pre-commit Phase│                   │      │
│   │                         │  (lock on block) │                   │      │
│   │                         └─────────────────┘                    │      │
│   │                                │                                │      │
│   │                                ▼                                │      │
│   │                         ┌─────────────────┐                    │      │
│   │                         │  Commit Phase    │                   │      │
│   │                         │  (2/3+1 achieved)│                   │      │
│   │                         └─────────────────┘                    │      │
│   │                                │                                │      │
│   │                                ▼                                │      │
│   │                         ┌─────────────────┐                    │      │
│   │                         │  FINALIZED      │                   │      │
│   │                         │  (cannot revert) │                   │      │
│   │                         └─────────────────┘                    │      │
│   │                                                                  │      │
│   └─────────────────────────────────────────────────────────────────┘      │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────┐                                                      │
│   │  Slashing Module │  ← Detects equivocation, slashes stake             │
│   └─────────────────┘                                                      │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 Core Components

#### A. Validator Set Registry
```rust
pub struct ValidatorSet {
    /// Registered validators, keyed by BLS public key
    pub validators: HashMap<BlsPublicKey, ValidatorRecord>,
    /// Total active stake
    pub total_stake: u128,
    /// Set version (updated on registration/deregistration)
    pub version: u64,
}

pub struct ValidatorRecord {
    pub bls_public_key: BlsPublicKey,
    pub stake: u128,
    pub registered_at: u64,
    pub deactivated_at: Option<u64>,
}
```

#### B. Pre-vote / Pre-commit / Commit Protocol
```rust
pub struct PreVote {
    pub validator: BlsPublicKey,
    pub block_hash: Hash,
    pub view: u64,
    pub signature: BlsSignature,
}

pub struct PreCommit {
    pub validator: BlsPublicKey,
    pub block_hash: Hash,
    pub view: u64,
    pub signature: BlsSignature,
}

pub struct Commit {
    pub block_hash: Hash,
    pub view: u64,
    pub pre_commits: Vec<PreCommit>,
    /// Aggregated BLS signature
    pub aggregated_signature: BlsSignature,
}
```

#### C. Quorum Certificate
```rust
pub struct QuorumCertificate {
    pub block_hash: Hash,
    pub view: u64,
    pub phase: FinalityPhase,
    pub signatures: BlsAggregateSignature,
    /// Bitset of signers (for efficient verification)
    pub signers: BitVec,
}
```

#### D. Slashing Conditions
```rust
pub enum SlashingEvidence {
    /// Validator signed two conflicting pre-commits at same view
    DoubleVote {
        validator: BlsPublicKey,
        view: u64,
        pre_commit_a: PreCommit,
        pre_commit_b: PreCommit,
    },
    /// Validator pre-committed a block that "surrounds" another
    SurroundVote {
        validator: BlsPublicKey,
        surrounded_view: u64,
        surrounding_view: u64,
        pre_commit_surrounded: PreCommit,
        pre_commit_surrounding: PreCommit,
    },
}
```

### 5.3 Finality Gadget State Machine

```
┌─────────────┐
│   VIEW N    │
└─────────────┘
      │
      ▼
┌─────────────────┐     ┌─────────────────┐
│  PROPOSE BLOCK  │────▶│  PRE-VOTE       │
│  (leader rotation)     │  (2/3+1 votes)  │
└─────────────────┘     └─────────────────┘
                               │
                               ▼
                        ┌─────────────────┐
                        │  PRE-COMMIT     │
                        │  (2/3+1 votes)  │
                        └─────────────────┘
                               │
                               ▼
                        ┌─────────────────┐
                        │  COMMIT         │
                        │  (block finalized)│
                        └─────────────────┘
                               │
                               ▼
                        ┌─────────────────┐
                        │  FINALIZED      │
                        │  (cannot revert)│
                        └─────────────────┘
```

### 5.4 Integration with PoW Layer

The BFT finality gadget runs alongside PoW:
1. **Block production**: Unchanged (PoW mining continues)
2. **Finalization**: After 2/3+1 validators (by stake) pre-commit a block, it becomes finalized
3. **Fork choice**: LMD-GHOST selects heaviest chain by stake-weighted pre-commits
4. **Reorg prevention**: Finalized blocks cannot be reverted without slashing
5. **Graceful degradation**: If BFT halts, PoW continues with probabilistic finality

## 6. Migration Path

### Phase 1: Soft Finality (Immediate — Non-Consensus)
- Implement `CONFIRMATION_DEPTH = 6` as UI parameter only
- Wallets and explorers treat transactions at depth ≥ 6 as confirmed
- No consensus change required

### Phase 2: Validator Set Bootstrap (Weeks 1-4)
- Design validator registration mechanism (stake-based)
- Implement BLS key aggregation
- Deploy permissioned validator set for testnet

### Phase 3: BFT Implementation (Weeks 5-12)
- Implement pre-vote/pre-commit/commit protocol
- Implement slashing conditions
- Integration tests with multiple validators

### Phase 4: Testnet Validation (Weeks 13-20)
- Launch BFT-enabled testnet
- Run Byzantine fault injection tests
- Verify slashing conditions trigger correctly
- Measure finality latency under load

### Phase 5: Governance Activation (Week 21+)
- Submit governance proposal for BFT activation
- Publish validator set bootstrap plan
- Activate BFT at designated block height

## 7. Rollback Strategy

If BFT finality activation fails:
1. **Immediate**: Halt finality gadget, fall back to Nakamoto consensus
2. **Short-term**: Fix bug in finality implementation
3. **Long-term**: Re-audit, re-test, re-propose
4. **Safety preservation**: BFT is additive — rollback cannot cause safety violations
5. **Validator safety**: Slashing conditions are only activated after governance approval, so no stake is at risk during initial testing

## 8. Test Plan

### Unit Tests
- `validator_set_registration` — verify validator registration with stake
- `validator_set_deregistration` — verify graceful exit
- `pre_vote_aggregation` — verify BLS signature aggregation
- `pre_commit_aggregation` — verify pre-commit quorum formation
- `commit_finalization` — verify block finalization at 2/3+1
- `slashing_double_vote` — verify equivocation detection
- `slashing_surround_vote` — verify surround vote detection
- `quorum_certificate_validation` — verify QC verification

### Integration Tests
- `bft_finalizes_blocks` — end-to-end finalization flow
- `bft_halts_under_partition` — liveness under network partition
- `bft_recovers_after_partition` — recovery after network heals
- `slashing_triggers_correctly` — equivocation evidence submitted
- `fork_choice_with_bft` — LMD-GHOST + BFT fork choice

### Adversarial Tests
- `byzantine_validator_equivocates` — <1/3 Byzantine stake
- `byzantine_validator_surrounds` — surround vote attack
- `cartel_censorship` — 1/3 cartel tries to censor
- `long_range_attack` — historical key compromise attack
- `nothing_at_stake` — multi-fork voting detection

### Liveness Tests
- `finality_latency_under_load` — measure finality time at various TPS
- `finality_latency_partitioned` — measure recovery time after partition
- `graceful_degradation` — BFT halts, PoW continues

---

## Decision Required

**This proposal requires explicit user approval before implementation.**

The change affects:
- Consensus safety guarantees
- Validator set requirements
- Slashing conditions
- Fork choice rule

Do not implement silently.
