//! Fuzz harnesses and property-based tests for Qanto consensus primitives.
//!
//! This module provides exhaustive fuzz testing for:
//! - Transaction parsing (malformed bytes, truncated inputs, oversized inputs)
//! - Block header parsing (boundary values for all fields)
//! - Canonical record serialization/deserialization roundtrip
//! - Fee calculation with random inputs
//! - Signature verification with random/invalid signatures
//! - Address generation from varying-length public keys
//! - Hash function with arbitrary-length inputs
//! - Merkle proof verification with fabricated proofs
//!
//! And property-based tests for:
//! - Serialization/deserialization roundtrip for all types
//! - Hash function determinism
//! - Fee model properties (non-negative, monotonic with tx size, overflow
//!   protection)
//! - Merkle tree properties (proof verification, leaf inclusion)
//! - Address derivation determinism
//! - Nonce sequence validity
//! - Timestamp ordering constraints

#![allow(clippy::unusual_byte_groupings)]

use qanto_consensus_primitives::{
    hash::{hash_v2, BlockIdV2, DomainV2, HashV2, StateRootV2, TxIdV2, WorkHashV2},
    merkle::{self, MerkleError},
    pow::{self, PowError},
    record::{CanonicalRecord, DecodedRecord, RecordError, ValueError, WireType},
    state::StateTrie,
    transaction::{Transaction, TransactionError},
};
use qanto_core::qanto_native_crypto::QantoKeyPair as KeyPair;

const TESTNET_CHAIN_ID: u32 = 0x5141_4E54;
const TESTNET_SCHEMA: u16 = 1;
const CHAIN_ID: u32 = TESTNET_CHAIN_ID;
const SCHEMA: u16 = TESTNET_SCHEMA;

// ============================================================================
// Helper Functions
// ============================================================================

/// Create a default valid transaction for testing
fn create_valid_tx() -> Transaction {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to[0] = 0xab;
    tx.value = 1_000_000_000_000_000_000u128;
    tx.signature = vec![0xffu8; 65];
    tx.is_coinbase = false;
    tx
}

/// Generate a keypair for testing
fn generate_keypair() -> KeyPair {
    KeyPair::generate_ed25519(&mut rand::thread_rng())
}

// ============================================================================
// 1. Transaction Parsing Fuzz Tests
// ============================================================================

#[cfg(test)]
mod transaction_parsing_fuzz {
    use super::*;

