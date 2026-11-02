//! Qanto-native hashing, HMAC, and HKDF compatibility layer.
//!
//! Provides drop-in replacements for external hash crates using `qanhash32x`
//! (QH) — Qanto's native post-quantum hash function.
//!
//! - `QantoHasher`: incremental hasher with the same API as `sha3::Sha3_256` /
//!   `sha3::Keccak256`
//! - `qanto_hash`: one-shot hash function
//! - `qanto_hmac` / `qanto_hmac_verify`: HMAC using qanhash32x (RFC 2104)
//! - `qanto_hkdf_extract` / `qanto_hkdf_expand` / `qanto_hkdf`: HKDF using
//!   qanhash32x as the underlying HMAC (RFC 5869)

use my_blockchain::qanhash32x::qanhash32x;

/// 32-byte hash output (QH — Qanto Hash).
pub type QantoOutput = [u8; 32];

/// A hasher using `qanhash32x` internally.
#[derive(Clone, Debug, Default)]
pub struct QantoHasher {
    buffer: Vec<u8>,
}

impl QantoHasher {
    /// Create a new hasher.
    #[must_use]
    pub fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    /// Feed data into the hasher.
    pub fn update(&mut self, data: impl AsRef<[u8]>) {
        self.buffer.extend_from_slice(data.as_ref());
    }

    /// Finalize and return the 32-byte hash output.
    #[must_use]
    pub fn finalize(self) -> QantoOutput {
        qanhash32x(&self.buffer)
    }

    /// Reset the hasher to its initial state.
    pub fn reset(&mut self) {
        self.buffer.clear();
    }
}

/// A trait mirroring `sha3::Digest` for drop-in compatibility.
pub trait Digest {
    fn update(&mut self, data: &[u8]);
    fn finalize(self) -> QantoOutput;
}

impl Digest for QantoHasher {
    fn update(&mut self, data: &[u8]) {
        self.update(data);
    }

    fn finalize(self) -> QantoOutput {
        self.finalize()
    }
}

/// Convenience: hash data in one shot.
#[must_use]
pub fn qanto_hash_once(data: &[u8]) -> QantoOutput {
    qanhash32x(data)
}

/// HMAC using `qanhash32x` as the underlying hash (RFC 2104).
#[must_use]
pub fn qanto_hmac(key: &[u8], data: &[u8]) -> QantoOutput {
    let block_size: usize = 136; // qanhash32x rate in bytes

    let mut key = key.to_vec();

    if key.len() > block_size {
        key = qanhash32x(&key).to_vec();
    }

    key.resize(block_size, 0);

    let mut o_key_pad = [0x5cu8; 136];
    let mut i_key_pad = [0x36u8; 136];
    let key_len = key.len().min(block_size);
    for i in 0..key_len {
        o_key_pad[i] ^= key[i];
        i_key_pad[i] ^= key[i];
    }

    // HMAC = H(o_key_pad || H(i_key_pad || data))
    let mut inner = Vec::with_capacity(block_size + data.len());
    inner.extend_from_slice(&i_key_pad[..key_len]);
    inner.extend_from_slice(data);
    let inner_hash = qanhash32x(&inner);

    let mut outer = Vec::with_capacity(block_size + 32);
    outer.extend_from_slice(&o_key_pad[..key_len]);
    outer.extend_from_slice(&inner_hash);
    qanhash32x(&outer)
}

/// Verify an HMAC tag (constant-time comparison).
pub fn qanto_hmac_verify(key: &[u8], data: &[u8], tag: &QantoOutput) -> bool {
    use subtle::ConstantTimeEq;
    let computed = qanto_hmac(key, data);
    computed.ct_eq(tag).into()
}

// ── HKDF (RFC 5869) ────────────────────────────────────────────────

/// HKDF-Extract using qanhash32x as the underlying HMAC.
///
/// # Arguments
/// * `salt` - optional salt value (if empty, uses zero-filled array)
/// * `ikm` - input keying material
///
/// # Returns
/// 32-byte pseudorandom key (PRK)
#[must_use]
pub fn qanto_hkdf_extract(salt: Option<&[u8]>, ikm: &[u8]) -> QantoOutput {
    let salt = salt.unwrap_or(&[]);
    qanto_hmac(salt, ikm)
}

/// HKDF-Expand using qanhash32x as the underlying HMAC.
///
/// # Arguments
/// * `prk` - pseudorandom key from HKDF-Extract (32 bytes)
/// * `info` - context and application specific information
/// * `output` - output buffer to fill with derived key material
///
/// # Returns
/// Ok(()) on success, Err if output length exceeds 256 * 32 = 8192 bytes
pub fn qanto_hkdf_expand(
    prk: &QantoOutput,
    info: &[u8],
    output: &mut [u8],
) -> Result<(), &'static str> {
    let hash_len: usize = 32;
    let max_len: usize = 256 * hash_len;
    if output.len() > max_len {
        return Err("HKDF expand output too long");
    }

    let n = output.len().div_ceil(hash_len);
    let mut t = Vec::new();

    for i in 1..=n {
        let mut data = Vec::with_capacity(t.len() + info.len() + 1);
        data.extend_from_slice(&t);
        data.extend_from_slice(info);
        data.push(i as u8);
        let mac = qanto_hmac(prk, &data);
        t.extend_from_slice(&mac);
    }

    output.copy_from_slice(&t[..output.len()]);
    Ok(())
}

