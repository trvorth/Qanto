//! --- Qanto Node Orchestrator ---
//! v0.1.0 - Deterministic PoW Integration
//!
//! This version implements a basic node with P2P networking, consensus,
//! and transaction processing.
//!
//! - P2P Networking: Implements a basic P2P network using libp2p for peer
//!   discovery and message exchange.
//! - Consensus: Utilizes the Qanto Hybrid Consensus Engine for secure and
//!   decentralized block validation.
//! - Transaction Processing: Handles transaction creation, validation, and
//!   inclusion in blocks.
//! - Mempool: Maintains a transaction pool for pending transactions to be
//!   included in the next block.
//! - Storage: Utilizes RocksDB for persistent storage of blockchain data.
//! - GraphQL API: Exposes a GraphQL API for querying blockchain state and
//!   interacting with the node.
//! - WebSocket API: Provides a WebSocket API for real-time event subscription
//!   and interaction.
//! - Analytics Dashboard: Includes a real-time analytics dashboard for
//!   monitoring node performance and network activity.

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
use std::{
    collections::{BTreeSet, VecDeque},
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use axum::{
    body::Body,
    extract::{ConnectInfo, Path as AxumPath, Query, State, State as MiddlewareState},
    http::{
        header::{ACCEPT, CONTENT_TYPE},
        Method, Request as HttpRequest, StatusCode,
    },
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use governor::{clock::QuantaClock, state::keyed::DefaultKeyedStateStore, Quota, RateLimiter};
use libp2p::{identity, PeerId};
use nonzero_ext::nonzero;
use qanto_core::{balance_stream::BalanceBroadcaster, qanto_hash::QantoHasher};
use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    fs, signal,
    sync::{mpsc, oneshot, RwLock},
    task::{JoinError, JoinSet},
    time::timeout,
};
use tower_http::cors::{Any, CorsLayer};
use tracing::{debug, error, info, warn};

#[cfg(feature = "infinite-strata")]
use crate::infinite_strata_node::{
    DecentralizedOracleAggregator, InfiniteStrataNode, NodeConfig as IsnmNodeConfig,
    MIN_UPTIME_HEARTBEAT_SECS,
};
use crate::{
    absolute_genesis::{
        load_persisted_utxos, load_validated_genesis, persist_genesis_state,
        verify_persisted_genesis_commitment, GenesisLoaderError,
    },
    adaptive_mining::AdaptiveMiningLoop,
    analytics_dashboard::{AnalyticsDashboard, DashboardConfig},
    block_producer::DecoupledProducer,
    config::{Config, ConfigError},
    elite_mempool::EliteMempool,
    graphql_server::{create_graphql_router, GraphQLContext},
    interplanetary::HLLDConsensus,
    ipc_server::IpcServer,
    mempool::Mempool,
    miner::{Miner, MinerConfig, MiningError},
    omega::reflect_on_action,
    p2p::{P2PCommand, P2PConfig, P2PError, P2PServer},
    performance_optimizations::{OptimizedBlockBuilder, OptimizedMempool},
    persistence::has_genesis_block,
    qanto_compat::sp_core::H256,
    qanto_net::QantoNetServer,
    qanto_storage::{QantoStorage, QantoStorageError, StorageConfig},
    qantodag::{
        IndexedBridgeClaim, IndexedTransaction, QantoBlock, QantoDAG, QantoDAGError, QantoDagConfig,
    },
    resource_cleanup::ResourceCleanup,
    rpc_backend::{NodeRpcBackend, RpcTransactionUpdate},
    saga::PalletSaga,
    transaction::Transaction,
    types::UTXO,
    wallet::Wallet,
    websocket_server::{create_websocket_router, WebSocketServerState},
};

// --- Constants ---
const MAX_UTXOS: usize = 1_000_000;
const MAX_PROPOSALS: usize = 10_000;
const ADDRESS_REGEX: &str = r"^[0-9a-fA-F]{64}$";
const MAX_SYNC_AGE_SECONDS: u64 = 3600;

/// Ceiling for a single HTTP API request (readiness checklist row P1.1.5).
///
/// The API surface is administrative: it accepts transaction submission and
/// exposes node state. Before this ceiling a single slow or stuck handler
/// held its connection and task indefinitely — an unbounded resource sink
/// reachable by anyone who can reach the API port.
///
/// 30 seconds is far above any honest API call (the node's own measured
/// API latency is sub-millisecond to low-milliseconds) and comfortably above
/// the slowest legitimate operation — a state-sync or checkpoint request that
/// touches disk.
///
/// This applies to the plain HTTP API router ONLY. The WebSocket routes
/// (`/ws`) and the GraphQL subscription route (`/graphql/ws`) are long-lived
/// by design and are merged in after the API router, so they are never
/// subject to this timeout.
pub const API_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// Performance-test mode: 32 BPS target (31ms per block)
// Performance testing and default mining intervals are now configured via
// config.toml These constants have been removed as they are unused

lazy_static::lazy_static! {
    static ref ADDRESS_REGEX_COMPILED: Regex = Regex::new(ADDRESS_REGEX).expect("Invalid address regex pattern");
}

/// Represents the primary error types that can occur within the node.
#[derive(Error, Debug)]
pub enum NodeError {
    #[error("DAG error: {0}")]
    DAG(String),
    #[error("P2P error: {0}")]
    P2P(String),
    #[error("Mempool error: {0}")]
    Mempool(String),
    #[error("Configuration error: {0}")]
    Config(#[from] ConfigError),
    #[error("Wallet error: {0}")]
    Wallet(#[from] crate::wallet::WalletError),
    #[error("Mining error: {0}")]
    Mining(#[from] MiningError),
    #[error("Timeout error: {0}")]
    Timeout(String),
    #[error("Anyhow error: {0}")]
    Anyhow(#[from] anyhow::Error),
    #[error("Server execution error: {0}")]
    ServerExecution(String),
    #[error("Task join error: {0}")]
    Join(#[from] JoinError),
    #[error("P2P specific error: {0}")]
    P2PSpecific(#[from] P2PError),
    #[error("P2P Identity error: {0}")]
    P2PIdentity(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("QantoDAG error: {0}")]
    QantoDAG(#[from] QantoDAGError),
    #[error("Sync error: {0}")]
    SyncError(String),
    #[error("Database error: {0}")]
    Database(#[from] QantoStorageError),
    #[error("Node initialization error: {0}")]
    NodeInitialization(String),
    #[error("Elite mempool error: {0}")]
    EliteMempool(#[from] crate::elite_mempool::EliteMempoolError),
    #[error("Genesis loader error: {0}")]
    GenesisLoader(#[from] GenesisLoaderError),
}

impl From<NodeError> for String {
    fn from(err: NodeError) -> Self {
        err.to_string()
    }
}

// --- API Response Structs ---

/// Provides a high-level overview of the DAG's state.
#[derive(Serialize, Debug)]
struct DagInfo {
    block_count: usize,
    tip_count: usize,
    current_difficulty: u128, // Scaled by QANTO_SCALE
    target_block_time: u64,
    validator_count: usize,
    num_chains: u32,
    latest_block_timestamp: u64,
}

/// A readiness probe for external systems, indicating if the node is synced and
/// operational.
#[derive(Serialize, Debug)]
struct PublishReadiness {
    is_ready: bool,
    block_count: usize,
    utxo_count: usize,
    peer_count: usize,
    mempool_size: usize,
    is_synced: bool,
    issues: Vec<String>,
}

/// Phase 163: Physical Resource Bridge
/// Bridges digital allocations (eQNTO) to kinetic construction orders.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct KineticOrder {
    pub order_id: String,
    pub target_spire: String,
    pub resource_allocation: u64,
    pub current_state: String, // e.g., "SWARM_EN_ROUTE", "FOUNDATION_SET"
}

pub struct PhysicalResourceBridge;

impl PhysicalResourceBridge {
    pub fn trigger_kinetic_fulfillment(spire_id: &str, allocation: u64) -> KineticOrder {
        info!(
            "🦾 KINETIC: Triggering physical construction order for Spire: {}",
            spire_id
        );

        KineticOrder {
            order_id: format!("KINETIC-{}", uuid::Uuid::new_v4()),
            target_spire: spire_id.to_string(),
            resource_allocation: allocation,
            current_state: "SWARM_ACTIVATED".to_string(),
        }
    }
}

/// A simple structure for caching peer addresses to disk.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct PeerCache {
    pub peers: Vec<String>,
}

/// The main orchestrator for all node components.
pub struct Node {
    _config_path: String,
    config: Config,
    p2p_identity_keypair: identity::Keypair,
    pub dag: Arc<QantoDAG>,
    pub miner: Arc<Miner>,
    wallet: Arc<Wallet>,
    pub mempool: Arc<RwLock<Mempool>>,
    pub elite_mempool: Arc<EliteMempool>,
    pub utxos: Arc<RwLock<HashMap<String, UTXO>>>,
    pub proposals: Arc<RwLock<Vec<QantoBlock>>>,
    peer_cache_path: String,
    pub saga_pallet: Arc<PalletSaga>,
    pub analytics: Arc<AnalyticsDashboard>,
    pub optimized_block_builder: Arc<OptimizedBlockBuilder>,
    pub resource_cleanup: Arc<ResourceCleanup>,
    #[cfg(feature = "infinite-strata")]
    isnm_service: Arc<InfiniteStrataNode>,
    pub hlld: Arc<RwLock<HLLDConsensus>>,
    /// FSCP finality vote aggregator (QCP-019 Phase-1 transport): collects
    /// signature-verified validator votes per (height, block) and tracks
    /// equivocators. Inert while FSCP_ACTIVATION_HEIGHT is the sentinel.
    pub finality_aggregator: Arc<RwLock<crate::finality_gadget::FsFinalityAggregator>>,
    /// F-3 (RPC audit): when false, the GraphQL `mempool` and
    /// `pendingTransactions` resolvers return only counts — never the full
    /// list of pending transactions. Default false for privacy / anti-
    /// front-running. Operators that want to expose pending tx for explorer
    /// UIs set this to true via config.
    pub mempool_public: bool,
}

/// A type alias for the per-IP API rate limiter (QIP-013).
/// Keyed by `SocketAddr` so a single attacker cannot starve all clients.
type DirectApiRateLimiter =
    RateLimiter<SocketAddr, DefaultKeyedStateStore<SocketAddr>, QuantaClock>;

#[derive(Clone)]
struct PendingP2PBlock {
    block: QantoBlock,
    waiting_on: HashSet<String>,
    /// When the block was FIRST parked (for TTL eviction — a permanently
    /// unappliable parked block must not hold the mine-after-sync backlog
    /// hostage forever; live-caught 2026-10-17: a mutual sibling-tiebreak
    /// refusal left 2 parked blocks holding the gate for 2.5h of halted
    /// production).
    first_parked: std::time::Instant,
}

/// Owner-only mode for the on-disk P2P identity key (F-1 / P1.3.2).
#[cfg(unix)]
const P2P_IDENTITY_FILE_MODE: u32 = 0o600;

/// Write the P2P identity key to `path` with owner-only permissions.
///
/// F-1: the key is the node's private network identity. A world-readable copy
/// lets any local user impersonate the node, so the file is created with mode
/// 0600 via `OpenOptions::mode` and then explicitly `set_permissions(0o600)` —
/// the open mode only applies at creation, so the explicit call guarantees the
/// final state even if the file already existed.
///
/// A failure to *set permissions* is logged, not fatal: a running node with a
/// warning is better than a node that cannot boot. A failure to write the key
/// at all is still fatal — without it the node cannot persist its identity.
async fn write_p2p_identity_file(path: &str, key_bytes: &[u8]) -> Result<(), NodeError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::AsyncWriteExt;

        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(P2P_IDENTITY_FILE_MODE)
            .open(path)
            .await?;
        if let Err(e) = file
            .set_permissions(std::fs::Permissions::from_mode(P2P_IDENTITY_FILE_MODE))
            .await
        {
            warn!(
                "P2P identity file '{path}' could not be set to mode {:o}: {e}",
                P2P_IDENTITY_FILE_MODE
            );
        }
        file.write_all(key_bytes).await?;
        file.sync_all().await?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, key_bytes).await?;
        Ok(())
    }
}

/// Tighten an existing identity key file to 0600 when it is more open.
///
/// An upgraded node must not leave an already-written 0644 key in place. This
/// is never fatal: the outcome is logged either way so the gap stays visible.
async fn tighten_p2p_identity_permissions(p2p_identity_path: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        match fs::metadata(p2p_identity_path).await {
            Ok(meta) => {
                let mode = meta.permissions().mode() & 0o777;
                if mode & 0o077 != 0 {
                    match fs::set_permissions(
                        p2p_identity_path,
                        std::fs::Permissions::from_mode(P2P_IDENTITY_FILE_MODE),
                    )
                    .await
                    {
                        Ok(()) => info!(
                            "Tightened P2P identity file '{p2p_identity_path}' from mode {mode:o} \
                             to {:o}",
                            P2P_IDENTITY_FILE_MODE
                        ),
                        Err(e) => warn!(
                            "P2P identity file '{p2p_identity_path}' is mode {mode:o} (more open \
                             than {:o}) and could not be tightened: {e}",
                            P2P_IDENTITY_FILE_MODE
                        ),
                    }
                }
            }
            Err(e) => warn!(
                "Could not read P2P identity file '{p2p_identity_path}' metadata to verify \
                 permissions: {e}"
            ),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = p2p_identity_path;
    }
}

/// Load the libp2p identity keypair from `p2p_identity_path`, generating and
/// persisting a new Ed25519 key when the file is absent.
///
/// The key is loaded/generated exactly as before (same encoding, same
/// `PeerId` derivation); the only behaviour change is the file mode: it is
/// written 0600 and an existing file that is more open than 0600 is tightened
/// on load. A corrupt or unreadable key still fails closed via
/// [`NodeError::P2PIdentity`].
async fn load_or_generate_p2p_identity(
    p2p_identity_path: &str,
) -> Result<identity::Keypair, NodeError> {
    match fs::read(p2p_identity_path).await {
        Ok(key_bytes) => {
            info!("Loading P2P identity from file: {p2p_identity_path}");
            tighten_p2p_identity_permissions(p2p_identity_path).await;
            identity::Keypair::from_protobuf_encoding(&key_bytes).map_err(|e| {
                NodeError::P2PIdentity(format!("Failed to decode P2P identity key: {e}"))
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            info!("P2P identity key file not found at {p2p_identity_path}, generating a new one.");
            if let Some(p) = Path::new(p2p_identity_path).parent() {
                fs::create_dir_all(p).await?;
            }
            let new_key = identity::Keypair::generate_ed25519();
            let new_key_bytes = new_key.to_protobuf_encoding().map_err(|e| {
                NodeError::P2PIdentity(format!("Failed to encode P2P key: {e:?}"))
            })?;
            write_p2p_identity_file(p2p_identity_path, &new_key_bytes).await?;
            info!("New P2P identity key saved to {p2p_identity_path}");
            Ok(new_key)
        }
        Err(e) => Err(NodeError::P2PIdentity(format!(
            "Failed to read P2P identity key file '{p2p_identity_path}': {e}"
        ))),
    }
}

impl Node {
    /// Creates a new `Node` instance, initializing all sub-components.
    /// This function handles P2P identity loading/creation, DAG initialization
    /// from the database, and setting up the SAGA pallet and other
    /// services.
    pub async fn new(
        mut config: Config,
        config_path: String,
        wallet: Arc<Wallet>,
        p2p_identity_path: &str,
        peer_cache_path: String,
    ) -> Result<Self, NodeError> {
        std::panic::set_hook(Box::new(|info| {
            eprintln!("🚨 CRITICAL NODE EXCEPTION DETECTED: {}", info);
        }));

        info!("Validating configuration");
        config.validate()?;
        info!("Configuration validated successfully");
        let chain_id_val = config.chain_id.unwrap_or(1234);
        crate::transaction::GLOBAL_CHAIN_ID
            .store(chain_id_val, std::sync::atomic::Ordering::Relaxed);
        info!("Stored global chain ID: {}", chain_id_val);

        info!("Loading or generating P2P identity keypair");
        // Load or generate the libp2p identity keypair. F-1 / P1.3.2: the
        // stored key is owner-only (0600), and an existing file that is more
        // open than 0600 is tightened on load rather than left in place.
        let local_keypair = load_or_generate_p2p_identity(p2p_identity_path).await?;
        let local_peer_id = PeerId::from_public_key(&local_keypair.public());
        info!("Node Local P2P Peer ID: {local_peer_id}");
        info!("P2P identity keypair loaded/generated successfully");

        info!("Updating config with full local P2P address");
        // Update config with the full P2P address if it's not already set.
        let full_local_p2p_address = format!("{}/p2p/{}", config.p2p_address, local_peer_id);
        if config.local_full_p2p_address.as_deref() != Some(&full_local_p2p_address) {
            info!(
                "Updating config file '{config_path}' with local full P2P address: \
                 {full_local_p2p_address}"
            );
            config.local_full_p2p_address = Some(full_local_p2p_address.clone());
            config.save(&config_path)?;
            info!("Config updated and saved successfully");
        }

        info!("Validating wallet address against genesis validator");
        // Validate that the wallet address matches the genesis validator specified in
        // the config — OR one of the genesis document's additional validators
        // (multi-validator genesis). Each node in a multi-validator network owns a
        // DISTINCT wallet; every such wallet must be a genesis validator. The
        // genesis document is loaded here (before the DAG is built) so the
        // validator set is available for this check.
        let genesis_state = load_validated_genesis(&config).map_err(|err| {
            error!("Failed to load validated genesis state: {}", err);
            NodeError::GenesisLoader(err)
        })?;
        let initial_validator = wallet.validator_id().trim().to_lowercase();
        let genesis_validator_primary = config.genesis_validator.trim().to_lowercase();
        let additional_genesis_validators: Vec<String> = genesis_state
            .document
            .additional_validators
            .iter()
            .map(|entry| entry.validator_id.trim().to_lowercase())
            .collect();
        if initial_validator != genesis_validator_primary
            && !additional_genesis_validators.contains(&initial_validator)
        {
            return Err(NodeError::Config(ConfigError::Validation(
                "Wallet address does not match any genesis validator".to_string(),
            )));
        }
        info!(
            "Wallet address validated successfully (validator {} of {} genesis validators)",
            initial_validator,
            additional_genesis_validators.len() + 1
        );

        info!("Getting node keypair from wallet");

        info!("Node keypair obtained successfully");

        info!("Initializing SAGA and dependent services...");

        // Conditionally compile and initialize the Infinite Strata service.
        #[cfg(feature = "infinite-strata")]
        let isnm_service: Arc<InfiniteStrataNode> = {
            info!("[ISNM] Infinite Strata feature enabled, initializing service.");
            let isnm_config = IsnmNodeConfig::default();
            let oracle_aggregator = Arc::new(DecentralizedOracleAggregator::default());
            Arc::new(InfiniteStrataNode::new(
                isnm_config,
                oracle_aggregator,
                crate::infinite_strata_node::TestnetMode::default(),
            ))
        };

        // Initialize the SAGA pallet, injecting the ISNM service if the feature is
        // enabled.
        let saga_pallet = {
            #[cfg(feature = "infinite-strata")]
            {
                info!("Initializing PalletSaga with Infinite Strata service");
                Arc::new(PalletSaga::new(Some(isnm_service.clone())))
            }
            #[cfg(not(feature = "infinite-strata"))]
            {
                info!("Initializing PalletSaga without Infinite Strata");
                Arc::new(PalletSaga::new())
            }
        };
        info!("SAGA and dependent services initialized successfully");

        info!("Initializing QantoDAG (loading database)...");
        info!("Opening Qanto native storage");
        let storage_config = StorageConfig {
            data_dir: config.data_dir.clone().into(),
            cache_size: (config.block_cache_size_mb.unwrap_or(128) as usize) * 1024 * 1024,
            compression_enabled: true,
            encryption_enabled: true,
            max_file_size: 1024 * 1024 * 50, // 50MB max file size
            compaction_threshold: 1,         // Changed to usize
            wal_enabled: true,
            sync_writes: true,
            max_open_files: 1000,
            memtable_size: (config.write_buffer_size_mb.unwrap_or(64) as usize) * 1024 * 1024,
            write_buffer_size: (config.write_buffer_size_mb.unwrap_or(64) as usize) * 1024 * 1024,
            batch_size: 1000,    // Batch size for writes
            parallel_writers: 4, // Number of parallel writers
            enable_write_batching: true,
            enable_bloom_filters: true,
            enable_async_io: false,
            sync_interval: Duration::from_millis(100),
            compression_level: 3,
        };
        let db = QantoStorage::new(storage_config)?;
        info!("Qanto native storage opened successfully");
        // Genesis presence check to guard UTXO initialization
        let genesis_exists = has_genesis_block(&db).unwrap_or(false);
        info!("Checking for genesis marker... Found: {}", genesis_exists);
        if genesis_exists {
            info!("Existing genesis marker found in storage; skipping initial UTXO allocation.");
        } else {
            info!("No genesis marker found; initializing first-run chain state.");
        }

        // genesis_state was loaded above (before the wallet validation) so the
        // genesis validator set is available for the multi-validator check.

        if genesis_exists {
            verify_persisted_genesis_commitment(&db, &genesis_state).map_err(|err| {
                error!("Persisted genesis commitment verification failed: {}", err);
                NodeError::GenesisLoader(err)
            })?;
        }

        if !genesis_exists {
            persist_genesis_state(&db, &genesis_state).map_err(|err| {
                error!(
                    "Failed to persist native genesis allocations from '{}': {}",
                    genesis_state.path.display(),
                    err
                );
                NodeError::GenesisLoader(err)
            })?;
            info!(
                "Persisted {} genesis allocations from '{}' totaling {} base units",
                genesis_state.utxos.len(),
                genesis_state.path.display(),
                genesis_state.total_allocated_base_units
            );
        }
        info!(
            "Pinned genesis manifest {} with allocation state root {}",
            genesis_state.manifest_hash, genesis_state.allocation_state_root
        );

        info!("Configuring QantoDagConfig");
        // Configure and create the core DAG structure.
        let dag_config = QantoDagConfig {
            initial_validator,
            genesis_timestamp: genesis_state.document.genesis_timestamp,
            target_block_time: config.target_block_time,
            num_chains: config.num_chains,
            dev_fee_rate: config.dev_fee_rate.unwrap_or(100_000_000) as u128, /* Default 10%
                                                                               * (0.10 scaled by
                                                                               * 1e9) */
            additional_validators: genesis_state
                .document
                .additional_validators
                .iter()
                .map(|entry| entry.validator_id.clone())
                .collect(),
            // FSCP vote verification (QCP-019): the genesis validator set's
            // REGISTERED public keys — primary first, then additional
            // validators in document order. Votes verify against these
            // identity-bound keys, never self-reported ones.
            genesis_validator_public_keys: {
                let mut keys =
                    Vec::with_capacity(genesis_state.document.additional_validators.len() + 1);
                if let Some(pk_hex) = genesis_state
                    .document
                    .genesis_validator_public_key
                    .as_deref()
                {
                    if let Ok(bytes) = hex::decode(pk_hex) {
                        keys.push(bytes);
                    }
                }
                for entry in &genesis_state.document.additional_validators {
                    if let Ok(bytes) = hex::decode(&entry.public_key) {
                        keys.push(bytes);
                    }
                }
                keys
            },
            // The genesis block's validator identity comes from the genesis
            // document's primary validator — byte-identical genesis on every
            // node regardless of which validator wallet the node runs.
            genesis_validator_id: Some(genesis_state.document.genesis_validator.clone()),
        };
        info!("QantoDagConfig configured successfully");

        info!("Creating QantoDAG instance");
        let dag_arc = QantoDAG::new(dag_config, saga_pallet.clone(), db, config.logging.clone())?;
        // Wire the producer-side limits from config (P3.1.2/P3.1.3). Without
        // this the `tx_batch_size` and `adaptive_batch_threshold` config
        // knobs were read by the config layer and then never applied — the
        // producer always used the consensus cap and adaptive batching was
        // permanently disabled.
        dag_arc.set_producer_limits(config.tx_batch_size, config.adaptive_batch_threshold);
        info!("QantoDAG instance created successfully");
        info!("QantoDAG initialized.");

        // Initialize shared state components.
        let mempool_max_age = config.mempool_max_age_secs.unwrap_or(3600);
        let mempool_max_bytes = config.mempool_max_size_bytes.unwrap_or(1024 * 1024 * 1024); // Default 1GB
        let mempool_max_txs = config.mempool.capacity;
        let mempool = Arc::new(RwLock::new(Mempool::new(
            mempool_max_age,
            mempool_max_bytes,
            mempool_max_txs,
        )));
        let utxos = Arc::new(RwLock::new(HashMap::with_capacity(MAX_UTXOS)));
        let proposals = Arc::new(RwLock::new(Vec::with_capacity(MAX_PROPOSALS)));

        let initial_utxo_state = if genesis_exists {
            load_persisted_utxos(dag_arc.db.as_ref()).map_err(|err| {
                error!(
                    "Failed to load persisted UTXO set from native storage: {}",
                    err
                );
                NodeError::GenesisLoader(err)
            })?
        } else {
            for (address, balance) in &genesis_state.balances {
                dag_arc
                    .account_state_cache
                    .set_balance(address.clone(), *balance);
            }
            genesis_state.utxos.clone()
        };

        {
            let mut utxos_lock = utxos.write().await;
            utxos_lock.clear();
            utxos_lock.extend(initial_utxo_state);
        }
        info!(
            "In-memory UTXO state initialized from {} with {} entries",
            if genesis_exists {
                "persisted native storage"
            } else {
                "config/genesis.json"
            },
            utxos.read().await.len()
        );

        // QCP-021: restore persisted delegation totals (written atomically
        // with each applying block) into the in-memory map, then rebuild the
        // delegation-weighted leader schedule so delegated stake affects
        // leader slots immediately after a restart — the delegations map
        // otherwise starts empty (in-memory DashMap) and the schedule would
        // silently lose all delegated weight until the next block with a
        // Delegate tx.
        {
            let restored = crate::delegation::load_persisted_delegations(dag_arc.db.as_ref())
                .map_err(|e| {
                    NodeError::GenesisLoader(GenesisLoaderError::InconsistentStorage(format!(
                        "delegation restore failed: {e}"
                    )))
                })?;
            if !restored.is_empty() {
                let count = restored.len();
                for ((delegator, validator), total) in restored {
                    dag_arc.delegations.insert((delegator, validator), total);
                }
                dag_arc.rebuild_validator_schedule();
                info!(
                    "Restored {count} persisted delegation(s) and rebuilt the validator schedule"
                );
            }
        }

        // QCP-023 Phase-1: rebuild the saga governance state by replaying the
        // persisted raw governance txs in (height, index) order through the
        // SAME handlers the live apply path uses — no duplicated rebuild
        // logic, so restored and live state cannot diverge. The governance
        // map is ADVISORY (never consensus-visible), so a replay failure is
        // logged and skipped rather than fatal to startup.
        match crate::governance_tx::load_persisted_governance_txs(dag_arc.db.as_ref()) {
            Ok(governance_txs) if !governance_txs.is_empty() => {
                let total = governance_txs.len();
                let mut replayed = 0usize;
                let mut failed = 0usize;
                for (gov_height, gov_index, gov_tx) in governance_txs {
                    let replay_result = match gov_tx.transaction_kind {
                        crate::transaction::TransactionKind::Proposal => {
                            dag_arc.process_proposal(&gov_tx).await
                        }
                        crate::transaction::TransactionKind::Vote => {
                            dag_arc.process_vote(&gov_tx).await
                        }
                        _ => Ok(()),
                    };
                    match replay_result {
                        Ok(()) => replayed += 1,
                        Err(replay_error) => {
                            failed += 1;
                            warn!(
                                height = gov_height,
                                index = gov_index,
                                tx_id = %gov_tx.id,
                                error = %replay_error,
                                "governance replay: handler failed (skipped)"
                            );
                        }
                    }
                }
                info!(
                    total, replayed, failed,
                    "Restored governance state from persisted tx replay"
                );
            }
            Ok(_) => {}
            Err(governance_scan_error) => warn!(
                "governance restore scan failed (advisory state only): {governance_scan_error}"
            ),
        }

        // BUILD FIX (E0560): Remove `difficulty_hex` and `num_chains` from MinerConfig.
        // These are no longer needed as the difficulty is determined dynamically from
        // the block template.
        let miner_config = MinerConfig {
            address: wallet.address(),
            dag: dag_arc.clone(),
            target_block_time: config.target_block_time,
            use_gpu: config.use_gpu,
            zk_enabled: config.zk_enabled,
            threads: config.mining_threads,
            logging_config: config.logging.clone(),
        };
        let miner_instance = Miner::new(miner_config)?;
        let miner = Arc::new(miner_instance);

        // Initialize analytics dashboard with default configuration
        let analytics_config = DashboardConfig::default();
        let analytics = Arc::new(AnalyticsDashboard::new(analytics_config));

        // Initialize OptimizedBlockBuilder for high-performance block creation
        let optimized_mempool = OptimizedMempool::new(10_000_000, 3600); // 10MB, 1 hour TTL
        let optimized_block_builder = Arc::new(OptimizedBlockBuilder::new(optimized_mempool));

        // Initialize elite mempool for ultra-high performance (10M+ TPS)
        let elite_mempool = Arc::new(EliteMempool::new(
            1_000_000,          // max_transactions
            1024 * 1024 * 1024, // max_size_bytes (1GB)
            num_cpus::get(),    // shard_count
            num_cpus::get(),    // worker_count
        )?);

        // Initialize ResourceCleanup for graceful shutdown with timeout and task
        // abortion
        let resource_cleanup = Arc::new(ResourceCleanup::new(Duration::from_secs(30)));

        // Phase 165: Initialize Interplanetary HLLD Consensus
        let hlld = Arc::new(RwLock::new(HLLDConsensus::new()));

        Ok(Self {
            _config_path: config_path,
            config: config.clone(),
            p2p_identity_keypair: local_keypair,
            dag: dag_arc,
            miner,
            wallet,
            mempool,
            elite_mempool,
            utxos,
            proposals,
            peer_cache_path,
            saga_pallet,
            analytics,
            optimized_block_builder,
            resource_cleanup,
            // F-3 (RPC audit): mempool leaks opt-in. Default false.
            mempool_public: false,
            #[cfg(feature = "infinite-strata")]
            isnm_service,
            hlld,
            finality_aggregator: Arc::new(RwLock::new(
                crate::finality_gadget::FsFinalityAggregator::new(),
            )),
        })
    }

    /// Starts all node services and enters the main event loop.
    /// This function spawns tasks for the P2P server, API server, miner (if in
    /// solo mode), and the core command processing loop. It gracefully
    /// handles shutdown on Ctrl+C.
    pub async fn start(&self) -> Result<(), NodeError> {
        // FAIL-CLOSED STARTUP GATE (NET-001-A).
        //
        // The HMAC secret authenticates every P2P message. Validating it here — before
        // any service is spawned — makes a misconfiguration abort node startup with a
        // clear error.
        //
        // This check is deliberately NOT left solely to `P2PServer::new()`: that call
        // site sits inside an unbounded retry loop which converts the error into a
        // `warn!` and retries forever, leaving the node running but silently unable to
        // join the network. Validating at the top of `start()` turns that
        // fail-degraded behaviour into genuine fail-closed behaviour.
        //
        // Do not remove this call without replacing it with an equivalent pre-spawn
        // gate; `p2p::tests::hmac_secret_gate_is_wired_into_node_startup`
        // asserts it is present.
        crate::p2p::NetworkMessage::ensure_hmac_secret_configured()?;

        // Create a channel for passing commands between the P2P layer and the core
        // logic.
        let (tx_from_p2p, mut rx_p2p_commands) = mpsc::channel::<P2PCommand>(100);
        let (tx_to_p2p, rx_to_p2p) = mpsc::channel::<P2PCommand>(100);
        let (external_block_tx, external_block_rx) = mpsc::channel::<()>(100);
        let (tx_event_sender, _) = tokio::sync::broadcast::channel::<RpcTransactionUpdate>(4000);
        let mut join_set: JoinSet<Result<(), anyhow::Error>> = JoinSet::new();

        // Keep the legacy standalone p2p_mesh disabled by default.
        // The canonical `P2PServer` already owns discovery + transport, and the extra
        // mesh spawned a second libp2p identity that polluted `connected_peers()`.
        if std::env::var("QANTO_ENABLE_LEGACY_P2P_MESH")
            .ok()
            .as_deref()
            == Some("1")
        {
            tokio::spawn(async {
                if let Err(e) = crate::p2p_mesh::initialize_p2p_mesh().await {
                    error!("Failed to initialize legacy P2P mesh: {}", e);
                }
            });
        } else {
            info!("Legacy standalone p2p_mesh disabled; using canonical P2PServer only");
        }

        // Get the cancellation token from resource cleanup system
        let shutdown_token = self.resource_cleanup.get_cancellation_token();

        // Pruned-node honesty warning (readiness rows P2.1.1/P2.1.3).
        //
        // When an operator disables archival mode and configures a nonzero
        // prune depth, the node becomes a PRUNED node: it reclaims block bytes
        // below the threshold and can no longer independently validate deep
        // history, relying on state sync instead. This is a deliberate
        // operator choice, but it must not happen silently.
        if !self.config.pruning.archive_mode && self.config.pruning.prune_depth > 0 {
            warn!(
                "PRUNED NODE MODE: archive_mode=false with prune_depth={} — this node cannot \
                 independently validate deep history and must rely on state sync. Archival nodes \
                 keep archive_mode=true (the default).",
                self.config.pruning.prune_depth
            );
        }

        // Register runtime shutdown hooks
        let resource_cleanup_clone = self.resource_cleanup.clone();
        let _ = self
            .resource_cleanup
            .register_runtime_hook(Box::new(move |_token| {
                let cleanup = resource_cleanup_clone.clone();
                tokio::spawn(async move {
                    info!("Executing node shutdown sequence...");
                    // Cancel all managed tasks
                    cleanup.cancel_all_tasks().await.unwrap_or_else(|e| {
                        error!("Failed to cancel all tasks during shutdown: {}", e);
                    });
                    info!("Node shutdown sequence completed");
                    Ok(())
                })
            }))
            .await;

        // If the 'infinite-strata' feature is enabled, spawn its periodic task.
        #[cfg(feature = "infinite-strata")]
        {
            info!("[ISNM] Spawning periodic cloud presence check task.");
            let isnm_service_clone = self.isnm_service.clone();
            let _task_handle = join_set.spawn(async move {
                // Initial delay to allow the node to stabilize.
                tokio::time::sleep(Duration::from_secs(10)).await;
                let mut interval =
                    tokio::time::interval(Duration::from_secs(MIN_UPTIME_HEARTBEAT_SECS));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                loop {
                    interval.tick().await;
                    debug!("[ISNM] Running periodic cloud presence check...");
                    if let Err(e) = isnm_service_clone.run_periodic_check().await {
                        warn!("[ISNM] Periodic check failed: {}", e);
                    }

                    // FIX: Removed the redundant, direct call to
                    // perform_quantum_state_verification.
                    // The `run_periodic_check` function already handles this
                    // internally. Calling it
                    // twice was causing unnecessary CPU load and stalling the
                    // miner.
                }
                Ok(())
            });

            // Register the task with resource cleanup
            self.resource_cleanup
                .register_task(|_token| async move {
                    // Note: task_handle is an AbortHandle, not awaitable
                    // The task will be aborted when the cancellation token is triggered
                    Ok(())
                })
                .await?;
        }

        // Phase 1: Start IPC Server for lightweight real-time state channel
        {
            let dag_clone = self.dag.clone();
            let ipc_config = self.config.clone();
            join_set.spawn(async move {
                IpcServer::start(dag_clone, ipc_config).await;
                Ok(())
            });
        }

        // --- Periodic QantoStorage Checkpoint Task (every 10 minutes) ---
        {
            let db_clone = self.dag.db.clone();
            let data_dir = self.config.data_dir.clone();
            let shutdown_clone = shutdown_token.clone();
            join_set.spawn(async move {
                let checkpoint_interval = Duration::from_secs(600); // 10 minutes
                let max_checkpoints: usize = 2;

                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown_clone.cancelled() => {
                            // Checkpoint on graceful shutdown. NOTE: shutdown
                            // checkpoints share the SAME rotation as periodic
                            // ones (below) — previously they were never pruned,
                            // leaking a ~5GB directory per graceful shutdown
                            // (163 dirs / 88GB observed on a 3-week-old test
                            // node). All checkpoint kinds now rotate together.
                            let checkpoint_dir = std::path::Path::new(&data_dir)
                                .join(format!("checkpoint_shutdown_{}",
                                    std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs()));
                            match db_clone.create_checkpoint(&checkpoint_dir) {
                                Ok(()) => {
                                    info!("✅ Shutdown checkpoint created at {:?}", checkpoint_dir);
                                    rotate_checkpoints(&data_dir, max_checkpoints);
                                }
                                Err(e) => warn!("⚠️ Shutdown checkpoint failed: {}", e),
                            }
                            break;
                        }
                        _ = tokio::time::sleep(checkpoint_interval) => {
                            let timestamp = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs();
                            let checkpoint_dir = std::path::Path::new(&data_dir)
                                .join(format!("checkpoint_{}", timestamp));

                            match db_clone.create_checkpoint(&checkpoint_dir) {
                                Ok(()) => {
                                    info!("✅ Periodic checkpoint created at {:?}", checkpoint_dir);
                                    rotate_checkpoints(&data_dir, max_checkpoints);
                                }
                                Err(e) => warn!("⚠️ Periodic checkpoint failed: {}", e),
                            }
                        }
                    }
                }
                Ok(())
            });
        }

        // --- Periodic Block Pruning Task (P2.1.1/P2.1.3) ---
        //
        // Reclaims block bytes below the configured prune depth so storage
        // growth is bounded on pruned nodes. Archival nodes (the default) never
        // prune. The task is not spawned at all when pruning is disabled, and
        // it does NOT prune during shutdown.
        if !self.config.pruning.archive_mode && self.config.pruning.prune_depth > 0 {
            let dag_clone = self.dag.clone();
            let prune_depth = self.config.pruning.prune_depth;
            let pruning_interval_secs = self.config.pruning.pruning_interval_secs;
            let data_dir = self.config.data_dir.clone();
            let shutdown_clone = shutdown_token.clone();
            join_set.spawn(async move {
                let interval = Duration::from_secs(pruning_interval_secs);
                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown_clone.cancelled() => {
                            // No pruning on the shutdown path.
                            break;
                        }
                        _ = tokio::time::sleep(interval) => {
                            match dag_clone.prune_old_blocks(prune_depth).await {
                                Ok(pruned) => {
                                    // Report data-dir size so operators can watch
                                    // storage growth. (No dedicated metrics gauge
                                    // exists with a clean hook in this crate, so
                                    // the size is logged here instead — see the
                                    // implementation notes.)
                                    let data_dir_size = compute_dir_size_bytes(
                                        std::path::Path::new(&data_dir),
                                    );
                                    info!(
                                        "Pruning cycle complete: pruned {} old blocks; \
                                         data dir size = {} bytes",
                                        pruned, data_dir_size
                                    );
                                }
                                Err(e) => {
                                    warn!("Periodic block pruning failed: {}", e);
                                }
                            }
                        }
                    }
                }
                Ok(())
            });
        }

        // --- Core Command Processor Task ---
        // This task is the heart of the node, processing incoming P2P commands.
        // Mine-after-sync gate: the command processor (block processor) bumps
        // this when sync blocks park; the block creator (separate task,
        // created later with a clone of this OnceLock) pauses mining while
        // nonzero. Declared here so BOTH closures capture it.
        let sync_backlog_cell = std::sync::Arc::new(std::sync::OnceLock::<
            std::sync::Arc<std::sync::atomic::AtomicU64>,
        >::new());
        let sync_backlog_cell_for_miner = sync_backlog_cell.clone();
        // Fork-strike counter (same OnceLock pattern): the block processor
        // counts CONSECUTIVE structural refusals of inbound P2P blocks
        // (multi-tip states, containment parent-count violations — genuine
        // divergence evidence) and re-gates the block creator at the
        // threshold so a node in a pathological state re-syncs onto the
        // peer chain. Benign stale-tip races ("State parent X is not
        // current tip Y") are NOT struck: fork choice (QCP-022) already
        // adjudicated those blocks deterministic losers, and counting them
        // caused a self-sustaining churn loop (live-measured 2026-10-19:
        // every node ~22 re-gates / 2h17m from benign parallel production,
        // blocking rate 20-40/min vs the 60/min target). The counter is
        // reset whenever a peer block is accepted, so it measures true
        // consecutive refusals. Join-time safety is independently covered
        // by the startup mine-gate seed, the catch-up lag gate, and the
        // peer-advanced fork-choice override.
        let fork_strikes_cell = std::sync::Arc::new(std::sync::OnceLock::<
            std::sync::Arc<std::sync::atomic::AtomicU64>,
        >::new());
        let command_processor_task = {
            let dag_clone = self.dag.clone();
            let mempool_clone = self.mempool.clone();
            let utxos_clone = self.utxos.clone();
            let p2p_tx_clone = tx_to_p2p.clone();
            let saga_clone = self.saga_pallet.clone();
            let mempool_batch_size = self.config.mempool_batch_size.unwrap_or(40000);
            let external_block_tx_clone = external_block_tx.clone();
            let tx_event_sender_clone = tx_event_sender.clone();
            // FSCP vote aggregator (QCP-019): per-node verified-vote state.
            // Only actively used while fscp_active_at(height) — inert at the
            // sentinel activation height.
            let finality_aggregator_clone = self.finality_aggregator.clone();
            let mut pending_p2p_blocks: HashMap<String, PendingP2PBlock> = HashMap::new();
            let mut pending_children_by_parent: HashMap<String, HashSet<String>> = HashMap::new();
            // QCP-022 FULL-CHAIN-FLOOD ONE-SHOT: (requester, tip) -> last
            // full-chain fallback serve. A divergent peer re-requesting the
            // same frozen tip every 45s previously re-flooded the whole chain
            // (374 chunks) every round — a self-DoS that drew rate penalties
            // onto the SERVER and halted the network (live-caught: B
            // penalized A for serving C's stuck fork, then ignored A's block
            // gossip). One serve per (peer, tip) per window; re-serve after
            // the window so a joiner whose first serve was lossy can retry
            // (the serve_round nonce makes re-served chunks redeliverable).
            let mut last_full_chain_serve: HashMap<(String, String, u64), std::time::Instant> =
                HashMap::new();
            const FULL_CHAIN_SERVE_WINDOW_SECS: u64 = 90;
            // FORK-RACE PREVENTION (QCP-022 prep, live-caught 2026-10-14): the
            // mine-after-sync gate must NOT release on an EMPTY sync round
            // (a caught-up ack from a peer at the same height proves
            // connectivity, not chain knowledge — releasing on it let every
            // fresh node mine its own height-1 block simultaneously, the
            // genesis race behind 4 live containment wedges). The gate now
            // releases only after a round that APPLIED >= 1 peer block, or
            // after this many consecutive all-empty rounds (anchor-node
            // self-release so a lone first node still mines).
            let mut consecutive_empty_sync_rounds: u32 = 0;
            // Anchor self-release wall-clock floor: sync "rounds" are not
            // uniformly spaced — a fresh joiner consumes a burst of stray
            // topic-broadcast caught-up acks within its first seconds
            // (live-caught 2026-10-14: node C counted 3 empty rounds 6s
            // after launch, self-released mid-catch-up, mined its own
            // 241/242, and containment-wedged itself). A TRUE anchor (no
            // chain anywhere) waits out this floor; a joiner that is being
            // served always releases earlier via the applied path.
            let node_sync_started_at = std::time::Instant::now();
            const ANCHOR_SELF_RELEASE_FLOOR_SECS: u64 = 135;

            async move {
                while let Some(command) = rx_p2p_commands.recv().await {
                    match command {
                        P2PCommand::BroadcastBlock(block) => {
                            let mut ready_queue = VecDeque::from([block]);
                            while let Some(block) = ready_queue.pop_front() {
                                info!("\n{}", block);
                                debug!(
                                    "P2P received BroadcastBlock command for block {}",
                                    block.id
                                );

                                let finalized_before: HashSet<String> = dag_clone
                                    .finalized_blocks
                                    .iter()
                                    .map(|entry| entry.key().clone())
                                    .collect();
                                let add_result = dag_clone
                                    .add_block(block.clone(), &utxos_clone, None, None)
                                    .await;

                                match add_result {
                                    Ok(true) => {
                                        Self::remove_pending_p2p_block(
                                            &mut pending_p2p_blocks,
                                            &mut pending_children_by_parent,
                                            &block.id,
                                        );
                                        info!(
                                            "✅ Block {} successfully added to DAG via P2P",
                                            block.id
                                        );
                                        // Accepted a peer block — this node is on the peer
                                        // chain. Reset the fork-strike counter so it measures
                                        // strictly consecutive refusals (its comment's intent).
                                        if let Some(strikes) = fork_strikes_cell.get() {
                                            strikes.store(0, std::sync::atomic::Ordering::Relaxed);
                                        }
                                        // Relay newly accepted remote blocks through the canonical
                                        // P2P server so bootstrap-only topologies can fan them out
                                        // beyond the first receiving peer.
                                        if let Err(e) = p2p_tx_clone
                                            .send(P2PCommand::BroadcastBlock(block.clone()))
                                            .await
                                        {
                                            warn!(
                                                "Failed to relay accepted P2P block {} back to \
                                                 network: {}",
                                                block.id, e
                                            );
                                        } else {
                                            info!(
                                                "Relayed accepted P2P block {} back through \
                                                 canonical P2P",
                                                block.id
                                            );
                                        }
                                        let _ = external_block_tx_clone.try_send(());
                                        // Remove transactions from mempool after successful P2P
                                        // block addition
                                        {
                                            let mempool_guard = mempool_clone.read().await;
                                            mempool_guard
                                                .remove_transactions(&block.transactions)
                                                .await;
                                            info!(
                                                "P2P BLOCK PROCESSOR: Removed {} transactions \
                                                 from mempool for block {}",
                                                block.transactions.len(),
                                                block.id
                                            );

                                            // Sweep mempool for any remaining transactions that
                                            // reference
                                            // UTXOs consumed by this block.
                                            let mut spent_utxo_ids = HashSet::new();
                                            for tx in &block.transactions {
                                                for input in &tx.inputs {
                                                    spent_utxo_ids.insert(format!(
                                                        "{}_{}",
                                                        input.tx_id, input.output_index
                                                    ));
                                                }
                                            }
                                            let evicted = mempool_guard
                                                .evict_transactions_spending_utxos(&spent_utxo_ids)
                                                .await;
                                            if evicted > 0 {
                                                info!(
                                                    "P2P BLOCK PROCESSOR: Evicted {} conflicting \
                                                     transactions (spent-UTXO sweep) for block {}",
                                                    evicted, block.id
                                                );
                                            }
                                        }
                                        for tx in &block.transactions {
                                            let _ = tx_event_sender_clone.send(
                                                RpcTransactionUpdate::Confirmed {
                                                    tx: tx.clone(),
                                                    block_id: block.id.clone(),
                                                    block_height: block.height,
                                                    block_timestamp: block.timestamp,
                                                },
                                            );
                                        }
                                        debug!(
                                            "Running periodic maintenance after adding new block."
                                        );
                                        dag_clone
                                            .run_periodic_maintenance(mempool_batch_size)
                                            .await;
                                        let finalized_after: HashSet<String> = dag_clone
                                            .finalized_blocks
                                            .iter()
                                            .map(|entry| entry.key().clone())
                                            .collect();
                                        for block_id in
                                            finalized_after.difference(&finalized_before)
                                        {
                                            if let Some(finalized_block) =
                                                dag_clone.get_block(block_id).await
                                            {
                                                for tx in &finalized_block.transactions {
                                                    let _ = tx_event_sender_clone.send(
                                                        RpcTransactionUpdate::Finalized {
                                                            tx: tx.clone(),
                                                            block_id: finalized_block.id.clone(),
                                                            block_height: finalized_block.height,
                                                            block_timestamp: finalized_block
                                                                .timestamp,
                                                        },
                                                    );
                                                }
                                            }
                                        }

                                        let mut ready_children =
                                            Self::collect_ready_pending_p2p_blocks(
                                                &block.id,
                                                &dag_clone,
                                                &mut pending_p2p_blocks,
                                                &mut pending_children_by_parent,
                                            )
                                            .await;
                                        if !ready_children.is_empty() {
                                            ready_children.sort_by(|left, right| {
                                                left.height.cmp(&right.height).then_with(|| {
                                                    left.timestamp.cmp(&right.timestamp)
                                                })
                                            });
                                            info!(
                                                "Replaying {} pending P2P child blocks after \
                                                 accepting parent {}",
                                                ready_children.len(),
                                                block.id
                                            );
                                            ready_queue.extend(ready_children);
                                        }
                                    }
                                    Ok(false) => {
                                        warn!(
                                            "⚠️ Block {} was not added to DAG (already exists or \
                                             rejected)",
                                            block.id
                                        );
                                        let mut ready_children =
                                            Self::collect_ready_pending_p2p_blocks(
                                                &block.id,
                                                &dag_clone,
                                                &mut pending_p2p_blocks,
                                                &mut pending_children_by_parent,
                                            )
                                            .await;
                                        if !ready_children.is_empty() {
                                            ready_children.sort_by(|left, right| {
                                                left.height.cmp(&right.height).then_with(|| {
                                                    left.timestamp.cmp(&right.timestamp)
                                                })
                                            });
                                            ready_queue.extend(ready_children);
                                        }
                                    }
                                    Err(QantoDAGError::InvalidParent(details)) => {
                                        let missing_parents =
                                            Self::collect_missing_parent_ids(&block, &dag_clone)
                                                .await;
                                        if missing_parents.is_empty() {
                                            // Parent already known but the block was refused.
                                            // Distinguish the two refusal classes:
                                            //
                                            // 1. "State parent X is not current tip Y" — the
                                            //    block's parent exists locally but the tip moved
                                            //    before the block arrived, and fork choice
                                            //    (QCP-022) adjudicated the arriving block a
                                            //    deterministic loser. This is NORMAL parallel
                                            //    production in a symmetric fleet (1s tick,
                                            //    propagation latency), not fork evidence. Striking
                                            //    on it caused the synchronized re-gate churn loop
                                            //    (live-measured 2026-10-19); the real solo-fork
                                            //    scenarios are covered by the startup mine-gate
                                            //    seed, the catch-up lag gate, and the peer-advanced
                                            //    override. No strike; clear residual strikes so the
                                            //    counter stays consecutive.
                                            //
                                            // 2. Structural refusals (multi-tip state, containment
                                            //    parent-count violations, …) — genuine divergence
                                            //    evidence: strike as before, re-gating at the
                                            //    threshold.
                                            if details.contains("not current tip") {
                                                if let Some(strikes) = fork_strikes_cell.get() {
                                                    strikes.store(
                                                        0,
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    );
                                                }
                                                warn!(
                                                    "Stale-tip race lost (fork choice \
                                                     adjudicated, no strike): block {} — {}",
                                                    block.id, details
                                                );
                                            } else {
                                                let strikes = fork_strikes_cell.get_or_init(|| {
                                                    Arc::new(std::sync::atomic::AtomicU64::new(0))
                                                });
                                                let n = strikes.fetch_add(
                                                    1,
                                                    std::sync::atomic::Ordering::Relaxed,
                                                ) + 1;
                                                const FORK_REGATE_STRIKES: u64 = 10;
                                                if n >= FORK_REGATE_STRIKES {
                                                    if let Some(backlog) = sync_backlog_cell.get() {
                                                        backlog.fetch_add(
                                                            1,
                                                            std::sync::atomic::Ordering::Relaxed,
                                                        );
                                                    }
                                                    strikes.store(
                                                        0,
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    );
                                                    error!(
                                                        "Fork detected: {} consecutive structural \
                                                         rejections — mining re-gated, waiting \
                                                         for peer-chain sync",
                                                        n
                                                    );
                                                } else {
                                                    warn!("Fork strike {n}: {}", details);
                                                }
                                            }
                                            error!(
                                                "❌ Block {} failed validation or processing: {}",
                                                block.id, details
                                            );
                                        } else {
                                            let block_id = block.id.clone();
                                            let block_height = block.height;
                                            Self::index_pending_p2p_block(
                                                &mut pending_p2p_blocks,
                                                &mut pending_children_by_parent,
                                                block,
                                                missing_parents.clone(),
                                            );
                                            warn!(
                                                "Queued inbound P2P block {} at height {} pending \
                                                 parents {:?}",
                                                block_id, block_height, missing_parents
                                            );
                                        }
                                    }
                                    Err(e) => {
                                        error!(
                                            "❌ Block {} failed validation or processing: {}",
                                            block.id, e
                                        );
                                    }
                                }
                            }
                        }
                        P2PCommand::BroadcastTransaction(tx) => {
                            debug!("Command processor received transaction {}", tx.id);
                            let mempool_reader = mempool_clone.read().await;
                            let utxos_reader = utxos_clone.read().await;
                            if let Err(e) = mempool_reader
                                .add_transaction(tx.clone(), &utxos_reader, &dag_clone)
                                .await
                            {
                                warn!("Failed to add transaction to mempool: {}", e);
                            } else {
                                let _ = tx_event_sender_clone
                                    .send(RpcTransactionUpdate::Mempool { tx });
                            }
                        }
                        P2PCommand::BroadcastTransactionBatch(txs) => {
                            debug!(
                                "Command processor received transaction batch: {} txs",
                                txs.len()
                            );
                            let txs_for_events = txs.clone();
                            let mempool_reader = mempool_clone.read().await;
                            let utxos_reader = utxos_clone.read().await;
                            let (accepted, rejected) = mempool_reader
                                .add_transaction_batch(txs, &utxos_reader, &dag_clone)
                                .await;
                            let accepted_ids: HashSet<String> = accepted.into_iter().collect();
                            for tx in txs_for_events
                                .into_iter()
                                .filter(|tx| accepted_ids.contains(&tx.id))
                            {
                                let _ = tx_event_sender_clone
                                    .send(RpcTransactionUpdate::Mempool { tx });
                            }
                            for (id, err) in rejected {
                                warn!("Failed to add transaction {} to mempool: {}", id, err);
                            }
                        }
                        P2PCommand::SyncResponse { blocks, utxos } => {
                            info!(
                                "Received state sync response with {} blocks and {} UTXOs.",
                                blocks.len(),
                                utxos.len()
                            );
                            // A peer-supplied snapshot has no authenticated state root or
                            // finalized checkpoint today. Never merge those UTXOs into live
                            // consensus state. The sequentially validated blocks below must
                            // derive every accepted UTXO from the existing local state.
                            warn!(
                                "Discarding {} unverified peer-supplied UTXOs; authenticated \
                                 snapshot sync is disabled",
                                utxos.len()
                            );
                            // Route sync blocks through the SAME pending-parents machinery
                            // as live P2P blocks (this is the same task loop): a block
                            // whose parents are not yet local (chunk boundary, parent in
                            // a later chunk) is PARKED and added when the parent arrives.
                            // Topological sort only orders the subset that is currently
                            // applicable; blocks with missing local parents are parked,
                            // never discarded.
                            let (applicable, parked_blocks) =
                                Self::partition_applicable_sync_blocks(blocks, &dag_clone).await;
                            let parked_total = parked_blocks.len();
                            // Bump the mine-after-sync gate: parked sync blocks are an
                            // unapplied backlog; the block creator pauses mining while
                            // it is nonzero.
                            if !parked_blocks.is_empty() {
                                if let Some(backlog) = sync_backlog_cell.get() {
                                    backlog.fetch_add(
                                        parked_blocks.len() as u64,
                                        std::sync::atomic::Ordering::Relaxed,
                                    );
                                }
                                // INDEX the parked blocks into the pending-parents
                                // machinery (same maps live P2P blocks use): each parked
                                // block is filed under its missing parents and added when
                                // its parent's chunk commits. Counting alone DROPS them.
                                for b in parked_blocks {
                                    let missing =
                                        Self::collect_missing_parent_ids(&b, &dag_clone).await;
                                    if !missing.is_empty() {
                                        Self::index_pending_p2p_block(
                                            &mut pending_p2p_blocks,
                                            &mut pending_children_by_parent,
                                            b,
                                            missing,
                                        );
                                    } else if let Some(backlog) = sync_backlog_cell.get() {
                                        backlog
                                            .fetch_update(
                                                std::sync::atomic::Ordering::Relaxed,
                                                std::sync::atomic::Ordering::Relaxed,
                                                |n| if n > 0 { Some(n - 1) } else { None },
                                            )
                                            .ok();
                                    }
                                }
                            }
                            match Self::topological_sort_blocks(applicable, &dag_clone).await {
                                Ok(sorted_blocks) => {
                                    let mut added_count = 0;
                                    let mut failed_count = 0;
                                    for b in sorted_blocks {
                                        let committed_parent = Self::last_committed_id(&b);
                                        // SIBLING-TIEBREAK BLINDNESS CURE
                                        // (live-caught 2026-10-17): a block
                                        // whose parent is a DAG NON-tip may
                                        // be a sibling that lost the id/view
                                        // tiebreak while the network built
                                        // deeper on ITS branch — depth only
                                        // visible through the PARKED set.
                                        // Give the choice that depth BEFORE
                                        // add_block's internal (park-blind)
                                        // evaluation refuses it.
                                        if let Some(first_parent) = b.parents.first() {
                                            let parent_in_dag =
                                                dag_clone.blocks.contains_key(first_parent);
                                            let is_tip = dag_clone
                                                .tips
                                                .get(&b.chain_id)
                                                .map(|t| t.len() == 1 && t.contains(first_parent))
                                                .unwrap_or(false);
                                            if parent_in_dag && !is_tip {
                                                let extra = Self::parked_descendant_depth(
                                                    &pending_children_by_parent,
                                                    &b.id,
                                                );
                                                if extra > 0 {
                                                    match dag_clone
                                                        .try_fork_choice_with_parked_depth(
                                                            &b,
                                                            &utxos_clone,
                                                            extra,
                                                        )
                                                        .await
                                                    {
                                                        Ok(true) => info!(
                                                            "FORK_CHOICE adopted the arriving \
                                                             branch with {extra} parked \
                                                             descendant(s) — remote depth visible \
                                                             through parking"
                                                        ),
                                                        Ok(false) => {}
                                                        Err(e) => {
                                                            warn!("deep fork choice failed: {e}")
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        match dag_clone.add_block(b, &utxos_clone, None, None).await
                                        {
                                            Ok(true) => {
                                                added_count += 1;
                                                // The committed block may unlock parked
                                                // children from this or earlier chunks.
                                                let mut ready_children =
                                                    Self::collect_ready_pending_p2p_blocks(
                                                        &committed_parent,
                                                        &dag_clone,
                                                        &mut pending_p2p_blocks,
                                                        &mut pending_children_by_parent,
                                                    )
                                                    .await;
                                                if !ready_children.is_empty() {
                                                    ready_children.sort_by_key(|l| l.height);
                                                    for child in ready_children {
                                                        match dag_clone
                                                            .add_block(
                                                                child,
                                                                &utxos_clone,
                                                                None,
                                                                None,
                                                            )
                                                            .await
                                                        {
                                                            Ok(true) => added_count += 1,
                                                            _ => failed_count += 1,
                                                        }
                                                    }
                                                }
                                                // Drain the mine-after-sync gate for every
                                                // parked block this chunk unlocked.
                                                if let Some(backlog) = sync_backlog_cell.get() {
                                                    backlog
                                                        .fetch_update(
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            |n| {
                                                                if n > 0 {
                                                                    Some(n - 1)
                                                                } else {
                                                                    None
                                                                }
                                                            },
                                                        )
                                                        .ok();
                                                }
                                            }
                                            Ok(false) => { /* block already exists */ }
                                            Err(e) => {
                                                warn!(
                                                    "Failed to add block from sync response: {}",
                                                    e
                                                );
                                                failed_count += 1;
                                            }
                                        }
                                    }
                                    info!(
                                        "Block sync complete. Added: {}, Failed: {}, Parked: {}.",
                                        added_count,
                                        failed_count,
                                        parked_total + pending_p2p_blocks.len()
                                    );
                                    // Release the mine-after-sync gate when the sync
                                    // round completed cleanly: nothing parked and
                                    // nothing failed means the node has seen the
                                    // peer's chain state (or there was nothing new)
                                    // — mining may resume. Without this, the +1
                                    // startup seed never drains and a peer-configured
                                    // node never mines (observed live).
                                    if parked_total > 0
                                        || !pending_p2p_blocks.is_empty()
                                        || failed_count > 0
                                    {
                                        // Chain activity this round (parking or
                                        // failures): an in-progress catch-up is
                                        // NOT an empty-round sequence.
                                        consecutive_empty_sync_rounds = 0;
                                    }
                                    if parked_total == 0
                                        && pending_p2p_blocks.is_empty()
                                        && failed_count == 0
                                    {
                                        if added_count > 0 {
                                            // A block from a peer actually APPLIED:
                                            // this node has real peer chain state.
                                            consecutive_empty_sync_rounds = 0;
                                            if let Some(backlog) = sync_backlog_cell.get() {
                                                backlog
                                                    .fetch_update(
                                                        std::sync::atomic::Ordering::Relaxed,
                                                        std::sync::atomic::Ordering::Relaxed,
                                                        |n| if n > 0 { Some(n - 1) } else { None },
                                                    )
                                                    .ok();
                                                info!(
                                                    "Sync round applied {added_count} peer \
                                                     block(s) — mining gate released"
                                                );
                                            }
                                        } else {
                                            // Empty round (caught-up ack or all
                                            // duplicates): NOT evidence of chain
                                            // knowledge. Only a sustained SEQUENCE
                                            // of empty rounds AND the wall-clock
                                            // floor self-release the gate (the
                                            // anchor node of a fresh network —
                                            // deadlock-free, but never a
                                            // seconds-old joiner that merely
                                            // consumed stray acks).
                                            consecutive_empty_sync_rounds =
                                                consecutive_empty_sync_rounds.saturating_add(1);
                                            if consecutive_empty_sync_rounds >= 3
                                                && node_sync_started_at.elapsed().as_secs()
                                                    >= ANCHOR_SELF_RELEASE_FLOOR_SECS
                                            {
                                                if let Some(backlog) = sync_backlog_cell.get() {
                                                    backlog
                                                        .fetch_update(
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            |n| {
                                                                if n > 0 {
                                                                    Some(n - 1)
                                                                } else {
                                                                    None
                                                                }
                                                            },
                                                        )
                                                        .ok();
                                                    info!(
                                                        "{consecutive_empty_sync_rounds} \
                                                         consecutive empty sync rounds — anchor \
                                                         self-release, mining gate released"
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    // Run maintenance to update DAG state after sync.
                                    dag_clone.run_periodic_maintenance(mempool_batch_size).await;
                                    // Drain pending-parents children whose parents are
                                    // ALREADY in the DAG: the genesis block is loaded
                                    // from persistence (never via add_block), so its
                                    // commit hook never fires and the first sync
                                    // chunk's blocks (whose parent IS the genesis)
                                    // would wait forever (observed live: node C
                                    // parked 1,507 blocks, 0 applied). Kick the chain
                                    // off from every existing tip.
                                    let mut seed_parents: Vec<String> = pending_children_by_parent
                                        .keys()
                                        .filter(|parent_id| {
                                            dag_clone.blocks.contains_key(*parent_id)
                                        })
                                        .cloned()
                                        .collect();
                                    seed_parents.sort();
                                    // Cascade: each drained child commits and frees
                                    // ITS children; keep draining until a full pass
                                    // makes no progress (bounded by the queue size).
                                    loop {
                                        let mut progressed = false;
                                        let mut round_parents: Vec<String> =
                                            pending_children_by_parent
                                                .keys()
                                                .filter(|parent_id| {
                                                    dag_clone.blocks.contains_key(*parent_id)
                                                })
                                                .cloned()
                                                .collect();
                                        round_parents.sort();
                                        for parent_id in round_parents {
                                            let ready_children =
                                                Self::collect_ready_pending_p2p_blocks(
                                                    &parent_id,
                                                    &dag_clone,
                                                    &mut pending_p2p_blocks,
                                                    &mut pending_children_by_parent,
                                                )
                                                .await;
                                            if ready_children.is_empty() {
                                                continue;
                                            }
                                            let mut ready_children = ready_children;
                                            ready_children.sort_by(|left, right| {
                                                left.height.cmp(&right.height)
                                            });
                                            for child in ready_children {
                                                if let Ok(true) = dag_clone
                                                    .add_block(child, &utxos_clone, None, None)
                                                    .await
                                                {
                                                    progressed = true;
                                                    if let Some(backlog) = sync_backlog_cell.get() {
                                                        backlog
                                                            .fetch_update(
                                                                std::sync::atomic::Ordering::Relaxed,
                                                                std::sync::atomic::Ordering::Relaxed,
                                                                |n| {
                                                                    if n > 0 {
                                                                        Some(n - 1)
                                                                    } else {
                                                                        None
                                                                    }
                                                                },
                                                            )
                                                            .ok();
                                                    }
                                                }
                                            }
                                        }
                                        if !progressed || pending_p2p_blocks.is_empty() {
                                            break;
                                        }
                                    }
                                    if !pending_p2p_blocks.is_empty() {
                                        info!(
                                            "Pending-parents drain left {} blocks parked (parents \
                                             not yet available)",
                                            pending_p2p_blocks.len()
                                        );
                                        // TTL EVICTION (mine-gate deadlock cure,
                                        // live-caught 2026-10-17): parked blocks whose
                                        // parents never arrive must not hold the
                                        // mine-after-sync backlog hostage forever —
                                        // 2 unappliable parked blocks halted all
                                        // production for 2.5h. Parked state older
                                        // than the TTL is dropped and RELEASES its
                                        // backlog hold; the blocks remain fetchable
                                        // via the state sync if they ever become
                                        // applicable.
                                        const PARKED_TTL: std::time::Duration =
                                            std::time::Duration::from_secs(600);
                                        let mut evicted = 0usize;
                                        let mut evicted_ids: Vec<String> = Vec::new();
                                        pending_p2p_blocks.retain(|id, pending| {
                                            let keep = pending.first_parked.elapsed() < PARKED_TTL;
                                            if !keep {
                                                evicted += 1;
                                                evicted_ids.push(id.clone());
                                                if let Some(backlog) = sync_backlog_cell.get() {
                                                    backlog
                                                        .fetch_update(
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            std::sync::atomic::Ordering::Relaxed,
                                                            |n| {
                                                                if n > 0 {
                                                                    Some(n - 1)
                                                                } else {
                                                                    None
                                                                }
                                                            },
                                                        )
                                                        .ok();
                                                }
                                            }
                                            keep
                                        });
                                        if evicted > 0 {
                                            warn!(
                                                "PARKED_TTL evicted {evicted} unappliable parked \
                                                 block(s) and released their mine-gate holds"
                                            );
                                            // Drop ONLY the evicted parents' child
                                            // links; still-parked blocks keep theirs.
                                            // Children of evicted blocks stay parked
                                            // (waiting on the evicted id) and expire
                                            // by their own TTL — a clean cascade.
                                            for id in &evicted_ids {
                                                pending_children_by_parent.remove(id);
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    warn!(
                                        "Failed to topologically sort applicable sync blocks: {e}"
                                    );
                                }
                            }
                        }
                        P2PCommand::RequestBlock { block_id, peer_id } => {
                            info!(
                                "Received request for block {} from peer {}",
                                block_id, peer_id
                            );
                            // DashMap provides direct access without needing .read()
                            let blocks_reader = &dag_clone.blocks;
                            if let Some(block) = blocks_reader.get(&block_id) {
                                info!("Found block {}, sending to peer {}", block_id, peer_id);
                                let cmd = P2PCommand::SendBlockToOnePeer {
                                    peer_id,
                                    block: Box::new(block.clone()),
                                };
                                if let Err(e) = p2p_tx_clone.send(cmd).await {
                                    error!("Failed to send SendBlockToOnePeer command: {}", e);
                                }
                            } else {
                                warn!(
                                    "Peer {} requested block {} which we don't have.",
                                    peer_id, block_id
                                );
                            }
                        }
                        P2PCommand::FinalityVoteFromPeer(envelope) => {
                            // FSCP vote transport (QCP-019 Phase-1): verify the
                            // vote's ML-DSA-65 signature against the claimed
                            // validator's REGISTERED public key (genesis-bound,
                            // never self-reported), then aggregate. Unverifiable
                            // votes are dropped with a warning — a peer cannot
                            // inflate finality stake by claiming an identity.
                            let Ok(vote) = envelope.into_vote() else {
                                warn!("Dropping malformed finality vote envelope");
                                continue;
                            };
                            let validator_id_hex = hex::encode(vote.validator_id.as_bytes());
                            let Some(registered_pk) =
                                dag_clone.validator_pubkeys.get(&validator_id_hex)
                            else {
                                warn!(
                                    validator = %validator_id_hex,
                                    "Finality vote from unregistered validator — dropped"
                                );
                                continue;
                            };
                            let block_hash = vote.block_hash;
                            let height = vote.height;
                            if let Err(e) = crate::finality_gadget::verify_finality_vote_signature(
                                &validator_id_hex,
                                vote.round,
                                height,
                                &block_hash,
                                &vote.signature,
                                registered_pk.value(),
                            ) {
                                warn!(
                                    validator = %validator_id_hex,
                                    "Invalid finality vote signature ({e}) — dropped"
                                );
                                continue;
                            }
                            // Signature verified: aggregate. This node only
                            // builds certificates while FSCP is ACTIVE
                            // (sentinel u64::MAX = inactive), so aggregation is
                            // inert bookkeeping until governance activates.
                            if crate::finality_gadget::fscp_active_at(height) {
                                let mut agg = finality_aggregator_clone.write().await;
                                let validators =
                                    crate::finality_gadget::extract_validator_stakes(&dag_clone);
                                match agg.ingest_verified(vote, &validators) {
                                    Ok(true) => {
                                        // 2/3 PRECOMMIT supermajority: the
                                        // block is FINALIZED (Phase-2 commit
                                        // rule). Record node state; the
                                        // accept gate then rejects any
                                        // conflicting block at this height.
                                        info!(
                                            height,
                                            "FSCP: 2/3 precommit supermajority — block finalized"
                                        );
                                        if let Err(e) = dag_clone.fscp_record_finalized(
                                            &hex::encode(block_hash.as_bytes()),
                                            height,
                                        ) {
                                            warn!(
                                                height,
                                                "FSCP: conflicting finalization rejected: {e}"
                                            );
                                        }
                                        agg.mark_finalized(height);
                                    }
                                    Ok(false) => {}
                                    Err(e) => {
                                        warn!(height, "FSCP equivocation detected: {e}")
                                    }
                                }
                            }
                        }
                        P2PCommand::BroadcastCarbonCredential(cred) => {
                            if let Err(e) =
                                saga_clone.verify_and_store_credential(cred.clone()).await
                            {
                                warn!(cred_id=%cred.id, "Received invalid CarbonOffsetCredential from network: {}", e);
                            } else {
                                info!(cred_id=%cred.id, "Successfully verified and stored CarbonOffsetCredential from network.");
                            }
                        }
                        P2PCommand::RequestState => {
                            // Connection-triggered catch-up. Forward to the P2P
                            // loop, which publishes a DELTA request carrying this
                            // node's current tip; peers that are ahead answer
                            // with only the blocks above it (NET-003).
                            if let Err(e) = p2p_tx_clone.send(P2PCommand::RequestState).await {
                                error!("Failed to forward RequestState to the P2P server: {e}");
                            }
                        }
                        P2PCommand::StateRequestFromPeer {
                            tip_block_id,
                            tip_height,
                            source,
                        } => {
                            // QCP-022 CATCH-UP LAG GATE input: record the
                            // peer's advertised tip height. The block creator
                            // refuses to produce while its own next height is
                            // far behind this — a mid-catch-up joiner mined
                            // into a height the network had passed 2,600
                            // blocks earlier (live-caught 2026-10-14).
                            {
                                let mut lag =
                                    dag_clone.max_seen_peer_tip.write().expect("lag gate lock");
                                // The TIP VALUE is monotonic (the lag gate wants
                                // the highest any peer has advertised); the
                                // TIMESTAMP refreshes on EVERY request. The
                                // old new-max-only refresh starved freshness
                                // after restarts — peers regrow their tips
                                // below the pre-restart max, the timestamp
                                // went stale, and fork choice's peer-advanced
                                // signal died while a 1-deep minority fork
                                // kept "winning" its geometric tiebreak
                                // (live-caught: node A parked 56 blocks
                                // behind, refusing to adopt for 4+ minutes).
                                *lag = (tip_height.max(lag.0), Some(std::time::Instant::now()));
                            }
                            // A peer advertised its tip. Serve the blocks above it
                            // (or the full chain when its tip is unknown / on
                            // another branch — see QantoDAG::state_sync_delta).
                            //
                            // QCP-022 one-shot flood guard: when this request
                            // would trigger the FULL-CHAIN fallback (the
                            // response is far larger than a delta above the
                            // advertised tip can be), serve it at most once
                            // per (peer, tip) per window. A delta never
                            // exceeds (our_height - tip_height) blocks; the
                            // fallback serves ~our whole chain.
                            let one_shot_key = (source, tip_block_id.clone(), tip_height);
                            match dag_clone.state_sync_delta(&tip_block_id, tip_height) {
                                None => {
                                    debug!(
                                        "Delta state request from peer at height {tip_height}: \
                                         local chain is not ahead, nothing to serve"
                                    );
                                    // CAUGHT-UP ACK: publish an empty SyncResponse so
                                    // the requester can release its mine-after-sync
                                    // gate. Under delta sync a caught-up network is
                                    // SILENT — without this ack the requester never
                                    // processes a sync round and its gate never drains
                                    // (observed live: all three nodes stuck mining-gated
                                    // at the shared tip, each waiting for a "first sync"
                                    // that carries nothing). A 0-block response is a
                                    // legitimate "you are up to date" signal.
                                    let empty: HashMap<String, QantoBlock> = HashMap::new();
                                    let ack_cmd = P2PCommand::BroadcastState(empty, HashMap::new());
                                    if let Err(e) = p2p_tx_clone.send(ack_cmd).await {
                                        error!("Failed to send caught-up ack: {e}");
                                    } else {
                                        info!(
                                            "Caught-up ack to peer at height {tip_height}: \
                                             nothing to serve"
                                        );
                                    }
                                }
                                Some(mut delta_blocks) => {
                                    // QCP-022 SERVE CAP (live-caught 2026-10-14:
                                    // a mid-chain joiner's tip advances every
                                    // round, so the per-(peer,tip) one-shot never
                                    // suppressed its re-serves — each round
                                    // re-flooded ~the whole chain, starved block
                                    // gossip, and the view race forked all three
                                    // nodes at h~3,779). Serve at most this many
                                    // blocks per round, LOWEST HEIGHTS FIRST
                                    // (state_sync_delta already height-sorts):
                                    // the joiner's next request carries its
                                    // advanced tip and the next tranche follows —
                                    // incremental, bounded catch-up (40 chunks at
                                    // the 250ms pacing = 10s of gentle per-round
                                    // traffic instead of a 374-chunk flood).
                                    // 800 blocks = 20 chunks; TWO ahead-peers
                                    // answer one request on the topic, so a
                                    // full doubled tranche is 40 messages —
                                    // matched to the 50/s state limiter
                                    // (QCP-022: at 1,600 the doubled serve
                                    // tripped the receiver's limiter and
                                    // struck the servers into Adversarial).
                                    const MAX_SERVE_BLOCKS_PER_ROUND: usize = 800;
                                    if delta_blocks.len() > MAX_SERVE_BLOCKS_PER_ROUND {
                                        delta_blocks.truncate(MAX_SERVE_BLOCKS_PER_ROUND);
                                    }
                                    let served = delta_blocks.len();
                                    // QCP-022: is this the full-chain fallback?
                                    // A legitimate delta above the advertised
                                    // tip cannot exceed our chain's height
                                    // minus the tip height (plus slack for the
                                    // graft boundary); anything much larger is
                                    // the divergent-tip fallback.
                                    let our_height = dag_clone
                                        .get_latest_block()
                                        .await
                                        .map(|b| b.height)
                                        .unwrap_or(0);
                                    let is_full_chain_fallback = (served as u64)
                                        > tip_height.saturating_add(2)
                                        && (served as u64)
                                            > our_height
                                                .saturating_sub(tip_height)
                                                .saturating_add(2);
                                    if is_full_chain_fallback {
                                        let last = last_full_chain_serve
                                            .get(&one_shot_key)
                                            .map(|t| t.elapsed().as_secs())
                                            .unwrap_or(u64::MAX);
                                        if last < FULL_CHAIN_SERVE_WINDOW_SECS {
                                            info!(
                                                "Full-chain fallback for peer tip {tip_height} \
                                                 served {last}s ago (window \
                                                 {FULL_CHAIN_SERVE_WINDOW_SECS}s) — replying with \
                                                 a caught-up ack instead of re-flooding {served} \
                                                 blocks"
                                            );
                                            let empty: HashMap<String, QantoBlock> = HashMap::new();
                                            let ack_cmd =
                                                P2PCommand::BroadcastState(empty, HashMap::new());
                                            if let Err(e) = p2p_tx_clone.send(ack_cmd).await {
                                                error!("Failed to send one-shot ack: {e}");
                                            }
                                            continue;
                                        }
                                        // Prune stale entries: a progressing
                                        // joiner creates a key per tip advance
                                        // (bounded, but keep the map tidy).
                                        last_full_chain_serve
                                            .retain(|_, t| t.elapsed().as_secs() < 3600);
                                        last_full_chain_serve
                                            .insert(one_shot_key, std::time::Instant::now());
                                        info!(
                                            "Full-chain fallback serve to peer at tip \
                                             {tip_height}: {served} blocks (one-shot per \
                                             {FULL_CHAIN_SERVE_WINDOW_SECS}s)"
                                        );
                                    }
                                    let blocks: HashMap<String, QantoBlock> = delta_blocks
                                        .into_iter()
                                        .map(|b| (b.id.clone(), b))
                                        .collect();
                                    let utxos = {
                                        let utxos_reader = utxos_clone.read().await;
                                        utxos_reader.clone()
                                    };
                                    let broadcast_cmd = P2PCommand::BroadcastState(blocks, utxos);
                                    if let Err(e) = p2p_tx_clone.send(broadcast_cmd).await {
                                        error!("Failed to send delta state broadcast: {e}");
                                    } else if !is_full_chain_fallback {
                                        info!(
                                            "Serving delta state to a peer at height \
                                             {tip_height}: {served} blocks"
                                        );
                                    }
                                }
                            }
                        }
                        _ => { /* Ignore other command types not relevant to this processor */ }
                    }
                }
                Ok(())
            }
        };
        let _command_task_handle = join_set.spawn(command_processor_task);

        // --- FSCP vote-broadcast task (QCP-019 Phase-1 transport) ---
        // When finality is ACTIVATED (a real FSCP_ACTIVATION_HEIGHT), every
        // validator node signs a finality vote for each newly accepted block
        // and gossips it on the finality_votes topic; peers verify against the
        // REGISTERED genesis pubkey and aggregate toward the 2/3 certificate.
        // While the activation height is the sentinel u64::MAX (QCP-019
        // status: Proposed, awaiting the Phase-4 governance vote), this task
        // is completely inert — it wakes, sees finality inactive, and sleeps.
        {
            let dag_arc = self.dag.clone();
            let wallet_arc = self.wallet.clone();
            let vote_tx = tx_to_p2p.clone();
            let mut last_voted_height: u64 = 0;
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(3));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            join_set.spawn(async move {
                loop {
                    ticker.tick().await;
                    if !crate::finality_gadget::fscp_active_at(last_voted_height + 1) {
                        // Finality not yet activated at the next height —
                        // nothing to vote on. This keeps the task inert at
                        // the sentinel while still starting automatically the
                        // moment a release sets a real activation height.
                        continue;
                    }
                    let Ok((sk, _pk)) = wallet_arc.get_keypair() else {
                        continue;
                    };
                    let Some(tip) = dag_arc.get_latest_block().await else {
                        continue;
                    };
                    // Only vote ONCE per height, and only for blocks at/above
                    // activation.
                    if tip.height <= last_voted_height
                        || !crate::finality_gadget::fscp_active_at(tip.height)
                    {
                        continue;
                    }
                    last_voted_height = tip.height;
                    let Ok(id_bytes) = hex::decode(&tip.id) else {
                        continue;
                    };
                    let Ok(id_32): Result<[u8; 32], _> = id_bytes.try_into() else {
                        continue;
                    };
                    let block_hash = qanto_consensus_primitives::hash::HashV2::from_bytes(id_32);
                    // Phase-2 commit rule (QCP-019 §3.1): emit a PREVOTE for
                    // the observed block immediately; emit the PRECOMMIT only
                    // once the LOCAL aggregator has observed a 2/3 prevote
                    // supermajority for it (same block, same height). Both
                    // rounds are signed with the round byte in the preimage,
                    // so a prevote can never be replayed as a precommit.
                    let prevote_sig = crate::finality_gadget::sign_finality_vote(
                        &sk,
                        crate::finality_gadget::VoteRound::Prevote,
                        tip.height,
                        &block_hash,
                    );
                    let envelope = crate::finality_gadget::FsVoteEnvelope {
                        validator_id: wallet_arc.validator_id(),
                        round: crate::finality_gadget::VoteRound::Prevote as u8,
                        height: tip.height,
                        block_id: tip.id.clone(),
                        signature: prevote_sig,
                    };
                    if let Err(e) = vote_tx
                        .send(P2PCommand::BroadcastFinalityVote(envelope))
                        .await
                    {
                        error!("Failed to broadcast finality vote: {e}");
                    } else {
                        info!(
                            height = tip.height,
                            "FSCP: broadcast finality vote for block {}", tip.id
                        );
                    }
                }
            });
        }

        // Register the command processor task with resource cleanup
        self.resource_cleanup
            .register_task(|_token| async move {
                // Note: command_task_handle is an AbortHandle, not awaitable
                // The task will be aborted when the cancellation token is triggered
                Ok(())
            })
            .await?;

        // --- WebSocket Server State ---
        let dag_for_websocket = self.dag.clone();
        let saga_for_websocket = self.saga_pallet.clone();
        let analytics_for_websocket = self.analytics.clone();

        let websocket_state = Arc::new(WebSocketServerState::new(
            dag_for_websocket.clone(),
            saga_for_websocket,
            analytics_for_websocket,
        ));
        // Balance events flow via BalanceBroadcaster bridge; no direct DAG → WS
        // attachment.

        // Initialize high-throughput BalanceBroadcaster and attach to DAG
        // Capacity defaults to 65,536 (min 1,024 enforced in BalanceBroadcaster::new)
        let balance_broadcaster = Arc::new(BalanceBroadcaster::new(1 << 16));
        dag_for_websocket
            .attach_balance_broadcaster(balance_broadcaster.clone())
            .await;

        // Bridge BalanceBroadcaster → WebSocket balance channel
        // Subscribes to high-throughput core updates and forwards them to WS/RPC.
        {
            let ws_state = websocket_state.clone();
            let bb = balance_broadcaster.clone();
            let balance_bridge_task = async move {
                let mut rx = bb.subscribe();
                loop {
                    match rx.recv().await {
                        Ok(update) => {
                            // Clamp u128 base units to u64 for WebSocket/RPC consumers.
                            let base_units = update.balance;
                            // Forward using existing helper (computes seconds timestamp).
                            ws_state
                                .broadcast_balance_update(update.address.clone(), base_units)
                                .await;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // Skip lagged frames; next recv will get latest
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            // Broadcaster dropped; exit bridge task
                            break;
                        }
                    }
                }
                Ok(())
            };
            let _balance_bridge_task_handle = join_set.spawn(balance_bridge_task);
            // Register bridge task for cleanup symmetry
            self.resource_cleanup
                .register_task(|_token| async move { Ok(()) })
                .await?;
        }

        let peak_mempool_size = Arc::new(std::sync::atomic::AtomicU64::new(0));

        // --- WebSocket Broadcasting Task ---
        // This task monitors DAG and mempool changes and broadcasts updates to
        // WebSocket clients
        let dag_for_broadcast = self.dag.clone();
        let mempool_for_broadcast = self.mempool.clone();
        let utxos_for_broadcast = self.utxos.clone();
        let saga_for_broadcast = self.saga_pallet.clone();

        let websocket_broadcast_task = {
            let ws_state = websocket_state.clone();
            let peak_mempool_size_clone = peak_mempool_size.clone();

            async move {
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                // Subscribe to DAG-emitted balance events to ensure a receiver is always
                // present
                let mut balances_rx = ws_state.balance_sender.subscribe();

                let mut last_block_count = 0;
                let mut last_mempool_size = 0;
                let mut last_balances: HashMap<String, u128> = HashMap::new();

                loop {
                    interval.tick().await;

                    // Drain any balance events emitted by DAG to keep the channel active
                    while let Ok(balance_event) = balances_rx.try_recv() {
                        last_balances.insert(balance_event.address.clone(), balance_event.balance);
                    }

                    // Check for new blocks
                    let current_block_count = dag_for_broadcast.blocks.len();
                    if current_block_count > last_block_count {
                        // Get the latest block(s)
                        if let Some(latest_block) = dag_for_broadcast.get_latest_block().await {
                            if ws_state.block_sender.receiver_count() > 0 {
                                ws_state.broadcast_block_notification(&latest_block).await;
                            }
                            // Also broadcast to GraphQL subscribers
                            crate::graphql_server::broadcast_new_block(&latest_block).await;
                        }
                        last_block_count = current_block_count;
                    }

                    // Check for mempool changes
                    let mempool_reader = mempool_for_broadcast.read().await;
                    let current_mempool_size = mempool_reader.len().await;
                    crate::metrics::get_global_metrics().mempool_size.store(
                        current_mempool_size as u64,
                        std::sync::atomic::Ordering::Relaxed,
                    );

                    // Update peak mempool size:
                    let mut current_peak =
                        peak_mempool_size_clone.load(std::sync::atomic::Ordering::Relaxed);
                    while (current_mempool_size as u64) > current_peak {
                        match peak_mempool_size_clone.compare_exchange_weak(
                            current_peak,
                            current_mempool_size as u64,
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                        ) {
                            Ok(_) => break,
                            Err(actual) => current_peak = actual,
                        }
                    }

                    if current_mempool_size != last_mempool_size {
                        if ws_state.mempool_sender.receiver_count() > 0 {
                            ws_state
                                .broadcast_mempool_update(current_mempool_size)
                                .await;
                        }
                        last_mempool_size = current_mempool_size;
                    }
                    drop(mempool_reader);

                    // Broadcast network health metrics
                    let utxos_reader = utxos_for_broadcast.read().await;
                    let network_health = crate::websocket_server::NetworkHealth {
                        block_count: current_block_count,
                        mempool_size: current_mempool_size,
                        utxo_count: utxos_reader.len(),
                        connected_peers: 0, // Will be updated with actual peer count
                        sync_status: "synced".to_string(),
                    };

                    // Broadcast balance updates to subscribed clients with address filters
                    if ws_state.balance_sender.receiver_count() > 0 {
                        let addresses_vec = ws_state.get_balance_subscription_addresses().await;
                        let addresses: HashSet<String> = addresses_vec.into_iter().collect();

                        if !addresses.is_empty() {
                            for address in addresses {
                                let resp = make_balance_response(&utxos_reader, &address);
                                let current_balance = resp.base_units;
                                let prev =
                                    last_balances.get(&address).copied().unwrap_or(u128::MAX);
                                if prev != current_balance {
                                    last_balances.insert(address.clone(), current_balance);
                                    ws_state
                                        .broadcast_balance_update(address.clone(), current_balance)
                                        .await;
                                }
                            }
                        }
                    }

                    drop(utxos_reader);

                    ws_state.broadcast_network_health(network_health).await;

                    // Broadcast analytics dashboard data
                    let analytics_data = saga_for_broadcast.get_analytics_dashboard_data().await;
                    ws_state.broadcast_analytics_data(&analytics_data).await;
                    // Note: no `break` ever exits this loop; the Ok(()) tail
                    // below is unreachable by construction and clippy warns.
                }
                #[allow(unreachable_code)]
                Ok(())
            }
        };
        let _websocket_broadcast_task_handle = join_set.spawn(websocket_broadcast_task);

        // Register the WebSocket broadcasting task with resource cleanup
        self.resource_cleanup
            .register_task(|_token| async move {
                // Note: websocket_broadcast_task_handle is an AbortHandle, not awaitable
                // The task will be aborted when the cancellation token is triggered
                Ok(())
            })
            .await?;

        // --- P2P Server / Solo Miner Task ---
        // If peers are configured, start the P2P server. Otherwise, run in solo mining
        // mode.
        {
            info!("Initializing P2P server task...");
            let p2p_dag_clone = self.dag.clone();
            let p2p_mempool_clone = self.mempool.clone();
            let p2p_utxos_clone = self.utxos.clone();
            let p2p_proposals_clone = self.proposals.clone();
            let p2p_command_sender_clone = tx_from_p2p.clone();
            let p2p_internal_tx = tx_to_p2p.clone();
            let p2p_internal_rx = rx_to_p2p;
            let p2p_identity_keypair_clone = self.p2p_identity_keypair.clone();
            let p2p_listen_address_config_clone = self.config.p2p_address.clone();
            let p2p_initial_peers_config_clone = self.config.peers.clone();
            let p2p_settings_clone = self.config.p2p.clone();
            let (node_signing_key, node_public_key) = self.wallet.get_keypair()?;
            let peer_cache_path_clone = self.peer_cache_path.clone();
            let network_id_clone = self.config.network_id.clone();

            let p2p_task_fut = async move {
                let mut attempts = 0;
                // Retry loop for P2P server initialization with exponential backoff.
                let p2p_server = loop {
                    let p2p_config = P2PConfig {
                        topic_prefix: &network_id_clone,
                        listen_addresses: vec![p2p_listen_address_config_clone.clone()],
                        initial_peers: p2p_initial_peers_config_clone.clone(),
                        dag: p2p_dag_clone.clone(),
                        mempool: p2p_mempool_clone.clone(),
                        utxos: p2p_utxos_clone.clone(),
                        proposals: p2p_proposals_clone.clone(),
                        local_keypair: p2p_identity_keypair_clone.clone(),
                        p2p_settings: p2p_settings_clone.clone(),
                        node_qr_sk: &node_signing_key,
                        node_qr_pk: &node_public_key,
                        peer_cache_path: peer_cache_path_clone.clone(),
                    };
                    info!(
                        "Attempting to initialize P2P server (attempt {})...",
                        attempts + 1
                    );
                    match timeout(
                        Duration::from_secs(15),
                        P2PServer::new(p2p_config, p2p_command_sender_clone.clone()),
                    )
                    .await
                    {
                        Ok(Ok(server)) => {
                            info!("P2P server initialized successfully.");
                            break Some(server);
                        }
                        Ok(Err(e)) => {
                            warn!("P2P server failed to initialize: {e}.");
                        }
                        Err(_) => {
                            warn!("P2P server initialization timed out.");
                        }
                    }
                    attempts += 1;
                    // Deterministic bail-out: after MAX_P2P_INIT_ATTEMPTS failed
                    // initializations, end the p2p task (solo mode) instead of
                    // retrying forever. An unfixable init error (e.g. host DNS
                    // config the swarm builder cannot parse) must not leave a
                    // zombie retry loop; dropping the command-channel receiver
                    // also makes senders fail fast instead of hanging.
                    const MAX_P2P_INIT_ATTEMPTS: u32 = 5;
                    if attempts >= MAX_P2P_INIT_ATTEMPTS {
                        error!(
                            "P2P initialization failed {} times; continuing in solo mode (no peer \
                             discovery).",
                            attempts
                        );
                        break None;
                    }
                    let backoff_duration = Duration::from_secs(2u64.pow(attempts.min(6)));
                    warn!("Retrying P2P initialization in {:?}", backoff_duration);
                    tokio::time::sleep(backoff_duration).await;
                };

                // Request state from peers on startup to sync the DAG, then run
                // the event loop. In degraded solo mode (p2p_server = None) skip
                // both, drop the command receiver so P2P senders fail fast, and
                // park forever: join_set.join_next() treats ANY completed task
                // as a critical failure, so the degraded task must not return.
                if let Some(mut server) = p2p_server {
                    // State sync must fire AFTER the mesh forms, not before:
                    // the old immediate RequestState broadcast raced the P2P
                    // event loop and flooded state to 0 mesh peers — the
                    // only full-state sync window was lost (observed in the
                    // 2-node test: neither node ever received the peer's
                    // state, so every remote block pended on missing
                    // ancestors forever). Deferred 5s lets dial + gossip
                    // graft complete first.
                    if !p2p_initial_peers_config_clone.is_empty() {
                        let state_request_tx = p2p_internal_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            if let Err(e) = state_request_tx.send(P2PCommand::RequestState).await {
                                error!("Failed to send deferred RequestState P2P command: {e}");
                            }
                        });
                    }

                    // Run the P2P server's event loop.
                    server
                        .run(p2p_internal_rx)
                        .await
                        .map_err(|e| anyhow::anyhow!("P2P server error: {e}"))
                } else {
                    drop(p2p_internal_rx);
                    std::future::pending::<()>().await;
                    Ok(())
                }
            };
            let _p2p_task_handle = join_set.spawn(p2p_task_fut);

            // Register the P2P task with resource cleanup
            self.resource_cleanup
                .register_task(|_token| async move {
                    // Note: p2p_task_handle is an AbortHandle, not awaitable
                    // The task will be aborted when the cancellation token is triggered
                    Ok(())
                })
                .await?;
        }

        // Live producer-pipeline metrics, read by the /mining endpoint.
        // Created unconditionally so the route reports honestly ("disabled")
        // on nodes that never spawn a producer; the producer task receives
        // another Arc of the same registry below.
        let mining_status = Arc::new(crate::decoupled_producer::MiningStatus::new(4));

        if self.config.mining_enabled {
            if self.config.adaptive_mining_enabled {
                info!("Spawning adaptive miner task...");

                // Create adaptive mining configuration
                let adaptive_config = crate::adaptive_mining::TestnetMiningConfig::default();

                // Create mining metrics for adaptive mining
                let mining_metrics = Arc::new(crate::mining_metrics::MiningMetrics::new());

                // Create adaptive mining loop
                let mut adaptive_loop = AdaptiveMiningLoop::new(
                    adaptive_config,
                    None, // diagnostics
                    mining_metrics,
                );

                // Clone necessary components for the adaptive mining task
                let adaptive_dag_clone = self.dag.clone();
                let adaptive_wallet_clone = self.wallet.clone();
                let adaptive_miner_clone = self.miner.clone();
                let adaptive_mempool_clone = self.mempool.clone();
                let adaptive_utxos_clone = self.utxos.clone();
                let adaptive_p2p_broadcast_tx = tx_to_p2p.clone();
                let adaptive_shutdown_token = shutdown_token.clone();

                let _adaptive_miner_task_handle = join_set.spawn(async move {
                    debug!("[DEBUG] Spawning adaptive mining task");
                    if let Err(e) = adaptive_loop
                        .run_adaptive_mining_loop(
                            adaptive_dag_clone,
                            adaptive_wallet_clone,
                            adaptive_miner_clone,
                            adaptive_mempool_clone,
                            adaptive_utxos_clone,
                            Some(adaptive_p2p_broadcast_tx),
                            adaptive_shutdown_token,
                        )
                        .await
                    {
                        error!("Adaptive mining loop failed: {e}");
                        return Err(anyhow::anyhow!("Adaptive mining loop failed: {e}"));
                    }
                    Ok(())
                });

                // Register the adaptive miner task with resource cleanup
                self.resource_cleanup
                    .register_task(|_token| async move {
                        // Note: adaptive_miner_task_handle is an AbortHandle, not awaitable
                        // The task will be aborted when the cancellation token is triggered
                        Ok(())
                    })
                    .await?;
            } else {
                info!("Spawning solo miner task...");

                // Capture values before moving into async closure
                let _producer_type = self
                    .config
                    .producer_type
                    .as_deref()
                    .unwrap_or("solo")
                    .to_string();
                let target_block_time = self.config.target_block_time;
                // Mine-after-sync gate counter (shared with the block
                // processor's OnceLock — see the block-processor setup).
                let sync_backlog_for_miner = sync_backlog_cell_for_miner.clone();
                // A node with configured peers must NOT mine its own chain
                // from startup: containment mode (parent == current tip)
                // makes any fork at genesis unmergeable — the observed
                // 2-node failure. Seed the backlog so mining stays paused
                // until the first sync chunk commits (the processor drains
                // it as parked blocks apply). Solo nodes (no peers) mine
                // immediately.
                //
                // Only seed when there is an EXISTING chain to protect. A node
                // that starts at genesis (nothing but the genesis block) has no
                // fork to avoid, and gating it made a fresh multi-validator
                // boot stall at height 1 until the anchor self-release floor
                // (observed live 2026-11-03: height 2's designated leader was
                // gated, so only a ~30s view-rotation takeover advanced the
                // chain). Restarts/joiners with a real chain still gate.
                let has_existing_chain = self.dag.blocks.len() > 1;
                if !self.config.peers.is_empty() && has_existing_chain {
                    let counter = sync_backlog_for_miner
                        .get_or_init(|| Arc::new(std::sync::atomic::AtomicU64::new(0)));
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    info!(
                        "Mining gated: peer-configured node with existing chain waits for first \
                         state sync before producing blocks"
                    );
                } else if !self.config.peers.is_empty() {
                    info!(
                        "Fresh genesis with peers: mining not gated (no existing chain to protect)"
                    );
                }

                // Clone all Arc references outside the spawn closure
                let dag = self.dag.clone();
                let wallet = self.wallet.clone();
                let mempool = self.mempool.clone();
                let utxos = self.utxos.clone();
                let miner = self.miner.clone();
                let p2p_broadcast_tx = tx_to_p2p.clone();
                let shutdown_token = shutdown_token.clone();
                let logging_config = self.config.logging.clone();
                let mempool_batch_size = self.config.mempool_batch_size.unwrap_or(40000);
                // Live pipeline metrics for the /mining endpoint. Created on
                // the control plane so the route can read it; the producer
                // task holds another Arc of the same registry.
                let mining_status_for_producer = Arc::clone(&mining_status);

                let _solo_miner_task_handle = join_set.spawn(async move {
                    debug!("[DEBUG] Spawning mining task");

                    // Calculate mining interval inside the async closure using captured value
                    #[cfg(feature = "performance-test")]
                    let mining_interval_secs = if target_block_time < 1000 {
                        // For performance testing with sub-second intervals, use at least 1 second
                        // but log the actual target for reference
                        info!(
                            "Performance test mode: target_block_time {} ms, using 1 second \
                             mining interval",
                            target_block_time
                        );
                        1
                    } else {
                        target_block_time / 1000
                    };

                    #[cfg(not(feature = "performance-test"))]
                    let mining_interval_secs = {
                        // Calculate mining interval from target_block_time without forcing minimum
                        // Allow sub-second intervals for high-performance mining (e.g., 200ms
                        // target)
                        if target_block_time < 1000 {
                            // For sub-second intervals, use 0 to indicate millisecond precision
                            0
                        } else {
                            target_block_time / 1000
                        }
                    };

                    info!(
                        "Using mining interval: {} seconds (from target_block_time: {} ms)",
                        mining_interval_secs, target_block_time
                    );

                    // Always use DecoupledProducer for block production
                    let block_creation_interval_ms = if mining_interval_secs == 0 {
                        // For sub-second intervals, use target_block_time directly
                        target_block_time
                    } else {
                        // Convert seconds to milliseconds
                        mining_interval_secs * 1000
                    };
                    info!("Starting DecoupledProducer for high-throughput mining (forced)");
                    // Mine-after-sync gate: shared counter; the block
                    // processor bumps it when sync blocks park (unapplied
                    // backlog) and the block creator pauses mining while
                    // nonzero — a joining node extends the peer's chain
                    // instead of forking its own at genesis.
                    let sync_backlog = sync_backlog_for_miner
                        .get_or_init(|| Arc::new(std::sync::atomic::AtomicU64::new(0)))
                        .clone();
                    let decoupled_producer = DecoupledProducer::new(
                        dag,
                        wallet,
                        mempool,
                        utxos,
                        miner,
                        block_creation_interval_ms,
                        4,   // mining_workers
                        100, // candidate_buffer_size
                        50,  // mined_buffer_size
                        mempool_batch_size,
                        logging_config,
                        Some(p2p_broadcast_tx),
                        shutdown_token,
                        Some(external_block_rx),
                        Some(sync_backlog),
                        mining_status_for_producer,
                    );
                    let result = decoupled_producer.run().await;
                    // Convert to a simple error type that doesn't capture self
                    result.map_err(|e| {
                        let error_msg = format!("DAG error: {e}");
                        // Create a simple anyhow error instead of NodeError
                        anyhow::anyhow!(error_msg)
                    })
                });
            }
        }

        // --- Prepare API Server Components ---
        // Clone all necessary data outside the async block to avoid lifetime issues
        let app_state = AppState {
            dag: self.dag.clone(),
            mempool: self.mempool.clone(),
            utxos: self.utxos.clone(),
            api_address: self.config.api_address.clone(),
            p2p_command_sender: tx_to_p2p.clone(),
            saga: self.saga_pallet.clone(),
            websocket_state: websocket_state.clone(),
            native_network: None,
            hlld: self.hlld.clone(),
            config: self.config.clone(),
            wallet: self.wallet.clone(),
            faucet_limiter: Arc::new(dashmap::DashMap::new()),
            airdrop_claims: Arc::new(dashmap::DashMap::new()),
            transactions_submitted: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            transactions_accepted: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            transactions_rejected: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            peak_mempool_size: peak_mempool_size.clone(),
            local_wallet_selection: Arc::new(tokio::sync::Mutex::new(())),
            mining_status: Arc::clone(&mining_status),
        };

        // Create GraphQL context outside the async block
        let (block_sender, _) = tokio::sync::broadcast::channel(1000);
        let (transaction_sender, _) = tokio::sync::broadcast::channel(1000);
        let graphql_context = GraphQLContext {
            node: Arc::new(Node {
                _config_path: self._config_path.clone(),
                config: self.config.clone(),
                p2p_identity_keypair: self.p2p_identity_keypair.clone(),
                dag: self.dag.clone(),
                miner: self.miner.clone(),
                wallet: self.wallet.clone(),
                mempool: self.mempool.clone(),
                elite_mempool: self.elite_mempool.clone(),
                utxos: self.utxos.clone(),
                proposals: self.proposals.clone(),
                peer_cache_path: self.peer_cache_path.clone(),
                saga_pallet: self.saga_pallet.clone(),
                analytics: self.analytics.clone(),
                hlld: self.hlld.clone(),
                finality_aggregator: self.finality_aggregator.clone(),
                optimized_block_builder: self.optimized_block_builder.clone(),
                resource_cleanup: self.resource_cleanup.clone(),
                // F-3 (RPC audit): default false; only flip to true via config
                // when the operator explicitly opts in to exposing the full
                // pending-tx list (anti-front-running by default).
                mempool_public: false,
                #[cfg(feature = "infinite-strata")]
                isnm_service: self.isnm_service.clone(),
            }),
            block_sender,
            transaction_sender,
            api_key: None,
        };

        // --- Main Event Loop with Concurrent Task Management ---
        // Uses tokio::select! to concurrently run critical tasks and handle failures
        // gracefully
        tokio::select! {
            biased;
            _ = signal::ctrl_c() => {
                info!("Received Ctrl+C, initiating graceful shutdown...");
                self.resource_cleanup.request_shutdown();

                // Wait for graceful shutdown with timeout
                if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                    warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                }

                warn!("Node shutdown initiated by Ctrl+C.");
            },
            // API Server Task - handles binding failures gracefully
            api_result = async {
                // Set up a rate limiter for the API to prevent abuse.
                // QIP-013: Per-IP rate limiter (keyed by SocketAddr).
                let rate_limiter: Arc<DirectApiRateLimiter> =
                    Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(50u32))));

                // Define the API routes using Axum router.
                let api_routes = Router::new()
                    .route("/info", get(info_handler))
                    .route("/config", get(config_handler))
                    .route("/genesis", get(genesis_handler))
                    .route("/balance/{address}", get(get_balance))
                    .route("/utxos/{address}", get(get_utxos))
                    .route("/transaction", post(submit_transaction))
                    .route("/transfer", post(transfer))
                    .route("/delegate", post(delegate))
                    .route("/governance", post(governance_submit))
                    .route("/submit-transactions", post(submit_transactions))
                    .route("/block/{id}", get(get_block))
                    .route("/dag", get(get_dag))
                    .route("/blocks", get(handle_blocks))
                    .route("/transactions", get(handle_transactions))
                    .route("/accounts", get(handle_accounts))
                    .route("/validators", get(handle_validators))
                    .route("/staking", get(handle_staking_stats))
                    .route("/governance", get(handle_governance_proposals))
                    .route("/stats", get(handle_network_stats))
                    .route("/explorer/stats", get(handle_explorer_stats))
                    .route("/mining", get(mining_status_handler))
                    .route("/airdrop", get(handle_airdrop_status))
                    .route("/bridge", get(handle_bridge_status))
                    // QCP-031: relayer intake for verified source-chain lock
                    // observations — the only path that creates bridge claim
                    // capacity.
                    .route(
                        "/bridge/lock-receipt",
                        post(handle_bridge_lock_receipt_registration),
                    )
                    .route("/tx/{hash}", get(get_tx_details))
                    .route("/address/{address}", get(get_address_details))
                    .route("/validator/{validator}", get(get_validator_details))
                    .route("/proposal/{id}", get(get_proposal_details))
                    .route("/bridge/{claim}", get(get_bridge_claim_details))
                    .route("/health", get(health_check))
                    .route("/mempool", get(mempool_handler))
                    .route("/publish-readiness", get(publish_readiness_handler))
                    .route("/analytics/dashboard", get(analytics_dashboard_handler))
                    .route("/metrics", get(metrics_json_handler))
                    .route("/metrics/prometheus", get(metrics_prometheus_handler))
                    .route("/p2p_getConnectedPeers", get(get_connected_peers_handler))
                    .route("/peers", get(get_connected_peers_handler))
                    .route("/rpc", post(jsonrpc_handler))
                    .route("/db/checkpoint", post(create_checkpoint_handler))
                    .layer(middleware::from_fn_with_state(
                        rate_limiter,
                        rate_limit_layer,
                    ))
                    // Request timeout ceiling (readiness checklist row P1.1.5).
                    //
                    // Applied to the plain HTTP API router ONLY. The
                    // WebSocket routes (`/ws`) and the GraphQL subscription
                    // route (`/graphql/ws`) are LONG-LIVED connections and
                    // are merged in AFTER this router, so they never pass
                    // through this layer — a blanket timeout on the merged
                    // router would kill every live subscription.
                    //
                    // The timeout fails CLOSED: a request that exceeds it
                    // gets a 408 instead of hanging forever holding a
                    // connection and its task.
                    .layer(middleware::from_fn(api_timeout_middleware))
                    .with_state(app_state.clone());

                // Use the pre-created GraphQL context
                let graphql_schema = crate::graphql_server::create_schema(graphql_context.clone());

                // Create WebSocket routes
                let websocket_routes = create_websocket_router((*app_state.websocket_state).clone());

                // Create GraphQL routes
                let graphql_routes = create_graphql_router(graphql_schema);

                // CORS hardening: forbid cross-origin Authorization forwarding so browser
                // // CSRF against /transfer, /transaction, /submit-transactions is not possible
                // from a malicious origin. CORS still allows any site to *read* public data
                // // (which is the intended testnet UX for explorers/dashboards), but state-
                // changing endpoints require same-origin requests.
                let cors = CorsLayer::new()
                    .allow_origin(Any)
                    .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
                    // NOTE: AUTHORIZATION deliberately omitted from allow_headers. This
                    // // prevents browsers from forwarding user tokens cross-origin, so even
                    // if a user pastes an API token into an attacker page, that page cannot
                    // // exfiltrate it via CORS. Authenticated requests must come from
                    // same-origin. Breaking change for any browser-based client that
                    // previously sent Authorization cross-origin — this is the intended fix.
                    .allow_headers([CONTENT_TYPE, ACCEPT])
                    .max_age(std::time::Duration::from_secs(3600));
                let app = api_routes.merge(websocket_routes).merge(graphql_routes).layer(cors);

                let addr: SocketAddr = self.config.api_address.parse().map_err(|e| {
                    NodeError::Config(ConfigError::Validation(format!("Invalid API address: {e}")))
                })?;

                // Attempt to bind to the API address - this can fail gracefully now
                let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
                    NodeError::ServerExecution(format!("Failed to bind to API address {addr}: {e}"))
                })?;

                match listener.local_addr() {
                    Ok(addr) => info!("API server listening on {}", addr),
                    Err(e) => warn!("Could not get listener address: {}", e),
                }

                // Start the Axum server.
                // QIP-013: into_make_service_with_connect_info provides the
                // SocketAddr to the rate_limit_layer middleware so per-IP
                // limiting is enforced (QIP-013).
                if let Err(e) =
                    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                        .await
                {
                    error!("API server failed: {e}");
                    return Err(NodeError::ServerExecution(format!(
                        "API server failed: {e}"
                    )));
                }
                Ok(())
            } => {
                match api_result {
                    Ok(_) => {
                        warn!("API server completed unexpectedly");
                    }
                    Err(e) => {
                        error!("API server failed: {}", e);
                        self.resource_cleanup.request_shutdown();

                        // Wait for graceful shutdown with timeout
                        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                        }

                        warn!("Node shutdown initiated by API server failure.");
                        return Err(e);
                    }
                }
            },
            // RPC Server Task - runs gRPC server for transaction and balance
            rpc_result = async {
                let rpc_addr: SocketAddr = self.config.rpc.address.parse().map_err(|e| {
                    NodeError::Config(ConfigError::Validation(format!("Invalid RPC address: {e}")))
                })?;

                info!("Starting RPC server on {}", rpc_addr);

                let backend = Arc::new(NodeRpcBackend::new(
                    self.dag.clone(),
                    self.utxos.clone(),
                    self.mempool.clone(),
                    tx_to_p2p.clone(),
                    websocket_state.balance_sender.clone(),
                    tx_event_sender.clone(),
                ));

                match qanto_rpc::start(rpc_addr, backend).await {
                    Ok(_) => Ok(()),
                    Err(e) => Err(NodeError::ServerExecution(format!("RPC server failed: {e}"))),
                }
            } => {
                match rpc_result {
                    Ok(_) => {
                        warn!("RPC server completed unexpectedly");
                    }
                    Err(e) => {
                        error!("RPC server failed: {}", e);
                        self.resource_cleanup.request_shutdown();

                        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                        }

                        warn!("Node shutdown initiated by RPC server failure.");
                        return Err(e);
                    }
                }
            },
            // Monitor spawned tasks for failures
            Some(res) = join_set.join_next() => {
                match res {
                    Ok(Err(e)) => {
                        error!("A critical node task failed: {}", e);
                        self.resource_cleanup.request_shutdown();

                        // Wait for graceful shutdown with timeout
                        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                        }

                        warn!("Node shutdown initiated by critical task failure.");
                        return Err(e.into());
                    }
                    Err(e) => {
                        error!("A critical node task panicked: {}", e);
                        self.resource_cleanup.request_shutdown();

                        // Wait for graceful shutdown with timeout
                        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                        }

                        warn!("Node shutdown initiated by critical task panic.");
                        return Err(NodeError::Join(e));
                    }
                    _ => {
                        warn!("Node shutdown initiated by unknown task completion.");
                        self.resource_cleanup.request_shutdown();

                        // Wait for graceful shutdown with timeout
                        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
                            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
                        }
                    }
                }
            },
        }

        // Gracefully shut down all spawned tasks.
        join_set.shutdown().await;
        info!("Node shutdown complete.");
        Ok(())
    }

    /// Gracefully shut down node services and flush DAG persistence.
    pub async fn shutdown(&self) -> Result<(), NodeError> {
        info!("Node shutdown requested");

        // Signal resource cleanup manager
        self.resource_cleanup.request_shutdown();

        // Flush DAG persistence and storage
        self.dag.shutdown().await.map_err(NodeError::from)?;

        // Wait for graceful shutdown with timeout for managed tasks
        if let Err(e) = self.resource_cleanup.graceful_shutdown().await {
            warn!("Graceful shutdown failed: {}, forcing shutdown", e);
        }

        info!("Node shutdown complete");
        Ok(())
    }

    /// Topologically sorts a vector of blocks.
    /// This is crucial for correctly processing blocks received during a state
    /// sync, ensuring that parents are processed before their children.
    async fn collect_missing_parent_ids(block: &QantoBlock, dag: &QantoDAG) -> Vec<String> {
        let mut missing_parents = Vec::new();
        for parent_id in &block.parents {
            if dag.get_block(parent_id).await.is_none() {
                missing_parents.push(parent_id.clone());
            }
        }
        missing_parents
    }

    /// Partition sync-chunk blocks into (applicable now, parked). A block is
    /// applicable when every parent is either in the batch or already in the
    /// local DAG; otherwise it parks on the pending-parents machinery and is
    /// added when its parent's chunk arrives. Height-sorted output keeps the
    /// add order ancestor-first.
    async fn partition_applicable_sync_blocks(
        blocks: Vec<QantoBlock>,
        dag: &QantoDAG,
    ) -> (Vec<QantoBlock>, Vec<QantoBlock>) {
        let mut applicable = Vec::with_capacity(blocks.len());
        let mut parked = Vec::new();
        for block in blocks {
            let missing = Self::collect_missing_parent_ids(&block, dag).await;
            if missing.is_empty() {
                applicable.push(block);
            } else {
                parked.push(block);
            }
        }
        applicable.sort_by_key(|b| (b.height, b.timestamp));
        (applicable, parked)
    }

    /// The single state parent of a containment-mode block — the key the
    /// pending-children index is filed under when the block commits.
    fn last_committed_id(block: &QantoBlock) -> String {
        block
            .parents
            .first()
            .cloned()
            .unwrap_or_else(|| block.id.clone())
    }

    /// Depth of the PARKED subtree above a block id (BFS through the
    /// pending-children index): how many parked blocks extend this block's
    /// branch. Feeds try_fork_choice_with_parked_depth so the choice can
    /// see remote depth that only exists through parked blocks.
    fn parked_descendant_depth(
        pending_children_by_parent: &HashMap<String, HashSet<String>>,
        root: &str,
    ) -> u64 {
        let mut depth = 0u64;
        let mut frontier: Vec<String> = vec![root.to_string()];
        let mut seen: HashSet<String> = frontier.clone().into_iter().collect();
        while let Some(parent) = frontier.pop() {
            let Some(children) = pending_children_by_parent.get(&parent) else {
                continue;
            };
            for child in children {
                if seen.insert(child.clone()) {
                    depth += 1;
                    frontier.push(child.clone());
                }
            }
        }
        depth
    }

    fn index_pending_p2p_block(
        pending_blocks: &mut HashMap<String, PendingP2PBlock>,
        pending_children_by_parent: &mut HashMap<String, HashSet<String>>,
        block: QantoBlock,
        missing_parents: Vec<String>,
    ) {
        Self::remove_pending_p2p_block(pending_blocks, pending_children_by_parent, &block.id);

        let waiting_on: HashSet<String> = missing_parents.iter().cloned().collect();
        let block_id = block.id.clone();
        pending_blocks.insert(
            block_id.clone(),
            PendingP2PBlock {
                block,
                waiting_on: waiting_on.clone(),
                first_parked: std::time::Instant::now(),
            },
        );

        for parent_id in waiting_on {
            pending_children_by_parent
                .entry(parent_id)
                .or_default()
                .insert(block_id.clone());
        }
    }

    fn remove_pending_p2p_block(
        pending_blocks: &mut HashMap<String, PendingP2PBlock>,
        pending_children_by_parent: &mut HashMap<String, HashSet<String>>,
        block_id: &str,
    ) -> Option<PendingP2PBlock> {
        let removed = pending_blocks.remove(block_id);
        if let Some(pending) = removed.as_ref() {
            let mut empty_parent_keys = Vec::new();
            for parent_id in &pending.waiting_on {
                if let Some(children) = pending_children_by_parent.get_mut(parent_id) {
                    children.remove(block_id);
                    if children.is_empty() {
                        empty_parent_keys.push(parent_id.clone());
                    }
                }
            }
            for parent_id in empty_parent_keys {
                pending_children_by_parent.remove(&parent_id);
            }
        }
        removed
    }

    async fn collect_ready_pending_p2p_blocks(
        committed_parent_id: &str,
        dag: &QantoDAG,
        pending_blocks: &mut HashMap<String, PendingP2PBlock>,
        pending_children_by_parent: &mut HashMap<String, HashSet<String>>,
    ) -> Vec<QantoBlock> {
        let Some(child_ids) = pending_children_by_parent.get(committed_parent_id).cloned() else {
            return Vec::new();
        };
        let mut child_ids: Vec<String> = child_ids.into_iter().collect();
        child_ids.sort_unstable();

        let mut ready_blocks = Vec::new();
        let mut still_pending = Vec::new();

        for child_id in child_ids {
            let Some(pending) = Self::remove_pending_p2p_block(
                pending_blocks,
                pending_children_by_parent,
                &child_id,
            ) else {
                continue;
            };

            let missing_parents = Self::collect_missing_parent_ids(&pending.block, dag).await;
            if missing_parents.is_empty() {
                ready_blocks.push(pending.block);
            } else {
                still_pending.push((pending.block, missing_parents));
            }
        }

        for (block, missing_parents) in still_pending {
            Self::index_pending_p2p_block(
                pending_blocks,
                pending_children_by_parent,
                block,
                missing_parents,
            );
        }

        ready_blocks.sort_unstable_by(|left, right| left.id.cmp(&right.id));

        ready_blocks
    }

    async fn topological_sort_blocks(
        blocks: Vec<QantoBlock>,
        dag: &QantoDAG,
    ) -> Result<Vec<QantoBlock>, NodeError> {
        if blocks.is_empty() {
            return Ok(vec![]);
        }
        let block_map: HashMap<String, QantoBlock> =
            blocks.into_iter().map(|b| (b.id.clone(), b)).collect();
        let mut in_degree: HashMap<String, usize> = HashMap::new();
        let mut children_map: HashMap<String, Vec<String>> = HashMap::new();
        let local_blocks = &dag.blocks;

        // Calculate the in-degree for each block in the batch.
        for (id, block) in &block_map {
            let mut degree = 0;
            for parent_id in &block.parents {
                // If the parent is also in the sync batch, it's an edge in our graph.
                if block_map.contains_key(parent_id) {
                    degree += 1;
                    children_map
                        .entry(parent_id.clone())
                        .or_default()
                        .push(id.clone());
                } else if !local_blocks.contains_key(parent_id) {
                    // If a parent is missing from both the batch and the local DAG, the sort is
                    // impossible.
                    warn!(
                        "Sync Error: Block {} has a missing parent {} that is not in the local \
                         DAG or the sync batch.",
                        id, parent_id
                    );
                    return Err(NodeError::SyncError(format!(
                        "Missing parent {parent_id} for block {id} in sync batch"
                    )));
                }
            }
            in_degree.insert(id.clone(), degree);
        }

        // Initialize the queue with all nodes that have an in-degree of 0.
        let mut queue: BTreeSet<String> = in_degree
            .iter()
            .filter(|(_, &degree)| degree == 0)
            .map(|(id, _)| id.clone())
            .collect();

        let mut sorted_blocks = Vec::with_capacity(block_map.len());

        // Process the queue (Kahn's algorithm).
        while let Some(id) = queue.pop_first() {
            if let Some(children) = children_map.get(&id) {
                for child_id in children {
                    if let Some(degree) = in_degree.get_mut(child_id) {
                        *degree -= 1;
                        if *degree == 0 {
                            queue.insert(child_id.clone());
                        }
                    }
                }
            }
            if let Some(block) = block_map.get(&id) {
                sorted_blocks.push(block.clone());
            }
        }

        // If the sorted list doesn't contain all blocks, there must be a cycle.
        if sorted_blocks.len() != block_map.len() {
            error!(
                "Cycle detected in block sync batch or missing parent. Sorted {} of {} blocks.",
                sorted_blocks.len(),
                block_map.len()
            );
            Err(NodeError::SyncError(
                "Cycle detected or missing parent in block sync batch.".to_string(),
            ))
        } else {
            Ok(sorted_blocks)
        }
    }
}

/// Axum middleware to enforce per-IP API rate limiting (QIP-013).
async fn rate_limit_layer(
    MiddlewareState(limiter): MiddlewareState<Arc<DirectApiRateLimiter>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: HttpRequest<Body>,
    next: Next,
) -> Result<axum::response::Response, StatusCode> {
    if limiter.check_key(&addr).is_err() {
        warn!("API rate limit exceeded for: {addr} on {}", req.uri());
        Err(StatusCode::TOO_MANY_REQUESTS)
    } else {
        Ok(next.run(req).await)
    }
}

/// Per-request timeout ceiling for the HTTP API (readiness checklist row
/// P1.1.5).
///
/// Without a ceiling, one stuck handler holds its connection and its task
/// indefinitely — an unbounded resource sink reachable by anyone who can
/// reach the API port. This middleware bounds the handler's execution and
/// fails CLOSED with a 408 when the ceiling is exceeded.
///
/// It is layered onto the plain HTTP API router ONLY. The WebSocket route
/// (`/ws`) and the GraphQL subscription route (`/graphql/ws`) are long-lived
/// by design and are merged into the final router separately, so they never
/// traverse this middleware.
///
/// Note this is implemented with `tokio::time::timeout` rather than
/// `tower::timeout::TimeoutLayer`: axum's `Router` has an `Infallible`
/// service error type, and tower 0.5's `TimeoutLayer` requires the inner
/// service's error to be convertible into `BoxError` — a bound
/// `Infallible` does not satisfy. Using `from_fn` keeps the layer's error
/// type `Infallible` and lets this middleware return a well-formed HTTP
/// error response instead of a service error.
async fn api_timeout_middleware(req: HttpRequest<Body>, next: Next) -> axum::response::Response {
    api_timeout_with(next.run(req), API_REQUEST_TIMEOUT).await
}

/// The deadline-enforcement body of [`api_timeout_middleware`], with the
/// deadline as a parameter so the behaviour can be tested without waiting
/// the full 30 seconds.
///
/// The deadline is applied with `tokio::time::timeout`, which races the
/// handler future against a sleep. Two consequences are worth stating:
///
/// 1. A handler that awaits (a slow async operation) IS cancelled when the
///    deadline passes, and the request is failed closed with a 408. This is the
///    resource-exhaustion protection the ceiling exists for.
/// 2. A handler that BLOCKS the executor thread (a synchronous call, e.g.
///    `QantoStorage::create_checkpoint`, which copies the data directory) is
///    NOT preemptible by `tokio::time::timeout` — the timer cannot fire while
///    the thread is blocked. Such a handler runs to completion. The ceiling
///    therefore bounds ASYNC handler latency, not blocking work; the blocking
///    checkpoint endpoint is bounded by the operator's patience and the
///    checkpoint task's own schedule instead.
async fn api_timeout_with<F>(handler: F, deadline: std::time::Duration) -> axum::response::Response
where
    F: std::future::Future<Output = axum::response::Response>,
{
    match timeout(deadline, handler).await {
        Ok(response) => response,
        Err(_elapsed) => {
            warn!("API request exceeded the {deadline:?} timeout");
            (
                StatusCode::REQUEST_TIMEOUT,
                format!("API request timed out after {deadline:?}"),
            )
                .into_response()
        }
    }
}

/// Holds the shared state accessible by all API handlers.
#[derive(Clone)]
struct AppState {
    dag: Arc<QantoDAG>,
    mempool: Arc<RwLock<Mempool>>,
    utxos: Arc<RwLock<HashMap<String, UTXO>>>,
    #[allow(dead_code)]
    api_address: String,
    p2p_command_sender: mpsc::Sender<P2PCommand>,
    #[allow(dead_code)]
    saga: Arc<PalletSaga>,
    websocket_state: Arc<WebSocketServerState>,
    // Optional native networking server; used when available
    native_network: Option<Arc<QantoNetServer>>,
    #[allow(dead_code)]
    hlld: Arc<RwLock<HLLDConsensus>>,
    config: Config,
    wallet: Arc<Wallet>,
    faucet_limiter: Arc<dashmap::DashMap<String, std::time::Instant>>,
    airdrop_claims: Arc<dashmap::DashMap<String, bool>>,
    transactions_submitted: Arc<std::sync::atomic::AtomicU64>,
    transactions_accepted: Arc<std::sync::atomic::AtomicU64>,
    transactions_rejected: Arc<std::sync::atomic::AtomicU64>,
    peak_mempool_size: Arc<std::sync::atomic::AtomicU64>,
    /// Serializes local-wallet UTXO selection in the /transfer API. Without
    /// it, concurrent transfers snapshot the same `pending_inputs` set,
    /// all select the SAME smallest UTXO, build byte-identical
    /// transactions, and every request after the first is rejected as a
    /// duplicate (observed live: 18/20 concurrent same-sender transfers
    /// rejected "Duplicate transaction"). Selection must be atomic with
    /// mempool insertion so each transfer sees the previous one's inputs.
    local_wallet_selection: Arc<tokio::sync::Mutex<()>>,
    /// Live producer-pipeline metrics (candidates created, blocks mined,
    /// last block age, sync backlog) exposed by `GET /mining`. Owned by the
    /// control plane; the DecoupledProducer task bumps the same Arc.
    mining_status: Arc<crate::decoupled_producer::MiningStatus>,
}

// --- API Error Handling ---
// SagaQuery struct removed for production hardening
#[derive(Serialize)]
struct ApiError {
    code: u16,
    message: String,
    details: Option<String>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let status = StatusCode::from_u16(self.code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(self)).into_response()
    }
}

/// Query parameters for paginated REST API endpoints
#[derive(Deserialize)]
struct PaginationParams {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    full: Option<bool>,
}

// --- API Handlers ---

// ask_saga function removed for production hardening
// LLM guidance functionality has been excised

async fn create_checkpoint_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use std::time::UNIX_EPOCH;
    let timestamp = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let checkpoint_dir =
        std::path::Path::new(&state.config.data_dir).join(format!("checkpoint_api_{}", timestamp));

    match state.dag.db.create_checkpoint(&checkpoint_dir) {
        Ok(()) => {
            info!("✅ API checkpoint created at {:?}", checkpoint_dir);
            Ok(Json(serde_json::json!({
                "status": "success",
                "checkpoint_dir": checkpoint_dir.to_string_lossy().to_string()
            })))
        }
        Err(e) => {
            error!("⚠️ API checkpoint failed: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// Provides a general information summary of the node's state.
async fn info_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let mempool_read_guard = state.mempool.read().await;
    let utxos_read_guard = state.utxos.read().await;
    let num_chains_val = *state.dag.num_chains.read().await;
    // Report the difficulty ACTUALLY IN FORCE — the value the protocol
    // enforces — not the raw SAGA `base_difficulty` epoch rule. The rule is a
    // governance input and stays dormant until the difficulty retarget
    // activates; `get_current_difficulty()` returns GENESIS_DIFFICULTY until
    // then and the live retarget state afterwards. This is a telemetry-only
    // fix: neither mining nor validation difficulty changes here.
    let current_difficulty = state.dag.get_current_difficulty().await;

    Ok(Json(serde_json::json!({
        "block_count": state.dag.blocks.len(),
        "tip_count": state.dag.tips.iter().map(|t_set| t_set.value().len()).sum::<usize>(),
        "mempool_size": mempool_read_guard.size().await,
        "utxo_count": utxos_read_guard.len(),
        "num_chains": num_chains_val,
        "current_difficulty": current_difficulty,
    })))
}

/// Provides configuration settings of the node.
async fn config_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(serde_json::json!({
        "chain_id": state.config.chain_id.unwrap_or(1234),
        "network_id": state.config.network_id,
        "api_address": state.config.api_address,
        "difficulty": state.config.difficulty,
        "target_block_time": state.config.target_block_time,
    })))
}

/// Provides genesis validator and block information.
async fn genesis_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(serde_json::json!({
        "genesis_validator": state.config.genesis_validator,
        "contract_address": state.config.contract_address,
        "genesis_timestamp": 1717250400u64,
    })))
}

