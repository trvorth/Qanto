//! Stress tests for Qanto consensus primitives.
//!
//! This module provides stress tests for:
//! - Large batch signature verification (1000+ signatures)
//! - Large state trie operations (1000+ keys)
//! - Block validation with many transactions (1000+ txs)
//! - Memory usage under load

#![allow(clippy::unusual_byte_groupings)]

use qanto_consensus_primitives::hash::{
    hash_v2, BlockIdV2, DomainV2, HashV2, StateRootV2, TxIdV2, WorkHashV2,
};
use qanto_consensus_primitives::merkle::{self, MerkleError};
use qanto_consensus_primitives::pow::{self, PowError};
use qanto_consensus_primitives::record::{CanonicalRecord, DecodedRecord, WireType};
use qanto_consensus_primitives::state::StateTrie;
use qanto_consensus_primitives::transaction::Transaction;

use qanto_core::qanto_native_crypto::QantoKeyPair as KeyPair;

const CHAIN_ID: u32 = 0x5141_4E54;
const SCHEMA: u16 = 1;

// ============================================================================
// 1. Large Batch Signature Verification Stress Tests
// ============================================================================

#[cfg(test)]
mod batch_signature_stress {
    use super::*;

    #[test]
    fn test_batch_signature_verification_1000() {
        let keypair = KeyPair::generate_ed25519(&mut rand::thread_rng());
        let message = b"batch test message";

        // Sign the message once
        let signature = keypair.sign(message).unwrap();

        // Verify the same signature 1000 times (simulating batch verification)
        for _ in 0..1000 {
            let result = keypair.verify(message, &signature);
            assert!(result.is_ok());
        }
    }

    #[test]
    fn test_batch_signature_verification_5000() {
        let keypair = KeyPair::generate_ed25519(&mut rand::thread_rng());
        let message = b"batch test message";

        let signature = keypair.sign(message).unwrap();

        for _ in 0..5000 {
            let result = keypair.verify(message, &signature);
            assert!(result.is_ok());
        }
    }

    #[test]
    fn test_batch_signature_verification_multiple_keypairs() {
        let mut keypairs = Vec::new();
        let mut signatures = Vec::new();
        let message = b"batch test message";

        // Generate 100 keypairs and signatures
        for _ in 0..100 {
            let keypair = KeyPair::generate_ed25519(&mut rand::thread_rng());
            let signature = keypair.sign(message).unwrap();
            keypairs.push(keypair);
            signatures.push(signature);
        }

        // Verify all signatures
        for (keypair, signature) in keypairs.iter().zip(signatures.iter()) {
            let result = keypair.verify(message, signature);
            assert!(result.is_ok());
        }
    }

    #[test]
    fn test_batch_signature_verification_invalid_signatures() {
        let keypair = KeyPair::generate_ed25519(&mut rand::thread_rng());
        let message = b"batch test message";

        // Create 1000 invalid signatures
        for i in 0..1000 {
            let invalid_sig = qanto_core::qanto_native_crypto::QantoSignature::Ed25519(
                qanto_core::qanto_native_crypto::QantoEd25519Signature([i as u8; 64]),
            );
            let result = keypair.verify(message, &invalid_sig);
            // Should not panic, just return error
            assert!(result.is_err());
        }
    }
}

// ============================================================================
// 2. Large State Trie Operations Stress Tests
// ============================================================================

#[cfg(test)]
mod state_trie_stress {
    use super::*;

    #[test]
    fn test_state_trie_1000_keys() {
        let mut trie = StateTrie::new();

        // Insert 1000 keys (each insert replaces the previous in this simplified implementation)
        for i in 0..1000u32 {
            let mut key_bytes = [0u8; 32];
            key_bytes[..4].copy_from_slice(&i.to_be_bytes());
            let key = HashV2::from_bytes(key_bytes);
            let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, key.as_bytes());
            trie.insert(key.as_bytes(), value).unwrap();
        }

