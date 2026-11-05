//! Adaptive Difficulty Retarget
//!
//! Replaces the fixed INITIAL_DIFFICULTY enforcement with an epoch-based
//! Exponential Moving Average (EMA) retarget bounded by ±25% per epoch.
//!
//! This resolves the liveness failure (attack_2) where miner local backoff
//! (dividing difficulty by 2 every 3 failed attempts) diverged from
//! consensus's hardcoded equality check.

#![allow(
    dead_code,
    clippy::too_many_arguments,
    unused_assignments,
    clippy::field_reassign_with_default,
    clippy::needless_range_loop,
    clippy::if_same_then_else,
    clippy::collapsible_if,
    clippy::collapsible_match,
    clippy::type_complexity,
    clippy::mutex_atomic,
    clippy::redundant_clone
)]
use crate::QANTO_SCALE;

/// Epoch length in blocks for difficulty retargeting.
///
/// With the corrected 1-second target block time (see
/// [`TARGET_BLOCK_TIME_SECS`]) this epoch is ~33 minutes. The value is
/// retained for backwards compatibility with existing tests and persisted
/// state; changing it is a consensus-visible change and is NOT part of this
/// dormant mechanism landing.
pub const RETARGET_EPOCH_BLOCKS: u64 = 2016; // ~33 minutes at 1s blocks

/// Maximum allowed difficulty change per epoch (±25%)
pub const MAX_CHANGE_FACTOR: u64 = 125; // 125% = 25% increase max
pub const MIN_CHANGE_FACTOR: u64 = 75; // 75% = 25% decrease min

/// EMA smoothing factor (alpha = 2 / (N + 1), N=10 samples ≈ 0.18)
/// Using fixed-point arithmetic: alpha_num / alpha_den = 18/100
const EMA_ALPHA_NUM: u64 = 18;
const EMA_ALPHA_DEN: u64 = 100;

/// Target block time in seconds (1 second — matches the live 1000 ms target
/// block time in `config.toml` / `QantoDagConfig::target_block_time`).
///
/// Previously 600 (10 minutes), which was inconsistent with the live 1-second
/// target and would have made the retarget aim at the wrong solve time. Safe
/// to correct ONLY because the retarget is gated behind
/// [`DIFFICULTY_RETARGET_ACTIVATION_HEIGHT`] (currently `u64::MAX`): no live
/// block is affected, and historical replay is bit-identical.
pub const TARGET_BLOCK_TIME_SECS: u64 = 1;

/// Minimum difficulty floor (1.0 in Qanto scale)
pub const MIN_DIFFICULTY: u128 = QANTO_SCALE;

/// Maximum difficulty cap (prevents runaway)
pub const MAX_DIFFICULTY: u128 = QANTO_SCALE * 1_000_000;

/// Genesis difficulty calibrated for public testnet development.
///
/// # What this value actually means (corrected)
///
/// Difficulty is a fixed-point `u64` at scale [`crate::Q_SCALE`] = 1e9, and
/// the target is computed by
/// `Miner::calculate_target_from_difficulty` (`miner.rs`) as
///
/// ```text
/// target = (U256::MAX * Q_SCALE) / difficulty
/// ```
///
/// so the expected number of hashes per block is
///
/// ```text
/// hashes/block = 2^256 / target = difficulty / Q_SCALE
/// ```
///
/// At `GENESIS_DIFFICULTY` = 1e12 that is **1e12 / 1e9 = 1,000 expected
/// hashes per block** — roughly 1,000 hashes/sec at the 1-second target,
/// i.e. a few microseconds of CPU per block. The previous version of this
/// comment claimed "At 1e12 hashes/sec, produces ~1 block/second",
/// which would require ~1e12 hashes per block — nine orders of magnitude
/// off, and the opposite of what the formula computes. The constant was
/// never changed; only the description of it was wrong.
///
/// This matters for P1.2.2 ("block reward covers honest mining cost"):
/// the protocol's actual PoW cost is ~1,000 hashes/block, not ~1e12, so any
/// mining-cost analysis must use `difficulty / Q_SCALE`, not the raw
/// difficulty value.
///
/// For production mainnet, recalibrate to match expected launch hashrate
/// (e.g. difficulty = 6e15 gives ~6 MH/s for a 1-second target; the
/// block producer must then be given that value too).
/// This value is high enough to prevent trivial nonce-guess mining
/// (de facto premine) while remaining practical for testnet development.
pub const GENESIS_DIFFICULTY: u128 = QANTO_SCALE * 1000; // 1e12 — testnet, anti-premine

/// Slow-start interval: first N blocks use reduced difficulty for fair launch
pub const SLOW_START_INTERVAL: u64 = 100;

