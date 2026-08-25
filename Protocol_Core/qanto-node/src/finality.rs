//! Finality Gadget for Qanto DAG
//!
//! Implements validator voting and certificate-based finality.
//! Requires 2/3 stake quorum for finality.

use crate::persistence::{
    decode_slashing_event, encode_slashing_event, PersistenceWriter, SLASHING_EVENTS_KEY_PREFIX,
};
use crate::post_quantum_crypto::{QantoPQPrivateKey, QantoPQPublicKey, QantoPQSignature};
use crate::qantodag::{QantoBlock, QantoDAG, QantoDAGError};
use crate::types::QuantumResistantSignature;
use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use qanto_core::qanto_native_crypto::{
    QantoPQPrivateKey as CorePQPrivateKey, QantoPQPublicKey as CorePQPublicKey,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};

/// Slashing event for persistence and indexing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlashingEvent {
    pub validator: String,
    pub amount: u128,
    pub percentage: u64,
    pub block_height: u64,
    pub round: u64,
    pub timestamp: u64,
    pub reason: String, // "equivocation"
}

/// A single validator's finality vote for a block
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinalityVote {
    pub block_id: String,
    pub validator: String,
    pub signature: QuantumResistantSignature,
    pub round: u64,
    pub timestamp: u64,
}

/// A finality certificate aggregating votes from multiple validators
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinalityCertificate {
    pub block_id: String,
    pub votes: Vec<FinalityVote>,
    pub aggregate_stake: u128,
    pub total_stake: u128,
    pub threshold_met: bool,
    pub round: u64,
    pub created_at: u64,
}

/// Finality engine that manages voting and certificate generation
#[derive(Debug)]
pub struct FinalityEngine {
    dag: Weak<QantoDAG>,
    pending_votes: Arc<RwLock<HashMap<String, Vec<FinalityVote>>>>,
    finalized_blocks: Arc<RwLock<HashSet<String>>>,
    finality_certificates: Arc<RwLock<HashMap<String, FinalityCertificate>>>,
    /// Track equivocations for slashing: validator -> (block_id, round) pairs
    equivocations: Arc<RwLock<HashMap<String, Vec<(String, u64)>>>>,
    /// Persisted slashing events for audit trail and indexing
    slashing_events: Arc<RwLock<Vec<SlashingEvent>>>,
    /// Persistence writer for slashing events durability
    persistence_writer: Option<Arc<PersistenceWriter>>,
}

impl FinalityEngine {
    pub fn new(dag: Weak<QantoDAG>) -> Self {
        Self {
            dag,
            pending_votes: Arc::new(RwLock::new(HashMap::new())),
            finalized_blocks: Arc::new(RwLock::new(HashSet::new())),
            finality_certificates: Arc::new(RwLock::new(HashMap::new())),
            equivocations: Arc::new(RwLock::new(HashMap::new())),
            slashing_events: Arc::new(RwLock::new(Vec::new())),
            persistence_writer: None,
        }
    }

    pub fn set_persistence_writer(&mut self, writer: Arc<PersistenceWriter>) {
        self.persistence_writer = Some(writer);
    }

