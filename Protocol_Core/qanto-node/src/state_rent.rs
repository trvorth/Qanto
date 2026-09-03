//! State Rent and Storage Bonds Module (QCP-014)
//!
//! Implements economic pricing for permanent state storage to prevent
//! unbounded state bloat. Users lock a bond proportional to state consumed,
//! and pay ongoing rent. When bond reaches zero, state is pruned after grace period.
//!
//! DETERMINISM: All arithmetic is integer-only (u128). No floating point.

use ahash::AHashMap as HashMap;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Storage bond per byte (one-time, in base units)
pub const STORAGE_BOND_PER_BYTE: u128 = 10_000; // 0.00001 QAN/byte

/// Storage rent per byte per epoch (in base units)
pub const STORAGE_RENT_PER_BYTE_PER_EPOCH: u128 = 100; // 0.0000001 QAN/byte/epoch

/// Epoch duration in blocks (~1 week at 1 block/min)
pub const EPOCH_DURATION_BLOCKS: u64 = 10_080;

/// Grace period before pruning (in epochs)
pub const PRUNING_GRACE_EPOCHS: u64 = 100;

/// State rent entry tracking bond and rent for a storage slot
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StateRentEntry {
    /// Key identifying the storage slot
    pub key: String,
    /// Size in bytes
    pub size_bytes: u128,
    /// Remaining bond (in base units)
    pub bond_remaining: u128,
    /// Epochs since last rent payment
    pub epochs_unpaid: u64,
    /// Block height when created
    pub created_at: u64,
    /// Whether marked for pruning
    pub marked_for_pruning: bool,
}

/// State rent manager
#[derive(Debug, Clone)]
pub struct StateRentManager {
    /// Map of storage key to rent entry
    pub entries: Arc<std::sync::RwLock<HashMap<String, StateRentEntry>>>,
    /// Current epoch number
    pub current_epoch: Arc<AtomicU64>,
    /// Total state size currently bonded
    pub total_bonded_bytes: Arc<AtomicU64>,
}

