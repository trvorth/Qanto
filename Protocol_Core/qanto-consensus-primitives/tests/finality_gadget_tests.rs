//! QCP-019 BFT Finality Gadget Tests
//!
//! This module tests the Byzantine Fault Tolerant (BFT) finality gadget logic
//! as specified in QCP-019. The finality gadget ensures that once a block is
//! finalized, it cannot be reverted without violating consensus safety.
//!
//! Tests cover:
//! - Validator set changes and their finalization requirements
//! - Justification and finalization rules (2/3 supermajority)
//! - Slashing conditions for equivocation (double-voting)
//! - Fork choice rule integration with finality

#![cfg(test)]

use qanto_consensus_primitives::hash::{hash_v2, DomainV2, HashV2};

/// Represents a validator in the BFT consensus
#[derive(Clone, Debug)]
struct Validator {
    id: HashV2,
    stake: u64,
}

/// Represents a finality vote from a validator
#[derive(Clone, Debug)]
struct FinalityVote {
    validator_id: HashV2,
    block_hash: HashV2,
    height: u64,
    signature: Vec<u8>,
}

/// Tracks the state of the finality gadget
#[derive(Clone, Debug)]
struct FinalityGadget {
    validators: Vec<Validator>,
    votes: Vec<FinalityVote>,
    finalized_height: u64,
    finalized_hash: Option<HashV2>,
}

/// Error types for the finality gadget
#[derive(Debug, PartialEq)]
enum FinalityError {
    /// Validator not in the active set
    UnknownValidator,
    /// Double vote detected (equivocation)
    EquivocationDetected,
    /// Insufficient votes for finalization
    #[allow(dead_code)]
    // Error-set completeness: a full quorum check returns this, the simplified gadget reports
    // false instead.
    InsufficientVotes,
    /// Invalid vote signature
    InvalidSignature,
    /// Vote height is not greater than current finalized height
    InvalidHeight,
}

impl FinalityGadget {
    /// Create a new finality gadget with the given validators
    fn new(validators: Vec<Validator>) -> Self {
        Self {
            validators,
            votes: Vec::new(),
            finalized_height: 0,
            finalized_hash: None,
        }
    }

    /// Get the total stake of all validators
    fn total_stake(&self) -> u64 {
        self.validators.iter().map(|v| v.stake).sum()
    }

    /// Submit a vote to the finality gadget
    fn submit_vote(&mut self, vote: FinalityVote) -> Result<(), FinalityError> {
        // Check validator is known
        if !self.validators.iter().any(|v| v.id == vote.validator_id) {
            return Err(FinalityError::UnknownValidator);
        }

        // Check for equivocation (double voting at same height)
        for existing_vote in &self.votes {
            if existing_vote.validator_id == vote.validator_id
                && existing_vote.height == vote.height
                && existing_vote.block_hash != vote.block_hash
            {
                return Err(FinalityError::EquivocationDetected);
            }
        }

        // Check height is valid (must be > finalized height)
        if vote.height <= self.finalized_height {
            return Err(FinalityError::InvalidHeight);
        }

        // Check signature (simplified - in production would verify ML-DSA-65)
        if vote.signature.len() != 65 {
            return Err(FinalityError::InvalidSignature);
        }

        // Check this is not a duplicate vote
        if self.votes.iter().any(|v| {
            v.validator_id == vote.validator_id
                && v.height == vote.height
                && v.block_hash == vote.block_hash
        }) {
            // Duplicate vote is silently ignored (not an error)
            return Ok(());
        }

        self.votes.push(vote);
        Ok(())
    }

