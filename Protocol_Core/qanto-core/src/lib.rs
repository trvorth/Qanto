//! # Qanto Core
//!
//! Core native implementations for the Qanto blockchain ecosystem.
//! This crate provides the foundational technologies for cryptography,
//! networking, and serialization that power the entire Qanto network.
//!
//! ## Features
//!
//! - **Native Cryptography**: Ed25519, Post-Quantum, and P256 implementations
//! - **Compatibility Layer**: Drop-in replacements for external crypto
//!   libraries
//! - **Native Serialization**: High-performance, zero-copy serialization system
//! - **Native P2P**: Custom networking stack for blockchain communication
//! - **Mining Celebration**: Specialized mining and consensus utilities
//!
//! ## Modules
//!
//! - [`qanto_native_crypto`]: Core cryptographic primitives and implementations
//! - [`qanto_compat`]: Compatibility interfaces for external library
//!   replacement
//! - [`qanto_serde`]: Native serialization and deserialization system
//! - [`qanto_p2p`]: Native peer-to-peer networking implementation
//! - [`mining_celebration`]: Mining and consensus celebration utilities
#![allow(clippy::incompatible_msrv)]
#![allow(missing_docs)]
#![warn(clippy::all)]
#![allow(unsafe_code)]

// Re-export core modules for external use
pub mod balance_stream;
pub mod consensus_wrap;
pub mod dag_aware_mempool;
pub mod docs;
pub mod frame_cipher;
pub mod hybrid_kex;
pub mod mining_celebration;
#[cfg(test)]
pub mod perf_bench;
pub mod protocol_identity;
pub mod qanto_compat;
pub mod qanto_crypto;
pub mod qanto_hash;
pub mod qanto_native_crypto;
pub mod qanto_net;
pub mod qanto_p2p;
pub mod qanto_serde;
pub mod qanto_storage;
pub mod secure_compare;
pub mod secure_memory;
pub mod storage_adapter;
pub mod storage_traits;

// Re-export specific types to avoid ambiguous glob re-exports
pub use balance_stream::{BalanceBroadcaster, BalanceSubscribe, BalanceUpdate};
pub use dag_aware_mempool::{
    DAGAwareMempool, DAGMempoolError, DAGTransaction, TransactionDependencyGraph,
};
pub use protocol_identity::{
    account_address_v2, validate_account_address_v2, validator_id_v2, IdentityError,
};
pub use qanto_compat::QantoNativeCrypto;
pub use qanto_native_crypto::{
    generate_kem_keypair, kem_decapsulate, kem_encapsulate, QantoKEMCiphertext, QantoKEMKeyPair,
    QantoKEMPrivateKey, QantoKEMPublicKey, QantoKEMSharedSecret, QantoNativeCrypto as NativeCrypto,
    QantoNativeCryptoError as QantoCompatError, QantoPQPrivateKey, QantoPQPublicKey,
    QantoPQSignature, ML_KEM_768_CIPHERTEXT_LENGTH, ML_KEM_768_PRIVATE_KEY_LENGTH,
    ML_KEM_768_PUBLIC_KEY_LENGTH, ML_KEM_768_SHARED_SECRET_LENGTH,
};
pub use qanto_net::{NetworkMessage, PeerId, QantoBlock, QantoNetError, QantoNetServer};
pub use qanto_p2p::{NetworkConfig, QantoP2P};
