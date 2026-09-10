//! QCP-018 Bridge Security Tests
//!
//! This module tests the bridge security mechanisms as specified in QCP-018.
//! The bridge enables cross-chain asset transfers between Qanto and other chains.
//!
//! Tests cover:
//! - Bridge verifier activation and deactivation
//! - Deposit validation and processing
//! - Withdrawal validation and processing
//! - Multi-signature requirements for bridge operations
//! - Pause/unpause functionality for emergency stops
//! - Replay protection for bridge transactions

#![cfg(test)]

use qanto_consensus_primitives::{
    hash::{hash_v2, DomainV2, HashV2},
    consensus_parameters::SchemaVersion,
};

/// Represents a bridge verifier (multi-sig participant)
#[derive(Clone, Debug)]
struct BridgeVerifier {
    id: HashV2,
    weight: u64,
    active: bool,
}

/// Represents a bridge deposit from another chain
#[derive(Clone, Debug)]
struct BridgeDeposit {
    deposit_id: u64,
    source_chain_id: u32,
    sender: Vec<u8>,
    receiver: HashV2,
    amount: u128,
    token_id: HashV2,
    block_height: u64,
    confirmations: u64,
}

/// Represents a bridge withdrawal to another chain
#[derive(Clone, Debug)]
struct BridgeWithdrawal {
    withdrawal_id: u64,
    destination_chain_id: u32,
    sender: HashV2,
    receiver: Vec<u8>,
    amount: u128,
    token_id: HashV2,
    nonce: u64,
}

/// Represents a multi-signature approval
#[derive(Clone, Debug)]
struct MultiSigApproval {
    verifier_id: HashV2,
    operation_hash: HashV2,
    signature: Vec<u8>,
}

/// Bridge operation types
#[derive(Clone, Debug)]
enum BridgeOperation {
    Deposit(BridgeDeposit),
    Withdrawal(BridgeWithdrawal),
}

/// Error types for bridge operations
#[derive(Debug, PartialEq)]
enum BridgeError {
    /// Verifier is not active
    InactiveVerifier,
    /// Insufficient multi-sig weight
    InsufficientWeight,
    /// Deposit already processed (replay)
    AlreadyProcessed,
    /// Withdrawal nonce already used (replay)
    NonceAlreadyUsed,
    /// Bridge is paused
    BridgePaused,
    /// Invalid signature
    InvalidSignature,
    /// Insufficient confirmations
    InsufficientConfirmations,
    /// Invalid amount (zero or overflow)
    InvalidAmount,
    /// Unknown verifier
    UnknownVerifier,
    /// Operation hash mismatch
    OperationHashMismatch,
}

/// Bridge security manager
#[derive(Clone, Debug)]
struct BridgeSecurity {
    verifiers: Vec<BridgeVerifier>,
    threshold_numerator: u64,   // e.g., 2
    threshold_denominator: u64, // e.g., 3 (2/3 multisig)
    paused: bool,
    processed_deposits: Vec<u64>,
    used_nonces: Vec<u64>,
    min_confirmations: u64,
}

impl BridgeSecurity {
    /// Create a new bridge security instance
    fn new(
        verifiers: Vec<BridgeVerifier>,
        threshold_numerator: u64,
        threshold_denominator: u64,
        min_confirmations: u64,
    ) -> Self {
        Self {
            verifiers,
            threshold_numerator,
            threshold_denominator,
            paused: false,
            processed_deposits: Vec::new(),
            used_nonces: Vec::new(),
            min_confirmations,
        }
    }

    /// Get the total weight of active verifiers
    fn total_active_weight(&self) -> u64 {
        self.verifiers
            .iter()
            .filter(|v| v.active)
            .map(|v| v.weight)
            .sum()
    }

    /// Check if the bridge is paused
    fn is_paused(&self) -> bool {
        self.paused
    }

    /// Pause the bridge (emergency stop)
    fn pause(&mut self) {
        self.paused = true;
    }

    /// Unpause the bridge
    fn unpause(&mut self) {
        self.paused = false;
    }

    /// Activate a verifier
    fn activate_verifier(&mut self, verifier_id: &HashV2) -> Result<(), BridgeError> {
        let verifier = self
            .verifiers
            .iter_mut()
            .find(|v| v.id == *verifier_id)
            .ok_or(BridgeError::UnknownVerifier)?;
        verifier.active = true;
        Ok(())
    }