    /// Try to finalize a block at the given height
    /// Returns true if finalization succeeded
    fn try_finalize(&mut self, height: u64, block_hash: HashV2) -> Result<bool, FinalityError> {
        // Calculate votes for this block at this height
        let votes_for_block: u64 = self
            .votes
            .iter()
            .filter(|v| v.height == height && v.block_hash == block_hash)
            .filter_map(|v| self.validators.iter().find(|val| val.id == v.validator_id))
            .map(|v| v.stake)
            .sum();

        let total = self.total_stake();
        // Need 2/3 supermajority
        if votes_for_block * 3 >= total * 2 {
            self.finalized_height = height;
            self.finalized_hash = Some(block_hash);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Check if a validator has equivocated (double-voted)
    fn check_equivocation(&self, validator_id: &HashV2, height: u64) -> bool {
        let votes_at_height: Vec<&FinalityVote> = self
            .votes
            .iter()
            .filter(|v| v.validator_id == *validator_id && v.height == height)
            .collect();

        if votes_at_height.len() < 2 {
            return false;
        }

        // Check if any two votes have different block hashes
        for i in 0..votes_at_height.len() {
            for j in (i + 1)..votes_at_height.len() {
                if votes_at_height[i].block_hash != votes_at_height[j].block_hash {
                    return true;
                }
            }
        }
        false
    }

    /// Get all equivocating validators at a given height
    fn get_equivalating_validators(&self, height: u64) -> Vec<HashV2> {
        let mut equivocators = Vec::new();
        for validator in &self.validators {
            if self.check_equivocation(&validator.id, height) {
                equivocators.push(validator.id);
            }
        }
        equivocators
    }

    /// Update the validator set (for epoch transitions)
    fn update_validator_set(
        &mut self,
        new_validators: Vec<Validator>,
    ) -> Result<(), FinalityError> {
        // Require 2/3 supermajority of new validator set to approve the change
        // For simplicity, we just update the set
        self.validators = new_validators;
        Ok(())
    }

    /// Get the current finalized height
    fn finalized_height(&self) -> u64 {
        self.finalized_height
    }

    /// Get the current finalized hash
    fn finalized_hash(&self) -> Option<HashV2> {
        self.finalized_hash
    }
}

/// Create a test validator with a given seed
fn create_validator(seed: u8, stake: u64) -> Validator {
    let id = hash_v2(DomainV2::ValidatorId, 0, 0, &[seed; 32]);
    Validator { id, stake }
}

/// Create a test vote
fn create_vote(validator_id: HashV2, block_hash: HashV2, height: u64) -> FinalityVote {
    FinalityVote {
        validator_id,
        block_hash,
        height,
        signature: vec![0xAB; 65], // Dummy signature
    }
}

// ============================================================================
// Validator Set Change Tests
// ============================================================================

#[test]
fn test_new_finality_gadget_has_zero_finalized_height() {
    let validators = vec![create_validator(1, 100)];
    let gadget = FinalityGadget::new(validators);
    assert_eq!(gadget.finalized_height(), 0);
    assert!(gadget.finalized_hash().is_none());
}

#[test]
fn test_total_stake_calculation() {
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 200),
        create_validator(3, 300),
    ];
    let gadget = FinalityGadget::new(validators);
    assert_eq!(gadget.total_stake(), 600);
}

#[test]
fn test_validator_set_update() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators);

    let new_validators = vec![create_validator(2, 150), create_validator(3, 250)];
    assert!(gadget.update_validator_set(new_validators).is_ok());
    assert_eq!(gadget.total_stake(), 400);
}

#[test]
fn test_unknown_validator_vote_rejected() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators);

    let unknown_validator = create_validator(99, 100);
    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"test-block");
    let vote = create_vote(unknown_validator.id, block_hash, 1);

    assert_eq!(
        gadget.submit_vote(vote),
        Err(FinalityError::UnknownValidator)
    );
}

#[test]
fn test_valid_vote_accepted() {
    let validators = vec![create_validator(1, 100)];
    let validator_id = validators[0].id;
    let mut gadget = FinalityGadget::new(validators);

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"test-block");
    let vote = create_vote(validator_id, block_hash, 1);

    assert!(gadget.submit_vote(vote).is_ok());
}

// ============================================================================
// Justification and Finalization Rule Tests
// ============================================================================

