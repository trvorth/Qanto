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
    clippy::redundant_clone
)]
use std::sync::{atomic::Ordering, Arc};

use ahash::AHashMap as HashMap;
use async_trait::async_trait;
use qanto_core::mining_celebration::{
    on_block_mined, LoggingConfig as CoreLoggingConfig, MiningCelebrationParams,
};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

// use hex;

// Re-export the decoupled producer
pub use crate::decoupled_producer::DecoupledProducer;
use crate::{
    config::LoggingConfig,
    mempool::Mempool,
    miner::Miner,
    qantodag::{QantoDAG, QantoDAGError},
    types::UTXO,
    wallet::Wallet,
};

#[async_trait]
pub trait BlockProducer {
    async fn run(&self) -> Result<(), QantoDAGError>;
}

pub struct SoloProducer {
    dag: Arc<QantoDAG>,
    wallet: Arc<Wallet>,
    mempool: Arc<RwLock<Mempool>>,
    utxos: Arc<RwLock<HashMap<String, UTXO>>>,
    miner: Arc<Miner>,
    mining_interval_secs: u64,
    shutdown_token: CancellationToken,
}

impl SoloProducer {
    pub fn new(
        dag: Arc<QantoDAG>,
        wallet: Arc<Wallet>,
        mempool: Arc<RwLock<Mempool>>,
        utxos: Arc<RwLock<HashMap<String, UTXO>>>,
        miner: Arc<Miner>,
        mining_interval_secs: u64,
        shutdown_token: CancellationToken,
    ) -> Self {
        Self {
            dag,
            wallet,
            mempool,
            utxos,
            miner,
            mining_interval_secs,
            shutdown_token,
        }
    }
}

#[async_trait]
impl BlockProducer for SoloProducer {
    async fn run(&self) -> Result<(), QantoDAGError> {
        info!("SOLO MINER: Starting mining loop");

        let mut mining_state = MiningState::new();
        let timing_coordinator = Arc::clone(&self.dag.timing_coordinator);
        timing_coordinator.start().await;

        // Main mining loop
        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => {
                    info!("SOLO MINER: Received shutdown signal, stopping mining loop");
                    break;
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(self.mining_interval_secs)) => {
                    self.log_heartbeat_if_needed(&mut mining_state, self.mining_interval_secs);

                    if !self.validate_wallet_keypair(&self.wallet).await {
                        warn!("SOLO MINER: Wallet keypair validation failed, skipping mining cycle");
                        continue;
                    }

                    let mut candidate_block = match self.create_mining_candidate(
                        &self.wallet,
                        &self.mempool,
                        &self.utxos,
                        &self.miner,
                    ).await {
                        Ok(block) => block,
                        Err(e) => {
                            warn!("SOLO MINER: Failed to create mining candidate: {:?}", e);
                            continue;
                        }
                    };

                    match self.execute_parallel_mining(
                        &self.miner,
                        &mut candidate_block,
                        &self.shutdown_token,
                    ).await {
                        Ok((mut mined_block, mining_time)) => {
                            let (signing_key, _) = match self.wallet.get_keypair() {
                                Ok(keypair) => keypair,
                                Err(error) => {
                                    error!("SOLO MINER: Cannot seal mined block: {}", error);
                                    continue;
                                }
                            };
                            if let Err(error) = mined_block.seal(&signing_key) {
                                error!("SOLO MINER: Refusing unsealed mined block: {}", error);
                                continue;
                            }
                            mining_state.blocks_mined += 1;
                            if let Err(e) = self.process_mined_block(
                                mined_block,
                                &self.mempool,
                                &self.utxos,
                                mining_state.blocks_mined,
                                mining_time,
                            ).await {
                                error!("SOLO MINER: Failed to process mined block: {:?}", e);
                            }
                        }
                        Err(shutdown_requested) => {
                            if shutdown_requested {
                                info!("SOLO MINER: Mining interrupted by shutdown signal");
                                break;
                            } else {
                                debug!("SOLO MINER: Mining cycle completed without finding valid block");
                            }
                        }
                    }

                    mining_state.cycles += 1;
                }
            }
        }

        info!("SOLO MINER: Mining loop stopped");

        Ok(())
    }
}