    /// Deactivate a verifier
    fn deactivate_verifier(&mut self, verifier_id: &HashV2) -> Result<(), BridgeError> {
        let verifier = self
            .verifiers
            .iter_mut()
            .find(|v| v.id == *verifier_id)
            .ok_or(BridgeError::UnknownVerifier)?;
        verifier.active = false;
        Ok(())
    }

    /// Compute the operation hash for a deposit
    fn compute_deposit_hash(deposit: &BridgeDeposit) -> HashV2 {
        let mut record = Vec::new();
        record.extend_from_slice(&deposit.deposit_id.to_be_bytes());
        record.extend_from_slice(&deposit.source_chain_id.to_be_bytes());
        record.extend_from_slice(&deposit.sender);
        record.extend_from_slice(deposit.receiver.as_bytes());
        record.extend_from_slice(&deposit.amount.to_be_bytes());
        record.extend_from_slice(deposit.token_id.as_bytes());
        record.extend_from_slice(&deposit.block_height.to_be_bytes());
        hash_v2(DomainV2::BridgeClaim, 0, 0, &record)
    }

    /// Compute the operation hash for a withdrawal
    fn compute_withdrawal_hash(withdrawal: &BridgeWithdrawal) -> HashV2 {
        let mut record = Vec::new();
        record.extend_from_slice(&withdrawal.withdrawal_id.to_be_bytes());
        record.extend_from_slice(&withdrawal.destination_chain_id.to_be_bytes());
        record.extend_from_slice(withdrawal.sender.as_bytes());
        record.extend_from_slice(&withdrawal.receiver);
        record.extend_from_slice(&withdrawal.amount.to_be_bytes());
        record.extend_from_slice(withdrawal.token_id.as_bytes());
        record.extend_from_slice(&withdrawal.nonce.to_be_bytes());
        hash_v2(DomainV2::BridgeClaim, 0, 0, &record)
    }

    /// Validate a deposit
    fn validate_deposit(&self, deposit: &BridgeDeposit) -> Result<(), BridgeError> {
        if self.paused {
            return Err(BridgeError::BridgePaused);
        }

        if deposit.amount == 0 {
            return Err(BridgeError::InvalidAmount);
        }

        if deposit.confirmations < self.min_confirmations {
            return Err(BridgeError::InsufficientConfirmations);
        }

        if self.processed_deposits.contains(&deposit.deposit_id) {
            return Err(BridgeError::AlreadyProcessed);
        }

        Ok(())
    }

    /// Validate a withdrawal
    fn validate_withdrawal(&self, withdrawal: &BridgeWithdrawal) -> Result<(), BridgeError> {
        if self.paused {
            return Err(BridgeError::BridgePaused);
        }

        if withdrawal.amount == 0 {
            return Err(BridgeError::InvalidAmount);
        }

        if self.used_nonces.contains(&withdrawal.nonce) {
            return Err(BridgeError::NonceAlreadyUsed);
        }

        Ok(())
    }

    /// Verify multi-sig approvals for an operation
    fn verify_multisig(
        &self,
        operation_hash: &HashV2,
        approvals: &[MultiSigApproval],
    ) -> Result<(), BridgeError> {
        if self.paused {
            return Err(BridgeError::BridgePaused);
        }

        let mut total_weight = 0u64;

        for approval in approvals {
            // Verify the verifier is known and active
            let verifier = self
                .verifiers
                .iter()
                .find(|v| v.id == approval.verifier_id)
                .ok_or(BridgeError::UnknownVerifier)?;

            if !verifier.active {
                return Err(BridgeError::InactiveVerifier);
            }

            // Verify the operation hash matches
            if approval.operation_hash != *operation_hash {
                return Err(BridgeError::OperationHashMismatch);
            }

            // Verify signature (simplified - in production would verify ML-DSA-65)
            if approval.signature.len() != 65 {
                return Err(BridgeError::InvalidSignature);
            }

            total_weight += verifier.weight;
        }

        let total_active = self.total_active_weight();
        // Check if we have enough weight: total_weight * denominator >= total_active * numerator
        if total_weight * self.threshold_denominator >= total_active * self.threshold_numerator {
            Ok(())
        } else {
            Err(BridgeError::InsufficientWeight)
        }
    }

    /// Process a deposit (marks it as processed)
    fn process_deposit(&mut self, deposit: &BridgeDeposit) -> Result<(), BridgeError> {
        self.validate_deposit(deposit)?;
        self.processed_deposits.push(deposit.deposit_id);
        Ok(())
    }

