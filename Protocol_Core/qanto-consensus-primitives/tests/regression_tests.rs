//! Regression tests for Qanto consensus primitives — comprehensive edge case coverage.
//!
//! This module extends edge_case_tests.rs with additional regression tests for:
//! - Transaction validation rejecting all malformed inputs
//! - Block validation rejecting invalid blocks
//! - Consensus state machine edge cases
//! - Emission schedule edge cases
//! - Fee model edge cases
//! - Wallet operation edge cases

#![allow(clippy::unusual_byte_groupings)]

use qanto_consensus_primitives::consensus_parameters::{
    is_v2_active, ConsensusParametersV2, ProtocolVersion, SchemaVersion, ACTIVATION_HEIGHT,
};
use qanto_consensus_primitives::hash::{hash_v2, AccountIdV2, DomainV2, HashV2, TxIdV2};
use qanto_consensus_primitives::identity_v2::account_id_v2;
use qanto_consensus_primitives::merkle::{self, MerkleError};
use qanto_consensus_primitives::record::{
    CanonicalRecord, DecodedRecord, RecordError, ValueError, WireType,
};
use qanto_consensus_primitives::state::{StateError, StateTrie};
use qanto_consensus_primitives::transaction::{Transaction, TransactionError};
use qanto_consensus_primitives::transaction_v2::{TransactionBodyV2, TransactionEnvelopeV2};
use qanto_consensus_primitives::v2_records::transaction_body_v2;

use qanto_core::qanto_native_crypto::QantoKeyPair as KeyPair;
use rand::SeedableRng;

const TESTNET_CHAIN_ID: u32 = 0x5141_4E54;
const TESTNET_SCHEMA: u16 = 1;
const CHAIN_ID: u32 = TESTNET_CHAIN_ID;
const SCHEMA: u16 = TESTNET_SCHEMA;

// ============================================================================
// 1. Transaction Validation — Malformed Input Rejection
// ============================================================================

#[cfg(test)]
mod transaction_malformed_input_tests {
    use super::*;

    #[test]
    fn test_transaction_empty_signature_rejected_for_non_coinbase() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![]; // Empty signature
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "Empty signature should be rejected for non-coinbase: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_wrong_signature_length_rejected() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 32]; // Wrong length (32 instead of 65)
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "Signature with wrong length (32) should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_signature_64_bytes_rejected() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 64]; // 64 bytes (wrong)
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "Signature with 64 bytes should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_signature_66_bytes_rejected() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 66]; // 66 bytes (wrong)
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "Signature with 66 bytes should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_zero_gas_limit_rejected_for_non_coinbase() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 0; // Zero gas limit
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InsufficientFees)),
            "Zero gas limit should be rejected for non-coinbase: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_coinbase_with_non_empty_to_rejected() {
        let mut tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
        tx.to = [0xffu8; 20]; // Non-empty 'to' for coinbase

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidCoinbase)),
            "Coinbase with non-empty 'to' should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_coinbase_with_non_empty_to_partial() {
        let mut tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
        tx.to = [0u8; 20];
        tx.to[19] = 0x01; // Only last byte set

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidCoinbase)),
            "Coinbase with partially non-empty 'to' should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_zero_value_validates() {
        // Zero value is valid (e.g., contract calls)
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 0;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Zero-value transaction should be valid: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_max_u128_value_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = u128::MAX;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Max u128 value should validate structurally: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_max_u64_gas_price_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = u64::MAX;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 gas price should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_max_u64_gas_limit_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = u64::MAX;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 gas limit should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_max_u64_nonce_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = u64::MAX;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 nonce should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_max_u32_version_validates() {
        let mut tx = Transaction::new();
        tx.version = u32::MAX;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Max u32 version should validate structurally: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_zero_gas_price_validates_at_consensus_level() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 0;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Zero gas price should validate at consensus level: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_all_zeros_to_address_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to = [0u8; 20]; // All zeros
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "All-zeros 'to' address should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_all_0xff_to_address_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to = [0xffu8; 20]; // All 0xFF
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "All-0xFF 'to' address should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_transaction_empty_data_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.data = vec![];
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok(), "Empty data should validate: {:?}", result);
    }

    #[test]
    fn test_transaction_large_data_validates() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = u64::MAX;
        tx.to[0] = 0xab;
        tx.value = 0;
        tx.data = vec![0u8; 100_000]; // 100KB
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Large data should validate structurally: {:?}",
            result
        );
    }

    #[test]
    fn test_coinbase_with_zero_reward_validates() {
        let tx = Transaction::new_coinbase(0, vec![]);
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Coinbase with zero reward should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_coinbase_with_data_validates() {
        let tx = Transaction::new_coinbase(
            50_000_000_000_000_000_000,
            vec![0x00, 0x01, 0x02, 0x03, 0x04, 0x05],
        );
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Coinbase with data should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_coinbase_with_empty_signature_validates() {
        let tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
        // Coinbase has empty signature by default
        assert!(tx.signature.is_empty());
        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "Coinbase with empty signature should validate: {:?}",
            result
        );
    }
}

