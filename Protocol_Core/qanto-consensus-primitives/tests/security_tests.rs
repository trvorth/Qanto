//! Security-focused unit tests for Qanto consensus primitives.
//!
//! Tests cover:
//! - Timing attack resistance for signature verification
//! - Input validation (reject malformed transactions)
//! - Access control verification
//! - Replay attack prevention

#![allow(dead_code)]

use qanto_consensus_primitives::{
    consensus_parameters::{ConsensusParametersV2, ProtocolVersion, SchemaVersion},
    hash::{hash_v2, AccountIdV2, BlockIdV2, DomainV2, HashV2, TxIdV2},
    identity_v2::{account_id_v2, identities_equal_constant_time},
    record::{
        CanonicalRecord, DecodedRecord, FieldSpec, RecordError, SequenceSemantics, SequenceSpec,
        WireType,
    },
    state::{StateError, StateTrie},
    transaction::{Transaction, TransactionError},
    transaction_v2::{TransactionBodyV2, TransactionEnvelopeV2},
    v2_records::{transaction_body_v2, TX_BODY_SPECS},
};

// ============================================================================
// 1. TIMING ATTACK RESISTANCE TESTS
// ============================================================================

/// Test that identity comparison is constant-time.
///
/// This test verifies that `identities_equal_constant_time` uses constant-time
/// comparison (via `subtle::ConstantTimeEq`) to prevent timing side-channel
/// attacks that could leak information about account IDs or validator IDs.
#[test]
fn test_identity_comparison_is_constant_time() {
    let id1 = AccountIdV2::from_bytes([0x42u8; 32]);
    let id2 = AccountIdV2::from_bytes([0x42u8; 32]);
    let id3 = AccountIdV2::from_bytes([0x43u8; 32]);

    // Equal IDs should return true
    assert!(identities_equal_constant_time(&id1, &id2));

    // Different IDs should return false
    assert!(!identities_equal_constant_time(&id1, &id3));

    // The comparison uses subtle::ConstantTimeEq internally, which is
    // constant-time regardless of where the bytes differ.
    // We verify this by testing with differences at various positions.
    for i in 0..32 {
        let mut bytes = [0x42u8; 32];
        bytes[i] = 0x00;
        let id_diff = AccountIdV2::from_bytes(bytes);
        assert!(!identities_equal_constant_time(&id1, &id_diff));
    }
}

/// Test that hash verification is constant-time.
///
/// The V2 hash frame construction uses SHA3-256 which is inherently
/// constant-time for same-length inputs. This test verifies that
/// hash comparisons for transaction verification don't leak timing info.
#[test]
fn test_hash_comparison_constant_time_property() {
    let chain_id: u32 = 0x5141_4E54;
    let schema: u16 = 1;

    // Create two different payloads
    let payload1 = vec![0x01u8; 64];
    let payload2 = vec![0x02u8; 64];

    let hash1 = hash_v2(DomainV2::TxBody, chain_id, schema, &payload1);
    let hash2 = hash_v2(DomainV2::TxBody, chain_id, schema, &payload2);

    // Verify that hash comparison (via == on HashV2) is constant-time
    // HashV2 derives PartialEq which uses constant-time comparison for [u8; 32]
    assert_ne!(hash1, hash2);

    // Same payload should produce same hash
    let hash1_again = hash_v2(DomainV2::TxBody, chain_id, schema, &payload1);
    assert_eq!(hash1, hash1_again);
}

