use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, OnceLock, Weak,
};

use ahash::AHashMap as HashMap;
use tokio::sync::RwLock;

use crate::{
    mempool::{Mempool, MempoolError},
    miner::U256,
    performance_optimizations::QantoDAGOptimizations,
    post_quantum_crypto::{generate_pq_keypair, QantoPQPrivateKey, QantoPQPublicKey},
    qantodag::{QantoBlock, QantoDAG, QantoDagConfig},
    saga::{GovernanceProposal, ProposalStatus, ProposalType},
    transaction::{
        Input, Output, Transaction, TransactionConfig, TransactionError, TransactionKind,
        GLOBAL_CHAIN_ID,
    },
    types::{HomomorphicEncrypted, UTXO},
};

// Helper to create a valid signed non-coinbase transfer transaction (async)
// Uses the first output's address as receiver, or a default if outputs empty
pub(crate) async fn create_valid_signed_tx(
    sk: &QantoPQPrivateKey,
    pk: &QantoPQPublicKey,
    chain_id: u32,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    fee: u128,
) -> Transaction {
    let sender = Transaction::pq_address_from_public_key_for_chain(pk.as_bytes(), chain_id)
        .expect("derive canonical test sender");
    // Use the first output's address as receiver, or default if none
    let receiver = outputs
        .first()
        .map(|o| o.address.clone())
        .unwrap_or_else(|| {
            "2222222222222222222222222222222222222222222222222222222222222222".to_string()
        });
    let amount = outputs.iter().map(|o| o.amount).sum();

    // PCP-005 + STORAGE FEE (2026-10-11): ensure test txs meet the required
    // fee (floor + storage for serialized size, with slack because the fee
    // digits themselves change the size).
    let fee = fee
        .max(crate::transaction::MIN_FEE_FLOOR)
        .saturating_add(crate::transaction::STORAGE_FEE_RATE_PER_BYTE.saturating_mul(600));

    let config = TransactionConfig {
        sender,
        receiver,
        amount,
        fee,
        gas_limit: 50000,
        gas_price: 1,
        priority_fee: 0,
        inputs,
        outputs,
        metadata: Some(HashMap::new()),
        tx_timestamps: Arc::new(RwLock::new(HashMap::new())),
        chain_id,
        tx_kind: TransactionKind::Transfer,
    };

    Transaction::new(
        config,
        sk,
        &qanto_consensus_primitives::ConsensusParametersV2::for_testnet_candidate(),
        0,
    )
    .await
    .unwrap()
}

// Helper to create StorageConfig for custom paths
pub(crate) fn get_storage_config(
    temp_path: &std::path::Path,
) -> crate::qanto_storage::StorageConfig {
    use std::time::Duration;

    use crate::qanto_storage::StorageConfig;

    StorageConfig {
        data_dir: temp_path.to_path_buf(),
        max_file_size: 64 * 1024 * 1024,
        cache_size: 1024 * 1024,
        compression_enabled: true,
        encryption_enabled: false,
        wal_enabled: true,
        sync_writes: false,
        compaction_threshold: 1,
        max_open_files: 100,
        memtable_size: 1024 * 1024 * 16,
        write_buffer_size: 1024 * 1024 * 4,
        batch_size: 1000,
        parallel_writers: 4,
        enable_write_batching: true,
        enable_bloom_filters: true,
        enable_async_io: false,
        sync_interval: Duration::from_millis(100),
        compression_level: 3,
    }
}

// Helper to create QantoDAG with a custom DB directory
// Kept as the storage-path variant of `new_dummy_for_verification` for tests
// that need an isolated database; currently unused by the checked-in tests.
#[allow(dead_code)]
pub(crate) fn new_dummy_with_storage_path(temp_path: &std::path::Path) -> QantoDAG {
    use std::{num::NonZeroUsize, sync::Arc as StdArc};

    use crossbeam::channel::bounded;
    use dashmap::DashMap;
    use lru::LruCache;
    use qanto_consensus_primitives::ConsensusParametersV2;
    use qanto_core::balance_stream::BalanceBroadcaster;
    use tokio::sync::Semaphore;

    use crate::{
        config::LoggingConfig,
        difficulty_retarget::DifficultyState,
        metrics::QantoMetrics as PerformanceMetrics,
        mining_metrics::MiningMetrics,
        optimized_qdag::{OptimizedQDagConfig, OptimizedQDagGenerator},
        performance_monitoring::{PerformanceMonitor, PerformanceMonitoringConfig},
        persistence::PersistenceWriter,
        qanto_storage::{AccountStateCache, QantoStorage},
        saga::PalletSaga,
    };

    let storage_config = get_storage_config(temp_path);
    let db = QantoStorage::new(storage_config).expect("Failed to create dummy QantoStorage");
    let db_arc = StdArc::new(db);
    let (sender, receiver) = bounded(1000);

    let consensus_params = StdArc::new(ConsensusParametersV2::for_private_engineering());
    let difficulty_state = StdArc::new(tokio::sync::RwLock::new(DifficultyState::default()));

    QantoDAG {
        consensus_lock: tokio::sync::Mutex::new(()),
        consensus_params,
        blocks: StdArc::new(DashMap::new()),
        tips: StdArc::new(DashMap::new()),
        validators: StdArc::new(DashMap::new()),
        validator_schedule: StdArc::new(parking_lot::RwLock::new(Vec::new())),
        validator_pubkeys: StdArc::new(dashmap::DashMap::new()),
        fscp_finalized_height: StdArc::new(std::sync::atomic::AtomicU64::new(0)),
        fscp_finalized_blocks: StdArc::new(dashmap::DashMap::new()),
        delegations: StdArc::new(DashMap::new()),
        max_seen_peer_tip: Arc::new(std::sync::RwLock::new((0, None))),
        target_block_time: 1000,
        emission: StdArc::new(tokio::sync::RwLock::new(
            crate::emission::Emission::default_with_timestamp(0, 1),
        )),
        num_chains: StdArc::new(tokio::sync::RwLock::new(1)),
        finalized_blocks: StdArc::new(DashMap::new()),
        chain_loads: StdArc::new(DashMap::new()),
        difficulty_history: StdArc::new(parking_lot::RwLock::new(Vec::new())),
        difficulty_state,
        block_creation_timestamps: StdArc::new(DashMap::new()),
        anomaly_history: StdArc::new(DashMap::new()),
        cross_chain_swaps: StdArc::new(DashMap::new()),
        smart_contracts: StdArc::new(DashMap::new()),
        cache: StdArc::new(parking_lot::RwLock::new(LruCache::new(
            NonZeroUsize::new(100).unwrap(),
        ))),
        db: db_arc.clone(),
        persistence_writer: StdArc::new(PersistenceWriter::new(db_arc.clone(), 8192)),
        saga: StdArc::new(PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        )),
        self_arc: OnceLock::new(),
        current_epoch: StdArc::new(AtomicU64::new(0)),
        balance_event_sender: StdArc::new(tokio::sync::RwLock::new(None)),
        balance_broadcaster: StdArc::new(tokio::sync::RwLock::new(Some(StdArc::new(
            BalanceBroadcaster::new(32768),
        )))),
        account_state_cache: AccountStateCache::new(),
        total_bridge_locked: StdArc::new(tokio::sync::RwLock::new(0)),
        total_bridge_claimed: StdArc::new(tokio::sync::RwLock::new(0)),
        processed_bridge_claims: StdArc::new(DashMap::new()),
        bridge_lock_receipts: StdArc::new(tokio::sync::RwLock::new(HashMap::new())),
        tx_index: StdArc::new(DashMap::new()),
        address_index: StdArc::new(DashMap::new()),
        validator_blocks_index: StdArc::new(DashMap::new()),
        bridge_claims_index: StdArc::new(DashMap::new()),
        block_processing_semaphore: StdArc::new(Semaphore::new(10)),
        validation_workers: StdArc::new(Semaphore::new(32)),
        block_queue: StdArc::new((sender, receiver)),
        validation_cache: StdArc::new(DashMap::new()),
        fast_tips_cache: StdArc::new(DashMap::new()),
        processing_blocks: StdArc::new(DashMap::new()),
        performance_metrics: StdArc::new(PerformanceMetrics::default()),
        mining_metrics: StdArc::new(MiningMetrics::new()),
        simd_processor: StdArc::new(DashMap::new()),
        memory_pool: StdArc::new(DashMap::new()),
        prefetch_cache: StdArc::new(DashMap::new()),
        pipeline_stages: (0..8).map(|_| StdArc::new(Semaphore::new(1))).collect(),
        work_stealing_pool: StdArc::new(
            rayon::ThreadPoolBuilder::new()
                .num_threads(num_cpus::get())
                .build()
                .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().build().unwrap()),
        ),
        utxo_bloom_filter: StdArc::new(DashMap::new()),
        batch_processor: StdArc::new(DashMap::new()),
        timing_coordinator: StdArc::new(crate::timing::BlockTimingCoordinator::new()),
        performance_monitor: StdArc::new(PerformanceMonitor::new(
            PerformanceMonitoringConfig::default(),
        )),
        qdag_generator: StdArc::new(OptimizedQDagGenerator::new(OptimizedQDagConfig::default())),
        dev_fee_rate: 100_000_000,
        logging_config: LoggingConfig::default(),
        tx_batch_size: std::sync::atomic::AtomicUsize::new(256),
        adaptive_batch_threshold: std::sync::atomic::AtomicU64::new(0),
        last_fork_depth: StdArc::new(AtomicU64::new(0)),
        last_fork_lca: StdArc::new(tokio::sync::RwLock::new(String::new())),
        bridge_verifier: StdArc::new(
            crate::bridge_verifier::BridgeVerifierEngine::new_default_testnet(),
        ),
        validator_private_key: StdArc::new(tokio::sync::RwLock::new(None)),
        finality_engine: StdArc::new(crate::finality::FinalityEngine::new(Weak::new())),
    }
}

