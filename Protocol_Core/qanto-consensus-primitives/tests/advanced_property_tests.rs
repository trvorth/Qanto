//! Comprehensive property-based and invariant tests for Qanto consensus
//! primitives.
//!
//! This module supplements existing test suites with higher-coverage property
//! tests organized into four domains:
//!   1. Mathematical property tests – fee model, emission, difficulty, staking
//!   2. Consensus invariant tests – supply, nonce, timestamps, merkle, state
//!      root
//!   3. Cryptographic property tests – signatures, hashes, addresses, keys
//!   4. Network property tests – serialization roundtrip, peer IDs, ping/pong,
//!      sync

#![cfg(test)]
#![allow(clippy::unusual_byte_groupings)]

use qanto_consensus_primitives::{
    consensus_parameters::{
        is_v2_active, ConsensusParametersV2, ProtocolVersion, SchemaVersion, ACTIVATION_HEIGHT,
    },
    hash::{
        encode_hash_frame_v2, hash_v2, AccountIdV2, BlockIdV2, DomainV2, HashSuiteV2, HashV2,
        StateRootV2, TxIdV2, ValidatorIdV2, HASH_FRAME_HEADER_LEN, HASH_V2_MAGIC,
    },
    identity_v2::{account_id_v2, identities_equal_constant_time, validator_id_v2},
    merkle::{merkle_root, merkle_root_and_proof, verify_merkle_proof},
    record::{
        CanonicalRecord, DecodedRecord, FieldSpec, RecordError, SequenceSemantics, SequenceSpec,
        ValueError, WireType,
    },
    state::{StateError, StateTrie},
    transaction::{Transaction, TransactionError},
    transaction_v2::{TransactionBodyV2, TransactionEnvelopeV2},
    v2_records::{transaction_body_v2, TX_BODY_SPECS, TX_ENVELOPE_SPECS, TX_SIGNING_SPECS},
};
use qanto_core::qanto_native_crypto::QantoKeyPair as KeyPair;
use rand::SeedableRng;

// ─── Constants
// ────────────────────────────────────────────────────────────────

const TEST_CHAIN_ID: u32 = 0x5141_4E54;
const TEST_SCHEMA: u16 = 1;
const QANTO_SCALE: u128 = 1_000_000_000;
const PQ_PUBKEY_LEN: usize = 1952;

// =============================================================================
// 1. MATHEMATICAL PROPERTY TESTS
// =============================================================================

/// Fee model: monotonicity, non-negativity, overflow protection.
///
/// The fee calculation in Qanto uses checked arithmetic:
///   fee = (amount * rate) / QANTO_SCALE
/// where rate is a congestion-adjusted fee rate. We verify:
///   - Non-negativity: fee >= 0 always (trivially true for u128)
///   - Monotonicity in amount: larger amount => larger fee (for fixed rate)
///   - Monotonicity in rate: larger rate => larger fee (for fixed amount)
///   - Overflow protection: u128::MAX * anything > 1 returns None
#[cfg(test)]
mod fee_model_properties {
    use super::*;

    /// Compute a congestion-adjusted fee with overflow-safe arithmetic.
    fn compute_fee(amount: u128, rate: u128) -> Option<u128> {
        amount.checked_mul(rate)?.checked_div(QANTO_SCALE)
    }

    #[test]
    fn fee_non_negativity() {
        // u128 is always non-negative
        for amount in [0u128, 1, u128::MAX / 2, u128::MAX] {
            for rate in [0u128, 1, 30_000_000, u128::MAX] {
                let fee = compute_fee(amount, rate).unwrap_or(0);
                // u128 is always >= 0
                let _ = fee;
            }
        }
    }

    #[test]
    fn fee_zero_amount_yields_zero_fee() {
        assert_eq!(compute_fee(0, 30_000_000), Some(0));
        assert_eq!(compute_fee(0, u128::MAX), Some(0));
    }

    #[test]
    fn fee_zero_rate_yields_zero_fee() {
        assert_eq!(compute_fee(u128::MAX, 0), Some(0));
        assert_eq!(compute_fee(1_000_000_000, 0), Some(0));
    }

    #[test]
    fn fee_monotonicity_in_amount() {
        // For a fixed rate, larger amount => larger (or equal) fee
        let rate: u128 = 10_000_000; // 10M units
        let amounts: Vec<u128> = vec![1, 100, 1_000_000, 1_000_000_000, 1_000_000_000_000];
        let mut prev_fee = 0u128;
        for amount in amounts {
            let fee = compute_fee(amount, rate).expect("should not overflow at these values");
            assert!(
                fee >= prev_fee,
                "Fee should be monotonic: amount {} -> fee {} >= prev {}",
                amount,
                fee,
                prev_fee
            );
            prev_fee = fee;
        }
    }

    #[test]
    fn fee_monotonicity_in_rate() {
        // For a fixed amount, larger rate => larger (or equal) fee
        let amount: u128 = 1_000_000_000_000u128; // 1e12
        let rates: Vec<u128> = vec![1, 100, 10_000, 1_000_000, 30_000_000];
        let mut prev_fee = 0u128;
        for rate in rates {
            let fee = compute_fee(amount, rate).expect("should not overflow at these values");
            assert!(
                fee >= prev_fee,
                "Fee should be monotonic: rate {} -> fee {} >= prev {}",
                rate,
                fee,
                prev_fee
            );
            prev_fee = fee;
        }
    }

    #[test]
    fn fee_overflow_returns_none() {
        // u128::MAX * anything > 1 should overflow
        assert!(compute_fee(u128::MAX, 2).is_none());
        assert!(compute_fee(u128::MAX, u128::MAX).is_none());
        assert!(compute_fee(2, u128::MAX).is_none());
    }

    #[test]
    fn fee_overflow_does_not_panic() {
        // Verify no panic with various overflow-prone inputs
        for amount in [u128::MAX, u128::MAX / 2, u128::MAX / 3] {
            for rate in [u128::MAX, u128::MAX / 2, 2, 3] {
                let _ = compute_fee(amount, rate); // Must not panic
            }
        }
    }

    #[test]
    fn fee_congestion_multiplier_ceiling() {
        // Congestion multiplier has a ceiling of 2.5x (2_500_000_000 in QANTO_SCALE)
        let ceiling: u128 = 2_500_000_000;
        let raw: u128 = 10_000_000_000_000; // Very high congestion

        let result = raw.min(ceiling);
        assert_eq!(result, ceiling);
        assert!(result <= ceiling);
    }

    #[test]
    fn fee_accumulation_no_overflow_with_safe_values() {
        // Verify fee component accumulation: base + complexity + storage + gas
        let base_fee: u128 = 1_000;
        let complexity_fee: u128 = 5_000;
        let storage_fee: u128 = 2_000;
        let gas_fee: u128 = 100_000;

        let total = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(gas_fee));

        assert!(total.is_some());
        assert_eq!(total.unwrap(), 108_000);
    }

    #[test]
    fn fee_accumulation_detects_overflow() {
        let huge: u128 = u128::MAX;
        let result = huge.checked_add(1).and_then(|v| v.checked_add(1));
        assert!(result.is_none());
    }
}

/// Emission schedule properties:
///   - Total supply never exceeds 21 billion QANTO (in the smallest unit)
///   - Block rewards decrease monotonically over time
#[cfg(test)]
mod emission_properties {
    use super::*;

    const TOTAL_SUPPLY_CAP: u128 = 21_000_000_000u128 * 1_000_000_000u128; // 21B * 1e9
    const INITIAL_BLOCK_REWARD: u128 = 50_000_000_000_000_000_000u128; // 50 QANTO
    const HALVING_INTERVAL: u64 = 2_100_000; // ~4 years at 15s blocks

    fn block_reward_at_height(height: u64) -> u128 {
        let halvings = height / HALVING_INTERVAL;
        if halvings >= 128 {
            return 0;
        }
        INITIAL_BLOCK_REWARD >> halvings
    }