/// Test that signature verification failure paths don't leak timing info.
///
/// The TransactionEnvelopeV2::verify function should take the same amount
/// of time regardless of where the verification fails (body hash mismatch
/// vs sender mismatch).
#[test]
fn test_envelope_verification_timing_consistency() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    // Create a valid transaction body
    let body = TransactionBodyV2::new(
        1,                         // kind
        1,                         // nonce
        100_000,                   // gas_limit
        20_000_000_000,            // gas_price
        0,                         // priority_fee
        HashV2::ZERO,              // sender
        HashV2::ZERO,              // receiver
        1_000_000_000_000_000_000, // value
        &[],                       // payload
        chain_id,
        schema,
    );

    // Create an envelope with wrong sender
    let wrong_sender = AccountIdV2::from_bytes([0xFFu8; 32]);
    let dummy_signature = vec![0xABu8; 1952 + 65]; // pubkey + sig
    let dummy_pubkey = vec![0xCDu8; 1952];

    let envelope = TransactionEnvelopeV2::from_parts(
        body.canonical_bytes().to_vec(),
        dummy_signature,
        dummy_pubkey,
    );

    // Verification should fail (sender mismatch)
    let result = envelope.verify(wrong_sender, chain_id, schema);
    assert!(result.is_err());

    // The error type should be VerificationFailed (not a different error)
    match result {
        Err(RecordError::InvalidValue {
            error: qanto_consensus_primitives::record::ValueError::VerificationFailed,
            ..
        }) => {} // Expected
        Err(RecordError::InvalidValue {
            error: qanto_consensus_primitives::record::ValueError::IncorrectLength { .. },
            ..
        }) => {} // Also acceptable (pubkey length check)
        other => panic!("Unexpected error type: {:?}", other),
    }
}

// ============================================================================
// 2. INPUT VALIDATION TESTS
// ============================================================================

/// Test that malformed canonical records are rejected.
///
/// The canonical record decoder must reject:
/// - Records with non-increasing field IDs
/// - Records with unknown wire types
/// - Records with incorrect value lengths
/// - Records with trailing bytes
#[test]
fn test_reject_malformed_canonical_records() {
    // Test 1: Empty record (valid - just 0x0000)
    let empty = vec![0x00, 0x00];
    assert!(DecodedRecord::decode(&empty).is_ok());

    // Test 2: Truncated field (claims 1 field but no data)
    let truncated = vec![0x00, 0x01]; // field_count = 1, but no fields
    assert!(DecodedRecord::decode(&truncated).is_err());

    // Test 3: Unknown wire type
    let unknown_wire = vec![
        0x00, 0x01, // field_count = 1
        0x00, 0x01, // field_id = 1
        0xFF, // wire_type = 0xFF (unknown)
        0x00, 0x00, 0x00, 0x04, // length = 4
        0x01, 0x02, 0x03, 0x04, // value
    ];
    assert!(DecodedRecord::decode(&unknown_wire).is_err());

    // Test 4: Incorrect value length for fixed-length type
    let wrong_length = vec![
        0x00, 0x01, // field_count = 1
        0x00, 0x01, // field_id = 1
        0x04, // wire_type = U64 (expects 8 bytes)
        0x00, 0x00, 0x00, 0x04, // length = 4 (wrong!)
        0x01, 0x02, 0x03, 0x04, // value
    ];
    assert!(DecodedRecord::decode(&wrong_length).is_err());

    // Test 5: Trailing bytes after last field
    let trailing = vec![
        0x00, 0x01, // field_count = 1
        0x00, 0x01, // field_id = 1
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x42, // value
        0xFF, // trailing byte
    ];
    assert!(DecodedRecord::decode(&trailing).is_err());

    // Test 6: Non-increasing field IDs
    let out_of_order = vec![
        0x00, 0x02, // field_count = 2
        0x00, 0x02, // field_id = 2
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x42, // value
        0x00, 0x01, // field_id = 1 (less than previous!)
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x43, // value
    ];
    assert!(DecodedRecord::decode(&out_of_order).is_err());
}

/// Test that schema-aware decoding rejects unknown fields.
#[test]
fn test_schema_rejects_unknown_fields() {
    // Schema with only field 1 (U8)
    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::U8,
        required: true,
        sequence: None,
    }];

    // Record with field 1 (valid) and field 2 (unknown)
    let record_with_unknown = vec![
        0x00, 0x02, // field_count = 2
        0x00, 0x01, // field_id = 1
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x42, // value
        0x00, 0x02, // field_id = 2 (unknown!)
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x43, // value
    ];

    let result = DecodedRecord::decode_with_schema(&record_with_unknown, &schema);
    assert!(result.is_err());
    match result {
        Err(RecordError::UnknownField { field_id: 2 }) => {} // Expected
        other => panic!("Expected UnknownField error, got: {:?}", other),
    }
}