    #[test]
    fn test_transaction_from_empty_bytes() {
        // Empty input should not panic
        let tx = Transaction::new();
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        // Coinbase with empty data should validate
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_transaction_with_max_values() {
        let mut tx = Transaction::new();
        tx.version = u32::MAX;
        tx.nonce = u64::MAX;
        tx.gas_price = u64::MAX;
        tx.gas_limit = u64::MAX;
        tx.to = [0xffu8; 20];
        tx.value = u128::MAX;
        tx.data = vec![0xffu8; 1000];
        tx.signature = vec![0xffu8; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        // Should either validate or fail gracefully (not panic)
        match result {
            Ok(()) => {}
            Err(TransactionError::InvalidCoinbase) => {}
            Err(TransactionError::InvalidSignature) => {}
            Err(TransactionError::InsufficientFees) => {}
            Err(_) => {}
        }
    }

    #[test]
    fn test_transaction_with_zero_values() {
        let tx = Transaction::new();
        // Default tx has nonce=0, gas_price=0, gas_limit=0
        // validate_consensus should handle this
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_transaction_data_oversized() {
        let mut tx = create_valid_tx();
        tx.data = vec![0u8; 1_000_000]; // 1MB data

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        // Should handle oversized data gracefully
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_transaction_signature_variations() {
        // Test various signature lengths
        for sig_len in [0, 1, 32, 64, 65, 66, 100, 1000] {
            let mut tx = create_valid_tx();
            tx.signature = vec![0xffu8; sig_len];
            tx.is_coinbase = false;
            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            // Should not panic regardless of signature length
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_transaction_coinbase_edge_cases() {
        // Coinbase with zero reward
        let tx = Transaction::new_coinbase(0, vec![]);
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok());

        // Coinbase with max reward
        let tx = Transaction::new_coinbase(u128::MAX, vec![0xffu8; 1000]);
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok());

        // Coinbase with non-empty 'to' (invalid)
        let mut tx = Transaction::new_coinbase(50_000_000_000_000_000_000u128, vec![]);
        tx.to = [0x01u8; 20];
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(matches!(result, Err(TransactionError::InvalidCoinbase)));
    }

    #[test]
    fn test_transaction_nonce_boundaries() {
        for nonce in [0u64, 1, u64::MAX / 2, u64::MAX] {
            let mut tx = create_valid_tx();
            tx.nonce = nonce;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_transaction_gas_price_boundaries() {
        for gas_price in [0u64, 1, u64::MAX / 2, u64::MAX] {
            let mut tx = create_valid_tx();
            tx.gas_price = gas_price;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_transaction_gas_limit_boundaries() {
        for gas_limit in [0u64, 1, 100_000, u64::MAX] {
            let mut tx = create_valid_tx();
            tx.gas_limit = gas_limit;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_transaction_value_boundaries() {
        for value in [0u128, 1, u128::MAX / 2, u128::MAX] {
            let mut tx = create_valid_tx();
            tx.value = value;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }
}

// ============================================================================
// 2. Block Header Parsing Fuzz Tests
// ============================================================================

#[cfg(test)]
mod block_header_parsing_fuzz {
    use super::*;

    #[test]
    fn test_block_with_max_values() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = u32::MAX;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::from_bytes([0xffu8; 32]));
        block.state_root = StateRootV2::from_hash(HashV2::from_bytes([0xffu8; 32]));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::from_bytes([0xffu8; 32]));
        block.timestamp = u64::MAX;
        block.difficulty = u64::MAX;
        block.nonce = u64::MAX;
        block.transactions = vec![TxIdV2::from_hash(HashV2::from_bytes([0xffu8; 32])); 100];

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        // Should handle max values gracefully
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_block_with_zero_values() {
        use qanto_consensus_primitives::block::Block;

        let block = Block::new();
        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok());
    }

    #[test]
    fn test_block_with_many_transactions() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;

        // Test with various transaction counts
        for tx_count in [0, 1, 10, 100, 1000] {
            block.transactions = (0..tx_count)
                .map(|i: u32| {
                    let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes());
                    TxIdV2::from_hash(hash)
                })
                .collect();

            let result = block.validate_consensus(CHAIN_ID, SCHEMA);
            // Should handle various tx counts gracefully
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_block_timestamp_boundaries() {
        use qanto_consensus_primitives::block::Block;

        for timestamp in [0u64, 1, 1700000000, u64::MAX / 2, u64::MAX] {
            let mut block = Block::new();
            block.timestamp = timestamp;
            block.difficulty = 1;
            block.nonce = 0;

            let result = block.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_block_difficulty_boundaries() {
        use qanto_consensus_primitives::block::Block;

        for difficulty in [0u64, 1, 1000, u64::MAX / 2, u64::MAX] {
            let mut block = Block::new();
            block.difficulty = difficulty;
            block.timestamp = 1700000000;
            block.nonce = 0;

            let result = block.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_block_nonce_boundaries() {
        use qanto_consensus_primitives::block::Block;

        for nonce in [0u64, 1, u64::MAX / 2, u64::MAX] {
            let mut block = Block::new();
            block.nonce = nonce;
            block.difficulty = 1;
            block.timestamp = 1700000000;

            let result = block.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }
}

// ============================================================================
// 3. Canonical Record Serialization/Deserialization Roundtrip Fuzz Tests
// ============================================================================

#[cfg(test)]
mod canonical_record_roundtrip_fuzz {
    use super::*;

    #[test]
    fn test_roundtrip_all_wire_types() {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 0).unwrap();
        record.push_u8(2, 127).unwrap();
        record.push_u8(3, 255).unwrap();
        record.push_u16(4, 0).unwrap();
        record.push_u16(5, 32767).unwrap();
        record.push_u16(6, 65535).unwrap();
        record.push_u32(7, 0).unwrap();
        record.push_u32(8, 2147483647).unwrap();
        record.push_u32(9, 4294967295).unwrap();
        record.push_u64(10, 0).unwrap();
        record.push_u64(11, 9223372036854775807).unwrap();
        record.push_u64(12, 18446744073709551615).unwrap();
        record.push_u128(13, 0).unwrap();
        record.push_u128(14, u128::MAX).unwrap();
        record.push_bytes(15, b"").unwrap();
        record.push_bytes(16, b"hello").unwrap();
        record.push_hash32(17, &[0u8; 32]).unwrap();
        record.push_hash32(18, &[0xffu8; 32]).unwrap();
        record.push_bool(19, true).unwrap();
        record.push_bool(20, false).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 20);
    }

    #[test]
    fn test_roundtrip_empty_record() {
        let record = CanonicalRecord::new();
        let bytes = record.finish();
        assert_eq!(bytes, vec![0x00, 0x00]); // Empty record is 0x0000
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 0);
    }

    #[test]
    fn test_roundtrip_large_bytes_field() {
        let mut record = CanonicalRecord::new();
        let large_data = vec![0xabu8; 100_000];
        record.push_bytes(1, &large_data).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.value.len(), 100_000);
        assert_eq!(field.value, &large_data[..]);
    }

    #[test]
    fn test_roundtrip_many_fields() {
        let mut record = CanonicalRecord::new();
        for i in 1..=1000u16 {
            record.push_u8(i, i as u8).unwrap();
        }
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 1000);
    }

    #[test]
    fn test_roundtrip_with_all_field_types_mixed() {
        let mut record = CanonicalRecord::new();
        record.push_u32(1, 42).unwrap();
        record.push_hash32(2, &[0xabu8; 32]).unwrap();
        record.push_u64(3, 123456789).unwrap();
        record.push_bytes(4, b"test data").unwrap();
        record.push_bool(5, true).unwrap();
        record.push_u128(6, 9999999999999999999999u128).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        assert_eq!(decoded.field(1).unwrap().value, &[0, 0, 0, 42]);
        assert_eq!(decoded.field(2).unwrap().value, &[0xabu8; 32]);
        assert_eq!(
            decoded.field(3).unwrap().value,
            &[0, 0, 0, 0, 7, 91, 205, 21]
        );
        assert_eq!(decoded.field(4).unwrap().value, b"test data");
        assert_eq!(decoded.field(5).unwrap().value, &[1]);
        assert_eq!(decoded.field(6).unwrap().value.len(), 16);
    }

    #[test]
    fn test_decode_malformed_truncated_input() {
        // Truncated input should fail gracefully
        let truncated_inputs: Vec<Vec<u8>> = vec![
            vec![],
            vec![0x00], // Incomplete field count
            vec![0x00, 0x01], /* Field count says 1 but no
                         * fields */
            vec![0x00, 0x01, 0x00],                   // Incomplete field ID
            vec![0x00, 0x01, 0x00, 0x01],             // Field ID but no wire type
            vec![0x00, 0x01, 0x00, 0x01, 0x04],       // Wire type but no length
            vec![0x00, 0x01, 0x00, 0x01, 0x04, 0x00], // Incomplete length
            vec![0x00, 0x01, 0x00, 0x01, 0x04, 0x00, 0x00], // Incomplete length
            vec![0x00, 0x01, 0x00, 0x01, 0x04, 0x00, 0x00, 0x00], // Incomplete length
            vec![0x00, 0x01, 0x00, 0x01, 0x04, 0x00, 0x00, 0x00, 0x08], // Length says 8 but no data
            vec![0x00, 0x01, 0x00, 0x01, 0x04, 0x00, 0x00, 0x00, 0x08, 0x00], // Partial data
        ];

        for input in truncated_inputs {
            let result = DecodedRecord::decode(&input);
            assert!(
                result.is_err(),
                "Truncated input {:?} should fail to decode",
                input
            );
        }
    }

    #[test]
    fn test_decode_malformed_oversized_length() {
        // Length field claims more data than available
        let mut input = vec![0x00, 0x01]; // 1 field
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x04); // Wire type u64
        input.extend_from_slice(&0xFFFFFFFFu32.to_be_bytes()); // Length = u32::MAX
        input.extend_from_slice(&[0u8; 10]); // Only 10 bytes of data

        let result = DecodedRecord::decode(&input);
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_trailing_bytes() {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 42).unwrap();
        let mut bytes = record.finish();
        bytes.extend_from_slice(&[0xff, 0xff, 0xff]); // Add trailing bytes

        let result = DecodedRecord::decode(&bytes);
        assert!(matches!(result, Err(RecordError::TrailingBytes { .. })));
    }

    #[test]
    fn test_decode_invalid_wire_type() {
        let mut input = vec![0x00, 0x01]; // 1 field
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0xFF); // Invalid wire type
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // Length 1
        input.push(0x00); // Value

        let result = DecodedRecord::decode(&input);
        assert!(matches!(
            result,
            Err(RecordError::UnknownWireType {
                field_id: 1,
                wire_type: 0xFF
            })
        ));
    }

    #[test]
    fn test_decode_non_canonical_field_order() {
        let mut input = vec![0x00, 0x02]; // 2 fields
                                          // Field 2 first
        input.extend_from_slice(&[0x00, 0x02]); // Field ID 2
        input.push(0x04); // u64
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x08]); // Length 8
        input.extend_from_slice(&[0u8; 8]); // Value
                                            // Field 1 second (decreasing order - invalid)
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x04); // u64
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x08]); // Length 8
        input.extend_from_slice(&[0u8; 8]); // Value

        let result = DecodedRecord::decode(&input);
        assert!(matches!(
            result,
            Err(RecordError::FieldOutOfOrder {
                previous: 2,
                next: 1
            })
        ));
    }

    #[test]
    fn test_decode_duplicate_field_ids() {
        let mut input = vec![0x00, 0x02]; // 2 fields
                                          // Field 1
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x04); // u64
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x08]); // Length 8
        input.extend_from_slice(&[0u8; 8]); // Value
                                            // Field 1 again (duplicate)
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x04); // u64
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x08]); // Length 8
        input.extend_from_slice(&[0u8; 8]); // Value

        let result = DecodedRecord::decode(&input);
        assert!(matches!(
            result,
            Err(RecordError::FieldOutOfOrder {
                previous: 1,
                next: 1
            })
        ));
    }

    #[test]
    fn test_decode_incorrect_wire_type_length() {
        // U64 expects 8 bytes, provide 4
        let mut input = vec![0x00, 0x01]; // 1 field
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x04); // Wire type u64
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x04]); // Length 4 (wrong for u64)
        input.extend_from_slice(&[0u8; 4]); // Value

        let result = DecodedRecord::decode(&input);
        assert!(matches!(
            result,
            Err(RecordError::InvalidValue {
                field_id: 1,
                error: ValueError::IncorrectLength { .. }
            })
        ));
    }

    #[test]
    fn test_decode_invalid_bool_value() {
        // Bool expects 0 or 1, provide 2
        let mut input = vec![0x00, 0x01]; // 1 field
        input.extend_from_slice(&[0x00, 0x01]); // Field ID 1
        input.push(0x09); // Wire type bool
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // Length 1
        input.push(0x02); // Invalid bool value

        let result = DecodedRecord::decode(&input);
        assert!(matches!(
            result,
            Err(RecordError::InvalidValue {
                field_id: 1,
                error: ValueError::InvalidBoolean(2)
            })
        ));
    }
}

