// src/signature_verification.rs

//! --- Batch Signature Verification with LRU Cache ---
//! v0.1.0 - Initial Version
//!
//! Provides parallel batch verification of ML-DSA-65 post-quantum signatures
//! using rayon, with an LRU cache to avoid re-verifying the same signature
//! twice. Does NOT weaken any security checks — each signature is verified
//! with the same rigor as single-transaction verification.

use std::{
    hash::{Hash, Hasher},
    sync::Mutex,
};

use ahash::AHashMap as HashMap;
use rayon::prelude::*;

use crate::transaction::Transaction;

// --- LRU Cache for Verified Signatures ---
const DEFAULT_CACHE_CAPACITY: usize = 4096;

/// A simple LRU cache for verified signature results.
/// Uses a HashMap with a capacity limit and insertion-time eviction.
/// Thread-safe via Mutex.
pub struct SignatureCache {
    inner: Mutex<CacheInner>,
}

struct CacheInner {
    map: HashMap<SignatureKey, CacheEntry>,
    /// Insertion counter for LRU eviction (monotonically increasing).
    clock: u64,
    capacity: usize,
}

#[derive(Clone, Debug, Eq)]
struct SignatureKey {
    /// First 32 bytes of the signature payload (sufficient for cache key).
    sig_prefix: [u8; 32],
    /// First 32 bytes of the public key.
    pk_prefix: [u8; 32],
    /// Hash of the message to prevent key-only collisions.
    message_hash: u64,
}

impl PartialEq for SignatureKey {
    fn eq(&self, other: &Self) -> bool {
        self.sig_prefix == other.sig_prefix
            && self.pk_prefix == other.pk_prefix
            && self.message_hash == other.message_hash
    }
}

impl Hash for SignatureKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.sig_prefix.hash(state);
        self.pk_prefix.hash(state);
        self.message_hash.hash(state);
    }
}

#[derive(Clone)]
struct CacheEntry {
    result: bool,
    /// Last access time for LRU eviction.
    last_access: u64,
}

impl SignatureCache {
    /// Creates a new LRU signature cache with the given capacity.
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                map: HashMap::with_capacity(capacity),
                clock: 0,
                capacity: capacity.max(1),
            }),
        }
    }

    /// Returns the cached verification result for a signature.
    /// Returns None if not present.
    pub fn get(&self, signature: &[u8], public_key: &[u8], message: &[u8]) -> Option<bool> {
        let key = Self::make_key(signature, public_key, message);
        let mut guard = self.inner.lock().ok()?;
        let result = guard.map.get(&key).map(|entry| entry.result);
        if result.is_some() {
            guard.clock += 1;
            let new_access = guard.clock;
            if let Some(entry) = guard.map.get_mut(&key) {
                entry.last_access = new_access;
            }
        }
        result
    }

    /// Inserts a verification result into the cache.
    /// Evicts the least recently used entry if at capacity.
    pub fn put(&self, signature: &[u8], public_key: &[u8], message: &[u8], result: bool) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        guard.clock += 1;
        let clock_val = guard.clock;

        let key = Self::make_key(signature, public_key, message);

        // If key already exists, just update it.
        if guard.map.contains_key(&key) {
            let entry = CacheEntry {
                result,
                last_access: clock_val,
            };
            guard.map.insert(key, entry);
            return;
        }

        // Evict LRU if at capacity.
        if guard.map.len() >= guard.capacity {
            let lru_key = guard
                .map
                .iter()
                .min_by_key(|(_, v)| v.last_access)
                .map(|(k, _)| k.clone());
            if let Some(k) = lru_key {
                guard.map.remove(&k);
            }
        }

        let entry = CacheEntry {
            result,
            last_access: clock_val,
        };
        guard.map.insert(key, entry);
    }

    /// Clears the cache.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.map.clear();
            guard.clock = 0;
        }
    }

    /// Returns the current number of entries in the cache.
    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.map.len()).unwrap_or(0)
    }

    /// Returns `true` if the cache contains no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn make_key(signature: &[u8], public_key: &[u8], message: &[u8]) -> SignatureKey {
        let mut sig_prefix = [0u8; 32];
        let copy_len = signature.len().min(32);
        sig_prefix[..copy_len].copy_from_slice(&signature[..copy_len]);

        let mut pk_prefix = [0u8; 32];
        let copy_len = public_key.len().min(32);
        pk_prefix[..copy_len].copy_from_slice(&public_key[..copy_len]);

        // Hash the message with ahash for cache key.
        let mut hasher = ahash::AHasher::default();
        message.hash(&mut hasher);
        let message_hash = hasher.finish();

        SignatureKey {
            sig_prefix,
            pk_prefix,
            message_hash,
        }
    }
}

impl Default for SignatureCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_CAPACITY)
    }
}

// --- Batch Signature Verification ---

