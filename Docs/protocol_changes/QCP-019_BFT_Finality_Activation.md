# QCP-019: BFT Finality Activation

**Status:** Implemented-Dormant — OWNER-CONFIRMED HOLD (2026-10-17): the
complete gadget (vote transport, two-round commit, registered-key
verification, finalized-block undo-refusal) sleeps at the activation
sentinel; the owner confirmed keeping it dormant pending the Phase-4
governance vote (round-timeout tuning at production cadence is the open
pre-activation item).
**Created:** 2026-09-06
**Author:** Protocol Engineering
**Severity:** Critical (F-007)
**Category:** Consensus / Finality

---

## 1. Abstract

This proposal addresses **F-007 (No BFT Finality)**, a critical finding from the Qanto protocol audit. The current consensus mechanism provides only probabilistic finality, meaning transactions can theoretically be reversed indefinitely (albeit with exponentially decreasing probability). This proposal defines the activation of the **V2 BFT Finality Gadget**, providing deterministic, irreversible finality with provable safety and liveness guarantees.

---

## 2. Current Behavior

| Property | Current Value |
|----------|---------------|
| Finality type | Probabilistic only |
| BFT finality gadget | **DISABLED** |
| Transaction finality | Never absolute |
| Reorganization risk | Non-zero (theoretically unbounded) |
| Settlement guarantee | Probabilistic (6 confirmations ≈ 99.9%) |
| Safety guarantee | Economic only (no cryptographic proof) |

**Risks:**
- Deep reorganizations possible (low probability, high impact)
- No deterministic settlement guarantee
- Cross-chain bridges require absolute finality
- Financial applications need irreversible transactions
- Consensus splits can cause double-spend vulnerability

---

## 3. Proposed Fix: V2 BFT Finality Gadget

### 3.1 Architecture Overview

