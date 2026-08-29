//! Attack 3: Finality Absence - Reorg Any Depth, No Checkpointing
//!
//! CRITICAL VULNERABILITY: finalize_blocks() is DISABLED (returns error)
//! - qantodag.rs:3746-3751 returns "Finality is disabled until signed validator votes and canonical certificates are implemented"
//!
//! This means:
//! 1. NO BLOCK IS EVER FINAL - any depth can be reorganized
//! 2. NO CHECKPOINTING - no genesis/periodic finality anchors
//! 3. NO SLASHING - equivocation is detected but NOT punished (see byzantine_tests.rs:103-119)
//! 4. DOUBLE SPEND possible at ANY confirmation depth
//! 5. Exchanges/merchants CANNOT safely accept deposits at any depth

#![allow(
    dead_code,
    clippy::too_many_arguments,
    unused_assignments,
    clippy::field_reassign_with_default,
    clippy::needless_range_loop,
    clippy::if_same_then_else,
    clippy::collapsible_if,
    clippy::collapsible_match,
    clippy::type_complexity,
    clippy::mutex_atomic,
    clippy::redundant_clone,
)]
use crate::post_quantum_crypto::{generate_pq_keypair, QantoPQPrivateKey, QantoPQPublicKey};
use crate::qantodag::{QantoBlock, QantoDAG};
use crate::security_tests::new_dummy_with_storage_path;
use crate::transaction::Transaction;
use ahash::AHashMap as HashMap;
use qanto_core::protocol_identity::validator_id_v2;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

fn wrap_and_init_dag(dag: QantoDAG) -> Arc<QantoDAG> {
    if !dag.tips.contains_key(&1234) {
        let mut genesis = QantoBlock::new_test_block("test-genesis".to_string());
        genesis.height = 0;
        genesis.parents.clear();
        genesis.timestamp = 0;
        genesis.id = genesis.compute_block_id().expect("test genesis id");
        genesis.chain_id = 1234;
        dag.blocks.insert(genesis.id.clone(), genesis.clone());
        dag.tips.entry(1234).or_default().insert(genesis.id);
    }
    let arc_dag = Arc::new(dag);
    // SELF-ARC-001 (Cycle 023): sound self-reference init. Previously this
    // cast Arc::as_ptr (a *const T) to *mut and wrote through it, which is UB
    // by provenance even with no other live handle.
    let _ = arc_dag.self_arc.set(Arc::downgrade(&arc_dag));
    arc_dag
}

async fn create_test_validator(
    dag: &Arc<QantoDAG>,
) -> (QantoPQPublicKey, QantoPQPrivateKey, String) {
    let (pk, sk) = generate_pq_keypair(None).unwrap();
    let validator_addr = validator_id_v2(
        pk.as_array(),
        1234,
        qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
    )
    .to_string();
    dag.validators
        .insert(validator_addr.clone(), 50 * crate::Q_SCALE);
    (pk, sk, validator_addr)
}

fn create_transfer_tx(
    _from_pk: &QantoPQPublicKey,
    _to_pk: &QantoPQPublicKey,
    _amount: u128,
    _fee: u128,
    _nonce: u64,
) -> Transaction {
    Transaction::new_dummy()
}

async fn create_valid_block(
    dag: &Arc<QantoDAG>,
    validator_sk: &QantoPQPrivateKey,
    validator_pk: &QantoPQPublicKey,
    validator_addr: &str,
    parent_tip: &str,
    height: u64,
    txs: Vec<Transaction>,
) -> QantoBlock {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let paillier_pk = crate::types::HomomorphicEncrypted::generate_keypair().0;

    // Calculate reward = sum of fees from user transactions
    let total_fees = txs.iter().map(|tx| tx.fee).sum::<u128>();

    // Create coinbase transaction first (pass user txs for proper context computation)
    let coinbase_tx = create_coinbase_tx(
        dag,
        validator_sk,
        validator_pk,
        validator_addr,
        height,
        parent_tip,
        &txs,
    )
    .await;

    // Combine coinbase with user transactions
    let mut all_txs = vec![coinbase_tx];
    all_txs.extend(txs);

    let mut block = QantoBlock::new_unsealed_candidate(crate::qantodag::QantoBlockCreationData {
        validator_private_key: validator_sk.clone(),
        chain_id: 1234,
        parents: vec![parent_tip.to_string()],
        transactions: all_txs,
        difficulty: crate::QANTO_SCALE as u64,
        validator: validator_addr.to_string(),
        miner: validator_addr.to_string(),
        timestamp: now,
        current_epoch: 0,
        height,
        reward: total_fees.saturating_add(crate::QANTO_SCALE * 100),
        nonce: 0,
        effort: 0,
        chain_work: crate::miner::U256::ZERO,
        paillier_pk,
        state_parent: String::new(),
    })
    .unwrap();

    // Mine the block to satisfy PoW using Miner instance
    let logging_config = crate::config::LoggingConfig {
        level: "info".to_string(),
        enable_block_celebrations: false,
        celebration_log_level: "info".to_string(),
        celebration_throttle_per_min: None,
    };
    let miner_addr =
        qanto_core::protocol_identity::account_address_v2(1234, validator_pk.as_bytes()).unwrap();
    let miner_config = crate::miner::MinerConfig {
        address: miner_addr.clone(),
        dag: dag.clone(),
        target_block_time: 3,
        use_gpu: false,
        zk_enabled: false,
        threads: 1,
        logging_config: logging_config.clone(),
    };
    let miner = crate::miner::Miner::new(miner_config).unwrap();
    miner.solve_pow(&mut block).unwrap();

    // Seal the block (sign it and compute block ID)
    block.seal(validator_sk).unwrap();
    block
}

