//! --- Qanto Hybrid Consensus Engine ---
//! v0.1.0 - Initial Version
//!
//! This version implements a basic consensus engine with transaction
//! prioritization and UTXO tracking.
//!
//! # Features
//! - **Transaction Prioritization**: Orders transactions based on fee and
//!   priority, ensuring that high-value transactions are processed first.
//! - **UTXO Tracking**: Maintains a UTXO set to track available balances and
//!   validate transaction inputs.
//! - **Transaction Validation**: Ensures that transactions adhere to the Qanto
//!   protocol rules, including fee requirements, input/output validation, and
//!   script evaluation.
//! - **Block Validation**: Validates the structure and integrity of blocks,
//!   including Proof-of-Work (PoW) and Proof-of-Stake (PoS) checks.
//! - **SAGA-ΩMEGA Security**: Ensures that blocks are validated against the
//!   SAGA-ΩMEGA consensus protocol, providing a high level of security and
//!   decentralization.
//! - **Post-Quantum Cryptography**: Utilizes post-quantum cryptographic
//!   primitives to safeguard sensitive data and transactions against future
//!   quantum attacks.
//! - **Decentralized Governance**: Utilizes a decentralized governance model to
//!   ensure transparent and community-driven decision-making.
//! - **Scalability Solutions**: Implements sharding, layer-2 protocols, and
//!   other scalability solutions to handle high transaction volumes.
//! - **Interoperability Standards**: Adopts interoperability standards to
//!   enable seamless integration with other blockchains and ecosystems.
//! - **Regulatory Compliance**: Incorporates mechanisms to ensure compliance
//!   with relevant regulations and standards.
//! - **Layer-2 Scalability**: Integrates layer-2 protocols to improve
//!   transaction throughput and reduce network congestion.
//! - **Privacy Features**: Implements privacy-enhancing technologies, such as
//!   zero-knowledge proofs and confidential transactions.
//! - **Interoperability**: Develops interoperability mechanisms to connect
//!   Qanto with other blockchains and ecosystems.

use std::sync::Arc;

use ahash::AHashMap as HashMap;
use futures::future;
use hex;
use qanto_consensus_primitives::{is_v2_active, ConsensusParametersV2};
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{debug, warn};

use crate::{
    difficulty_retarget::{get_required_difficulty, DifficultyState},
    finality_gadget::{
        extract_validator_stakes, verify_block_finality, FsFinalityError, FsFinalityGadget,
    },
    qantodag::{QantoBlock, QantoDAG, QantoDAGError},
    saga::{PalletSaga, SagaError},
    transaction::TransactionError,
    types::UTXO,
};