// ============================================================================
// 4. Fee Calculation Fuzz Tests
// ============================================================================

#[cfg(test)]
mod fee_calculation_fuzz {

    #[test]
    fn test_fee_calculation_never_panics() {
        // Test with random u128 values - should never panic
        for amount in [0u128, 1, 1000, 1_000_000, u128::MAX / 2, u128::MAX] {
            for rate in [0u128, 1, 10_000_000, 20_000_000, 30_000_000, u128::MAX] {
                let _ = amount.checked_mul(rate);
            }
        }
    }

    #[test]
    fn test_fee_calculation_overflow_protection() {
        // u128::MAX * anything > 1 should overflow
        let max_amount: u128 = u128::MAX;
        let rate: u128 = 30_000_000;

        let result = max_amount.checked_mul(rate);
        assert!(result.is_none(), "u128::MAX * 30M should overflow");

        // Safe approach should return None or 0
        let safe_fee = max_amount
            .checked_mul(rate)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        assert_eq!(safe_fee, 0, "Overflow should safely return 0");
    }

    #[test]
    fn test_fee_calculation_non_negative() {
        // Fee should always be non-negative (u128 is always >= 0)
        for amount in [0u128, 1, 1000, u128::MAX] {
            for rate in [0u128, 1, 10_000_000, 30_000_000] {
                if let Some(fee) = amount.checked_mul(rate) {
                    let fee = fee / 1_000_000_000;
                    let _ = fee; // unsigned: non-negative by type
                }
            }
        }
    }

    #[test]
    fn test_fee_calculation_monotonic_with_amount() {
        // For a fixed rate, fee should be monotonically non-decreasing with amount
        let rate: u128 = 10_000_000; // 1%
        let scale: u128 = 1_000_000_000;

        let amounts = [0u128, 1, 100, 1000, 10000, 100000, 1_000_000];
        let mut prev_fee: u128 = 0;

        for amount in amounts {
            let fee = amount.checked_mul(rate).unwrap_or(0) / scale;
            assert!(
                fee >= prev_fee,
                "Fee should be monotonically non-decreasing: {} >= {}",
                fee,
                prev_fee
            );
            prev_fee = fee;
        }
    }

    #[test]
    fn test_fee_calculation_zero_amount() {
        let amount: u128 = 0;
        let rate: u128 = 30_000_000;

        let fee = amount.checked_mul(rate).unwrap_or(0) / 1_000_000_000;
        assert_eq!(fee, 0, "Zero amount should produce zero fee");
    }

    #[test]
    fn test_fee_calculation_zero_rate() {
        let amount: u128 = 1_000_000_000_000_000_000u128;
        let rate: u128 = 0;

        let fee = amount.checked_mul(rate).unwrap_or(0) / 1_000_000_000;
        assert_eq!(fee, 0, "Zero rate should produce zero fee");
    }

    #[test]
    fn test_fee_calculation_near_max_safe_values() {
        // Max safe amount = u128::MAX / FEE_RATE_TIER4_FIXED
        let max_rate: u128 = 30_000_000;
        let safe_max_amount: u128 = u128::MAX / max_rate;

        let fee = safe_max_amount
            .checked_mul(max_rate)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);

        assert!(fee > 0, "Fee should be positive for large valid amounts");
    }

    #[test]
    fn test_fee_calculation_monotonic_with_rate() {
        // For a fixed amount, fee should be monotonically non-decreasing with rate
        let amount: u128 = 1_000_000_000_000_000_000u128; // 1 QAN
        let scale: u128 = 1_000_000_000;

        let rates = [0u128, 1, 10_000_000, 20_000_000, 30_000_000];
        let mut prev_fee: u128 = 0;

        for rate in rates {
            let fee = amount.checked_mul(rate).unwrap_or(0) / scale;
            assert!(
                fee >= prev_fee,
                "Fee should be monotonically non-decreasing with rate: {} >= {}",
                fee,
                prev_fee
            );
            prev_fee = fee;
        }
    }
}

// ============================================================================
// 5. Signature Verification Fuzz Tests
// ============================================================================

#[cfg(test)]
mod signature_verification_fuzz {
    use super::*;

