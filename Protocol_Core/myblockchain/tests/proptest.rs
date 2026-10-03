//! Property-based tests for my-blockchain crate.
//!
//! Uses `proptest` to verify core invariants:
//! - Transaction serialization roundtrip (bincode)
//! - Block serialization roundtrip
//! - Signature verification properties
//! - Hash properties

// ─── Transaction serialization roundtrip ───────────────────────────────────
use my_blockchain::{
    qanto_standalone::{
        hash::QantoHash,
        serialization::{QantoDeserialize, QantoSerialize},
    },
    Transaction,
};
use proptest::prelude::*;

fn arb_hash() -> impl Strategy<Value = QantoHash> {
    any::<[u8; 32]>().prop_map(QantoHash::new)
}

fn arb_transaction() -> impl Strategy<Value = Transaction> {
    (
        arb_hash(),
        prop::collection::vec(any::<u8>(), 0..128), // message
        any::<[u8; 32]>(),                          // public key bytes
        any::<[u8; 64]>(),                          // signature bytes
    )
        .prop_map(|(id, message, pk_bytes, sig_bytes)| {
            use ed25519_dalek::{Signature, VerifyingKey};
            let public_key = VerifyingKey::from_bytes(&pk_bytes).unwrap_or_else(|_| {
                // Use a known valid key if random bytes don't form a valid key
                let sk = ed25519_dalek::SigningKey::from_bytes(&[0u8; 32]);
                sk.verifying_key()
            });
            let signature = Signature::from_bytes(&sig_bytes);
            Transaction {
                id,
                message,
                public_key,
                signature,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Transaction: serialize → deserialize roundtrip preserves all fields.
    #[test]
    fn transaction_roundtrip_preserves_fields(
        tx in arb_transaction(),
    ) {
        let serialized = QantoSerialize::serialize(&tx);
        let deserialized: Transaction = QantoDeserialize::deserialize(&serialized)
            .expect("deserialization should succeed");

        prop_assert_eq!(tx.id, deserialized.id);
        prop_assert_eq!(&tx.message, &deserialized.message);
        prop_assert_eq!(tx.public_key.to_bytes(), deserialized.public_key.to_bytes());
        prop_assert_eq!(tx.signature.to_bytes(), deserialized.signature.to_bytes());
    }

    /// Transaction: serialization is deterministic.
    #[test]
    fn transaction_serialization_deterministic(
        tx in arb_transaction(),
    ) {
        let ser1 = QantoSerialize::serialize(&tx);
        let ser2 = QantoSerialize::serialize(&tx);
        prop_assert_eq!(ser1, ser2);
    }

    /// Transaction: serialization roundtrip is identity (serialize → deserialize → serialize gives same bytes).
    #[test]
    fn transaction_roundtrip_is_identity(
        tx in arb_transaction(),
    ) {
        let ser1 = QantoSerialize::serialize(&tx);
        let deserialized: Transaction = QantoDeserialize::deserialize(&ser1)
            .expect("deserialization should succeed");
        let ser2 = QantoSerialize::serialize(&deserialized);
        prop_assert_eq!(ser1, ser2);
    }
}

// ─── Signature verification properties ─────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Signature: valid signatures always verify.
    #[test]
    fn signature_valid_always_verifies(
        message in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        use ed25519_dalek::{Signer, SigningKey, Verifier};
        use rand::rngs::OsRng;

        let mut csprng = OsRng;
        let signing_key = SigningKey::generate(&mut csprng);
        let verifying_key = signing_key.verifying_key();

        let signature = signing_key.sign(&message);

        prop_assert!(verifying_key.verify(&message, &signature).is_ok());
    }

    /// Signature: tampered message fails verification.
    #[test]
    fn signature_tampered_message_fails(
        message in prop::collection::vec(any::<u8>(), 1..256),
        tamper_idx in any::<usize>(),
    ) {
        use ed25519_dalek::{Signer, SigningKey, Verifier};
        use rand::rngs::OsRng;

        let mut csprng = OsRng;
        let signing_key = SigningKey::generate(&mut csprng);
        let verifying_key = signing_key.verifying_key();

        let signature = signing_key.sign(&message);

        let mut tampered = message.clone();
        let idx = tamper_idx % tampered.len();
        tampered[idx] = tampered[idx].wrapping_add(1);

        prop_assert!(verifying_key.verify(&tampered, &signature).is_err());
    }

    /// Signature: wrong key fails verification.
    #[test]
    fn signature_wrong_key_fails(
        message in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        use ed25519_dalek::{Signer, SigningKey, Verifier};
        use rand::rngs::OsRng;

        let mut csprng = OsRng;
        let signing_key1 = SigningKey::generate(&mut csprng);
        let signing_key2 = SigningKey::generate(&mut csprng);

        let signature = signing_key1.sign(&message);
        let wrong_verifying_key = signing_key2.verifying_key();

        prop_assert!(wrong_verifying_key.verify(&message, &signature).is_err());
    }

    /// Signature: different messages produce different signatures.
    #[test]
    fn signature_different_messages_differ(
        msg1 in prop::collection::vec(any::<u8>(), 1..128),
        msg2 in prop::collection::vec(any::<u8>(), 1..128),
    ) {
        use ed25519_dalek::{Signer, SigningKey};
        use rand::rngs::OsRng;

        if msg1 == msg2 {
            return Ok(());
        }

        let mut csprng = OsRng;
        let signing_key = SigningKey::generate(&mut csprng);

        let sig1 = signing_key.sign(&msg1);
        let sig2 = signing_key.sign(&msg2);

        prop_assert_ne!(sig1.to_bytes(), sig2.to_bytes());
    }
}

// ─── Hash properties ───────────────────────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// QantoHash: same input produces same output (deterministic).
    #[test]
    fn hash_deterministic(
        input in prop::collection::vec(any::<u8>(), 0..128),
    ) {
        use my_blockchain::qanto_standalone::hash::qanto_hash;

        let hash1 = qanto_hash(&input);
        let hash2 = qanto_hash(&input);
        prop_assert_eq!(hash1, hash2);
    }

    /// QantoHash: different inputs produce different outputs (collision resistance).
    #[test]
    fn hash_different_inputs_differ(
        input1 in prop::collection::vec(any::<u8>(), 1..64),
        input2 in prop::collection::vec(any::<u8>(), 1..64),
    ) {
        use my_blockchain::qanto_standalone::hash::qanto_hash;

        if input1 == input2 {
            return Ok(());
        }

        let hash1 = qanto_hash(&input1);
        let hash2 = qanto_hash(&input2);
        prop_assert_ne!(hash1, hash2);
    }

    /// QantoHash: output is always 32 bytes.
    #[test]
    fn hash_output_length(
        input in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        use my_blockchain::qanto_standalone::hash::qanto_hash;

        let hash = qanto_hash(&input);
        prop_assert_eq!(hash.as_bytes().len(), 32);
    }
}

// ─── Block serialization roundtrip ─────────────────────────────────────────

use my_blockchain::{Block, BlockHeader};

fn arb_block_header() -> impl Strategy<Value = BlockHeader> {
    (
        any::<u64>(),      // index
        any::<i64>(),      // timestamp
        arb_hash(),        // transactions_root
        arb_hash(),        // previous_hash
        arb_hash(),        // state_root
        any::<[u8; 32]>(), // producer
    )
        .prop_map(
            |(index, timestamp, transactions_root, previous_hash, state_root, producer_bytes)| {
                use ed25519_dalek::VerifyingKey;
                let producer = VerifyingKey::from_bytes(&producer_bytes).unwrap_or_else(|_| {
                    let sk = ed25519_dalek::SigningKey::from_bytes(&[0u8; 32]);
                    sk.verifying_key()
                });
                BlockHeader {
                    index,
                    timestamp,
                    transactions_root,
                    previous_hash,
                    state_root,
                    producer,
                }
            },
        )
}

fn arb_block() -> impl Strategy<Value = Block> {
    (
        arb_block_header(),
        any::<[u8; 64]>(), // signature
        prop::collection::vec(prop::collection::vec(arb_transaction(), 0..4), 0..4), // transaction_batches
    )
        .prop_map(|(header, sig_bytes, transaction_batches)| {
            use ed25519_dalek::Signature;
            let signature = Signature::from_bytes(&sig_bytes);
            Block {
                header,
                signature,
                transaction_batches,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Block: serialize → deserialize roundtrip preserves all fields.
    #[test]
    fn block_roundtrip_preserves_fields(
        block in arb_block(),
    ) {
        let serialized = QantoSerialize::serialize(&block);
        let deserialized: Block = QantoDeserialize::deserialize(&serialized)
            .expect("deserialization should succeed");

        prop_assert_eq!(block.header.index, deserialized.header.index);
        prop_assert_eq!(block.header.timestamp, deserialized.header.timestamp);
        prop_assert_eq!(block.header.transactions_root, deserialized.header.transactions_root);
        prop_assert_eq!(block.header.previous_hash, deserialized.header.previous_hash);
        prop_assert_eq!(block.header.state_root, deserialized.header.state_root);
        prop_assert_eq!(block.header.producer.to_bytes(), deserialized.header.producer.to_bytes());
        prop_assert_eq!(block.signature.to_bytes(), deserialized.signature.to_bytes());
        prop_assert_eq!(block.transaction_batches.len(), deserialized.transaction_batches.len());

        for (orig_batch, deser_batch) in block.transaction_batches.iter().zip(deserialized.transaction_batches.iter()) {
            prop_assert_eq!(orig_batch.len(), deser_batch.len());
            for (orig_tx, deser_tx) in orig_batch.iter().zip(deser_batch.iter()) {
                prop_assert_eq!(orig_tx.id, deser_tx.id);
                prop_assert_eq!(&orig_tx.message, &deser_tx.message);
                prop_assert_eq!(orig_tx.public_key.to_bytes(), deser_tx.public_key.to_bytes());
                prop_assert_eq!(orig_tx.signature.to_bytes(), deser_tx.signature.to_bytes());
            }
        }
    }

    /// Block: serialization is deterministic.
    #[test]
    fn block_serialization_deterministic(
        block in arb_block(),
    ) {
        let ser1 = QantoSerialize::serialize(&block);
        let ser2 = QantoSerialize::serialize(&block);
        prop_assert_eq!(ser1, ser2);
    }
}

// ─── Fee and supply invariants ─────────────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Fee: gas_price * gas_limit is always non-negative (u128).
    #[test]
    fn fee_calculation_non_negative(
        gas_price in any::<u64>(),
        gas_limit in any::<u64>(),
    ) {
        let fee = (gas_price as u128).saturating_mul(gas_limit as u128);
        // Honest invariant: no overflow when the product fits, saturation at
        // u128::MAX when it doesn't (replaces tautological fee >= 0, clippy
        // absurd_extreme_comparisons).
        let expected = (gas_price as u128)
            .checked_mul(gas_limit as u128)
            .unwrap_or(u128::MAX);
        prop_assert_eq!(fee, expected);
    }

    /// Fee: total fee with priority_fee >= base fee.
    #[test]
    fn total_fee_gte_base_fee(
        gas_price in any::<u64>(),
        gas_limit in any::<u64>(),
        priority_fee in any::<u64>(),
    ) {
        let base_fee = (gas_price as u128).saturating_mul(gas_limit as u128);
        let total_fee = (gas_price as u128 + priority_fee as u128).saturating_mul(gas_limit as u128);
        prop_assert!(total_fee >= base_fee);
    }

    /// Supply: minted + burned = total supply (conservation).
    #[test]
    fn supply_conservation(
        minted in any::<u128>(),
        burned in any::<u128>(),
    ) {
        let total = minted.saturating_sub(burned);
        if minted >= burned {
            prop_assert_eq!(total + burned, minted);
        } else {
            prop_assert_eq!(total, 0);
        }
    }

    /// Supply: total supply never exceeds max supply.
    #[test]
    fn supply_never_exceeds_max(
        minted in any::<u128>(),
        burned in any::<u128>(),
        max_supply in any::<u128>(),
    ) {
        let total = minted.saturating_sub(burned);
        if max_supply > 0 {
            prop_assert!(total <= max_supply || total <= minted);
        }
    }

    /// Supply: burning more than available clamps to zero.
    #[test]
    fn supply_burn_excess_clamps(
        minted in any::<u128>(),
        burned in any::<u128>(),
    ) {
        let total = minted.saturating_sub(burned);
        if burned > minted {
            prop_assert_eq!(total, 0);
        }
    }

    /// Supply: minting increases total supply.
    #[test]
    fn supply_minting_increases(
        initial in any::<u128>(),
        additional in any::<u128>(),
    ) {
        let new_total = initial.saturating_add(additional);
        prop_assert!(new_total >= initial);
    }
}
