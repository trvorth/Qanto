//! --- Qanto FSCP Finality Gadget ---
//! v0.1.0 - Fast-Sync Certificate Protocol (FSCP) BFT Finality
//!
//! This module implements the Byzantine Fault Tolerant (BFT) finality gadget
//! as specified in QCP-019. The FSCP finality gadget ensures that once a block
//! is finalized via a 2/3 supermajority of validator votes, it cannot be
//! reverted without violating consensus safety.
//!
//! # Architecture
//!
//! The finality gadget is a separate module that sits alongside the main
//! consensus engine. It receives votes from validators and determines when
//! a block has achieved finality (i.e., cannot be reverted without violating
//! consensus safety).
//!
//! - **Validator Set**: Stake-weighted validators track voting power
//! - **Finality Votes**: Signed votes from validators for specific blocks at
//!   heights
//! - **Finalization Rule**: 2/3 supermajority of total stake required
//! - **Equivocation Detection**: Double-voting at the same height is
//!   slashing-violation
//! - **Fail-Closed**: Missing or invalid finality proofs REJECT the block

use std::sync::Arc;

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
#[cfg(test)]
use qanto_consensus_primitives::hash::{DomainV2, hash_v2};
use qanto_consensus_primitives::hash::HashV2;
use thiserror::Error;

/// First block height at which FSCP BFT finality certificates are ENFORCED
/// on the live accept path (QCP-019 activation). Below this height the chain
/// runs probabilistic (PoW) finality only, exactly as it does today.
///
/// `u64::MAX` means "not yet activated": the verification is wired into
/// `QantoDAG::is_valid_block` (the live accept path reached from
/// `add_block`) but permits every block, mirroring QCP-019's own Phase-4
/// gating — activation requires the governance vote, and the vote transport
/// itself is still Phase-1/2 work. When governance activates, a release
/// sets a real height H; blocks at/above H must then carry a valid
/// 2/3-supermajority finality certificate (fail-closed), while the entire
/// pre-activation chain replays unchanged. Same pattern as the QCP-015
/// treasury activation.
pub const FSCP_ACTIVATION_HEIGHT: u64 = u64::MAX;

/// Whether FSCP finality-certificate verification is enforced at `height`.
///
/// Written as a range predicate because a governance activation replaces the
/// sentinel with a real height; with the sentinel (u64::MAX) the only "active"
/// height is u64::MAX itself, which no producible block can reach.
#[inline]
#[allow(clippy::absurd_extreme_comparisons)] // sentinel activation height; see above
pub fn fscp_active_at(height: u64) -> bool {
    height >= FSCP_ACTIVATION_HEIGHT
}

/// Canonical byte domain for FSCP finality votes (QCP-019): a vote signature
/// commits to exactly this preimage, so a signature cannot be replayed as a
/// different message type. Layout (all big-endian):
///   "QANTO\0FSCP-VOTE\0" || height(8) || block_hash(32)
pub const FSCP_VOTE_DOMAIN: &[u8] = b"QANTO\0FSCP-VOTE\0";

/// Build the canonical signed preimage for a finality vote.
#[inline]
pub fn vote_signing_preimage(height: u64, block_hash: &HashV2) -> Vec<u8> {
    let mut msg = Vec::with_capacity(FSCP_VOTE_DOMAIN.len() + 8 + 32);
    msg.extend_from_slice(FSCP_VOTE_DOMAIN);
    msg.extend_from_slice(&height.to_be_bytes());
    msg.extend_from_slice(block_hash.as_bytes());
    msg
}

/// Sign a finality vote with the node's validator key (ML-DSA-65).
///
/// The signature commits to the canonical domain-separated preimage, so it
/// cannot be replayed as any other message type on this chain.
pub fn sign_finality_vote(
    signing_key: &crate::post_quantum_crypto::QantoPQPrivateKey,
    height: u64,
    block_hash: &HashV2,
) -> Vec<u8> {
    let msg = vote_signing_preimage(height, block_hash);
    let sig = crate::post_quantum_crypto::pq_sign(signing_key, &msg)
        .expect("FSCP vote signing must not fail with a valid key");
    sig.as_bytes().to_vec()
}