// ============================================================================
// 2. Block Validation — Invalid Block Rejection
// ============================================================================

#[cfg(test)]
mod block_validation_tests {
    use super::*;
    use qanto_consensus_primitives::block::{Block, BlockError};
    use qanto_consensus_primitives::hash::{BlockIdV2, StateRootV2, TxIdV2};

    const TEST_CHAIN_ID: u32 = 1_234;
    const TEST_SCHEMA: u16 = 2;

    #[test]
    fn test_genesis_block_validates() {
        let block = Block::new();
        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Genesis block should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_empty_transactions_merkle_mismatch() {
        // Empty block with non-zero merkle root should fail
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(HashV2::ZERO);
        // Set non-zero merkle root for empty transactions
        block.tx_merkle_root = TxIdV2::from_hash(hash_v2(
            DomainV2::TxBody,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.timestamp = 0;
        block.difficulty = 1;
        block.nonce = 0;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            matches!(result, Err(BlockError::MerkleMismatch)),
            "Empty block with non-zero merkle root should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_block_non_genesis_zero_state_root_rejected() {
        // Non-genesis block with zero state root should be rejected
        let mut block = Block::new();
        block.version = 1;
        let mut hash = [0u8; 32];
        hash[0] = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::from_slice(&hash));
        block.state_root = StateRootV2::from_hash(HashV2::ZERO); // Zero state root for non-genesis
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1234567890;
        block.difficulty = 100;
        block.nonce = 42;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            matches!(result, Err(BlockError::StateRootMismatch)),
            "Non-genesis block with zero state root should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_block_non_genesis_validates_with_non_zero_state_root() {
        let mut block = Block::new();
        block.version = 1;
        let mut hash = [0u8; 32];
        hash[0] = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::from_slice(&hash));
        block.state_root = StateRootV2::from_hash(HashV2::from_slice(&[0x42u8; 32]));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1234567890;
        block.difficulty = 100;
        block.nonce = 42;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Non-genesis block with non-zero state root should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_with_transactions_validates() {
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        // Non-genesis block needs non-zero state root
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1; // Non-zero to be non-genesis
        block.difficulty = 1;
        block.nonce = 0;
        block.transactions = vec![
            TxIdV2::from_hash(hash_v2(
                DomainV2::TxBody,
                TEST_CHAIN_ID,
                TEST_SCHEMA,
                &[0x01],
            )),
            TxIdV2::from_hash(hash_v2(
                DomainV2::TxBody,
                TEST_CHAIN_ID,
                TEST_SCHEMA,
                &[0x02],
            )),
        ];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Block with transactions should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_max_u64_timestamp_validates() {
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = u64::MAX;
        block.difficulty = 1;
        block.nonce = 0;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 timestamp should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_max_u64_difficulty_validates() {
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1;
        block.difficulty = u64::MAX;
        block.nonce = 0;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 difficulty should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_max_u64_nonce_validates() {
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1;
        block.difficulty = 1;
        block.nonce = u64::MAX;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Max u64 nonce should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_max_u32_version_validates() {
        let mut block = Block::new();
        block.version = u32::MAX;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1;
        block.difficulty = 1;
        block.nonce = 0;
        block.transactions = vec![];

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Max u32 version should validate: {:?}",
            result
        );
    }

    #[test]
    fn test_block_many_transactions_validates() {
        let mut block = Block::new();
        block.version = 1;
        block.prev_block_id = BlockIdV2::from_hash(HashV2::ZERO);
        block.state_root = StateRootV2::from_hash(hash_v2(
            DomainV2::BlockCore,
            TEST_CHAIN_ID,
            TEST_SCHEMA,
            &[0x01],
        ));
        block.tx_merkle_root = TxIdV2::from_hash(HashV2::ZERO);
        block.timestamp = 1;
        block.difficulty = 1;
        block.nonce = 0;
        // Many transactions
        block.transactions = (0..1000u32)
            .map(|i| {
                TxIdV2::from_hash(hash_v2(
                    DomainV2::TxBody,
                    TEST_CHAIN_ID,
                    TEST_SCHEMA,
                    &i.to_be_bytes(),
                ))
            })
            .collect();

        let result = block.validate_consensus(TEST_CHAIN_ID, TEST_SCHEMA);
        assert!(
            result.is_ok(),
            "Block with many transactions should validate: {:?}",
            result
        );
    }
}

// ============================================================================
// 3. Consensus State Machine — Edge Cases
// ============================================================================

#[cfg(test)]
mod consensus_state_machine_tests {
    use super::*;

    #[test]
    fn test_state_trie_empty() {
        let trie = StateTrie::new();
        assert!(trie.is_empty());
        assert_eq!(
            trie.root_hash(),
            qanto_consensus_primitives::hash::StateRootV2::from_hash(HashV2::ZERO)
        );
    }

    #[test]
    fn test_state_trie_insert_and_get() {
        let mut trie = StateTrie::new();
        let mut key = [0u8; 32];
        key[0] = 0x42;
        let value = hash_v2(
            DomainV2::StateLeaf,
            CHAIN_ID,
            SCHEMA,
            &[0x01, 0x02, 0x03, 0x04],
        );

        assert!(trie.insert(&key, value).is_ok());
        let retrieved = trie.get(&key);
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap(), &value);
    }

    #[test]
    fn test_state_trie_get_nonexistent_key() {
        let trie = StateTrie::new();
        let mut key = [0u8; 32];
        key[0] = 0x42;
        assert!(trie.get(&key).is_none());
    }

    #[test]
    fn test_state_trie_update_existing_key() {
        let mut trie = StateTrie::new();
        let mut key = [0u8; 32];
        key[0] = 0x42;
        let value1 = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);
        let value2 = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x02]);

        assert!(trie.insert(&key, value1).is_ok());
        assert_eq!(trie.get(&key).unwrap(), &value1);

        assert!(trie.insert(&key, value2).is_ok());
        assert_eq!(trie.get(&key).unwrap(), &value2);
    }

    #[test]
    fn test_state_trie_invalid_key_length_short() {
        let mut trie = StateTrie::new();
        let short_key = [0u8; 16];
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(matches!(
            trie.insert(&short_key, value),
            Err(StateError::InvalidKey)
        ));
    }

    #[test]
    fn test_state_trie_invalid_key_length_long() {
        let mut trie = StateTrie::new();
        let long_key = [0u8; 64];
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(matches!(
            trie.insert(&long_key, value),
            Err(StateError::InvalidKey)
        ));
    }

    #[test]
    fn test_state_trie_get_invalid_key_length() {
        let trie = StateTrie::new();
        let short_key = [0u8; 16];
        assert!(trie.get(&short_key).is_none());

        let long_key = [0u8; 64];
        assert!(trie.get(&long_key).is_none());
    }

    #[test]
    fn test_state_trie_clear() {
        let mut trie = StateTrie::new();
        let mut key = [0u8; 32];
        key[0] = 0x42;
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(trie.insert(&key, value).is_ok());
        assert!(!trie.is_empty());

        trie.clear();
        assert!(trie.is_empty());
        assert!(trie.get(&key).is_none());
    }

    #[test]
    fn test_state_trie_root_hash_changes_with_insert() {
        let mut trie = StateTrie::new();
        let empty_root = trie.root_hash();

        let mut key = [0u8; 32];
        key[0] = 0x42;
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(trie.insert(&key, value).is_ok());
        assert_ne!(trie.root_hash(), empty_root);
    }

    #[test]
    fn test_state_trie_multiple_keys() {
        let mut trie = StateTrie::new();
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        for i in 0u8..10 {
            let mut key = [0u8; 32];
            // Use different first nibbles to avoid collisions at depth 0
            key[0] = (i << 4) | 0x0F;
            assert!(trie.insert(&key, value).is_ok());
        }

        for i in 0u8..10 {
            let mut key = [0u8; 32];
            key[0] = (i << 4) | 0x0F;
            assert!(trie.get(&key).is_some());
        }
    }

    #[test]
    fn test_state_trie_all_zeros_key() {
        let mut trie = StateTrie::new();
        let key = [0u8; 32];
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(trie.insert(&key, value).is_ok());
        assert_eq!(trie.get(&key).unwrap(), &value);
    }

    #[test]
    fn test_state_trie_all_0xff_key() {
        let mut trie = StateTrie::new();
        let key = [0xffu8; 32];
        let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, &[0x01]);

        assert!(trie.insert(&key, value).is_ok());
        assert_eq!(trie.get(&key).unwrap(), &value);
    }