```
┌─────────────────────────────────────────────────────────────────┐
│                    V2 BFT Finality Gadget                        │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │              Block Production (Existing)                  │    │
│  │  ┌─────────┐    ┌─────────┐    ┌─────────┐             │    │
│  │  │ Block N │───▶│Block N+1│───▶│Block N+2│───▶ ...     │    │
│  │  └─────────┘    └─────────┘    └─────────┘             │    │
│  └─────────────────────────┬───────────────────────────────┘    │
│                            │                                     │
│                            ▼                                     │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │           BFT Finality Protocol (New)                    │    │
│  │                                                          │    │
│  │  Round 1: PREVOTE                                         │    │
│  │  ┌────────────────────────────────────────────┐          │    │
│  │  │ Validators broadcast prevote for block N    │          │    │
│  │  │ Wait for 2/3+1 prevotes                     │          │    │
│  │  └──────────────────────┬─────────────────────┘          │    │
│  │                         ▼                                 │    │
│  │  Round 2: PRECOMMIT                                      │    │
│  │  ┌────────────────────────────────────────────┐          │    │
│  │  │ Validators broadcast precommit for block N  │          │    │
│  │  │ Wait for 2/3+1 precommits → FINALIZED       │          │    │
│  │  └──────────────────────┬─────────────────────┘          │    │
│  │                         ▼                                 │    │
│  │  ┌────────────────────────────────────────────┐          │    │
│  │  │ Block N is FINALIZED (irreversible)         │          │    │
│  │  └────────────────────────────────────────────┘          │    │
│  └──────────────────────────────────────────────────────────┘    │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 3.2 Consensus Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| Block time | 3 seconds | Time between blocks |
| Finality time | 6-9 seconds | 2 rounds of BFT voting |
| Validator set size | 100 | Active block producers |
| BFT threshold | 2/3+1 (67 votes) | Required for finality |
| Round timeout | 5 seconds | Max wait per voting round |
| Max round retries | 3 | Before skipping block |

### 3.3 Safety and Liveness Guarantees

**Safety Guarantee:**
> If block B is finalized, then no conflicting block B' can ever be finalized at the same height.

*Proof:* Two conflicting blocks would each require 2/3+1 precommits. By the quorum intersection property, at least 1/3 of validators would have double-signed, which is detectable and slashable.

**Liveness Guarantee:**
> As long as <1/3 of validators are Byzantine and the network is synchronous, new blocks will continue to be finalized.

*Proof:* With <1/3 Byzantine validators, an honest 2/3+1 majority exists and can always reach consensus.

---

## 4. Consensus Safety Analysis

### 4.1 Safety Properties

| Property | Guarantee | Mechanism |
|----------|-----------|-----------|
| No two conflicting blocks finalized | Absolute | Quorum intersection |
| Finalized blocks cannot be reversed | Absolute | Cryptographic finality |
| Validator equivocation is detectable | Absolute | Signature aggregation |
| Byzantine tolerance | <1/3 of stake | BFT threshold |

### 4.2 Liveness Properties

| Property | Guarantee | Mechanism |
|----------|-----------|-----------|
| Progress under synchrony | Guaranteed | Timeout-based round advancement |
| Progress with <1/3 Byzantine | Guaranteed | Honest majority exists |
| Recovery from partition | Guaranteed | Automatic round retry |
| Bounded finality latency | 6-9 seconds | Fixed round structure |

### 4.3 Fork Choice Rule

```
1. Prefer the longest chain (existing rule)
2. If chains are equal length, prefer the one with finalized head
3. If both have finalized heads, prefer the one with higher finalized height
4. Finalized blocks are never reorganized
```

### 4.4 Comparison: Before vs After

| Property | Before (Probabilistic) | After (BFT Finality) |
|----------|------------------------|----------------------|
| Finality type | Probabilistic | Deterministic |
| Reversal risk | Non-zero | Zero (after finality) |
| Settlement time | ~18 minutes (6 conf) | ~6-9 seconds |
| Safety guarantee | Economic | Cryptographic |
| Cross-chain ready | No | Yes |
| Financial grade | No | Yes |

---

## 5. Migration Path

### Phase 1: Finality Gadget Development (Weeks 1-4)
- [ ] Implement BFT finality module
- [ ] Integrate with existing block production
- [ ] Build signature aggregation (BLS or Schnorr)
- [ ] Implement round timeout and retry logic
- [ ] Develop slashing conditions for equivocation

### Phase 2: Testnet Deployment (Weeks 5-8)
- [ ] Deploy finality gadget to testnet
- [ ] Run in dual-mode (probabilistic + BFT)
- [ ] Verify finality on first 10,000 blocks
- [ ] Simulate Byzantine validators (up to 1/3)
- [ ] Test partition recovery and round timeouts

### Phase 3: Security Audit (Weeks 9-11)
- [ ] Formal verification of safety proof
- [ ] Audit of signature aggregation
- [ ] Penetration testing of finality rounds
- [ ] Economic analysis of slashing conditions
- [ ] Review of timeout parameters

### Phase 4: Governance Vote (Weeks 12-13)
- [ ] Submit activation proposal to governance
- [ ] 7-day discussion period
- [ ] 5-day voting period (requires 75% supermajority for consensus changes)
- [ ] 7-day timelock before execution

### Phase 5: Mainnet Activation (Week 14)
- [ ] Deploy finality gadget to mainnet
- [ ] Activate BFT finality at predetermined block height
- [ ] Probabilistic finality becomes secondary (for unfinalized blocks)
- [ ] Monitor finality rate and latency
- [ ] Publish first finality report

### Phase 6: Stabilization (Weeks 15-18)
- [ ] Monitor finality success rate (target: >99.9%)
- [ ] Adjust timeout parameters based on real-world data
- [ ] Verify slashing conditions trigger correctly
- [ ] Publish monthly finality reports

---

## 6. Rollback Strategy

### 6.1 Rollback Triggers

- Finality gadget causes consensus halt >1 hour
- Safety violation detected (two conflicting blocks finalized)
- >1/3 validators slashed simultaneously (indicates bug)
- Governance vote to rollback (simple majority)

### 6.2 Rollback Procedure

1. **Pause finality gadget:** Protocol council multisig (5/7)
2. **Revert to probabilistic finality:** Existing mechanism remains
3. **Investigate root cause:** Publish findings within 48 hours
4. **Fix and re-propose:** New proposal after fixes

### 6.3 Rollback Safeguards

- Finality gadget is modular and can be disabled without stopping chain
- Probabilistic finality remains as fallback
- No state loss on rollback (finalized blocks remain in history)
- Maximum rollback window: 14 days

---

## 7. Test Plan

### 7.1 Unit Tests
- [ ] BFT threshold calculation (67/100)
- [ ] Prevote/precommit message validation
- [ ] Round timeout and retry logic
- [ ] Signature aggregation correctness
- [ ] Slashing condition triggers for equivocation
- [ ] Fork choice rule with finalized blocks

### 7.2 Integration Tests
- [ ] End-to-end block production with finality
- [ ] Finality under normal network conditions
- [ ] Finality with 1/3 Byzantine validators
- [ ] Finality recovery after network partition
- [ ] Concurrent block production and finalization
- [ ] Long-running stability (100,000+ blocks)

### 7.3 Safety Tests
- [ ] Attempt to finalize two conflicting blocks
- [ ] Verify quorum intersection property
- [ ] Test equivocation detection and slashing
- [ ] Verify finalized blocks cannot be reorganized
- [ ] Test with maximum Byzantine tolerance (33/100)

### 7.4 Liveness Tests
- [ ] Progress with 33 Byzantine validators
- [ ] Recovery from 50% network partition
- [ ] Progress under high latency (500ms+)
- [ ] Progress with leader failures
- [ ] Bounded finality latency verification

### 7.5 Chaos Testing
- [ ] Random validator failures during finalization
- [ ] Network partitions between validator subsets
- [ ] High load with 1000+ TPS during finalization
- [ ] Clock skew between validators
- [ ] Byzantine behavior patterns (strategic equivocation)

### 7.6 Testnet Validation
- [ ] 30-day testnet run with BFT finality
- [ ] Process 1,000,000+ blocks with finality
- [ ] Community validator participation
- [ ] Cross-chain bridge integration testing
- [ ] Financial application settlement testing

---

## 8. Configuration Parameters

| Parameter | Value | Governance Adjustable |
|-----------|-------|----------------------|
| Block time | 3 seconds | Yes (min: 1s, max: 10s) |
| Finality threshold | 2/3+1 | Derived from validator set |
| Round timeout | 5 seconds | Yes (min: 2s, max: 30s) |
| Max round retries | 3 | Yes (min: 1, max: 10) |
| Validator set size | 100 | Yes (min: 32, max: 300) |
| Slashing for equivocation | 100% | Yes (min: 10%, max: 100%) |
| Activation block height | TBD | Fixed at activation |

---

## 9. Timeline Summary

| Milestone | Target Date |
|-----------|-------------|
| Development complete | T+4 weeks |
| Testnet deployment | T+8 weeks |
| Security audit complete | T+11 weeks |
| Governance vote | T+13 weeks |
| Mainnet activation | T+14 weeks |
| Stabilization complete | T+18 weeks |

---

## 10. References

- F-007 Audit Finding: No BFT Finality
- Tendermint BFT Paper (Buchman et al.)
- HotStuff Paper (Yin et al.)
- Consensus Safety Proof (TBD)
- Signature Aggregation Specification (TBD)

---

## 11. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Consensus Team | — | Pending |
| Governance | — | Pending |
