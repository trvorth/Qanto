//! Deterministic Multi-Validator Byzantine Consensus Harness

use crate::post_quantum_crypto::{generate_pq_keypair, QantoPQPrivateKey, QantoPQPublicKey};
use crate::qantodag::{QantoDAG, QantoDAGError};
use crate::security_tests::new_dummy_with_storage_path;
use crate::types::QuantumResistantSignature;
use ahash::AHashMap as HashMap;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

type ValidatorId = String;

#[derive(Debug, Clone)]
enum NetworkEvent {
    DeliverVote {
        from: ValidatorId,
        to: ValidatorId,
        vote: crate::finality::FinalityVote,
    },
    DropVote {
        from: ValidatorId,
        to: ValidatorId,
    },
    DelayVote {
        from: ValidatorId,
        to: ValidatorId,
        deliver_after: u64,
        vote: crate::finality::FinalityVote,
    },
    DuplicateVote {
        from: ValidatorId,
        to: ValidatorId,
        vote: crate::finality::FinalityVote,
    },
    Partition {
        group_a: Vec<ValidatorId>,
        group_b: Vec<ValidatorId>,
    },
    HealPartition,
    CrashValidator(ValidatorId),
    RestartValidator(ValidatorId),
}

struct NetworkSimulator {
    events: VecDeque<NetworkEvent>,
    current_tick: u64,
    partitions: Vec<(Vec<ValidatorId>, Vec<ValidatorId>)>,
    crashed: Vec<ValidatorId>,
}

impl NetworkSimulator {
    fn new() -> Self {
        Self {
            events: VecDeque::new(),
            current_tick: 0,
            partitions: Vec::new(),
            crashed: Vec::new(),
        }
    }

    fn schedule(&mut self, event: NetworkEvent) {
        self.events.push_back(event);
    }

    fn tick(&mut self) -> Vec<NetworkEvent> {
        self.current_tick += 1;
        let mut delivered = Vec::new();
        let mut remaining = VecDeque::new();

        while let Some(event) = self.events.pop_front() {
            match &event {
                NetworkEvent::DelayVote { deliver_after, .. }
                    if *deliver_after > self.current_tick =>
                {
                    remaining.push_back(event);
                }
                NetworkEvent::DeliverVote { to, from, .. }
                | NetworkEvent::DuplicateVote { to, from, .. }
                    if self.crashed.contains(to) || self.crashed.contains(from) => {}
                NetworkEvent::DeliverVote { from, to, .. }
                | NetworkEvent::DuplicateVote { from, to, .. }
                    if self.is_partitioned(from, to) => {}
                // Review finding T2 (2026-12-16): a scheduled DropVote must be
                // DROPPED — the old catch-all delivered it like any other
                // event, making drop-based fault-injection tests vacuous.
                NetworkEvent::DropVote { .. } => {}
                _ => delivered.push(event),
            }
        }

        self.events = remaining;
        delivered
    }

    fn is_partitioned(&self, a: &str, b: &str) -> bool {
        for (group_a, group_b) in &self.partitions {
            let a_in_a = group_a.contains(&a.to_string());
            let a_in_b = group_b.contains(&a.to_string());
            let b_in_a = group_a.contains(&b.to_string());
            let b_in_b = group_b.contains(&b.to_string());
            if (a_in_a && b_in_b) || (a_in_b && b_in_a) {
                return true;
            }
        }
        false
    }

    fn apply(&mut self, event: &NetworkEvent) {
        match event {
            NetworkEvent::Partition { group_a, group_b } => {
                self.partitions.push((group_a.clone(), group_b.clone()));
            }
            NetworkEvent::HealPartition => {
                self.partitions.clear();
            }
            NetworkEvent::CrashValidator(id) => {
                self.crashed.push(id.clone());
            }
            NetworkEvent::RestartValidator(id) => {
                self.crashed.retain(|v| v != id);
            }
            _ => {}
        }
    }
}

struct ValidatorNode {
    pub validator_id: ValidatorId,
    pub dag: Arc<QantoDAG>,
    pub finality_engine: Arc<crate::finality::FinalityEngine>,
    pub private_key: QantoPQPrivateKey,
    pub public_key: QantoPQPublicKey,
}

impl ValidatorNode {
    fn new(dag: Arc<QantoDAG>, stake: u128) -> Self {
        let (pk, sk) = generate_pq_keypair(None).unwrap();
        let validator_id = hex::encode(pk.as_bytes());

        dag.validators.insert(validator_id.clone(), stake);

        let finality_engine = Arc::new(crate::finality::FinalityEngine::new(Arc::downgrade(&dag)));

        Self {
            validator_id,
            dag,
            finality_engine,
            private_key: sk,
            public_key: pk,
        }
    }

    fn create_vote(&self, block_id: &str, round: u64) -> crate::finality::FinalityVote {
        let vote_msg = Self::build_vote_msg(block_id, &self.validator_id, round, 0);
        let core_sig = crate::post_quantum_crypto::pq_sign(&self.private_key, &vote_msg).unwrap();
        let sig = QuantumResistantSignature {
            signature: core_sig.0,
            signer_public_key: self.public_key.as_bytes().to_vec(),
        };

        crate::finality::FinalityVote {
            block_id: block_id.to_string(),
            validator: self.validator_id.clone(),
            signature: sig,
            round,
            timestamp: 0,
        }
    }

    async fn submit_vote(&self, vote: crate::finality::FinalityVote) -> Result<(), QantoDAGError> {
        self.finality_engine.submit_vote(vote).await
    }

    async fn get_finalized_blocks(&self) -> Vec<String> {
        self.finality_engine
            .get_finalized_blocks()
            .await
            .into_iter()
            .collect()
    }

    async fn is_finalized(&self, block_id: &str) -> bool {
        self.finality_engine.is_finalized(block_id).await
    }

    async fn get_certificate(
        &self,
        block_id: &str,
    ) -> Option<crate::finality::FinalityCertificate> {
        self.finality_engine.get_certificate(block_id).await
    }

    async fn get_slashing_events(&self) -> Vec<crate::finality::SlashingEvent> {
        self.finality_engine.get_slashing_events().await
    }

    fn build_vote_msg(block_id: &str, validator: &str, round: u64, timestamp: u64) -> Vec<u8> {
        let mut msg = Vec::new();
        msg.extend_from_slice(block_id.as_bytes());
        msg.extend_from_slice(validator.as_bytes());
        msg.extend_from_slice(&round.to_be_bytes());
        msg.extend_from_slice(&timestamp.to_be_bytes());
        msg
    }
}

struct ConsensusNetwork {
    pub validators: Vec<ValidatorNode>,
    simulator: RefCell<NetworkSimulator>,
}

impl ConsensusNetwork {
    fn new(num_validators: usize, stake_per_validator: u128) -> Self {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));
        let validators = (0..num_validators)
            .map(|_| ValidatorNode::new(dag.clone(), stake_per_validator))
            .collect();
        Self {
            validators,
            simulator: RefCell::new(NetworkSimulator::new()),
        }
    }

    fn get_validator(&self, id: &str) -> Option<&ValidatorNode> {
        self.validators.iter().find(|v| v.validator_id == id)
    }

    /// Cast a vote from one validator (submit locally first) then broadcast to peers.
    /// Ensures exactly-once local accounting — no duplicate loopback to self.
    async fn cast_and_broadcast_vote(&self, from_idx: usize, block_id: &str, round: u64) {
        let from_validator = &self.validators[from_idx];
        let vote = from_validator.create_vote(block_id, round);

        // 1. Local submission (exactly once)
        let _ = from_validator.submit_vote(vote.clone()).await;

        // 2. Broadcast to peers only (not self)
        for (to_idx, _) in self.validators.iter().enumerate() {
            if to_idx == from_idx {
                continue;
            }
            let to_validator = &self.validators[to_idx];
            self.simulator
                .borrow_mut()
                .schedule(NetworkEvent::DeliverVote {
                    from: from_validator.validator_id.clone(),
                    to: to_validator.validator_id.clone(),
                    vote: vote.clone(),
                });
        }
    }

    /// Broadcast a vote from one validator to all OTHER validators (not self).
    /// Self-submission is handled by the caller via cast_and_broadcast_vote.
    async fn broadcast_vote_to_peers(&self, from_idx: usize, block_id: &str, round: u64) {
        let from_validator = &self.validators[from_idx];
        let vote = from_validator.create_vote(block_id, round);

        // Schedule vote delivery to peers (non-blocking, no lock held)
        for (to_idx, _) in self.validators.iter().enumerate() {
            if to_idx == from_idx {
                continue;
            }
            let to_validator = &self.validators[to_idx];
            self.simulator
                .borrow_mut()
                .schedule(NetworkEvent::DeliverVote {
                    from: from_validator.validator_id.clone(),
                    to: to_validator.validator_id.clone(),
                    vote: vote.clone(),
                });
        }
    }

    async fn unanimous_vote(&self, block_id: &str, round: u64) {
        for i in 0..self.validators.len() {
            self.cast_and_broadcast_vote(i, block_id, round).await;
        }
    }

    async fn split_vote(&self, block_a: &str, block_b: &str, round: u64, split_at: usize) {
        for i in 0..self.validators.len() {
            let block = if i < split_at { block_a } else { block_b };
            self.cast_and_broadcast_vote(i, block, round).await;
        }
    }

    async fn process_events(&self) {
        let events = self.simulator.borrow_mut().tick();
        for event in &events {
            self.simulator.borrow_mut().apply(event);
        }

        for event in events {
            match event {
                NetworkEvent::DeliverVote { to, vote, .. }
                | NetworkEvent::DuplicateVote { to, vote, .. }
                | NetworkEvent::DelayVote { to, vote, .. } => {
                    if let Some(validator) = self.get_validator(&to) {
                        let _ = validator.submit_vote(vote).await;
                    }
                }
                _ => {}
            }
        }
    }

    async fn drain(&self, max_ticks: u64) {
        for _ in 0..max_ticks {
            let prev_len = self.simulator.borrow().events.len();
            self.process_events().await;
            if self.simulator.borrow().events.len() == prev_len && prev_len == 0 {
                break;
            }
        }
    }

    async fn check_convergence(&self) -> (bool, HashMap<String, usize>) {
        let mut block_counts: HashMap<String, usize> = HashMap::new();
        for validator in &self.validators {
            let finalized = validator.get_finalized_blocks().await;
            for block in finalized {
                *block_counts.entry(block).or_insert(0) += 1;
            }
        }

        let total_validators = self.validators.len();
        let converged = !block_counts.is_empty()
            && block_counts
                .values()
                .all(|&count| count == total_validators);
        (converged, block_counts)
    }

    async fn check_finalized_hash_convergence(&self, block_id: &str) -> bool {
        let mut count = 0;
        let mut total = 0;
        for validator in &self.validators {
            total += 1;
            if validator.is_finalized(block_id).await {
                count += 1;
            }
        }
        count == total && total > 0
    }
}

#[cfg(test)]
mod distributed_finality {
    use super::*;

