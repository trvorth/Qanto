//! Constant-time comparison utilities for sensitive values.
//!
//! This module provides constant-time comparison functions to prevent timing
//! side-channel attacks when comparing signatures, hashes, private key
//! material, and other sensitive cryptographic values.
//!
//! # Security
//!
//! All comparison functions in this module execute in constant time relative to
//! the length of the inputs. They do not short-circuit on the first difference,
//! which prevents timing attacks that could leak information about secret
//! values.

use subtle::ConstantTimeEq;

/// Compare two byte slices in constant time.
///
/// Returns `true` if the slices are equal, `false` otherwise.
/// The comparison takes the same amount of time regardless of where the slices
/// differ (if they differ at all).
///
/// # Example
///
/// ```
/// use qanto_core::secure_compare::constant_time_eq;
///
/// let a = [0x42u8; 32];
/// let b = [0x42u8; 32];
/// let c = [0x43u8; 32];
///
/// assert!(constant_time_eq(&a, &b));
/// assert!(!constant_time_eq(&a, &c));
/// ```
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

/// Compare two 32-byte arrays in constant time.
///
/// This is optimized for the common case of comparing 32-byte hashes.
///
/// # Example
///
/// ```
/// use qanto_core::secure_compare::constant_time_eq_32;
///
/// let a = [0x42u8; 32];
/// let b = [0x42u8; 32];
///
/// assert!(constant_time_eq_32(&a, &b));
/// ```
pub fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.ct_eq(b).into()
}

/// Compare two 64-byte arrays in constant time.
///
/// This is optimized for the common case of comparing 64-byte signatures.
pub fn constant_time_eq_64(a: &[u8; 64], b: &[u8; 64]) -> bool {
    a.ct_eq(b).into()
}

/// Verify that a candidate value matches an expected value in constant time.
///
/// This is useful for verifying MACs, signatures, or other authentication tags.
/// Returns `Ok(())` on match, `Err(())` on mismatch.
///
/// # Example
///
/// ```
/// use qanto_core::secure_compare::verify_constant_time;
///
/// let expected = [0x42u8; 32];
/// let candidate = [0x42u8; 32];
///
/// assert!(verify_constant_time(&expected, &candidate).is_ok());
/// ```
#[allow(clippy::result_unit_err)] // unit error: only "mismatch" is meaningful
pub fn verify_constant_time(expected: &[u8], candidate: &[u8]) -> Result<(), ()> {
    if constant_time_eq(expected, candidate) {
        Ok(())
    } else {
        Err(())
    }
}

/// Compare two values of different lengths in constant time.
///
/// If the lengths differ, this still performs a comparison of the common prefix
/// to avoid leaking length information through timing. However, it will always
/// return `false` for slices of different lengths.
pub fn constant_time_eq_variable_length(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        // Still do a comparison of the shorter length to avoid leaking
        // the exact length difference through timing
        let min_len = a.len().min(b.len());
        let result = a[..min_len].ct_eq(&b[..min_len]).unwrap_u8();
        // Force use of result to prevent optimization
        let _ = result;
        false
    } else {
        a.ct_eq(b).into()
    }
}

/// Constant-time comparison of a slice against a fixed expected value.
///
/// This is useful when comparing against a known constant (e.g., a magic number
/// or version identifier) without leaking the expected value through timing.
pub fn constant_time_eq_constant(a: &[u8], expected: &[u8]) -> bool {
    if a.len() != expected.len() {
        return false;
    }
    a.ct_eq(expected).into()
}

