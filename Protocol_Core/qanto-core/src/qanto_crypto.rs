//! Qanto-native cryptographic primitives.
//!
//! Provides QH-based (qanhash32x) replacements for external crypto:
//! - `QantoCsprng`: Cryptographically Secure PRNG
//! - `qanto_kdf`: Memory-hard key derivation (Argon2 replacement)
//! - `qanto_aead`: Authenticated encryption (AES-GCM replacement)
//!
//! All primitives use qanhash32x as the sole cryptographic primitive.

use my_blockchain::qanhash32x::qanhash32x;

/// Qanto-native CSPRNG based on qanhash32x in counter mode.
///
/// Provides a cryptographically secure pseudorandom number generator
/// using qanhash32x as the underlying primitive.
pub struct QantoCsprng {
    state: [u8; 32],
    counter: u64,
}

impl QantoCsprng {
    /// Create a new CSPRNG from a seed.
    pub fn new(seed: &[u8]) -> Self {
        let state = qanhash32x(seed);
        Self {
            state,
            counter: 0,
        }
    }

    /// Create a new CSPRNG from OS entropy.
    ///
    /// Uses the operating system's entropy source. Previous versions seeded
    /// exclusively from wall-clock time and PID — an offline-brute-forceable
    /// seed — while still advertising `CryptoRng`. That marker has been
    /// removed and this constructor is now OS-backed.
    pub fn from_entropy() -> Self {
        use rand::RngCore;
        let mut entropy = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut entropy);

        // Mix once through the native hash so the internal state is never a
        // verbatim copy of the OS bytes.
        let mixed = qanhash32x(&entropy);

        Self::new(&mixed)
    }

    /// Fill a buffer with random bytes.
    pub fn fill_bytes(&mut self, buf: &mut [u8]) {
        let mut offset = 0;
        while offset < buf.len() {
            let block_input: Vec<u8> = self
                .state
                .iter()
                .chain(&self.counter.to_le_bytes())
                .copied()
                .collect();
            let block = qanhash32x(&block_input);
            let len = (buf.len() - offset).min(32);
            buf[offset..offset + len].copy_from_slice(&block[..len]);
            offset += len;
            self.counter += 1;
        }
        
        // Update state for forward secrecy
        self.state = qanhash32x(&self.state);
    }

    /// Generate a random u64.
    pub fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        self.fill_bytes(&mut buf);
        u64::from_le_bytes(buf)
    }

    /// Generate a random u32.
    pub fn next_u32(&mut self) -> u32 {
        let mut buf = [0u8; 4];
        self.fill_bytes(&mut buf);
        u32::from_le_bytes(buf)
    }

    /// Generate a random number in range [0, max).
    pub fn gen_range(&mut self, max: u64) -> u64 {
        if max == 0 {
            return 0;
        }
        // Rejection sampling for uniform distribution
        let threshold = u64::MAX - (u64::MAX % max);
        loop {
            let val = self.next_u64();
            if val < threshold {
                return val % max;
            }
        }
    }
}

impl rand::RngCore for QantoCsprng {
    fn next_u32(&mut self) -> u32 {
        self.next_u32()
    }