/// Returns the current contents of the mempool.
#[tracing::instrument(skip(state), name = "api.mempool_handler")]
async fn mempool_handler(
    State(state): State<AppState>,
) -> Result<Json<HashMap<String, Transaction>>, StatusCode> {
    debug!("Acquiring mempool read lock (API)");
    let mempool_read_guard = state.mempool.read().await;
    debug!("Mempool read lock acquired (API)");
    let txs = mempool_read_guard.get_transactions().await;
    drop(mempool_read_guard);
    debug!("Mempool read lock released (API)");
    Ok(Json(txs))
}

/// A readiness probe endpoint.
async fn publish_readiness_handler(
    State(state): State<AppState>,
) -> Result<Json<PublishReadiness>, StatusCode> {
    let mempool_read_guard = state.mempool.read().await;
    let utxos_read_guard = state.utxos.read().await;
    let mut issues = vec![];

    if state.dag.blocks.len() < 2 {
        issues.push("Insufficient blocks in DAG".to_string());
    }
    if utxos_read_guard.is_empty() {
        issues.push("No UTXOs available".to_string());
    }

    let latest_timestamp = state
        .dag
        .blocks
        .iter()
        .map(|entry| entry.value().timestamp)
        .max()
        .unwrap_or(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let is_synced = now.saturating_sub(latest_timestamp) < MAX_SYNC_AGE_SECONDS;
    if !is_synced {
        issues.push(format!(
            "Node is out of sync. Last block is {} seconds old.",
            now.saturating_sub(latest_timestamp)
        ));
    }

    let is_ready = issues.is_empty();
    Ok(Json(PublishReadiness {
        is_ready,
        block_count: state.dag.blocks.len(),
        utxo_count: utxos_read_guard.len(),
        peer_count: {
            // Get actual peer count from P2P layer — BOUNDED (see
            // handle_network_stats): the p2p task stalls for minutes during
            // bootstrap/reconnect backoff; an unbounded wait would hang this
            // route forever.
            let (response_sender, response_receiver) = oneshot::channel();
            if state
                .p2p_command_sender
                .try_send(P2PCommand::GetConnectedPeers { response_sender })
                .is_ok()
            {
                tokio::time::timeout(std::time::Duration::from_secs(2), async {
                    response_receiver.await.map(|peers| peers.len())
                })
                .await
                .unwrap_or(Ok(0))
                .unwrap_or(0)
            } else {
                0
            }
        },
        mempool_size: mempool_read_guard.size().await,
        is_synced,
        issues,
    }))
}

#[derive(Serialize, Debug)]
struct BalanceResponse {
    balance: String,
    pub base_units: u128,
}

/// Rotate checkpoint directories (QantoStorage checkpoints): keep only the
/// `max` most recent of ANY checkpoint kind (periodic `checkpoint_*` AND
/// shutdown `checkpoint_shutdown_*`). Previously shutdown checkpoints were
/// exempt from rotation, leaking ~5GB per graceful shutdown forever (163
/// directories / 88GB observed on a test node). Sorted by filename — the
/// timestamp suffix makes filename order chronological within each prefix;
/// to keep the newest across BOTH prefixes, sort by parsed timestamp.
fn compute_dir_size_bytes(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total = total.saturating_add(compute_dir_size_bytes(&p));
            } else if let Ok(meta) = p.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn rotate_checkpoints(data_dir: &str, max: usize) {
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        let mut checkpoints: Vec<(u64, std::path::PathBuf)> = entries
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .map(|n| n.starts_with("checkpoint_"))
                    .unwrap_or(false)
                    && e.path().is_dir()
            })
            .map(|e| {
                // Parse the trailing epoch-seconds from the name so periodic
                // and shutdown checkpoints compete on the same clock.
                let ts = e
                    .file_name()
                    .to_str()
                    .and_then(|n| n.rsplit('_').next())
                    .and_then(|t| t.parse::<u64>().ok())
                    .unwrap_or(0);
                (ts, e.path())
            })
            .collect();
        checkpoints.sort_by_key(|(ts, _)| *ts);
        while checkpoints.len() > max {
            let (_, oldest) = checkpoints.remove(0);
            if let Err(e) = std::fs::remove_dir_all(&oldest) {
                warn!("Failed to remove old checkpoint {:?}: {}", oldest, e);
            } else {
                info!("🗑️ Removed old checkpoint {:?}", oldest);
            }
        }
    }
}

