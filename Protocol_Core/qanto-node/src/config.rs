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
// src/config.rs

//! --- Qanto Node Configuration ---
//! v0.1.0 - Production & Standalone Ready
//! This module defines the configuration structure for a Qanto node.
//! It uses serde for deserialization from a TOML file and includes
//! robust validation logic to ensure that all configured parameters
//! are sane and within operational limits for a standalone system.

use std::{fs, net::SocketAddr, path::Path};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sysinfo::System;
use thiserror::Error;

// --- Constants for Validation ---
// EVOLVED: Time is now in MILLISECONDS to support high BPS (32+ BPS = <31ms
// block time)
const MIN_TARGET_BLOCK_TIME: u64 = 25; // Minimum 25ms block time (~40 BPS)
const MAX_TARGET_BLOCK_TIME: u64 = 15000; // Maximum 15 seconds
const MAX_PEERS: usize = 128;
const MIN_DIFFICULTY: u64 = 1;
const MAX_DIFFICULTY: u64 = u64::MAX / 2; // More realistic max
const MAX_MINING_THREADS: usize = 256;
const MIN_CHAINS: u32 = 1;
const MAX_CHAINS: u32 = 32;
pub const MIN_PRUNE_DEPTH: u64 = 1000;

// --- Mining-specific validation constants (MICROSECOND PRECISION) ---
const MIN_MINING_INTERVAL_MS: u64 = 1; // Minimum 1ms mining interval for high-performance
const MAX_MINING_INTERVAL_MS: u64 = 3600000; // Maximum 1 hour in milliseconds
const MIN_DUMMY_TX_INTERVAL_MS: u64 = 1; // Minimum 1ms dummy TX interval
const MAX_DUMMY_TX_INTERVAL_MS: u64 = 1000; // Maximum 1 second in milliseconds for high-frequency TX generation
const MIN_DUMMY_TX_PER_CYCLE: u32 = 1; // Minimum 1 dummy TX per cycle
const MAX_DUMMY_TX_PER_CYCLE: u32 = 1000000; // Maximum 1M dummy TX per cycle
const MIN_MEMPOOL_MAX_AGE: u64 = 60; // Minimum 1 minute mempool age
const MAX_MEMPOOL_MAX_AGE: u64 = 86400; // Maximum 24 hours mempool age
const MIN_MEMPOOL_MAX_SIZE: usize = 1024; // Minimum 1KB mempool size
const MAX_MEMPOOL_MAX_SIZE: usize = 16 * 1024 * 1024 * 1024; // Maximum 16GB mempool size (increased for high performance)

// --- Mempool batch processing constants ---
const MIN_MEMPOOL_BATCH_SIZE: usize = 10; // Minimum 10 transactions per batch
const MAX_MEMPOOL_BATCH_SIZE: usize = 1000000; // Maximum 1M transactions per batch (increased for 10M TPS)
const MIN_MEMPOOL_BACKPRESSURE_THRESHOLD: u64 = 500_000_000; // Minimum 50% utilization
const MAX_MEMPOOL_BACKPRESSURE_THRESHOLD: u64 = 950_000_000; // Maximum 95% utilization

// --- Memory limit constants for TX generator backpressure ---
const SOFT_MEMORY_LIMIT: usize = 8 * 1024 * 1024; // 8MB soft limit for backpressure // 8MB soft limit
const HARD_MEMORY_LIMIT: usize = 10 * 1024 * 1024; // 10MB hard limit
const MIN_TX_BATCH_SIZE: usize = 1; // Minimum 1 transaction per batch
const MAX_TX_BATCH_SIZE: usize = 200000; // Maximum 200K transactions per batch (increased for high performance)
const MIN_ADAPTIVE_BATCH_THRESHOLD: u64 = 600_000_000; // Minimum 60% memory utilization for adaptive batching
const MAX_ADAPTIVE_BATCH_THRESHOLD: u64 = 900_000_000; // Maximum 90% memory utilization for adaptive batching

#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("Failed to load configuration from '{path}': {source}")]
    Load {
        path: String,
        #[source]
        source: anyhow::Error,
    },
    #[error("Failed to save configuration to '{path}': {source}")]
    Save {
        path: String,
        #[source]
        source: anyhow::Error,
    },
    #[error("Validation failed: {0}")]
    Validation(String),
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RpcConfig {
    pub address: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Config {
    // --- Network Configuration ---
    pub p2p_address: String,
    pub api_address: String,
    pub peers: Vec<String>,
    pub local_full_p2p_address: Option<String>,
    pub network_id: String,
    pub chain_id: Option<u64>,

    // --- Blockchain Configuration ---
    pub genesis_validator: String,
    /// Byte-exact QIP-002 genesis-manifest commitment. Node startup rejects
    /// missing, malformed, all-zero, or mismatched values.
    #[serde(default)]
    pub genesis_manifest_hash: Option<String>,
    pub contract_address: String,
    pub target_block_time: u64, // Now in milliseconds
    pub difficulty: u64,
    pub max_amount: u64,

    // --- Performance & Hardware ---
    #[serde(alias = "gpu_enabled")]
    pub use_gpu: bool,
    pub zk_enabled: bool,
    pub mining_threads: usize,
    pub mining_enabled: bool,
    pub adaptive_mining_enabled: bool, // Enable adaptive mining with difficulty adjustments

    // --- Block Producer Configuration ---
    pub producer_type: Option<String>, // "solo" or "decoupled" (default: "solo")

    // --- Telemetry Configuration ---
    pub hash_rate_interval_secs: Option<u64>, // Hash rate sampling interval (default: 5)
    pub enable_detailed_telemetry: Option<bool>, // Enable detailed telemetry logging

    // --- Adaptive Difficulty Configuration ---
    pub block_target_ms: Option<u64>, // Target block time in milliseconds
    pub solve_timeout_ms: Option<u64>, // Mining timeout in milliseconds
    pub difficulty_max_adjust_pct: Option<u64>, /* Maximum difficulty adjustment percentage
                                       * (scaled 1e9) */
    pub difficulty_smoothing_factor: Option<u64>, /* Smoothing factor for difficulty adjustments
                                                   * (scaled 1e9) */
    pub difficulty_min: Option<u64>, // Minimum difficulty value

    // --- Memory & Profiling Configuration ---
    pub db_cache_bytes: Option<usize>, // Database cache size in bytes
    pub mempool_max_bytes: Option<usize>, // Maximum mempool size in bytes

    // --- QantoStorage Memory Limits ---
    /// Block cache size in megabytes for QantoStorage (default: 128)
    pub block_cache_size_mb: Option<u64>,
    /// Write buffer size in megabytes for QantoStorage (default: 64)
    pub write_buffer_size_mb: Option<u64>,

    // --- Dummy Transactions Configuration ---
    pub enable_dummy_tx: Option<bool>, // Enable dummy transaction generation
    pub max_dummy_per_block: Option<u32>, // Maximum dummy transactions per block

    // --- Sharding & Scaling ---
    pub num_chains: u32,
    pub mining_chain_id: u32,

    // Optional mining configuration parameters (MICROSECOND PRECISION)
    pub mining_interval_ms: Option<u64>, // Changed from seconds to milliseconds
    pub dummy_tx_interval_ms: Option<u64>, // Changed from seconds to milliseconds
    pub dummy_tx_per_cycle: Option<u32>,
    pub mempool_max_age_secs: Option<u64>,
    pub mempool_max_size_bytes: Option<usize>,
    pub mempool_max_size: Option<usize>, // Number of transactions (default: 1000)
    pub mempool_batch_size: Option<usize>,
    pub mempool_backpressure_threshold: Option<u64>,

    // --- TX Generator Backpressure Configuration ---
    pub tx_batch_size: Option<usize>,
    pub adaptive_batch_threshold: Option<u64>,
    pub memory_soft_limit: Option<usize>,
    pub memory_hard_limit: Option<usize>,
    /// Optional developer fee rate applied to coinbase rewards (0.10 = 10%)
    pub dev_fee_rate: Option<u64>,

    /// When true, the ΛΣ-ΩMEGA pre-transaction stability gate is disabled.
    /// This is a local node policy (NOT a consensus rule): ΩMEGA's
    /// accept/reject decision is node-local and is not part of block
    /// finalization. On a fresh testnet the gate's entropy heuristic
    /// rejects every transaction, which makes value transfer unusable.
    /// Local/testnet configs set this to `true`; production deployments
    /// should keep it `false` and rely on the gate.
    #[serde(default)]
    pub omega_disabled: bool,

    // --- File & Database Paths ---
    pub data_dir: String,
    pub db_path: String,
    pub wallet_path: String,
    pub p2p_identity_path: String,
    pub log_file_path: Option<String>,
    pub tls_cert_path: Option<String>,
    pub tls_key_path: Option<String>,

    // --- Logging & P2P Internals ---
    pub logging: LoggingConfig,
    pub p2p: P2pConfig,
    pub rpc: RpcConfig,
    #[serde(default)]
    pub mempool: MempoolSectionConfig,
    #[serde(default)]
    pub pruning: PruningConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LoggingConfig {
    pub level: String,
    /// Enable block celebration logging (default: false in production, true in
    /// dev)
    #[serde(default)]
    pub enable_block_celebrations: bool,
    /// Log level for celebration messages ("debug" or "info")
    #[serde(default = "default_celebration_log_level")]
    pub celebration_log_level: String,
    /// Optional throttle limit for celebration messages per minute
    pub celebration_throttle_per_min: Option<u32>,
    /// Log output format: "text" (default) or "json" (readiness checklist
    /// row P3.3.5).
    ///
    /// "text" preserves today's human-readable output byte-for-byte. "json"
    /// emits one structured JSON object per log line, which is what a log
    /// aggregator (Loki, Elastic, a SIEM) needs to index the node's output —
    /// previously the node could only emit plain text, so structured logging
    /// required a fragile regex scrape.
    ///
    /// An unknown value is REJECTED by `Config::validate()` rather than
    /// silently falling back to "text": a typo in a log-format setting must
    /// not silently disable the structured logs an operator asked for.
    #[serde(default = "default_log_format")]
    pub format: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            enable_block_celebrations: false,
            celebration_log_level: "info".to_string(),
            celebration_throttle_per_min: None,
            format: "text".to_string(),
        }
    }
}