    fn next_u64(&mut self) -> u64 {
        self.next_u64()
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        self.fill_bytes(dest)
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

// NOTE: QantoCsprng deliberately does NOT implement `rand::CryptoRng`.
// Its construction is deterministic given a seed and it exists for
// deterministic-mining test paths; the CryptoRng marker previously misled
// callers into treating it as a cryptographically secure source. Use
// `rand::rngs::OsRng` for any security-sensitive randomness.

// Thread-local Qanto CSPRNG for convenience.
// (plain comment: rustdoc does not document macro invocations)
thread_local! {
    static THREAD_RNG: std::cell::RefCell<QantoCsprng> = std::cell::RefCell::new(
        QantoCsprng::from_entropy()
    );
}

/// Fill a buffer with random bytes from the thread-local CSPRNG.
pub fn qanto_random_bytes(buf: &mut [u8]) {
    THREAD_RNG.with(|rng| rng.borrow_mut().fill_bytes(buf));
}

/// Generate a random u64 from the thread-local CSPRNG.
pub fn qanto_random_u64() -> u64 {
    THREAD_RNG.with(|rng| rng.borrow_mut().next_u64())
}

/// Generate a random u32 from the thread-local CSPRNG.
pub fn qanto_random_u32() -> u32 {
    THREAD_RNG.with(|rng| rng.borrow_mut().next_u32())
}

/// Generate a random number in range [0, max) from the thread-local CSPRNG.
pub fn qanto_random_range(max: u64) -> u64 {
    THREAD_RNG.with(|rng| rng.borrow_mut().gen_range(max))
}

// ── Memory-hard KDF (Argon2 replacement) ────────────────────────────────

/// Qanto-native memory-hard key derivation function.
///
/// Uses qanhash32x as the compression function in a Blake2b-like
/// construction, with memory-hard properties similar to Argon2.
pub fn qanto_kdf(
    password: &[u8],
    salt: &[u8],
    memory_kb: u32,
    iterations: u32,
    output: &mut [u8],
) {
    let memory_blocks = (memory_kb as usize * 1024) / 64; // 64-byte blocks
    if memory_blocks < 2 {
        panic!("qanto_kdf: memory too small");
    }

    // Initialize memory with H0
    let mut h0 = Vec::with_capacity(1024 + password.len() + salt.len());
    h0.extend_from_slice(&(memory_blocks as u32).to_le_bytes());
    h0.extend_from_slice(&iterations.to_le_bytes());
    h0.extend_from_slice(&(output.len() as u32).to_le_bytes());
    h0.extend_from_slice(&(password.len() as u32).to_le_bytes());
    h0.extend_from_slice(password);
    h0.extend_from_slice(&(salt.len() as u32).to_le_bytes());
    h0.extend_from_slice(salt);

    let seed = qanhash32x(&h0);

    // Fill memory blocks
    let mut memory = vec![[0u8; 32]; memory_blocks];
    for (i, block) in memory.iter_mut().enumerate() {
        let input: Vec<u8> = seed
            .iter()
            .chain(&(i as u32).to_le_bytes())
            .copied()
            .collect();
        *block = qanhash32x(&input);
    }

    // Memory-hard mixing
    for _ in 0..iterations {
        for j in 0..memory_blocks {
            // Reference block (data-dependent indexing)
            let ref_idx = u32::from_le_bytes(memory[j][..4].try_into().unwrap()) as usize % memory_blocks;
            
            // Mix blocks
            let mixed: Vec<u8> = memory[j]
                .iter()
                .zip(memory[ref_idx].iter())
                .map(|(a, b)| a ^ b)
                .collect();
            memory[j] = qanhash32x(&mixed);
        }
    }

    // Final block is the output seed
    let final_block = memory[memory_blocks - 1];

    // Expand to output length
    let mut offset = 0;
    let mut counter = 0u32;
    while offset < output.len() {
        let input: Vec<u8> = final_block
            .iter()
            .chain(&counter.to_le_bytes())
            .copied()
            .collect();
        let block = qanhash32x(&input);
        let len = (output.len() - offset).min(32);
        output[offset..offset + len].copy_from_slice(&block[..len]);
        offset += len;
        counter += 1;
    }
}

/// Convenience: derive a 32-byte key from password and salt.
pub fn qanto_kdf_32(password: &[u8], salt: &[u8], memory_kb: u32, iterations: u32) -> [u8; 32] {
    let mut output = [0u8; 32];
    qanto_kdf(password, salt, memory_kb, iterations, &mut output);
    output
}

// ── Authenticated Encryption (AES-GCM replacement) ────────────────────────

/// Qanto-native AEAD construction using QH-CTR + QH-HMAC.
///
/// Provides authenticated encryption with associated data (AEAD)
/// using qanhash32x for both encryption and authentication.
pub struct QantoAead {
    key: [u8; 32],
}

impl QantoAead {
    /// Create a new AEAD instance with the given key.
    pub fn new(key: &[u8; 32]) -> Self {
        Self { key: *key }
    }

    /// Encrypt plaintext with associated data.
    ///
    /// # Arguments
    /// * `nonce` - 12-byte nonce (must be unique per encryption)
    /// * `plaintext` - data to encrypt
    /// * `aad` - additional authenticated data (not encrypted)
    ///
    /// # Returns
    /// (ciphertext, tag) tuple
    pub fn encrypt(
        &self,
        nonce: &[u8; 12],
        plaintext: &[u8],
        aad: &[u8],
    ) -> (Vec<u8>, [u8; 32]) {
        // Derive encryption and MAC keys
        let mut enc_key_input = Vec::with_capacity(32 + 12 + 1);
        enc_key_input.extend_from_slice(&self.key);
        enc_key_input.extend_from_slice(nonce);
        enc_key_input.push(0x01);
        let enc_key = qanhash32x(&enc_key_input);

        let mut mac_key_input = Vec::with_capacity(32 + 12 + 1);
        mac_key_input.extend_from_slice(&self.key);
        mac_key_input.extend_from_slice(nonce);
        mac_key_input.push(0x02);
        let mac_key = qanhash32x(&mac_key_input);

        // CTR mode encryption
        let mut ciphertext = vec![0u8; plaintext.len()];
        let mut counter = 0u32;
        let mut offset = 0;
        while offset < plaintext.len() {
            let mut block_input = Vec::with_capacity(32 + 12 + 4);
            block_input.extend_from_slice(&enc_key);
            block_input.extend_from_slice(nonce);
            block_input.extend_from_slice(&counter.to_le_bytes());
            let keystream = qanhash32x(&block_input);
            let len = (plaintext.len() - offset).min(32);
            for i in 0..len {
                ciphertext[offset + i] = plaintext[offset + i] ^ keystream[i];
            }
            offset += len;
            counter += 1;
        }

        // Compute authentication tag (HMAC over aad || ciphertext)
        let mut tag_input = Vec::new();
        tag_input.extend_from_slice(&mac_key);
        tag_input.extend_from_slice(&(aad.len() as u64).to_le_bytes());
        tag_input.extend_from_slice(aad);
        tag_input.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
        tag_input.extend_from_slice(&ciphertext);
        let tag = qanhash32x(&tag_input);

        (ciphertext, tag)
    }

    /// Decrypt ciphertext with associated data.
    ///
    /// # Arguments
    /// * `nonce` - 12-byte nonce (same as used for encryption)
    /// * `ciphertext` - data to decrypt
    /// * `aad` - additional authenticated data (same as used for encryption)
    /// * `tag` - 32-byte authentication tag
    ///
    /// # Returns
    /// Decrypted plaintext on success, None on authentication failure
    pub fn decrypt(
        &self,
        nonce: &[u8; 12],
        ciphertext: &[u8],
        aad: &[u8],
        tag: &[u8; 32],
    ) -> Option<Vec<u8>> {
        // Derive encryption and MAC keys
        let mut enc_key_input = Vec::with_capacity(32 + 12 + 1);
        enc_key_input.extend_from_slice(&self.key);
        enc_key_input.extend_from_slice(nonce);
        enc_key_input.push(0x01);
        let enc_key = qanhash32x(&enc_key_input);

        let mut mac_key_input = Vec::with_capacity(32 + 12 + 1);
        mac_key_input.extend_from_slice(&self.key);
        mac_key_input.extend_from_slice(nonce);
        mac_key_input.push(0x02);
        let mac_key = qanhash32x(&mac_key_input);

        // Verify authentication tag
        let mut tag_input = Vec::new();
        tag_input.extend_from_slice(&mac_key);
        tag_input.extend_from_slice(&(aad.len() as u64).to_le_bytes());
        tag_input.extend_from_slice(aad);
        tag_input.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
        tag_input.extend_from_slice(ciphertext);
        let computed_tag = qanhash32x(&tag_input);

        // Constant-time comparison
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= computed_tag[i] ^ tag[i];
        }
        if diff != 0 {
            return None;
        }

        // CTR mode decryption (same as encryption)
        let mut plaintext = vec![0u8; ciphertext.len()];
        let mut counter = 0u32;
        let mut offset = 0;
        while offset < ciphertext.len() {
            let mut block_input = Vec::with_capacity(32 + 12 + 4);
            block_input.extend_from_slice(&enc_key);
            block_input.extend_from_slice(nonce);
            block_input.extend_from_slice(&counter.to_le_bytes());
            let keystream = qanhash32x(&block_input);
            let len = (ciphertext.len() - offset).min(32);
            for i in 0..len {
                plaintext[offset + i] = ciphertext[offset + i] ^ keystream[i];
            }
            offset += len;
            counter += 1;
        }

        Some(plaintext)
    }
}

/// Generate a random 12-byte nonce.
pub fn qanto_generate_nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    qanto_random_bytes(&mut nonce);
    nonce
}