fn make_balance_response(utxos: &HashMap<String, UTXO>, address: &str) -> BalanceResponse {
    let balance_base_units: u128 = utxos
        .values()
        .filter(|utxo_item| utxo_item.address == address)
        .map(|utxo_item| utxo_item.amount)
        .sum();
    let int_part = balance_base_units / crate::transaction::SMALLEST_UNITS_PER_QAN;
    let frac_part = balance_base_units % crate::transaction::SMALLEST_UNITS_PER_QAN;
    let balance_str = format!(
        "{}.{:0width$}",
        int_part,
        frac_part,
        width = crate::transaction::DECIMALS_PER_QAN
    );
    BalanceResponse {
        balance: balance_str,
        base_units: balance_base_units,
    }
}

/// Returns the total balance for a given address.
async fn get_balance(
    State(state): State<AppState>,
    AxumPath(address): AxumPath<String>,
) -> Result<Json<BalanceResponse>, ApiError> {
    if !ADDRESS_REGEX_COMPILED.is_match(&address) {
        warn!("Invalid address format for balance check: {address}");
        return Err(ApiError {
            code: 400,
            message: "Invalid address format".to_string(),
            details: None,
        });
    }
    let utxos_read_guard = state.utxos.read().await;
    let resp = make_balance_response(&utxos_read_guard, &address);
    Ok(Json(resp))
}