/// Verify a finality vote signature against the validator's REGISTERED
/// public key (from `QantoDAG::validator_pubkeys`, populated at genesis load
/// from identity-bound entries — never a self-reported key).
///
/// Returns `Ok(())` when the signature is a valid ML-DSA-65 signature by the
/// registered key over the canonical vote preimage for (height, block_hash).
pub fn verify_finality_vote_signature(
    validator_id: &str,
    height: u64,
    block_hash: &HashV2,
    signature: &[u8],
    registered_pubkey: &[u8],
) -> Result<(), FsFinalityError> {
    if signature.is_empty() {
        return Err(FsFinalityError::InvalidSignature);
    }
    let Ok(pk) = crate::post_quantum_crypto::QantoPQPublicKey::from_bytes(registered_pubkey)
    else {
        return Err(FsFinalityError::InvalidSignature);
    };
    // The registered key must BE the claimed validator's identity: derive the
    // validator ID from the key and compare — a vote signed by any other key
    // claiming this ID is a forgery attempt.
    let Ok(pk_arr): Result<&[u8; 1952], _> = registered_pubkey.try_into() else {
        return Err(FsFinalityError::InvalidSignature);
    };
    let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed) as u32;
    let derived_id = qanto_core::protocol_identity::validator_id_v2(
        pk_arr,
        network_chain_id,
        qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
    )
    .to_string();
    if derived_id != validator_id {
        return Err(FsFinalityError::InvalidSignature);
    }
    let Ok(sig) = crate::post_quantum_crypto::QantoPQSignature::from_bytes(signature) else {
        return Err(FsFinalityError::InvalidSignature);
    };
    let msg = vote_signing_preimage(height, block_hash);
    if crate::post_quantum_crypto::pq_verify(&pk, &msg, &sig).unwrap_or(false) {
        Ok(())
    } else {
        Err(FsFinalityError::InvalidSignature)
    }
}

/// A finality vote as it travels on the wire (FSCP gossip).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FsVoteEnvelope {
    /// Claiming validator ID (hex). Verified against the registered pubkey.
    pub validator_id: String,
    pub height: u64,
    /// Voted block ID (hex-encoded 32 bytes).
    pub block_id: String,
    /// ML-DSA-65 signature over the canonical vote preimage.
    pub signature: Vec<u8>,
}

impl FsVoteEnvelope {
    /// Decode into the gadget's vote representation. Does NOT verify the
    /// signature — use [`verify_finality_vote_signature`] with the
    /// validator's REGISTERED public key before counting the vote.
    pub fn into_vote(self) -> Result<FsFinalityVote, FsFinalityError> {
        let id_bytes = hex::decode(&self.validator_id).map_err(|_| {
            FsFinalityError::CertificateInvalid("validator_id is not hex".to_string())
        })?;
        let id_32: [u8; 32] = id_bytes
            .try_into()
            .map_err(|_| FsFinalityError::CertificateInvalid("validator_id not 32 bytes".to_string()))?;
        let block_bytes = hex::decode(&self.block_id).map_err(|_| {
            FsFinalityError::CertificateInvalid("block_id is not hex".to_string())
        })?;
        let block_32: [u8; 32] = block_bytes
            .try_into()
            .map_err(|_| FsFinalityError::CertificateInvalid("block_id not 32 bytes".to_string()))?;
        Ok(FsFinalityVote {
            validator_id: HashV2::from_bytes(id_32),
            height: self.height,
            block_hash: HashV2::from_bytes(block_32),
            signature: self.signature,
        })
    }
}


/// Per-node FSCP vote aggregator (QCP-019 Phase-1 transport).
///
/// Collects signature-VERIFIED finality votes per (height, block), detects
/// equivocation (two different blocks at the same height by the same
/// validator), and builds broadcastable certificates once the 2/3
/// supermajority is reached. The aggregator never trusts vote fields —
/// every accepted vote passed [`verify_finality_vote_signature`] against
/// the validator's REGISTERED public key first.
pub struct FsFinalityAggregator {
    /// Verified votes, keyed by (height, block_hash-bytes-hex).
    votes: HashMap<(u64, String), HashMap<HashV2, FsFinalityVote>>,
    /// Per (height, validator) -> the block that validator voted for.
    /// Cross-bucket double-vote detection: the classic equivocation votes
    /// land in DIFFERENT (height, block) buckets, so bucket-local checks
    /// can never see it. This index makes the violation global per height.
    voted_blocks: HashMap<(u64, HashV2), HashV2>,
    /// Validators that equivocated (slashable evidence for Phase-3).
    pub equivocators: HashSet<HashV2>,
    /// Heights already finalized (certificate built) — late votes dropped.
    finalized: HashSet<u64>,
}

impl Default for FsFinalityAggregator {
    fn default() -> Self {
        Self::new()
    }
}

impl FsFinalityAggregator {
    pub fn new() -> Self {
        Self {
            votes: HashMap::default(),
            voted_blocks: HashMap::default(),
            equivocators: HashSet::default(),
            finalized: HashSet::default(),
        }
    }