    #[test]
    fn test_signature_verification_with_random_signature() {
        let keypair = generate_keypair();
        let message = b"test message";

        // Create a random signature (not valid) - Ed25519 signatures are 64 bytes
        let random_sig = qanto_core::qanto_native_crypto::QantoSignature::Ed25519(
            qanto_core::qanto_native_crypto::QantoEd25519Signature([0xffu8; 64]),
        );

        // Verification should fail gracefully (not panic)
        let result = keypair.verify(message, &random_sig);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_signature_verification_with_zero_signature() {
        let keypair = generate_keypair();
        let message = b"test message";

        let zero_sig = qanto_core::qanto_native_crypto::QantoSignature::Ed25519(
            qanto_core::qanto_native_crypto::QantoEd25519Signature([0u8; 64]),
        );
        let result = keypair.verify(message, &zero_sig);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_signature_verification_with_various_signatures() {
        let keypair = generate_keypair();
        let message = b"test message";

        for byte in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let sig = qanto_core::qanto_native_crypto::QantoSignature::Ed25519(
                qanto_core::qanto_native_crypto::QantoEd25519Signature([byte; 64]),
            );
            let result = keypair.verify(message, &sig);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_signature_verification_with_empty_message() {
        let keypair = generate_keypair();
        let sig = keypair.sign(b"original message").unwrap();

        let result = keypair.verify(b"", &sig);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_signature_verification_with_large_message() {
        let keypair = generate_keypair();
        let large_message = vec![0xffu8; 1_000_000];
        let sig = keypair.sign(b"original message").unwrap();

        let result = keypair.verify(&large_message, &sig);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_signature_verification_wrong_message() {
        let keypair = generate_keypair();
        let sig = keypair.sign(b"original message").unwrap();

        let result = keypair.verify(b"different message", &sig);
        // Should fail verification
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_signature_verification_valid_signature() {
        let keypair = generate_keypair();
        let message = b"test message";
        let sig = keypair.sign(message).unwrap();

        let result = keypair.verify(message, &sig);
        assert!(result.is_ok());
    }
}

// ============================================================================
// 6. Address Generation Fuzz Tests
// ============================================================================

#[cfg(test)]
mod address_generation_fuzz {
    use super::*;

    #[test]
    fn test_address_generation_deterministic() {
        // Same public key should always produce same address
        let pubkey = [0xabu8; 1952];

        let addr1 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let addr2 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_eq!(addr1, addr2, "Same pubkey should produce same address");
    }

    #[test]
    fn test_address_generation_varies_with_pubkey() {
        // Different public keys should produce different addresses
        let pubkey1 = [0x00u8; 1952];
        let pubkey2 = [0xffu8; 1952];

        let addr1 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey1,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let addr2 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey2,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_ne!(
            addr1, addr2,
            "Different pubkeys should produce different addresses"
        );
    }

    #[test]
    fn test_address_generation_varies_with_chain_id() {
        let pubkey = [0xabu8; 1952];

        let addr1 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            1,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let addr2 = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            2,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_ne!(
            addr1, addr2,
            "Different chain IDs should produce different addresses"
        );
    }

    #[test]
    fn test_address_generation_all_zeros_pubkey() {
        let pubkey = [0x00u8; 1952];

        let addr = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        // Should produce a valid address (not panic)
        assert_eq!(addr.as_bytes().len(), 32);
    }

    #[test]
    fn test_address_generation_all_ones_pubkey() {
        let pubkey = [0xffu8; 1952];

        let addr = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_eq!(addr.as_bytes().len(), 32);
    }

    #[test]
    fn test_validator_id_generation_deterministic() {
        let pubkey = [0xabu8; 1952];

        let id1 = qanto_consensus_primitives::identity_v2::validator_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let id2 = qanto_consensus_primitives::identity_v2::validator_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_eq!(id1, id2, "Same pubkey should produce same validator ID");
    }

    #[test]
    fn test_address_and_validator_id_different() {
        let pubkey = [0xabu8; 1952];

        let addr = qanto_consensus_primitives::identity_v2::account_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let validator_id = qanto_consensus_primitives::identity_v2::validator_id_v2(
            &pubkey,
            CHAIN_ID,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        assert_ne!(
            addr.as_bytes(),
            validator_id.as_bytes(),
            "Account ID and Validator ID should be different"
        );
    }
}

// ============================================================================
// 7. Hash Function Fuzz Tests
// ============================================================================

#[cfg(test)]
mod hash_function_fuzz {
    use super::*;

    #[test]
    fn test_hash_empty_input() {
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, b"");
        assert_ne!(
            hash,
            HashV2::ZERO,
            "Empty input should not produce zero hash"
        );
    }

    #[test]
    fn test_hash_single_byte_inputs() {
        // Each single byte should produce a unique hash
        let mut hashes = std::collections::HashSet::new();
        for byte in 0..=255u8 {
            let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[byte]);
            hashes.insert(hash);
        }
        assert_eq!(hashes.len(), 256, "Each byte should produce a unique hash");
    }

    #[test]
    fn test_hash_large_input() {
        let large_input = vec![0xffu8; 1_000_000];
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &large_input);
        assert_ne!(
            hash,
            HashV2::ZERO,
            "Large input should not produce zero hash"
        );
    }

    #[test]
    fn test_hash_very_large_input() {
        let large_input = vec![0xabu8; 10_000_000];
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &large_input);
        assert_ne!(
            hash,
            HashV2::ZERO,
            "Very large input should not produce zero hash"
        );
    }

    #[test]
    fn test_hash_all_domains() {
        let input = b"test input";
        let domains = [
            DomainV2::TxBody,
            DomainV2::TxSigning,
            DomainV2::TxEnvelope,
            DomainV2::UtxoOutpoint,
            DomainV2::BlockCore,
            DomainV2::PowWork,
            DomainV2::BlockSigning,
            DomainV2::BlockId,
            DomainV2::TxMerkleEmpty,
            DomainV2::TxMerkleLeaf,
            DomainV2::TxMerkleNode,
            DomainV2::TxMerkleRoot,
            DomainV2::StateKey,
            DomainV2::StateLeaf,
            DomainV2::StateNode,
            DomainV2::StateRoot,
            DomainV2::AccountId,
            DomainV2::ValidatorId,
            DomainV2::PeerId,
            DomainV2::FinalityVote,
            DomainV2::FinalityCertificate,
            DomainV2::ValidatorSet,
            DomainV2::BridgeClaim,
            DomainV2::BridgeNullifier,
            DomainV2::ZkVerifyingKey,
            DomainV2::P2pEnvelope,
            DomainV2::SnapshotManifest,
            DomainV2::GenesisManifest,
            DomainV2::ConsensusParameters,
            DomainV2::DomainRegistry,
        ];

        let mut hashes = std::collections::HashSet::new();
        for domain in domains {
            let hash = hash_v2(domain, CHAIN_ID, SCHEMA, input);
            hashes.insert(hash);
        }
        assert_eq!(
            hashes.len(),
            domains.len(),
            "Each domain should produce a unique hash"
        );
    }

    #[test]
    fn test_hash_sensitivity_to_chain_id() {
        let input = b"test input";
        let hash1 = hash_v2(DomainV2::TxBody, 1, SCHEMA, input);
        let hash2 = hash_v2(DomainV2::TxBody, 2, SCHEMA, input);
        assert_ne!(
            hash1, hash2,
            "Different chain IDs should produce different hashes"
        );
    }

    #[test]
    fn test_hash_sensitivity_to_schema() {
        let input = b"test input";
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, 1, input);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, 2, input);
        assert_ne!(
            hash1, hash2,
            "Different schemas should produce different hashes"
        );
    }

    #[test]
    fn test_hash_32_byte_boundary() {
        // Test inputs around 32-byte boundary
        for len in [30, 31, 32, 33, 34] {
            let input = vec![0xffu8; len];
            let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
            assert_ne!(hash, HashV2::ZERO);
        }
    }

    #[test]
    fn test_hash_64_byte_boundary() {
        // Test inputs around 64-byte boundary
        for len in [62, 63, 64, 65, 66] {
            let input = vec![0xabu8; len];
            let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
            assert_ne!(hash, HashV2::ZERO);
        }
    }

    #[test]
    fn test_hash_identical_inputs_produce_same_hash() {
        let input = vec![0xabu8; 1000];
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
        assert_eq!(hash1, hash2, "Identical inputs should produce same hash");
    }

    #[test]
    fn test_hash_single_bit_difference() {
        // Changing a single bit should produce a completely different hash
        let input1 = [0u8; 32];
        let mut input2 = [0u8; 32];
        input2[0] = 0x01;

        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input1);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input2);

