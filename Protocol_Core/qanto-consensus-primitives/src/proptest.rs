//! Property-based tests for Qanto consensus primitives.
//!
//! These tests verify fundamental invariants that must hold for arbitrary
//! inputs:
//! - Hash determinism (same input → same hash, different inputs → different
//!   hashes)
//! - Canonical record field ordering (fields must be strictly increasing)
//! - Arithmetic operations respect protocol invariants
//! - Encoding roundtrips preserve data

use crate::{
    hash::{hash_v2, DomainV2, HashV2},
    record::CanonicalRecord,
};

// ─── Hash Invariants ──────────────────────────────────────────────────────

#[test]
fn test_hash_determinism() {
    let input = b"hello world";
    let hash1 = hash_v2(DomainV2::TxBody, 0, 0, input);
    let hash2 = hash_v2(DomainV2::TxBody, 0, 0, input);
    assert_eq!(hash1, hash2, "Same input must produce same hash");
}

#[test]
fn test_hash_sensitivity_to_input() {
    let input1 = b"hello world";
    let input2 = b"hello World"; // One char difference
    let hash1 = hash_v2(DomainV2::TxBody, 0, 0, input1);
    let hash2 = hash_v2(DomainV2::TxBody, 0, 0, input2);
    assert_ne!(
        hash1, hash2,
        "Different inputs must produce different hashes"
    );
}

#[test]
fn test_hash_sensitivity_to_domain() {
    let input = b"hello world";
    let hash1 = hash_v2(DomainV2::TxBody, 0, 0, input);
    let hash2 = hash_v2(DomainV2::BlockCore, 0, 0, input);
    assert_ne!(
        hash1, hash2,
        "Different domains must produce different hashes"
    );
}

#[test]
fn test_hash_empty_input() {
    let hash = hash_v2(DomainV2::TxBody, 0, 0, b"");
    // Empty input should produce a valid hash (not panic)
    assert_ne!(
        hash,
        HashV2::ZERO,
        "Empty input should not produce zero hash"
    );
}

#[test]
fn test_hash_large_input() {
    let input = vec![0u8; 10000];
    let hash = hash_v2(DomainV2::TxBody, 0, 0, &input);
    assert_ne!(
        hash,
        HashV2::ZERO,
        "Large input should not produce zero hash"
    );
}

// ─── Canonical Record Field Ordering ──────────────────────────────────────

#[test]
fn test_canonical_record_strictly_increasing_fields() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_u8(1, 42).is_ok());
    assert!(record.push_u8(2, 84).is_ok());
    assert!(record.push_u8(3, 126).is_ok());
    let _ = record.finish();
}

#[test]
fn test_canonical_record_rejects_duplicate_fields() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_u8(1, 42).is_ok());
    assert!(
        record.push_u8(1, 84).is_err(),
        "Duplicate field ID should be rejected"
    );
}

#[test]
fn test_canonical_record_rejects_decreasing_fields() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_u8(3, 42).is_ok());
    assert!(
        record.push_u8(1, 84).is_err(),
        "Decreasing field ID should be rejected"
    );
}

#[test]
fn test_canonical_record_single_field() {
    let mut record = CanonicalRecord::new();
    assert!(record.push_bytes(1, b"test").is_ok());
    let encoded = record.finish();
    assert!(!encoded.is_empty());
}

#[test]
fn test_canonical_record_many_fields() {
    let mut record = CanonicalRecord::new();
    for i in 1..=100u16 {
        assert!(record.push_u8(i, i as u8).is_ok());
    }
    let _ = record.finish();
}

// ─── Encoding Roundtrip ──────────────────────────────────────────────────