/// Slow-start multiplier: difficulty is divided by this factor during
/// slow-start Set to 1 to disable slow-start (uniform difficulty across all
/// heights)
pub const SLOW_START_DIVISOR: u128 = 1; // Disabled for testnet uniformity

/// ACTIVATION SENTINEL (P1.2.4): u64::MAX until a governance vote sets a real
/// height. Everything in this module that is consensus-visible branches on
/// [`difficulty_retarget_active_at`] and is inert at the sentinel, exactly
/// like `FSCP_ACTIVATION_HEIGHT` (`finality_gadget.rs`) and
/// `RENT_ACTIVATION_HEIGHT` (`state_rent.rs`).
pub const DIFFICULTY_RETARGET_ACTIVATION_HEIGHT: u64 = u64::MAX;

/// Is the adaptive difficulty retarget active at this block height? Pure
/// function of height.
#[inline]
#[allow(clippy::absurd_extreme_comparisons)] // sentinel activation height; see above
pub fn difficulty_retarget_active_at(height: u64) -> bool {
    height >= DIFFICULTY_RETARGET_ACTIVATION_HEIGHT
}

/// Test-only override variant: is the retarget active at `height` given an
/// explicit `activation_height`? Production code MUST use
/// [`difficulty_retarget_active_at`] (which uses the sentinel). This exists so
/// tests can exercise the post-activation path without changing the constant.
#[inline]
#[allow(clippy::absurd_extreme_comparisons)]
pub fn difficulty_retarget_active_at_height(height: u64, activation_height: u64) -> bool {
    height >= activation_height
}

/// Difficulty state initialized at the activation height. Called from
/// `QantoDAG::add_block` when the first post-activation block arrives so the
/// retarget starts from a clean, documented baseline instead of inheriting
/// whatever the (dormant) default state happened to hold.
///
/// `DifficultyState` is NOT persisted today (see the doc note on
/// [`DifficultyState`]); persisting it is a required follow-up. Because the
/// retarget is dormant at the sentinel this has no live effect.
pub fn difficulty_state_at_activation(activation_height: u64) -> DifficultyState {
    DifficultyState {
        current_difficulty: GENESIS_DIFFICULTY,
        ema_solve_time_ms: 1000,
        last_retarget_height: activation_height,
        epoch_sample_count: 0,
        epoch_accumulated_ms: 0,
    }
}

/// Gated required-difficulty helper that takes an explicit activation height.
/// Returns `GENESIS_DIFFICULTY` when inactive, otherwise delegates to
/// [`get_required_difficulty`]. Production callers use the activation-agnostic
/// [`get_required_difficulty`] behind [`difficulty_retarget_active_at`].
pub fn get_required_difficulty_at(
    state: &DifficultyState,
    height: u64,
    activation_height: u64,
) -> u128 {
    if !difficulty_retarget_active_at_height(height, activation_height) {
        GENESIS_DIFFICULTY
    } else {
        get_required_difficulty(state, height)
    }
}

/// Difficulty retarget state.
///
/// # Persistence
///
/// `DifficultyState` is NOT persisted today. On node restart the state resets
/// to [`DifficultyState::default`] (genesis difficulty, target solve time).
/// Persisting it (and rehydrating it in `QantoDAG::new`) is a required
/// follow-up; until then a restart resets the (dormant) retarget accumulator.
/// Because the retarget is gated behind
/// [`DIFFICULTY_RETARGET_ACTIVATION_HEIGHT`] (`u64::MAX`) this has no live
/// effect on the chain today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DifficultyState {
    /// Current network difficulty
    pub current_difficulty: u128,
    /// EMA of observed solve times (seconds * 1000 for precision)
    pub ema_solve_time_ms: u64,
    /// Block height of last retarget
    pub last_retarget_height: u64,
    /// Number of samples in current epoch
    pub epoch_sample_count: u64,
    /// Accumulated solve time in current epoch (ms)
    pub epoch_accumulated_ms: u64,
}

impl Default for DifficultyState {
    fn default() -> Self {
        Self {
            current_difficulty: GENESIS_DIFFICULTY,
            ema_solve_time_ms: TARGET_BLOCK_TIME_SECS * 1000,
            last_retarget_height: 0,
            epoch_sample_count: 0,
            epoch_accumulated_ms: 0,
        }
    }
}

/// Calculate the required difficulty for a given block height.
/// Returns the difficulty the block MUST have to be valid.
pub fn get_required_difficulty(state: &DifficultyState, height: u64) -> u128 {
    if height == 0 {
        return GENESIS_DIFFICULTY;
    }
    if height < SLOW_START_INTERVAL {
        // Slow-start: easier difficulty for fair launch
        GENESIS_DIFFICULTY / SLOW_START_DIVISOR
    } else {
        state.current_difficulty
    }
}

