# QCP-023: On-Chain Governance Activation

**Status:** Phase-1 wiring IMPLEMENTED (advisory rule governance live-behind-height-sentinel); full Demos contract design (§3-§9) remains the Phase-1..3 plan below
**Created:** 2026-09-10
**Phase-1 wiring recorded:** 2026-12-12
**Author:** Protocol Engineering & Security Team
**Category:** Governance / Protocol
**Supersedes:** QCP-015 (On-Chain Treasury partial overlap)

---

## 0. Phase-1 implementation status (2026-12-12)

TODO §4.4 recorded the governance machinery as VERIFIED DEAD: the tx kinds
(`TransactionKind::Proposal`/`Vote`), the RPC intake decoder (magic-receiver
convention, `node.rs`), and the handlers (`QantoDAG::process_proposal` /
`process_vote`) existed, but **zero production call sites** dispatched the
handlers, so no vote could ever reach the tally. The Phase-1 wiring closes that
gap following the QCP-021 delegation precedent:

| Piece | Location | Behavior |
|---|---|---|
| Activation sentinel | `governance_tx.rs` `GOVERNANCE_ACTIVATION_HEIGHT = 8_000` | Blocks below the gate reject both kinds (historical replay byte-identical); at/above they are admitted after fail-closed shape validation |
| Accept-path carve-out | `qantodag.rs` `is_valid_block` non-transfer gate | Delegate-style carve-out — a missing one here halts the chain exactly AT the activation height (live-caught for delegation, QCP-021) |
| Second validation path | `qantodag.rs` V2 block validation | SAME carve-out — both validation paths must agree or a block valid on one dies on the other |
| Producer holding | `qantodag.rs` candidate filter | Proposal/Vote txs are HELD below the gate (mirrors the Delegate hold) |
| Shape validation | `governance_tx.rs::validate_governance_tx_shape` | PURE function of (tx, height): sink target, positive dust, payload metadata, UpdateRule field completeness. Deliberately does NOT read the in-memory proposal map (consensus purity — a validity rule reading node-local mutable state would let two nodes accept different blocks for the same height) |
| Apply dispatch | `qantodag.rs::add_block` post-commit | Proposal → `process_proposal`, Vote → `process_vote`; handler failures are logged, never fatal (effects are advisory) |
| Atomic persistence | block's durable batch, `GOVTX:<height>:<index>:<txid>` keys | Raw governance txs persist atomically with the applying block — pure function of the block |
| Boot replay | `node.rs` startup, after the delegation restore | Replays persisted governance txs through the SAME handlers the live path uses — one code path, no divergence; replay failures logged and skipped (advisory state only) |
| Governance-purity hardening | `consensus.rs::validate_proof_of_stake` | Previously read the governance-mutable `min_validator_stake` epoch rule — a consensus-path reader of node-local mutable governance state, the same defect class as the 2026-11-05 `base_block_subsidy` fix. Now reads the same pure constant the live leader schedule uses |

**Honest scope limits (recorded, not hidden):**

1. The wired system is **stake-weighted advisory rule governance** through the
   SAGA tally (`tally_proposals`, whitelist + `[min, max]` bounds at tally
   time). It is NOT the full Demos design in §3-§9: no governor contract, no
   timelock, no snapshot-at-creation voting power, no security council. Those
   remain the Phase-1..3 plan (§10) with their own approvals.
2. The enactment bar is the `proposal_vote_threshold` rule (stake-weighted
   `votes_for >= threshold`; default 100 QAN, governance-mutable within
   `[10, 1000]`). There is NO quorum-vs-total-supply check and NO
   approval-percentage check — the treasury constants
   (`PROPOSAL_QUORUM_PERCENT`, `PROPOSAL_APPROVAL_THRESHOLD`) are not yet
   consulted by the tally, and `PalletSaga` has no reliable total-stake source
   to compute a quorum against. Blast radius is bounded because every mutable
   rule is non-consensus-visible (the whitelist excludes them deliberately),
   but the low default bar is a real weakness for anything beyond advisory
   rules.
3. Handler failures post-commit (e.g. proposer stake dropping below threshold
   between admission and apply) skip the effect with a logged warning; the tx's
   sink dust still moved. Accounting wart, not a safety issue.
4. Activation of the 8,000 gate on any REAL network is itself a governance
   decision (this document, §14 approvals still Pending).