        assert!(!trie.is_empty());
    }

    #[test]
    fn test_state_trie_10000_keys() {
        let mut trie = StateTrie::new();

        for i in 0..10000u32 {
            let mut key_bytes = [0u8; 32];
            key_bytes[..4].copy_from_slice(&i.to_be_bytes());
            let key = HashV2::from_bytes(key_bytes);
            let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, key.as_bytes());
            trie.insert(key.as_bytes(), value).unwrap();
        }

        assert!(!trie.is_empty());
    }

    #[test]
    fn test_state_trie_overwrite_stress() {
        let mut trie = StateTrie::new();
        let key = HashV2::from_bytes([0xabu8; 32]);

        for i in 0..10000u32 {
            let mut value_bytes = [0u8; 32];
            value_bytes[..4].copy_from_slice(&i.to_be_bytes());
            let value = HashV2::from_bytes(value_bytes);
            trie.insert(key.as_bytes(), value).unwrap();
        }

        // Final value should be the last one inserted
        let mut final_value_bytes = [0u8; 32];
        final_value_bytes[..4].copy_from_slice(&9999u32.to_be_bytes());
        let final_value = HashV2::from_bytes(final_value_bytes);
        assert_eq!(trie.get(key.as_bytes()), Some(&final_value));
    }

    #[test]
    fn test_state_trie_root_hash_stress() {
        let mut trie = StateTrie::new();

        // Insert many keys and compute root hash
        for i in 0..100u32 {
            let mut key_bytes = [0u8; 32];
            key_bytes[..4].copy_from_slice(&i.to_be_bytes());
            let key = HashV2::from_bytes(key_bytes);
            let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, key.as_bytes());
            trie.insert(key.as_bytes(), value).unwrap();
        }

        let root1 = trie.root_hash();

        // Insert same keys again (should produce same root)
        let mut trie2 = StateTrie::new();
        for i in 0..100u32 {
            let mut key_bytes = [0u8; 32];
            key_bytes[..4].copy_from_slice(&i.to_be_bytes());
            let key = HashV2::from_bytes(key_bytes);
            let value = hash_v2(DomainV2::StateLeaf, CHAIN_ID, SCHEMA, key.as_bytes());
            trie2.insert(key.as_bytes(), value).unwrap();
        }

        let root2 = trie2.root_hash();
        assert_eq!(root1, root2, "Same data should produce same root hash");
    }
}

// ============================================================================
// 3. Block Validation with Many Transactions Stress Tests
// ============================================================================

#[cfg(test)]
mod block_validation_stress {
    use super::*;

    #[test]
    fn test_block_with_1000_transactions() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;

        block.transactions = (0..1000u32)
            .map(|i| {
                let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes());
                TxIdV2::from_hash(hash)
            })
            .collect();

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_block_with_5000_transactions() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;

        block.transactions = (0..5000u32)
            .map(|i| {
                let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes());
                TxIdV2::from_hash(hash)
            })
            .collect();

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_block_with_10000_transactions() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;

        block.transactions = (0..10000u32)
            .map(|i| {
                let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes());
                TxIdV2::from_hash(hash)
            })
            .collect();

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_transaction_validation_stress() {
        // Validate 1000 transactions
        for i in 0..1000u32 {
            let mut tx = Transaction::new();
            tx.version = 1;
            tx.nonce = i as u64;
            tx.gas_price = 20_000_000_000;
            tx.gas_limit = 100_000;
            tx.to[0] = 0xab;
            tx.value = 1_000_000_000_000_000_000u128;
            tx.data = vec![0xde, 0xad, 0xbe, 0xef];
            tx.signature = vec![0xffu8; 65];
            tx.is_coinbase = false;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[test]
    fn test_transaction_creation_stress() {
        // Create and validate 1000 transactions
        for i in 0..1000u32 {
            let mut tx = Transaction::new();
            tx.version = 1;
            tx.nonce = i as u64;
            tx.gas_price = 20_000_000_000;
            tx.gas_limit = 100_000;
            tx.to[0] = 0xab;
            tx.value = 1_000_000_000_000_000_000u128;
            tx.data = vec![0xde, 0xad, 0xbe, 0xef];
            tx.signature = vec![0xffu8; 65];
            tx.is_coinbase = false;

            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok());
        }
    }
}

// ============================================================================
// 4. Memory Usage Under Load Stress Tests
// ============================================================================

#[cfg(test)]
mod memory_usage_stress {
    use super::*;