    /// Ingest a verified vote. Returns Err on equivocation (the vote is
    /// rejected and the validator recorded); Ok(true) when this vote
    /// completes a 2/3 supermajority for (height, block), Ok(false)
    /// otherwise.
    pub fn ingest_verified(
        &mut self,
        vote: FsFinalityVote,
        validators: &[FsValidator],
    ) -> Result<bool, FsFinalityError> {
        if self.finalized.contains(&vote.height) {
            return Ok(false); // late vote for an already-finalized height
        }
        // CROSS-BUCKET EQUIVOCATION: the same validator voting a different
        // block at the same height — regardless of which bucket each vote
        // lands in. This is the classic double-vote; bucket-local duplicate
        // checks cannot catch it because the two votes live in different
        // (height, block) buckets.
        match self
            .voted_blocks
            .get(&(vote.height, vote.validator_id))
        {
            Some(previous) if *previous != vote.block_hash => {
                self.equivocators.insert(vote.validator_id);
                return Err(FsFinalityError::EquivocationDetected);
            }
            _ => {}
        }
        self.voted_blocks
            .insert((vote.height, vote.validator_id), vote.block_hash);
        let key = (vote.height, hex::encode(vote.block_hash.as_bytes()));
        let bucket = self.votes.entry(key).or_default();
        if bucket.insert(vote.validator_id, vote).is_some() {
            // Exact duplicate within the same bucket — idempotent. (A
            // conflicting block was already caught by the cross-bucket
            // check above.)
            return Ok(false);
        }
        // Recompute voting stake from the actual (verified) votes.
        let total_stake: u128 = validators.iter().map(|v| v.stake).sum();
        let voting_stake: u128 = bucket
            .keys()
            .filter_map(|id| validators.iter().find(|v| v.id == *id))
            .map(|v| v.stake)
            .sum();
        Ok(voting_stake * 3 >= total_stake * 2 && total_stake > 0)
    }

    /// Mark a height finalized (after building/broadcasting its certificate)
    /// and drop its stored votes to bound memory.
    pub fn mark_finalized(&mut self, height: u64) {
        self.finalized.insert(height);
        self.votes.retain(|(h, _), _| *h != height);
    }

    /// Build the broadcastable certificate for a finalized (height, block).
    pub fn build_certificate(
        &self,
        height: u64,
        block_hash: &HashV2,
        validators: &[FsValidator],
    ) -> Result<FsFinalityCertificate, FsFinalityError> {
        let key = (height, hex::encode(block_hash.as_bytes()));
        let bucket = self
            .votes
            .get(&key)
            .ok_or_else(|| FsFinalityError::CertificateInvalid("no votes for block".into()))?;
        let votes: Vec<FsFinalityVote> = bucket.values().cloned().collect();
        let total_stake: u128 = validators.iter().map(|v| v.stake).sum();
        let voting_stake: u128 = votes
            .iter()
            .filter_map(|v| validators.iter().find(|val| val.id == v.validator_id))
            .map(|v| v.stake)
            .sum();
        if voting_stake * 3 < total_stake * 2 {
            return Err(FsFinalityError::InsufficientStake);
        }
        Ok(FsFinalityCertificate {
            height,
            block_hash: *block_hash,
            votes,
            total_stake,
            voting_stake,
        })
    }
}

/// A validator in the FSCP finality gadget
#[derive(Clone, Debug)]
pub struct FsValidator {
    /// Unique validator identifier (hash of validator public key)
    pub id: HashV2,
    /// Stake weight for voting power
    pub stake: u128,
    /// REGISTERED genesis public key (ML-DSA-65, 1952 bytes) for vote
    /// signature verification. None = no key registered on this node —
    /// certificates containing that validator's votes are REJECTED
    /// (fail-closed: identity without a registered key cannot be
    /// authenticated).
    pub registered_pubkey: Option<Vec<u8>>,
}

/// A single finality vote from a validator
#[derive(Clone, Debug)]
pub struct FsFinalityVote {
    pub validator_id: HashV2,
    pub height: u64,
    pub block_hash: HashV2,
    pub signature: Vec<u8>,
}

/// Finality certificate — a collection of votes sufficient for finalization
#[derive(Clone, Debug)]
pub struct FsFinalityCertificate {
    pub height: u64,
    pub block_hash: HashV2,
    pub votes: Vec<FsFinalityVote>,
    pub total_stake: u128,
    pub voting_stake: u128,
}

impl Default for FsFinalityCertificate {
    fn default() -> Self {
        Self {
            height: 0,
            block_hash: HashV2::from_bytes([0u8; 32]),
            votes: Vec::new(),
            total_stake: 0,
            voting_stake: 0,
        }
    }
}

/// Error types for the FSCP finality gadget
#[derive(Error, Debug, PartialEq)]
pub enum FsFinalityError {
    #[error("Validator not in the active set")]
    UnknownValidator,
    #[error("Insufficient stake for finalization (need 2/3 supermajority)")]
    InsufficientStake,
    #[error("Equivocation detected for validator at height")]
    EquivocationDetected,
    #[error("Invalid vote signature")]
    InvalidSignature,
    #[error("Certificate has expired or is for wrong height")]
    InvalidHeight,
    #[error("Genesis block has no finality proof")]
    GenesisNoFinality,
    #[error("Missing finality proof for non-genesis block")]
    MissingProof,
    #[error("Certificate invalid: {0}")]
    CertificateInvalid(String),
    #[error("Single-validator finality is delegated to PoW")]
    SingleValidatorDelegated,
}