5. **Activation blocker for the on-chain contracts (§3-§9):** `QANTO.sol` is a
   plain ERC20 (Burnable/Pausable) and implements NO `IVotes` (no checkpoints,
   no delegation), so `QantoGovernor` cannot be wired to QNTO as deployed.
   The contracts are implemented and Foundry-tested (`test/foundry/
   QantoGovernor.t.sol`, 17 tests; suite 94/94; commit `7bfb3be`) against a
   mock votes token; before any activation a votes-capable QNTO (or wrapper)
   must ship, the Timelock `minDelay` must be set in seconds (spec's 2,880
   blocks ≈ 172,800s at 60s blocks), and the security council must be granted
   `CANCELLER_ROLE`. All three are deployment/§14 decisions, not code gaps.

---

## 1. Abstract

This document defines the **Qanto On-Chain Governance System** (codename: Demos), a comprehensive framework for decentralized protocol governance. The system includes a governance contract (`QantoGovernor`), a timelock executor (`QantoTimelock`), voting token mechanics, delegation rules, and emergency procedures. Demos enables token holders and validators to propose, debate, vote on, and execute protocol changes in a transparent and secure manner.

---

## 2. Motivation

### 2.1 Decentralization Imperative

Qanto's long-term vision is a fully decentralized protocol governed by its community. Currently, protocol changes require manual coordination and trust in the core team. On-chain governance replaces this with:

- **Transparent voting**: All votes recorded on-chain, auditable by anyone
- **Programmatic execution**: Approved proposals execute automatically
- **Decentralized control**: No single entity can unilaterally change the protocol
- **Incentive alignment**: Governance power proportional to economic stake

### 2.2 Current Limitations

| Limitation | Impact | Solution |
|------------|--------|----------|
| No on-chain voting | Off-chain coordination required | QantoGovernor contract |
| No proposal lifecycle | Ad-hoc decision making | Formal proposal states |
| No timelock | Instant execution risk | QantoTimelock contract |
| No delegation | Low participation | Liquid democracy mechanism |
| No emergency procedures | Slow response to security issues | Security Council + fast-track |

### 2.3 Design Goals

| Goal | Description |
|------|-------------|
| **Security** | Prevent governance attacks (flash loans, vote buying, capture) |
| **Accessibility** | Low barrier to participation for all token holders |
| **Efficiency** | Timely decision-making without sacrificing deliberation |
| **Upgradeability** | Governance system itself can be upgraded |
| **Transparency** | All actions visible and verifiable on-chain |

---

## 3. Governance Contract Specification

### 3.1 Architecture Overview

```
┌─────────────────────────────────────────────────────────────────┐
│                   Qanto Governance System                        │
│                                                                  │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │                  QantoGovernor                             │  │
│  │  - Proposal creation and management                        │  │
│  │  - Vote recording and tallying                             │  │
│  │  - Quorum and threshold verification                       │  │
│  │  - Proposal state machine                                  │  │
│  │  - Integration with QantoTimelock                          │  │
│  └───────────────────────────────────────────────────────────┘  │
│                              │                                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │                  QantoTimelock                             │  │
│  │  - Queue approved proposals                                │  │
│  │  - Enforce delay period                                    │  │
│  │  - Execute proposal operations                             │  │
│  │  - Emergency cancel capability                             │  │
│  └───────────────────────────────────────────────────────────┘  │
│                              │                                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │                  QantoToken (Voting Token)                 │  │
│  │  - Voting power calculation                                │  │
│  │  - Delegation tracking                                     │  │
│  │  - Snapshot management                                     │  │
│  └───────────────────────────────────────────────────────────┘  │
│                              │                                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │                  SecurityCouncil                           │  │
│  │  - Emergency pause                                         │  │
│  │  - Fast-track proposals                                    │  │
│  │  - Veto capability                                         │  │
│  └───────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────┘
```

### 3.2 QantoGovernor Contract

#### 3.2.1 State Variables

