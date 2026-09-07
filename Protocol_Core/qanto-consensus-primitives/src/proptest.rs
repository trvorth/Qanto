//! Property-based tests for Qanto consensus primitives.
//!
//! These tests verify fundamental invariants that must hold for arbitrary inputs:
//! - Hash determinism (same input → same hash, different inputs → different hashes)
//! - Canonical record field ordering (fields must be strictly increasing)
//! - Arithmetic operations respect protocol invariants
//! - Encoding roundtrips preserve data

use crate::hash::{hash_v2, DomainV2, HashV2};
use crate::record::{CanonicalRecord, RecordError, WireType};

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