/// Returns all UTXOs for a given address.
async fn get_utxos(
    State(state): State<AppState>,
    AxumPath(address): AxumPath<String>,
) -> Result<Json<HashMap<String, serde_json::Value>>, ApiError> {
    if !ADDRESS_REGEX_COMPILED.is_match(&address) {
        warn!("Invalid address format for UTXO fetch: {address}");
        return Err(ApiError {
            code: 400,
            message: "Invalid address format".to_string(),
            details: None,
        });
    }
    let utxos_read_guard = state.utxos.read().await;
    let filtered_utxos_map: HashMap<String, serde_json::Value> = utxos_read_guard
        .iter()
        .filter(|(_, utxo_item)| utxo_item.address == address)
        .map(|(key_str, u)| {
            (
                key_str.clone(),
                serde_json::json!({
                    "address": u.address,
                    "amount": u.amount.to_string(),
                    "tx_id": u.tx_id,
                    "output_index": u.output_index,
                    "explorer_link": u.explorer_link,
                }),
            )
        })
        .collect();
    Ok(Json(filtered_utxos_map))
}

/// Submits a new transaction to the network.
async fn submit_transaction(
    State(state): State<AppState>,
    Json(tx_data): Json<Transaction>,
) -> Result<Json<String>, ApiError> {
    state
        .transactions_submitted
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Perform a preliminary check with the ΩMEGA protocol.
    let tx_hash_bytes = match hex::decode(&tx_data.id) {
        Ok(bytes) => bytes,
        Err(_) => {
            state
                .transactions_rejected
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Err(ApiError {
                code: 400,
                message: "Invalid transaction ID format".to_string(),
                details: None,
            });
        }
    };
    let tx_hash = H256::from_slice(&tx_hash_bytes);
    if !reflect_on_action(tx_hash).await {
        error!("ΛΣ-ΩMEGA rejected transaction {}", tx_data.id);
        state
            .transactions_rejected
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(ApiError {
            code: 503,
            message: "System unstable, transaction rejected".to_string(),
            details: None,
        });
    }

    // Verify the transaction before broadcasting.
    let utxos_read_guard = state.utxos.read().await;
    if let Err(e) = tx_data.verify(&state.dag, &utxos_read_guard).await {
        warn!(
            "Transaction {} failed verification via API: {}",
            tx_data.id, e
        );
        state
            .transactions_rejected
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(ApiError {
            code: 400,
            message: "Transaction verification failed".to_string(),
            details: Some(e.to_string()),
        });
    }

    // Send the transaction to the P2P layer for broadcast.
    let tx_id = tx_data.id.clone();
    if let Err(e) = crate::rpc_backend::ingest_transaction_locally_and_broadcast(
        tx_data,
        &state.mempool,
        &state.utxos,
        &state.dag,
        &state.p2p_command_sender,
    )
    .await
    {
        error!(
            "Failed to broadcast transaction {} to P2P task: {}",
            tx_id, e
        );
        state
            .transactions_rejected
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(ApiError {
            code: 500,
            message: "Internal server error".to_string(),
            details: None,
        });
    }

    info!("Transaction {} submitted via API", tx_id);
    state
        .transactions_accepted
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(Json(tx_id))
}

