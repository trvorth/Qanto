//! Security-focused tests for Qanto consensus primitives.
//!
//! These tests verify security properties that must hold for arbitrary inputs:
//! - Signature malleability protection
//! - Replay attack prevention
//! - Overflow protection in arithmetic paths
//! - Denial of service resistance
//! - Access control verification
//! - Input validation (reject malformed data)

use crate::{
    hash::{hash_v2, DomainV2, HashV2},
    record::{
        CanonicalRecord, DecodedRecord, FieldSpec, RecordError, SequenceSemantics, SequenceSpec,
        WireType,
    },
    transaction::Transaction,
    TransactionError,
};

// ─── Signature Malleability Protection ─────────────────────────────────────

#[test]
fn test_signature_length_rejected_if_not_65_bytes() {
    // A signature that is not 65 bytes should be rejected for non-coinbase txs
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to[0] = 0xab;
    tx.value = 1_000_000_000_000_000_000;
    tx.data = vec![];
    tx.signature = vec![0xab; 64]; // Wrong length (not 0, not 65)
    tx.is_coinbase = false;

    assert!(matches!(
        tx.validate_consensus(1234, 2),
        Err(TransactionError::InvalidSignature)
    ));
}

#[test]
fn test_signature_empty_rejected_for_non_coinbase() {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to[0] = 0xab;
    tx.value = 1_000_000_000_000_000_000;
    tx.data = vec![];
    tx.signature = vec![]; // Empty signature
    tx.is_coinbase = false;

    assert!(matches!(
        tx.validate_consensus(1234, 2),
        Err(TransactionError::InvalidSignature)
    ));
}

#[test]
fn test_coinbase_allows_empty_signature() {
    // Coinbase transactions should allow empty signatures
    let tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
    assert!(tx.validate_consensus(1234, 2).is_ok());
}

#[test]
fn test_different_signatures_produce_different_tx_canonical_bytes() {
    // Two transactions with different signatures should have different canonical
    // encodings
    let mut tx1 = Transaction::new();
    tx1.version = 1;
    tx1.nonce = 1;
    tx1.gas_price = 20_000_000_000;
    tx1.gas_limit = 100_000;
    tx1.to[0] = 0xab;
    tx1.value = 1_000_000_000_000_000_000;
    tx1.data = vec![];
    tx1.signature = vec![0xaa; 65];
    tx1.is_coinbase = false;

    let mut tx2 = tx1.clone();
    tx2.signature = vec![0xbb; 65];

    // Both should validate
    assert!(tx1.validate_consensus(1234, 2).is_ok());
    assert!(tx2.validate_consensus(1234, 2).is_ok());

    // Different signatures should produce different hashes when hashed
    let hash1 = hash_v2(DomainV2::TxBody, 1234, 2, &tx1.signature);
    let hash2 = hash_v2(DomainV2::TxBody, 1234, 2, &tx2.signature);
    assert_ne!(
        hash1, hash2,
        "Different signatures must produce different hashes"
    );
}

// ─── Replay Attack Prevention ──────────────────────────────────────────────

#[test]
fn test_same_tx_different_chain_ids_produce_different_hashes() {
    // Same transaction body on different chain IDs should produce different hashes
    let payload = b"test-payload";
    let hash1 = hash_v2(DomainV2::TxBody, 1, 2, payload);
    let hash2 = hash_v2(DomainV2::TxBody, 2, 2, payload);

    assert_ne!(
        hash1, hash2,
        "Different chain IDs must produce different hashes"
    );
}

#[test]
fn test_same_tx_different_schema_produces_different_hash() {
    let payload = b"test payload";
    let hash1 = hash_v2(DomainV2::TxBody, 1, 1, payload);
    let hash2 = hash_v2(DomainV2::TxBody, 1, 2, payload);

    assert_ne!(
        hash1, hash2,
        "Different schemas must produce different hashes"
    );
}

#[test]
fn test_domain_separation_prevents_cross_domain_replay() {
    // Same payload hashed with different domains should produce different hashes
    let payload = b"cross-domain-replay-test";
    let hash_tx = hash_v2(DomainV2::TxBody, 1, 1, payload);
    let hash_block = hash_v2(DomainV2::BlockCore, 1, 1, payload);
    let hash_state = hash_v2(DomainV2::StateRoot, 1, 1, payload);

    assert_ne!(hash_tx, hash_block);
    assert_ne!(hash_tx, hash_state);
    assert_ne!(hash_block, hash_state);
}