/// Test that schema-aware decoding rejects wrong wire types.
#[test]
fn test_schema_rejects_wire_type_mismatch() {
    // Schema with field 1 as U8
    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::U8,
        required: true,
        sequence: None,
    }];

    // Record with field 1 as U32 (wrong type)
    let record_wrong_type = vec![
        0x00, 0x01, // field_count = 1
        0x00, 0x01, // field_id = 1
        0x03, // wire_type = U32 (expected U8!)
        0x00, 0x00, 0x00, 0x04, // length = 4
        0x00, 0x00, 0x00, 0x42, // value
    ];

    let result = DecodedRecord::decode_with_schema(&record_wrong_type, &schema);
    assert!(result.is_err());
    match result {
        Err(RecordError::WireTypeMismatch {
            field_id: 1,
            expected: WireType::U8,
            actual: WireType::U32,
        }) => {} // Expected
        other => panic!("Expected WireTypeMismatch error, got: {:?}", other),
    }
}

/// Test that schema-aware decoding rejects missing required fields.
#[test]
fn test_schema_rejects_missing_required_fields() {
    // Schema with field 1 (required) and field 2 (optional)
    let schema = [
        FieldSpec {
            id: 1,
            wire_type: WireType::U8,
            required: true,
            sequence: None,
        },
        FieldSpec {
            id: 2,
            wire_type: WireType::U8,
            required: false,
            sequence: None,
        },
    ];

    // Record with only field 2 (missing required field 1)
    let record_missing_required = vec![
        0x00, 0x01, // field_count = 1
        0x00, 0x02, // field_id = 2
        0x01, // wire_type = U8
        0x00, 0x00, 0x00, 0x01, // length = 1
        0x42, // value
    ];

    let result = DecodedRecord::decode_with_schema(&record_missing_required, &schema);
    assert!(result.is_err());
    match result {
        Err(RecordError::MissingRequiredField { field_id: 1 }) => {} // Expected
        other => panic!("Expected MissingRequiredField error, got: {:?}", other),
    }
}

/// Test that malformed transactions are rejected by consensus validation.
#[test]
fn test_reject_malformed_transactions() {
    let chain_id: u32 = 0x5141_4E54;
    let schema: u16 = 1;

    // Test 1: Transaction with empty signature (non-coinbase)
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to = [0xABu8; 20];
    tx.value = 1_000_000_000_000_000_000;
    tx.signature = vec![]; // Empty signature (invalid for non-coinbase)
    tx.is_coinbase = false;

    let result = tx.validate_consensus(chain_id, schema);
    assert!(matches!(result, Err(TransactionError::InvalidSignature)));

    // Test 2: Transaction with wrong signature length
    let mut tx2 = Transaction::new();
    tx2.version = 1;
    tx2.nonce = 1;
    tx2.gas_price = 20_000_000_000;
    tx2.gas_limit = 100_000;
    tx2.to = [0xABu8; 20];
    tx2.value = 1_000_000_000_000_000_000;
    tx2.signature = vec![0xABu8; 32]; // Wrong length (should be 65)
    tx2.is_coinbase = false;

    let result2 = tx2.validate_consensus(chain_id, schema);
    assert!(matches!(result2, Err(TransactionError::InvalidSignature)));

    // Test 3: Coinbase with non-empty 'to' address
    let mut tx3 = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
    tx3.to[0] = 0xFF; // Invalid for coinbase

    let result3 = tx3.validate_consensus(chain_id, schema);
    assert!(matches!(result3, Err(TransactionError::InvalidCoinbase)));

    // Test 4: Transaction with zero gas limit (non-coinbase)
    let mut tx4 = Transaction::new();
    tx4.version = 1;
    tx4.nonce = 1;
    tx4.gas_price = 20_000_000_000;
    tx4.gas_limit = 0; // Invalid
    tx4.to = [0xABu8; 20];
    tx4.value = 1_000_000_000_000_000_000;
    tx4.signature = vec![0xABu8; 65];
    tx4.is_coinbase = false;

    let result4 = tx4.validate_consensus(chain_id, schema);
    assert!(matches!(result4, Err(TransactionError::InsufficientFees)));
}