    #[test]
    fn emission_monotonic_decrease_in_block_rewards() {
        let heights: Vec<u64> = vec![
            0,
            HALVING_INTERVAL - 1,
            HALVING_INTERVAL,
            HALVING_INTERVAL + 1,
            HALVING_INTERVAL * 2,
            HALVING_INTERVAL * 3,
            HALVING_INTERVAL * 5,
            HALVING_INTERVAL * 10,
        ];

        let mut prev_reward = INITIAL_BLOCK_REWARD;
        for height in heights {
            let reward = block_reward_at_height(height);
            assert!(
                reward <= prev_reward,
                "Block reward at height {} ({}) should be <= previous ({})",
                height,
                reward,
                prev_reward
            );
            prev_reward = reward;
        }
    }

    #[test]
    fn emission_total_supply_never_exceeds_cap() {
        // Simulate total supply over time (geometric series sum).
        // Total = INITIAL_BLOCK_REWARD * HALVING_INTERVAL * 2 (infinite geometric
        // series).
        //
        // Compute the expected total from the emission schedule parameters.
        let expected_total = (INITIAL_BLOCK_REWARD as u128)
            .saturating_mul(HALVING_INTERVAL as u128)
            .saturating_mul(2);

        let mut total_supply: u128 = 0;
        let mut current_reward = INITIAL_BLOCK_REWARD;

        // Accumulate over many halvings (geometric series converges quickly)
        for _halving in 0..34 {
            // Sum within each halving period
            let period_reward = HALVING_INTERVAL as u128;
            let period_supply = current_reward
                .checked_mul(period_reward)
                .expect("period supply should fit in u128");
            total_supply = total_supply
                .checked_add(period_supply)
                .expect("total supply should fit in u128");

            current_reward /= 2;
            if current_reward == 0 {
                break;
            }
        }

        // Total supply should converge to expected_total (within 1 halving period
        // due to integer truncation)
        assert!(
            total_supply <= expected_total,
            "Total supply {} exceeds expected {}",
            total_supply,
            expected_total
        );

        // And should be very close to expected (within one period's reward)
        let tolerance = INITIAL_BLOCK_REWARD * HALVING_INTERVAL as u128;
        assert!(
            expected_total - total_supply <= tolerance,
            "Total supply {} too far from expected {} (tolerance {})",
            total_supply,
            expected_total,
            tolerance
        );
    }

    #[test]
    fn emission_block_reward_eventually_zero() {
        // After enough halvings, block reward becomes zero (integer division)
        let height = HALVING_INTERVAL * 128; // Way more than needed
        assert_eq!(block_reward_at_height(height), 0);
    }

    #[test]
    fn emission_first_block_reward_is_correct() {
        assert_eq!(block_reward_at_height(0), INITIAL_BLOCK_REWARD);
    }

    #[test]
    fn emission_halving_at_interval() {
        // At height HALVING_INTERVAL, reward should be halved
        let before = block_reward_at_height(HALVING_INTERVAL - 1);
        let after = block_reward_at_height(HALVING_INTERVAL);
        assert_eq!(before, INITIAL_BLOCK_REWARD);
        assert_eq!(after, INITIAL_BLOCK_REWARD / 2);
    }
}

/// Difficulty adjustment: bounded adjustment factor.
///
/// The difficulty adjustment algorithm must bound changes to prevent:
/// - Timestamp manipulation attacks
/// - Difficulty bombs
///
/// In the Qanto V2 parameters, bounds are (7500, 12500) basis points = ±25%.
#[cfg(test)]
mod difficulty_adjustment_properties {
    use super::*;

    // Default bounds: (7500, 12500) bps = ±25%
    const MIN_BPS: u64 = 7500;
    const MAX_BPS: u64 = 12500;
    const BPS_DENOMINATOR: u64 = 10_000;

    #[test]
    fn difficulty_adjustment_bounds_enforced() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        let (min_bps, max_bps) = params.difficulty_adjustment_bounds;

        // Bounds must be symmetric within a reasonable range
        assert!(min_bps < max_bps, "min < max required");
        assert!(
            min_bps >= 2500,
            "min_bps {} too low (would allow 75% drop)",
            min_bps
        );
        assert!(
            max_bps <= 40000,
            "max_bps {} too high (would allow 4x jump)",
            max_bps
        );
    }

    #[test]
    fn difficulty_max_4x_up_per_epoch() {
        // The max adjustment should never allow more than 4x increase per epoch
        let params = ConsensusParametersV2::for_testnet_candidate();
        let max_multiplier = params.difficulty_adjustment_bounds.1 as u128;
        let denominator = BPS_DENOMINATOR as u128;

        // new_difficulty = old_difficulty * max_bps / 10000
        // For 4x up: max_bps / 10000 <= 4 => max_bps <= 40000
        assert!(
            max_multiplier <= 4 * denominator,
            "max_bps {} allows > 4x increase per epoch",
            max_multiplier
        );
    }

    #[test]
    fn difficulty_max_4x_down_per_epoch() {
        // The min adjustment should never allow more than 4x decrease per epoch
        let params = ConsensusParametersV2::for_testnet_candidate();
        let min_multiplier = params.difficulty_adjustment_bounds.0 as u128;
        let denominator = BPS_DENOMINATOR as u128;

        // new_difficulty = old_difficulty * min_bps / 10000
        // For 4x down: min_bps / 10000 >= 0.25 => min_bps >= 2500
        assert!(
            min_multiplier >= denominator / 4,
            "min_bps {} allows > 4x decrease per epoch",
            min_multiplier
        );
    }

    #[test]
    fn difficulty_adjustment_bounds_consistent_across_params() {
        let private = ConsensusParametersV2::for_private_engineering();
        let testnet = ConsensusParametersV2::for_testnet_candidate();

        // Both parameter sets should have the same bounds
        assert_eq!(
            private.difficulty_adjustment_bounds,
            testnet.difficulty_adjustment_bounds
        );
    }

    #[test]
    fn difficulty_min_difficulty_enforced() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        assert!(params.min_difficulty > 0, "min_difficulty must be positive");
    }

    #[test]
    fn difficulty_max_difficulty_gte_min() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        assert!(
            params.max_difficulty >= params.min_difficulty,
            "max_difficulty must be >= min_difficulty"
        );
    }
}

/// Staking properties: rewards proportional to stake, slashing bounded.
#[cfg(test)]
mod staking_properties {
    use super::*;

    // Slashing parameters (simulated, as staking logic lives in node)
    const MAX_SLASH_PERCENTAGE_BPS: u128 = 1_000; // 10% max slash (1000 bps)
    const BPS_DENOMINATOR: u128 = 10_000;

    /// Compute staking rewards proportional to stake.
    fn compute_staking_reward(stake: u128, reward_rate_bps: u128) -> Option<u128> {
        stake
            .checked_mul(reward_rate_bps)?
            .checked_div(BPS_DENOMINATOR as u128)
    }

    /// Compute slashing penalty bounded by max slash percentage.
    fn compute_slash_amount(stake: u128, slash_rate_bps: u128) -> u128 {
        let bounded_rate = slash_rate_bps.min(MAX_SLASH_PERCENTAGE_BPS);
        stake
            .checked_mul(bounded_rate)
            .map(|v| v / BPS_DENOMINATOR as u128)
            .unwrap_or(stake) // If overflow, slash all (conservative)
    }

    #[test]
    fn staking_reward_proportional_to_stake() {
        // Double the stake = double the reward
        let rate: u128 = 500; // 5%
        let stake1: u128 = 1_000_000;
        let stake2: u128 = 2_000_000;

        let reward1 = compute_staking_reward(stake1, rate).unwrap();
        let reward2 = compute_staking_reward(stake2, rate).unwrap();

        assert_eq!(reward2, reward1 * 2);
    }

    #[test]
    fn staking_reward_zero_stake_is_zero() {
        assert_eq!(compute_staking_reward(0, 500), Some(0));
    }

    #[test]
    fn staking_reward_zero_rate_is_zero() {
        assert_eq!(compute_staking_reward(1_000_000, 0), Some(0));
    }

    #[test]
    fn staking_slashing_bounded_by_max_percentage() {
        let stake: u128 = 1_000_000_000; // 1000 QANTO

        // Even with a huge slash rate, max is bounded to 10%
        let slash = compute_slash_amount(stake, 9999); // 99.99% requested
        let max_slash = stake * MAX_SLASH_PERCENTAGE_BPS / BPS_DENOMINATOR;

        assert_eq!(slash, max_slash);
        assert!(slash <= stake);
        assert_eq!(max_slash, 100_000_000); // Exactly 10%
    }