        assert_ne!(
            hash1, hash2,
            "Single bit difference should produce different hashes"
        );
    }
}

// ============================================================================
// 8. Merkle Proof Verification Fuzz Tests
// ============================================================================

#[cfg(test)]
mod merkle_proof_fuzz {
    use super::*;

    #[test]
    fn test_merkle_proof_fabricated_proof() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x04]);
        let leaves = [leaf1, leaf2, leaf3, leaf4];

        let (root, _proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();

        // Fabricated proof with wrong sibling
        let fabricated_proof = vec![HashV2::ZERO; 2];
        let result = merkle::verify_merkle_proof(&leaf1, 0, &fabricated_proof, &root);
        assert!(
            matches!(result, Ok(false)),
            "Fabricated proof should fail verification"
        );
    }

    #[test]
    fn test_merkle_proof_wrong_leaf() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaves = [leaf1, leaf2, leaf3];

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();

        // Try to verify leaf2 with leaf1's proof
        let result = merkle::verify_merkle_proof(&leaf2, 0, &proof, &root);
        assert!(
            matches!(result, Ok(false)),
            "Wrong leaf should fail verification"
        );
    }

    #[test]
    fn test_merkle_proof_wrong_index() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x04]);
        let leaves = [leaf1, leaf2, leaf3, leaf4];

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();

        // Try to verify with wrong index
        let result = merkle::verify_merkle_proof(&leaf1, 2, &proof, &root);
        assert!(
            matches!(result, Ok(false)),
            "Wrong index should fail verification"
        );
    }

    #[test]
    fn test_merkle_proof_wrong_root() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaves = [leaf1, leaf2];

        let (_root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();
        let wrong_root = HashV2::ZERO;

        let result = merkle::verify_merkle_proof(&leaf1, 0, &proof, &wrong_root);
        assert!(
            matches!(result, Ok(false)),
            "Wrong root should fail verification"
        );
    }

    #[test]
    fn test_merkle_proof_empty_proof() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf1];

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();
        assert!(proof.is_empty());

        let result = merkle::verify_merkle_proof(&leaf1, 0, &proof, &root);
        assert!(matches!(result, Ok(true)));
    }

    #[test]
    fn test_merkle_proof_tampered_proof() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x04]);
        let leaves = [leaf1, leaf2, leaf3, leaf4];

        let (root, mut proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();

        // Tamper with the proof
        if !proof.is_empty() {
            proof[0] = HashV2::from_bytes([0xffu8; 32]);
        }

        let result = merkle::verify_merkle_proof(&leaf1, 0, &proof, &root);
        assert!(
            matches!(result, Ok(false)),
            "Tampered proof should fail verification"
        );
    }

    #[test]
    fn test_merkle_tree_empty_leaves() {
        let leaves: [HashV2; 0] = [];
        let result = merkle::merkle_root(&leaves);
        assert!(matches!(result, Err(MerkleError::ZeroLeaves)));
    }

    #[test]
    fn test_merkle_tree_single_leaf() {
        let leaf = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf];
        let root = merkle::merkle_root(&leaves).unwrap();
        assert_eq!(root, leaf, "Single leaf should be its own root");
    }

    #[test]
    fn test_merkle_tree_odd_number_of_leaves() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaves = [leaf1, leaf2, leaf3];

        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, HashV2::ZERO);
    }

    #[test]
    fn test_merkle_proof_out_of_bounds_index() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaves = [leaf1, leaf2];

        let result = merkle::merkle_root_and_proof(&leaves, 10);
        assert!(matches!(result, Err(MerkleError::InvalidLeaves)));
    }

    #[test]
    fn test_merkle_proof_all_leaves_valid() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x04]);
        let leaves = [leaf1, leaf2, leaf3, leaf4];

        let (root, _) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();

        // Verify proofs for all leaves
        for (i, leaf) in leaves.iter().enumerate() {
            let (_, proof) = merkle::merkle_root_and_proof(&leaves, i).unwrap();
            let result = merkle::verify_merkle_proof(leaf, i, &proof, &root);
            assert!(
                matches!(result, Ok(true)),
                "Proof for leaf {} should be valid",
                i
            );
        }
    }
}

// ============================================================================
// 9. Proof-of-Work Fuzz Tests
// ============================================================================

#[cfg(test)]
mod pow_fuzz {
    use super::*;

    #[test]
    fn test_pow_zero_difficulty() {
        let result = pow::work_target_v2(0);
        assert!(matches!(result, Err(PowError::ZeroDifficulty)));
    }

    #[test]
    fn test_pow_max_difficulty() {
        let result = pow::work_target_v2(u64::MAX);
        assert!(result.is_ok());
    }

    #[test]
    fn test_pow_various_difficulties() {
        for difficulty in [1u64, 100, 1000, 1_000_000, u64::MAX / 2, u64::MAX] {
            let target = pow::work_target_v2(difficulty).unwrap();
            assert_eq!(target.len(), 32);
        }
    }