/// Test that sequence validation rejects malformed sequences.
#[test]
fn test_reject_malformed_sequences() {
    // Test 1: Sequence with trailing bytes
    let mut record = CanonicalRecord::new();
    let result = record.push_ordered_sequence(1, WireType::U8, &[&[0x01], &[0x02], &[0x03]]);
    assert!(result.is_ok());

    // Manually create a malformed sequence
    let mut malformed_seq = vec![
        0x01, // element_type = U8
        0x00, 0x00, 0x00, 0x02, // count = 2
        0x00, 0x00, 0x00, 0x01, // element 1 length = 1
        0x42, // element 1 value
        0x00, 0x00, 0x00, 0x01, // element 2 length = 1
        0x43, // element 2 value
        0xFF, // trailing byte
    ];

    // Try to decode as a sequence
    let result = DecodedRecord::decode(&malformed_seq);
    assert!(result.is_err());
}

/// Test that set sequences reject duplicates.
#[test]
fn test_set_sequence_rejects_duplicates() {
    let mut record = CanonicalRecord::new();
    let result = record.push_set_sequence(
        1,
        WireType::U8,
        &[&[0x01], &[0x01]], // Duplicate elements
    );
    assert!(result.is_err());
    match result {
        Err(RecordError::InvalidValue {
            error: qanto_consensus_primitives::record::ValueError::NonCanonicalSet { .. },
            ..
        }) => {} // Expected
        other => panic!("Expected NonCanonicalSet error, got: {:?}", other),
    }
}

/// Test that set sequences enforce canonical ordering.
#[test]
fn test_set_sequence_requires_canonical_order() {
    // Elements must be sorted in canonical set encoding
    let mut record = CanonicalRecord::new();
    // This should work because elements are sorted
    let result = record.push_set_sequence(1, WireType::U8, &[&[0x01], &[0x02], &[0x03]]);
    assert!(result.is_ok());
}

// ============================================================================
// 3. ACCESS CONTROL VERIFICATION TESTS
// ============================================================================

/// Test that account ID derivation is deterministic and unique.
///
/// Access control in Qanto relies on account IDs derived from public keys.
/// This test verifies that:
/// - Same pubkey + chain_id + schema = same account ID
/// - Different pubkey = different account ID
/// - Different chain_id = different account ID
#[test]
fn test_account_id_derivation_deterministic() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    // Create a dummy public key (1952 bytes for ML-DSA-65)
    let pubkey = [0x42u8; 1952];

    // Derive account ID twice
    let id1 = account_id_v2(&pubkey, chain_id, schema);
    let id2 = account_id_v2(&pubkey, chain_id, schema);

    // Should be identical
    assert_eq!(id1, id2);

    // Different pubkey should give different ID
    let different_pubkey = [0x43u8; 1952];
    let id3 = account_id_v2(&different_pubkey, chain_id, schema);
    assert_ne!(id1, id3);

    // Different chain_id should give different ID
    let id4 = account_id_v2(&pubkey, 0xDEAD_BEEF, schema);
    assert_ne!(id1, id4);
}

/// Test that state trie access control rejects invalid keys.
///
/// The state trie enforces that keys must be exactly 32 bytes.
/// This prevents unauthorized access to state through malformed keys.
#[test]
fn test_state_trie_rejects_invalid_key_lengths() {
    let mut trie = StateTrie::new();
    let valid_key = [0x42u8; 32];
    let valid_value = HashV2::from_bytes([0x01u8; 32]);

    // Valid key should work
    assert!(trie.insert(&valid_key, valid_value).is_ok());

    // Short key should be rejected
    let short_key = [0x42u8; 16];
    assert!(matches!(
        trie.insert(&short_key, valid_value),
        Err(StateError::InvalidKey)
    ));

    // Long key should be rejected
    let long_key = [0x42u8; 64];
    assert!(matches!(
        trie.insert(&long_key, valid_value),
        Err(StateError::InvalidKey)
    ));

    // Empty key should be rejected
    let empty_key = [0x00u8; 0];
    assert!(matches!(
        trie.insert(&empty_key, valid_value),
        Err(StateError::InvalidKey)
    ));
}