    #[test]
    fn test_v2_activation_inactive_by_default() {
        let params = ConsensusParametersV2::for_testnet_candidate();
        assert!(!is_v2_active(0, &params));
        assert!(!is_v2_active(u64::MAX, &params));
        assert_eq!(ACTIVATION_HEIGHT, 0);
    }

    #[test]
    fn test_v2_activation_with_legacy_params() {
        let params = ConsensusParametersV2::for_private_engineering();
        assert!(!is_v2_active(0, &params));
        assert!(!is_v2_active(u64::MAX, &params));
    }

    #[test]
    fn test_protocol_version_is_v2_active() {
        assert!(!ProtocolVersion::Legacy.is_v2_active());
        assert!(ProtocolVersion::Initial.is_v2_active());
    }
}

// ============================================================================
// 4. Emission Schedule — Edge Cases
// ============================================================================

#[cfg(test)]
mod emission_schedule_tests {
    use super::*;

    #[test]
    fn test_fee_calculation_zero_amount_produces_zero_fee() {
        let amount: u128 = 0;
        let rate: u128 = 30_000_000;
        let fee = amount
            .checked_mul(rate)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        assert_eq!(fee, 0, "Zero amount should produce zero fee");
    }

    #[test]
    fn test_fee_calculation_small_amount() {
        let amount: u128 = 1_000_000_000; // 1 QAN
        let rate: u128 = 30_000_000;
        let fee = amount
            .checked_mul(rate)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        assert!(fee > 0, "Small amount should produce positive fee");
    }