    /// Process a withdrawal (marks nonce as used)
    fn process_withdrawal(&mut self, withdrawal: &BridgeWithdrawal) -> Result<(), BridgeError> {
        self.validate_withdrawal(withdrawal)?;
        self.used_nonces.push(withdrawal.nonce);
        Ok(())
    }
}

/// Create a test verifier
fn create_verifier(seed: u8, weight: u64, active: bool) -> BridgeVerifier {
    let id = hash_v2(DomainV2::ValidatorId, 0, 0, &[seed; 32]);
    BridgeVerifier { id, weight, active }
}

/// Create a test deposit
fn create_deposit(id: u64, amount: u128, confirmations: u64) -> BridgeDeposit {
    BridgeDeposit {
        deposit_id: id,
        source_chain_id: 1,
        sender: vec![0xAB; 20],
        receiver: hash_v2(DomainV2::AccountId, 0, 0, b"receiver"),
        amount,
        token_id: HashV2::ZERO,
        block_height: 1000,
        confirmations,
    }
}

/// Create a test withdrawal
fn create_withdrawal(id: u64, nonce: u64, amount: u128) -> BridgeWithdrawal {
    BridgeWithdrawal {
        withdrawal_id: id,
        destination_chain_id: 1,
        sender: hash_v2(DomainV2::AccountId, 0, 0, b"sender"),
        receiver: vec![0xCD; 20],
        amount,
        token_id: HashV2::ZERO,
        nonce,
    }
}

/// Create a test approval
fn create_approval(verifier_id: HashV2, operation_hash: HashV2) -> MultiSigApproval {
    MultiSigApproval {
        verifier_id,
        operation_hash,
        signature: vec![0xEF; 65],
    }
}

// ============================================================================
// Bridge Verifier Activation Tests (QCP-018)
// ============================================================================

#[test]
fn test_bridge_creation_with_verifiers() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
        create_verifier(3, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);
    assert_eq!(bridge.total_active_weight(), 300);
    assert!(!bridge.is_paused());
}

#[test]
fn test_activate_verifier() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, false),
    ];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);
    assert_eq!(bridge.total_active_weight(), 100);

    bridge.activate_verifier(&verifiers[1].id).unwrap();
    assert_eq!(bridge.total_active_weight(), 200);
}

#[test]
fn test_deactivate_verifier() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
    ];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);
    assert_eq!(bridge.total_active_weight(), 200);

    bridge.deactivate_verifier(&verifiers[0].id).unwrap();
    assert_eq!(bridge.total_active_weight(), 100);
}

#[test]
fn test_activate_unknown_verifier_fails() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let unknown_id = hash_v2(DomainV2::ValidatorId, 0, 0, &[99; 32]);
    assert_eq!(
        bridge.activate_verifier(&unknown_id),
        Err(BridgeError::UnknownVerifier)
    );
}

#[test]
fn test_deactivate_unknown_verifier_fails() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let unknown_id = hash_v2(DomainV2::ValidatorId, 0, 0, &[99; 32]);
    assert_eq!(
        bridge.deactivate_verifier(&unknown_id),
        Err(BridgeError::UnknownVerifier)
    );
}

// ============================================================================
// Deposit Validation Tests
// ============================================================================

#[test]
fn test_valid_deposit_accepted() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 1000, 10);
    assert!(bridge.validate_deposit(&deposit).is_ok());
}

#[test]
fn test_zero_amount_deposit_rejected() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 0, 10);
    assert_eq!(
        bridge.validate_deposit(&deposit),
        Err(BridgeError::InvalidAmount)
    );
}

#[test]
fn test_insufficient_confirmations_rejected() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 1000, 3); // Only 3 confirmations, need 6
    assert_eq!(
        bridge.validate_deposit(&deposit),
        Err(BridgeError::InsufficientConfirmations)
    );
}

#[test]
fn test_duplicate_deposit_rejected() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 1000, 10);
    bridge.process_deposit(&deposit).unwrap();

    // Try to process the same deposit again
    assert_eq!(
        bridge.validate_deposit(&deposit),
        Err(BridgeError::AlreadyProcessed)
    );
}

#[test]
fn test_deposit_at_exact_confirmations() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 1000, 6); // Exactly 6 confirmations
    assert!(bridge.validate_deposit(&deposit).is_ok());
}

// ============================================================================
// Withdrawal Validation Tests
// ============================================================================

#[test]
fn test_valid_withdrawal_accepted() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let withdrawal = create_withdrawal(1, 1, 1000);
    assert!(bridge.validate_withdrawal(&withdrawal).is_ok());
}

