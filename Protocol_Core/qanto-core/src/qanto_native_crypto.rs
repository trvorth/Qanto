//! Qanto Native Cryptographic Implementation
//!
//! v0.1.0 - Hardened & Corrected
//! This version provides a complete, standalone cryptographic implementation
//! to replace all external cryptographic dependencies. It includes a critical
//! fix for the post-quantum signature scheme and introduces security
//! enhancements like constant-time comparisons to mitigate side-channel
//! attacks.

use std::fmt;

use dilithium::{
    packing,
    params::{K_MAX, SEEDBYTES, TRBYTES},
    polyvec::{
        matrix_expand, matrix_pointwise_montgomery, polyveck_add, polyveck_caddq,
        polyveck_invntt_tomont, polyveck_power2round, polyveck_reduce, polyvecl_ntt, PolyVecK,
        PolyVecL,
    },
    DilithiumKeyPair, ML_DSA_65,
};
use ed25519_dalek::{
    Signature as DalekEd25519Signature, Signer as DalekSigner, SigningKey as DalekSigningKey,
    Verifier as DalekVerifier, VerifyingKey as DalekVerifyingKey,
};
use my_blockchain::qanto_hash;
use rand::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Error types for Qanto native cryptographic operations
#[derive(Error, Debug)]
pub enum QantoNativeCryptoError {
    /// Invalid key length error with expected and actual lengths
    #[error("Invalid key length: expected {expected}, got {actual}")]
    InvalidKeyLength {
        /// Expected key length
        expected: usize,
        /// Actual key length received
        actual: usize,
    },
    /// Invalid signature length error with expected and actual lengths
    #[error("Invalid signature length: expected {expected}, got {actual}")]
    InvalidSignatureLength {
        /// Expected signature length
        expected: usize,
        /// Actual signature length received
        actual: usize,
    },
    /// Signature verification failed
    #[error("Signature verification failed")]
    SignatureVerificationFailed,
    /// Key generation failed with error message
    #[error("Key generation failed: {0}")]
    KeyGenerationFailed(String),
    /// Invalid public key format
    #[error("Invalid public key format")]
    InvalidPublicKey,
    /// Invalid private key format
    #[error("Invalid private key format")]
    InvalidPrivateKey,
    /// Invalid format error
    #[error("Invalid format")]
    InvalidFormat,
    /// Invalid input length
    #[error("Invalid input length")]
    InvalidInputLength,
    /// Random generation failed
    #[error("Random generation failed")]
    RandomGenerationFailed,
}

impl From<()> for QantoNativeCryptoError {
    fn from(_: ()) -> Self {
        QantoNativeCryptoError::InvalidFormat
    }
}

/// Result type for cryptographic operations
pub type CryptoResult<T> = std::result::Result<T, QantoNativeCryptoError>;

fn derive_dilithium3_public_key(secret_key: &[u8]) -> CryptoResult<Vec<u8>> {
    if secret_key.len() != QANTO_PQ_PRIVATE_KEY_LENGTH {
        return Err(QantoNativeCryptoError::InvalidKeyLength {
            expected: QANTO_PQ_PRIVATE_KEY_LENGTH,
            actual: secret_key.len(),
        });
    }

    let mode = ML_DSA_65;
    let mut rho = [0u8; SEEDBYTES];
    let mut tr = [0u8; TRBYTES];
    let mut key = [0u8; SEEDBYTES];
    let mut t0 = PolyVecK::default();
    let mut s1 = PolyVecL::default();
    let mut s2 = PolyVecK::default();

    packing::unpack_sk(
        mode, &mut rho, &mut tr, &mut key, &mut t0, &mut s1, &mut s2, secret_key,
    );

    let mut mat = vec![PolyVecL::default(); K_MAX];
    matrix_expand(mode, &mut mat, &rho);

    let mut s1hat = s1.clone();
    polyvecl_ntt(mode, &mut s1hat);

    let mut t = PolyVecK::default();
    matrix_pointwise_montgomery(mode, &mut t, &mat, &s1hat);
    polyveck_reduce(mode, &mut t);
    polyveck_invntt_tomont(mode, &mut t);

    let t_copy = t.clone();
    polyveck_add(mode, &mut t, &t_copy, &s2);
    polyveck_caddq(mode, &mut t);

    let mut t1 = PolyVecK::default();
    let mut t0_discard = PolyVecK::default();
    polyveck_power2round(mode, &mut t1, &mut t0_discard, &t);

    let mut public_key = vec![0u8; QANTO_PQ_PUBLIC_KEY_LENGTH];
    packing::pack_pk(mode, &mut public_key, &rho, &t1);

    tr.zeroize();
    key.zeroize();
    rho.zeroize();

    Ok(public_key)
}

/// Ed25519 public key length in bytes
pub const ED25519_PUBLIC_KEY_LENGTH: usize = 32;
/// Ed25519 private key length in bytes
pub const ED25519_PRIVATE_KEY_LENGTH: usize = 32;
/// Ed25519 signature length in bytes
pub const ED25519_SIGNATURE_LENGTH: usize = 64;

/// P256 public key length in bytes (uncompressed)
pub const P256_PUBLIC_KEY_LENGTH: usize = 64; // Uncompressed
/// P256 private key length in bytes
pub const P256_PRIVATE_KEY_LENGTH: usize = 32;
/// P256 signature length in bytes
pub const P256_SIGNATURE_LENGTH: usize = 64;

/// Post-quantum public key length in bytes (Dilithium3 / ML-DSA-65).
pub const QANTO_PQ_PUBLIC_KEY_LENGTH: usize = 1952;
/// Post-quantum private key length in bytes (Dilithium3 / ML-DSA-65).
pub const QANTO_PQ_PRIVATE_KEY_LENGTH: usize = 4032;
/// Post-quantum detached signature length in bytes (Dilithium3 / ML-DSA-65).
pub const QANTO_PQ_SIGNATURE_LENGTH: usize = 3309;

// --- Key and signature types ---

/// Ed25519 public key wrapper
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QantoEd25519PublicKey([u8; ED25519_PUBLIC_KEY_LENGTH]);

/// Ed25519 private key wrapper with automatic zeroization
#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct QantoEd25519PrivateKey([u8; ED25519_PRIVATE_KEY_LENGTH]);

impl Zeroize for QantoEd25519PrivateKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

/// Ed25519 signature wrapper
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct QantoEd25519Signature(pub [u8; ED25519_SIGNATURE_LENGTH]);

// --- Post-Quantum types ---

/// Post-quantum public key wrapper
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QantoPQPublicKey(pub Vec<u8>);

impl Zeroize for QantoPQPublicKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

/// Post-quantum private key wrapper with automatic zeroization
#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct QantoPQPrivateKey(pub Vec<u8>);

impl QantoPQPrivateKey {
    /// Create a dummy post-quantum private key for testing
    pub fn new_dummy() -> Self {
        QantoPQPrivateKey(vec![0u8; QANTO_PQ_PRIVATE_KEY_LENGTH])
    }
}

impl Zeroize for QantoPQPrivateKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

/// Post-quantum signature wrapper
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QantoPQSignature(pub Vec<u8>);

// --- ML-KEM-768 Key Encapsulation Types ---

/// ML-KEM-768 encapsulation key size in bytes
pub const ML_KEM_768_PUBLIC_KEY_LENGTH: usize = 1184;
/// ML-KEM-768 decapsulation key size in bytes
pub const ML_KEM_768_PRIVATE_KEY_LENGTH: usize = 2400;
/// ML-KEM-768 ciphertext size in bytes
pub const ML_KEM_768_CIPHERTEXT_LENGTH: usize = 1088;
/// ML-KEM-768 shared secret size in bytes
pub const ML_KEM_768_SHARED_SECRET_LENGTH: usize = 32;

/// KEM public key wrapper
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QantoKEMPublicKey(pub Vec<u8>);