```rust
pub struct Governor {
    /// Proposal ID counter
    proposal_count: u64,
    
    /// Proposal ID → Proposal
    proposals: HashMap<u64, Proposal>,
    
    /// Proposal ID → Voter Address → Vote Receipt
    votes: HashMap<u64, HashMap<Address, VoteReceipt>>,
    
    /// Proposal ID → Operation ID → Execution status
    executions: HashMap<u64, HashMap<u64, bool>>,
    
    /// Governance parameters
    voting_delay: u64,          // Blocks between proposal and voting start
    voting_period: u64,         // Blocks for voting duration
    proposal_threshold: u128,   // Minimum stake to submit proposal
    quorum_numerator: u64,      // Quorum = total_supply * numerator / denominator
    quorum_denominator: u64,
    timelock_delay: u64,        // Blocks between approval and execution
    
    /// Voting token contract
    token: Address,
    
    /// Timelock contract
    timelock: Address,
    
    /// Security council
    security_council: Address,
}
```

#### 3.2.2 Proposal Structure

```rust
pub struct Proposal {
    /// Unique proposal ID
    pub id: u64,
    
    /// Proposal creator
    pub proposer: Address,
    
    /// Target contracts for execution
    pub targets: Vec<Address>,
    
    /// ETH values for each target
    pub values: Vec<u128>,
    
    /// Calldata for each target
    pub calldatas: Vec<Vec<u8>>,
    
    /// Human-readable description
    pub description: String,
    
    /// Block number when proposal created
    pub creation_block: u64,
    
    /// Block number when voting ends
    pub end_block: u64,
    
    /// Vote tallies
    pub for_votes: u128,
    pub against_votes: u128,
    pub abstain_votes: u128,
    
    /// Proposal state
    pub state: ProposalState,
}

pub enum ProposalState {
    Pending,        // Created, waiting for voting delay
    Active,         // Voting open
    Canceled,       // Canceled by proposer or below threshold
    Defeated,       // Voting ended, did not pass
    Succeeded,      // Voting ended, passed, waiting for timelock
    Queued,         // In timelock queue
    Expired,        // Timelock period expired without execution
    Executed,       // Successfully executed
}
```

#### 3.2.3 Vote Receipt

```rust
pub struct VoteReceipt {
    /// Whether voter has voted
    pub has_voted: bool,
    /// Vote choice
    pub support: VoteType,
    /// Voting power at snapshot
    pub weight: u128,
}

pub enum VoteType {
    Against = 0,
    For = 1,
    Abstain = 2,
}
```

### 3.3 Proposal Lifecycle Functions

```rust
/// Create a new proposal
/// Requires: proposer stake >= proposal_threshold
fn propose(
    &mut self,
    targets: Vec<Address>,
    values: Vec<u128>,
    calldatas: Vec<Vec<u8>>,
    description: String,
) -> Result<u64, GovernorError>;

/// Cast a vote on an active proposal
/// Voting power determined by snapshot at proposal creation
fn cast_vote(
    &mut self,
    proposal_id: u64,
    support: VoteType,
) -> Result<(), GovernorError>;

/// Queue proposal into timelock for execution
/// Requires: proposal state == Succeeded
fn queue(&mut self, proposal_id: u64) -> Result<(), GovernorError>;

/// Execute a queued proposal
/// Requires: proposal state == Queued AND timelock expired
fn execute(&mut self, proposal_id: u64) -> Result<(), GovernorError>;

/// Cancel a proposal (proposer or governance only)
fn cancel(&mut self, proposal_id: u64) -> Result<(), GovernorError>;

/// Get the current state of a proposal
fn state(&self, proposal_id: u64) -> ProposalState;

/// Get the voting power of an address at a given block
fn get_votes(&self, account: Address, block: u64) -> u128;
```

---

## 4. Voting Token Mechanics

### 4.1 Power Calculation

Voting power is determined by the **balance at proposal creation block**, not at voting time. This prevents flash-loan-based governance attacks.

```rust
fn get_votes(account: Address, block: u64) -> u128 {
    // Get balance at historical block
    let balance = token.balance_of_at(account, block);
    
    // Apply delegation multiplier
    let delegated = delegation.get_delegated_power(account, block);
    
    balance + delegated
}
```

### 4.2 Snapshot Mechanism

| Property | Implementation |
|----------|----------------|
| **Snapshot Block** | Block at which proposal is created |
| **Balance Lookup** | Historical balance query via Merkle proof |
| **Delegation Lookup** | Historical delegation state |
| **Power Decay** | None (full power for entire voting period) |

### 4.3 Anti-Manipulation Measures