/// Record a block's solve time and update EMA.
/// Call this for each accepted block (after validation).
pub fn record_solve_time(state: &mut DifficultyState, solve_time_ms: u64, height: u64) {
    // Update EMA: new_ema = alpha * sample + (1 - alpha) * old_ema
    // Fixed-point: ema = (alpha_num * sample + (alpha_den - alpha_num) * ema) /
    // alpha_den
    state.ema_solve_time_ms = (EMA_ALPHA_NUM * solve_time_ms
        + (EMA_ALPHA_DEN - EMA_ALPHA_NUM) * state.ema_solve_time_ms)
        / EMA_ALPHA_DEN;

    // Accumulate for epoch retarget
    state.epoch_accumulated_ms += solve_time_ms;
    state.epoch_sample_count += 1;

    // Check if epoch complete
    if height > state.last_retarget_height
        && (height - state.last_retarget_height) >= RETARGET_EPOCH_BLOCKS
    {
        retarget(state, height);
    }
}

/// Perform difficulty retarget at epoch boundary.
/// Bounded by ±25% to prevent oscillation.
fn retarget(state: &mut DifficultyState, height: u64) {
    if state.epoch_sample_count == 0 {
        return;
    }

    // Observed average solve time (ms)
    let observed_avg_ms = state.epoch_accumulated_ms / state.epoch_sample_count;
    let target_ms = TARGET_BLOCK_TIME_SECS * 1000;

    // Calculate raw adjustment factor
    // If blocks are too slow (observed > target), decrease difficulty
    // If blocks are too fast (observed < target), increase difficulty
    let raw_factor_num = target_ms * 100; // basis points for precision
    let raw_factor_den = observed_avg_ms.max(1); // Prevent divide-by-zero

    // Clamp to ±25%
    let mut factor_bps = (raw_factor_num * 100)
        .checked_div(raw_factor_den)
        .unwrap_or(10000);
    factor_bps = factor_bps.clamp(MIN_CHANGE_FACTOR * 100, MAX_CHANGE_FACTOR * 100); // 7500..12500

    // Apply: new_difficulty = old_difficulty * factor_bps / 10000
    let new_difficulty = state.current_difficulty.saturating_mul(factor_bps as u128) / 10_000;

    // Enforce absolute bounds
    state.current_difficulty = new_difficulty.clamp(MIN_DIFFICULTY, MAX_DIFFICULTY);

    // Reset epoch
    state.last_retarget_height = height;
    state.epoch_sample_count = 0;
    state.epoch_accumulated_ms = 0;
}

/// Validate that a block's difficulty matches the required difficulty for its
/// height. Used in `is_valid_block` consensus check.
pub fn validate_block_difficulty(
    state: &DifficultyState,
    block_difficulty: u64,
    height: u64,
) -> Result<(), String> {
    let required = get_required_difficulty(state, height);
    if block_difficulty as u128 != required {
        return Err(format!(
            "Block difficulty mismatch at height {}: expected {}, got {}",
            height, required, block_difficulty
        ));
    }
    Ok(())
}

/// Convert difficulty to mining target (hash threshold).
/// target = (2^256 - 1) / difficulty, but we use a simplified form for QanHash.
pub fn difficulty_to_target(difficulty: u128) -> [u8; 32] {
    // QanHash uses a 256-bit target. The practical upper bound for difficulty
    // is much smaller than 2^256, so we can compute: target = MAX_TARGET /
    // difficulty where MAX_TARGET = 2^256 - 1 ≈ [0xFF; 32]
    // For implementation simplicity, we use the inverse scaling approach:
    // target_bytes[i] = 0xFF * (QANTO_SCALE / difficulty) capped at 0xFF
    let scale = QANTO_SCALE.saturating_mul(255) / difficulty.max(1);
    let byte_val = scale.clamp(1, 255) as u8;

    // Return a target where all bytes are the scaled value
    // This gives roughly uniform distribution of valid hashes
    [byte_val; 32]
}