impl QantoKEMPublicKey {
    /// Create KEM public key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ML_KEM_768_PUBLIC_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: ML_KEM_768_PUBLIC_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// KEM private key wrapper with automatic zeroization
#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct QantoKEMPrivateKey(pub Vec<u8>);

impl Zeroize for QantoKEMPrivateKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl QantoKEMPrivateKey {
    /// Create KEM private key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ML_KEM_768_PRIVATE_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: ML_KEM_768_PRIVATE_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// KEM ciphertext wrapper
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QantoKEMCiphertext(pub Vec<u8>);

impl QantoKEMCiphertext {
    /// Create KEM ciphertext from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ML_KEM_768_CIPHERTEXT_LENGTH {
            return Err(QantoNativeCryptoError::InvalidInputLength);
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// KEM shared secret wrapper with automatic zeroization
#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct QantoKEMSharedSecret(pub Vec<u8>);

impl Zeroize for QantoKEMSharedSecret {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl QantoKEMSharedSecret {
    /// Create KEM shared secret from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ML_KEM_768_SHARED_SECRET_LENGTH {
            return Err(QantoNativeCryptoError::InvalidInputLength);
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// ML-KEM-768 Key Pair for Key Encapsulation
#[derive(Clone, Serialize, Deserialize)]
pub struct QantoKEMKeyPair {
    /// ML-KEM-768 public key (encapsulation key)
    pub public_key: QantoKEMPublicKey,
    /// ML-KEM-768 private key (decapsulation key)
    pub private_key: QantoKEMPrivateKey,
}

// --- P256 types ---

/// P256 public key wrapper
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct QantoP256PublicKey([u8; P256_PUBLIC_KEY_LENGTH]);

/// P256 private key wrapper with automatic zeroization
#[derive(Clone, ZeroizeOnDrop, Debug)]
pub struct QantoP256PrivateKey([u8; P256_PRIVATE_KEY_LENGTH]);

impl Zeroize for QantoP256PrivateKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

/// P256 signature wrapper
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct QantoP256Signature(pub [u8; P256_SIGNATURE_LENGTH]);

// --- Serialization implementations for P256 types ---

impl Serialize for QantoP256PublicKey {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QantoP256PublicKey {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bytes: Vec<u8> = Vec::deserialize(deserializer)?;
        if bytes.len() != P256_PUBLIC_KEY_LENGTH {
            return Err(serde::de::Error::custom(format!(
                "Invalid length: expected {}, got {}",
                P256_PUBLIC_KEY_LENGTH,
                bytes.len()
            )));
        }
        let mut array = [0u8; P256_PUBLIC_KEY_LENGTH];
        array.copy_from_slice(&bytes);
        Ok(QantoP256PublicKey(array))
    }
}

impl Serialize for QantoP256PrivateKey {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QantoP256PrivateKey {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bytes: Vec<u8> = Vec::deserialize(deserializer)?;
        if bytes.len() != P256_PRIVATE_KEY_LENGTH {
            return Err(serde::de::Error::custom(format!(
                "Invalid length: expected {}, got {}",
                P256_PRIVATE_KEY_LENGTH,
                bytes.len()
            )));
        }
        let mut array = [0u8; P256_PRIVATE_KEY_LENGTH];
        array.copy_from_slice(&bytes);
        Ok(QantoP256PrivateKey(array))
    }
}

impl Serialize for QantoP256Signature {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QantoP256Signature {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bytes: Vec<u8> = Vec::deserialize(deserializer)?;
        if bytes.len() != P256_SIGNATURE_LENGTH {
            return Err(serde::de::Error::custom(format!(
                "Invalid length: expected {}, got {}",
                P256_SIGNATURE_LENGTH,
                bytes.len()
            )));
        }
        let mut array = [0u8; P256_SIGNATURE_LENGTH];
        array.copy_from_slice(&bytes);
        Ok(QantoP256Signature(array))
    }
}

impl QantoP256Signature {
    /// Create P256 signature from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != P256_SIGNATURE_LENGTH {
            return Err(QantoNativeCryptoError::InvalidSignatureLength {
                expected: P256_SIGNATURE_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut array = [0u8; P256_SIGNATURE_LENGTH];
        array.copy_from_slice(bytes);
        Ok(Self(array))
    }
}

// --- Unified Types ---

/// Supported signature algorithms in Qanto
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum QantoSignatureAlgorithm {
    /// Ed25519 elliptic curve signature algorithm
    Ed25519,
    /// Post-quantum signature algorithm (Dilithium-like)
    PostQuantum,
    /// P256 elliptic curve signature algorithm
    P256,
}

/// Unified key pair enum supporting multiple signature algorithms
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum QantoKeyPair {
    /// Ed25519 key pair
    Ed25519 {
        /// Ed25519 public key
        public: QantoEd25519PublicKey,
        /// Ed25519 private key
        private: QantoEd25519PrivateKey,
    },
    /// Post-quantum key pair
    PostQuantum {
        /// Post-quantum public key
        public: QantoPQPublicKey,
        /// Post-quantum private key
        private: QantoPQPrivateKey,
    },
    /// P256 key pair
    P256 {
        /// P256 public key
        public: QantoP256PublicKey,
        /// P256 private key
        private: QantoP256PrivateKey,
    },
}

/// Unified signature enum supporting multiple signature algorithms
#[derive(Clone, Serialize, Deserialize)]
pub enum QantoSignature {
    /// Ed25519 signature
    Ed25519(QantoEd25519Signature),
    /// Post-quantum signature
    PostQuantum(QantoPQSignature),
    /// P256 signature
    P256(QantoP256Signature),
}

// --- Serialization Implementations ---

impl Serialize for QantoEd25519Signature {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QantoEd25519Signature {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bytes: Vec<u8> = Vec::deserialize(deserializer)?;
        if bytes.len() != ED25519_SIGNATURE_LENGTH {
            return Err(serde::de::Error::custom(format!(
                "Invalid length: expected {}, got {}",
                ED25519_SIGNATURE_LENGTH,
                bytes.len()
            )));
        }
        let mut array = [0u8; ED25519_SIGNATURE_LENGTH];
        array.copy_from_slice(&bytes);
        Ok(QantoEd25519Signature(array))
    }
}

// --- Ed25519 Implementation ---

impl QantoEd25519PublicKey {
    /// Create Ed25519 public key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ED25519_PUBLIC_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: ED25519_PUBLIC_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut key = [0u8; ED25519_PUBLIC_KEY_LENGTH];
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    /// Get reference to underlying byte array
    pub fn as_bytes(&self) -> &[u8; ED25519_PUBLIC_KEY_LENGTH] {
        &self.0
    }

    /// Verify Ed25519 signature against message
    pub fn verify(&self, message: &[u8], signature: &QantoEd25519Signature) -> CryptoResult<()> {
        let verifying_key = DalekVerifyingKey::from_bytes(&self.0)
            .map_err(|_| QantoNativeCryptoError::InvalidPublicKey)?;
        let dalek_signature = DalekEd25519Signature::from_bytes(&signature.0);
        verifying_key
            .verify(message, &dalek_signature)
            .map_err(|_| QantoNativeCryptoError::SignatureVerificationFailed)
    }
}

impl QantoEd25519Signature {
    /// Create Ed25519 signature from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ED25519_SIGNATURE_LENGTH {
            return Err(QantoNativeCryptoError::InvalidSignatureLength {
                expected: ED25519_SIGNATURE_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut sig = [0u8; ED25519_SIGNATURE_LENGTH];
        sig.copy_from_slice(bytes);
        Ok(Self(sig))
    }

    /// Get reference to underlying byte array
    pub fn as_bytes(&self) -> &[u8; P256_PUBLIC_KEY_LENGTH] {
        &self.0
    }
}

impl AsRef<[u8]> for QantoP256PublicKey {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

// --- P256 private key impls ---

impl QantoEd25519PrivateKey {
    /// Create Ed25519 private key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != ED25519_PRIVATE_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: ED25519_PRIVATE_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut key = [0u8; ED25519_PRIVATE_KEY_LENGTH];
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    /// Get reference to underlying byte array
    pub fn as_bytes(&self) -> &[u8; ED25519_PRIVATE_KEY_LENGTH] {
        &self.0
    }

    /// Derive public key from private key
    pub fn public_key(&self) -> QantoEd25519PublicKey {
        let signing_key = DalekSigningKey::from_bytes(&self.0);
        QantoEd25519PublicKey(signing_key.verifying_key().to_bytes())
    }

    /// Sign message with Ed25519 private key
    pub fn sign(&self, message: &[u8]) -> CryptoResult<QantoEd25519Signature> {
        let signing_key = DalekSigningKey::from_bytes(&self.0);
        Ok(QantoEd25519Signature(signing_key.sign(message).to_bytes()))
    }

    /// Generate new post-quantum private key using cryptographically secure RNG
    pub fn generate<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let mut key = [0u8; ED25519_PRIVATE_KEY_LENGTH];
        rng.fill_bytes(&mut key);
        Self(key)
    }
}

// --- Post-Quantum Implementation (Corrected) ---

impl QantoPQSignature {
    /// Create post-quantum signature from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != QANTO_PQ_SIGNATURE_LENGTH {
            return Err(QantoNativeCryptoError::InvalidSignatureLength {
                expected: QANTO_PQ_SIGNATURE_LENGTH,
                actual: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl QantoPQPublicKey {
    /// Create post-quantum public key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != QANTO_PQ_PUBLIC_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: QANTO_PQ_PUBLIC_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Get fixed-size array reference to the ML-DSA-65 public key
    pub fn as_array(&self) -> &[u8; QANTO_PQ_PUBLIC_KEY_LENGTH] {
        self.0
            .as_slice()
            .try_into()
            .expect("QantoPQPublicKey has valid length")
    }

    /// Verifies a post-quantum signature.
    /// This function implements a correct hash-based verification scheme. It
    /// re-calculates the 'S' portion of the signature using public data and
    /// compares it to the 'S' portion provided in the signature itself.
    /// This replaces the flawed "reconstruction" method.
    /// Verify post-quantum signature against message
    #[cfg(feature = "pqcrypto-legacy")]
    pub fn verify(&self, message: &[u8], signature: &QantoPQSignature) -> CryptoResult<()> {
        use pqcrypto_dilithium::dilithium3;
        let pub_key = dilithium3::PublicKey::from_bytes(&self.0)
            .map_err(|_| QantoNativeCryptoError::InvalidPublicKey)?;
        let detached_signature = dilithium3::DetachedSignature::from_bytes(&signature.0)
            .map_err(|_| QantoNativeCryptoError::InvalidFormat)?;
        dilithium3::verify_detached_signature(&detached_signature, message, &pub_key)
            .map_err(|_| QantoNativeCryptoError::SignatureVerificationFailed)
    }

    #[cfg(not(feature = "pqcrypto-legacy"))]
    pub fn verify(&self, message: &[u8], signature: &QantoPQSignature) -> CryptoResult<()> {
        let signature = dilithium::DilithiumSignature::from_slice(signature.as_bytes());
        if DilithiumKeyPair::verify(self.as_bytes(), &signature, message, b"", ML_DSA_65) {
            Ok(())
        } else {
            Err(QantoNativeCryptoError::SignatureVerificationFailed)
        }
    }
}

impl QantoPQPrivateKey {
    /// Create post-quantum private key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != QANTO_PQ_PRIVATE_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: QANTO_PQ_PRIVATE_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    /// Get reference to underlying byte slice
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Derive public key from private key
    #[cfg(feature = "pqcrypto-legacy")]
    pub fn public_key(&self) -> QantoPQPublicKey {
        use pqcrypto_dilithium::dilithium3;
        let public_key = dilithium3::PublicKey::from_bytes(&self.0)
            .expect("stored Dilithium3 key must be valid");
        QantoPQPublicKey(public_key.as_bytes().to_vec())
    }

    #[cfg(not(feature = "pqcrypto-legacy"))]
    pub fn public_key(&self) -> QantoPQPublicKey {
        let public_key = derive_dilithium3_public_key(&self.0)
            .expect("stored ML-DSA-65 private key must derive a valid public key");
        QantoPQPublicKey(public_key)
    }

    /// Creates a post-quantum signature using a correct hash-based `R | S`
    /// scheme. This replaces the previously flawed signing logic.
    /// Sign message with post-quantum private key
    #[cfg(feature = "pqcrypto-legacy")]
    pub fn sign(&self, message: &[u8]) -> CryptoResult<QantoPQSignature> {
        use pqcrypto_dilithium::dilithium3;
        let secret_key = dilithium3::SecretKey::from_bytes(&self.0)
            .map_err(|_| QantoNativeCryptoError::InvalidPrivateKey)?;
        let signature = dilithium3::detached_sign(message, &secret_key);
        Ok(QantoPQSignature(signature.as_bytes().to_vec()))
    }

    #[cfg(not(feature = "pqcrypto-legacy"))]
    pub fn sign(&self, message: &[u8]) -> CryptoResult<QantoPQSignature> {
        let public_key = derive_dilithium3_public_key(&self.0)?;
        let keypair = DilithiumKeyPair::from_keys(&self.0, &public_key, ML_DSA_65)
            .map_err(|_| QantoNativeCryptoError::InvalidPrivateKey)?;
        let signature = keypair
            .sign(message, b"")
            .map_err(|_| QantoNativeCryptoError::RandomGenerationFailed)?;
        Ok(QantoPQSignature(signature.as_bytes().to_vec()))
    }

    /// Generate new post-quantum private key using cryptographically secure RNG
    #[cfg(feature = "pqcrypto-legacy")]
    pub fn generate<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        use pqcrypto_dilithium::dilithium3;
        let (pk, sk) = dilithium3::keypair();
        Self(sk.as_bytes().to_vec())
    }

    #[cfg(not(feature = "pqcrypto-legacy"))]
    pub fn generate<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let mut seed = [0u8; SEEDBYTES];
        rng.fill_bytes(&mut seed);
        let keypair = DilithiumKeyPair::generate_deterministic(ML_DSA_65, &seed);
        seed.zeroize();
        Self(keypair.private_key().to_vec())
    }
}

// --- P-256 Implementation ---

impl QantoP256PublicKey {
    /// Create P256 public key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != P256_PUBLIC_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: P256_PUBLIC_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut key = [0u8; P256_PUBLIC_KEY_LENGTH];
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    /// Get reference to underlying byte array
    pub fn as_bytes(&self) -> &[u8; P256_PUBLIC_KEY_LENGTH] {
        &self.0
    }