#[test]
fn test_zero_amount_withdrawal_rejected() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let withdrawal = create_withdrawal(1, 1, 0);
    assert_eq!(
        bridge.validate_withdrawal(&withdrawal),
        Err(BridgeError::InvalidAmount)
    );
}

#[test]
fn test_duplicate_nonce_rejected() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let withdrawal = create_withdrawal(1, 1, 1000);
    bridge.process_withdrawal(&withdrawal).unwrap();

    // Try to process another withdrawal with the same nonce
    let withdrawal2 = create_withdrawal(2, 1, 2000);
    assert_eq!(
        bridge.validate_withdrawal(&withdrawal2),
        Err(BridgeError::NonceAlreadyUsed)
    );
}

#[test]
fn test_different_nonces_accepted() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let withdrawal1 = create_withdrawal(1, 1, 1000);
    let withdrawal2 = create_withdrawal(2, 2, 2000);

    assert!(bridge.process_withdrawal(&withdrawal1).is_ok());
    assert!(bridge.process_withdrawal(&withdrawal2).is_ok());
}

// ============================================================================
// Multi-Signature Requirement Tests
// ============================================================================

#[test]
fn test_multisig_with_sufficient_weight() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
        create_verifier(3, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    // 2 out of 3 verifiers approve (200/300 = 2/3)
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, operation_hash),
    ];

    assert!(bridge.verify_multisig(&operation_hash, &approvals).is_ok());
}

#[test]
fn test_multisig_with_insufficient_weight() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
        create_verifier(3, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    // Only 1 out of 3 verifiers approve (100/300 = 1/3 < 2/3)
    let approvals = vec![create_approval(verifiers[0].id, operation_hash)];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::InsufficientWeight)
    );
}

#[test]
fn test_multisig_with_inactive_verifier() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, false), // Inactive
        create_verifier(3, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    // Try to use inactive verifier
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, operation_hash), // Inactive
    ];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::InactiveVerifier)
    );
}

#[test]
fn test_multisig_with_unknown_verifier() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    let unknown_id = hash_v2(DomainV2::ValidatorId, 0, 0, &[99; 32]);
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(unknown_id, operation_hash),
    ];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::UnknownVerifier)
    );
}

#[test]
fn test_multisig_with_wrong_operation_hash() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");
    let wrong_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"wrong-operation");

    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, wrong_hash), // Wrong hash
    ];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::OperationHashMismatch)
    );
}

#[test]
fn test_multisig_with_invalid_signature() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    let mut approval = create_approval(verifiers[0].id, operation_hash);
    approval.signature = vec![0xAB; 32]; // Wrong signature length

    let approvals = vec![approval, create_approval(verifiers[1].id, operation_hash)];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::InvalidSignature)
    );
}

#[test]
fn test_multisig_with_all_verifiers() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
        create_verifier(3, 100, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    // All 3 verifiers approve
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, operation_hash),
        create_approval(verifiers[2].id, operation_hash),
    ];

    assert!(bridge.verify_multisig(&operation_hash, &approvals).is_ok());
}

// ============================================================================
// Pause/Unpause Functionality Tests
// ============================================================================

#[test]
fn test_pause_bridge() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    assert!(!bridge.is_paused());
    bridge.pause();
    assert!(bridge.is_paused());
}

#[test]
fn test_unpause_bridge() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    bridge.pause();
    assert!(bridge.is_paused());
    bridge.unpause();
    assert!(!bridge.is_paused());
}

#[test]
fn test_deposit_rejected_when_paused() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    bridge.pause();

    let deposit = create_deposit(1, 1000, 10);
    assert_eq!(
        bridge.validate_deposit(&deposit),
        Err(BridgeError::BridgePaused)
    );
}

#[test]
fn test_withdrawal_rejected_when_paused() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    bridge.pause();

    let withdrawal = create_withdrawal(1, 1, 1000);
    assert_eq!(
        bridge.validate_withdrawal(&withdrawal),
        Err(BridgeError::BridgePaused)
    );
}

#[test]
fn test_multisig_rejected_when_paused() {
    let verifiers = vec![
        create_verifier(1, 100, true),
        create_verifier(2, 100, true),
    ];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    bridge.pause();

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, operation_hash),
    ];

    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::BridgePaused)
    );
}