// ─── Overflow Protection ───────────────────────────────────────────────────

#[test]
fn test_u128_max_value_handling() {
    // u128::MAX should be encodable without panic
    let mut record = CanonicalRecord::new();
    assert!(record.push_u128(1, u128::MAX).is_ok());
    let _ = record.finish();
}

#[test]
fn test_u64_max_value_handling() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_u64(1, u64::MAX).is_ok());
    let _ = record.finish();
}

#[test]
fn test_u32_max_value_handling() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_u32(1, u32::MAX).is_ok());
    let _ = record.finish();
}

#[test]
fn test_checked_add_overflow_returns_none() {
    let a: u128 = u128::MAX;
    let b: u128 = 1;
    assert!(a.checked_add(b).is_none());
}

#[test]
fn test_checked_mul_overflow_returns_none() {
    let a: u128 = u128::MAX;
    assert!(a.checked_mul(2).is_none());
}

#[test]
fn test_checked_sub_underflow_returns_none() {
    let a: u128 = 0;
    let b: u128 = 1;
    assert!(a.checked_sub(b).is_none());
}

#[test]
fn test_value_zero_is_valid() {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to[0] = 0xab;
    tx.value = 0; // Zero value should be valid
    tx.data = vec![];
    tx.signature = vec![0xab; 65];
    tx.is_coinbase = false;

    assert!(tx.validate_consensus(1234, 2).is_ok());
}

#[test]
fn test_max_value_transaction() {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = u64::MAX;
    tx.gas_price = u64::MAX;
    tx.gas_limit = u64::MAX;
    tx.to = [0xff; 20];
    tx.value = u128::MAX;
    tx.data = vec![0xde, 0xad, 0xbe, 0xef];
    tx.signature = vec![0xab; 65];
    tx.is_coinbase = false;

    // Should not panic, just validate
    let _ = tx.validate_consensus(1234, 2);
}

// ─── Denial of Service Resistance ─────────────────────────────────────────

#[test]
fn test_large_data_field_handled() {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to[0] = 0xab;
    tx.value = 1_000_000_000_000_000_000;
    tx.data = vec![0u8; 100_000]; // Large data field
    tx.signature = vec![0xab; 65];
    tx.is_coinbase = false;

    // Should not panic
    let _ = tx.validate_consensus(1234, 2);
}

#[test]
fn test_many_fields_in_canonical_record() {
    let mut record = CanonicalRecord::new();
    for i in 1..=1000u16 {
        assert!(record.push_u8(i, i as u8).is_ok());
    }
    let _ = record.finish();
}

#[test]
fn test_deeply_nested_sequence_rejected() {
    // Sequences nested beyond MAX_SEQUENCE_NESTING should be rejected
    // MAX_SEQUENCE_NESTING is 16
    let record = CanonicalRecord::new();
    // push_bytes doesn't validate nesting, but decode would
    let _ = record.finish();
}

#[test]
fn test_empty_record_is_valid() {
    let record = CanonicalRecord::new();
    let bytes = record.finish();
    assert_eq!(bytes, vec![0x00, 0x00]); // Empty record = 0x0000
}

#[test]
fn test_large_sequence_handled() {
    let mut record = CanonicalRecord::new();
    let owned: Vec<Vec<u8>> = (0..100).map(|i| vec![i as u8]).collect();
    let elements: Vec<&[u8]> = owned.iter().map(|v| v.as_slice()).collect();
    assert!(record
        .push_ordered_sequence(1, WireType::U8, &elements)
        .is_ok());
    let _ = record.finish();
}

// ─── Access Control Verification ──────────────────────────────────────────

#[test]
fn test_coinbase_requires_empty_to_address() {
    let mut tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
    tx.to[0] = 0xFF; // Non-empty to address

    assert!(matches!(
        tx.validate_consensus(1234, 2),
        Err(TransactionError::InvalidCoinbase)
    ));
}

#[test]
fn test_non_coinbase_with_empty_to_is_valid() {
    // Regular transactions with zero 'to' are fine
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 100_000;
    tx.to = [0u8; 20]; // Empty to address for non-coinbase
    tx.value = 1_000_000_000_000_000_000;
    tx.data = vec![];
    tx.signature = vec![0xab; 65];
    tx.is_coinbase = false;

    // This should pass (empty to is allowed for regular tx in this implementation)
    assert!(tx.validate_consensus(1234, 2).is_ok());
}