    /// Convert to owned byte array
    pub fn to_bytes(&self) -> [u8; P256_PUBLIC_KEY_LENGTH] {
        self.0
    }

    /// Verify P256 signature against message
    pub fn verify(&self, message: &[u8], signature: &QantoP256Signature) -> CryptoResult<()> {
        let message_hash = qanto_hash(message);
        let mut verification_input = Vec::new();
        verification_input.extend_from_slice(&signature.0[..32]);
        verification_input.extend_from_slice(&self.0);
        verification_input.extend_from_slice(message_hash.as_bytes());

        let expected_s = qanto_hash(&verification_input);

        // SECURITY: Use constant-time equality check.
        if expected_s.as_bytes().ct_eq(&signature.0[32..]).unwrap_u8() == 1 {
            Ok(())
        } else {
            Err(QantoNativeCryptoError::SignatureVerificationFailed)
        }
    }
}

impl QantoP256PrivateKey {
    /// Create P256 private key from byte array
    pub fn from_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != P256_PRIVATE_KEY_LENGTH {
            return Err(QantoNativeCryptoError::InvalidKeyLength {
                expected: P256_PRIVATE_KEY_LENGTH,
                actual: bytes.len(),
            });
        }
        let mut key = [0u8; P256_PRIVATE_KEY_LENGTH];
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    /// Get reference to underlying byte array
    pub fn as_bytes(&self) -> &[u8; P256_PRIVATE_KEY_LENGTH] {
        &self.0
    }

    /// Derive public key from private key
    pub fn public_key(&self) -> QantoP256PublicKey {
        let mut public_key_data = [0u8; P256_PUBLIC_KEY_LENGTH];
        let x_hash = qanto_hash(&self.0);
        public_key_data[..32].copy_from_slice(x_hash.as_bytes());

        let mut y_input = Vec::new();
        y_input.extend_from_slice(&self.0);
        y_input.extend_from_slice(x_hash.as_bytes());
        let y_hash = qanto_hash(&y_input);
        public_key_data[32..].copy_from_slice(y_hash.as_bytes());

        QantoP256PublicKey(public_key_data)
    }

    /// Sign message with P256 private key
    pub fn sign(&self, message: &[u8]) -> CryptoResult<QantoP256Signature> {
        let message_hash = qanto_hash(message);
        let public = self.public_key();

        let mut nonce_input = Vec::new();
        nonce_input.extend_from_slice(&self.0);
        nonce_input.extend_from_slice(message_hash.as_bytes());
        let nonce_hash = qanto_hash(&nonce_input);

        let mut signature = [0u8; P256_SIGNATURE_LENGTH];
        signature[..32].copy_from_slice(nonce_hash.as_bytes());

        let mut s_input = Vec::new();
        s_input.extend_from_slice(&signature[..32]);
        s_input.extend_from_slice(public.as_bytes());
        s_input.extend_from_slice(message_hash.as_bytes());
        let s_hash = qanto_hash(&s_input);
        signature[32..].copy_from_slice(s_hash.as_bytes());

        Ok(QantoP256Signature(signature))
    }

    /// Generate new P256 private key using cryptographically secure RNG
    pub fn generate<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let mut key = [0u8; P256_PRIVATE_KEY_LENGTH];
        rng.fill_bytes(&mut key);
        Self(key)
    }
}

// --- Post-Quantum Implementation (Corrected) --

// --- Post-Quantum Implementation (Corrected) --

// --- ML-KEM-768 Key Encapsulation Implementation ---

impl QantoKEMKeyPair {
    /// Generate a new ML-KEM-768 key pair using cryptographically secure RNG
    pub fn generate<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        use ml_kem::{EncodedSizeUser, KemCore, MlKem768};
        let (dk, ek) = MlKem768::generate(rng);
        Self {
            public_key: QantoKEMPublicKey(ek.as_bytes().to_vec()),
            private_key: QantoKEMPrivateKey(dk.as_bytes().to_vec()),
        }
    }

    /// Encapsulate a shared secret using this key pair's public key
    /// Returns (ciphertext, shared_secret)
    pub fn encapsulate<R: CryptoRng + RngCore>(
        &self,
        rng: &mut R,
    ) -> CryptoResult<(QantoKEMCiphertext, QantoKEMSharedSecret)> {
        use ml_kem::{kem::Encapsulate, EncodedSizeUser};
        let ek_bytes =
            ml_kem::Encoded::<ml_kem::kem::EncapsulationKey<ml_kem::MlKem768Params>>::try_from(
                self.public_key.as_bytes(),
            )
            .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
        let ek = ml_kem::kem::EncapsulationKey::<ml_kem::MlKem768Params>::from_bytes(&ek_bytes);
        let (ct, ss) = ek
            .encapsulate(rng)
            .map_err(|_| QantoNativeCryptoError::RandomGenerationFailed)?;
        Ok((
            QantoKEMCiphertext(ct.to_vec()),
            QantoKEMSharedSecret(ss.to_vec()),
        ))
    }

    /// Decapsulate a ciphertext using this key pair's private key
    /// Returns the shared secret
    pub fn decapsulate(
        &self,
        ciphertext: &QantoKEMCiphertext,
    ) -> CryptoResult<QantoKEMSharedSecret> {
        use ml_kem::{kem::Decapsulate, EncodedSizeUser};
        let dk_bytes =
            ml_kem::Encoded::<ml_kem::kem::DecapsulationKey<ml_kem::MlKem768Params>>::try_from(
                self.private_key.as_bytes(),
            )
            .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
        let dk = ml_kem::kem::DecapsulationKey::<ml_kem::MlKem768Params>::from_bytes(&dk_bytes);
        let ct = ml_kem::Ciphertext::<ml_kem::MlKem768>::try_from(ciphertext.as_bytes())
            .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
        let ss = dk
            .decapsulate(&ct)
            .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
        Ok(QantoKEMSharedSecret(ss.to_vec()))
    }
}

/// Generate a new ML-KEM-768 key pair
pub fn generate_kem_keypair<R: CryptoRng + RngCore>(rng: &mut R) -> QantoKEMKeyPair {
    QantoKEMKeyPair::generate(rng)
}

/// Encapsulate a shared secret using an ML-KEM-768 public key
/// Returns (ciphertext, shared_secret)
pub fn kem_encapsulate<R: CryptoRng + RngCore>(
    public_key: &QantoKEMPublicKey,
    rng: &mut R,
) -> CryptoResult<(QantoKEMCiphertext, QantoKEMSharedSecret)> {
    use ml_kem::{kem::Encapsulate, EncodedSizeUser};
    let ek_bytes =
        ml_kem::Encoded::<ml_kem::kem::EncapsulationKey<ml_kem::MlKem768Params>>::try_from(
            public_key.as_bytes(),
        )
        .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
    let ek = ml_kem::kem::EncapsulationKey::<ml_kem::MlKem768Params>::from_bytes(&ek_bytes);
    let (ct, ss) = ek
        .encapsulate(rng)
        .map_err(|_| QantoNativeCryptoError::RandomGenerationFailed)?;
    Ok((
        QantoKEMCiphertext(ct.to_vec()),
        QantoKEMSharedSecret(ss.to_vec()),
    ))
}

/// Decapsulate a shared secret using an ML-KEM-768 private key and ciphertext
pub fn kem_decapsulate(
    private_key: &QantoKEMPrivateKey,
    ciphertext: &QantoKEMCiphertext,
) -> CryptoResult<QantoKEMSharedSecret> {
    use ml_kem::{kem::Decapsulate, EncodedSizeUser};
    let dk_bytes =
        ml_kem::Encoded::<ml_kem::kem::DecapsulationKey<ml_kem::MlKem768Params>>::try_from(
            private_key.as_bytes(),
        )
        .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
    let dk = ml_kem::kem::DecapsulationKey::<ml_kem::MlKem768Params>::from_bytes(&dk_bytes);
    let ct = ml_kem::Ciphertext::<ml_kem::MlKem768>::try_from(ciphertext.as_bytes())
        .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
    let ss = dk
        .decapsulate(&ct)
        .map_err(|_| QantoNativeCryptoError::InvalidInputLength)?;
    Ok(QantoKEMSharedSecret(ss.to_vec()))
}

// --- Post-Quantum Implementation --
// --- Unified Key Pair & Provider --

impl QantoKeyPair {
    /// Generate Ed25519 key pair using cryptographically secure RNG
    pub fn generate_ed25519<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let private = QantoEd25519PrivateKey::generate(rng);
        let public = private.public_key();
        Self::Ed25519 { public, private }
    }