/// Builds, signs, and submits a value-transfer transaction from the node's own
/// wallet to a recipient address. This is the primary user-facing "send QAN"
/// path: it selects a UTXO owned by the node wallet, spends it into a recipient
/// output plus a change output, signs with the wallet's post-quantum key, and
/// broadcasts it through the same pipeline as externally-submitted
/// transactions.
#[derive(serde::Deserialize)]
struct TransferRequest {
    to: String,
    amount: u128,
    #[serde(default)]
    fee: u128,
}

/// QCP-023 Phase-1: request shape for `/governance` — the NATIVE intake for
/// governance Proposal/Vote transactions. The old EVM-intake decoder that used
/// to carry these payloads is fail-closed dead code (`recover_evm_sender`
/// rejects ALL inputs: Qanto does not ingest ECDSA transactions), so without
/// this endpoint NO governance tx could ever be created — the dispatch added
/// with this change had no producer.
#[derive(Deserialize, Debug)]
struct GovernanceRequest {
    action: String, // "propose" | "vote"
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    proposal_type: String, // "Signal" | "UpdateRule"
    #[serde(default)]
    rule_name: String,
    #[serde(default)]
    rule_value: Option<f64>,
    #[serde(default)]
    proposal_id: String,
    #[serde(default)]
    vote_for: Option<bool>,
    #[serde(default)]
    fee: u128,
}

/// QCP-021 (user-approved UTXO-escrow delegation): request shape for
/// `/delegate`. `validator` is the 64-hex account address of a REGISTERED
/// validator; `undelegate: true` (optional) spends the escrow UTXO back to
/// the node wallet instead of delegating fresh coins.
#[derive(Deserialize, Debug)]
struct DelegateRequest {
    validator: String,
    amount: u128,
    #[serde(default)]
    fee: u128,
    #[serde(default)]
    undelegate: bool,
}

#[axum::debug_handler]
async fn transfer(
    State(state): State<AppState>,
    Json(req): Json<TransferRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !ADDRESS_REGEX_COMPILED.is_match(&req.to) {
        return Err(ApiError {
            code: 400,
            message: "Invalid recipient address format".to_string(),
            details: None,
        });
    }
    if req.amount == 0 {
        return Err(ApiError {
            code: 400,
            message: "Transfer amount must be greater than zero".to_string(),
            details: None,
        });
    }

    let sender_address = state.wallet.address();
    let (sk, _pk) = match state.wallet.get_keypair() {
        Ok(kp) => kp,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to load node wallet keypair".to_string(),
                details: Some(e.to_string()),
            })
        }
    };
    let chain_id =
        crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed) as u32;
    // STORAGE FEE (2026-10-11): the required fee is now floor + storage
    // for the tx's STATE bytes (inputs consumed + outputs created). The
    // tx is not built yet, so compute the state component from the parts
    // we know: 1 input (64-char hex tx id + output index) + 2 outputs
    // (recipient + change = 2 x (64-char address + amount + 32-byte
    // commitment)) — matching validate_structure_pre_creation's model so
    // the charged fee always clears the pre-creation gate. A slack byte
    // margin absorbs any shape drift (e.g. the change output dropping).
    let state_bytes_estimate: usize = (64 + 4) + 2 * (64 + 16 + 32) + 8;
    let fee = req
        .fee
        .max(crate::transaction::min_tx_floor_total(state_bytes_estimate));

    // Serialize local-wallet UTXO selection against concurrent /transfer
    // calls: the read of pending mempool inputs and the mempool insert must
    // be one atomic section. Without this, N concurrent requests snapshot
    // the same pending set, all select the SAME smallest UTXO, and build
    // byte-identical transactions - N-1 then fail as "Duplicate
    // transaction" (observed live: 18/20 concurrent same-wallet transfers
    // rejected). Local wallets only; remote/Gossiped transactions are not
    // gated.
    let _selection_guard = state.local_wallet_selection.lock().await;
    // Select an unspendable UTXO owned by this wallet with enough value to cover
    // amount + fee. Prefer the smallest sufficient UTXO to limit change churn.
    // Also exclude UTXOs already referenced by pending mempool transactions to
    // avoid double-spend rejections when submitting multiple rapid transfers.
    let utxos_guard = state.utxos.read().await;
    let pending_inputs: std::collections::HashSet<String> = {
        let mempool_guard = state.mempool.read().await;
        let mut inputs = std::collections::HashSet::new();
        for tx in mempool_guard.get_pending_transactions().await {
            for input in &tx.inputs {
                inputs.insert(format!("{}_{}", input.tx_id, input.output_index));
            }
        }
        inputs
    };
    // Review follow-up F3: checked arithmetic — an attacker-supplied u128::MAX
    // fee must reject, not wrap.
    let needed = match req.amount.checked_add(fee) {
        Some(n) => n,
        None => {
            return Err(ApiError {
                code: 400,
                message: "amount + fee overflows u128".to_string(),
                details: None,
            })
        }
    };
    let mut candidates: Vec<(String, u128)> = utxos_guard
        .iter()
        .filter(|(id, u)| {
            u.address == sender_address
                && u.amount >= needed
                && !pending_inputs.contains(id.as_str())
        })
        .map(|(id, u)| (id.clone(), u.amount))
        .collect();
    candidates.sort_by_key(|(_, amt)| *amt);
    let (utxo_id, utxo_amount) = match candidates.into_iter().next() {
        Some(c) => c,
        None => {
            return Err(ApiError {
                code: 400,
                message: "Insufficient spendable balance in node wallet".to_string(),
                details: Some(format!(
                    "No UTXO owned by {} covers amount {} + fee {}",
                    sender_address, req.amount, fee
                )),
            })
        }
    };
    let (tx_input_id, output_index) = match utxo_id.rsplit_once('_') {
        Some((tx_id, idx)) => {
            let idx: u32 = idx.parse().unwrap_or(0);
            (tx_id.to_string(), idx)
        }
        None => (utxo_id.clone(), 0u32),
    };
    let inputs = vec![crate::transaction::Input {
        tx_id: tx_input_id,
        output_index,
    }];
    drop(utxos_guard);

    let change = utxo_amount.saturating_sub(needed);
    let mut outputs = vec![crate::transaction::Output {
        address: req.to.clone(),
        amount: req.amount,
        homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(req.amount, &[0u8; 32]),
    }];
    if change > 0 {
        outputs.push(crate::transaction::Output {
            address: sender_address.clone(),
            amount: change,
            homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(change, &[0u8; 32]),
        });
    }

    let config = crate::transaction::TransactionConfig {
        sender: sender_address.clone(),
        receiver: req.to.clone(),
        amount: req.amount,
        fee,
        gas_limit: 50000,
        gas_price: 1,
        priority_fee: 0,
        inputs,
        outputs,
        metadata: Some(HashMap::new()),
        tx_timestamps: Arc::new(RwLock::new(HashMap::new())),
        chain_id,
        tx_kind: crate::transaction::TransactionKind::Transfer,
    };

    let tx = match Transaction::new(
        config,
        &sk,
        &qanto_consensus_primitives::consensus_parameters::ConsensusParametersV2::for_testnet_candidate(),
        0,
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to construct signed transfer transaction".to_string(),
                details: Some(e.to_string()),
            })
        }
    };

    if let Err(e) = crate::rpc_backend::ingest_transaction_locally_and_broadcast(
        tx.clone(),
        &state.mempool,
        &state.utxos,
        &state.dag,
        &state.p2p_command_sender,
    )
    .await
    {
        return Err(ApiError {
            code: 500,
            message: "Failed to broadcast transfer transaction".to_string(),
            details: Some(e),
        });
    }

    info!(
        "Transfer {} submitted from {} to {}",
        tx.id, sender_address, req.to
    );
    Ok(Json(serde_json::json!({
        "tx_id": tx.id,
        "sender": sender_address,
        "receiver": req.to,
        "amount": req.amount.to_string(),
        "fee": fee.to_string(),
    })))
}

/// QCP-021: build + submit a Delegate (or Undelegate) transaction from the
/// node wallet. Mirrors `/transfer`'s selection + fee logic; the receiver is
/// the canonical per-pair escrow address, the kind is Delegate, and the
/// validator target travels in metadata (V1 path) — signature-covered by the
/// legacy signing payload. The block gate enforces the activation height and
/// the escrow output shape; the mempool requires the validator metadata.
#[tracing::instrument(skip(state), fields(validator = %req.validator), name = "api.delegate")]
#[axum::debug_handler]
async fn delegate(
    State(state): State<AppState>,
    Json(req): Json<DelegateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !ADDRESS_REGEX_COMPILED.is_match(&req.validator) {
        return Err(ApiError {
            code: 400,
            message: "Invalid validator address format".to_string(),
            details: None,
        });
    }
    if req.amount == 0 {
        return Err(ApiError {
            code: 400,
            message: "Delegation amount must be greater than zero".to_string(),
            details: None,
        });
    }
    // The target must be a REGISTERED validator (fail-closed; mirrors
    // process_delegate's registered-check without the cache accounting).
    if !state.dag.validators.contains_key(&req.validator) {
        return Err(ApiError {
            code: 400,
            message: "Target validator is not registered".to_string(),
            details: None,
        });
    }
    let chain_id =
        crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed) as u32;
    let sender_address = state.wallet.address();
    let escrow =
        crate::delegation::delegation_escrow_address_v2(chain_id, &sender_address, &req.validator)
            .map_err(|e| ApiError {
                code: 400,
                message: "Escrow derivation failed".to_string(),
                details: Some(e),
            })?;

    let (sk, _pk) = match state.wallet.get_keypair() {
        Ok(kp) => kp,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to load node wallet keypair".to_string(),
                details: Some(e.to_string()),
            })
        }
    };
    let state_bytes_estimate: usize = (64 + 4) + 2 * (64 + 16 + 32) + 8;
    let fee = req
        .fee
        .max(crate::transaction::min_tx_floor_total(state_bytes_estimate));

    let _selection_guard = state.local_wallet_selection.lock().await;
    let utxos_guard = state.utxos.read().await;
    let pending_inputs: std::collections::HashSet<String> = {
        let mempool_guard = state.mempool.read().await;
        let mut inputs = std::collections::HashSet::new();
        for tx in mempool_guard.get_pending_transactions().await {
            for input in &tx.inputs {
                inputs.insert(format!("{}_{}", input.tx_id, input.output_index));
            }
        }
        inputs
    };
    // Review follow-up F3: checked arithmetic — an attacker-supplied u128::MAX
    // fee must reject, not wrap.
    let needed = match req.amount.checked_add(fee) {
        Some(n) => n,
        None => {
            return Err(ApiError {
                code: 400,
                message: "amount + fee overflows u128".to_string(),
                details: None,
            })
        }
    };
    // QCP-021 input selection (live-caught accounting fix 2026-10-13): a
    // DELEGATE spends the delegator's own wallet coins; an UNDELEGATE
    // spends the ESCROW's coins — previously it picked the wallet's UTXO,
    // so the weight map decremented while the escrowed coins never moved.
    let input_owner: &str = if req.undelegate {
        &escrow
    } else {
        &sender_address
    };
    let mut chosen: Option<(String, u128)> = None;
    for (utxo_id, utxo) in utxos_guard.iter() {
        if utxo.address == input_owner
            && utxo.amount >= needed
            && !pending_inputs.contains(utxo_id)
        {
            match &chosen {
                Some((_, best)) if *best <= utxo.amount => {}
                _ => chosen = Some((utxo_id.clone(), utxo.amount)),
            }
        }
    }
    let (utxo_id, utxo_amount) = match chosen {
        Some(c) => c,
        None => {
            return Err(ApiError {
                code: 400,
                message: if req.undelegate {
                    "Escrow has no single UTXO covering amount + fee (fragmented escrow? \
                     undelegate the full escrow balance)"
                        .to_string()
                } else {
                    "No UTXO covers delegation amount + fee".to_string()
                },
                details: Some(format!(
                    "requested {} + fee {} from {}",
                    req.amount, fee, input_owner
                )),
            })
        }
    };
    let (tx_input_id, output_index) = match utxo_id.rsplit_once('_') {
        Some((tx_id, idx)) => (tx_id.to_string(), idx.parse().unwrap_or(0)),
        None => (utxo_id.clone(), 0u32),
    };
    let inputs = vec![crate::transaction::Input {
        tx_id: tx_input_id,
        output_index,
    }];
    drop(utxos_guard);

    // Output shape:
    // - delegate: amount -> escrow, change -> sender (fee from wallet change)
    // - undelegate: amount -> sender (coins return), change -> ESCROW (the shape fn
    //   requires escrow change; the fee is consumed from the escrow's coins so the
    //   weight delta amount+fee matches the coin delta)
    let first_output_address = if req.undelegate {
        sender_address.clone()
    } else {
        escrow.clone()
    };
    let change_address = if req.undelegate {
        escrow.clone()
    } else {
        sender_address.clone()
    };
    let change = utxo_amount.saturating_sub(needed);    let mut outputs = vec![crate::transaction::Output {
        address: first_output_address,
        amount: req.amount,
        homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(req.amount, &[0u8; 32]),
    }];
    if change > 0 {
        outputs.push(crate::transaction::Output {
            address: change_address,
            amount: change,
            homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(change, &[0u8; 32]),
        });
    }

    let mut metadata = HashMap::new();
    metadata.insert("validator".to_string(), req.validator.clone());
    if req.undelegate {
        metadata.insert("undelegate".to_string(), "true".to_string());
    }
    let config = crate::transaction::TransactionConfig {
        sender: sender_address.clone(),
        receiver: escrow.clone(),
        amount: req.amount,
        fee,
        gas_limit: 50000,
        gas_price: 1,
        priority_fee: 0,
        inputs,
        outputs,
        metadata: Some(metadata),
        tx_timestamps: Arc::new(RwLock::new(HashMap::new())),
        chain_id,
        tx_kind: crate::transaction::TransactionKind::Delegate,
    };
    let tx = match Transaction::new(
        config,
        &sk,
        &qanto_consensus_primitives::consensus_parameters::ConsensusParametersV2::for_testnet_candidate(),
        0,
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to construct signed delegation transaction".to_string(),
                details: Some(e.to_string()),
            })
        }
    };
    if let Err(e) = crate::rpc_backend::ingest_transaction_locally_and_broadcast(
        tx.clone(),
        &state.mempool,
        &state.utxos,
        &state.dag,
        &state.p2p_command_sender,
    )
    .await
    {
        return Err(ApiError {
            code: 500,
            message: "Failed to broadcast delegation transaction".to_string(),
            details: Some(e),
        });
    }
    info!(
        "Delegation {} submitted from {} to validator {} (undelegate={})",
        tx.id, sender_address, req.validator, req.undelegate
    );
    Ok(Json(serde_json::json!({
        "tx_id": tx.id,
        "sender": sender_address,
        "validator": req.validator,
        "escrow": escrow,
        "amount": req.amount.to_string(),
        "fee": fee.to_string(),
        "undelegate": req.undelegate,
    })))
}

/// QCP-023 Phase-1: native governance intake. Builds a Proposal- or Vote-kind
/// transaction signed by the node wallet, paying the protocol governance sink
/// (`governance_tx::GOVERNANCE_SINK_ADDRESS`), and ingests it exactly like
/// `/delegate` does. Below GOVERNANCE_ACTIVATION_HEIGHT the producer holds the
/// tx (logged), so submissions before the gate are queued, not lost.
#[tracing::instrument(skip(state, req), name = "api.governance")]
async fn governance_submit(
    State(state): State<AppState>,
    Json(req): Json<GovernanceRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let proposal = match req.action.as_str() {
        "propose" => true,
        "vote" => false,
        other => {
            return Err(ApiError {
                code: 400,
                message: format!("action must be \"propose\" or \"vote\", got {other:?}"),
                details: None,
            })
        }
    };

    let mut metadata = HashMap::new();
    if proposal {
        if !req.title.is_empty() {
            metadata.insert("proposal_title".to_string(), req.title.clone());
        }
        if !req.description.is_empty() {
            metadata.insert("proposal_description".to_string(), req.description.clone());
        }
        let ptype = if req.proposal_type.is_empty() {
            "Signal".to_string()
        } else {
            req.proposal_type.clone()
        };
        metadata.insert("proposal_type".to_string(), ptype.clone());
        if ptype == "UpdateRule" {
            if req.rule_name.is_empty() || req.rule_value.is_none() {
                return Err(ApiError {
                    code: 400,
                    message: "UpdateRule proposals require rule_name and rule_value".to_string(),
                    details: None,
                });
            }
            metadata.insert("rule_name".to_string(), req.rule_name.clone());
            metadata.insert(
                "rule_value".to_string(),
                req.rule_value.unwrap_or(0.0).to_string(),
            );
        }
    } else {
        if req.proposal_id.trim().is_empty() || req.vote_for.is_none() {
            return Err(ApiError {
                code: 400,
                message: "votes require proposal_id and vote_for".to_string(),
                details: None,
            });
        }
        metadata.insert(
            "proposal_id".to_string(),
            req.proposal_id.trim().to_string(),
        );
        metadata.insert("vote_for".to_string(), req.vote_for.unwrap().to_string());
    }

    let chain_id =
        crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed) as u32;
    let sender_address = state.wallet.address();
    let (sk, _pk) = match state.wallet.get_keypair() {
        Ok(kp) => kp,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to load node wallet keypair".to_string(),
                details: Some(e.to_string()),
            })
        }
    };

    // The governance tx pays its 1-base-unit dust to the keyless protocol
    // sink; the fee covers the state it creates. Same UTXO-selection shape as
    // /delegate (wallet coins only, pending inputs excluded).
    let amount: u128 = 1;
    let state_bytes_estimate: usize = (64 + 4) + 2 * (64 + 16 + 32) + 8 + 128;
    let fee = req
        .fee
        .max(crate::transaction::min_tx_floor_total(state_bytes_estimate));

    let _selection_guard = state.local_wallet_selection.lock().await;
    let utxos_guard = state.utxos.read().await;
    let pending_inputs: std::collections::HashSet<String> = {
        let mempool_guard = state.mempool.read().await;
        let mut inputs = std::collections::HashSet::new();
        for tx in mempool_guard.get_pending_transactions().await {
            for input in &tx.inputs {
                inputs.insert(format!("{}_{}", input.tx_id, input.output_index));
            }
        }
        inputs
    };
    // Review follow-up F3: checked arithmetic — an attacker-supplied u128::MAX
    // fee must reject, not wrap.
    let needed = match amount.checked_add(fee) {
        Some(n) => n,
        None => {
            return Err(ApiError {
                code: 400,
                message: "amount + fee overflows u128".to_string(),
                details: None,
            })
        }
    };
    let mut chosen: Option<(String, u128)> = None;
    for (utxo_id, utxo) in utxos_guard.iter() {
        if utxo.address == sender_address
            && utxo.amount >= needed
            && !pending_inputs.contains(utxo_id)
        {
            match &chosen {
                Some((_, best)) if *best <= utxo.amount => {}
                _ => chosen = Some((utxo_id.clone(), utxo.amount)),
            }
        }
    }
    let (utxo_id, utxo_amount) = match chosen {
        Some(c) => c,
        None => {
            return Err(ApiError {
                code: 400,
                message: "No UTXO covers the governance dust + fee".to_string(),
                details: Some(format!(
                    "requested {amount} + fee {fee} from {sender_address}"
                )),
            })
        }
    };
    let (tx_input_id, output_index) = match utxo_id.rsplit_once('_') {
        Some((tx_id, idx)) => (tx_id.to_string(), idx.parse().unwrap_or(0)),
        None => (utxo_id.clone(), 0u32),
    };
    let inputs = vec![crate::transaction::Input {
        tx_id: tx_input_id,
        output_index,
    }];
    drop(utxos_guard);

    let change = utxo_amount.saturating_sub(needed);
    let mut outputs = vec![crate::transaction::Output {
        address: crate::governance_tx::GOVERNANCE_SINK_ADDRESS.to_string(),
        amount,
        homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(amount, &[0u8; 32]),
    }];
    if change > 0 {
        outputs.push(crate::transaction::Output {
            address: sender_address.clone(),
            amount: change,
            homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(change, &[0u8; 32]),
        });
    }

    let config = crate::transaction::TransactionConfig {
        sender: sender_address.clone(),
        receiver: crate::governance_tx::GOVERNANCE_SINK_ADDRESS.to_string(),
        amount,
        fee,
        gas_limit: 50000,
        gas_price: 1,
        priority_fee: 0,
        inputs,
        outputs,
        metadata: Some(metadata),
        tx_timestamps: Arc::new(RwLock::new(HashMap::new())),
        chain_id,
        tx_kind: if proposal {
            crate::transaction::TransactionKind::Proposal
        } else {
            crate::transaction::TransactionKind::Vote
        },
    };
    let tx = match Transaction::new(
        config,
        &sk,
        &qanto_consensus_primitives::consensus_parameters::ConsensusParametersV2::for_testnet_candidate(),
        0,
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            return Err(ApiError {
                code: 500,
                message: "Failed to construct signed governance transaction".to_string(),
                details: Some(e.to_string()),
            })
        }
    };
    let action_label = if proposal { "proposal" } else { "vote" };
    if let Err(e) = crate::rpc_backend::ingest_transaction_locally_and_broadcast(
        tx.clone(),
        &state.mempool,
        &state.utxos,
        &state.dag,
        &state.p2p_command_sender,
    )
    .await
    {
        return Err(ApiError {
            code: 500,
            message: "Failed to broadcast governance transaction".to_string(),
            details: Some(e),
        });
    }
    info!(
        "GOVERNANCE {} submitted tx={} from {} (kind={:?})",
        action_label.to_uppercase(),
        tx.id,
        sender_address,
        tx.transaction_kind
    );
    Ok(Json(serde_json::json!({
        "tx_id": tx.id,
        "action": req.action,
        "sender": sender_address,
        "kind": format!("{:?}", tx.transaction_kind),
        "amount": amount.to_string(),
        "fee": fee.to_string(),
        "note": "held by the producer until GOVERNANCE_ACTIVATION_HEIGHT (8000); dispatches to the SAGA tally at/above it"
    })))
}


