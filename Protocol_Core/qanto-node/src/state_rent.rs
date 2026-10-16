//! QCP-016 — State Rent and Storage Bonds (EPOCH-RENT), DORMANT.
//!
//! Status: mechanism complete, ACTIVATION SENTINELED. Nothing here runs on
//! the live chain until a governance vote sets RENT_ACTIVATION_HEIGHT to a
//! real block height (the FSCP pattern). Every parameter below is overridable
//! by that vote before activation.
//!
//! User-approved design (clarify 2026-10-16, recommended options taken on a
//! 60m timeout — all conservative):
//!   * ADDRESS-LEVEL storage bond: an owner posts a bond by sending coins
//!     to a hash-derived escrow (the delegation/treasury pattern; no wire
//!     format change — a Transfer with `metadata["bond"] = "true"`).
//!   * WALL-CLOCK epoch via block timestamps: a pure function of the
//!     APPLIED BLOCK's timestamp (consensus data — the clock-drift guard
//!     enforces monotonicity; the sweep is deterministic on every node,
//!     drift-safe regardless of block pace).
//!   * GRANDFATHER: bonds apply only to state CREATED after activation.
//!     Pre-existing UTXOs stay rent-free (fair-launch-compatible; legacy
//!     state is bounded by history).
//!
//! Conservation properties (the delegation/escrow precedent):
//!   * Rent is deducted from the POSTED BOND — never from a spendable
//!     balance. No confiscation: an owner who lets a bond lapse loses only
//!     unclaimed storage capacity, never coins they can still spend.
//!   * Bond coins live in a keyless hash-derived escrow spendable ONLY by
//!     the owner (the signature-bound owner is granted exactly that), so
//!     every UTXO conservation rule holds unchanged.
//!   * The sweep is a pure function of (block timestamp, persisted bond
//!     records) — no wall-clock reads, no node-local mutable state.

use my_blockchain::qanto_hash::QantoHasher;
use serde::{Deserialize, Serialize};

/// ACTIVATION SENTINEL (QCP-016): u64::MAX until a governance vote sets a
/// real height. Everything in this module branches on
/// `rent_active_at(height)` and is inert at the sentinel.
pub const RENT_ACTIVATION_HEIGHT: u64 = u64::MAX;

/// Epoch length in SECONDS (wall-clock). One week: a rent epoch has the
/// same wall-clock meaning regardless of the chain's block pace (the live
/// testnet mines ~1 block/s; a block-count epoch would drift with any
/// target-block-time change).
pub const EPOCH_SECS: u64 = 7 * 24 * 60 * 60;

/// One-time bond per byte of state (creation pricing is already live via
/// the storage fee; this is the RENT escrow's per-byte sizing for the
/// ONGOING charge).
pub const STORAGE_RENT_PER_BYTE_PER_EPOCH: u128 = 100; // 1e-7 QAN/byte/epoch

/// Grace period (epochs) after a bond is exhausted before the address's
/// post-activation state is servable-refused (inputs from an expired
/// address are rejected at validation).
pub const RENT_GRACE_EPOCHS: u64 = 100;

/// Is rent active at this block height? Pure function of height.
pub fn rent_active_at(height: u64) -> bool {
    height >= RENT_ACTIVATION_HEIGHT
}

/// The wall-clock rent epoch containing this block timestamp.
/// Deterministic: every node derives the same epoch from the same applied
/// block. Pure function of the block timestamp (consensus data).
pub fn epoch_at(timestamp_ms: u64) -> u64 {
    (timestamp_ms / 1000) / EPOCH_SECS
}

/// Per-epoch rent for `state_bytes` of occupied state.
pub fn rent_for(state_bytes: u64) -> u128 {
    STORAGE_RENT_PER_BYTE_PER_EPOCH * state_bytes as u128
}

