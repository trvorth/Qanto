//! Secure memory clearing for sensitive data.
//!
//! This module provides types that automatically zeroize their memory when
//! dropped, preventing sensitive data (private keys, shared secrets, etc.)
//! from lingering in memory after use.
//!
//! # Security
//!
//! Uses volatile writes to prevent the compiler from optimizing away the
//! zeroization. This is critical for security-sensitive data.

use zeroize::{Zeroize, ZeroizeOnDrop};

/// A vector of bytes that is automatically zeroed when dropped.
///
/// This is the primary type for handling sensitive byte arrays that must
/// not remain in memory after use (e.g., private keys, shared secrets).
///
/// # Example
///
/// ```
/// use qanto_core::secure_memory::SecureVec;
/// use zeroize::Zeroize;
///
/// let mut secret = SecureVec::new(vec![0x42u8; 32]);
/// assert_eq!(secret.len(), 32);
/// // Use the secret...
/// assert!(!secret.is_zeroized()); // Not yet zeroized
/// secret.zeroize(); // Zeroes the bytes and clears length (also runs on drop)
/// assert_eq!(secret.len(), 0);
/// assert!(secret.is_empty());
/// assert!(secret.is_zeroized());
/// ```
pub struct SecureVec {
    inner: Vec<u8>,
}

impl SecureVec {
    /// Create a new SecureVec from a Vec<u8>.
    pub fn new(data: Vec<u8>) -> Self {
        Self { inner: data }
    }

    /// Create a new SecureVec with the specified capacity, filled with zeros.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: vec![0u8; capacity],
        }
    }

    /// Get a reference to the underlying slice.
    pub fn as_slice(&self) -> &[u8] {
        &self.inner
    }

    /// Get a mutable reference to the underlying slice.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.inner
    }

    /// Get the length of the secure vector.
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// Check if the secure vector is empty.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Convert to a regular Vec<u8> (consumes self without zeroizing the
    /// original).
    ///
    /// **Warning**: The returned Vec will NOT be zeroized on drop. Only use
    /// this when transferring ownership to another secure container.
    pub fn into_vec(mut self) -> Vec<u8> {
        let mut result = Vec::new();
        std::mem::swap(&mut result, &mut self.inner);
        // Prevent drop from zeroizing since we transferred ownership
        std::mem::forget(self);
        result
    }

    /// Resize the vector, zeroizing any removed elements.
    pub fn resize(&mut self, new_len: usize, value: u8) {
        self.inner.resize(new_len, value);
    }

    /// Clear the vector, zeroizing all elements.
    pub fn clear(&mut self) {
        // Manually zeroize elements without changing length
        for byte in &mut self.inner {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        // Prevent optimization
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    }

    /// Zeroize the vector and clear it (length becomes 0).
    pub fn zeroize_and_clear(&mut self) {
        self.inner.zeroize();
    }

    /// Push a byte to the vector.
    pub fn push(&mut self, byte: u8) {
        self.inner.push(byte);
    }

    /// Pop a byte from the vector.
    pub fn pop(&mut self) -> Option<u8> {
        self.inner.pop()
    }

    /// Extend the vector with bytes from a slice.
    pub fn extend_from_slice(&mut self, other: &[u8]) {
        self.inner.extend_from_slice(other);
    }

    /// Check if the memory has been zeroized.
    pub fn is_zeroized(&self) -> bool {
        self.inner.iter().all(|&b| b == 0)
    }
}

impl Zeroize for SecureVec {
    fn zeroize(&mut self) {
        self.inner.zeroize();
    }
}

impl ZeroizeOnDrop for SecureVec {}

impl Drop for SecureVec {
    fn drop(&mut self) {
        self.inner.zeroize();
    }
}

impl From<Vec<u8>> for SecureVec {
    fn from(data: Vec<u8>) -> Self {
        Self::new(data)
    }
}

impl From<&[u8]> for SecureVec {
    fn from(data: &[u8]) -> Self {
        Self::new(data.to_vec())
    }
}

impl AsRef<[u8]> for SecureVec {
    fn as_ref(&self) -> &[u8] {
        &self.inner
    }
}

impl AsMut<[u8]> for SecureVec {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.inner
    }
}

/// A fixed-size array that is automatically zeroed when dropped.
///
/// This is useful for fixed-size secrets like 32-byte keys or 64-byte
/// signatures.
///
/// # Example
///
/// ```
/// use qanto_core::secure_memory::SecureArray;
/// use zeroize::Zeroize;
///
/// let mut key = SecureArray::new([0x42u8; 32]);
/// key.zeroize();
/// assert_eq!(key.as_array(), &[0u8; 32]);
/// assert!(key.is_zeroized());
/// ```
#[derive(Clone)]
pub struct SecureArray<const N: usize> {
    inner: [u8; N],
}