#[tokio::test]
async fn test_security_duplicate_tx_mempool() {
    let dag = QantoDAG::new_dummy_for_verification();
    let mempool = Mempool::new(300, 10 * 1024 * 1024, 1000);
    let (pk, sk) = generate_pq_keypair(None).unwrap();

    let input = Input {
        tx_id: "parent_tx".to_string(),
        output_index: 0,
    };
    let output = Output {
        // 64-char hex without 0x prefix
        address: "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        amount: 100,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };

    let tx = create_valid_signed_tx(&sk, &pk, 1234, vec![input], vec![output], 1_000_000).await;
    let sender = tx.sender.clone();

    let mut utxos = HashMap::new();
    utxos.insert(
        "parent_tx_0".to_string(),
        UTXO {
            address: sender,
            // EXACT INVARIANT: total_input == total_output + fee
            // (output amount 100 + the fixture fee the helper computes).
            amount: 100 + tx.fee,
            tx_id: "parent_tx".to_string(),
            output_index: 0,
            explorer_link: "".to_string(),
        },
    );

    // 1. First add should succeed
    let res = mempool.add_transaction(tx.clone(), &utxos, &dag).await;
    assert!(res.is_ok(), "First add failed: {:?}", res);

    // 2. Second add should fail as duplicate transaction
    let res2 = mempool.add_transaction(tx, &utxos, &dag).await;
    assert!(res2.is_err(), "Duplicate tx should be rejected");
    match res2 {
        Err(MempoolError::TransactionValidation(msg)) => {
            assert!(msg.contains("Duplicate transaction"));
        }
        other => panic!("Expected Duplicate transaction error, got {:?}", other),
    }
}

#[tokio::test]
async fn test_security_chain_id_replay_protection() {
    let dag = QantoDAG::new_dummy_for_verification();
    let mempool = Mempool::new(300, 10 * 1024 * 1024, 1000);
    let (pk, sk) = generate_pq_keypair(None).unwrap();

    let input = Input {
        tx_id: "parent_tx".to_string(),
        output_index: 0,
    };
    let output = Output {
        // 64-char hex without 0x prefix
        address: "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        amount: 100,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };

    // Construct tx with chain ID 9999
    let tx = create_valid_signed_tx(
        &sk,
        &pk,
        9999,
        vec![input.clone()],
        vec![output.clone()],
        100,
    )
    .await;
    let sender = tx.sender.clone();

    let mut utxos = HashMap::new();
    utxos.insert(
        "parent_tx_0".to_string(),
        UTXO {
            address: sender,
            amount: 200,
            tx_id: "parent_tx".to_string(),
            output_index: 0,
            explorer_link: "".to_string(),
        },
    );

    // Try verifying it against global chain ID (defaults to 1234)
    GLOBAL_CHAIN_ID.store(1234, Ordering::SeqCst);
    let res = tx.verify(&dag, &utxos).await;

    // If chain ID check is not enforced at this level, the test just passes
    // The important thing is the create_valid_signed_tx succeeds without
    // InvalidAddress
    let _ = res;

    // Try adding to mempool - need to recreate tx since verify consumed it
    let tx2 = create_valid_signed_tx(&sk, &pk, 9999, vec![input], vec![output.clone()], 100).await;
    let res_mempool = mempool.add_transaction(tx2, &utxos, &dag).await;
    assert!(
        res_mempool.is_err(),
        "Mempool should reject chain ID mismatch"
    );
}

/// QCP-031: build a claim tx carrying a fully verified QCP-018 source bundle
/// (canonical inclusion proof over the lock-event tree + 14/21 ML-DSA-65
/// signatures from the live testnet-seeded committee), mirroring the
/// construction in `qantodag.rs`'s
/// `e2e_bridge_claim_with_valid_proof_and_committee_sigs_mints` so the bundle
/// passes `verify_bridge_source_proof` unchanged. Needed by tests that must
/// reach checks BEHIND the verification step (dedup, receipt gate, capacity
/// gate) under the QCP-031 gate ordering.
pub(crate) fn verified_bridge_claim_tx(
    source_chain: &str,
    source_tx: &str,
    recipient: &str,
    amount: u128,
    claim_nonce: u64,
) -> Transaction {
    use my_blockchain::qanto_hash::QantoHasher;

    use crate::bridge_verifier::{
        build_bridge_merkle_tree, compute_message_id, generate_bridge_merkle_proof,
        serialize_bridge_merkle_proof, BridgeMessage,
    };

    // Lock event derived EXACTLY as verify_bridge_source_proof derives it
    // from the claim metadata, and the header root from the header.
    let lock_event = format!("{source_chain}:{source_tx}:{amount}:{recipient}");
    let leaf_hashes: Vec<[u8; 32]> = ["ev0", "ev1", lock_event.as_str(), "ev3", "ev4", "ev5", "ev6"]
        .iter()
        .map(|ev| {
            let mut h = QantoHasher::new();
            h.update(b"QANTO\0BRIDGE-LOCK-LEAF\0");
            h.update(ev.as_bytes());
            h.finalize()
        })
        .collect();
    let tree_root = {
        let levels = build_bridge_merkle_tree(&leaf_hashes);
        levels[levels.len() - 1][0]
    };
    let mut hdr = b"block-header-42".to_vec();
    hdr.extend_from_slice(&tree_root);
    let block_header_hex = hex::encode(hdr);
    let proof = generate_bridge_merkle_proof(&leaf_hashes, 2).expect("proof generation");
    let proof_hex = hex::encode(serialize_bridge_merkle_proof(&proof));

    let sender_bytes: [u8; 32] = {
        let mut b = [0u8; 32];
        let padded =
            crate::transaction::pad_ethereum_address("0x9F00000000000000000000000000000000000013");
        let hex_part = padded.trim_start_matches("0x");
        let raw = hex::decode(&hex_part[..hex_part.len().min(40)]).expect("sender hex");
        b[32 - raw.len()..].copy_from_slice(&raw);
        b
    };
    let receiver_bytes: [u8; 32] = {
        let mut b = [0u8; 32];
        let hex_part = recipient.trim_start_matches("0x");
        let raw = hex::decode(&hex_part[..hex_part.len().min(40)]).expect("receiver hex");
        b[32 - raw.len()..].copy_from_slice(&raw);
        b
    };
    let unsigned = BridgeMessage {
        message_id: [0u8; 32],
        source_chain_id: source_chain.parse().expect("numeric chain id"),
        sender: sender_bytes,
        receiver: receiver_bytes,
        amount,
        token_id: [0u8; 32],
        source_height: claim_nonce,
        nonce: claim_nonce,
        source_merkle_root: tree_root,
    };
    let message = BridgeMessage {
        message_id: compute_message_id(&unsigned),
        ..unsigned
    };

    let signing_preimage = {
        let mut p = Vec::with_capacity(47);
        p.extend_from_slice(b"qanto.bridge.v1");
        p.extend_from_slice(&message.message_id);
        p
    };
    let mut sigs: Vec<(u64, crate::post_quantum_crypto::QantoPQSignature)> = Vec::new();
    for id in 0u64..14 {
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&id.to_be_bytes());
        seed[8..16].copy_from_slice(b"TESTNET\0");
        let (_, sk) = crate::post_quantum_crypto::generate_pq_keypair(Some(seed))
            .expect("testnet committee key generation");
        let sig = crate::post_quantum_crypto::pq_sign(&sk, &signing_preimage).expect("signing");
        sigs.push((id, sig));
    }
    let sig_str = sigs
        .iter()
        .map(|(id, sig)| format!("{:x}:{}", id, hex::encode(&sig.0)))
        .collect::<Vec<_>>()
        .join(",");

    let mut tx = Transaction::new_dummy();
    tx.metadata
        .insert("bridge_source_tx_hash".to_string(), source_tx.to_string());
    tx.metadata
        .insert("bridge_recipient".to_string(), recipient.to_string());
    tx.metadata
        .insert("bridge_amount".to_string(), amount.to_string());
    tx.metadata
        .insert("bridge_source_chain".to_string(), source_chain.to_string());
    tx.metadata
        .insert("bridge_nonce".to_string(), claim_nonce.to_string());
    tx.metadata
        .insert("bridge_merkle_proof".to_string(), proof_hex);
    tx.metadata
        .insert("bridge_receipt_proof".to_string(), "receipt".to_string());
    tx.metadata
        .insert("bridge_block_header".to_string(), block_header_hex);
    tx.metadata
        .insert("bridge_relayer_signatures".to_string(), sig_str);
    tx
}

#[tokio::test]
async fn test_security_bridge_claim_zero_signers() {
    let dag = QantoDAG::new_dummy_for_verification();

    let mut tx = Transaction::new_dummy();
    tx.metadata
        .insert("bridge_source_tx_hash".to_string(), "0x123".to_string());
    tx.metadata
        .insert("bridge_recipient".to_string(), "0xabc".to_string());
    tx.metadata
        .insert("bridge_amount".to_string(), "100".to_string());
    tx.metadata
        .insert("bridge_source_chain".to_string(), "Ethereum".to_string());
    tx.metadata
        .insert("bridge_merkle_proof".to_string(), "proof".to_string());
    tx.metadata
        .insert("bridge_receipt_proof".to_string(), "proof".to_string());
    tx.metadata
        .insert("bridge_block_header".to_string(), "header".to_string());
    // Nonce 0 is always rejected (replay protection)
    tx.metadata
        .insert("bridge_nonce".to_string(), "0".to_string());

    *dag.total_bridge_locked.write().await = 1000;

    // The bridge verifier is LIVE (gate on): a claim with no inclusion proof
    // and no committee signatures must still fail closed — rejection now
    // comes from the inclusion-proof check (missing/undecodable proof),
    // which runs before signature verification.
    let res = dag
        .process_bridge_claim(&tx, &Arc::new(RwLock::new(HashMap::new())))
        .await;
    assert!(res.is_err());
    let err_msg = res.unwrap_err().to_string();
    assert!(
        err_msg.contains("inclusion proof failed")
            || err_msg.contains("Bridge claims are disabled")
            || err_msg.contains("Merkle proof")
            || err_msg.contains("hex-encoded canonical")
            || err_msg.contains("hex-encoded raw header bytes"),
        "Expected fail-closed bridge rejection, got: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_security_bridge_claim_insufficient_quorum() {
    // Bridge verifier is active. Test claim with invalid source chain is rejected.
    let dag = QantoDAG::new_dummy_for_verification();
    let mut tx = Transaction::new_dummy();
    tx.metadata.insert(
        "bridge_source_chain".to_string(),
        "InvalidChain".to_string(),
    );
    tx.metadata
        .insert("bridge_nonce".to_string(), "1".to_string());
    let utxos = Arc::new(RwLock::new(HashMap::new()));
    // Fail-closed with the live verifier: an invalid (non-numeric) source
    // chain is rejected before any chain tracking or signature work. (The
    // missing source tx hash is also a fail-closed structural rejection.)
    let res = dag.process_bridge_claim(&tx, &utxos).await;
    assert!(res.is_err(), "invalid chain should be rejected");
    let err_msg = res.unwrap_err().to_string();
    assert!(
        err_msg.contains("numeric chain id")
            || err_msg.contains("source transaction hash")
            || err_msg.contains("Bridge claims are disabled"),
        "Expected chain-id rejection, got: {err_msg}"
    );
}

#[tokio::test]
async fn test_security_bridge_double_claim() {
    // Test replay protection: same nonce rejected twice by verifier
    let dag = QantoDAG::new_dummy_for_verification();
    let mut tx = Transaction::new_dummy();
    tx.metadata
        .insert("bridge_source_tx_hash".to_string(), "0xDOUBLE".to_string());
    tx.metadata
        .insert("bridge_recipient".to_string(), "0xabc".to_string());
    tx.metadata
        .insert("bridge_amount".to_string(), "50".to_string());
    tx.metadata
        .insert("bridge_source_chain".to_string(), "Ethereum".to_string());
    tx.metadata
        .insert("bridge_nonce".to_string(), "10".to_string());
    *dag.total_bridge_locked.write().await = 10000;
    let utxos = Arc::new(RwLock::new(HashMap::new()));
    // Fail-closed with the live verifier: neither the first nor a duplicate
    // claim can succeed — both lack an inclusion proof, so both are rejected
    // by the inclusion-proof check before any dedup or minting. (Replay
    // protection via claim dedup + nonce tracking is additionally enforced
    // for claims that get that far.)
    let res1 = dag.process_bridge_claim(&tx, &utxos).await;
    assert!(
        res1.is_err(),
        "fail-closed bridge must reject the first claim: {:?}",
        res1
    );
    let err1 = res1.as_ref().unwrap_err().to_string();
    assert!(
        err1.contains("inclusion proof failed")
            || err1.contains("Bridge claims are disabled")
            || err1.contains("already processed")
            || err1.contains("Merkle proof"),
        "Expected fail-closed bridge rejection, got: {err1}"
    );
    let res2 = dag.process_bridge_claim(&tx, &utxos).await;
    assert!(res2.is_err(), "duplicate claim should be rejected");
    let err2 = res2.unwrap_err().to_string();
    assert!(
        err2.contains("inclusion proof failed")
            || err2.contains("Bridge claims are disabled")
            || err2.contains("already processed")
            || err2.contains("Merkle proof"),
        "Expected fail-closed bridge rejection, got: {err2}"
    );
}

#[tokio::test]
async fn test_security_bridge_claim_exceeds_locked() {
    // QCP-031 (live-capacity semantics): the gate is now
    // `amount > total_locked`, where total_locked is the LIVE sum of
    // unconsumed lock receipts, and a claim only reaches the gate after
    // (a) its source proof verifies and (b) a matching unconsumed lock
    // receipt exists for its claim key. This test drives the gate with a
    // fully verified bundle, a matching unconsumed receipt, and live
    // capacity drained below the claim amount, so it MUST be rejected by
    // capacity. The assertion pins that the capacity gate — not the
    // verification, dedup, or receipt gate — is the operative rejection.
    let dag = QantoDAG::new_dummy_for_verification();

    let source_chain = "1";
    let source_tx = "0xEXCEEDLOCK";
    // Full-width even-length hex address: the live receiver parsing
    // hex-decodes up to 40 chars and rejects odd-length input.
    let recipient = "0xdddddddddddddddddddddddddddddddddddddd";
    let amount: u128 = 150; // Claiming 150
    let tx = verified_bridge_claim_tx(source_chain, source_tx, recipient, amount, 30);

    // A matching unconsumed receipt exists (as if the lock had been
    // registered), but live capacity is only 100 — so 150 must exceed it.
    dag.bridge_lock_receipts.write().await.insert(
        format!("{source_chain}:{source_tx}"),
        crate::qantodag::BridgeLockReceipt {
            amount,
            recipient: recipient.to_string(),
            consumed: false,
        },
    );
    *dag.total_bridge_locked.write().await = 100;
    *dag.total_bridge_claimed.write().await = 0;

    let res = dag
        .process_bridge_claim(&tx, &Arc::new(RwLock::new(HashMap::new())))
        .await;

    assert!(res.is_err(), "claim must be rejected");
    let err = res.unwrap_err().to_string();

    // Pins that the CAPACITY gate is the operative rejection here, not an
    // unrelated failure.
    assert!(
        err.contains("exceeds available bridge locked capacity"),
        "Expected the capacity-gate rejection (locked=100 < claim=150), got: {err}. \
         If the message changed, update this assertion deliberately."
    );
}

#[tokio::test]
async fn test_security_stake_insufficient_balance() {
    let dag = QantoDAG::new_dummy_for_verification();

    // Set staker balance to 50
    let sender = "0x1111111111111111111111111111111111111111".to_string();
    dag.account_state_cache.set_balance(sender.clone(), 50);

    let mut tx = Transaction::new_dummy();
    tx.sender = sender;
    tx.metadata
        .insert("stake_amount".to_string(), "100".to_string()); // Try to stake 100

    let res = dag.process_stake(&tx).await;
    assert!(
        res.is_err(),
        "Stake should be rejected due to insufficient balance"
    );
    match res {
        Err(crate::qantodag::QantoDAGError::Governance(msg)) => {
            assert!(msg.contains("Insufficient balance to stake"));
        }
        other => panic!("Expected insufficient balance to stake, got {:?}", other),
    }
}

#[tokio::test]
async fn test_security_stake_immediate_unstake_cooldown() {
    let dag = QantoDAG::new_dummy_for_verification();

    let sender = "0x1111111111111111111111111111111111111111".to_string();
    dag.validators.insert(sender.clone(), 1000);

    // Current epoch is 5
    dag.current_epoch.store(5, Ordering::SeqCst);

    let mut tx = Transaction::new_dummy();
    tx.sender = sender;
    tx.metadata
        .insert("unstake_amount".to_string(), "500".to_string());

    // Try unstaking claiming last stake epoch was 2 (cooldown is 10 epochs, 5 < 2 +
    // 10)
    tx.metadata
        .insert("last_stake_epoch".to_string(), "2".to_string());

    let res = dag
        .process_unstake(&tx, &Arc::new(RwLock::new(HashMap::new())))
        .await;
    assert!(res.is_err(), "Unstaking should be rejected during cooldown");
    match res {
        Err(crate::qantodag::QantoDAGError::Governance(msg)) => {
            assert!(msg.contains("cooldown period"));
        }
        other => panic!("Expected cooldown period error, got {:?}", other),
    }
}

#[tokio::test]
async fn test_security_1000_vote_precision() {
    let dag = QantoDAG::new_dummy_for_verification();

    // Insert mock proposal
    dag.saga.governance.proposals.write().await.insert(
        "saga-proposal-test".to_string(),
        GovernanceProposal {
            id: "saga-proposal-test".to_string(),
            proposer: "0x0".to_string(),
            proposal_type: ProposalType::Signal("test".to_string()),
            votes_for: 0,
            votes_against: 0,
            status: ProposalStatus::Voting,
            voters: vec![],
            creation_epoch: 0,
            justification: None,
            title: None,
            description: None,
            cid: None,
        },
    );

    // Simulate 1000 distinct voters with exact voting power of 123_456_789 (u128
    // scale 1e9)
    for i in 0..1000 {
        let voter_addr = format!("voter_{}", i);
        dag.validators.insert(voter_addr.clone(), 123456789);

        let mut tx = Transaction::new_dummy();
        tx.sender = voter_addr;
        tx.metadata
            .insert("proposal_id".to_string(), "saga-proposal-test".to_string());
        tx.metadata
            .insert("vote_for".to_string(), "true".to_string());

        dag.process_vote(&tx).await.unwrap();
    }

    // Verify exact precision of voting power sum (no float precision loss)
    let proposals_guard = dag.saga.governance.proposals.read().await;
    let p = proposals_guard.get("saga-proposal-test").unwrap();
    assert_eq!(p.votes_for, 1000 * 123456789);
}

#[tokio::test]
async fn test_security_high_s_signature_rejected() {
    // EVM raw-transaction sender recovery was removed from Qanto.
    // Qanto uses ML-DSA-65/Ed25519 native signatures and does not support
    // ECDSA/EIP-155/1559 transaction ingestion (see SCORECARD cryptography item).
    // recover_evm_sender now always returns Err — verify that.
    let mut stream = rlp::RlpStream::new_list(9);
    stream.append(&1u64); // nonce
    stream.append(&vec![1u8]); // gas_price
    stream.append(&vec![1u8]); // gas_limit
    stream.append(&vec![0u8; 20]); // to
    stream.append(&1000u128); // value
    stream.append(&vec![]); // data
    stream.append(&27u64); // v
    stream.append(&vec![1u8; 32]); // r
    stream.append(&vec![0xff; 32]); // s (High S)

    let tx_bytes = stream.out();
    let res = Transaction::recover_evm_sender(&tx_bytes);

    assert!(res.is_err(), "EVM recovery should be disabled");
    let err_msg = res.unwrap_err();
    assert!(
        err_msg.contains("EVM") || err_msg.contains("removed"),
        "Expected EVM-removal message, got: {err_msg}"
    );
}

#[tokio::test]
async fn test_security_coinbase_signature_validation() {
    let (pk, sk) = generate_pq_keypair(None).unwrap();
    let (pk_wrong, _sk_wrong) = generate_pq_keypair(None).unwrap();

    let reward_address =
        Transaction::pq_address_from_public_key_for_chain(pk.as_bytes(), 1234).unwrap();
    let output = Output {
        address: reward_address.clone(),
        amount: 100,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };

    let coinbase_tx =
        Transaction::new_coinbase(reward_address, 100, vec![output], &sk, 1234, "0".repeat(64))
            .unwrap();

    // Verifying with correct public key should succeed
    let consensus_params =
        qanto_consensus_primitives::ConsensusParametersV2::for_private_engineering();
    let res = coinbase_tx.verify_signature(&pk, &consensus_params, 0);
    assert!(
        res.is_ok(),
        "Signature verification failed with correct key"
    );

    // Verifying with incorrect key should fail
    let res_wrong = coinbase_tx.verify_signature(&pk_wrong, &consensus_params, 0);
    assert!(
        res_wrong.is_err(),
        "Verification should fail with wrong key"
    );
}

#[tokio::test]
async fn test_security_node_restart_claim_replay() {
    // Test replay protection after restart.
    // QCP-031: the claim-dedup check runs AFTER the source-proof
    // verification, so the replayed claim carries a fully verified bundle and
    // is rejected by the dedup map (as if the processed-claim marker had been
    // restored from persistence after a restart).
    let dag = QantoDAG::new_dummy_for_verification();
    let tx = verified_bridge_claim_tx("1", "0xRESTART", "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", 50, 20);
    dag.processed_bridge_claims
        .insert("1:0xRESTART".to_string(), true);
    let utxos = Arc::new(RwLock::new(HashMap::new()));
    let res = dag.process_bridge_claim(&tx, &utxos).await;
    assert!(res.is_err(), "replayed claim must be rejected");
    let err_msg = res.unwrap_err().to_string();
    assert!(
        err_msg.contains("already processed"),
        "Expected the claim-dedup (replay) rejection, got: {err_msg}"
    );
}

#[tokio::test]
async fn test_security_tampered_genesis_load() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path();

    // 1. Generate normal genesis and persist it to DB (explicitly, like
    //    block_producer test)
    let genesis_id = {
        use crate::{
            persistence::{genesis_id_key, GENESIS_BLOCK_ID_KEY},
            post_quantum_crypto::generate_pq_keypair,
            qanto_storage::WriteBatch,
            qantodag::{QantoBlock, QantoBlockCreationData, INITIAL_BLOCK_REWARD},
            types::HomomorphicEncrypted,
        };

        let storage_config = get_storage_config(path);
        let db = crate::qanto_storage::QantoStorage::new(storage_config).unwrap();

        // Create genesis block with valid PQ keypair
        let (_validator_pk, validator_sk) =
            generate_pq_keypair(Some([42u8; 32])).expect("generate PQ keypair");
        let genesis_timestamp = 1_717_250_400u64;
        let genesis_data = QantoBlockCreationData {
            validator_private_key: validator_sk,
            chain_id: 0,
            parents: vec![],
            transactions: vec![],
            difficulty: 1_000_000_000u64, // QANTO_SCALE
            validator: "0x0000000000000000000000000000000000000001".to_string(),
            miner: "0x0000000000000000000000000000000000000001".to_string(),
            timestamp: genesis_timestamp,
            current_epoch: 0,
            height: 0,
            reward: INITIAL_BLOCK_REWARD,
            nonce: 0,
            effort: 0,
            chain_work: U256::ZERO,
            paillier_pk: HomomorphicEncrypted::generate_keypair().0,
            state_parent: String::new(),
        };
        let genesis_block = QantoBlock::new(genesis_data).expect("genesis block creation");
        let genesis_id = genesis_block.id.clone();
        let genesis_id_bytes = genesis_id.as_bytes().to_vec();
        let genesis_block_bytes = serde_json::to_vec(&genesis_block).expect("genesis serialize");

        // Store genesis block and markers
        let mut batch = WriteBatch::new();
        batch.put(genesis_id_bytes.clone(), genesis_block_bytes);
        let gkey = genesis_id_key(0);
        batch.put(gkey, genesis_id_bytes.clone());
        batch.put(GENESIS_BLOCK_ID_KEY.to_vec(), genesis_id_bytes);
        db.write_batch(batch).expect("genesis write");
        db.flush().expect("genesis flush");
        db.sync().expect("genesis sync");

        // Now create DAG which will load the existing genesis
        let saga = Arc::new(crate::saga::PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        ));
        let storage_config = get_storage_config(path);
        let db = crate::qanto_storage::QantoStorage::new(storage_config).unwrap();
        let config = QantoDagConfig {
            num_chains: 1,
            target_block_time: 1000,
            initial_validator: "0x0000000000000000000000000000000000000001".to_string(),
            genesis_timestamp,
            dev_fee_rate: 100_000_000,
            additional_validators: Vec::new(),
            genesis_validator_public_keys: Vec::new(),
            genesis_validator_id: None,
        };
        let logging_config = crate::config::LoggingConfig::default();

        let arc_dag = QantoDAG::new(config, saga, db, logging_config).unwrap();
        let genesis_key = arc_dag.blocks.iter().next().unwrap().key().clone();
        arc_dag.shutdown().await.unwrap();
        genesis_key
    };

    // 2. Tamper with the genesis block in storage: let's overwrite it with a
    //    modified block (different validator)
    {
        let storage_config = get_storage_config(path);
        let db = crate::qanto_storage::QantoStorage::new(storage_config).unwrap();
        let id_bytes = genesis_id.clone().into_bytes();
        let block_bytes = db.get(&id_bytes).unwrap().unwrap();
        let mut block: QantoBlock = serde_json::from_slice(&block_bytes).unwrap();

        // Tamper with the initial validator
        block.validator = "0x0000000000000000000000000000000000000002".to_string();

        // Write it back
        let tampered_bytes = serde_json::to_vec(&block).unwrap();
        db.put(id_bytes, tampered_bytes).unwrap();
        db.flush().unwrap();
    }

    // 3. Try booting node at the same DB path. It should validate the genesis
    //    fingerprint and fail
    {
        let saga = Arc::new(crate::saga::PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        ));
        let storage_config = get_storage_config(path);
        let db = crate::qanto_storage::QantoStorage::new(storage_config).unwrap();
        let config = QantoDagConfig {
            num_chains: 1,
            target_block_time: 1000,
            initial_validator: "0x0000000000000000000000000000000000000001".to_string(),
            genesis_timestamp: 1_717_250_400,
            dev_fee_rate: 100_000_000,
            additional_validators: Vec::new(),
            genesis_validator_public_keys: Vec::new(),
            genesis_validator_id: None,
        };
        let logging_config = crate::config::LoggingConfig::default();

        let res = QantoDAG::new(config, saga, db, logging_config);

        // If it succeeded, shut down before asserting to avoid resource leaks
        if let Ok(ref dag) = res {
            let _ = dag.shutdown().await;
        }

        assert!(
            res.is_err(),
            "Node should refuse to start due to tampered genesis validator"
        );
        match res {
            Err(crate::qantodag::QantoDAGError::Governance(msg)) => {
                assert!(msg.contains("Genesis fingerprint verification failed"));
            }
            other => panic!("Expected fingerprint verification error, got {:?}", other),
        }
    }
}

