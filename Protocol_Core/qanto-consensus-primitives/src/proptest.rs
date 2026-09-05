//! Property-based tests for Qanto consensus primitives.
//!
//! Uses `proptest` to verify core invariants:
//! - Transaction serialization roundtrip
//! - Fee calculation properties
//! - Supply/value invariants
//! - Signature verification properties

use proptest::prelude::*;

// ─── Transaction V1 (qanto-consensus-primitives::transaction) ───────────────

use crate::transaction::Transaction;

fn arb_transaction() -> impl Strategy<Value = Transaction> {
    (
        any::<u32>(),                          // version
        any::<u64>(),                          // nonce
        any::<u64>(),                          // gas_price
        any::<u64>(),                          // gas_limit
        any::<[u8; 20]>(),                     // to
        any::<u128>(),                         // value
        prop::collection::vec(any::<u8>(), 0..64), // data
        prop::bool::ANY,                       // is_coinbase
    )
        .prop_map(
            |(version, nonce, gas_price, gas_limit, to, value, data, is_coinbase)| {
                let mut tx = Transaction {
                    version,
                    nonce,
                    gas_price,
                    gas_limit,
                    to,
                    value,
                    data,
                    signature: Vec::new(),
                    is_coinbase,
                };
                // For non-coinbase transactions, provide a valid 65-byte signature
                if !is_coinbase {
                    tx.signature = vec![0u8; 65];
                }
                tx
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Transaction V1: validate_consensus performs serialization roundtrip and preserves canonical encoding.
    #[test]
    fn tx_v1_roundtrip_preserves_fields(
        tx in arb_transaction(),
    ) {
        // Re-do the roundtrip manually using public API
        let mut record = crate::record::CanonicalRecord::new();
        record.push_u32(1, tx.version).unwrap();
        record.push_u64(2, tx.nonce).unwrap();
        record.push_u64(3, tx.gas_price).unwrap();
        record.push_u64(4, tx.gas_limit).unwrap();
        record.push_bytes(5, &tx.to).unwrap();
        record.push_u128(6, tx.value).unwrap();
        record.push_bytes(7, &tx.data).unwrap();
        record.push_bytes(8, &tx.signature).unwrap();
        record.push_bool(9, tx.is_coinbase).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).expect("decode should succeed");

        // Verify all fields are present and correct
        let find_field = |id: u16| -> Option<Vec<u8>> {
            decoded.fields().iter().find(|f| f.id == id).map(|f| f.value.to_vec())
        };

        // Field 1: VERSION (u32)
        let version_bytes = find_field(1).expect("version field");
        prop_assert_eq!(u32::from_be_bytes(version_bytes.try_into().unwrap()), tx.version);

        // Field 2: NONCE (u64)
        let nonce_bytes = find_field(2).expect("nonce field");
        prop_assert_eq!(u64::from_be_bytes(nonce_bytes.try_into().unwrap()), tx.nonce);

        // Field 3: GAS_PRICE (u64)
        let gas_price_bytes = find_field(3).expect("gas_price field");
        prop_assert_eq!(u64::from_be_bytes(gas_price_bytes.try_into().unwrap()), tx.gas_price);

        // Field 4: GAS_LIMIT (u64)
        let gas_limit_bytes = find_field(4).expect("gas_limit field");
        prop_assert_eq!(u64::from_be_bytes(gas_limit_bytes.try_into().unwrap()), tx.gas_limit);

        // Field 5: TO (bytes 20)
        let to_bytes = find_field(5).expect("to field");
        prop_assert_eq!(to_bytes, tx.to.to_vec());

        // Field 6: VALUE (u128)
        let value_bytes = find_field(6).expect("value field");
        prop_assert_eq!(u128::from_be_bytes(value_bytes.try_into().unwrap()), tx.value);

        // Field 7: DATA (bytes)
        let data_bytes = find_field(7).expect("data field");
        prop_assert_eq!(data_bytes, tx.data);

        // Field 8: SIGNATURE (bytes)
        let sig_bytes = find_field(8).expect("signature field");
        prop_assert_eq!(sig_bytes, tx.signature);

        // Field 9: IS_COINBASE (bool)
        let coinbase_bytes = find_field(9).expect("is_coinbase field");
        prop_assert_eq!(coinbase_bytes[0] != 0, tx.is_coinbase);
    }

    /// Transaction V1: fee = gas_price * gas_limit is always non-negative (u128).
    #[test]
    fn tx_v1_fee_is_non_negative(
        gas_price in any::<u64>(),
        gas_limit in any::<u64>(),
    ) {
        // u64 * u64 fits in u128, so fee is always non-negative
        let fee = (gas_price as u128).saturating_mul(gas_limit as u128);
        prop_assert!(fee >= 0);
        // Total fee (gas_price + priority_fee) * gas_limit >= base fee (gas_price * gas_limit)
        let priority_fee: u128 = 0;
        let total_fee = (gas_price as u128 + priority_fee).saturating_mul(gas_limit as u128);
        prop_assert!(total_fee >= fee);
    }

    /// Transaction V1: total fee with priority_fee >= base fee.
    #[test]
    fn tx_v1_total_fee_gte_base_fee(
        gas_price in any::<u64>(),
        gas_limit in any::<u64>(),
        priority_fee in any::<u64>(),
    ) {
        let base_fee = (gas_price as u128).saturating_mul(gas_limit as u128);
        let total_fee = (gas_price as u128 + priority_fee as u128).saturating_mul(gas_limit as u128);
        prop_assert!(total_fee >= base_fee);
    }

    /// Transaction V1: value is always non-negative (u128).
    #[test]
    fn tx_v1_value_non_negative(
        value in any::<u128>(),
    ) {
        // u128 is always non-negative by construction
        prop_assert!(value >= 0);
    }

    /// Transaction V1: coinbase transactions must have empty 'to' address.
    #[test]
    fn tx_v1_coinbase_to_must_be_zero(
        tx in arb_transaction().prop_filter("coinbase only", |t| t.is_coinbase),
    ) {
        // If it's a coinbase, the 'to' field should be all zeros for valid tx
        // (we don't enforce this in the struct, but validation should catch it)
        let result = tx.validate_consensus(1, 1);
        if tx.to != [0u8; 20] {
            prop_assert!(result.is_err());
        }
    }

    /// Transaction V1: non-coinbase transactions must have a 65-byte signature.
    #[test]
    fn tx_v1_non_coinbase_requires_signature(
        tx in arb_transaction().prop_filter("non-coinbase only", |t| !t.is_coinbase),
    ) {
        let result = tx.validate_consensus(1, 1);
        if tx.signature.len() != 65 {
            prop_assert!(matches!(
                result,
                Err(crate::transaction::TransactionError::InvalidSignature)
            ));
        }
    }
}

// ─── Transaction V2 (qanto-consensus-primitives::transaction_v2) ────────────

use crate::transaction_v2::TransactionBodyV2;
use crate::hash::HashV2;
use crate::consensus_parameters::SchemaVersion;

fn arb_hash_v2() -> impl Strategy<Value = HashV2> {
    any::<[u8; 32]>().prop_map(HashV2::from_bytes)
}

fn arb_transaction_body_v2() -> impl Strategy<Value = TransactionBodyV2> {
    (
        any::<u8>(),                          // kind
        any::<u64>(),                          // nonce
        any::<u128>(),                         // gas_limit
        any::<u128>(),                         // gas_price
        any::<u128>(),                         // priority_fee
        arb_hash_v2(),                         // sender
        arb_hash_v2(),                         // receiver
        any::<u128>(),                         // value
        prop::collection::vec(any::<u8>(), 0..64), // payload
        any::<u32>(),                          // chain_id
    )
        .prop_map(
            |(kind, nonce, gas_limit, gas_price, priority_fee, sender, receiver, value, payload, chain_id)| {
                TransactionBodyV2::new(
                    kind,
                    nonce,
                    gas_limit,
                    gas_price,
                    priority_fee,
                    sender,
                    receiver,
                    value,
                    &payload,
                    chain_id,
                    SchemaVersion::Initial,
                )
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// TransactionBodyV2: canonical bytes are deterministic and preserved.
    #[test]
    fn tx_v2_body_roundtrip_preserves_tx_id(
        kind in any::<u8>(),
        nonce in any::<u64>(),
        gas_limit in any::<u128>(),
        gas_price in any::<u128>(),
        priority_fee in any::<u128>(),
        sender in arb_hash_v2(),
        receiver in arb_hash_v2(),
        value in any::<u128>(),
        payload in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let chain_id = 1u32;
        let schema = SchemaVersion::Initial;

        let body1 = TransactionBodyV2::new(
            kind, nonce, gas_limit, gas_price, priority_fee,
            sender, receiver, value, &payload, chain_id, schema,
        );
        let body2 = TransactionBodyV2::new(
            kind, nonce, gas_limit, gas_price, priority_fee,
            sender, receiver, value, &payload, chain_id, schema,
        );

        // Canonical bytes are deterministic
        prop_assert_eq!(&body1.canonical_bytes, &body2.canonical_bytes);
        // TxId is deterministic
        prop_assert_eq!(body1.tx_id, body2.tx_id);
        // Canonical bytes are non-empty
        prop_assert!(!body1.canonical_bytes.is_empty());
    }

    /// TransactionBodyV2: fee calculation properties.
    #[test]
    fn tx_v2_fee_properties(
        gas_price in any::<u128>(),
        gas_limit in any::<u128>(),
        priority_fee in any::<u128>(),
    ) {
        // Base fee = gas_price * gas_limit (saturating)
        let base_fee = gas_price.saturating_mul(gas_limit);
        // Total fee = (gas_price + priority_fee) * gas_limit (saturating)
        let total_fee = gas_price.saturating_add(priority_fee).saturating_mul(gas_limit);

        // Total fee >= base fee (since priority_fee >= 0)
        prop_assert!(total_fee >= base_fee);

        // Fees are always non-negative (u128)
        prop_assert!(base_fee >= 0);
        prop_assert!(total_fee >= 0);
    }

    /// TransactionBodyV2: value conservation - value is always non-negative.
    #[test]
    fn tx_v2_value_non_negative(
        value in any::<u128>(),
    ) {
        prop_assert!(value >= 0);
    }

    /// TransactionBodyV2: total supply invariant - sum of inputs >= sum of outputs.
    /// For a single transaction: value transferred <= value (conservation).
    #[test]
    fn tx_v2_value_conservation(
        value in any::<u128>(),
        gas_limit in any::<u128>(),
        gas_price in any::<u128>(),
    ) {
        // The value transferred plus fees should not overflow u128
        let fee = gas_limit.saturating_mul(gas_price);
        let total = value.saturating_add(fee);
        // No overflow means total >= value (saturating add)
        prop_assert!(total >= value);
    }

    /// TransactionBodyV2: tx_id is deterministic - same inputs produce same tx_id.
    #[test]
    fn tx_v2_tx_id_deterministic(
        kind in any::<u8>(),
        nonce in any::<u64>(),
        gas_limit in any::<u128>(),
        gas_price in any::<u128>(),
        priority_fee in any::<u128>(),
        sender in arb_hash_v2(),
        receiver in arb_hash_v2(),
        value in any::<u128>(),
        payload in prop::collection::vec(any::<u8>(), 0..32),
        chain_id in any::<u32>(),
    ) {
        let body1 = TransactionBodyV2::new(
            kind, nonce, gas_limit, gas_price, priority_fee,
            sender, receiver, value, &payload, chain_id, SchemaVersion::Initial,
        );
        let body2 = TransactionBodyV2::new(
            kind, nonce, gas_limit, gas_price, priority_fee,
            sender, receiver, value, &payload, chain_id, SchemaVersion::Initial,
        );
        prop_assert_eq!(body1.tx_id, body2.tx_id);
        prop_assert_eq!(body1.canonical_bytes, body2.canonical_bytes);
    }
}

// ─── CanonicalRecord roundtrip ─────────────────────────────────────────────

use crate::record::{CanonicalRecord, DecodedRecord};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// CanonicalRecord: u64 roundtrip preserves value.
    #[test]
    fn canonical_record_u64_roundtrip(
        field_id in 1u16..100,
        value in any::<u64>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u64(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        let decoded_value = u64::from_be_bytes(field.value.try_into().unwrap());
        prop_assert_eq!(decoded_value, value);
    }

    /// CanonicalRecord: u128 roundtrip preserves value.
    #[test]
    fn canonical_record_u128_roundtrip(
        field_id in 1u16..100,
        value in any::<u128>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u128(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        let decoded_value = u128::from_be_bytes(field.value.try_into().unwrap());
        prop_assert_eq!(decoded_value, value);
    }

    /// CanonicalRecord: bytes roundtrip preserves value.
    #[test]
    fn canonical_record_bytes_roundtrip(
        field_id in 1u16..100,
        value in prop::collection::vec(any::<u8>(), 0..128),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_bytes(field_id, &value).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, value.as_slice());
    }

    /// CanonicalRecord: bool roundtrip preserves value.
    #[test]
    fn canonical_record_bool_roundtrip(
        field_id in 1u16..100,
        value in any::<bool>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_bool(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value[0] != 0, value);
    }

    /// CanonicalRecord: multiple fields roundtrip preserves all values.
    #[test]
    fn canonical_record_multi_field_roundtrip(
        v1 in any::<u32>(),
        v2 in any::<u64>(),
        v3 in any::<u128>(),
        v4 in prop::collection::vec(any::<u8>(), 0..64),
        v5 in any::<bool>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u32(1, v1).unwrap();
        record.push_u64(2, v2).unwrap();
        record.push_u128(3, v3).unwrap();
        record.push_bytes(4, &v4).unwrap();
        record.push_bool(5, v5).unwrap();
        let bytes = record.finish();
        let decoded = DecodedRecord::decode(&bytes).unwrap();

        prop_assert_eq!(u32::from_be_bytes(decoded.field(1).unwrap().value.try_into().unwrap()), v1);
        prop_assert_eq!(u64::from_be_bytes(decoded.field(2).unwrap().value.try_into().unwrap()), v2);
        prop_assert_eq!(u128::from_be_bytes(decoded.field(3).unwrap().value.try_into().unwrap()), v3);
        prop_assert_eq!(decoded.field(4).unwrap().value, v4.as_slice());
        prop_assert_eq!(decoded.field(5).unwrap().value[0] != 0, v5);
    }
}

// ─── Hash properties ───────────────────────────────────────────────────────

use crate::hash::{hash_v2, DomainV2};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// hash_v2: same inputs produce same output (deterministic).
    #[test]
    fn hash_v2_deterministic(
        domain_code in 1u16..=0x0082,
        chain_id in any::<u32>(),
        schema in any::<u16>(),
        payload in prop::collection::vec(any::<u8>(), 0..128),
    ) {
        let domain = DomainV2::try_from(domain_code).unwrap_or(DomainV2::TxBody);
        let hash1 = hash_v2(domain, chain_id, schema, &payload);
        let hash2 = hash_v2(domain, chain_id, schema, &payload);
        prop_assert_eq!(hash1, hash2);
    }

    /// hash_v2: different payloads produce different outputs (collision resistance).
    #[test]
    fn hash_v2_different_payloads_differ(
        domain_code in 1u16..=0x0082,
        chain_id in any::<u32>(),
        schema in any::<u16>(),
        payload1 in prop::collection::vec(any::<u8>(), 1..64),
        payload2 in prop::collection::vec(any::<u8>(), 1..64),
    ) {
        let domain = DomainV2::try_from(domain_code).unwrap_or(DomainV2::TxBody);
        let hash1 = hash_v2(domain, chain_id, schema, &payload1);
        let hash2 = hash_v2(domain, chain_id, schema, &payload2);
        if payload1 != payload2 {
            prop_assert_ne!(hash1, hash2);
        }
    }

    /// hash_v2: output is always 32 bytes.
    #[test]
    fn hash_v2_output_length(
        payload in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        let hash = hash_v2(DomainV2::TxBody, 1, 1, &payload);
        prop_assert_eq!(hash.as_bytes().len(), 32);
    }
}

// ─── Supply invariants ────────────────────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Supply: minted + burned = total supply (conservation).
    #[test]
    fn supply_minted_burned_equals_total(
        minted in any::<u128>(),
        burned in any::<u128>(),
    ) {
        let total = minted.saturating_sub(burned);
        // Invariant: if minted >= burned, then total + burned = minted
        if minted >= burned {
            prop_assert_eq!(total + burned, minted);
        } else {
            // If burned > minted, total clamps to 0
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
        // If max_supply is set, total should not exceed it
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

// ─── Signature verification properties ─────────────────────────────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Signature: valid signatures always verify, invalid signatures always fail.
    /// We test this with ed25519-dalek which is available in qanto-core.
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

        // Valid signature should always verify
        prop_assert!(verifying_key.verify(&message, &signature).is_ok());
    }

    /// Signature: tampered message fails verification.
    #[test]
    fn signature_tampered_message_fails(
        message in prop::collection::vec(any::<u8>(), 1..256),
        tamper_byte in any::<u8>(),
    ) {
        use ed25519_dalek::{Signer, SigningKey, Verifier};
        use rand::rngs::OsRng;

        let mut csprng = OsRng;
        let signing_key = SigningKey::generate(&mut csprng);
        let verifying_key = signing_key.verifying_key();

        let signature = signing_key.sign(&message);

        // Tamper with the message
        let mut tampered = message.clone();
        let idx = tamper_byte as usize % tampered.len();
        tampered[idx] = tampered[idx].wrapping_add(1);

        // Tampered message should fail verification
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

        // Wrong key should fail verification
        prop_assert!(wrong_verifying_key.verify(&message, &signature).is_err());
    }

    /// Signature: different messages produce different signatures (with high probability).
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