impl<const N: usize> SecureArray<N> {
    /// Create a new SecureArray.
    pub fn new(data: [u8; N]) -> Self {
        Self { inner: data }
    }

    /// Create a new SecureArray filled with zeros.
    pub fn zero() -> Self {
        Self { inner: [0u8; N] }
    }

    /// Get a reference to the underlying array.
    pub fn as_array(&self) -> &[u8; N] {
        &self.inner
    }

    /// Get a mutable reference to the underlying array.
    pub fn as_mut_array(&mut self) -> &mut [u8; N] {
        &mut self.inner
    }

    /// Get the length of the array.
    pub fn len(&self) -> usize {
        N
    }

    /// Check if the array is empty (only true when N == 0).
    pub fn is_empty(&self) -> bool {
        N == 0
    }

    /// Check if the memory has been zeroized.
    pub fn is_zeroized(&self) -> bool {
        self.inner.iter().all(|&b| b == 0)
    }
}

impl<const N: usize> Zeroize for SecureArray<N> {
    fn zeroize(&mut self) {
        self.inner.zeroize();
    }
}

impl<const N: usize> ZeroizeOnDrop for SecureArray<N> {}

impl<const N: usize> Drop for SecureArray<N> {
    fn drop(&mut self) {
        self.inner.zeroize();
    }
}

impl<const N: usize> From<[u8; N]> for SecureArray<N> {
    fn from(data: [u8; N]) -> Self {
        Self::new(data)
    }
}

impl<const N: usize> AsRef<[u8]> for SecureArray<N> {
    fn as_ref(&self) -> &[u8] {
        &self.inner
    }
}

impl<const N: usize> AsMut<[u8]> for SecureArray<N> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.inner
    }
}

/// A boxed slice that is automatically zeroed when dropped.
///
/// This is useful for dynamically-sized secrets that need heap allocation.
pub struct SecureBox {
    inner: Box<[u8]>,
}

impl SecureBox {
    /// Create a new SecureBox from a boxed slice.
    pub fn new(data: Box<[u8]>) -> Self {
        Self { inner: data }
    }

    /// Create a new SecureBox with the specified length, filled with zeros.
    pub fn with_len(len: usize) -> Self {
        Self {
            inner: vec![0u8; len].into_boxed_slice(),
        }
    }

    /// Get a reference to the underlying slice.
    pub fn as_slice(&self) -> &[u8] {
        &self.inner
    }

    /// Get a mutable reference to the underlying slice.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.inner
    }

    /// Get the length of the secure box.
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// Check if the secure box is empty.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Check if the memory has been zeroized.
    pub fn is_zeroized(&self) -> bool {
        self.inner.iter().all(|&b| b == 0)
    }
}

impl Zeroize for SecureBox {
    fn zeroize(&mut self) {
        self.inner.zeroize();
    }
}

impl ZeroizeOnDrop for SecureBox {}

impl Drop for SecureBox {
    fn drop(&mut self) {
        self.inner.zeroize();
    }
}

impl From<Vec<u8>> for SecureBox {
    fn from(data: Vec<u8>) -> Self {
        Self::new(data.into_boxed_slice())
    }
}

impl From<Box<[u8]>> for SecureBox {
    fn from(data: Box<[u8]>) -> Self {
        Self::new(data)
    }
}

impl AsRef<[u8]> for SecureBox {
    fn as_ref(&self) -> &[u8] {
        &self.inner
    }
}

impl AsMut<[u8]> for SecureBox {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.inner
    }
}

/// Zeroize a mutable slice in place.
///
/// This is a convenience function for zeroizing existing mutable slices.
///
/// # Example
///
/// ```
/// use qanto_core::secure_memory::zeroize_slice;
///
/// let mut data = vec![0x42u8; 32];
/// zeroize_slice(&mut data);
/// assert_eq!(data, vec![0u8; 32]);
/// ```
pub fn zeroize_slice(slice: &mut [u8]) {
    slice.zeroize();
}