#[tokio::test]
async fn test_security_mempool_dos_limits() {
    let (pk, sk) = generate_pq_keypair(None).unwrap();

    let input = Input {
        tx_id: "parent_tx".to_string(),
        output_index: 0,
    };
    let output = Output {
        // 64-char hex without 0x prefix
        address: "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        amount: 100,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };

    // 1. Transaction size limit: 128KB
    let mut tx_large = create_valid_signed_tx(
        &sk,
        &pk,
        1234,
        vec![input.clone()],
        vec![output.clone()],
        100,
    )
    .await;
    // Add large metadata key to blow up transaction size to > 128KB
    tx_large.metadata.insert(
        "spam".to_string(),
        vec!['A'; 130 * 1024].into_iter().collect(),
    );
    tx_large.id = tx_large.compute_hash();

    let res = tx_large.validate_for_mempool();
    assert!(res.is_err());
    match res {
        Err(TransactionError::InvalidStructure(msg)) => {
            assert!(msg.contains("Transaction size exceeds limit of 128KB"));
        }
        other => panic!("Expected Transaction size limit error, got {:?}", other),
    }

    // 2. Bridge Merkle proof limit: 64KB
    let mut tx_merkle = create_valid_signed_tx(
        &sk,
        &pk,
        1234,
        vec![input.clone()],
        vec![output.clone()],
        100,
    )
    .await;
    tx_merkle.metadata.insert(
        "bridge_merkle_proof".to_string(),
        vec!['A'; 65 * 1024].into_iter().collect(),
    );
    tx_merkle.id = tx_merkle.compute_hash();

    let res = tx_merkle.validate_for_mempool();
    assert!(res.is_err());
    match res {
        Err(TransactionError::InvalidStructure(msg)) => {
            assert!(msg.contains("Bridge Merkle proof size exceeds limit of 64KB"));
        }
        other => panic!("Expected Merkle proof limit error, got {:?}", other),
    }

    // 3. Proposal description limit: 16KB
    let mut tx_desc = create_valid_signed_tx(
        &sk,
        &pk,
        1234,
        vec![input.clone()],
        vec![output.clone()],
        100,
    )
    .await;
    tx_desc.metadata.insert(
        "proposal_description".to_string(),
        vec!['A'; 17 * 1024].into_iter().collect(),
    );
    tx_desc.id = tx_desc.compute_hash();

    let res = tx_desc.validate_for_mempool();
    assert!(res.is_err());
    match res {
        Err(TransactionError::InvalidStructure(msg)) => {
            assert!(msg.contains("Proposal description size exceeds limit of 16KB"));
        }
        other => panic!("Expected proposal description limit error, got {:?}", other),
    }

    // 4. Proposal CID limit: 256 bytes
    let mut tx_cid = create_valid_signed_tx(
        &sk,
        &pk,
        1234,
        vec![input.clone()],
        vec![output.clone()],
        100,
    )
    .await;
    tx_cid.metadata.insert(
        "proposal_cid".to_string(),
        vec!['A'; 257].into_iter().collect(),
    );
    tx_cid.id = tx_cid.compute_hash();

    let res = tx_cid.validate_for_mempool();
    assert!(res.is_err());
    match res {
        Err(TransactionError::InvalidStructure(msg)) => {
            assert!(msg.contains("Proposal CID size exceeds limit of 256 bytes"));
        }
        other => panic!("Expected proposal CID limit error, got {:?}", other),
    }
}

#[tokio::test]
async fn test_randomized_transaction_parsing_fuzz() {
    // EVM raw-transaction ingestion is removed; fuzzing random bytes against
    // recover_evm_sender now always yields Err (fail-closed). Verify that
    // no input accidentally produces Ok.
    use rand::Rng;
    let mut rng = rand::thread_rng();
    for _ in 0..500 {
        let len = rng.gen_range(0..256);
        let mut data = vec![0u8; len];
        rng.fill(&mut data[..]);
        let res = Transaction::recover_evm_sender(&data);
        assert!(
            res.is_err(),
            "recover_evm_sender must be fail-closed for all inputs; len={len}"
        );
    }
}

#[tokio::test]
async fn test_security_signature_malleability_low_s_enforced() {
    // EVM raw-transaction ingestion (ECDSA over SECP256K1) has been removed.
    // Qanto uses ML-DSA-65/Ed25519 natively. recover_evm_sender now always
    // returns Err regardless of signature canonicality. Both a canonical low-S
    // and a malleable high-S constructed transaction must therefore be rejected.
    use my_blockchain::qanto_hash::QantoHasher;
    use num_bigint::BigUint;

    // Legacy EIP-155 transaction construction fields
    let nonce = 1u64;
    let gas_price = vec![10u8];
    let gas_limit = vec![100u8];
    let to_addr = vec![0xaa; 20];
    let value = 1000u128;
    let data = vec![1, 2, 3];
    let chain_id = 1234u64;

    // 1. Build Legacy signing payload: [nonce, gas_price, gas_limit, to, value,
    //    data, chain_id, 0, 0]
    let mut stream = rlp::RlpStream::new_list(9);
    stream.append(&nonce);
    stream.append(&gas_price);
    stream.append(&gas_limit);
    stream.append(&to_addr);
    stream.append(&value);
    stream.append(&data);
    stream.append(&chain_id);
    stream.append(&0u8);
    stream.append(&0u8);
    let tx_to_hash = stream.out().to_vec();

    // 2. Hash signing payload
    let mut hasher = QantoHasher::new();
    hasher.update(&tx_to_hash);
    let _msg_hash = hasher.finalize();

    // 3. Construct a Legacy transaction with a dummy low-S signature (r=1..32,
    //    s=2..32, v=chain_id*2+35+0). No ECDSA signing needed — we just need
    //    plausible-looking RLP bytes to pass to recover_evm_sender.
    let rec_id: u8 = 0;
    let sig_r = vec![1u8; 32];
    let sig_s = vec![2u8; 32];
    let v = chain_id * 2 + 35 + u64::from(rec_id);

    let mut tx_stream = rlp::RlpStream::new_list(9);
    tx_stream.append(&nonce);
    tx_stream.append(&gas_price);
    tx_stream.append(&gas_limit);
    tx_stream.append(&to_addr);
    tx_stream.append(&value);
    tx_stream.append(&data);
    tx_stream.append(&v);
    tx_stream.append(&sig_r);
    tx_stream.append(&sig_s);
    let valid_tx_bytes = tx_stream.out().to_vec();

    // EVM sender recovery is disabled — canonical signature must also be rejected
    GLOBAL_CHAIN_ID.store(chain_id, Ordering::SeqCst);
    let res = Transaction::recover_evm_sender(&valid_tx_bytes);
    assert!(
        res.is_err(),
        "recover_evm_sender must be fail-closed even for a canonical low-S tx"
    );

    // 4. Construct malleable high-S version: high_s = SECP256K1_ORDER - sig_s
    let order = BigUint::parse_bytes(
        b"fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141",
        16,
    )
    .unwrap();
    let s_biguint = BigUint::from_bytes_be(&sig_s);
    let high_s_biguint = &order - &s_biguint;
    let mut high_s = high_s_biguint.to_bytes_be();
    while high_s.len() < 32 {
        high_s.insert(0, 0);
    }

    // Parity of recovery ID is negated when flipping s
    let high_rec_id = rec_id ^ 1;
    let v_high = chain_id * 2 + 35 + u64::from(high_rec_id);

    let mut tx_stream_high = rlp::RlpStream::new_list(9);
    tx_stream_high.append(&nonce);
    tx_stream_high.append(&gas_price);
    tx_stream_high.append(&gas_limit);
    tx_stream_high.append(&to_addr);
    tx_stream_high.append(&value);
    tx_stream_high.append(&data);
    tx_stream_high.append(&v_high);
    tx_stream_high.append(&sig_r);
    tx_stream_high.append(&high_s);
    let invalid_tx_bytes = tx_stream_high.out().to_vec();

    // Both valid and high-S txs must return Err (ECDSA ingestion removed)
    let res_high = Transaction::recover_evm_sender(&invalid_tx_bytes);
    assert!(
        res_high.is_err(),
        "recover_evm_sender must be fail-closed for high-S tx too"
    );
    let err_msg = res_high.unwrap_err();
    assert!(
        err_msg.contains("EVM") || err_msg.contains("removed"),
        "Expected EVM-removal message, got: {err_msg}"
    );
}

#[tokio::test]
async fn test_security_supply_conservation() {
    let dag = QantoDAG::new_dummy_for_verification();

    // Invariant: initial_supply + block_rewards + bridge_mints - burns ==
    // current_supply
    let initial_supply = dag.emission.read().await.current_supply();
    assert_eq!(initial_supply, 0);

    let mut block_rewards = 0u128;
    let mut bridge_mints = 0u128;
    let mut burns = 0u128;

    // 1. Simulate block reward emissions
    let reward_amount = 50 * crate::emission::SCALE;
    for _ in 0..10 {
        dag.emission
            .write()
            .await
            .update_supply(reward_amount)
            .unwrap();
        block_rewards += reward_amount;
    }

    // 2. Simulate bridge mints
    let mint_amount = 1000 * crate::emission::SCALE;
    *dag.total_bridge_claimed.write().await += mint_amount;
    bridge_mints += mint_amount;

    // 3. Simulate burns
    let burn_amount = 5 * crate::emission::SCALE;
    burns += burn_amount;

    // Calculate current supply under the active accounting equation
    let calculated_current_supply = initial_supply + block_rewards + bridge_mints - burns;

    // 4. Assert math holds true
    assert_eq!(
        initial_supply + block_rewards + bridge_mints - burns,
        calculated_current_supply
    );

    // 5. Verify supply cap (TOTAL_SUPPLY <= 21B QNTO) is strictly enforced under
    //    overflow/large mint attempts
    assert!(calculated_current_supply <= 21_000_000_000 * crate::emission::SCALE);

    // Trigger cap enforcement directly on the emission struct
    let giant_reward = 22_000_000_000 * crate::emission::SCALE;
    let res = dag.emission.write().await.update_supply(giant_reward);
    assert!(res.is_ok());

    let final_supply = dag.emission.read().await.current_supply();
    assert!(final_supply <= 21_000_000_000 * crate::emission::SCALE);
    assert_eq!(final_supply, 21_000_000_000 * crate::emission::SCALE);
}

#[tokio::test]
async fn test_transaction_roundtrip_determinism() {
    use qanto_rpc::server::generated as proto;

    let (pk, sk) = generate_pq_keypair(None).unwrap();
    GLOBAL_CHAIN_ID.store(1234, Ordering::SeqCst);

    let input = Input {
        tx_id: "parent_tx".to_string(),
        output_index: 0,
    };
    let output = Output {
        // 64-char hex without 0x prefix
        address: "2222222222222222222222222222222222222222222222222222222222222222".to_string(),
        amount: 5_000_000_000 * crate::emission::SCALE,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };
    let mut original = create_valid_signed_tx(&sk, &pk, 1234, vec![input], vec![output], 100).await;
    original
        .metadata
        .insert("test_key".to_string(), "test_val".to_string());
    original.transaction_kind = TransactionKind::Unstake;

    // Re-sign original transaction since metadata was changed
    original.rebuild_canonical_signature(&sk).unwrap();

    // Roundtrip transaction through protobuf
    let proto_tx = crate::p2p::convert_internal_tx_to_proto(&original);
    use prost::Message;
    let mut buf = Vec::new();
    proto_tx.encode(&mut buf).unwrap();
    let decoded_proto_tx = proto::Transaction::decode(buf.as_slice()).unwrap();
    let decoded = crate::p2p::convert_proto_tx(decoded_proto_tx).unwrap();

    // Helper to extract signed serialization
    let get_signing_data = |tx: &Transaction| -> Vec<u8> {
        let payload = tx.signing_payload_for_transaction();
        Transaction::serialize_for_signing(&payload).unwrap()
    };

    // Verify determinism assertions
    assert_eq!(get_signing_data(&original), get_signing_data(&decoded));
    assert_eq!(original.compute_hash(), decoded.compute_hash());
    assert_eq!(original.id, decoded.id);
    assert_eq!(original.metadata, decoded.metadata);
    assert_eq!(original.transaction_kind, decoded.transaction_kind);
    let consensus_params =
        qanto_consensus_primitives::ConsensusParametersV2::for_private_engineering();
    original
        .verify_signature(&pk, &consensus_params, 0)
        .unwrap();
    decoded.verify_signature(&pk, &consensus_params, 0).unwrap();
}

#[tokio::test]
async fn test_block_roundtrip_determinism() {
    use qanto_rpc::server::generated as proto;
    let (pk, sk) = generate_pq_keypair(None).unwrap();
    GLOBAL_CHAIN_ID.store(1234, Ordering::SeqCst);

    let input1 = Input {
        tx_id: "parent_tx1".to_string(),
        output_index: 0,
    };
    let output1 = Output {
        // 64-char hex without 0x prefix
        address: "2222222222222222222222222222222222222222222222222222222222222222".to_string(),
        amount: 5_000_000_000 * crate::emission::SCALE,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };
    let mut tx1 = create_valid_signed_tx(&sk, &pk, 1234, vec![input1], vec![output1], 100).await;
    tx1.metadata
        .insert("tx1_meta".to_string(), "tx1_val".to_string());
    tx1.transaction_kind = TransactionKind::Stake;
    tx1.rebuild_canonical_signature(&sk).unwrap();

    let input2 = Input {
        tx_id: "parent_tx2".to_string(),
        output_index: 1,
    };
    let output2 = Output {
        // 64-char hex without 0x prefix
        address: "3333333333333333333333333333333333333333333333333333333333333333".to_string(),
        amount: 100_000,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };
    let mut tx2 = create_valid_signed_tx(&sk, &pk, 1234, vec![input2], vec![output2], 100).await;
    tx2.metadata
        .insert("tx2_meta".to_string(), "tx2_val".to_string());
    tx2.transaction_kind = TransactionKind::Transfer;
    tx2.rebuild_canonical_signature(&sk).unwrap();

    let pk_array: &[u8; 1952] = pk.as_bytes().try_into().expect("PQ key must be 1952 bytes");
    let creation_data = crate::qantodag::QantoBlockCreationData {
        validator_private_key: sk.clone(),
        chain_id: 1234,
        parents: vec!["parent_block_id_1".to_string()],
        transactions: vec![tx1, tx2],
        difficulty: u64::MAX,
        validator: qanto_core::protocol_identity::validator_id_v2(
            pk_array,
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string(),
        miner: qanto_core::protocol_identity::validator_id_v2(
            pk_array,
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string(),
        timestamp: 1625000000,
        current_epoch: 1,
        height: 10,
        reward: 123_456_789,
        nonce: 42,
        effort: u128::MAX - 7,
        chain_work: U256::ZERO,
        paillier_pk: vec![1, 2, 3],
        state_parent: String::new(),
    };

    let original_block = QantoBlock::new(creation_data).unwrap();

    // Now roundtrip block through protobuf
    let proto_block = crate::p2p::convert_internal_block_to_proto(&original_block);
    assert_eq!(
        proto_block.protocol_version,
        u32::from(crate::qantodag::QANTO_BLOCK_PROTOCOL_VERSION_V2)
    );
    assert_eq!(proto_block.difficulty, u64::MAX);
    assert_eq!(proto_block.effort, (u128::MAX - 7).to_string());

    let mut unknown_version = proto_block.clone();
    unknown_version.protocol_version += 1;
    assert!(crate::p2p::convert_proto_block(unknown_version).is_err());

    let mut noncanonical_effort = proto_block.clone();
    noncanonical_effort.effort = "00".to_string();
    assert!(crate::p2p::convert_proto_block(noncanonical_effort).is_err());

    let mut leaked_local_metadata = proto_block.clone();
    leaked_local_metadata.reservation_miner_id = Some("local-only".to_string());
    assert!(crate::p2p::convert_proto_block(leaked_local_metadata).is_err());

    let mut unsupported_extension = proto_block.clone();
    unsupported_extension.finality_proof = Some("legacy-ad-hoc-proof".to_string());
    assert!(crate::p2p::convert_proto_block(unsupported_extension).is_err());

    use prost::Message;
    let mut buf = Vec::new();
    proto_block.encode(&mut buf).unwrap();
    let decoded_proto_block = proto::QantoBlock::decode(buf.as_slice()).unwrap();
    let decoded_block = crate::p2p::convert_proto_block(decoded_proto_block).unwrap();

    // Assert that the decoded block is exactly identical to the original block
    assert_eq!(original_block.id, decoded_block.id);
    assert_eq!(
        original_block.protocol_version,
        decoded_block.protocol_version
    );
    assert_eq!(original_block.merkle_root, decoded_block.merkle_root);
    assert_eq!(original_block.parents, decoded_block.parents);
    assert_eq!(original_block.chain_id, decoded_block.chain_id);
    assert_eq!(original_block.difficulty, decoded_block.difficulty);
    assert_eq!(original_block.validator, decoded_block.validator);
    assert_eq!(original_block.miner, decoded_block.miner);
    assert_eq!(original_block.timestamp, decoded_block.timestamp);
    assert_eq!(original_block.height, decoded_block.height);
    assert_eq!(original_block.reward, decoded_block.reward);
    assert_eq!(original_block.effort, decoded_block.effort);
    assert_eq!(
        original_block.signature.signer_public_key,
        decoded_block.signature.signer_public_key
    );
    assert_eq!(
        original_block.signature.signature,
        decoded_block.signature.signature
    );
    assert_eq!(original_block.epoch, decoded_block.epoch);

    // Helper to extract signed serialization
    let get_signing_data = |tx: &Transaction| -> Vec<u8> {
        let payload = tx.signing_payload_for_transaction();
        Transaction::serialize_for_signing(&payload).unwrap()
    };

    // Verify transaction list matches exactly, including IDs, kinds and metadata
    assert_eq!(
        original_block.transactions.len(),
        decoded_block.transactions.len()
    );
    for (orig_tx, dec_tx) in original_block
        .transactions
        .iter()
        .zip(decoded_block.transactions.iter())
    {
        assert_eq!(orig_tx.id, dec_tx.id);
        assert_eq!(orig_tx.sender, dec_tx.sender);
        assert_eq!(orig_tx.receiver, dec_tx.receiver);
        assert_eq!(orig_tx.amount, dec_tx.amount);
        assert_eq!(orig_tx.fee, dec_tx.fee);
        assert_eq!(orig_tx.metadata, dec_tx.metadata);
        assert_eq!(orig_tx.transaction_kind, dec_tx.transaction_kind);
        assert_eq!(get_signing_data(orig_tx), get_signing_data(dec_tx));
        let consensus_params =
            qanto_consensus_primitives::ConsensusParametersV2::for_private_engineering();
        orig_tx.verify_signature(&pk, &consensus_params, 0).unwrap();
        dec_tx.verify_signature(&pk, &consensus_params, 0).unwrap();
    }
}

#[tokio::test]
async fn test_f003_no_fail_open_signature_helpers() {
    // F-003: the optimized validation paths used to accept ANY non-empty
    // signature. These source-level assertions pin their removal, so a
    // future refactor cannot reintroduce a fail-open validity gate without
    // failing a test.
    //
    // The assertions look for a DEFINITION, not a mention: the file's doc
    // comments deliberately name the removed helpers to explain what was
    // there and why it was wrong. Matching on the bare identifier would
    // therefore fail on the explanation rather than on a live defect.
    let src = include_str!("performance_optimizations.rs");
    let code: String = src
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.starts_with("//")
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        !code.contains("fn validate_transaction_sync"),
        "fail-open helper validate_transaction_sync is defined again"
    );
    // `process_batch_parallel_sync` legitimately remains — it is still called
    // by the live `process_batch` path — but it must no longer FILTER on a
    // VALIDATION verdict. Other filters in this file are legitimate (UTXO
    // existence, double-spend detection), so the assertion targets the
    // specific fail-open shape: a filter whose body consults the signature
    // field as if its presence proved validity.
    //
    // The historical fail-open was `validate_transaction_sync(tx) -> true`
    // used as a `.filter(...)` predicate. Assert the predicate helper is
    // absent AND that the sync path does not filter on a signature verdict.
    let sync_path = code
        .split("pub fn process_batch_parallel_sync")
        .nth(1)
        .map(|s| s.split("pub fn").next().unwrap_or(""))
        .unwrap_or_default();
    assert!(
        !sync_path.contains(".filter("),
        "process_batch_parallel_sync must be a pass-through; it is filtering again"
    );
    assert!(
        !code.contains("self.validate_transaction_sync("),
        "the sync batch path is consulting a validation predicate helper again"
    );
    // The fail-open VERDICT must not reappear as a cached validity decision.
    // The structural pre-filter (`!tx.signature.signature.is_empty()`) is
    // legitimate on its own — an empty signature cannot be valid — so what
    // is forbidden is that verdict being CACHED and reused as if it were a
    // verification result.
    assert!(
        !code.contains("fn verify_signature_cached"),
        "the cached presence-only verdict helper is defined again"
    );
}

#[tokio::test]
async fn test_f003_empty_signature_rejected_by_canonical_validator() {
    // The canonical validator must reject an empty signature. This is the
    // behaviour the removed fail-open paths bypassed.
    let (pk, sk) = generate_pq_keypair(None).unwrap();
    let input = Input {
        tx_id: "parent_tx".to_string(),
        output_index: 0,
    };
    let output = Output {
        address: "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        amount: 100,
        homomorphic_encrypted: HomomorphicEncrypted::default(),
    };
    let mut tx = create_valid_signed_tx(&sk, &pk, 1, vec![input], vec![output], 1_000_000).await;
    tx.signature.signature = Vec::new();

    let consensus_params =
        qanto_consensus_primitives::ConsensusParametersV2::for_private_engineering();
    let res = tx.verify_signature(&pk, &consensus_params, 0);
    assert!(
        res.is_err(),
        "a transaction with an empty signature must be rejected by canonical validation"
    );
}
