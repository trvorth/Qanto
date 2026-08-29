# QCP-015 — On-Chain Treasury Module

**Date**: 2026-08-29
**Status**: DRAFT — Protocol Change Proposal
**Priority**: P1 (blocks sustainable public testnet)
**Component**: new `treasury.rs`, `emission.rs`, `saga.rs`

## Summary

Qanto currently has no on-chain treasury. All transaction fees go to miners/validators, and
there is no mechanism to fund protocol development, security bounties, or ecosystem grants.
This proposal introduces a treasury module that receives a configurable fraction of block
rewards and fees, governed by on-chain proposals.

## Current State

- `emission.rs` has `reserved_genesis_supply_v2()` for team/foundation allocations
- No on-chain treasury contract
- No governance mechanism for treasury disbursements
- `saga.rs` has governance proposals but no treasury integration

## Proposed Change

### 1. Treasury Allocation

A configurable fraction of each block reward is routed to the treasury:

```rust
pub const TREASURY_PERCENTAGE: u128 = 10; // 10% of block reward
pub const TREASURY_DENOMINATOR: u128 = 100;
```

### 2. Treasury Disbursement

Disbursements require governance proposal approval:

1. **Proposal submission**: Any staked address can submit a disbursement proposal
2. **Voting period**: 1000 blocks (~1 week)
3. **Quorum**: 10% of total stake must vote
4. **Approval threshold**: 2/3+1 of votes in favor
5. **Time-lock**: 100 blocks between approval and execution

### 3. Treasury Address

```rust
pub const TREASURY_ADDRESS: &str = "qanto1treasury000000000000000000000000000000000";
```

### Migration Analysis

### Backward Compatibility

- New module — no impact on existing blocks
- Treasury activation requires V2 or governance flag
- Existing balances are unaffected

### Economic Impact

- Miner/validator reward reduction: 10% (configurable)
- Sustainable funding for protocol development
- Transparent on-chain governance

### Decision Required

1. Approve treasury percentage (10% proposed)
2. Approve governance thresholds (quorum 10%, threshold 66.7%)
3. Approve treasury address derivation
4. Determine activation height

---

*This is a protocol change proposal. Implementation requires governance approval.*