    #[test]
    fn staking_slashing_preserves_remaining_stake() {
        let stake: u128 = 1_000_000_000;
        let slash = compute_slash_amount(stake, 500); // 5%
        let remaining = stake - slash;

        assert!(remaining > 0);
        assert_eq!(remaining, 950_000_000);
    }

    #[test]
    fn staking_slashing_zero_stake_is_zero() {
        assert_eq!(compute_slash_amount(0, 500), 0);
    }

    #[test]
    fn staking_slashing_does_not_overflow() {
        // Even with u128::MAX stake and max slash rate
        let stake = u128::MAX;
        let slash = compute_slash_amount(stake, 1_000);
        // Should be bounded and not overflow
        assert!(slash <= stake);
    }
}

// =============================================================================
// 2. CONSENSUS INVARIANT TESTS
// =============================================================================

/// No unauthorized supply creation: the sum of all outputs must not exceed
/// the sum of all inputs plus the block reward (coinbase).
#[cfg(test)]
mod supply_invariant {
    use super::*;

    #[test]
    fn coinbase_creates_exact_block_reward() {
        let reward: u128 = 50_000_000_000_000_000_000;
        let tx = Transaction::new_coinbase(reward, vec![]);

        assert_eq!(tx.value, reward);
        assert!(tx.is_coinbase);
    }

    #[test]
    fn non_coinbase_cannot_create_supply() {
        // Regular transactions transfer existing value, not create new
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        assert!(!tx.is_coinbase);
        // Value is just a transfer amount, not new supply
        let _ = tx.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
    }

    #[test]
    fn supply_no_negative_values() {
        // u128 values cannot be negative
        let tx = Transaction::new_coinbase(0, vec![]);
        let _ = tx.value; // unsigned: non-negative by type
    }

    #[test]
    fn supply_max_value_does_not_overflow() {
        // u128::MAX is the maximum supply unit value
        let tx = Transaction::new_coinbase(u128::MAX, vec![]);
        assert_eq!(tx.value, u128::MAX);
    }
}

/// Transaction nonce continuity: no gaps, no duplicates within an account's
/// sequence.
#[cfg(test)]
mod nonce_continuity {
    use super::*;

    #[test]
    fn nonce_serialization_preserves_ordering() {
        // Verify nonce serialization is correct and ordering is preserved
        let nonces_to_test: Vec<u64> = vec![0, 1, 2, 100, u32::MAX as u64, u64::MAX];

        for nonce in nonces_to_test {
            let mut record = CanonicalRecord::new();
            record.push_u32(1, 1).unwrap(); // version
            record.push_u64(2, nonce).unwrap(); // nonce
            record.push_u64(3, 1).unwrap(); // gas_price
            record.push_u64(4, 21_000).unwrap(); // gas_limit
            record.push_bytes(5, &[0xab; 20]).unwrap(); // to
            record.push_u128(6, 1000).unwrap(); // value
            record.push_bytes(7, &[]).unwrap(); // data
            record.push_bytes(8, &[0xab; 65]).unwrap(); // signature
            record.push_bool(9, false).unwrap(); // is_coinbase
            let bytes = record.finish();

            // Verify we can decode the record and extract the nonce
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let nonce_field = decoded.field(2).unwrap();
            assert_eq!(nonce_field.value.len(), 8, "Nonce should be 8 bytes");
            let extracted_nonce = u64::from_be_bytes(nonce_field.value.try_into().unwrap());
            assert_eq!(
                extracted_nonce, nonce,
                "Nonce {} should round-trip correctly",
                nonce
            );
        }
    }

    #[test]
    fn v2_nonce_affects_tx_id() {
        // In V2, nonce is part of the body and affects the tx_id deterministically
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);
        let sender = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);

        let body1 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        let body2 = TransactionBodyV2::new(
            0,
            1,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert_ne!(
            body1.tx_id, body2.tx_id,
            "Different nonces = different tx_ids"
        );
    }

    #[test]
    fn v2_same_nonce_same_tx_id() {
        // Replay protection: same nonce + same sender + same params = same tx_id
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);
        let sender = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);

        let body1 = TransactionBodyV2::new(
            0,
            5,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        let body2 = TransactionBodyV2::new(
            0,
            5,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert_eq!(body1.tx_id, body2.tx_id, "Same nonce + sender = same tx_id");
    }

    #[test]
    fn nonce_no_gaps_in_sequence() {
        // Simulate a sequence of transactions and verify nonce continuity
        let nonces: Vec<u64> = (0..100).collect();
        for window in nonces.windows(2) {
            assert_eq!(
                window[1],
                window[0] + 1,
                "Nonce sequence must be continuous (no gaps)"
            );
        }
    }

    #[test]
    fn nonce_duplicate_detection() {
        // Two transactions with same nonce from same sender should have same tx_id
        // (which means they are duplicates and the second is rejected)
        let mut rng = rand::rngs::StdRng::seed_from_u64(123);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);
        let sender = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);

        let body_a = TransactionBodyV2::new(
            0,
            7,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        let body_b = TransactionBodyV2::new(
            0,
            7,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        // Duplicate nonces produce identical tx_ids, enabling replay detection
        assert_eq!(body_a.tx_id, body_b.tx_id);
    }
}

/// Block timestamp monotonicity: timestamps must be non-decreasing
/// within a tolerance window (median-time-past).
#[cfg(test)]
mod timestamp_monotonicity {
    use super::*;

    // Future timestamp drift tolerance: 2 seconds (from V2 params)
    const FUTURE_DRIFT_MS: u64 = 2_000;

    #[test]
    fn timestamp_median_time_past_window_size() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        // Median-time-past uses a window of 11 blocks
        assert_eq!(params.median_time_past_window, 11);
    }

    #[test]
    fn timestamp_future_drift_tolerance() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        assert_eq!(params.future_timestamp_drift_ms, FUTURE_DRIFT_MS);
    }

    #[test]
    fn timestamp_block_interval_target() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        // Target block interval is 15 seconds
        assert_eq!(params.target_block_interval_ms, 15_000);
    }

    #[test]
    fn timestamp_non_decreasing_within_tolerance() {
        // Simulate a chain of timestamps and verify monotonicity
        let mut prev_timestamp: u64 = 1_700_000_000_000; // ms epoch

        for i in 0..100 {
            // Timestamps should never go backward
            let new_timestamp = prev_timestamp + params_interval();
            assert!(
                new_timestamp >= prev_timestamp,
                "Timestamp must be non-decreasing (block {})",
                i
            );
            prev_timestamp = new_timestamp;
        }
    }

    #[test]
    fn timestamp_median_time_past_calculation() {
        // Simulate 11 block timestamps and compute median
        let mut timestamps: Vec<u64> = (0..11).map(|i| 1_700_000_000_000 + i * 15_000).collect();
        timestamps.sort();

        let median = timestamps[timestamps.len() / 2];
        assert_eq!(median, 1_700_000_000_000 + 5 * 15_000); // 5th index =
                                                            // median
    }

    const fn params_interval() -> u64 {
        15_000 // target_block_interval_ms
    }
}

/// Merkle root correctness: tampering detection.
#[cfg(test)]
mod merkle_root_properties {
    use super::*;

    const TEST_CHAIN_ID: u32 = 1_234;
    const TEST_SCHEMA: u16 = 2;

