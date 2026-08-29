//! Shared test utilities for attack tests.
//! Provides helper functions for creating test blocks with correct difficulty.

use crate::difficulty_retarget;

/// Get the correct difficulty for a given block height (accounts for slow-start).
pub fn test_difficulty_for_height(height: u64) -> u64 {
    if height == 0 {
        difficulty_retarget::GENESIS_DIFFICULTY as u64
    } else if height < difficulty_retarget::SLOW_START_INTERVAL {
        (difficulty_retarget::GENESIS_DIFFICULTY / difficulty_retarget::SLOW_START_DIVISOR) as u64
    } else {
        difficulty_retarget::GENESIS_DIFFICULTY as u64
    }
}

/// Get the current slow-start difficulty (for height 1 blocks).
pub fn test_difficulty_slow_start() -> u64 {
    (difficulty_retarget::GENESIS_DIFFICULTY / difficulty_retarget::SLOW_START_DIVISOR) as u64
}

/// Get the genesis difficulty (for height 0 / post-slow-start blocks).
pub fn test_difficulty_genesis() -> u64 {
    difficulty_retarget::GENESIS_DIFFICULTY as u64
}
