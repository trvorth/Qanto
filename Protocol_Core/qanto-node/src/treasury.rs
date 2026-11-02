//! On-Chain Treasury Module (QCP-015)
//!
//! Implements a treasury that receives a configurable fraction of block rewards
//! and fees, with governance-controlled disbursements.
//!
//! DETERMINISM: All arithmetic is integer-only (u128). No floating point.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use ahash::AHashMap as HashMap;
use serde::{Deserialize, Serialize};

/// Treasury address (derived from protocol constants)
pub const TREASURY_ADDRESS: &str = "qanto1treasury000000000000000000000000000000000";

/// Fraction of each coinbase paid to the treasury, in percent.
pub const TREASURY_PERCENTAGE: u128 = 10;

/// Denominator for [`TREASURY_PERCENTAGE`] (percent).
pub const TREASURY_DENOMINATOR: u128 = 100;

/// First block height whose coinbase MUST carry the treasury split
/// (QCP-015 activation). Blocks BELOW this height follow the pre-treasury
/// rule (single producer output) and remain valid — the historical chain
/// replays unchanged. Blocks at/above MUST carry the producer + treasury
/// outputs, at both the producer and both validation sites. This is the
/// testnet activation height (first block produced after the 2026-10-08
/// deployment); a future network sets its own value at genesis/governance
/// time.
pub const TREASURY_ACTIVATION_HEIGHT: u64 = 51_341;

/// Whether a block at `height` follows the QCP-015 treasury coinbase rules.
#[inline]
pub fn treasury_active_at(height: u64) -> bool {
    height >= TREASURY_ACTIVATION_HEIGHT
}

/// Governance parameters
pub const PROPOSAL_VOTING_BLOCKS: u64 = 1000; // ~1 week at 1 block/min
pub const PROPOSAL_QUORUM_PERCENT: u128 = 10; // 10% of total stake must vote
pub const PROPOSAL_APPROVAL_THRESHOLD: u128 = 67; // 67% of votes must approve
pub const PROPOSAL_TIMELOCK_BLOCKS: u64 = 100; // 100 blocks between approval and execution

/// Treasury disbursement proposal status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
    Executed,
    Expired,
}

/// Treasury disbursement proposal
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DisbursementProposal {
    /// Unique proposal ID
    pub id: String,
    /// Proposer address
    pub proposer: String,
    /// Recipient address
    pub recipient: String,
    /// Amount to disburse (in base units)
    pub amount: u128,
    /// Block height when created
    pub created_at: u64,
    /// Current status
    pub status: ProposalStatus,
    /// Votes in favor (stake-weighted)
    pub votes_for: u128,
    /// Votes against (stake-weighted)
    pub votes_against: u128,
    /// Total stake at proposal creation (for quorum)
    pub total_stake_at_creation: u128,
    /// Block height when voting ends
    pub voting_ends_at: u64,
    /// Block height when execution allowed (after timelock)
    pub executable_at: u64,
}

/// Treasury state
#[derive(Debug, Clone)]
pub struct Treasury {
    /// Fast approximate balance gauge (non-authoritative; wraps above u64::MAX)
    pub balance: Arc<AtomicU64>,
    /// Authoritative balance (u128) to avoid silent truncation above u64::MAX
    pub total_deposited: Arc<std::sync::Mutex<u128>>,
    /// Active proposals
    pub proposals: Arc<std::sync::RwLock<HashMap<String, DisbursementProposal>>>,
    /// Total stake (for quorum calculation)
    pub total_stake: Arc<AtomicU64>,
    /// Proposal counter for ID generation
    pub proposal_counter: Arc<AtomicU64>,
}

impl Default for Treasury {
    fn default() -> Self {
        Self::new()
    }
}