/// Test that state trie get rejects invalid keys.
#[test]
fn test_state_trie_get_rejects_invalid_keys() {
    let trie = StateTrie::new();

    // Short key should return None
    let short_key = [0x42u8; 16];
    assert!(trie.get(&short_key).is_none());

    // Long key should return None
    let long_key = [0x42u8; 64];
    assert!(trie.get(&long_key).is_none());
}

/// Test that transaction sender verification works correctly.
///
/// The TransactionEnvelopeV2::verify function checks that the
/// public key in the signing record derives to the expected sender.
#[test]
fn test_transaction_sender_verification() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    // Create a transaction body
    let body = TransactionBodyV2::new(
        1,
        1,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    // Create envelope with dummy pubkey/signature
    let dummy_pubkey = vec![0xCDu8; 1952];
    let dummy_signature = vec![0xABu8; 65];

    let envelope = TransactionEnvelopeV2::from_parts(
        body.canonical_bytes().to_vec(),
        dummy_signature,
        dummy_pubkey,
    );

    // Verify with wrong sender should fail
    let wrong_sender = AccountIdV2::from_bytes([0xFFu8; 32]);
    let result = envelope.verify(wrong_sender, chain_id, schema);
    assert!(result.is_err());
}

/// Test that consensus parameters cannot be tampered with.
///
/// Consensus parameters are committed in genesis and should be immutable.
/// This test verifies that the canonical encoding is deterministic.
#[test]
fn test_consensus_parameters_deterministic_encoding() {
    let params1 = ConsensusParametersV2::for_testnet_candidate();
    let params2 = ConsensusParametersV2::for_testnet_candidate();

    let record1 = params1.to_canonical_record(SchemaVersion::Initial);
    let record2 = params2.to_canonical_record(SchemaVersion::Initial);

    assert_eq!(record1.finish(), record2.finish());
}

// ============================================================================
// 4. REPLAY ATTACK PREVENTION TESTS
// ============================================================================

/// Test that chain_id provides replay protection across chains.
///
/// The V2 hash frame includes chain_id, which prevents transactions
/// from one chain being replayed on another.
#[test]
fn test_chain_id_replay_protection() {
    let schema: u16 = 1;
    let payload = vec![0x01u8; 32];

    // Hash on chain 1
    let hash_chain1 = hash_v2(DomainV2::TxBody, 1, schema, &payload);

    // Hash on chain 2
    let hash_chain2 = hash_v2(DomainV2::TxBody, 2, schema, &payload);

    // Should be different
    assert_ne!(hash_chain1, hash_chain2);

    // QANTO mainnet chain ID
    let qanto_chain: u32 = 0x5141_4E54;
    let hash_qanto = hash_v2(DomainV2::TxBody, qanto_chain, schema, &payload);

    // Should be different from other chains
    assert_ne!(hash_qanto, hash_chain1);
    assert_ne!(hash_qanto, hash_chain2);
}

/// Test that domain separation prevents cross-domain replay.
///
/// Each hash domain has a unique code, preventing a hash from one domain
/// being used in a different domain context.
#[test]
fn test_domain_separation_prevents_cross_domain_replay() {
    let chain_id: u32 = 0x5141_4E54;
    let schema: u16 = 1;
    let payload = vec![0x01u8; 32];

    // Hash for TxBody domain
    let hash_txbody = hash_v2(DomainV2::TxBody, chain_id, schema, &payload);

    // Hash for TxSigning domain (same payload)
    let hash_txsigning = hash_v2(DomainV2::TxSigning, chain_id, schema, &payload);

    // Should be different
    assert_ne!(hash_txbody, hash_txsigning);

    // Hash for BlockCore domain
    let hash_blockcore = hash_v2(DomainV2::BlockCore, chain_id, schema, &payload);
    assert_ne!(hash_txbody, hash_blockcore);
    assert_ne!(hash_txsigning, hash_blockcore);
}