/// Decode a 64-char hex account address into its 32 bytes.
fn decode_account_32(address: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(address)
        .map_err(|e| format!("storage bond: account address is not hex: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "storage bond: account address must be 32 bytes (64 hex chars), got {} bytes",
            bytes.len()
        ));
    }
    let arr: [u8; 32] = bytes
        .try_into()
        .expect("length checked above");
    Ok(arr)
}

/// The (keyless, hash-derived) storage-bond escrow for an owner on a chain.
/// EXACT derivation family as the delegation escrow (QCP-021 §2.1, treasury
/// pattern QCP-015 §3): domain-separated QantoHasher preimage binding the
/// identity scheme version, chain id, signature suite, and the owner's
/// 32-byte account address. Per-owner escrows cannot collide, and the
/// address can never collide with key-derived accounts.
pub fn storage_bond_escrow_address_v2(
    network_chain_id: u32,
    owner: &str,
) -> Result<String, String> {
    let owner_bytes = decode_account_32(owner)?;
    let mut hasher = QantoHasher::new();
    hasher.update(b"QANTO\0STATE-BOND\0");
    hasher.update(2u16.to_be_bytes()); // identity scheme version (v2)
    hasher.update(network_chain_id.to_be_bytes());
    hasher.update(0x0201u16.to_be_bytes()); // ML-DSA-65 suite id
    hasher.update(owner_bytes);
    let bytes: [u8; 32] = hasher.finalize();
    Ok(hex::encode(bytes))
}

/// Human-readable prefix of [`bond_db_key`] keys, for startup/sweep scans.
pub const BOND_DB_PREFIX: &str = "BOND:";

/// DB key for an owner's persisted bond record: `BOND:<owner>`
/// (absolute value; last-write-wins, restart-restore without replay).
pub fn bond_db_key(owner: &str) -> Vec<u8> {
    format!("BOND:{owner}").into_bytes()
}

/// A persisted storage bond: the escrowed rent balance and the sweep
/// watermark. Absolute values (no delta arithmetic) — restart-safe.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StorageBondRecord {
    /// Remaining bond (base units) in the escrow.
    pub remaining: u128,
    /// State bytes this bond covers (the owner's post-activation footprint;
    /// updated by the sweep to the address's current occupancy).
    pub state_bytes: u64,
    /// The epoch through which rent has been charged (watermark; the sweep
    /// charges (current_epoch - last_charged_epoch - 1) epochs).
    pub last_charged_epoch: u64,
    /// The epoch at which `remaining` first hit zero (grace clock start);
    /// None while the bond is positive.
    pub exhausted_at_epoch: Option<u64>,
}

impl Default for StorageBondRecord {
    fn default() -> Self {
        Self {
            remaining: 0,
            state_bytes: 0,
            last_charged_epoch: 0,
            exhausted_at_epoch: None,
        }
    }
}

impl StorageBondRecord {
    /// Advance the sweep watermark: charge rent for every epoch in
    /// [last_charged_epoch, current_epoch) — `last_charged_epoch` is the
    /// first epoch the bond OWES (set at posting). Bond saturates at zero;
    /// exhaustion marks the grace clock start.
    pub fn sweep_to(&mut self, current_epoch: u64) {
        if current_epoch <= self.last_charged_epoch {
            return;
        }
        let elapsed = current_epoch - self.last_charged_epoch;
        if elapsed > 0 {
            let due = rent_for(self.state_bytes) * elapsed as u128;
            if due >= self.remaining {
                self.remaining = 0;
                if self.exhausted_at_epoch.is_none() {
                    self.exhausted_at_epoch = Some(current_epoch);
                }
            } else {
                self.remaining -= due;
            }
        }
        self.last_charged_epoch = current_epoch;
    }

