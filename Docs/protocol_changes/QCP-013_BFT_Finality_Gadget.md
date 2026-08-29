# QCP-013 — BFT Finality Gadget Integration

**Date**: 2026-08-29
**Status**: DRAFT — Protocol Change Proposal
**Priority**: P1 (blocks public testnet)
**Component**: `consensus.rs`, `qantodag.rs`, new `finality.rs`

## Summary

Qanto currently uses longest-chain Nakamoto consensus without BFT finality. This means
deep reorgs are always possible, and transaction finality is probabilistic only. For a
public testnet, this is acceptable as a phased rollout, but BFT finality should be
planned as a V2 upgrade to provide deterministic finality guarantees.

This proposal outlines the path to integrating a BFT finality gadget (e.g., a
Tendermint/Casper-style overlay or a GRANDPA-like finality mechanism) that provides
deterministic finality after a configurable confirmation depth.

## Current State

- `consensus.rs:validate_block_reward` is dead code — reward validation is non-consensus
- No finality gadget in production code
- `finality_proof` field exists in block structure but is not verified
- `validate_finality_proof_optional` logs warnings but does not reject blocks

## Proposed Change

### Phase 1: Deterministic Confirmation Depth (Immediate)

Introduce a soft finality parameter: blocks at depth ≥ N are treated as "effectively
final" for UI/UX purposes, while remaining technically revertible.

```rust
pub const CONFIRMATION_DEPTH: u64 = 6; // ~6 minutes at 1 block/min
```

Wallets and explorers treat transactions at depth ≥ 6 as confirmed. No consensus change.

### Phase 2: BFT Finality Overlay (V2 Activation)

Add a finality gadget that runs alongside PoW:

1. **Block production**: Unchanged (PoW mining continues)
2. **Finalization**: After 2/3+1 validators (by stake) pre-commit a block, it becomes
   finalized and cannot be reverted without slashing
3. **Slashing conditions**:
   - Double-voting (two conflicting pre-commits at same height)
   - Surround votes (pre-commiting a conflicting chain)

### Migration Analysis

### Backward Compatibility

- Phase 1 is non-breaking: adds a UI parameter only
- Phase 2 requires V2 activation (ACTIVATION_HEIGHT > 0)
- Existing blocks remain valid; finality applies from activation height forward

### Validator Set Requirements

- Phase 2 requires a registered validator set with stake
- Transition: permissioned validator set for testnet → permissionless for mainnet

### Decision Required

1. Confirm Phase 1 (confirmation depth = 6) for public testnet
2. Approve Phase 2 design for V2 roadmap
3. Define validator set bootstrap process

---

*This is a protocol change proposal. Phase 1 can be implemented immediately as a non-breaking UI parameter. Phase 2 requires V2 activation and governance approval.*