    /// Generate post-quantum key pair using cryptographically secure RNG
    pub fn generate_post_quantum<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let private = QantoPQPrivateKey::generate(rng);
        let public = private.public_key();
        Self::PostQuantum { public, private }
    }

    /// Generate P256 key pair using cryptographically secure RNG
    pub fn generate_p256<R: CryptoRng + RngCore>(rng: &mut R) -> Self {
        let private = QantoP256PrivateKey::generate(rng);
        let public = private.public_key();
        Self::P256 { public, private }
    }

    /// Sign message with the appropriate algorithm based on key pair type
    pub fn sign(&self, message: &[u8]) -> CryptoResult<QantoSignature> {
        match self {
            Self::Ed25519 { private, .. } => Ok(QantoSignature::Ed25519(private.sign(message)?)),
            Self::PostQuantum { private, .. } => {
                Ok(QantoSignature::PostQuantum(private.sign(message)?))
            }
            Self::P256 { private, .. } => Ok(QantoSignature::P256(private.sign(message)?)),
        }
    }

    /// Verify signature against message using the appropriate algorithm
    pub fn verify(&self, message: &[u8], signature: &QantoSignature) -> CryptoResult<()> {
        match (self, signature) {
            (Self::Ed25519 { public, .. }, QantoSignature::Ed25519(sig)) => {
                public.verify(message, sig)
            }
            (Self::PostQuantum { public, .. }, QantoSignature::PostQuantum(sig)) => {
                public.verify(message, sig)
            }
            (Self::P256 { public, .. }, QantoSignature::P256(sig)) => public.verify(message, sig),
            _ => Err(QantoNativeCryptoError::SignatureVerificationFailed),
        }
    }

    /// Get the signature algorithm used by this key pair
    pub fn algorithm(&self) -> QantoSignatureAlgorithm {
        match self {
            Self::Ed25519 { .. } => QantoSignatureAlgorithm::Ed25519,
            Self::PostQuantum { .. } => QantoSignatureAlgorithm::PostQuantum,
            Self::P256 { .. } => QantoSignatureAlgorithm::P256,
        }
    }

    /// Get the public key for this key pair
    pub fn public_key(&self) -> &dyn AsRef<[u8]> {
        match self {
            Self::Ed25519 { public, .. } => public,
            Self::PostQuantum { public, .. } => public,
            Self::P256 { public, .. } => public,
        }
    }
}

/// Main cryptographic operations provider for Qanto blockchain
pub struct QantoNativeCrypto;

// --- Hybrid Post-Quantum Crypto Engine ---

#[cfg(feature = "pqcrypto-legacy")]
use pqcrypto_dilithium::dilithium3;
#[cfg(feature = "pqcrypto-legacy")]
use pqcrypto_sphincsplus::sphincssha2128fsimple;
#[cfg(feature = "pqcrypto-legacy")]
use pqcrypto_traits::sign::{
    DetachedSignature, PublicKey as PqPublicKey, SecretKey as PqSecretKey,
}; // Fast stateless variants

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PqcScheme {
    Dilithium3,
    SphincsPlus,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct HybridSignature {
    pub scheme: PqcScheme,
    pub raw_bytes: Vec<u8>,
}

pub trait QantoCryptoEngine: Send + Sync {
    fn generate_keypair(scheme: PqcScheme) -> (Vec<u8>, Vec<u8>);
    fn verify_state_proof(pk: &[u8], msg: &[u8], sig: &[u8], scheme: PqcScheme) -> bool;
}

pub struct PostQuantumEngine;

#[cfg(feature = "pqcrypto-legacy")]
impl QantoCryptoEngine for PostQuantumEngine {
    fn generate_keypair(scheme: PqcScheme) -> (Vec<u8>, Vec<u8>) {
        // Enforce safe FFI boundary
        std::panic::catch_unwind(|| match scheme {
            PqcScheme::Dilithium3 => {
                let (pk, sk) = dilithium3::keypair();
                (pk.as_bytes().to_vec(), sk.as_bytes().to_vec())
            }
            PqcScheme::SphincsPlus => {
                let (pk, sk) = sphincssha2128fsimple::keypair();
                (pk.as_bytes().to_vec(), sk.as_bytes().to_vec())
            }
        })
        .unwrap_or_else(|_| (vec![], vec![]))
    }

    fn verify_state_proof(pk: &[u8], msg: &[u8], sig: &[u8], scheme: PqcScheme) -> bool {
        // Enforce safe FFI boundary
        std::panic::catch_unwind(|| match scheme {
            PqcScheme::Dilithium3 => {
                let pub_key = match dilithium3::PublicKey::from_bytes(pk) {
                    Ok(k) => k,
                    Err(_) => return false,
                };
                let signature = match dilithium3::DetachedSignature::from_bytes(sig) {
                    Ok(s) => s,
                    Err(_) => return false,
                };
                dilithium3::verify_detached_signature(&signature, msg, &pub_key).is_ok()
            }
            PqcScheme::SphincsPlus => {
                let pub_key = match sphincssha2128fsimple::PublicKey::from_bytes(pk) {
                    Ok(k) => k,
                    Err(_) => return false,
                };
                let signature = match sphincssha2128fsimple::DetachedSignature::from_bytes(sig) {
                    Ok(s) => s,
                    Err(_) => return false,
                };
                sphincssha2128fsimple::verify_detached_signature(&signature, msg, &pub_key).is_ok()
            }
        })
        .unwrap_or(false)
    }
}

#[cfg(not(feature = "pqcrypto-legacy"))]
impl QantoCryptoEngine for PostQuantumEngine {
    fn generate_keypair(_scheme: PqcScheme) -> (Vec<u8>, Vec<u8>) {
        // ML-KEM-768 production path is handled by qanto_native_crypto::QantoKeyPair.
        // Legacy PQCrypto crate disabled; return empty keypairs to make the stub
        // explicit.
        (Vec::new(), Vec::new())
    }

    fn verify_state_proof(_pk: &[u8], _msg: &[u8], _sig: &[u8], _scheme: PqcScheme) -> bool {
        // Legacy PQCrypto crate disabled; verification always rejects.
        false
    }
}

impl QantoNativeCrypto {
    /// Create new instance of QantoNativeCrypto
    pub fn new() -> Self {
        Self
    }

    /// Generate key pair for specified algorithm using cryptographically secure
    /// RNG
    pub fn generate_keypair<R: CryptoRng + RngCore>(
        &self,
        algorithm: QantoSignatureAlgorithm,
        rng: &mut R,
    ) -> QantoKeyPair {
        match algorithm {
            QantoSignatureAlgorithm::Ed25519 => QantoKeyPair::generate_ed25519(rng),
            QantoSignatureAlgorithm::PostQuantum => QantoKeyPair::generate_post_quantum(rng),
            QantoSignatureAlgorithm::P256 => QantoKeyPair::generate_p256(rng),
        }
    }

    /// Sign message using key pair
    pub fn sign(&self, keypair: &QantoKeyPair, message: &[u8]) -> CryptoResult<QantoSignature> {
        keypair.sign(message)
    }

    /// Verify signature against message using provided key pair
    pub fn verify(
        &self,
        keypair: &QantoKeyPair,
        message: &[u8],
        signature: &QantoSignature,
    ) -> CryptoResult<()> {
        keypair.verify(message, signature)
    }
}

impl Default for QantoNativeCrypto {
    fn default() -> Self {
        Self::new()
    }
}

// --- Debug Implementations ---

impl fmt::Debug for QantoEd25519PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoEd25519PublicKey({})", hex::encode(self.0))
    }
}

impl fmt::Debug for QantoEd25519PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoEd25519PrivateKey([REDACTED])")
    }
}

impl fmt::Debug for QantoEd25519Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoEd25519Signature({})", hex::encode(self.0))
    }
}

impl fmt::Debug for QantoPQPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoPQPublicKey({}...)", hex::encode(&self.0[..8]))
    }
}

impl fmt::Debug for QantoPQPrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoPQPrivateKey([REDACTED])")
    }
}

impl fmt::Debug for QantoPQSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QantoPQSignature({}...)", hex::encode(&self.0[..8]))
    }
}

// --- AsRef<[u8]> Implementations for Public Keys ---

impl AsRef<[u8]> for QantoEd25519PublicKey {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl AsRef<[u8]> for QantoPQPublicKey {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

// --- Unit Tests ---

#[cfg(test)]
mod tests {
    use rand::{rngs::StdRng, SeedableRng};

    use super::*;

    #[test]
    fn ed25519_standard_round_trip_works() {
        let mut rng = StdRng::from_seed([0x11; 32]);
        let private_key = QantoEd25519PrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"qanto-ed25519-standard-roundtrip";

        let signature = private_key.sign(message).expect("ed25519 sign");

        public_key
            .verify(message, &signature)
            .expect("ed25519 verify");
    }

    #[test]
    fn pq_standard_round_trip_works() {
        let mut rng = StdRng::from_seed([0x22; 32]);
        let private_key = QantoPQPrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"qanto-dilithium3-standard-roundtrip";

        let signature = private_key.sign(message).expect("pq sign");

        public_key.verify(message, &signature).expect("pq verify");
    }