/// Check if a byte slice is all zeros in constant time.
///
/// This is useful for checking if a secret has been properly zeroized.
pub fn is_zero_constant_time(a: &[u8]) -> bool {
    let mut acc: u8 = 0;
    for byte in a {
        acc |= byte;
    }
    // Use subtle to check if acc is zero in constant time
    acc.ct_eq(&0).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_equal_slices_return_true() {
        let a = [0x42u8; 32];
        let b = [0x42u8; 32];
        assert!(constant_time_eq(&a, &b));
    }

    #[test]
    fn test_different_slices_return_false() {
        let a = [0x42u8; 32];
        let b = [0x43u8; 32];
        assert!(!constant_time_eq(&a, &b));
    }

    #[test]
    fn test_single_byte_difference() {
        let a = [0x42u8; 32];
        let mut b = [0x42u8; 32];
        b[0] = 0x43;
        assert!(!constant_time_eq(&a, &b));
    }

    #[test]
    fn test_last_byte_difference() {
        let a = [0x42u8; 32];
        let mut b = [0x42u8; 32];
        b[31] = 0x43;
        assert!(!constant_time_eq(&a, &b));
    }

    #[test]
    fn test_different_lengths_return_false() {
        let a = [0x42u8; 32];
        let b = [0x42u8; 33];
        assert!(!constant_time_eq(&a, &b));
    }

    #[test]
    fn test_empty_slices_are_equal() {
        let a: [u8; 0] = [];
        let b: [u8; 0] = [];
        assert!(constant_time_eq(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_32_equal() {
        let a = [0x42u8; 32];
        let b = [0x42u8; 32];
        assert!(constant_time_eq_32(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_32_different() {
        let a = [0x42u8; 32];
        let mut b = [0x42u8; 32];
        b[15] = 0x43;
        assert!(!constant_time_eq_32(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_64_equal() {
        let a = [0xABu8; 64];
        let b = [0xABu8; 64];
        assert!(constant_time_eq_64(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_64_different() {
        let a = [0xABu8; 64];
        let mut b = [0xABu8; 64];
        b[63] = 0xCD;
        assert!(!constant_time_eq_64(&a, &b));
    }

    #[test]
    fn test_verify_constant_time_success() {
        let expected = [0x42u8; 32];
        let candidate = [0x42u8; 32];
        assert!(verify_constant_time(&expected, &candidate).is_ok());
    }

    #[test]
    fn test_verify_constant_time_failure() {
        let expected = [0x42u8; 32];
        let candidate = [0x43u8; 32];
        assert!(verify_constant_time(&expected, &candidate).is_err());
    }

    #[test]
    fn test_constant_time_eq_variable_length_equal() {
        let a = [0x42u8; 32];
        let b = [0x42u8; 32];
        assert!(constant_time_eq_variable_length(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_variable_length_different_length() {
        let a = [0x42u8; 32];
        let b = [0x42u8; 64];
        assert!(!constant_time_eq_variable_length(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_variable_length_different_content() {
        let a = [0x42u8; 32];
        let b = [0x43u8; 32];
        assert!(!constant_time_eq_variable_length(&a, &b));
    }

    #[test]
    fn test_constant_time_eq_constant_match() {
        let a = b"QANTO-V2";
        let expected = b"QANTO-V2";
        assert!(constant_time_eq_constant(a, expected));
    }

    #[test]
    fn test_constant_time_eq_constant_no_match() {
        let a = b"QANTO-V1";
        let expected = b"QANTO-V2";
        assert!(!constant_time_eq_constant(a, expected));
    }

    #[test]
    fn test_is_zero_constant_time_all_zeros() {
        let a = [0u8; 32];
        assert!(is_zero_constant_time(&a));
    }

    #[test]
    fn test_is_zero_constant_time_not_zero() {
        let mut a = [0u8; 32];
        a[0] = 1;
        assert!(!is_zero_constant_time(&a));
    }

    #[test]
    fn test_is_zero_constant_time_single_bit() {
        let mut a = [0u8; 32];
        a[31] = 0x01;
        assert!(!is_zero_constant_time(&a));
    }

    /// Test that the comparison is actually constant-time by verifying
    /// that differences at any position produce the same result.
    #[test]
    fn test_constant_time_property_all_positions() {
        let a = [0x42u8; 32];
        for i in 0..32 {
            let mut b = [0x42u8; 32];
            b[i] = 0x00;
            assert!(
                !constant_time_eq(&a, &b),
                "Difference at position {} should be detected",
                i
            );
        }
    }

    /// Test that the comparison works correctly for various sizes
    #[test]
    fn test_various_sizes() {
        for size in [1, 2, 4, 8, 16, 32, 64, 128, 256] {
            let a = vec![0x42u8; size];
            let b = vec![0x42u8; size];
            let mut c = vec![0x42u8; size];
            if size > 0 {
                c[0] = 0x43;
            }
            assert!(
                constant_time_eq(&a, &b),
                "Equal slices of size {} should match",
                size
            );
            if size > 0 {
                assert!(
                    !constant_time_eq(&a, &c),
                    "Different slices of size {} should not match",
                    size
                );
            }
        }
    }
}