impl Treasury {
    pub fn new() -> Self {
        Self {
            balance: Arc::new(AtomicU64::new(0)),
            total_deposited: Arc::new(std::sync::Mutex::new(0)),
            proposals: Arc::new(std::sync::RwLock::new(HashMap::new())),
            total_stake: Arc::new(AtomicU64::new(0)),
            proposal_counter: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Calculate treasury share of a block reward
    pub fn calculate_treasury_share(block_reward: u128) -> u128 {
        block_reward.saturating_mul(TREASURY_PERCENTAGE) / TREASURY_DENOMINATOR
    }

    // NOTE: Treasury balances are tracked as u128 internally to avoid silent
    // truncation above u64::MAX (genesis prefund alone is 21e18 > u64::MAX).
    // The AtomicU64 is retained only as a fast approximate gauge; the
    // authoritative balance is `total_deposited` below.
    /// Add funds to treasury (from block reward)
    pub fn deposit(&self, amount: u128) {
        // Use the u128 authoritative counter to avoid silent truncation.
        if let Ok(mut total) = self.total_deposited.lock() {
            *total = total.saturating_add(amount);
        }
        // Best-effort gauge (wraps, non-authoritative).
        self.balance
            .fetch_add((amount & u64::MAX as u128) as u64, Ordering::Relaxed);
    }

    /// Get current treasury balance (authoritative, u128)
    pub fn balance_u128(&self) -> u128 {
        if let Ok(total) = self.total_deposited.lock() {
            *total
        } else {
            0
        }
    }

    /// Get current treasury balance (legacy u64 gauge; non-authoritative)
    pub fn balance(&self) -> u64 {
        self.balance.load(Ordering::Relaxed)
    }

    /// Submit a new disbursement proposal
    pub fn submit_proposal(
        &self,
        proposer: String,
        recipient: String,
        amount: u128,
        block_height: u64,
    ) -> Result<String, String> {
        if amount == 0 {
            return Err("Amount must be non-zero".to_string());
        }

        let id = format!("prop-{}", self.proposal_counter.load(Ordering::Relaxed));
        let total_stake = self.total_stake.load(Ordering::Relaxed) as u128;

        let proposal = DisbursementProposal {
            id: id.clone(),
            proposer,
            recipient,
            amount,
            created_at: block_height,
            status: ProposalStatus::Pending,
            votes_for: 0,
            votes_against: 0,
            total_stake_at_creation: total_stake,
            voting_ends_at: block_height + PROPOSAL_VOTING_BLOCKS,
            executable_at: block_height + PROPOSAL_VOTING_BLOCKS + PROPOSAL_TIMELOCK_BLOCKS,
        };

        if let Ok(mut proposals) = self.proposals.write() {
            proposals.insert(id.clone(), proposal);
            self.proposal_counter.fetch_add(1, Ordering::Relaxed);
            Ok(id)
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Vote on a proposal
    pub fn vote(
        &self,
        proposal_id: &str,
        voter_stake: u128,
        approve: bool,
        block_height: u64,
    ) -> Result<(), String> {
        if let Ok(mut proposals) = self.proposals.write() {
            if let Some(proposal) = proposals.get_mut(proposal_id) {
                if proposal.status != ProposalStatus::Pending {
                    return Err("Proposal is not pending".to_string());
                }
                if block_height > proposal.voting_ends_at {
                    return Err("Voting period has ended".to_string());
                }

                if approve {
                    proposal.votes_for += voter_stake;
                } else {
                    proposal.votes_against += voter_stake;
                }
                Ok(())
            } else {
                Err("Proposal not found".to_string())
            }
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Finalize a proposal (check quorum and approval threshold)
    pub fn finalize_proposal(
        &self,
        proposal_id: &str,
        block_height: u64,
    ) -> Result<ProposalStatus, String> {
        if let Ok(mut proposals) = self.proposals.write() {
            if let Some(proposal) = proposals.get_mut(proposal_id) {
                if proposal.status != ProposalStatus::Pending {
                    return Ok(proposal.status);
                }
                if block_height <= proposal.voting_ends_at {
                    return Err("Voting period not yet ended".to_string());
                }

                // Check quorum
                let total_votes = proposal.votes_for + proposal.votes_against;
                let quorum = proposal.total_stake_at_creation * PROPOSAL_QUORUM_PERCENT / 100;
                if total_votes < quorum {
                    proposal.status = ProposalStatus::Rejected;
                    return Ok(proposal.status);
                }

                // Check approval threshold
                let approval_threshold = total_votes * PROPOSAL_APPROVAL_THRESHOLD / 100;
                if proposal.votes_for >= approval_threshold {
                    proposal.status = ProposalStatus::Approved;
                } else {
                    proposal.status = ProposalStatus::Rejected;
                }
                Ok(proposal.status)
            } else {
                Err("Proposal not found".to_string())
            }
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Execute an approved proposal (disburse funds)
    pub fn execute_proposal(&self, proposal_id: &str, block_height: u64) -> Result<u128, String> {
        if let Ok(mut proposals) = self.proposals.write() {
            if let Some(proposal) = proposals.get_mut(proposal_id) {
                if proposal.status != ProposalStatus::Approved {
                    return Err("Proposal is not approved".to_string());
                }
                if block_height < proposal.executable_at {
                    return Err("Timelock not yet expired".to_string());
                }

                let balance = self.balance.load(Ordering::Relaxed) as u128;
                if proposal.amount > balance {
                    return Err("Insufficient treasury balance".to_string());
                }

                self.balance
                    .fetch_sub(proposal.amount as u64, Ordering::Relaxed);
                proposal.status = ProposalStatus::Executed;
                Ok(proposal.amount)
            } else {
                Err("Proposal not found".to_string())
            }
        } else {
            Err("Failed to acquire write lock".to_string())
        }
    }

    /// Get proposal by ID
    pub fn get_proposal(&self, id: &str) -> Option<DisbursementProposal> {
        if let Ok(proposals) = self.proposals.read() {
            proposals.get(id).cloned()
        } else {
            None
        }
    }
}

/// Derive the canonical on-chain treasury address for a network (QCP-015 §3).
///
/// The QCP draft's literal (`qanto1treasury…`) is a wallet-format placeholder;
/// every real V2 account address on this chain is 64-char lowercase hex derived
/// from a domain-separated QantoHasher preimage. The treasury follows the
/// same canonical pattern with its own domain (`QANTO\0TREASURY\0`), binding
/// the identity scheme version, the network chain id, and the signature
/// suite, with a zero-length "key" so it can never collide with (or be
/// replayed as) a key-derived account — key-derived identities require the
/// 1952-byte ML-DSA-65 length and hash different length metadata.
pub fn treasury_address_v2(network_chain_id: u32) -> String {
    let mut hasher = my_blockchain::qanto_hash::QantoHasher::new();
    hasher.update(b"QANTO\0TREASURY\0");
    hasher.update(2u16.to_be_bytes()); // identity scheme version (v2)
    hasher.update(network_chain_id.to_be_bytes());
    hasher.update(0x0201u16.to_be_bytes()); // ML-DSA-65 suite id
    hasher.update(0u32.to_be_bytes()); // zero-length key: protocol-owned, not key-derived
    let bytes: [u8; 32] = hasher.finalize();
    hex::encode(bytes)
}

/// Deterministic QCP-015 coinbase split: (treasury_share, producer_share).
///
/// `reward / 100 * 10` to the treasury, the exact remainder to the producer —
/// integer-only, overflow-safe, and the shares always sum to `reward`, so
/// the existing `total_coinbase_output == block.reward` consensus checks
/// keep holding unchanged for any reward value (no dust, no rounding leak).
#[inline]
pub fn split_reward(reward: u128) -> (u128, u128) {
    let treasury_share = (reward / TREASURY_DENOMINATOR).saturating_mul(TREASURY_PERCENTAGE);
    let producer_share = reward - treasury_share;
    (treasury_share, producer_share)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_treasury_share() {
        let share = Treasury::calculate_treasury_share(100_000);
        assert_eq!(share, 10_000);
    }

    #[test]
    fn test_deposit_and_balance() {
        let treasury = Treasury::new();
        treasury.deposit(50_000);
        assert_eq!(treasury.balance(), 50_000);
    }

    #[test]
    fn test_submit_proposal() {
        let treasury = Treasury::new();
        treasury.deposit(100_000);
        let id =
            treasury.submit_proposal("proposer1".to_string(), "recipient1".to_string(), 10_000, 0);
        assert!(id.is_ok());
        assert!(treasury.get_proposal(&id.unwrap()).is_some());
    }

    #[test]
    fn test_vote_and_finalize() {
        let treasury = Treasury::new();
        treasury.deposit(100_000);
        treasury.total_stake.store(1000, Ordering::Relaxed);

        let id = treasury
            .submit_proposal("proposer1".to_string(), "recipient1".to_string(), 10_000, 0)
            .unwrap();

        // Vote in favor with majority stake
        assert!(treasury.vote(&id, 600, true, 100).is_ok());

        // Finalize after voting period
        let status = treasury.finalize_proposal(&id, PROPOSAL_VOTING_BLOCKS + 1);
        assert!(status.is_ok());
        assert_eq!(status.unwrap(), ProposalStatus::Approved);
    }

    #[test]
    fn test_execute_after_timelock() {
        let treasury = Treasury::new();
        treasury.deposit(100_000);
        treasury.total_stake.store(1000, Ordering::Relaxed);

        let id = treasury
            .submit_proposal("proposer1".to_string(), "recipient1".to_string(), 10_000, 0)
            .unwrap();

        treasury.vote(&id, 600, true, 100).unwrap();
        treasury
            .finalize_proposal(&id, PROPOSAL_VOTING_BLOCKS + 1)
            .unwrap();

        // Try to execute before timelock
        assert!(treasury
            .execute_proposal(&id, PROPOSAL_VOTING_BLOCKS + 2)
            .is_err());

        // Execute after timelock
        let amount =
            treasury.execute_proposal(&id, PROPOSAL_VOTING_BLOCKS + PROPOSAL_TIMELOCK_BLOCKS + 1);
        assert!(amount.is_ok());
        assert_eq!(amount.unwrap(), 10_000);
        assert_eq!(treasury.balance(), 90_000);
    }

    #[test]
    fn test_insufficient_balance_rejected() {
        let treasury = Treasury::new();
        treasury.deposit(1000);
        treasury.total_stake.store(1000, Ordering::Relaxed);

        let id = treasury
            .submit_proposal(
                "proposer1".to_string(),
                "recipient1".to_string(),
                100_000, // More than balance
                0,
            )
            .unwrap();

        treasury.vote(&id, 600, true, 100).unwrap();
        treasury
            .finalize_proposal(&id, PROPOSAL_VOTING_BLOCKS + 1)
            .unwrap();

        // Should fail due to insufficient balance
        assert!(treasury
            .execute_proposal(&id, PROPOSAL_VOTING_BLOCKS + PROPOSAL_TIMELOCK_BLOCKS + 1)
            .is_err());
    }

    #[test]
    fn test_deterministic_no_f64() {
        let share = Treasury::calculate_treasury_share(123456789);
        assert_eq!(share, 12345678); // 10% of 123456789
    }

    #[test]
    fn treasury_address_v2_is_canonical_and_chain_bound() {
        // 64-char lowercase hex, exactly like every other V2 account address.
        let a = treasury_address_v2(1234);
        assert_eq!(a.len(), 64);
        assert!(a
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        // Stable across calls.
        assert_eq!(a, treasury_address_v2(1234));
        // Bound to the network chain id.
        assert_ne!(a, treasury_address_v2(4321));
    }

    #[test]
    fn split_reward_is_exact_for_all_shapes() {
        // Round value: 10 / 90.
        assert_eq!(split_reward(100), (10, 90));
        // Zero.
        assert_eq!(split_reward(0), (0, 0));
        // Below denominator: treasury 0, producer keeps everything.
        assert_eq!(split_reward(99), (0, 99));
        // Non-round value: shares conserve the reward exactly (no dust).
        let r: u128 = 123_456_789_012_345_678_901;
        let (t, p) = split_reward(r);
        assert_eq!(t + p, r);
        assert_eq!(t, r / 100 * 10);
        // u128::MAX must not panic.
        let (t, p) = split_reward(u128::MAX);
        assert_eq!(t.wrapping_add(p), u128::MAX);
        // A real testnet coinbase: subsidy 100 QAN + 1 QAN fee = 101 QAN.
        let reward: u128 = 101 * crate::QANTO_SCALE;
        let (t, p) = split_reward(reward);
        assert_eq!(t, reward / 10);
        assert_eq!(t + p, reward);
    }

    #[test]
    fn treasury_activation_boundary_is_exact() {
        // One below activation: pre-treasury rule.
        assert!(!treasury_active_at(TREASURY_ACTIVATION_HEIGHT - 1));
        // At activation: treasury rule active.
        assert!(treasury_active_at(TREASURY_ACTIVATION_HEIGHT));
        // Genesis and all historical heights are pre-activation.
        assert!(!treasury_active_at(0));
        // Far future: still active.
        assert!(treasury_active_at(u64::MAX));
    }
}