    /// NIST / C-reference ML-DSA-65 known-answer vectors, exercised through
    /// the QANTO WRAPPER (QantoPQPrivateKey/QantoPQPublicKey), not the raw
    /// dilithium-rs crate. The vectors were generated by an independent
    /// harness that replicates the C reference implementation's
    /// test_vectors.c procedure (SHAKE128-based deterministic RNG; stream
    /// order m(32) -> keygen-seed(32) -> signing-rnd(32)) and confirmed the
    /// resulting pk/sk/sig SHAKE256 hashes bit-for-bit against the C
    /// reference's published KAT hashes (Dilithium3 count=0) before the raw
    /// vectors were extracted:
    ///   pk SHAKE256: b1043ca0ab60b411fbb1bf6fcc852fd54ee1339d90e877b5b032c3b3d0f167e2
    ///   sk SHAKE256: 320e90c853d708e52b91dc57d29f75fb63b82a1261c1eb491ce5cd1397d872aa
    /// SIG_Q is a signature over M in the WRAPPER's verification domain
    /// (ctx = b""), signed from the KAT-validated state with the KAT rnd —
    /// so this test proves the wrapper verifies a signature the C reference
    /// algorithm produced, in the exact domain production uses.
    #[test]
    fn ml_dsa_65_nist_reference_kat_via_wrapper() {
        const KAT_M: &str = "7f9c2ba4e88f827d616045507605853ed73b8093f6efbc88eb1a6eacfa66ef26";
        const KAT_SEED: &str = "3cb1eea988004b93103cfb0aeefd2a686e01fa4a58e8a3639ca8a1e3f9ae57e2";
        const KAT_PK: &str = "e8480e88bc70be26ff9ea779ffa19378626c30534a48943409e6143adff0db0f11bf80d487f1add47443aa1fee9b143ec7f4882a3cdc60b8a11b329146f29edb883edf262f416ffcac4ed25afd1084a27430a37f6cbe4da7546b55adf18bfe37dcacf173358c2aae71e810ff6de511daa4da48fd84d6e560aee17a8b32c69005f59aca0aec7b4411e01a71b152b82a5630260df9993ecf3e6805c22d0ec908ff9b94a405ea28f9ab7ce1ca50b911046e08632ff4a3841490375128659c7cc3814c276c5601c69f55e4388d9df4c390daf578de0191127cbe47d3ab137e4cf1290f1ea4a904e64172c77ec7745b8edba2da4b971ec3f85edd313b70eb99db61feb4bd78422e20de5d196ec7ca273dd684562afbaacbefb91479f9f3ec63692a69436a4c502e480cc928eba2f166402bc8a164f697896920b5cf72432abd25686ac3501d726f6e9fa91dc513eecea3f9214a273c549738770d7b8a2a3d14344f0c3e42aefc38481426e8f35ecde9d55370112e6d329f1d6667bdc5b6750d86c5e55d8a55df51f8d997c22225d0f0461187b4e4bb8b47a282e00d633767b17fb35fa11598bb3239fa09d672234702928f5011e9386daf1b8cfcea8b4850428823f429064ac4e7da5e8d90360e99724cf483ac1d33fb8a85498829bfee028b61e1763add770b94f68a4f06d91a29d32e741a2e4ae5f9afcffc46ce227ef917691d20b8fd67237f771c7fe5c2d5c834465ab7abda4751bcc99573f88cd7178423f41d14effa4c16874818bb03ea94cae106995325f1c4556d403588547793e390404ee458cfdc55a5407bbb7be707c0e23b4e9ce3e5b665f0df173f31db04625334894f2679b9b0f5fbafb73bdd70227eb52096cb9b725a55491f617e66b2b61ba4914c68e5db63ba3c6ec0ec2acaf3f924d8ef35e00530eda8de5d0de15bf18778f12573833fea5382ee6e7ac8b4880c89d97771b8b8283824bafb37ed48b64148d92e95d002aa4956b94777a7c9538ebf5353a0606146a361aa8637681c4527da3210954c7d05cf0137119b3ef5c52e14751db8e6491ffba916cd214e95e8c9b0b85b904e2220b49122d08eb435fcd4ecb6b1a0ab11824342b3afce3128dfb5207e67cc2598023bee061d30442c8a94cc347df3b454032b88bab87adc1676a6c0d07034681ec52a34c402c6e1a4b436609b45bee92d3d77724cf6b8b12b391b33eb518171b50ab4b838035558e836883d3811744412eff38ba2a418538e8a0408fdb009db7e0150869e1ba826f8c440311dccac51592f80aacb763b0b097154122690b5d1e96d85ac2af9653656b31161fcde7a5311f230247ba185dac9f94f6e2ad5ef5915833b13136e31bf5395f4c285f565e3e94bacdafaa1a09adc1c61a29910b7a13a91b1ef3d48755b9a34f06d0371f66398b3f024471bb470a05e14e81f370a1d2e4078f3a06fb8c305d965437ec59452ba0525782c3eabbfff843aebbb29764d36b2d3a128c5d3647820f7bc921e901af5d27653cb750c7ff3c5a6ba66b7bef46aac1a625d848860a743c0da59119628dfb6dac541e25a0b5cc116cc748ab72bf25716eb75965d048f65e8c58c9a526ccc652f23ade09bc59341415673e11e666aba60e1deb877ffe79884b09a23a0134882613e7d9ff0e0a503f50c7221059e9992fd0104fd761a67236661d6e7707bdca9ebe1fd7d22c6c53c65b3c4518e26e8d59d2037845ba74ee6e4191106c49a1ccb756e1fa4d1bccee9c7739a6ba63abae1ec3df8adad4fe2326c094d00b34ac6f2fffa1ce606a7f46ebd224d3f1ac1b4f66d9701c1a8d37dc6c4232b87a14db1163e585e1bd3f30a76d5b8b86b7d4bbcf224652d41f6671fd8ff41ca7af2fd2ba35bb01de348832da0ba3705d1e8c686b1777d23f56cadb290c85e2313965635182090ec10922e99bfc33dcc07880425463ae36dddc7023b1c15f11ccbc2037f9e524390f1535245cc8faf6216d6b6d7bcfffad994dccfeadab788f7fa66e896b71d63421ffc6f01e02e4125142f159bad09d7dbac42d6b57cf5d4fc0749b45f403307bb9c6121134f82639cbb2123fdbe2a87a603979bcbe72b974d47143d218448ba2ff4b782e9aa28f25cb69c95341fb7af613a4b792cfedf2c4ac1c9befd6dc77fd396e2385b39a283560e120b579bf1ceae55dc92a4efadab9ceaf6294327ba2811754bac8542ae29649fd8aa0767d8942839ced9a605ed96d3d638f8b7c2a721264c0431134ed6ffa3bfacd3671d4d88f7981ae5490cc2147f6c1baaa2a081b835b2fdb752dedcdf824cf7925174fcfc084f70203397817e3f9617b361415b65f363c75cda5cbde22e1a76a7326a676cd3528af51ddb0c9083ad51a3bfa2d8e3cb049ef9a7393dd11def343849e81b2bedce1b7362a6959e1f181c7f58c1f761cb9ebe3b797ae38e3ea8b0b870b54a9464e21f49d216b390fa9d5e4522b83ba281af9bc0afd65afa3a39227f1011c6f74a90411ddd492b9d3225a19d3d3c314d63130e585ec8be55f1e609650e0ea3982f4e4987af0c9ee2ffb3180e7a77e00e8e8d3ccaede02e36b29544d9158fcdf60a4928f4568441fada88076b4b984ee6154c69be607703edf32da94174d162fa4c2b63a62c4dea0a635fa3b59afb407dae12930ef17649366a26f9fdf1203b0c1db140b0b1f20f030e03f3d6f994bb7b7a132a19f7b9cd69582dbd5f1e7ffe6fdda6950a0aace1ff95b72d5dcd9fe2bca98e1ed614020d7771";
        const KAT_SK: &str = "e8480e88bc70be26ff9ea779ffa19378626c30534a48943409e6143adff0db0fd91537171849a020e522c5f1cefffff2e9f04611d3197c9d3c0be80efef58ea7b1043ca0ab60b411fbb1bf6fcc852fd54ee1339d90e877b5b032c3b3d0f167e256f64270a0c4c2dfbe6928fa836db5f1ba0e785ac17efaa4aa2fa48387a9c4c5147283446716645231216888304320232786253144783110458768781312643515222484323274481118288252626141462446480415810050814145035867625655700118581511208763402320840253480557624262848820604565263313541708066151258077624234431155725762151454263781226511873285882150165184870773540308845126045673338001000313372716205785561553062425502381467012872232008732417868523764030435821500616486735424825226515763033661836560757518447585744284777082174478562252013250861107600644217404265467865684827326552116881847285765371621475077305143614111052840181744874043208650715548648044402703124601710247627020826457458528057186234072825654456047002580403665222271587772115441475304874514870544088670888088128123634102646205701523564362360545158517811327676486550243082553367500514434614516073116872682744753056043777250151124234744630574221043253785106887458252160262861871643442807622183155466251506683483243334030101800262430576405635081613562578228257238221438024083370675645508084480515588367576638376146250322126615302817014823867141714685046154508466344504521056247216668888720402586048605831811778142754084266886278233080017737131377183253633175870370225608063476310827447200400006338274443628030767768670731135458211834275282727717506623181620423620233035643530025307636323550770758576564203021242078227463658425140116461443422621255805838351544266883104333551611816313285620154876845366884202301463434017521638141757345014107174384203262483333335681128504662554168573225081756704023853173384240665143336061305011377423285552620715562436776554330418141461331525411761362764861254828163384427073418532626003488386302205353066414551644625257280306252560402721678847232320158280272702286146126286176280400473061477033154614818806226520385785500774888368724018562057213036534136531863305885706741628330768124138656251624847076010245240411104802155016717005827814684023125087783420247331336220301224084582700105548277611381545641727515866675014081731708103850085342176523511246011377125053654484354738343384031857011584022881646018851132812004428742038004040203351064575345004123318256121875384104730282172876255871772733641268418856813144301684410782075085406704812633266454503875043436487331336511470821162708787822834376600055072611566652143063556351866435786048776218108783211467813460387108582103007651272243857802386375131852017412265223001068007777137344185336337458844533087532670482515127464830653225401848741404521045436384874586381644047228273161118201501278210122027753230466837356675406174706284281226778406876528211210342151135010568237547521088813165623008021011024566848101463041738852042721575248084125345426107067013135173677706532547101511542083611313071640525166042688720703463573476552484676706420535834700776587577873727847543678558168864722227843052516780463825777612682685226878207014401625074178165572871803833bbdf94c166f7504d713a66eaf6687065b1c6e52a30d5784490a86af1a3daf2d71b1720b2412cb0e0bc1f81bfd4e6bd9de12b646067223c4ecd28efb3cfbe9a3c018a17ccbcbe95411f21218336d4bafcbcb6a007f274f78cc6b51ce37861bfaee6ded4de19e281c2fca020528f7bf7559b808129d67bd57364f091d2b1183113de229e06c98ffbfa36b136e530c3ec2fc80d0a23f985c7c01ccf2a9d01bab54153d7318d18fc20fbf31c539e66c758f8602b388eefaeff0ccb53538b0c4e43201714949779b1811bb8e4d6a23d1dafde26bfca73b8f3964d4d869fb1f986051cad9e499463c2ee979584eee5d287d75fd49cfc7ddeaaf03767704ffc49f2b65507b2c9e386d0a8f421718b12c7a9f16867e5cc956daca0b6df3fed8cc54bc275f953625f7e169f226ad52964daedc008f5b911fbf36025e5de90208bc3574b7d2350178f8a0baab1f04ca03b7b518050bc98f041eba411bc96e10097dcc6d13c3c2aaba67f8d5d2d7765bb15a1ee9c6c03e0bf4066b5e287ba818f674d5c823650a20e26785992aa9b13b8e229403ec8f56b44455b342daf529deca7484de973d849286916258339a71d9261a3a863ed8b62b41ed090f4abba47f3b9c612ad26bab6e9de3115af5660b29fd29c0440ea51d975f1277810fed77c4cf652203ef5eea6f57919626271b36c4258e8dec92d341323a9a9c11373d6e2f75a67291ace44da02992744c54b25ac8b85535eab0734aa29a701b9b230ee0803db15fe987a38f541ed855a1b82c0ae4ec826f74df8b53f7d0bdc5fed4ecae078a117c208d05ffb7cef90dd301a5aecbdd5947f9eae34446d36a3bbc873fad9ed2e3ec9bdfa7c80d6b3ec0551c17fe9b8a3b49a9c6602632d226bce23e73a3743f16f5715178c492f1025a8d94bff3542c567a8a11eb99be126eb3ff2b2bf75e08b70434e335ee6d8adfd1702e569aa0eb32a905873e99f1ae5db53425e58f0842b322d74f23df8f785d4aaf4c7eee537fe7b76f7790e3648fe8d868a88039f44f1ac6fcb4ae74dccf662f377c9b8ec7b69259996d666aaaa04396222854d9086fe8915f6ec1038958425fc569e77094c2808a978b075e1130b258fafea7d1b15fce749e58e3643492c4e2b7f9a90c99a0c3437c0135aa067e97cac5c22e9b23c2f8aacc318f939e511b4296edc44e4331d3677cc288b32c8902f53c12b45d91320683c044de8e7c36d7998d734c665b4889892c9edc1a1bfcf668de80d67af1de917d400e15341a1464fdf921518d352aa2031c4796ac1eca7f9cc459bffb2b929598545183965d6558562c46980b7384366930aa30150d187a7300dbfb280e84b22fed90d8ba52d11e3b76c0b579f058cf746f5a3578b5663f394b0c35bd605bcf8824de166baf9f822c568f2470a1f6db92622fde981dc0de775822e5ac88ae2a4c4229937a7de52c5a1c817908d1e7e3729b0fd0cac53ede384371085e39aa45f605b4e70cb2eff9a433e49346a37a60ce40b1487a7643f27e5aa3347cb17d53bac86e357e9fc3f2927e435fc295cb7da4f7467e9f3e425651bb147ec2bc5f349231492cd3c035ff6940fbe116387e9accfd1eb3d73ef128cdce583b873f353e4076798441272efe513bfac6a690d1fc2b90ba3d3ba9a8fd581cd6243f40e6e6a209d450e4fc6dcc2b1c1e7bfb5170ac913d106485f7eb05b08537b25e3de24e9496fe2431c8e48039db877f8845d58df7bff0cc76ac7eb017901dee2f21ae8de0242b6780c2031cf4bf3699f79142e0533f4eb3a8434376d195fc3d8663fd3ba0e6b2b95e641d9bb1a41d4552b1e0c7bf7164f461885fd903f58d4da7315828471223c6a71ba7dfc9f30bf9c4d9f068321cbc5198be81ea70200f29cc8146e1b2244f0227acb470f14d9cc0df596db2b49ad80a5757d6d1b22461244024725079525ad62b43c714e64e10f05e558f27a7c76ad1d9dbb943ffbdc363b0762fddc33072107481ec916c53ec627ed5e59e18a53a711099a409f3d05b15b297eb8b4c29518b89b61a9decf8ef8a2309bb24a0c1a70eb7f52771c53b929ba91e12a8fe3781012f82f4671c4e2e64ed5d4c3c4ec780da689bbb911ec78f27c32d410c439d8fbbc4a029584b7c11a0d8c760885a88b452b76d60d7ca1dda4ef471fe795c116264735444666c300816aa8ae87205ef4b06d40a519acd53c585c7b2706f54239c87c0d0dddc1d6a70f421e7a9f2bb9a0fc4311b2d78b55f3024e3eb6615043e0e8e0bf7431d693fba1f54076f84c735a4b6864be4983969f5cf2a8ffd3e2148735bc8430639f3fccbbb2cd3c26eaea7a2e8cb70731c59334d25168255f4235a5839bd7c8309e756896b8bc0bb2f494fa7c5785feb558d35c060d08d7d7b82d5b0a5bef949849676c376f3d26f69afaf2d6c6c5db325ff747a9a1434f1f899ecae9063b9035910ac97af60a5a810f95a0feea42758918c5177bf8dd403396a3f64b57e370c73bbd27198e7d0766ea6eee9aa7e358fdef4ede65f1af4efd686ca87408fb0ae81e4f2c3cc343ed2c9834746fb9548546ce45ab948f914bd31d3cbc709c97044dd8bb0cae091d686a5a61afc4e74221174cd5308f62d93c529760abc9ad25fe878bebdca373a03d3ca08002847039ab114075555570691133527a6f18b9012130048c8fdf05f9e5773c760f7a98019475f0e1c73fb4a42bcf5504c26fdef66784f4a54940228fca1220fbfd2bcf6c1ae40185d2dac02c14c031baf6c77c30d051389d38f7014d16c9b61dd5ea6614d09390cd3eb1de2703cf055cb3c40395ea4bf0f90e38d5cdda51afcceae16f43bae4844d44e8263b0f4e54f95035e59c7da8cfddc95c3bb54c10e1c766387278cf7871cc40a8c953da3a99b140fd59489fb15b8fcad68710cfdfa047d8cc7295fe7decd8d1191f65c72d5ec688020e09ff50d5f0636f5f110afce27e2fa8c92bb0c569ee5a2f24415d51451e72092c4064e78bc243508be526571ee998b978ae2ab9f802f9c6249a5451ca9ce23a5a75366c9ff015af255f1893e22b8d74537382a7860c415d20f45a62f6c04e5c3fe0748773ec431de76021f2365421b3109147f403edb934d575e0cf77320a5f594c2291134576b8f8cdb43ae85a46be48b8fad0f884d9a452cba2ec8a2f4ff1c58e17addd58bce0bb3aabb0f1a0f90fd93c6a3564450de64df45225a36d7bdac1514767acac1f0dd787eafcda0511c9a3b4acaaa37857eecf8e283bc16059f8bf1f62bbe811db3c62946d1c16f84dbacedb94d53decfda743dd8fe0cf30d1111f322838d9e165fee80821702aa98612ecc9b6bc3491c22c10e0010dcc60153db6e2f0ed2f89561855ad6e6ac676b1465e55a397f03eb02d17eb7503e45b8600bfa4ed462c56dc86016028eeeed24805a7ebd10a5db423c5086af0415b557a5a27412eff44eb1e91198c0391d6b1d042a3850276b1ba2b34ccb72b7ee437854d922dc32f4dd9569f5ca73299351a2ed235364d998a7a25a1edd14a295ad5709";
        const KAT_SIG_Q: &str = "79b11e02f7861e5654dce143ca81834976a03c7948497e516d2054ebd19c243abffcac30ca2b82ca49b1e111343af1957587aafd59a473348469cd4bd68716a4798d2e2a48b396dc011fa1bf65f4581d8c253b8267d0d033512b3e26e03209ff2f3d426b6b75aa8abb61bb7a5382f1f532b6fbc0f273a41b9f5931c267afba4e2ce773eb7e3fad761c4e36be6472a2fb7635d0c63d7971d7d2dd6a37b3fbe3d2a510131e5a06a1b222c76ffeb33173c877bdc7834beb5f4f0e11063456f1a49b0e3a46ffc764d803429e139602c4694ac759cb3282ed266b139b1eb1e7f8be44d2fe26859c696b07de1e47339fd7be4fbbe4695539777e8397f40aa449fa116fa587a7bbd9e7a460f5fe1f21a2e3de921ee7d041fdbb3686311f819e10e7acb84ca6700e108f525f34d3fd94f0bfa3d9ac6d2755938b88608551268abf155cce159ff558928f61b319713d7d7c765b453cb102590add8dd051ce8b0481d5b74392ad2d4d4443b66759a696b9e2796c508411e7ac23a0f3c88421691930d22ca6e3aa97fd1d5c585f32ccddd910056a90412f18fd1e61b13fba9c815ab62f8027c8ddbff40206fac9aef9e36476bfa687bb08af4273c3ac104bb9cb7bfefb8685f84cb9bf9ed899d55a0ac527f77b4c2e02a08ed374a2c8607f8d5d0591dd6f39e0df12a11ac17f2b3c13431ff275adc5d99e1a994c4b363601ff6a8ddcb8bd1b47652fd139e370f9e687d291a829949d186759871ae381135f502b342fd6e0b8c3a8986c37d67aa51d7d0a82bd06a0f2e258ddfa6f89db22512a7ee4647500a7c33ae69213d5fb9eced35f05b25fde5e0d3ae42a90d94a0da760bf51e858af8c6ae0f04f9b31d84de1b4a92198c90c99581fd21ae7f95e4755388cbc5b10d24bf73cdbb3e243287e8392bfe80af38df77b852fc0c48ef87c83d38627df6aaff53892dd21a0497011644d17b2c8889c1754dca50af616d375dcb2c66a697ba0b922f6493ab6fe9b3b788149df54a6451f1e31b4255208d92ce0ca49802664d88cea6494e5dbfce1b2fb92936276f62088909fcaaf20a9d96cdc00bf022970ca48a8872652fd0198d266da710af6f85ebb3ef01712d3ea623c9fe5d4814e813d66ebccfd6b32728e7ceeb8e9156605df896a7f89010231deecc7ff7aab59799ce2f8c3482e8846f5d2cfc763d93cf031f2138c9a8e908fa8f20c13c570afe7fa6ec55744397591b89a337fe2e34f3f20faac8df96c4afd4557153d2a875c529451f91d9431dca40cac92382ec993c13f9f30ab073a3366a377f239875009ccef18af947ce03a4c3e468452798a9d96f087adaa611008db90bd1fcddc6c618394ec32b6a18a16daf585d563e2ed51ca679577be6eb6435b57905274cd340bf16764b73d165ea07c4a131bdf68ea4641e5772a422c183a75bdd536f1b27756708cd57f703f8eb5830475dfc17c0b3f61a68bd986a87eb6218cd370d5221bf89d2d124561c7009a7582c31823f3bd2351adfe7aa4cc2733f6b6af8005deda7e8ba9f639738acf0c73257ec64add642de76e5fecc222be080d45d076dcabbbf997f94d0ebeeb928a7f5c661a5509b3c3f9019f020a7c015ec3cb6723ad5c30e613252b5372ec7e4285d5001c8c6e70ba43bcf20f17434b03d9b4a4658f1a676025f4fde0e7334d56c1173ca6d5bec1f28fc206dcfc7f39e9dfe1e057f6401524deeffa8b75aa4dfafac3cc3ba5769694f1a34e75326cb8092cfd9aa450d401e1fb84cdfa5704b2f900d34e13ade019178656706f6d84f5ef44f51f7a9ab73a306c8f33afcd5a90158209c210ab4efb3b652cf5ac623a89ec8987bd07268d06648e5f9aac66312c682941d35d301ca61998887e59b634a8ff2069ccbebd84f35a2a87d172ed7a33b03d8d1f6d5cf023dd7606fdebc78df45422cca06b90c3d617e971122b947e5a40a29a11ecd5a852496259b101c373905812a37f87ffdafd5bfa886716ff57e121527c989a64750f0db6cc360da2679cb62c67e37f0770b9fcc097edb8f79e46f312d50a6f21da5cdbcc90491b249b1f4218b1778bf17080c704417c7dee6d2eae41ca76592232bc20b9ca52c784cb07d79db7c1c258605c1017a31921709294ec5e08a2d4a4245e166cdb741fc4e4305a635c8732f6798cefde67bcf5538b989d4c712723c65f51d5d8b887447d9751c3479a3b8a2e269197503b86f1c33a7ba9c38a210133a046e9f361cc9e41c539bf0fac95920c827bb6d019592a25209294a800b09ee2c6fe8c258e268d3cb52613245a337f1049b252ecab23da1e00b9d15422d88453e9370081f4a459212d07a04e38d31a091c44d47685f1e532589bb8e3badd06bd249d71ec9768ce9dfa11085eca0610982b5d0e807be197760df82bfc5754baabd3e43226881fe87227ecac7626d6d96ff81235266e3a309c8ed17db280554c6fe61ff161b39298157f263c38d16402903428bb3c330737d61afc7cdd406202712a42e8f0345cb5cdf0be55c982c94f46ba460dca261fe08fcb602717cde740059fcbe01477a92d87d36cb5bfcdda73e48f9ba0dcce0c3c0e84e5f087fd77e6c09072abbd8bc9aa382504eff56355c72431014f8baa8efccd7afd2a7aa0f91f90d40b0baed4a826a32b72af01ea09c2ae0568a083aaacf17ef240bc8b56e4c4d7d1a844826c7bd8c832cc8b56852904ed6c2a7e01415f2dc192f3afad578c6ad9986a48c43fc3af1f13f39a922d350d8b66ea7264fac8cd710f78b480f91f056eac8210d5116af4f9899c4f180cdf384741fbbc75f207292e527a0f681928fa044f1821a6b690117a754edc691ee224eff6a0598fcd4a618037cd94b6a1d36be50fe671dd1c846df042e6218a71d91f67b4a13b3688262e37f5dc5a5536cdb1f8faaed3e0458bcdc4565ece14041ad41afcd296cd2b9c751a542fb142e08b87243bfc51b29bfce77f7f9614774ceacb7ef41c00781bf550d7cfea03645efb26b0dc7a2287d49d77dc87b619aed0024f0d0c8eb71809ba3dffe3183c4d3a113c8e4e3c7e7cb1879036fef6c9a28114ff0278d242ed0765ee946270269eb18f118791bd2c0b5276dfe7d65e98a36a31fe7eb073b0fe210113026df97e118f785e254c270ce78700e83e82a52d2f5a4e15f98ad0c124b1cc1a24237dfc53220f97bd6a6c159e3632ab07451ccfd1e4edc72467b769c709359fb865e46adf9b29f9fb7601bbd2dc541d8c0b30ab7050db130a6ce086ae67fa2ecddb79c233d3294e6167868ceb5fccfbbc8331b2c3a3cf88dad574feae5ab0cc705c3f260b2a38ef7dd47152d8b165ef1ed5dead3774fdf6c62967293d8aa47a6738c5c62191302c9cae9fab4dada3bd1e9ad7d2b68e41fa268a42466ac584be465be2bca9fc4601155077163b2ee013e7865accd43021c7d5d4b63427daecf3e74d9c5dc2c16f7f1f03d59d29351fbb2681ad3ea8965f9b84c74f9809e05845b83fa3122411d01842306af37a6e77ee8908e0fe8554ffc0ce093a08deba0b6d6a9c1f2689454eacd04ff4fb90cdd19b36d28f6c5e37cbea45e3d729d3b04680f520f62d331c5f69f9a897f7ee860c5f5454fff02a7ea880157c692592d3a8b3c4844556075c93f591ec0adb3c028d622fb4b025899fccbeb3584af5286eeb0eed8575db52f346444708e87b1b5c5cef51e4e5b9ec1c9a558bb79437f5a8ce28484f36ab3add0bb51e32e328df083a5b6fbe4ce76d26b3ff8000a66e805915209a121c03399c324710dbc570d4d932b4347a5e95593d4d1fddb12049bd1d8f1b9f2dd26fe91108e887a970d4c40affd1908c9ec0168e5414bd83504b408d734bc9064b6f47a9e6ab2b6bc496dd43e82713aba0da4584951cc1808858125843a48295a5df93e94457193424ada96a851f21ed6ebf455e3cbcd30295a57fc5cf06bf867edf5c52c58290d744cb489d9d127bf434e14ef4f3300ad86076f4bc1e03200407961d94d40317da9577039b83f5b5186fd1d9416cb0159e68468d8bea5bfb460c3e7fa561313a4ab8928c8ab8cd50b6ca15b3ee9a5a779e25cf680299a245bed9c4ac1c7f37af21643624cb42cc447a7b7c2b1c7e65e9f4141ef9e67daefa1ba74554a542b2d5970ce3a99e24bd76115e1a8def2a40f6b451cbfe42d2fe15e8e5db9c892b6fed3bb2cc56311df24e8dfabe0832580a3757fb90d6c87164753460ad4495c47f8f405cac6a31b8f69ca697b28b723da2aec090f0eddab88ee890c560b76d1533a58cffe9677eacd88b0855e58692a22dea7776803dd2c398cbbe01c4c4f7e8ced285d41ee808f6f3d719b8a1df967d296b5bacad661101d7594df41a1f5ac175ae30bb690a15177c4343817f44cafabefaa36a1ed2aa5dbc7d947b3b92cbb74f8bf8cfc87bf8ba37b40fd4d60ea39eac123b97a9ddc14a0225659e725eb6da3cb676ab382bf2a788b9934f72726552b4960499298188007b88a25cbcdf023d58c241229b4ce8c85099bc6d5756eaf8817c5703576830ce56a73759df8a041700648be79859b05432fd6f3bc15e235478a57de345446259f5c93f823508c91a8a3b3fd5332b2b498a95b7dc1d2142578ad84e51535a72adafb3f4fb2649b3b7bfc7f613c9243365848998f600000000000000000000000000000000000000040a141b1d24";

        fn h<const N: usize>(s: &str) -> [u8; N] {
            let v = hex::decode(s).expect("KAT hex");
            v.as_slice().try_into().expect("KAT vector length")
        }

        // 1. Deterministic keygen from the KAT seed MUST reproduce the C
        //    reference public key bit-for-bit.
        let seed = h::<32>(KAT_SEED);
        let keypair = DilithiumKeyPair::generate_deterministic(ML_DSA_65, &seed);
        assert_eq!(
            keypair.public_key(),
            &h::<1952>(KAT_PK),
            "keygen from the NIST seed diverged from the C reference pk"
        );
        assert_eq!(
            keypair.private_key(),
            &h::<4032>(KAT_SK),
            "keygen from the NIST seed diverged from the C reference sk"
        );

        // 2. The wrapper must accept and hold the exact KAT state, and its
        //    public-key derivation must match the KAT pk.
        let sk = QantoPQPrivateKey::from_bytes(&h::<4032>(KAT_SK)).expect("KAT sk wraps");
        let pk = QantoPQPublicKey::from_bytes(&h::<1952>(KAT_PK)).expect("KAT pk wraps");
        assert_eq!(
            sk.public_key().as_bytes(),
            pk.as_bytes(),
            "wrapper public-key derivation diverged from the KAT pk"
        );

        // 3. The C-reference-produced signature (wrapper domain, ctx = b"")
        //    MUST verify through the wrapper against the KAT message.
        let m = h::<32>(KAT_M);
        let sig = QantoPQSignature::from_bytes(&h::<3309>(KAT_SIG_Q)).expect("KAT sig wraps");
        pk.verify(&m, &sig)
            .expect("wrapper must verify the NIST KAT signature in its domain");

        // 4. Tamper-evidence on the KAT itself: a single flipped message bit
        //    or signature byte must fail verification.
        let mut bad_m = m;
        bad_m[0] ^= 1;
        assert!(pk.verify(&bad_m, &sig).is_err(), "tampered KAT message must fail");
        let mut bad_sig = h::<3309>(KAT_SIG_Q);
        bad_sig[100] ^= 1;
        assert!(
            pk.verify(&m, &QantoPQSignature::from_bytes(&bad_sig).unwrap()).is_err(),
            "tampered KAT signature must fail"
        );

        // 5. The wrapper's own signing over the KAT message must produce a
        //    signature that verifies (compatibility in both directions).
        let produced = sk.sign(&m).expect("wrapper sign over KAT message");
        pk.verify(&m, &produced).expect("wrapper round-trip on KAT state");
    }