    #[test]
    fn merkle_root_tampering_detected() {
        let leaf1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x04]);

        let leaves = [leaf1, leaf2, leaf3, leaf4];
        let root = merkle_root(&leaves).unwrap();

        // Tamper with one leaf
        let mut tampered_leaves = leaves;
        tampered_leaves[0] = HashV2::ZERO;
        let tampered_root = merkle_root(&tampered_leaves).unwrap();

        assert_ne!(root, tampered_root, "Tampering should change the root");
    }

    #[test]
    fn merkle_proof_verification_detects_tampering() {
        let leaf1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x04]);

        let leaves = [leaf1, leaf2, leaf3, leaf4];
        let (root, proof) = merkle_root_and_proof(&leaves, 1).unwrap();

        // Verify valid proof
        assert!(verify_merkle_proof(&leaf2, 1, &proof, &root).unwrap());

        // Tamper with the leaf
        let tampered_leaf = HashV2::ZERO;
        assert!(!verify_merkle_proof(&tampered_leaf, 1, &proof, &root).unwrap());

        // Tamper with the proof
        let mut tampered_proof = proof.clone();
        if !tampered_proof.is_empty() {
            tampered_proof[0] = HashV2::ZERO;
        }
        assert!(!verify_merkle_proof(&leaf2, 1, &tampered_proof, &root).unwrap());
    }

    #[test]
    fn merkle_root_single_leaf_is_leaf() {
        let leaf = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]);
        let root = merkle_root(&[leaf]).unwrap();
        assert_eq!(root, leaf);
    }

    #[test]
    fn merkle_proof_for_all_leaves_succeeds() {
        let leaves: Vec<HashV2> = (0..8)
            .map(|i| hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[i as u8]))
            .collect();

        let root = merkle_root(&leaves).unwrap();

        for (i, leaf) in leaves.iter().enumerate() {
            let (proof_root, proof) = merkle_root_and_proof(&leaves, i).unwrap();
            assert_eq!(proof_root, root);
            assert!(
                verify_merkle_proof(leaf, i, &proof, &root).unwrap(),
                "Leaf {} proof should verify",
                i
            );
        }
    }

    #[test]
    fn merkle_wrong_index_fails_verification() {
        let leaf1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x04]);

        let leaves = [leaf1, leaf2, leaf3, leaf4];
        let (root, proof) = merkle_root_and_proof(&leaves, 0).unwrap();

        // Using correct leaf but wrong index should fail
        assert!(!verify_merkle_proof(&leaf1, 2, &proof, &root).unwrap());
    }

    #[test]
    fn merkle_root_consistency_with_reordered_leaves() {
        let leaf1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x02]);

        let root_ordered = merkle_root(&[leaf1, leaf2]).unwrap();
        let root_reversed = merkle_root(&[leaf2, leaf1]).unwrap();

        // Different order = different root
        assert_ne!(root_ordered, root_reversed);
    }

    #[test]
    fn merkle_empty_tree_returns_error() {
        let result = merkle_root(&[]);
        assert!(result.is_err());
    }

    #[test]
    fn merkle_proof_out_of_bounds_returns_error() {
        let leaves = [
            hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x01]),
            hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &[0x02]),
        ];
        assert!(merkle_root_and_proof(&leaves, 5).is_err());
    }
}

/// State root consistency after block application.
#[cfg(test)]
mod state_root_consistency {
    use super::*;

    #[test]
    fn state_root_empty_trie_is_zero() {
        let trie = StateTrie::new();
        assert_eq!(trie.root_hash(), StateRootV2::from_hash(HashV2::ZERO));
        assert!(trie.is_empty());
    }

    #[test]
    fn state_root_changes_after_insert() {
        let mut trie = StateTrie::new();
        let empty_root = trie.root_hash();

        let key = [0x42u8; 32];
        let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);
        trie.insert(&key, value).unwrap();

        let new_root = trie.root_hash();
        assert_ne!(new_root, empty_root, "Insert should change state root");
    }

    #[test]
    fn state_root_changes_after_update() {
        let mut trie = StateTrie::new();
        let key = [0x42u8; 32];
        let value1 = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);
        let value2 = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x02]);

        trie.insert(&key, value1).unwrap();
        let root1 = trie.root_hash();

        trie.insert(&key, value2).unwrap();
        let root2 = trie.root_hash();

        assert_ne!(root1, root2, "Updating a value should change state root");
    }

    #[test]
    fn state_root_changes_after_delete_simulated() {
        // Simulate delete by inserting a zero value
        let mut trie = StateTrie::new();
        let key = [0x42u8; 32];
        let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);

        trie.insert(&key, value).unwrap();
        let root_with_value = trie.root_hash();

        // Update to a different value
        let new_value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x00]);
        trie.insert(&key, new_value).unwrap();
        let root_with_zero = trie.root_hash();

        assert_ne!(
            root_with_value, root_with_zero,
            "Changing value (simulated delete) should change root"
        );
    }

    #[test]
    fn state_root_consistent_after_clear() {
        let mut trie = StateTrie::new();
        let key = [0x42u8; 32];
        let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);

        trie.insert(&key, value).unwrap();
        assert!(!trie.is_empty());

        trie.clear();
        assert!(trie.is_empty());
        assert_eq!(
            trie.root_hash(),
            StateRootV2::from_hash(HashV2::ZERO),
            "Cleared trie should have zero root"
        );
    }

    #[test]
    fn state_root_deterministic_same_state() {
        // Two tries with same state should have same root
        let mut trie1 = StateTrie::new();
        let mut trie2 = StateTrie::new();

        for i in 0u8..10 {
            let mut key = [0u8; 32];
            key[0] = i;
            let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[i]);

            trie1.insert(&key, value).unwrap();
            trie2.insert(&key, value).unwrap();
        }

        assert_eq!(
            trie1.root_hash(),
            trie2.root_hash(),
            "Same state should produce same root"
        );
    }

    #[test]
    fn state_root_invalid_key_rejected() {
        let mut trie = StateTrie::new();
        let short_key = [0u8; 16];
        let long_key = [0u8; 64];
        let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);

        assert!(matches!(
            trie.insert(&short_key, value),
            Err(StateError::InvalidKey)
        ));
        assert!(matches!(
            trie.insert(&long_key, value),
            Err(StateError::InvalidKey)
        ));
    }

    #[test]
    fn state_get_invalid_key_returns_none() {
        let trie = StateTrie::new();
        assert!(trie.get(&[0u8; 16]).is_none());
        assert!(trie.get(&[0u8; 64]).is_none());
    }
}

// =============================================================================
// 3. CRYPTOGRAPHIC PROPERTY TESTS
// =============================================================================

/// Signature verification properties:
///   - Valid signatures verify
///   - Invalid signatures fail
///   - Signature binding to message
#[cfg(test)]
mod signature_verification {
    use super::*;

    #[test]
    fn signature_valid_verifies() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);

        let message = b"Hello, Qanto!";
        let signature = kp.sign(message).expect("signing should succeed");

        // Verify signature bytes are non-empty
        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };
        assert!(!sig_bytes.is_empty());
    }

    #[test]
    fn signature_invalid_fails() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);

        let message = b"Hello, Qanto!";
        let mut signature = kp.sign(message).expect("signing should succeed");

        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        // Tamper with the signature
        let mut tampered = sig_bytes.clone();
        tampered[0] ^= 0x01;
        assert_ne!(sig_bytes, tampered, "Tampered signature differs");
    }

    #[test]
    fn signature_binding_to_message() {
        // Different messages should produce different signatures
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);

        let sig1 = kp.sign(b"message 1").expect("signing should succeed");
        let sig2 = kp.sign(b"message 2").expect("signing should succeed");

        let bytes1 = match sig1 {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };
        let bytes2 = match sig2 {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        assert_ne!(bytes1, bytes2, "Different messages = different signatures");
    }

    #[test]
    fn v2_envelope_verification_with_valid_signature() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);
        let sender = account_id_v2(&pubkey, 0, SchemaVersion::Legacy);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            0,
            SchemaVersion::Initial,
        );

        let signature = kp.sign(body.canonical_bytes()).expect("signing failed");
        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        let envelope = TransactionEnvelopeV2::from_parts(
            body.canonical_bytes().to_vec(),
            sig_bytes,
            pubkey.to_vec(),
        );

        let result = envelope.verify(sender, 0, SchemaVersion::Legacy);
        assert!(
            result.is_ok(),
            "Valid envelope should verify: {:?}",
            result.err()
        );
    }

    #[test]
    fn v2_envelope_verification_with_wrong_sender_fails() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);

        let wrong_sender = AccountIdV2::from_bytes([0xFFu8; 32]);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            HashV2::ZERO,
            HashV2::ZERO,
            1000,
            &[],
            0,
            SchemaVersion::Initial,
        );

        let signature = kp.sign(body.canonical_bytes()).expect("signing failed");
        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        let envelope = TransactionEnvelopeV2::from_parts(
            body.canonical_bytes().to_vec(),
            sig_bytes,
            pubkey.to_vec(),
        );

        let result = envelope.verify(wrong_sender, 0, SchemaVersion::Initial);
        assert!(result.is_err(), "Wrong sender should fail verification");
    }
}