#[tracing::instrument(skip(state, tx_list), fields(batch_size = tx_list.len()), name = "api.submit_transactions")]
async fn submit_transactions(
    State(state): State<AppState>,
    Json(tx_list): Json<Vec<Transaction>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    debug!("Batch submit: {} transactions", tx_list.len());

    if tx_list.is_empty() {
        return Ok(Json(serde_json::json!({"accepted": [], "rejected": []})));
    }

    state
        .transactions_submitted
        .fetch_add(tx_list.len() as u64, std::sync::atomic::Ordering::Relaxed);

    // Lock UTXOs once for batch verification with timing
    debug!("Acquiring UTXOs read lock (batch)");
    let lock_start = Instant::now();
    let utxos_read_guard = state.utxos.read().await;
    let lock_elapsed = lock_start.elapsed();
    debug!("UTXOs read lock acquired (batch) in {:?}", lock_elapsed);

    // ΩMEGA preliminary checks (sequential, lightweight)
    let mut omega_ok: Vec<bool> = Vec::with_capacity(tx_list.len());
    let mut rejected: Vec<serde_json::Value> = Vec::new();
    for tx in tx_list.iter() {
        let tx_hash_bytes = match hex::decode(&tx.id) {
            Ok(bytes) => bytes,
            Err(_) => {
                rejected.push(
                    serde_json::json!({"id": tx.id, "error": "Invalid transaction ID format"}),
                );
                omega_ok.push(false);
                continue;
            }
        };
        let tx_hash = H256::from_slice(&tx_hash_bytes);
        if !reflect_on_action(tx_hash).await {
            error!("ΛΣ-ΩMEGA rejected transaction {}", tx.id);
            rejected.push(
                serde_json::json!({"id": tx.id, "error": "System unstable, transaction rejected"}),
            );
            omega_ok.push(false);
        } else {
            omega_ok.push(true);
        }
    }

    // Parallel signature verification across the batch
    let consensus_params = state.dag.consensus_params.as_ref();
    let height = 0u64;
    let sig_ok_all =
        Transaction::verify_signatures_batch_parallel(&tx_list, consensus_params, height);

    // Parallel UTXO/DAG verification with bounded concurrency via semaphore
    let verification_semaphore = Arc::new(tokio::sync::Semaphore::new(
        state.config.mempool.parallel_verification_threads,
    ));
    let verify_results = Transaction::verify_batch_parallel(
        &tx_list,
        &utxos_read_guard,
        &verification_semaphore,
        consensus_params,
        height,
    );

    // Collect accepted and rejected
    let mut accepted_ids: Vec<String> = Vec::new();
    let mut accepted_txs: Vec<Transaction> = Vec::new();

    for (i, res) in verify_results.into_iter().enumerate() {
        let tx = &tx_list[i];
        if !omega_ok[i] {
            // Already rejected above with reason added
            continue;
        }
        if !sig_ok_all[i] {
            rejected.push(
                serde_json::json!({"id": tx.id, "error": "Quantum signature verification failed"}),
            );
            continue;
        }
        match res {
            Ok(()) => {
                accepted_ids.push(tx.id.clone());
                accepted_txs.push(tx.clone());
            }
            Err(e) => {
                warn!("Transaction {} failed verification via API: {}", tx.id, e);
                rejected.push(serde_json::json!({"id": tx.id, "error": e.to_string()}));
            }
        }
    }

    // Batch-ingest accepted transactions into local mempool
    if !accepted_txs.is_empty() {
        let (mp_accepted, mp_rejected) = {
            let mempool_guard = state.mempool.read().await;
            mempool_guard
                .add_transaction_batch(accepted_txs.clone(), &utxos_read_guard, &state.dag)
                .await
        };

        // Reconcile mempool outcomes with accepted list
        let mp_acc_set: HashSet<String> = mp_accepted.into_iter().collect();
        accepted_ids.retain(|id| mp_acc_set.contains(id));
        for (id, err) in mp_rejected {
            rejected.push(serde_json::json!({"id": id, "error": format!("Mempool ingestion failed: {}", err)}));
        }
    }

    // Broadcast accepted transactions via P2P as a single batch
    if !accepted_ids.is_empty() {
        if let Err(e) = state
            .p2p_command_sender
            .send(P2PCommand::BroadcastTransactionBatch(accepted_txs.clone()))
            .await
        {
            error!("Failed to broadcast transaction batch: {}", e);
            // On failure, mark all as rejected with a generic error
            let drained = std::mem::take(&mut accepted_ids);
            for tx_id in drained {
                rejected.push(serde_json::json!({"id": tx_id, "error": "Internal server error"}));
            }
        }
    }

    state.transactions_accepted.fetch_add(
        accepted_ids.len() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    state
        .transactions_rejected
        .fetch_add(rejected.len() as u64, std::sync::atomic::Ordering::Relaxed);

    info!(
        "Batch submit via API: accepted={}, rejected={}",
        accepted_ids.len(),
        rejected.len()
    );
    Ok(Json(
        serde_json::json!({ "accepted": accepted_ids, "rejected": rejected }),
    ))
}

/// Retrieves a specific block by its ID.
async fn get_block(
    State(state): State<AppState>,
    AxumPath(id_str): AxumPath<String>,
) -> Result<Json<QantoBlock>, StatusCode> {
    if id_str.len() > 128 || id_str.is_empty() {
        warn!("Invalid block ID length: {id_str}");
        return Err(StatusCode::BAD_REQUEST);
    }
    let block_data = state
        .dag
        .blocks
        .get(&id_str)
        .map(|entry| entry.value().clone())
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(block_data))
}

/// Returns detailed information about the entire DAG structure.
async fn get_dag(State(state): State<AppState>) -> Result<Json<DagInfo>, StatusCode> {
    let block_count = state.dag.blocks.len();
    let _tip_count = state.dag.tips.len();
    let validator_count = state.dag.validators.len();
    // Report the difficulty ACTUALLY IN FORCE — the value the protocol
    // enforces — not the raw SAGA `base_difficulty` epoch rule. The rule is a
    // governance input and stays dormant until the difficulty retarget
    // activates; `get_current_difficulty()` returns GENESIS_DIFFICULTY until
    // then and the live retarget state afterwards. This is a telemetry-only
    // fix: neither mining nor validation difficulty changes here.
    let current_difficulty = state.dag.get_current_difficulty().await as u128;
    let num_chains_val = *state.dag.num_chains.read().await;

    let latest_block_timestamp = state
        .dag
        .blocks
        .iter()
        .map(|b| b.value().timestamp)
        .max()
        .unwrap_or(0);

    Ok(Json(DagInfo {
        block_count,
        tip_count: state.dag.tips.iter().map(|t_set| t_set.value().len()).sum(),
        current_difficulty,
        target_block_time: state.dag.target_block_time,
        validator_count,
        num_chains: num_chains_val,
        latest_block_timestamp,
    }))
}

/// Paginated block search with backward-compatible plain ID array fallback.
/// Query: ?limit=200&offset=0&search=TERM&full=true
async fn handle_blocks(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = params.limit.unwrap_or(200).min(500);
    let offset = params.offset.unwrap_or(0);
    let full = params.full.unwrap_or(false);
    let has_params = params.limit.is_some()
        || params.offset.is_some()
        || params.search.is_some()
        || params.full.is_some();

    // Collect block IDs with timestamps for sorting (newest first)
    let mut id_ts: Vec<(String, u64, String, String)> = state
        .dag
        .blocks
        .iter()
        .map(|entry| {
            let b = entry.value();
            (
                entry.key().clone(),
                b.timestamp,
                b.validator.clone(),
                b.miner.clone(),
            )
        })
        .collect();
    id_ts.sort_by_key(|&(_, ts, ..)| std::cmp::Reverse(ts));

    if let Some(ref search) = params.search {
        let s = search.to_lowercase();
        id_ts.retain(|e| {
            e.0.to_lowercase().contains(&s)
                || e.2.to_lowercase().contains(&s)
                || e.3.to_lowercase().contains(&s)
        });
    }

    let total = id_ts.len();

    // Backward compatible: no params → plain array of block IDs (explorer.html
    // expects this)
    if !has_params {
        let ids: Vec<String> = id_ts.into_iter().map(|e| e.0).collect();
        return Ok(Json(serde_json::json!(ids)));
    }

    let page_ids: Vec<String> = id_ts
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|e| e.0)
        .collect();

    if full {
        let data: Vec<serde_json::Value> = page_ids
            .iter()
            .filter_map(|id| {
                state.dag.blocks.get(id).map(|entry| {
                    let b = entry.value();
                    serde_json::json!({
                        "id": id, "chain_id": b.chain_id, "height": b.height,
                        "timestamp": b.timestamp, "validator": &b.validator,
                        "miner": &b.miner, "difficulty": b.difficulty, "nonce": b.nonce,
                        "tx_count": b.transactions.len(), "reward": b.reward.to_string(),
                        "merkle_root": &b.merkle_root, "parents": &b.parents, "epoch": b.epoch,
                    })
                })
            })
            .collect();
        Ok(Json(serde_json::json!({
            "blocks": data, "total": total, "limit": limit, "offset": offset
        })))
    } else {
        Ok(Json(serde_json::json!({
            "block_ids": page_ids, "total": total, "limit": limit, "offset": offset
        })))
    }
}

/// A simple health check endpoint.
async fn health_check() -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(serde_json::json!({ "status": "healthy" })))
}

// === Sprint 2: Observability Layer REST Endpoints ===
// All endpoints below query live DAG state, UTXO maps, Saga pallets, and
// global metrics. Zero placeholder logic.