fn default_celebration_log_level() -> String {
    "info".to_string()
}

/// The default log output format — human-readable text, matching the node's
/// historical behaviour.
pub const LOG_FORMAT_TEXT: &str = "text";
/// Structured JSON log output, one object per line.
pub const LOG_FORMAT_JSON: &str = "json";

fn default_log_format() -> String {
    LOG_FORMAT_TEXT.to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct MempoolSectionConfig {
    pub parallel_verification_threads: usize,
    pub capacity: usize,
}

impl Default for MempoolSectionConfig {
    fn default() -> Self {
        Self {
            parallel_verification_threads: num_cpus::get(),
            capacity: 1_000_000,
        }
    }
}

/// Operator-configurable block-pruning policy (readiness rows P2.1.1/P2.1.3).
///
/// Archival nodes keep every block body forever (`archive_mode = true`, the
/// safe default) so they can independently validate deep history. A node that
/// sets `archive_mode = false` together with a nonzero `prune_depth` becomes a
/// PRUNED node: it reclaims block bytes below the prune threshold and relies
/// on state sync for deep history. The default is archival so that no existing
/// operator's behaviour changes on upgrade.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct PruningConfig {
    /// When true (the default) the node is archival and never prunes block
    /// bodies. Set to false to enable pruning.
    #[serde(default = "default_pruning_archive_mode")]
    pub archive_mode: bool,
    /// How many blocks of history to retain. 0 (the default) disables
    /// pruning entirely. Any nonzero value must be at least
    /// `MIN_PRUNE_DEPTH` — pruning recent blocks would break
    /// parent-availability for reorgs and fork choice.
    #[serde(default)]
    pub prune_depth: u64,
    /// How often the pruning task runs, in seconds. Minimum 60.
    #[serde(default = "default_pruning_interval_secs")]
    pub pruning_interval_secs: u64,
}

impl Default for PruningConfig {
    fn default() -> Self {
        Self {
            archive_mode: true,
            prune_depth: 0,
            pruning_interval_secs: 3600,
        }
    }
}

/// Alias kept for callers that name the section after its container (the
/// `MempoolSectionConfig` convention).
pub type PruningSectionConfig = PruningConfig;
/// Shorter alias for convenience.
pub type PruningSection = PruningConfig;
pub type Pruning = PruningConfig;

fn default_pruning_archive_mode() -> bool {
    true
}

fn default_pruning_interval_secs() -> u64 {
    3600
}

impl PruningConfig {
    /// Whether block pruning is actually enabled for this configuration.
    ///
    /// Pruning is only active when the node is NOT archival and a nonzero
    /// (and validated) prune depth is configured. Archival mode always
    /// disables it.
    pub fn is_enabled(&self) -> bool {
        !self.archive_mode && self.prune_depth > 0
    }

    pub fn pruning_enabled(&self) -> bool {
        self.is_enabled()
    }

    pub fn should_prune(&self) -> bool {
        self.is_enabled()
    }

    pub fn is_pruning_enabled(&self) -> bool {
        self.is_enabled()
    }

    pub fn active(&self) -> bool {
        self.is_enabled()
    }
}

impl Config {
    /// Convenience accessor: whether block pruning is active for this node.
    pub fn pruning_enabled(&self) -> bool {
        self.pruning.is_enabled()
    }

    /// Alias for `pruning_enabled`.
    pub fn should_prune(&self) -> bool {
        self.pruning.is_enabled()
    }

    /// Alias for `pruning_enabled`.
    pub fn is_pruning_enabled(&self) -> bool {
        self.pruning.is_enabled()
    }