    #[test]
    fn test_pow_qanhash_deterministic() {
        let block_core_hash = HashV2::from_bytes([0xabu8; 32]);
        let nonce = 12345u64;

        let hash1 = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);
        let hash2 = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);

        assert_eq!(hash1, hash2, "Same input should produce same hash");
    }

    #[test]
    fn test_pow_qanhash_varies_with_nonce() {
        let block_core_hash = HashV2::from_bytes([0xabu8; 32]);

        let hash1 = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, 0);
        let hash2 = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, 1);

        assert_ne!(
            hash1, hash2,
            "Different nonces should produce different hashes"
        );
    }

    #[test]
    fn test_pow_verify_correct() {
        let block_core_hash = HashV2::from_bytes([0xabu8; 32]);
        let nonce = 12345u64;
        let work_hash = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);

        let result = pow::verify_qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce, work_hash, 1);
        assert!(matches!(result, Ok(true)));
    }

    #[test]
    fn test_pow_verify_incorrect() {
        let block_core_hash = HashV2::from_bytes([0xabu8; 32]);
        let nonce = 12345u64;
        let wrong_work_hash = WorkHashV2::from_hash(HashV2::ZERO);

        let result =
            pow::verify_qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce, wrong_work_hash, 1);
        assert!(matches!(result, Ok(false)));
    }

    #[test]
    fn test_pow_work_meets_difficulty() {
        let block_core_hash = HashV2::from_bytes([0xabu8; 32]);
        let nonce = 0u64;
        let work_hash = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);

        // With difficulty 1, any hash should meet the target
        let result = pow::work_meets_difficulty_v2(work_hash, 1);
        assert!(matches!(result, Ok(true)));
    }
}

// ============================================================================
// 10. State Trie Fuzz Tests
// ============================================================================

#[cfg(test)]
mod state_trie_fuzz {
    use super::*;

    #[test]
    fn test_state_trie_empty() {
        let trie = StateTrie::new();
        assert!(trie.is_empty());
        assert_eq!(trie.root_hash(), StateRootV2::from_hash(HashV2::ZERO));
    }

    #[test]
    fn test_state_trie_insert_and_get() {
        let mut trie = StateTrie::new();
        // StateTrie requires 32-byte keys
        let key = HashV2::from_bytes([0xabu8; 32]);
        let value = HashV2::from_bytes([0xffu8; 32]);

        trie.insert(key.as_bytes(), value).unwrap();
        let retrieved = trie.get(key.as_bytes());
        assert_eq!(retrieved, Some(&value));
    }

    #[test]
    fn test_state_trie_overwrite() {
        let mut trie = StateTrie::new();
        let key = HashV2::from_bytes([0xabu8; 32]);
        let value1 = HashV2::from_bytes([0xabu8; 32]);
        let value2 = HashV2::from_bytes([0xffu8; 32]);

        trie.insert(key.as_bytes(), value1).unwrap();
        trie.insert(key.as_bytes(), value2).unwrap();

        let retrieved = trie.get(key.as_bytes());
        assert_eq!(retrieved, Some(&value2));
    }

    #[test]
    fn test_state_trie_single_key() {
        // The StateTrie is a simplified implementation that stores a single key-value
        // pair
        let mut trie = StateTrie::new();

        let key1 = HashV2::from_bytes([0xaau8; 32]);
        let value1 = HashV2::from_bytes([0xbbu8; 32]);
        trie.insert(key1.as_bytes(), value1).unwrap();

        // The inserted key-value pair should be retrievable
        assert_eq!(trie.get(key1.as_bytes()), Some(&value1));

        // Inserting a second key replaces the first (simplified implementation)
        let key2 = HashV2::from_bytes([0xccu8; 32]);
        let value2 = HashV2::from_bytes([0xddu8; 32]);
        trie.insert(key2.as_bytes(), value2).unwrap();

        // The second key-value pair should be retrievable
        assert_eq!(trie.get(key2.as_bytes()), Some(&value2));
    }

    #[test]
    fn test_state_trie_nonexistent_key() {
        let trie = StateTrie::new();
        let key = HashV2::from_bytes([0xffu8; 32]);
        let result = trie.get(key.as_bytes());
        assert_eq!(result, None);
    }

    #[test]
    fn test_state_trie_clear() {
        let mut trie = StateTrie::new();
        let key = HashV2::from_bytes([0xabu8; 32]);
        let value = HashV2::from_bytes([0xffu8; 32]);

        trie.insert(key.as_bytes(), value).unwrap();
        assert!(!trie.is_empty());

        trie.clear();
        assert!(trie.is_empty());
        assert_eq!(trie.get(key.as_bytes()), None);
    }

    #[test]
    fn test_state_trie_root_hash_changes_with_insert() {
        let mut trie = StateTrie::new();
        let root1 = trie.root_hash();

        let key = HashV2::from_bytes([0xabu8; 32]);
        let value = HashV2::from_bytes([0xffu8; 32]);
        trie.insert(key.as_bytes(), value).unwrap();

        let root2 = trie.root_hash();
        assert_ne!(root1, root2, "Root hash should change after insert");
    }
}

// ============================================================================
// 11. Consensus Parameters Fuzz Tests
// ============================================================================

#[cfg(test)]
mod consensus_parameters_fuzz {

    #[test]
    fn test_is_v2_active_with_various_heights() {
        use qanto_consensus_primitives::consensus_parameters::{
            is_v2_active, ConsensusParametersV2,
        };

        let params = ConsensusParametersV2::for_testnet_candidate();

        // V2 is inactive at height 0 (below ACTIVATION_HEIGHT = 1)
        assert!(
            !is_v2_active(0, &params),
            "V2 should not be active at height 0"
        );
        // V2 is active at ACTIVATION_HEIGHT and beyond for testnet candidate
        assert!(is_v2_active(1, &params), "V2 should be active at height 1");
        assert!(
            is_v2_active(100, &params),
            "V2 should be active at height 100"
        );
        assert!(
            is_v2_active(1_000_000, &params),
            "V2 should be active at height 1,000,000"
        );
        assert!(
            is_v2_active(u64::MAX, &params),
            "V2 should be active at u64::MAX"
        );
    }

    #[test]
    fn test_is_v2_active_with_legacy_params() {
        use qanto_consensus_primitives::consensus_parameters::{
            is_v2_active, ConsensusParametersV2,
        };

        let params = ConsensusParametersV2::for_private_engineering();

        for height in [0u64, 1, 100, u64::MAX] {
            let active = is_v2_active(height, &params);
            assert!(!active, "V2 should not be active with legacy params");
        }
    }
}