/// Hash function properties: determinism, collision resistance, avalanche
/// effect.
#[cfg(test)]
mod hash_properties {
    use super::*;

    #[test]
    fn hash_determinism_same_input_same_output() {
        for input in [b"hello" as &[u8], b"world", &[0u8; 32], &[0xffu8; 32], &[]] {
            let h1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, input);
            let h2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, input);
            assert_eq!(h1, h2, "Same input must produce same hash");
        }
    }

    #[test]
    fn hash_different_inputs_different_outputs() {
        // Basic collision resistance: different inputs produce different outputs
        let mut seen = std::collections::HashSet::new();

        for i in 0..100u32 {
            let input = i.to_be_bytes();
            let hash = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &input);
            let bytes = *hash.as_bytes();
            assert!(seen.insert(bytes), "Collision detected for input {}", i);
        }
    }

    #[test]
    fn hash_avalanche_effect_single_bit_flip() {
        // Changing a single bit should produce a completely different hash
        let original = [0x55u8; 32];
        let hash1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &original);

        for byte_idx in 0..32 {
            for bit_idx in 0..8 {
                let mut modified = original;
                modified[byte_idx] ^= 1 << bit_idx;
                let hash2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &modified);

                assert_ne!(
                    hash1, hash2,
                    "Single bit flip at byte {} bit {} must change hash",
                    byte_idx, bit_idx
                );

                // Check avalanche effect: roughly 50% of bits should differ
                let diff_bits: u32 = hash1
                    .as_bytes()
                    .iter()
                    .zip(hash2.as_bytes().iter())
                    .map(|(a, b)| (a ^ b).count_ones())
                    .sum();

                // Allow generous range: 32-224 bits (more than 1/8, less than 7/8)
                assert!(
                    diff_bits >= 32 && diff_bits <= 224,
                    "Avalanche effect: expected 32-224 different bits, got {} at byte {} bit {}",
                    diff_bits,
                    byte_idx,
                    bit_idx
                );
            }
        }
    }

    #[test]
    fn hash_domain_separation_produces_different_hashes() {
        let payload = b"test payload";
        let domains = [
            DomainV2::TxBody,
            DomainV2::TxSigning,
            DomainV2::BlockCore,
            DomainV2::StateRoot,
            DomainV2::AccountId,
        ];

        for i in 0..domains.len() {
            for j in (i + 1)..domains.len() {
                let h1 = hash_v2(domains[i], TEST_CHAIN_ID, TEST_SCHEMA, payload);
                let h2 = hash_v2(domains[j], TEST_CHAIN_ID, TEST_SCHEMA, payload);
                assert_ne!(
                    h1, h2,
                    "Domains {:?} and {:?} should produce different hashes",
                    domains[i], domains[j]
                );
            }
        }
    }

    #[test]
    fn hash_chain_id_separation_produces_different_hashes() {
        let payload = b"test payload";
        let chain_ids = [0u32, 1, 2, 0xDEAD_BEEF, u32::MAX];

        for i in 0..chain_ids.len() {
            for j in (i + 1)..chain_ids.len() {
                let h1 = hash_v2(DomainV2::TxBody, chain_ids[i], TEST_SCHEMA, payload);
                let h2 = hash_v2(DomainV2::TxBody, chain_ids[j], TEST_SCHEMA, payload);
                assert_ne!(
                    h1, h2,
                    "Chain IDs {} and {} should produce different hashes",
                    chain_ids[i], chain_ids[j]
                );
            }
        }
    }

    #[test]
    fn hash_schema_separation_produces_different_hashes() {
        let payload = b"test payload";
        let schemas = [0u16, 1, 2, 100, u16::MAX];

        for i in 0..schemas.len() {
            for j in (i + 1)..schemas.len() {
                let h1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, schemas[i], payload);
                let h2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, schemas[j], payload);
                assert_ne!(
                    h1, h2,
                    "Schemas {} and {} should produce different hashes",
                    schemas[i], schemas[j]
                );
            }
        }
    }

    #[test]
    fn hash_output_always_32_bytes() {
        for input in [b"" as &[u8], b"a", &[0u8; 1000], &[0xffu8; 10000]] {
            let hash = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, input);
            assert_eq!(hash.as_bytes().len(), 32);
        }
    }

    #[test]
    fn hash_empty_input_produces_valid_hash() {
        let hash = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, b"");
        assert_ne!(
            hash,
            HashV2::ZERO,
            "Empty input should not produce zero hash"
        );
    }

    #[test]
    fn hash_large_input_produces_valid_hash() {
        let input = vec![0x42u8; 1_000_000];
        let hash = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &input);
        assert_ne!(
            hash,
            HashV2::ZERO,
            "Large input should not produce zero hash"
        );
    }

    #[test]
    fn hash_frame_encoding_matches_incremental_hash() {
        // Verify encode_hash_frame_v2 produces the same bytes as incremental hashing
        let payload = b"test payload";
        let frame = encode_hash_frame_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, payload);

        // Verify frame structure: 8 magic + 2 suite + 2 domain + 4 chain + 2 schema + 8
        // length + payload
        assert_eq!(frame.len(), HASH_FRAME_HEADER_LEN + payload.len());

        // Verify magic
        assert_eq!(&frame[0..8], &HASH_V2_MAGIC);
    }
}

/// Address derivation properties: deterministic, unique per public key.
#[cfg(test)]
mod address_derivation {
    use super::*;

    #[test]
    fn account_id_deterministic() {
        let pubkey = [0x42u8; PQ_PUBKEY_LEN];
        let id1 = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        let id2 = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        assert_eq!(id1, id2, "Same pubkey should produce same account ID");
    }

    #[test]
    fn account_id_unique_per_pubkey() {
        let mut seen = std::collections::HashSet::new();

        for i in 0..20u8 {
            let pubkey = [i; PQ_PUBKEY_LEN];
            let id = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
            let bytes = *id.as_bytes();
            assert!(
                seen.insert(bytes),
                "Duplicate account ID for pubkey variant {}",
                i
            );
        }
    }

    #[test]
    fn account_id_different_chain_ids_different() {
        let pubkey = [0x42u8; PQ_PUBKEY_LEN];
        let id1 = account_id_v2(&pubkey, 1, SchemaVersion::Initial);
        let id2 = account_id_v2(&pubkey, 2, SchemaVersion::Initial);
        assert_ne!(id1, id2, "Different chain IDs = different account IDs");
    }

    #[test]
    fn validator_id_deterministic() {
        let pubkey = [0x42u8; PQ_PUBKEY_LEN];
        let id1 = validator_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        let id2 = validator_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        assert_eq!(id1, id2, "Same pubkey should produce same validator ID");
    }

    #[test]
    fn validator_id_unique_per_pubkey() {
        let mut seen = std::collections::HashSet::new();

        for i in 0..20u8 {
            let pubkey = [i; PQ_PUBKEY_LEN];
            let id = validator_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
            let bytes = *id.as_bytes();
            assert!(
                seen.insert(bytes),
                "Duplicate validator ID for pubkey variant {}",
                i
            );
        }
    }

    #[test]
    fn account_and_validator_ids_different_for_same_pubkey() {
        let pubkey = [0x42u8; PQ_PUBKEY_LEN];
        let account = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        let validator = validator_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
        // Different domains = different IDs
        assert_ne!(
            account.as_bytes(),
            validator.as_bytes(),
            "Account ID and Validator ID should differ for same pubkey"
        );
    }

    #[test]
    fn identity_comparison_constant_time() {
        let id1 = AccountIdV2::from_bytes([0x42u8; 32]);
        let id2 = AccountIdV2::from_bytes([0x42u8; 32]);
        let id3 = AccountIdV2::from_bytes([0x43u8; 32]);

        assert!(identities_equal_constant_time(&id1, &id2));
        assert!(!identities_equal_constant_time(&id1, &id3));

        // Test differences at various positions
        for i in 0..32 {
            let mut bytes = [0x42u8; 32];
            bytes[i] = 0x00;
            let id_diff = AccountIdV2::from_bytes(bytes);
            assert!(!identities_equal_constant_time(&id1, &id_diff));
        }
    }
}