/// Legacy constant for backward compatibility during migration
/// DO NOT USE IN NEW CODE — use get_required_difficulty() instead.
pub const INITIAL_DIFFICULTY_LEGACY: u128 = GENESIS_DIFFICULTY;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_genesis_difficulty() {
        let state = DifficultyState::default();
        assert_eq!(get_required_difficulty(&state, 0), GENESIS_DIFFICULTY);
    }

    #[test]
    fn test_ema_updates_smoothly() {
        let mut state = DifficultyState::default();
        let initial_ema = state.ema_solve_time_ms;

        // Simulate consistently fast blocks (500ms, faster than the 1s target)
        for _ in 0..10 {
            record_solve_time(&mut state, 500, 1);
        }

        // EMA should drift toward 500 but not equal it immediately
        assert!(state.ema_solve_time_ms < initial_ema);
        assert!(state.ema_solve_time_ms > 500);
    }

    #[test]
    fn test_retarget_decreases_difficulty_on_slow_blocks() {
        let mut state = DifficultyState::default();
        state.current_difficulty = QANTO_SCALE * 1000; // Higher starting difficulty
        state.last_retarget_height = 0;
        state.epoch_sample_count = RETARGET_EPOCH_BLOCKS;
        state.epoch_accumulated_ms = 1200 * 1000 * RETARGET_EPOCH_BLOCKS; // 20 min avg

        retarget(&mut state, RETARGET_EPOCH_BLOCKS);

        // Difficulty should decrease (blocks too slow)
        assert!(state.current_difficulty < QANTO_SCALE * 1000);
        // But bounded by 25% decrease
        assert!(state.current_difficulty >= (QANTO_SCALE * 1000 * 75) / 100);
    }

    #[test]
    fn test_retarget_increases_difficulty_on_fast_blocks() {
        let mut state = DifficultyState::default();
        state.current_difficulty = QANTO_SCALE * 1000;
        state.last_retarget_height = 0;
        state.epoch_sample_count = RETARGET_EPOCH_BLOCKS;
        state.epoch_accumulated_ms = 500 * RETARGET_EPOCH_BLOCKS; // 500ms avg (fast)

        retarget(&mut state, RETARGET_EPOCH_BLOCKS);

        // Difficulty should increase (blocks too fast)
        assert!(state.current_difficulty > QANTO_SCALE * 1000);
        // But bounded by 25% increase
        assert!(state.current_difficulty <= (QANTO_SCALE * 1000 * 125) / 100);
    }

    #[test]
    fn test_bounds_enforced() {
        let mut state = DifficultyState::default();
        state.current_difficulty = MIN_DIFFICULTY - 1; // Below floor

        // Any retarget should clamp to MIN_DIFFICULTY
        state.last_retarget_height = 0;
        state.epoch_sample_count = RETARGET_EPOCH_BLOCKS;
        state.epoch_accumulated_ms = TARGET_BLOCK_TIME_SECS * 1000 * RETARGET_EPOCH_BLOCKS;
        retarget(&mut state, RETARGET_EPOCH_BLOCKS);

        assert_eq!(state.current_difficulty, MIN_DIFFICULTY);
    }

    #[test]
    fn test_validate_block_difficulty() {
        let state = DifficultyState::default();
        assert!(validate_block_difficulty(&state, GENESIS_DIFFICULTY as u64, 0).is_ok());
        assert!(validate_block_difficulty(&state, (GENESIS_DIFFICULTY + 1) as u64, 0).is_err());
    }

    #[test]
    fn difficulty_retarget_is_inactive_at_sentinel() {
        assert!(!difficulty_retarget_active_at(0));
        assert!(!difficulty_retarget_active_at(1_000_000));
        assert!(!difficulty_retarget_active_at(u64::MAX - 1));
        let state = DifficultyState::default();
        assert_eq!(
            get_required_difficulty_at(&state, 1_000_000, DIFFICULTY_RETARGET_ACTIVATION_HEIGHT),
            GENESIS_DIFFICULTY
        );
    }

    #[test]
    fn historical_replay_unchanged_below_activation() {
        let state = DifficultyState::default();
        for h in 0..10_000u64 {
            assert_eq!(
                get_required_difficulty_at(&state, h, DIFFICULTY_RETARGET_ACTIVATION_HEIGHT),
                GENESIS_DIFFICULTY,
                "height {h}"
            );
        }
    }

    #[test]
    fn retarget_moves_difficulty_toward_the_one_second_target() {
        let mut state = DifficultyState::default();
        state.last_retarget_height = 0;
        record_solve_time(&mut state, 2000, RETARGET_EPOCH_BLOCKS);
        assert!(state.current_difficulty < GENESIS_DIFFICULTY);
        assert!(state.current_difficulty >= (GENESIS_DIFFICULTY * 75) / 100);

        let mut state = DifficultyState::default();
        state.last_retarget_height = 0;
        record_solve_time(&mut state, 500, RETARGET_EPOCH_BLOCKS);
        assert!(state.current_difficulty > GENESIS_DIFFICULTY);
        assert!(state.current_difficulty <= (GENESIS_DIFFICULTY * 125) / 100);
    }

    #[test]
    fn difficulty_state_at_activation_is_initialized() {
        let s = difficulty_state_at_activation(12345);
        assert_eq!(s.current_difficulty, GENESIS_DIFFICULTY);
        assert_eq!(s.ema_solve_time_ms, 1000);
        assert_eq!(s.last_retarget_height, 12345);
        assert_eq!(s.epoch_sample_count, 0);
        assert_eq!(s.epoch_accumulated_ms, 0);
    }
}