impl Default for StateRentManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StateRentManager {
    pub fn new() -> Self {
        Self {
            entries: Arc::new(std::sync::RwLock::new(HashMap::new())),
            current_epoch: Arc::new(AtomicU64::new(0)),
            total_bonded_bytes: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Calculate the required bond for a new storage slot of given size
    pub fn calculate_required_bond(size_bytes: u128) -> u128 {
        size_bytes.saturating_mul(STORAGE_BOND_PER_BYTE)
    }

    /// Calculate rent due for a slot after given number of epochs
    pub fn calculate_rent_due(size_bytes: u128, epochs: u64) -> u128 {
        size_bytes
            .saturating_mul(STORAGE_RENT_PER_BYTE_PER_EPOCH)
            .saturating_mul(epochs as u128)
    }

    /// Register a new storage slot with initial bond
    pub fn register_storage(
        &self,
        key: String,
        size_bytes: u128,
        bond: u128,
        block_height: u64,
    ) -> Result<(), String> {
        let required = Self::calculate_required_bond(size_bytes);
        if bond < required {
            return Err(format!(
                "Insufficient bond: required {}, provided {}",
                required, bond
            ));
        }

        let entry = StateRentEntry {
            key: key.clone(),
            size_bytes,
            bond_remaining: bond,
            epochs_unpaid: 0,
            created_at: block_height,
            marked_for_pruning: false,
        };

        if let Ok(mut entries) = self.entries.write() {
            entries.insert(key, entry);
            self.total_bonded_bytes
                .fetch_add(size_bytes as u64, Ordering::Relaxed);
            Ok(())
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Pay rent for a storage slot (extends bond life)
    pub fn pay_rent(&self, key: &str, amount: u128) -> Result<(), String> {
        if let Ok(mut entries) = self.entries.write() {
            if let Some(entry) = entries.get_mut(key) {
                entry.bond_remaining = entry.bond_remaining.saturating_add(amount);
                entry.epochs_unpaid = 0;
                entry.marked_for_pruning = false;
                Ok(())
            } else {
                Err("Storage slot not found".to_string())
            }
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Process epoch transition: deduct rent, mark exhausted bonds for pruning
    pub fn process_epoch(&self) {
        if let Ok(mut entries) = self.entries.write() {
            let epoch = self.current_epoch.load(Ordering::Relaxed);
            let mut total_size: u64 = 0;

            for entry in entries.values_mut() {
                entry.epochs_unpaid += 1;

                // Deduct rent from bond
                let rent = Self::calculate_rent_due(entry.size_bytes, 1);
                if entry.bond_remaining >= rent {
                    entry.bond_remaining -= rent;
                } else {
                    // Bond exhausted — mark for pruning after grace period
                    entry.bond_remaining = 0;
                    if entry.epochs_unpaid >= PRUNING_GRACE_EPOCHS {
                        entry.marked_for_pruning = true;
                    }
                }

                if !entry.marked_for_pruning {
                    total_size += entry.size_bytes as u64;
                }
            }

            self.total_bonded_bytes.store(total_size, Ordering::Relaxed);
            self.current_epoch.store(epoch + 1, Ordering::Relaxed);
        }
    }

    /// Prune all slots marked for pruning (returns freed bytes)
    pub fn prune(&self) -> u128 {
        if let Ok(mut entries) = self.entries.write() {
            let before = entries.len();
            entries.retain(|_, entry| !entry.marked_for_pruning);
            let pruned = before - entries.len();
            pruned as u128
        } else {
            0
        }
    }

    /// Check if a storage slot is still valid (has bond, not marked for pruning)
    pub fn is_valid(&self, key: &str) -> bool {
        if let Ok(entries) = self.entries.read() {
            entries
                .get(key)
                .map(|e| !e.marked_for_pruning && e.bond_remaining > 0)
                .unwrap_or(false)
        } else {
            false
        }
    }

    /// Get total bonded state size in bytes
    pub fn total_bonded_size(&self) -> u64 {
        self.total_bonded_bytes.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_required_bond() {
        let bond = StateRentManager::calculate_required_bond(1000);
        assert_eq!(bond, 10_000 * 1000);
    }

    #[test]
    fn test_calculate_rent_due() {
        let rent = StateRentManager::calculate_rent_due(1000, 1);
        assert_eq!(rent, 100 * 1000);
    }

    #[test]
    fn test_register_and_pay_rent() {
        let manager = StateRentManager::new();
        let bond = StateRentManager::calculate_required_bond(100);
        assert!(manager
            .register_storage("slot1".to_string(), 100, bond, 0)
            .is_ok());
        assert!(manager.is_valid("slot1"));
        assert!(manager.pay_rent("slot1", 1000).is_ok());
    }

    #[test]
    fn test_insufficient_bond_rejected() {
        let manager = StateRentManager::new();
        assert!(manager
            .register_storage("slot1".to_string(), 1000, 1, 0)
            .is_err());
    }

    #[test]
    fn test_epoch_deducts_rent() {
        let manager = StateRentManager::new();
        let bond = StateRentManager::calculate_required_bond(100);
        manager
            .register_storage("slot1".to_string(), 100, bond, 0)
            .unwrap();

        // Process epochs until rent exceeds bond
        for _ in 0..100 {
            manager.process_epoch();
        }

        // Bond should be exhausted
        assert!(!manager.is_valid("slot1"));
    }

    #[test]
    fn test_prune_marked_slots() {
        let manager = StateRentManager::new();
        let bond = StateRentManager::calculate_required_bond(100);
        manager
            .register_storage("slot1".to_string(), 100, bond, 0)
            .unwrap();

        // Process enough epochs to exhaust bond and trigger pruning
        for _ in 0..200 {
            manager.process_epoch();
        }

        let pruned = manager.prune();
        assert!(pruned > 0);
    }

    #[test]
    fn test_deterministic_no_f64() {
        // Verify all arithmetic is integer-only
        let bond = StateRentManager::calculate_required_bond(12345);
        let rent = StateRentManager::calculate_rent_due(12345, 42);
        assert_eq!(bond, 12345 * 10_000);
        assert_eq!(rent, 12345 * 100 * 42);
    }
}