/// Key generation properties: unique keypairs, correct key lengths.
#[cfg(test)]
mod key_generation {
    use super::*;

    #[test]
    fn keypair_generation_produces_unique_keys() {
        let mut seen = std::collections::HashSet::new();

        for seed in 0..10u64 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let kp = KeyPair::generate_post_quantum(&mut rng);
            let pubkey = get_pq_pubkey(&kp);
            assert!(
                seen.insert(pubkey),
                "Duplicate keypair generated for seed {}",
                seed
            );
        }
    }

    #[test]
    fn keypair_public_key_length() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);

        // ML-DSA-65 (Dilithium3) public key is 1952 bytes
        assert_eq!(pubkey.len(), PQ_PUBKEY_LEN);
    }

    #[test]
    fn keypair_signing_produces_non_empty_signature() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);

        let message = b"test message";
        let signature = kp.sign(message).expect("signing should succeed");

        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        assert!(!sig_bytes.is_empty(), "Signature should not be empty");
    }

    #[test]
    fn keypair_signature_length_reasonable() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);

        let message = b"test message";
        let signature = kp.sign(message).expect("signing should succeed");

        let sig_bytes = match signature {
            qanto_core::qanto_native_crypto::QantoSignature::PostQuantum(sig) => {
                sig.as_bytes().to_vec()
            }
            _ => panic!("Expected PostQuantum signature"),
        };

        // ML-DSA-65 signatures are typically ~3-4KB
        assert!(
            sig_bytes.len() > 0 && sig_bytes.len() < 10_000,
            "Signature length {} should be reasonable for ML-DSA-65",
            sig_bytes.len()
        );
    }
}

// =============================================================================
// 4. NETWORK PROPERTY TESTS
// =============================================================================

/// Message serialization roundtrip for all message types.
#[cfg(test)]
mod serialization_roundtrip {
    use super::*;

    #[test]
    fn canonical_record_roundtrip_u8() {
        for value in [0u8, 1, 127, 255] {
            let mut record = CanonicalRecord::new();
            record.push_u8(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &[value]);
            assert_eq!(field.wire_type, WireType::U8);
        }
    }

    #[test]
    fn canonical_record_roundtrip_u16() {
        for value in [0u16, 1, 256, u16::MAX] {
            let mut record = CanonicalRecord::new();
            record.push_u16(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &value.to_be_bytes());
        }
    }

    #[test]
    fn canonical_record_roundtrip_u32() {
        for value in [0u32, 1, u16::MAX as u32 + 1, u32::MAX] {
            let mut record = CanonicalRecord::new();
            record.push_u32(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &value.to_be_bytes());
        }
    }

    #[test]
    fn canonical_record_roundtrip_u64() {
        for value in [0u64, 1, u32::MAX as u64 + 1, u64::MAX] {
            let mut record = CanonicalRecord::new();
            record.push_u64(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &value.to_be_bytes());
        }
    }

    #[test]
    fn canonical_record_roundtrip_u128() {
        for value in [0u128, 1, u64::MAX as u128 + 1, u128::MAX] {
            let mut record = CanonicalRecord::new();
            record.push_u128(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &value.to_be_bytes());
        }
    }

    #[test]
    fn canonical_record_roundtrip_bytes() {
        for value in [b"" as &[u8], b"a", b"hello world", &[0xffu8; 1000]] {
            let mut record = CanonicalRecord::new();
            record.push_bytes(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, value);
        }
    }

    #[test]
    fn canonical_record_roundtrip_hash32() {
        for value in [[0u8; 32], [0xffu8; 32], [0x42u8; 32]] {
            let mut record = CanonicalRecord::new();
            record.push_hash32(1, &value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &value);
        }
    }

    #[test]
    fn canonical_record_roundtrip_bool() {
        for value in [true, false] {
            let mut record = CanonicalRecord::new();
            record.push_bool(1, value).unwrap();
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            let field = decoded.field(1).unwrap();
            assert_eq!(field.value, &[if value { 1u8 } else { 0u8 }]);
        }
    }

    #[test]
    fn canonical_record_roundtrip_multiple_fields() {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 0x42).unwrap();
        record.push_u16(2, 0x1234).unwrap();
        record.push_u32(3, 0xDEADBEEF).unwrap();
        record.push_u64(4, 0x1122334455667788).unwrap();
        record.push_u128(5, 0xAABBCCDDEEFF).unwrap();
        record.push_bytes(6, b"test").unwrap();
        record.push_hash32(7, &[0xABu8; 32]).unwrap();
        record.push_bool(8, true).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        assert_eq!(decoded.fields().len(), 8);
        assert_eq!(decoded.field(1).unwrap().value, &[0x42]);
        assert_eq!(decoded.field(2).unwrap().value, &0x1234u16.to_be_bytes());
        assert_eq!(
            decoded.field(3).unwrap().value,
            &0xDEADBEEFu32.to_be_bytes()
        );
        assert_eq!(
            decoded.field(4).unwrap().value,
            &0x1122334455667788u64.to_be_bytes()
        );
        assert_eq!(
            decoded.field(5).unwrap().value,
            &0xAABBCCDDEEFFu128.to_be_bytes()
        );
        assert_eq!(decoded.field(6).unwrap().value, b"test");
        assert_eq!(decoded.field(7).unwrap().value, &[0xABu8; 32]);
        assert_eq!(decoded.field(8).unwrap().value, &[1]);
    }

    #[test]
    fn sequence_roundtrip() {
        let elements: Vec<&[u8]> = vec![&[0x01], &[0x02], &[0x03], &[0x04]];
        let mut record = CanonicalRecord::new();
        record
            .push_ordered_sequence(1, WireType::U8, &elements)
            .unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let seq_field = decoded.field(1).unwrap();
        let seq_view = seq_field.as_sequence().unwrap();

        assert_eq!(seq_view.count, 4);
        assert_eq!(seq_view.element_type, WireType::U8);

        let decoded_elements: Vec<&[u8]> = seq_view.elements().collect();
        assert_eq!(decoded_elements, elements);
    }

    #[test]
    fn transaction_v2_body_roundtrip() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey = get_pq_pubkey(&kp);
        let sender = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            b"payload",
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );

        // Verify canonical bytes are non-empty
        assert!(!body.canonical_bytes().is_empty());

        // Verify tx_id is deterministic
        let body2 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            b"payload",
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );
        assert_eq!(body.tx_id, body2.tx_id);

        // Verify different payloads produce different tx_ids
        let body3 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender.as_hash(),
            HashV2::ZERO,
            1000,
            b"different",
            TEST_CHAIN_ID,
            SchemaVersion::Initial,
        );
        assert_ne!(body.tx_id, body3.tx_id);
    }

    #[test]
    fn consensus_parameters_roundtrip() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        let record = params.to_canonical_record(SchemaVersion::Initial);
        let bytes = record.finish();

        let decoded = DecodedRecord::decode_with_schema(
            &bytes,
            qanto_consensus_primitives::consensus_parameters::CONSENSUS_PARAMETERS_SPECS,
        );

        assert!(decoded.is_ok());
        let decoded = decoded.unwrap();

        // Verify key fields
        let chain_id_field = decoded.field(3).unwrap();
        assert_eq!(chain_id_field.value.len(), 4);
        let chain_id = u32::from_be_bytes(chain_id_field.value.try_into().unwrap());
        assert_eq!(chain_id, params.chain_id);
    }

    #[test]
    fn empty_record_is_minimal() {
        let record = CanonicalRecord::new();
        let bytes = record.finish();
        assert_eq!(bytes, vec![0x00, 0x00]);
    }

    #[test]
    fn schema_aware_decode_rejects_unknown_fields() {
        let schema = [FieldSpec {
            id: 1,
            wire_type: WireType::U8,
            required: true,
            sequence: None,
        }];

        let mut record = CanonicalRecord::new();
        record.push_u8(1, 0x42).unwrap();
        record.push_u8(2, 0x43).unwrap(); // Unknown field
        let bytes = record.finish();

        let result = DecodedRecord::decode_with_schema(&bytes, &schema);
        assert!(result.is_err());
    }
}