| Attack Vector | Mitigation |
|---------------|------------|
| Flash loan voting | Snapshot at proposal creation, not voting time |
| Vote buying | Secret ballot (future), social slashing |
| Governance capture | Delegation, quadratic voting (future) |
| Proposal spam | Proposal threshold (10,000 QNTO stake) |
| Sybil attacks | Stake-weighted voting, no per-address bonus |

---

## 5. Delegation and Quorum Rules

### 5.1 Delegation Mechanism

```rust
pub struct Delegation {
    /// Delegator → Delegate
    delegations: HashMap<Address, Address>,
    
    /// Delegate → Total delegated power
    delegate_power: HashMap<Address, u128>,
}

/// Delegate voting power to another address
fn delegate(&mut self, delegatee: Address) {
    let delegator = caller();
    let power = token.balance_of(delegator);
    
    // Remove from previous delegate (if any)
    if let Some(prev) = self.delegations.get(&delegator) {
        self.delegate_power[prev] -= power;
    }
    
    // Add to new delegate
    self.delegations.insert(delegator, delegatee);
    self.delegate_power[delegatee] += power;
}

/// Undelegate (reclaim voting power)
fn undelegate(&mut self) {
    let delegator = caller();
    if let Some(prev) = self.delegations.remove(&delegator) {
        let power = token.balance_of(delegator);
        self.delegate_power[prev] -= power;
    }
}
```

### 5.2 Delegation Types

| Type | Description | Use Case |
|------|-------------|----------|
| **Full Delegation** | All voting power delegated | Trusted delegate |
| **Partial Delegation** | Specific amount delegated | Risk management |
| **Time-Locked Delegation** | Delegation expires automatically | Temporary delegation |
| **Conditional Delegation** | Delegated only for specific proposal types | Issue-specific delegation |

### 5.3 Quorum Rules

| Proposal Type | Quorum Requirement | Approval Threshold |
|---------------|--------------------|--------------------|
| **Consensus** | 33% of total supply | 2/3+1 of votes cast |
| **Protocol** | 10% of total supply | Simple majority (50%+1) |
| **Treasury** | 10% of total supply | Simple majority (50%+1) |
| **Informational** | 5% of total supply | Simple majority (50%+1) |

### 5.4 Quorum Calculation

```
quorum = total_supply_at_proposal_creation × quorum_numerator / quorum_denominator

Example:
  total_supply = 10,000,000,000 QNTO
  quorum_numerator = 1
  quorum_denominator = 10
  quorum = 1,000,000,000 QNTO (10%)
```

### 5.5 Vote Threshold

```
threshold = (for_votes × threshold_denominator) / (for_votes + against_votes) ≥ threshold_numerator

Example (simple majority):
  threshold_numerator = 1
  threshold_denominator = 2
  for_votes = 600
  against_votes = 400
  threshold = (600 × 2) / 1000 = 1.2 ≥ 1 → PASS

Example (supermajority 2/3):
  threshold_numerator = 2
  threshold_denominator = 3
  for_votes = 700
  against_votes = 300
  threshold = (700 × 3) / 1000 = 2.1 ≥ 2 → PASS
```

---

## 6. Timelock and Execution

### 6.1 QantoTimelock Contract

```rust
pub struct Timelock {
    /// Minimum delay for execution (blocks)
    min_delay: u64,
    
    /// Maximum delay for execution (blocks)
    max_delay: u64,
    
    /// Operation ID → Ready timestamp
    queued_operations: HashMap<[u8; 32], u64>,
    
    /// Governance contract (only proposer)
    governor: Address,
    
    /// Admin (governance + security council)
    admin: Address,
}

/// Queue an operation for execution after timelock
fn queue(
    &mut self,
    target: Address,
    value: u128,
    data: Vec<u8>,
    description: String,
) -> Result<[u8; 32], TimelockError> {
    let operation_id = hash_operation(target, value, data, description);
    self.queued_operations.insert(operation_id, current_block() + self.min_delay);
    Ok(operation_id)
}

/// Execute a queued operation after timelock expires
fn execute(
    &mut self,
    target: Address,
    value: u128,
    data: Vec<u8>,
    description: String,
) -> Result<(), TimelockError> {
    let operation_id = hash_operation(target, value, data, description);
    let ready_at = self.queued_operations.get(&operation_id)
        .ok_or(TimelockError::NotQueued)?;
    
    require(current_block() >= *ready_at, TimelockError::NotReady);
    
    // Execute the call
    call(target, value, data)?;
    
    // Remove from queue
    self.queued_operations.remove(&operation_id);
    Ok(())
}

/// Cancel a queued operation (emergency only)
fn cancel(&mut self, operation_id: [u8; 32]) -> Result<(), TimelockError> {
    require(
        caller() == self.governor || caller() == self.admin,
        TimelockError::Unauthorized
    );
    self.queued_operations.remove(&operation_id);
    Ok(())
}
```

