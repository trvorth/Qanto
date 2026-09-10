// src/types.rs

//! --- Qanto Types ---
//! v0.1.0 - Initial Version
//!
//! This version defines basic types used throughout the Qanto system, including
//! addresses, hashes, UTXOs, and post-quantum signatures.
use qanto_core::qanto_native_crypto::{QantoPQPrivateKey, QantoPQPublicKey, QantoPQSignature};
use serde::{Deserialize, Serialize};

use crate::post_quantum_crypto::{pq_sign, pq_verify};

// GraphQL types
pub type Address = String;
pub type Hash = String;

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct UTXO {
    pub address: String,
    pub amount: u128,
    pub tx_id: String,
    pub output_index: u32,
    pub explorer_link: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq, Default)]
pub struct QuantumResistantSignature {
    pub signer_public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl QuantumResistantSignature {
    pub fn sign(signing_key: &QantoPQPrivateKey, message: &[u8]) -> Result<Self, String> {
        let signature = pq_sign(signing_key, message).map_err(|e| e.to_string())?;
        Ok(Self {
            signer_public_key: signing_key.public_key().as_bytes().to_vec(),
            signature: signature.as_bytes().to_vec(),
        })
    }

    pub fn verify(&self, message: &[u8]) -> bool {
        let Ok(pk) = QantoPQPublicKey::from_bytes(&self.signer_public_key) else {
            return false;
        };
        let Ok(signature) = QantoPQSignature::from_bytes(&self.signature) else {
            return false;
        };
        pq_verify(&pk, message, &signature).unwrap_or(false)
    }
}

/// Homomorphic encryption placeholder.
///
/// SECURITY NOTE (F-005 fix): This is a development stub. No actual
/// homomorphic encryption is performed. The `ciphertext` field stores
/// the plaintext amount. `decrypt()` returns the stored amount directly.
///
/// This type exists to preserve API compatibility during development.
/// In production, this should be replaced with a real FHE implementation
/// (e.g., TFHE) or removed entirely.
///
/// DO NOT use this for any security-sensitive operations.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq, Default)]
pub struct HomomorphicEncrypted {
    pub ciphertext: Vec<u8>,
    pub public_key: Vec<u8>,
}

impl HomomorphicEncrypted {
    /// Creates a new "encrypted" value. The amount is stored as plaintext
    /// in the ciphertext field (big-endian u128 bytes).
    pub fn new(amount: u128, public_key_material: &[u8]) -> Self {
        Self {
            ciphertext: amount.to_be_bytes().to_vec(),
            public_key: public_key_material.to_vec(),
        }
    }

    /// "Decrypts" the value. Returns the stored plaintext amount.
    pub fn decrypt(&self, _private_key_material: &[u8]) -> Result<u128, String> {
        if self.ciphertext.len() == 16 {
            let mut bytes = [0u8; 16];
            bytes.copy_from_slice(&self.ciphertext);
            Ok(u128::from_be_bytes(bytes))
        } else {
            // Legacy empty ciphertext = 0
            Ok(0)
        }
    }

    /// "Homomorphic add" — actually just adds the stored plaintext values.
    pub fn add(&self, other: &Self) -> Result<Self, String> {
        let a = self.decrypt(&[])?;
        let b = other.decrypt(&[])?;
        Ok(Self {
            ciphertext: a.saturating_add(b).to_be_bytes().to_vec(),
            public_key: self.public_key.clone(),
        })
    }

    /// Generates a dummy keypair for testing.
    pub fn generate_keypair() -> (Vec<u8>, Vec<u8>) {
        let public_key = vec![0x42u8; 32];
        let private_key = vec![0x24u8; 32];
        (public_key, private_key)
    }
}