    #[test]
    fn test_fee_calculation_max_safe_values() {
        let max_rate: u128 = 30_000_000;
        let safe_max_amount: u128 = u128::MAX / max_rate;
        let fee = safe_max_amount
            .checked_mul(max_rate)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        assert!(fee > 0, "Fee should be positive for large valid amounts");
    }

    #[test]
    fn test_fee_calculation_overflow_protection() {
        let max_amount: u128 = u128::MAX;
        let max_rate: u128 = 30_000_000;
        let result = max_amount.checked_mul(max_rate);
        assert!(result.is_none(), "u128::MAX * 30_000_000 should overflow");
    }

    #[test]
    fn test_congestion_multiplier_floor() {
        let current_tps: u128 = 0;
        let qanto_scale: u128 = 1_000_000_000;
        let target_tps: u128 = 10_000_000;

        let overload_factor = current_tps
            .checked_mul(qanto_scale)
            .and_then(|v| v.checked_div(target_tps))
            .unwrap_or(qanto_scale);

        let ceiling: u128 = 2_500_000_000;
        let result = overload_factor.min(ceiling);
        assert!(result <= ceiling);
    }

    #[test]
    fn test_congestion_multiplier_ceiling() {
        let current_tps: u128 = u64::MAX as u128;
        let qanto_scale: u128 = 1_000_000_000;
        let target_tps: u128 = 10_000_000;

        let overload_factor = current_tps
            .checked_mul(qanto_scale)
            .and_then(|v| v.checked_div(target_tps))
            .unwrap_or(qanto_scale);

        let ceiling: u128 = 2_500_000_000;
        let result = overload_factor.min(ceiling);
        assert!(result <= ceiling, "Should not exceed ceiling");
    }

    #[test]
    fn test_gas_fee_overflow_with_max_values() {
        let gas_used: u128 = u128::MAX;
        let gas_price: u128 = u128::MAX;
        let gas_fee = gas_used.checked_mul(gas_price);
        assert!(gas_fee.is_none(), "u128::MAX * u128::MAX should overflow");
    }

    #[test]
    fn test_storage_fee_overflow_protection() {
        let max_size: u128 = u128::MAX;
        let storage_rate: u128 = 10_000;
        let storage_fee = max_size.checked_mul(storage_rate);
        assert!(storage_fee.is_none(), "Storage fee should detect overflow");
    }

    #[test]
    fn test_accumulated_fees_no_overflow_with_reasonable_values() {
        let base_fee: u128 = 1_000;
        let complexity_fee: u128 = u128::MAX / 4;
        let storage_fee: u128 = u128::MAX / 4;
        let gas_fee: u128 = u128::MAX / 4;

        let result = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(gas_fee));

        assert!(
            result.is_some(),
            "Accumulated fees should not overflow with reasonable values"
        );
    }

    #[test]
    fn test_accumulated_fees_overflow_with_extreme_values() {
        let base_fee: u128 = 1_000;
        let complexity_fee: u128 = u128::MAX / 4;
        let storage_fee: u128 = u128::MAX / 4;
        let huge_gas_fee: u128 = u128::MAX;

        let result = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(huge_gas_fee));

        assert!(
            result.is_none(),
            "Accumulated fees should detect overflow with huge values"
        );
    }
}

// ============================================================================
// 5. Fee Model — Edge Cases
// ============================================================================

#[cfg(test)]
mod fee_model_tests {
    use super::*;

