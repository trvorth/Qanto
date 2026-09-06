# QCP-018: Bridge Verifier Activation

**Status:** Proposed
**Created:** 2026-09-06
**Author:** Protocol Engineering
**Severity:** Critical (F-006)
**Category:** Bridge / Cross-Chain Security

---

## 1. Abstract

This proposal addresses **F-006 (Bridge Verifier Disabled)**, a critical finding from the Qanto protocol audit. The bridge verifier is currently disabled, rendering Layer-0 claims unverifiable and creating a trust assumption that undermines the security model of cross-chain operations. This proposal defines the activation of the bridge verifier with proper configuration, fail-closed behavior, and a clear trust model.

---

## 2. Current Behavior

| Property | Current Value |
|----------|---------------|
| Bridge verifier status | **DISABLED** |
| Layer-0 claim verification | None (trust-based) |
| Cross-chain message validation | Unverified |
| Bridge security model | Implicit trust in relayers |
| Failure mode | Fail-open (accepts all claims) |

**Risks:**
- Malicious relayers can forge cross-chain messages
- No cryptographic verification of Layer-0 state
- Bridge funds vulnerable to unauthorized minting/burning
- Cross-chain composability compromised
- Users have no guarantee of message authenticity

---

## 3. Proposed Fix: Bridge Verifier Activation