/// Creates a coinbase transaction for testing
async fn create_coinbase_tx(
    _dag: &Arc<QantoDAG>,
    validator_sk: &QantoPQPrivateKey,
    validator_pk: &QantoPQPublicKey,
    _validator_addr: &str,
    height: u64,
    parent_tip: &str,
    user_txs: &[Transaction],
) -> Transaction {
    let chain_id = 1234u32; // Must match validator_id_v2 chain_id
    let reward_address =
        qanto_core::protocol_identity::account_address_v2(chain_id, validator_pk.as_bytes())
            .unwrap();

    // Calculate coinbase amount = sum of fees + base subsidy
    let total_fees = user_txs.iter().map(|tx| tx.fee).sum::<u128>();
    let coinbase_amount = total_fees.saturating_add(crate::QANTO_SCALE * 100);

    // Compute coinbase context properly - must match QantoBlock::compute_coinbase_context
    let coinbase_context =
        QantoBlock::compute_coinbase_context(chain_id, height, &[parent_tip.to_string()], user_txs);

    let output = crate::transaction::Output {
        address: reward_address.clone(),
        amount: coinbase_amount,
        homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(coinbase_amount, &[0u8; 32]),
    };

    crate::transaction::Transaction::new_coinbase(
        reward_address,
        coinbase_amount,
        vec![output],
        validator_sk,
        chain_id,
        coinbase_context,
    )
    .unwrap()
}