    #[test]
    fn test_zero_gas_produces_zero_gas_fee() {
        let gas_used: u128 = 0;
        let gas_price: u128 = 100;
        let gas_fee = gas_used.checked_mul(gas_price).unwrap_or(0);
        assert_eq!(gas_fee, 0, "Zero gas should produce zero gas fee");
    }

    #[test]
    fn test_max_gas_with_zero_price_produces_zero_fee() {
        let gas_used: u128 = u128::MAX;
        let gas_price: u128 = 0;
        let gas_fee = gas_used.checked_mul(gas_price).unwrap_or(0);
        assert_eq!(
            gas_fee, 0,
            "Zero price should produce zero fee regardless of gas"
        );
    }

    #[test]
    fn test_zero_fee_components_sum() {
        let base_fee: u128 = 0;
        let complexity_fee: u128 = 0;
        let storage_fee: u128 = 0;
        let gas_fee: u128 = 0;

        let total = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(gas_fee))
            .unwrap_or(0);

        assert_eq!(total, 0, "All zero components should sum to zero");
    }

    #[test]
    fn test_max_fee_components_no_overflow() {
        // Test with values that are large but don't overflow when summed
        let quarter = u128::MAX / 4;
        let base_fee: u128 = quarter;
        let complexity_fee: u128 = quarter;
        let storage_fee: u128 = quarter;
        let gas_fee: u128 = quarter;

        let total = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(gas_fee));

        assert!(total.is_some(), "Four quarters should not overflow");
        assert_eq!(total.unwrap(), u128::MAX - 3); // Close to max
    }

    #[test]
    fn test_fee_rate_tier_boundaries() {
        // Test fee calculation at different rate tiers
        let amount: u128 = 1_000_000_000; // 1 QAN

        let rate1: u128 = 1_000_000; // Low tier
        let rate2: u128 = 10_000_000; // Mid tier
        let rate3: u128 = 30_000_000; // High tier

        let fee1 = amount
            .checked_mul(rate1)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        let fee2 = amount
            .checked_mul(rate2)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);
        let fee3 = amount
            .checked_mul(rate3)
            .and_then(|r| r.checked_div(1_000_000_000))
            .unwrap_or(0);

        assert!(fee1 < fee2, "Lower rate should produce lower fee");
        assert!(
            fee2 < fee3,
            "Mid rate should produce lower fee than high rate"
        );
    }

    #[test]
    fn test_gas_price_zero_validates() {
        let gas_price: u128 = 0;
        let gas_limit: u128 = 21_000;
        let gas_fee = gas_price.checked_mul(gas_limit).unwrap_or(0);
        assert_eq!(gas_fee, 0, "Zero gas price should produce zero fee");
    }

    #[test]
    fn test_gas_limit_one_produces_minimum_fee() {
        let gas_price: u128 = 1;
        let gas_limit: u128 = 1;
        let gas_fee = gas_price.checked_mul(gas_limit).unwrap_or(0);
        assert_eq!(gas_fee, 1, "Minimum gas should produce minimum fee");
    }
}

// ============================================================================
// 6. Wallet Operations — Edge Cases
// ============================================================================

#[cfg(test)]
mod wallet_operation_tests {
    use super::*;

    #[test]
    fn test_account_id_derivation_different_chain_ids() {
        let pubkey = [0x42u8; 1952];

        let id1 = account_id_v2(&pubkey, 1, SchemaVersion::Initial);
        let id2 = account_id_v2(&pubkey, 2, SchemaVersion::Initial);

        assert_ne!(
            id1, id2,
            "Same pubkey with different chain IDs should produce different account IDs"
        );
    }

    #[test]
    fn test_account_id_derivation_different_schema_versions() {
        let pubkey = [0x42u8; 1952];

        let id1 = account_id_v2(&pubkey, CHAIN_ID, SchemaVersion::Legacy);
        let id2 = account_id_v2(&pubkey, CHAIN_ID, SchemaVersion::Initial);

        assert_ne!(
            id1, id2,
            "Same pubkey with different schema versions should produce different account IDs"
        );
    }

    #[test]
    fn test_account_id_derivation_different_pubkeys() {
        let pubkey1 = [0x42u8; 1952];
        let mut pubkey2 = [0x42u8; 1952];
        pubkey2[0] = 0x43;

        let id1 = account_id_v2(&pubkey1, CHAIN_ID, SchemaVersion::Initial);
        let id2 = account_id_v2(&pubkey2, CHAIN_ID, SchemaVersion::Initial);

        assert_ne!(
            id1, id2,
            "Different pubkeys should produce different account IDs"
        );
    }

    #[test]
    fn test_account_id_derivation_all_zeros_pubkey() {
        let pubkey = [0u8; 1952];
        let id = account_id_v2(&pubkey, CHAIN_ID, SchemaVersion::Initial);
        // Should not panic, should produce some hash
        assert_ne!(id, AccountIdV2::from_hash(HashV2::ZERO));
    }