    #[tokio::test]
async fn test_quorum_boundary_n1() {
        let network = ConsensusNetwork::new(1, 100_000_000_000); // 100 QAN >= MIN_VALIDATOR_STAKE (the old 100_000 was below the 50-QAN minimum, so the vote was correctly rejected)
        let block_id = "block_n1";

        // Submit one vote from the single validator
        let vote = network.validators[0].create_vote(block_id, 1);
        let result = network.validators[0].submit_vote(vote).await;
        assert!(
            result.is_ok(),
            "Vote submission should succeed: {:?}",
            result
        );

        // Drain any pending events
        network.drain(10).await;

        // With n=1, single validator has 100% of stake >= 2/3, so it CAN finalize
        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=1: single validator with 100% stake can finalize"
        );
    }

    #[tokio::test]
    async fn test_quorum_boundary_n2() {
        let network = ConsensusNetwork::new(2, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_n2";
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=2: both validators can finalize"
        );
    }

    #[tokio::test]
    async fn test_quorum_boundary_n3() {
        let network = ConsensusNetwork::new(3, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_n3";
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=3: unanimous vote finalizes"
        );
    }

    #[tokio::test]
    async fn test_quorum_boundary_n4() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_n4";
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=4: unanimous vote finalizes"
        );
    }

    #[tokio::test]
    async fn test_quorum_boundary_n7() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_n7";
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=7: unanimous vote finalizes"
        );
    }

    #[tokio::test]
    async fn test_quorum_boundary_n10() {
        let network = ConsensusNetwork::new(10, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_n10";
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=10: unanimous vote finalizes"
        );
    }

    #[tokio::test]
    async fn test_exact_quorum_minus_one_n4() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_exact_minus";

        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            !validator.is_finalized(block_id).await,
            "n=4: 2/4 votes should NOT finalize"
        );
    }

    #[tokio::test]
    async fn test_exact_quorum_n4() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_exact_quorum";

        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;
        network.cast_and_broadcast_vote(2, block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_id).await,
            "n=4: 3/4 votes should finalize"
        );
    }

    #[tokio::test]
    async fn test_duplicate_vote_rejected() {
        let network = ConsensusNetwork::new(3, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_dup";

        let vote = network.validators[0].create_vote(block_id, 1);
        let result1 = network.validators[0].submit_vote(vote.clone()).await;
        match &result1 {
            Ok(()) => eprintln!("First vote OK"),
            Err(e) => eprintln!("First vote ERROR: {:?}", e),
        }
        assert!(
            result1.is_ok(),
            "First vote should succeed: {:?}",
            result1.err()
        );

        let result2 = network.validators[0].submit_vote(vote).await;
        assert!(result2.is_err(), "Duplicate vote should be rejected");
    }

    #[tokio::test]
    async fn test_equivocation_detected() {
        // Test that equivocation is detected when a validator votes for two different blocks
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_a = "block_equiv_a";
        let block_b = "block_equiv_b";

        // Validator 0 votes for block_a
        let vote_a = network.validators[0].create_vote(block_a, 1);
        let result1 = network.validators[0].submit_vote(vote_a).await;
        assert!(result1.is_ok(), "First vote should succeed");

        // Validator 0 votes for block_b (equivocation)
        let vote_b = network.validators[0].create_vote(block_b, 1);
        let result2 = network.validators[0].submit_vote(vote_b).await;

        // Either the vote is rejected OR slashing is recorded
        let slashing_events = network.validators[0].get_slashing_events().await;
        assert!(
            result2.is_err() || !slashing_events.is_empty(),
            "Equivocation should be detected via rejection or slashing"
        );
    }

    #[tokio::test]
    async fn test_convergence_unanimous() {
        let network = ConsensusNetwork::new(5, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_converge";

        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        let (converged, counts) = network.check_convergence().await;
        assert!(converged, "All validators should converge");
        assert_eq!(counts.get(block_id).copied().unwrap_or(0), 5);
    }

    #[tokio::test]
    async fn test_finalized_hash_convergence() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_hash_converge";

        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        assert!(
            network.check_finalized_hash_convergence(block_id).await,
            "All validators should finalize the same block"
        );
    }

    #[tokio::test]
    async fn test_byzantine_minority_n7() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let honest_block = "honest_block";
        let byzantine_block = "byzantine_block";

        for i in 0..5 {
            network.cast_and_broadcast_vote(i, honest_block, 1).await;
        }

        for i in 5..7 {
            network.cast_and_broadcast_vote(i, byzantine_block, 1).await;
        }

        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(honest_block).await,
            "Honest block should be finalized"
        );
        assert!(
            !validator.is_finalized(byzantine_block).await,
            "Byzantine block should NOT be finalized"
        );
    }

    /// Quorum/finality behaviour for conflicting proposals at n=4.
    ///
    /// Scope: single-height quorum arithmetic — a block that receives unanimous
    /// support finalizes, and an unvoted competing block never does. The broader
    /// cross-engine agreement invariant is covered separately by
    /// `test_finalized_hash_convergence_across_engines`.
    #[tokio::test]
    async fn test_conflicting_proposals_n4() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_a = "block_a";
        let block_b = "block_b";

        // NOTE: this `.await` was previously missing, so the returned future was
        // dropped un-polled and no votes were ever cast. The test then asserted
        // against empty state and reported a false pass.
        network.unanimous_vote(block_a, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        assert!(
            validator.is_finalized(block_a).await,
            "block_a should be finalized"
        );
        assert!(
            !validator.is_finalized(block_b).await,
            "block_b should NOT be finalized"
        );
    }

    /// SYMMETRIC 2/2 partition — neither side may finalize.
    ///
    /// Renamed from `test_minority_partition_n4` after the forensic-preserving
    /// port to `SimNetwork`. The old name was misleading: a `[v0,v1] | [v2,v3]`
    /// split has two equal halves and therefore no minority. The safety property
    /// it asserted was correct and is retained verbatim.
    ///
    /// FORENSIC HISTORY: the original test failed under the legacy
    /// `ConsensusNetwork`. Root cause was **legacy harness architecture**, not a
    /// consensus defect, comprising two related flaws:
    ///   1. all validator engines shared ONE `QantoDAG`/validator view, so they
    ///      were never independent protocol participants; and
    ///   2. local `submit_vote` bypassed connectivity entirely, and the
    ///      `Partition` event was only *scheduled* — applied at the first
    ///      `drain` tick, i.e. AFTER all four local submissions had landed.
    /// The unchanged test was executed once and classified as a harness defect
    /// (outcome B) before remediation. No production consensus change was made.
    ///
    /// ARITHMETIC (do not write `Q = 3S`):
    ///     T  = 4S = 200_000_000_000
    ///     Q  = ceil(2T/3) = T - T/3 = 133_333_333_334
    ///     2S =      100_000_000_000  <  Q   (each side, cannot finalize)
    ///     3S =      150_000_000_000  >= Q   (needs 3 distinct validators)
    #[tokio::test]
    async fn test_symmetric_partition_n4_no_side_finalizes() {
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let block_id = "block_partition";

        let mut net = SimNetwork::new(4, s);

        let total: u128 = 4 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert_eq!(total, 200_000_000_000, "T = 4S");
        assert_eq!(quorum, 133_333_333_334, "Q = ceil(2T/3), NOT 3S");
        assert!(2 * s < quorum, "2S must be below quorum");
        assert!(3 * s >= quorum, "3S must reach quorum");

        // Partition BEFORE any voting: [v0,v1] | [v2,v3]. Routing only.
        net.partition(vec![vec![0, 1], vec![2, 3]]);

        // All four validators vote; the transport decides what may cross.
        for i in 0..4 {
            net.cast_vote(i, block_id, 1).await;
        }
        net.deliver_all_pending().await;
        net.release_delayed().await;

        // --- CAUSAL PROOF: why no finality occurred ---
        for i in 0..4 {
            let observed = net.distinct_observed_stake(i, block_id, s);
            assert!(
                observed <= 2 * s,
                "node{i}: observed stake {observed} must be <= 2S ({}) inside a \
                 2/2 partition",
                2 * s
            );
            assert!(
                observed < quorum,
                "node{i}: observed stake {observed} must be below quorum {quorum}"
            );

            assert!(
                net.nodes[i]
                    .finality
                    .get_certificate(block_id)
                    .await
                    .is_none(),
                "node{i}: no certificate may exist below quorum"
            );
            assert!(
                !net.nodes[i].finality.is_finalized(block_id).await,
                "Minority partition should not finalize"
            );

            // No receiver may observe a sender from the opposite partition.
            let own_group: Vec<usize> = if i < 2 { vec![0, 1] } else { vec![2, 3] };
            for sender in net.observed_senders(i) {
                assert!(
                    own_group.contains(&sender),
                    "node{i} observed sender {sender} from the opposite partition"
                );
            }
        }

        // Every cross-partition message must have been suppressed.
        let crossed = net.cross_partition_messages();
        assert!(
            !crossed.is_empty(),
            "the scenario must actually attempt cross-partition delivery"
        );
        for (id, from, to, status) in &crossed {
            assert!(
                matches!(status, DeliveryStatus::Dropped | DeliveryStatus::Delayed),
                "msg #{id} {from}->{to} crossed the partition with status {status:?}"
            );
        }

        println!(
            "2/2 partition: T={total} Q={quorum} each_side=2S={} — no side finalized",
            2 * s
        );
        println!("{}", net.forensic_summary().await);
    }

    /// TRUE MINORITY partition: `[v0,v1,v2] | [v3]`.
    ///
    /// This is the scenario the old `test_minority_partition_n4` name implied but
    /// never tested. It answers exactly ONE question: does quorum availability
    /// behave correctly under ASYMMETRIC partitioning? Healing semantics (round
    /// advancement, stale messages, replay rules, certificate propagation) are
    /// deliberately excluded — see the separate heal test.
    ///
    /// ARITHMETIC (do not write `Q = 3S`):
    ///     T  = 4S = 200_000_000_000
    ///     Q  = ceil(2T/3) = T - T/3 = 133_333_333_334
    ///     majority side = 3S = 150_000_000_000  >= Q   (may finalize)
    ///     isolated side =  S =  50_000_000_000  <  Q   (cannot finalize)
    ///
    /// Note the majority side is NOT required to finalize at a particular
    /// simulated tick — only that it CAN, and that any certificate it produces
    /// carries aggregate_stake >= Q, and that finalized hashes agree.
    #[tokio::test]
    async fn test_minority_partition_n4_majority_can_finalize() {
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let block_id = "block_minority_partition";

        let mut net = SimNetwork::new(4, s);

        let total: u128 = 4 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert_eq!(quorum, 133_333_333_334, "Q = ceil(2T/3), NOT 3S");
        assert!(3 * s >= quorum, "majority side (3S) must reach quorum");
        assert!(s < quorum, "isolated validator (S) must be below quorum");

        // Asymmetric partition: majority [0,1,2], isolated [3]. Routing only.
        net.partition(vec![vec![0, 1, 2], vec![3]]);

        for i in 0..4 {
            net.cast_vote(i, block_id, 1).await;
        }
        net.deliver_all_pending().await;
        net.release_delayed().await;

        // --- MAJORITY SIDE: enough distinct stake exists to reach Q ---
        let mut finalized_hashes: Vec<String> = Vec::new();
        for i in [0usize, 1, 2] {
            let observed = net.distinct_observed_stake(i, block_id, s);
            assert_eq!(
                observed,
                3 * s,
                "node{i} (majority) must observe all 3 in-group validators"
            );
            assert!(
                observed >= quorum,
                "node{i}: observed {observed} must reach quorum {quorum}"
            );

            // Any certificate produced must carry aggregate_stake >= Q.
            if let Some(cert) = net.nodes[i].finality.get_certificate(block_id).await {
                assert!(
                    cert.aggregate_stake >= quorum,
                    "node{i}: certificate aggregate {} must be >= Q {quorum}",
                    cert.aggregate_stake
                );
                assert!(
                    cert.threshold_met,
                    "node{i}: certificate must record quorum"
                );
                assert_eq!(cert.block_id, block_id);
            }

            // Liveness: the majority side MAY finalize. Record the hash if it did.
            if net.nodes[i].finality.is_finalized(block_id).await {
                finalized_hashes.push(block_id.to_string());
            }

            // No majority node may have observed the isolated validator.
            assert!(
                !net.observed_senders(i).contains(&3),
                "node{i} must not observe isolated validator 3"
            );
        }

        assert!(
            !finalized_hashes.is_empty(),
            "majority side holds 3S >= Q and must be able to finalize"
        );
        // Safety: if multiple nodes finalized, their hashes must agree.
        assert!(
            finalized_hashes.windows(2).all(|w| w[0] == w[1]),
            "finalized hashes across majority nodes must agree: {finalized_hashes:?}"
        );

        // --- ISOLATED VALIDATOR: observed stake < Q, no cert, no finality ---
        let iso_observed = net.distinct_observed_stake(3, block_id, s);
        assert_eq!(
            iso_observed, s,
            "isolated validator observes only its own vote"
        );
        assert!(
            iso_observed < quorum,
            "isolated stake {iso_observed} < Q {quorum}"
        );
        assert!(
            net.nodes[3]
                .finality
                .get_certificate(block_id)
                .await
                .is_none(),
            "isolated validator must hold no certificate"
        );
        assert!(
            !net.nodes[3].finality.is_finalized(block_id).await,
            "isolated validator must not finalize independently"
        );
        assert_eq!(
            net.observed_senders(3),
            vec![3],
            "isolated validator must observe only itself"
        );

        println!(
            "3/1 partition: Q={quorum} majority=3S={} isolated=S={} — majority finalized, isolated did not",
            3 * s, s
        );
        println!("{}", net.forensic_summary().await);
    }

    /// B.3 HEAL — lossful 2/2 partition, then connectivity restored.
    ///
    /// Scenario semantics: messages blocked during the partition are LOST
    /// (`Dropped`). `heal()` restores routing only and does NOT resurrect them.
    /// Recovery must therefore come from the protocol re-emitting votes through
    /// the real vote-generation path, not from the harness replaying packets.
    ///
    /// This test does NOT prescribe the recovery algorithm. It drives bounded
    /// rounds through `cast_vote` (production `submit_vote` receiver-side only)
    /// and records WHICH round converged, so same-round recovery, fresh-round
    /// recovery, and no-recovery are distinguishable from evidence.
    ///
    /// ARITHMETIC (do not write `Q = 3S`):
    ///     T  = 4S = 200_000_000_000
    ///     Q  = ceil(2T/3) = T - T/3 = 133_333_333_334
    ///     each side = 2S = 100_000_000_000 < Q
    #[tokio::test]
    async fn test_partition_heal_converges_without_conflicting_finality() {
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let block_id = "block_heal";
        const MAX_ROUNDS: u64 = 5;

        let mut net = SimNetwork::new(4, s);
        let total: u128 = 4 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert_eq!(quorum, 133_333_333_334, "Q = ceil(2T/3), NOT 3S");
        assert!(2 * s < quorum, "each partition side must be below quorum");

        // ---------- PHASE 1: partitioned, round 1 ----------
        net.partition(vec![vec![0, 1], vec![2, 3]]);
        for i in 0..4 {
            net.cast_vote(i, block_id, 1).await;
        }
        net.deliver_all_pending().await;

        // Pre-heal invariants: nothing may finalize, no certificate at all.
        for i in 0..4 {
            let observed = net.distinct_observed_stake(i, block_id, s);
            assert!(
                observed <= 2 * s && observed < quorum,
                "node{i}: pre-heal observed {observed} must be <= 2S and < Q"
            );
            assert!(
                net.nodes[i]
                    .finality
                    .get_certificate(block_id)
                    .await
                    .is_none(),
                "node{i}: no certificate may exist before heal"
            );
            assert!(
                !net.nodes[i].finality.is_finalized(block_id).await,
                "node{i}: must not finalize while partitioned"
            );
        }

        // Cross-partition traffic must actually have been blocked and LOST.
        let crossed = net.cross_partition_messages();
        assert!(!crossed.is_empty(), "scenario must attempt cross traffic");
        for (id, from, to, status) in &crossed {
            assert_eq!(
                *status,
                DeliveryStatus::Dropped,
                "msg #{id} {from}->{to}: lossful partition must drop, not buffer"
            );
        }
        let dropped_pre_heal = crossed.len();

        // ---------- PHASE 2: heal connectivity ONLY ----------
        net.heal();

        // A heal must not resurrect lost packets: still no finality.
        for i in 0..4 {
            assert!(
                !net.nodes[i].finality.is_finalized(block_id).await,
                "node{i}: heal alone must not produce finality (dropped stays dropped)"
            );
        }
        assert_eq!(
            net.log
                .iter()
                .filter(|m| m.status == DeliveryStatus::Dropped)
                .count(),
            dropped_pre_heal,
            "heal must not change the status of already-dropped messages"
        );

        // ---------- PHASE 3: bounded recovery through production paths ----------
        // Re-emit votes round by round and observe which round converges.
        let mut converged_round: Option<u64> = None;
        for round in 1..=MAX_ROUNDS {
            for i in 0..4 {
                net.cast_vote(i, block_id, round).await;
            }
            net.deliver_all_pending().await;

            let mut finalized = 0usize;
            for i in 0..4 {
                if net.nodes[i].finality.is_finalized(block_id).await {
                    finalized += 1;
                }
            }
            if finalized == 4 {
                converged_round = Some(round);
                break;
            }
        }

        // ---------- SAFETY (must hold regardless of recovery path) ----------
        let mut certs = 0usize;
        for i in 0..4 {
            if let Some(cert) = net.nodes[i].finality.get_certificate(block_id).await {
                assert!(
                    cert.aggregate_stake >= quorum,
                    "node{i}: certificate aggregate {} must be >= Q {quorum}",
                    cert.aggregate_stake
                );
                assert_eq!(cert.block_id, block_id, "node{i}: certificate block id");
                certs += 1;
            }
        }

        // No two nodes may finalize different hashes for this block/height.
        let mut per_node: Vec<bool> = Vec::new();
        for i in 0..4 {
            let f = net.nodes[i].finality.get_finalized_blocks().await;
            per_node.push(f.contains(block_id));
        }
        for i in 1..4 {
            assert_eq!(
                per_node[0], per_node[i],
                "node0 and node{i} disagree on finalized state for {block_id}"
            );
        }

        // Voting power must never be double-counted: at most 4 distinct voters.
        for i in 0..4 {
            let observed = net.distinct_observed_stake(i, block_id, s);
            assert!(
                observed <= total,
                "node{i}: observed stake {observed} exceeds total {total}"
            );
        }

        // ---------- CLASSIFY the recovery path from evidence ----------
        let pre = net.pre_heal_ids().len();
        let post = net.post_heal_ids().len();
        let rounds_seen = net.observed_rounds(0);
        let converged = converged_round.is_some();

        println!("=== B.3 HEAL FORENSICS (lossful 2/2) ===");
        println!("  Q={quorum}  each_side=2S={}", 2 * s);
        println!("  pre-heal msgs={pre}  post-heal msgs={post}  dropped={dropped_pre_heal}");
        println!("  node0 observed rounds={rounds_seen:?}");
        println!("  certificates={certs}  converged_round={converged_round:?}");
        println!("{}", net.forensic_summary().await);
        let classification = match converged_round {
            Some(1) => "SAME-ROUND recovery (round 1 re-emission after heal)",
            Some(r) => {
                if r > 1 {
                    "FRESH-ROUND recovery"
                } else {
                    "unknown"
                }
            }
            None => "NO RECOVERY within bound",
        };
        println!("  classification: {classification}");

        assert!(
            converged,
            "no convergence within {MAX_ROUNDS} rounds after heal with all four \
             validators connected — potential liveness defect. rounds_seen={rounds_seen:?}"
        );
    }

    /// B.3 REPLAY — buffered 2/2 partition, then heal + explicit release.
    ///
    /// Distinct from the lossful heal test: here cross-partition messages are
    /// BUFFERED (`Delayed`), not lost. After healing connectivity we explicitly
    /// release them, so old same-round votes arrive AFTER the network has
    /// already made progress. This isolates the replay/staleness question.
    ///
    /// Several protocol outcomes are legitimate: old votes may still be valid
    /// and yield one consistent certificate; they may be rejected as stale; or
    /// they may be ignored as duplicates. This test asserts only the SAFETY
    /// envelope and reports which occurred.
    ///
    /// UNACCEPTABLE (any of these fails the test):
    ///   - conflicting certificates / disagreeing finalized state
    ///   - a certificate with aggregate_stake < Q
    ///   - rollback of a previously finalized block
    ///   - voting power counted more than once (observed stake > T)
    ///
    /// ARITHMETIC (do not write `Q = 3S`):
    ///     T = 4S = 200_000_000_000 ; Q = ceil(2T/3) = 133_333_333_334
    #[tokio::test]
    async fn test_delayed_partition_votes_after_heal_are_handled_safely() {
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let block_id = "block_replay";

        let mut net = SimNetwork::new(4, s);
        let total: u128 = 4 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert_eq!(quorum, 133_333_333_334, "Q = ceil(2T/3), NOT 3S");

        // ---------- PHASE 1: partition, round 1, BUFFER cross traffic ----------
        net.partition(vec![vec![0, 1], vec![2, 3]]);
        for i in 0..4 {
            net.cast_vote(i, block_id, 1).await;
        }

        // Buffer every cross-partition message instead of dropping it.
        // NOTE: `release_delayed` advances the clock by exactly one tick and
        // releases messages whose `release_at_tick <= tick`, so the buffer point
        // must be tick+1 — a far-future tick would make release unreachable and
        // silently turn this into a no-op test.
        let release_at = net.tick + 1;
        let cross_ids: Vec<u64> = net
            .inflight
            .iter()
            .filter(|m| !net.can_reach(m.from, m.to))
            .map(|m| m.id)
            .collect();
        assert!(!cross_ids.is_empty(), "scenario must produce cross traffic");
        for id in &cross_ids {
            assert!(net.delay_message(*id, release_at), "buffer msg #{id}");
        }
        net.deliver_all_pending().await;

        // Pre-heal: still below quorum everywhere, nothing finalized.
        for i in 0..4 {
            assert!(
                net.distinct_observed_stake(i, block_id, s) < quorum,
                "node{i}: must be below Q while partitioned"
            );
            assert!(
                !net.nodes[i].finality.is_finalized(block_id).await,
                "node{i}: must not finalize while partitioned"
            );
        }

        // ---------- PHASE 2: heal, then make progress WITHOUT the old votes ----
        net.heal();
        for i in 0..4 {
            net.cast_vote(i, block_id, 1).await;
        }
        net.deliver_all_pending().await;

        let mut finalized_before_release = 0usize;
        for i in 0..4 {
            if net.nodes[i].finality.is_finalized(block_id).await {
                finalized_before_release += 1;
            }
        }

        // Snapshot certificates so we can prove no rollback / no mutation.
        let mut cert_before: Vec<Option<u128>> = Vec::new();
        for i in 0..4 {
            cert_before.push(
                net.nodes[i]
                    .finality
                    .get_certificate(block_id)
                    .await
                    .map(|c| c.aggregate_stake),
            );
        }

        // ---------- PHASE 3: RELEASE the buffered stale votes ----------
        net.release_delayed().await;

        let mut delivered_stale = 0usize;
        for id in &cross_ids {
            if let Some(m) = net.log.iter().find(|m| m.id == *id) {
                if m.status == DeliveryStatus::Delivered {
                    delivered_stale += 1;
                }
            }
        }

        // GUARD: this test is only meaningful if the buffered votes were really
        // delivered. Without this the whole safety envelope passes vacuously.
        assert_eq!(
            delivered_stale,
            cross_ids.len(),
            "all {} buffered stale votes must actually be delivered on release; \
             only {delivered_stale} were — the replay path was NOT exercised",
            cross_ids.len()
        );

        // ---------- SAFETY ENVELOPE ----------
        for i in 0..4 {
            // No rollback: anything finalized before release stays finalized.
            if cert_before[i].is_some() {
                assert!(
                    net.nodes[i].finality.is_finalized(block_id).await,
                    "node{i}: stale replay must not roll back finalized block"
                );
            }
            // Any certificate must still satisfy quorum.
            if let Some(cert) = net.nodes[i].finality.get_certificate(block_id).await {
                assert!(
                    cert.aggregate_stake >= quorum,
                    "node{i}: post-replay certificate aggregate {} < Q {quorum}",
                    cert.aggregate_stake
                );
                // Aggregate must never exceed total stake (no double counting).
                assert!(
                    cert.aggregate_stake <= total,
                    "node{i}: certificate aggregate {} exceeds total {total} — \
                     voting power double-counted",
                    cert.aggregate_stake
                );
            }
            // Distinct observed stake can never exceed T.
            let observed = net.distinct_observed_stake(i, block_id, s);
            assert!(
                observed <= total,
                "node{i}: observed stake {observed} exceeds total {total}"
            );
        }

        // All nodes must agree on finalized state for this block.
        let mut agree: Vec<bool> = Vec::new();
        for i in 0..4 {
            agree.push(net.nodes[i].finality.is_finalized(block_id).await);
        }
        for i in 1..4 {
            assert_eq!(
                agree[0], agree[i],
                "node0 and node{i} disagree on finalized state after stale replay"
            );
        }

        // Equivocation must NOT be reported: replaying an identical vote is a
        // duplicate, not a conflicting vote for a different block.
        for i in 0..4 {
            let slashes = net.nodes[i].finality.get_slashing_events().await;
            assert!(
                slashes.is_empty(),
                "node{i}: duplicate replay of the SAME vote must not be slashed \
                 as equivocation ({} events)",
                slashes.len()
            );
        }

        println!("=== B.3 REPLAY FORENSICS (buffered 2/2) ===");
        println!("  Q={quorum}  buffered_cross_msgs={}", cross_ids.len());
        println!("  finalized_before_release={finalized_before_release}/4");
        println!("  stale msgs actually delivered on release={delivered_stale}");
        println!("  node0 observed rounds={:?}", net.observed_rounds(0));
        println!("{}", net.forensic_summary().await);
        println!(
            "  outcome: stale same-round votes were {} — safety envelope held",
            if delivered_stale > 0 {
                "DELIVERED and absorbed without conflict/double-count"
            } else {
                "suppressed by the transport policy"
            }
        );
    }

    /// B.3 / C-PHASE STEP 1 — RAW-STORAGE REOPEN SENTINEL.
    ///
    /// Scope is deliberately narrow: does the persistence SUBSTRATE reopen an
    /// existing `data_dir` and return a completed durable write?
    ///
    /// This proves NOTHING about finality durability. Inspection already
    /// established that `FinalityEngine` never writes `finalized_blocks`,
    /// `finality_certificates`, or `pending_votes` into this substrate — the
    /// only finality-related `enqueue_put` calls are in the slashing paths.
    /// This test exists solely so that a later crash/restart FAILURE cannot be
    /// blamed on a broken storage layer.
    ///
    /// Crash boundary is genuine: `storage_a` is the sole owner and is dropped
    /// before `storage_b` is constructed. No `Arc` is cloned across the boundary.
    #[tokio::test]
    async fn test_b3_raw_storage_reopen_sentinel() {
        use crate::qanto_storage::QantoStorage;

        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();

        let key: Vec<u8> = b"b3_restart_sentinel".to_vec();
        let value: Vec<u8> = b"qanto-persistence-survives-reopen".to_vec();

        // ---------- A: open storage at R, write, establish durability ----------
        {
            let storage_a =
                QantoStorage::new(crate::security_tests::get_storage_config(&root_path))
                    .expect("open storage A at root");

            storage_a
                .put(key.clone(), value.clone())
                .expect("put sentinel through real storage API");

            // Explicit write-completion point. `get_storage_config` sets
            // sync_writes:false, so flush()+sync() is the durability contract
            // the API actually offers. A crash AFTER this must not lose data.
            storage_a.flush().expect("flush A");
            storage_a.sync().expect("sync A");

            // Read-back while still open, so a later failure isolates to reopen
            // rather than to the write itself.
            let live = storage_a.get(&key).expect("get from live A");
            assert_eq!(
                live.as_deref(),
                Some(value.as_slice()),
                "sentinel must be readable from the SAME handle that wrote it"
            );

            // ---------- genuine crash: destroy every handle ----------
            drop(storage_a);
        }

        // ---------- B: reopen the EXACT SAME root with a fresh instance ----------
        let storage_b = QantoStorage::new(crate::security_tests::get_storage_config(&root_path))
            .expect("reopen storage B at the same root");

        let recovered = storage_b.get(&key).expect("get from reopened B");

        assert_eq!(
            recovered.as_deref(),
            Some(value.as_slice()),
            "FAIL: the storage/reopen path did not recover a completed durable \
             write. Stop crash/restart testing and investigate storage \
             initialization/flush/reopen semantics first."
        );

        println!("=== B.3 RAW-STORAGE REOPEN SENTINEL ===");
        println!("  root={root_path:?}");
        println!(
            "  wrote {} bytes under {:?}",
            value.len(),
            String::from_utf8_lossy(&key)
        );
        println!("  durability point: flush() + sync() (sync_writes=false)");
        println!("  handle A dropped, fresh instance B constructed at same root");
        println!(
            "  recovered={:?}",
            recovered
                .as_deref()
                .map(|b| String::from_utf8_lossy(b).to_string())
        );
        println!(
            "  PASS: QantoStorage reopens an existing root and retains a completed durable write."
        );
        println!("  NOTE: proves the SUBSTRATE only. Finality maps are still never written to it.");
    }

    /// C-PHASE STEP 2 — NO-RESTART POST-FINALIZATION EQUIVOCATION PROBE.
    ///
    /// Answers exactly ONE question: does ordinary finalization itself erase the
    /// state needed to detect a later conflicting vote at the same safety slot?
    ///
    /// Causal basis under test (inspection, finality.rs):
    ///   - lines 130-150: equivocation detection scans ONLY `pending_votes`,
    ///     looking for a same-validator/same-round vote under a DIFFERENT block_id.
    ///   - line 336: `check_and_finalize` does `pending.remove(block_id)` on
    ///     finalization, deleting precisely those records.
    ///
    /// SLOT IDENTITY NOTE: `FinalityVote` has NO height field. The signed message
    /// is `block_id ‖ validator ‖ round ‖ timestamp`, so the consensus safety slot
    /// is identified by ROUND alone at this layer. "Same (height, round)" therefore
    /// reduces to "same round" here; that is a property of the vote type, not a
    /// simplification by this test.
    ///
    /// NO restart is involved. Everything here is uninterrupted operation.
    ///
    /// Controls before any conclusion:
    ///   (a) the conflicting vote's signature must be VALID, so a rejection
    ///       cannot be explained by crypto failure;
    ///   (b) validator identity and round must be identical between X and Y votes.
    #[tokio::test]
    async fn test_post_finalization_equivocation_probe_no_restart() {
        const R: u64 = 3; // round — identical for X and Y
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let block_x = "block_X_slot_r3";
        let block_y = "block_Y_slot_r3_conflicting";

        // ---- independent engines: A finalizes X; C is a clean signature oracle ----
        let a = IsolatedNode::new("A", s);
        let b = IsolatedNode::new("B", s);
        let c = IsolatedNode::new("C", s);

        // Every engine sees the same validator set so quorum arithmetic matches.
        for node in [&a, &b, &c] {
            node.register_peer(&a.id, s);
            node.register_peer(&b.id, s);
            node.register_peer(&c.id, s);
        }

        let total = 3 * s; // 150_000_000_000
        // QCP-009 strict quorum: Q = floor(2T/3) + 1 = 100_000_000_001.
        // Under strict quorum 2S (= 100_000_000_000) is one unit BELOW Q, so X
        // cannot finalize on two votes; it requires all three equal validators.
        let quorum = total - total / 3 + if total % 3 == 0 { 1 } else { 0 };
        let expected = (2 * total) / 3 + 1;
        assert_eq!(quorum, expected, "n=3 equal stake: strict Q = floor(2T/3)+1");
        assert!(
            2 * s < quorum,
            "two validators (2S) are below strict Q; finalization needs all three"
        );
        assert!(
            3 * s >= quorum,
            "three validators (3S) meet or exceed strict Q"
        );

        // ---- drive X to real finalization on engine A, using ALL THREE validators ----
        let x_from_a = a.create_vote(block_x, R);
        let x_from_b = b.create_vote(block_x, R);
        let x_from_c = c.create_vote(block_x, R);

        a.finality
            .submit_vote(x_from_a.clone())
            .await
            .expect("A's own X vote accepted");

        // Snapshot BEFORE finalization of the equivocation-check input.
        // Probed through the production path only: re-submitting an identical vote
        // is refused as "Duplicate vote" iff the pending record still exists.
        let dup_before = a.finality.submit_vote(x_from_a.clone()).await;
        let record_present_before = dup_before.is_err();
        assert!(
            record_present_before,
            "control: before finalization A must still hold its own X vote"
        );
        assert!(
            !a.finality.is_finalized(block_x).await,
            "one vote (S < Q) must not finalize"
        );

        // Second and third distinct validators drive X to strict quorum.
        a.finality
            .submit_vote(x_from_b.clone())
            .await
            .expect("B's X vote accepted by A");
        a.finality
            .submit_vote(x_from_c.clone())
            .await
            .expect("C's X vote accepted by A");

        // ---- verify X finalized, and observe the pending record afterwards ----
        assert!(
            a.finality.is_finalized(block_x).await,
            "3S == Q: X must be finalized"
        );
        let cert_x = a
            .finality
            .get_certificate(block_x)
            .await
            .expect("X certificate exists");
        assert!(
            cert_x.aggregate_stake >= quorum,
            "X cert must carry >= Q stake"
        );

        // Same production probe as before, now AFTER finalization.
        let dup_after = a.finality.submit_vote(x_from_a.clone()).await;
        let record_present_after = dup_after.is_err();

        // ---- conflicting vote from a validator that DID vote for X ----
        // Same validator (A), same round R — only the block differs.
        let y_from_a = a.create_vote(block_y, R);

        // Control (b): identity and round identical across the two votes.
        assert_eq!(y_from_a.validator, x_from_a.validator, "same validator id");
        assert_eq!(y_from_a.round, x_from_a.round, "same round");
        assert_ne!(y_from_a.block_id, x_from_a.block_id, "different block");

        // Control (a): the conflicting vote must be cryptographically VALID.
        // Proven on engine C, which holds no prior state for this slot: if the
        // signature were bad this would fail inside verify_vote (finality.rs:100).
        let sig_control = c.finality.submit_vote(y_from_a.clone()).await;
        assert!(
            sig_control.is_ok(),
            "CONTROL FAILED: the conflicting Y vote must be cryptographically \
             VALID, otherwise any rejection is a crypto artifact rather than \
             equivocation detection. err={sig_control:?}"
        );

        // ---- feed the conflicting vote through the PRODUCTION receiver on A ----
        let probe = a.finality.submit_vote(y_from_a.clone()).await;

        // ---- classify ----
        let accepted = probe.is_ok();
        let equivocations_a = a.finality.get_equivocations(&a.id).await;
        let slashing_a = a.finality.get_slashing_events().await;
        let y_finalized_a = a.finality.is_finalized(block_y).await;
        let y_cert_a = a.finality.get_certificate(block_y).await;

        println!("=== C-STEP2 POST-FINALIZATION EQUIVOCATION PROBE (no restart) ===");
        println!("  slot: round={R} (FinalityVote carries NO height field)");
        println!("  X={block_x}  Y={block_y}");
        println!("  T={total}  Q={quorum}  (Q == 2S exactly)");
        println!(
            "  X finalized on A: {}",
            a.finality.is_finalized(block_x).await
        );
        println!("  X cert aggregate_stake={}", cert_x.aggregate_stake);
        println!("  --- equivocation-check input (pending_votes) ---");
        println!("  own X vote record present BEFORE finalization: {record_present_before}");
        println!("  own X vote record present AFTER  finalization: {record_present_after}");
        println!("  --- conflicting Y vote, same validator + same round ---");
        println!(
            "  signature-validity control on clean engine C: ok={}",
            sig_control.is_ok()
        );
        println!("  production submit_vote(Y) on A -> {probe:?}");
        println!("  accepted={accepted}");
        println!("  equivocations recorded for A on A: {equivocations_a:?}");
        println!("  slashing events on A: {}", slashing_a.len());
        println!("  Y finalized on A: {y_finalized_a}");
        println!(
            "  Y cert on A: {:?}",
            y_cert_a.as_ref().map(|c| c.aggregate_stake)
        );

        let outcome = if !accepted {
            if !slashing_a.is_empty() {
                "DETECTED AND SLASHED"
            } else {
                "REJECTED BEFORE INSERTION"
            }
        } else if y_finalized_a || y_cert_a.is_some() {
            "ACCEPTED -> SECOND CONFLICTING CERTIFICATE/FINALITY (critical)"
        } else if !equivocations_a.is_empty() {
            "ACCEPTED INTO PENDING, equivocation recorded"
        } else {
            "ACCEPTED INTO PENDING, NO equivocation recorded (detection gap)"
        };
        println!("  OUTCOME: {outcome}");

        if !record_present_after {
            println!(
                "  CAUSAL CHAIN: finalization removed validator {}'s round-{R} \
                 record from pending_votes (finality.rs:336). That map is the \
                 ONLY structure consulted by the equivocation check at \
                 finality.rs:130-150, so detection had no input.",
                a.id
            );
        } else {
            println!(
                "  CAUSAL CHAIN: the pending record SURVIVED finalization, so \
                 equivocation detection retained its input."
            );
        }

        // SAFETY BOUND that must hold regardless of classification: one extra
        // conflicting vote must never by itself produce a second certificate.
        assert!(
            !y_finalized_a,
            "CRITICAL: conflicting block Y reached finality on an engine that had \
             already finalized X at the same round {R}"
        );
        assert!(
            y_cert_a.is_none(),
            "CRITICAL: a second conflicting certificate was constructed for Y at \
             the same slot as the finalized X"
        );
    }

    /// C-PHASE STEP 2A/2B — PROVENANCE ADDENDUM.
    ///
    /// Resolves a contradiction in the first Step-2 run. That run concluded
    /// equivocation was still detected after finalization, but its "AFTER"
    /// snapshot was taken by RE-SUBMITTING A's X vote — which is a MUTATION:
    /// once the entry is gone the duplicate check cannot fire, so the vote is
    /// re-inserted, and `check_and_finalize` then returns early at
    /// finality.rs:251 (`finalized.contains(block_id)`) WITHOUT clearing it
    /// again. The probe therefore recreated the very record whose absence it
    /// was trying to establish.
    ///
    /// This test uses READ-ONLY inspection instead and never re-submits.
    ///
    /// Detector predicate (finality.rs:130-150) requires
    ///   existing.validator == incoming.validator
    ///   && existing.round == incoming.round
    ///   && existing.block_id != incoming.block_id
    /// so ONLY an A/round-3 record under a different block can flag A. Votes
    /// from B or C can never do it — their validator ids differ.
    ///
    /// Writer provenance (Step 2B, verified by search):
    ///   equivocations   <- finality.rs:154-156 ONLY, gated by the pending scan
    ///   slash from vote <- finality.rs:194 ONLY, gated by the same flag
    /// No other mechanism can populate them from `submit_vote`.
    #[tokio::test]
    async fn test_post_finalization_equivocation_provenance_addendum() {
        const R: u64 = 3;
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let block_x = "block_X_slot_r3";
        let block_y = "block_Y_slot_r3_conflicting";

        let a = IsolatedNode::new("A", s);
        let b = IsolatedNode::new("B", s);
        for node in [&a, &b] {
            node.register_peer(&a.id, s);
            node.register_peer(&b.id, s);
        }

        // n=2: T = 2S, Q = T - T/3 = 2S - S/1... compute explicitly.
        let total = 2 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });

        // ---- finalize X on engine A via the production path ----
        a.finality
            .submit_vote(a.create_vote(block_x, R))
            .await
            .expect("A's X vote");
        a.finality
            .submit_vote(b.create_vote(block_x, R))
            .await
            .expect("B's X vote");

        assert!(
            a.finality.is_finalized(block_x).await,
            "X must finalize at n=2 (2S >= Q)"
        );

        // ---- READ-ONLY provenance snapshot: A's surviving pending records ----
        let a_records = a.finality.test_only_pending_records_for(&a.id).await;
        let a_r3_conflicting: Vec<_> = a_records
            .iter()
            .filter(|(blk, rnd)| *rnd == R && blk != block_y)
            .collect();

        println!("=== C-STEP2A PROVENANCE ADDENDUM (read-only, no mutation) ===");
        println!("  T={total}  Q={quorum}");
        println!(
            "  X finalized on A: {}",
            a.finality.is_finalized(block_x).await
        );
        println!("  A's pending records after finalization: {a_records:?}");
        println!(
            "  A/r3 records that could flag a Y vote: {}",
            a_r3_conflicting.len()
        );

        // THE CRITICAL INVARIANT for this addendum.
        assert_eq!(
            a_r3_conflicting.len(),
            0,
            "provenance precondition: there must be NO surviving A/round-{R} \
             record before Y is submitted, else the probe is contaminated"
        );

        // ---- now submit the conflicting Y vote, once, read-only state after ----
        let y_from_a = a.create_vote(block_y, R);
        let probe = a.finality.submit_vote(y_from_a).await;

        let equivocations_a = a.finality.get_equivocations(&a.id).await;
        let slashing_a = a.finality.get_slashing_events().await;
        let y_finalized = a.finality.is_finalized(block_y).await;
        let y_cert = a.finality.get_certificate(block_y).await;

        println!("  --- with ZERO prior A/r3 conflicting records ---");
        println!("  production submit_vote(Y) -> {probe:?}");
        println!("  accepted={}", probe.is_ok());
        println!("  equivocations recorded: {}", equivocations_a.len());
        println!("  slashing events: {}", slashing_a.len());
        println!(
            "  Y finalized: {y_finalized}   Y cert: {:?}",
            y_cert.is_some()
        );

        let verdict = match (probe.is_ok(), equivocations_a.is_empty()) {
            (true, true) => {
                "ABSENT / ACCEPTED / NO EQUIVOCATION \
                 -> removal genuinely creates a detection gap"
            }
            (true, false) => {
                "ABSENT / ACCEPTED / EQUIVOCATION \
                 -> another equivocation mechanism exists"
            }
            (false, _) => "ABSENT / REJECTED -> another guard precedes pending insertion",
        };
        println!("  VERDICT: {verdict}");

        // Safety bound: one vote of weight S cannot alone reach Q.
        assert!(!y_finalized, "single conflicting vote must not finalize Y");
        assert!(y_cert.is_none(), "no second certificate from one vote");
    }

    #[tokio::test]
    async fn test_delayed_messages() {
        // n=3 equal stake. Strict Q = floor(2T/3)+1 = 100,000,000,001.
        // A and B vote immediately -> 2S = 100,000,000,000 < Q (NOT finalized).
        // C's vote is DELAYED; once the clock reaches deliver_after and the
        // simulator releases it, A hears 3S = 150,000,000,000 >= Q -> finalizes.
        // This preserves the delayed-delivery scenario while proving strict
        // quorum: the delayed vote is the one that crosses Q.
        let network = ConsensusNetwork::new(3, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_delayed";

        // A and B vote immediately.
        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;

        // C's vote is delayed; it is NOT broadcast immediately.
        let vote = network.validators[2].create_vote(block_id, 1);
        network
            .simulator
            .borrow_mut()
            .schedule(NetworkEvent::DelayVote {
                from: network.validators[2].validator_id.clone(),
                to: network.validators[0].validator_id.clone(),
                deliver_after: 3,
                vote,
            });

        // Phase 1: drain without the delayed vote; only A+B (2S < Q) heard.
        network.drain(2).await;
        let validator = &network.validators[0];
        assert!(
            !validator.is_finalized(block_id).await,
            "Before the delayed vote, only 2 votes (2S < Q) are present -> must NOT finalize"
        );

        // Phase 2: continue draining; the clock reaches deliver_after=3 and the
        // simulator delivers the delayed C vote to A, crossing strict quorum.
        network.drain(10).await;
        assert!(
            validator.is_finalized(block_id).await,
            "Delayed 3rd vote crosses strict Q after release and must finalize"
        );
    }

    #[tokio::test]
    async fn test_dropped_messages_safety() {
        // n=3 equal stake. Under the QCP-009 STRICT quorum (floor(2T/3)+1),
        // 2 of 3 validators (= 2S) is 2S < Q = 2S+1, so a single dropped vote
        // correctly withholds finality. This is the intended safety behaviour:
        // strict quorum must not finalize on 2/3 exactly when T%3 == 0.
        let network = ConsensusNetwork::new(3, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "block_dropped";

        network.cast_and_broadcast_vote(0, block_id, 1).await;

        network
            .simulator
            .borrow_mut()
            .schedule(NetworkEvent::DropVote {
                from: network.validators[1].validator_id.clone(),
                to: network.validators[0].validator_id.clone(),
            });

        network.cast_and_broadcast_vote(1, block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        // Only 2 of 3 distinct validators can be heard; 2S < Q, so no finality.
        assert!(
            !validator.is_finalized(block_id).await,
            "strict quorum: with one validator's vote dropped, 2/3 (2S < Q) \
             must NOT finalize — safety, not liveness, is the correct outcome"
        );
    }

    /// Certificate construction follows the QCP-009 strict quorum rule:
    ///
    ///   1. one vote alone is below quorum and must not finalize;
    ///   2. the third vote (out of 4) reaches exactly the approved quorum (75%);
    ///   3. the certificate contains three votes — the sealing quorum;
    ///   4. the certificate's aggregate stake is at least `Q = floor(2T/3) + 1`.
    ///
    /// With the strict rule, a 3-validator equal-stake network requires all
    /// three votes (Q = 2S+1 > 2S); use n=4 to demonstrate partial-quorum behaviour.
    #[tokio::test]
    async fn test_certificate_construction() {
        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let network = ConsensusNetwork::new(4, stake);
        let block_id = "block_cert";

        let total: u128 = 4 * stake;
        // QCP-009 strict quorum: Q = floor(2T/3) + 1.
        // T = 4S, T%3 = 2, so Q = 4S - 4S/3 + 0 = 4S - S = 3S - (S/3)
        // i.e., Q = floor(2T/3) + 1 = 133,333,333,334 (< 3S = 150,000,000,000).
        let quorum = total - total / 3 + if total % 3 == 0 { 1 } else { 0 };
        // Expected threshold derived from the canonical mathematical formula,
        // NOT from a hand-computed `3 * stake`.
        let expected = (2 * total) / 3 + 1;
        assert_eq!(quorum, expected, "n=4 equal stake: strict quorum = floor(2T/3)+1");

        let validator = &network.validators[0];

        // (1) A single vote is below quorum and must not finalize.
        let _ = validator
            .finality_engine
            .submit_vote(network.validators[0].create_vote(block_id, 1))
            .await;
        assert!(
            !validator.is_finalized(block_id).await,
            "one vote (aggregate {stake} < quorum {quorum}) must not finalize"
        );
        assert!(
            validator.get_certificate(block_id).await.is_none(),
            "no certificate may exist below quorum"
        );

        // (2) Two votes are still below the strict quorum (2S < Q).
        let _ = validator
            .finality_engine
            .submit_vote(network.validators[1].create_vote(block_id, 1))
            .await;
        assert!(
            !validator.is_finalized(block_id).await,
            "two votes (2S = {} < quorum {quorum}) must NOT finalize under strict quorum",
            2 * stake
        );

        // (3) The third vote reaches the strict quorum and must finalize.
        let _ = validator
            .finality_engine
            .submit_vote(network.validators[2].create_vote(block_id, 1))
            .await;
        assert!(
            validator.is_finalized(block_id).await,
            "third vote reaches quorum {quorum} and must finalize"
        );

        let cert = validator
            .get_certificate(block_id)
            .await
            .expect("certificate must exist once quorum is met");

        assert_eq!(cert.block_id, block_id);
        assert!(cert.threshold_met, "certificate must record threshold_met");

        // (4) The certificate seals with exactly the quorum that produced it.
        assert_eq!(
            cert.votes.len(),
            3,
            "certificate seals with the quorum that produced it (3 of 4 at floor(2T/3)+1)"
        );

        // (5) Aggregate stake must be at least the approved threshold.
        assert!(
            cert.aggregate_stake >= quorum,
            "certificate aggregate {} must be >= approved quorum {quorum}",
            cert.aggregate_stake
        );
        assert_eq!(
            cert.total_stake, total,
            "certificate must record the full active stake"
        );
    }

    #[tokio::test]
    async fn test_slashing_event_accounting() { // named honestly per review T4; no persistence is exercised
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_a = "block_slash_a";
        let block_b = "block_slash_b";

        let vote_a = network.validators[0].create_vote(block_a, 1);
        let _ = network.validators[0].submit_vote(vote_a).await;

        let vote_b = network.validators[0].create_vote(block_b, 1);
        let _ = network.validators[0].submit_vote(vote_b).await;

        let slashing = network.validators[0].get_slashing_events().await;
        assert!(!slashing.is_empty(), "Slashing events should be recorded");
    }

    #[tokio::test]
    async fn test_weighted_stake_quorum() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

        let mut validators = Vec::new();
        let stakes = vec![100, 50, 50];

        for stake in &stakes {
            validators.push(ValidatorNode::new(
                dag.clone(),
                *stake * crate::transaction::SMALLEST_UNITS_PER_QAN,
            ));
        }

        let block_id = "block_weighted";
        let vote_a = validators[0].create_vote(block_id, 1);
        let vote_b = validators[1].create_vote(block_id, 1);

        let _ = validators[0].submit_vote(vote_a).await;
        let _ = validators[0].submit_vote(vote_b).await;

        assert!(
            validators[0].is_finalized(block_id).await,
            "Weighted stake quorum should work"
        );
    }

    // =========================================================================
    // Gate B.0 — Deadlock Investigation: Three minimal scenarios
    // =========================================================================

    // =========================================================================
    // Gate B.1 — Quorum & Normal Convergence
    // =========================================================================

    /// Verify the production quorum calculation: (total_stake * 2) / 3
    /// Tests that the threshold is computed correctly for various validator counts.
    #[tokio::test]
    async fn test_quorum_threshold_calculation() {
        // n=1: total=S, threshold=2S/3. Single validator has S >= 2S/3 → can finalize.
        let network = ConsensusNetwork::new(1, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "q_t_c_n1";
        let vote = network.validators[0].create_vote(block_id, 1);
        let _ = network.validators[0].submit_vote(vote).await;
        network.drain(10).await;
        assert!(
            network.validators[0].is_finalized(block_id).await,
            "n=1: 100% >= 2/3, should finalize"
        );

        // n=4 with equal stake: total=4S, threshold=8S/3≈2.67S. 2 votes = 2S < 2.67S → no finalize.
        let network4 = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id4 = "q_t_c_n4";
        network4.cast_and_broadcast_vote(0, block_id4, 1).await;
        network4.cast_and_broadcast_vote(1, block_id4, 1).await;
        network4.drain(10).await;
        assert!(
            !network4.validators[0].is_finalized(block_id4).await,
            "n=4: 2/4 = 50% < 2/3, should NOT finalize"
        );

        // n=4: 3 votes = 3S >= 2.67S → finalize.
        let network4b = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id4b = "q_t_c_n4b";
        network4b.cast_and_broadcast_vote(0, block_id4b, 1).await;
        network4b.cast_and_broadcast_vote(1, block_id4b, 1).await;
        network4b.cast_and_broadcast_vote(2, block_id4b, 1).await;
        network4b.drain(10).await;
        assert!(
            network4b.validators[0].is_finalized(block_id4b).await,
            "n=4: 3/4 = 75% >= 2/3, should finalize"
        );
    }

    /// Primary safety invariant: all honest validators that finalize height H
    /// must finalize the SAME block hash.
    #[tokio::test]
    async fn test_finalized_hash_convergence_across_engines() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "convergence_block";

        // All 7 validators vote unanimously
        network.unanimous_vote(block_id, 1).await;
        network.drain(10).await;

        // Every engine must have finalized the same block
        for (i, validator) in network.validators.iter().enumerate() {
            assert!(
                validator.is_finalized(block_id).await,
                "Validator {} should have finalized block {}",
                i,
                block_id
            );
        }

        // Verify the safety invariant: all engines agree on finalized blocks
        let finalized_sets: Vec<Vec<String>> =
            futures::future::join_all(network.validators.iter().map(|v| v.get_finalized_blocks()))
                .await;

        let first = &finalized_sets[0];
        for (i, set) in finalized_sets.iter().enumerate().skip(1) {
            assert_eq!(
                first, set,
                "Safety violation: validator 0 and validator {} finalized different blocks",
                i
            );
        }
    }

    /// Certificate must contain the expected unique validators and aggregate stake.
    #[tokio::test]
    async fn test_certificate_construction_quorum() {
        let network = ConsensusNetwork::new(5, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "cert_quorum_block";

        // 3/5 votes = 60% >= 2/3 (actually 60% < 66.7%, so need 4)
        // With equal stake 50 each: total=250, threshold=166.67. 3 votes = 150 < 166.67 → no
        // 4 votes = 200 >= 166.67 → finalize.
        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;
        network.cast_and_broadcast_vote(2, block_id, 1).await;
        network.cast_and_broadcast_vote(3, block_id, 1).await;
        network.drain(10).await;

        let validator = &network.validators[0];
        let cert = validator.get_certificate(block_id).await;
        assert!(cert.is_some(), "Certificate should be created with quorum");
        let cert = cert.unwrap();
        assert_eq!(cert.block_id, block_id);
        assert!(cert.threshold_met, "Certificate threshold should be met");
        assert_eq!(cert.votes.len(), 4, "Certificate should have 4 votes");
        assert_eq!(
            cert.aggregate_stake,
            200 * crate::transaction::SMALLEST_UNITS_PER_QAN
        );
        assert_eq!(
            cert.total_stake,
            250 * crate::transaction::SMALLEST_UNITS_PER_QAN
        );

        // Verify no duplicate validators in certificate
        let unique_validators: std::collections::HashSet<String> =
            cert.votes.iter().map(|v| v.validator.clone()).collect();
        assert_eq!(
            unique_validators.len(),
            4,
            "Certificate should have 4 unique validators"
        );
    }

    /// Duplicate delivery cannot increase effective voting power.
    /// Sending the same validator's vote twice must not count as 2 votes.
    #[tokio::test]
    async fn test_duplicate_delivery_no_extra_voting_power() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "dup_deliver_block";

        // Validator 0 casts a vote (broadcast to all peers)
        network.cast_and_broadcast_vote(0, block_id, 1).await;

        // Now inject a duplicate delivery of the same vote via the network simulator
        // The simulator should already deliver the vote to peers. We add an EXTRA copy.
        let dup_vote = network.validators[0].create_vote(block_id, 1);
        for i in 1..4 {
            let target = &network.validators[i];
            // Inject duplicate delivery events
            network
                .simulator
                .borrow_mut()
                .schedule(NetworkEvent::DuplicateVote {
                    from: network.validators[0].validator_id.clone(),
                    to: target.validator_id.clone(),
                    vote: dup_vote.clone(),
                });
            // Also a normal delivery of the same vote again
            network
                .simulator
                .borrow_mut()
                .schedule(NetworkEvent::DeliverVote {
                    from: network.validators[0].validator_id.clone(),
                    to: target.validator_id.clone(),
                    vote: dup_vote.clone(),
                });
        }

        network.drain(10).await;

        // With only 1 unique validator voting, no quorum is reached regardless of duplicates
        // n=4: total=200S, threshold=133S. 1 vote = 50S < 133S → no finalize.
        for (i, validator) in network.validators.iter().enumerate() {
            assert!(
                !validator.is_finalized(block_id).await,
                "Validator {} should NOT finalize with only 1 unique vote (duplicates don't count)",
                i
            );
        }
    }

    /// Quorum boundary for n=7: quorum-1 = 5 votes should NOT finalize;
    /// quorum = 6 votes SHOULD finalize.
    #[tokio::test]
    async fn test_quorum_boundary_n7_exact() {
        // n=7: total=7S, threshold=14S/3≈4.67S. 4 votes = 4S < 4.67S → no. 5 votes = 5S >= 4.67S → yes.
        // So quorum = ceil(2n/3) = ceil(14/3) = 5. quorum-1 = 4.
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "q_boundary_n7";

        // 4 votes = 200S < 233S threshold → NOT finalized
        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;
        network.cast_and_broadcast_vote(2, block_id, 1).await;
        network.cast_and_broadcast_vote(3, block_id, 1).await;
        network.drain(10).await;
        assert!(
            !network.validators[0].is_finalized(block_id).await,
            "n=7: 4/7 votes < 2/3, should NOT finalize"
        );
    }

    /// n=7 with 5 votes (>= 2/3) should finalize.
    #[tokio::test]
    async fn test_quorum_exact_n7() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "q_exact_n7";

        for i in 0..5 {
            network.cast_and_broadcast_vote(i, block_id, 1).await;
        }
        network.drain(10).await;
        assert!(
            network.validators[0].is_finalized(block_id).await,
            "n=7: 5/7 votes >= 2/3, should finalize"
        );
    }

    /// n=10: total=10S, threshold=20S/3≈6.67S. 6 votes = 6S < 6.67S → no. 7 votes = 7S >= 6.67S → yes.
    #[tokio::test]
    async fn test_quorum_boundary_n10_exact() {
        // quorum-1 = 6 votes → NOT finalized
        let network = ConsensusNetwork::new(10, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "q_boundary_n10";

        for i in 0..6 {
            network.cast_and_broadcast_vote(i, block_id, 1).await;
        }
        network.drain(10).await;
        assert!(
            !network.validators[0].is_finalized(block_id).await,
            "n=10: 6/10 votes < 2/3, should NOT finalize"
        );
    }

    #[tokio::test]
    async fn test_quorum_exact_n10() {
        let network = ConsensusNetwork::new(10, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "q_exact_n10";

        for i in 0..7 {
            network.cast_and_broadcast_vote(i, block_id, 1).await;
        }
        network.drain(10).await;
        assert!(
            network.validators[0].is_finalized(block_id).await,
            "n=10: 7/10 votes >= 2/3, should finalize"
        );
    }

    /// Weighted stake: a single large-stake validator should not be able to finalize alone
    /// if its stake is below 2/3 of total.
    #[tokio::test]
    async fn test_weighted_stake_no_single_validator_dominance() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));
        let base_stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        // 3 validators: stakes = 100, 50, 50. Total = 200. Threshold = 133.
        // Validator with 100 alone < 133 → cannot finalize.
        // v1/v2 must exist so their stake counts toward total_stake, but they never vote.
        let v0 = ValidatorNode::new(dag.clone(), 2 * base_stake);
        let _v1 = ValidatorNode::new(dag.clone(), base_stake);
        let _v2 = ValidatorNode::new(dag.clone(), base_stake);

        let block_id = "weighted_single";
        let vote = v0.create_vote(block_id, 1);
        let _ = v0.submit_vote(vote).await;

        // No other votes → only 100/200 = 50% < 2/3
        assert!(
            !v0.is_finalized(block_id).await,
            "Single validator with 50% stake cannot finalize"
        );
    }

    // =========================================================================
    // Gate B.2 — Byzantine Safety
    // =========================================================================

    /// Equivocation: a validator voting for two different blocks at the same round
    /// must be detected and slashed.
    #[tokio::test]
    async fn test_equivocation_detected_and_slashed() {
        use std::time::Duration;
        use tokio::time::timeout;

        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_a = "equiv_block_a";
        let block_b = "equiv_block_b";

        // Validator 0 votes for block_a
        let vote_a = network.validators[0].create_vote(block_a, 1);
        let result1 = timeout(
            Duration::from_secs(5),
            network.validators[0].submit_vote(vote_a),
        )
        .await
        .expect("First vote timed out");
        assert!(result1.is_ok(), "First vote should succeed");

        // Validator 0 votes for block_b (equivocation)
        let vote_b = network.validators[0].create_vote(block_b, 1);
        let result2 = timeout(
            Duration::from_secs(5),
            network.validators[0].submit_vote(vote_b),
        )
        .await
        .expect("Second vote timed out - possible deadlock");

        // Either the vote is rejected OR slashing is recorded
        let slashing_events = network.validators[0].get_slashing_events().await;
        assert!(
            result2.is_err() || !slashing_events.is_empty(),
            "Equivocation should be detected via rejection or slashing"
        );
    }

    /// Conflicting proposals: two different blocks at the same height cannot both
    /// be finalized.
    #[tokio::test]
    async fn test_conflicting_proposals_only_one_finalizes() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_a = "conflict_block_a";
        let block_b = "conflict_block_b";

        // 5 validators vote for block_a (>= 2/3 of 7)
        for i in 0..5 {
            network.cast_and_broadcast_vote(i, block_a, 1).await;
        }
        // 2 validators vote for block_b
        for i in 5..7 {
            network.cast_and_broadcast_vote(i, block_b, 1).await;
        }
        network.drain(10).await;

        // block_a should be finalized, block_b should not
        assert!(
            network.validators[0].is_finalized(block_a).await,
            "block_a should be finalized with 5/7 votes"
        );
        assert!(
            !network.validators[0].is_finalized(block_b).await,
            "block_b should NOT be finalized with 2/7 votes"
        );
    }

    /// Duplicate votes: the same validator's vote counted multiple times must not
    /// increase effective voting power.
    #[tokio::test]
    async fn test_duplicate_vote_same_validator_no_extra_power() {
        let network = ConsensusNetwork::new(4, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "dup_vote_block";

        // Validator 0 votes twice for the same block
        let vote1 = network.validators[0].create_vote(block_id, 1);
        let vote2 = network.validators[0].create_vote(block_id, 1);

        let result1 = network.validators[0].submit_vote(vote1).await;
        assert!(result1.is_ok(), "First vote should succeed");

        let result2 = network.validators[0].submit_vote(vote2).await;
        assert!(result2.is_err(), "Duplicate vote should be rejected");

        // Only 1 unique vote → no quorum
        assert!(
            !network.validators[0].is_finalized(block_id).await,
            "Duplicate votes should not count as 2 votes"
        );
    }

    /// Reordered delivery: votes delivered out of order must still produce correct
    /// finalization.
    #[tokio::test]
    async fn test_reordered_delivery_correct_finalization() {
        let network = ConsensusNetwork::new(5, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "reorder_block";

        // Cast votes in reverse order (4, 3, 2, 1, 0)
        for i in (0..5).rev() {
            network.cast_and_broadcast_vote(i, block_id, 1).await;
        }
        network.drain(10).await;

        // All 5 votes = 100% >= 2/3 → should finalize
        assert!(
            network.validators[0].is_finalized(block_id).await,
            "Reordered delivery should still finalize"
        );
    }

    /// Dropped delivery: if some votes are dropped, finalization should not occur
    /// unless the remaining votes still meet quorum.
    #[tokio::test]
    async fn test_dropped_delivery_no_false_finalization() {
        let network = ConsensusNetwork::new(5, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let block_id = "drop_block";

        // Only 2 out of 5 validators vote (40% < 2/3)
        network.cast_and_broadcast_vote(0, block_id, 1).await;
        network.cast_and_broadcast_vote(1, block_id, 1).await;
        // Votes from validators 2, 3, 4 are dropped
        network.drain(10).await;

        // 2/5 = 40% < 2/3 → should NOT finalize
        assert!(
            !network.validators[0].is_finalized(block_id).await,
            "Dropped votes should prevent finalization"
        );
    }

    /// Byzantine minority: 2 out of 7 validators are Byzantine but cannot prevent
    /// the honest majority from finalizing.
    #[tokio::test]
    async fn test_byzantine_minority_cannot_prevent_finalization() {
        let network = ConsensusNetwork::new(7, 50 * crate::transaction::SMALLEST_UNITS_PER_QAN);
        let honest_block = "honest_block";
        let byzantine_block = "byzantine_block";

        // 5 honest validators vote for honest_block
        for i in 0..5 {
            network.cast_and_broadcast_vote(i, honest_block, 1).await;
        }
        // 2 Byzantine validators vote for byzantine_block
        for i in 5..7 {
            network.cast_and_broadcast_vote(i, byzantine_block, 1).await;
        }
        network.drain(10).await;

        // Honest block should be finalized
        assert!(
            network.validators[0].is_finalized(honest_block).await,
            "Honest block should be finalized"
        );
        // Byzantine block should not be finalized
        assert!(
            !network.validators[0].is_finalized(byzantine_block).await,
            "Byzantine block should NOT be finalized"
        );
    }

    // =========================================================================
    // Gate B.1/B.2 REOPENED — Quorum intersection safety (QCP-008)
    // =========================================================================

    /// Out-of-model boundary observation: n=3 equal stake puts B at EXACTLY T/3.
    ///
    /// A=B=C=S gives T=3S and B=S=T/3, so `3B < T` is FALSE. This sits ON the
    /// excluded fault boundary rather than inside the `B < T/3` threat model,
    /// so conflicting certificates here do NOT by themselves prove a violation.
    /// Retained as a documented boundary observation only — see
    /// `test_conflicting_certificates_in_model_non_divisible_total` for the
    /// actual in-model P0 reproduction.
    #[tokio::test]
    async fn test_two_thirds_boundary_observation_n3_out_of_model() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));
        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let a = ValidatorNode::new(dag.clone(), stake);
        let b = ValidatorNode::new(dag.clone(), stake); // "Byzantine", but B == T/3
        let c = ValidatorNode::new(dag.clone(), stake);

        let total: u128 = 3 * stake;
        // Document that this configuration is OUTSIDE the fault model.
        assert!(
            3 * stake >= total,
            "n=3 equal stake: B == T/3, which is outside the `3B < T` fault model"
        );

        let block_x = "boundary_obs_x";
        let block_y = "boundary_obs_y";

        let _ = a
            .finality_engine
            .submit_vote(a.create_vote(block_x, 1))
            .await;
        let _ = a
            .finality_engine
            .submit_vote(b.create_vote(block_x, 1))
            .await;
        let _ = c
            .finality_engine
            .submit_vote(b.create_vote(block_y, 1))
            .await;
        let _ = c
            .finality_engine
            .submit_vote(c.create_vote(block_y, 1))
            .await;

        let x = a.finality_engine.get_certificate(block_x).await;
        let y = c.finality_engine.get_certificate(block_y).await;
        println!(
            "n=3 (B == T/3, OUT OF MODEL): cert_x={} cert_y={} — informational only",
            x.is_some(),
            y.is_some()
        );
    }

    /// P0 REPRODUCTION (in-model): conflicting certificates when `T % 3 != 0`.
    ///
    /// Stakes: A=S, B=S (Byzantine), C=S, D=1 atomic unit.
    ///     T  = 3S + 1 = 150_000_000_001
    ///     3B = 3S     = 150_000_000_000 < T   ⟹  B < T/3   (INSIDE fault model)
    ///
    ///     floor(2T/3) = 100_000_000_000   <-- current production threshold
    ///     ceil(2T/3)  = 100_000_000_001   <-- QCP-008 proposed threshold
    ///
    ///     cert X = {A,B} = 2S = 100_000_000_000  -> passes floor, fails ceil
    ///     cert Y = {B,C} = 2S = 100_000_000_000  -> passes floor, fails ceil
    ///
    /// Intersection is {B} alone: zero honest voting power. The intersection
    /// invariant `2Q - T > B` gives 49_999_999_999 > 50_000_000_000 = FALSE.
    ///
    /// This test is EXPECTED TO FAIL until QCP-008 is approved and implemented.
    /// It is the principal P0 evidence for the quorum threshold defect.
    #[tokio::test]
    async fn test_conflicting_certificates_in_model_non_divisible_total() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        // Independent engines per honest validator so cert X and cert Y are
        // produced by genuinely separate finality state.
        let a = ValidatorNode::new(dag.clone(), s); // honest
        let b = ValidatorNode::new(dag.clone(), s); // BYZANTINE (equivocates)
        let c = ValidatorNode::new(dag.clone(), s); // honest

        // D holds a single atomic unit purely to make T non-divisible by 3,
        // which pushes B strictly below T/3 and brings the scenario in-model.
        // NOTE: MIN_VALIDATOR_STAKE gates submit_vote, not stake registration,
        // so D contributes to total_stake without ever voting.
        dag.validators.insert("dust_validator_d".to_string(), 1u128);

        let total: u128 = dag.validators.iter().map(|v| *v.value()).sum();
        let byzantine = s;

        // Confirm we are INSIDE the fault model before asserting safety.
        assert_eq!(total, 3 * s + 1, "total stake must be 3S+1");
        assert!(
            3 * byzantine < total,
            "must be in-model: 3B < T ({} < {})",
            3 * byzantine,
            total
        );
        assert_ne!(total % 3, 0, "total must NOT be divisible by 3");

        let floor_thr = (total * 2) / 3;
        let ceil_thr = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert_eq!(
            ceil_thr,
            floor_thr + 1,
            "ceil must exceed floor when T%3!=0"
        );

        let block_x = "in_model_conflict_x";
        let block_y = "in_model_conflict_y";

        // A's engine sees {A, B} vote for X.
        let _ = a
            .finality_engine
            .submit_vote(a.create_vote(block_x, 1))
            .await;
        let _ = a
            .finality_engine
            .submit_vote(b.create_vote(block_x, 1))
            .await;

        // C's engine sees {B, C} vote for Y — B equivocates.
        let _ = c
            .finality_engine
            .submit_vote(b.create_vote(block_y, 1))
            .await;
        let _ = c
            .finality_engine
            .submit_vote(c.create_vote(block_y, 1))
            .await;

        let cert_x = a.finality_engine.get_certificate(block_x).await;
        let cert_y = c.finality_engine.get_certificate(block_y).await;

        println!(
            "in-model (T={total}, T%3={}, B={byzantine}): floor={floor_thr} ceil={ceil_thr}",
            total % 3
        );
        println!("  cert_x={} cert_y={}", cert_x.is_some(), cert_y.is_some());
        if let Some(cx) = &cert_x {
            println!(
                "  cert_x aggregate={} met={}",
                cx.aggregate_stake, cx.threshold_met
            );
        }
        if let Some(cy) = &cert_y {
            println!(
                "  cert_y aggregate={} met={}",
                cy.aggregate_stake, cy.threshold_met
            );
        }

        let both_certified = cert_x.as_ref().is_some_and(|c| c.threshold_met)
            && cert_y.as_ref().is_some_and(|c| c.threshold_met);

        assert!(
            !both_certified,
            "P0 CONSENSUS SAFETY VIOLATION (in-model, 3B < T): conflicting certificates \
             for {block_x} and {block_y} both reached quorum with T={total} (T%3={}). \
             Intersection is the Byzantine validator alone (zero honest power). \
             floor(2T/3)={floor_thr} is unsafe; QCP-008 proposes ceil(2T/3)={ceil_thr}.",
            total % 3
        );
    }

    /// The quorum intersection invariant, asserted directly over voting-power
    /// arithmetic rather than validator count.
    ///
    /// For every admissible Byzantine stake B with `3B < T`, any two valid
    /// quorum certificates must intersect in more voting power than B:
    ///
    ///     Q_X + Q_Y > T + B    ⟺    2Q - T > B
    ///
    /// Checked for T % 3 ∈ {0,1,2}. Arithmetic is kept overflow-safe: the
    /// invariant is rearranged to avoid `2*Q` on large values.
    #[test]
    fn test_quorum_intersection_invariant_over_voting_power() {
        /// ceil(2T/3), overflow-safe.
        fn ceil_two_thirds(total: u128) -> u128 {
            total - total / 3 + (if total % 3 == 0 { 1 } else { 0 })
        }
        /// Current production rule (unsafe when T % 3 != 0).
        fn floor_two_thirds(total: u128) -> u128 {
            (total * 2) / 3
        }
        /// `2Q - T > B` without computing `2*Q`: Q - (T - Q) > B.
        fn intersection_exceeds(q: u128, total: u128, byz: u128) -> bool {
            let complement = total - q;
            q > complement && (q - complement) > byz
        }

        let mut ceil_violations = 0usize;
        let mut floor_violations = 0usize;

        for total in 3u128..3000 {
            let q_ceil = ceil_two_thirds(total);
            let q_floor = floor_two_thirds(total);
            // Largest integer B satisfying 3B < T.
            let b_max = (total - 1) / 3;

            for byz in [0u128, 1, b_max / 2, b_max.saturating_sub(1), b_max] {
                if 3 * byz >= total {
                    continue;
                }
                if !intersection_exceeds(q_ceil, total, byz) {
                    ceil_violations += 1;
                }
                if !intersection_exceeds(q_floor, total, byz) {
                    floor_violations += 1;
                }
            }
        }

        // ceil(2T/3) must satisfy the invariant for every admissible B.
        assert_eq!(
            ceil_violations, 0,
            "ceil(2T/3) must guarantee honest quorum intersection for all 3B < T"
        );

        // Documents that the CURRENT rule does not. Expected non-zero until
        // QCP-008 lands; this is the arithmetic proof of the defect.
        assert!(
            floor_violations > 0,
            "floor(2T/3) is expected to violate the intersection invariant \
             when T % 3 != 0 — if this assertion fails, the production rule \
             changed and this test must be revisited"
        );
        println!(
            "intersection invariant: ceil violations={ceil_violations}, \
             floor violations={floor_violations}"
        );
    }

    /// **QCP-009 strict quorum**: Q = floor(2T/3) + 1 (strictly > 2/3),
    /// computed as Q = T - T/3 + (if T % 3 == 0 { 1 } else { 0 }).
    /// Must equal the canonical threshold for every residue, and must not
    /// overflow where `(T * 2) / 3` would.
    #[test]
    fn test_strict_quorum_is_exact_and_overflow_safe() {
        for total in 0u128..3000 {
            // Independent canonical reference (NOT the production expression):
            //     Q = floor(2T/3) + 1
            // The production overflow-safe form below must match this for every T.
            let canonical = (2 * total) / 3 + 1;
            // Production overflow-safe expression under test (single +1 term).
            let computed = total - total / 3 + if total % 3 == 0 { 1 } else { 0 };
            assert_eq!(
                computed,
                canonical,
                "Q must be floor(2T/3)+1 for T={total} (T%3={})",
                total % 3
            );
        }

        // Residue behaviour, stated explicitly.
        assert_eq!(
            300u128 - 300 / 3 + 1, 201,
            "T%3==0 -> Q = floor(2T/3) + 1 = 201"
        );
        assert_eq!(
            301u128 - 301 / 3, 201,
            "T%3==1 -> Q = floor(2T/3) + 1 = 201"
        );
        assert_eq!(
            302u128 - 302 / 3, 202,
            "T%3==2 -> Q = floor(2T/3) + 1 = 202"
        );

        // Overflow: Q = T - T/3 + (0 or 1) is well-defined at u128::MAX,
        // `(T*2)/3 + 1` is not.
        let max = u128::MAX;
        let q = max - max / 3 + 1;
        assert!(q > max / 2, "strict Q at u128::MAX must not overflow");
        assert!(
            max.checked_mul(2).is_none(),
            "T*2 must overflow at u128::MAX, demonstrating the hazard in the
             old production expression"
        );
    }

    /// QCP-008 gate: exact Q-1 must fail and exact Q must succeed, for every
    /// residue class of total stake (T % 3 ∈ {0, 1, 2}).
    ///
    /// Exercises the production predicate through real vote submission rather
    /// than recomputing arithmetic, so a divergence between the test's model and
    /// `check_and_finalize` cannot hide.
    #[tokio::test]
    async fn test_quorum_exact_boundary_all_residues() {
        // (label, per-validator stakes) chosen so T % 3 hits 0, 1 and 2.
        // Stakes are large multiples so that Q-1 is still >= MIN_VALIDATOR_STAKE
        // for at least one voting subset.
        let base = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        for (label, stakes) in [
            ("T%3==0", vec![base, base, base]),
            ("T%3==1", vec![base, base, base, 1]),
            ("T%3==2", vec![base, base, base, 2]),
        ] {
            let temp_dir = tempfile::tempdir().unwrap();
            let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

            // Only validators with >= MIN_VALIDATOR_STAKE can vote; dust entries
            // contribute to total_stake to shift the residue.
            let mut voters = Vec::new();
            for s in &stakes {
                if *s >= crate::qantodag::MIN_VALIDATOR_STAKE {
                    voters.push(ValidatorNode::new(dag.clone(), *s));
                } else {
                    dag.validators.insert(format!("dust_{label}_{s}"), *s);
                }
            }

            let total: u128 = dag.validators.iter().map(|v| *v.value()).sum();
            let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
            assert_eq!(
                total % 3,
                match label {
                    "T%3==0" => 0,
                    "T%3==1" => 1,
                    _ => 2,
                },
                "{label}: residue setup"
            );

            // Accumulate votes one at a time; find the first prefix reaching Q.
            let engine = &voters[0].finality_engine;
            let block = format!("residue_block_{label}");
            let mut running: u128 = 0;
            let mut finalized_at: Option<usize> = None;

            for (i, v) in voters.iter().enumerate() {
                let before = engine.is_finalized(&block).await;
                assert!(
                    !before || finalized_at.is_some(),
                    "{label}: finalized before quorum was reached"
                );

                let _ = engine.submit_vote(v.create_vote(&block, 1)).await;
                running += stakes[i];

                let now = engine.is_finalized(&block).await;
                if now && finalized_at.is_none() {
                    finalized_at = Some(i);
                    // The prefix that finalized must be >= Q ...
                    assert!(
                        running >= quorum,
                        "{label}: finalized with aggregate {running} < quorum {quorum}"
                    );
                    // ... and the prefix one vote earlier must have been < Q.
                    let prev = running - stakes[i];
                    assert!(
                        prev < quorum,
                        "{label}: quorum-1 aggregate {prev} should be < quorum {quorum}"
                    );
                }
            }

            println!(
                "{label}: T={total} Q={quorum} finalized_after_vote={:?}",
                finalized_at
            );
            assert!(
                finalized_at.is_some(),
                "{label}: unanimous voting must eventually reach quorum \
                 (T={total}, Q={quorum})"
            );
        }
    }

    /// QCP-008 gate: zero total stake must never finalize, including the
    /// degenerate zero-vote case. Guards the fail-closed branch.
    #[tokio::test]
    async fn test_zero_total_stake_never_finalizes() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

        // No validators registered at all: total_stake == 0.
        dag.validators.clear();
        let total: u128 = dag.validators.iter().map(|v| *v.value()).sum();
        assert_eq!(total, 0, "precondition: total stake must be zero");

        let engine = crate::finality::FinalityEngine::new(Arc::downgrade(&dag));

        // Zero votes: check_all_pending must produce no certificates.
        let certs = engine.check_all_pending().await.unwrap_or_default();
        assert!(
            certs.is_empty(),
            "zero total stake with zero votes must not produce certificates"
        );

        // A validator registered with ZERO stake still leaves total_stake == 0.
        dag.validators
            .insert("zero_stake_validator".to_string(), 0u128);
        let total_after: u128 = dag.validators.iter().map(|v| *v.value()).sum();
        assert_eq!(total_after, 0, "zero-stake validator keeps total at zero");

        let certs2 = engine.check_all_pending().await.unwrap_or_default();
        assert!(
            certs2.is_empty(),
            "zero total stake must not produce certificates even with a \
             registered zero-stake validator"
        );
        assert!(
            !engine.is_finalized("any_block").await,
            "nothing may be finalized under zero total stake"
        );
    }

    /// QCP-008 gate: the quorum expression must not overflow near the stake
    /// type's maximum, where the previous `(total * 2) / 3` form did.
    #[test]
    fn test_quorum_no_overflow_at_large_totals() {
        for total in [
            u128::MAX,
            u128::MAX - 1,
            u128::MAX - 2,
            u128::MAX / 2,
            u128::MAX / 3 * 3,
            1u128 << 127,
            (1u128 << 127) + 1,
        ] {
            // Must not panic in debug (overflow checks on) nor wrap in release.
            let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });

            // Sanity: Q must lie strictly between T/2 and T for large T.
            assert!(quorum > total / 2, "Q must exceed half of T (T={total})");
            assert!(quorum <= total, "Q must not exceed T (T={total})");

            // Intersection margin Q - (T - Q) must be positive and non-wrapping.
            let complement = total - quorum;
            assert!(
                quorum >= complement,
                "Q must be at least its complement (T={total})"
            );
            let margin = quorum - complement;
            assert!(
                margin > 0,
                "intersection margin must be positive (T={total})"
            );

            // The OLD expression is the one that overflows.
            assert!(
                total.checked_mul(2).is_none() || (total * 2) / 3 <= quorum,
                "old floor form must either overflow or be <= ceil form (T={total})"
            );
        }
    }

    // =========================================================================
    // Gate B.3 — Independent per-validator state (isolation prerequisite)
    // =========================================================================

    /// A genuinely independent node: its own QantoDAG, FinalityEngine, storage
    /// root, and ML-DSA keypair. No mutable state is shared with any other node.
    ///
    /// The `TempDir` is retained so the storage root outlives the node.
    #[allow(dead_code)]
    struct IsolatedNode {
        id: String,
        dag: Arc<crate::qantodag::QantoDAG>,
        finality: crate::finality::FinalityEngine,
        storage_root: std::path::PathBuf,
        _temp: tempfile::TempDir,
        pk: Vec<u8>,
        sk: Vec<u8>,
    }

    impl IsolatedNode {
        /// Constructs one node with a caller-provided storage root.
        ///
        /// B.3.1 finding: `new_dummy_with_storage_path` honours the supplied path
        /// (`StorageConfig { data_dir: temp_path.to_path_buf(), .. }`) and builds
        /// every field as a fresh `Arc::new(...)` — it is NOT a clone of shared
        /// internals. `QantoDAG` does have a manual `impl Clone` that shares
        /// `Arc` state, so this harness must never clone a DAG between nodes.
        fn new(label: &str, stake: u128) -> Self {
            let temp = tempfile::tempdir().expect("temp dir");
            let storage_root = temp.path().to_path_buf();

            // Fresh DAG backed by this node's own storage root.
            let dag = Arc::new(new_dummy_with_storage_path(&storage_root));

            // Distinct ML-DSA keypair per node.
            let (pk, sk) =
                crate::post_quantum_crypto::generate_pq_keypair(None).expect("pq keypair");
            let id = hex::encode(pk.as_bytes());

            // This node registers ONLY in its own validator set.
            dag.validators.insert(id.clone(), stake);

            let finality = crate::finality::FinalityEngine::new(Arc::downgrade(&dag));

            Self {
                id,
                dag,
                finality,
                storage_root,
                _temp: temp,
                pk: pk.as_bytes().to_vec(),
                sk: sk.as_bytes().to_vec(),
            }
        }

        /// Registers a peer's validator identity in THIS node's view only.
        fn register_peer(&self, peer_id: &str, stake: u128) {
            self.dag.validators.insert(peer_id.to_string(), stake);
        }

        fn create_vote(&self, block_id: &str, round: u64) -> crate::finality::FinalityVote {
            let msg = ValidatorNode::build_vote_msg(block_id, &self.id, round, 0);
            let sk =
                crate::post_quantum_crypto::QantoPQPrivateKey::from_bytes(&self.sk).expect("sk");
            let core_sig = crate::post_quantum_crypto::pq_sign(&sk, &msg).expect("sign");
            let sig = QuantumResistantSignature {
                signature: core_sig.0,
                signer_public_key: self.pk.clone(),
            };
            crate::finality::FinalityVote {
                block_id: block_id.to_string(),
                validator: self.id.clone(),
                round,
                signature: sig,
                timestamp: 0,
            }
        }

        /// A deterministic fingerprint of this node's mutable consensus state.
        /// Any cross-node mutation leak changes this value.
        async fn state_fingerprint(&self) -> String {
            let mut validators: Vec<(String, u128)> = self
                .dag
                .validators
                .iter()
                .map(|e| (e.key().clone(), *e.value()))
                .collect();
            validators.sort();

            let mut finalized: Vec<String> = self
                .finality
                .get_finalized_blocks()
                .await
                .into_iter()
                .collect();
            finalized.sort();

            let slashing = self.finality.get_slashing_events().await.len();

            format!(
                "blocks={} tips={} validators={:?} finalized={:?} slashing={} \
                 dag_finalized={}",
                self.dag.blocks.len(),
                self.dag.tips.len(),
                validators,
                finalized,
                slashing,
                self.dag.finalized_blocks.len(),
            )
        }
    }

    /// B.3.3 ISOLATION SENTINEL — a hard prerequisite for interpreting any
    /// partition-test result.
    ///
    /// Mutates node A's state (validator set, DAG maps, and finality state via
    /// the production vote path) and proves B/C/D remain byte-identical to their
    /// pre-mutation fingerprints. Also proves storage roots are pairwise
    /// distinct, so in-memory objects cannot secretly share one database.
    ///
    /// If this test fails, `test_minority_partition_n4` results are meaningless.
    #[tokio::test]
    async fn test_b3_isolation_sentinel_local_mutation_does_not_leak() {
        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let a = IsolatedNode::new("a", stake);
        let b = IsolatedNode::new("b", stake);
        let c = IsolatedNode::new("c", stake);
        let d = IsolatedNode::new("d", stake);

        // --- Storage roots must be pairwise distinct ---
        let roots = [
            &a.storage_root,
            &b.storage_root,
            &c.storage_root,
            &d.storage_root,
        ];
        for i in 0..roots.len() {
            for j in (i + 1)..roots.len() {
                assert_ne!(
                    roots[i], roots[j],
                    "nodes {i} and {j} must not share a storage root"
                );
            }
        }

        // --- Distinct ML-DSA identities ---
        let ids = [&a.id, &b.id, &c.id, &d.id];
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                assert_ne!(ids[i], ids[j], "nodes {i} and {j} must have distinct keys");
            }
        }

        // --- Distinct DAG allocations (no shared Arc) ---
        assert!(
            !Arc::ptr_eq(&a.dag, &b.dag)
                && !Arc::ptr_eq(&a.dag, &c.dag)
                && !Arc::ptr_eq(&a.dag, &d.dag)
                && !Arc::ptr_eq(&b.dag, &c.dag)
                && !Arc::ptr_eq(&b.dag, &d.dag)
                && !Arc::ptr_eq(&c.dag, &d.dag),
            "no two nodes may share the same QantoDAG allocation"
        );

        // --- Snapshot B/C/D before mutating A ---
        let b_before = b.state_fingerprint().await;
        let c_before = c.state_fingerprint().await;
        let d_before = d.state_fingerprint().await;

        // --- Mutate ONLY A ---
        // 1. validator-set mutation
        a.register_peer("injected_peer_only_in_a", stake * 7);
        // 2. DAG map mutation (tips is DashMap<u32, AHashSet<String>>, keyed by chain)
        let mut only_in_a = ahash::AHashSet::new();
        only_in_a.insert("tip_only_in_a".to_string());
        a.dag.tips.insert(777u32, only_in_a);
        // 3. finality state mutation through the PRODUCTION vote path
        let _ = a
            .finality
            .submit_vote(a.create_vote("block_only_in_a", 1))
            .await;

        // A must actually have changed, or the sentinel proves nothing.
        let a_fp = a.state_fingerprint().await;
        assert!(
            a_fp.contains("injected_peer_only_in_a"),
            "A's own mutation must be visible in A (sentinel would be vacuous)"
        );

        // --- B/C/D must be byte-identical to their snapshots ---
        assert_eq!(
            b.state_fingerprint().await,
            b_before,
            "mutating A leaked into B"
        );
        assert_eq!(
            c.state_fingerprint().await,
            c_before,
            "mutating A leaked into C"
        );
        assert_eq!(
            d.state_fingerprint().await,
            d_before,
            "mutating A leaked into D"
        );

        // --- A's identities must not appear in peers' validator sets ---
        for (label, node) in [("b", &b), ("c", &c), ("d", &d)] {
            assert!(
                node.dag.validators.get("injected_peer_only_in_a").is_none(),
                "node {label} must not see a validator injected only into A"
            );
            assert!(
                node.dag.tips.get(&777u32).is_none(),
                "node {label} must not see a tip inserted only into A"
            );
            assert!(
                !node.finality.is_finalized("block_only_in_a").await,
                "node {label} must not observe A's local finality state"
            );
        }

        println!("B.3.3 isolation sentinel PASS — 4 independent nodes, distinct roots/keys/DAGs");
    }

    // =========================================================================
    // Gate B.3.4 — Deterministic simulated transport
    // =========================================================================

    /// Lifecycle of a simulated message. Retained for forensic per-node logs.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DeliveryStatus {
        /// Created, not yet acted on.
        Pending,
        /// Handed to the receiver's production `submit_vote`.
        Delivered,
        /// Explicitly dropped, or unroutable because of a partition.
        Dropped,
        /// Held in queue until an explicit release tick.
        Delayed,
        /// The sender's own local submission (never traverses the network).
        LocalSubmit,
    }

    /// One simulated protocol message.
    #[derive(Clone)]
    struct SimMessage {
        id: u64,
        from: usize,
        to: usize,
        block_id: String,
        round: u64,
        vote: crate::finality::FinalityVote,
        status: DeliveryStatus,
        /// For `Delayed`: the tick at which release becomes eligible.
        release_at_tick: u64,
    }

    /// A deterministic message transport with an explicit connectivity matrix.
    ///
    /// Five operations: deliver, drop, delay, duplicate, reorder.
    ///
    /// Partitioning modifies ONLY `partitions` (routing/connectivity). It never
    /// touches validator state, stake, quorum arithmetic, or finality state.
    struct SimNetwork {
        nodes: Vec<IsolatedNode>,
        /// `None` = fully connected. `Some(groups)` = only intra-group routing.
        partitions: Option<Vec<Vec<usize>>>,
        /// In-flight messages awaiting an explicit transport decision.
        inflight: Vec<SimMessage>,
        /// Complete history with final status — the forensic delivery log.
        log: Vec<SimMessage>,
        next_id: u64,
        tick: u64,
        /// First message id minted AFTER `heal()`. Lets the forensic log
        /// distinguish pre-heal from post-heal traffic, which is how
        /// same-round recovery is told apart from fresh-round recovery.
        heal_boundary_id: Option<u64>,
    }

    impl SimNetwork {
        /// Builds `n` independent nodes and gives each the same validator-set
        /// view (identical immutable config; independent mutable state).
        fn new(n: usize, stake: u128) -> Self {
            let nodes: Vec<IsolatedNode> = (0..n)
                .map(|i| IsolatedNode::new(&format!("n{i}"), stake))
                .collect();

            // Every node must know every validator for quorum arithmetic.
            for node in &nodes {
                for peer in &nodes {
                    if peer.id != node.id {
                        node.register_peer(&peer.id, stake);
                    }
                }
            }

            Self {
                nodes,
                partitions: None,
                inflight: Vec::new(),
                log: Vec::new(),
                next_id: 0,
                tick: 0,
                heal_boundary_id: None,
            }
        }

        /// Connectivity check — the ONLY thing a partition affects.
        fn can_reach(&self, from: usize, to: usize) -> bool {
            match &self.partitions {
                None => true,
                Some(groups) => groups.iter().any(|g| g.contains(&from) && g.contains(&to)),
            }
        }

        /// Installs a partition. Touches routing only.
        fn partition(&mut self, groups: Vec<Vec<usize>>) {
            self.partitions = Some(groups);
        }

        /// Removes the partition. Connectivity ONLY.
        ///
        /// This deliberately does NOT resurrect messages already recorded as
        /// `Dropped`: whether packets sent during a partition were lost or
        /// buffered is a property of the transport scenario, not of `heal()`.
        /// A lossful partition leaves them dropped; a buffered partition marks
        /// them `Delayed` instead and releases them explicitly.
        ///
        /// Records the heal boundary so the forensic log can distinguish
        /// messages generated before healing from those generated after.
        fn heal(&mut self) {
            self.partitions = None;
            self.heal_boundary_id = Some(self.next_id);
        }

        /// Message ids strictly below the heal boundary (generated pre-heal).
        fn pre_heal_ids(&self) -> Vec<u64> {
            let b = self.heal_boundary_id.unwrap_or(u64::MAX);
            self.log.iter().filter(|m| m.id < b).map(|m| m.id).collect()
        }

        /// Message ids at or above the heal boundary (generated post-heal).
        fn post_heal_ids(&self) -> Vec<u64> {
            let b = self.heal_boundary_id.unwrap_or(u64::MAX);
            self.log
                .iter()
                .filter(|m| m.id >= b)
                .map(|m| m.id)
                .collect()
        }

        /// Rounds a node actually observed accepted messages for.
        fn observed_rounds(&self, node_idx: usize) -> Vec<u64> {
            let mut v: Vec<u64> = self
                .log
                .iter()
                .filter(|m| {
                    m.to == node_idx
                        && matches!(
                            m.status,
                            DeliveryStatus::Delivered | DeliveryStatus::LocalSubmit
                        )
                })
                .map(|m| m.round)
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        }

        /// RECEIVER-SIDE DELIVERY — the only place production `submit_vote` is
        /// invoked. All state change enters a node through here.
        async fn deliver_to_receiver(
            node: &IsolatedNode,
            vote: crate::finality::FinalityVote,
        ) -> Result<(), QantoDAGError> {
            node.finality.submit_vote(vote).await
        }

        /// A node casts its own vote: local submission (exactly-once, never a
        /// network loopback), then one queued message per peer.
        async fn cast_vote(&mut self, from: usize, block_id: &str, round: u64) {
            let vote = self.nodes[from].create_vote(block_id, round);

            // Local submission — a local action, not a network delivery.
            let _ = Self::deliver_to_receiver(&self.nodes[from], vote.clone()).await;
            let id = self.next_id;
            self.next_id += 1;
            self.log.push(SimMessage {
                id,
                from,
                to: from,
                block_id: block_id.to_string(),
                round,
                vote: vote.clone(),
                status: DeliveryStatus::LocalSubmit,
                release_at_tick: self.tick,
            });

            // Queue one message per peer.
            for to in 0..self.nodes.len() {
                if to == from {
                    continue;
                }
                let id = self.next_id;
                self.next_id += 1;
                self.inflight.push(SimMessage {
                    id,
                    from,
                    to,
                    block_id: block_id.to_string(),
                    round,
                    vote: vote.clone(),
                    status: DeliveryStatus::Pending,
                    release_at_tick: self.tick,
                });
            }
        }

        /// OP 1 — deliver one in-flight message by id. Respects connectivity:
        /// an unroutable message is recorded as Dropped, not delivered.
        async fn deliver(&mut self, msg_id: u64) -> bool {
            let Some(pos) = self.inflight.iter().position(|m| m.id == msg_id) else {
                return false;
            };
            let mut msg = self.inflight.remove(pos);

            if !self.can_reach(msg.from, msg.to) {
                msg.status = DeliveryStatus::Dropped;
                self.log.push(msg);
                return false;
            }

            let _ = Self::deliver_to_receiver(&self.nodes[msg.to], msg.vote.clone()).await;
            msg.status = DeliveryStatus::Delivered;
            self.log.push(msg);
            true
        }

        /// OP 2 — drop a message without delivering it.
        fn drop_message(&mut self, msg_id: u64) -> bool {
            let Some(pos) = self.inflight.iter().position(|m| m.id == msg_id) else {
                return false;
            };
            let mut msg = self.inflight.remove(pos);
            msg.status = DeliveryStatus::Dropped;
            self.log.push(msg);
            true
        }

        /// OP 3 — delay a message until `release_at_tick`. It stays queued.
        fn delay_message(&mut self, msg_id: u64, until_tick: u64) -> bool {
            if let Some(m) = self.inflight.iter_mut().find(|m| m.id == msg_id) {
                m.status = DeliveryStatus::Delayed;
                m.release_at_tick = until_tick;
                true
            } else {
                false
            }
        }

        /// OP 4 — duplicate a message: a second independent copy of the SAME
        /// signed vote, as a real network would replay it.
        fn duplicate_message(&mut self, msg_id: u64) -> Option<u64> {
            let original = self
                .inflight
                .iter()
                .find(|m| m.id == msg_id)
                .or_else(|| self.log.iter().find(|m| m.id == msg_id))?
                .clone();
            let id = self.next_id;
            self.next_id += 1;
            self.inflight.push(SimMessage {
                id,
                status: DeliveryStatus::Pending,
                ..original
            });
            Some(id)
        }

        /// OP 5 — reorder the in-flight queue into an explicit id order.
        fn reorder(&mut self, order: &[u64]) {
            let mut reordered = Vec::with_capacity(self.inflight.len());
            for id in order {
                if let Some(pos) = self.inflight.iter().position(|m| m.id == *id) {
                    reordered.push(self.inflight.remove(pos));
                }
            }
            reordered.append(&mut self.inflight);
            self.inflight = reordered;
        }

        /// Advances the tick and releases every delayed message now eligible.
        async fn release_delayed(&mut self) {
            self.tick += 1;
            let due: Vec<u64> = self
                .inflight
                .iter()
                .filter(|m| m.status == DeliveryStatus::Delayed && m.release_at_tick <= self.tick)
                .map(|m| m.id)
                .collect();
            for id in due {
                self.deliver(id).await;
            }
        }

        /// Delivers every currently pending (non-delayed) message, in queue order.
        async fn deliver_all_pending(&mut self) {
            let pending: Vec<u64> = self
                .inflight
                .iter()
                .filter(|m| m.status == DeliveryStatus::Pending)
                .map(|m| m.id)
                .collect();
            for id in pending {
                self.deliver(id).await;
            }
        }

        fn inflight_ids_from(&self, from: usize) -> Vec<u64> {
            self.inflight
                .iter()
                .filter(|m| m.from == from)
                .map(|m| m.id)
                .collect()
        }

        fn inflight_id(&self, from: usize, to: usize) -> Option<u64> {
            self.inflight
                .iter()
                .find(|m| m.from == from && m.to == to)
                .map(|m| m.id)
        }

        /// Distinct voting stake a node has locally observed for `block_id`,
        /// counted from the transport log: its own LocalSubmit plus every
        /// Delivered message, deduplicated by sender validator identity.
        ///
        /// This is what the receiver could legitimately count toward quorum.
        fn distinct_observed_stake(&self, node_idx: usize, block_id: &str, stake: u128) -> u128 {
            let mut senders: std::collections::BTreeSet<usize> = Default::default();
            for m in self.log.iter().filter(|m| {
                m.to == node_idx
                    && m.block_id == block_id
                    && matches!(
                        m.status,
                        DeliveryStatus::Delivered | DeliveryStatus::LocalSubmit
                    )
            }) {
                senders.insert(m.from);
            }
            senders.len() as u128 * stake
        }

        /// Sender indices whose messages a node actually observed (delivered or
        /// local). Used to prove no cross-partition sender was ever seen.
        fn observed_senders(&self, node_idx: usize) -> Vec<usize> {
            let mut v: Vec<usize> = self
                .log
                .iter()
                .filter(|m| {
                    m.to == node_idx
                        && matches!(
                            m.status,
                            DeliveryStatus::Delivered | DeliveryStatus::LocalSubmit
                        )
                })
                .map(|m| m.from)
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        }

        /// Every logged message that crossed partition groups, with its status.
        fn cross_partition_messages(&self) -> Vec<(u64, usize, usize, DeliveryStatus)> {
            self.log
                .iter()
                .filter(|m| m.from != m.to && !self.can_reach(m.from, m.to))
                .map(|m| (m.id, m.from, m.to, m.status))
                .collect()
        }

        /// Compact per-node forensic summary: finalized state + receiver-visible
        /// message counts by status, plus this node's own storage root.
        async fn forensic_summary(&self) -> String {
            let mut out = String::from("  per-node forensic state:\n");
            for (i, node) in self.nodes.iter().enumerate() {
                let mut delivered = 0usize;
                let mut dropped = 0usize;
                let mut delayed = 0usize;
                let mut local = 0usize;
                for m in self.log.iter().filter(|m| m.to == i) {
                    match m.status {
                        DeliveryStatus::Delivered => delivered += 1,
                        DeliveryStatus::Dropped => dropped += 1,
                        DeliveryStatus::Delayed => delayed += 1,
                        DeliveryStatus::LocalSubmit => local += 1,
                        DeliveryStatus::Pending => {}
                    }
                }
                let finalized = node.finality.get_finalized_blocks().await.len();
                out.push_str(&format!(
                    "    node{i}: finalized_blocks={finalized} \
                     rx(delivered={delivered} dropped={dropped} delayed={delayed} \
                     local={local}) storage={:?}\n",
                    node.storage_root.file_name().unwrap_or_default()
                ));
            }
            out
        }

        /// Per-node forensic report: receiver-visible message history plus local
        /// consensus state. Used to attribute a node's behaviour to the messages
        /// it actually received.
        async fn forensic_report(&self) -> String {
            let mut out = String::new();
            for (i, node) in self.nodes.iter().enumerate() {
                let received: Vec<String> = self
                    .log
                    .iter()
                    .filter(|m| m.to == i)
                    .map(|m| {
                        format!(
                            "#{}({}<-{} r{} {:?})",
                            m.id, m.to, m.from, m.round, m.status
                        )
                    })
                    .collect();
                let mut finalized: Vec<String> = node
                    .finality
                    .get_finalized_blocks()
                    .await
                    .into_iter()
                    .collect();
                finalized.sort();
                out.push_str(&format!(
                    "  node{i}: finalized={finalized:?} validators={} \
                     storage={:?} msgs={received:?}\n",
                    node.dag.validators.len(),
                    node.storage_root.file_name().unwrap_or_default(),
                ));
            }
            out
        }
    }

    /// B.3.4 TRANSPORT SENTINEL — proves all five transport semantics before any
    /// partition test is allowed to depend on them.
    ///
    /// 1. Delivered messages change ONLY the receiver.
    /// 2. Dropped messages leave the receiver unable to progress.
    /// 3. Delayed messages leave the receiver unchanged until explicit release.
    /// 4. Duplicate delivery does not double-count voting power.
    /// 5. Reordered valid messages agree with in-order delivery.
    ///
    /// NOTE on observability: `state_fingerprint` is deliberately insensitive to
    /// sub-quorum pending votes (it reports validators/finalized/slashing/DAG
    /// counts). A single accepted vote below quorum therefore produces no visible
    /// change. This sentinel consequently asserts on QUORUM CROSSING via the
    /// production `is_finalized` path, which is both observable and meaningful.
    #[tokio::test]
    async fn test_b3_transport_sentinel_five_operations() {
        let s = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let block = "transport_sentinel_block";

        // n=4, T=4S. ceil(2T/3) = 133_333_333_334: two validators (2S) fall
        // short, three (3S) clear it. So each node needs 2 peer votes + its own.
        let total: u128 = 4 * s;
        let quorum = total - total / 3 + (if total % 3 == 0 { 1 } else { 0 });
        assert!(
            2 * s < quorum && quorum <= 3 * s,
            "n=4: quorum {quorum} must require 3 validators"
        );

        let mut net = SimNetwork::new(4, s);

        // Every node casts its own vote (local submit only, 12 queued messages).
        for i in 0..4 {
            net.cast_vote(i, block, 1).await;
        }
        assert_eq!(net.inflight.len(), 12, "4 casters x 3 peers");

        // No node can finalize on its own vote alone (1S < quorum).
        for i in 0..4 {
            assert!(
                !net.nodes[i].finality.is_finalized(block).await,
                "node{i} must not finalize on its own vote alone"
            );
        }

        // --- OP 1: DELIVER. Give node1 two distinct peer votes -> 3S >= quorum.
        let m0to1 = net.inflight_id(0, 1).expect("0->1");
        let m2to1 = net.inflight_id(2, 1).expect("2->1");
        assert!(net.deliver(m0to1).await, "0->1 must deliver");
        assert!(net.deliver(m2to1).await, "2->1 must deliver");

        assert!(
            net.nodes[1].finality.is_finalized(block).await,
            "node1 received 2 distinct peer votes (3S total) and must finalize"
        );
        // Delivery to node1 must not have advanced anyone else.
        for i in [0usize, 2, 3] {
            assert!(
                !net.nodes[i].finality.is_finalized(block).await,
                "delivering to node1 must not change node{i}"
            );
        }

        // --- OP 2: DROP. Every message bound for node2 is dropped; node2 must
        // remain stuck at its own single vote and never finalize.
        for from in [0usize, 1, 3] {
            if let Some(id) = net.inflight_id(from, 2) {
                assert!(net.drop_message(id), "{from}->2 must drop");
            }
        }
        assert!(
            !net.nodes[2].finality.is_finalized(block).await,
            "node2 had all inbound messages dropped and must not finalize"
        );

        // --- OP 3: DELAY. node3's inbound votes are delayed; it must not
        // finalize before release, and must finalize after.
        let m0to3 = net.inflight_id(0, 3).expect("0->3");
        let m1to3 = net.inflight_id(1, 3).expect("1->3");
        let release_tick = net.tick + 1;
        assert!(net.delay_message(m0to3, release_tick), "0->3 delay");
        assert!(net.delay_message(m1to3, release_tick), "1->3 delay");

        // Delivering all *pending* traffic must not release delayed messages.
        net.deliver_all_pending().await;
        assert!(
            !net.nodes[3].finality.is_finalized(block).await,
            "node3 must not finalize while its votes are still delayed"
        );

        net.release_delayed().await;
        assert!(
            net.nodes[3].finality.is_finalized(block).await,
            "node3 must finalize once delayed votes are released"
        );

        // node2 must STILL be stuck — a release must not resurrect dropped mail.
        assert!(
            !net.nodes[2].finality.is_finalized(block).await,
            "releasing delayed messages must not deliver node2's dropped mail"
        );

        // --- OP 4: DUPLICATE. On a fresh network, give node0 exactly ONE
        // distinct peer vote, then replay it repeatedly. 2 distinct validators
        // (2S) must never reach quorum however many duplicates arrive.
        let mut dup = SimNetwork::new(4, s);
        let dblock = "duplicate_block";
        dup.cast_vote(0, dblock, 1).await;
        dup.cast_vote(1, dblock, 1).await;

        let one = dup.inflight_id(1, 0).expect("1->0");
        assert!(dup.deliver(one).await, "1->0 must deliver");
        assert!(
            !dup.nodes[0].finality.is_finalized(dblock).await,
            "2 distinct validators (2S) < quorum {quorum}"
        );

        for _ in 0..5 {
            let d = dup.duplicate_message(one).expect("duplicate 1->0");
            dup.deliver(d).await;
        }
        assert!(
            !dup.nodes[0].finality.is_finalized(dblock).await,
            "5 duplicate replays must not double-count validator 1's stake"
        );

        // The TRANSPORT must not deduplicate: all 6 copies (1 original + 5
        // replays) must reach the receiver. Suppression is the production
        // finality layer's job, not the harness's.
        let delivered_to_0 = dup
            .log
            .iter()
            .filter(|m| m.to == 0 && m.status == DeliveryStatus::Delivered)
            .count();
        assert_eq!(
            delivered_to_0, 6,
            "transport must deliver every duplicate copy (1 original + 5 replays); \
             deduplication must NOT happen in the harness"
        );

        // A third DISTINCT validator crosses quorum — proving the block above was
        // exactly-once accounting, not a broken delivery path.
        dup.cast_vote(2, dblock, 1).await;
        let third = dup.inflight_id(2, 0).expect("2->0");
        assert!(dup.deliver(third).await, "2->0 must deliver");
        assert!(
            dup.nodes[0].finality.is_finalized(dblock).await,
            "3 distinct validators (3S) must reach quorum {quorum}"
        );

        // --- OP 5: REORDER. Reversed delivery order must match in-order.
        let mut ordered = SimNetwork::new(4, s);
        let mut shuffled = SimNetwork::new(4, s);
        let rb = "reorder_block";
        for i in 0..3 {
            ordered.cast_vote(i, rb, 1).await;
            shuffled.cast_vote(i, rb, 1).await;
        }
        ordered.deliver_all_pending().await;

        let mut ids: Vec<u64> = shuffled.inflight.iter().map(|m| m.id).collect();
        ids.reverse();
        shuffled.reorder(&ids);
        shuffled.deliver_all_pending().await;

        for i in 0..4 {
            let a = ordered.nodes[i].finality.is_finalized(rb).await;
            let b = shuffled.nodes[i].finality.is_finalized(rb).await;
            assert_eq!(
                a, b,
                "node{i}: reordered delivery must agree with in-order (in={a}, re={b})"
            );
        }

        println!("B.3.4 transport sentinel PASS — deliver/drop/delay/duplicate/reorder");
        println!("{}", net.forensic_summary().await);
    }

    /// Scenario A: Single engine, sequential conflicting votes
    /// Verifies: sequential duplicate/equivocation never hangs
    #[tokio::test]
    async fn test_deadlock_scenario_a_sequential_conflicting() {
        use std::time::Duration;
        use tokio::time::timeout;

        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let (pk, sk) = generate_pq_keypair(None).unwrap();
        let validator_id = hex::encode(pk.as_bytes());
        dag.validators.insert(validator_id.clone(), stake);

        let finality = Arc::new(crate::finality::FinalityEngine::new(Arc::downgrade(&dag)));

        let block_a = "deadlock_a_block";
        let block_b = "deadlock_b_block";

        // Vote for block_a
        let vote_a = build_vote_for_scenario(pk.clone(), sk.clone(), block_a, 1);
        let result_a = timeout(Duration::from_secs(5), finality.submit_vote(vote_a))
            .await
            .expect("Scenario A: first vote timed out — potential deadlock");
        assert!(
            result_a.is_ok(),
            "First vote should succeed: {:?}",
            result_a
        );

        // Vote for block_b (equivocation — same validator, same round, different block)
        let vote_b = build_vote_for_scenario(pk, sk, block_b, 1);
        let result_b = timeout(Duration::from_secs(5), finality.submit_vote(vote_b)).await;

        match result_b {
            Ok(res) => {
                // Either rejected (duplicate) or equivocation detected — both are fine
                println!("Scenario A: second vote completed with result: {:?}", res);
            }
            Err(_) => {
                panic!("SCENARIO A FAILED: submit_vote timed out after 5s — possible deadlock");
            }
        }
    }

    /// Scenario B: Single engine, concurrent conflicting votes
    /// Verifies: concurrent submissions complete deterministically
    #[tokio::test]
    async fn test_deadlock_scenario_b_concurrent_conflicting() {
        use std::time::Duration;
        use tokio::time::timeout;

        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let (pk, sk) = generate_pq_keypair(None).unwrap();
        let validator_id = hex::encode(pk.as_bytes());
        dag.validators.insert(validator_id.clone(), stake);

        let finality = Arc::new(crate::finality::FinalityEngine::new(Arc::downgrade(&dag)));

        let block_a = "deadlock_b_block_a";
        let block_b = "deadlock_b_block_b";

        // Submit both votes concurrently
        let vote_a = build_vote_for_scenario(pk.clone(), sk.clone(), block_a, 1);
        let vote_b = build_vote_for_scenario(pk, sk.clone(), block_b, 1);

        let (result_a, result_b) = timeout(Duration::from_secs(10), async {
            let r1 = finality.submit_vote(vote_a);
            let r2 = finality.submit_vote(vote_b);
            tokio::join!(r1, r2)
        })
        .await
        .expect("Scenario B: concurrent submit_vote timed out after 10s — possible deadlock");

        match (result_a, result_b) {
            (Ok(_), Ok(_)) => {
                // Both accepted. This is possible with n=1 or with 2/3 quorum — not a deadlock.
                println!("Scenario B: both votes completed OK");
            }
            (Ok(_), Err(_)) => {
                println!("Scenario B: first accepted, second rejected");
            }
            (Err(_), Ok(_)) => {
                println!("Scenario B: first rejected, second accepted");
            }
            (Err(_), Err(_)) => {
                println!("Scenario B: both votes rejected");
            }
        }
    }

    /// Scenario C: Multiple independent engines with peer-only propagation
    /// Verifies: all honest engines remain responsive under conflicting delivery
    #[tokio::test]
    async fn test_deadlock_scenario_c_independent_engines() {
        use std::time::Duration;
        use tokio::time::timeout;

        let temp_dir = tempfile::tempdir().unwrap();
        let dag = Arc::new(new_dummy_with_storage_path(temp_dir.path()));

        // Create 3 validators with independent FinalityEngine instances
        let stake = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        let v0 = ValidatorNode::new(dag.clone(), stake);
        let v1 = ValidatorNode::new(dag.clone(), stake);
        let v2 = ValidatorNode::new(dag.clone(), stake);

        let block_a = "deadlock_c_block_a";
        let block_b = "deadlock_c_block_b";
        let block_c = "deadlock_c_block_c";

        // Each validator votes for a different block (conflicting proposals)
        let vote_0 = v0.create_vote(block_a, 1);
        let vote_1 = v1.create_vote(block_b, 1);
        let vote_2 = v2.create_vote(block_c, 1);

        // Submit all votes concurrently, each to its own engine
        let (r0, r1, r2) = timeout(Duration::from_secs(15), async {
            let f0 = v0.finality_engine.clone();
            let f1 = v1.finality_engine.clone();
            let f2 = v2.finality_engine.clone();
            let va = vote_0;
            let vb = vote_1;
            let vc = vote_2;
            tokio::join!(f0.submit_vote(va), f1.submit_vote(vb), f2.submit_vote(vc),)
        })
        .await
        .expect("Scenario C: concurrent submit_vote timed out after 15s — possible deadlock");

        match (&r0, &r1, &r2) {
            (Ok(_), Ok(_), Ok(_)) => {
                println!("Scenario C: all three votes accepted (no quorum, no finalization)");
            }
            (Ok(_), Ok(_), Err(_)) => {
                println!("Scenario C: two accepted, one rejected");
            }
            _ => {
                println!("Scenario C: various results: {:?}, {:?}, {:?}", r0, r1, r2);
            }
        }

        // Verify all engines are still responsive
        let still_responsive = timeout(Duration::from_secs(5), async {
            let f0 = v0.finality_engine.clone();
            let f1 = v1.finality_engine.clone();
            let f2 = v2.finality_engine.clone();
            tokio::join!(
                f0.get_finalized_blocks(),
                f1.get_finalized_blocks(),
                f2.get_finalized_blocks(),
            )
        })
        .await;

        match still_responsive {
            Ok(_) => {
                println!("Scenario C PASSED: all engines responsive after concurrent submissions");
            }
            Err(_) => {
                panic!("SCENARIO C FAILED: engines unresponsive after concurrent submissions — possible deadlock");
            }
        }
    }
}

fn build_vote_for_scenario(
    pk: QantoPQPublicKey,
    sk: QantoPQPrivateKey,
    block_id: &str,
    round: u64,
) -> crate::finality::FinalityVote {
    let vote_msg = build_vote_msg(block_id, &hex::encode(pk.as_bytes()), round, 0);
    let core_sig = crate::post_quantum_crypto::pq_sign(&sk, &vote_msg).unwrap();
    let sig = crate::types::QuantumResistantSignature {
        signature: core_sig.0,
        signer_public_key: pk.as_bytes().to_vec(),
    };
    crate::finality::FinalityVote {
        block_id: block_id.to_string(),
        validator: hex::encode(pk.as_bytes()),
        signature: sig,
        round,
        timestamp: 0,
    }
}

fn build_vote_msg(block_id: &str, validator: &str, round: u64, timestamp: u64) -> Vec<u8> {
    let mut msg = Vec::new();
    msg.extend_from_slice(block_id.as_bytes());
    msg.extend_from_slice(validator.as_bytes());
    msg.extend_from_slice(&round.to_be_bytes());
    msg.extend_from_slice(&timestamp.to_be_bytes());
    msg
}