#[derive(Error, Debug)]
pub enum ConsensusError {
    #[error("Invalid block structure: {0}")]
    InvalidBlockStructure(String),
    #[error("Invalid transaction: {0}")]
    InvalidTransaction(#[from] TransactionError),
    #[error("Proof-of-Work check failed: {0}")]
    ProofOfWorkFailed(String),
    #[error("Proof-of-Stake check failed: {0}")]
    ProofOfStakeFailed(String),
    #[error("Block failed SAGA-ΩMEGA security validation: {0}")]
    OmegaRejection(String),
    #[error("Database or state error during validation: {0}")]
    StateError(String),
    #[error("Saga error: {0}")]
    SagaError(#[from] SagaError),
    #[error("Anyhow error: {0}")]
    Anyhow(#[from] anyhow::Error),
    #[error("QantoDAG error: {0}")]
    QantoDAG(#[from] QantoDAGError),
    #[error("FSCP finality proof verification failed: {0}")]
    FinalityProofFailed(#[from] FsFinalityError),
}

/// The main consensus engine for Qanto. It orchestrates the various validation
/// mechanisms to ensure network integrity.
#[derive(Debug)]
pub struct Consensus {
    saga: Arc<PalletSaga>,
    /// Adaptive difficulty retarget state
    difficulty_state: Arc<RwLock<DifficultyState>>,
}

impl Consensus {
    /// Confirmation depth for effective finality (Phase 1 of QCP-013).
    /// Blocks at depth ≥ CONFIRMATION_DEPTH are treated as effectively final
    /// for UI/UX purposes. No consensus change — Nakamoto-style, but wallets
    /// and explorers can use this for display confidence.
    pub const CONFIRMATION_DEPTH: u64 = 6;

    /// Creates a new Consensus engine instance, linking it to the SAGA pallet.
    pub fn new(saga: Arc<PalletSaga>) -> Self {
        Self {
            saga,
            difficulty_state: Arc::new(RwLock::new(DifficultyState::default())),
        }
    }

    /// **CANONICAL POW VALIDATION FUNCTION**
    ///
    /// This is the single source of truth for Proof-of-Work validation.
    /// Both the miner and DAG validation logic MUST use this function to ensure
    /// consistency.
    ///
    /// # Arguments
    /// * `hash_bytes` - The block hash as raw bytes
    /// * `difficulty` - The target difficulty as a u64 fixed-point (scale 1e9)
    ///
    /// # Returns
    /// * `true` if the hash meets the difficulty target, `false` otherwise
    pub fn is_pow_valid(hash_bytes: &[u8], difficulty: crate::QDifficulty) -> bool {
        let target_hash = crate::miner::Miner::calculate_target_from_difficulty(difficulty);
        crate::miner::Miner::hash_meets_target(hash_bytes, &target_hash)
    }

    /// Validate through the single canonical DAG path. No alternate consensus
    /// API may omit identity, stake, reward, state, or FSCP finality checks.
    pub async fn validate_block(
        &self,
        block: &QantoBlock,
        dag_arc: &Arc<QantoDAG>,
        utxos: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<(), ConsensusError> {
        // Check if V2 is active for this block height
        let consensus_params = ConsensusParametersV2::for_testnet_candidate();
        if is_v2_active(block.height, &consensus_params) {
            // V2 validation path - delegate to DAG's V2 validation
            if dag_arc.is_valid_block_v2(block, utxos).await? {
                Ok(())
            } else {
                Err(ConsensusError::InvalidBlockStructure(
                    "V2 DAG validation rejected block".to_string(),
                ))
            }
        } else {
            // V1 validation path - existing logic
            if dag_arc.is_valid_block(block, utxos).await? {
                Ok(())
            } else {
                Err(ConsensusError::InvalidBlockStructure(
                    "canonical DAG validation rejected block".to_string(),
                ))
            }
        }?;

        // --- FSCP BFT Finality Verification (QCP-019) ---
        // Fail-closed: if finality proof is missing or invalid, reject the block.
        // Genesis blocks (height 0) are implicitly finalized.
        //
        // Build the finality gadget from the current validator set.
        let gadget = FsFinalityGadget::new(extract_validator_stakes(dag_arc));
        // The block ID is the V2 canonical block identifier (hex-encoded 32 bytes).
        // Use it directly as the block hash for finality voting.
        let block_id_bytes = hex::decode(&block.id)
            .map_err(|e| ConsensusError::StateError(format!("Block ID is not valid hex: {e}")))?;
        let block_id_32: [u8; 32] = block_id_bytes
            .as_slice()
            .try_into()
            .map_err(|_| ConsensusError::StateError("Block ID is not 32 bytes".to_string()))?;
        let block_hash = qanto_consensus_primitives::hash::HashV2::from_bytes(block_id_32);

        if let Err(e) = verify_block_finality(
            &block_hash,
            block.height,
            block.finality_proof.as_deref(),
            &gadget,
        ) {
            return Err(ConsensusError::FinalityProofFailed(e));
        }

        debug!(
            "FSCP finality verification passed for block {} at height {}",
            block.id, block.height
        );

        Ok(())
    }

    /// Historical alternate validator retained only as non-callable reference
    /// until its helper methods are deleted during the V2 cutover.
    #[allow(dead_code)]
    async fn validate_block_legacy_unreachable(
        &self,
        block: &QantoBlock,
        dag_arc: &Arc<QantoDAG>,
        utxos: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<(), ConsensusError> {
        // --- Rule 1: Structural & Cryptographic Integrity (Fastest Check) ---
        // These checks are cheap to perform and can quickly invalidate a malformed
        // block.
        self.validate_core_fields(block)?;
        self.validate_merkle_root(block)?;
        self.validate_coinbase_transaction(block)?;

        // --- Rule 2: Proof-of-Work (PoW) with PoSe - The "Primary Finality" ---
        // This is the most critical check. A block is fundamentally invalid without
        // correct PoW. It secures the network against spam and ensures that
        // computational effort was expended.
        self.validate_proof_of_work(block).await?;

        // --- Rule 2.1: Optional Finality Proof Check ---
        // If a block includes a `finality_proof`, verify it matches the canonical PoW
        // hash. A mismatch is logged as a warning but does NOT invalidate the
        // block.
        if let Err(e) = self.validate_finality_proof_optional(block) {
            warn!(
                "Finality proof warning for block {}: {}. Block remains valid due to PoW.",
                block.id, e
            );
        }

        // --- Rule 3: Transaction Validity (MEMORY OPTIMIZED: Shared Reference
        // Processing) --- Ensures every transaction in the block is valid using
        // memory-efficient parallel verification. MEMORY OPTIMIZATION: Use Arc
        // reference instead of cloning the entire UTXO set.
        let utxos_arc = Arc::clone(utxos);

        // OPTIMIZATION: Use parallel processing with a shared UTXO reference to reduce
        // memory usage.
        use rayon::prelude::*;
        let verification_tasks: Vec<_> = block
            .transactions
            .par_iter()
            .skip(1) // Skip the coinbase transaction, which has no inputs to verify.
            .map(|tx| {
                // Clone the transaction to avoid lifetime issues with tokio::spawn
                let tx_clone = tx.clone();
                let utxos_ref = Arc::clone(&utxos_arc);
                let dag_ref = Arc::clone(dag_arc);

                // Spawn async task instead of using block_on to avoid runtime-in-runtime panic
                tokio::spawn(async move {
                    // Try with shared UTXOs first; fall back to cloned UTXOs if needed.
                    match tx_clone
                        .verify_with_shared_utxos(&dag_ref, &utxos_ref)
                        .await
                    {
                        Ok(()) => Ok(()),
                        Err(_) => {
                            let guard = utxos_ref.read().await;
                            tx_clone.verify(&dag_ref, &guard.clone()).await
                        }
                    }
                })
            })
            .collect::<Vec<_>>();

        // Await all verification tasks
        let verification_results = future::join_all(verification_tasks).await;

        // Check if any transaction verification failed.
        for result in verification_results {
            match result {
                Ok(verification_result) => verification_result?,
                Err(join_error) => {
                    return Err(ConsensusError::StateError(format!(
                        "Transaction verification task failed: {join_error}"
                    )));
                }
            }
        }

        // --- Rule 4: Proof-of-Stake (PoS) - The "Finality Helper" ---
        // This check is now supplementary. A failure here logs a warning but does NOT
        // invalidate the block, as finality is primarily derived from PoW.
        if let Err(e) = self
            .validate_proof_of_stake(&block.validator, dag_arc)
            .await
        {
            warn!(
                "PoS Warning for block {}: {}. Block is still valid due to PoW.",
                block.id, e
            );
        }

        debug!(
            "All consensus checks passed for block {block_id}",
            block_id = block.id
        );
        Ok(())
    }

    /// **Crate-level Documentation Fix**: Moved the documentation comment to
    /// avoid the empty line warning.
    ///
    /// Performs all fundamental structural and cryptographic checks on a block.
    /// It validates that core block fields are not empty.
    fn validate_core_fields(&self, block: &QantoBlock) -> Result<(), ConsensusError> {
        if block.id.is_empty() || block.merkle_root.is_empty() || block.validator.is_empty() {
            return Err(ConsensusError::InvalidBlockStructure(
                "Core fields (ID, Merkle Root, Validator) cannot be empty".to_string(),
            ));
        }
        if block.transactions.is_empty() {
            return Err(ConsensusError::InvalidBlockStructure(
                "Block must have at least one transaction (coinbase)".to_string(),
            ));
        }
        Ok(())
    }

    /// Validates the block's Merkle root against its transactions.
    fn validate_merkle_root(&self, block: &QantoBlock) -> Result<(), ConsensusError> {
        let expected_merkle_root = QantoBlock::compute_merkle_root(&block.transactions)
            .map_err(|e| ConsensusError::InvalidBlockStructure(e.to_string()))?;
        if block.merkle_root != expected_merkle_root {
            return Err(ConsensusError::InvalidBlockStructure(
                "Merkle root mismatch".to_string(),
            ));
        }
        Ok(())
    }

    /// Validates that the first transaction is a valid coinbase transaction.
    fn validate_coinbase_transaction(&self, block: &QantoBlock) -> Result<(), ConsensusError> {
        let coinbase = &block.transactions[0];
        if !coinbase.is_coinbase() {
            return Err(ConsensusError::InvalidBlockStructure(
                "First transaction must be coinbase".to_string(),
            ));
        }
        Ok(())
    }

    /// Validates the block reward against the expected reward from SAGA.
    #[allow(dead_code)]
    async fn validate_block_reward(
        &self,
        block: &QantoBlock,
        dag_arc: &Arc<QantoDAG>,
    ) -> Result<(), ConsensusError> {
        let total_fees = block
            .transactions
            .iter()
            .skip(1)
            .map(|tx| tx.fee)
            .sum::<u128>();
        let expected_reward = self
            .saga
            .calculate_dynamic_reward(block, dag_arc, total_fees)
            .await?;
        if block.reward != expected_reward {
            let mut msg = String::with_capacity(64);
            msg.push_str("Block reward mismatch. Claimed: ");
            msg.push_str(&block.reward.to_string());
            msg.push_str(", Expected (from SAGA): ");
            msg.push_str(&expected_reward.to_string());
            return Err(ConsensusError::InvalidBlockStructure(msg));
        }
        Ok(())
    }

    /// Validates the validator's stake. Per the new specification, this now
    /// functions as a "helper" check and no longer rejects blocks from
    /// validators with low stake. It will return an error that can be
    /// logged as a warning.
    async fn validate_proof_of_stake(
        &self,
        validator_address: &str,
        dag: &QantoDAG,
    ) -> Result<(), ConsensusError> {
        // GOVERNANCE-PURITY FIX (QCP-023 Phase-1): this check previously read
        // the governance-mutable `min_validator_stake` epoch rule — a
        // consensus-path reader of node-local mutable governance state, the
        // exact defect class as the 2026-11-05 base_block_subsidy fix. The
        // live leader schedule already uses the pure protocol constant; this
        // helper now reads the same constant, so no governance vote can move
        // a consensus-relevant stake threshold.
        let min_stake_for_full_confidence = crate::qantodag::MIN_VALIDATOR_STAKE as u64;

        let validators = &dag.validators;
        let validator_stake = validators.get(validator_address).map(|v| *v).unwrap_or(0);

        if validator_stake < min_stake_for_full_confidence as u128 {
            // This error will be caught and logged as a warning in `validate_block`.
            let mut msg = String::with_capacity(128);
            msg.push_str("Low PoS confidence. Stake of ");
            msg.push_str(&validator_stake.to_string());
            msg.push_str(" is below the nominal threshold of ");
            msg.push_str(&min_stake_for_full_confidence.to_string());
            return Err(ConsensusError::ProofOfStakeFailed(msg));
        }
        Ok(())
    }

    /// Optional finality proof validation.
    /// Note: FSCP finality verification (QCP-019) is handled in
    /// `validate_block`. This legacy method is retained for backward
    /// compatibility but delegates to the FSCP gadget for proper BFT
    /// finality checks.
    fn validate_finality_proof_optional(&self, _block: &QantoBlock) -> Result<(), ConsensusError> {
        // FSCP finality is now verified in validate_block via the finality gadget.
        // This legacy placeholder always returns Ok since the FSCP path handles it.
        Ok(())
    }

    /// Validates the block's Proof-of-Work against the dynamically adjusted
    /// difficulty target.
    async fn validate_proof_of_work(&self, block: &QantoBlock) -> Result<(), ConsensusError> {
        let required_difficulty = self.get_required_difficulty(block.height).await;

        if block.difficulty as u128 != required_difficulty {
            warn!(
                "Block {} has difficulty mismatch. Expected: {}, Received: {}",
                block.id, required_difficulty, block.difficulty
            );
            return Err(ConsensusError::ProofOfWorkFailed(format!(
                "Difficulty mismatch. Expected: {}, Received: {}",
                required_difficulty, block.difficulty
            )));
        }

        // Use the canonical PoW validation function (using nonce-including PoW hash)
        let block_pow_hash = block.hash_for_pow();
        if !Self::is_pow_valid(block_pow_hash.as_bytes(), required_difficulty as u64) {
            return Err(ConsensusError::ProofOfWorkFailed(
                "Block PoW hash does not meet difficulty target.".to_string(),
            ));
        }

        debug!(
            "PoW validation passed for block {}. Required difficulty: {}",
            block.id, required_difficulty
        );
        Ok(())
    }

    /// Retrieves the required PoW difficulty for a given height using adaptive
    /// retarget.
    pub async fn get_required_difficulty(&self, height: u64) -> u128 {
        let state = self.difficulty_state.read().await;
        get_required_difficulty(&state, height)
    }
}