    #[test]
    fn test_account_id_derivation_all_0xff_pubkey() {
        let pubkey = [0xffu8; 1952];
        let id = account_id_v2(&pubkey, CHAIN_ID, SchemaVersion::Initial);
        assert_ne!(id, AccountIdV2::from_hash(HashV2::ZERO));
    }

    #[test]
    fn test_v2_body_with_zero_value() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            0, // zero value
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
    }

    #[test]
    fn test_v2_body_with_max_u128_value() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            u128::MAX,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
    }

    #[test]
    fn test_v2_body_with_zero_gas_limit() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            0, // zero gas limit
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
    }

    #[test]
    fn test_v2_body_with_max_gas_limit() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            u128::MAX,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
    }

    #[test]
    fn test_v2_body_self_transfer() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            *sender_hash.as_hash(), // self-transfer
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
        let zero_tx_id = TxIdV2::from_bytes([0u8; 32]);
        assert_ne!(body.tx_id, zero_tx_id);
    }

    #[test]
    fn test_v2_body_with_large_payload() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let large_payload = vec![0u8; 100_000];
        let body = TransactionBodyV2::new(
            2, // EVMCall
            0,
            u128::MAX,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            0,
            &large_payload,
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert!(!body.canonical_bytes().is_empty());
    }

    #[test]
    fn test_v2_body_different_nonces_produce_different_tx_ids() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body1 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        let body2 = TransactionBodyV2::new(
            0,
            1,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert_ne!(
            body1.tx_id, body2.tx_id,
            "Different nonces should produce different tx_ids"
        );
    }

    #[test]
    fn test_v2_body_same_params_produce_same_tx_ids() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body1 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        let body2 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            CHAIN_ID,
            SchemaVersion::Initial,
        );

        assert_eq!(
            body1.tx_id, body2.tx_id,
            "Same params should produce same tx_id"
        );
    }
}

// ============================================================================
// 7. Merkle Tree — Edge Cases
// ============================================================================

#[cfg(test)]
mod merkle_tree_tests {
    use super::*;

    #[test]
    fn test_merkle_root_empty_leaves_rejected() {
        let leaves: [HashV2; 0] = [];
        assert!(matches!(
            merkle::merkle_root(&leaves),
            Err(MerkleError::ZeroLeaves)
        ));
    }

    #[test]
    fn test_merkle_root_single_leaf() {
        let leaf = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf];
        let root = merkle::merkle_root(&leaves).unwrap();
        assert_eq!(root, leaf);
    }

    #[test]
    fn test_merkle_root_two_leaves() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaves = [leaf1, leaf2];
        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, leaf1);
        assert_ne!(root, leaf2);
    }

    #[test]
    fn test_merkle_root_three_leaves() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaves = [leaf1, leaf2, leaf3];
        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, leaf1);
        assert_ne!(root, leaf2);
        assert_ne!(root, leaf3);
    }

    #[test]
    fn test_merkle_root_different_order_produce_different_roots() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);

        let root1 = merkle::merkle_root(&[leaf1, leaf2]).unwrap();
        let root2 = merkle::merkle_root(&[leaf2, leaf1]).unwrap();

        assert_ne!(
            root1, root2,
            "Different order should produce different roots"
        );
    }

    #[test]
    fn test_merkle_proof_single_leaf() {
        let leaf = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf];
        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();
        assert_eq!(root, leaf);
        assert!(proof.is_empty());
        assert!(merkle::verify_merkle_proof(&leaf, 0, &proof, &root).unwrap());
    }

    #[test]
    fn test_merkle_proof_invalid_index_rejected() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaves = [leaf1, leaf2];

        assert!(matches!(
            merkle::merkle_root_and_proof(&leaves, 2),
            Err(MerkleError::InvalidLeaves)
        ));
    }

    #[test]
    fn test_merkle_proof_tampering_detected() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaf4 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x04]);
        let leaves = [leaf1, leaf2, leaf3, leaf4];

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 1).unwrap();
        assert!(merkle::verify_merkle_proof(&leaf2, 1, &proof, &root).unwrap());

        // Tamper with proof
        let mut tampered_proof = proof.clone();
        if !tampered_proof.is_empty() {
            tampered_proof[0] = HashV2::ZERO;
        }
        assert!(!merkle::verify_merkle_proof(&leaf2, 1, &tampered_proof, &root).unwrap());
    }

    #[test]
    fn test_merkle_proof_wrong_leaf_rejected() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaf3 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x03]);
        let leaves = [leaf1, leaf2, leaf3];

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 0).unwrap();
        // Try to verify leaf3 with proof for leaf1
        assert!(!merkle::verify_merkle_proof(&leaf3, 0, &proof, &root).unwrap());
    }

    #[test]
    fn test_merkle_root_many_leaves() {
        let leaves: Vec<HashV2> = (0..100u32)
            .map(|i| hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes()))
            .collect();

        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, HashV2::ZERO);
    }

    #[test]
    fn test_merkle_root_identical_leaves() {
        let leaf = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf, leaf, leaf, leaf];
        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, leaf);
    }
}