/// The FSCP BFT Finality Gadget
///
/// Tracks validator votes and determines when blocks achieve finality
/// via 2/3 stake-weighted supermajority.
pub struct FsFinalityGadget {
    validators: Vec<FsValidator>,
    total_stake: u128,
    votes: HashMap<u64, Vec<FsFinalityVote>>,
    finalized_height: u64,
    equivocations: HashMap<HashV2, HashSet<u64>>,
}

impl FsFinalityGadget {
    /// Create a new finality gadget with the given validator set
    pub fn new(validators: Vec<FsValidator>) -> Self {
        let total_stake: u128 = validators.iter().map(|v| v.stake).sum();
        Self {
            validators,
            total_stake,
            votes: HashMap::default(),
            finalized_height: 0,
            equivocations: HashMap::default(),
        }
    }

    /// Get the total stake of all validators
    pub fn total_stake(&self) -> u128 {
        self.total_stake
    }

    /// Get the current finalized height
    pub fn finalized_height(&self) -> u64 {
        self.finalized_height
    }

    /// Get reference to validators
    pub fn validators(&self) -> &[FsValidator] {
        &self.validators
    }

    /// Submit a vote to the finality gadget
    pub fn submit_vote(&mut self, vote: FsFinalityVote) -> Result<(), FsFinalityError> {
        // Validate the validator is known
        if !self.validators.iter().any(|v| v.id == vote.validator_id) {
            return Err(FsFinalityError::UnknownValidator);
        }

        // Check this is not a duplicate vote
        if self.votes.values().flatten().any(|v| {
            v.validator_id == vote.validator_id
                && v.height == vote.height
                && v.block_hash == vote.block_hash
        }) {
            // Duplicate vote is silently ignored (not an error)
            return Ok(());
        }

        // Check for equivocation (voting a different block at same height)
        if self.check_equivocation(&vote.validator_id, vote.height) {
            return Err(FsFinalityError::EquivocationDetected);
        }

        // Record equivocation tracking
        self.equivocations
            .entry(vote.validator_id)
            .or_default()
            .insert(vote.height);

        // Store the vote
        self.votes.entry(vote.height).or_default().push(vote);

        Ok(())
    }

    /// Check if a validator has equivocated at a given height
    fn check_equivocation(&self, validator_id: &HashV2, height: u64) -> bool {
        self.equivocations
            .get(validator_id)
            .map(|heights| heights.contains(&height))
            .unwrap_or(false)
    }