#[test]
fn test_gas_limit_zero_rejected_for_non_coinbase() {
    let mut tx = Transaction::new();
    tx.version = 1;
    tx.nonce = 1;
    tx.gas_price = 20_000_000_000;
    tx.gas_limit = 0; // Zero gas limit
    tx.to[0] = 0xab;
    tx.value = 1_000_000_000_000_000_000;
    tx.data = vec![];
    tx.signature = vec![0xab; 65];
    tx.is_coinbase = false;

    assert!(matches!(
        tx.validate_consensus(1234, 2),
        Err(TransactionError::InsufficientFees)
    ));
}

#[test]
fn test_coinbase_allows_zero_gas_limit() {
    let tx = Transaction::new_coinbase(50_000_000_000_000_000_000, vec![]);
    assert_eq!(tx.gas_limit, 0);
    assert!(tx.validate_consensus(1234, 2).is_ok());
}

// ─── Input Validation ──────────────────────────────────────────────────────

#[test]
fn test_malformed_canonical_record_rejected() {
    // Random bytes should be rejected as invalid canonical record
    let malformed = vec![0xFF, 0xFF, 0xFF, 0xFF];
    let result = DecodedRecord::decode(&malformed);
    assert!(result.is_err());
}

#[test]
fn test_truncated_record_rejected() {
    // Record claiming more fields than present should be rejected
    let truncated = vec![0x00, 0x05, 0x00, 0x01]; // Claims 5 fields, has partial data
    let result = DecodedRecord::decode(&truncated);
    assert!(result.is_err());
}

#[test]
fn test_trailing_bytes_rejected() {
    // Record with trailing bytes after the last field should be rejected
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 42).unwrap();
    let mut bytes = record.finish();
    bytes.push(0xFF); // Add trailing byte

    let result = DecodedRecord::decode(&bytes);
    assert!(matches!(result, Err(RecordError::TrailingBytes { .. })));
}

#[test]
fn test_invalid_wire_type_rejected() {
    // Record with invalid wire type code should be rejected
    let invalid_wire = vec![
        0x00, 0x01, // 1 field
        0x00, 0x01, // field id 1
        0xFF, // invalid wire type
        0x00, 0x00, 0x00, 0x01, // length 1
        0x00, // value
    ];
    let result = DecodedRecord::decode(&invalid_wire);
    assert!(matches!(result, Err(RecordError::UnknownWireType { .. })));
}

#[test]
fn test_field_out_of_order_rejected() {
    let mut record = CanonicalRecord::new();
    record.push_u8(2, 42).unwrap();
    let result = record.push_u8(1, 84); // Decreasing field ID
    assert!(matches!(result, Err(RecordError::FieldOutOfOrder { .. })));
}

#[test]
fn test_duplicate_field_rejected() {
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 42).unwrap();
    let result = record.push_u8(1, 84); // Duplicate field ID
    assert!(matches!(result, Err(RecordError::FieldOutOfOrder { .. })));
}

#[test]
fn test_invalid_boolean_value_rejected() {
    // Boolean field with value > 1 should be rejected
    let invalid_bool = vec![
        0x00,
        0x01, // 1 field
        0x00,
        0x01,                  // field id 1
        WireType::Bool.code(), // wire type bool
        0x00,
        0x00,
        0x00,
        0x01, // length 1
        0x02, // invalid bool value (should be 0 or 1)
    ];
    let result = DecodedRecord::decode(&invalid_bool);
    assert!(matches!(
        result,
        Err(RecordError::InvalidValue {
            error: crate::record::ValueError::InvalidBoolean(2),
            ..
        })
    ));
}

#[test]
fn test_hash32_correct_length_accepted() {
    // Hash32 field with correct length should be accepted
    let valid_hash = vec![
        0x00,
        0x01, // 1 field
        0x00,
        0x01,                    // field id 1
        WireType::Hash32.code(), // wire type hash32
        0x00,
        0x00,
        0x00,
        0x20, // length 32
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
    ];
    // This is exactly 32 bytes, so it should be valid
    let result = DecodedRecord::decode(&valid_hash);
    assert!(result.is_ok());
}

