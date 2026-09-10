# Qanto Governance Framework

> **Version:** 1.0.0  
> **Last Updated:** 2026-09-10  
> **Status:** Research codebase — not safe for testnet  
> **Related:** [QCP-015 On-Chain Treasury](../protocol_changes/QCP-015_OnChain_Treasury.md) | [Tokenomics](./TOKENOMICS.md) | [Qanto Architecture](../../ARCHITECTURE.md)

---

## Table of Contents

1. [Overview](#overview)
2. [QIP Process](#qip-process)
3. [Voting Mechanics](#voting-mechanics)
4. [Proposal Lifecycle](#proposal-lifecycle)
5. [Emergency Procedures](#emergency-procedures)
6. [Treasury Management and Grants](#treasury-management-and-grants)
7. [Chain Upgrades and Hard Fork Coordination](#chain-upgrades-and-hard-fork-coordination)
8. [Governance Security](#governance-security)
9. [Glossary](#glossary)

---

## Overview

Qanto governance is designed to be **decentralized**, **transparent**, and **upgradeable** while maintaining security and preventing capture by any single stakeholder group. The framework balances the interests of validators, token holders, developers, and the broader community through a multi-layered governance system.

### Governance Principles

| Principle | Description |
|-----------|-------------|
| **Decentralized Control** | No single entity can unilaterally change protocol rules |
| **Transparent Process** | All proposals, votes, and executions are on-chain and auditable |
| **Informed Voting** | Voters have access to impact analysis and expert reviews |
| **Gradual Upgrade** | Changes follow a phased rollout with community feedback |
| **Emergency Preparedness** | Rapid response capability for critical security incidents |
| **Accountability** | Governance participants are accountable to the community |

### Governance Layers

```
┌─────────────────────────────────────────────────────────────────┐
│  LAYER 4: Emergency Multisig                                    │
│  - Critical security patches (48-hour timelock)                 │
│  - 5/7 multisig threshold                                       │
├─────────────────────────────────────────────────────────────────┤
│  LAYER 3: On-Chain Governance (QantoGovernor)                   │
│  - Protocol parameter changes                                   │
│  - Treasury disbursements                                       │
│  - Token-holder voting                                          │
├─────────────────────────────────────────────────────────────────┤
│  LAYER 2: Validator Governance                                  │
│  - Block production parameters                                  │
│  - Finality gadget settings                                     │
│  - Stake-weighted voting                                        │
├─────────────────────────────────────────────────────────────────┤
│  LAYER 1: Off-Chain Signaling                                   │
│  - QIP discussions                                              │
│  - Community sentiment                                          │
│  - Informal polling                                             │
└─────────────────────────────────────────────────────────────────┘
```

---

## QIP Process

### QIP Types

| Type | Description | Approval Threshold |
|-------------|-------------|-------------------|
| **Consensus** | Changes to consensus rules, monetary policy, cryptography | 2/3 validators + 2/3 token holders |
| **Protocol** | Network parameters, fee structure, staking rules | 2/3 token holders |
| **Treasury** | Fund allocation, grants, investments | Simple majority + quorum |
| **Informational** | Standards, guidelines, best practices | No binding vote |

### QIP Format

```markdown
# QIP-XXX: [Title]

**Author:** [Name <email>]
**Status:** Draft | Under Review | Accepted | Rejected | Implemented
**Type:** Consensus | Protocol | Treasury | Informational
**Created:** YYYY-MM-DD
**Updated:** YYYY-MM-DD

## Summary
One-paragraph description of the proposed change.

## Motivation
Why is this change needed? What problem does it solve?

## Specification
Technical details of the proposed change.

## Rationale
Why this approach? What alternatives were considered?

## Backward Compatibility
How does this affect existing systems? Migration plan?

## Security Considerations
What are the risks? How are they mitigated?

## Implementation
Who will implement this? Timeline?

## References
Related proposals, research, or documentation.
```

### QIP Numbering

- QIP numbers are sequential starting from 001
- Draft QIPs use the `Draft-` prefix (e.g., `Draft-QIP-022`)
- Withdrawn QIPs retain their number but are marked `Withdrawn`
- Superseded QIPs reference their replacement

---

## Voting Mechanics

### Validator Voting

Validators participate in consensus-layer governance through **stake-weighted voting**.

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| Voting Power | Proportional to staked QNTO | Economic alignment |
| Voting Period | 1,000 blocks (~1 week) | Sufficient deliberation time |
| Quorum | 33% of staked supply | Prevent minority rule |
| Approval Threshold | 2/3+1 of participating votes | Supermajority for consensus changes |
| Abstention | Counts toward quorum only | Neutral participation |

### Token-Holder Voting

Token holders participate in protocol-layer governance through **token-weighted voting**.

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| Voting Power | 1 QNTO = 1 vote | Direct democratic representation |
| Voting Period | 2,000 blocks (~2 weeks) | Broader participation window |
| Quorum | 10% of circulating supply | Lower barrier than validator vote |
| Approval Threshold | Simple majority (50%+1) | For protocol/treasury proposals |
| Snapshot Block | Voting power determined at proposal submission | Prevent flash-loan manipulation |

### Delegation

Token holders can delegate their voting power to representatives:

| Rule | Description |
|------|-------------|
| **Delegation Type** | Liquid democracy — delegate can be changed anytime |
| **Delegation Scope** | Can delegate to different representatives per proposal |
| **Self-Delegation** | Validators automatically delegate to themselves |
| **Delegation Limits** | No maximum delegation amount |
| **Delegation Tax** | None |

### Vote Weighting Formula

For a voter with stake `s` and performance score `p` (for validator votes):

```
vote_weight = s × (0.1 + 0.9 × p)  // p ∈ [0, 1]
```

This ensures validators with higher performance scores have proportionally more influence, while maintaining a baseline voice for all staked participants.

---

## Proposal Lifecycle

### Stage 1: Draft (Off-Chain)

```
┌─────────────────────────────────────────────────────────────┐
│  DRAFT                                                      │
│  - Author writes QIP using standard template                │
│  - Community discussion on forums/Discord                   │
│  - Informal sentiment polling                               │
│  - Iterative refinement based on feedback                   │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
```

**Duration:** Unlimited (as long as needed for community consensus)

**Requirements:**
- At least 2 community members as co-signers
- Security review for consensus-type proposals
- Economic analysis for monetary policy changes

### Stage 2: Under Review (On-Chain Submission)

```
┌─────────────────────────────────────────────────────────────┐
│  UNDER REVIEW                                               │
│  - Proposal submitted to QantoGovernor contract             │
│  - Deposit required (anti-spam): 1,000 QNTO                 │
│  - 7-day review period for security assessment              │
│  - Formal impact analysis published                         │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
```

**Duration:** 7 days

**Requirements:**
- Proposal deposit returned if proposal reaches quorum
- Security council review for emergency-adjacent changes
- Technical specification finalized

### Stage 3: Voting (On-Chain)

```
┌─────────────────────────────────────────────────────────────┐
│  VOTING                                                     │
│  - Token holders cast votes                                 │
│  - Validators cast stake-weighted votes                     │
│  - Vote delegation active                                   │
│  - Real-time vote tallies visible                           │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
```

**Duration:** 1,000–2,000 blocks (1–2 weeks)

**Requirements:**
- Quorum must be reached for vote to be valid
- Both validator and token-holder votes counted (for consensus changes)
- Voting power snapshotted at proposal submission

### Stage 4: Timelock (Waiting Period)

```
┌─────────────────────────────────────────────────────────────┐
│  TIMELOCK                                                   │
│  - 48-hour delay for standard proposals                     │
│  - 7-day delay for treasury disbursements                   │
│  - Community can verify execution payload                   │
│  - Last-minute objections can trigger review                │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
```

**Duration:** 48 hours to 7 days (depending on proposal type)

**Purpose:**
- Allow users to exit if they disagree with approved proposals
- Provide time for security review of execution code
- Prevent flash-loan governance attacks

### Stage 5: Execution (Implementation)

```
┌─────────────────────────────────────────────────────────────┐
│  EXECUTION                                                  │
│  - Proposal automatically executed via QantoTimelock        │
│  - Changes take effect at specified activation block        │
│  - Multi-sig required for manual execution                  │
│  - Success/failure logged on-chain                          │
└─────────────────────────────────────────────────────────────┘
```

**Requirements:**
- Timelock contract verifies approval status
- Execution payload matches approved specification
- Automatic rollback on execution failure

### Stage 6: Post-Implementation Review

```
┌─────────────────────────────────────────────────────────────┐
│  POST-IMPLEMENTATION                                        │
│  - 30-day monitoring period                                 │
│  - Impact assessment published                              │
│  - Community feedback collected                             │
│  - Proposal marked as Implemented or Reverted               │
└─────────────────────────────────────────────────────────────┘
```

---

## Emergency Procedures

### Security Council

A 7-member Security Council is elected by token holders to handle emergency situations:

| Role | Responsibility |
|------|----------------|
| **Pause Protocol** | Can trigger emergency pause (requires 5/7 signatures) |
| **Fast-Track Patches** | Can bypass standard timelock for critical fixes |
| **Post-Incident Review** | Publishes incident report within 48 hours |
| **Council Elections** | Members serve 6-month terms, staggered |

### Emergency Response Levels

| Level | Trigger | Response Time | Authority |
|-------|---------|---------------|-----------|
| **SEV-1** | Funds at risk, active exploit | 15 minutes | Security Council (5/7) |
| **SEV-2** | Degraded service, no funds at risk | 1 hour | Protocol Lead + 2 Council members |
| **SEV-3** | Minor issues, workarounds available | 24 hours | Protocol Engineering Team |
| **SEV-4** | Cosmetic, documentation issues | 72 hours | Community contributors |

### Emergency Multisig

For SEV-1 incidents, a 5/7 multisig can execute:

1. **Protocol Pause**: Halt block production (does not affect existing state)
2. **Patch Deployment**: Deploy pre-approved security patches
3. **Fund Recovery**: Move funds from compromised contracts to recovery vault

### Emergency Proposal Fast-Track

```
Standard:  Draft → Review → Vote → Timelock → Execute  (weeks)
Emergency: Draft → Review → Execute                      (hours)

Requirements:
- 5/7 Security Council approval
- Public justification within 1 hour
- Community ratification vote within 7 days
- Automatic expiration if not ratified
```

### Post-Emergency Process

1. **Incident Report**: Published within 48 hours
2. **Root Cause Analysis**: Detailed technical analysis
3. **Remediation Plan**: Steps to prevent recurrence
4. **Compensation**: Treasury funds used to compensate affected users (if applicable)

---

## Treasury Management and Grants

### Treasury Address

```
qanto1treasury000000000000000000000000000000000
```

### Treasury Revenue

| Source | Allocation | Trigger |
|--------|------------|---------|
| Block Rewards | 10% of block reward | Every block (QCP-015) |
| Fee Revenue | 20% of transaction fees | Every block |
| Slashing Penalties | 50% of slashed funds | On slashing event |
| State Rent | 10% of pruned rent | On pruning event |

### Grant Programs

| Program | Allocation | Focus Area |
|---------|------------|------------|
| **Security Bounties** | 30% | Bug bounties, audit funding |
| **Developer Grants** | 25% | Core protocol development |
| **Ecosystem Grants** | 20% | dApp development, integrations |
| **Research Grants** | 15% | Cryptography, consensus research |
| **Community Grants** | 10% | Education, events, content |

### Grant Application Process

1. **Application**: Submit grant proposal via governance portal
2. **Review**: Technical committee evaluates merit and feasibility
3. **Community Feedback**: 14-day public comment period
4. **Governance Vote**: Token holders vote on funding allocation
5. **Milestone-Based Disbursement**: Funds released upon milestone completion

### Grant Tiers

| Tier | Amount | Requirements |
|------|--------|--------------|
| **Micro** | < 10,000 QNTO | Simplified application, committee approval |
| **Small** | 10,000–100,000 QNTO | Full application, community review |
| **Medium** | 100,000–1,000,000 QNTO | Governance vote, milestone disbursement |
| **Large** | > 1,000,000 QNTO | Extended review, quarterly reporting |

---

## Chain Upgrades and Hard Fork Coordination

### Fork Types

| Type | Description | Coordination Required |
|------|-------------|----------------------|
| **Soft Fork** | Backward-compatible rule tightening | Miner/validator signaling |
| **Hard Fork** | Non-backward-compatible change | Full network coordination |
| **Contentious Fork** | Disputed change with competing visions | Community consensus building |

### Hard Fork Coordination Process

#### Phase 1: Proposal (T-90 days)
- QIP submitted with detailed specification
- Security audit completed
- Economic impact analysis published

#### Phase 2: Testing (T-60 days)
- Changes deployed to testnet
- Integration testing by ecosystem partners
- Bug bounty program active

#### Phase 3: Signaling (T-30 days)
- Miners/validators signal readiness
- Minimum 80% signaling threshold required
- Contingency plan for non-upgraded nodes

#### Phase 4: Activation (T-0)
- Fork activates at predetermined block height
- Network monitoring intensified
- Rollback plan ready if critical issues arise

### Upgrade Communication

| Channel | Purpose | Audience |
|---------|---------|----------|
| **Discord #announcements** | Official upgrade announcements | All community members |
| **GitHub Release** | Technical release notes | Developers, validators |
| **Twitter/X** | Public awareness | Broader ecosystem |
| **Email Newsletter** | Detailed upgrade instructions | Validators, exchanges |

### Non-Contentious Fork Governance

For non-contentious upgrades (bug fixes, optimizations):

1. **Proposal**: Simple QIP with technical specification
2. **Review**: 7-day security review
3. **Signaling**: 14-day miner/validator signaling period
4. **Activation**: Automatic activation if 80% threshold met

### Contentious Fork Protocol

For contentious changes with significant community disagreement:

1. **Extended Discussion**: 30-day minimum discussion period
2. **Multiple Proposals**: Competing proposals can be submitted
3. **Preference Voting**: Ranked-choice voting to identify consensus
4. **Cooling Period**: 14-day delay before activation
5. **Opt-In Mechanism**: Nodes can choose which fork to follow

---

## Governance Security

### Attack Vectors and Mitigations

| Attack Vector | Description | Mitigation |
|---------------|-------------|------------|
| **Flash Loan Voting** | Borrow votes, pass proposal, return tokens | Snapshot block prevents flash loans |
| **Governance Capture** | Single entity accumulates majority | Delegation, quadratic voting (future) |
| **Vote Buying** | Bribers compensate voters | Secret ballot (future), social slashing |
| **Proposal Spam** | Flood governance with proposals | Deposit requirement, review period |
| **Timelock Bypass** | Execute proposal before timelock | Enforced by smart contract |

### Governance Contract Security

| Security Measure | Description |
|------------------|-------------|
| **Timelock Enforcement** | All executions delayed by minimum 48 hours |
| **Pause Mechanism** | Emergency pause by Security Council |
| **Upgradeability** | Governance contracts upgradeable via governance vote |
| **Formal Verification** | Core governance logic formally verified |
| **Audit Trail** | All governance actions permanently logged |

### Governance Parameters

| Parameter | Current Value | Range | Description |
|-----------|---------------|-------|-------------|
| Voting Period | 2,000 blocks | 1,000–10,000 | Duration of voting phase |
| Proposal Deposit | 1,000 QNTO | 100–10,000 | Anti-spam deposit |
| Quorum | 10% | 5%–25% | Minimum participation |
| Timelock | 48 hours | 24–168 hours | Execution delay |
| Security Council | 7 members | 5–9 | Emergency response |

---

## Glossary

| Term | Definition |
|------|------------|
| QIP | Qanto Improvement Proposal |
| QCP | Qanto Change Proposal |
| QantoGovernor | On-chain governance contract |
| QantoTimelock | Timelock execution contract |
| Liquid Democracy | Delegatable voting system |
| Quorum | Minimum participation threshold |
| Supermajority | 2/3+1 approval threshold |
| Timelock | Mandatory delay before execution |
| Security Council | Elected emergency response committee |
| Snapshot Block | Block at which voting power is determined |
| Soft Fork | Backward-compatible protocol change |
| Hard Fork | Non-backward-compatible protocol change |

---

*Related: [QCP-023 On-Chain Governance Activation](../protocol_changes/QCP-023_Onchain_Governance.md) | [QCP-015 On-Chain Treasury](../protocol_changes/QCP-015_OnChain_Treasury.md) | [Tokenomics](./TOKENOMICS.md) | [Security Best Practices](./SECURITY_BEST_PRACTICES.md)*