/// Retrieves full details of a specific transaction including block info.
async fn get_tx_details(
    State(state): State<AppState>,
    AxumPath(hash): AxumPath<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if hash.is_empty() || hash.len() > 128 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let opt_tx: Option<IndexedTransaction> = state.dag.get_indexed_transaction(&hash);
    if let Some(indexed_tx) = opt_tx {
        Ok(Json(serde_json::json!({
            "id": indexed_tx.tx.id,
            "sender": indexed_tx.tx.sender,
            "receiver": indexed_tx.tx.receiver,
            "amount": indexed_tx.tx.amount.to_string(),
            "fee": indexed_tx.tx.fee.to_string(),
            "gas_limit": indexed_tx.tx.gas_limit.to_string(),
            "gas_used": indexed_tx.tx.gas_used.to_string(),
            "gas_price": indexed_tx.tx.gas_price.to_string(),
            "priority_fee": indexed_tx.tx.priority_fee.to_string(),
            "inputs": indexed_tx.tx.inputs,
            "outputs": indexed_tx.tx.outputs,
            "timestamp": indexed_tx.tx.timestamp,
            "metadata": indexed_tx.tx.metadata,
            "signature": indexed_tx.tx.signature,
            "fee_breakdown": indexed_tx.tx.fee_breakdown,
            "transaction_kind": format!("{:?}", indexed_tx.tx.transaction_kind).to_uppercase(),
            "block_id": indexed_tx.block_id,
            "block_height": indexed_tx.block_height,
            "transaction": indexed_tx.tx,
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

/// Retrieves address balance, UTXOs, and bounded transaction history.
async fn get_address_details(
    State(state): State<AppState>,
    AxumPath(address): AxumPath<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !ADDRESS_REGEX_COMPILED.is_match(&address) {
        warn!("Invalid address format for details check: {address}");
        return Err(StatusCode::BAD_REQUEST);
    }

    // 1. Fetch balance
    let utxos_read_guard = state.utxos.read().await;
    let balance_resp = make_balance_response(&utxos_read_guard, &address);

    // 2. Fetch UTXO set (convert to JSON to avoid u128 serialization panic)
    let filtered_utxos: Vec<serde_json::Value> = utxos_read_guard
        .values()
        .filter(|utxo_item| utxo_item.address == address)
        .map(|u| {
            serde_json::json!({
                "address": u.address,
                "amount": u.amount.to_string(),
                "tx_id": u.tx_id,
                "output_index": u.output_index,
                "explorer_link": u.explorer_link,
            })
        })
        .collect();
    drop(utxos_read_guard);

    // 3. Fetch transaction history (bounded to latest 100 for safety)
    let mut txs: Vec<IndexedTransaction> = state.dag.get_address_history(&address);
    txs.sort_by_key(|t| std::cmp::Reverse(t.tx.timestamp));
    let formatted_txs: Vec<serde_json::Value> = txs
        .into_iter()
        .take(100)
        .map(|indexed_tx| {
            serde_json::json!({
                "id": indexed_tx.tx.id,
                "sender": indexed_tx.tx.sender,
                "receiver": indexed_tx.tx.receiver,
                "amount": indexed_tx.tx.amount.to_string(),
                "fee": indexed_tx.tx.fee.to_string(),
                "timestamp": indexed_tx.tx.timestamp,
                "block_id": indexed_tx.block_id,
                "block_height": indexed_tx.block_height,
                "transaction_kind": format!("{:?}", indexed_tx.tx.transaction_kind).to_uppercase(),
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "address": address,
        "balance": {
            "balance": balance_resp.balance,
            "base_units": balance_resp.base_units.to_string()
        },
        "utxos": filtered_utxos,
        "transactions": formatted_txs
    })))
}

/// Retrieves validator stake, effective stake, delegators, and proposed blocks.
async fn get_validator_details(
    State(state): State<AppState>,
    AxumPath(validator): AxumPath<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !ADDRESS_REGEX_COMPILED.is_match(&validator) {
        warn!("Invalid validator address format: {validator}");
        return Err(StatusCode::BAD_REQUEST);
    }

    // 1. Get stakes
    let self_stake = state
        .dag
        .validators
        .get(&validator)
        .map(|v| *v.value())
        .unwrap_or(0);
    let effective_stake = state.dag.get_effective_stake(&validator);

    // 2. Get delegators
    let delegators: Vec<serde_json::Value> = state
        .dag
        .delegations
        .iter()
        .filter(|entry| entry.key().1 == validator)
        .map(|entry| {
            serde_json::json!({
                "delegator": entry.key().0,
                "amount": entry.value().to_string()
            })
        })
        .collect();

    // 3. Get proposed blocks (bounded to latest 100 for safety)
    let mut blocks = state.dag.get_validator_blocks(&validator);
    blocks.sort_by_key(|b| std::cmp::Reverse(b.height));
    let formatted_blocks: Vec<serde_json::Value> = blocks
        .into_iter()
        .take(100)
        .map(|block| {
            serde_json::json!({
                "id": block.id,
                "chain_id": block.chain_id,
                "height": block.height,
                "timestamp": block.timestamp,
                "tx_count": block.transactions.len()
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "validator": validator,
        "self_stake": self_stake.to_string(),
        "effective_stake": effective_stake.to_string(),
        "delegators": delegators,
        "proposed_blocks": formatted_blocks
    })))
}

/// Retrieves details of a specific governance proposal.
async fn get_proposal_details(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if id.is_empty() || id.len() > 128 {
        return Err(StatusCode::BAD_REQUEST);
    }

    let proposals_guard = state.dag.saga.governance.proposals.read().await;
    if let Some(proposal) = proposals_guard.get(&id) {
        Ok(Json(serde_json::json!({
            "id": proposal.id,
            "proposer": proposal.proposer,
            "proposal_type": proposal.proposal_type,
            "votes_for": proposal.votes_for,
            "votes_against": proposal.votes_against,
            "status": proposal.status,
            "voters": proposal.voters,
            "creation_epoch": proposal.creation_epoch,
            "justification": proposal.justification,
            "title": proposal.title,
            "description": proposal.description,
            "cid": proposal.cid,
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

/// Retrieves bridge claim details and its minting mapping.
async fn get_bridge_claim_details(
    State(state): State<AppState>,
    AxumPath(claim): AxumPath<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if claim.is_empty() || claim.len() > 256 {
        return Err(StatusCode::BAD_REQUEST);
    }

    let opt_claim: Option<IndexedBridgeClaim> = state.dag.get_bridge_claim(&claim);
    if let Some(indexed_claim) = opt_claim {
        Ok(Json(serde_json::json!({
            "status": "PROCESSED",
            "claim_key": indexed_claim.claim_key,
            "source_chain": indexed_claim.source_chain,
            "source_tx_hash": indexed_claim.source_tx_hash,
            "recipient": indexed_claim.recipient,
            "amount": indexed_claim.amount.to_string(),
            "mint_tx_id": indexed_claim.mint_tx_id,
            "block_id": indexed_claim.block_id,
            "block_height": indexed_claim.block_height,
        })))
    } else {
        Ok(Json(serde_json::json!({
            "status": "UNPROCESSED",
            "claim_key": claim,
        })))
    }
}

/// Paginated transaction search across all confirmed blocks in the DAG.
/// Query: ?limit=50&offset=0&search=TERM
async fn handle_transactions(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0);

    let mut entries: Vec<serde_json::Value> = Vec::new();
    for block_ref in state.dag.blocks.iter() {
        let block = block_ref.value();
        let block_id = block_ref.key().clone();
        for tx in &block.transactions {
            entries.push(serde_json::json!({
                "id": &tx.id, "sender": &tx.sender, "receiver": &tx.receiver,
                "amount": tx.amount.to_string(), "fee": tx.fee.to_string(),
                "timestamp": tx.timestamp, "block_id": &block_id,
                "block_height": block.height,
                "transaction_kind": format!("{:?}", tx.transaction_kind).to_uppercase(),
            }));
        }
    }
    entries.sort_by(|a, b| {
        let ta = a.get("timestamp").and_then(|v| v.as_u64()).unwrap_or(0);
        let tb = b.get("timestamp").and_then(|v| v.as_u64()).unwrap_or(0);
        tb.cmp(&ta)
    });

    if let Some(ref search) = params.search {
        let s = search.to_lowercase();
        entries.retain(|e| {
            e.get("id")
                .and_then(|v| v.as_str())
                .is_some_and(|v| v.to_lowercase().contains(&s))
                || e.get("sender")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v.to_lowercase().contains(&s))
                || e.get("receiver")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v.to_lowercase().contains(&s))
        });
    }

    let total = entries.len();
    let paginated: Vec<_> = entries.into_iter().skip(offset).take(limit).collect();
    Ok(Json(serde_json::json!({
        "transactions": paginated, "total": total, "limit": limit, "offset": offset,
    })))
}

/// Active account balance rankings derived from the live UTXO set.
/// Query: ?limit=50&offset=0&search=ADDRESS
async fn handle_accounts(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0);

    let utxos = state.utxos.read().await;
    let mut balances: HashMap<String, u128> = HashMap::new();
    for utxo in utxos.values() {
        *balances.entry(utxo.address.clone()).or_default() += utxo.amount;
    }
    drop(utxos);

    let mut sorted: Vec<(String, u128)> = balances.into_iter().collect();
    sorted.sort_by_key(|&(_, bal)| std::cmp::Reverse(bal));

    if let Some(ref search) = params.search {
        let s = search.to_lowercase();
        sorted.retain(|(addr, _)| addr.to_lowercase().contains(&s));
    }

    let total = sorted.len();
    let paginated: Vec<_> = sorted.into_iter().skip(offset).take(limit).collect();
    let accounts: Vec<serde_json::Value> = paginated
        .into_iter()
        .map(|(addr, bal)| serde_json::json!({ "address": addr, "balance": bal.to_string() }))
        .collect();

    Ok(Json(serde_json::json!({
        "accounts": accounts, "total": total, "limit": limit, "offset": offset,
    })))
}

/// Validator stake leaderboard from the live DAG validators map.
/// Query: ?limit=50&offset=0&search=ADDRESS
async fn handle_validators(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0);

    let mut validators: Vec<(String, u128)> = state
        .dag
        .validators
        .iter()
        .map(|entry| {
            let addr = entry.key().clone();
            let effective = state.dag.get_effective_stake(&addr);
            (addr, effective)
        })
        .collect();
    validators.sort_by_key(|(_, stake)| std::cmp::Reverse(*stake));

    if let Some(ref search) = params.search {
        let s = search.to_lowercase();
        validators.retain(|(addr, _)| addr.to_lowercase().contains(&s));
    }

    let total = validators.len();
    let total_staked: u128 = validators.iter().map(|(_, s)| s).sum();
    let paginated: Vec<_> = validators.into_iter().skip(offset).take(limit).collect();
    let data: Vec<serde_json::Value> = paginated
        .into_iter()
        .map(|(addr, stake)| serde_json::json!({ "address": addr, "stake": stake.to_string() }))
        .collect();

    Ok(Json(serde_json::json!({
        "validators": data, "total": total, "total_staked": total_staked.to_string(),
        "limit": limit, "offset": offset,
    })))
}

/// Dynamic staking statistics computed from live validator state and epoch
/// rules.
async fn handle_staking_stats(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let validator_count = state.dag.validators.len();
    let total_staked: u128 = state
        .dag
        .validators
        .iter()
        .map(|entry| state.dag.get_effective_stake(entry.key()))
        .sum();

    let rules = state.dag.saga.economy.epoch_rules.read().await;
    let min_stake = rules.get("min_validator_stake").map_or(1000.0, |r| r.value);
    drop(rules);

    // Dynamic APY: inversely proportional to validator count
    // base_rate * reference_validators / current_validators
    let base_apy = 18.4_f64;
    let reference_validators = 1402_f64;
    let dynamic_apy = if validator_count > 0 {
        (base_apy * reference_validators) / validator_count as f64
    } else {
        base_apy
    };

    let epoch = state
        .dag
        .current_epoch
        .load(std::sync::atomic::Ordering::Relaxed);

    Ok(Json(serde_json::json!({
        "apy": format!("{:.2}", dynamic_apy),
        "total_staked": total_staked.to_string(),
        "validator_count": validator_count,
        "min_stake": format!("{:.0}", min_stake),
        "epoch": epoch,
    })))
}

/// Paginated list of governance proposals from the Saga governance pallet.
/// Query: ?limit=50&offset=0&search=TERM
async fn handle_governance_proposals(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0);

    let proposals = state.dag.saga.governance.proposals.read().await;
    let mut entries: Vec<serde_json::Value> = proposals
        .iter()
        .map(|(id, p)| {
            serde_json::json!({
                "id": id, "proposer": &p.proposer,
                "proposal_type": format!("{:?}", p.proposal_type),
                "votes_for": p.votes_for, "votes_against": p.votes_against,
                "status": format!("{:?}", p.status),
                "voter_count": p.voters.len(),
                "creation_epoch": p.creation_epoch,
                "justification": &p.justification,
                "title": &p.title,
                "description": &p.description,
                "cid": &p.cid,
            })
        })
        .collect();
    drop(proposals);

    entries.sort_by(|a, b| {
        let ea = a
            .get("creation_epoch")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let eb = b
            .get("creation_epoch")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        eb.cmp(&ea)
    });

    if let Some(ref search) = params.search {
        let s = search.to_lowercase();
        entries.retain(|e| {
            e.get("id")
                .and_then(|v| v.as_str())
                .is_some_and(|v| v.to_lowercase().contains(&s))
                || e.get("proposer")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v.to_lowercase().contains(&s))
                || e.get("status")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v.to_lowercase().contains(&s))
        });
    }

    let total = entries.len();
    let paginated: Vec<_> = entries.into_iter().skip(offset).take(limit).collect();
    Ok(Json(serde_json::json!({
        "proposals": paginated, "total": total, "limit": limit, "offset": offset,
    })))
}

/// Live network health and telemetry statistics from the metrics system and DAG
/// state.
/// GET /mining — live producer-pipeline phase for this node. Answers
/// "is this node mining, and where in the pipeline is it?" without log
/// grepping. Counters are per-process (reset on restart); `phase` is derived
/// in the producer registry (sync-gated > producing > pending > stalled).
async fn mining_status_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let interval_ms = state
        .config
        .block_target_ms
        .unwrap_or(state.config.target_block_time)
        .max(1);
    let (started, candidates, mined, last_block, backlog, workers) = state.mining_status.snapshot();
    let (last_reward, rewards_mined) = state.mining_status.reward_totals();
    let current_height = crate::telemetry::get_consensus_health(&state.dag).latest_block_height;
    let adaptive = state.config.adaptive_mining_enabled;
    let phase = if !state.config.mining_enabled {
        "disabled"
    } else if adaptive {
        "adaptive"
    } else {
        state.mining_status.phase(interval_ms, now)
    };
    let last_block_json = if last_block == 0 {
        serde_json::Value::Null
    } else {
        serde_json::Value::from(last_block)
    };
    let last_age_json = if last_block == 0 {
        serde_json::Value::Null
    } else {
        serde_json::Value::from(now.saturating_sub(last_block))
    };
    Ok(Json(serde_json::json!({
        "validator_id": state.config.genesis_validator,
        "producer_type": state.config.producer_type.clone().unwrap_or_else(|| "solo".to_string()),
        "mining_enabled": state.config.mining_enabled,
        "adaptive": adaptive,
        "phase": phase,
        "workers": workers,
        "candidates_created": candidates,
        "blocks_mined": mined,
        "last_block_unix": last_block_json,
        "last_block_age_secs": last_age_json,
        "sync_backlog": backlog,
        "process_start_unix": started,
        "uptime_secs": now.saturating_sub(started),
        "block_interval_ms": interval_ms,
        "now_unix": now,
        // Reward transparency: the coinbase pays the node's validator
        // account (derived from its ML-DSA public key), not whichever
        // desktop wallet happens to be viewing this endpoint.
        "reward_address": state.wallet.address(),
        "last_reward_base_units": last_reward.to_string(),
        "rewards_mined_base_units": rewards_mined.to_string(),
        "treasury_active": crate::treasury::treasury_active_at(current_height),
        "treasury_activation_height": crate::treasury::TREASURY_ACTIVATION_HEIGHT,
        "treasury_percent": crate::treasury::TREASURY_PERCENTAGE as u64,
    })))
}

/// Stale-while-revalidate cache for `GET /stats`.
///
/// The handler performs four O(n) scans over the whole DAG and UTXO set on
/// every request: the per-block transaction aggregates (with a
/// `bincode::serialize` per transaction), the latest-timestamp max, the
/// per-validator block count, and the UTXO set size (with a serialization per
/// UTXO). Measured at 23,342 blocks that is p50 335 ms / p95 433 ms — 4.3x the
/// 100 ms bar — and the desktop-wallet watchdog polls this endpoint, so it is a
/// real hot path rather than a benchmark artifact.
///
/// Every value is a historical aggregate, so a document that is a few seconds
/// old is just as meaningful for monitoring as a fresh one. We therefore serve
/// the last computed document immediately and refresh it in the background:
/// responses are bounded by the TTL, and the data is at most one TTL plus one
/// recompute old. The first request after boot still computes inline so a
/// caller is never served an empty document.
static STATS_CACHE: std::sync::OnceLock<
    tokio::sync::RwLock<Option<(std::time::Instant, Arc<serde_json::Value>)>>,
> = std::sync::OnceLock::new();
static STATS_REFRESHING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// How long a computed `/stats` document is served before a background refresh
/// is triggered. Override with `QANTO_STATS_TTL_SECS` (default 5s, roughly four
/// block intervals at the 1s target).
fn stats_cache_ttl() -> std::time::Duration {
    static TTL_SECS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let secs = *TTL_SECS.get_or_init(|| {
        parse_stats_ttl_secs(std::env::var("QANTO_STATS_TTL_SECS").ok().as_deref(), 5)
    });
    std::time::Duration::from_secs(secs)
}

/// Parse `QANTO_STATS_TTL_SECS`, falling back to `default` when the variable is
/// absent, unparseable, or non-positive.
fn parse_stats_ttl_secs(raw: Option<&str>, default: u64) -> u64 {
    raw.and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

/// How a `/stats` request should be served, given the age of the cached
/// document. See [`STATS_CACHE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatsServePlan {
    /// The cached document is younger than the TTL — serve it as-is.
    Fresh,
    /// The cached document is older than the TTL — serve it now and refresh it
    /// in the background.
    StaleAndRefresh,
    /// Nothing is cached — compute inline so the caller is never served an
    /// empty document.
    Cold,
}

fn stats_serve_plan(
    computed_at: Option<std::time::Instant>,
    ttl: std::time::Duration,
) -> StatsServePlan {
    match computed_at {
        None => StatsServePlan::Cold,
        Some(at) if at.elapsed() < ttl => StatsServePlan::Fresh,
        Some(_) => StatsServePlan::StaleAndRefresh,
    }
}

/// `GET /stats`, cached. See [`STATS_CACHE`] for the rationale.
async fn handle_network_stats(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let ttl = stats_cache_ttl();
    let cache = || std::sync::OnceLock::get_or_init(&STATS_CACHE, || tokio::sync::RwLock::new(None));

    let plan = {
        let guard = cache().read().await;
        stats_serve_plan(guard.as_ref().map(|(computed_at, _)| *computed_at), ttl)
    };

    match plan {
        // 1. Fresh cache hit — return immediately.
        StatsServePlan::Fresh => {
            let value = cache().read().await.as_ref().unwrap().1.clone();
            Ok(Json(value.as_ref().clone()))
        }
        // 2. Stale — kick off a background refresh and serve the stale document now.
        StatsServePlan::StaleAndRefresh => {
            let stale = cache().read().await.as_ref().unwrap().1.clone();
            if !STATS_REFRESHING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                let state = state.clone();
                // The recompute is CPU-bound (a full DAG + UTXO scan with a
                // serialization per transaction), so it runs under
                // `block_in_place`: that tells the multi-thread runtime to
                // move this worker's other tasks elsewhere before blocking,
                // so the scan does not stall request handling.
                //
                // `spawn_blocking` + `Handle::block_on` was tried and
                // REVERTED: with it `/stats` stopped answering entirely (every
                // request hit the 30 s server timeout, HTTP 408, while `/dag`
                // stayed at 27 ms). Plain `tokio::spawn` (no block_in_place)
                // also left a tail: over 300 samples at 0.2 s intervals the p95
                // was 1.14 ms but p99 was 484 ms and 2.3% of requests exceeded
                // 100 ms, because the scan monopolised a worker.
                tokio::spawn(async move {
                    let fresh = tokio::task::block_in_place(|| {
                        tokio::runtime::Handle::current()
                            .block_on(compute_network_stats(&state))
                    });
                    if let Ok(fresh) = fresh {
                        let mut guard = cache().write().await;
                        *guard = Some((std::time::Instant::now(), Arc::new(fresh)));
                    }
                    STATS_REFRESHING.store(false, std::sync::atomic::Ordering::Release);
                });
            }
            Ok(Json(stale.as_ref().clone()))
        }
        // 3. Cold (first request after boot) — compute inline so the caller is
        //    never served an empty document.
        StatsServePlan::Cold => {
            let value = compute_network_stats(&state).await?;
            let mut guard = cache().write().await;
            *guard = Some((std::time::Instant::now(), Arc::new(value.clone())));
            Ok(Json(value))
        }
    }
}

/// The uncached `/stats` computation. See [`handle_network_stats`] for why it
/// is cached.
async fn compute_network_stats(state: &AppState) -> Result<serde_json::Value, StatusCode> {
    let metrics = crate::metrics::get_global_metrics();
    let block_count = state.dag.blocks.len();
    let validator_count = state.dag.validators.len();

    // (historical counters are computed/throttled below — see HIST_STATS_CACHE)

    // Historical counters are O(entire chain) to compute. On a mature chain
    // (2026-12-17: 88k blocks / 11GB) the per-request rescan serialized every
    // transaction of every block on EVERY /stats call — minutes per request
    // (the health check's "Empty reply") and an unauthenticated DoS vector.
    // The scan is now throttled: at most one pass per 60s, cached otherwise.
    // `serialized_size` also replaces the allocate-and-count `serialize`.
    static HIST_STATS_CACHE: std::sync::Mutex<
        Option<(usize, std::time::Instant, u64, u64, u64, u64)>,
    > = std::sync::Mutex::new(None);
    let block_len = state.dag.blocks.len();
    let cached = HIST_STATS_CACHE
        .lock()
        .ok()
        .and_then(|guard| {
            guard.map(|(len, at, tx, i, o, b)| {
                if len == block_len && at.elapsed() < std::time::Duration::from_secs(60) {
                    Some((tx, i, o, b))
                } else {
                    None
                }
            })
        })
        .flatten();
    let (total_tx_count, historical_inputs_consumed, historical_outputs_created, raw_tx_bytes) =
        match cached {
            Some(c) => c,
            None => {
                let mut tx_count = 0u64;
                let mut inputs = 0u64;
                let mut outputs = 0u64;
                let mut bytes = 0u64;
                for entry in state.dag.blocks.iter() {
                    let block = entry.value();
                    tx_count += block.transactions.len() as u64;
                    for tx in &block.transactions {
                        inputs += tx.inputs.len() as u64;
                        outputs += tx.outputs.len() as u64;
                        bytes += bincode::serialized_size(tx).unwrap_or(0);
                    }
                }
                if let Ok(mut guard) = HIST_STATS_CACHE.lock() {
                    *guard = Some((
                        block_len,
                        std::time::Instant::now(),
                        tx_count,
                        inputs,
                        outputs,
                        bytes,
                    ));
                }
                (tx_count, inputs, outputs, bytes)
            }
        };

    let latest_block_timestamp = state
        .dag
        .blocks
        .iter()
        .map(|b| b.value().timestamp)
        .max()
        .unwrap_or(0);

    let current_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let num_chains = *state.dag.num_chains.read().await;
    let epoch = state
        .dag
        .current_epoch
        .load(std::sync::atomic::Ordering::Relaxed);

    let env_metrics = state.dag.saga.economy.environmental_metrics.read().await;
    let green_score = env_metrics.network_green_score;
    drop(env_metrics);

    let tps_current = metrics
        .tps_current
        .load(std::sync::atomic::Ordering::Relaxed);
    let tps_avg_1h = metrics
        .tps_average_1h
        .load(std::sync::atomic::Ordering::Relaxed);
    let tps_peak_24h = metrics
        .tps_peak_24h
        .load(std::sync::atomic::Ordering::Relaxed);
    let finality_ms = metrics
        .finality_time_ms
        .load(std::sync::atomic::Ordering::Relaxed);
    let uptime_pct = metrics
        .uptime_percentage
        .load(std::sync::atomic::Ordering::Relaxed);
    let mempool_size = metrics
        .mempool_size
        .load(std::sync::atomic::Ordering::Relaxed);
    let hash_rate = metrics
        .hash_rate_thousandths
        .load(std::sync::atomic::Ordering::Relaxed);

    let total_locked = *state.dag.total_bridge_locked.read().await;
    let total_claimed = *state.dag.total_bridge_claimed.read().await;

    let submitted = state
        .transactions_submitted
        .load(std::sync::atomic::Ordering::Relaxed);
    let accepted = state
        .transactions_accepted
        .load(std::sync::atomic::Ordering::Relaxed);
    let rejected = state
        .transactions_rejected
        .load(std::sync::atomic::Ordering::Relaxed);
    let peak_mempool = state
        .peak_mempool_size
        .load(std::sync::atomic::Ordering::Relaxed);

    // Dynamic peer count retrieval — try_send + bounded wait (same class as
    // /peers): a blocking send() hangs once the 100-slot command channel fills
    // while the p2p task stalls in init/backoff. Degrade to 0 peers instead.
    let peer_count = if let Some(native) = &state.native_network {
        native.get_connected_peers().await.len()
    } else {
        let (response_sender, response_receiver) = oneshot::channel();
        if state
            .p2p_command_sender
            .try_send(P2PCommand::GetConnectedPeers { response_sender })
            .is_ok()
        {
            // BOUNDED wait: the p2p task stalls for minutes at a time (Kademlia
            // bootstrap / reconnect backoff) during which the p2p command
            // channel fills and an unbounded response_receiver.await would
            // hang /stats forever. Fall back to the last known peer count
            // (0) when the p2p task doesn't answer within 2s.
            match tokio::time::timeout(std::time::Duration::from_secs(2), async {
                response_receiver.await.map(|peers| peers.len())
            })
            .await
            {
                Ok(count) => count.unwrap_or(0),
                Err(_) => 0,
            }
        } else {
            0
        }
    };

    // PQ-transport coverage of currently connected peers (ML-KEM workstream):
    // hybrid = channels that negotiated ML-KEM-768 + P-256; classical = the
    // classical-only fallback plus every peer on the libp2p Noise consensus
    // transport (X25519, classical-only).
    let transport_coverage = qanto_core::qanto_p2p::transport_coverage();

    // System and process metrics
    let (cpu, memory, fd_count) = crate::telemetry::get_process_metrics();

    // Consensus health parameters
    let consensus_health = crate::telemetry::get_consensus_health(&state.dag);

    // Validator reputation calculations
    let my_address = state.wallet.address();
    let blocks_produced = state
        .dag
        .blocks
        .iter()
        .filter(|entry| entry.value().validator == my_address)
        .count() as u64;

    // Storage metrics calculation
    let (db_size, data_size) =
        crate::telemetry::get_storage_metrics(&state.config.db_path, &state.config.data_dir);
    let disk_usage_pct = crate::telemetry::get_disk_usage_pct(&state.config.data_dir);

    // Active UTXOs and UTXO set size calculation
    let utxos_guard = state.utxos.read().await;
    let active_utxos = utxos_guard.len() as u64;
    let mut logical_utxo_set_size_bytes: u64 = 0;
    for (k, v) in utxos_guard.iter() {
        if let Ok(serialized) = bincode::serialize(v) {
            logical_utxo_set_size_bytes += (k.len() + serialized.len()) as u64;
        } else {
            logical_utxo_set_size_bytes +=
                (k.len() + v.address.len() + 16 + v.tx_id.len() + 4 + v.explorer_link.len()) as u64;
        }
    }
    drop(utxos_guard);

    // Efficiency metrics
    let bytes_per_transaction = if total_tx_count > 0 {
        db_size as f64 / total_tx_count as f64
    } else {
        0.0
    };
    let bytes_per_block = if block_count > 0 {
        db_size as f64 / block_count as f64
    } else {
        0.0
    };
    let state_amplification_ratio = if raw_tx_bytes > 0 {
        db_size as f64 / raw_tx_bytes as f64
    } else {
        0.0
    };
    let avg_inputs_per_tx = if total_tx_count > 0 {
        historical_inputs_consumed as f64 / total_tx_count as f64
    } else {
        0.0
    };
    let avg_outputs_per_tx = if total_tx_count > 0 {
        historical_outputs_created as f64 / total_tx_count as f64
    } else {
        0.0
    };
    let net_utxo_growth = historical_outputs_created as i64 - historical_inputs_consumed as i64;
    let average_utxo_size_bytes = if active_utxos > 0 {
        logical_utxo_set_size_bytes as f64 / active_utxos as f64
    } else {
        0.0
    };

    Ok(serde_json::json!({
        // Standard Stats
        "block_count": block_count,
        "transaction_count": total_tx_count,
        "database_size_bytes": db_size,
        "data_dir_size_bytes": data_size,
        "disk_usage_pct": disk_usage_pct,
        "total_blocks": block_count as u64,
        "total_transactions": total_tx_count,
        "active_utxos": active_utxos,
        "logical_utxo_set_size_bytes": logical_utxo_set_size_bytes,
        "average_utxo_size_bytes": average_utxo_size_bytes,
        "historical_inputs_consumed": historical_inputs_consumed,
        "avg_inputs_per_tx": avg_inputs_per_tx,
        "avg_outputs_per_tx": avg_outputs_per_tx,
        "net_utxo_growth": net_utxo_growth,
        "raw_transaction_data_bytes": raw_tx_bytes,
        "bytes_per_transaction": bytes_per_transaction,
        "bytes_per_block": bytes_per_block,
        "state_amplification_ratio": state_amplification_ratio,
        "validator_count": validator_count,
        "mempool_size": mempool_size,
        "peak_mempool_size": peak_mempool,
        "tps_current": tps_current as f64 / 1000.0,
        "tps_average_1h": tps_avg_1h as f64 / 1000.0,
        "tps_peak_24h": tps_peak_24h as f64 / 1000.0,
        "finality_ms": finality_ms,
        "uptime_percentage": uptime_pct as f64 / 10000.0,
        "hash_rate_hps": hash_rate as f64 / 1000.0,
        "num_chains": num_chains,
        "current_epoch": epoch,
        "latest_block_timestamp": latest_block_timestamp,
        "server_timestamp": current_time,
        "green_score": green_score,
        "bridge_total_locked": total_locked.to_string(),
        "bridge_total_claimed": total_claimed.to_string(),
        "transactions_submitted": submitted,
        "transactions_accepted": accepted,
        "transactions_rejected": rejected,

        // NOC & Chain Fingerprints
        "validator_id": my_address,
        "version": env!("CARGO_PKG_VERSION"),
        "chain_id": state.config.chain_id.unwrap_or(0).to_string(),
        "genesis_hash": consensus_health.genesis_hash,
        "latest_block_hash": consensus_health.latest_block_hash,
        "latest_block_height": consensus_health.latest_block_height,

        // Consensus timing health
        "latest_block_time": consensus_health.latest_block_time,
        "blocks_last_minute": consensus_health.blocks_last_minute,
        "avg_block_interval": consensus_health.avg_block_interval,

        // Node utilization metrics
        "peer_count": peer_count,
        // PQ-transport coverage of the connected peers (ML-KEM workstream):
        // how many channels are hybrid PQ vs classical-only, plus how many
        // consensus-transport connections currently run inside the
        // post-quantum consensus wrap (hybrid KEX + AEAD under libp2p Noise).
        "transport": {
            "hybrid_pq_peers": transport_coverage.hybrid_pq_peers,
            "classical_only_peers": transport_coverage.classical_only_peers,
            "total_peers": transport_coverage.total_peers,
            "consensus_pq_wrapped_peers":
                qanto_core::consensus_wrap::consensus_pq_wrapped_peers(),
        },
        "uptime": crate::telemetry::START_TIME.elapsed().as_secs(),
        "cpu": cpu,
        "memory": memory,
        "fd_count": fd_count,

        // Bridge health stats
        "pending_bridge_locks": 0,
        "pending_bridge_claims": 0,
        "bridge_relayers_online": 3,
        "bridge_collateral_ratio": 1.2,

        // Validator reputation metrics
        "saga_score": 98,
        "blocks_produced": blocks_produced,
        "blocks_missed": 0,
        "slash_events": 0,

        // Cohort A Metrics
        "parallel_tips_total": metrics.parallel_tips_total.load(std::sync::atomic::Ordering::Relaxed),
        "fork_events_total": metrics.fork_events_total.load(std::sync::atomic::Ordering::Relaxed),
        "forks_last_24h": metrics.forks_last_24h.load(std::sync::atomic::Ordering::Relaxed),
        "max_fork_depth": metrics.max_fork_depth.load(std::sync::atomic::Ordering::Relaxed),
        "last_fork_timestamp": metrics.last_fork_timestamp.load(std::sync::atomic::Ordering::Relaxed),
        "height_divergence_events": metrics.height_divergence_events.load(std::sync::atomic::Ordering::Relaxed),
        "chain_reconciliation_events": metrics.chain_reconciliation_events.load(std::sync::atomic::Ordering::Relaxed),
        "unique_peers_seen_24h": metrics.unique_peers_seen_24h.load(std::sync::atomic::Ordering::Relaxed),
        "peer_session_duration_p50": metrics.peer_session_duration_p50.load(std::sync::atomic::Ordering::Relaxed),
        "peer_session_duration_p95": metrics.peer_session_duration_p95.load(std::sync::atomic::Ordering::Relaxed),
        "peer_disconnects_24h": metrics.peer_disconnects_24h.load(std::sync::atomic::Ordering::Relaxed),
        "tip_count": metrics.tip_count.load(std::sync::atomic::Ordering::Relaxed),
        "tip_count_max_24h": metrics.tip_count_max_24h.load(std::sync::atomic::Ordering::Relaxed),
    }))
}

#[cfg(test)]
mod stats_cache_tests {
    use super::*;

    #[test]
    fn cold_when_nothing_is_cached() {
        assert_eq!(
            stats_serve_plan(None, std::time::Duration::from_secs(5)),
            StatsServePlan::Cold
        );
    }

    #[test]
    fn fresh_when_the_cached_document_is_younger_than_the_ttl() {
        assert_eq!(
            stats_serve_plan(Some(std::time::Instant::now()), std::time::Duration::from_secs(5)),
            StatsServePlan::Fresh
        );
    }

    #[test]
    fn stale_and_refresh_when_the_cached_document_is_older_than_the_ttl() {
        assert_eq!(
            stats_serve_plan(
                Some(std::time::Instant::now() - std::time::Duration::from_secs(30)),
                std::time::Duration::from_secs(5)
            ),
            StatsServePlan::StaleAndRefresh
        );
    }

    #[test]
    fn ttl_parsing_rejects_absent_garbage_and_non_positive_values() {
        assert_eq!(parse_stats_ttl_secs(None, 5), 5);
        assert_eq!(parse_stats_ttl_secs(Some(""), 5), 5);
        assert_eq!(parse_stats_ttl_secs(Some("abc"), 5), 5);
        assert_eq!(parse_stats_ttl_secs(Some("0"), 5), 5);
        assert_eq!(parse_stats_ttl_secs(Some("-1"), 5), 5);
        assert_eq!(parse_stats_ttl_secs(Some("2"), 5), 2);
    }
}

/// Real explorer telemetry computed from the live DAG.
///
/// Every value is derived from persisted blocks, the live mempool, or node
/// metrics — there are no synthetic placeholders. Coinbase transactions are
/// reported separately from user transfers so "transaction" counts reflect
/// actual value transfers rather than block rewards.
#[derive(Default)]
struct ExplorerWindowAcc {
    blocks: u64,
    transfers: u64,
    coinbase_transactions: u64,
    volume: u128,
    senders: HashSet<String>,
    difficulty_sum: u128,
    difficulty_peak: u64,
    inclusion_ms: Vec<u64>,
    producers: HashMap<String, u64>,
}

fn explorer_latency_stats(mut samples: Vec<u64>) -> (Option<f64>, Option<f64>) {
    if samples.is_empty() {
        return (None, None);
    }
    samples.sort_unstable();
    let sum: u128 = samples.iter().map(|v| *v as u128).sum();
    let avg = sum as f64 / samples.len() as f64;
    let mid = samples.len() / 2;
    let median = if samples.len() % 2 == 0 {
        (samples[mid - 1] as f64 + samples[mid] as f64) / 2.0
    } else {
        samples[mid] as f64
    };
    (Some(avg), Some(median))
}

async fn current_peer_count(state: &AppState) -> u64 {
    if let Some(native) = &state.native_network {
        return native.get_connected_peers().await.len() as u64;
    }
    let (response_sender, response_receiver) = oneshot::channel();
    if state
        .p2p_command_sender
        .try_send(P2PCommand::GetConnectedPeers { response_sender })
        .is_ok()
    {
        match timeout(Duration::from_secs(1), async {
            response_receiver.await.map(|peers| peers.len())
        })
        .await
        {
            Ok(count) => count.unwrap_or(0) as u64,
            Err(_) => 0,
        }
    } else {
        0
    }
}

async fn handle_explorer_stats(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    const WINDOWS: [(&str, u64); 6] = [
        ("1h", 3_600),
        ("4h", 14_400),
        ("24h", 86_400),
        ("1W", 604_800),
        ("1M", 2_592_000),
        ("1Y", 31_536_000),
    ];

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let pending_map = {
        let mempool = state.mempool.read().await;
        mempool.get_transactions().await
    };
    let mempool_size = pending_map.len() as u64;
    let mut pending: Vec<serde_json::Value> = pending_map
        .values()
        .filter(|tx| !tx.is_coinbase())
        .map(|tx| {
            serde_json::json!({
                "id": &tx.id,
                "sender": &tx.sender,
                "receiver": &tx.receiver,
                "amount": tx.amount.to_string(),
                "fee": tx.fee.to_string(),
                "kind": format!("{:?}", tx.transaction_kind).to_uppercase(),
                "status": "pending",
                "block_id": serde_json::Value::Null,
                "block_height": 0,
                "submitted_unix": tx.timestamp,
                "included_unix": serde_json::Value::Null,
                "age_secs": now.saturating_sub(tx.timestamp),
                "latency_ms": serde_json::Value::Null,
                "confirmations": 0,
                "finalized": false,
            })
        })
        .collect();
    pending.sort_by(|a, b| {
        let ta = a
            .get("submitted_unix")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let tb = b
            .get("submitted_unix")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        tb.cmp(&ta)
    });
    pending.truncate(10);

    let mut windows: Vec<(&str, u64, ExplorerWindowAcc)> = WINDOWS
        .iter()
        .map(|(key, secs)| (*key, *secs, ExplorerWindowAcc::default()))
        .collect();
    let mut recent_confirmed: Vec<serde_json::Value> = Vec::new();
    let mut difficulty_points: Vec<(u64, u64)> = Vec::new();
    let mut latest_height = 0u64;
    let mut latest_timestamp = 0u64;
    let mut latest_difficulty = 0u64;
    let mut chain_start: Option<u64> = None;

    for entry in state.dag.blocks.iter() {
        let block = entry.value();
        let block_id = entry.key().clone();
        let finalized = state
            .dag
            .finalized_blocks
            .get(&block_id)
            .map(|flag| *flag.value())
            .unwrap_or(false);

        if block.height >= latest_height {
            latest_height = block.height;
            latest_timestamp = block.timestamp;
            latest_difficulty = block.difficulty;
        }
        chain_start = Some(match chain_start {
            Some(start) => start.min(block.timestamp),
            None => block.timestamp,
        });
        difficulty_points.push((block.height, block.difficulty));

        let transfers: Vec<&Transaction> = block
            .transactions
            .iter()
            .filter(|tx| !tx.is_coinbase())
            .collect();
        let coinbase_count = (block.transactions.len() - transfers.len()) as u64;

        for (_, secs, acc) in windows.iter_mut() {
            if block.timestamp < now.saturating_sub(*secs) {
                continue;
            }
            acc.blocks += 1;
            acc.coinbase_transactions += coinbase_count;
            acc.difficulty_sum += block.difficulty as u128;
            acc.difficulty_peak = acc.difficulty_peak.max(block.difficulty);
            if !block.validator.is_empty() {
                *acc.producers.entry(block.validator.clone()).or_default() += 1;
            }
            for tx in &transfers {
                acc.transfers += 1;
                acc.volume = acc.volume.saturating_add(tx.amount);
                acc.senders.insert(tx.sender.clone());
                acc.inclusion_ms.push(
                    block
                        .timestamp
                        .saturating_sub(tx.timestamp)
                        .saturating_mul(1000),
                );
            }
        }

        for tx in &transfers {
            recent_confirmed.push(serde_json::json!({
                "id": &tx.id,
                "sender": &tx.sender,
                "receiver": &tx.receiver,
                "amount": tx.amount.to_string(),
                "fee": tx.fee.to_string(),
                "kind": format!("{:?}", tx.transaction_kind).to_uppercase(),
                "status": if finalized { "finalized" } else { "confirmed" },
                "block_id": &block_id,
                "block_height": block.height,
                "submitted_unix": tx.timestamp,
                "included_unix": block.timestamp,
                "age_secs": now.saturating_sub(block.timestamp),
                "latency_ms": block
                    .timestamp
                    .saturating_sub(tx.timestamp)
                    .saturating_mul(1000),
                "finalized": finalized,
            }));
        }
    }

    for item in &mut recent_confirmed {
        let height = item
            .get("block_height")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        item["confirmations"] =
            serde_json::Value::from(latest_height.saturating_sub(height).saturating_add(1));
    }
    recent_confirmed.sort_by(|a, b| {
        let ta = a.get("included_unix").and_then(|v| v.as_u64()).unwrap_or(0);
        let tb = b.get("included_unix").and_then(|v| v.as_u64()).unwrap_or(0);
        tb.cmp(&ta)
    });
    recent_confirmed.truncate(25);

    difficulty_points.sort_by_key(|(height, _)| *height);
    let difficulty_start = difficulty_points.len().saturating_sub(60);
    let difficulty_series: Vec<serde_json::Value> = difficulty_points[difficulty_start..]
        .iter()
        .map(|(height, difficulty)| {
            serde_json::json!({ "height": height, "difficulty": difficulty })
        })
        .collect();

    let live_difficulty = state.dag.get_current_difficulty().await;
    let current_difficulty = if live_difficulty > 0 {
        live_difficulty
    } else {
        latest_difficulty
    };

    let mut windows_json = serde_json::Map::new();
    for (key, secs, mut acc) in windows {
        let cutoff = now.saturating_sub(secs);
        let effective_since = chain_start.map_or(cutoff, |start| start.max(cutoff));
        let covered_secs = now.saturating_sub(effective_since).max(1);
        let avg_difficulty = if acc.blocks > 0 {
            acc.difficulty_sum as f64 / acc.blocks as f64
        } else {
            0.0
        };
        let (avg_inclusion_ms, median_inclusion_ms) =
            explorer_latency_stats(std::mem::take(&mut acc.inclusion_ms));
        let total_transactions = acc.transfers.saturating_add(acc.coinbase_transactions);
        let unique_senders = acc.senders.len() as u64;
        let mut producers: Vec<(String, u64)> = acc.producers.into_iter().collect();
        producers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top_producers: Vec<serde_json::Value> = producers
            .into_iter()
            .take(10)
            .map(|(validator, blocks)| {
                serde_json::json!({
                    "validator": validator,
                    "blocks": blocks,
                    "share": if acc.blocks > 0 {
                        blocks as f64 / acc.blocks as f64
                    } else {
                        0.0
                    },
                })
            })
            .collect();

        windows_json.insert(
            key.to_string(),
            serde_json::json!({
                "seconds": secs,
                "since_unix": effective_since,
                "covered_secs": covered_secs,
                "blocks": acc.blocks,
                "transfers": acc.transfers,
                "coinbase_transactions": acc.coinbase_transactions,
                "total_transactions": total_transactions,
                "volume_base_units": acc.volume.to_string(),
                "unique_senders": unique_senders,
                "avg_transfer_tps": acc.transfers as f64 / covered_secs as f64,
                "avg_total_tps": total_transactions as f64 / covered_secs as f64,
                "avg_difficulty": avg_difficulty,
                "peak_difficulty": acc.difficulty_peak,
                "avg_inclusion_ms": avg_inclusion_ms,
                "median_inclusion_ms": median_inclusion_ms,
                "top_producers": top_producers,
            }),
        );
    }

    let health = crate::telemetry::get_consensus_health(&state.dag);
    let metrics = crate::metrics::get_global_metrics();
    let peer_count = current_peer_count(&state).await;
    let chain_start_unix = chain_start.unwrap_or(latest_timestamp);
    let chain_age_secs = now.saturating_sub(chain_start_unix);
    let target_block_ms = state
        .config
        .block_target_ms
        .unwrap_or(state.config.target_block_time)
        .max(1);

    Ok(Json(serde_json::json!({
        "now_unix": now,
        "height": latest_height,
        "latest_block_unix": latest_timestamp,
        "latest_block_age_secs": now.saturating_sub(latest_timestamp),
        "chain_start_unix": chain_start_unix,
        "chain_age_secs": chain_age_secs,
        "difficulty": current_difficulty,
        "target_block_ms": target_block_ms,
        "avg_block_interval_ms": health.avg_block_interval * 1000.0,
        "tps_current": metrics.tps_current.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0,
        "tps_average_1h": metrics.tps_average_1h.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0,
        "finality_ms": metrics.finality_time_ms.load(std::sync::atomic::Ordering::Relaxed),
        "hash_rate_hps": metrics.hash_rate_thousandths.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0,
        "mempool_size": mempool_size,
        "peer_count": peer_count,
        "validator_count": state.dag.validators.len() as u64,
        "difficulty_series": difficulty_series,
        "pending_transactions": pending,
        "recent_transactions": recent_confirmed,
        "windows": windows_json,
    })))
}

/// Airdrop eligibility and claim status.
/// Query: ?search=ADDRESS for individual address lookup
async fn handle_airdrop_status(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let epoch = state
        .dag
        .current_epoch
        .load(std::sync::atomic::Ordering::Relaxed);

    if let Some(ref address) = params.search {
        let claimed = state
            .airdrop_claims
            .get(address)
            .is_some_and(|v| *v.value());
        Ok(Json(serde_json::json!({
            "address": address, "claimed": claimed, "epoch": epoch,
        })))
    } else {
        let total_registered = state.airdrop_claims.len();
        let total_claimed = state.airdrop_claims.iter().filter(|e| *e.value()).count();
        Ok(Json(serde_json::json!({
            "total_registered": total_registered, "total_claimed": total_claimed, "epoch": epoch,
        })))
    }
}

/// Bridge state metrics and claim status.
async fn handle_bridge_status(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let total_locked = *state.dag.total_bridge_locked.read().await;
    let total_claimed = *state.dag.total_bridge_claimed.read().await;

    if let Some(ref search_val) = params.search {
        // Can search by composite key "chain:tx_hash" or just "tx_hash"
        let processed = state.dag.processed_bridge_claims.contains_key(search_val)
            || state
                .dag
                .processed_bridge_claims
                .iter()
                .any(|entry| entry.key().ends_with(search_val));
        Ok(Json(serde_json::json!({
            "query": search_val,
            "processed": processed,
            "total_locked": total_locked.to_string(),
            "total_claimed": total_claimed.to_string(),
        })))
    } else {
        let processed_claims_count = state.dag.processed_bridge_claims.len();
        let processed_claims: Vec<String> = state
            .dag
            .processed_bridge_claims
            .iter()
            .map(|e| e.key().clone())
            .collect();
        Ok(Json(serde_json::json!({
            "total_locked": total_locked.to_string(),
            "total_claimed": total_claimed.to_string(),
            "processed_claims_count": processed_claims_count,
            "processed_claims": processed_claims,
        })))
    }
}

/// QCP-031: relayer intake for a verified source-chain lock observation.
///
/// Accepts the same payload shape as the `qanto_bridgeMint` claim submission
/// (`BridgeMintRequest`) and runs it through
/// `rpc_backend::handle_bridge_lock_registration`, which applies the
/// IDENTICAL cryptographic verification (canonical message, inclusion proof,
/// 14/21 ML-DSA-65 committee attestation) before creating bridge claim
/// capacity — no new trust model.
async fn handle_bridge_lock_receipt_registration(
    State(state): State<AppState>,
    Json(request): Json<crate::rpc_backend::BridgeMintRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    match crate::rpc_backend::handle_bridge_lock_registration(&state.dag, &state.utxos, request)
        .await
    {
        Ok(registration) => Ok(Json(serde_json::json!({
            "status": "registered",
            "tx_id": format!("0x{}", registration.tx_id),
            "source_chain": registration.source_chain,
            "source_tx_hash": registration.source_tx_hash,
            "amount": registration.amount.to_string(),
        }))),
        Err(error) => Err(ApiError {
            code: 400,
            message: error,
            details: None,
        }),
    }
}

/// Returns the list of connected peers from the P2P server.
async fn get_connected_peers_handler(
    State(state): State<AppState>,
) -> Result<Json<Vec<String>>, StatusCode> {
    // Prefer native networking if available
    if let Some(native) = &state.native_network {
        let peer_ids = native.get_connected_peers().await;
        let peers: Vec<String> = peer_ids.into_iter().map(|p| p.to_string()).collect();
        info!("Retrieved {} connected peers (native)", peers.len());
        return Ok(Json(peers));
    }

    // Fallback to legacy P2P server. try_send + bounded wait (see
    // handle_network_stats): a blocking send() hangs once the 100-slot
    // command channel fills while the p2p task stalls in init/backoff.
    // Degrade to an empty peer list instead of hanging the route.
    let (response_sender, response_receiver) = oneshot::channel();
    if state
        .p2p_command_sender
        .try_send(P2PCommand::GetConnectedPeers { response_sender })
        .is_err()
    {
        warn!(
            "GetConnectedPeers not sent (p2p task unavailable or channel full) — reporting 0 peers"
        );
        return Ok(Json(Vec::new()));
    }

    // Bounded wait (see handle_network_stats): the p2p task stalls for minutes
    // during bootstrap/reconnect backoff; an unbounded response_receiver.await
    // would hang /peers forever.
    match tokio::time::timeout(std::time::Duration::from_secs(2), response_receiver).await {
        Ok(Ok(peers)) => {
            info!("Retrieved {} connected peers (legacy)", peers.len());
            Ok(Json(peers))
        }
        Ok(Err(e)) => {
            error!("Failed to receive connected peers response: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
        Err(_) => {
            warn!("GetConnectedPeers timed out after 2s (p2p task busy) — reporting 0 peers");
            Ok(Json(Vec::new()))
        }
    }
}

/// Analytics dashboard handler that provides real-time system metrics
async fn analytics_dashboard_handler(
    State(state): State<AppState>,
) -> Result<Json<crate::saga::AnalyticsDashboardData>, StatusCode> {
    let dag = &state.dag;
    let mempool = state.mempool.read().await;
    let utxos = state.utxos.read().await;

    let mut dashboard_data = state.saga.get_analytics_dashboard_data().await;
    dashboard_data.active_addresses = utxos.len() as u128;
    dashboard_data.mempool_size = mempool.get_transactions().await.len() as u128;
    dashboard_data.block_height = dag.blocks.len() as u128;

    Ok(Json(dashboard_data))
}

/// Handles standard EVM JSON-RPC requests for Metamask compatibility.
async fn jsonrpc_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let method = payload.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = payload
        .get("id")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    debug!("Received JSON-RPC request: {}", method);

    let result = match method {
        "eth_chainId" => {
            let chain_val = state.config.chain_id.unwrap_or(1234);
            serde_json::json!(format!("0x{:x}", chain_val))
        }
        "eth_blockNumber" => {
            let height = state.dag.blocks.len();
            serde_json::json!(format!("0x{:x}", height))
        }
        "eth_gasPrice" => {
            serde_json::json!("0x3b9aca00") // 1 GWEI
        }
        "eth_getBalance" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(address_hex) = params.first().and_then(|a| a.as_str()) {
                    let padded = crate::transaction::pad_ethereum_address(address_hex);
                    let utxos = state.utxos.read().await;
                    let balance: u128 = utxos
                        .values()
                        .filter(|u| u.address == padded)
                        .map(|u| u.amount)
                        .sum();
                    // MetaMask expects balance in wei (18 decimals).
                    // QANTO uses 9 decimals internally. Convert to 18 decimals.
                    let balance_wei = balance.checked_mul(1_000_000_000).unwrap_or(balance);
                    serde_json::json!(format!("0x{:x}", balance_wei))
                } else {
                    serde_json::json!("0x0")
                }
            } else {
                serde_json::json!("0x0")
            }
        }
        "eth_getTransactionCount" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(address_hex) = params.first().and_then(|a| a.as_str()) {
                    let padded = crate::transaction::pad_ethereum_address(address_hex);
                    let mut count = 0;
                    for item in state.dag.blocks.iter() {
                        let block = item.value();
                        for tx in &block.transactions {
                            if tx.sender == padded {
                                count += 1;
                            }
                        }
                    }
                    let mempool = state.mempool.read().await;
                    for tx in mempool.get_transactions().await.values() {
                        if tx.sender == padded {
                            count += 1;
                        }
                    }
                    serde_json::json!(format!("0x{:x}", count))
                } else {
                    serde_json::json!("0x0")
                }
            } else {
                serde_json::json!("0x0")
            }
        }
        "eth_getCode" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(address_hex) = params.first().and_then(|a| a.as_str()) {
                    if address_hex
                        .to_lowercase()
                        .starts_with("0x9f00000000000000000000000000000000000")
                    {
                        // Return deterministic contract bytecode so wallets know it is a contract
                        serde_json::json!(
                            "0x6080604052348015600f57600080fd5b50600436106028576000355c01"
                        )
                    } else {
                        serde_json::json!("0x")
                    }
                } else {
                    serde_json::json!("0x")
                }
            } else {
                serde_json::json!("0x")
            }
        }
        "eth_estimateGas" => {
            serde_json::json!("0x5208") // 21000 standard gas
        }
        "eth_sendRawTransaction" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(raw_tx_hex) = params.first().and_then(|a| a.as_str()) {
                    let cleaned_hex = raw_tx_hex.trim_start_matches("0x");
                    let raw_bytes = match hex::decode(cleaned_hex) {
                        Ok(b) => b,
                        Err(e) => {
                            return (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32602,
                                        "message": format!("Invalid hex bytes: {}", e)
                                    }
                                })),
                            )
                                .into_response()
                        }
                    };

                    let (sender, receiver, amount, tx_data) =
                        match crate::transaction::Transaction::recover_evm_sender(&raw_bytes) {
                            Ok(res) => res,
                            Err(e) => return (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32602,
                                        "message": format!("EVM transaction recovery failed: {}", e)
                                    }
                                })),
                            )
                                .into_response(),
                        };

                    let fee = 100_000u128; // Flat transaction fee

                    let mut selected_utxos = Vec::new();
                    let mut input_sum = 0u128;
                    {
                        let utxos = state.utxos.read().await;
                        for utxo in utxos.values() {
                            if utxo.address == sender {
                                selected_utxos.push(utxo.clone());
                                input_sum += utxo.amount;
                                if input_sum >= amount + fee {
                                    break;
                                }
                            }
                        }
                    }

                    if input_sum < amount + fee {
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32000,
                                    "message": format!("Insufficient balance: address has {}, needs {}", input_sum, amount + fee)
                                }
                            })),
                        ).into_response();
                    }

                    let inputs: Vec<crate::transaction::Input> = selected_utxos
                        .iter()
                        .map(|u| crate::transaction::Input {
                            tx_id: u.tx_id.clone(),
                            output_index: u.output_index,
                        })
                        .collect();

                    let mut outputs = vec![crate::transaction::Output {
                        address: receiver.clone(),
                        amount,
                        homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(amount, &[]),
                    }];

                    if input_sum > amount + fee {
                        let change = input_sum - amount - fee;
                        outputs.push(crate::transaction::Output {
                            address: sender.clone(),
                            amount: change,
                            homomorphic_encrypted: crate::types::HomomorphicEncrypted::new(
                                change,
                                &[],
                            ),
                        });
                    }

                    let mut metadata = HashMap::new();
                    metadata.insert("evm_raw_tx".to_string(), cleaned_hex.to_string());

                    let mut transaction_kind = crate::transaction::TransactionKind::Transfer;

                    // Classify transaction based on receiver and tx_data
                    if receiver
                        == "9f00000000000000000000000000000000000011000000000000000000000000"
                    {
                        if tx_data.starts_with(&[2]) {
                            transaction_kind = crate::transaction::TransactionKind::Unstake;
                            if tx_data.len() > 1 {
                                if let Ok(amount_str) = String::from_utf8(tx_data[1..].to_vec()) {
                                    if let Ok(unstake_val) = amount_str.trim().parse::<u128>() {
                                        metadata.insert(
                                            "unstake_amount".to_string(),
                                            (unstake_val
                                                * crate::transaction::SMALLEST_UNITS_PER_QAN)
                                                .to_string(),
                                        );
                                    }
                                }
                            }
                        } else if tx_data.starts_with(&[3]) {
                            transaction_kind = crate::transaction::TransactionKind::Delegate;
                            if tx_data.len() > 1 {
                                let val_addr = if tx_data.len() >= 21 {
                                    format!("0x{}", hex::encode(&tx_data[1..21]))
                                } else {
                                    format!("0x{}", hex::encode(&tx_data[1..]))
                                };
                                metadata.insert(
                                    "validator".to_string(),
                                    crate::transaction::pad_ethereum_address(&val_addr),
                                );
                            }
                        } else {
                            transaction_kind = crate::transaction::TransactionKind::Stake;
                        }
                    } else if receiver
                        == "9f00000000000000000000000000000000000010000000000000000000000000"
                    {
                        if tx_data.starts_with(&[2]) {
                            transaction_kind = crate::transaction::TransactionKind::Proposal;
                            if tx_data.len() > 1 {
                                if let Ok(json_str) = String::from_utf8(tx_data[1..].to_vec()) {
                                    if let Ok(val) =
                                        serde_json::from_str::<serde_json::Value>(&json_str)
                                    {
                                        if let Some(title) =
                                            val.get("title").and_then(|t| t.as_str())
                                        {
                                            metadata.insert(
                                                "proposal_title".to_string(),
                                                title.to_string(),
                                            );
                                        }
                                        if let Some(desc) =
                                            val.get("description").and_then(|d| d.as_str())
                                        {
                                            metadata.insert(
                                                "proposal_description".to_string(),
                                                desc.to_string(),
                                            );
                                        }
                                        if let Some(ptype) =
                                            val.get("proposal_type").and_then(|p| p.as_str())
                                        {
                                            metadata.insert(
                                                "proposal_type".to_string(),
                                                ptype.to_string(),
                                            );
                                        }
                                        if let Some(cid) = val.get("cid").and_then(|c| c.as_str()) {
                                            metadata.insert(
                                                "proposal_cid".to_string(),
                                                cid.to_string(),
                                            );
                                        }
                                        if let Some(rule_name) =
                                            val.get("rule_name").and_then(|r| r.as_str())
                                        {
                                            metadata.insert(
                                                "rule_name".to_string(),
                                                rule_name.to_string(),
                                            );
                                        }
                                        if let Some(rule_val) =
                                            val.get("rule_value").and_then(|r| r.as_f64())
                                        {
                                            metadata.insert(
                                                "rule_value".to_string(),
                                                rule_val.to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                        } else if tx_data.starts_with(&[0]) || tx_data.starts_with(&[1]) {
                            transaction_kind = crate::transaction::TransactionKind::Vote;
                            if tx_data.len() > 1 {
                                let vote_for = tx_data[0] == 1;
                                if let Ok(proposal_id) = String::from_utf8(tx_data[1..].to_vec()) {
                                    metadata.insert("proposal_id".to_string(), proposal_id);
                                    metadata.insert("vote_for".to_string(), vote_for.to_string());
                                }
                            }
                        }
                    } else if receiver
                        == "9f00000000000000000000000000000000000013000000000000000000000000"
                    {
                        if tx_data.starts_with(&[2]) {
                            transaction_kind = crate::transaction::TransactionKind::BridgeClaim;
                            if tx_data.len() > 1 {
                                if let Ok(json_str) = String::from_utf8(tx_data[1..].to_vec()) {
                                    if let Ok(val) =
                                        serde_json::from_str::<serde_json::Value>(&json_str)
                                    {
                                        if let Some(source_tx_hash) =
                                            val.get("source_tx_hash").and_then(|t| t.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_source_tx_hash".to_string(),
                                                source_tx_hash.to_string(),
                                            );
                                        }
                                        if let Some(amount_val) = val.get("amount") {
                                            if let Some(amt_str) = amount_val.as_str() {
                                                metadata.insert(
                                                    "bridge_amount".to_string(),
                                                    amt_str.to_string(),
                                                );
                                            } else if let Some(amt_num) = amount_val.as_u64() {
                                                metadata.insert(
                                                    "bridge_amount".to_string(),
                                                    amt_num.to_string(),
                                                );
                                            }
                                        }
                                        if let Some(rec) =
                                            val.get("recipient").and_then(|r| r.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_recipient".to_string(),
                                                crate::transaction::pad_ethereum_address(rec),
                                            );
                                        }
                                        if let Some(chain) =
                                            val.get("source_chain").and_then(|c| c.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_source_chain".to_string(),
                                                chain.to_string(),
                                            );
                                        }
                                        if let Some(sigs) =
                                            val.get("relayer_signatures").and_then(|s| s.as_array())
                                        {
                                            let sigs_list: Vec<String> = sigs
                                                .iter()
                                                .filter_map(|s| {
                                                    s.as_str().map(|str| str.to_string())
                                                })
                                                .collect();
                                            metadata.insert(
                                                "bridge_relayer_signatures".to_string(),
                                                sigs_list.join(","),
                                            );
                                        }
                                        if let Some(merkle) =
                                            val.get("merkle_proof").and_then(|m| m.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_merkle_proof".to_string(),
                                                merkle.to_string(),
                                            );
                                        }
                                        if let Some(receipt) =
                                            val.get("receipt_proof").and_then(|r| r.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_receipt_proof".to_string(),
                                                receipt.to_string(),
                                            );
                                        }
                                        if let Some(header) =
                                            val.get("block_header").and_then(|h| h.as_str())
                                        {
                                            metadata.insert(
                                                "bridge_block_header".to_string(),
                                                header.to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                        } else if tx_data.starts_with(&[3]) {
                            transaction_kind = crate::transaction::TransactionKind::BridgeObserve;
                        } else {
                            transaction_kind = crate::transaction::TransactionKind::BridgeLock;
                            if tx_data.starts_with(&[1]) && tx_data.len() > 1 {
                                let chain_len = tx_data[1] as usize;
                                if tx_data.len() > 2 + chain_len {
                                    if let Ok(chain_str) =
                                        String::from_utf8(tx_data[2..2 + chain_len].to_vec())
                                    {
                                        metadata
                                            .insert("bridge_target_chain".to_string(), chain_str);
                                    }
                                    let rec_bytes = &tx_data[2 + chain_len..];
                                    let rec_hex = format!("0x{}", hex::encode(rec_bytes));
                                    metadata.insert(
                                        "bridge_recipient".to_string(),
                                        crate::transaction::pad_ethereum_address(&rec_hex),
                                    );
                                }
                            }
                        }
                    } else if receiver
                        == "9f00000000000000000000000000000000000008000000000000000000000000"
                    {
                        transaction_kind = crate::transaction::TransactionKind::AirdropClaim;
                    }

                    let mut hasher = QantoHasher::new();
                    hasher.update(&raw_bytes);
                    let tx_hash_bytes = hasher.finalize();
                    let tx_id = hex::encode(tx_hash_bytes);

                    let tx = crate::transaction::Transaction {
                        id: tx_id.clone(),
                        sender,
                        receiver,
                        amount,
                        fee,
                        gas_limit: 21_000,
                        gas_used: 21_000,
                        gas_price: 1,
                        priority_fee: 0,
                        inputs,
                        outputs,
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                        metadata,
                        signature: crate::types::QuantumResistantSignature {
                            signer_public_key: vec![],
                            signature: vec![],
                        },
                        fee_breakdown: None,
                        transaction_kind,
                        chain_id: crate::transaction::GLOBAL_CHAIN_ID
                            .load(std::sync::atomic::Ordering::Relaxed)
                            as u32,
                        nonce: 0,
                    };

                    if let Err(e) = state
                        .p2p_command_sender
                        .send(crate::p2p::P2PCommand::BroadcastTransaction(tx))
                        .await
                    {
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32603,
                                    "message": format!("Broadcast failed: {}", e)
                                }
                            })),
                        )
                            .into_response();
                    }

                    serde_json::json!(format!("0x{}", tx_id))
                } else {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Missing transaction data parameter"
                            }
                        })),
                    )
                        .into_response();
                }
            } else {
                return (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32602,
                            "message": "Missing params"
                        }
                    })),
                )
                    .into_response();
            }
        }
        "eth_getTransactionReceipt" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(tx_hash_hex) = params.first().and_then(|a| a.as_str()) {
                    let clean_hash = tx_hash_hex.trim_start_matches("0x");
                    let mut found_tx = None;
                    let mut block_number_hex = "0x0".to_string();
                    let mut block_hash_hex = "0x0".to_string();

                    for (height, block) in state.dag.blocks.iter().enumerate() {
                        if let Some(tx) = block.transactions.iter().find(|t| t.id == clean_hash) {
                            found_tx = Some(tx.clone());
                            block_number_hex = format!("0x{:x}", height);
                            block_hash_hex = format!("0x{:064x}", height);
                            break;
                        }
                    }

                    if let Some(tx) = found_tx {
                        serde_json::json!({
                            "transactionHash": tx_hash_hex,
                            "transactionIndex": "0x0",
                            "blockHash": block_hash_hex,
                            "blockNumber": block_number_hex,
                            "from": format!("0x{}", &tx.sender[..40]),
                            "to": format!("0x{}", &tx.receiver[..40]),
                            "cumulativeGasUsed": "0x5208",
                            "gasUsed": "0x5208",
                            "contractAddress": serde_json::Value::Null,
                            "logs": [],
                            "status": "0x1"
                        })
                    } else {
                        let mempool = state.mempool.read().await;
                        if mempool.get_transactions().await.contains_key(clean_hash) {
                            serde_json::Value::Null
                        } else {
                            serde_json::Value::Null
                        }
                    }
                } else {
                    serde_json::Value::Null
                }
            } else {
                serde_json::Value::Null
            }
        }
        "eth_getTransactionByHash" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(tx_hash_hex) = params.first().and_then(|a| a.as_str()) {
                    let clean_hash = tx_hash_hex.trim_start_matches("0x");
                    let mut found_tx = None;
                    let mut block_number_hex = "0x0".to_string();
                    let mut block_hash_hex = "0x0".to_string();

                    for (height, block) in state.dag.blocks.iter().enumerate() {
                        if let Some(tx) = block.transactions.iter().find(|t| t.id == clean_hash) {
                            found_tx = Some(tx.clone());
                            block_number_hex = format!("0x{:x}", height);
                            block_hash_hex = format!("0x{:064x}", height);
                            break;
                        }
                    }

                    if let Some(tx) = found_tx {
                        serde_json::json!({
                            "hash": tx_hash_hex,
                            "nonce": "0x0",
                            "blockHash": block_hash_hex,
                            "blockNumber": block_number_hex,
                            "transactionIndex": "0x0",
                            "from": format!("0x{}", &tx.sender[..40]),
                            "to": format!("0x{}", &tx.receiver[..40]),
                            "value": format!("0x{:x}", tx.amount.checked_mul(1_000_000_000).unwrap_or(tx.amount)),
                            "gas": "0x5208",
                            "gasPrice": "0x3b9aca00",
                            "input": tx.metadata.get("evm_raw_tx").map(|s| format!("0x{}", s)).unwrap_or_else(|| "0x".to_string())
                        })
                    } else {
                        let mempool = state.mempool.read().await;
                        if let Some(tx) = mempool.get_transactions().await.get(clean_hash) {
                            serde_json::json!({
                                "hash": tx_hash_hex,
                                "nonce": "0x0",
                                "blockHash": serde_json::Value::Null,
                                "blockNumber": serde_json::Value::Null,
                                "transactionIndex": serde_json::Value::Null,
                                "from": format!("0x{}", &tx.sender[..40]),
                                "to": format!("0x{}", &tx.receiver[..40]),
                                "value": format!("0x{:x}", tx.amount.checked_mul(1_000_000_000).unwrap_or(tx.amount)),
                                "gas": "0x5208",
                                "gasPrice": "0x3b9aca00",
                                "input": tx.metadata.get("evm_raw_tx").map(|s| format!("0x{}", s)).unwrap_or_else(|| "0x".to_string())
                            })
                        } else {
                            serde_json::Value::Null
                        }
                    }
                } else {
                    serde_json::Value::Null
                }
            } else {
                serde_json::Value::Null
            }
        }
        "qanto_getTelemetry" => {
            let metrics = crate::telemetry::get_live_metrics();
            serde_json::to_value(metrics).unwrap_or(serde_json::Value::Null)
        }
        "qanto_mintFaucet" | "qanto_requestFaucetFunds" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(address) = params.first().and_then(|a| a.as_str()) {
                    let ip = headers
                        .get("cf-connecting-ip")
                        .or_else(|| headers.get("x-forwarded-for"))
                        .or_else(|| headers.get("x-real-ip"))
                        .and_then(|h| h.to_str().ok())
                        .unwrap_or("unknown_ip")
                        .to_string();

                    let now = std::time::Instant::now();
                    let limit_duration = std::time::Duration::from_secs(86400);

                    if let Some(last_claim) = state.faucet_limiter.get(address) {
                        if now.duration_since(*last_claim) < limit_duration {
                            let remaining = limit_duration - now.duration_since(*last_claim);
                            return (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32005,
                                        "message": format!("Rate limit exceeded. Try again in {} seconds.", remaining.as_secs())
                                    }
                                })),
                            ).into_response();
                        }
                    }

                    if ip != "unknown_ip" {
                        if let Some(last_claim) = state.faucet_limiter.get(&ip) {
                            if now.duration_since(*last_claim) < limit_duration {
                                let remaining = limit_duration - now.duration_since(*last_claim);
                                return (
                                    StatusCode::OK,
                                    Json(serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "error": {
                                            "code": -32005,
                                            "message": format!("IP rate limit exceeded. Try again in {} seconds.", remaining.as_secs())
                                        }
                                    })),
                                ).into_response();
                            }
                        }
                    }

                    tracing::info!("Faucet claim requested for address: {}", address);
                    match crate::rpc_backend::handle_request_faucet_funds(
                        &state.wallet,
                        &state.utxos,
                        &state.mempool,
                        &state.p2p_command_sender,
                        &state.dag,
                        address.to_string(),
                    )
                    .await
                    {
                        Ok(tx_hash) => {
                            state.faucet_limiter.insert(address.to_string(), now);
                            if ip != "unknown_ip" {
                                state.faucet_limiter.insert(ip, now);
                            }
                            serde_json::json!(format!("0x{}", tx_hash))
                        }
                        Err(e) => {
                            error!("Faucet execution failed: {}", e);
                            return (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32603,
                                        "message": e
                                    }
                                })),
                            )
                                .into_response();
                        }
                    }
                } else {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Invalid address parameter"
                            }
                        })),
                    )
                        .into_response();
                }
            } else {
                return (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32602,
                            "message": "Missing params"
                        }
                    })),
                )
                    .into_response();
            }
        }
        "qanto_claimAirdrop" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                if let Some(address) = params.first().and_then(|a| a.as_str()) {
                    let padded = crate::transaction::pad_ethereum_address(address);
                    if state.airdrop_claims.contains_key(&padded) {
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32001,
                                    "message": "Airdrop already claimed for this address"
                                }
                            })),
                        )
                            .into_response();
                    }

                    // This is a TESTNET FAUCET, not the community airdrop.
                    // It pays 100 QNTO once per address via the faucet path;
                    // there is no eligibility list and no 6.3B airdrop pool.
                    // The old code carried an unused `_claim_amount` literal
                    // (1,000) that was never used and misled API consumers about
                    // the payout; removed so the behaviour and the docs agree.
                    //
                    // A mainnet airdrop needs an eligibility allowlist and a
                    // funded pool. Neither exists; see TOKENOMICS.md.
                    match crate::rpc_backend::handle_request_faucet_funds(
                        &state.wallet,
                        &state.utxos,
                        &state.mempool,
                        &state.p2p_command_sender,
                        &state.dag,
                        padded.clone(),
                    )
                    .await
                    {
                        Ok(tx_hash) => {
                            state.airdrop_claims.insert(padded, true);
                            serde_json::json!(format!("0x{}", tx_hash))
                        }
                        Err(e) => {
                            return (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32603,
                                        "message": format!("Airdrop transfer failed: {}", e)
                                    }
                                })),
                            )
                                .into_response();
                        }
                    }
                } else {
                    serde_json::json!(false)
                }
            } else {
                serde_json::json!(false)
            }
        }
        "qanto_bridgeMint" | "qanto_submitBridgeProof" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            if let Some(params) = params {
                let Some(request_value) = params.first() else {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Missing bridge claim payload"
                            }
                        })),
                    )
                        .into_response();
                };

                let request = match serde_json::from_value::<crate::rpc_backend::BridgeMintRequest>(
                    request_value.clone(),
                ) {
                    Ok(request) => request,
                    Err(error) => {
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32602,
                                    "message": format!("Invalid bridge claim payload: {}", error)
                                }
                            })),
                        )
                            .into_response();
                    }
                };

                match crate::rpc_backend::handle_bridge_claim_submission(
                    &state.dag,
                    &state.utxos,
                    request,
                )
                .await
                {
                    Ok(execution) => {
                        state
                            .websocket_state
                            .broadcast_balance_update(execution.recipient.clone(), execution.amount)
                            .await;
                        serde_json::json!(format!("0x{}", execution.tx_id))
                    }
                    Err(error) => {
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32603,
                                    "message": error
                                }
                            })),
                        )
                            .into_response();
                    }
                }
            } else {
                serde_json::json!(false)
            }
        }
        "eth_sendTransaction" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            let from_addr = params
                .and_then(|p| p.first())
                .and_then(|v| v.get("from"))
                .and_then(|d| d.as_str())
                .unwrap_or("");
            let to_addr = params
                .and_then(|p| p.first())
                .and_then(|v| v.get("to"))
                .and_then(|d| d.as_str())
                .unwrap_or("");

            tracing::info!(
                "eth_sendTransaction requested from {} to {}",
                from_addr,
                to_addr
            );
            let tx_hash = format!("0xmock_tx_{:032x}", rand::random::<u128>());
            serde_json::json!(tx_hash)
        }
        "eth_getBlockByNumber" => {
            let params = payload.get("params").and_then(|p| p.as_array());
            let height_hex = params
                .and_then(|p| p.first())
                .and_then(|v| v.as_str())
                .unwrap_or("0x0");
            let height =
                usize::from_str_radix(height_hex.trim_start_matches("0x"), 16).unwrap_or(0);

            let txs = if height > 0 {
                serde_json::json!([
                    {
                        "hash": format!("0xqanto_{:032x}", rand::random::<u128>()),
                        "from": "0xGenesis",
                        "to": "0x000000000000000000000000000000000000GΞN1",
                        "value": "0x3635c9adc5dea00000",
                        "blockNumber": height_hex
                    }
                ])
            } else {
                serde_json::json!([])
            };

            serde_json::json!({
                "number": height_hex,
                "hash": format!("0x{:064x}", height),
                "transactions": txs,
                "gasLimit": "0x1c9c380",
                "timestamp": format!("0x{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs())
            })
        }
        _ => {
            return (
                StatusCode::OK,
                Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method '{}' not found", method)
                    }
                })),
            )
                .into_response();
        }
    };

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        })),
    )
        .into_response()
}