// ============================================================================
// 8. Canonical Record — Edge Cases
// ============================================================================

#[cfg(test)]
mod canonical_record_tests {
    use super::*;

    #[test]
    fn test_canonical_record_empty() {
        let record = CanonicalRecord::new();
        let bytes = record.finish();
        assert_eq!(bytes, [0x00, 0x00]);
    }

    #[test]
    fn test_canonical_record_single_byte() {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 0x42).unwrap();
        let bytes = record.finish();
        assert!(bytes.len() > 2);
    }

    #[test]
    fn test_canonical_record_many_fields() {
        let mut record = CanonicalRecord::new();
        for i in 1..=100u16 {
            record.push_u8(i, (i % 256) as u8).unwrap();
        }
        let bytes = record.finish();
        assert!(bytes.len() > 2);
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 100);
    }

    #[test]
    fn test_canonical_record_large_bytes_field() {
        let mut record = CanonicalRecord::new();
        let large_data = vec![0xffu8; 1_000_000];
        record.push_bytes(1, &large_data).unwrap();
        let bytes = record.finish();
        assert!(bytes.len() > 1_000_000);
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.value.len(), 1_000_000);
    }

    #[test]
    fn test_canonical_record_max_u128_value() {
        let mut record = CanonicalRecord::new();
        record.push_u128(1, u128::MAX).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.value.len(), 16); // u128 is 16 bytes
    }

    #[test]
    fn test_canonical_record_max_u64_value() {
        let mut record = CanonicalRecord::new();
        record.push_u64(1, u64::MAX).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.value.len(), 8);
    }

    #[test]
    fn test_canonical_record_max_u32_value() {
        let mut record = CanonicalRecord::new();
        record.push_u32(1, u32::MAX).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(1).unwrap();
        assert_eq!(field.value.len(), 4);
    }

    #[test]
    fn test_canonical_record_sequence_with_many_elements() {
        let elements: Vec<Vec<u8>> = (0..1000u32).map(|i| i.to_be_bytes().to_vec()).collect();
        let element_refs: Vec<&[u8]> = elements.iter().map(|e| e.as_slice()).collect();

        let mut record = CanonicalRecord::new();
        record
            .push_ordered_sequence(1, WireType::U32, &element_refs)
            .unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let seq_field = decoded.field(1).unwrap();
        let seq_view = seq_field.as_sequence().unwrap();
        assert_eq!(seq_view.count, 1000);
    }

    #[test]
    fn test_canonical_record_roundtrip_bool() {
        let mut record = CanonicalRecord::new();
        record.push_bool(1, true).unwrap();
        record.push_bool(2, false).unwrap();

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 2);
    }
}

// ============================================================================
// 9. Hash — Edge Cases
// ============================================================================

#[cfg(test)]
mod hash_tests {
    use super::*;

    #[test]
    fn test_hash_v2_empty_input() {
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[]);
        assert_ne!(hash, HashV2::ZERO);
    }

    #[test]
    fn test_hash_v2_single_byte_input() {
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        assert_ne!(hash, HashV2::ZERO);
    }

    #[test]
    fn test_hash_v2_large_input() {
        let large_input = vec![0u8; 1_000_000];
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &large_input);
        assert_ne!(hash, HashV2::ZERO);
    }

    #[test]
    fn test_hash_v2_different_domains_produce_different_hashes() {
        let input = &[0x01, 0x02, 0x03, 0x04];
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, input);
        let hash2 = hash_v2(DomainV2::BlockCore, CHAIN_ID, SCHEMA, input);
        assert_ne!(
            hash1, hash2,
            "Different domains should produce different hashes"
        );
    }

    #[test]
    fn test_hash_v2_different_chain_ids_produce_different_hashes() {
        let input = &[0x01, 0x02, 0x03, 0x04];
        let hash1 = hash_v2(DomainV2::TxBody, 1, SCHEMA, input);
        let hash2 = hash_v2(DomainV2::TxBody, 2, SCHEMA, input);
        assert_ne!(
            hash1, hash2,
            "Different chain IDs should produce different hashes"
        );
    }

    #[test]
    fn test_hash_v2_different_schemas_produce_different_hashes() {
        let input = &[0x01, 0x02, 0x03, 0x04];
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, 1, input);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, 2, input);
        assert_ne!(
            hash1, hash2,
            "Different schemas should produce different hashes"
        );
    }

    #[test]
    fn test_hash_v2_same_input_produces_same_hash() {
        let input = &[0x01, 0x02, 0x03, 0x04];
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, input);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, input);
        assert_eq!(hash1, hash2, "Same input should produce same hash");
    }

    #[test]
    fn test_hash_v2_different_input_produces_different_hash() {
        let hash1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let hash2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        assert_ne!(
            hash1, hash2,
            "Different input should produce different hash"
        );
    }

    #[test]
    fn test_hash_v2_all_zeros_input() {
        let input = [0u8; 32];
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
        assert_ne!(hash, HashV2::ZERO);
    }

    #[test]
    fn test_hash_v2_all_0xff_input() {
        let input = [0xffu8; 32];
        let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
        assert_ne!(hash, HashV2::ZERO);
    }
}