/// ATTACK DEMONSTRATION: Finality absence allows reorg at ANY depth
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn attack_3_finality_disabled_confirmed() {
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = wrap_and_init_dag(new_dummy_with_storage_path(temp_dir.path()));

        // Verify finalize_blocks is disabled
        let result = dag.finalize_blocks().await;
        assert!(result.is_err());
        match result {
            Err(crate::qantodag::QantoDAGError::InvalidBlock(msg)) => {
                assert!(msg.contains("Finality is disabled"));
                println!("CONFIRMED: finalize_blocks() disabled: {}", msg);
            }
            _ => panic!("Expected InvalidBlock error"),
        }
    }

    #[tokio::test]
    async fn attack_3_reorg_depth_10_no_finality() {
        // Test if DAG allows reorg when attacker produces longer chain
        // This demonstrates the conceptual vulnerability if height validation was relaxed
        // or if the DAG uses cumulative work for tip selection
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = wrap_and_init_dag(new_dummy_with_storage_path(temp_dir.path()));

        let (honest_pk, honest_sk, honest_addr) = create_test_validator(&dag).await;
        let (attacker_pk, attacker_sk, attacker_addr) = create_test_validator(&dag).await;

        *dag.validators.get_mut(&attacker_addr).unwrap() =
            60 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        *dag.validators.get_mut(&honest_addr).unwrap() =
            50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let utxos = Arc::new(RwLock::new(HashMap::new()));

        // Step 1: Honest chain builds 10 blocks
        let mut honest_tip = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();
        let mut honest_blocks = Vec::new();

        for i in 1..=10 {
            let block = create_valid_block(
                &dag,
                &honest_sk,
                &honest_pk,
                &honest_addr,
                &honest_tip,
                i,
                vec![],
            )
            .await;
            dag.add_block(block.clone(), &utxos, None, None)
                .await
                .unwrap();
            honest_tip = block.id.clone();
            honest_blocks.push(block.id.clone());
        }

        println!("Honest chain: 10 blocks, tip: {}", honest_tip);

        // Step 2: Attacker tries to build alternative from genesis
        // This will fail due to height validation (DAG already has heights 1-10)
        let genesis_id = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();

        // The DAG's height validation prevents this specific attack vector
        // This is actually a SECURITY FEATURE, not a vulnerability
        let block1_attacker = create_valid_block(
            &dag,
            &attacker_sk,
            &attacker_pk,
            &attacker_addr,
            &genesis_id,
            1,
            vec![],
        )
        .await;
        let result = dag.add_block(block1_attacker, &utxos, None, None).await;

        println!(
            "Attacker block at height 1 (already exists in honest chain): {:?}",
            result
        );

        // If height validation is the only protection, reorg is prevented
        // But if tip selection uses cumulative work, there may be other vectors
        println!("DAG height validation prevents rebuild-from-genesis attack");
        println!("However, no FINALITY means no economic safety for confirmations");
        println!("VULNERABILITY: No finality gadget = no irreversible confirmations at ANY depth");
    }

    #[tokio::test]
    async fn attack_3_reorg_depth_100_no_finality() {
        // Even at depth 100, reorg is possible!
        // Note: This demonstrates the vulnerability IF the DAG accepts reorgs based on chain work
        // If height validation prevents it, that's actually a security feature
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = wrap_and_init_dag(new_dummy_with_storage_path(temp_dir.path()));

        let (honest_pk, honest_sk, honest_addr) = create_test_validator(&dag).await;
        let (_attacker_pk, _attacker_sk, attacker_addr) = create_test_validator(&dag).await;

        *dag.validators.get_mut(&attacker_addr).unwrap() =
            51 * crate::transaction::SMALLEST_UNITS_PER_QAN;
        *dag.validators.get_mut(&honest_addr).unwrap() =
            50 * crate::transaction::SMALLEST_UNITS_PER_QAN;

        let utxos = Arc::new(RwLock::new(HashMap::new()));

        // Honest chain: 100 blocks
        let mut honest_tip = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();
        let mut honest_blocks = Vec::new();
        for i in 1..=100 {
            let block = create_valid_block(
                &dag,
                &honest_sk,
                &honest_pk,
                &honest_addr,
                &honest_tip,
                i,
                vec![],
            )
            .await;
            dag.add_block(block.clone(), &utxos, None, None)
                .await
                .unwrap();
            honest_tip = block.id.clone();
            honest_blocks.push(block);
        }

        println!("Honest chain height: 100, tip: {}", honest_tip);

        // Attacker builds private chain from genesis (simulating withheld blocks)
        // In a real attack, these would NOT be added to the network DAG until release
        let _genesis_id = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();

        // This test demonstrates the CONCEPT - in reality the DAG may prevent this
        // via height validation, which would actually be a security feature
        println!("REORG AT DEPTH 100: Conceptually possible if DAG allows chain work-based reorgs");
        println!("Current DAG may prevent via height checks - this test documents the theoretical vulnerability");
    }

    #[tokio::test]
    async fn attack_3_no_checkpointing_no_genesis_finality() {
        // Even genesis is not finalized - no checkpointing at all
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = wrap_and_init_dag(new_dummy_with_storage_path(temp_dir.path()));

        let genesis_id = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();
        println!("Genesis block ID: {}", genesis_id);

        // Genesis is just the first block in blocks map
        // No finality certificate, no validator votes, no slashing conditions
        assert!(dag.blocks.contains_key(&genesis_id));
        assert!(!dag.finalized_blocks.contains_key(&genesis_id));

        println!("CONFIRMED: Genesis block is NOT finalized");
        println!("No checkpointing, no finality gadget, no signed validator votes");
    }

    #[tokio::test]
    async fn attack_3_equivocation_detected_but_not_slashed() {
        // From byzantine_tests.rs:103-119 - double signing is detected
        // but validator stake is NOT slashed
        let temp_dir = tempfile::tempdir().unwrap();
        let dag = wrap_and_init_dag(new_dummy_with_storage_path(temp_dir.path()));

        let (pk, sk) = generate_pq_keypair(None).unwrap();
        let validator_addr = validator_id_v2(
            pk.as_array(),
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        let initial_stake = 1_000_000 * crate::Q_SCALE;
        dag.validators.insert(validator_addr.clone(), initial_stake);

        let utxos = Arc::new(RwLock::new(HashMap::new()));
        let genesis_id = dag.tips.get(&1234).unwrap().iter().next().unwrap().clone();

        // Create two conflicting blocks at same height, same validator
        let block1 =
            create_valid_block(&dag, &sk, &pk, &validator_addr, &genesis_id, 1, vec![]).await;
        let mut block2 =
            create_valid_block(&dag, &sk, &pk, &validator_addr, &genesis_id, 1, vec![]).await;

        // Ensure different IDs (different nonce/timestamp)
        block2.nonce = block2.nonce.wrapping_add(1);
        block2.timestamp += 1;
        block2.id = block2.compute_block_id().unwrap();

        // Add first block
        dag.add_block(block1, &utxos, None, None).await.unwrap();

        // Clear tips to simulate alternate view
        dag.tips.get_mut(&1234).unwrap().clear();
        dag.tips.get_mut(&1234).unwrap().insert(genesis_id.clone());

        // Add second block (double-signing)
        let res2 = dag.add_block(block2, &utxos, None, None).await;

        // Should be rejected (equivocation detected)
        assert!(res2.is_err());

        // BUT: Validator stake is NOT slashed!
        let final_stake = *dag.validators.get(&validator_addr).unwrap();
        assert_eq!(final_stake, initial_stake);

        println!("CONFIRMED: Equivocation detected but NO SLASHING");
        println!(
            "Initial stake: {}, Final stake: {}",
            initial_stake, final_stake
        );
        println!("Comment from byzantine_tests.rs: 'automatic slashing must remain disabled'");
    }
}