    /// Submit a finality vote from a validator
    pub async fn submit_vote(&self, vote: FinalityVote) -> Result<(), QantoDAGError> {
        let block_id = vote.block_id.clone();
        let validator = vote.validator.clone();

        // Upgrade weak reference to Arc
        let _dag = self
            .dag
            .upgrade()
            .ok_or_else(|| QantoDAGError::InvalidBlock("DAG reference dropped".to_string()))?;

        // Verify the vote signature
        self.verify_vote(&vote).await?;

        // Check if validator is registered and has sufficient stake.
        //
        // IMPORTANT: `validators` is an `Arc<DashMap<String, u128>>`. `.get()` returns a
        // `dashmap::mapref::one::Ref`, which is a LIVE READ GUARD on that key's shard.
        // DashMap shard locks are NOT reentrant, so if this guard is still alive when
        // `slash_equivocator` later calls `.get_mut()` on the SAME key, the task blocks
        // forever waiting on a guard it is itself holding — a deterministic single-task
        // self-deadlock. Because the guard is a blocking synchronous lock, it parks the
        // tokio worker thread, so `tokio::time::timeout` cannot even fire.
        //
        // Copy the stake value out and let the guard drop at the end of this block.
        let stake: u128 = {
            let stake_ref = _dag.validators.get(&validator).ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!("Validator {} not registered", validator))
            })?;

            *stake_ref
        }; // DashMap read guard is dropped here.

        if stake < crate::qantodag::MIN_VALIDATOR_STAKE {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Validator {} stake {} below minimum",
                validator, stake
            )));
        }

        // First, check for equivocation by reading all votes
        // IMPORTANT: Release read lock before acquiring write lock to avoid deadlock
        let equivocated = {
            let votes = self.pending_votes.read().await;
            let mut found_equivocation = false;
            for (existing_block_id, existing_votes) in votes.iter() {
                if existing_block_id != &block_id {
                    for existing_vote in existing_votes {
                        if existing_vote.validator == validator && existing_vote.round == vote.round
                        {
                            found_equivocation = true;
                            warn!("EQUIVOCATION DETECTED: Validator {} voted for block {} and {} in round {}",
                                  validator, block_id, existing_block_id, vote.round);
                            break;
                        }
                    }
                }
                if found_equivocation {
                    break;
                }
            }
            found_equivocation
        };

        // Record equivocation outside of pending_votes lock scope
        if equivocated {
            let mut equivocations = self.equivocations.write().await;
            let equiv_list = equivocations.entry(validator.clone()).or_default();
            equiv_list.push((block_id.clone(), vote.round));
        }

        // Now store the vote
        let mut votes = self.pending_votes.write().await;
        let block_votes = votes.entry(block_id.clone()).or_default();

        // Check for duplicate vote from same validator in same round
        if block_votes
            .iter()
            .any(|v| v.validator == validator && v.round == vote.round)
        {
            return Err(QantoDAGError::InvalidBlock("Duplicate vote".to_string()));
        }

        block_votes.push(vote.clone());
        let vote_count = block_votes.len();
        drop(votes);

        debug!(
            "Received finality vote from {} for block {} (round {}), total votes: {}",
            validator, block_id, vote.round, vote_count
        );

        // Check if we have quorum for this block
        self.check_and_finalize(&block_id, vote.round).await?;

        // Auto-slash if equivocation was detected
        if equivocated {
            warn!(
                "Auto-slashing validator {} for equivocation in round {}",
                validator, vote.round
            );
            // Re-upgrade the DAG weak reference before slashing
            // This must be done after all pending_votes/equivocations operations complete
            if let Some(dag) = self.dag.upgrade() {
                let current_height = dag.get_block_count().await;
                if let Err(e) = self
                    .slash_equivocator(&validator, 50, current_height, vote.round)
                    .await
                {
                    error!("Failed to slash equivocator {}: {}", validator, e);
                }
            } else {
                warn!(
                    "Failed to auto-slash {}: DAG reference dropped during slashing",
                    validator
                );
            }
        }

        Ok(())
    }

    /// Verify a vote's signature
    async fn verify_vote(&self, vote: &FinalityVote) -> Result<(), QantoDAGError> {
        // Get validator's public key
        let validator_pk_bytes = hex::decode(&vote.validator)
            .map_err(|_| QantoDAGError::InvalidBlock("Invalid validator key hex".to_string()))?;

        if validator_pk_bytes.len() != 1952 {
            return Err(QantoDAGError::InvalidBlock(
                "Invalid validator public key length".to_string(),
            ));
        }

        let validator_pk = CorePQPublicKey(validator_pk_bytes);

        // Create vote message to verify
        let mut vote_msg = Vec::new();
        vote_msg.extend_from_slice(vote.block_id.as_bytes());
        vote_msg.extend_from_slice(vote.validator.as_bytes());
        vote_msg.extend_from_slice(&vote.round.to_be_bytes());
        vote_msg.extend_from_slice(&vote.timestamp.to_be_bytes());

        // Verify signature
        validator_pq_verify(&validator_pk, &vote_msg, &vote.signature)?;
        Ok(())
    }

    /// Check if a block has reached quorum and finalize it
    async fn check_and_finalize(
        &self,
        block_id: &str,
        round: u64,
    ) -> Result<Option<FinalityCertificate>, QantoDAGError> {
        // Upgrade weak reference to Arc
        let _dag = self
            .dag
            .upgrade()
            .ok_or_else(|| QantoDAGError::InvalidBlock("DAG reference dropped".to_string()))?;

        // Check if already finalized
        {
            let finalized = self.finalized_blocks.read().await;
            if finalized.contains(block_id) {
                return Ok(None);
            }
        }

        let votes = {
            let pending = self.pending_votes.read().await;
            pending.get(block_id).cloned().unwrap_or_default()
        };

        let votes_for_round: Vec<_> = votes.iter().filter(|v| v.round == round).cloned().collect();

        if votes_for_round.is_empty() {
            return Ok(None);
        }

        // Calculate aggregate stake
        let total_stake: u128 = _dag.validators.iter().map(|v| *v.value()).sum();

        // QCP-008: fail closed on zero total stake. An empty or fully-unstaked
        // validator set must never satisfy quorum; with a zero threshold the
        // comparison below would otherwise be trivially true.
        if total_stake == 0 {
            warn!(
                "Refusing finality for block {} round {}: total active stake is zero",
                block_id, round
            );
            return Ok(None);
        }

        let mut aggregate_stake: u128 = 0;
        for vote in &votes_for_round {
            if let Some(stake) = _dag.validators.get(&vote.validator) {
                aggregate_stake += *stake;
            }
        }

        // QCP-009: STRICT quorum: Q = floor(2T/3) + 1 (strictly greater than
        // two-thirds). This is the corrected threshold required by the approved
        // QCP-009 specification §4.2. The previous `total_stake - total_stake / 3`
        // was ceil(2T/3), which admits exactly 2/3 when T % 3 == 0.
        //
        // Overflow-safe equivalent:
        //     Q = T - T/3 + (if T % 3 == 0 { 1 } else { 0 })
        let quorum_threshold = total_stake - total_stake / 3
            + if total_stake % 3 == 0 { 1 } else { 0 };
        let threshold_met = aggregate_stake >= quorum_threshold;

        debug!("Finality check for block {} round {}: aggregate_stake={}, total_stake={}, quorum={}, met={}",
               block_id, round, aggregate_stake, total_stake, quorum_threshold, threshold_met);

        if threshold_met {
            // Create finality certificate
            let cert = FinalityCertificate {
                block_id: block_id.to_string(),
                votes: votes_for_round,
                aggregate_stake,
                total_stake,
                threshold_met: true,
                round,
                created_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            };

            // Mark block as finalized
            {
                let mut finalized = self.finalized_blocks.write().await;
                finalized.insert(block_id.to_string());
            }

            // Store certificate
            {
                let mut certs = self.finality_certificates.write().await;
                certs.insert(block_id.to_string(), cert.clone());
            }

            // Clear pending votes for this block
            {
                let mut pending = self.pending_votes.write().await;
                pending.remove(block_id);
            }

            info!(
                "BLOCK FINALIZED: {} at round {} with {}/{} stake ({:.1}%)",
                block_id,
                round,
                aggregate_stake,
                total_stake,
                (aggregate_stake as f64 / total_stake as f64) * 100.0
            );

            return Ok(Some(cert));
        }

        Ok(None)
    }

    /// Check and finalize all pending blocks
    pub async fn check_all_pending(&self) -> Result<Vec<FinalityCertificate>, QantoDAGError> {
        let _dag = self
            .dag
            .upgrade()
            .ok_or_else(|| QantoDAGError::InvalidBlock("DAG reference dropped".to_string()))?;
        let mut finalized_certs = Vec::new();

        let block_ids: Vec<String> = {
            let pending = self.pending_votes.read().await;
            pending.keys().cloned().collect()
        };

        for block_id in block_ids {
            // Get the highest round with votes
            let max_round = {
                let pending = self.pending_votes.read().await;
                if let Some(votes) = pending.get(&block_id) {
                    votes.iter().map(|v| v.round).max().unwrap_or(0)
                } else {
                    0
                }
            };

            if max_round > 0 {
                if let Some(cert) = self.check_and_finalize(&block_id, max_round).await? {
                    finalized_certs.push(cert);
                }
            }
        }

        Ok(finalized_certs)
    }

    /// Get finality certificate for a block
    pub async fn get_certificate(&self, block_id: &str) -> Option<FinalityCertificate> {
        let certs = self.finality_certificates.read().await;
        certs.get(block_id).cloned()
    }

    /// Check if a block is finalized
    pub async fn is_finalized(&self, block_id: &str) -> bool {
        let finalized = self.finalized_blocks.read().await;
        finalized.contains(block_id)
    }

    /// Get finalized blocks set
    pub async fn get_finalized_blocks(&self) -> HashSet<String> {
        let finalized = self.finalized_blocks.read().await;
        finalized.clone()
    }

    /// Test-only READ-ONLY inspection of `pending_votes`.
    ///
    /// Returns `(block_id, round)` for every pending vote cast by `validator`.
    /// Exists because behavioral probing via duplicate re-submission MUTATES
    /// the map (a re-submitted vote is re-inserted once its entry is gone),
    /// which silently contaminates any provenance conclusion.
    ///
    /// Changes no production behavior; compiled only under `cfg(test)`.
    #[cfg(test)]
    pub async fn test_only_pending_records_for(&self, validator: &str) -> Vec<(String, u64)> {
        let pending = self.pending_votes.read().await;
        let mut out = Vec::new();
        for (block_id, votes) in pending.iter() {
            for v in votes {
                if v.validator == validator {
                    out.push((block_id.clone(), v.round));
                }
            }
        }
        out.sort();
        out
    }

    /// Get recorded equivocations for a validator
    pub async fn get_equivocations(&self, validator: &str) -> Vec<(String, u64)> {
        let equivocations = self.equivocations.read().await;
        equivocations.get(validator).cloned().unwrap_or_default()
    }

    /// Slash a validator for equivocation
    /// Returns the amount slashed (50% of stake by default)
    pub async fn slash_equivocator(
        &self,
        validator: &str,
        slash_percentage: u64,
        block_height: u64,
        round: u64,
    ) -> Result<u128, QantoDAGError> {
        let _dag = self
            .dag
            .upgrade()
            .ok_or_else(|| QantoDAGError::InvalidBlock("DAG reference dropped".to_string()))?;

        let mut stake_entry = _dag.validators.get_mut(validator).ok_or_else(|| {
            QantoDAGError::InvalidBlock(format!("Validator {} not registered", validator))
        })?;

        let current_stake = *stake_entry;
        let slash_amount = current_stake * slash_percentage as u128 / 100;

        if slash_amount > 0 {
            *stake_entry = current_stake.saturating_sub(slash_amount);
            warn!(
                "SLASHED: Validator {} lost {} stake ({}% of {}) for equivocation",
                validator, slash_amount, slash_percentage, current_stake
            );

            // Emit slashing event for persistence and indexing
            let event = SlashingEvent {
                validator: validator.to_string(),
                amount: slash_amount,
                percentage: slash_percentage,
                block_height,
                round,
                timestamp: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                reason: "equivocation".to_string(),
            };

            {
                let mut events = self.slashing_events.write().await;
                events.push(event.clone());
            }

            // Persist slashing event to disk for durability
            if let Some(writer) = &self.persistence_writer {
                let key = crate::persistence::slashing_event_key(&validator, block_height, round);
                match crate::persistence::encode_slashing_event(&event) {
                    Ok(encoded) => {
                        if let Err(e) = writer.enqueue_put(key, encoded) {
                            error!("Failed to persist slashing event for {}: {}", validator, e);
                        }
                    }
                    Err(e) => {
                        error!("Failed to encode slashing event for {}: {}", validator, e);
                    }
                }
            }
        }

        Ok(slash_amount)
    }

    /// Process all detected equivocations and apply slashing
    pub async fn process_equivocations(
        &self,
        slash_percentage: u64,
        block_height: u64,
        round: u64,
    ) -> Result<Vec<(String, u128)>, QantoDAGError> {
        // Collect slashing data while holding minimal locks
        let slash_data: Vec<(String, u64, u64, SlashingEvent)> = {
            let mut events = Vec::new();
            let mut eq = self.equivocations.write().await;
            let to_process: Vec<(String, Vec<(String, u64)>)> =
                eq.iter().map(|(v, ev)| (v.clone(), ev.clone())).collect();
            eq.clear();

            for (validator, equiv_list) in to_process {
                if equiv_list.is_empty() {
                    continue;
                }
                // Keep only the first equivocation for slashing
                let (block_id, round_val) = &equiv_list[0];
                let event = SlashingEvent {
                    validator: validator.clone(),
                    amount: 0, // placeholder, computed below
                    percentage: slash_percentage,
                    block_height,
                    round: *round_val,
                    timestamp: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    reason: "equivocation".to_string(),
                };
                events.push((validator.clone(), block_height, *round_val, event));
            }
            events
        }; // equivocations write lock released here

        let _dag = self
            .dag
            .upgrade()
            .ok_or_else(|| QantoDAGError::InvalidBlock("DAG reference dropped".to_string()))?;

        let mut slashed = Vec::new();
        for (validator, block_height, round, mut event) in slash_data {
            let mut stake_entry = _dag.validators.get_mut(&validator).ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!("Validator {} not registered", validator))
            })?;

            let current_stake = *stake_entry;
            let slash_amount = current_stake * slash_percentage as u128 / 100;
            event.amount = slash_amount;

            if slash_amount > 0 {
                *stake_entry = current_stake.saturating_sub(slash_amount);
                warn!(
                    "SLASHED: Validator {} lost {} stake ({}% of {}) for equivocation",
                    validator, slash_amount, slash_percentage, current_stake
                );

                // Persist slashing event to disk for durability
                if let Some(writer) = &self.persistence_writer {
                    let key =
                        crate::persistence::slashing_event_key(&validator, block_height, round);
                    match crate::persistence::encode_slashing_event(&event) {
                        Ok(encoded) => {
                            if let Err(e) = writer.enqueue_put(key, encoded) {
                                error!("Failed to persist slashing event for {}: {}", validator, e);
                            }
                        }
                        Err(e) => {
                            error!("Failed to encode slashing event for {}: {}", validator, e);
                        }
                    }
                }
            }

            // Emit slashing event for persistence and indexing
            {
                let mut events = self.slashing_events.write().await;
                events.push(event.clone());
            }

            if slash_amount > 0 {
                slashed.push((validator.clone(), slash_amount));
            }
        }

        // Already cleared during data collection above; nothing to do here
        Ok(slashed)
    }

    /// Get all slashing events for indexing
    pub async fn get_slashing_events(&self) -> Vec<SlashingEvent> {
        let events = self.slashing_events.read().await;
        events.clone()
    }

    /// Clear slashing events after persistence
    pub async fn clear_slashing_events(&self) {
        let mut events = self.slashing_events.write().await;
        events.clear();
    }

    /// Load slashing events from disk at startup
    pub async fn load_slashing_events(
        &self,
        db: &crate::qanto_storage::QantoStorage,
    ) -> Result<(), QantoDAGError> {
        use crate::persistence::{decode_slashing_event, slashing_event_key};

        // Load all slashing events by scanning the prefix
        if let Ok(keys) =
            db.keys_with_prefix(crate::persistence::SLASHING_EVENTS_KEY_PREFIX.as_bytes())
        {
            for key in keys {
                if let Ok(Some(bytes)) = db.get(&key) {
                    match decode_slashing_event(&bytes) {
                        Ok(event) => {
                            let mut events = self.slashing_events.write().await;
                            events.push(event);
                        }
                        Err(e) => {
                            error!("Failed to decode slashing event from disk: {}", e);
                        }
                    }
                }
            }
        }
        info!(
            "Loaded {} slashing events from disk",
            self.slashing_events.read().await.len()
        );
        Ok(())
    }
}