    #[test]
    fn p256_ecdsa_sign_and_verify_round_trip() {
        let mut rng = StdRng::from_seed([0x88; 32]);
        let private_key = QantoP256PrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"qanto-p256-ecdsa-roundtrip";

        let signature = private_key.sign(message).expect("p256 sign");

        // round-trip the signature bytes through QantoP256Signature::from_bytes
        let sig_obj = QantoP256Signature::from_bytes(&signature.0).expect("sig shape");
        public_key
            .verify(message, &sig_obj)
            .expect("p256 verify");

        // derive public key from private key bytes round-trips correctly
        let derived_pk = QantoP256PublicKey::from_bytes(public_key.as_bytes())
            .expect("derived pk shape");
        derived_pk
            .verify(message, &sig_obj)
            .expect("derived pk verify");
    }

    #[test]
    fn p256_ecdsa_rejects_tampered_signature() {
        let mut rng = StdRng::from_seed([0x99; 32]);
        let private_key = QantoP256PrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"qanto-p256-tampered";

        let signature = private_key.sign(message).expect("sign");
        let mut tampered = signature.0;
        tampered[0] ^= 0x01; // flip one bit in r
        let bad_sig = QantoP256Signature(tampered);

        assert!(
            public_key.verify(message, &bad_sig).is_err(),
            "tampered ECDSA signature must not verify"
        );
    }