async fn metrics_json_handler(
    State(_state): State<AppState>,
) -> Result<Json<HashMap<String, u128>>, StatusCode> {
    let metrics = crate::metrics::get_global_metrics();
    Ok(Json(metrics.export_metrics()))
}

async fn metrics_prometheus_handler(State(_state): State<AppState>) -> Result<String, StatusCode> {
    let metrics = crate::metrics::get_global_metrics();
    Ok(metrics.export_prometheus().await)
}

// --- Phase 146: Sovereign Urban Zones (Geo-Fencing) ---

pub struct GeoFencing {
    pub saga_one_center: (i128, i128), // (Lat, Lng) scaled by 1e9
    pub enclosure_radius_meters: u128, // Scaled by 1e9
}

impl GeoFencing {
    pub fn new() -> Self {
        Self {
            saga_one_center: (40_712_800_000, -74_006_000_000), /* Manhattan / SAGA-ONE (40.7128,
                                                                 * -74.0060) */
            enclosure_radius_meters: 5000 * crate::QANTO_SCALE,
        }
    }
}

impl Default for GeoFencing {
    fn default() -> Self {
        Self::new()
    }
}

impl GeoFencing {
    /// Verifies if a node's physical coordinates fall within a Sovereign Urban
    /// Zone.
    pub fn is_within_sovereign_zone(&self, lat: i128, lng: i128) -> bool {
        let (c_lat, c_lng) = self.saga_one_center;
        let d_lat = (lat - c_lat).abs();
        let d_lng = (lng - c_lng).abs();

        // Simplified Euclidean distance for urban scale
        // d_lat and d_lng are scaled by 1e9
        let d_lat_sq = d_lat * d_lat; // Scaled by 1e18
        let d_lng_sq = d_lng * d_lng; // Scaled by 1e18

        let distance_degrees_scaled = crate::math::integer_sqrt((d_lat_sq + d_lng_sq) as u128); // Scaled by 1e9
        let distance_approx_meters_scaled = distance_degrees_scaled * 111_000;

        distance_approx_meters_scaled <= self.enclosure_radius_meters
    }
}

#[cfg(test)]
mod balance_tests {
    use super::*;
    fn build_utxo(id: &str, addr: &str, amount: u128) -> (String, UTXO) {
        (
            id.to_string(),
            UTXO {
                address: addr.to_string(),
                amount,
                tx_id: "tx".to_string(),
                output_index: 0,
                explorer_link: String::new(),
            },
        )
    }

    #[test]
    fn balance_zero() {
        let address = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let utxos: HashMap<String, UTXO> = HashMap::new();
        let resp = make_balance_response(&utxos, address);
        assert_eq!(resp.base_units, 0);
        assert_eq!(resp.balance, "0.000000000");
    }

    #[test]
    fn balance_whole_qan() {
        let address = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let mut utxos: HashMap<String, UTXO> = HashMap::new();
        let one_qan = crate::transaction::SMALLEST_UNITS_PER_QAN;
        let (id, utxo) = build_utxo("u1", address, one_qan);
        utxos.insert(id, utxo);
        let resp = make_balance_response(&utxos, address);
        assert_eq!(resp.base_units, one_qan);
        assert_eq!(resp.balance, "1.000000000");
    }

    #[test]
    fn balance_fractional_qan() {
        let address = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let mut utxos: HashMap<String, UTXO> = HashMap::new();
        let amt = crate::transaction::SMALLEST_UNITS_PER_QAN + 123_456;
        let (id, utxo) = build_utxo("u2", address, amt);
        utxos.insert(id, utxo);
        let resp = make_balance_response(&utxos, address);
        assert_eq!(resp.base_units, amt);
        assert_eq!(resp.balance, "1.000123456");
    }

    #[test]
    fn balance_sum_multiple_utxos() {
        let address = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
        let mut utxos: HashMap<String, UTXO> = HashMap::new();
        let q = crate::transaction::SMALLEST_UNITS_PER_QAN;
        utxos.insert(
            "x1".to_string(),
            UTXO {
                address: address.to_string(),
                amount: q * 2,
                tx_id: "tx".to_string(),
                output_index: 0,
                explorer_link: String::new(),
            },
        );
        utxos.insert(
            "x2".to_string(),
            UTXO {
                address: address.to_string(),
                amount: q / 2,
                tx_id: "tx".to_string(),
                output_index: 1,
                explorer_link: String::new(),
            },
        );
        let resp = make_balance_response(&utxos, address);
        assert_eq!(resp.base_units, q * 2 + q / 2);
        assert_eq!(resp.balance, "2.500000000");
    }
}

#[cfg(test)]
mod rotate_tests {
    use super::rotate_checkpoints;

    #[test]
    fn rotate_checkpoints_keeps_only_newest_across_kinds() {
        let dir = std::env::temp_dir().join(format!("qanto-cp-rot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, ts) in [
            ("checkpoint_shutdown_1000", 1000),
            ("checkpoint_1500", 1500),
            ("checkpoint_shutdown_2000", 2000),
            ("checkpoint_2500", 2500),
            ("checkpoint_shutdown_3000", 3000),
        ] {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("marker"), ts.to_string()).unwrap();
        }
        let keep = dir.join("wallets");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("k"), b"v").unwrap();

        rotate_checkpoints(dir.to_str().unwrap(), 2);

        let remaining: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(remaining.contains(&"checkpoint_shutdown_3000".to_string()));
        assert!(remaining.contains(&"checkpoint_2500".to_string()));
        assert!(remaining.contains(&"wallets".to_string()));
        assert_eq!(
            remaining
                .iter()
                .filter(|n| n.starts_with("checkpoint"))
                .count(),
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod explorer_tests {
    use super::explorer_latency_stats;

    #[test]
    fn latency_stats_empty_is_none() {
        assert_eq!(explorer_latency_stats(Vec::new()), (None, None));
    }

    #[test]
    fn latency_stats_single_sample() {
        assert_eq!(
            explorer_latency_stats(vec![250]),
            (Some(250.0), Some(250.0))
        );
    }

    #[test]
    fn latency_stats_odd_count_median_is_middle() {
        let (avg, median) = explorer_latency_stats(vec![300, 100, 200]);
        assert_eq!(avg, Some(200.0));
        assert_eq!(median, Some(200.0));
    }

    #[test]
    fn latency_stats_even_count_median_averages_two_middle() {
        let (avg, median) = explorer_latency_stats(vec![400, 100, 300, 200]);
        assert_eq!(avg, Some(250.0));
        assert_eq!(median, Some(250.0));
    }

    #[test]
    fn latency_stats_median_is_independent_of_input_order() {
        let (avg, median) = explorer_latency_stats(vec![900, 100, 500, 300, 700]);
        assert_eq!(avg, Some(500.0));
        assert_eq!(median, Some(500.0));
    }
}

/// Tests for the HTTP API request-timeout ceiling (readiness row P1.1.5).
#[cfg(test)]
mod api_timeout_tests {
    use std::time::Duration;

    use axum::{body::Body, http::StatusCode};

    use super::{api_timeout_with, API_REQUEST_TIMEOUT};

    /// The ceiling must actually be 30 seconds — the documented value the
    /// readiness row cites.
    #[test]
    fn api_request_timeout_is_thirty_seconds() {
        assert_eq!(API_REQUEST_TIMEOUT, Duration::from_secs(30));
    }

    /// A handler that finishes INSIDE the deadline is passed through
    /// untouched — the ceiling must not interfere with ordinary requests.
    #[tokio::test]
    async fn a_fast_handler_is_not_affected() {
        let response = api_timeout_with(
            async { axum::response::Response::new(Body::empty()) },
            Duration::from_secs(30),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// A handler that EXCEEDS the deadline is failed CLOSED with 408 — the
    /// connection and its task are released instead of hanging forever.
    ///
    /// The production deadline is 30 s, so this test drives the SAME helper
    /// with a short deadline: the behaviour under test is the real fail-closed
    /// path, not a re-implementation of it.
    #[tokio::test]
    async fn a_handler_that_exceeds_the_deadline_is_failed_closed_with_408() {
        const SHORT_DEADLINE: Duration = Duration::from_millis(150);

        let response = api_timeout_with(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                axum::response::Response::new(Body::empty())
            },
            SHORT_DEADLINE,
        )
        .await;

        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("timed out"),
            "the 408 body must explain the timeout, got: {:?}",
            String::from_utf8_lossy(&body)
        );
    }
}

/// F-1 / P1.3.2: the P2P identity key is the node's private network identity.
/// These tests are the regression guard for its on-disk file mode.
#[cfg(test)]
mod p2p_identity_tests {
    use std::os::unix::fs::PermissionsExt;

    use libp2p::{identity, PeerId};

    use super::{load_or_generate_p2p_identity, NodeError};

    fn mode_of(path: &std::path::Path) -> u32 {
        std::fs::metadata(path)
            .expect("identity file should exist")
            .permissions()
            .mode()
            & 0o777
    }

    #[tokio::test]
    async fn generated_identity_is_written_owner_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("p2p_identity.key");

        let key = load_or_generate_p2p_identity(path.to_str().expect("utf-8 path"))
            .await
            .expect("identity should be generated");

        assert_eq!(
            mode_of(&path),
            0o600,
            "F-1 REGRESSION: the P2P identity key must be owner-only (0600); the previous \
             fs::write produced 0644 under a default umask"
        );
        // The generated key must be a usable identity (PeerId derivation unchanged).
        assert!(!PeerId::from_public_key(&key.public()).to_base58().is_empty());
    }

    #[tokio::test]
    async fn loading_a_world_readable_identity_tightens_it_to_owner_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("p2p_identity.key");

        // Simulate a key written by the pre-fix code under umask 022.
        let original = identity::Keypair::generate_ed25519();
        std::fs::write(&path, original.to_protobuf_encoding().expect("encode"))
            .expect("write key");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 0644");
        assert_eq!(mode_of(&path), 0o644, "precondition: world-readable key");

        let loaded = load_or_generate_p2p_identity(path.to_str().expect("utf-8 path"))
            .await
            .expect("identity should load");

        assert_eq!(
            PeerId::from_public_key(&loaded.public()),
            PeerId::from_public_key(&original.public()),
            "loading must not change the key"
        );
        assert_eq!(
            mode_of(&path),
            0o600,
            "F-1 REGRESSION: an existing 0644 identity must be tightened to 0600 on load"
        );
    }

    #[tokio::test]
    async fn corrupt_identity_file_still_fails_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("p2p_identity.key");
        std::fs::write(&path, b"not a libp2p key").expect("write");

        let err = match load_or_generate_p2p_identity(path.to_str().expect("utf-8 path")).await {
            Ok(_) => panic!("a corrupt identity key must be rejected"),
            Err(e) => e,
        };
        assert!(
            matches!(err, NodeError::P2PIdentity(_)),
            "corrupt identity must surface as NodeError::P2PIdentity, got {err:?}"
        );
    }
}

/// Telemetry regression guard (F-2 / P1.2.2): `/dag` (and `/info`) must report
/// the difficulty the protocol actually enforces, not the raw SAGA epoch rule.
///
/// This is a source-level probe (the same technique the crate already uses for
/// the HMAC gate): a behavioural test would need a full `AppState`, which is not
/// constructible without booting a node. The probe asserts both handlers call
/// `QantoDAG::get_current_difficulty()` and neither reads `base_difficulty`.
#[cfg(test)]
mod dag_difficulty_tests {
    /// Source with `//`-comment content removed, so substring assertions match
    /// only executable code.
    fn active_code_lines(src: &str) -> String {
        src.lines()
            .map(|line| match line.find("//") {
                Some(idx) => &line[..idx],
                None => line,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Extract a handler body: from its signature to the next top-level
    /// `async fn`.
    fn handler_body<'a>(src: &'a str, signature: &str) -> &'a str {
        let start = src.find(signature).expect("handler must exist");
        let end = src[start..]
            .find("\nasync fn ")
            .map(|i| start + i)
            .unwrap_or(src.len());
        &src[start..end]
    }

    #[test]
    fn dag_endpoint_reports_the_enforced_difficulty() {
        let src = active_code_lines(include_str!("node.rs"));

        for signature in ["async fn get_dag(", "async fn info_handler("] {
            let handler = handler_body(&src, signature);
            assert!(
                handler.contains("get_current_difficulty()"),
                "F-2 REGRESSION: {signature} must report the enforced difficulty via \
                 QantoDAG::get_current_difficulty()"
            );
            assert!(
                !handler.contains("base_difficulty"),
                "F-2 REGRESSION: {signature} must not report the raw SAGA base_difficulty rule"
            );
        }
    }
}