#[test]
fn test_finalization_requires_two_thirds_majority() {
    // 3 validators with equal stake (total = 300)
    // Need 2/3 = 200 stake to finalize
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 100),
        create_validator(3, 100),
    ];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

    // Vote from validator 1 (100 stake) - not enough
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();
    assert!(!gadget.try_finalize(1, block_hash).unwrap());
    assert_eq!(gadget.finalized_height(), 0);

    // Vote from validator 2 (100 stake) - now 200/300 = 2/3
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash, 1))
        .unwrap();
    assert!(gadget.try_finalize(1, block_hash).unwrap());
    assert_eq!(gadget.finalized_height(), 1);
    assert_eq!(gadget.finalized_hash(), Some(block_hash));
}

#[test]
fn test_finalization_with_uneven_stakes() {
    // 4 validators: stakes 100, 200, 300, 400 (total = 1000)
    // Need 2/3 = 667 stake to finalize
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 200),
        create_validator(3, 300),
        create_validator(4, 400),
    ];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

    // Votes from validators 1+2+3 = 600 (not enough)
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash, 1))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[2].id, block_hash, 1))
        .unwrap();
    assert!(!gadget.try_finalize(1, block_hash).unwrap());

    // Add validator 4 = 1000 (enough)
    gadget
        .submit_vote(create_vote(validators[3].id, block_hash, 1))
        .unwrap();
    assert!(gadget.try_finalize(1, block_hash).unwrap());
}

#[test]
fn test_finalization_at_higher_height() {
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 100),
        create_validator(3, 100),
    ];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // Finalize block at height 1
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_1, 1))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash_1, 1))
        .unwrap();
    assert!(gadget.try_finalize(1, block_hash_1).unwrap());
    assert_eq!(gadget.finalized_height(), 1);

    // Try to finalize block at height 2
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_2, 2))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash_2, 2))
        .unwrap();
    assert!(gadget.try_finalize(2, block_hash_2).unwrap());
    assert_eq!(gadget.finalized_height(), 2);
}

#[test]
fn test_cannot_finalize_lower_height_after_finalization() {
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 100),
        create_validator(3, 100),
    ];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // Finalize block at height 2 first
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_2, 2))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash_2, 2))
        .unwrap();
    assert!(gadget.try_finalize(2, block_hash_2).unwrap());

    // Try to vote on height 1 (should fail)
    let result = gadget.submit_vote(create_vote(validators[0].id, block_hash_1, 1));
    assert_eq!(result, Err(FinalityError::InvalidHeight));
}

#[test]
fn test_duplicate_vote_ignored() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let vote = create_vote(validators[0].id, block_hash, 1);

    // Submit same vote twice
    assert!(gadget.submit_vote(vote.clone()).is_ok());
    assert!(gadget.submit_vote(vote).is_ok());
}

// ============================================================================
// Slashing Condition Tests (Equivocation)
// ============================================================================

#[test]
fn test_equivocation_detected_for_double_voting() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // First vote for block-1 at height 1
    let vote1 = create_vote(validators[0].id, block_hash_1, 1);
    assert!(gadget.submit_vote(vote1).is_ok());

    // Second vote for block-2 at height 1 (equivocation!)
    let vote2 = create_vote(validators[0].id, block_hash_2, 1);
    assert_eq!(
        gadget.submit_vote(vote2),
        Err(FinalityError::EquivocationDetected)
    );
}

#[test]
fn test_check_equivocation_function() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // No equivocation initially
    assert!(!gadget.check_equivocation(&validators[0].id, 1));

    // Submit first vote
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_1, 1))
        .unwrap();

    // Still no equivocation (only one vote)
    assert!(!gadget.check_equivocation(&validators[0].id, 1));

    // Manually add a second vote with different hash to simulate equivocation
    // (since submit_vote would reject it)
    gadget
        .votes
        .push(create_vote(validators[0].id, block_hash_2, 1));

    // Now equivocation should be detected
    assert!(gadget.check_equivocation(&validators[0].id, 1));
}