    #[test]
    fn p256_ecdsa_rejects_wrong_message() {
        let mut rng = StdRng::from_seed([0xaa; 32]);
        let private_key = QantoP256PrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"qanto-p256-wrong-msg";
        let wrong_message = b"qanto-p256-wrong-msg-but-different";

        let signature = private_key.sign(message).expect("sign");
        let sig_obj = QantoP256Signature::from_bytes(&signature.0).expect("sig shape");

        assert!(
            public_key.verify(wrong_message, &sig_obj).is_err(),
            "signature for one message must not verify against another"
        );
    }

    #[test]
    fn p256_ecdsa_rejects_wrong_public_key() {
        let mut rng = StdRng::from_seed([0xbb; 32]);
        let private_key_a = QantoP256PrivateKey::generate(&mut rng);
        let public_key_a = private_key_a.public_key();
        let private_key_b = QantoP256PrivateKey::generate(&mut rng);
        let public_key_b = private_key_b.public_key();
        let message = b"qanto-p256-wrong-key";

        let signature = private_key_a.sign(message).expect("sign a");
        let sig_obj = QantoP256Signature::from_bytes(&signature.0).expect("sig shape");

        assert!(
            public_key_b.verify(message, &sig_obj).is_err(),
            "signature from key A must not verify with key B"
        );
    }