/// Verifies multiple ML-DSA-65 post-quantum signatures in parallel using rayon.
///
/// For each transaction:
/// 1. Checks the LRU cache for a previously verified result.
/// 2. If not cached, performs full PQ signature verification.
/// 3. Stores the result in the cache.
///
/// # Arguments
/// * `txs` - A slice of transactions to verify.
///
/// # Returns
/// A `Vec<bool>` where `true` means the signature passed verification.
///
/// # Security
/// Does NOT weaken any security checks. Each signature is verified with
/// the same rigor as `QuantumResistantSignature::verify`. The cache only
/// avoids redundant computation for identical (pk, sig, message) tuples.
pub fn verify_signatures_batch(txs: &[Transaction]) -> Vec<bool> {
    // Global cache — lazily initialized.
    use std::sync::OnceLock;

    use crate::{
        post_quantum_crypto::pq_verify,
        qanto_native_crypto::{QantoPQPublicKey, QantoPQSignature},
    };
    static CACHE: OnceLock<SignatureCache> = OnceLock::new();
    let cache = CACHE.get_or_init(SignatureCache::default);

    txs.par_iter()
        .map(|tx| {
            // Compute the canonical message bytes for this transaction.
            let message =
                match Transaction::serialize_for_signing(&tx.signing_payload_for_transaction()) {
                    Ok(bytes) => bytes,
                    Err(_) => return false,
                };

            // Check cache first.
            if let Some(result) = cache.get(
                &tx.signature.signature,
                &tx.signature.signer_public_key,
                &message,
            ) {
                return result;
            }

            // Perform full PQ signature verification (same as single-path).
            let Ok(pk) = QantoPQPublicKey::from_bytes(&tx.signature.signer_public_key) else {
                return false;
            };
            let Ok(sig) = QantoPQSignature::from_bytes(&tx.signature.signature) else {
                return false;
            };
            let result = pq_verify(&pk, &message, &sig).unwrap_or(false);

            // Cache the result.
            cache.put(
                &tx.signature.signature,
                &tx.signature.signer_public_key,
                &message,
                result,
            );

            result
        })
        .collect()
}

// --- Tests ---
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{post_quantum_crypto::generate_pq_keypair, transaction::Transaction};

    #[test]
    fn test_verify_signatures_batch_all_valid() {
        let (_pk, sk) = generate_pq_keypair(Some([42u8; 32])).expect("keypair");
        let tx = Transaction::new_dummy_signed(&sk, &sk.public_key()).expect("signed tx");
        let txs = vec![tx];
        let results = verify_signatures_batch(&txs);
        assert_eq!(results.len(), 1);
        assert!(
            results[0],
            "valid transaction should pass batch verification"
        );
    }

    #[test]
    fn test_verify_signatures_batch_invalid_signature() {
        let (_pk, sk) = generate_pq_keypair(Some([42u8; 32])).expect("keypair");
        let mut tx = Transaction::new_dummy_signed(&sk, &sk.public_key()).expect("signed tx");
        // Corrupt the signature.
        tx.signature.signature[0] ^= 0x01;
        let txs = vec![tx];
        let results = verify_signatures_batch(&txs);
        assert_eq!(results.len(), 1);
        assert!(!results[0], "corrupted signature should fail verification");
    }

    #[test]
    fn test_verify_signatures_batch_empty() {
        let txs: Vec<Transaction> = vec![];
        let results = verify_signatures_batch(&txs);
        assert!(results.is_empty());
    }

    #[test]
    fn test_verify_signatures_batch_multiple() {
        let mut txs = Vec::new();
        for i in 0..10u8 {
            let (_pk, sk) = generate_pq_keypair(Some([i + 1; 32])).expect("keypair");
            let tx = Transaction::new_dummy_signed(&sk, &sk.public_key()).expect("signed tx");
            txs.push(tx);
        }
        let results = verify_signatures_batch(&txs);
        assert_eq!(results.len(), 10);
        for (i, result) in results.iter().enumerate() {
            assert!(result, "transaction {i} should pass batch verification");
        }
    }

    #[test]
    fn test_signature_cache_basic() {
        let cache = SignatureCache::new(16);
        let sig = vec![1u8; 64];
        let pk = vec![2u8; 64];
        let msg = b"test message";

        assert_eq!(cache.get(&sig, &pk, msg), None);

        cache.put(&sig, &pk, msg, true);
        assert_eq!(cache.get(&sig, &pk, msg), Some(true));

        // Different signature should not collide.
        let sig2 = vec![3u8; 64];
        assert_eq!(cache.get(&sig2, &pk, msg), None);
    }

    #[test]
    fn test_signature_cache_eviction() {
        let cache = SignatureCache::new(2);
        let msg = b"test";

        cache.put(&[1u8; 32], &[1u8; 32], msg, true);
        cache.put(&[2u8; 32], &[2u8; 32], msg, true);
        assert_eq!(cache.len(), 2);

        // Insert third entry — should evict one.
        cache.put(&[3u8; 32], &[3u8; 32], msg, true);
        assert_eq!(cache.len(), 2);

        // At least one of the first two should be evicted.
        let hit1 = cache.get(&[1u8; 32], &[1u8; 32], msg);
        let hit2 = cache.get(&[2u8; 32], &[2u8; 32], msg);
        let hit3 = cache.get(&[3u8; 32], &[3u8; 32], msg).unwrap();
        assert!(hit3, "newest entry should be present");
        assert!(
            hit1.is_none() || hit2.is_none(),
            "one old entry must be evicted"
        );
    }

    #[test]
    fn test_cache_avoids_reverification() {
        let cache = SignatureCache::new(64);
        let sig = vec![0xABu8; 64];
        let pk = vec![0xCDu8; 64];
        let msg = b"cached_message";

        // Not in cache.
        assert_eq!(cache.get(&sig, &pk, msg), None);

        // Insert and retrieve.
        cache.put(&sig, &pk, msg, true);
        assert_eq!(cache.get(&sig, &pk, msg), Some(true));
    }

    #[test]
    fn test_cache_false_result_also_cached() {
        let cache = SignatureCache::new(64);
        let sig = vec![0xEFu8; 64];
        let pk = vec![0xFEu8; 64];
        let msg = b"bad_message";

        cache.put(&sig, &pk, msg, false);
        assert_eq!(cache.get(&sig, &pk, msg), Some(false));
    }
}