// Helper state for mining progress
#[derive(Debug)]
struct MiningState {
    cycles: u64,
    blocks_mined: u64,
    last_heartbeat: std::time::Instant,
}

impl MiningState {
    fn new() -> Self {
        Self {
            cycles: 0,
            blocks_mined: 0,
            last_heartbeat: std::time::Instant::now(),
        }
    }
}

impl SoloProducer {
    fn log_heartbeat_if_needed(&self, mining_state: &mut MiningState, mining_interval_secs: u64) {
        const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
        if mining_state.last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            info!(
                "SOLO MINER HEARTBEAT: Alive - Cycles: {}, Blocks Mined: {}, Next attempt in {} \
                 seconds",
                mining_state.cycles, mining_state.blocks_mined, mining_interval_secs
            );
            mining_state.last_heartbeat = std::time::Instant::now();
        }
    }

    async fn validate_wallet_keypair(&self, wallet: &Arc<Wallet>) -> bool {
        match wallet.get_keypair() {
            Ok(_) => true,
            Err(e) => {
                warn!(
                    "SOLO MINER: Could not get keypair, skipping cycle. Error: {}",
                    e
                );
                false
            }
        }
    }

    async fn create_mining_candidate(
        &self,
        wallet: &Arc<Wallet>,
        mempool: &Arc<RwLock<Mempool>>,
        utxos: &Arc<RwLock<HashMap<String, UTXO>>>,
        miner: &Arc<Miner>,
    ) -> Result<crate::qantodag::QantoBlock, QantoDAGError> {
        // Use V2 validator_id derivation to match create_candidate_block validation
        let (qr_signing_key, qr_public_key) = wallet.get_keypair().map_err(|e| {
            QantoDAGError::WalletError(format!("Failed to get keypair from wallet: {e}"))
        })?;
        let qr_pk_array: &[u8; 1952] = qr_public_key.as_array();
        let chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            qr_pk_array,
            chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        let chain_id_to_mine: u32 = 0;

        info!(
            "SOLO MINER: Creating candidate block for chain {} (rewards to validator: {})",
            chain_id_to_mine,
            wallet.address()
        );
        let candidate_creation_start = std::time::Instant::now();

        let homomorphic_public_key = miner.get_homomorphic_public_key();
        match self
            .dag
            .create_candidate_block(
                &qr_signing_key,
                &qr_public_key,
                &validator_id,
                mempool,
                utxos,
                chain_id_to_mine,
                miner,
                homomorphic_public_key,
                None,
                None,
            )
            .await
        {
            Ok(block) => {
                info!(
                    "SOLO MINER: Successfully created candidate block {} with {} transactions in \
                     {:?}",
                    block.id,
                    block.transactions.len(),
                    candidate_creation_start.elapsed()
                );
                Ok(block)
            }
            Err(e) => {
                warn!(
                    "SOLO MINER: Failed to create candidate block after {:?}: {}. Retrying after \
                     delay.",
                    candidate_creation_start.elapsed(),
                    e
                );
                Err(QantoDAGError::Generic(format!(
                    "Failed to create candidate block: {e}"
                )))
            }
        }
    }

    async fn execute_parallel_mining(
        &self,
        miner: &Arc<Miner>,
        candidate_block: &mut crate::qantodag::QantoBlock,
        shutdown_token: &CancellationToken,
    ) -> Result<(crate::qantodag::QantoBlock, std::time::Duration), bool> {
        info!(
            "SOLO MINER: Starting parallel proof-of-work for candidate block {} with difficulty {}",
            candidate_block.id, candidate_block.difficulty
        );

        const PARALLEL_MINERS: usize = 4;
        const NONCE_RANGE_SIZE: u64 = u64::MAX / PARALLEL_MINERS as u64;
        const MINING_TIMEOUT_MS: u64 = 2000;

        let pow_start = std::time::Instant::now();
        let (result_tx, mut result_rx) =
            tokio::sync::mpsc::channel::<crate::qantodag::QantoBlock>(PARALLEL_MINERS);
        let mut mining_tasks = Vec::with_capacity(PARALLEL_MINERS);
        let solution_found = Arc::new(std::sync::atomic::AtomicBool::new(false));

        for miner_id in 0..PARALLEL_MINERS {
            let nonce_start = miner_id as u64 * NONCE_RANGE_SIZE;
            let nonce_end = if miner_id == PARALLEL_MINERS - 1 {
                u64::MAX
            } else {
                ((miner_id + 1) as u64 * NONCE_RANGE_SIZE).saturating_sub(1)
            };

            let miner_clone = miner.clone();
            let shutdown_clone = shutdown_token.clone();
            let mut candidate_clone = candidate_block.clone();
            let result_tx_clone = result_tx.clone();
            let solution_found_clone = solution_found.clone();

            debug!(
                "SOLO MINER: Launching parallel miner {} (nonce range: {} - {})",
                miner_id, nonce_start, nonce_end
            );

            let mining_task = tokio::task::spawn(async move {
                candidate_clone.nonce = nonce_start;
                let mut current_nonce = nonce_start;
                while current_nonce <= nonce_end && !shutdown_clone.is_cancelled() {
                    candidate_clone.nonce = current_nonce;
                    match miner_clone
                        .solve_pow_with_cancellation(&mut candidate_clone, shutdown_clone.clone())
                    {
                        Ok(_) => {
                            if !solution_found_clone.swap(true, std::sync::atomic::Ordering::SeqCst)
                            {
                                info!(
                                    "SOLO MINER: Parallel miner {} found valid nonce: {}",
                                    miner_id, candidate_clone.nonce
                                );
                            }
                            let _ = result_tx_clone.send(candidate_clone).await;
                            return;
                        }
                        Err(_) => {
                            current_nonce = current_nonce.saturating_add(1000);
                        }
                    }
                }
                debug!(
                    "SOLO MINER: Parallel miner {} completed range without finding solution",
                    miner_id
                );
            });

            mining_tasks.push(mining_task);
        }

        drop(result_tx);

        let mining_result = tokio::time::timeout(
            std::time::Duration::from_millis(MINING_TIMEOUT_MS),
            result_rx.recv(),
        )
        .await;
        for task in mining_tasks {
            task.abort();
        }

        match mining_result {
            Ok(Some(mined_block)) => {
                let mining_duration = pow_start.elapsed();
                if !solution_found.load(std::sync::atomic::Ordering::SeqCst) {
                    info!(
                        "SOLO MINER: Parallel mining succeeded in {:?} (nonce: {})",
                        mining_duration, mined_block.nonce
                    );
                }
                *candidate_block = mined_block;
                Ok((candidate_block.clone(), mining_duration))
            }
            Ok(None) => {
                warn!("SOLO MINER: All parallel miners completed without finding solution");
                Err(false)
            }
            Err(_) => {
                warn!(
                    "SOLO MINER: Parallel mining timeout after {}ms - difficulty may be too high",
                    MINING_TIMEOUT_MS
                );
                Err(false)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn process_mined_block(
        &self,
        mined_block: crate::qantodag::QantoBlock,
        mempool: &Arc<RwLock<Mempool>>,
        utxos: &Arc<RwLock<HashMap<String, UTXO>>>,
        total_blocks_mined: u64,
        mining_time: std::time::Duration,
    ) -> Result<(), QantoDAGError> {
        let block_height = mined_block.height;
        let block_id = mined_block.id.clone();
        let tx_count = mined_block.transactions.len();

        let block_hash_hex = mined_block.hash();
        let _total_fees: u128 = mined_block.transactions.iter().map(|tx| tx.fee).sum();

        let current_block_count = self.dag.get_block_count().await;
        info!(
            "📊 Current DAG block count before adding: {}",
            current_block_count
        );

        tokio::task::yield_now().await;

        const MAX_ADD_RETRIES: u32 = 2;
        let mut add_retry_count = 0;

        loop {
            info!(
                "🔄 Attempting to add block {} to DAG (attempt {}/{})",
                block_id,
                add_retry_count + 1,
                MAX_ADD_RETRIES
            );

            match self
                .dag
                .add_block(
                    mined_block.clone(),
                    utxos,
                    Some(mempool),
                    mined_block.reservation_miner_id.as_deref(),
                )
                .await
            {
                Ok(true) => {
                    let new_block_count = self.dag.get_block_count().await;
                    info!(
                        "✅ Block {} successfully added to DAG! Block count: {} -> {}",
                        block_id, current_block_count, new_block_count
                    );

                    on_block_mined(
                        MiningCelebrationParams {
                            block_height,
                            block_hash: mined_block.hash(),
                            nonce: mined_block.nonce,
                            difficulty: mined_block.difficulty,
                            transactions_count: tx_count,
                            mining_time,
                            effort: mined_block.effort,
                            total_blocks_mined,
                            chain_id: mined_block.chain_id,
                            block_reward: mined_block.reward,
                            compact: false,
                        },
                        &to_core_logging(&self.dag.logging_config),
                    );

                    println!("{mined_block}");

                    debug!(
                        "Block Details - Full Hash: {} | Parent: {} | Merkle Root: {} | Chain ID: \
                         {} | Epoch: {} | Effort: {}",
                        block_hash_hex,
                        mined_block
                            .parents
                            .first()
                            .unwrap_or(&"genesis".to_string()),
                        mined_block.merkle_root,
                        mined_block.chain_id,
                        mined_block.epoch,
                        mined_block.effort
                    );

                    match tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        mempool
                            .read()
                            .await
                            .remove_transactions(&mined_block.transactions),
                    )
                    .await
                    {
                        Ok(_) => {
                            info!("SOLO MINER: Removed {} transactions from mempool", tx_count);
                        }
                        Err(_) => {
                            warn!(
                                "SOLO MINER: Timeout removing transactions from mempool, \
                                 continuing..."
                            );
                        }
                    }
                    break;
                }
                Ok(false) => {
                    let final_block_count = self.dag.get_block_count().await;
                    warn!(
                        "⚠️ Block {} already exists or was rejected (attempt {}/{})\nBlock count: \
                         {} -> {}",
                        block_id,
                        add_retry_count + 1,
                        MAX_ADD_RETRIES,
                        current_block_count,
                        final_block_count
                    );

                    if let Some(existing_block) = self.dag.get_block(&block_id).await {
                        info!(
                            "🔍 Block {} already exists in DAG with height {}",
                            existing_block.id, existing_block.height
                        );
                    } else {
                        error!(
                            "❌ Block {} was rejected but doesn't exist in DAG! This indicates a \
                             validation failure.",
                            block_id
                        );
                    }

                    if let Some(miner_id) = mined_block.reservation_miner_id.as_deref() {
                        let guard = mempool.read().await;
                        guard.release_reserved_transactions(miner_id);
                        info!("Released reserved transactions for miner: {}", miner_id);
                    }
                    break;
                }
                Err(e) => {
                    add_retry_count += 1;
                    if add_retry_count >= MAX_ADD_RETRIES {
                        error!(
                            "SOLO MINER: Failed to add block after {} retries: {}",
                            MAX_ADD_RETRIES, e
                        );
                        if let Some(miner_id) = mined_block.reservation_miner_id.as_deref() {
                            let guard = mempool.read().await;
                            guard.release_reserved_transactions(miner_id);
                            warn!(
                                "Released reserved transactions after failure for miner: {}",
                                miner_id
                            );
                        }
                        return Err(e);
                    }

                    warn!(
                        "SOLO MINER: Failed to add block (attempt {}): {}. Retrying...",
                        add_retry_count, e
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }

        Ok(())
    }
}

fn to_core_logging(cfg: &LoggingConfig) -> CoreLoggingConfig {
    CoreLoggingConfig {
        enable_block_celebrations: cfg.enable_block_celebrations,
        celebration_log_level: cfg.celebration_log_level.clone(),
        celebration_throttle_per_min: cfg.celebration_throttle_per_min,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ahash::{AHashMap as HashMap, AHashSet as HashSet};
    use tokio::sync::RwLock;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::{
        config::LoggingConfig,
        mempool::Mempool,
        miner::{Miner, MinerConfig},
        persistence::{genesis_id_key, GENESIS_BLOCK_ID_KEY},
        post_quantum_crypto::{generate_pq_keypair, QantoPQPrivateKey},
        qanto_storage::{QantoStorage, StorageConfig, WriteBatch},
        qantodag::{
            QantoBlock, QantoBlockCreationData, QantoDAG, QantoDagConfig, INITIAL_BLOCK_REWARD,
            MAX_TRANSACTIONS_PER_BLOCK,
        },
        saga::PalletSaga,
        transaction::{Input, Output},
        types::{HomomorphicEncrypted, UTXO},
        wallet::Wallet,
    };

    fn create_test_dag() -> Arc<QantoDAG> {
        let storage_config = StorageConfig {
            data_dir: std::env::temp_dir().join(format!(
                "test_qanto_solo_producer_unit_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            )),
            max_file_size: 1024 * 1024,
            compression_enabled: false,
            encryption_enabled: false,
            wal_enabled: false,
            sync_writes: false,
            cache_size: 1024,
            compaction_threshold: 100,
            max_open_files: 10,
            ..StorageConfig::default()
        };

        let storage = QantoStorage::new(storage_config).expect("Failed to create storage");

        // Pre-seed genesis block with valid PQ key to avoid dummy key signing failure
        let (_validator_pk, validator_sk) =
            generate_pq_keypair(Some([42u8; 32])).expect("generate PQ keypair");
        let genesis_timestamp = 1_717_250_400u64;
        let genesis_data = QantoBlockCreationData {
            validator_private_key: validator_sk,
            chain_id: 0,
            parents: vec![],
            transactions: vec![],
            difficulty: 1_000_000_000u64, // QANTO_SCALE = 1e9
            validator: "test_validator".to_string(),
            miner: "test_validator".to_string(),
            timestamp: genesis_timestamp,
            current_epoch: 0,
            height: 0,
            reward: INITIAL_BLOCK_REWARD,
            nonce: 0,
            effort: 0,
            chain_work: crate::miner::U256::ZERO,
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
        storage.write_batch(batch).expect("genesis write");
        storage.flush().expect("genesis flush");
        storage.sync().expect("genesis sync");

        let dag_config = QantoDagConfig {
            initial_validator: "test_validator".to_string(),
            genesis_timestamp,
            target_block_time: 1000,
            num_chains: 1,
            dev_fee_rate: 100_000_000,
            additional_validators: Vec::new(),
            genesis_validator_public_keys: Vec::new(),
            genesis_validator_id: None,
        };

        let logging_config = LoggingConfig {
            level: "info".to_string(),
            enable_block_celebrations: false,
            celebration_log_level: "info".to_string(),
            celebration_throttle_per_min: Some(10),
            format: "text".to_string(),
        };

        let saga_pallet = Arc::new(PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        ));

        QantoDAG::new(dag_config, saga_pallet, storage, logging_config)
            .expect("Failed to create DAG")
    }

    fn create_test_dag_with_validator(
        validator_sk: QantoPQPrivateKey,
        validator_id: String,
    ) -> Arc<QantoDAG> {
        let storage_config = StorageConfig {
            data_dir: std::env::temp_dir().join(format!(
                "test_qanto_solo_producer_unit_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            )),
            max_file_size: 1024 * 1024,
            compression_enabled: false,
            encryption_enabled: false,
            wal_enabled: false,
            sync_writes: false,
            cache_size: 1024,
            compaction_threshold: 100,
            max_open_files: 10,
            ..StorageConfig::default()
        };

        let storage = QantoStorage::new(storage_config).expect("Failed to create storage");

        // Use the provided validator private key for genesis
        let _validator_pk = validator_sk.public_key();
        let genesis_timestamp = 1_717_250_400u64;
        let genesis_data = QantoBlockCreationData {
            validator_private_key: validator_sk,
            chain_id: 0,
            parents: vec![],
            transactions: vec![],
            difficulty: 1_000_000_000u64, // QANTO_SCALE = 1e9
            validator: validator_id.clone(),
            miner: validator_id.clone(),
            timestamp: genesis_timestamp,
            current_epoch: 0,
            height: 0,
            reward: INITIAL_BLOCK_REWARD,
            nonce: 0,
            effort: 0,
            chain_work: crate::miner::U256::ZERO,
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
        storage.write_batch(batch).expect("genesis write");
        storage.flush().expect("genesis flush");
        storage.sync().expect("genesis sync");

        let dag_config = QantoDagConfig {
            initial_validator: validator_id.clone(),
            genesis_timestamp,
            target_block_time: 1000,
            num_chains: 1,
            dev_fee_rate: 100_000_000,
            additional_validators: Vec::new(),
            genesis_validator_public_keys: Vec::new(),
            genesis_validator_id: None,
        };

        let logging_config = LoggingConfig {
            level: "info".to_string(),
            enable_block_celebrations: false,
            celebration_log_level: "info".to_string(),
            celebration_throttle_per_min: Some(10),
            format: "text".to_string(),
        };

        let saga_pallet = Arc::new(PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        ));

        QantoDAG::new(dag_config, saga_pallet, storage, logging_config)
            .expect("Failed to create DAG")
    }
    #[tokio::test]
    async fn test_create_mining_candidate_populates_transactions() {
        let wallet_arc = Arc::new(Wallet::new().expect("Failed to create wallet"));
        let (validator_sk, validator_pk) = wallet_arc
            .get_keypair()
            .expect("wallet stores a validated ML-DSA-65 keypair");
        // V2 validator_id for qantodag validation (uses DomainV2::ValidatorId)
        let validator_pk_array: &[u8; 1952] = validator_pk.as_array();
        let validator_id_v2 = qanto_core::protocol_identity::validator_id_v2(
            validator_pk_array,
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        // Legacy validator_id for wallet.validator_id() (uses VALIDATOR_DOMAIN_V2)
        let _validator_id_legacy =
            qanto_core::protocol_identity::validator_address_v2(1234, validator_pk.as_bytes())
                .expect("validator address derivation");
        crate::transaction::GLOBAL_CHAIN_ID.store(1234, std::sync::atomic::Ordering::Relaxed);
        // Register the V2 validator_id in DAG (what create_candidate_block validates
        // against)
        let dag_arc = create_test_dag_with_validator(validator_sk.clone(), validator_id_v2.clone());
        let miner_address = wallet_arc.address();

        // Satisfy validator preconditions - register V2 validator_id (what
        // create_candidate_block validates against)
        dag_arc
            .add_test_validator(validator_id_v2.clone(), 50 * crate::Q_SCALE)
            .await
            .expect("register test validator");

        // Initialize mempool and UTXOs
        let mempool_arc = Arc::new(RwLock::new(Mempool::new(300, 1024 * 1024, 1000)));
        let utxos_arc: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));

        // Seed the mempool with real, input-bearing signed transfers and track
        // the UTXOs that candidate validation must read.
        let seed_tx_count = 3usize;
        let mut seeded_ids: Vec<String> = Vec::new();
        let mut seeded_utxos = HashMap::new();
        for index in 0..seed_tx_count {
            let parent_id = format!("candidate_parent_{index}");
            let input = Input {
                tx_id: parent_id.clone(),
                output_index: 0,
            };
            let output = Output {
                // 64-char hex without 0x prefix
                address: "2222222222222222222222222222222222222222222222222222222222222222"
                    .to_string(),
                amount: 100,
                homomorphic_encrypted: HomomorphicEncrypted::default(),
            };
            let tx = crate::security_tests::create_valid_signed_tx(
                &validator_sk,
                &validator_pk,
                1234,
                vec![input],
                vec![output],
                1_000_000, // >= required fee (floor + storage for state bytes)
            )
            .await;
            let sender = tx.sender.clone();
            seeded_ids.push(tx.id.clone());
            seeded_utxos.insert(
                format!("{parent_id}_0"),
                UTXO {
                    address: sender,
                    // EXACT INVARIANT: total_input == total_output + fee
                    // (output amount 100 + the fixture fee the helper computes).
                    amount: 100 + tx.fee,
                    tx_id: parent_id,
                    output_index: 0,
                    explorer_link: String::new(),
                },
            );
            mempool_arc
                .write()
                .await
                .add_transaction(tx, &seeded_utxos, &dag_arc)
                .await
                .expect("Failed to add transaction to mempool");
        }
        *utxos_arc.write().await = seeded_utxos;

        // Create miner
        let miner_config = MinerConfig {
            address: miner_address.clone(),
            dag: dag_arc.clone(),
            target_block_time: 1000,
            use_gpu: false,
            zk_enabled: false,
            threads: 1,
            logging_config: LoggingConfig {
                level: "info".to_string(),
                enable_block_celebrations: false,
                celebration_log_level: "info".to_string(),
                celebration_throttle_per_min: Some(10),
                format: "text".to_string(),
            },
        };
        let miner = Arc::new(Miner::new(miner_config).expect("Failed to create miner"));

        // Instantiate SoloProducer (intervals are not used by candidate creation)
        let solo = SoloProducer::new(
            dag_arc.clone(),
            wallet_arc.clone(),
            mempool_arc.clone(),
            utxos_arc.clone(),
            miner.clone(),
            1,
            CancellationToken::new(),
        );

        // Create candidate block via SoloProducer's private method (accessible within
        // module tests)
        let candidate = solo
            .create_mining_candidate(&wallet_arc, &mempool_arc, &utxos_arc, &miner)
            .await
            .expect("Failed to create mining candidate");

        // Assert candidate block structure and that seeded transactions are included
        // SoloProducer now uses V2 validator_id consistently with
        // create_candidate_block validation
        assert_eq!(candidate.chain_id, 0);
        assert_eq!(candidate.validator, validator_id_v2);
        assert_eq!(candidate.miner, candidate.validator);
        assert!(!candidate.parents.is_empty());
        assert!(!candidate.transactions.is_empty());
        assert!(candidate.transactions.len() <= MAX_TRANSACTIONS_PER_BLOCK);

        let candidate_ids: HashSet<String> = candidate
            .transactions
            .iter()
            .map(|t| t.id.clone())
            .collect();
        for id in seeded_ids {
            assert!(
                candidate_ids.contains(&id),
                "Candidate missing seeded tx {id}"
            );
        }
        // Candidate should include coinbase in addition to seeded transactions
        assert!(candidate.transactions.len() > seed_tx_count);

        // Clean up storage directory
        let _ = std::fs::remove_dir_all("/tmp/test_qanto_solo_producer_unit");
    }
}