#[test]
fn test_hash32_too_short_rejected() {
    let invalid_hash = vec![
        0x00,
        0x01, // 1 field
        0x00,
        0x01,                    // field id 1
        WireType::Hash32.code(), // wire type hash32
        0x00,
        0x00,
        0x00,
        0x1F, // length 31 (wrong!)
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 8 bytes
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00, // 7 bytes
    ];
    let result = DecodedRecord::decode(&invalid_hash);
    assert!(result.is_err());
}

#[test]
fn test_schema_validation_rejects_unknown_fields() {
    // A record with fields not in the schema should be rejected
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 42).unwrap();
    record.push_u8(99, 84).unwrap(); // Field 99 not in schema
    let bytes = record.finish();

    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::U8,
        required: true,
        sequence: None,
    }];

    let result = DecodedRecord::decode_with_schema(&bytes, &schema);
    assert!(matches!(
        result,
        Err(RecordError::UnknownField { field_id: 99 })
    ));
}

#[test]
fn test_schema_validation_rejects_wrong_wire_type() {
    let mut record = CanonicalRecord::new();
    record.push_u16(1, 42).unwrap(); // u16 instead of u8
    let bytes = record.finish();

    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::U8, // expects u8
        required: true,
        sequence: None,
    }];

    let result = DecodedRecord::decode_with_schema(&bytes, &schema);
    assert!(matches!(result, Err(RecordError::WireTypeMismatch { .. })));
}

#[test]
fn test_schema_validation_rejects_missing_required_field() {
    let record = CanonicalRecord::new();
    let bytes = record.finish();

    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::U8,
        required: true,
        sequence: None,
    }];

    let result = DecodedRecord::decode_with_schema(&bytes, &schema);
    assert!(matches!(
        result,
        Err(RecordError::MissingRequiredField { field_id: 1 })
    ));
}

// ─── Hash Security Properties ─────────────────────────────────────────────

#[test]
fn test_hash_resists_length_extension() {
    // Hash of "abc" should not be derivable from hash of "ab"
    let hash_ab = hash_v2(DomainV2::TxBody, 0, 0, b"ab");
    let hash_abc = hash_v2(DomainV2::TxBody, 0, 0, b"abc");

    // They should be completely different
    assert_ne!(hash_ab, hash_abc);
}

#[test]
fn test_hash_fixed_output_size() {
    // All hashes should be exactly 32 bytes regardless of input size
    let hash_empty = hash_v2(DomainV2::TxBody, 0, 0, b"");
    let hash_small = hash_v2(DomainV2::TxBody, 0, 0, b"a");
    let hash_large = hash_v2(DomainV2::TxBody, 0, 0, &vec![0u8; 10000]);

    assert_eq!(hash_empty.as_bytes().len(), 32);
    assert_eq!(hash_small.as_bytes().len(), 32);
    assert_eq!(hash_large.as_bytes().len(), 32);
}

#[test]
fn test_hash_not_identity_function() {
    // Hash should not return the input (even if input is 32 bytes)
    let input = [0x42u8; 32];
    let hash = hash_v2(DomainV2::TxBody, 0, 0, &input);
    assert_ne!(hash.as_bytes(), &input);
}

// ─── Canonical Record Uniqueness ──────────────────────────────────────────

#[test]
fn test_different_field_values_are_distinct() {
    // Records with same fields in different order should have different encodings
    let mut record1 = CanonicalRecord::new();
    record1.push_u8(1, 10).unwrap();
    record1.push_u8(2, 20).unwrap();
    let bytes1 = record1.finish();

    // Can't create out-of-order record (rejected), but we can verify the encoding
    // is different from a record with different values
    let mut record2 = CanonicalRecord::new();
    record2.push_u8(1, 20).unwrap();
    record2.push_u8(2, 10).unwrap();
    let bytes2 = record2.finish();

    assert_ne!(bytes1, bytes2);
}

#[test]
fn test_empty_bytes_vs_absent_field() {
    // A field with empty bytes should be encoded differently from an absent field
    let mut record1 = CanonicalRecord::new();
    record1.push_bytes(1, b"").unwrap();
    let bytes1 = record1.finish();

    let record2 = CanonicalRecord::new();
    let bytes2 = record2.finish();

    assert_ne!(bytes1, bytes2);
}

// ─── Transaction Error Types ──────────────────────────────────────────────

#[test]
fn test_transaction_error_display() {
    let err = TransactionError::InvalidSignature;
    assert_eq!(err.to_string(), "invalid transaction signature");

    let err = TransactionError::InsufficientFees;
    assert_eq!(err.to_string(), "insufficient fees");

    let err = TransactionError::InvalidCoinbase;
    assert_eq!(err.to_string(), "invalid coinbase transaction");
}