### 6.2 Timelock Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Min Delay** | 2,880 blocks (~48 hours) | Minimum wait before execution |
| **Max Delay** | 20,160 blocks (~14 days) | Maximum queue duration |
| **Grace Period** | 10,080 blocks (~7 days) | Window to execute after ready |

### 6.3 Execution Flow

```
┌─────────────────────────────────────────────────────────────┐
│  PROPOSAL APPROVED                                          │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
┌─────────────────────────────────────────────────────────────┐
│  QUEUE (Governor → Timelock)                                │
│  - Operation hashed and stored                              │
│  - Timelock countdown begins                                │
│  - Operation ID published for verification                  │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
┌─────────────────────────────────────────────────────────────┐
│  TIMELOCK (48 hours minimum)                                │
│  - Community can verify execution payload                   │
│  - Users can exit if they disagree                          │
│  - Emergency cancel possible by Security Council            │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
┌─────────────────────────────────────────────────────────────┐
│  READY                                                      │
│  - Operation ready for execution                            │
│  - Anyone can trigger execution                             │
│  - Grace period begins (7 days)                             │
└─────────────────────────────────────────────────────────────┘
         │
         ▼
┌─────────────────────────────────────────────────────────────┐
│  EXECUTE                                                    │
│  - Target contract called with specified calldata           │
│  - Result logged on-chain                                   │
│  - Operation removed from queue                             │
└─────────────────────────────────────────────────────────────┘
```

### 6.4 Emergency Cancel

The Security Council can cancel queued operations in case of:

1. **Discovered vulnerability** in approved proposal
2. **Changed circumstances** making proposal harmful
3. **Community objection** with significant support

```rust
fn emergency_cancel(&mut self, operation_id: [u8; 32]) -> Result<(), TimelockError> {
    require(
        caller() == security_council && council_veto_active(),
        TimelockError::Unauthorized
    );
    self.queued_operations.remove(&operation_id);
    emit EmergencyCancel(operation_id, caller());
    Ok(())
}
```

---

## 7. Security Council

### 7.1 Composition

| Property | Value |
|----------|-------|
| **Size** | 7 members |
| **Selection** | Elected by token holders |
| **Term** | 6 months (staggered) |
| **Threshold** | 5/7 for emergency actions |

### 7.2 Powers

| Power | Description | Constraints |
|-------|-------------|-------------|
| **Pause Protocol** | Halt block production | 48-hour auto-expiry, requires ratification |
| **Fast-Track Proposal** | Bypass standard timelock | Must be ratified within 7 days |
| **Cancel Timelock** | Cancel queued operations | Emergency only, must publish rationale |
| **Veto Proposal** | Block malicious proposals | Must publish rationale, can be overridden |

### 7.3 Limitations

- Cannot mint tokens or change total supply
- Cannot modify governance contract itself
- Cannot censor legitimate proposals
- All actions published and auditable

---

## 8. Integration with Native Features

### 8.1 Validator Governance

Validators participate in consensus-layer governance through weighted voting:

```rust
fn get_validator_votes(validator: Address, block: u64) -> u128 {
    let stake = staking.get_stake(validator);
    let performance = saga.get_performance_score(validator);
    
    // Performance multiplier: 0.1x to 2.0x
    let multiplier = performance.clamp(0.1, 2.0);
    
    (stake as f64 * multiplier) as u128
}
```

### 8.2 Treasury Integration

Governance controls treasury disbursements:

- Proposals can include treasury transfers
- Treasury contract integrates with QantoTimelock
- Multi-sig backup for emergency disbursements

### 8.3 Staking Integration

Staking contract recognizes governance participation:

- Active voters receive small reputation boost
- Delegators who vote consistently earn "Civic Karma"
- Slashing applies to governance attacks (future implementation)

---

## 9. Upgrade Mechanism

### 9.1 Self-Upgradability

The governance system can upgrade itself through a meta-proposal:

1. **Proposal**: Upgrade QantoGovernor to new implementation
2. **Timelock**: Standard delay applies
3. **Execution**: Proxy contract updates implementation address
4. **Verification**: Community verifies new implementation

### 9.2 Proxy Pattern

```
┌─────────────────────────────────────────────────────────────┐
│  Transparent Proxy                                           │
│  ┌───────────────────────────────────────────────────────┐  │
│  │  Proxy Contract                                       │  │
│  │  - Stores implementation address                      │  │
│  │  - Delegates all calls to implementation              │  │
│  │  - Upgradeable via governance vote                    │  │
│  └───────────────────────────────────────────────────────┘  │
│                              │                               │
│                              ▼                               │
│  ┌───────────────────────────────────────────────────────┐  │
│  │  Implementation (QantoGovernor v1, v2, ...)           │  │
│  │  - Contains all logic                                 │  │
│  │  - Stateless (uses proxy storage)                     │  │
│  └───────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────┘
```

### 9.3 Migration Path

| Version | Changes | Activation |
|---------|---------|------------|
| v1.0 | Initial deployment | Genesis |
| v1.1 | Add delegation types | Governance vote |
| v2.0 | Quadratic voting | Governance vote + audit |

---

## 10. Implementation Plan

### 10.1 Phase 1: Core Contracts (Q2 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| QantoGovernor contract | 3 weeks | Specification finalization |
| QantoTimelock contract | 2 weeks | Governor contract |
| Voting power snapshots | 2 weeks | State trie integration |
| Delegation mechanism | 2 weeks | Token contract |
| Unit tests | 2 weeks | All contracts |

### 10.2 Phase 2: Security (Q3 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| Security audit (external) | 4 weeks | Phase 1 complete |
| Formal verification | 3 weeks | Audit findings |
| Bug bounty program | Ongoing | Testnet deployment |
| Testnet deployment | 1 week | Audit complete |

### 10.3 Phase 3: Activation (Q4 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| Governance vote on activation | 2 weeks | Community readiness |
| Mainnet deployment | 1 week | Vote passes |
| First governance proposals | Ongoing | Activation complete |

---

## 11. Governance Parameters

### 11.1 Initial Configuration

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| `voting_delay` | 1,000 blocks (~1 week) | Time to review proposals |
| `voting_period` | 2,000 blocks (~2 weeks) | Sufficient voting window |
| `proposal_threshold` | 10,000 QNTO | Anti-spam, meaningful stake |
| `quorum_numerator` | 1 | 10% quorum |
| `quorum_denominator` | 10 | 10% quorum |
| `timelock_delay` | 2,880 blocks (~48 hours) | Security buffer |
| `grace_period` | 10,080 blocks (~7 days) | Execution window |

### 11.2 Parameter Governance

All governance parameters are themselves governable:

- Can be changed via governance proposal
- Subject to same timelock and quorum requirements
- Changes logged for transparency

---

## 12. Security Considerations

### 12.1 Threat Model

| Threat | Likelihood | Impact | Mitigation |
|--------|------------|--------|------------|
| Flash loan attack | Low | High | Snapshot mechanism |
| Vote buying | Medium | Medium | Secret ballot, social slashing |
| Governance capture | Low | High | Delegation, quadratic voting |
| Timelock bypass | Low | High | Smart contract enforcement |
| Proposal spam | Medium | Low | Proposal threshold |

### 12.2 Contract Security

| Measure | Implementation |
|---------|----------------|
| Reentrancy protection | Checks-effects-interactions pattern |
| Integer overflow | Solidity 0.8+ built-in checks |
| Access control | Role-based permissions |
| Pause mechanism | Emergency pause by Security Council |
| Upgrade safety | Proxy pattern with timelock |

---

## 13. References

- [QCP-015: On-Chain Treasury](QCP-015_OnChain_Treasury.md)
- [QCP-021: Testnet Launch Plan](QCP-021_Testnet_Launch.md)
- [Qanto Governance Framework](../guide/GOVERNANCE.md)
- [Qanto Tokenomics](../guide/TOKENOMICS.md)
- [OpenZeppelin Governor](https://docs.openzeppelin.com/contracts/4.x/governance)
- [Compound Governor Bravo](https://compound.finance/docs/governance)

---

## 14. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Smart Contract Lead | — | Pending |
| Community Lead | — | Pending |

---

*Last updated: 2026-09-10 — QANTO v1.0.0-testnet*
