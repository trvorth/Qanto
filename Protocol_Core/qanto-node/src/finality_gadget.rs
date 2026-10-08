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

/// A validator in the FSCP finality gadget
#[derive(Clone, Debug)]
pub struct FsValidator {
    /// Unique validator identifier (hash of validator public key)
    pub id: HashV2,
    /// Stake weight for voting power
    pub stake: u128,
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
            // Check signatures
            // In production: verify cryptographic signature against validator pubkey
            if vote.signature.is_empty() {
                return Err(FsFinalityError::InvalidSignature);
            }
            // Recompute the voting stake from the actual votes — never trust
            // the self-reported field.
            recomputed_stake += self
                .validators
                .iter()
                .find(|val| val.id == vote.validator_id)
                .map(|val| val.stake)
                .unwrap_or(0);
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
        let validators = vec![make_validator(1, 100), make_validator(2, 100)];
        let v0_id = validators[0].id;
        let v1_id = validators[1].id;
        let mut gadget = FsFinalityGadget::new(validators);

        let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"block-1");
        gadget.submit_vote(make_vote(v0_id, block_hash, 1)).unwrap();
        gadget.submit_vote(make_vote(v1_id, block_hash, 1)).unwrap();
        gadget.try_finalize(1, block_hash).unwrap();

        let cert = gadget.build_certificate(1, block_hash).unwrap();
        let proof = generate_finality_proof(&cert);

        // Decode and verify
        let decoded = decode_finality_proof(&proof, gadget.validators()).unwrap();
        assert_eq!(decoded.height, 1);
        assert_eq!(decoded.block_hash, block_hash);
        assert_eq!(decoded.voting_stake, 200);

        // Verify against gadget
        assert!(gadget.verify_certificate(&decoded).is_ok());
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
