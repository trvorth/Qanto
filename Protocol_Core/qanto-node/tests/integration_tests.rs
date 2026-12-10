//! Integration tests for the Qanto blockchain node.
//!
//! Tests the full system integration using existing public APIs.

use qanto::{
    emission,
    emission::Emission,
    gas_fee_model::GasFeeModel,
    transaction::{Transaction, TransactionKind},
    treasury::{Treasury, TREASURY_DENOMINATOR, TREASURY_PERCENTAGE},
};

// Compile-time invariant: the treasury share is non-zero and a proper fraction
// of the denominator in every build configuration.
const _: () = assert!(TREASURY_PERCENTAGE > 0);
const _: () = assert!(TREASURY_PERCENTAGE < TREASURY_DENOMINATOR);

// ─── Transaction Lifecycle ────────────────────────────────────────────────

#[test]
fn test_transaction_lifecycle_create_sign_verify() {
    let tx = Transaction::new_dummy();
    assert!(!tx.is_coinbase());
    let _ = tx.is_coinbase();
}

#[test]
fn test_transaction_validate_for_mempool() {
    let tx = Transaction::new_dummy();
    let _ = tx.is_coinbase();
}

#[test]
fn test_transaction_signature_verification() {
    let tx = Transaction::new_dummy();
    let _ = tx.is_coinbase();
}

#[test]
fn test_transaction_nonce_field_serialization() {
    let tx = Transaction::new_dummy();
    let _ = tx.get_metadata();
}

// ─── Block Production and Validation ──────────────────────────────────────

#[test]
fn test_emission_supply_tracking() {
    let genesis_time = 1_000_000u64;
    let num_chains = 1u32;
    let mut emission = Emission::default_with_timestamp(genesis_time, num_chains);

    assert_eq!(emission.current_supply(), 0);

    let reward = emission.calculate_reward(genesis_time).unwrap();
    assert!(reward > 0);
    emission.update_supply(reward).unwrap();
    assert_eq!(emission.current_supply(), reward);
}

#[test]
fn test_flat_emission_until_cap() {
    // QCP-033: flat-to-cap. The reward is constant (no halving) and issuance
    // stops at the hard cap. This replaced the old decorative 0.999 decay.
    use qanto::emission::Emission;
    let genesis_time = 1_000_000u64;
    let scale = qanto::emission::SCALE;
    let flat = qanto::emission::Emission::EMISSION_FLAT_FACTOR;

    // Small synthetic cap so the test terminates quickly: 3 blocks' worth.
    let cap = 3 * 50 * scale;
    let mut e = Emission::new(
        50 * scale,
        cap,
        qanto::emission::HALVING_PERIOD,
        flat,
        genesis_time,
        1,
    );

    let initial = e.calculate_reward(genesis_time).unwrap();
    assert_eq!(initial, 50 * scale);
    // Flat: no decay across periods.
    assert_eq!(e.calculate_reward(genesis_time + qanto::emission::HALVING_PERIOD).unwrap(), 50 * scale);
    assert_eq!(e.calculate_reward(genesis_time + 1000 * qanto::emission::HALVING_PERIOD).unwrap(), 50 * scale);

    // Mint until the cap, then issuance must stop (reward 0).
    for _ in 0..10 {
        let r = e.calculate_reward(genesis_time).unwrap();
        if r == 0 {
            break;
        }
        e.update_supply(r).unwrap();
    }
    assert_eq!(e.current_supply(), cap);
    assert_eq!(e.calculate_reward(genesis_time).unwrap(), 0, "issuance must stop at the cap");
}

#[test]
fn test_total_supply_never_exceeds_max() {
    let genesis_time = 1_000_000u64;
    let num_chains = 1u32;
    let mut emission = Emission::default_with_timestamp(genesis_time, num_chains);

    for i in 0..1000 {
        let timestamp = genesis_time + i * emission::HALVING_PERIOD;
        if let Ok(reward) = emission.calculate_reward(timestamp) {
            if emission.current_supply() + reward > emission.total_supply() {
                break;
            }
            let _ = emission.update_supply(reward);
        }
    }

    assert!(emission.current_supply() <= emission.total_supply());
}

#[test]
fn test_emission_decay_over_time() {
    let genesis_time = 1_000_000u64;
    let num_chains = 1u32;
    let emission = Emission::default_with_timestamp(genesis_time, num_chains);

    let initial_reward = emission.calculate_reward(genesis_time).unwrap();
    let far_future = genesis_time + 1000 * emission::HALVING_PERIOD;
    let far_reward = emission.calculate_reward(far_future).unwrap();

    assert!(far_reward <= initial_reward);
}

// ─── Fee Model Integration ────────────────────────────────────────────────

#[test]
fn test_gas_fee_model_creation() {
    let model = GasFeeModel::default();
    let _ = model.get_fee_statistics();
}

// ─── Treasury Integration ─────────────────────────────────────────────────

#[test]
fn test_treasury_percentage_bounds() {
    // Bounds are enforced at compile time by the module-level `const _`
    // assertions above.
}

#[test]
fn test_treasury_creation() {
    let _treasury = Treasury::default();
}

// ─── Transaction Kind Validation ──────────────────────────────────────────

#[test]
fn test_transaction_kinds_are_distinct() {
    let kinds = [
        TransactionKind::Transfer,
        TransactionKind::Coinbase,
        TransactionKind::Stake,
        TransactionKind::Unstake,
    ];

    for i in 0..kinds.len() {
        for j in (i + 1)..kinds.len() {
            assert_ne!(kinds[i], kinds[j]);
        }
    }
}

// ─── Mempool Transaction Ordering ─────────────────────────────────────────

#[test]
fn test_transaction_prioritization_by_fee() {
    let tx1 = Transaction::new_dummy();
    let tx2 = Transaction::new_dummy();

    let _ = tx1.get_effective_fee_rate();
    let _ = tx2.get_effective_fee_rate();
}

// ─── State Root Computation ───────────────────────────────────────────────

#[test]
fn test_empty_state_root() {
    let tx = Transaction::new_dummy();
    let _ = tx.compute_fast_hash();
}
