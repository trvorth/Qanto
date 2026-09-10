//! Economic Model Validation Tests for Qanto
//!
//! This module contains comprehensive tests that verify the economic model
//! of the Qanto blockchain, including:
//! 1. Validator revenue calculation (issuance + fees - costs)
//! 2. Miner profitability under different token prices
//! 3. Treasury sustainability (protocol fee share covers development costs)
//! 4. Zero-adoption survival (bootstrap incentives work when fees are near
//!    zero)
//! 5. Fee market dynamics (congestion multiplier affects fees correctly)

use ahash::AHashMap as HashMap;
use qanto::{
    emission::{Emission, HALVING_PERIOD},
    gas_fee_model::{
        FeeBreakdown, BASE_FEE_QANTO, CONGESTION_ADJUSTMENT_FACTOR_FIXED, CONGESTION_MULT_CEILING,
        CONGESTION_MULT_FLOOR, OVERLOAD_BASE_FIXED, TARGET_TPS, UTILIZATION_RAMP_FIXED,
        UTILIZATION_THRESHOLD_FIXED,
    },
    transaction::{Input, Output, Transaction, TransactionKind},
    treasury::{Treasury, TREASURY_DENOMINATOR, TREASURY_PERCENTAGE},
    types::{HomomorphicEncrypted, QuantumResistantSignature},
    COMMUNITY_ALLOC, ECO_DEV_ALLOC, LIQUIDITY_ALLOC, MAX_TOTAL_SUPPLY, QANTO_SCALE,
};
// ============================================================================
// Helper Functions
// ============================================================================

/// Create a simple test transaction
fn create_simple_transaction() -> Transaction {
    Transaction {
        id: "test_tx_001".to_string(),
        sender: "test_sender".to_string(),
        receiver: "test_receiver".to_string(),
        amount: 1_000_000_000, // 1 QAN
        fee: 1_000_000,
        gas_limit: 21000,
        gas_used: 0,
        gas_price: 1000,
        priority_fee: 0,
        inputs: vec![Input {
            tx_id: "prev_hash".to_string(),
            output_index: 0,
        }],
        outputs: vec![Output {
            address: "test_recipient".to_string(),
            amount: 1_000_000_000,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        }],
        timestamp: 1640995200,
        metadata: HashMap::new(),
        signature: QuantumResistantSignature::default(),
        fee_breakdown: None,
        transaction_kind: TransactionKind::Transfer,
        chain_id: 1234,
        nonce: 0,
    }
}

/// Create a smart contract transaction
fn create_contract_transaction() -> Transaction {
    let mut metadata = HashMap::new();
    metadata.insert("contract_call".to_string(), "true".to_string());
    Transaction {
        id: "test_tx_contract".to_string(),
        sender: "test_sender".to_string(),
        receiver: "test_contract".to_string(),
        amount: 0,
        fee: 1_000_000,
        gas_limit: 100000,
        gas_used: 0,
        gas_price: 1000,
        priority_fee: 0,
        inputs: vec![Input {
            tx_id: "prev_hash".to_string(),
            output_index: 0,
        }],
        outputs: vec![Output {
            address: "test_contract".to_string(),
            amount: 0,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        }],
        timestamp: 1640995200,
        metadata,
        signature: QuantumResistantSignature::default(),
        fee_breakdown: None,
        transaction_kind: TransactionKind::Transfer,
        chain_id: 1234,
        nonce: 0,
    }
}

/// Calculate revenue for a validator/miner
/// Revenue = Issuance (block reward) + Transaction Fees - Costs
fn calculate_validator_revenue(
    block_reward: u128,
    total_fees: u128,
    operational_costs: u128,
) -> u128 {
    block_reward
        .saturating_add(total_fees)
        .saturating_sub(operational_costs)
}

/// Calculate profitability ratio (revenue / costs)
/// Returns true if profitable (revenue > costs)
fn is_profitable(revenue: u128, costs: u128) -> bool {
    if costs == 0 {
        return true;
    }
    revenue > costs
}