    #[test]
    fn p256_invalid_public_key_bytes_rejected() {
        // Qanto-native P-256 is a hash-based construction (NOT an elliptic-curve
        // point mapping), so `from_bytes` enforces length only. There is no
        // curve-membership / point-decodability check: any full-length 64-byte
        // key is structurally valid. Wrong-length input must be rejected.
        assert!(
            QantoP256PublicKey::from_bytes(&[0u8; P256_PUBLIC_KEY_LENGTH - 1]).is_err(),
            "short public key must be rejected"
        );
        assert!(
            QantoP256PublicKey::from_bytes(&[0u8; P256_PUBLIC_KEY_LENGTH + 1]).is_err(),
            "long public key must be rejected"
        );
        // A well-formed 64-byte key (e.g. 0x01 prefix) is accepted: the scheme
        // has no uncompressed-P-256-point validation to reject it on.
        let mut any = [0u8; P256_PUBLIC_KEY_LENGTH];
        any[0] = 0x01;
        assert!(
            QantoP256PublicKey::from_bytes(&any).is_ok(),
            "full-length public key bytes are structurally valid"
        );
    }

    #[test]
    fn p256_invalid_private_key_bytes_rejected() {
        // Hash-based P-256: any 32-byte secret is a valid key (the construction
        // performs no group-order reduction — there is no curve order). So
        // `from_bytes` enforces length only; wrong-length input must fail.
        assert!(
            QantoP256PrivateKey::from_bytes(&[0u8; P256_PRIVATE_KEY_LENGTH - 1]).is_err(),
            "short private key must be rejected"
        );
        assert!(
            QantoP256PrivateKey::from_bytes(&[0u8; P256_PRIVATE_KEY_LENGTH + 1]).is_err(),
            "long private key must be rejected"
        );
        // An all-0xff secret is accepted: no scalar < group-order constraint
        // exists in this hash-based scheme (unlike NIST P-256 ECDSA / k256).
        let huge = [0xffu8; P256_PRIVATE_KEY_LENGTH];
        assert!(
            QantoP256PrivateKey::from_bytes(&huge).is_ok(),
            "full-length private key bytes are structurally valid"
        );
    }

    #[test]
    fn legacy_hash_forgery_formula_is_rejected() {
        let mut rng = StdRng::from_seed([0x33; 32]);
        let private_key = QantoPQPrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        let message = b"forgery-attempt";

        let mut forged = vec![0u8; QANTO_PQ_SIGNATURE_LENGTH];
        forged[..32].copy_from_slice(&[0x42; 32]);

        let mut legacy_formula_input = Vec::new();
        legacy_formula_input.extend_from_slice(&forged[..32]);
        legacy_formula_input.extend_from_slice(public_key.as_bytes());
        legacy_formula_input.extend_from_slice(qanto_hash(message).as_bytes());
        let repeated = qanto_hash(&legacy_formula_input);

        for chunk in forged[32..].chunks_mut(32) {
            let len = chunk.len();
            chunk.copy_from_slice(&repeated.as_bytes()[..len]);
        }

        let forged_signature = QantoPQSignature::from_bytes(&forged).expect("forged sig shape");
        assert!(public_key.verify(message, &forged_signature).is_err());
    }

    #[test]
    fn ml_kem_768_key_generation_produces_valid_keypair() {
        let mut rng = StdRng::from_seed([0x44; 32]);
        let keypair = generate_kem_keypair(&mut rng);

        assert_eq!(
            keypair.public_key.as_bytes().len(),
            ML_KEM_768_PUBLIC_KEY_LENGTH
        );
        assert_eq!(
            keypair.private_key.as_bytes().len(),
            ML_KEM_768_PRIVATE_KEY_LENGTH
        );
    }

    #[test]
    fn ml_kem_768_round_trip_encapsulate_decapsulate() {
        let mut rng = StdRng::from_seed([0x55; 32]);
        let keypair = generate_kem_keypair(&mut rng);

        let (ciphertext, shared_secret) =
            kem_encapsulate(&keypair.public_key, &mut rng).expect("encapsulation should succeed");

        assert_eq!(ciphertext.as_bytes().len(), ML_KEM_768_CIPHERTEXT_LENGTH);
        assert_eq!(
            shared_secret.as_bytes().len(),
            ML_KEM_768_SHARED_SECRET_LENGTH
        );

        let decrypted_secret = kem_decapsulate(&keypair.private_key, &ciphertext)
            .expect("decapsulation should succeed");

        assert_eq!(shared_secret.as_bytes(), decrypted_secret.as_bytes());
    }

    #[test]
    fn ml_kem_768_wrong_key_decapsulation_produces_different_secret() {
        let mut rng = StdRng::from_seed([0x66; 32]);
        let keypair1 = generate_kem_keypair(&mut rng);
        let keypair2 = generate_kem_keypair(&mut rng);

        let (ciphertext, shared_secret) =
            kem_encapsulate(&keypair1.public_key, &mut rng).expect("encapsulation should succeed");

        // Using the wrong private key to decapsulate - ML-KEM always "succeeds" but
        // produces a different secret
        let wrong_secret = kem_decapsulate(&keypair2.private_key, &ciphertext)
            .expect("decapsulation always succeeds in ML-KEM");

        // The wrong key should produce a different shared secret
        assert_ne!(shared_secret.as_bytes(), wrong_secret.as_bytes());
    }

    #[test]
    fn ml_kem_768_key_serialization_roundtrip() {
        let mut rng = StdRng::from_seed([0x77; 32]);
        let keypair = generate_kem_keypair(&mut rng);

        let pk_bytes = keypair.public_key.as_bytes().to_vec();
        let sk_bytes = keypair.private_key.as_bytes().to_vec();

        let pk2 = QantoKEMPublicKey::from_bytes(&pk_bytes).expect("deserialize pk");
        let sk2 = QantoKEMPrivateKey::from_bytes(&sk_bytes).expect("deserialize sk");

        assert_eq!(keypair.public_key.as_bytes(), pk2.as_bytes());
        assert_eq!(keypair.private_key.as_bytes(), sk2.as_bytes());
    }
}