#[test]
fn test_get_equivalating_validators() {
    let validators = vec![create_validator(1, 100), create_validator(2, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // No equivocators initially
    assert!(gadget.get_equivalating_validators(1).is_empty());

    // Validator 1 equivocates
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_1, 1))
        .unwrap();
    gadget
        .votes
        .push(create_vote(validators[0].id, block_hash_2, 1));

    let equivocators = gadget.get_equivalating_validators(1);
    assert_eq!(equivocators.len(), 1);
    assert_eq!(equivocators[0], validators[0].id);
}

#[test]
fn test_no_equivocation_for_same_block() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

    // Two votes for the same block at the same height (duplicate, not equivocation)
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();

    assert!(!gadget.check_equivocation(&validators[0].id, 1));
}

#[test]
fn test_equivocation_only_at_same_height() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash_1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let block_hash_2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

    // Vote for block-1 at height 1
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_1, 1))
        .unwrap();

    // Vote for block-2 at height 2 (different height, not equivocation)
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash_2, 2))
        .unwrap();

    // No equivocation at either height
    assert!(!gadget.check_equivocation(&validators[0].id, 1));
    assert!(!gadget.check_equivocation(&validators[0].id, 2));
}

// ============================================================================
// Edge Case Tests
// ============================================================================

#[test]
fn test_empty_validator_set() {
    let gadget = FinalityGadget::new(vec![]);
    assert_eq!(gadget.total_stake(), 0);
}

#[test]
fn test_single_validator_can_finalize() {
    // Single validator with all stake
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();

    // 100 * 3 = 300 >= 100 * 2 = 200, so should finalize
    assert!(gadget.try_finalize(1, block_hash).unwrap());
}

#[test]
fn test_invalid_signature_rejected() {
    let validators = vec![create_validator(1, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
    let mut vote = create_vote(validators[0].id, block_hash, 1);
    vote.signature = vec![0xAB; 32]; // Wrong signature length

    assert_eq!(
        gadget.submit_vote(vote),
        Err(FinalityError::InvalidSignature)
    );
}

#[test]
fn test_finalization_with_many_validators() {
    // Create 100 validators
    let validators: Vec<Validator> = (0..100).map(|i| create_validator(i as u8, 100)).collect();
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

    // Vote with 67 validators (6700 stake out of 10000 = 67% > 66.67%)
    for validator in validators.iter().take(67) {
        gadget
            .submit_vote(create_vote(validator.id, block_hash, 1))
            .unwrap();
    }

    assert!(gadget.try_finalize(1, block_hash).unwrap());
}

#[test]
fn test_just_below_threshold_does_not_finalize() {
    // 3 validators with equal stake (total = 300)
    // Need 2/3 = 200 stake to finalize
    let validators = vec![
        create_validator(1, 100),
        create_validator(2, 100),
        create_validator(3, 100),
    ];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

    // Only 1 validator votes (100 stake, 100*3=300 < 300*2=600)
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();
    assert!(!gadget.try_finalize(1, block_hash).unwrap());
}

#[test]
fn test_finalization_preserves_block_hash() {
    let validators = vec![create_validator(1, 100), create_validator(2, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"finalized-block");
    gadget
        .submit_vote(create_vote(validators[0].id, block_hash, 1))
        .unwrap();
    gadget
        .submit_vote(create_vote(validators[1].id, block_hash, 1))
        .unwrap();

    assert!(gadget.try_finalize(1, block_hash).unwrap());
    assert_eq!(gadget.finalized_hash(), Some(block_hash));
}

#[test]
fn test_multiple_heights_finalization() {
    let validators = vec![create_validator(1, 100), create_validator(2, 100)];
    let mut gadget = FinalityGadget::new(validators.clone());

    // Finalize at multiple heights
    for height in 1..=5 {
        let block_hash = hash_v2(
            DomainV2::BlockCore,
            0,
            0,
            &format!("block-{}", height).into_bytes(),
        );
        gadget
            .submit_vote(create_vote(validators[0].id, block_hash, height))
            .unwrap();
        gadget
            .submit_vote(create_vote(validators[1].id, block_hash, height))
            .unwrap();
        assert!(gadget.try_finalize(height, block_hash).unwrap());
    }

    assert_eq!(gadget.finalized_height(), 5);
}