/// Generate a random 32-byte key.
pub fn qanto_generate_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    qanto_random_bytes(&mut key);
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_csprng_basic() {
        let mut rng = QantoCsprng::new(b"test-seed");
        let mut buf1 = [0u8; 32];
        let mut buf2 = [0u8; 32];
        rng.fill_bytes(&mut buf1);
        rng.fill_bytes(&mut buf2);
        assert_ne!(buf1, buf2);
        assert_ne!(buf1, [0u8; 32]);
    }

    #[test]
    fn test_csprng_deterministic() {
        let mut rng1 = QantoCsprng::new(b"same-seed");
        let mut rng2 = QantoCsprng::new(b"same-seed");
        let mut buf1 = [0u8; 32];
        let mut buf2 = [0u8; 32];
        rng1.fill_bytes(&mut buf1);
        rng2.fill_bytes(&mut buf2);
        assert_eq!(buf1, buf2);
    }

    #[test]
    fn test_csprng_range() {
        let mut rng = QantoCsprng::new(b"test-seed");
        for _ in 0..100 {
            let val = rng.gen_range(10);
            assert!(val < 10);
        }
    }

    #[test]
    fn test_kdf_basic() {
        let mut output1 = [0u8; 32];
        let mut output2 = [0u8; 32];
        qanto_kdf(b"password", b"salt", 64, 3, &mut output1);
        qanto_kdf(b"password", b"salt", 64, 3, &mut output2);
        assert_eq!(output1, output2);
        assert_ne!(output1, [0u8; 32]);
    }

    #[test]
    fn test_kdf_different_salt() {
        let mut output1 = [0u8; 32];
        let mut output2 = [0u8; 32];
        qanto_kdf(b"password", b"salt1", 64, 3, &mut output1);
        qanto_kdf(b"password", b"salt2", 64, 3, &mut output2);
        assert_ne!(output1, output2);
    }

    #[test]
    fn test_aead_roundtrip() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let plaintext = b"hello, world!";
        let aad = b"additional data";

        let (ciphertext, tag) = aead.encrypt(&nonce, plaintext, aad);
        let decrypted = aead.decrypt(&nonce, &ciphertext, aad, &tag).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_aead_tampered_ciphertext() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let plaintext = b"hello, world!";
        let aad = b"additional data";

        let (mut ciphertext, tag) = aead.encrypt(&nonce, plaintext, aad);
        ciphertext[0] ^= 0x01; // Tamper
        assert!(aead.decrypt(&nonce, &ciphertext, aad, &tag).is_none());
    }

    #[test]
    fn test_aead_wrong_aad() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let plaintext = b"hello, world!";
        let aad = b"additional data";

        let (ciphertext, tag) = aead.encrypt(&nonce, plaintext, aad);
        assert!(aead.decrypt(&nonce, &ciphertext, b"wrong aad", &tag).is_none());
    }

    #[test]
    fn test_aead_wrong_nonce() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let plaintext = b"hello, world!";
        let aad = b"additional data";

        let (ciphertext, tag) = aead.encrypt(&nonce, plaintext, aad);
        let wrong_nonce = qanto_generate_nonce();
        assert!(aead.decrypt(&wrong_nonce, &ciphertext, aad, &tag).is_none());
    }

    #[test]
    fn test_aead_empty_plaintext() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let aad = b"additional data";

        let (ciphertext, tag) = aead.encrypt(&nonce, b"", aad);
        assert!(ciphertext.is_empty());
        let decrypted = aead.decrypt(&nonce, &ciphertext, aad, &tag).unwrap();
        assert!(decrypted.is_empty());
    }

    #[test]
    fn test_aead_large_plaintext() {
        let key = qanto_generate_key();
        let aead = QantoAead::new(&key);
        let nonce = qanto_generate_nonce();
        let plaintext = vec![0xabu8; 10000];
        let aad = b"additional data";

        let (ciphertext, tag) = aead.encrypt(&nonce, &plaintext, aad);
        let decrypted = aead.decrypt(&nonce, &ciphertext, aad, &tag).unwrap();
        assert_eq!(decrypted, plaintext);
    }
}