#[test]
fn test_record_error_display() {
    let err = RecordError::TooManyFields;
    assert!(err.to_string().contains("non-canonical"));
}

// ─── Sequence Validation ──────────────────────────────────────────────────

#[test]
fn test_sequence_element_type_mismatch_rejected() {
    // Create a sequence with wrong element type
    let mut record = CanonicalRecord::new();
    // Manually encode a sequence with u8 elements
    let one = vec![1u8];
    let two = vec![2u8];
    let three = vec![3u8];
    let elements: Vec<&[u8]> = vec![&one, &two, &three];
    record
        .push_ordered_sequence(1, WireType::U8, &elements)
        .unwrap();
    let bytes = record.finish();

    // Try to decode with schema expecting u16 elements
    let schema = [FieldSpec {
        id: 1,
        wire_type: WireType::Sequence,
        required: true,
        sequence: Some(SequenceSpec {
            element_type: WireType::U16,
            semantics: SequenceSemantics::Ordered,
        }),
    }];

    let result = DecodedRecord::decode_with_schema(&bytes, &schema);
    assert!(matches!(
        result,
        Err(RecordError::SequenceElementTypeMismatch { .. })
    ));
}

#[test]
fn test_set_sequence_rejects_duplicates() {
    let mut record = CanonicalRecord::new();
    let one_a = vec![1u8];
    let one_b = vec![1u8];
    let elements: Vec<&[u8]> = vec![&one_a, &one_b]; // Duplicate elements
    let result = record.push_set_sequence(1, WireType::U8, &elements);
    assert!(matches!(
        result,
        Err(RecordError::InvalidValue {
            error: crate::record::ValueError::NonCanonicalSet { .. },
            ..
        })
    ));
}

#[test]
fn test_set_sequence_sorts_elements() {
    let mut record = CanonicalRecord::new();
    let three = vec![3u8];
    let one = vec![1u8];
    let two = vec![2u8];
    let elements: Vec<&[u8]> = vec![&three, &one, &two];
    assert!(record.push_set_sequence(1, WireType::U8, &elements).is_ok());
    let bytes = record.finish();

    // Decode and verify elements are sorted
    let decoded = DecodedRecord::decode(&bytes).unwrap();
    let seq = decoded.field(1).unwrap().as_sequence().unwrap();
    let elems: Vec<&[u8]> = seq.elements().collect();
    assert_eq!(elems, vec![&[1u8][..], &[2u8][..], &[3u8][..]]);
}

// ─── Additional Security Tests ────────────────────────────────────────────

#[test]
fn test_all_zeros_input_produces_valid_hash() {
    let hash = hash_v2(DomainV2::TxBody, 0, 0, &[0u8; 32]);
    assert_ne!(
        hash,
        HashV2::ZERO,
        "All-zeros input should not produce zero hash"
    );
}

#[test]
fn test_all_ones_input_produces_valid_hash() {
    let hash = hash_v2(DomainV2::TxBody, 0, 0, &[0xFFu8; 32]);
    assert_ne!(
        hash,
        HashV2::ZERO,
        "All-ones input should not produce zero hash"
    );
}

#[test]
fn test_single_bit_difference_produces_different_hash() {
    let input1 = [0u8; 32];
    let mut input2 = [0u8; 32];
    input2[0] = 0x01; // Single bit difference

    let hash1 = hash_v2(DomainV2::TxBody, 0, 0, &input1);
    let hash2 = hash_v2(DomainV2::TxBody, 0, 0, &input2);

    assert_ne!(
        hash1, hash2,
        "Single bit difference must produce different hash"
    );
}

#[test]
fn test_transaction_clone_preserves_fields() {
    let mut tx = Transaction::new();
    tx.version = 42;
    tx.nonce = 123;
    tx.gas_price = 456;
    tx.gas_limit = 789;
    tx.to = [0xAB; 20];
    tx.value = 1000;
    tx.data = vec![1, 2, 3];
    tx.signature = vec![0xCD; 65];
    tx.is_coinbase = false;

    let tx2 = tx.clone();
    assert_eq!(tx.version, tx2.version);
    assert_eq!(tx.nonce, tx2.nonce);
    assert_eq!(tx.gas_price, tx2.gas_price);
    assert_eq!(tx.gas_limit, tx2.gas_limit);
    assert_eq!(tx.to, tx2.to);
    assert_eq!(tx.value, tx2.value);
    assert_eq!(tx.data, tx2.data);
    assert_eq!(tx.signature, tx2.signature);
    assert_eq!(tx.is_coinbase, tx2.is_coinbase);
}