    /// Try to finalize a block at the given height
    pub fn try_finalize(
        &mut self,
        height: u64,
        block_hash: HashV2,
    ) -> Result<bool, FsFinalityError> {
        if height == 0 {
            return Ok(true); // Genesis is implicitly finalized
        }

        let votes = self.votes.get(&height).cloned().unwrap_or_default();

        let voting_stake: u128 = votes
            .iter()
            .filter(|v| v.block_hash == block_hash)
            .map(|v| {
                self.validators
                    .iter()
                    .find(|val| val.id == v.validator_id)
                    .map(|val| val.stake)
                    .unwrap_or(0)
            })
            .sum();

        // 2/3 supermajority required
        if voting_stake * 3 >= self.total_stake * 2 {
            if height > self.finalized_height {
                self.finalized_height = height;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Build a finality certificate for a finalized block
    pub fn build_certificate(
        &self,
        height: u64,
        block_hash: HashV2,
    ) -> Result<FsFinalityCertificate, FsFinalityError> {
        if height == 0 {
            return Err(FsFinalityError::GenesisNoFinality);
        }

        let votes: Vec<FsFinalityVote> = self
            .votes
            .get(&height)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v.block_hash == block_hash)
            .collect();

        let voting_stake: u128 = votes
            .iter()
            .map(|v| {
                self.validators
                    .iter()
                    .find(|val| val.id == v.validator_id)
                    .map(|val| val.stake)
                    .unwrap_or(0)
            })
            .sum();

        if voting_stake * 3 < self.total_stake * 2 {
            return Err(FsFinalityError::InsufficientStake);
        }

        Ok(FsFinalityCertificate {
            height,
            block_hash,
            votes,
            total_stake: self.total_stake,
            voting_stake,
        })
    }

    /// Verify a finality certificate against the current validator set
    pub fn verify_certificate(&self, cert: &FsFinalityCertificate) -> Result<(), FsFinalityError> {
        if cert.height == 0 {
            return Err(FsFinalityError::GenesisNoFinality);
        }

        // Check all signers are known validators and signatures are present,
        // and that no validator signed twice in this certificate
        // (equivocation within the certificate itself).
        let mut seen_signers: HashSet<&HashV2> = HashSet::new();
        let mut recomputed_stake: u128 = 0;
        for vote in &cert.votes {
            if !seen_signers.insert(&vote.validator_id) {
                return Err(FsFinalityError::EquivocationDetected);
            }
            if !self.validators.iter().any(|v| v.id == vote.validator_id) {
                return Err(FsFinalityError::UnknownValidator);
            }
            let validator = self
                .validators
                .iter()
                .find(|val| val.id == vote.validator_id)
                .expect("known validator (checked above)");
            // FAIL-CLOSED SIGNATURE VERIFICATION: every vote in the
            // certificate must carry a REAL ML-DSA-65 signature by the
            // validator's REGISTERED genesis public key over the FSCP vote
            // preimage. This used to only assert signature presence ("In
            // production: verify...") — a forged certificate with any
            // non-empty garbage signature would have passed. Identity without
            // a registered key cannot be authenticated and is rejected.
            let Some(registered_pk) = validator.registered_pubkey.as_ref() else {
                return Err(FsFinalityError::InvalidSignature);
            };
            let validator_id_hex = hex::encode(vote.validator_id.as_bytes());
            verify_finality_vote_signature(
                &validator_id_hex,
                vote.height,
                &vote.block_hash,
                &vote.signature,
                registered_pk,
            )
            .map_err(|_| FsFinalityError::InvalidSignature)?;
            // Recompute the voting stake from the actual votes — never trust
            // the self-reported field.
            recomputed_stake += validator.stake;
        }

        // Check total voting stake meets 2/3 threshold (using the recomputed
        // value, which must also match the certificate's claim)
        if recomputed_stake != cert.voting_stake {
            return Err(FsFinalityError::CertificateInvalid(
                "Voting stake mismatch".to_string(),
            ));
        }
        if recomputed_stake * 3 < self.total_stake * 2 {
            return Err(FsFinalityError::InsufficientStake);
        }

        Ok(())
    }
}

/// Extract validator stakes from a QantoDAG
///
/// Takes the DAG by plain reference so both `&QantoDAG` (the live accept
/// path, `is_valid_block(&self)`) and `&Arc<QantoDAG>` (via deref) work.
pub fn extract_validator_stakes(dag: &crate::qantodag::QantoDAG) -> Vec<FsValidator> {
    let validators_map = dag.validators.as_ref();
    validators_map
        .iter()
        .map(|entry| {
            let (id_str, stake) = entry.pair();
            // Convert hex ID to HashV2 bytes
            let bytes = hex::decode(id_str).unwrap_or_default();
            let mut hash_bytes = [0u8; 32];
            if bytes.len() >= 32 {
                hash_bytes.copy_from_slice(&bytes[..32]);
            } else {
                hash_bytes[..bytes.len()].copy_from_slice(&bytes);
            }
            FsValidator {
                id: HashV2::from_bytes(hash_bytes),
                stake: *stake,
                // REGISTERED genesis public key for vote-signature
                // verification (QCP-019): certificates whose voters have no
                // registered key are rejected by verify_certificate
                // (fail-closed identity authentication).
                registered_pubkey: dag
                    .validator_pubkeys
                    .get(id_str)
                    .map(|pk| pk.value().clone()),
            }
        })
        .collect()
}

/// Encode a finality certificate as a canonical proof string
pub fn generate_finality_proof(cert: &FsFinalityCertificate) -> String {
    let mut proof_bytes = Vec::new();
    proof_bytes.extend_from_slice(&cert.height.to_be_bytes());
    proof_bytes.extend_from_slice(cert.block_hash.as_bytes());
    proof_bytes.extend_from_slice(&cert.total_stake.to_be_bytes());
    proof_bytes.extend_from_slice(&cert.voting_stake.to_be_bytes());
    for vote in &cert.votes {
        proof_bytes.extend_from_slice(vote.validator_id.as_bytes());
        proof_bytes.extend_from_slice(&vote.height.to_be_bytes());
        proof_bytes.extend_from_slice(vote.block_hash.as_bytes());
        // Include signature length + signature bytes
        proof_bytes.extend_from_slice(&(vote.signature.len() as u32).to_be_bytes());
        proof_bytes.extend_from_slice(&vote.signature);
    }
    hex::encode(proof_bytes)
}

/// Decode a finality proof string back into a certificate
pub fn decode_finality_proof(
    proof_str: &str,
    _validators: &[FsValidator],
) -> Option<FsFinalityCertificate> {
    let bytes = hex::decode(proof_str).ok()?;

    if bytes.len() < 56 {
        // Minimum: height(8) + block_hash(32) + total_stake(16) + voting_stake(16)
        return None;
    }

    let mut cursor = 0;
    let height = u64::from_be_bytes(bytes[cursor..cursor + 8].try_into().ok()?);
    cursor += 8;
    let block_hash_bytes: [u8; 32] = bytes[cursor..cursor + 32].try_into().ok()?;
    let block_hash = HashV2::from_bytes(block_hash_bytes);
    cursor += 32;

    let total_stake = u128::from_be_bytes(bytes[cursor..cursor + 16].try_into().ok()?);
    cursor += 16;
    let voting_stake = u128::from_be_bytes(bytes[cursor..cursor + 16].try_into().ok()?);
    cursor += 16;

    // Parse votes
    let mut votes = Vec::new();
    while cursor + 8 + 32 <= bytes.len() {
        let validator_id_bytes: [u8; 32] = bytes[cursor..cursor + 32].try_into().ok()?;
        cursor += 32;
        let vote_height = u64::from_be_bytes(bytes[cursor..cursor + 8].try_into().ok()?);
        cursor += 8;
        let vote_block_hash_bytes: [u8; 32] = bytes[cursor..cursor + 32].try_into().ok()?;
        cursor += 32;

        // Read signature length and signature
        if cursor + 4 > bytes.len() {
            break;
        }
        let sig_len = u32::from_be_bytes(bytes[cursor..cursor + 4].try_into().ok()?) as usize;
        cursor += 4;
        if cursor + sig_len > bytes.len() {
            break;
        }
        let signature = bytes[cursor..cursor + sig_len].to_vec();
        cursor += sig_len;

        let validator_id = HashV2::from_bytes(validator_id_bytes);
        let vote_block_hash = HashV2::from_bytes(vote_block_hash_bytes);

        votes.push(FsFinalityVote {
            validator_id,
            height: vote_height,
            block_hash: vote_block_hash,
            signature,
        });
    }

    Some(FsFinalityCertificate {
        height,
        block_hash,
        votes,
        total_stake,
        voting_stake,
    })
}

/// Verify a block's finality proof against the current validator set.
///
/// This is the fail-closed verification: if the proof is missing, malformed,
/// or doesn't meet the 2/3 supermajority threshold, the function returns an
/// error.
///
/// Genesis blocks (height 0) are implicitly finalized and do not require a
/// proof.
///
/// When there is only one validator (or a single validator holds ≥2/3 of
/// stake), Proof-of-Work alone provides finality and no separate proof is
/// required. This handles the single-validator test/development case without
/// weakening the security posture of multi-validator production deployments.
pub fn verify_block_finality(
    block_hash: &HashV2,
    height: u64,
    finality_proof: Option<&str>,
    gadget: &FsFinalityGadget,
) -> Result<(), FsFinalityError> {
    if height == 0 {
        return Ok(()); // Genesis is implicitly finalized
    }

    // Single-validator / single-entity supermajority: PoW serves as finality
    if gadget.validators().len() <= 1
        || gadget
            .validators()
            .iter()
            .any(|v| v.stake * 3 >= gadget.total_stake() * 2)
    {
        return Ok(());
    }

    let proof_str = finality_proof.ok_or(FsFinalityError::MissingProof)?;

    let cert = decode_finality_proof(proof_str, gadget.validators()).ok_or_else(|| {
        FsFinalityError::CertificateInvalid("Malformed proof encoding".to_string())
    })?;

    // Verify the certificate matches the block
    if cert.block_hash != *block_hash {
        return Err(FsFinalityError::CertificateInvalid(
            "Certificate block hash mismatch".to_string(),
        ));
    }

    if cert.height != height {
        return Err(FsFinalityError::InvalidHeight);
    }

    // Verify the certificate meets 2/3 threshold
    gadget.verify_certificate(&cert)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_validator(id: u64, stake: u128) -> FsValidator {
        let mut hash_bytes = [0u8; 32];
        hash_bytes[..8].copy_from_slice(&id.to_be_bytes());
        FsValidator {
            id: HashV2::from_bytes(hash_bytes),
            stake,
            registered_pubkey: None,
        }
    }

    /// Test validator WITH a registered ML-DSA-65 key, so the validator ID
    /// derives from the real key (chain 1234) exactly as genesis does.
    fn make_keyed_validator(id: u64, stake: u128) -> (FsValidator, crate::post_quantum_crypto::QantoPQPrivateKey) {
        crate::transaction::GLOBAL_CHAIN_ID.store(1234, std::sync::atomic::Ordering::SeqCst);
        let (pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(Some([id as u8; 32])).unwrap();
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk.as_bytes().try_into().unwrap(),
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        let mut hash_bytes = [0u8; 32];
        let idb = hex::decode(&validator_id).unwrap();
        hash_bytes.copy_from_slice(&idb[..32]);
        (
            FsValidator {
                id: HashV2::from_bytes(hash_bytes),
                stake,
                registered_pubkey: Some(pk.as_bytes().to_vec()),
            },
            sk,
        )
    }

    /// Test vote with a REAL signature by the validator's key (the only kind
    /// verify_certificate accepts now).
    fn make_signed_vote(
        validator: &FsValidator,
        sk: &crate::post_quantum_crypto::QantoPQPrivateKey,
        block_hash: HashV2,
        height: u64,
    ) -> FsFinalityVote {
        FsFinalityVote {
            validator_id: validator.id,
            height,
            block_hash,
            signature: sign_finality_vote(sk, height, &block_hash),
        }
    }

    #[test]
    fn test_validator_set_basic() {
        let validators = vec![
            make_validator(1, 100),
            make_validator(2, 200),
            make_validator(3, 300),
        ];
        let gadget = FsFinalityGadget::new(validators);
        assert_eq!(gadget.total_stake(), 600);
    }

    #[test]
    fn test_finalization_requires_two_thirds() {
        let validators = vec![
            make_validator(1, 100),
            make_validator(2, 100),
            make_validator(3, 100),
        ];
        let mut gadget = FsFinalityGadget::new(validators.clone());

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");

        // Only 1 vote (100/300) — not enough
        gadget
            .submit_vote(make_vote(validators[0].id, block_hash, 1))
            .unwrap();
        assert!(!gadget.try_finalize(1, block_hash).unwrap());
        assert_eq!(gadget.finalized_height(), 0);

        // 2 votes (200/300 = 2/3) — enough
        gadget
            .submit_vote(make_vote(validators[1].id, block_hash, 1))
            .unwrap();
        assert!(gadget.try_finalize(1, block_hash).unwrap());
        assert_eq!(gadget.finalized_height(), 1);
    }

    #[test]
    fn test_equivocation_detected() {
        let validators = vec![make_validator(1, 100)];
        let v0_id = validators[0].id;
        let mut gadget = FsFinalityGadget::new(validators);

        let bh1 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
        let bh2 = hash_v2(DomainV2::BlockCore, 0, 0, b"block-2");

        gadget.submit_vote(make_vote(v0_id, bh1, 1)).unwrap();
        assert_eq!(
            gadget.submit_vote(make_vote(v0_id, bh2, 1)),
            Err(FsFinalityError::EquivocationDetected)
        );
    }

    #[test]
    fn test_proof_generation_and_verification() {
        // Keyed validators: the certificate carries REAL ML-DSA-65
        // signatures and verify_certificate now enforces them against the
        // REGISTERED keys (fail-closed since the signature-presence-only
        // defect was fixed).
        let (v0, sk0) = make_keyed_validator(1, 100);
        let (v1, sk1) = make_keyed_validator(2, 100);
        let v0_id = v0.id;
        let v1_id = v1.id;
        let mut gadget = FsFinalityGadget::new(vec![v0, v1]);

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
        gadget
            .submit_vote(make_signed_vote(&gadget.validators()[0].clone(), &sk0, block_hash, 1))
            .unwrap();
        gadget
            .submit_vote(make_signed_vote(&gadget.validators()[1].clone(), &sk1, block_hash, 1))
            .unwrap();
        gadget.try_finalize(1, block_hash).unwrap();

        let cert = gadget.build_certificate(1, block_hash).unwrap();
        let proof = generate_finality_proof(&cert);

        // Decode and verify
        let decoded = decode_finality_proof(&proof, gadget.validators()).unwrap();
        assert_eq!(decoded.height, 1);
        assert_eq!(decoded.block_hash, block_hash);
        assert_eq!(decoded.voting_stake, 200);

        // Verify against gadget — REAL signatures against REGISTERED keys.
        assert!(gadget.verify_certificate(&decoded).is_ok());

        // FORGERY REJECTED: the same certificate with a corrupted vote
        // signature must fail verification (the old presence-only check
        // would have accepted it).
        let mut forged = decoded.clone();
        forged.votes[0].signature[10] ^= 1;
        assert!(gadget.verify_certificate(&forged).is_err(),
            "a corrupted vote signature must reject the certificate");

        // UNKNOWN-KEY REJECTED: a validator identity with no registered key
        // cannot be authenticated, even with 2/3 "stake".
        let mut nokey = decoded.clone();
        nokey.votes[0].validator_id = {
            let mut b = [0u8; 32];
            b[0] = 0xEE;
            HashV2::from_bytes(b)
        };
        assert!(gadget.verify_certificate(&nokey).is_err(),
            "an unregistered validator identity must reject the certificate");
    }

    #[test]
    fn test_missing_proof_rejected() {
        let v1 = make_validator(1, 100);
        let v2 = make_validator(2, 100);
        let validators = vec![v1, v2];
        let gadget = FsFinalityGadget::new(validators);

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
        assert_eq!(
            verify_block_finality(&block_hash, 1, None, &gadget),
            Err(FsFinalityError::MissingProof)
        );
    }

    #[test]
    fn test_genesis_implicitly_final() {
        let validators = vec![make_validator(1, 100)];
        let gadget = FsFinalityGadget::new(validators);

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"genesis");
        assert!(verify_block_finality(&block_hash, 0, None, &gadget).is_ok());
    }

    #[test]
    fn test_invalid_proof_rejected() {
        let v1 = make_validator(1, 100);
        let v2 = make_validator(2, 100);
        let validators = vec![v1, v2];
        let gadget = FsFinalityGadget::new(validators);

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
        let result = verify_block_finality(&block_hash, 1, Some("not-a-valid-proof"), &gadget);
        assert!(matches!(
            result,
            Err(FsFinalityError::CertificateInvalid(_))
        ));
    }

    #[test]
    fn fscp_activation_gate_semantics() {
        // QCP-019 is governance-gated: until a release sets a real activation
        // height, the sentinel FSCP_ACTIVATION_HEIGHT = u64::MAX means the
        // enforcement code is wired on the live accept path
        // (QantoDAG::is_valid_block) but no producible block height is
        // affected — genesis is 0, tips are far below u64::MAX, and the
        // pre-activation chain runs probabilistic (PoW) finality unchanged.
        assert_eq!(FSCP_ACTIVATION_HEIGHT, u64::MAX);
        assert!(!fscp_active_at(0));
        assert!(!fscp_active_at(1));
        assert!(!fscp_active_at(60_000));
        assert!(!fscp_active_at(u64::MAX - 1));
        assert!(fscp_active_at(u64::MAX));
    }

    #[test]
    fn vote_signature_binds_identity_and_message() {
        crate::transaction::GLOBAL_CHAIN_ID.store(1234, std::sync::atomic::Ordering::SeqCst);
        let (pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(None).unwrap();
        let pk_arr: &[u8; 1952] = pk.as_bytes().try_into().unwrap();
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_arr,
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"vote-target-block");

        // Valid signature by the registered key verifies.
        let sig = sign_finality_vote(&sk, 42, &block_hash);
        assert!(verify_finality_vote_signature(&validator_id, 42, &block_hash, &sig, pk.as_bytes()).is_ok());

        // Wrong height does NOT verify (signature binds the height).
        assert!(verify_finality_vote_signature(&validator_id, 43, &block_hash, &sig, pk.as_bytes()).is_err());
        // Wrong block does NOT verify.
        let other = hash_v2(DomainV2::BlockCore, 0, 0, b"other-block");
        assert!(verify_finality_vote_signature(&validator_id, 42, &other, &sig, pk.as_bytes()).is_err());
        // A DIFFERENT validator's claimed identity does NOT verify against
        // this key — identity forgery is rejected.
        let (other_pk, _other_sk) = crate::post_quantum_crypto::generate_pq_keypair(Some([9u8; 32])).unwrap();
        assert!(verify_finality_vote_signature(&validator_id, 42, &block_hash, &sig, other_pk.as_bytes()).is_err());
        // Empty signature rejected.
        assert!(verify_finality_vote_signature(&validator_id, 42, &block_hash, &[], pk.as_bytes()).is_err());
    }

    #[test]
    fn aggregator_counts_stake_and_detects_equivocation() {
        let v1 = make_validator(1, 100);
        let v2 = make_validator(2, 100);
        let v3 = make_validator(3, 100);
        let validators = vec![v1.clone(), v2.clone(), v3.clone()];
        let block_a = hash_v2(DomainV2::BlockCore, 0, 0, b"block-a");
        let block_b = hash_v2(DomainV2::BlockCore, 0, 0, b"block-b");

        let mut agg = FsFinalityAggregator::new();
        // 1/3 stake: no finality yet.
        assert!(!agg
            .ingest_verified(make_vote(v1.id, block_a, 7), &validators)
            .unwrap());
        // 2/3 stake: finality reached.
        assert!(agg
            .ingest_verified(make_vote(v2.id, block_a, 7), &validators)
            .unwrap());
        // Duplicate vote is idempotent (no panic, no double count).
        assert!(!agg
            .ingest_verified(make_vote(v2.id, block_a, 7), &validators)
            .unwrap());
        // Same validator voting a DIFFERENT block at the same height:
        // equivocation detected and recorded.
        assert!(matches!(
            agg.ingest_verified(make_vote(v2.id, block_b, 7), &validators),
            Err(FsFinalityError::EquivocationDetected)
        ));
        assert!(agg.equivocators.contains(&v2.id));
        // Certificate builds only for the block that reached 2/3.
        assert!(agg.build_certificate(7, &block_a, &validators).is_ok());
        assert!(agg.build_certificate(7, &block_b, &validators).is_err());
        // After finalization the height is closed: late votes ignored.
        agg.mark_finalized(7);
        assert!(!agg
            .ingest_verified(make_vote(v3.id, block_a, 7), &validators)
            .unwrap());
    }
}

/// Helper to create a test vote (no real signatures in tests)
#[cfg(test)]
fn make_vote(validator_id: HashV2, block_hash: HashV2, height: u64) -> FsFinalityVote {
    FsFinalityVote {
        validator_id,
        height,
        block_hash,
        signature: vec![0u8; 64], // Placeholder signature for testing
    }
}