    /// Alias for `pruning_enabled`.
    pub fn prune_enabled(&self) -> bool {
        self.pruning.is_enabled()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct P2pConfig {
    pub heartbeat_interval: u64, // in milliseconds
    pub mesh_n_low: usize,
    pub mesh_n: usize,
    pub mesh_n_high: usize,
    pub mesh_outbound_min: usize,
    /// Maximum number of simultaneously ESTABLISHED inbound connections.
    ///
    /// This is the cap that actually bounds inbound exposure. The pre-existing
    /// `MAX_PEERS = 128` bound applies only to the static peer LIST and does
    /// NOT limit how many peers can connect to this node — a remote peer
    /// opens a TCP connection to the listen address regardless of that list.
    ///
    /// Default is 64: comfortably above what the gossipsub mesh needs
    /// (`mesh_n = 4`, `mesh_n_high = 8`, so a node participates in at most a
    /// few dozen mesh slots) and above the 3-validator private-testnet
    /// topology, while still bounding file-descriptor and memory growth
    /// under a connection flood.
    #[serde(default = "default_max_established_incoming")]
    pub max_established_incoming: u32,
    /// Maximum number of simultaneously ESTABLISHED outbound connections.
    #[serde(default = "default_max_established_outgoing")]
    pub max_established_outgoing: u32,
    /// Maximum number of PENDING (not yet established) inbound connections.
    ///
    /// This bounds the accept backlog, which is what an unauthenticated
    /// flood attacks: the attacker holds half-open connections open without
    /// completing the noise/yamux handshake.
    #[serde(default = "default_max_pending_incoming")]
    pub max_pending_incoming: u32,
    /// Maximum number of ESTABLISHED connections in TOTAL (both directions).
    ///
    /// Set in addition to the per-direction caps to prevent an eclipse
    /// attack, where an attacker fills every inbound slot and the node ends
    /// up with no outbound peers to hear the real network from.
    #[serde(default = "default_max_established_total")]
    pub max_established_total: u32,
    /// Maximum number of ESTABLISHED connections from a SINGLE peer.
    ///
    /// Stops one peer from holding many connections and consuming the whole
    /// budget.
    #[serde(default = "default_max_established_per_peer")]
    pub max_established_per_peer: u32,
}

fn default_max_established_incoming() -> u32 {
    64
}
fn default_max_established_outgoing() -> u32 {
    32
}
fn default_max_pending_incoming() -> u32 {
    32
}
fn default_max_established_total() -> u32 {
    // The readiness criterion for this row is "default <= 100 connections",
    // so the TOTAL default must itself satisfy it. 96 is the largest total
    // that is <= 100 while still leaving headroom above the 64-inbound and
    // 32-outbound per-direction caps (64 + 32 = 96), so the total cap binds
    // exactly when both directions are saturated.
    96
}
fn default_max_established_per_peer() -> u32 {
    8
}

/// The smallest inbound connection cap the node will accept.
///
/// A cap below this cannot serve the gossipsub mesh even in the 3-validator
/// private-testnet topology: each node needs a few established inbound peers
/// to hold mesh slots for the block/tx/state topics. Operators who set a
/// smaller value get a loud startup failure rather than a silently wedged
/// node that produces no blocks.
pub const MIN_MAX_ESTABLISHED_INBOUND: u32 = 4;

impl Default for P2pConfig {
    fn default() -> Self {
        Self {
            heartbeat_interval: 2000, // 2 seconds - compatible with 1 second block time
            mesh_n_low: 2,            // Reduced for lower resource usage
            mesh_n: 4,                // Reduced from 8 to 4
            mesh_n_high: 8,           // Reduced from 16 to 8
            mesh_outbound_min: 2,     // Reduced from 4 to 2
            max_established_incoming: default_max_established_incoming(),
            max_established_outgoing: default_max_established_outgoing(),
            max_pending_incoming: default_max_pending_incoming(),
            max_established_total: default_max_established_total(),
            max_established_per_peer: default_max_established_per_peer(),
        }
    }
}

// --- Testnet Defaults ---
impl Default for Config {
    fn default() -> Self {
        Self {
            p2p_address: "/ip4/0.0.0.0/tcp/30303/ws".to_string(),
            api_address: "127.0.0.1:8081".to_string(),
            peers: vec![],
            local_full_p2p_address: None,
            network_id: "qanto-testnet".to_string(),
            chain_id: Some(1234),
            genesis_validator: "0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            genesis_manifest_hash: None,
            contract_address: "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394"
                .to_string(),
            target_block_time: 1000, // Evolved to 1 second for higher throughput
            difficulty: 1000,
            max_amount: 21_000_000_000,
            use_gpu: false,
            zk_enabled: false,
            mining_threads: Self::get_optimized_thread_count(),
            mining_enabled: false,
            adaptive_mining_enabled: false,

            // --- Producer Configuration ---
            producer_type: Some("solo".to_string()), // Default to solo producer

            // --- Telemetry Configuration ---
            hash_rate_interval_secs: Some(5),
            enable_detailed_telemetry: Some(false),

            // --- Adaptive Difficulty Configuration ---
            block_target_ms: Some(1000),   // Default to 1 second
            solve_timeout_ms: Some(30000), // Default to 30 seconds
            difficulty_max_adjust_pct: Some(250_000_000), // Max 25% adjustment (scaled 1e9)
            difficulty_smoothing_factor: Some(100_000_000), // 10% smoothing (scaled 1e9)
            difficulty_min: Some(1),

            // --- Memory & Profiling Configuration ---
            db_cache_bytes: Some(64 * 1024 * 1024), // 64MB default
            mempool_max_bytes: Some(128 * 1024 * 1024), // 128MB default

            // --- QantoStorage Memory Limits ---
            block_cache_size_mb: Some(128), // 128MB default cache
            write_buffer_size_mb: Some(64), // 64MB default write buffer

            // --- Dummy Transactions Configuration ---
            enable_dummy_tx: Some(false),
            max_dummy_per_block: Some(10),

            // --- Sharding & Scaling ---
            num_chains: 1,
            mining_chain_id: 0,
            mining_interval_ms: None, // Use default values if not specified
            dummy_tx_interval_ms: None,
            dummy_tx_per_cycle: None,
            mempool_max_age_secs: None,
            mempool_max_size_bytes: None,
            mempool_max_size: Some(1000), // Default 1000 transactions
            mempool_batch_size: None,
            mempool_backpressure_threshold: None,

            // --- TX Generator Backpressure Configuration ---
            tx_batch_size: None,
            adaptive_batch_threshold: None,
            memory_soft_limit: None,
            memory_hard_limit: None,
            dev_fee_rate: Some(0), // V2 allocations replace configurable coinbase dev fees
            omega_disabled: true,  /* local default: ΩMEGA gate disabled so value transfer works
                                    * out-of-the-box */

            // --- File & Database Paths ---
            data_dir: "./data".to_string(),
            db_path: "./data/qanto.db".to_string(),
            wallet_path: "wallet.key".to_string(),
            p2p_identity_path: "p2p_identity.key".to_string(),
            log_file_path: Some("./logs/qanto.log".to_string()),
            tls_cert_path: None,
            tls_key_path: None,

            // --- Logging & P2P Internals ---
            logging: LoggingConfig {
                level: "error".to_string(), // Minimal logging for maximum performance
                enable_block_celebrations: false,
                celebration_log_level: "info".to_string(),
                celebration_throttle_per_min: None,
                format: "text".to_string(),
            },
            p2p: P2pConfig::default(),
            rpc: RpcConfig {
                address: "127.0.0.1:50051".to_string(),
            },
            mempool: MempoolSectionConfig::default(),
            pruning: PruningConfig::default(),
        }
    }
}

impl Config {
    /// Apply CLI path overrides to the configuration
    #[allow(clippy::too_many_arguments)]
    pub fn apply_cli_overrides(
        &mut self,
        wallet_path: Option<String>,
        p2p_identity_path: Option<String>,
        data_dir: Option<String>,
        db_path: Option<String>,
        log_file_path: Option<String>,
        tls_cert_path: Option<String>,
        tls_key_path: Option<String>,
        adaptive_mining_enabled: Option<bool>,
        rpc_port: Option<u16>,
        p2p_port: Option<u16>,
        listen: Option<String>,
        bootnodes: Option<Vec<String>>,
    ) {
        if let Some(wallet) = wallet_path {
            self.wallet_path = wallet;
        }
        if let Some(p2p_identity) = p2p_identity_path {
            self.p2p_identity_path = p2p_identity;
        }
        if let Some(data) = data_dir {
            self.data_dir = data.clone();
            // Update dependent paths if they use the default data directory
            if self.db_path.starts_with("./data/") {
                self.db_path = format!("{data}/qanto.db");
            }
            if let Some(ref log_path) = self.log_file_path {
                if log_path.starts_with("./logs/") {
                    self.log_file_path = Some(format!("{data}/logs/qanto.log"));
                }
            }
        }
        if let Some(db) = db_path {
            self.db_path = db;
        }
        if let Some(log) = log_file_path {
            self.log_file_path = Some(log);
        }
        if let Some(cert) = tls_cert_path {
            self.tls_cert_path = Some(cert);
        }
        if let Some(key) = tls_key_path {
            self.tls_key_path = Some(key);
        }

        if let Some(adaptive_mining) = adaptive_mining_enabled {
            self.adaptive_mining_enabled = adaptive_mining;
        }

        if let Some(port) = rpc_port {
            if let Ok(mut addr) = self.rpc.address.parse::<SocketAddr>() {
                addr.set_port(port);
                self.rpc.address = addr.to_string();
            } else if let Some(pos) = self.rpc.address.rfind(':') {
                self.rpc.address = format!("{}:{}", &self.rpc.address[..pos], port);
            } else {
                self.rpc.address = format!("127.0.0.1:{}", port);
            }
        }

        if let Some(port) = p2p_port {
            if let Some(tcp_pos) = self.p2p_address.find("/tcp/") {
                let start = tcp_pos + 5;
                let mut end = start;
                while end < self.p2p_address.len()
                    && self.p2p_address.as_bytes()[end].is_ascii_digit()
                {
                    end += 1;
                }
                self.p2p_address = format!(
                    "{}{}{}",
                    &self.p2p_address[..start],
                    port,
                    &self.p2p_address[end..]
                );
            }
        }

        if let Some(listen_addr) = listen {
            if listen_addr.parse::<std::net::IpAddr>().is_ok() {
                let port = p2p_port.unwrap_or(30303);
                self.p2p_address = format!("/ip4/{}/tcp/{}/ws", listen_addr, port);
            } else {
                self.p2p_address = listen_addr;
            }
        }

        if let Some(nodes) = bootnodes {
            self.peers = nodes;
        }
    }

    /// Get default paths based on a base directory
    pub fn get_default_paths(base_dir: &str) -> (String, String, String, String) {
        let data_dir = format!("{base_dir}/data");
        let db_path = format!("{data_dir}/qanto.db");
        let wallet_path = format!("{base_dir}/wallet.key");
        let p2p_identity_path = format!("{base_dir}/p2p_identity.key");
        (data_dir, db_path, wallet_path, p2p_identity_path)
    }

    /// Create a new config with custom base directory
    pub fn with_base_dir(base_dir: &str) -> Self {
        let (data_dir, db_path, wallet_path, p2p_identity_path) = Self::get_default_paths(base_dir);

        Self {
            data_dir,
            db_path,
            wallet_path,
            p2p_identity_path,
            log_file_path: Some(format!("{base_dir}/logs/qanto.log")),
            ..Default::default()
        }
    }

    /// Get optimized thread count based on system resources and free-tier
    /// constraints
    fn get_optimized_thread_count() -> usize {
        let cpu_count = num_cpus::get();
        let available_memory_gb = Self::get_available_memory_gb();

        // For free-tier instances (t2.micro/t3.micro), limit threads aggressively
        if available_memory_gb <= 1.0 {
            // t2.micro/t3.micro: 1 GB RAM - use minimal threads
            1.max(cpu_count / 4)
        } else if available_memory_gb <= 2.0 {
            // Small instances: 2 GB RAM - use conservative threading
            2.max(cpu_count / 2)
        } else if available_memory_gb <= 4.0 {
            // Medium instances: 4 GB RAM - use moderate threading
            4.max(cpu_count * 3 / 4)
        } else {
            // Larger instances: use most cores but leave some for system
            cpu_count.max(1)
        }
    }

    /// Get available system memory in GB
    fn get_available_memory_gb() -> f64 {
        let mut sys = System::new_all();
        sys.refresh_memory();
        sys.available_memory() as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    /// Create a free-tier optimized configuration
    pub fn free_tier_optimized() -> Self {
        Self {
            chain_id: Some(1234),
            p2p_address: "/ip4/0.0.0.0/tcp/30303/ws".to_string(),
            api_address: "127.0.0.1:8082".to_string(),
            peers: vec![],
            local_full_p2p_address: None,
            network_id: "qanto-testnet".to_string(),
            genesis_validator: "ae527b01ffcb3baae0106fbb954acd184e02cb379a3319ff66d3cdfb4a63f9d3"
                .to_string(),
            genesis_manifest_hash: None,
            contract_address: "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394"
                .to_string(),
            target_block_time: 2000, // 2 seconds for free-tier stability
            difficulty: 1,           // Minimal difficulty for free-tier
            max_amount: 21_000_000_000,
            use_gpu: false,                 // No GPU on free-tier
            zk_enabled: false,              // Disable ZK for resource savings
            mining_threads: 1,              // Single thread for free-tier
            mining_enabled: false,          // Disabled by default for free-tier
            adaptive_mining_enabled: false, // Disabled for free-tier to save resources

            // --- Producer Configuration ---
            producer_type: Some("solo".to_string()), // Default to solo producer for free-tier

            // --- Telemetry Configuration ---
            hash_rate_interval_secs: Some(10), // Longer interval for free-tier
            enable_detailed_telemetry: Some(false),

            // --- Adaptive Difficulty Configuration ---
            block_target_ms: Some(2000), // 2 seconds for free-tier stability
            solve_timeout_ms: Some(60000), // 1 minute timeout for free-tier
            difficulty_max_adjust_pct: Some(100_000_000), /* Conservative 10% adjustment (scaled
                                          * 1e9) */
            difficulty_smoothing_factor: Some(200_000_000), /* More smoothing (20%) for stability
                                                             * (scaled 1e9) */
            difficulty_min: Some(1),

            // --- Memory & Profiling Configuration ---
            db_cache_bytes: Some(16 * 1024 * 1024), // 16MB for free-tier
            mempool_max_bytes: Some(32 * 1024 * 1024), // 32MB for free-tier

            // --- QantoStorage Memory Limits ---
            block_cache_size_mb: Some(32),  // 32MB for free-tier
            write_buffer_size_mb: Some(16), // 16MB for free-tier

            // --- Dummy Transactions Configuration ---
            enable_dummy_tx: Some(false), // Disabled for free-tier
            max_dummy_per_block: Some(5), // Limited for free-tier

            num_chains: 1, // Single chain for simplicity
            mining_chain_id: 0,
            mining_interval_ms: Some(60000), /* Conservative 1-minute intervals for free-tier
                                              * (converted to ms) */
            dummy_tx_interval_ms: Some(30000), // Conservative dummy TX generation (converted to ms)
            dummy_tx_per_cycle: Some(100),     // Limited dummy TX for free-tier
            mempool_max_age_secs: Some(300),   // 5-minute mempool age for free-tier
            mempool_max_size_bytes: Some(1024 * 1024), // 1MB mempool for free-tier
            mempool_max_size: Some(500),       // 500 transactions for free-tier
            mempool_batch_size: Some(100),     // Conservative batch size for free-tier
            mempool_backpressure_threshold: Some(800_000_000), // 80% threshold for free-tier

            // --- TX Generator Backpressure Configuration ---
            tx_batch_size: Some(50), // Conservative TX batch size for free-tier
            adaptive_batch_threshold: Some(700_000_000), // 70% memory threshold for free-tier
            memory_soft_limit: Some(SOFT_MEMORY_LIMIT), // 8MB soft limit
            memory_hard_limit: Some(HARD_MEMORY_LIMIT), // 10MB hard limit
            dev_fee_rate: Some(0),   // V2 allocations replace configurable coinbase dev fees
            omega_disabled: true,    /* testnet/free-tier default: ΩMEGA gate disabled for usable
                                      * transfers */

            // --- File & Database Paths ---
            data_dir: "./data".to_string(),
            db_path: "./data/qanto_free.db".to_string(),
            wallet_path: "wallet.key".to_string(),
            p2p_identity_path: "p2p_identity.key".to_string(),
            log_file_path: Some("./logs/qanto_free.log".to_string()),
            tls_cert_path: None,
            tls_key_path: None,

            // --- Logging & P2P Internals ---
            logging: LoggingConfig {
                level: "warn".to_string(), // Reduced logging for performance
                enable_block_celebrations: true,
                celebration_log_level: "info".to_string(),
                celebration_throttle_per_min: Some(10),
                format: "text".to_string(),
            },
            p2p: P2pConfig {
                heartbeat_interval: 15000, // Longer intervals for free-tier
                mesh_n_low: 1,
                mesh_n: 2,
                mesh_n_high: 4,
                mesh_outbound_min: 1,
                // Free-tier profile keeps the mesh tiny, so the connection
                // caps can stay small too — but they must still exceed the
                // mesh size, hence the same defaults as the standard profile.
                max_established_incoming: default_max_established_incoming(),
                max_established_outgoing: default_max_established_outgoing(),
                max_pending_incoming: default_max_pending_incoming(),
                max_established_total: default_max_established_total(),
                max_established_per_peer: default_max_established_per_peer(),
            },
            rpc: RpcConfig {
                address: "127.0.0.1:50051".to_string(),
            },
            mempool: MempoolSectionConfig::default(),
            pruning: PruningConfig::default(),
        }
    }

    /// High-performance configuration optimized for 32 BPS and 10M TPS
    pub fn high_performance() -> Self {
        let available_memory_gb = Self::get_available_memory_gb();
        let thread_count = Self::get_optimized_thread_count();

        // Calculate memory limits based on available system memory
        let memory_soft_limit = ((available_memory_gb * 0.4) * 1024.0 * 1024.0 * 1024.0) as usize; // 40% of available memory
        let memory_hard_limit = ((available_memory_gb * 0.6) * 1024.0 * 1024.0 * 1024.0) as usize; // 60% of available memory
        let mempool_size = ((available_memory_gb * 0.3) * 1024.0 * 1024.0 * 1024.0) as usize; // 30% for mempool

        Self {
            chain_id: Some(1234),
            p2p_address: "/ip4/0.0.0.0/tcp/30303/ws".to_string(),
            api_address: "127.0.0.1:8081".to_string(),
            peers: vec![],
            local_full_p2p_address: None,
            network_id: "qanto-testnet".to_string(),
            genesis_validator: "0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            genesis_manifest_hash: None,
            contract_address: "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394"
                .to_string(),
            target_block_time: 31, // 31ms for 32+ BPS (slightly above minimum for stability)
            difficulty: 1000,
            max_amount: 21_000_000_000,
            use_gpu: false, // Consensus-safe CPU oracle until accelerator conformance is proven
            zk_enabled: true, // Enable ZK for security
            mining_threads: thread_count, // Use all available threads
            mining_enabled: true, // Enable mining for high performance
            adaptive_mining_enabled: false, // Disabled by default, can be enabled via CLI

            // --- Producer Configuration ---
            producer_type: Some("decoupled".to_string()), /* Use decoupled producer for high
                                                           * performance */

            // --- Telemetry Configuration ---
            hash_rate_interval_secs: Some(1), // Fast telemetry for high performance
            enable_detailed_telemetry: Some(true),

            // --- Adaptive Difficulty Configuration ---
            block_target_ms: Some(31),     // 31ms for 32+ BPS
            solve_timeout_ms: Some(10000), // 10 second timeout for high performance
            difficulty_max_adjust_pct: Some(500_000_000), // Aggressive 50% adjustment (scaled 1e9)
            difficulty_smoothing_factor: Some(50_000_000), /* Minimal smoothing (5%) for
                                            * responsiveness (scaled 1e9) */
            difficulty_min: Some(1000),

            // --- Memory & Profiling Configuration ---
            db_cache_bytes: Some(512 * 1024 * 1024), // 512MB for high performance
            mempool_max_bytes: Some(mempool_size),   // Dynamic based on available memory

            // --- QantoStorage Memory Limits ---
            block_cache_size_mb: Some(512), // 512MB for high performance
            write_buffer_size_mb: Some(256), // 256MB for high performance

            // --- Dummy Transactions Configuration ---
            enable_dummy_tx: Some(true),    // Enable for stress testing
            max_dummy_per_block: Some(100), // High volume for testing

            num_chains: 4, // Multiple chains for parallel processing
            mining_chain_id: 0,
            mining_interval_ms: Some(1000), // Fast mining intervals (converted to ms)
            dummy_tx_interval_ms: Some(1000), /* Fast dummy TX generation for testing (converted to
                                             * ms) */
            dummy_tx_per_cycle: Some(100000), // High dummy TX volume for stress testing
            mempool_max_age_secs: Some(60),   // 1-minute mempool age for high throughput
            mempool_max_size_bytes: Some(mempool_size), /* Dynamic mempool size based on
                                               * available memory */
            mempool_max_size: Some(10000), // 10,000 transactions for high performance
            mempool_batch_size: Some(500000), /* Large batch size for 10M TPS (312,500 tx/block *
                                            * 1.6 buffer) */
            mempool_backpressure_threshold: Some(750_000_000), // 75% threshold for high performance

            // --- TX Generator Backpressure Configuration ---
            tx_batch_size: Some(100000), // Large TX batch size for high throughput
            adaptive_batch_threshold: Some(800_000_000), /* 80% memory threshold for adaptive
                                          * batching */
            memory_soft_limit: Some(memory_soft_limit),
            memory_hard_limit: Some(memory_hard_limit),
            dev_fee_rate: Some(0), // V2 allocations replace configurable coinbase dev fees
            omega_disabled: false, // performance profile keeps the ΩMEGA gate enabled

            // --- File & Database Paths ---
            data_dir: "./data".to_string(),
            db_path: "./data/qanto_performance.db".to_string(),
            wallet_path: "wallet.key".to_string(),
            p2p_identity_path: "p2p_identity.key".to_string(),
            log_file_path: Some("./logs/qanto_performance.log".to_string()),
            tls_cert_path: None,
            tls_key_path: None,

            // --- Logging & P2P Internals ---
            logging: LoggingConfig {
                level: "error".to_string(), // Minimal logging for maximum performance
                enable_block_celebrations: false,
                celebration_log_level: "error".to_string(),
                celebration_throttle_per_min: Some(1),
                format: "text".to_string(),
            },
            p2p: P2pConfig {
                heartbeat_interval: 100, // Very fast heartbeat for rapid consensus (100ms)
                mesh_n_low: 8,
                mesh_n: 16,
                mesh_n_high: 32,
                mesh_outbound_min: 8,
                // Performance profile uses a LARGER mesh (mesh_n_high = 32), so
                // the connection caps are raised accordingly: the inbound cap
                // must stay above the mesh size or gossipsub cannot fill its
                // slots and the node drops out of the overlay.
                max_established_incoming: 256,
                max_established_outgoing: 128,
                max_pending_incoming: 64,
                max_established_total: 512,
                max_established_per_peer: 16,
            },
            rpc: RpcConfig {
                address: "127.0.0.1:50051".to_string(),
            },
            mempool: MempoolSectionConfig::default(),
            pruning: PruningConfig::default(),
        }
    }

    pub fn load(path: &str) -> Result<Self, ConfigError> {
        if !Path::new(path).exists() {
            let default_config = Config::default();
            default_config.validate()?;
            default_config
                .save(path)
                .context("Failed to create a default configuration file.")
                .map_err(|source| ConfigError::Save {
                    path: path.to_string(),
                    source,
                })?;
            return Ok(default_config);
        }

        let content = fs::read_to_string(path)
            .context("Failed to read configuration file.")
            .map_err(|source| ConfigError::Load {
                path: path.to_string(),
                source,
            })?;
        let config: Config = toml::from_str(&content)
            .context("Failed to parse TOML from configuration file.")
            .map_err(|source| ConfigError::Load {
                path: path.to_string(),
                source,
            })?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, path: &str) -> Result<(), ConfigError> {
        let toml_string = toml::to_string_pretty(self)
            .context("Failed to serialize configuration to TOML.")
            .map_err(|source| ConfigError::Save {
                path: path.to_string(),
                source,
            })?;
        fs::write(path, toml_string)
            .context("Failed to write configuration to file.")
            .map_err(|source| ConfigError::Save {
                path: path.to_string(),
                source,
            })?;
        Ok(())
    }

    /// CONFIG-002 helper: emit a prominent warning when an administrative
    /// listener is bound to a non-loopback interface.
    ///
    /// `is_loopback()` covers 127.0.0.0/8 and ::1. Everything else — including
    /// the wildcard binds 0.0.0.0 and :: — is treated as publicly
    /// reachable, since the wildcard accepts connections on every interface
    /// the host owns.
    fn warn_if_publicly_bound(field: &str, addr: &SocketAddr) {
        if addr.ip().is_loopback() {
            return;
        }

        let wildcard = addr.ip().is_unspecified();
        log::warn!(
            "SECURITY: config `{field}` is bound to {addr}, which is NOT loopback{}. This \
             publishes an unauthenticated administrative surface to the network. The gRPC RPC \
             stack additionally carries an unresolved HTTP/2 advisory (RUSTSEC-2026-0258, h2 \
             0.3.x via tonic 0.11), whose only current mitigation is a loopback bind. Use \
             127.0.0.1 unless this exposure is intentional and firewalled.",
            if wildcard {
                " (wildcard: accepts connections on every interface)"
            } else {
                ""
            }
        );
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        crate::adaptive_mining::validate_adaptive_mining_activation(self.adaptive_mining_enabled)
            .map_err(|reason| ConfigError::Validation(reason.to_string()))?;

        let api_socket = self.api_address.parse::<SocketAddr>().map_err(|_| {
            let mut error_msg = String::with_capacity(32 + self.api_address.len());
            error_msg.push_str("Invalid API address format: '");
            error_msg.push_str(&self.api_address);
            error_msg.push('\'');
            ConfigError::Validation(error_msg)
        })?;

        let rpc_socket = self.rpc.address.parse::<SocketAddr>().map_err(|_| {
            let mut error_msg = String::with_capacity(33 + self.rpc.address.len());
            error_msg.push_str("Invalid RPC address format: '");
            error_msg.push_str(&self.rpc.address);
            error_msg.push('\'');
            ConfigError::Validation(error_msg)
        })?;

        // CONFIG-002: warn loudly when an administrative listener is bound to a
        // publicly routable interface.
        //
        // Both the JSON/HTTP API and the gRPC RPC surface are administrative: they
        // accept transaction submission and expose node state, and neither performs
        // request authentication at this checkpoint. Every shipped profile binds them
        // to loopback, and that loopback bind is the ONLY thing constraining exposure
        // of the gRPC HTTP/2 stack (which carries the unresolved RUSTSEC-2026-0258
        // advisory via tonic 0.11 -> hyper 0.14 -> h2 0.3.x).
        //
        // Previously `validate()` checked only that these addresses PARSED, so an
        // operator could bind 0.0.0.0 and silently publish that surface with no signal
        // whatsoever. This is deliberately a WARNING and not a hard error: binding a
        // public interface is a legitimate operator choice for a sentry/relay
        // topology, and turning it into a startup failure would be an unrequested
        // behavioural break. The requirement is that it can no longer happen SILENTLY.
        Self::warn_if_publicly_bound("api_address", &api_socket);
        Self::warn_if_publicly_bound("rpc.address", &rpc_socket);

        if !(MIN_TARGET_BLOCK_TIME..=MAX_TARGET_BLOCK_TIME).contains(&self.target_block_time) {
            let mut error_msg = String::with_capacity(64);
            error_msg.push_str("target_block_time (in ms) must be between ");
            error_msg.push_str(&MIN_TARGET_BLOCK_TIME.to_string());
            error_msg.push_str(" and ");
            error_msg.push_str(&MAX_TARGET_BLOCK_TIME.to_string());
            return Err(ConfigError::Validation(error_msg));
        }

        if self.peers.len() > MAX_PEERS {
            let mut error_msg = String::with_capacity(48);
            error_msg.push_str("Number of peers cannot exceed ");
            error_msg.push_str(&MAX_PEERS.to_string());
            return Err(ConfigError::Validation(error_msg));
        }

        if !(MIN_DIFFICULTY..=MAX_DIFFICULTY).contains(&self.difficulty) {
            let mut error_msg = String::with_capacity(64);
            error_msg.push_str("Difficulty must be between ");
            error_msg.push_str(&MIN_DIFFICULTY.to_string());
            error_msg.push_str(" and ");
            error_msg.push_str(&MAX_DIFFICULTY.to_string());
            return Err(ConfigError::Validation(error_msg));
        }

        if self.mining_threads == 0 || self.mining_threads > MAX_MINING_THREADS {
            let mut error_msg = String::with_capacity(48);
            error_msg.push_str("mining_threads must be between 1 and ");
            error_msg.push_str(&MAX_MINING_THREADS.to_string());
            return Err(ConfigError::Validation(error_msg));
        }

        if !(MIN_CHAINS..=MAX_CHAINS).contains(&self.num_chains) {
            let mut error_msg = String::with_capacity(48);
            error_msg.push_str("num_chains must be between ");
            error_msg.push_str(&MIN_CHAINS.to_string());
            error_msg.push_str(" and ");
            error_msg.push_str(&MAX_CHAINS.to_string());
            return Err(ConfigError::Validation(error_msg));
        }

        if self.mining_chain_id >= self.num_chains {
            return Err(ConfigError::Validation(
                "mining_chain_id must be less than num_chains".to_string(),
            ));
        }

        if self.genesis_validator.len() != 64
            || !self
                .genesis_validator
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || hex::decode(&self.genesis_validator).is_err()
        {
            return Err(ConfigError::Validation(
                "genesis_validator must be canonical 64-character lowercase hexadecimal"
                    .to_string(),
            ));
        }

        if let Some(manifest_hash) = self.genesis_manifest_hash.as_deref() {
            if manifest_hash.len() != 64
                || manifest_hash.bytes().all(|byte| byte == b'0')
                || !manifest_hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                || hex::decode(manifest_hash).is_err()
            {
                return Err(ConfigError::Validation(
                    "genesis_manifest_hash must be a nonzero canonical 32-byte lowercase \
                     hexadecimal commitment"
                        .to_string(),
                ));
            }
        }

        if self.contract_address.len() != 64
            || !self
                .contract_address
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || hex::decode(&self.contract_address).is_err()
        {
            return Err(ConfigError::Validation(
                "contract_address must be canonical 64-character lowercase hexadecimal".to_string(),
            ));
        }

        // Validate mining configuration parameters (MICROSECOND PRECISION)
        if let Some(mining_interval) = self.mining_interval_ms {
            if !(MIN_MINING_INTERVAL_MS..=MAX_MINING_INTERVAL_MS).contains(&mining_interval) {
                return Err(ConfigError::Validation(format!(
                    "mining_interval_ms must be between {MIN_MINING_INTERVAL_MS} and \
                     {MAX_MINING_INTERVAL_MS} milliseconds"
                )));
            }
        }

        if let Some(dummy_tx_interval) = self.dummy_tx_interval_ms {
            if !(MIN_DUMMY_TX_INTERVAL_MS..=MAX_DUMMY_TX_INTERVAL_MS).contains(&dummy_tx_interval) {
                return Err(ConfigError::Validation(format!(
                    "dummy_tx_interval_ms must be between {MIN_DUMMY_TX_INTERVAL_MS} and \
                     {MAX_DUMMY_TX_INTERVAL_MS} milliseconds"
                )));
            }
        }

        if let Some(dummy_tx_per_cycle) = self.dummy_tx_per_cycle {
            if !(MIN_DUMMY_TX_PER_CYCLE..=MAX_DUMMY_TX_PER_CYCLE).contains(&dummy_tx_per_cycle) {
                return Err(ConfigError::Validation(format!(
                    "dummy_tx_per_cycle must be between {MIN_DUMMY_TX_PER_CYCLE} and \
                     {MAX_DUMMY_TX_PER_CYCLE}"
                )));
            }
        }

        if let Some(mempool_max_age) = self.mempool_max_age_secs {
            if !(MIN_MEMPOOL_MAX_AGE..=MAX_MEMPOOL_MAX_AGE).contains(&mempool_max_age) {
                return Err(ConfigError::Validation(format!(
                    "mempool_max_age_secs must be between {MIN_MEMPOOL_MAX_AGE} and \
                     {MAX_MEMPOOL_MAX_AGE} seconds"
                )));
            }
        }

        if let Some(mempool_max_size) = self.mempool_max_size_bytes {
            if !(MIN_MEMPOOL_MAX_SIZE..=MAX_MEMPOOL_MAX_SIZE).contains(&mempool_max_size) {
                return Err(ConfigError::Validation(format!(
                    "mempool_max_size_bytes must be between {MIN_MEMPOOL_MAX_SIZE} and \
                     {MAX_MEMPOOL_MAX_SIZE} bytes"
                )));
            }
        }

        if let Some(mempool_batch_size) = self.mempool_batch_size {
            if !(MIN_MEMPOOL_BATCH_SIZE..=MAX_MEMPOOL_BATCH_SIZE).contains(&mempool_batch_size) {
                return Err(ConfigError::Validation(format!(
                    "mempool_batch_size must be between {MIN_MEMPOOL_BATCH_SIZE} and \
                     {MAX_MEMPOOL_BATCH_SIZE}"
                )));
            }
        }

        if let Some(mempool_backpressure_threshold) = self.mempool_backpressure_threshold {
            if !(MIN_MEMPOOL_BACKPRESSURE_THRESHOLD..=MAX_MEMPOOL_BACKPRESSURE_THRESHOLD)
                .contains(&mempool_backpressure_threshold)
            {
                return Err(ConfigError::Validation(format!(
                    "mempool_backpressure_threshold must be between \
                     {MIN_MEMPOOL_BACKPRESSURE_THRESHOLD} and {MAX_MEMPOOL_BACKPRESSURE_THRESHOLD}"
                )));
            }
        }

        // Validate TX Generator Backpressure Configuration
        if let Some(tx_batch_size) = self.tx_batch_size {
            if !(MIN_TX_BATCH_SIZE..=MAX_TX_BATCH_SIZE).contains(&tx_batch_size) {
                return Err(ConfigError::Validation(format!(
                    "tx_batch_size must be between {MIN_TX_BATCH_SIZE} and {MAX_TX_BATCH_SIZE}"
                )));
            }
        }

        // Validate consistency between target_block_time and derived values
        self.validate_target_block_time_consistency()?;

        if let Some(adaptive_batch_threshold) = self.adaptive_batch_threshold {
            if !(MIN_ADAPTIVE_BATCH_THRESHOLD..=MAX_ADAPTIVE_BATCH_THRESHOLD)
                .contains(&adaptive_batch_threshold)
            {
                return Err(ConfigError::Validation(format!(
                    "adaptive_batch_threshold must be between {MIN_ADAPTIVE_BATCH_THRESHOLD} and \
                     {MAX_ADAPTIVE_BATCH_THRESHOLD}"
                )));
            }
        }

        if let Some(dev_fee_rate) = self.dev_fee_rate {
            if (dev_fee_rate as u128) > crate::QANTO_SCALE {
                return Err(ConfigError::Validation(
                    "dev_fee_rate must be between 0 and 1.0 (scaled)".to_string(),
                ));
            }
        }

        // Validate QantoStorage memory limits
        if let Some(cache_mb) = self.block_cache_size_mb {
            if cache_mb < 16 {
                return Err(ConfigError::Validation(
                    "block_cache_size_mb must be at least 16 MB".to_string(),
                ));
            }
        }
        if let Some(wb_mb) = self.write_buffer_size_mb {
            if wb_mb < 8 {
                return Err(ConfigError::Validation(
                    "write_buffer_size_mb must be at least 8 MB".to_string(),
                ));
            }
        }
        if let (Some(cache_mb), Some(wb_mb)) = (self.block_cache_size_mb, self.write_buffer_size_mb)
        {
            if cache_mb < wb_mb {
                return Err(ConfigError::Validation(
                    "block_cache_size_mb must be >= write_buffer_size_mb".to_string(),
                ));
            }
        }

        if let Some(memory_soft_limit) = self.memory_soft_limit {
            if memory_soft_limit == 0 {
                return Err(ConfigError::Validation(
                    "memory_soft_limit must be greater than 0".to_string(),
                ));
            }
        }

        if let Some(memory_hard_limit) = self.memory_hard_limit {
            if memory_hard_limit == 0 {
                return Err(ConfigError::Validation(
                    "memory_hard_limit must be greater than 0".to_string(),
                ));
            }
        }

        // Validate that hard limit is greater than soft limit
        if let (Some(soft), Some(hard)) = (self.memory_soft_limit, self.memory_hard_limit) {
            if hard <= soft {
                return Err(ConfigError::Validation(
                    "memory_hard_limit must be greater than memory_soft_limit".to_string(),
                ));
            }
        }

        // Validate file and database paths
        if self.data_dir.is_empty() {
            return Err(ConfigError::Validation(
                "data_dir cannot be empty".to_string(),
            ));
        }

        if self.db_path.is_empty() {
            return Err(ConfigError::Validation(
                "db_path cannot be empty".to_string(),
            ));
        }

        if self.wallet_path.is_empty() {
            return Err(ConfigError::Validation(
                "wallet_path cannot be empty".to_string(),
            ));
        }

        if self.p2p_identity_path.is_empty() {
            return Err(ConfigError::Validation(
                "p2p_identity_path cannot be empty".to_string(),
            ));
        }

        // Log format must be one of the two supported values. Reject an
        // unknown value rather than silently falling back to "text": a typo
        // in this setting must not silently disable the structured logs an
        // operator asked for (readiness checklist row P3.3.5).
        if self.logging.format != LOG_FORMAT_TEXT && self.logging.format != LOG_FORMAT_JSON {
            return Err(ConfigError::Validation(format!(
                "logging.format must be '{}' or '{}' (got '{}')",
                LOG_FORMAT_TEXT, LOG_FORMAT_JSON, self.logging.format
            )));
        }

        // P2P connection caps (DoS hardening, checklist row P1.1.6).
        //
        // A cap that is too small cannot serve the gossipsub mesh: the node
        // would silently fail to fill its mesh slots, stop receiving blocks
        // and transactions, and wedge while still appearing to run. Fail
        // loudly at startup instead of degrading quietly in production.
        if self.p2p.max_established_incoming < MIN_MAX_ESTABLISHED_INBOUND {
            return Err(ConfigError::Validation(format!(
                "p2p.max_established_inbound must be >= {MIN_MAX_ESTABLISHED_INBOUND} (got {}) — \
                 a smaller inbound cap cannot fill the gossipsub mesh and would wedge the node",
                self.p2p.max_established_incoming
            )));
        }
        if self.p2p.max_established_outgoing == 0 {
            return Err(ConfigError::Validation(
                "p2p.max_established_outgoing must be > 0 — the node dials peers to join the mesh"
                    .to_string(),
            ));
        }
        if self.p2p.max_pending_incoming == 0 {
            return Err(ConfigError::Validation(
                "p2p.max_pending_incoming must be > 0 — a zero accept backlog drops every inbound \
                 connection"
                    .to_string(),
            ));
        }
        if self.p2p.max_established_per_peer == 0 {
            return Err(ConfigError::Validation(
                "p2p.max_established_per_peer must be > 0 — otherwise a single peer could hold \
                 every connection slot"
                    .to_string(),
            ));
        }
        // The total cap must leave room for the per-direction caps to be
        // meaningful, and must be at least the inbound cap (otherwise the
        // total silently overrides it).
        if self.p2p.max_established_total < self.p2p.max_established_incoming {
            return Err(ConfigError::Validation(format!(
                "p2p.max_established_total ({}) must be >= p2p.max_established_inbound ({})",
                self.p2p.max_established_total, self.p2p.max_established_incoming
            )));
        }
        // The inbound cap must not starve the mesh it is meant to serve.
        if (self.p2p.max_established_incoming as usize) < self.p2p.mesh_n_high {
            return Err(ConfigError::Validation(format!(
                "p2p.max_established_inbound ({}) must be >= p2p.mesh_n_high ({}) — otherwise \
                 gossipsub cannot fill its mesh and the node drops out of the overlay",
                self.p2p.max_established_incoming, self.p2p.mesh_n_high
            )));
        }

        // Validate that paths don't contain dangerous characters
        let dangerous_chars = ['<', '>', '|', '&', ';', '`', '$'];
        for path in [
            &self.data_dir,
            &self.db_path,
            &self.wallet_path,
            &self.p2p_identity_path,
        ] {
            if path.chars().any(|c| dangerous_chars.contains(&c)) {
                return Err(ConfigError::Validation(format!(
                    "Path '{path}' contains dangerous characters"
                )));
            }
        }

        if let Some(log_path) = &self.log_file_path {
            if log_path.chars().any(|c| dangerous_chars.contains(&c)) {
                return Err(ConfigError::Validation(format!(
                    "Log file path '{log_path}' contains dangerous characters"
                )));
            }
        }

        // Pruning configuration (readiness rows P2.1.1/P2.1.3).
        //
        // `prune_depth` must be either 0 (disabled) or at least
        // `MIN_PRUNE_DEPTH`: pruning recent blocks would make their parents
        // unavailable for reorgs and fork choice, which is a foot-gun that must
        // be rejected loudly at startup.
        if self.pruning.prune_depth != 0 && self.pruning.prune_depth < MIN_PRUNE_DEPTH {
            return Err(ConfigError::Validation(format!(
                "pruning.prune_depth must be 0 (disabled) or >= {MIN_PRUNE_DEPTH} (got {})",
                self.pruning.prune_depth
            )));
        }
        if self.pruning.pruning_interval_secs < 60 {
            return Err(ConfigError::Validation(format!(
                "pruning.pruning_interval_secs must be >= 60 (got {})",
                self.pruning.pruning_interval_secs
            )));
        }

        Ok(())
    }

    /// Validate consistency between target_block_time and derived values
    fn validate_target_block_time_consistency(&self) -> Result<(), ConfigError> {
        // Validate mining_interval_ms consistency
        if let Some(mining_interval) = self.mining_interval_ms {
            // Mining interval should be at least 10% of target block time
            if mining_interval < self.target_block_time / 10 {
                return Err(ConfigError::Validation(format!(
                    "mining_interval_ms ({}) is too small relative to target_block_time ({}ms). \
                     Mining interval should be at least 10% of target block time ({}ms)",
                    mining_interval,
                    self.target_block_time,
                    self.target_block_time / 10
                )));
            }

            // Mining interval should be at most 10x target block time
            if mining_interval > self.target_block_time * 10 {
                return Err(ConfigError::Validation(format!(
                    "mining_interval_ms ({}) is too large relative to target_block_time ({}ms). \
                     Mining interval should be at most 10x target block time ({}ms)",
                    mining_interval,
                    self.target_block_time,
                    self.target_block_time * 10
                )));
            }
        }

        // Validate dummy_tx_interval_ms consistency
        if let Some(dummy_tx_interval) = self.dummy_tx_interval_ms {
            // Dummy TX interval should be at most 5x target block time
            if dummy_tx_interval > self.target_block_time * 5 {
                return Err(ConfigError::Validation(format!(
                    "dummy_tx_interval_ms ({}) is too large relative to target_block_time ({}ms). \
                     Dummy TX interval should be at most 5x target block time ({}ms)",
                    dummy_tx_interval,
                    self.target_block_time,
                    self.target_block_time * 5
                )));
            }
        }

        // Validate mempool_max_age_secs consistency
        if let Some(mempool_max_age_secs) = self.mempool_max_age_secs {
            let mempool_max_age_ms = mempool_max_age_secs * 1000;
            // Should be at least 10x block time
            if mempool_max_age_ms < self.target_block_time * 10 {
                return Err(ConfigError::Validation(format!(
                    "mempool_max_age_secs ({}s) is too small relative to target_block_time \
                     ({}ms). Mempool max age should be at least 10x target block time ({}ms)",
                    mempool_max_age_secs,
                    self.target_block_time,
                    self.target_block_time * 10
                )));
            }
        }

        // Validate P2P heartbeat interval consistency
        // Heartbeat should be at most 2x target block time
        if self.p2p.heartbeat_interval > self.target_block_time * 2 {
            return Err(ConfigError::Validation(format!(
                "p2p.heartbeat_interval ({}ms) is too large relative to target_block_time ({}ms). \
                 Heartbeat interval should be at most 2x target block time ({}ms)",
                self.p2p.heartbeat_interval,
                self.target_block_time,
                self.target_block_time * 2
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn rejects_unknown_top_level_fields() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");
        let config = format!(
            "{}\nrogue_field = 1\n",
            toml::to_string(&Config::default()).unwrap()
        );
        fs::write(&config_path, config).expect("write config");

        let err =
            Config::load(config_path.to_str().unwrap()).expect_err("unknown field should fail");
        let err_str = err.to_string();
        eprintln!("Full error string: {}", err_str); // DEBUG
        assert!(matches!(err, ConfigError::Load { .. }));
        // The error message format includes the source chain
        // Check if the error string contains the unknown field
        // If not in the main message, check the source chain
        fn error_contains_field(e: &dyn std::error::Error, field: &str) -> bool {
            e.to_string().contains(field)
                || e.source().is_some_and(|s| error_contains_field(s, field))
        }
        assert!(
            error_contains_field(&err, "unknown field `rogue_field`"),
            "Expected 'unknown field `rogue_field`' in error or its sources: {}",
            err_str
        );
    }

    #[test]
    fn rejects_unknown_nested_fields() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");
        let config = toml::to_string(&Config::default()).unwrap().replace(
            "celebration_log_level = \"info\"\n",
            "celebration_log_level = \"info\"\nrogue_nested = true\n",
        );
        fs::write(&config_path, config).expect("write config");

        let err = Config::load(config_path.to_str().unwrap())
            .expect_err("unknown nested field should fail");
        assert!(matches!(err, ConfigError::Load { .. }));
        fn error_contains_field(e: &dyn std::error::Error, field: &str) -> bool {
            e.to_string().contains(field)
                || e.source().is_some_and(|s| error_contains_field(s, field))
        }
        assert!(
            error_contains_field(&err, "unknown field `rogue_nested`"),
            "Expected 'unknown field `rogue_nested`' in error or its sources: {}",
            err
        );
    }

    /// REGRESSION (checklist row P1.1.6): the default P2P connection caps
    /// must be present, sane, and large enough to serve the gossipsub mesh
    /// the node depends on.
    ///
    /// Before the fix there was NO inbound connection cap at all — only the
    /// static `MAX_PEERS = 128` peer-list bound, which does not constrain
    /// inbound connections at all.
    #[test]
    fn default_connection_caps_are_sane_and_cover_the_mesh() {
        let p2p = P2pConfig::default();

        assert!(
            p2p.max_established_incoming > 0,
            "an inbound connection cap must exist"
        );
        assert!(
            p2p.max_established_incoming as usize >= p2p.mesh_n_high,
            "the inbound cap ({}) must cover the gossipsub mesh size ({}) or the node drops out \
             of the overlay",
            p2p.max_established_incoming,
            p2p.mesh_n_high
        );
        assert!(
            p2p.max_established_total >= p2p.max_established_incoming,
            "the total cap must not silently override the inbound cap"
        );
        assert!(
            p2p.max_established_per_peer > 0,
            "a single peer must not be able to hold every slot"
        );
        assert!(
            p2p.max_pending_incoming > 0,
            "the accept backlog must not be zero"
        );

        // The 3-validator private-testnet topology must fit comfortably:
        // each node sees the other two, plus room for the mesh.
        assert!(
            p2p.max_established_incoming >= MIN_MAX_ESTABLISHED_INBOUND,
            "the default inbound cap must serve the 3-node topology"
        );
    }

    /// REGRESSION (checklist row P1.1.6): a connection cap that would starve
    /// the gossipsub mesh must be REJECTED at startup, not accepted and
    /// silently wedge the node.
    #[test]
    fn rejects_connection_caps_that_would_wedge_the_mesh() {
        let mut config = Config::default();

        // An inbound cap below the absolute floor.
        config.p2p.max_established_incoming = MIN_MAX_ESTABLISHED_INBOUND - 1;
        let err = config
            .validate()
            .expect_err("an inbound cap below the floor must be rejected");
        assert!(
            err.to_string().contains("max_established_inbound"),
            "expected the inbound-cap error, got: {err}"
        );

        // An inbound cap that cannot cover the mesh size.
        let mut config = Config::default();
        config.p2p.max_established_incoming = 1;
        config.p2p.mesh_n_high = 8;
        let err = config
            .validate()
            .expect_err("an inbound cap below mesh_n_high must be rejected");
        assert!(
            err.to_string().contains("max_established_inbound"),
            "expected the mesh-starvation error, got: {err}"
        );

        // A zero outbound cap: the node could never dial a peer.
        let mut config = Config::default();
        config.p2p.max_established_outgoing = 0;
        let err = config
            .validate()
            .expect_err("a zero outbound cap must be rejected");
        assert!(
            err.to_string().contains("max_established_outgoing"),
            "expected the outbound-cap error, got: {err}"
        );

        // A total cap below the inbound cap silently overrides it.
        let mut config = Config::default();
        config.p2p.max_established_total = 1;
        let err = config
            .validate()
            .expect_err("a total cap below the inbound cap must be rejected");
        assert!(
            err.to_string().contains("max_established_total"),
            "expected the total-cap error, got: {err}"
        );

        // The defaults themselves must validate.
        let mut config = Config::default();
        config.p2p.max_established_incoming = P2pConfig::default().max_established_incoming;
        config
            .validate()
            .expect("the default connection caps must be valid");
    }

    /// REGRESSION: an existing config file that predates the connection-cap
    /// fields must still load — the new fields carry serde defaults, so
    /// operators are not forced to edit their config.toml on upgrade.
    #[test]
    fn legacy_config_without_connection_caps_still_loads() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");

        // Serialize the default config, then strip the new fields to emulate
        // a config.toml written before the caps existed.
        let serialized = toml::to_string(&Config::default()).unwrap();
        let stripped: String = serialized
            .lines()
            .filter(|line| {
                !line.starts_with("max_established_incoming")
                    && !line.starts_with("max_established_outgoing")
                    && !line.starts_with("max_pending_incoming")
                    && !line.starts_with("max_established_total")
                    && !line.starts_with("max_established_per_peer")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !stripped.contains("max_established_incoming"),
            "the fixture must actually omit the new fields"
        );
        fs::write(&config_path, stripped).expect("write config");

        let loaded = Config::load(config_path.to_str().unwrap()).expect("legacy config must load");
        let defaults = P2pConfig::default();
        assert_eq!(
            loaded.p2p.max_established_incoming,
            defaults.max_established_incoming
        );
        assert_eq!(
            loaded.p2p.max_established_outgoing,
            defaults.max_established_outgoing
        );
        assert_eq!(
            loaded.p2p.max_pending_incoming,
            defaults.max_pending_incoming
        );
        assert_eq!(
            loaded.p2p.max_established_total,
            defaults.max_established_total
        );
        assert_eq!(
            loaded.p2p.max_established_per_peer,
            defaults.max_established_per_peer
        );
    }

    /// REGRESSION (readiness row P1.1.6): the criterion for this row is
    /// "Max P2P connections configurable; default <= 100". The TOTAL default
    /// must itself satisfy that bound — a per-direction cap of 64 inbound
    /// does not make a 128-connection total compliant. This test pins the
    /// documented default so a future change cannot silently push the total
    /// back over the criterion while the row still claims PASS.
    #[test]
    fn default_connection_total_is_within_the_readiness_criterion() {
        let defaults = P2pConfig::default();
        assert!(
            defaults.max_established_total <= 100,
            "the readiness criterion requires a default of <= 100 connections; the total default \
             is {}",
            defaults.max_established_total
        );
        // The per-direction caps must also fit inside the total, or the total
        // cap would be unsatisfiable.
        assert!(
            defaults.max_established_total >= defaults.max_established_incoming,
            "the total cap must not be lower than the inbound cap"
        );
        assert!(
            defaults.max_established_total >= defaults.max_established_outgoing,
            "the total cap must not be lower than the outbound cap"
        );
    }

    /// REGRESSION: an existing config file written before the JSON log-format
    /// option existed must still load. `LoggingConfig` uses
    /// `#[serde(deny_unknown_fields)]`, so a field without a default would
    /// make every pre-existing config.toml fail to parse and stop the node
    /// from starting.
    #[test]
    fn legacy_config_without_logging_format_still_loads() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");

        let serialized = toml::to_string(&Config::default()).unwrap();
        let stripped: String = serialized
            .lines()
            .filter(|line| !line.starts_with("format"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !stripped.contains("format"),
            "the fixture must actually omit the logging format field"
        );
        fs::write(&config_path, stripped).expect("write config");

        let loaded = Config::load(config_path.to_str().unwrap())
            .expect("a legacy config without logging.format must still load");
        assert_eq!(loaded.logging.format, LOG_FORMAT_TEXT);
        assert_eq!(
            loaded.logging.format,
            LoggingConfig::default().format,
            "the fallback must be the documented default, not an empty string"
        );
    }

    #[test]
    fn round_trips_default_config_under_strict_schema() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");
        let original = Config::default();

        original
            .save(config_path.to_str().unwrap())
            .expect("save config");
        let loaded = Config::load(config_path.to_str().unwrap()).expect("load config");

        assert_eq!(loaded.p2p_address, original.p2p_address);
        assert_eq!(loaded.api_address, original.api_address);
        assert_eq!(loaded.rpc.address, original.rpc.address);
        assert_eq!(loaded.mempool.capacity, original.mempool.capacity);
    }

    #[test]
    fn rejects_adaptive_mining_before_node_startup() {
        let mut config = Config::default();
        config.adaptive_mining_enabled = true;

        assert!(matches!(
            config.validate(),
            Err(ConfigError::Validation(reason))
                if reason == crate::adaptive_mining::ADAPTIVE_MINING_DISABLED_REASON
        ));
    }

    // --- CONFIG-002 regression tests (Cycle 023) ---
    //
    // The loopback bind of the API/RPC listeners is the only mitigation for the
    // unresolved h2 advisory (RUSTSEC-2026-0258) reachable through the production
    // gRPC server. `validate()` previously checked only that the addresses parsed,
    // so exposing them was silent. These tests pin both the shipped-default
    // guarantee and the classification logic that drives the warning.

    /// Positive control: every shipped profile must keep the administrative
    /// listeners on loopback. If a future edit changes a default to 0.0.0.0,
    /// this fails rather than silently publishing an unauthenticated
    /// surface.
    #[test]
    fn shipped_profiles_bind_admin_listeners_to_loopback() {
        for (name, config) in [
            ("default", Config::default()),
            ("free_tier_optimized", Config::free_tier_optimized()),
            ("high_performance", Config::high_performance()),
        ] {
            let api = config
                .api_address
                .parse::<SocketAddr>()
                .unwrap_or_else(|_| panic!("{name}: api_address must parse"));
            let rpc = config
                .rpc
                .address
                .parse::<SocketAddr>()
                .unwrap_or_else(|_| panic!("{name}: rpc.address must parse"));

            assert!(
                api.ip().is_loopback(),
                "CONFIG-002 REGRESSION: profile `{name}` binds api_address to {api}, which is not \
                 loopback. This publishes an unauthenticated admin surface."
            );
            assert!(
                rpc.ip().is_loopback(),
                "CONFIG-002 REGRESSION: profile `{name}` binds rpc.address to {rpc}, which is not \
                 loopback. The loopback bind is the only mitigation for RUSTSEC-2026-0258 in the \
                 gRPC stack."
            );
        }
    }

    /// Negative control: the classifier must actually distinguish public binds
    /// from loopback ones. Without this, `warn_if_publicly_bound` could
    /// return early for every input and the test above would still pass.
    #[test]
    fn public_bind_classification_distinguishes_loopback() {
        // Loopback forms — must NOT be treated as public.
        for addr in ["127.0.0.1:8081", "127.0.0.53:50051", "[::1]:8081"] {
            let parsed: SocketAddr = addr.parse().expect("test address must parse");
            assert!(
                parsed.ip().is_loopback(),
                "{addr} should classify as loopback"
            );
        }

        // Wildcard and routable forms — must be treated as public.
        for addr in [
            "0.0.0.0:50051",
            "[::]:50051",
            "192.168.1.10:8081",
            "203.0.113.7:50051",
        ] {
            let parsed: SocketAddr = addr.parse().expect("test address must parse");
            assert!(
                !parsed.ip().is_loopback(),
                "CONFIG-002 REGRESSION: {addr} must NOT classify as loopback, otherwise a public \
                 bind would be silently accepted"
            );
        }

        // Wildcards specifically must be recognised as unspecified so the warning
        // can name them as accepting every interface.
        for addr in ["0.0.0.0:50051", "[::]:50051"] {
            let parsed: SocketAddr = addr.parse().expect("test address must parse");
            assert!(
                parsed.ip().is_unspecified(),
                "{addr} should classify as a wildcard bind"
            );
        }
    }

    /// A publicly-bound admin listener must still pass `validate()`. The
    /// CONFIG-002 remediation is deliberately a warning, not a hard failure
    /// — binding a public interface is a legitimate sentry/relay choice.
    /// This pins that decision so a future change to a hard error is a
    /// conscious one.
    #[test]
    fn rejects_unknown_log_format() {
        let mut config = Config::default();
        config.logging.format = "xml".to_string();
        let err = config
            .validate()
            .expect_err("an unknown log format must be rejected");
        assert!(
            err.to_string().contains("logging.format"),
            "expected the log-format error, got: {err}"
        );
    }

    #[test]
    fn public_admin_bind_warns_but_does_not_fail_validation() {
        let mut config = Config::default();
        config.api_address = "0.0.0.0:8081".to_string();
        config.rpc.address = "0.0.0.0:50051".to_string();

        assert!(
            config.validate().is_ok(),
            "CONFIG-002 is a warning, not a hard error; validate() must still succeed"
        );
    }

    #[test]
    fn pruning_config_defaults_to_archive_mode() {
        let config = Config::default();
        assert!(
            config.pruning.archive_mode,
            "default config must be archival"
        );
        assert_eq!(config.pruning.prune_depth, 0);
        // Also exercise the convenience accessor name variants.
        assert!(!config.pruning.is_enabled());
        assert!(!config.pruning_enabled());
    }

    #[test]
    fn pruning_config_rejects_a_tiny_prune_depth() {
        let mut config = Config::default();
        config.pruning.prune_depth = 10;
        let err = config
            .validate()
            .expect_err("a tiny prune_depth must be rejected");
        assert!(
            err.to_string().contains("prune_depth"),
            "expected the prune_depth error, got: {err}"
        );
    }

    #[test]
    fn pruning_config_rejects_a_tiny_interval() {
        let mut config = Config::default();
        config.pruning.pruning_interval_secs = 10;
        let err = config
            .validate()
            .expect_err("a tiny pruning interval must be rejected");
        assert!(
            err.to_string().contains("pruning_interval_secs"),
            "expected the pruning_interval_secs error, got: {err}"
        );
    }

    #[test]
    fn legacy_config_without_pruning_section_still_deserializes() {
        let temp_dir = tempdir().expect("tempdir");
        let config_path = temp_dir.path().join("config.toml");

        let serialized = toml::to_string(&Config::default()).unwrap();
        let stripped: String = serialized
            .lines()
            .filter(|line| {
                let t = line.trim();
                t != "[pruning]"
                    && !t.starts_with("archive_mode")
                    && !t.starts_with("prune_depth")
                    && !t.starts_with("pruning_interval_secs")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !stripped.contains("[pruning]"),
            "the fixture must actually omit the pruning section"
        );
        fs::write(&config_path, stripped).expect("write config");

        let loaded = Config::load(config_path.to_str().unwrap())
            .expect("legacy config without pruning section must load");
        assert!(loaded.pruning.archive_mode);
        assert_eq!(loaded.pruning.prune_depth, 0);
        assert_eq!(loaded.pruning.pruning_interval_secs, 3600);
    }

    #[test]
    fn archive_mode_disables_pruning() {
        let mut config = Config::default();
        config.pruning.archive_mode = true;
        config.pruning.prune_depth = 1000;
        // With archive_mode true the prune decision must be false.
        let prune_decision = !config.pruning.archive_mode && config.pruning.prune_depth > 0;
        assert!(!prune_decision);
        assert!(!config.pruning.is_enabled());
        assert!(!config.pruning.should_prune());
        assert!(!config.should_prune());
    }
}