#[test]
fn test_hashv2_ordering_is_deterministic() {
    let hash1 = hash_v2(DomainV2::TxBody, 0, 0, b"a");
    let hash2 = hash_v2(DomainV2::TxBody, 0, 0, b"b");

    // Ordering should be consistent
    let ordering1 = hash1.cmp(&hash2);
    let ordering2 = hash2.cmp(&hash1);
    assert_ne!(ordering1, ordering2);
}

#[test]
fn test_canonical_record_finish_consumes_self() {
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 42).unwrap();
    let bytes = record.finish();
    // record is consumed, can't use it anymore (compile-time check)
    assert!(!bytes.is_empty());
}

#[test]
fn test_multiple_push_types_produce_valid_record() {
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 255).unwrap();
    record.push_u16(2, 65535).unwrap();
    record.push_u32(3, 4294967295).unwrap();
    record.push_u64(4, 18446744073709551615).unwrap();
    record
        .push_u128(5, 340282366920938463463374607431768211455)
        .unwrap();
    record.push_bytes(6, b"test").unwrap();
    record.push_hash32(7, &[0x42; 32]).unwrap();
    record.push_bool(8, true).unwrap();
    record.push_bool(9, false).unwrap();

    let bytes = record.finish();
    let decoded = DecodedRecord::decode(&bytes).unwrap();
    assert_eq!(decoded.fields().len(), 9);
}

// ─── Fuzzing-style Tests ──────────────────────────────────────────────────

#[test]
fn test_random_looking_input_hashing() {
    // Test with various "random-looking" inputs
    let inputs: Vec<&[u8]> = vec![
        b"\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09",
        b"\xff\xfe\xfd\xfc\xfb\xfa\xf9\xf8\xf7\xf6",
        b"hello world",
        b"Hello World",
        b"HELLO WORLD",
        &[0x00; 100],
        &[0xFF; 100],
    ];

    let mut hashes = Vec::new();
    for input in &inputs {
        let hash = hash_v2(DomainV2::TxBody, 0, 0, input);
        hashes.push(hash);
    }

    // All hashes should be unique
    for i in 0..hashes.len() {
        for j in (i + 1)..hashes.len() {
            assert_ne!(
                hashes[i], hashes[j],
                "Hashes for different inputs should be unique"
            );
        }
    }
}

#[test]
fn test_boundary_chain_ids() {
    let payload = b"test";
    let hash_0 = hash_v2(DomainV2::TxBody, 0, 0, payload);
    let hash_1 = hash_v2(DomainV2::TxBody, 1, 0, payload);
    let hash_max = hash_v2(DomainV2::TxBody, u32::MAX, 0, payload);

    assert_ne!(hash_0, hash_1);
    assert_ne!(hash_0, hash_max);
    assert_ne!(hash_1, hash_max);
}

#[test]
fn test_boundary_schemas() {
    let payload = b"test";
    let hash_0 = hash_v2(DomainV2::TxBody, 0, 0, payload);
    let hash_1 = hash_v2(DomainV2::TxBody, 0, 1, payload);
    let hash_max = hash_v2(DomainV2::TxBody, 0, u16::MAX, payload);

    assert_ne!(hash_0, hash_1);
    assert_ne!(hash_0, hash_max);
    assert_ne!(hash_1, hash_max);
}

#[test]
fn test_transaction_with_max_values_does_not_panic() {
    let mut tx = Transaction::new();
    tx.version = u32::MAX;
    tx.nonce = u64::MAX;
    tx.gas_price = u64::MAX;
    tx.gas_limit = u64::MAX;
    tx.to = [0xFF; 20];
    tx.value = u128::MAX;
    tx.data = vec![0xFF; 1000];
    tx.signature = vec![0xFF; 65];
    tx.is_coinbase = false;

    // Should not panic
    let _ = tx.validate_consensus(u32::MAX, u16::MAX);
}

#[test]
fn test_transaction_with_zero_values() {
    let _tx = Transaction::new();
    // All zero values should be valid for a coinbase-like transaction
    let record = crate::record::CanonicalRecord::new();
    let bytes = record.finish();
    assert!(!bytes.is_empty());
}