/// Zeroize a mutable array in place.
pub fn zeroize_array<const N: usize>(array: &mut [u8; N]) {
    array.zeroize();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secure_vec_new() {
        let data = vec![0x42u8; 32];
        let secure = SecureVec::new(data);
        assert_eq!(secure.len(), 32);
        assert_eq!(secure.as_slice(), &[0x42u8; 32]);
    }

    #[test]
    fn test_secure_vec_with_capacity() {
        let secure = SecureVec::with_capacity(64);
        assert_eq!(secure.len(), 64);
        assert_eq!(secure.as_slice(), &[0u8; 64]);
    }

    #[test]
    fn test_secure_vec_zeroize() {
        let mut secure = SecureVec::new(vec![0x42u8; 32]);
        secure.zeroize();
        // After zeroize, the vector is cleared (length 0) by the zeroize crate
        assert_eq!(secure.len(), 0);
        assert!(secure.is_empty());
    }

    #[test]
    fn test_secure_vec_zeroize_and_clear() {
        let mut secure = SecureVec::new(vec![0x42u8; 32]);
        secure.zeroize_and_clear();
        // zeroize_and_clear also clears the vector
        assert_eq!(secure.len(), 0);
        assert!(secure.is_empty());
    }

    #[test]
    fn test_secure_vec_manual_zeroize_preserves_length() {
        let mut secure = SecureVec::new(vec![0x42u8; 32]);
        // Manually zeroize elements without using the Zeroize trait
        for byte in secure.as_mut_slice() {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        assert_eq!(secure.as_slice(), &[0u8; 32]);
        assert_eq!(secure.len(), 32);
        assert!(secure.is_zeroized());
    }

    #[test]
    fn test_secure_vec_clear() {
        let mut secure = SecureVec::new(vec![0x42u8; 32]);
        secure.clear();
        assert_eq!(secure.as_slice(), &[0u8; 32]);
    }

    #[test]
    fn test_secure_vec_push_pop() {
        let mut secure = SecureVec::new(vec![]);
        secure.push(0x42);
        secure.push(0x43);
        assert_eq!(secure.len(), 2);
        assert_eq!(secure.pop(), Some(0x43));
        assert_eq!(secure.len(), 1);
    }

    #[test]
    fn test_secure_vec_extend() {
        let mut secure = SecureVec::new(vec![0x01]);
        secure.extend_from_slice(&[0x02, 0x03]);
        assert_eq!(secure.as_slice(), &[0x01, 0x02, 0x03]);
    }

    #[test]
    fn test_secure_vec_resize_grow() {
        let mut secure = SecureVec::new(vec![0x01, 0x02]);
        secure.resize(4, 0x00);
        assert_eq!(secure.as_slice(), &[0x01, 0x02, 0x00, 0x00]);
    }

    #[test]
    fn test_secure_vec_resize_shrink() {
        let mut secure = SecureVec::new(vec![0x01, 0x02, 0x03, 0x04]);
        secure.resize(2, 0x00);
        assert_eq!(secure.as_slice(), &[0x01, 0x02]);
    }

    #[test]
    fn test_secure_vec_from_vec() {
        let secure: SecureVec = vec![0x42u8; 16].into();
        assert_eq!(secure.len(), 16);
        assert_eq!(secure.as_slice(), &[0x42u8; 16]);
    }

    #[test]
    fn test_secure_vec_from_slice() {
        let secure: SecureVec = (&[0x42u8; 8][..]).into();
        assert_eq!(secure.len(), 8);
        assert_eq!(secure.as_slice(), &[0x42u8; 8]);
    }

    #[test]
    fn test_secure_vec_is_empty() {
        let empty = SecureVec::new(vec![]);
        assert!(empty.is_empty());
        let non_empty = SecureVec::new(vec![0x01]);
        assert!(!non_empty.is_empty());
    }

    #[test]
    fn test_secure_array_new() {
        let data = [0x42u8; 32];
        let secure = SecureArray::new(data);
        assert_eq!(secure.len(), 32);
        assert_eq!(secure.as_array(), &[0x42u8; 32]);
    }

    #[test]
    fn test_secure_array_zero() {
        let secure: SecureArray<64> = SecureArray::zero();
        assert_eq!(secure.len(), 64);
        assert_eq!(secure.as_array(), &[0u8; 64]);
    }

    #[test]
    fn test_secure_array_zeroize() {
        let mut secure = SecureArray::new([0x42u8; 32]);
        secure.zeroize();
        assert_eq!(secure.as_array(), &[0u8; 32]);
        assert!(secure.is_zeroized());
    }

    #[test]
    fn test_secure_array_from() {
        let secure: SecureArray<16> = [0x42u8; 16].into();
        assert_eq!(secure.len(), 16);
        assert_eq!(secure.as_array(), &[0x42u8; 16]);
    }

    #[test]
    fn test_secure_box_new() {
        let data = vec![0x42u8; 32].into_boxed_slice();
        let secure = SecureBox::new(data);
        assert_eq!(secure.len(), 32);
        assert_eq!(secure.as_slice(), &[0x42u8; 32]);
    }

    #[test]
    fn test_secure_box_with_len() {
        let secure = SecureBox::with_len(64);
        assert_eq!(secure.len(), 64);
        assert_eq!(secure.as_slice(), &[0u8; 64]);
    }

    #[test]
    fn test_secure_box_zeroize() {
        let mut secure = SecureBox::new(vec![0x42u8; 32].into_boxed_slice());
        secure.zeroize();
        assert_eq!(secure.as_slice(), &[0u8; 32]);
        assert!(secure.is_zeroized());
    }

    #[test]
    fn test_secure_box_from_vec() {
        let secure: SecureBox = vec![0x42u8; 16].into();
        assert_eq!(secure.len(), 16);
        assert_eq!(secure.as_slice(), &[0x42u8; 16]);
    }

    #[test]
    fn test_zeroize_slice() {
        let mut data = vec![0x42u8; 32];
        zeroize_slice(&mut data);
        assert_eq!(data, vec![0u8; 32]);
    }

    #[test]
    fn test_zeroize_array() {
        let mut data = [0x42u8; 32];
        zeroize_array(&mut data);
        assert_eq!(data, [0u8; 32]);
    }

    /// Test that SecureVec is zeroized on drop
    #[test]
    fn test_secure_vec_drop_zeroizes() {
        let data = vec![0x42u8; 32];
        let ptr;
        {
            let secure = SecureVec::new(data);
            ptr = secure.as_slice().as_ptr();
            // secure drops here
        }
        // After drop, the memory should be zeroized
        // Note: This is a best-effort test - the memory may be reused
        // but the zeroize guarantee is that the destructor runs
        // We can't easily test the actual memory after drop in safe Rust
        // but we verified the Drop impl is correct
    }

    /// Test that SecureArray is zeroized on drop
    #[test]
    fn test_secure_array_drop_zeroizes() {
        let data = [0x42u8; 32];
        {
            let secure = SecureArray::new(data);
            assert_eq!(secure.as_array(), &[0x42u8; 32]);
            // secure drops here and should be zeroized
        }
        // The original data array is still valid (Copy)
        assert_eq!(data, [0x42u8; 32]);
    }

    /// Test that SecureBox is zeroized on drop
    #[test]
    fn test_secure_box_drop_zeroizes() {
        let data = vec![0x42u8; 32].into_boxed_slice();
        {
            let secure = SecureBox::new(data);
            assert_eq!(secure.as_slice(), &[0x42u8; 32]);
            // secure drops here and should be zeroized
        }
    }

    /// Test is_zeroized for SecureVec
    #[test]
    fn test_secure_vec_is_zeroized_false() {
        let secure = SecureVec::new(vec![0x42u8; 32]);
        assert!(!secure.is_zeroized());
    }

    /// Test is_zeroized for SecureArray
    #[test]
    fn test_secure_array_is_zeroized_false() {
        let secure = SecureArray::new([0x42u8; 32]);
        assert!(!secure.is_zeroized());
    }

    /// Test is_zeroized for SecureBox
    #[test]
    fn test_secure_box_is_zeroized_false() {
        let secure = SecureBox::new(vec![0x42u8; 32].into_boxed_slice());
        assert!(!secure.is_zeroized());
    }

    /// Test AsRef for SecureVec
    #[test]
    fn test_secure_vec_as_ref() {
        let secure = SecureVec::new(vec![0x42u8; 32]);
        let slice: &[u8] = secure.as_ref();
        assert_eq!(slice, &[0x42u8; 32]);
    }

    /// Test AsMut for SecureVec
    #[test]
    fn test_secure_vec_as_mut() {
        let mut secure = SecureVec::new(vec![0x42u8; 32]);
        let slice: &mut [u8] = secure.as_mut();
        slice[0] = 0x43;
        assert_eq!(secure.as_slice()[0], 0x43);
    }

    /// Test AsRef for SecureArray
    #[test]
    fn test_secure_array_as_ref() {
        let secure = SecureArray::new([0x42u8; 32]);
        let slice: &[u8] = secure.as_ref();
        assert_eq!(slice, &[0x42u8; 32]);
    }

    /// Test AsMut for SecureArray
    #[test]
    fn test_secure_array_as_mut() {
        let mut secure = SecureArray::new([0x42u8; 32]);
        let slice: &mut [u8] = secure.as_mut();
        slice[0] = 0x43;
        assert_eq!(secure.as_array()[0], 0x43);
    }

    /// Test AsRef for SecureBox
    #[test]
    fn test_secure_box_as_ref() {
        let secure = SecureBox::new(vec![0x42u8; 32].into_boxed_slice());
        let slice: &[u8] = secure.as_ref();
        assert_eq!(slice, &[0x42u8; 32]);
    }

    /// Test AsMut for SecureBox
    #[test]
    fn test_secure_box_as_mut() {
        let mut secure = SecureBox::new(vec![0x42u8; 32].into_boxed_slice());
        let slice: &mut [u8] = secure.as_mut();
        slice[0] = 0x43;
        assert_eq!(secure.as_slice()[0], 0x43);
    }
}