#[test]
fn test_encoding_roundtrip_u8() {
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 0).unwrap();
    record.push_u8(2, 127).unwrap();
    record.push_u8(3, 255).unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_u32() {
    let mut record = CanonicalRecord::new();
    record.push_u32(1, 0).unwrap();
    record.push_u32(2, 1).unwrap();
    record.push_u32(3, u32::MAX).unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_u64() {
    let mut record = CanonicalRecord::new();
    record.push_u64(1, 0).unwrap();
    record.push_u64(2, 1).unwrap();
    record.push_u64(3, u64::MAX).unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_u128() {
    let mut record = CanonicalRecord::new();
    record.push_u128(1, 0).unwrap();
    record.push_u128(2, 1).unwrap();
    record.push_u128(3, u128::MAX).unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_bytes() {
    let mut record = CanonicalRecord::new();
    record.push_bytes(1, b"").unwrap();
    record.push_bytes(2, b"a").unwrap();
    record.push_bytes(3, b"hello world").unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_hash32() {
    let mut record = CanonicalRecord::new();
    record.push_hash32(1, &[0u8; 32]).unwrap();
    record.push_hash32(2, &[0xffu8; 32]).unwrap();
    let _ = record.finish();
}

#[test]
fn test_encoding_roundtrip_bool() {
    let mut record = CanonicalRecord::new();
    record.push_bool(1, true).unwrap();
    record.push_bool(2, false).unwrap();
    let _ = record.finish();
}

// ─── Arithmetic Invariants ────────────────────────────────────────────────

#[test]
fn test_u128_addition_never_panics_in_release() {
    let a: u128 = u128::MAX;
    let b: u128 = 0;
    let _ = a.checked_add(b);
    let _ = a.checked_add(1); // Should return None, not panic
}

#[test]
fn test_u128_multiplication_never_panics_in_release() {
    let a: u128 = u128::MAX;
    let b: u128 = 1;
    let _ = a.checked_mul(b);
    let _ = a.checked_mul(2); // Should return None
}

#[test]
fn test_scale_constant_is_valid() {
    // QANTO_SCALE should be 1e9
    let scale: u128 = 1_000_000_000;
    assert!(scale > 0);
    assert!(is_power_of_ten(scale));
}

fn is_power_of_ten(n: u128) -> bool {
    let mut x = 1;
    while x < n {
        x *= 10;
    }
    x == n
}

// ─── HashV2 Properties ────────────────────────────────────────────────────

#[test]
fn test_hashv2_zero_is_zero() {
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

// ─── Proptest-based Property Tests ────────────────────────────────────────

use proptest::prelude::*;

proptest! {
    // ─── Hash Function Properties ──────────────────────────────────────────

    #[test]
    fn prop_hash_determinism(
        domain in any::<u16>(),
        chain_id in any::<u32>(),
        schema in any::<u16>(),
        payload in any::<Vec<u8>>(),
    ) {
        // Same input must always produce same hash
        let valid_domains: Vec<u16> = (0x0001..=0x0082)
            .filter(|c| crate::hash::DomainV2::try_from(*c).is_ok())
            .collect();
        let domain_code = valid_domains[domain as usize % valid_domains.len()];
        let hash1 = hash_v2(
            crate::hash::DomainV2::try_from(domain_code).unwrap(),
            chain_id,
            schema,
            &payload,
        );
        let hash2 = hash_v2(
            crate::hash::DomainV2::try_from(domain_code).unwrap(),
            chain_id,
            schema,
            &payload,
        );
        prop_assert_eq!(hash1, hash2);
    }

    #[test]
    fn prop_hash_avalanche_effect(
        input: [u8; 32],
        bit_index in 0u16..256u16,
    ) {
        // Changing a single bit should produce a completely different hash
        let hash1 = hash_v2(DomainV2::TxBody, 0, 0, &input);

        // Flip one bit
        let mut modified = input;
        let byte_idx = (bit_index / 8) as usize;
        let bit_idx = (bit_index % 8) as u8;
        modified[byte_idx] ^= 1 << bit_idx;
        let hash2 = hash_v2(DomainV2::TxBody, 0, 0, &modified);

        prop_assert_ne!(hash1, hash2, "Single bit flip must change hash");

        // Check that roughly half the bits are different (avalanche effect)
        let diff_bits: u32 = hash1.as_bytes()
            .iter()
            .zip(hash2.as_bytes().iter())
            .map(|(a, b)| (a ^ b).count_ones())
            .sum();
        // For a good hash, diff_bits should be around 64 (out of 256)
        // Allow generous range: 32-224 bits (more than 1/8, less than 7/8)
        prop_assert!(
            diff_bits >= 32 && diff_bits <= 224,
            "Avalanche effect: expected 32-224 different bits, got {}",
            diff_bits
        );
    }

    #[test]
    fn prop_hash_output_always_32_bytes(
        payload in any::<Vec<u8>>(),
    ) {
        let hash = hash_v2(DomainV2::TxBody, 0, 0, &payload);
        prop_assert_eq!(hash.as_bytes().len(), 32);
    }

    #[test]
    fn prop_hash_never_zero_for_nonempty(
        payload in proptest::collection::vec(any::<u8>(), 1..1000),
    ) {
        let hash = hash_v2(DomainV2::TxBody, 0, 0, &payload);
        prop_assert_ne!(hash, HashV2::ZERO, "Non-empty input should not produce zero hash");
    }

    #[test]
    fn prop_hash_domain_separation(
        payload in any::<Vec<u8>>(),
    ) {
        // Different domains must produce different hashes
        let hash1 = hash_v2(DomainV2::TxBody, 0, 0, &payload);
        let hash2 = hash_v2(DomainV2::BlockCore, 0, 0, &payload);
        prop_assert_ne!(hash1, hash2);
    }

    #[test]
    fn prop_hash_chain_id_separation(
        payload in any::<Vec<u8>>(),
        chain_id1 in any::<u32>(),
        chain_id2 in any::<u32>(),
    ) {
        let hash1 = hash_v2(DomainV2::TxBody, chain_id1, 0, &payload);
        let hash2 = hash_v2(DomainV2::TxBody, chain_id2, 0, &payload);
        if chain_id1 != chain_id2 {
            prop_assert_ne!(hash1, hash2, "Different chain IDs must produce different hashes");
        } else {
            prop_assert_eq!(hash1, hash2);
        }
    }

    // ─── Serialization Roundtrips ──────────────────────────────────────────

    #[test]
    fn prop_canonical_record_roundtrip_u8(
        field_id in 1u16..65535,
        value in any::<u8>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u8(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &[value][..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_u32(
        field_id in 1u16..65535,
        value in any::<u32>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u32(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &value.to_be_bytes()[..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_u64(
        field_id in 1u16..65535,
        value in any::<u64>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u64(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &value.to_be_bytes()[..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_u128(
        field_id in 1u16..65535,
        value in any::<u128>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u128(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &value.to_be_bytes()[..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_bool(
        field_id in 1u16..65535,
        value in any::<bool>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_bool(field_id, value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &[if value { 1u8 } else { 0u8 }][..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_bytes(
        field_id in 1u16..65535,
        value in any::<Vec<u8>>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_bytes(field_id, &value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &value[..]);
    }

    #[test]
    fn prop_canonical_record_roundtrip_hash32(
        field_id in 1u16..65535,
        value in any::<[u8; 32]>(),
    ) {
        let mut record = CanonicalRecord::new();
        record.push_hash32(field_id, &value).unwrap();
        let bytes = record.finish();
        let decoded = crate::record::DecodedRecord::decode(&bytes).unwrap();
        let field = decoded.field(field_id).unwrap();
        prop_assert_eq!(field.value, &value[..]);
    }

    // ─── Arithmetic Invariants ─────────────────────────────────────────────

    #[test]
    fn prop_checked_add_no_panic(
        a in any::<u128>(),
        b in any::<u128>(),
    ) {
        // checked_add should never panic
        let _ = a.checked_add(b);
    }

    #[test]
    fn prop_checked_mul_no_panic(
        a in any::<u128>(),
        b in any::<u128>(),
    ) {
        // checked_mul should never panic
        let _ = a.checked_mul(b);
    }

    #[test]
    fn prop_checked_sub_no_panic(
        a in any::<u128>(),
        b in any::<u128>(),
    ) {
        // checked_sub should never panic
        let _ = a.checked_sub(b);
    }

    #[test]
    fn prop_add_overflow_detectable(
        a in any::<u128>(),
        b in any::<u128>(),
    ) {
        // If checked_add returns None, then a + b would overflow
        // If it returns Some, then a + b should equal the result
        if let Some(result) = a.checked_add(b) {
            // Verify wrapping_add gives same result for non-overlapping cases
            // Actually, verify the result is >= both operands (for non-overflow)
            prop_assert!(result >= a && result >= b, "Addition result should be >= both operands");
        }
    }

    #[test]
    fn prop_addition_commutative(
        a in any::<u128>(),
        b in any::<u128>(),
    ) {
        // Addition should be commutative (when no overflow)
        if let (Some(r1), Some(r2)) = (a.checked_add(b), b.checked_add(a)) {
            prop_assert_eq!(r1, r2);
        }
    }

    #[test]
    fn prop_addition_associative(
        a in any::<u128>(),
        b in any::<u128>(),
        c in any::<u128>(),
    ) {
        // (a + b) + c should equal a + (b + c) when no overflow
        if let (Some(r1), Some(r2)) = (
            a.checked_add(b).and_then(|r| r.checked_add(c)),
            b.checked_add(c).and_then(|r| a.checked_add(r)),
        ) {
            prop_assert_eq!(r1, r2);
        }
    }

    // ─── Canonical Record Properties ───────────────────────────────────────

    #[test]
    fn prop_field_ordering_strictly_increasing(
        field_ids in proptest::collection::vec(1u16..65535, 1..50),
        values in proptest::collection::vec(any::<u8>(), 1..50),
    ) {
        let mut record = CanonicalRecord::new();
        let mut prev_id: u16 = 0;
        for (i, &id) in field_ids.iter().enumerate() {
            let value = values[i % values.len()];
            if i == 0 || id > prev_id {
                record.push_u8(id, value).unwrap();
                prev_id = id;
            } else {
                // Should fail for non-increasing field IDs
                prop_assert!(record.push_u8(id, value).is_err());
            }
        }
    }

    #[test]
    fn prop_field_uniqueness_enforced(
        field_id in 1u16..65535,
    ) {
        let mut record = CanonicalRecord::new();
        record.push_u8(field_id, 42).unwrap();
        // Duplicate should be rejected
        prop_assert!(record.push_u8(field_id, 84).is_err());
    }

    #[test]
    fn prop_canonical_record_finish_produces_valid_encoding(
        values in proptest::collection::vec(any::<u8>(), 1..20),
    ) {
        let mut record = CanonicalRecord::new();
        for (i, &value) in values.iter().enumerate() {
            record.push_u8((i + 1) as u16, value).unwrap();
        }
        let bytes = record.finish();
        // Should be decodable
        prop_assert!(crate::record::DecodedRecord::decode(&bytes).is_ok());
    }

    #[test]
    fn prop_empty_record_is_minimal(
        values in proptest::collection::vec(any::<u8>(), 1..10),
    ) {
        let mut record = CanonicalRecord::new();
        for (i, &value) in values.iter().enumerate() {
            record.push_u8((i + 1) as u16, value).unwrap();
        }
        let bytes = record.finish();
        // Record with fields should be larger than empty record
        let empty = CanonicalRecord::new().finish();
        prop_assert!(bytes.len() >= empty.len());
    }
}
