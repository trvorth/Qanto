# QCP-012 — Genesis Difficulty Calibration for Public Testnet

**Date**: 2026-08-29
**Status**: DRAFT — Protocol Change Proposal
**Priority**: P1 (blocks public testnet)
**Component**: `difficulty_retarget.rs`, `consensus.rs`, `genesis.json`

## Summary

The current genesis difficulty is set to a fixed value (1.0) that does not reflect realistic
network hashrate. This creates a de facto premine risk: an attacker with modest hardware could
accumulate a disproportionate share of early blocks before honest hashpower joins the network.

This proposal introduces a calibrated initial difficulty with a slow-start mechanism, ensuring
that the first N blocks are mined at a controlled rate that gives the broader community time
to join while still providing meaningful PoW security.

## Current State

- `difficulty_retarget.rs` contains adaptive retarget logic, but it is **not active** (fixed
  difficulty in genesis/config).
- Genesis difficulty hardcoded to `1.0` — a single modern CPU can mine thousands of blocks
  per second.
- No gradual difficulty ramp-up.

## Proposed Change

### 1. Genesis Difficulty Configuration

Set initial difficulty to a calibrated value targeting **1 block per 60 seconds** with
expected launch hashrate of 100 MH/s (100 modern CPUs).

```rust
// In genesis.json / ConsensusConfig
pub const GENESIS_INITIAL_DIFFICULTY: u128 = 6_000_000; // ~100 MH/s * 60s
pub const GENESIS_SLOW_START_INTERVAL: u64 = 100; // First 100 blocks use reduced difficulty
pub const GENESIS_SLOW_START_MULTIPLIER: u128 = 10; // 10x easier for first 100 blocks
```

### 2. Slow-Start Ramp

For blocks 0..100:
```
effective_difficulty = genesis_difficulty / SLOW_START_MULTIPLIER
```

After block 100:
```
effective_difficulty = genesis_difficulty
```

This ensures:
- Early blocks are findable by operators with modest hardware (consumer laptop ~1 block/min)
- Total early supply is bounded (100 blocks * block_reward = negligible vs 21B cap)
- Difficulty ramps to production value within ~100 blocks (~100 minutes at 1 block/min)

### 3. Activation Height

The slow-start ends at block 100. Adaptive retargeting activates at block 1000
(if enabled via feature flag).

## Migration Analysis

### Backward Compatibility

- **Testnet restart required**: This change alters genesis difficulty, which means a new
  genesis block. Existing testnet state from difficulty=1.0 is incompatible.
- **No mainnet impact**: Not applicable (no mainnet yet).
- **Node software upgrade**: All validators must upgrade before the new testnet launch height.

### Supply Impact

- Maximum additional supply from slow-start window: 100 blocks × ~150M base units
  = ~15,000 base units = 0.000015 QAN. Negligible vs 21B cap.

### Risk Assessment

| Risk | Likelihood | Impact | Mitigation |
|------|-----------|--------|------------|
| Difficulty too high — no blocks mined | Low | High | Slow-start with easy initial difficulty |
| Difficulty too low — rapid premine | Medium | Medium | Calibrated to 100 MH/s target, community monitoring |
| Hashrate miscalibration | Medium | Low | Difficulty retarget activates at block 1000 |

## Implementation

Files to modify:
- `Protocol_Core/qanto-node/src/consensus.rs` — read `GENESIS_INITIAL_DIFFICULTY` from config
- `Protocol_Core/qanto-node/src/difficulty_retarget.rs` — apply slow-start logic
- `Protocol_Core/qanto-node/src/genesis.json` — set calibrated difficulty value

## Testing

- Unit test: verify slow-start difficulty for blocks 0..100
- Unit test: verify transition to full difficulty at block 101
- Integration test: simulate 200 blocks, verify timing distribution
- Testnet: observe first 100 blocks in staging environment

## Decision Required

**Protocol governance must approve:**
1. Initial difficulty target (6_000_000 default proposed)
2. Slow-start interval (100 blocks default proposed)
3. Testnet restart authorization

---

*This is a protocol change proposal. Implementation requires governance approval before activation.*