### 3.1 Verifier Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                    Bridge Verifier Stack                     │
├─────────────────────────────────────────────────────────────┤
│  Layer 0: Light Client Verification                          │
│  ┌─────────────┐  ┌─────────────┐  ┌─────────────┐         │
│  │  L0 Light   │  │  L0 Light   │  │  L0 Light   │         │
│  │  Client A   │  │  Client B   │  │  Client C   │         │
│  └──────┬──────┘  └──────┬──────┘  └──────┬──────┘         │
│         └─────────────────┼─────────────────┘               │
│                           ▼                                  │
│  Layer 1: Signature Aggregation (BFT Consensus)              │
│  ┌─────────────────────────────────────────────┐            │
│  │  Verifier Committee (21 validators)          │            │
│  │  Threshold: 2/3+1 (14 signatures)            │            │
│  └─────────────────────┬───────────────────────┘            │
│                        ▼                                     │
│  Layer 2: Proof Verification                                 │
│  ┌─────────────────────────────────────────────┐            │
│  │  Merkle Proof Verification                   │            │
│  │  State Root Validation                       │            │
│  │  Replay Protection (nonce tracking)          │            │
│  └─────────────────────┬───────────────────────┘            │
│                        ▼                                     │
│  Layer 3: Fail-Closed Gateway                                │
│  ┌─────────────────────────────────────────────┐            │
│  │  Verification FAILED → Transaction REJECTED  │            │
│  │  Verification PASSED → Transaction EXECUTED  │            │
│  └─────────────────────────────────────────────┘            │
└─────────────────────────────────────────────────────────────┘
```

### 3.2 Trust Model

| Component | Trust Assumption | Mitigation |
|-----------|-----------------|------------|
| Light Clients | Trusted initially, verified over time | Multi-client consensus, fraud proofs |
| Verifier Committee | 2/3 honest majority | Economic stake, slashing conditions |
| Relayers | Trustless | Cryptographic verification replaces trust |
| Layer-0 Consensus | Secured by its own validators | Light client tracks finality |

### 3.3 Verifier Committee Configuration

- **Committee size:** 21 validators
- **Threshold:** 14 signatures (2/3+1 BFT threshold)
- **Selection:** Top 21 validators by stake, refreshed every 1000 blocks
- **Slashing conditions:**
  - Signing invalid claim: 100% stake slashed
  - Double signing: 100% stake slashed
  - Unavailability (>10% blocks missed): Gradual stake burn

---

## 4. Security Analysis

### 4.1 Threat Model

| Threat | Likelihood | Impact | Mitigation |
|--------|-----------|--------|------------|
| Compromised relayer | High | Critical | Verifier rejects unverified claims |
| Verifier committee collusion | Low | Critical | 2/3+1 BFT threshold, high stake requirement |
| Light client fork | Medium | High | Multi-client consensus, fraud proofs |
| Replay attack | Medium | High | Nonce tracking, chain-specific message IDs |
| Denial of service | Medium | Medium | Committee rotation, fallback relayers |

### 4.2 Security Properties

1. **Safety:** Invalid claims cannot be accepted (BFT threshold)
2. **Liveness:** System continues if ≤1/3 validators are Byzantine
3. **Integrity:** All verified claims have cryptographic proof
4. **Availability:** Committee rotation prevents sustained DoS
5. **Accountability:** All signatures are traceable and slashable

### 4.3 Comparison: Before vs After

| Property | Before (Disabled) | After (Activated) |
|----------|-------------------|-------------------|
| Claim verification | None | BFT + Merkle proofs |
| Trust model | Trust relayers | Trust cryptography |
| Failure mode | Fail-open | Fail-closed |
| Economic security | None | Stake slashing |
| Cross-chain composability | Broken | Fully functional |

---

## 5. Fail-Closed Behavior

### 5.1 Failure Scenarios

| Scenario | Behavior | Recovery |
|----------|----------|----------|
| Insufficient signatures (<14) | Transaction rejected | Wait for more verifiers |
| Invalid Merkle proof | Transaction rejected | Investigate source chain |
| Replay detected | Transaction rejected | No action needed |
| Verifier committee offline | Bridge paused | Automatic committee rotation |
| Light client desync | Use fallback client | Resync light client |

### 5.2 Emergency Procedures

1. **Pause Bridge:** Protocol council multisig (5/7) can pause all bridge operations
2. **Rotate Committee:** Emergency rotation if >1/3 validators compromised
3. **Upgrade Verifier:** Governance can upgrade verifier logic with timelock
4. **Fallback Mode:** If all verifiers fail, bridge enters withdrawal-only mode

### 5.3 Fail-Closed Guarantees

- **No false positives:** Valid claims are never rejected (assuming honest majority)
- **No false negatives:** Invalid claims are never accepted (cryptographic guarantee)
- **Graceful degradation:** System pauses rather than accepting invalid state
- **Transparent failures:** All rejection reasons are logged and queryable

---

## 6. Migration Path

### Phase 1: Verifier Deployment (Weeks 1-3)
- [ ] Deploy verifier contracts to testnet
- [ ] Initialize verifier committee with testnet validators
- [ ] Configure light clients for supported Layer-0 chains
- [ ] Run verifier in observation mode (log only, no enforcement)

### Phase 2: Testnet Activation (Weeks 4-6)
- [ ] Enable fail-closed mode on testnet
- [ ] Process test cross-chain transactions
- [ ] Simulate Byzantine validator behavior
- [ ] Verify slashing conditions trigger correctly
- [ ] Test emergency pause and recovery procedures

### Phase 3: Security Audit (Weeks 7-9)
- [ ] External audit of verifier contracts
- [ ] Formal verification of BFT threshold logic
- [ ] Penetration testing of bridge endpoints
- [ ] Economic analysis of slashing conditions

### Phase 4: Governance Vote (Weeks 10-11)
- [ ] Submit activation proposal to governance
- [ ] 7-day discussion period
- [ ] 5-day voting period (requires 66% supermajority)
- [ ] 72-hour timelock before execution

### Phase 5: Mainnet Activation (Week 12)
- [ ] Deploy verifier contracts to mainnet
- [ ] Activate fail-closed mode
- [ ] Begin processing real cross-chain transactions
- [ ] Monitor verifier performance and adjust parameters

---

## 7. Test Plan

### 7.1 Unit Tests
- [ ] BFT threshold calculation (14/21)
- [ ] Merkle proof verification correctness
- [ ] Nonce tracking and replay detection
- [ ] Slashing condition triggers
- [ ] Committee rotation logic

### 7.2 Integration Tests
- [ ] End-to-end cross-chain message flow
- [ ] Multiple simultaneous cross-chain transactions
- [ ] Verifier committee with Byzantine nodes
- [ ] Light client sync and verification
- [ ] Emergency pause and recovery

### 7.3 Security Tests
- [ ] Attempt to forge cross-chain claims
- [ ] Simulate 1/3 Byzantine validators
- [ ] Replay attack from different chain
- [ ] Denial of service on verifier endpoints
- [ ] Light client fork detection

### 7.4 Chaos Testing
- [ ] Random validator failures during verification
- [ ] Network partitions between verifiers
- [ ] High load with 1000+ concurrent claims
- [ ] Corrupted light client state recovery

### 7.5 Testnet Validation
- [ ] 30-day testnet run with verifier active
- [ ] Process 10,000+ cross-chain transactions
- [ ] Simulate and recover from various failure modes
- [ ] Community testing with real assets

---

## 8. Configuration Parameters

| Parameter | Value | Governance Adjustable |
|-----------|-------|----------------------|
| Committee size | 21 | Yes (min: 7, max: 101) |
| Signature threshold | 2/3+1 | Derived from committee size |
| Rotation interval | 1000 blocks | Yes (min: 100, max: 10000) |
| Slashing percentage | 100% | Yes (min: 10%, max: 100%) |
| Pause quorum | 5/7 | Fixed (protocol council) |
| Timelock duration | 72 hours | Yes (min: 24h, max: 168h) |

---

## 9. Timeline Summary

| Milestone | Target Date |
|-----------|-------------|
| Testnet deployment | T+3 weeks |
| Testnet activation | T+6 weeks |
| Security audit complete | T+9 weeks |
| Governance vote | T+11 weeks |
| Mainnet activation | T+12 weeks |

---

## 10. References

- F-006 Audit Finding: Bridge Verifier Disabled
- Bridge Architecture Specification QBP-003
- BFT Consensus Paper (Lamport et al.)
- Light Client Protocol Specification (TBD)

---

## 11. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Bridge Team | — | Pending |
| Governance | — | Pending |