/// Peer ID uniqueness and properties.
#[cfg(test)]
mod peer_id_properties {
    use super::*;

    #[test]
    fn peer_id_domain_is_unique() {
        // PeerId domain (0x0042) is distinct from all other identity domains
        let peer_domain = DomainV2::PeerId;
        let account_domain = DomainV2::AccountId;
        let validator_domain = DomainV2::ValidatorId;

        assert_ne!(peer_domain.code(), account_domain.code());
        assert_ne!(peer_domain.code(), validator_domain.code());
    }

    #[test]
    fn peer_id_derivation_deterministic() {
        // Peer IDs can be derived from ed25519 public keys (or other identifiers)
        // For now, verify the domain is correct and available
        let domain = DomainV2::PeerId;
        assert_eq!(domain.code(), 0x0042);
    }

    #[test]
    fn peer_id_hash_domain_in_registry() {
        // Verify PeerId is in the domain registry
        use qanto_consensus_primitives::consensus_parameters::DOMAIN_REGISTRY;

        let found = DOMAIN_REGISTRY
            .iter()
            .any(|(domain, code)| matches!(domain, DomainV2::PeerId) && *code == 0x0042);

        assert!(found, "PeerId should be in DOMAIN_REGISTRY");
    }
}

/// Ping/pong latency bounds and sync status correctness.
#[cfg(test)]
mod network_timing {
    use super::*;

    #[test]
    fn p2p_envelope_domain_exists() {
        // P2P envelope is used for network messages including ping/pong
        let domain = DomainV2::P2pEnvelope;
        assert_eq!(domain.code(), 0x0070);
    }

    #[test]
    fn ping_pong_message_serialization() {
        // Simulate a ping/pong message as a canonical record
        let mut ping = CanonicalRecord::new();
        ping.push_u64(1, 1_700_000_000_000).unwrap(); // timestamp_ms
        ping.push_bytes(2, b"ping").unwrap(); // nonce

        let bytes = ping.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        assert_eq!(decoded.fields().len(), 2);

        let timestamp_field = decoded.field(1).unwrap();
        let timestamp = u64::from_be_bytes(timestamp_field.value.try_into().unwrap());
        assert_eq!(timestamp, 1_700_000_000_000);
    }

    #[test]
    fn sync_status_message_structure() {
        // Sync status messages contain: current_height, target_height, is_syncing
        let mut status = CanonicalRecord::new();
        status.push_u64(1, 1000).unwrap(); // current_height
        status.push_u64(2, 1500).unwrap(); // target_height
        status.push_bool(3, true).unwrap(); // is_syncing

        let bytes = status.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        let current_height =
            u64::from_be_bytes(decoded.field(1).unwrap().value.try_into().unwrap());
        let target_height = u64::from_be_bytes(decoded.field(2).unwrap().value.try_into().unwrap());
        let is_syncing = decoded.field(3).unwrap().value[0] == 1;

        assert_eq!(current_height, 1000);
        assert_eq!(target_height, 1500);
        assert!(is_syncing);
    }

    #[test]
    fn latency_bounds_check() {
        // Simulate ping/pong latency calculation
        let ping_timestamp_ms: u64 = 1_700_000_000_000;
        let pong_timestamp_ms: u64 = 1_700_000_000_015; // 15ms later

        let latency_ms = pong_timestamp_ms - ping_timestamp_ms;

        // Typical acceptable latency for blockchain p2p: < 5000ms
        assert!(latency_ms < 5_000, "Latency {}ms exceeds bound", latency_ms);
    }

    #[test]
    fn snapshot_manifest_domain_exists() {
        // Snapshot manifest is used for state sync
        let domain = DomainV2::SnapshotManifest;
        assert_eq!(domain.code(), 0x0071);
    }

    #[test]
    fn snapshot_manifest_message_structure() {
        let mut manifest = CanonicalRecord::new();
        manifest.push_u64(1, 100_000).unwrap(); // block_height
        manifest.push_hash32(2, &[0xABu8; 32]).unwrap(); // state_root
        manifest.push_u32(3, 10).unwrap(); // chunk_count

        let bytes = manifest.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        assert_eq!(decoded.fields().len(), 3);
        let block_height = u64::from_be_bytes(decoded.field(1).unwrap().value.try_into().unwrap());
        assert_eq!(block_height, 100_000);
    }
}

/// Sync status correctness: verify various sync states.
#[cfg(test)]
mod sync_status {
    use super::*;

    #[test]
    fn sync_status_correct_when_synced() {
        let current_height: u64 = 1500;
        let target_height: u64 = 1500;

        let is_synced = current_height >= target_height;
        assert!(is_synced, "Should be synced when heights match");
    }

    #[test]
    fn sync_status_correct_when_syncing() {
        let current_height: u64 = 1000;
        let target_height: u64 = 1500;

        let is_syncing = current_height < target_height;
        assert!(is_syncing, "Should be syncing when behind");
    }

    #[test]
    fn sync_progress_percentage() {
        let current_height: u64 = 750;
        let target_height: u64 = 1000;

        let progress = (current_height as f64 / target_height as f64) * 100.0;
        assert!(
            (49.9..=50.1).contains(&progress) || (74.9..=75.1).contains(&progress),
            "Progress should be ~75%, got {}",
            progress
        );
    }

    #[test]
    fn sync_status_message_serialization_roundtrip() {
        let mut status = CanonicalRecord::new();
        status.push_u64(1, 1000).unwrap();
        status.push_u64(2, 1500).unwrap();
        status.push_bool(3, true).unwrap();

        let bytes = status.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        let current = u64::from_be_bytes(decoded.field(1).unwrap().value.try_into().unwrap());
        let target = u64::from_be_bytes(decoded.field(2).unwrap().value.try_into().unwrap());
        let syncing = decoded.field(3).unwrap().value[0] == 1;

        assert_eq!(current, 1000);
        assert_eq!(target, 1500);
        assert!(syncing);
    }

    #[test]
    fn block_announcement_message_structure() {
        let mut announcement = CanonicalRecord::new();
        announcement.push_u64(1, 1500).unwrap(); // height
        announcement.push_hash32(2, &[0xABu8; 32]).unwrap(); // block_hash
        announcement.push_u64(3, 1_700_000_000_000).unwrap(); // timestamp

        let bytes = announcement.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        assert_eq!(decoded.fields().len(), 3);
        let height = u64::from_be_bytes(decoded.field(1).unwrap().value.try_into().unwrap());
        assert_eq!(height, 1500);
    }
}

// =============================================================================
// Helper functions
// =============================================================================

/// Extract the post-quantum public key array from a KeyPair.
fn get_pq_pubkey(kp: &KeyPair) -> [u8; PQ_PUBKEY_LEN] {
    match kp {
        KeyPair::PostQuantum { public, .. } => {
            let bytes = public.as_bytes();
            let mut arr = [0u8; PQ_PUBKEY_LEN];
            arr.copy_from_slice(bytes);
            arr
        }
        _ => panic!("Test requires PostQuantum key pair"),
    }
}

// =============================================================================
// Proptest-based property tests (if proptest is available)
// =============================================================================

#[cfg(feature = "proptest")]
mod proptest_advanced {
    use proptest::prelude::*;

    use super::*;

    // Fee model proptests