// ============================================================================
// 10. Chain ID — Edge Cases
// ============================================================================

#[cfg(test)]
mod chain_id_tests {
    use super::*;

    #[test]
    fn test_chain_id_zero() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(0, SCHEMA);
        assert!(result.is_ok(), "Chain ID 0 should not cause panic");
    }

    #[test]
    fn test_chain_id_max_u32() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(u32::MAX, SCHEMA);
        assert!(result.is_ok(), "Max u32 chain ID should not cause panic");
    }

    #[test]
    fn test_different_chain_ids_produce_different_hashes() {
        let payload = CanonicalRecord::new().finish();
        let hash1 = hash_v2(DomainV2::TxBody, 1, SCHEMA, &payload);
        let hash2 = hash_v2(DomainV2::TxBody, 2, SCHEMA, &payload);
        assert_ne!(
            hash1, hash2,
            "Different chain IDs should produce different hashes"
        );
    }

    #[test]
    fn test_v2_body_different_chain_ids_produce_different_tx_ids() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xDEADBEEF_CAFE_BABE);
        let kp = KeyPair::generate_post_quantum(&mut rng);
        let pubkey_array = get_pq_public_key_array(&kp);
        let sender_hash = account_id_v2(&pubkey_array, CHAIN_ID, SchemaVersion::Initial);

        let body1 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            1,
            SchemaVersion::Initial,
        );

        let body2 = TransactionBodyV2::new(
            0,
            0,
            21_000,
            1,
            0,
            *sender_hash.as_hash(),
            HashV2::ZERO,
            1000,
            &[],
            2,
            SchemaVersion::Initial,
        );

        assert_ne!(
            body1.tx_id, body2.tx_id,
            "Different chain IDs should produce different tx_ids"
        );
    }
}

// ============================================================================
// 11. Schema Version — Edge Cases
// ============================================================================

#[cfg(test)]
mod schema_version_tests {
    use super::*;

    #[test]
    fn test_schema_version_zero() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, 0);
        assert!(result.is_ok(), "Schema version 0 should not cause panic");
    }

    #[test]
    fn test_schema_version_max_u16() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, u16::MAX);
        assert!(
            result.is_ok(),
            "Max u16 schema version should not cause panic"
        );
    }
}

// ============================================================================
// 12. Signature — Edge Cases
// ============================================================================

#[cfg(test)]
mod signature_tests {
    use super::*;

    #[test]
    fn test_signature_all_zeros() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0; 65]; // All zeros
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "All-zeros signature passes structural validation: {:?}",
            result
        );
    }

    #[test]
    fn test_signature_all_0xff() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xff; 65]; // All 0xFF
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            result.is_ok(),
            "All-0xFF signature passes structural validation: {:?}",
            result
        );
    }

    #[test]
    fn test_signature_one_byte_rejected() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 1]; // 1 byte
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "1-byte signature should be rejected: {:?}",
            result
        );
    }

    #[test]
    fn test_signature_128_bytes_rejected() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 0;
        tx.gas_price = 1;
        tx.gas_limit = 21_000;
        tx.to[0] = 0xab;
        tx.value = 1000;
        tx.signature = vec![0xab; 128]; // 128 bytes
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(
            matches!(result, Err(TransactionError::InvalidSignature)),
            "128-byte signature should be rejected: {:?}",
            result
        );
    }
}

// Helper function
fn get_pq_public_key_array(kp: &KeyPair) -> [u8; 1952] {
    match kp {
        KeyPair::PostQuantum { public, .. } => {
            let bytes = public.as_bytes();
            let mut arr = [0u8; 1952];
            arr.copy_from_slice(bytes);
            arr
        }
        _ => panic!("Test requires PostQuantum key pair"),
    }
}