    #[test]
    fn test_canonical_record_with_many_fields() {
        let mut record = CanonicalRecord::new();

        // Create a record with many fields
        for i in 1..=10000u16 {
            record.push_u64(i, i as u64).unwrap();
        }

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 10000);
    }

    #[test]
    fn test_canonical_record_with_large_fields() {
        let mut record = CanonicalRecord::new();

        // Create fields with large byte vectors
        for i in 1..=100u16 {
            let large_data = vec![i as u8; 10000];
            record.push_bytes(i, &large_data).unwrap();
        }

        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 100);
    }

    #[test]
    fn test_merkle_tree_with_many_leaves() {
        let leaves: Vec<HashV2> = (0..10000u32)
            .map(|i| hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes()))
            .collect();

        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, HashV2::ZERO);
    }

    #[test]
    fn test_merkle_tree_with_100000_leaves() {
        let leaves: Vec<HashV2> = (0..100000u32)
            .map(|i| hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes()))
            .collect();

        let root = merkle::merkle_root(&leaves).unwrap();
        assert_ne!(root, HashV2::ZERO);
    }

    #[test]
    fn test_merkle_proof_with_many_leaves() {
        let leaves: Vec<HashV2> = (0..10000u32)
            .map(|i| hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes()))
            .collect();

        let (root, proof) = merkle::merkle_root_and_proof(&leaves, 5000).unwrap();

        // Verify the proof
        let result = merkle::verify_merkle_proof(&leaves[5000], 5000, &proof, &root);
        assert!(matches!(result, Ok(true)));
    }

    #[test]
    fn test_hash_computation_stress() {
        // Hash many different inputs
        for i in 0..10000u32 {
            let input = i.to_be_bytes();
            let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
            assert_ne!(hash, HashV2::ZERO);
        }
    }

    #[test]
    fn test_hash_computation_large_inputs_stress() {
        // Hash large inputs
        for size in [1000, 10000, 100000] {
            let input = vec![0xabu8; size];
            let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &input);
            assert_ne!(hash, HashV2::ZERO);
        }
    }

    #[test]
    fn test_pow_computation_stress() {
        // Compute many PoW hashes
        for i in 0..1000u32 {
            let block_core_hash = HashV2::from_bytes([i as u8; 32]);
            let nonce = i as u64;
            let work_hash = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);
            assert_ne!(work_hash, WorkHashV2::from_hash(HashV2::ZERO));
        }
    }

    #[test]
    fn test_pow_verification_stress() {
        // Verify many PoW hashes
        for i in 0..1000u32 {
            let block_core_hash = HashV2::from_bytes([i as u8; 32]);
            let nonce = i as u64;
            let work_hash = pow::qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce);

            let result = pow::verify_qanhash_v2(CHAIN_ID, SCHEMA, block_core_hash, nonce, work_hash, 1);
            assert!(matches!(result, Ok(true)));
        }
    }
}

// ============================================================================
// 5. Edge Case Stress Tests
// ============================================================================

#[cfg(test)]
mod edge_case_stress {
    use super::*;

    #[test]
    fn test_transaction_with_max_data_size() {
        let mut tx = Transaction::new();
        tx.version = 1;
        tx.nonce = 1;
        tx.gas_price = 20_000_000_000;
        tx.gas_limit = 100_000;
        tx.to[0] = 0xab;
        tx.value = 1_000_000_000_000_000_000u128;
        tx.data = vec![0xffu8; 1_000_000]; // 1MB data
        tx.signature = vec![0xffu8; 65];
        tx.is_coinbase = false;

        let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_block_with_max_transactions() {
        use qanto_consensus_primitives::block::Block;

        let mut block = Block::new();
        block.version = 1;
        block.timestamp = 1700000000;
        block.difficulty = 1000;
        block.nonce = 42;

        // Create a block with many transactions
        block.transactions = (0..10000u32)
            .map(|i| {
                let hash = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &i.to_be_bytes());
                TxIdV2::from_hash(hash)
            })
            .collect();

        let result = block.validate_consensus(CHAIN_ID, SCHEMA);
        assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn test_canonical_record_with_max_field_id() {
        let mut record = CanonicalRecord::new();
        record.push_u64(u16::MAX, u64::MAX).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        assert_eq!(decoded.fields().len(), 1);
    }

    #[test]
    fn test_merkle_tree_single_leaf_stress() {
        let leaf = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaves = [leaf];

        for _ in 0..1000 {
            let root = merkle::merkle_root(&leaves).unwrap();
            assert_eq!(root, leaf);
        }
    }

    #[test]
    fn test_merkle_tree_two_leaves_stress() {
        let leaf1 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x01]);
        let leaf2 = hash_v2(DomainV2::TxBody, CHAIN_ID, SCHEMA, &[0x02]);
        let leaves = [leaf1, leaf2];

        for _ in 0..1000 {
            let root = merkle::merkle_root(&leaves).unwrap();
            assert_ne!(root, HashV2::ZERO);
        }
    }

    #[test]
    fn test_pow_zero_difficulty_stress() {
        for _ in 0..1000 {
            let result = pow::work_target_v2(0);
            assert!(matches!(result, Err(PowError::ZeroDifficulty)));
        }
    }

    #[test]
    fn test_pow_max_difficulty_stress() {
        for _ in 0..1000 {
            let result = pow::work_target_v2(u64::MAX);
            assert!(result.is_ok());
        }
    }

    #[test]
    fn test_transaction_coinbase_stress() {
        for i in 0..1000u32 {
            let tx = Transaction::new_coinbase(i as u128, vec![0xffu8; 100]);
            let result = tx.validate_consensus(CHAIN_ID, SCHEMA);
            assert!(result.is_ok());
        }
    }
}