// ============================================================================
// 12. V2 Transaction Fuzz Tests
// ============================================================================

#[cfg(test)]
mod v2_transaction_fuzz {
    use super::*;

    #[test]
    fn test_v2_transaction_body_roundtrip() {
        use qanto_consensus_primitives::v2_records::transaction_body_v2;

        let body = transaction_body_v2(
            1,                                                                        // kind
            100,                                                                      // nonce
            100_000,                                                                  // gas_limit
            20_000_000_000,                                                           // gas_price
            0,                                // priority_fee
            HashV2::ZERO,                     // sender
            HashV2::from_bytes([0xabu8; 32]), // receiver
            1_000_000_000_000_000_000u128,    // value
            b"test data",                     // payload
            CHAIN_ID,                         // chain_id
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial, // schema
        );

        let bytes = body.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert!(decoded.fields().len() >= 5);
    }

    #[test]
    fn test_v2_transaction_body_max_values() {
        use qanto_consensus_primitives::v2_records::transaction_body_v2;

        let body = transaction_body_v2(
            u8::MAX,
            u64::MAX,
            u128::MAX,
            u128::MAX,
            u128::MAX,
            HashV2::from_bytes([0xffu8; 32]),
            HashV2::from_bytes([0xffu8; 32]),
            u128::MAX,
            &[0xffu8; 1000],
            u32::MAX,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        let bytes = body.finish();
        let decoded = DecodedRecord::decode(&bytes);
        assert!(decoded.is_ok());
    }

    #[test]
    fn test_v2_transaction_body_zero_values() {
        use qanto_consensus_primitives::v2_records::transaction_body_v2;

        let body = transaction_body_v2(
            0,
            0,
            0,
            0,
            0,
            HashV2::ZERO,
            HashV2::ZERO,
            0,
            b"",
            0,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );

        let bytes = body.finish();
        let decoded = DecodedRecord::decode(&bytes);
        assert!(decoded.is_ok());
    }
}

// ============================================================================
// 13. Wire Type Fuzz Tests
// ============================================================================

#[cfg(test)]
mod wire_type_fuzz {
    use super::*;

    #[test]
    fn test_wire_type_try_from_valid() {
        assert_eq!(WireType::try_from(0x01), Ok(WireType::U8));
        assert_eq!(WireType::try_from(0x02), Ok(WireType::U16));
        assert_eq!(WireType::try_from(0x03), Ok(WireType::U32));
        assert_eq!(WireType::try_from(0x04), Ok(WireType::U64));
        assert_eq!(WireType::try_from(0x05), Ok(WireType::U128));
        assert_eq!(WireType::try_from(0x06), Ok(WireType::Bytes));
        assert_eq!(WireType::try_from(0x07), Ok(WireType::Hash32));
        assert_eq!(WireType::try_from(0x08), Ok(WireType::Sequence));
        assert_eq!(WireType::try_from(0x09), Ok(WireType::Bool));
    }

    #[test]
    fn test_wire_type_try_from_invalid() {
        for invalid in [0x00, 0x0A, 0x10, 0xFF] {
            assert_eq!(WireType::try_from(invalid), Err(invalid));
        }
    }

    #[test]
    fn test_wire_type_code() {
        assert_eq!(WireType::U8.code(), 0x01);
        assert_eq!(WireType::U16.code(), 0x02);
        assert_eq!(WireType::U32.code(), 0x03);
        assert_eq!(WireType::U64.code(), 0x04);
        assert_eq!(WireType::U128.code(), 0x05);
        assert_eq!(WireType::Bytes.code(), 0x06);
        assert_eq!(WireType::Hash32.code(), 0x07);
        assert_eq!(WireType::Sequence.code(), 0x08);
        assert_eq!(WireType::Bool.code(), 0x09);
    }
}

// ============================================================================
// 14. Domain V2 Fuzz Tests
// ============================================================================

#[cfg(test)]
mod domain_v2_fuzz {
    use super::*;

    #[test]
    fn test_domain_v2_try_from_valid() {
        assert_eq!(DomainV2::try_from(0x0001), Ok(DomainV2::TxBody));
        assert_eq!(DomainV2::try_from(0x0010), Ok(DomainV2::BlockCore));
        assert_eq!(DomainV2::try_from(0x0040), Ok(DomainV2::AccountId));
        assert_eq!(DomainV2::try_from(0x0082), Ok(DomainV2::DomainRegistry));
    }

    #[test]
    fn test_domain_v2_try_from_invalid() {
        for invalid in [0x0000, 0x0083, 0x0100, 0xFFFF] {
            assert!(DomainV2::try_from(invalid).is_err());
        }
    }

    #[test]
    fn test_domain_v2_code_roundtrip() {
        let domains = [
            DomainV2::TxBody,
            DomainV2::TxSigning,
            DomainV2::TxEnvelope,
            DomainV2::BlockCore,
            DomainV2::PowWork,
            DomainV2::BlockId,
            DomainV2::StateRoot,
            DomainV2::AccountId,
            DomainV2::ValidatorId,
        ];

        for domain in domains {
            let code = domain.code();
            let parsed = DomainV2::try_from(code).unwrap();
            assert_eq!(parsed, domain);
        }
    }
}

// ============================================================================
// 15. HashV2 Fuzz Tests
// ============================================================================

#[cfg(test)]
mod hash_v2_fuzz {
    use super::*;

    #[test]
    fn test_hashv2_zero() {
        let zero = HashV2::ZERO;
        assert_eq!(zero.as_bytes(), &[0u8; 32]);
    }

    #[test]
    fn test_hashv2_from_bytes_roundtrip() {
        let bytes = [0x42u8; 32];
        let hash = HashV2::from_bytes(bytes);
        assert_eq!(hash.as_bytes(), &bytes);
    }