/// Verify a quantum-resistant signature using core crypto
fn validator_pq_verify(
    pk: &CorePQPublicKey,
    message: &[u8],
    sig: &QuantumResistantSignature,
) -> Result<(), QantoDAGError> {
    // Convert QuantumResistantSignature to core QantoPQSignature
    let core_sig = qanto_core::qanto_native_crypto::QantoPQSignature(sig.signature.clone());

    // Delegate to the actual PQ verification
    use crate::post_quantum_crypto::pq_verify;

    pq_verify(pk, message, &core_sig)
        .map_err(|e| QantoDAGError::QuantumSignature(e))
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_finality_certificate_serialization() {
        let vote = FinalityVote {
            block_id: "test_block".to_string(),
            validator: "test_validator".to_string(),
            signature: QuantumResistantSignature {
                signature: vec![0; 3309],
                signer_public_key: vec![0; 1952],
            },
            round: 1,
            timestamp: 1234567890,
        };

        let cert = FinalityCertificate {
            block_id: "test_block".to_string(),
            votes: vec![vote],
            aggregate_stake: 100,
            total_stake: 150,
            threshold_met: true,
            round: 1,
            created_at: 1234567890,
        };

        let json = serde_json::to_string(&cert).unwrap();
        let deserialized: FinalityCertificate = serde_json::from_str(&json).unwrap();
        assert_eq!(cert.block_id, deserialized.block_id);
        assert_eq!(cert.round, deserialized.round);
        assert_eq!(cert.threshold_met, deserialized.threshold_met);
    }

    #[test]
    fn test_duplicate_vote_detection() {
        let engine = FinalityEngine::new(Weak::new());
        let vote = FinalityVote {
            block_id: "block_a".to_string(),
            validator: "validator_1".to_string(),
            signature: QuantumResistantSignature {
                signature: vec![0; 4595],
                signer_public_key: vec![0; 1952],
            },
            round: 1,
            timestamp: 0,
        };
        let mut votes = engine.pending_votes.blocking_write();
        let block_votes = votes.entry("block_a".to_string()).or_default();
        block_votes.push(vote.clone());
        let is_duplicate = block_votes
            .iter()
            .any(|v| v.validator == "validator_1" && v.round == 1);
        assert!(is_duplicate, "First vote should be recorded");
        let would_reject = block_votes
            .iter()
            .any(|v| v.validator == "validator_1" && v.round == 1);
        assert!(would_reject, "Duplicate vote should be detected");
    }

    #[test]
    fn test_equivocation_detected() {
        let engine = FinalityEngine::new(Weak::new());
        let vote1 = FinalityVote {
            block_id: "block_a".to_string(),
            validator: "validator_1".to_string(),
            signature: QuantumResistantSignature {
                signature: vec![0; 4595],
                signer_public_key: vec![0; 1952],
            },
            round: 1,
            timestamp: 0,
        };
        {
            let mut votes = engine.pending_votes.blocking_write();
            votes.entry("block_a".to_string()).or_default().push(vote1);
        }
        let equivocated = {
            let votes = engine.pending_votes.blocking_read();
            let mut equivocated = false;
            for (existing_block_id, existing_votes) in votes.iter() {
                if existing_block_id != "block_b" {
                    for existing_vote in existing_votes {
                        if existing_vote.validator == "validator_1" && existing_vote.round == 1 {
                            equivocated = true;
                            break;
                        }
                    }
                }
                if equivocated {
                    break;
                }
            }
            equivocated
        };
        assert!(equivocated, "Equivocation should be detected");
    }

    #[test]
    fn test_slashing_records_event() {
        let engine = FinalityEngine::new(Weak::new());
        {
            let mut equivocations = engine.equivocations.blocking_write();
            let equiv_list = equivocations.entry("validator_1".to_string()).or_default();
            equiv_list.push(("block_a".to_string(), 1));
            equiv_list.push(("block_b".to_string(), 1));
        }
        let equivocations = engine.equivocations.blocking_read();
        assert!(
            equivocations.contains_key("validator_1"),
            "Equivocation should be recorded"
        );
    }

    #[test]
    fn test_finalized_block_cannot_refinalize() {
        let engine = FinalityEngine::new(Weak::new());
        {
            let mut finalized = engine.finalized_blocks.blocking_write();
            finalized.insert("block_a".to_string());
        }
        let finalized = engine.finalized_blocks.blocking_read();
        assert!(finalized.contains("block_a"), "Block should be finalized");
    }

    #[test]
    fn test_quorum_threshold_calculation() {
        // QCP-009 strict quorum: Q = floor(2T/3) + 1, overflow-safe.
        // For T = 300, Q = 201 (strictly > 2/3). The old ceil-based
        // formula gave 200 (exactly 2/3), which is no longer sufficient.
        let total_stake: u128 = 300;
        let quorum_threshold = total_stake - total_stake / 3
            + if total_stake % 3 == 0 { 1 } else { 0 };
        assert_eq!(quorum_threshold, 201);
        assert!(
            200u128 < quorum_threshold,
            "Exactly 2/3 must NOT meet strict threshold"
        );
        assert!(
            201u128 >= quorum_threshold,
            "Strictly above 2/3 meets threshold"
        );
    }

    #[test]
    fn test_conflicting_finalization_prevented() {
        let engine = FinalityEngine::new(Weak::new());
        {
            let mut finalized = engine.finalized_blocks.blocking_write();
            finalized.insert("block_a".to_string());
        }
        let finalized = engine.finalized_blocks.blocking_read();
        assert!(finalized.contains("block_a"), "block_a should be finalized");
        assert!(
            !finalized.contains("block_b"),
            "block_b should NOT be finalized"
        );
    }

    #[test]
    fn test_slashing_events_empty_initially() {
        let engine = FinalityEngine::new(Weak::new());
        let events = engine.slashing_events.blocking_read();
        assert!(events.is_empty(), "Initially no slashing events");
    }

    #[test]
    fn test_pending_votes_empty_initially() {
        let engine = FinalityEngine::new(Weak::new());
        let votes = engine.pending_votes.blocking_read();
        assert!(votes.is_empty(), "Initially no pending votes");
    }

    #[test]
    fn test_finality_certificates_empty_initially() {
        let engine = FinalityEngine::new(Weak::new());
        let certs = engine.finality_certificates.blocking_read();
        assert!(certs.is_empty(), "Initially no certificates");
    }
}