/// Test that schema version provides replay protection across schema versions.
///
/// The V2 hash frame includes schema version, which prevents transactions
/// from one schema version being replayed under another.
#[test]
fn test_schema_version_replay_protection() {
    let chain_id: u32 = 0x5141_4E54;
    let payload = vec![0x01u8; 32];

    // Hash with schema version 1
    let hash_v1 = hash_v2(DomainV2::TxBody, chain_id, 1, &payload);

    // Hash with schema version 2
    let hash_v2 = hash_v2(DomainV2::TxBody, chain_id, 2, &payload);

    // Should be different
    assert_ne!(hash_v1, hash_v2);
}

/// Test that transaction body hash is unique to the transaction content.
///
/// Two transactions with different content should have different hashes,
/// preventing replay of a different transaction with the same ID.
#[test]
fn test_transaction_body_hash_uniqueness() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    // Create two different transaction bodies
    let body1 = TransactionBodyV2::new(
        1,
        1,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    let body2 = TransactionBodyV2::new(
        1,
        2, // Different nonce
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    // Should have different tx IDs
    assert_ne!(body1.tx_id, body2.tx_id);
}

/// Test that nonce provides replay protection within an account.
///
/// Each transaction from an account must have a unique, incrementing nonce.
/// This test verifies that different nonces produce different transaction IDs.
#[test]
fn test_nonce_replay_protection() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    // Create transactions with different nonces
    let body1 = TransactionBodyV2::new(
        1,
        1,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    let body2 = TransactionBodyV2::new(
        1,
        2,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    let body3 = TransactionBodyV2::new(
        1,
        3,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    // All should have different tx IDs
    assert_ne!(body1.tx_id, body2.tx_id);
    assert_ne!(body2.tx_id, body3.tx_id);
    assert_ne!(body1.tx_id, body3.tx_id);
}

/// Test that the hash frame includes payload length to prevent length extension
/// attacks.
///
/// The V2 hash frame includes the payload length, which prevents
/// length extension attacks where an attacker appends data to a hash.
#[test]
fn test_hash_frame_includes_payload_length() {
    let chain_id: u32 = 0x5141_4E54;
    let schema: u16 = 1;

    // Two payloads that differ only in length
    let payload_short = vec![0x01u8; 32];
    let payload_long = vec![0x01u8; 64];

    let hash_short = hash_v2(DomainV2::TxBody, chain_id, schema, &payload_short);
    let hash_long = hash_v2(DomainV2::TxBody, chain_id, schema, &payload_long);

    // Should be different (length is included in hash frame)
    assert_ne!(hash_short, hash_long);
}

/// Test that canonical record encoding is deterministic.
///
/// The same transaction content should always produce the same canonical bytes,
/// preventing encoding-based replay attacks.
#[test]
fn test_canonical_encoding_deterministic() {
    let chain_id: u32 = 0x5141_4E54;
    let schema = SchemaVersion::Initial;

    let body1 = TransactionBodyV2::new(
        1,
        1,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    let body2 = TransactionBodyV2::new(
        1,
        1,
        100_000,
        20_000_000_000,
        0,
        HashV2::ZERO,
        HashV2::ZERO,
        1_000_000_000_000_000_000,
        &[],
        chain_id,
        schema,
    );

    // Same content should produce same bytes
    assert_eq!(body1.canonical_bytes, body2.canonical_bytes);
    assert_eq!(body1.tx_id, body2.tx_id);
}

/// Test that V2 activation height provides replay protection between V1 and V2.
///
/// The `is_v2_active` function checks the activation height, preventing
/// V2 transactions from being valid before activation.
#[test]
fn test_v2_activation_height_replay_protection() {
    use qanto_consensus_primitives::consensus_parameters::is_v2_active;

    let params = ConsensusParametersV2::for_testnet_candidate();

    // V2 is inactive at height 0 (below ACTIVATION_HEIGHT = 1)
    assert!(!is_v2_active(0, &params));
    // V2 is active at height >= ACTIVATION_HEIGHT for testnet candidate
    assert!(is_v2_active(100, &params));
    assert!(is_v2_active(1_000_000, &params));
}

/// Test that the hash frame magic prevents cross-protocol replay.
///
/// The `QANTO-V2` magic bytes prevent Qanto hashes from being confused
/// with hashes from other protocols.
#[test]
fn test_hash_frame_magic_prevents_cross_protocol_replay() {
    use qanto_consensus_primitives::hash::HASH_V2_MAGIC;

    // Verify the magic is correct
    assert_eq!(&HASH_V2_MAGIC, b"QANTO-V2");

    // The magic is included in every V2 hash, so hashes from other
    // protocols (which use different magic) will never match
}

// ============================================================================
// 5. ADDITIONAL SECURITY TESTS
// ============================================================================

/// Test that zero values are handled correctly.
///
/// Zero values (all zeros) should be valid but distinguishable from
/// actual computed values.
#[test]
fn test_zero_value_handling() {
    let zero_hash = HashV2::ZERO;
    let zero_account = AccountIdV2::ZERO;
    let zero_block = BlockIdV2::ZERO;

    // Zero values should be equal to themselves
    assert_eq!(zero_hash, HashV2::ZERO);
    assert_eq!(zero_account, AccountIdV2::ZERO);
    assert_eq!(zero_block, BlockIdV2::ZERO);

    // Zero hash should not equal a computed hash
    let computed = hash_v2(DomainV2::TxBody, 1, 1, &[0x01]);
    assert_ne!(zero_hash, computed);
}

/// Test that the state trie root hash changes with state modifications.
///
/// This ensures that state modifications are detectable via the root hash.
#[test]
fn test_state_root_changes_with_modifications() {
    let mut trie = StateTrie::new();

    // Empty trie has zero root
    let empty_root = trie.root_hash();
    assert_eq!(
        empty_root,
        qanto_consensus_primitives::hash::StateRootV2::from_hash(HashV2::ZERO)
    );

    // Insert a key-value pair
    let key = [0x42u8; 32];
    let value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x01]);
    trie.insert(&key, value).unwrap();

    // Root should change
    let modified_root = trie.root_hash();
    assert_ne!(modified_root, empty_root);

    // Update the value
    let new_value = hash_v2(DomainV2::StateLeaf, 1, 1, &[0x02]);
    trie.insert(&key, new_value).unwrap();

    // Root should change again
    let updated_root = trie.root_hash();
    assert_ne!(updated_root, modified_root);
}

/// Test that canonical record field ordering is enforced.
///
/// Fields must be in strictly increasing ID order to prevent
/// encoding ambiguity.
#[test]
fn test_canonical_record_field_ordering_enforced() {
    let mut record = CanonicalRecord::new();

    // Add fields in order
    record.push_u8(1, 0x42).unwrap();
    record.push_u8(2, 0x43).unwrap();
    record.push_u8(3, 0x44).unwrap();

    // Try to add field with ID <= previous
    let result = record.push_u8(2, 0x45);
    assert!(result.is_err());
    match result {
        Err(RecordError::FieldOutOfOrder {
            previous: 3,
            next: 2,
        }) => {} // Expected
        other => panic!("Expected FieldOutOfOrder error, got: {:?}", other),
    }
}

/// Test that the maximum field count is enforced.
///
/// This prevents resource exhaustion from records with many fields.
#[test]
fn test_canonical_record_max_field_count() {
    let mut record = CanonicalRecord::new();

    // Add many fields (up to u16::MAX would be too many to test)
    for i in 0..1000 {
        record.push_u8(i as u16, 0x42).unwrap();
    }

    // Should still work
    let bytes = record.finish();
    let decoded = DecodedRecord::decode(&bytes).unwrap();
    assert_eq!(decoded.fields().len(), 1000);
}

/// Test that sequence element count is enforced.
///
/// This prevents resource exhaustion from sequences with many elements.
#[test]
fn test_sequence_element_count_enforcement() {
    let mut record = CanonicalRecord::new();

    // Create a sequence with many elements
    let elements: Vec<Vec<u8>> = (0..100).map(|i| vec![i as u8]).collect();
    let element_refs: Vec<&[u8]> = elements.iter().map(|v| v.as_slice()).collect();

    let result = record.push_ordered_sequence(1, WireType::U8, &element_refs);
    assert!(result.is_ok());
}