/// Full HKDF (Extract + Expand) using qanhash32x.
///
/// # Arguments
/// * `salt` - optional salt value
/// * `ikm` - input keying material
/// * `info` - context and application specific information
/// * `output` - output buffer to fill with derived key material
pub fn qanto_hkdf(
    salt: Option<&[u8]>,
    ikm: &[u8],
    info: &[u8],
    output: &mut [u8],
) -> Result<(), &'static str> {
    let prk = qanto_hkdf_extract(salt, ikm);
    qanto_hkdf_expand(&prk, info, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qanto_hasher_basic() {
        let mut hasher = QantoHasher::new();
        hasher.update(b"hello");
        let result = hasher.finalize();
        assert_eq!(result.len(), 32);
        assert_ne!(result, [0u8; 32]);
    }

    #[test]
    fn test_qanto_hasher_multi_update() {
        let mut hasher = QantoHasher::new();
        hasher.update(b"hello");
        hasher.update(b" ");
        hasher.update(b"world");
        let h1 = hasher.finalize();

        let h2 = qanhash32x(b"hello world");
        assert_eq!(h1, h2);
    }

    #[test]
    fn test_qanto_hasher_update_array() {
        let mut hasher = QantoHasher::new();
        hasher.update([1u8; 8]);
        hasher.update([2u8; 16]);
        hasher.update([3u8; 32]);
        let h1 = hasher.finalize();

        let mut expected = Vec::new();
        expected.extend_from_slice(&[1u8; 8]);
        expected.extend_from_slice(&[2u8; 16]);
        expected.extend_from_slice(&[3u8; 32]);
        let h2 = qanhash32x(&expected);
        assert_eq!(h1, h2);
    }

    #[test]
    fn test_qanto_hmac_basic() {
        let tag = qanto_hmac(b"key", b"message");
        assert_eq!(tag.len(), 32);
        assert_ne!(tag, [0u8; 32]);
    }

    #[test]
    fn test_qanto_hmac_verify() {
        let tag = qanto_hmac(b"secret", b"hello");
        assert!(qanto_hmac_verify(b"secret", b"hello", &tag));
        assert!(!qanto_hmac_verify(b"wrong", b"hello", &tag));
    }

    #[test]
    fn test_qanto_hmac_long_key() {
        let long_key = vec![0xabu8; 200];
        let tag = qanto_hmac(&long_key, b"data");
        assert_eq!(tag.len(), 32);
    }

    #[test]
    fn test_qanto_hkdf_basic() {
        let salt = b"test-salt";
        let ikm = b"input-key-material";
        let info = b"test-info";

        let mut output = [0u8; 32];
        qanto_hkdf(Some(salt), ikm, info, &mut output).unwrap();

        // Same inputs should produce same output
        let mut output2 = [0u8; 32];
        qanto_hkdf(Some(salt), ikm, info, &mut output2).unwrap();
        assert_eq!(output, output2);

        // Different salt should produce different output
        let mut output3 = [0u8; 32];
        qanto_hkdf(Some(b"different-salt"), ikm, info, &mut output3).unwrap();
        assert_ne!(output, output3);
    }

    #[test]
    fn test_qanto_hkdf_expand_long_output() {
        let prk = [0xabu8; 32];
        let info = b"expand-test";
        let mut output = [0u8; 80]; // > 32 bytes
        qanto_hkdf_expand(&prk, info, &mut output).unwrap();

        // First 32 bytes should be different from next 48 bytes
        assert_ne!(&output[..32], &output[32..]);
    }

    #[test]
    fn test_qanto_hkdf_too_long_output() {
        let prk = [0xabu8; 32];
        let info = b"expand-test";
        let mut output = [0u8; 8193]; // > 256 * 32
        assert!(qanto_hkdf_expand(&prk, info, &mut output).is_err());
    }

    #[test]
    fn test_qanto_hasher_reset() {
        let mut hasher = QantoHasher::new();
        hasher.update(b"temp");
        hasher.reset();
        hasher.update(b"final");
        let result = hasher.finalize();
        assert_eq!(result, qanhash32x(b"final"));
    }

    #[test]
    fn test_digest_trait() {
        let mut hasher = QantoHasher::new();
        Digest::update(&mut hasher, b"hello");
        Digest::update(&mut hasher, b" ");
        Digest::update(&mut hasher, b"world");
        let result = Digest::finalize(hasher);
        assert_eq!(result, qanhash32x(b"hello world"));
    }
}