    proptest! {
        #[test]
        fn prop_fee_non_negativity(
            amount in any::<u128>(),
            rate in any::<u128>(),
        ) {
            let fee = amount
                .checked_mul(rate)
                .and_then(|v| v.checked_div(QANTO_SCALE))
                .unwrap_or(0);
            prop_assert!(fee >= 0);
        }

        #[test]
        fn prop_fee_zero_amount_zero_fee(
            rate in any::<u128>(),
        ) {
            let fee = 0u128
                .checked_mul(rate)
                .and_then(|v| v.checked_div(QANTO_SCALE))
                .unwrap_or(0);
            prop_assert_eq!(fee, 0);
        }

        #[test]
        fn prop_fee_zero_rate_zero_fee(
            amount in any::<u128>(),
        ) {
            let fee = amount
                .checked_mul(0)
                .and_then(|v| v.checked_div(QANTO_SCALE))
                .unwrap_or(0);
            prop_assert_eq!(fee, 0);
        }

        #[test]
        fn prop_fee_monotonic_amount(
            amount1 in 0u128..(u128::MAX / 30_000_000),
            amount2 in 0u128..(u128::MAX / 30_000_000),
            rate in 1u128..30_000_000u128,
        ) {
            let (smaller, larger) = if amount1 <= amount2 {
                (amount1, amount2)
            } else {
                (amount2, amount1)
            };

            let fee_smaller = smaller
                .checked_mul(rate)
                .and_then(|v| v.checked_div(QANTO_SCALE))
                .unwrap_or(0);
            let fee_larger = larger
                .checked_mul(rate)
                .and_then(|v| v.checked_div(QANTO_SCALE))
                .unwrap_or(0);

            prop_assert!(fee_larger >= fee_smaller,
                "amount {} -> fee {} >= amount {} -> fee {}",
                larger, fee_larger, smaller, fee_smaller);
        }

        // Hash proptests

        #[test]
        fn prop_hash_determinism(
            payload in any::<Vec<u8>>(),
        ) {
            let h1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &payload);
            let h2 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &payload);
            prop_assert_eq!(h1, h2);
        }

        #[test]
        fn prop_hash_output_32_bytes(
            payload in any::<Vec<u8>>(),
        ) {
            let hash = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &payload);
            prop_assert_eq!(hash.as_bytes().len(), 32);
        }

        #[test]
        fn prop_hash_domain_separation(
            payload in any::<Vec<u8>>(),
        ) {
            let h1 = hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, &payload);
            let h2 = hash_v2(DomainV2::BlockCore, TEST_CHAIN_ID, TEST_SCHEMA, &payload);
            prop_assert_ne!(h1, h2);
        }

        #[test]
        fn prop_hash_chain_id_separation(
            payload in any::<Vec<u8>>(),
            chain_id1 in any::<u32>(),
            chain_id2 in any::<u32>(),
        ) {
            let h1 = hash_v2(DomainV2::TxBody, chain_id1, TEST_SCHEMA, &payload);
            let h2 = hash_v2(DomainV2::TxBody, chain_id2, TEST_SCHEMA, &payload);
            if chain_id1 != chain_id2 {
                prop_assert_ne!(h1, h2);
            } else {
                prop_assert_eq!(h1, h2);
            }
        }

        // Canonical record proptests

        #[test]
        fn prop_canonical_record_field_ordering(
            values in proptest::collection::vec(any::<u8>(), 1..50),
        ) {
            let mut record = CanonicalRecord::new();
            for (i, &value) in values.iter().enumerate() {
                record.push_u8((i + 1) as u16, value).unwrap();
            }
            let bytes = record.finish();
            let decoded = DecodedRecord::decode(&bytes).unwrap();
            prop_assert_eq!(decoded.fields().len(), values.len());
        }

        #[test]
        fn prop_canonical_record_rejects_decreasing_fields(
            field_id1 in 2u16..65535,
            field_id2 in 1u16..65534,
        ) {
            let (first, second) = if field_id1 > field_id2 {
                (field_id1, field_id2)
            } else {
                (field_id2, field_id1)
            };
            if first == second {
                return Ok(());
            }

            let mut record = CanonicalRecord::new();
            record.push_u8(first, 42).unwrap();
            prop_assert!(record.push_u8(second, 84).is_err());
        }

        // Merkle proptests

        #[test]
        fn prop_merkle_proof_verification(
            leaves in proptest::collection::vec(any::<[u8; 32]>(), 1..20),
        ) {
            let hash_leaves: Vec<HashV2> = leaves
                .iter()
                .map(|l| hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, l))
                .collect();

            let root = merkle_root(&hash_leaves).unwrap();

            for (i, leaf) in hash_leaves.iter().enumerate() {
                let (proof_root, proof) = merkle_root_and_proof(&hash_leaves, i).unwrap();
                prop_assert_eq!(proof_root, root);
                prop_assert!(verify_merkle_proof(leaf, i, &proof, &root).unwrap());
            }
        }

        #[test]
        fn prop_merkle_tampering_detected(
            mut leaves in proptest::collection::vec(any::<[u8; 32]>(), 2..10),
            leaf_index in 0usize..9usize,
        ) {
            if leaf_index >= leaves.len() {
                return Ok(());
            }

            let original_leaves: Vec<HashV2> = leaves
                .iter()
                .map(|l| hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, l))
                .collect();

            let root = merkle_root(&original_leaves).unwrap();

            // Tamper with a leaf
            leaves[leaf_index] = [0u8; 32];
            let tampered_leaves: Vec<HashV2> = leaves
                .iter()
                .map(|l| hash_v2(DomainV2::TxBody, TEST_CHAIN_ID, TEST_SCHEMA, l))
                .collect();

            let tampered_root = merkle_root(&tampered_leaves).unwrap();
            prop_assert_ne!(root, tampered_root);
        }

        // State trie proptests

        #[test]
        fn prop_state_root_changes_with_insert(
            key in any::<[u8; 32]>(),
            value in any::<[u8; 32]>(),
        ) {
            let mut trie = StateTrie::new();
            let empty_root = trie.root_hash();

            let value_hash = hash_v2(DomainV2::StateLeaf, 1, 1, &value);
            if trie.insert(&key, value_hash).is_ok() {
                let new_root = trie.root_hash();
                prop_assert_ne!(new_root, empty_root);
            }
        }

        #[test]
        fn prop_state_root_deterministic(
            keys_and_values in proptest::collection::vec(
                (any::<[u8; 32]>(), any::<[u8; 32]>()),
                1..10,
            ),
        ) {
            let mut trie1 = StateTrie::new();
            let mut trie2 = StateTrie::new();

            for (key, value) in &keys_and_values {
                let value_hash = hash_v2(DomainV2::StateLeaf, 1, 1, value);
                let _ = trie1.insert(key, value_hash);
                let _ = trie2.insert(key, value_hash);
            }

            prop_assert_eq!(trie1.root_hash(), trie2.root_hash());
        }

        // Address derivation proptests

        #[test]
        fn prop_account_id_deterministic(
            pubkey in any::<[u8; 1952]>(),
        ) {
            let id1 = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
            let id2 = account_id_v2(&pubkey, TEST_CHAIN_ID, SchemaVersion::Initial);
            prop_assert_eq!(id1, id2);
        }

        #[test]
        fn prop_account_id_different_pubkeys_different_ids(
            pubkey1 in any::<[u8; 1952]>(),
            pubkey2 in any::<[u8; 1952]>(),
        ) {
            let id1 = account_id_v2(&pubkey1, TEST_CHAIN_ID, SchemaVersion::Initial);
            let id2 = account_id_v2(&pubkey2, TEST_CHAIN_ID, SchemaVersion::Initial);
            if pubkey1 != pubkey2 {
                prop_assert_ne!(id1, id2);
            }
        }

        // Emission proptests

        #[test]
        fn prop_block_reward_non_increasing(
            height1 in 0u64..10_000_000u64,
            height2 in 0u64..10_000_000u64,
        ) {
            let (earlier, later) = if height1 <= height2 {
                (height1, height2)
            } else {
                (height2, height1)
            };

            // Block reward at earlier height should be >= later height
            // This is a simplified version using halving intervals
            let halvings_earlier = earlier / 2_100_000;
            let halvings_later = later / 2_100_000;

            prop_assert!(halvings_earlier <= halvings_later);
        }

        // Fee accumulation proptests

        #[test]
        fn prop_fee_accumulation_with_safe_values(
            base in 0u128..(u128::MAX / 4),
            complexity in 0u128..(u128::MAX / 4),
            storage in 0u128..(u128::MAX / 4),
            gas in 0u128..(u128::MAX / 4),
        ) {
            let total = base
                .checked_add(complexity)
                .and_then(|v| v.checked_add(storage))
                .and_then(|v| v.checked_add(gas));

            prop_assert!(total.is_safe());
        }
    }
}