#[test]
fn test_operations_work_after_unpause() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    bridge.pause();
    bridge.unpause();

    // Deposit should work
    let deposit = create_deposit(1, 1000, 10);
    assert!(bridge.validate_deposit(&deposit).is_ok());

    // Withdrawal should work
    let withdrawal = create_withdrawal(1, 1, 1000);
    assert!(bridge.validate_withdrawal(&withdrawal).is_ok());
}

// ============================================================================
// Replay Protection Tests
// ============================================================================

#[test]
fn test_deposit_replay_protection() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(42, 1000, 10);

    // First processing should succeed
    assert!(bridge.process_deposit(&deposit).is_ok());

    // Second processing should fail
    assert_eq!(
        bridge.process_deposit(&deposit),
        Err(BridgeError::AlreadyProcessed)
    );
}

#[test]
fn test_withdrawal_replay_protection() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let withdrawal = create_withdrawal(1, 42, 1000);

    // First processing should succeed
    assert!(bridge.process_withdrawal(&withdrawal).is_ok());

    // Second processing with same nonce should fail
    let withdrawal2 = create_withdrawal(2, 42, 2000);
    assert_eq!(
        bridge.process_withdrawal(&withdrawal2),
        Err(BridgeError::NonceAlreadyUsed)
    );
}

#[test]
fn test_multiple_deposits_different_ids() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let mut bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    for i in 1..=10 {
        let deposit = create_deposit(i, 1000 * i as u128, 10);
        assert!(bridge.process_deposit(&deposit).is_ok());
    }

    // All should be processed
    assert_eq!(bridge.processed_deposits.len(), 10);
}

// ============================================================================
// Edge Case Tests
// ============================================================================

#[test]
fn test_empty_verifiers() {
    let bridge = BridgeSecurity::new(vec![], 2, 3, 6);
    assert_eq!(bridge.total_active_weight(), 0);
}

#[test]
fn test_single_verifier_multisig() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers.clone(), 1, 1, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");
    let approvals = vec![create_approval(verifiers[0].id, operation_hash)];

    // 1/1 threshold should work with single verifier
    assert!(bridge.verify_multisig(&operation_hash, &approvals).is_ok());
}

#[test]
fn test_uneven_weights_multisig() {
    let verifiers = vec![
        create_verifier(1, 50, true),
        create_verifier(2, 100, true),
        create_verifier(3, 150, true),
    ];
    let bridge = BridgeSecurity::new(verifiers.clone(), 2, 3, 6);

    let operation_hash = hash_v2(DomainV2::BridgeClaim, 0, 0, b"operation");

    // Verifiers 1+2 = 150/300 = 1/2 < 2/3
    let approvals = vec![
        create_approval(verifiers[0].id, operation_hash),
        create_approval(verifiers[1].id, operation_hash),
    ];
    assert_eq!(
        bridge.verify_multisig(&operation_hash, &approvals),
        Err(BridgeError::InsufficientWeight)
    );

    // Verifiers 2+3 = 250/300 = 5/6 > 2/3
    let approvals = vec![
        create_approval(verifiers[1].id, operation_hash),
        create_approval(verifiers[2].id, operation_hash),
    ];
    assert!(bridge.verify_multisig(&operation_hash, &approvals).is_ok());
}

#[test]
fn test_deposit_hash_uniqueness() {
    let deposit1 = create_deposit(1, 1000, 10);
    let deposit2 = create_deposit(2, 1000, 10);

    let hash1 = BridgeSecurity::compute_deposit_hash(&deposit1);
    let hash2 = BridgeSecurity::compute_deposit_hash(&deposit2);

    assert_ne!(hash1, hash2);
}

#[test]
fn test_withdrawal_hash_uniqueness() {
    let withdrawal1 = create_withdrawal(1, 1, 1000);
    let withdrawal2 = create_withdrawal(2, 2, 1000);

    let hash1 = BridgeSecurity::compute_withdrawal_hash(&withdrawal1);
    let hash2 = BridgeSecurity::compute_withdrawal_hash(&withdrawal2);

    assert_ne!(hash1, hash2);
}

#[test]
fn test_large_deposit_amount() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, u128::MAX, 10);
    assert!(bridge.validate_deposit(&deposit).is_ok());
}

#[test]
fn test_max_confirmations() {
    let verifiers = vec![create_verifier(1, 100, true)];
    let bridge = BridgeSecurity::new(verifiers, 2, 3, 6);

    let deposit = create_deposit(1, 1000, u64::MAX);
    assert!(bridge.validate_deposit(&deposit).is_ok());
}