    /// May the address still SERVE state (are its post-activation inputs
    /// spendable)? A positive bond: yes. An exhausted bond inside the
    /// grace window: yes. Past grace: no — validation refuses the inputs.
    pub fn servable_at(&self, current_epoch: u64) -> bool {
        match self.exhausted_at_epoch {
            None => true,
            Some(exhausted) => current_epoch.saturating_sub(exhausted) < RENT_GRACE_EPOCHS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinel_is_dormant() {
        // At the sentinel nothing is active — at any real height.
        assert!(!rent_active_at(0));
        assert!(!rent_active_at(u64::MAX - 1));
        assert!(rent_active_at(u64::MAX));
    }

    #[test]
    fn epoch_is_pure_function_of_timestamp() {
        assert_eq!(epoch_at(0), 0);
        // One epoch = 604,800 s = 604,800,000 ms.
        assert_eq!(epoch_at(604_800_000), 1);
        assert_eq!(epoch_at(604_800_001), 1);
        assert_eq!(epoch_at(1_209_600_000), 2);
        // Monotonic in the timestamp.
        let mut last = 0;
        for t in (0..5).map(|i| i * 300_000_000) {
            let e = epoch_at(t);
            assert!(e >= last);
            last = e;
        }
    }

    #[test]
    fn escrow_is_per_owner_and_deterministic() {
        let owner = "aa".repeat(32);
        let a = storage_bond_escrow_address_v2(1234, &owner).unwrap();
        assert_eq!(a, storage_bond_escrow_address_v2(1234, &owner).unwrap());
        assert_ne!(a, storage_bond_escrow_address_v2(1234, &"ab".repeat(32)).unwrap());
        assert_ne!(a, storage_bond_escrow_address_v2(1235, &owner).unwrap());
        assert_eq!(a.len(), 64);
        // Malformed owner addresses fail closed.
        assert!(storage_bond_escrow_address_v2(1234, "zz").is_err());
    }

    #[test]
    fn sweep_charges_elapsed_epochs_and_saturates() {
        // 1 KB of state: 1024 bytes * 100 = 102,400 per epoch.
        let mut bond = StorageBondRecord {
            remaining: 1_000_000,
            state_bytes: 1024,
            last_charged_epoch: 0,
            exhausted_at_epoch: None,
        };
        // Owes from epoch 0: the epoch-1 sweep charges epoch 0.
        bond.sweep_to(1);
        assert_eq!(bond.remaining, 1_000_000 - 102_400);
        bond.sweep_to(3);
        assert_eq!(bond.remaining, 1_000_000 - 3 * 102_400, "epochs 0,1,2");
        assert!(bond.servable_at(3));
        // Exhaustion: grace clock starts, servable during grace.
        bond.sweep_to(20);
        assert_eq!(bond.remaining, 0);
        assert_eq!(bond.exhausted_at_epoch, Some(20));
        assert!(bond.servable_at(20 + RENT_GRACE_EPOCHS - 1));
        assert!(!bond.servable_at(20 + RENT_GRACE_EPOCHS));
        // Repeated sweeps are idempotent at the watermark.
        bond.sweep_to(20);
        assert_eq!(bond.remaining, 0);
    }

    #[test]
    fn sweep_is_not_retroactive_on_fresh_bonds() {
        // A bond posted at epoch 100 owes FROM epoch 100 — never 0..99.
        // The epoch-101 sweep charges exactly epoch 100 (one epoch), and a
        // same-epoch sweep charges nothing.
        let mut bond = StorageBondRecord {
            remaining: 1_000_000,
            state_bytes: 1024,
            last_charged_epoch: 100,
            exhausted_at_epoch: None,
        };
        bond.sweep_to(100);
        assert_eq!(bond.remaining, 1_000_000, "same-epoch sweep: free");
        bond.sweep_to(101);
        assert_eq!(bond.remaining, 1_000_000 - 102_400, "exactly one epoch");
    }

    #[test]
    fn bond_record_round_trips() {
        let r = StorageBondRecord {
            remaining: 42,
            state_bytes: 7,
            last_charged_epoch: 9,
            exhausted_at_epoch: Some(11),
        };
        let bytes = serde_json::to_vec(&r).unwrap();
        let back: StorageBondRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, r);
    }
}
