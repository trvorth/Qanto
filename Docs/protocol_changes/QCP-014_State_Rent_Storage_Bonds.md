# QCP-014 — State Rent and Storage Bonds

**Date**: 2026-08-29
**Status**: DRAFT — Protocol Change Proposal
**Priority**: P1 (blocks sustainable public testnet)
**Component**: `gas_fee_model.rs`, `qanto_storage.rs`, new `state_rent.rs`

## Summary

Qanto currently has no mechanism to price permanent state storage. Without state rent,
validators must permanently store all historical state forever, creating unsustainable
state bloat. This proposal introduces a storage bond mechanism that requires users to
lock collateral proportional to the state they consume, with ongoing rent payments.

## Current State

- `gas_fee_model.rs` has `StorageDuration::Permanent` with a one-time fee (10,000 base units/byte)
- No ongoing rent for permanent storage
- No mechanism to reclaim storage deposits when state is pruned
- State grows unbounded: at 1000 TPS, ~4-6 KB/transfer = ~4-6 MB/s = ~240 GB/day

## Proposed Change

### 1. Storage Bond Model

Users lock a bond when creating state (contract storage, UTXO creation):

```rust
pub const STORAGE_BOND_PER_BYTE: u128 = 10_000; // 0.00001 QAN/byte one-time
pub const STORAGE_RENT_PER_BYTE_PER_EPOCH: u128 = 100; // 0.0000001 QAN/byte/epoch
pub const EPOCH_DURATION_BLOCKS: u64 = 10_000; // ~1 week at 1 block/min
```

### 2. Rent Collection

- Rent is deducted from the storage bond each epoch
- If bond reaches zero, the storage slot is marked for pruning
- After pruning, the remaining bond (if any) is returned to the owner

### 3. State Pruning

- Storage slots with exhausted bonds are pruned after a grace period (100 epochs)
- Pruned state is archived to cold storage (not on validator hot path)
- Merkle proofs remain available for historical verification

### Migration Analysis

### Backward Compatibility

- New field in transaction: `storage_bond: Option<u128>`
- Legacy transactions without bond use default (minimum rent)
- Existing state is grandfathered (no retroactive rent)

### Economic Impact

- Validators are compensated for storage costs
- Users have incentive to minimize state (batch UTXOs, prune unused storage)
- State growth becomes bounded by economic incentives

### Decision Required

1. Approve storage bond amount (10,000 base units/byte proposed)
2. Approve rent rate (100 base units/byte/epoch proposed)
3. Approve pruning grace period (100 epochs proposed)

---

*This is a protocol change proposal. Implementation requires governance approval.*