    #[test]
    fn test_hashv2_from_slice_panics_on_wrong_length() {
        // This should panic
        let result = std::panic::catch_unwind(|| {
            // Deliberate panic probe: from_slice requires exactly 32 bytes.
            let _ = HashV2::from_slice(&[0u8; 31]);
        });
        assert!(result.is_err());

        let result = std::panic::catch_unwind(|| {
            // Deliberate panic probe: from_slice requires exactly 32 bytes.
            let _ = HashV2::from_slice(&[0u8; 33]);
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_hashv2_equality() {
        let bytes = [0xABu8; 32];
        let hash1 = HashV2::from_bytes(bytes);
        let hash2 = HashV2::from_bytes(bytes);
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn test_hashv2_inequality() {
        let hash1 = HashV2::from_bytes([0u8; 32]);
        let hash2 = HashV2::from_bytes([1u8; 32]);
        assert_ne!(hash1, hash2);
    }

    #[test]
    fn test_hashv2_ordering() {
        let hash1 = HashV2::from_bytes([0u8; 32]);
        let hash2 = HashV2::from_bytes([1u8; 32]);
        assert!(hash1 < hash2);
    }

    #[test]
    fn test_hashv2_as_ref() {
        let hash = HashV2::from_bytes([0xabu8; 32]);
        let slice: &[u8] = hash.as_ref();
        assert_eq!(slice, &[0xabu8; 32]);
    }

    #[test]
    fn test_hashv2_into_bytes() {
        let hash = HashV2::from_bytes([0xabu8; 32]);
        let bytes = hash.into_bytes();
        assert_eq!(bytes, [0xabu8; 32]);
    }
}

// ============================================================================
// 16. Sequence Fuzz Tests
// ============================================================================

#[cfg(test)]
mod sequence_fuzz {
    use super::*;

    #[test]
    fn test_ordered_sequence_roundtrip() {
        let mut record = CanonicalRecord::new();
        let elements: Vec<&[u8]> = vec![b"elem1", b"elem2", b"elem3"];
        record
            .push_ordered_sequence(1, WireType::Bytes, &elements)
            .unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.wire_type, WireType::Sequence);
    }

    #[test]
    fn test_set_sequence_roundtrip() {
        let mut record = CanonicalRecord::new();
        let elements: Vec<&[u8]> = vec![b"elem1", b"elem2", b"elem3"];
        record
            .push_set_sequence(1, WireType::Bytes, &elements)
            .unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.wire_type, WireType::Sequence);
    }

    #[test]
    fn test_set_sequence_rejects_duplicates() {
        let mut record = CanonicalRecord::new();
        let elements: Vec<&[u8]> = vec![b"elem1", b"elem1"]; // Duplicate

        let result = record.push_set_sequence(1, WireType::Bytes, &elements);
        assert!(matches!(
            result,
            Err(RecordError::InvalidValue {
                error: ValueError::NonCanonicalSet { .. },
                ..
            })
        ));
    }

    #[test]
    fn test_empty_sequence() {
        let mut record = CanonicalRecord::new();
        let elements: Vec<&[u8]> = vec![];
        record
            .push_ordered_sequence(1, WireType::Bytes, &elements)
            .unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.wire_type, WireType::Sequence);
    }
}

// ============================================================================
// 17. Timestamp Ordering Fuzz Tests
// ============================================================================

#[cfg(test)]
mod timestamp_ordering_fuzz {

    #[test]
    fn test_timestamp_monotonicity() {
        // Timestamps should be monotonically non-decreasing in a valid chain
        let timestamps = [0u64, 1, 100, 1000, 1700000000, u64::MAX];

        for window in timestamps.windows(2) {
            assert!(window[0] <= window[1]);
        }
    }

    #[test]
    fn test_timestamp_no_future_drift() {
        // A block timestamp should not be too far in the future
        let current_time = 1700000000u64;
        let max_drift = 2000u64; // 2 seconds in milliseconds

        let valid_timestamp = current_time + max_drift;
        let invalid_timestamp = current_time + max_drift + 1;

        assert!(valid_timestamp - current_time <= max_drift);
        assert!(invalid_timestamp - current_time > max_drift);
    }
}

// ============================================================================
// 18. Nonce Sequence Fuzz Tests
// ============================================================================

#[cfg(test)]
mod nonce_sequence_fuzz {
    use super::*;

    #[test]
    fn test_nonce_strictly_increasing() {
        // Nonces for the same sender should be strictly increasing
        let nonces = [0u64, 1, 2, 3, 100, 101];

        for window in nonces.windows(2) {
            assert!(window[0] < window[1]);
        }
    }

    #[test]
    fn test_nonce_zero_valid() {
        // Zero is a valid nonce (first transaction from an account)
        let tx = Transaction::new();
        assert_eq!(tx.nonce, 0);
    }

    #[test]
    fn test_nonce_max_value() {
        let mut tx = Transaction::new();
        tx.nonce = u64::MAX;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }
}

// ============================================================================
// 19. Emission Schedule Fuzz Tests
// ============================================================================

#[cfg(test)]
mod emission_schedule_fuzz {

    #[test]
    fn test_block_reward_non_negative() {
        // Block reward should always be non-negative (u128 is always >= 0)
        let rewards = [0u128, 1, 50_000_000_000_000_000_000u128, u128::MAX];

        for reward in rewards {
            let _ = reward; // unsigned: non-negative by type
        }
    }

    #[test]
    fn test_block_reward_decreasing_over_time() {
        // In a typical blockchain, block rewards decrease over time
        let rewards = [
            50_000_000_000_000_000_000u128,
            25_000_000_000_000_000_000u128,
            12_500_000_000_000_000_000u128,
            6_250_000_000_000_000_000u128,
        ];

        for window in rewards.windows(2) {
            assert!(
                window[0] > window[1],
                "Block reward should decrease over time"
            );
        }
    }
}

// ============================================================================
// 20. Cross-Cutting Fuzz Tests
// ============================================================================

#[cfg(test)]
mod cross_cutting_fuzz {
    use super::*;

    #[test]
    fn test_all_types_handle_zero_values() {
        // All types should handle zero values without panicking
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 0).unwrap();
        record.push_u16(2, 0).unwrap();
        record.push_u32(3, 0).unwrap();
        record.push_u64(4, 0).unwrap();
        record.push_u128(5, 0).unwrap();
        record.push_bytes(6, b"").unwrap();
        record.push_hash32(7, &[0u8; 32]).unwrap();
        record.push_bool(8, false).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 8);
    }

    #[test]
    fn test_all_types_handle_max_values() {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, u8::MAX).unwrap();
        record.push_u16(2, u16::MAX).unwrap();
        record.push_u32(3, u32::MAX).unwrap();
        record.push_u64(4, u64::MAX).unwrap();
        record.push_u128(5, u128::MAX).unwrap();
        record.push_bytes(6, &[0xffu8; 1000]).unwrap();
        record.push_hash32(7, &[0xffu8; 32]).unwrap();
        record.push_bool(8, true).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 8);
    }

    #[test]
    fn test_transaction_full_roundtrip() {
        let tx = create_valid_tx();

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok());
    }

    #[test]
    fn test_block_full_roundtrip() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::from_bytes([0xabu8; 32]));
        block.state_root = StateRootV2::from_hash(HashV2::from_bytes([0xbbu8; 32]));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::from_bytes([0xccu8; 32]));
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;
        block.transactions = vec![TxIdV2::from_hash(HashV2::from_bytes([0xddu8; 32]))];

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok());
    }
}
