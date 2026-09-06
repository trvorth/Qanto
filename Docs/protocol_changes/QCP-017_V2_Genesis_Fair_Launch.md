# QCP-017: V2 Genesis Fair Launch

**Status:** Proposed
**Created:** 2026-09-06
**Author:** Protocol Engineering
**Severity:** Critical (F-002)
**Category:** Consensus / Tokenomics

---

## 1. Abstract

This proposal addresses **F-002 (V1 100% Genesis Prefund)**, a critical finding from the Qanto protocol audit. The current V1 genesis state prefunds 100% of the token supply at launch, eliminating any issuance-based security budget and concentrating initial token distribution. This proposal defines the migration path to **V2 Genesis with Fair Launch Distribution**, introducing a transparent, issuance-based security model with broad initial distribution.

---

## 2. Current Behavior (V1)

| Property | V1 Value |
|----------|----------|
| Genesis prefund | 100% of total supply |
| Issuance-based security budget | None |
| Initial distribution | Concentrated (team/insiders) |
| Validator incentives | No native issuance |
| Decentralization at launch | Low |

**Risks:**
- No ongoing security budget funded by issuance
- Centralized token distribution at genesis
- No mechanism to incentivize decentralized validator set growth
- Community perception of unfair launch

---

## 3. Proposed Fix: V2 Genesis Fair Launch

### 3.1 Design Principles

1. **Fair Distribution:** No single entity controls >5% of genesis supply
2. **Issuance-Based Security:** Ongoing block rewards fund validator incentives
3. **Transparent Allocation:** All genesis allocations are publicly auditable
4. **Gradual Decentralization:** Vesting schedules prevent concentration
5. **Backward Compatibility:** Existing balances preserved during migration

### 3.2 V2 Genesis Allocation

| Allocation | Percentage | Vesting | Purpose |
|------------|------------|---------|---------|
| Community Airdrop | 30% | 100% at genesis | Broad distribution to participants |
| Validator Rewards Pool | 25% | 10-year linear issuance | Security budget |
| Ecosystem Fund | 20% | 4-year vesting, 1-year cliff | Grants, development, partnerships |
| Team & Contributors | 15% | 4-year vesting, 1-year cliff | Core team alignment |
| Treasury | 10% | Governance-controlled | Protocol-owned liquidity, operations |

### 3.3 Issuance Schedule

- **Initial annual issuance rate:** 3% of circulating supply
- **Decay mechanism:** 10% reduction every 2 years (similar to Bitcoin halving but smoother)
- **Minimum issuance floor:** 0.5% annually (ensures perpetual security budget)
- **Governance adjustable:** Rate can be modified via on-chain governance within bounds [0.5%, 5%]

---

## 4. Migration Path

### Phase 1: Preparation (Weeks 1-4)
- [ ] Deploy V2 genesis configuration to testnet
- [ ] Implement snapshot mechanism for V1 balances
- [ ] Build migration contract with balance preservation
- [ ] Security audit of migration contract
- [ ] Community education and documentation

### Phase 2: Testnet Migration (Weeks 5-8)
- [ ] Execute full migration on testnet
- [ ] Verify all V1 balances correctly mapped to V2
- [ ] Test issuance schedule activation
- [ ] Run validator set through 10,000 blocks
- [ ] Stress test migration contract with edge cases

### Phase 3: Governance Vote (Weeks 9-10)
- [ ] Submit migration proposal to governance
- [ ] 7-day discussion period
- [ ] 5-day voting period (requires 66% supermajority)
- [ ] 48-hour timelock before execution

### Phase 4: Mainnet Migration (Week 11)
- [ ] Execute migration at predetermined block height
- [ ] V1 state frozen and archived
- [ ] V2 genesis activated with fair launch distribution
- [ ] Issuance schedule begins
- [ ] Validator set transitions to new reward model

### Phase 5: Post-Migration (Weeks 12-16)
- [ ] Monitor issuance distribution accuracy
- [ ] Verify validator participation rates
- [ ] Audit first 4 weeks of V2 block production
- [ ] Publish transparency report

---

## 5. Rollback Strategy

### 5.1 Rollback Triggers

Rollback is authorized if any of the following occur within the first 30 days post-migration:
- >5% of total supply is unaccounted for
- Consensus failure lasting >2 hours
- Critical vulnerability discovered in migration contract
- Governance vote to rollback (simple majority)

### 5.2 Rollback Procedure

1. **Emergency Pause:** Protocol council can pause new block production (multisig 5/7)
2. **State Reversion:** V1 state snapshot restored from archived data
3. **Balance Recovery:** All balances revert to pre-migration state
4. **Investigation:** Root cause analysis published within 72 hours
5. **Re-migration:** New proposal required after fixes

### 5.3 Rollback Safeguards

- V1 state snapshot stored in 3 independent locations (IPFS, Arweave, centralized archive)
- Migration contract includes self-destruct mechanism for emergency use
- Maximum rollback window: 30 days (after which migration is considered final)

---

## 6. Test Plan

### 6.1 Unit Tests
- [ ] Genesis allocation percentages sum to 100%
- [ ] Vesting schedule calculations correct for all tranches
- [ ] Issuance rate decay formula verified
- [ ] Balance preservation: V1 balance → V2 balance mapping
- [ ] Governance parameter bounds enforcement

### 6.2 Integration Tests
- [ ] Full migration flow on local testnet (1000 blocks)
- [ ] Validator reward distribution accuracy
- [ ] Vesting unlock at correct block heights
- [ ] Governance vote execution for parameter changes
- [ ] Edge cases: zero-balance accounts, contract accounts, locked tokens

### 6.3 Security Tests
- [ ] Reentrancy on migration contract
- [ ] Integer overflow on issuance calculations
- [ ] Access control on governance parameters
- [ ] Front-running protection on airdrop claims
- [ ] Snapshot manipulation resistance

### 6.4 Economic Simulation
- [ ] 5-year token supply projection
- [ ] Validator profitability under various stake distributions
- [ ] Inflation impact on token holders
- [ ] Comparison with V1 economic model

### 6.5 Testnet Validation
- [ ] 30-day testnet run with V2 genesis
- [ ] Community participation in testnet airdrop
- [ ] Validator onboarding and reward verification
- [ ] Load testing with production-like transaction volume

---

## 7. Security Considerations

| Threat | Mitigation |
|--------|------------|
| Snapshot manipulation | Multi-source balance verification, Merkle proofs |
| Vesting exploit | Time-locked contracts, no early unlock |
| Issuance manipulation | Governance bounds, timelock on parameter changes |
| Migration contract bug | Formal verification, multiple audits |
| Governance attack | High quorum requirements, timelock |

---

## 8. Timeline Summary

| Milestone | Target Date |
|-----------|-------------|
| Testnet deployment | T+4 weeks |
| Testnet migration complete | T+8 weeks |
| Governance vote | T+10 weeks |
| Mainnet migration | T+11 weeks |
| Post-migration monitoring complete | T+16 weeks |

---

## 9. References

- F-002 Audit Finding: V1 100% Genesis Prefund
- Qanto Tokenomics Paper v2.0 (pending)
- Governance Framework QGP-001
- Migration Contract Specification (TBD)

---

## 10. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Governance | — | Pending |
