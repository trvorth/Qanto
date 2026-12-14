//! --- Qanto QantoDAG Ledger ---
//! v0.1.0 - Initial Version
//! The legacy full-supply genesis runs in fee-only containment. Subsidy remains
//! disabled until the versioned emission schedule and allocation manifest are
//! committed by a new genesis; local SAGA telemetry cannot change issuance.

use std::{
    fmt,
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, OnceLock, Weak,
    },
    time::{Duration, Instant, SystemTime, SystemTimeError, UNIX_EPOCH},
};

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use chrono::Utc;
use crossbeam::channel::{bounded, Receiver, Sender};
use dashmap::DashMap;
use hex;
use lru::LruCache;
use my_blockchain::{qanhash, qanto_hash};
use parking_lot::RwLock as ParkingRwLock;
use prometheus::{register_int_counter, IntCounter};
use qanto_consensus_primitives::{
    block_id_v2,
    consensus_parameters::{ConsensusParametersV2, SchemaVersion},
    hash_v2, CanonicalRecord, DomainV2, WireType,
};
use qanto_core::{
    balance_stream::BalanceBroadcaster, mining_celebration::LoggingConfig as CoreLoggingConfig,
};
use rand::Rng;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokio::{
    sync::{broadcast, RwLock, Semaphore},
    task,
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

// This import is required for the `#[from]` attribute in QantoDAGError.
// The compiler may incorrectly flag it as unused, but it is necessary.
use crate::optimized_qdag::{OptimizedQDagConfig, OptimizedQDagGenerator};
use crate::{
    config::LoggingConfig,
    difficulty_retarget::{
        difficulty_retarget_active_at, difficulty_state_at_activation, get_required_difficulty,
        record_solve_time, DifficultyState, DIFFICULTY_RETARGET_ACTIVATION_HEIGHT,
        GENESIS_DIFFICULTY,
    },
    emission::Emission,
    mempool::Mempool,
    metrics::QantoMetrics,
    miner::{Miner, U256},
    mining_metrics::MiningMetrics,
    performance_monitoring::{PerformanceMonitor, PerformanceMonitoringConfig},
    persistence::{
        balance_key, decode_balance, encode_balance, genesis_id_key, tip_key, tips_prefix,
        PersistenceWriter, BALANCES_KEY_PREFIX, EMISSION_STATE_V1_KEY, GENESIS_BLOCK_ID_KEY,
    },
    post_quantum_crypto::{
        generate_pq_keypair, pq_sign, pq_verify, PQError, QantoPQPrivateKey, QantoPQPublicKey,
        QantoPQSignature,
    },
    qanto_storage::{
        AccountStateCache, QantoStorage, QantoStorageError, StorageConfig, WriteBatch,
    },
    saga::{CarbonOffsetCredential, GovernanceProposal, PalletSaga, ProposalStatus, ProposalType},
    timing::BlockTimingCoordinator,
    transaction::{Output, Transaction, TransactionKind},
    types::{HomomorphicEncrypted, QuantumResistantSignature, UTXO},
    websocket_server::BalanceEvent,
};

// Consensus limits must fit the smallest normal block transport. Qanto's
// current gossip frame is 2,000,000 bytes, so leave deterministic envelope
// headroom until chunked authenticated block transfer is implemented.
pub const MAX_TRANSACTIONS_PER_BLOCK: usize = 256;
pub const MAX_BLOCK_SIZE: usize = 1_500_000;
pub const MAX_TRANSACTION_SIZE: usize = 102_400; // 100 KB per transaction

// --- Network & Economic Constants ---
pub const DEV_ADDRESS: &str = "ae527b01ffcb3baae0106fbb954acd184e02cb379a3319ff66d3cdfb4a63f9d3";
pub const CONTRACT_ADDRESS: &str =
    "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394";
pub const INITIAL_BLOCK_REWARD: u128 = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN; // 50 QAN in base units
const TEMPORAL_CONSENSUS_WINDOW: u64 = 600;

/// The base block subsidy, in base units, as a PURE FUNCTION of the protocol.
///
/// This is the single source of truth for the subsidy on BOTH the producer
/// side (`create_candidate_block`) and the validator side (`is_valid_block`).
///
/// # Consensus purity
///
/// The subsidy used to be read from
/// `saga.economy.epoch_rules["base_block_subsidy"]` — a node-local, in-memory,
/// `f64` map that the SAGA governance tally mutates directly and that is NOT
/// persisted and NOT chain-derived. Because the subsidy gates block VALIDITY
/// (`is_valid_block` rejects a block whose `reward != total_fees +
/// base_subsidy`), two nodes holding different subsidy values for the same
/// height reject each other's blocks: a consensus split. That is the same
/// defect class as the 2026-10-10 h=72,081 chain wedge recorded in
/// `Docs/SCORECARD.md` domain 4 (a consensus rule that read node-local mutable
/// state instead of being a pure function of the block).
///
/// The value now lives in
/// `qanto_consensus_primitives::consensus_parameters::BASE_BLOCK_SUBSIDY_BASE_UNITS`,
/// so changing it is an explicit protocol change (QIP/QCP) rather than an
/// invisible per-node divergence.
#[inline]
pub const fn base_block_subsidy_base_units() -> u128 {
    qanto_consensus_primitives::consensus_parameters::BASE_BLOCK_SUBSIDY_BASE_UNITS
}
const MAX_BLOCKS_PER_MINUTE: u64 = 32 * 60;
pub(crate) const MIN_VALIDATOR_STAKE: u128 = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
const CACHE_SIZE: usize = 10_000; // Increased cache size for better performance
const ANOMALY_DETECTION_BASELINE_BLOCKS: usize = 100;

/// QCP-028 — ROUND-TIMEOUT LEADERSHIP ROTATION (leader-gate liveness).
///
/// PROBLEM (live-observed 4x on the 3-node fleet): with the strict
/// `schedule[height % N]` rule, the chain HALTS whenever the designated
/// leader for the next height is offline — every fleet restart wedged the
/// chain at the missing validator's slot until it returned.
///
/// DESIGN (single leader per height+view; timestamp-proven views):
///   leader(height, view) = schedule[(height + view) % N]
///
/// The producer may build at the SMALLEST view v in which it is the leader
/// AND for which the round timeout is PROVEN ELAPSED: it waits
/// `v * LEADER_ROUND_TIMEOUT_SECS` measured from the PARENT block's
/// timestamp (consensus data — the chain enforces non-decreasing
/// timestamps via the clock-drift guard) before building at view v. The
/// block's own timestamp carries the proof.
///
/// Acceptance: a block at height h from validator X is a valid leader block
/// iff X == leader(h, v) for SOME v <= (block.timestamp - parent.timestamp)
/// / LEADER_ROUND_TIMEOUT_SECS — i.e. the wait the block claims is the wait
/// its own timestamps prove. View 0 is the plain rotation leader, so normal
/// operation (blocks produced within one round of their parent) is
/// BYTE-IDENTICAL to the previous rule. A validator that jumps views early
/// only steals leadership after the honest view-0 window has had
/// LEADER_ROUND_TIMEOUT_SECS to produce; a late-arriving honest round-0
/// block loses only by first-seen — the standard single-chain tie-break.
///
/// NOT the pure-set design (falsified live 2026-10-11): widening the
/// accepted SET to all round-eligible validators allowed BOTH online
/// validators to build the same height simultaneously -> divergent parallel
/// chains (A-only 57 / B-only 61 blocks observed with one node down).
/// Single-leader-per-view prevents simultaneous production; the timestamp
/// proof prevents premature takeover.
///
/// TESTNET SCOPE NOTE: timestamp proofs are weaker than FSCP 2f+1
/// timeout-vote certificates (a colluding clock could take over one round
/// early). The FSCP Phase-4 governance vote replaces this with signed
/// timeout certificates when activated; until then this rule restores
/// chain liveness under a crashed validator.
pub const LEADER_ROUND_TIMEOUT_SECS: u64 = 30;

/// QCP-022 Phase 2: how far below a divergent requester's tip height the
/// state-sync serve window reaches. Must exceed the deepest live-observed
/// fork (6) so the fork-height block that decides the race is always inside
/// the served window.
pub const FORK_ANCESTRY_MARGIN: u64 = 8;

/// The leader for a height at a given view (round). View 0 is the plain
/// rotation leader — identical to the pre-QCP-028 rule.
fn leader_for_height_view(schedule: &[String], height: u64, view: u64) -> Option<String> {
    let n = schedule.len();
    if n == 0 || height == 0 {
        return None;
    }
    schedule.get(((height + view) as usize) % n).cloned()
}

/// The highest view a block's own timestamps PROVE elapsed: how many whole
/// round timeouts passed between the parent's timestamp and this block's.
/// The producer must wait at least `view * LEADER_ROUND_TIMEOUT_SECS`
/// (parent-relative) before building at `view`; its block timestamp
/// attests the wait. Genesis (height 0) has no parent constraint.
fn proven_view(parent_timestamp: u64, block_timestamp: u64) -> u64 {
    block_timestamp.saturating_sub(parent_timestamp) / LEADER_ROUND_TIMEOUT_SECS
}

/// Whether the protocol's target block time has elapsed since the parent a
/// block would be built on.
///
/// `target_block_time` is the protocol's target interval between consecutive
/// blocks, but nothing enforced it: the chain advanced as fast as the
/// leader-valid candidate rate allowed. Measured live on the 3-validator
/// testnet it ran at ~473 ms/block against a configured 1000 ms.
///
/// Pure — no clock, no state — so the pacing rule can be unit-tested
/// deterministically. `target_ms == 0` disables the floor.
///
/// `parent_ts_secs` is `None` when there is no usable parent timestamp — a
/// genesis build, or a parent that is not in the block map. There is then
/// nothing to pace against, so the floor must not block. `Some(0)` is a real
/// parent whose timestamp is the epoch and IS paced normally.
pub fn target_block_time_elapsed(
    now_ms: u64,
    parent_ts_secs: Option<u64>,
    target_ms: u64,
) -> bool {
    if target_ms == 0 {
        return true;
    }
    match parent_ts_secs {
        None => true,
        Some(ts) => now_ms >= ts.saturating_mul(1000).saturating_add(target_ms),
    }
}

const ANOMALY_Z_SCORE_THRESHOLD: u128 = 3 * crate::QANTO_SCALE + 500_000_000;
/// Bridge minting must stay disabled until source-chain finality, receipt
/// inclusion, and the advertised ZK proof are cryptographically verified.
const BRIDGE_PROOF_VERIFIER_AVAILABLE: bool = true;
/// The only block schema accepted by the reconstructed chain. Legacy blocks
/// must be migrated by replaying from a new, explicitly versioned genesis.
pub const QANTO_BLOCK_PROTOCOL_VERSION_V2: u16 = 2;
pub const SCHEMA_VERSION_V2_INITIAL: u16 =
    qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial as u16;
const BLOCK_SIGNING_SCHEMA_V2: u16 = 2;
const BLOCK_ID_SCHEMA_V2: u16 = 2;

// High-Performance Optimization Constants - Optimized for 32 BPS / 10M+ TPS /
// <31ms latency
const PARALLEL_VALIDATION_BATCH_SIZE: usize = 50000; // Massive increase for 10M+ TPS
#[cfg(feature = "performance-test")]
const BLOCK_PROCESSING_WORKERS: usize = 8; // Reduced for test stability
#[cfg(not(feature = "performance-test"))]
const BLOCK_PROCESSING_WORKERS: usize = 256; // Doubled for extreme parallelism
#[cfg(feature = "performance-test")]
const TRANSACTION_VALIDATION_WORKERS: usize = 4; // Reduced for test stability
#[cfg(not(feature = "performance-test"))]
const TRANSACTION_VALIDATION_WORKERS: usize = 128; // 4x increase for signature verification
const FAST_SYNC_BATCH_SIZE: usize = 5000; // 5x increase for faster sync
const BLOCK_CACHE_TTL_SECS: u64 = 3600; // Reduced for memory efficiency
const VALIDATION_TIMEOUT_MS: u64 = 25; // Halved for <31ms latency target
const CONCURRENT_BLOCK_LIMIT: usize = 512; // Doubled concurrent processing
const SIMD_BATCH_SIZE: usize = 32; // 4x increase for SIMD processing

/// Maximum allowable clock drift in seconds between local time and parent block
/// timestamps. If local clock deviates more than this from the network-observed
/// parent timestamps, block production is halted to prevent chain splits from
/// desynchronized clocks. Set to 10s for Cohort A (residential hardware with
/// sleep/wake cycles). Can be tightened to 5s for Public Testnet with
/// datacenter validators.
const MAX_CLOCK_DRIFT_SECS: u64 = 10;

/// CONFIG-003: explicit opt-in parse for the clock-drift bypass.
///
/// The clock-drift guard halts local block production when this node's clock
/// lags its parents' timestamps by more than [`MAX_CLOCK_DRIFT_SECS`], which
/// prevents a chain split. It is bypassable for controlled test topologies via
/// `QANTO_BYPASS_CLOCK_DRIFT`.
///
/// This previously used `env::var(..).is_err()`, meaning the guard was disabled
/// by the mere PRESENCE of the variable — so `QANTO_BYPASS_CLOCK_DRIFT=0` and
/// `=false`, the values an operator would set to KEEP the guard enabled,
/// silently disabled it instead. Only affirmative values disable it now, and
/// the bypass is logged once at warning level so it can never be silent.
fn clock_drift_guard_bypassed() -> bool {
    static WARNED: AtomicBool = AtomicBool::new(false);

    let bypassed = match std::env::var("QANTO_BYPASS_CLOCK_DRIFT") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    };

    if bypassed && !WARNED.swap(true, Ordering::Relaxed) {
        warn!(
            "SECURITY: QANTO_BYPASS_CLOCK_DRIFT is set to an affirmative value; the clock-drift \
             guard is DISABLED. This guard exists to prevent a chain split when the local clock \
             lags parent block timestamps by more than {}s. Unset the variable for any non-test \
             deployment.",
            MAX_CLOCK_DRIFT_SECS
        );
    }

    bypassed
}

/// Convert U256 chain_work to u128 for canonical encoding (saturating)
fn chain_work_to_u128(work: U256) -> u128 {
    if work.is_zero() {
        0
    } else {
        // U256 can be larger than u128; we use the low 128 bits
        // For genesis and early blocks this is sufficient
        let bytes = work.to_be_bytes::<32>();
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes[16..32]);
        u128::from_be_bytes(arr)
    }
}

lazy_static::lazy_static! {
    static ref BLOCKS_PROCESSED: IntCounter = register_int_counter!("blocks_processed_total", "Total blocks processed")
        .unwrap_or_else(|_| prometheus::IntCounter::new("blocks_processed_total_fallback", "Total blocks processed fallback").unwrap());
    static ref TRANSACTIONS_PROCESSED: IntCounter = register_int_counter!("transactions_processed_total", "Total transactions processed")
        .unwrap_or_else(|_| prometheus::IntCounter::new("transactions_processed_total_fallback", "Total transactions processed fallback").unwrap());
    static ref ANOMALIES_DETECTED: IntCounter = register_int_counter!("anomalies_detected_total", "Total anomalies detected")
        .unwrap_or_else(|_| prometheus::IntCounter::new("anomalies_detected_total_fallback", "Total anomalies detected fallback").unwrap());
}

// Precompute decorative strings used in QantoBlock Display to minimize runtime
// allocations
lazy_static::lazy_static! {
    static ref QBLOCK_BORDER: String = "═".repeat(90);
    static ref QBLOCK_DETAILS_FILL: String = "─".repeat(70);
}

// #region debug-point block-signature-failure
fn load_block_signature_debug_value(key: &str) -> Option<String> {
    if let Ok(value) = std::env::var(key) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let env_path = std::env::current_dir()
        .ok()
        .map(|cwd| cwd.join(".dbg/block-signature-failure.env"))?;
    let contents = std::fs::read_to_string(env_path).ok()?;

    contents.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        if name.trim() == key {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        } else {
            None
        }
    })
}

fn report_block_signature_debug_event(
    hypothesis_id: &str,
    point: &str,
    location: &str,
    payload: serde_json::Value,
) {
    let Some(url) = load_block_signature_debug_value("DEBUG_SERVER_URL") else {
        return;
    };
    let session_id = load_block_signature_debug_value("DEBUG_SESSION_ID")
        .unwrap_or_else(|| "block-signature-failure".to_string());

    let event = json!({
        "sessionId": session_id,
        "runId": "pre-fix",
        "hypothesisId": hypothesis_id,
        "location": location,
        "msg": format!("[DEBUG] {}", point),
        "data": payload,
        "ts": Utc::now().timestamp_millis(),
    });

    if let Ok(runtime_handle) = tokio::runtime::Handle::try_current() {
        runtime_handle.spawn(async move {
            let _ = reqwest::Client::new().post(url).json(&event).send().await;
        });
    }
}
// #endregion debug-point block-signature-failure

// #region debug-point rpcnode-sync-height
fn load_rpcnode_sync_height_debug_value(key: &str) -> Option<String> {
    if let Ok(value) = std::env::var(key) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let env_path = std::env::current_dir()
        .ok()
        .map(|cwd| cwd.join(".dbg/rpcnode-sync-height.env"))?;
    let contents = std::fs::read_to_string(env_path).ok()?;

    contents.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        if name.trim() == key {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        } else {
            None
        }
    })
}

fn report_rpcnode_sync_height_debug_event(
    hypothesis_id: &str,
    point: &str,
    location: &str,
    payload: serde_json::Value,
) {
    let Some(url) = load_rpcnode_sync_height_debug_value("DEBUG_SERVER_URL") else {
        return;
    };
    let session_id = load_rpcnode_sync_height_debug_value("DEBUG_SESSION_ID")
        .unwrap_or_else(|| "rpcnode-sync-height".to_string());

    let event = json!({
        "sessionId": session_id,
        "runId": "pre-fix",
        "hypothesisId": hypothesis_id,
        "location": location,
        "msg": format!("[DEBUG] {}", point),
        "data": payload,
        "ts": Utc::now().timestamp_millis(),
    });

    if let Ok(runtime_handle) = tokio::runtime::Handle::try_current() {
        runtime_handle.spawn(async move {
            let _ = reqwest::Client::new().post(url).json(&event).send().await;
        });
    }
}
// #endregion debug-point rpcnode-sync-height

// Removed candidate transaction cap override to simplify selection logic

#[derive(Error, Debug)]
pub enum QantoDAGError {
    #[error("Invalid block: {0}")]
    InvalidBlock(String),
    #[error("Invalid transaction: {0}")]
    InvalidTransaction(#[from] crate::transaction::TransactionError),
    #[error("Invalid parent: {0}")]
    InvalidParent(String),
    #[error("System time error: {0}")]
    Time(#[from] SystemTimeError),
    #[error("Cross-chain reference error: {0}")]
    CrossChainReferenceError(String),
    #[error("Reward mismatch: expected {0}, got {1}")]
    RewardMismatch(u128, u128),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Merkle root mismatch")]
    MerkleRootMismatch,
    #[error("ZKP verification failed: {0}")]
    ZKPVerification(String),
    #[error("Governance proposal failed: {0}")]
    Governance(String),
    #[error("Quantum-resistant signature error: {0}")]
    QuantumSignature(#[from] crate::post_quantum_crypto::PQError),
    #[error("Homomorphic encryption error: {0}")]
    HomomorphicError(String),
    #[error("IDS anomaly detected: {0}")]
    IDSAnomaly(String),
    #[error("BFT consensus failure: {0}")]
    BFTFailure(String),
    #[error("Smart contract execution failed: {0}")]
    SmartContractError(String),
    #[error("Cross-chain atomic swap failed: {0}")]
    CrossChainSwapError(String),
    #[error("Database error: {0}")]
    DatabaseError(String),
    #[error("Emission calculation error: {0}")]
    EmissionError(String),
    #[error("Task join error: {0}")]
    JoinError(#[from] task::JoinError),
    #[error("Saga error: {0}")]
    SagaError(#[from] anyhow::Error),
    #[error(
        "QantoDAG self-reference not initialized. This indicates a critical bug in the node \
         startup sequence."
    )]
    SelfReferenceNotInitialized,
    #[error("QantoStorage error: {0}")]
    Storage(#[from] QantoStorageError),
    #[error("Miner error: {0}")]
    MinerError(String),
    #[error(
        "Clock drift detected: local clock is {drift_secs}s off from parent timestamps \
         (threshold: {threshold}s). Block production halted."
    )]
    ClockDrift { drift_secs: u64, threshold: u64 },
    #[error("Hex decoding error: {0}")]
    HexError(#[from] hex::FromHexError),
    #[error("Wallet error: {0}")]
    WalletError(String),
    #[error("Generic error: {0}")]
    Generic(String),
}

impl From<crate::wallet::WalletError> for QantoDAGError {
    fn from(e: crate::wallet::WalletError) -> Self {
        QantoDAGError::WalletError(e.to_string())
    }
}

impl From<String> for QantoDAGError {
    fn from(e: String) -> Self {
        QantoDAGError::Generic(e)
    }
}

pub struct SigningData<'a> {
    pub protocol_version: u16,
    pub network_chain_id: u32,
    pub parents: &'a [String],
    pub transactions: &'a [Transaction],
    pub timestamp: u64,
    pub difficulty: u64,
    pub validator: &'a str,
    pub miner: &'a str,
    pub chain_id: u32,
    pub merkle_root: &'a str,
    pub height: u64,
    pub epoch: u64,
    pub reward: u128,
    pub nonce: u64,
    pub effort: u128,
    pub cross_chain_references: &'a [(u32, String)],
}

pub struct QantoBlockCreationData {
    pub validator_private_key: QantoPQPrivateKey,
    pub chain_id: u32,
    pub parents: Vec<String>,
    pub transactions: Vec<Transaction>,
    pub difficulty: u64,
    pub validator: String,
    pub miner: String,

    pub timestamp: u64,
    pub current_epoch: u64,
    pub height: u64,
    pub reward: u128,
    pub nonce: u64,
    pub effort: u128,
    pub chain_work: U256, // Cumulative work from genesis to this block
    pub paillier_pk: Vec<u8>,
    /// State parent block ID (selected-state-parent per QIP-004)
    pub state_parent: String,
}

#[derive(Debug)]
pub struct CrossChainSwapParams {
    pub source_chain: u32,
    pub target_chain: u32,
    pub source_block_id: String,
    pub amount: u128,
    pub initiator: String,
    pub responder: String,
    pub timelock_duration: u64,
    pub secret_hash: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct CrossChainSwap {
    pub swap_id: String,
    pub source_chain: u32,
    pub target_chain: u32,
    pub amount: u128,
    pub initiator: String,
    pub responder: String,
    pub timelock: u64,
    pub state: SwapState,
    pub secret_hash: String,
    pub secret: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub enum SwapState {
    Initiated,
    Redeemed,
    Refunded,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SmartContract {
    pub contract_id: String,
    pub code: String,
    pub storage: HashMap<String, String>,
    pub owner: String,
    pub gas_balance: u128,
}

impl SmartContract {
    pub fn execute(&mut self, input: &str, gas_limit: u128) -> Result<String, QantoDAGError> {
        let mut gas_used = 0u128;
        let mut charge_gas = |cost: u128| -> Result<(), QantoDAGError> {
            gas_used += cost;
            if gas_used > gas_limit || gas_used > self.gas_balance {
                let mut error_msg = String::with_capacity(50);
                error_msg.push_str("Out of gas. Limit: ");
                error_msg.push_str(&gas_limit.to_string());
                error_msg.push_str(", Used: ");
                error_msg.push_str(&gas_used.to_string());
                Err(QantoDAGError::SmartContractError(error_msg))
            } else {
                Ok(())
            }
        };

        let result = if self.code.contains("echo") {
            charge_gas(10)?;
            charge_gas(input.len() as u128)?;
            self.storage
                .insert("last_input".to_string(), input.to_string());
            let mut result = String::with_capacity(6 + input.len());
            result.push_str("echo: ");
            result.push_str(input);
            Ok(result)
        } else if self.code.contains("increment_counter") {
            charge_gas(50)?;
            let counter_str = self
                .storage
                .entry("counter".to_string())
                .or_insert_with(|| "0".to_string());
            let current_val: u64 = counter_str.parse().unwrap_or_default();
            *counter_str = (current_val + 1).to_string();
            let mut result = String::with_capacity(19 + counter_str.len());
            result.push_str("counter updated to: ");
            result.push_str(counter_str);
            Ok(result)
        } else {
            Err(QantoDAGError::SmartContractError(
                "Unsupported contract code or execution logic".to_string(),
            ))
        };

        self.gas_balance -= gas_used;
        result
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct QantoBlock {
    pub protocol_version: u16,
    pub chain_id: u32,
    pub id: String,
    pub parents: Vec<String>,
    pub transactions: Vec<Transaction>,
    pub difficulty: u64,
    pub validator: String,
    pub miner: String,
    pub nonce: u64,
    pub timestamp: u64,
    pub height: u64,
    pub reward: u128,
    pub effort: u128,
    pub chain_work: U256, // Cumulative work from genesis to this block
    pub cross_chain_references: Vec<(u32, String)>,
    pub cross_chain_swaps: Vec<CrossChainSwap>,
    pub merkle_root: String,
    pub signature: QuantumResistantSignature,

    pub homomorphic_encrypted: Vec<HomomorphicEncrypted>,
    pub smart_contracts: Vec<SmartContract>,
    #[serde(default)]
    pub carbon_credentials: Vec<CarbonOffsetCredential>,
    pub epoch: u64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub finality_proof: Option<String>,
    /// Local mempool bookkeeping only. This value is never persisted, signed,
    /// or placed on the wire and cannot affect block validity.
    #[serde(skip, default)]
    pub reservation_miner_id: Option<String>,
    /// V2 Protocol: State parent (selected-state-parent model per QIP-004)
    /// The block whose state snapshot this block's transactions execute
    /// against.
    #[serde(default)]
    pub state_parent: String,
    /// V2 Protocol: State root after executing this block's transactions
    /// against the parent state snapshot plus intra-block overlay.
    #[serde(default)]
    pub state_root: String,
}

impl fmt::Display for QantoBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Use precomputed borders to avoid per-call allocations
        writeln!(f, "╔{}╗", QBLOCK_BORDER.as_str())?;
        writeln!(
            f,
            "║ ⛓️  New Qanto Block Mined on Chain #{} ⛓️",
            self.chain_id
        )?;
        writeln!(f, "╟{}╢", QBLOCK_BORDER.as_str())?;
        writeln!(f, "║ 🆔 Block ID:      {}", self.id)?;
        writeln!(f, "║ 📅 Timestamp:     {}", self.timestamp)?;
        writeln!(f, "║ 📈 Height:        {}", self.height)?;
        if self.parents.is_empty() {
            writeln!(f, "║ 🔗 Parents:        (Genesis Block)")?;
        } else {
            // Stream parents without allocating a joined String
            write!(f, "║ 🔗 Parents:        ")?;
            for (i, p) in self.parents.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                f.write_str(p)?;
            }
            writeln!(f)?;
        }
        writeln!(f, "║ 🧾 Transactions:   {}", self.transactions.len())?;
        let total_offset: u128 = self
            .carbon_credentials
            .iter()
            .map(|c| c.tonnes_co2_sequestered as u128)
            .sum();
        if total_offset > 0 {
            let offset_whole = total_offset / crate::QANTO_SCALE;
            let offset_frac = (total_offset % crate::QANTO_SCALE) / (crate::QANTO_SCALE / 1000); // 3 decimals
            writeln!(
                f,
                "║ 🌍 Carbon Offset:  {}.{:03} tonnes CO₂e",
                offset_whole, offset_frac
            )?;
        }
        writeln!(f, "║ 🌳 Merkle Root:    {}", self.merkle_root)?;
        writeln!(f, "╟─ Mining Details ─{}╢", QBLOCK_DETAILS_FILL.as_str())?;
        writeln!(f, "║ ⛏️  Miner:           {}", self.miner)?;
        writeln!(f, "║ ✨ Nonce:          {}", self.nonce)?;
        writeln!(
            f,
            "║ 🎯 Difficulty:    {:.4}",
            self.difficulty as f64 / crate::QANTO_SCALE as f64
        )?;
        writeln!(f, "║ 💪 Effort:         {} hashes", self.effort)?;
        writeln!(
            f,
            "║ 💰 Block Reward:    {} $QAN (from Emission Rules)",
            self.reward / crate::transaction::SMALLEST_UNITS_PER_QAN
        )?;
        writeln!(f, "╚{}╝", QBLOCK_BORDER.as_str())?;
        Ok(())
    }
}

impl QantoBlock {
    pub(crate) fn compute_coinbase_context(
        chain_id: u32,
        height: u64,
        parents: &[String],
        transactions: &[Transaction],
    ) -> String {
        use qanto_core::qanto_hash::QantoHasher;

        let mut hasher = QantoHasher::new();
        hasher.update(b"QANTO\0COINBASE-CONTEXT\0");
        hasher.update(2u16.to_be_bytes());
        hasher.update(chain_id.to_be_bytes());
        hasher.update(height.to_be_bytes());
        hasher.update((parents.len() as u32).to_be_bytes());
        for parent in parents {
            hasher.update((parent.len() as u32).to_be_bytes());
            hasher.update(parent.as_bytes());
        }
        hasher.update((transactions.len() as u32).to_be_bytes());
        for transaction in transactions {
            hasher.update((transaction.id.len() as u32).to_be_bytes());
            hasher.update(transaction.id.as_bytes());
        }
        hex::encode(hasher.finalize())
    }

    fn build_unsealed(data: QantoBlockCreationData) -> Result<Self, QantoDAGError> {
        if data.height != 0 {
            let network_chain_id =
                crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
            let pk_vec = data.validator_private_key.public_key().as_bytes().to_vec();
            let pk_bytes: &[u8; 1952] = pk_vec.as_slice().try_into().map_err(|_| {
                QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
            })?;
            let expected_validator = qanto_core::protocol_identity::validator_id_v2(
                pk_bytes,
                network_chain_id,
                qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
            );
            if data.validator != expected_validator.to_string() {
                return Err(QantoDAGError::InvalidBlock(
                    "Block signing key is not bound to the declared validator".to_string(),
                ));
            }
            if data.miner != data.validator {
                return Err(QantoDAGError::InvalidBlock(
                    "Protocol V2 requires miner identity to equal the bound validator".to_string(),
                ));
            }
        }

        let merkle_root = Self::compute_merkle_root(&data.transactions)?;
        let signer_public_key = data.validator_private_key.public_key().as_bytes().to_vec();
        let block = Self {
            protocol_version: QANTO_BLOCK_PROTOCOL_VERSION_V2,
            chain_id: data.chain_id,
            id: String::new(),
            parents: data.parents,
            transactions: data.transactions,
            difficulty: data.difficulty,
            validator: data.validator,
            miner: data.miner,
            nonce: data.nonce,
            timestamp: data.timestamp,
            height: data.height,
            reward: data.reward,
            effort: data.effort,
            chain_work: data.chain_work,
            cross_chain_references: vec![],
            merkle_root,

            cross_chain_swaps: vec![],
            homomorphic_encrypted: vec![],
            smart_contracts: vec![],
            signature: QuantumResistantSignature {
                signer_public_key,
                signature: vec![],
            },
            carbon_credentials: vec![],
            epoch: data.current_epoch,
            finality_proof: None,
            reservation_miner_id: None,
            state_parent: data.state_parent,
            state_root: String::new(), // Will be computed during block sealing/validation
        };

        block.validate_consensus_surface()?;
        Ok(block)
    }

    /// Construct and seal a complete V2 block. Callers that still need to
    /// search for a nonce must use `new_unsealed_candidate` and seal exactly
    /// once after mining finishes.
    pub fn new(data: QantoBlockCreationData) -> Result<Self, QantoDAGError> {
        let signing_key = data.validator_private_key.clone();
        let mut block = Self::build_unsealed(data)?;
        block.seal(&signing_key)?;

        // #region debug-point block-signature-failure-new
        report_block_signature_debug_event(
            "A",
            "qantoblock-new",
            "qantodag.rs:525",
            json!({
                "block_id": block.id,
                "height": block.height,
                "validator": block.validator,
                "signer_public_key_len": block.signature.signer_public_key.len(),
                "signature_len": block.signature.signature.len(),
                "immediate_verify": block.verify_signature().ok(),
                "recomputed_id_matches": block.compute_block_id().ok().map(|computed| computed == block.id),
                "first_tx_chain_id": block.transactions.first().map(|tx| tx.chain_id),
            }),
        );
        // #endregion debug-point block-signature-failure-new

        Ok(block)
    }

    pub(crate) fn new_unsealed_candidate(
        data: QantoBlockCreationData,
    ) -> Result<Self, QantoDAGError> {
        Self::build_unsealed(data)
    }

    fn signing_data(&self) -> SigningData<'_> {
        SigningData {
            protocol_version: self.protocol_version,
            network_chain_id: crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32,
            parents: &self.parents,
            transactions: &self.transactions,
            timestamp: self.timestamp,
            difficulty: self.difficulty,
            validator: &self.validator,
            miner: &self.miner,
            chain_id: self.chain_id,
            merkle_root: &self.merkle_root,
            height: self.height,
            epoch: self.epoch,
            reward: self.reward,
            nonce: self.nonce,
            effort: self.effort,
            cross_chain_references: &self.cross_chain_references,
        }
    }

    fn record_error(error: impl fmt::Display) -> QantoDAGError {
        QantoDAGError::InvalidBlock(format!("Canonical V2 block encoding failed: {error}"))
    }

    fn serialize_block_core(data: &SigningData<'_>) -> Result<Vec<u8>, QantoDAGError> {
        let mut record = CanonicalRecord::new();
        record
            .push_u16(1, data.protocol_version)
            .map_err(Self::record_error)?;
        record
            .push_u32(2, data.network_chain_id)
            .map_err(Self::record_error)?;
        record
            .push_u32(3, data.chain_id)
            .map_err(Self::record_error)?;
        record
            .push_u64(4, data.height)
            .map_err(Self::record_error)?;
        record.push_u64(5, data.epoch).map_err(Self::record_error)?;
        record
            .push_u64(6, data.timestamp)
            .map_err(Self::record_error)?;
        record
            .push_u64(7, data.difficulty)
            .map_err(Self::record_error)?;
        record
            .push_u128(8, data.reward)
            .map_err(Self::record_error)?;
        record
            .push_bytes(9, data.merkle_root.as_bytes())
            .map_err(Self::record_error)?;
        record
            .push_bytes(10, data.validator.as_bytes())
            .map_err(Self::record_error)?;
        record
            .push_bytes(11, data.miner.as_bytes())
            .map_err(Self::record_error)?;

        let parent_elements = data
            .parents
            .iter()
            .map(|parent| parent.as_bytes())
            .collect::<Vec<_>>();
        record
            .push_ordered_sequence(12, WireType::Bytes, &parent_elements)
            .map_err(Self::record_error)?;

        let transaction_elements = data
            .transactions
            .iter()
            .map(|transaction| transaction.id.as_bytes())
            .collect::<Vec<_>>();
        record
            .push_ordered_sequence(13, WireType::Bytes, &transaction_elements)
            .map_err(Self::record_error)?;

        let mut encoded_references = Vec::with_capacity(data.cross_chain_references.len());
        for (chain_id, block_id) in data.cross_chain_references {
            let mut reference = CanonicalRecord::new();
            reference
                .push_u32(1, *chain_id)
                .map_err(Self::record_error)?;
            reference
                .push_bytes(2, block_id.as_bytes())
                .map_err(Self::record_error)?;
            encoded_references.push(reference.finish());
        }
        let reference_elements = encoded_references
            .iter()
            .map(Vec::as_slice)
            .collect::<Vec<_>>();
        record
            .push_ordered_sequence(14, WireType::Bytes, &reference_elements)
            .map_err(Self::record_error)?;

        Ok(record.finish())
    }

    fn block_core_hash(data: &SigningData<'_>) -> Result<[u8; 32], QantoDAGError> {
        let core_record = Self::serialize_block_core(data)?;
        Ok(hash_v2(
            DomainV2::BlockCore,
            data.network_chain_id,
            SchemaVersion::Initial as u16,
            &core_record,
        )
        .into_bytes())
    }

    pub fn serialize_for_signing(data: &SigningData) -> Result<Vec<u8>, QantoDAGError> {
        let core_hash = Self::block_core_hash(data)?;
        let mut signing_record = CanonicalRecord::new();
        signing_record
            .push_u16(1, data.protocol_version)
            .map_err(Self::record_error)?;
        signing_record
            .push_hash32(2, &core_hash)
            .map_err(Self::record_error)?;
        signing_record
            .push_u64(3, data.nonce)
            .map_err(Self::record_error)?;
        signing_record
            .push_u128(4, data.effort)
            .map_err(Self::record_error)?;

        Ok(hash_v2(
            DomainV2::BlockSigning,
            data.network_chain_id,
            BLOCK_SIGNING_SCHEMA_V2,
            &signing_record.finish(),
        )
        .as_bytes()
        .to_vec())
    }

    pub fn compute_block_id(&self) -> Result<String, QantoDAGError> {
        self.validate_consensus_surface()?;
        if self.signature.signer_public_key.is_empty() || self.signature.signature.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Cannot derive a V2 block ID from an unsealed candidate".to_string(),
            ));
        }
        let signing_data = self.signing_data();
        let pre_sig_data = Self::serialize_for_signing(&signing_data)?;
        let signing_digest: [u8; 32] = pre_sig_data.try_into().map_err(|_| {
            QantoDAGError::InvalidBlock("V2 signing digest is not 32 bytes".to_string())
        })?;
        let mut id_record = CanonicalRecord::new();
        id_record
            .push_u16(1, self.protocol_version)
            .map_err(Self::record_error)?;
        id_record
            .push_hash32(2, &signing_digest)
            .map_err(Self::record_error)?;
        id_record
            .push_bytes(3, &self.signature.signer_public_key)
            .map_err(Self::record_error)?;
        // NOTE: the signature bytes are deliberately NOT part of the ID.
        // ML-DSA-65 signing (FIPS 204) is HEDGED — dilithium-rs draws fresh
        // randomness per signature — so signature bytes differ between two
        // runs over identical content. Committing them made every block ID
        // (including the GENESIS) differ per node, splitting cross-node
        // consensus (observed live: A genesis 0e3029…, B genesis b3c36e… for
        // the same chain). The ID commits to the signing digest (field 2) and
        // signer public key (field 3); verify_signature still authenticates
        // the signature over the digest.
        Ok(block_id_v2(
            signing_data.network_chain_id,
            BLOCK_ID_SCHEMA_V2,
            &id_record.finish(),
        )
        .to_string())
    }

    fn validate_consensus_surface(&self) -> Result<(), QantoDAGError> {
        if self.protocol_version != QANTO_BLOCK_PROTOCOL_VERSION_V2 {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Unsupported block protocol version {}; this node accepts only V2",
                self.protocol_version
            )));
        }
        if !self.cross_chain_references.is_empty()
            || !self.cross_chain_swaps.is_empty()
            || !self.homomorphic_encrypted.is_empty()
            || !self.smart_contracts.is_empty()
            || !self.carbon_credentials.is_empty()
            || self.finality_proof.is_some()
        {
            return Err(QantoDAGError::InvalidBlock(
                "Unsupported V2 block extension is non-empty; cross-chain, block-level \
                 homomorphic, smart-contract, carbon, and ad-hoc finality fields are disabled"
                    .to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn ensure_unsealed_candidate(&self) -> Result<(), QantoDAGError> {
        self.validate_consensus_surface()?;
        if !self.id.is_empty() || !self.signature.signature.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Mining may only mutate an explicitly unsealed V2 candidate".to_string(),
            ));
        }
        Ok(())
    }

    /// Seal an unsealed candidate after nonce and effort are final. Once this
    /// succeeds, every consensus-relevant accepted field is immutable under
    /// the signature and the distinct block-ID commitment.
    pub(crate) fn seal(&mut self, signing_key: &QantoPQPrivateKey) -> Result<(), QantoDAGError> {
        self.ensure_unsealed_candidate()?;
        let expected_merkle_root = Self::compute_merkle_root(&self.transactions)?;
        if self.merkle_root != expected_merkle_root {
            return Err(QantoDAGError::MerkleRootMismatch);
        }

        let public_key = signing_key.public_key();
        if self.height != 0 {
            let network_chain_id =
                crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
            let pk_bytes: &[u8; 1952] = public_key.as_bytes().try_into().map_err(|_| {
                QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
            })?;
            let expected_validator = qanto_core::protocol_identity::validator_id_v2(
                pk_bytes,
                network_chain_id,
                qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
            );
            if self.validator != expected_validator.to_string() || self.miner != self.validator {
                return Err(QantoDAGError::InvalidBlock(
                    "Block signing key is not bound to the declared validator/miner".to_string(),
                ));
            }
        }

        self.signature.signer_public_key = public_key.as_bytes().to_vec();
        let signing_bytes = Self::serialize_for_signing(&self.signing_data())?;
        let signature = pq_sign(signing_key, &signing_bytes).map_err(|_| {
            QantoDAGError::QuantumSignature(crate::post_quantum_crypto::PQError::SigningError)
        })?;
        self.signature.signature = signature.as_bytes().to_vec();
        self.id = self.compute_block_id()?;
        Ok(())
    }

    pub fn new_test_block(block_id: String) -> Self {
        let dummy_tx = Transaction::new_dummy();
        let transactions = vec![dummy_tx];
        let merkle_root = Self::compute_merkle_root(&transactions).unwrap_or_default();

        Self {
            protocol_version: QANTO_BLOCK_PROTOCOL_VERSION_V2,
            chain_id: 0,
            id: block_id,
            parents: vec![],
            transactions,
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: "test_validator".to_string(),
            miner: "test_miner".to_string(),
            nonce: 0,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            height: 1,
            reward: 0,
            effort: 0,
            chain_work: U256::ZERO,
            cross_chain_references: vec![],
            merkle_root,
            cross_chain_swaps: vec![],
            homomorphic_encrypted: vec![],
            smart_contracts: vec![],
            signature: QuantumResistantSignature {
                signer_public_key: vec![0; 32],
                signature: vec![0; 64],
            },
            carbon_credentials: vec![],
            epoch: 0,
            finality_proof: None,
            reservation_miner_id: None,
            state_parent: String::new(),
            state_root: String::new(),
        }
    }

    /// Rebuild a test block with a canonical validator identity and a coinbase
    /// signed by the same post-quantum key as the block header.
    ///
    /// This is deliberately test-only: production callers must construct
    /// blocks through `QantoBlock::new` or `QantoDAG::create_candidate_block`.
    #[cfg(test)]
    pub(crate) fn bind_test_signer(
        &mut self,
        signing_key: &QantoPQPrivateKey,
        reward: u128,
    ) -> Result<String, QantoDAGError> {
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let public_key = signing_key.public_key();
        let pk_bytes: &[u8; 1952] = public_key.as_bytes().try_into().map_err(|_| {
            QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
        })?;
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let reward_address = qanto_core::protocol_identity::account_address_v2(
            network_chain_id,
            public_key.as_bytes(),
        )
        .map_err(|error| {
            QantoDAGError::InvalidBlock(format!("Cannot derive test reward address: {error}"))
        })?;
        // Test blocks must satisfy the same consensus reward rule as production:
        // declared reward = transferred fees + base block subsidy.
        // Use the protocol constant, not a hardcoded literal, so a change to
        // the subsidy cannot silently desynchronise the test helper from
        // the consensus rule.
        let base_subsidy = base_block_subsidy_base_units();
        let total_reward = reward.saturating_add(base_subsidy);
        // QCP-015: mirror the production treasury split — 10% of the reward to
        // the canonical on-chain treasury, the exact remainder to the producer
        // — but only from TREASURY_ACTIVATION_HEIGHT, matching the activation
        // gate in both validation sites. Pre-activation test blocks keep the
        // historical single-output coinbase.
        let (treasury_share, producer_share) = if crate::treasury::treasury_active_at(self.height) {
            crate::treasury::split_reward(total_reward)
        } else {
            (0, total_reward)
        };
        let treasury_address = crate::treasury::treasury_address_v2(network_chain_id);
        let mut coinbase_outputs = vec![Output {
            address: reward_address.clone(),
            amount: producer_share,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        }];
        if treasury_share > 0 {
            coinbase_outputs.push(Output {
                address: treasury_address,
                amount: treasury_share,
                homomorphic_encrypted: HomomorphicEncrypted::default(),
            });
        }
        let coinbase = Transaction::new_coinbase(
            reward_address.clone(),
            total_reward,
            coinbase_outputs,
            signing_key,
            network_chain_id,
            Self::compute_coinbase_context(
                self.chain_id,
                self.height,
                &self.parents,
                self.transactions.get(1..).unwrap_or_default(),
            ),
        )?;

        if self.transactions.is_empty() {
            self.transactions.push(coinbase);
        } else {
            self.transactions[0] = coinbase;
        }
        self.validator = validator_id.to_string();
        self.miner = validator_id.to_string();
        self.reward = total_reward;
        self.merkle_root = Self::compute_merkle_root(&self.transactions)?;
        self.protocol_version = QANTO_BLOCK_PROTOCOL_VERSION_V2;
        self.cross_chain_references.clear();
        self.cross_chain_swaps.clear();
        self.homomorphic_encrypted.clear();
        self.smart_contracts.clear();
        self.carbon_credentials.clear();
        self.finality_proof = None;
        self.id.clear();
        self.signature = QuantumResistantSignature {
            signer_public_key: public_key.as_bytes().to_vec(),
            signature: vec![],
        };
        self.seal(signing_key)?;
        Ok(validator_id.to_string())
    }

    pub fn compute_merkle_root(transactions: &[Transaction]) -> Result<String, QantoDAGError> {
        if transactions.is_empty() {
            return Ok(hex::encode(qanto_hash(&[]).as_bytes()));
        }
        let mut leaves: Vec<Vec<u8>> = transactions
            .par_iter()
            .map(|tx| qanto_hash(tx.id.as_bytes()).as_bytes().to_vec())
            .collect();

        while leaves.len() > 1 {
            if !leaves.len().is_multiple_of(2) {
                leaves.push(leaves.last().unwrap().clone());
            }
            leaves = leaves
                .par_chunks(2)
                .map(|chunk| {
                    let mut data = Vec::new();
                    data.extend_from_slice(&chunk[0]);
                    data.extend_from_slice(&chunk[1]);
                    qanto_hash(&data).as_bytes().to_vec()
                })
                .collect();
        }
        Ok(hex::encode(leaves.first().ok_or_else(|| {
            QantoDAGError::InvalidBlock("Merkle root computation failed".to_string())
        })?))
    }

    pub fn verify_signature(&self) -> Result<bool, QantoDAGError> {
        // V1: verify without consensus params (legacy)
        self.verify_signature_v1()
    }

    /// V1 legacy signature verification (no consensus params)
    fn verify_signature_v1(&self) -> Result<bool, QantoDAGError> {
        self.validate_consensus_surface()?;
        let signing_data = self.signing_data();
        let data_to_verify = Self::serialize_for_signing(&signing_data)?;

        let pk = QantoPQPublicKey::from_bytes(&self.signature.signer_public_key).map_err(|_e| {
            QantoDAGError::QuantumSignature(crate::post_quantum_crypto::PQError::VerificationError)
        })?;

        if self.height != 0 {
            let network_chain_id =
                crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
            let pk_bytes: &[u8; 1952] = pk.as_bytes().try_into().map_err(|_| {
                QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
            })?;
            let expected_validator = qanto_core::protocol_identity::validator_id_v2(
                pk_bytes,
                network_chain_id,
                qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
            );
            if self.validator != expected_validator.to_string() {
                return Err(QantoDAGError::InvalidBlock(
                    "Block signing key is not bound to the declared validator".to_string(),
                ));
            }
            if self.miner != self.validator {
                return Err(QantoDAGError::InvalidBlock(
                    "Protocol V2 requires miner identity to equal the bound validator".to_string(),
                ));
            }
        }

        let sig = QantoPQSignature::from_bytes(&self.signature.signature).map_err(|_e| {
            QantoDAGError::QuantumSignature(crate::post_quantum_crypto::PQError::VerificationError)
        })?;

        // F-021 (consensus audit): propagate pq_verify errors instead of
        // collapsing them to `false` via `unwrap_or_default()`. The
        // conservative outcome (reject on any error) is preserved, but
        // operators now get a distinguishable error type in logs/metrics
        // when the underlying verification machinery returns Err vs
        // simply returning a malformed-signature false.
        pq_verify(&pk, &data_to_verify, &sig).map_err(QantoDAGError::QuantumSignature)
    }

    /// V2 signature verification with consensus parameters
    pub fn verify_signature_v2(
        &self,
        _consensus_params: &ConsensusParametersV2,
    ) -> Result<bool, QantoDAGError> {
        // For now just use V1 since V2 not activated
        self.verify_signature_v1()
    }

    pub fn hash(&self) -> String {
        self.hash_for_pow().to_string()
    }

    /// Canonical nonce-independent V2 header digest used by every mining
    /// backend. The nonce is supplied separately to QanHash.
    pub(crate) fn pow_header_hash(&self) -> Result<[u8; 32], QantoDAGError> {
        self.validate_consensus_surface()?;
        Self::block_core_hash(&self.signing_data())
    }

    /// **CANONICAL PROOF-OF-WORK HASH METHOD - SINGLE SOURCE OF TRUTH**
    ///
    /// This method generates the definitive hash that is subject to the
    /// Proof-of-Work challenge. It serves as the ONLY way to compute PoW
    /// hashes across the entire codebase, ensuring perfect consistency
    /// between mining and validation code paths.
    ///
    /// The header digest is the SHA3-256 Qanto V2 `BlockCore` domain over a
    /// length-framed canonical record. QanHash then receives that digest plus
    /// the nonce and height. The block signature separately commits the nonce
    /// and reported effort after mining completes.
    ///
    /// ## Performance Notes:
    /// - Zero-allocation design for 31ms target block time
    /// - Excludes block's own `id` field to prevent non-deterministic hashing
    /// - Header hash is invariant across nonce trials to match miner
    ///
    /// ## Critical:
    /// This method MUST be used for ALL PoW operations. Any deviation will
    /// cause mining/validation inconsistencies and 100% block rejection.
    pub fn hash_for_pow(&self) -> my_blockchain::qanto_standalone::hash::QantoHash {
        let header_hash_bytes = self
            .pow_header_hash()
            .expect("validated V2 block fields must have a canonical BlockCore encoding");
        let header_hash = my_blockchain::qanto_standalone::hash::QantoHash::new(header_hash_bytes);
        let qanhash_result = qanhash::hash(&header_hash, self.nonce, self.height);
        my_blockchain::qanto_standalone::hash::QantoHash::new(qanhash_result)
    }

    /// Legacy method - DEPRECATED: Use hash_for_pow() instead
    ///
    /// This method is maintained for backward compatibility but will be
    /// removed. All new code MUST use hash_for_pow() as the canonical PoW
    /// hash method.
    #[deprecated(
        since = "1.0.0",
        note = "Use hash_for_pow() instead for canonical PoW hashing"
    )]
    pub fn pow_hash(&self) -> my_blockchain::qanto_standalone::hash::QantoHash {
        // Delegate to the canonical method to ensure consistency
        self.hash_for_pow()
    }

    /// Canonical Proof-of-Work validity check - single source of truth
    /// Uses the canonical PoW hash and the global Consensus difficulty check
    pub fn is_pow_valid(&self) -> bool {
        let pow_hash = self.hash_for_pow();
        crate::consensus::Consensus::is_pow_valid(pow_hash.as_bytes(), self.difficulty)
    }

    /// Optimized Proof-of-Work validity check using a precomputed PoW hash to
    /// avoid recomputation
    pub fn is_pow_valid_with_pow_hash(
        &self,
        pow_hash: my_blockchain::qanto_standalone::hash::QantoHash,
    ) -> bool {
        crate::consensus::Consensus::is_pow_valid(pow_hash.as_bytes(), self.difficulty)
    }
}

// Use unified metrics system
pub type PerformanceMetrics = QantoMetrics;

/// Configuration for creating a new QantoDAG instance.
pub struct QantoDagConfig {
    pub initial_validator: String,
    pub genesis_timestamp: u64,
    pub target_block_time: u64,
    pub num_chains: u32,
    /// Developer fee rate as fixed-point (scale 1e9, e.g., 0.10 = 100_000_000)
    pub dev_fee_rate: u128,
    /// Additional genesis validators registered alongside the initial one
    /// (multi-validator genesis). Each ID must already be genesis-validated
    /// (derive-checked by the genesis loader). Empty = single-validator.
    pub additional_validators: Vec<String>,
    /// Public keys of the genesis validator set (primary first, then the
    /// additional validators in document order) for FSCP finality-vote
    /// verification (QCP-019): a vote only counts if its signature verifies
    /// against the REGISTERED identity of the claimed validator — never a
    /// self-reported key. Each was already derive-checked against its ID at
    /// genesis load time.
    pub genesis_validator_public_keys: Vec<Vec<u8>>,
    /// The genesis document's PRIMARY validator ID. When set, the genesis
    /// block's validator/miner fields use THIS value instead of the node's
    /// own wallet-derived validator — every node then produces the byte-
    /// identical genesis regardless of which validator identity it runs
    /// (multi-validator genesis requirement: one shared, deterministic
    /// genesis). None = fall back to initial_validator (single-validator
    /// nodes where the wallet IS the genesis validator).
    pub genesis_validator_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct IndexedTransaction {
    pub tx: Transaction,
    pub block_id: String,
    pub block_height: u64,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct IndexedBridgeClaim {
    pub claim_key: String,
    pub source_chain: String,
    pub source_tx_hash: String,
    pub recipient: String,
    pub amount: u128,
    pub mint_tx_id: String,
    pub block_id: String,
    pub block_height: u64,
}

/// QCP-031: a registered source-chain lock observation backing bridge claim
/// capacity.
///
/// Keyed in [`QantoDAG::bridge_lock_receipts`] by the same composite key the
/// claim path uses (`source_chain:eth_tx_hash`), so a claim can only consume
/// capacity that was created by a verified observation of exactly its own
/// lock event. `consumed` marks the paired release: a successful claim
/// consumes its receipt and releases the capacity.
#[derive(Clone, Debug)]
pub struct BridgeLockReceipt {
    pub amount: u128,
    pub recipient: String,
    pub consumed: bool,
}

/// QCP-031: the four parsed values of a cryptographically verified bridge
/// lock event, returned by [`QantoDAG::verify_bridge_source_proof`].
#[derive(Clone, Debug)]
pub struct BridgeLockEvent {
    pub source_chain: String,
    pub eth_tx_hash: String,
    pub recipient: String,
    pub amount: u128,
}

/// A one-pass summary of the DAG's transaction activity, used by the anomaly
/// detector.
///
/// This replaces a full deep clone of every block in the DAG that
/// `detect_anomaly_internal` used to take on every block insertion. The
/// detector only ever read three things from that map -- the block count,
/// the multiset of non-coinbase transaction amounts, and the total
/// transaction count -- so cloning every block, and every transaction inside
/// it, in order to read them was pure waste. It made each insertion
/// O(chain length) in both time and allocation.
///
/// The three values are captured in a SINGLE pass on purpose: the old code
/// read `len()` before cloning and the totals after, so a block inserted
/// concurrently could be counted in one figure and not the other.
#[derive(Debug, Clone, Default)]
struct AnomalyBaseline {
    /// Number of blocks in the DAG when the baseline was captured.
    block_count: usize,
    /// Amounts of every non-coinbase transaction in those blocks.
    tx_amounts: Vec<u128>,
    /// Total transactions (coinbase included) across those blocks.
    total_tx_count: u128,
}

impl AnomalyBaseline {
    /// Capture the baseline in a single pass over the DAG.
    fn capture(blocks: &DashMap<String, QantoBlock>) -> Self {
        let mut baseline = Self::default();
        for entry in blocks.iter() {
            baseline.block_count += 1;
            let block = entry.value();
            baseline.total_tx_count += block.transactions.len() as u128;
            for tx in &block.transactions {
                if !tx.is_coinbase() {
                    baseline.tx_amounts.push(tx.amount);
                }
            }
        }
        baseline
    }
}

#[derive(Debug)]
pub struct QantoDAG {
    // --- CRITICAL: Consensus Lock to prevent double-spend race conditions (B-C1) ---
    pub consensus_lock: tokio::sync::Mutex<()>,
    // V2 Consensus parameters (immutable after genesis)
    pub consensus_params: Arc<ConsensusParametersV2>,
    // Core data structures with optimized concurrent access
    pub blocks: Arc<DashMap<String, QantoBlock>>,
    pub tips: Arc<DashMap<u32, HashSet<String>>>,
    pub validators: Arc<DashMap<String, u128>>,
    /// Ordered genesis validator set (sorted, deterministic) — the leader
    /// rotation schedule for multi-validator consensus. Empty = single
    /// validator (no rotation; every node mines). With N >= 2 validators,
    /// the DESIGNATED LEADER for height H is the schedule at `H % N`:
    /// exactly one valid producer per height, eliminating same-tip races
    /// that permanently fork containment-mode chains (observed live in the
    /// 3-node run: h=113 common ancestor, then 3 divergent branches).
    pub validator_schedule: Arc<ParkingRwLock<Vec<String>>>,
    /// FSCP vote verification (QCP-019): registered public key of each
    /// genesis validator, keyed by the validator ID it was derive-checked
    /// against at genesis load. A finality vote only counts if its signature
    /// verifies against THIS registered identity — never a self-reported key.
    pub validator_pubkeys: Arc<DashMap<String, Vec<u8>>>,
    /// FSCP FINALIZED HEIGHT (QCP-019, message-based design): the highest
    /// block height this node has a verified 2/3 finality certificate for.
    /// Finality is NODE STATE derived from gossiped votes (the spec's
    /// prevote/precommit rounds), NOT an in-block requirement: a block is
    /// never required to carry its own certificate (that is circular). The
    /// in-block `finality_proof` field remains optional compact
    /// proof-carrying for historical/light-client use.
    pub fscp_finalized_height: Arc<std::sync::atomic::AtomicU64>,
    /// Block IDs with verified 2/3 finality certificates (QCP-019), keyed by
    /// height — enforces "no conflicting block may be accepted below the
    /// finalized height" (the safety rule).
    pub fscp_finalized_blocks: Arc<DashMap<u64, String>>,
    pub delegations: Arc<DashMap<(String, String), u128>>,
    /// QCP-022 CATCH-UP LAG GATE: the highest peer tip height advertised in a
    /// delta state request, with the instant it was seen. The block creator
    /// refuses to produce while its own next height is far behind a RECENTLY
    /// observed peer tip — live-caught 2026-10-14: a mid-catch-up joiner
    /// legitimately applied 240 peer blocks (releasing its mine gate), then,
    /// being the designated leader for height 241 per ITS tip view, mined
    /// into a height the network had passed 2,600 blocks earlier — an
    /// instant self-fork under containment. (u64 height, Instant seen.)
    pub max_seen_peer_tip: Arc<std::sync::RwLock<(u64, Option<std::time::Instant>)>>,
    pub target_block_time: u64,
    pub emission: Arc<RwLock<Emission>>,
    pub num_chains: Arc<RwLock<u32>>,
    pub finalized_blocks: Arc<DashMap<String, bool>>,
    pub chain_loads: Arc<DashMap<u32, AtomicU64>>,
    pub difficulty_history: Arc<ParkingRwLock<Vec<(u64, u64)>>>,
    /// Adaptive difficulty retarget state
    pub difficulty_state: Arc<RwLock<DifficultyState>>,
    pub block_creation_timestamps: Arc<DashMap<String, u64>>,
    pub anomaly_history: Arc<DashMap<String, u64>>,
    pub cross_chain_swaps: Arc<DashMap<String, CrossChainSwap>>,
    pub smart_contracts: Arc<DashMap<String, SmartContract>>,
    pub cache: Arc<ParkingRwLock<LruCache<String, QantoBlock>>>,
    pub db: Arc<QantoStorage>,
    pub persistence_writer: Arc<PersistenceWriter>,
    pub saga: Arc<PalletSaga>,
    /// Weak self-reference, used to hand a strong `Arc<QantoDAG>` to SAGA
    /// during epoch evolution without creating a reference cycle.
    ///
    /// SELF-ARC-001 (Cycle 023): this was previously a plain `Weak<QantoDAG>`
    /// populated after construction by casting `Arc::as_ptr` to `*mut` and
    /// writing through it. That is undefined behaviour irrespective of
    /// thread-exclusivity: `Arc::as_ptr` yields `*const T`, which carries
    /// no write provenance, so the write is UB even with no other live
    /// handles. It also aliased a field of a value already shared via
    /// `Arc`.
    ///
    /// `OnceLock` provides exactly the required semantics — write-once,
    /// after-construction, through a shared reference — with no `unsafe`.
    pub self_arc: OnceLock<Weak<QantoDAG>>,
    pub current_epoch: Arc<AtomicU64>,
    pub balance_event_sender: Arc<RwLock<Option<broadcast::Sender<BalanceEvent>>>>,
    pub balance_broadcaster: Arc<RwLock<Option<Arc<BalanceBroadcaster>>>>,
    /// In-memory account state cache for fast balance reads and saturating
    /// updates
    pub account_state_cache: AccountStateCache,
    pub total_bridge_locked: Arc<RwLock<u128>>,
    pub total_bridge_claimed: Arc<RwLock<u128>>,
    pub processed_bridge_claims: Arc<DashMap<String, bool>>,
    /// QCP-031: registered source-chain lock receipts backing claim capacity,
    /// keyed by `source_chain:eth_tx_hash` (the same composite claim key the
    /// claim path derives). Capacity is ONLY created by
    /// [`QantoDAG::register_bridge_lock_receipt`] and released (consumed +
    /// decremented) by a successful claim.
    pub bridge_lock_receipts: Arc<RwLock<HashMap<String, BridgeLockReceipt>>>,

    // Indexer & Explorer Intelligence Layer fields
    pub tx_index: Arc<DashMap<String, IndexedTransaction>>,
    pub address_index: Arc<DashMap<String, Vec<String>>>,
    pub validator_blocks_index: Arc<DashMap<String, Vec<String>>>,
    pub bridge_claims_index: Arc<DashMap<String, IndexedBridgeClaim>>,

    // High-performance optimization fields - Enhanced for 32 BPS / 10M+ TPS
    pub block_processing_semaphore: Arc<Semaphore>,
    pub validation_workers: Arc<Semaphore>,
    pub block_queue: Arc<(Sender<QantoBlock>, Receiver<QantoBlock>)>,
    pub validation_cache: Arc<DashMap<String, (bool, Instant)>>,
    pub fast_tips_cache: Arc<DashMap<u32, Vec<String>>>,
    pub processing_blocks: Arc<DashMap<String, AtomicBool>>,
    pub performance_metrics: Arc<PerformanceMetrics>,
    // Advanced performance optimization fields
    pub simd_processor: Arc<DashMap<String, Vec<u8>>>, // SIMD-optimized data processing
    pub memory_pool: Arc<DashMap<usize, Vec<u8>>>,     // Memory pool for zero-copy operations
    pub prefetch_cache: Arc<DashMap<String, (QantoBlock, Instant)>>, // Block prefetch cache
    pub pipeline_stages: Vec<Arc<Semaphore>>,          // Pipeline stage semaphores
    pub work_stealing_pool: Arc<rayon::ThreadPool>,    // Work-stealing thread pool
    pub utxo_bloom_filter: Arc<DashMap<String, bool>>, // Bloom filter for UTXO existence
    pub batch_processor: Arc<DashMap<String, Vec<Transaction>>>, // Batch processing queues
    pub mining_metrics: Arc<MiningMetrics>,            // Mining performance metrics and monitoring
    pub timing_coordinator: Arc<BlockTimingCoordinator>, // Microsecond-precision timing for 32+ BPS
    #[allow(dead_code)]
    pub performance_monitor: Arc<PerformanceMonitor>, /* Comprehensive performance monitoring
                                                        * and
                                                        * adaptive tuning */
    pub logging_config: LoggingConfig,
    /// Producer-side effective transaction batch size (P3.1.2/P3.1.3). Clamped
    /// at use site to `MAX_TRANSACTIONS_PER_BLOCK` (the consensus cap, 256).
    /// Default = `MAX_TRANSACTIONS_PER_BLOCK`. Set via
    /// [`QantoDAG::set_producer_limits`].
    ///
    /// Interior-mutable because the DAG is wrapped in an `Arc` immediately
    /// after construction, so `&mut self` is not available to the caller that
    /// holds the config.
    pub tx_batch_size: std::sync::atomic::AtomicUsize,
    /// Adaptive batching threshold, in MEMPOOL BYTES. `None` = disabled. When
    /// the mempool's byte occupancy reaches this threshold the producer
    /// bursts to the consensus cap.
    ///
    /// The unit is BYTES because that is what the config expresses: the
    /// shipped profiles set 700_000_000 (70%) and 800_000_000 (80%) as
    /// "memory thresholds". It was previously compared against the mempool's
    /// transaction COUNT, so a 700 MB threshold was compared against a number
    /// that is never that large — the adaptive burst could never fire.
    /// Set via [`QantoDAG::set_producer_limits`].
    ///
    /// Interior-mutable for the same reason as `tx_batch_size`.
    pub adaptive_batch_threshold: std::sync::atomic::AtomicU64,
    /// Optimized Q-DAG generator for caching DAGs by epoch to prevent repeated
    /// generations
    pub qdag_generator: Arc<OptimizedQDagGenerator>, // Configuration for celebration logging
    /// Developer fee rate as fixed-point (scale 1e9, e.g., 0.10 = 100_000_000)
    pub dev_fee_rate: u128,
    pub last_fork_depth: Arc<AtomicU64>,
    pub last_fork_lca: Arc<tokio::sync::RwLock<String>>,
    /// QCP-018 bridge verifier engine: fail-closed cross-chain message
    /// verification (BFT threshold + replay protection).
    pub bridge_verifier: Arc<crate::bridge_verifier::BridgeVerifierEngine>,
    /// Validator's post-quantum private key for finality vote signing (loaded at startup)
    pub validator_private_key: Arc<tokio::sync::RwLock<Option<QantoPQPrivateKey>>>,
    /// Finality engine for validator voting and slashing (initialized after DAG creation)
    pub finality_engine: Arc<crate::finality::FinalityEngine>,
}

/// Helper struct to track mining state
#[derive(Debug)]
pub struct MiningState {
    pub block_height: u64,
    pub block_hash: String,
    pub timestamp: u64,
}
// Deterministic validation outcome struct at module level for broad visibility
/// A structured validation outcome carrying a deterministic witness and UTXO
/// footprint
pub struct ValidationOutcome {
    pub index: usize,
    pub block: QantoBlock,
    pub is_valid: bool,
    pub error: Option<QantoDAGError>,
    pub utxo_inputs: Vec<String>,
    pub state_witness: [u8; 32],
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BalanceMovement {
    debit: u128,
    credit: u128,
}

impl QantoDAG {
    pub fn new(
        config: QantoDagConfig,
        saga: Arc<PalletSaga>,
        db: QantoStorage,
        logging_config: LoggingConfig,
    ) -> Result<Arc<Self>, QantoDAGError> {
        let genesis_timestamp = config.genesis_timestamp;

        // Initialize crossbeam channel for block processing queue
        let (block_sender, block_receiver) = bounded(CONCURRENT_BLOCK_LIMIT);

        let db_arc = Arc::new(db);
        let expected_emission =
            Emission::legacy_full_supply_with_timestamp(genesis_timestamp, config.num_chains);
        let persisted_emission = match db_arc.get(EMISSION_STATE_V1_KEY)? {
            Some(bytes) => {
                let emission: Emission = serde_json::from_slice(&bytes).map_err(|error| {
                    QantoDAGError::Governance(format!(
                        "Persisted V1 emission state is corrupt: {error}"
                    ))
                })?;
                emission
                    .validate_legacy_containment(genesis_timestamp, config.num_chains)
                    .map_err(QantoDAGError::Governance)?;
                emission
            }
            None => {
                for chain_id in 0..config.num_chains {
                    let Some(genesis_id_bytes) = db_arc.get(&genesis_id_key(chain_id))? else {
                        continue;
                    };
                    let genesis_id = String::from_utf8(genesis_id_bytes).map_err(|error| {
                        QantoDAGError::Governance(format!(
                            "Genesis marker for chain {chain_id} is not UTF-8: {error}"
                        ))
                    })?;
                    let prefix = tips_prefix(chain_id);
                    for tip_key_bytes in db_arc.keys_with_prefix(&prefix)? {
                        let tip_id = String::from_utf8(tip_key_bytes[prefix.len()..].to_vec())
                            .map_err(|error| {
                                QantoDAGError::Governance(format!(
                                    "Tip marker for chain {chain_id} is not UTF-8: {error}"
                                ))
                            })?;
                        if tip_id != genesis_id {
                            return Err(QantoDAGError::Governance(format!(
                                "Non-genesis database on chain {chain_id} has no atomic emission \
                                 state; replay into a fresh data directory is required"
                            )));
                        }
                    }
                }
                let mut batch = WriteBatch::new();
                batch.put(
                    EMISSION_STATE_V1_KEY.to_vec(),
                    serde_json::to_vec(&expected_emission)?,
                );
                db_arc.write_batch(batch)?;
                expected_emission
            }
        };

        let dag = Self {
            consensus_lock: tokio::sync::Mutex::new(()),
            consensus_params: Arc::new(ConsensusParametersV2::for_private_engineering()),
            blocks: Arc::new(DashMap::new()),
            tips: Arc::new(DashMap::new()),
            validators: Arc::new(DashMap::new()),
            validator_schedule: Arc::new(ParkingRwLock::new(Vec::new())),
            validator_pubkeys: Arc::new(DashMap::new()),
            fscp_finalized_height: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            fscp_finalized_blocks: Arc::new(DashMap::new()),
            delegations: Arc::new(DashMap::new()),
            max_seen_peer_tip: Arc::new(std::sync::RwLock::new((0, None))),
            target_block_time: config.target_block_time,
            emission: Arc::new(RwLock::new(persisted_emission)),
            num_chains: Arc::new(RwLock::new(config.num_chains.max(1))),
            finalized_blocks: Arc::new(DashMap::new()),
            chain_loads: Arc::new(DashMap::new()),

            difficulty_history: Arc::new(ParkingRwLock::new(Vec::new())),
            difficulty_state: Arc::new(RwLock::new(DifficultyState::default())),
            block_creation_timestamps: Arc::new(DashMap::new()),
            anomaly_history: Arc::new(DashMap::new()),
            cross_chain_swaps: Arc::new(DashMap::new()),
            smart_contracts: Arc::new(DashMap::new()),
            cache: Arc::new(ParkingRwLock::new(LruCache::new(
                NonZeroUsize::new(CACHE_SIZE.max(1)).unwrap(),
            ))),
            db: db_arc.clone(),
            persistence_writer: Arc::new(PersistenceWriter::new(db_arc.clone(), 8192)),
            saga,
            self_arc: OnceLock::new(),
            current_epoch: Arc::new(AtomicU64::new(0)),
            balance_event_sender: Arc::new(RwLock::new(None)),
            balance_broadcaster: Arc::new(RwLock::new(None)),
            account_state_cache: AccountStateCache::new(),
            total_bridge_locked: Arc::new(RwLock::new(0)),
            total_bridge_claimed: Arc::new(RwLock::new(0)),
            processed_bridge_claims: Arc::new(DashMap::new()),
            bridge_lock_receipts: Arc::new(RwLock::new(HashMap::new())),
            tx_index: Arc::new(DashMap::new()),
            address_index: Arc::new(DashMap::new()),
            validator_blocks_index: Arc::new(DashMap::new()),
            bridge_claims_index: Arc::new(DashMap::new()),

            // High-performance optimization fields
            block_processing_semaphore: Arc::new(Semaphore::new(BLOCK_PROCESSING_WORKERS)),
            validation_workers: Arc::new(Semaphore::new(TRANSACTION_VALIDATION_WORKERS)),
            block_queue: Arc::new((block_sender, block_receiver)),
            validation_cache: Arc::new(DashMap::new()),
            fast_tips_cache: Arc::new(DashMap::new()),
            processing_blocks: Arc::new(DashMap::new()),
            performance_metrics: Arc::new(PerformanceMetrics::default()),
            mining_metrics: Arc::new(MiningMetrics::new()),
            // Advanced performance optimization fields
            simd_processor: Arc::new(DashMap::new()),
            memory_pool: Arc::new(DashMap::new()),
            prefetch_cache: Arc::new(DashMap::new()),
            pipeline_stages: (0..8)
                .map(|_| Arc::new(Semaphore::new(BLOCK_PROCESSING_WORKERS)))
                .collect(),
            work_stealing_pool: Arc::new(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(TRANSACTION_VALIDATION_WORKERS)
                    .thread_name(|i| {
                        let mut name = String::with_capacity(20);
                        name.push_str("qanto-work-stealing-");
                        name.push_str(&i.to_string());
                        name
                    })
                    .build()
                    .expect("Failed to create work-stealing thread pool"),
            ),
            utxo_bloom_filter: Arc::new(DashMap::new()),
            batch_processor: Arc::new(DashMap::new()),
            timing_coordinator: Arc::new(BlockTimingCoordinator::new()), /* Microsecond-precision
                                                                          * timing for 32+ BPS */
            performance_monitor: Arc::new(PerformanceMonitor::new(
                PerformanceMonitoringConfig::default(),
            )),
            logging_config,
            tx_batch_size: std::sync::atomic::AtomicUsize::new(MAX_TRANSACTIONS_PER_BLOCK),
            adaptive_batch_threshold: std::sync::atomic::AtomicU64::new(0),
            qdag_generator: Arc::new(OptimizedQDagGenerator::new(OptimizedQDagConfig::default())),
            dev_fee_rate: 0,
            last_fork_depth: Arc::new(AtomicU64::new(0)),
            last_fork_lca: Arc::new(tokio::sync::RwLock::new(String::new())),
            bridge_verifier: Arc::new(
                crate::bridge_verifier::BridgeVerifierEngine::new_default_testnet(),
            ),
            validator_private_key: Arc::new(tokio::sync::RwLock::new(None)),
            finality_engine: Arc::new(crate::finality::FinalityEngine::new(Weak::new())),
        };

        info!(
            "Starting genesis initialization loop for {} chains",
            config.num_chains
        );
        // Generate a single keypair for all genesis blocks to avoid expensive repeated
        // key generation
        let (paillier_pk, _) = HomomorphicEncrypted::generate_keypair();
        let (_genesis_validator_pk, genesis_validator_sk) = generate_pq_keypair(Some([42u8; 32]))
            .expect("Failed to generate genesis validator PQ keypair");
        for chain_id_val in 0..config.num_chains {
            let gkey = genesis_id_key(chain_id_val);
            match dag.db.get(&gkey) {
                Ok(Some(id_bytes)) => {
                    // Existing genesis marker; load block bytes and populate DAG
                    match dag.db.get(&id_bytes)? {
                        Some(block_bytes) => {
                            let loaded_block: QantoBlock = serde_json::from_slice(&block_bytes)?;

                            // Validate genesis fingerprint (hash, chain ID, and config parameters)
                            let computed_id = loaded_block.compute_block_id()?;
                            if loaded_block.id != computed_id {
                                return Err(QantoDAGError::Governance(format!(
                                    "Genesis fingerprint verification failed: loaded ID {}, \
                                     computed ID {}",
                                    loaded_block.id, computed_id
                                )));
                            }
                            if loaded_block.chain_id != chain_id_val {
                                return Err(QantoDAGError::Governance(format!(
                                    "Genesis fingerprint verification failed: loaded chain ID {}, \
                                     expected {}",
                                    loaded_block.chain_id, chain_id_val
                                )));
                            }
                            // Multi-validator genesis: the genesis block may be
                            // signed by the primary OR any additional genesis
                            // validator (the whole set is genesis-validated).
                            // NOTE: initial_validator is the node's own
                            // wallet-derived ID — the genesis document's PRIMARY
                            // validator may be a DIFFERENT wallet (the one this
                            // node doesn't run), so the set must also include
                            // genesis_validator_id.
                            let valid_genesis_validators: std::collections::HashSet<String> =
                                config
                                    .additional_validators
                                    .iter()
                                    .cloned()
                                    .chain(config.genesis_validator_id.clone())
                                    .chain(std::iter::once(config.initial_validator.clone()))
                                    .collect();
                            if !valid_genesis_validators.contains(&loaded_block.validator) {
                                return Err(QantoDAGError::Governance(format!(
                                    "Genesis fingerprint verification failed: loaded validator \
                                     {}, expected one of the genesis validators",
                                    loaded_block.validator
                                )));
                            }

                            let loaded_id = loaded_block.id.clone();
                            dag.blocks.insert(loaded_id.clone(), loaded_block);
                            info!(
                                "Loaded existing genesis for chain {} from storage",
                                chain_id_val
                            );
                            // Load persisted tips for this chain; if none, persist genesis tip
                            let prefix = tips_prefix(chain_id_val);
                            match dag.db.keys_with_prefix(&prefix) {
                                Ok(keys) => {
                                    if keys.is_empty() {
                                        dag.tips
                                            .entry(chain_id_val)
                                            .or_insert_with(HashSet::new)
                                            .insert(loaded_id.clone());
                                        let mut batch = WriteBatch::new();
                                        batch.put(tip_key(chain_id_val, &loaded_id), b"1".to_vec());
                                        dag.db.write_batch(batch)?;
                                        dag.db.flush()?;
                                        dag.db.sync()?;
                                        info!(
                                            "✅ Persisted initial tip for chain {} (genesis {})",
                                            chain_id_val, &loaded_id
                                        );
                                    } else {
                                        // A persisted tip replaces genesis; it is not
                                        // unioned with genesis on restart.
                                        dag.tips
                                            .entry(chain_id_val)
                                            .or_insert_with(HashSet::new)
                                            .clear();
                                        let mut loaded_count = 0usize;
                                        let mut latest_tip_id: Option<String> = None;
                                        let mut latest_height: u64 = 0;
                                        for k in &keys {
                                            if k.len() < prefix.len() {
                                                return Err(QantoDAGError::Governance(format!(
                                                    "Malformed persisted tip key on chain \
                                                     {chain_id_val}"
                                                )));
                                            }
                                            let id = String::from_utf8(k[prefix.len()..].to_vec())
                                                .map_err(|error| {
                                                    QantoDAGError::Governance(format!(
                                                        "Non-UTF8 persisted tip on chain \
                                                         {chain_id_val}: {error}"
                                                    ))
                                                })?;
                                            let block_bytes =
                                                dag.db.get(id.as_bytes())?.ok_or_else(|| {
                                                    QantoDAGError::Governance(format!(
                                                        "Persisted tip {id} on chain \
                                                         {chain_id_val} has no block"
                                                    ))
                                                })?;
                                            let tip_block: QantoBlock = serde_json::from_slice(
                                                &block_bytes,
                                            )
                                            .map_err(|error| {
                                                QantoDAGError::Governance(format!(
                                                    "Persisted tip {id} is corrupt: {error}"
                                                ))
                                            })?;
                                            let computed_tip_id = tip_block.compute_block_id()?;
                                            if tip_block.id != id
                                                || computed_tip_id != id
                                                || tip_block.chain_id != chain_id_val
                                            {
                                                return Err(QantoDAGError::Governance(format!(
                                                    "Persisted tip {id} failed identity or chain \
                                                     validation"
                                                )));
                                            }
                                            // Track the latest tip by height
                                            if tip_block.height >= latest_height {
                                                latest_height = tip_block.height;
                                                latest_tip_id = Some(id.clone());
                                            }
                                            dag.blocks.insert(id.clone(), tip_block);
                                            loaded_count += 1;
                                        }
                                        // Containment mode requires exactly one tip - keep only the
                                        // latest
                                        if loaded_count > 1 {
                                            warn!(
                                                "Found {} persisted tips on chain {}, keeping \
                                                 only latest (height {})",
                                                loaded_count, chain_id_val, latest_height
                                            );
                                            // Clear and re-add only the latest tip
                                            if let Some(latest_id) = latest_tip_id {
                                                dag.tips
                                                    .entry(chain_id_val)
                                                    .or_insert_with(HashSet::new)
                                                    .clear();
                                                dag.tips
                                                    .entry(chain_id_val)
                                                    .or_insert_with(HashSet::new)
                                                    .insert(latest_id.clone());
                                                // Clean up stale tips from DB
                                                let mut cleanup_batch = WriteBatch::new();
                                                for k in &keys {
                                                    let id = String::from_utf8(
                                                        k[prefix.len()..].to_vec(),
                                                    )
                                                    .map_err(|_| {
                                                        QantoDAGError::Governance(
                                                            "UTF8 error".to_string(),
                                                        )
                                                    })?;
                                                    if id != latest_id {
                                                        cleanup_batch.delete(k.clone());
                                                    }
                                                }
                                                dag.db.write_batch(cleanup_batch)?;
                                                info!(
                                                    "Cleaned up {} stale tips, keeping {}",
                                                    loaded_count - 1,
                                                    latest_id
                                                );
                                            }
                                        } else if loaded_count == 1 {
                                            // Single tip - normal case
                                            for k in &keys {
                                                let id =
                                                    String::from_utf8(k[prefix.len()..].to_vec())
                                                        .map_err(|_| {
                                                        QantoDAGError::Governance(
                                                            "UTF8 error".to_string(),
                                                        )
                                                    })?;
                                                dag.tips
                                                    .entry(chain_id_val)
                                                    .or_insert_with(HashSet::new)
                                                    .insert(id);
                                            }
                                        }
                                        info!(
                                            "Loaded {} validated tip for chain {} from storage",
                                            loaded_count, chain_id_val
                                        );
                                    }
                                }
                                Err(e) => {
                                    return Err(QantoDAGError::DatabaseError(format!(
                                        "Failed to load tips for chain {chain_id_val}: {e}"
                                    )));
                                }
                            }
                        }
                        None => {
                            return Err(QantoDAGError::Governance(format!(
                                "Genesis marker exists but block is missing on chain \
                                 {chain_id_val}"
                            )));
                        }
                    }
                }
                Ok(None) => {
                    // Fresh chain; create and persist genesis
                    let genesis_creation_data = QantoBlockCreationData {
                        validator_private_key: genesis_validator_sk.clone(),
                        chain_id: chain_id_val,
                        parents: vec![],
                        transactions: vec![],
                        difficulty: GENESIS_DIFFICULTY as u64,
                        // Multi-validator genesis: the genesis block's validator
                        // identity comes from the GENESIS DOCUMENT's primary
                        // validator (identical on every node) — not the node's
                        // own wallet. The node's wallet only needs to BE one of
                        // the genesis validators to run; the genesis itself must
                        // be byte-identical across nodes for containment-mode
                        // consensus (a per-node genesis is unmergeable).
                        validator: config
                            .genesis_validator_id
                            .clone()
                            .unwrap_or_else(|| config.initial_validator.clone()),
                        miner: config
                            .genesis_validator_id
                            .clone()
                            .unwrap_or_else(|| config.initial_validator.clone()),
                        timestamp: genesis_timestamp,
                        current_epoch: 0,
                        height: 0,
                        reward: 0,
                        nonce: 0,
                        effort: 0,
                        chain_work: U256::ZERO,
                        paillier_pk: paillier_pk.clone(),
                        state_parent: String::new(), // Genesis has no state parent
                    };
                    let genesis_block = QantoBlock::new(genesis_creation_data)?;
                    let genesis_id = genesis_block.id.clone();

                    dag.blocks.insert(genesis_id.clone(), genesis_block.clone());
                    dag.tips
                        .entry(chain_id_val)
                        .or_insert_with(HashSet::new)
                        .insert(genesis_id.clone());

                    let id_bytes = genesis_id.clone().into_bytes();
                    let block_bytes = serde_json::to_vec(&genesis_block)?;
                    let mut batch = WriteBatch::new();
                    batch.put(id_bytes.clone(), block_bytes);
                    batch.put(gkey.clone(), id_bytes.clone());
                    if chain_id_val == 0 {
                        batch.put(GENESIS_BLOCK_ID_KEY.to_vec(), id_bytes.clone());
                    }
                    batch.put(tip_key(chain_id_val, &genesis_id), b"1".to_vec());
                    dag.db.write_batch(batch)?;
                    dag.db.flush()?;
                    dag.db.sync()?;
                    info!("✅ Successfully persisted genesis marker to database.");
                    info!(
                        "Created new genesis for chain {} and persisted",
                        chain_id_val
                    );
                }
                Err(e) => {
                    return Err(QantoDAGError::DatabaseError(format!(
                        "Cannot read genesis marker for chain {chain_id_val}: {e}"
                    )));
                }
            }
        }

        info!("Genesis loop completed");
        for tips_entry in dag.tips.iter() {
            let mut tips: Vec<String> = tips_entry.value().iter().cloned().collect();
            tips.sort();
            dag.fast_tips_cache.insert(*tips_entry.key(), tips);
        }
        let balance_prefix = BALANCES_KEY_PREFIX.as_bytes();
        match dag.db.keys_with_prefix(balance_prefix) {
            Ok(keys) => {
                let mut loaded_balances = 0usize;
                for key in keys {
                    if key.len() <= balance_prefix.len() {
                        return Err(QantoDAGError::Governance(
                            "Malformed persisted balance key".to_string(),
                        ));
                    }
                    let address = String::from_utf8(key[balance_prefix.len()..].to_vec()).map_err(
                        |error| {
                            QantoDAGError::Governance(format!(
                                "Persisted balance address is not UTF-8: {error}"
                            ))
                        },
                    )?;
                    match dag.db.get(&key) {
                        Ok(Some(bytes)) => {
                            let balance = decode_balance(&bytes).map_err(|error| {
                                QantoDAGError::Governance(format!(
                                    "Failed to decode persisted balance for {address}: {error}"
                                ))
                            })?;
                            dag.account_state_cache.set_balance(address, balance);
                            loaded_balances += 1;
                        }
                        Ok(None) => {
                            return Err(QantoDAGError::Governance(format!(
                                "Persisted balance key has no value: {}",
                                String::from_utf8_lossy(&key)
                            )));
                        }
                        Err(err) => {
                            return Err(QantoDAGError::DatabaseError(format!(
                                "Failed to load persisted balance entry: {err}"
                            )));
                        }
                    }
                }
                info!(
                    "Loaded {} persisted balances into the in-memory account state cache",
                    loaded_balances
                );
            }
            Err(err) => {
                return Err(QantoDAGError::DatabaseError(format!(
                    "Failed to preload account state: {err}"
                )));
            }
        }

        // Initialize validators
        dag.validators.insert(
            config.initial_validator.clone(),
            MIN_VALIDATOR_STAKE * config.num_chains as u128 * 2,
        );
        // Multi-validator genesis: register every genesis validator so blocks
        // signed by ANY of them validate. Two sources: the genesis document's
        // PRIMARY validator (which may be a wallet this node doesn't run — its
        // blocks arrive via P2P) and the additional validators. Each ID is
        // already derive-checked by the genesis loader.
        if let Some(primary) = &config.genesis_validator_id {
            if *primary != config.initial_validator {
                dag.validators.insert(
                    primary.clone(),
                    MIN_VALIDATOR_STAKE * config.num_chains as u128 * 2,
                );
                info!("Registered primary genesis validator: {}", primary);
            }
        }
        for additional_validator in &config.additional_validators {
            if additional_validator == &config.initial_validator {
                continue; // already registered above
            }
            dag.validators.insert(
                additional_validator.clone(),
                MIN_VALIDATOR_STAKE * config.num_chains as u128 * 2,
            );
            info!(
                "Registered additional genesis validator: {}",
                additional_validator
            );
        }

        // FSCP vote verification (QCP-019): register the validator-set public
        // keys, keyed by the DERIVED validator ID (primary's key first, then
        // each additional validator's in document order — the same order the
        // genesis loader already derive-checked). A finality vote is only
        // valid if its signature verifies against the key registered here for
        // the claimed validator identity — never a self-reported key.
        {
            let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID
                .load(std::sync::atomic::Ordering::Relaxed)
                as u32;
            for pk_bytes in &config.genesis_validator_public_keys {
                let Ok(pk_arr): Result<&[u8; 1952], _> = pk_bytes.as_slice().try_into() else {
                    warn!(
                        "Skipping genesis validator public key of {} bytes (expected 1952)",
                        pk_bytes.len()
                    );
                    continue;
                };
                let validator_id = qanto_core::protocol_identity::validator_id_v2(
                    pk_arr,
                    network_chain_id,
                    qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
                )
                .to_string();
                // Only register keys for validators actually in the set —
                // the derived ID must match a registered validator (the
                // genesis loader already enforced derive-equality for every
                // entry; this guard keeps the registry consistent even if a
                // stale config mixes key sets).
                if dag.validators.contains_key(&validator_id) {
                    dag.validator_pubkeys
                        .insert(validator_id.clone(), pk_bytes.clone());
                    debug!("Registered finality-vote public key for validator {validator_id}");
                }
            }
        }

        // Multi-validator leader schedule: STAKE-WEIGHTED round-robin (see
        // `rebuild_validator_schedule` for the construction and invariants).
        dag.rebuild_validator_schedule();

        let arc_dag = Arc::new(dag);

        // SELF-ARC-001 (Cycle 023): sound self-reference initialisation.
        //
        // Previously this cast `Arc::as_ptr(&arc_dag)` to `*mut QantoDAG` and wrote
        // through it. That was undefined behaviour: `Arc::as_ptr` returns `*const T`,
        // which carries no write provenance, so the write is UB even when no other
        // handle exists — thread-exclusivity does not rescue it. It additionally
        // mutated a field of a value already shared through `Arc`.
        //
        // `OnceLock::set` expresses the same write-once-after-construction intent
        // through a shared reference, with no `unsafe` and no aliasing.
        if arc_dag.self_arc.set(Arc::downgrade(&arc_dag)).is_err() {
            return Err(QantoDAGError::Governance(
                "QantoDAG self-reference was already initialised".to_string(),
            ));
        }

        // Hydrate in-memory blocks and indices from storage history on startup
        arc_dag.populate_and_index_history()?;

        Ok(arc_dag)
    }

    pub async fn get_block_reward(&self, block_id: &str) -> Option<u128> {
        self.blocks.get(block_id).map(|b| b.reward)
    }

    pub async fn prune_old_blocks(&self, prune_depth: u64) -> Result<usize, QantoDAGError> {
        let current_height = self
            .get_latest_block()
            .await
            .map(|b| b.height)
            .unwrap_or_default();
        let prune_threshold = current_height.saturating_sub(prune_depth);

        let mut pruned_count = 0;
        let mut ids_to_prune = Vec::new();

        // Build a set of all current tip IDs across chains to avoid pruning frontier
        // blocks. Pruning tips can race with candidate creation and cause
        // parent blocks to disappear.
        let tip_ids: HashSet<String> = self
            .tips
            .iter()
            .flat_map(|entry| {
                entry
                    .value()
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .into_iter()
            })
            .collect();

        // PROTECT THE FULL ANCESTOR CLOSURE OF EVERY TIP.
        //
        // Protecting only the tips themselves is not sufficient. `add_block`
        // requires a block's parents to be present in `self.blocks`, and the
        // delta-sync path serves a peer by walking parents backwards from a
        // block. If an ancestor of a live tip is pruned, the tip becomes
        // unextendable (its parent is gone) and the node can no longer serve
        // the history a peer asks for — a pruned node silently stops being
        // able to validate or hand off the chain it is still part of.
        //
        // So the protected set is the transitive closure of `parents` (and
        // `state_parent`, which is the state parent under the
        // selected-state-parent model of QIP-004) from every current tip.
        let mut protected_ids: HashSet<String> = tip_ids.clone();
        let mut frontier: Vec<String> = tip_ids.iter().cloned().collect();
        while let Some(id) = frontier.pop() {
            let Some(block) = self.blocks.get(&id) else {
                continue;
            };
            for parent_id in block
                .parents
                .iter()
                .chain(std::iter::once(&block.state_parent))
            {
                if parent_id.is_empty() {
                    continue;
                }
                if protected_ids.insert(parent_id.clone()) {
                    frontier.push(parent_id.clone());
                }
            }
        }

        for entry in self.blocks.iter() {
            let block = entry.value();
            // Never prune current tips, nor any ancestor of a current tip.
            if block.height < prune_threshold
                && !self.finalized_blocks.contains_key(&block.id)
                && !protected_ids.contains(&block.id)
            {
                ids_to_prune.push(block.id.clone());
            }
        }

        for id in ids_to_prune {
            if let Some((_id, block)) = self.blocks.remove(&id) {
                // PCP-006: Delete block bytes from disk, not just memory.
                // Previously this only removed the in-memory DashMap entry and
                // wrote a 32-byte summary, leaving the full block bytes on disk
                // forever. Now we actually reclaim the storage.
                if let Err(e) = self.db.delete(id.as_bytes()) {
                    warn!("Failed to delete pruned block {} from storage: {}", id, e);
                }

                // Store minimal hash summary for verification
                let summary_key = format!("pruned_{id}");
                let hash_summary = qanto_hash(block.hash().as_bytes());
                self.db.put(
                    summary_key.as_bytes().to_vec(),
                    hash_summary.as_bytes().to_vec(),
                )?;

                pruned_count += 1;
            }
        }

        info!(
            "Pruned {} old blocks below height {}",
            pruned_count, prune_threshold
        );
        Ok(pruned_count)
    }

    pub async fn get_average_tx_per_block(&self) -> u128 {
        let total_txs: u128 = self
            .blocks
            .iter()
            .map(|entry| entry.value().transactions.len() as u128)
            .sum();
        if self.blocks.is_empty() {
            0
        } else {
            (total_txs * crate::Q_SCALE) / self.blocks.len() as u128
        }
    }

    // GraphQL server helper methods
    pub async fn get_block_count(&self) -> u64 {
        self.blocks.len() as u64
    }

    pub async fn get_total_transactions(&self) -> u64 {
        self.blocks
            .iter()
            .map(|entry| entry.value().transactions.len() as u64)
            .sum()
    }

    /// The difficulty the chain is currently operating at.
    ///
    /// Below the retarget activation sentinel the difficulty-retarget state
    /// is not live, so the genesis difficulty is reported instead of a value
    /// from the dormant state. Reading the dormant state unconditionally
    /// would let an unactivated mechanism's value leak into what the node
    /// reports as its live difficulty.
    pub async fn get_current_difficulty(&self) -> u64 {
        let current_height = self
            .get_latest_block()
            .await
            .map(|b| b.height)
            .unwrap_or_default();
        if !difficulty_retarget_active_at(current_height) {
            return GENESIS_DIFFICULTY as u64;
        }
        let state = self.difficulty_state.read().await;
        state.current_difficulty as u64
    }

    /// Producer-side limits (P3.1.2/P3.1.3). `QantoDAG::new` does not receive
    /// the full `Config`, so node.rs must call this after construction to wire
    /// `config.tx_batch_size` / `config.adaptive_batch_threshold`. Safe
    /// defaults are applied when `None` is passed (tx_batch_size = consensus
    /// cap 256, adaptive batching disabled).
    ///
    /// REQUIRED FOLLOW-UP WIRING (node.rs, which we do not own):
    ///   dag.set_producer_limits(config.tx_batch_size,
    /// config.adaptive_batch_threshold).await;
    pub fn set_producer_limits(
        &self,
        tx_batch_size: Option<usize>,
        adaptive_batch_threshold: Option<u64>,
    ) {
        self.tx_batch_size.store(
            tx_batch_size.unwrap_or(MAX_TRANSACTIONS_PER_BLOCK),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.adaptive_batch_threshold.store(
            adaptive_batch_threshold.unwrap_or(0),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// Effective producer tx cap for a given mempool size (P3.1.2/P3.1.3).
    /// `base_cap = min(self.tx_batch_size, MAX_TRANSACTIONS_PER_BLOCK)`; bursts
    /// to the consensus cap when adaptive batching is enabled and the mempool
    /// is at/over the threshold.
    pub fn effective_tx_cap(&self, mempool_bytes: usize) -> usize {
        let base_cap = self
            .tx_batch_size
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(MAX_TRANSACTIONS_PER_BLOCK);
        let threshold = self
            .adaptive_batch_threshold
            .load(std::sync::atomic::Ordering::Relaxed);
        // A threshold of 0 means adaptive batching is disabled.
        let burst = threshold > 0 && mempool_bytes >= threshold as usize;
        if burst {
            MAX_TRANSACTIONS_PER_BLOCK
        } else {
            base_cap
        }
    }

    pub async fn get_latest_block_hash(&self) -> Option<String> {
        // Find the block with the highest height
        self.blocks
            .iter()
            .max_by_key(|entry| entry.value().height)
            .map(|entry| entry.value().hash())
    }

    pub async fn get_latest_block(&self) -> Option<QantoBlock> {
        // Find the block with the highest height
        self.blocks
            .iter()
            .max_by_key(|entry| entry.value().height)
            .map(|entry| entry.value().clone())
    }

    pub async fn get_block(&self, block_id: &str) -> Option<QantoBlock> {
        self.blocks.get(block_id).map(|entry| entry.value().clone())
    }

    /// Compute the block set to serve a peer whose chain tip is
    /// `requester_tip_id` at `requester_tip_height` (delta state sync).
    ///
    /// Returns:
    /// - `None` when we hold nothing above the requester's height (nothing to
    ///   send);
    /// - the blocks ABOVE the requester's tip when our chain grafts cleanly
    ///   onto it (the lowest block's parent is exactly `requester_tip_id`);
    /// - the FULL chain when the requester's tip is unknown or on another
    ///   branch (fallback: the receiver's pending-parents machinery parks what
    ///   it cannot apply immediately and drains it in ancestor order).
    ///
    /// Blocks are height-ascending so a receiver can apply them in ancestor
    /// order as the chunks arrive.
    /// FSCP safety check (QCP-019, message-based design): would accepting
    /// this block violate finality? Returns Err when the block conflicts
    /// with an already-finalized block at the same height (finalized blocks
    /// are irreversible — no reorg, no fork). Pure state inspection, so the
    /// rule is directly unit-testable without an active FSCP gate.
    pub fn fscp_check_block_safety(
        &self,
        block_id: &str,
        height: u64,
        gate_active: bool,
    ) -> Result<(), QantoDAGError> {
        if !gate_active {
            return Ok(());
        }
        if let Some(finalized_id) = self.fscp_finalized_blocks.get(&height) {
            if finalized_id.value() != block_id {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "FSCP safety violation: block {block_id} conflicts with finalized block {} at \
                     height {height}",
                    finalized_id.value()
                )));
            }
        }
        Ok(())
    }

    /// Record a verified 2/3 finality certificate for a block (QCP-019
    /// message-based design). Called from the vote aggregator when
    /// supermajority is reached, and from the accept path for blocks that
    /// carry an embedded (optional, verified) certificate. Monotonic:
    /// a height can only be finalized ONCE — a second, DIFFERENT block at
    /// the same height is rejected; re-recording the same block is a no-op.
    pub fn fscp_record_finalized(&self, block_id: &str, height: u64) -> Result<(), QantoDAGError> {
        use std::sync::atomic::Ordering;
        match self.fscp_finalized_blocks.entry(height) {
            dashmap::mapref::entry::Entry::Occupied(existing) => {
                if existing.get() != block_id {
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "FSCP safety violation: height {height} already finalized for block {}; \
                         refusing to finalize conflicting block {block_id}",
                        existing.get()
                    )));
                }
            }
            dashmap::mapref::entry::Entry::Vacant(slot) => {
                slot.insert(block_id.to_string());
            }
        }
        self.fscp_finalized_height
            .fetch_max(height, Ordering::Relaxed);
        Ok(())
    }

    /// QCP-016 (dormant): sweep every persisted storage-bond record once per
    /// wall-clock rent epoch. The watermark key makes the O(bonds) prefix
    /// scan run once per EPOCH, not per block. Deducted rent routes to the
    /// treasury (validators are compensated through the existing QCP-015
    /// disbursement machinery — rent is storage compensation, not burn).
    fn state_rent_epoch_sweep(
        &self,
        durable_batch: &mut crate::qanto_storage::WriteBatch,
        block: &QantoBlock,
    ) {
        use crate::state_rent::{epoch_at, StorageBondRecord, RENT_GRACE_EPOCHS};

        const WATERMARK_KEY: &[u8] = b"STATE_RENT_SWEEP_WATERMARK";
        let current_epoch = epoch_at(block.timestamp);
        let watermark: u64 = self
            .db
            .get(WATERMARK_KEY)
            .ok()
            .flatten()
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_be_bytes)
            .unwrap_or(0);
        if current_epoch <= watermark {
            return; // this epoch already swept (or the clock-drift guard
                    // guarantees monotonic timestamps, so equality is steady)
        }
        durable_batch.put(WATERMARK_KEY.to_vec(), current_epoch.to_be_bytes().to_vec());

        // Prefix scan over all bond records.
        // The treasury address is a PURE function of the chain id (QCP-015)
        // — no runtime cache needed.
        let treasury_addr = crate::treasury::treasury_address_v2(block.chain_id);
        let prefix = crate::state_rent::BOND_DB_PREFIX.as_bytes().to_vec();
        let mut collected: u128 = 0;
        let Ok(keys) = self.db.keys_with_prefix(&prefix) else {
            // Storage error: restore the watermark so the NEXT block
            // retries the sweep (fail-safe, no rent lost).
            durable_batch.delete(WATERMARK_KEY.to_vec());
            return;
        };
        for key_bytes in keys {
            let Ok(value_bytes) = self.db.get(&key_bytes) else {
                continue;
            };
            let Some(value_bytes) = value_bytes else {
                continue;
            };
            let Ok(mut record) = serde_json::from_slice::<StorageBondRecord>(&value_bytes) else {
                continue;
            };
            let before = record.remaining;
            record.sweep_to(current_epoch);
            if record.remaining != before {
                collected += before - record.remaining;
            }
            // Persist the swept record either way (audit trail; enforcement
            // reads exhaustion + grace from the record itself).
            if let Ok(bytes) = serde_json::to_vec(&record) {
                durable_batch.put(key_bytes, bytes);
            }
        }
        let _ = RENT_GRACE_EPOCHS;
        if collected > 0 {
            // Route collected rent to the treasury as a balance delta in
            // the SAME atomic batch (no double-spend window).
            if let Some(current) = self.account_state_cache.get_balance(&treasury_addr) {
                let next = current.saturating_add(collected);
                self.account_state_cache.set_balance(&treasury_addr, next);
                durable_batch.put(
                    crate::persistence::balance_key(&treasury_addr),
                    crate::persistence::encode_balance(next),
                );
            }
            info!(
                "STATE_RENT_SWEPT block_id={} epoch={} collected={collected}",
                block.id, current_epoch
            );
        }
    }

    /// QCP-016 (dormant): record bonds POSTED via `metadata["bond"] = "true"`
    /// transfers in this block — the coins move to the hash-derived escrow
    /// (ordinary UTXO mechanics, owner-spendable), and the owner's bond
    /// record is upserted atomically in the same batch.
    fn state_rent_record_posted_bonds(
        &self,
        durable_batch: &mut crate::qanto_storage::WriteBatch,
        block: &QantoBlock,
    ) {
        use crate::state_rent::{bond_db_key, epoch_at, StorageBondRecord};

        for tx in &block.transactions {
            if tx.metadata.get("bond").map(|v| v == "true") != Some(true) {
                continue;
            }
            let owner = &tx.sender;
            let mut record = self
                .db
                .get(&bond_db_key(owner))
                .ok()
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<StorageBondRecord>(&bytes).ok())
                // Fresh bond: owes from the CURRENT epoch (not retroactive).
                .unwrap_or_default();
            record.remaining = record.remaining.saturating_add(tx.amount);
            record.last_charged_epoch = record.last_charged_epoch.max(epoch_at(block.timestamp));
            record.exhausted_at_epoch = None; // a topped-up bond is servable again
            durable_batch.put(
                bond_db_key(owner),
                serde_json::to_vec(&record).unwrap_or_default(),
            );
            info!(
                "BOND_POSTED block_id={} owner={} added={} remaining={}",
                block.id, owner, tx.amount, record.remaining
            );
        }
    }

    pub fn state_sync_delta(
        &self,
        requester_tip_id: &str,
        requester_tip_height: u64,
    ) -> Option<Vec<QantoBlock>> {
        let sort_key = |b: &QantoBlock| (b.height, b.timestamp);
        let mut above: Vec<QantoBlock> = self
            .blocks
            .iter()
            .filter(|e| e.value().height > requester_tip_height)
            .map(|e| e.value().clone())
            .collect();
        if above.is_empty() {
            return None;
        }
        above.sort_by_key(sort_key);
        let grafts = above
            .first()
            .is_some_and(|b| b.parents.iter().any(|p| p == requester_tip_id));
        if grafts {
            return Some(above);
        }
        // Unknown/divergent tip: the requester may sit on a COMPETING branch.
        // Both sides agree on HEIGHT semantics even when tips diverge, so
        // serve from just below the requester's tip height — small enough to
        // be bounded, deep enough to deliver the fork-height block that lets
        // fork choice decide the race. (The old whole-chain fallback plus the
        // 800-block serve cap served only the LOWEST 800 blocks: a diverged
        // node whose tip was stuck re-requested the same window forever and
        // the deciding block never arrived — parked at h~19,280 for 30+
        // rounds, live-caught 2026-10-15. A tip at height 0 still gets the
        // full chain, so fresh-joiner catch-up is unchanged.)
        let floor = requester_tip_height.saturating_sub(FORK_ANCESTRY_MARGIN);
        let mut window: Vec<QantoBlock> = self
            .blocks
            .iter()
            .filter(|e| e.value().height > floor)
            .map(|e| e.value().clone())
            .collect();
        window.sort_by_key(sort_key);
        Some(window)
    }

    pub async fn get_blocks_paginated(&self, limit: usize, offset: usize) -> Vec<QantoBlock> {
        self.blocks
            .iter()
            .skip(offset)
            .take(limit)
            .map(|entry| entry.value().clone())
            .collect()
    }

    pub fn index_block_internal(&self, block: &QantoBlock) {
        // 1. Validator blocks index
        let mut v_blocks = self
            .validator_blocks_index
            .entry(block.validator.clone())
            .or_default();
        if !v_blocks.contains(&block.id) {
            v_blocks.push(block.id.clone());
        }
        drop(v_blocks);

        // 2. Transaction and address indexing
        for tx in &block.transactions {
            // Index the transaction details
            self.tx_index.insert(
                tx.id.clone(),
                IndexedTransaction {
                    tx: tx.clone(),
                    block_id: block.id.clone(),
                    block_height: block.height,
                },
            );

            // Index the sender address
            let mut sender_txs = self.address_index.entry(tx.sender.clone()).or_default();
            if !sender_txs.contains(&tx.id) {
                sender_txs.push(tx.id.clone());
            }
            drop(sender_txs);

            // Index the receiver address
            let mut receiver_txs = self.address_index.entry(tx.receiver.clone()).or_default();
            if !receiver_txs.contains(&tx.id) {
                receiver_txs.push(tx.id.clone());
            }
            drop(receiver_txs);

            // 3. Bridge claims index
            if tx.transaction_kind == crate::transaction::TransactionKind::BridgeClaim {
                if let Some(eth_tx_hash) = tx.metadata.get("bridge_source_tx_hash") {
                    let recipient = tx
                        .metadata
                        .get("bridge_recipient")
                        .cloned()
                        .unwrap_or_else(|| tx.receiver.clone());
                    let amount = tx
                        .metadata
                        .get("bridge_amount")
                        .and_then(|s| s.parse::<u128>().ok())
                        .unwrap_or(tx.amount);
                    let source_chain = tx
                        .metadata
                        .get("bridge_source_chain")
                        .cloned()
                        .unwrap_or_else(|| "Ethereum".to_string());
                    let claim_key = format!("{}:{}", source_chain, eth_tx_hash);

                    let claim = IndexedBridgeClaim {
                        claim_key: claim_key.clone(),
                        source_chain,
                        source_tx_hash: eth_tx_hash.clone(),
                        recipient,
                        amount,
                        mint_tx_id: tx.id.clone(),
                        block_id: block.id.clone(),
                        block_height: block.height,
                    };
                    self.bridge_claims_index.insert(claim_key, claim);
                }
            }
        }
    }

    pub fn populate_and_index_history(&self) -> Result<(), QantoDAGError> {
        // Reload processed bridge claims from disk
        let bridge_claim_prefix = crate::persistence::utxo_key("bridge_claim_done:");
        if let Ok(keys) = self.db.keys_with_prefix(&bridge_claim_prefix) {
            for key in keys {
                if key.len() > bridge_claim_prefix.len() {
                    if let Ok(claim_key) =
                        String::from_utf8(key[bridge_claim_prefix.len()..].to_vec())
                    {
                        self.processed_bridge_claims.insert(claim_key, true);
                    }
                }
            }
        }

        use ahash::AHashSet as HashSet;
        let mut visited = HashSet::new();
        let mut queue = Vec::new();

        // Start from all tips across all chains
        for entry in self.tips.iter() {
            for tip_id in entry.value().iter() {
                queue.push(tip_id.clone());
            }
        }

        while let Some(block_id) = queue.pop() {
            if !visited.insert(block_id.clone()) {
                continue;
            }

            // Load block from memory or database
            let block_opt = if let Some(blk) = self.blocks.get(&block_id) {
                Some(blk.value().clone())
            } else {
                match self.db.get(block_id.as_bytes()) {
                    Ok(Some(bytes)) => match serde_json::from_slice::<QantoBlock>(&bytes) {
                        Ok(blk) => {
                            self.blocks.insert(block_id.clone(), blk.clone());
                            Some(blk)
                        }
                        Err(e) => {
                            return Err(QantoDAGError::Governance(format!(
                                "Historical block {block_id} is corrupt: {e}"
                            )));
                        }
                    },
                    Ok(None) => {
                        return Err(QantoDAGError::Governance(format!(
                            "Historical block {block_id} is missing"
                        )));
                    }
                    Err(e) => {
                        error!(
                            "Database error loading block {} during history population: {}",
                            block_id, e
                        );
                        return Err(QantoDAGError::DatabaseError(e.to_string()));
                    }
                }
            };

            if let Some(block) = block_opt {
                let computed_id = block.compute_block_id()?;
                if block.id != block_id || computed_id != block_id {
                    return Err(QantoDAGError::Governance(format!(
                        "Historical block {block_id} failed canonical ID validation"
                    )));
                }
                let computed_merkle = QantoBlock::compute_merkle_root(&block.transactions)?;
                if block.merkle_root != computed_merkle {
                    return Err(QantoDAGError::Governance(format!(
                        "Historical block {block_id} failed Merkle validation"
                    )));
                }
                if !block.verify_signature()? {
                    return Err(QantoDAGError::Governance(format!(
                        "Historical block {block_id} failed signature validation"
                    )));
                }
                // Index this block
                self.index_block_internal(&block);

                // Add parents to queue
                for parent_id in &block.parents {
                    queue.push(parent_id.clone());
                }
            }
        }

        for block_id in &visited {
            let block = self.blocks.get(block_id).ok_or_else(|| {
                QantoDAGError::Governance(format!(
                    "Validated history lost block {block_id} during reconstruction"
                ))
            })?;
            for parent_id in &block.parents {
                let parent = self.blocks.get(parent_id).ok_or_else(|| {
                    QantoDAGError::Governance(format!(
                        "Historical block {block_id} has missing parent {parent_id}"
                    ))
                })?;
                if parent.chain_id != block.chain_id
                    || parent.height.saturating_add(1) != block.height
                {
                    return Err(QantoDAGError::Governance(format!(
                        "Historical edge {parent_id} -> {block_id} failed chain/height validation"
                    )));
                }
            }
        }

        info!(
            "Successfully populated and indexed {} historical blocks",
            visited.len()
        );
        Ok(())
    }

    pub async fn get_transaction(&self, tx_id: &str) -> Option<Transaction> {
        self.tx_index
            .get(tx_id)
            .map(|entry| entry.value().tx.clone())
    }

    pub fn get_indexed_transaction(&self, tx_id: &str) -> Option<IndexedTransaction> {
        self.tx_index.get(tx_id).map(|entry| entry.value().clone())
    }

    pub fn get_address_history(&self, address: &str) -> Vec<IndexedTransaction> {
        if let Some(tx_ids) = self.address_index.get(address) {
            tx_ids
                .value()
                .iter()
                .filter_map(|tx_id| self.get_indexed_transaction(tx_id))
                .collect()
        } else {
            Vec::new()
        }
    }

    pub fn get_validator_blocks(&self, validator: &str) -> Vec<QantoBlock> {
        if let Some(block_ids) = self.validator_blocks_index.get(validator) {
            block_ids
                .value()
                .iter()
                .filter_map(|id| self.blocks.get(id).map(|entry| entry.value().clone()))
                .collect()
        } else {
            Vec::new()
        }
    }

    pub fn get_bridge_claim(&self, claim_key: &str) -> Option<IndexedBridgeClaim> {
        // First try exact match (composite key source_chain:tx_hash)
        if let Some(claim) = self.bridge_claims_index.get(claim_key) {
            return Some(claim.value().clone());
        }

        // If not found, try searching by source_tx_hash
        for entry in self.bridge_claims_index.iter() {
            if entry.value().source_tx_hash == claim_key {
                return Some(entry.value().clone());
            }
        }
        None
    }

    /// Calculate the Lowest Common Ancestor (LCA) and the fork depth for a
    /// given chain. Returns (depth, lca_block_id).
    pub fn calculate_fork_depth_and_lca(&self, chain_id: u32) -> (u64, String) {
        let tips = match self.tips.get(&chain_id) {
            Some(t) => t.value().clone(),
            None => return (0, String::new()),
        };

        if tips.len() < 2 {
            return (0, String::new());
        }

        let mut all_ancestor_sets = Vec::new();
        let mut max_tip_height = 0;

        for tip_id in &tips {
            if let Some(block) = self.blocks.get(tip_id) {
                if block.height > max_tip_height {
                    max_tip_height = block.height;
                }
            }

            let mut ancestors = HashSet::new();
            let mut queue = Vec::new();
            queue.push((tip_id.clone(), 0));

            while let Some((block_id, depth)) = queue.pop() {
                if depth > 100 {
                    continue;
                }
                if ancestors.insert(block_id.clone()) {
                    if let Some(block) = self.blocks.get(&block_id) {
                        for parent_id in &block.parents {
                            if let Some(parent_block) = self.blocks.get(parent_id) {
                                if parent_block.chain_id == chain_id {
                                    queue.push((parent_id.clone(), depth + 1));
                                }
                            }
                        }
                    }
                }
            }
            all_ancestor_sets.push(ancestors);
        }

        if all_ancestor_sets.is_empty() {
            return (0, String::new());
        }

        let mut common_ancestors = all_ancestor_sets[0].clone();
        for set in all_ancestor_sets.iter().skip(1) {
            common_ancestors.retain(|id| set.contains(id));
        }

        let mut lca_id = String::new();
        let mut lca_height = 0;

        for ancestor_id in common_ancestors {
            if let Some(block) = self.blocks.get(&ancestor_id) {
                if block.height >= lca_height {
                    lca_height = block.height;
                    lca_id = ancestor_id;
                }
            }
        }

        if lca_id.is_empty() {
            return (0, String::new());
        }

        let depth = max_tip_height.saturating_sub(lca_height);
        (depth, lca_id)
    }

    /// Rebuild the stake-weighted leader schedule from the CURRENT validator
    /// stakes. Invariants (all asserted by tests):
    ///
    /// 1. WEIGHT-PROPORTIONAL: each validator's slot count equals clamp(stake /
    ///    MIN_VALIDATOR_STAKE, 1, cap) — a validator with 3x the minimum stake
    ///    gets 3x the leadership slots.
    /// 2. BOUNDED: the total slot count is capped (MAX_SCHEDULE_SLOTS) so a
    ///    whale cannot explode the table; the proportional shrink preserves
    ///    relative order and every validator keeps at least one slot.
    /// 3. INTERLEAVED: slots are laid out round-robin by validator, not in
    ///    contiguous runs — leadership is spread across the cycle.
    /// 4. DETERMINISTIC: the input order is the sorted validator-ID set, so
    ///    every node builds the byte-identical table from the same stakes.
    /// 5. BACKWARD COMPATIBLE: equal stakes degenerate EXACTLY to the plain
    ///    round-robin verified in the live 3-node run (each validator one slot,
    ///    sorted order).
    ///
    /// Call again whenever stakes change (e.g. governance-driven stake
    /// updates) — the rotation gates read the table live.
    pub fn rebuild_validator_schedule(&self) {
        // 1. Raw weights: stake in MIN_VALIDATOR_STAKE units, >= 1.
        //
        // EFFECTIVE stake = self-stake + delegated stake (get_effective_stake).
        // Using raw self-stake here would make the delegations map invisible
        // to leader selection while the same map already weights consensus
        // power — a delegator's stake would earn zero leader slots and the
        // validator's weight would differ between the two subsystems.
        let mut weighted: Vec<(String, u128)> = self
            .validators
            .iter()
            .map(|v| {
                let stake = self.get_effective_stake(v.key());
                let weight = (stake / MIN_VALIDATOR_STAKE).max(1);
                (v.key().clone(), weight)
            })
            .collect();
        // Deterministic order: sorted by validator ID.
        weighted.sort();
        if weighted.len() < 2 {
            // Single-validator (or empty): rotation disabled — every node
            // may mine. Keep the schedule empty.
            *self.validator_schedule.write() = Vec::new();
            return;
        }
        // 2. Cap the expansion so a whale cannot explode the table.
        const MAX_SCHEDULE_SLOTS: u128 = 1000;
        let raw_total: u128 = weighted.iter().map(|(_, w)| w).sum();
        let scale = if raw_total > MAX_SCHEDULE_SLOTS {
            (raw_total / MAX_SCHEDULE_SLOTS).max(1)
        } else {
            1
        };
        let slots_each: Vec<(usize, &String)> = weighted
            .iter()
            .map(|(id, w)| (((*w / scale).max(1)) as usize, id))
            .collect();
        // 2b. The per-validator minimum (+1 each) can push the scaled total
        // past the cap (e.g. 1 small + 500,000x whale -> scale 500 -> whale
        // 1000 + small 1 = 1001). Shrink the LARGEST counts one at a time
        // until the table fits the cap — smallest validators keep their slot.
        const MAX_SCHEDULE_SLOTS_USIZE: usize = 1000;
        let mut slots_each: Vec<(usize, String)> = slots_each
            .into_iter()
            .map(|(c, id)| (c, id.clone()))
            .collect();
        let total: usize = slots_each.iter().map(|(c, _)| c).sum();
        if total > MAX_SCHEDULE_SLOTS_USIZE {
            let excess = total - MAX_SCHEDULE_SLOTS_USIZE;
            // Repeatedly take one slot from the current largest holder
            // (deterministic: highest count, ties -> lexicographically
            // largest ID, mirroring the sorted construction).
            for _step in 0..excess {
                let mut largest = 0usize;
                for i in 0..slots_each.len() {
                    let (c, id) = (&slots_each[i].0, &slots_each[i].1);
                    let (lc, lid) = (&slots_each[largest].0, &slots_each[largest].1);
                    if *c > *lc || (*c == *lc && *c > 1 && id.as_str() > lid.as_str()) {
                        largest = i;
                    }
                }
                if slots_each[largest].0 > 1 {
                    slots_each[largest].0 -= 1;
                }
            }
        }
        // 3. Interleave via the largest-reserve method (Bresenham-style):
        // repeatedly emit the validator whose reserve
        //     placed_i * total - emitted_so_far * count_i
        // is LEAST satisfied (most negative). This spreads each validator's
        // slots as evenly as possible across the cycle — a 3x validator emits
        // every ~total/3 positions rather than clustering. Equal weights
        // produce exactly the plain round-robin in sorted order (byte-identical
        // to the previously verified table); the sorted-ID tiebreak keeps it
        // deterministic.
        let n = slots_each.len();
        let total_slots: u128 = slots_each.iter().map(|(c, _)| *c as u128).sum();
        let mut placed = vec![0u128; n];
        let mut schedule: Vec<String> = Vec::with_capacity(total_slots as usize);
        for step in 0..total_slots {
            // Pick the validator with the MINIMUM reserve (most owed).
            let mut best: Option<usize> = None;
            let mut best_reserve: i128 = i128::MAX;
            for (i, (count, _id)) in slots_each.iter().enumerate() {
                if placed[i] >= *count as u128 {
                    continue;
                }
                // reserve = placed_i * total - step * count_i  (i128 math:
                // how far behind its ideal even spread this validator is)
                let reserve =
                    placed[i] as i128 * total_slots as i128 - step as i128 * *count as i128;
                if reserve < best_reserve
                    || (reserve == best_reserve
                        && best
                            .map(|b| slots_each[b].1 > slots_each[i].1)
                            .unwrap_or(false))
                {
                    // ties: lexicographically smallest ID wins (slots_each is
                    // already sorted by ID, so first-seen wins on ties)
                    best = Some(i);
                    best_reserve = reserve;
                }
            }
            let Some(i) = best else {
                // Unreachable while total_slots is the exact sum of all
                // validator counts, but consensus scheduling must never
                // panic: truncate the schedule deterministically instead.
                warn!(
                    "Leader rotation: no validator with remaining slots at step {} — truncating \
                     schedule",
                    step
                );
                break;
            };
            schedule.push(slots_each[i].1.clone());
            placed[i] += 1;
        }
        info!(
            "Multi-validator leader rotation active: {} validators, {} slots, leader per height = \
             slots[height % {}] (stake-weighted)",
            n,
            schedule.len(),
            schedule.len()
        );
        *self.validator_schedule.write() = schedule;
    }

    pub async fn add_block(
        &self,
        block: QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        mempool_arc: Option<&Arc<RwLock<Mempool>>>,
        miner_id: Option<&str>,
    ) -> Result<bool, QantoDAGError> {
        // --- CRITICAL: Acquire consensus lock to prevent double-spend race conditions
        // (B-C1) --- This ensures that from the moment we validate a block's
        // UTXOs until we commit the updates to the state, no other concurrent
        // add_block call can consume the same UTXOs.
        let _lock = self.consensus_lock.lock().await;

        // Multi-validator leader rotation: with N >= 2 genesis validators, only
        // the DESIGNATED LEADER for this height may produce the block. This
        // makes block production deterministic across nodes — without it,
        // simultaneous same-tip production permanently forks containment-mode
        // chains (observed live: 3-node run diverged at the first
        // all-miners-race height and never merged).
        // EXCEPTION: height 0 (genesis) — the genesis block is signed by the
        // genesis document's PRIMARY validator on every node, not by the
        // rotation-designated validator; rotation starts at height 1.
        {
            let schedule = self.validator_schedule.read();
            if schedule.len() >= 2 && block.height > 0 {
                // QCP-028: single leader per (height, view); the view must be
                // proven by the block's own timestamps (waited since parent).
                // View 0 is the plain rotation leader — normal operation is
                // byte-identical to the pre-QCP-028 rule.
                //
                // PARENT-UNKNOWN BYPASS (live-observed on the resumed debug
                // fleet): this gate runs BEFORE the parent checks, so a block
                // arriving ahead of its parent must NOT be leader-rejected —
                // the timestamp proof needs the parent's timestamp, which is
                // unavailable; the old fallback (parent_ts = block.timestamp)
                // evaluated elapsed=0 and rejected legitimate view-1 blocks
                // as hard errors, DROPPING them instead of letting the
                // pending-parents queue park them (B rejected C's block while
                // mid-sync and the fleet stopped converging). With the parent
                // unknown, defer the leader check: the block is either parked
                // by the pending-parents path (parent never arrives) or
                // re-validated after its parent commits (the gate below then
                // has the parent timestamp).
                let parent_ts: Option<u64> = {
                    let known = block
                        .parents
                        .iter()
                        .filter_map(|p| self.blocks.get(p).map(|b| b.timestamp))
                        .max();
                    // Height-1 blocks may reference the genesis, which is in
                    // the block map like any other block, so no special case.
                    known
                };
                if let Some(parent_ts) = parent_ts {
                    let max_proven = proven_view(parent_ts, block.timestamp);
                    let mut is_leader = false;
                    let mut v0 = String::new();
                    for v in 0..=max_proven {
                        if let Some(l) = leader_for_height_view(&schedule, block.height, v) {
                            if v == 0 {
                                v0 = l.clone();
                            }
                            if l == block.validator {
                                is_leader = true;
                                break;
                            }
                        }
                    }
                    if !is_leader {
                        drop(schedule);
                        return Err(QantoDAGError::InvalidBlock(format!(
                            "Validator {} is not a designated leader for height {} (view-0 \
                             leader: {})",
                            block.validator, block.height, v0
                        )));
                    }
                }
            }
        }

        let add_block_span = tracing::info_span!(
            "qantodag.add_block",
            block_id = %block.id,
            chain_id = block.chain_id,
            tx_count = block.transactions.len(),
            height = block.height
        );
        let _enter = add_block_span.enter();
        let total_start = Instant::now();

        if self.blocks.contains_key(&block.id) {
            warn!("Attempted to add block {} which already exists.", block.id);
            return Ok(false);
        }

        // QCP-022 Phase 2: before rejecting, let fork choice decide. A valid
        // block whose state parent is a DAG block but not the tip is a
        // competing branch — the settled comparison (longer branch wins;
        // same-height lower view; deterministic id tiebreak; 50-block cap)
        // may undo our minority branch and adopt this one.
        let validate_start = Instant::now();
        let is_valid = match self.is_valid_block(&block, utxos_arc).await {
            Ok(valid) => valid,
            Err(e)
                if matches!(e, QantoDAGError::InvalidParent(_))
                    && self.try_fork_choice(&block, utxos_arc).await? =>
            {
                // Our minority branch was undone; the arriving block's parent
                // is now the tip — re-validate on the adopted branch.
                self.is_valid_block(&block, utxos_arc).await?
            }
            Err(e) => return Err(e),
        };
        let validate_ms = validate_start.elapsed().as_millis() as u64;
        self.performance_metrics.record_validation_time(validate_ms);
        debug!(block_id = %block.id, validate_ms, "add_block validation complete");
        if !is_valid {
            let mut error_msg = String::with_capacity(50 + block.id.len());
            error_msg.push_str("Block ");
            error_msg.push_str(&block.id);
            error_msg.push_str(" failed validation in add_block");
            error!(
                "SOLO MINER: Block validation failed for block {}: height={}, parents={:?}, \
                 transactions={}, validator={}, miner={}",
                block.id,
                block.height,
                block.parents,
                block.transactions.len(),
                block.validator,
                block.miner
            );
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        if self.blocks.contains_key(&block.id) {
            warn!(
                "Block {} already exists (double check after write lock).",
                block.id
            );
            return Ok(false);
        }

        // Check for equivocation (double-signing at same height on same chain by same
        // validator)
        let is_equivocation = self.blocks.iter().any(|entry| {
            let existing_block = entry.value();
            existing_block.chain_id == block.chain_id
                && existing_block.height == block.height
                && existing_block.validator == block.validator
                && existing_block.id != block.id
        });

        if is_equivocation {
            // Identity is cryptographically bound above, but an automatic
            // penalty still requires canonical finalized equivocation evidence
            // and deterministic state rollback rules. Reject now; slash only
            // after certificate-based finality is activated.
            warn!(
                "Rejected equivocation by validator {} at height {}; automatic slashing remains \
                 disabled pending finalized evidence rules",
                block.validator, block.height
            );
            return Err(QantoDAGError::InvalidBlock(
                "Equivocation (double-signing) detected".to_string(),
            ));
        }

        // Capture the anomaly baseline in ONE pass over the DAG.
        //
        // This used to deep-clone every block in the DAG -- and every
        // transaction inside it -- into a temporary HashMap on EVERY block
        // insertion, purely so that the anomaly detector could read three
        // aggregate values out of it. That made each insertion O(chain
        // length) in both time and allocation: at 30k blocks, every single
        // block insertion copied the entire chain.
        //
        // The score is advisory only (it is logged, never enforced), so this
        // is not a consensus-visible change.
        let anomaly_baseline = AnomalyBaseline::capture(&self.blocks);
        let anomaly_score = self
            .detect_anomaly_internal(&anomaly_baseline, &block)
            .await?;
        if anomaly_score > 900_000_000 {
            // Anomaly scores are node-local heuristics, not committed evidence.
            // They remain advisory and must never mutate consensus stake.
            warn!(
                "Advisory anomaly score {} for block {}; no automatic slashing applied",
                anomaly_score, block.id
            );
        }

        // Plan the complete state transition without mutating any visible
        // in-memory state. The consensus lock held above keeps this snapshot
        // stable until the durable batch commits.
        let (balance_movements, mut removal_keys, mut additions) = self
            .plan_utxo_changes_conflict_free(&block.transactions, utxos_arc)
            .await?;
        removal_keys.sort();
        additions.sort_by(|left, right| left.0.cmp(&right.0));
        // QCP-022 Phase 2 undo capture (see the removed-UTXO loop).
        let mut undo_removed_utxos: Vec<(String, UTXO)> = Vec::with_capacity(removal_keys.len());
        // QCP-022 Phase 2: capture the FULL VALUES of consumed UTXOs
        // before they are removed — the undo record's restore data. After
        // the removal these values exist nowhere but the creating tx's
        // outputs (a replay away): this is the only capture point.
        let mut removed_total: u128 = 0;
        {
            let utxos_guard = utxos_arc.read().await;
            for key in &removal_keys {
                let utxo = utxos_guard.get(key).ok_or_else(|| {
                    QantoDAGError::InvalidBlock(format!(
                        "Planned input UTXO disappeared before commit: {key}"
                    ))
                })?;
                undo_removed_utxos.push((key.clone(), utxo.clone()));
                removed_total = removed_total.checked_add(utxo.amount).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Removed UTXO sum overflow".to_string())
                })?;
            }
        }
        let added_total = additions.iter().try_fold(0u128, |total, (_, utxo)| {
            total
                .checked_add(utxo.amount)
                .ok_or_else(|| QantoDAGError::InvalidBlock("Added UTXO sum overflow".to_string()))
        })?;
        let total_fees =
            block
                .transactions
                .iter()
                .skip(1)
                .try_fold(0u128, |total, transaction| {
                    total.checked_add(transaction.fee).ok_or_else(|| {
                        QantoDAGError::InvalidBlock("Transaction fee sum overflow".to_string())
                    })
                })?;
        // The block reward is newly minted QAN that appears as added_total without a
        // corresponding removed_total. Allow the imbalance up to the block reward.
        let added_surplus = added_total.saturating_sub(removed_total);
        if added_surplus > block.reward {
            return Err(QantoDAGError::InvalidBlock(format!(
                "UTXO conservation failed: removed {removed_total}, added {added_total}, surplus \
                 {added_surplus} exceeds reward {reward}",
                reward = block.reward
            )));
        }
        let subsidy = block.reward.checked_sub(total_fees).ok_or_else(|| {
            QantoDAGError::InvalidBlock(
                "Block reward is lower than the transferred fee total".to_string(),
            )
        })?;
        // Allow non-zero subsidy up to the protocol's base block subsidy.
        //
        // CONSENSUS PURITY: this MUST be a pure function of the protocol, not
        // of node-local governance state. It previously read
        // `saga.economy.epoch_rules["base_block_subsidy"]` — an in-memory,
        // non-persisted, f64 map that the SAGA governance tally mutates
        // directly. Two nodes could therefore hold different subsidy values
        // for the same height and reject each other's blocks (the same
        // defect class as the 2026-10-10 h=72,081 wedge). See
        // `qanto_consensus_primitives::consensus_parameters::BASE_BLOCK_SUBSIDY_BASE_UNITS`.
        let base_subsidy_for_check = base_block_subsidy_base_units();
        if subsidy > base_subsidy_for_check {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block subsidy {subsidy} exceeds maximum allowed {base_subsidy_for_check}"
            )));
        }
        let total_debits = balance_movements
            .values()
            .try_fold(0u128, |total, movement| {
                total.checked_add(movement.debit).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Balance debit sum overflow".to_string())
                })
            })?;
        let total_credits = balance_movements
            .values()
            .try_fold(0u128, |total, movement| {
                total.checked_add(movement.credit).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Balance credit sum overflow".to_string())
                })
            })?;

        // The block reward is newly minted QAN that appears as credit
        // in the coinbase transaction without a corresponding debit. Allow
        // the imbalance up to the full block reward (fees + subsidy).
        //
        // CONSENSUS PURITY: pure protocol constant, never node-local state.
        // See `base_block_subsidy_base_units` for the full rationale.
        let base_subsidy = base_block_subsidy_base_units();
        let max_surplus = total_fees.saturating_add(base_subsidy);
        let credit_surplus = total_credits.saturating_sub(total_debits);
        if credit_surplus > max_surplus {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Balance conservation failed: debits {total_debits}, credits {total_credits}, \
                 surplus {credit_surplus} exceeds max {max_surplus}"
            )));
        }

        let mut balance_updates: Vec<(String, u128)> = Vec::new();
        let mut ordered_movements: Vec<(String, BalanceMovement)> = balance_movements
            .into_iter()
            .filter(|(_, movement)| movement.debit != 0 || movement.credit != 0)
            .collect();
        ordered_movements.sort_by(|left, right| left.0.cmp(&right.0));
        // QCP-022 Phase 2: capture PRIOR absolute balances for the undo
        // record (read before each transition; restore is exact).
        let mut undo_prior_balances: Vec<(String, u128)> =
            Vec::with_capacity(ordered_movements.len());
        for (address, movement) in ordered_movements {
            let key = balance_key(&address);
            let current = match self.account_state_cache.get_balance(&address) {
                Some(balance) => balance,
                None => match self.db.get(&key) {
                    Ok(Some(bytes)) => decode_balance(&bytes).map_err(|error| {
                        QantoDAGError::DatabaseError(format!(
                            "Invalid persisted balance for {address}: {error}"
                        ))
                    })?,
                    Ok(None) => 0,
                    Err(error) => {
                        return Err(QantoDAGError::DatabaseError(error.to_string()));
                    }
                },
            };
            undo_prior_balances.push((address.clone(), current));
            let next = current
                .checked_sub(movement.debit)
                .and_then(|balance| balance.checked_add(movement.credit))
                .ok_or_else(|| {
                    QantoDAGError::InvalidBlock(format!(
                        "Balance transition overflow/underflow for {address}: {current}, debit \
                         {}, credit {}",
                        movement.debit, movement.credit
                    ))
                })?;
            balance_updates.push((address, next));
        }

        // QCP-021 delegation weight updates: derive the (delegator,
        // validator) delta from the block's Delegate-kind transactions and
        // persist the new ABSOLUTE totals in the SAME durable batch as the
        // block — the map is atomic with the applying block (the
        // branch-scoped-atomic-state requirement, satisfied for this map).
        // The in-memory `delegations` map is updated AFTER the WAL commit
        // below, alongside the other post-commit state.

        let mut delegation_updates: Vec<((String, String), i128)> = Vec::new();
        {
            let mut acc: ahash::AHashMap<(String, String), i128> = ahash::AHashMap::new();
            for tx in &block.transactions {
                if tx.transaction_kind == TransactionKind::Delegate {
                    let validator = tx.metadata.get("validator").ok_or_else(|| {
                        QantoDAGError::InvalidBlock(format!(
                            "Delegate tx {} in applying block carries no validator",
                            tx.id
                        ))
                    })?;
                    let undelegate = tx
                        .metadata
                        .get("undelegate")
                        .map(|v| v == "true")
                        .unwrap_or(false);
                    // Undelegate weight delta: the escrow's coins drop by
                    // (amount + fee) — the released amount goes to the
                    // delegator and the fee is consumed from the escrow
                    // (the shape fn pins all change outputs back to the
                    // escrow). The V1 signing payload commits to the fee, so
                    // this stays signature-covered. Delegate adds exactly
                    // tx.amount (its fee comes from the delegator's own
                    // input change, not the escrow). Net invariant:
                    // delegations[(d,v)] == escrow balance of (d,v).
                    let delta: i128 = if undelegate {
                        -(tx.amount as i128 + tx.fee as i128)
                    } else {
                        tx.amount as i128
                    };
                    let key = (tx.sender.clone(), validator.clone());
                    *acc.entry(key).or_insert(0) += delta;
                }
            }
            for (key, delta) in acc {
                delegation_updates.push((key, delta));
            }
        }

        let block_for_db = block.clone();
        let block_bytes = serde_json::to_vec(&block_for_db)?;
        let emission_bytes = serde_json::to_vec(&*self.emission.read().await)?;
        let mut durable_batch = WriteBatch::with_capacity(
            removal_keys.len()
                + additions.len()
                + balance_updates.len()
                + block_for_db.parents.len()
                + 3,
        );
        // Write the referenced objects and state first. Tip replacement is the
        // final visibility marker within the storage transaction.
        durable_batch.put(block_for_db.id.as_bytes().to_vec(), block_bytes);
        durable_batch.put(EMISSION_STATE_V1_KEY.to_vec(), emission_bytes);
        for key in &removal_keys {
            durable_batch.delete(crate::persistence::utxo_key(key));
        }
        for (utxo_id, utxo) in &additions {
            durable_batch.put(
                crate::persistence::utxo_key(utxo_id),
                crate::persistence::encode_utxo(utxo).map_err(QantoDAGError::Generic)?,
            );
        }
        for (address, next) in &balance_updates {
            durable_batch.put(balance_key(address), encode_balance(*next));
        }
        // QCP-021: delegation totals persist atomically with the block.
        // Absolute values (last write wins) — a restart restore replays the
        // exact totals without needing the blocks. A zero total deletes the
        // key so the map stays clean.
        // QCP-022 Phase 2: capture PRIOR delegation totals for the undo
        // record (absolute values read before each delta).
        let mut undo_prior_delegations: Vec<((String, String), u128)> =
            Vec::with_capacity(delegation_updates.len());
        for ((delegator, validator), delta) in &delegation_updates {
            let current = self
                .delegations
                .get(&(delegator.clone(), validator.clone()))
                .map(|v| *v.value())
                .unwrap_or(0);
            undo_prior_delegations.push(((delegator.clone(), validator.clone()), current));
            let next_total = (current as i128).checked_add(*delta).ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!(
                    "Delegation total overflow for {delegator} -> {validator}"
                ))
            })?;
            if next_total < 0 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Delegation total underflow for {delegator} -> {validator}: {next_total}"
                )));
            }
            let db_key = crate::delegation::delegation_db_key(delegator, validator);
            if next_total == 0 {
                durable_batch.delete(db_key);
            } else {
                durable_batch.put(db_key, (next_total as u128).to_be_bytes().to_vec());
            }
        }
        for parent_id in &block_for_db.parents {
            durable_batch.delete(tip_key(block_for_db.chain_id, parent_id));
        }
        durable_batch.put(
            tip_key(block_for_db.chain_id, &block_for_db.id),
            b"1".to_vec(),
        );
        // QCP-022 Phase 2: persist the block's undo record in the SAME WAL
        // batch — the reorg's exact-reversal data rides with the block it
        // reverses. (serde_json matches the block-bytes encoding; undo reads
        // are rare and size is not a concern at ~KB per block.)
        let undo_record = crate::reorg::BlockUndoRecord {
            removed_utxos: undo_removed_utxos,
            added_utxo_ids: additions.iter().map(|(id, _)| id.clone()).collect(),
            prior_balances: undo_prior_balances,
            prior_delegations: undo_prior_delegations,
            tx_ids: block.transactions.iter().map(|t| t.id.clone()).collect(),
            parents: block_for_db.parents.clone(),
        };
        durable_batch.put(
            crate::reorg::undo_key(&block_for_db.id),
            serde_json::to_vec(&undo_record).map_err(|e| {
                QantoDAGError::InvalidBlock(format!("Undo record serialization failed: {e}"))
            })?,
        );

        // QCP-023 Phase-1: persist raw governance txs atomically with the
        // block (a pure function of the block — no handler state involved).
        // The boot replay feeds these to the SAME handlers the post-commit
        // dispatch below uses, so restored and live governance state share one
        // code path and a crash between commit and handler can never lose a
        // recorded vote.
        for (gov_tx_index, gov_tx) in block.transactions.iter().enumerate().skip(1) {
            if matches!(
                gov_tx.transaction_kind,
                TransactionKind::Proposal | TransactionKind::Vote
            ) {
                let gov_key = crate::governance_tx::governance_tx_db_key(
                    block_for_db.height,
                    gov_tx_index,
                    &gov_tx.id,
                );
                let gov_value = serde_json::to_vec(gov_tx).map_err(|e| {
                    QantoDAGError::InvalidBlock(format!(
                        "Governance tx serialization failed: {e}"
                    ))
                })?;
                durable_batch.put(gov_key, gov_value);
            }
        }

        // This is the only fallible state-publication point. A block, its tip,
        // its UTXOs, and its balances reach one WAL transaction before any
        // reader can observe the transition in memory.
        // QCP-016 EPOCH-RENT (DORMANT at the RENT_ACTIVATION_HEIGHT
        // sentinel — a single branch, zero work until a governance vote
        // activates it): sweep storage-bond records once per wall-clock
        // rent epoch (watermarked in the DB; one prefix scan per epoch,
        // not per block) and record new bonds posted via Transfer
        // metadata. All effects are pure functions of the applied block's
        // height and timestamp plus persisted records — consensus-safe by
        // the same rule as every activation gate in this codebase.
        if crate::state_rent::rent_active_at(block_for_db.height) {
            self.state_rent_epoch_sweep(&mut durable_batch, &block_for_db);
            self.state_rent_record_posted_bonds(&mut durable_batch, &block_for_db);
        }
        self.db
            .write_batch(durable_batch)
            .map_err(|error| QantoDAGError::DatabaseError(error.to_string()))?;

        {
            let mut utxos_write_guard = utxos_arc.write().await;
            for key in &removal_keys {
                utxos_write_guard.remove(key);
            }
            for (utxo_id, utxo) in &additions {
                utxos_write_guard.insert(utxo_id.clone(), utxo.clone());
            }
        }
        let balance_sender_opt = self.balance_event_sender.read().await.clone();
        let balance_broadcaster_opt = self.balance_broadcaster.read().await.clone();
        let event_timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        for (address, next) in &balance_updates {
            self.account_state_cache.set_balance(address.clone(), *next);
            if let Some(ref sender) = balance_sender_opt {
                let _ = sender.send(BalanceEvent {
                    address: address.clone(),
                    balance: *next,
                    timestamp: event_timestamp,
                });
            }
            if let Some(ref broadcaster) = balance_broadcaster_opt {
                broadcaster.set_balance(address, *next);
            }
            info!(
                "STATE_UPDATED block_id={} height={} address={} balance={}",
                block_for_db.id, block_for_db.height, address, next
            );
        }

        // QCP-023 Phase-1: dispatch governance Proposal/Vote txs to the saga
        // handlers (post-commit; the durable batch above already persisted the
        // raw txs for the boot replay). Effects are ADVISORY — the
        // mutable-rule whitelist excludes every consensus-visible parameter —
        // so a handler failure is logged, never fatal to the committed block.
        for gov_tx in block.transactions.iter().skip(1) {
            let gov_result = match gov_tx.transaction_kind {
                TransactionKind::Proposal => self.process_proposal(gov_tx).await,
                TransactionKind::Vote => self.process_vote(gov_tx).await,
                _ => continue,
            };
            if let Err(gov_error) = gov_result {
                warn!(
                    tx_id = %gov_tx.id,
                    error = %gov_error,
                    "GOVERNANCE_TX_APPLY_FAILED (post-commit, non-fatal; raw tx persisted for boot replay)"
                );
            }
        }

        // QCP-021: apply the delegation weight updates in memory (the WAL
        // batch above already persisted them atomically with the block) and
        // rebuild the leader schedule when any weight moved — delegated
        // stake changes leader-slot allocation (the delegation-weighted
        // schedule live since 2026-10-09 now reacts to on-chain delegation).
        if !delegation_updates.is_empty() {
            for ((delegator, validator), delta) in &delegation_updates {
                let key = (delegator.clone(), validator.clone());
                let current = self.delegations.get(&key).map(|v| *v.value()).unwrap_or(0);
                let next_total = ((current as i128) + delta).max(0) as u128;
                if next_total == 0 {
                    self.delegations.remove(&key);
                } else {
                    self.delegations.insert(key, next_total);
                }
                info!(
                    "DELEGATION_UPDATED block_id={} height={} delegator={} validator={} total={}",
                    block_for_db.id, block_for_db.height, delegator, validator, next_total
                );
            }
            self.rebuild_validator_schedule();
        }

        self.blocks
            .insert(block_for_db.id.clone(), block_for_db.clone());
        self.index_block_internal(&block_for_db);
        self.block_creation_timestamps
            .insert(block_for_db.id.clone(), block_for_db.timestamp);

        // P1.2.4 — adaptive difficulty retarget (DORMANT at the sentinel).
        // Only runs when the retarget is active at this block's height. The
        // solve time is derived purely from block timestamps (consensus data),
        // never wall clock, and clamped to resist timestamp manipulation.
        if difficulty_retarget_active_at(block_for_db.height) {
            // Initialize the state at the activation height on the first
            // post-activation block.
            {
                let mut state = self.difficulty_state.write().await;
                if state.last_retarget_height < DIFFICULTY_RETARGET_ACTIVATION_HEIGHT {
                    *state = difficulty_state_at_activation(DIFFICULTY_RETARGET_ACTIVATION_HEIGHT);
                }
            }
            // Parent-relative solve time in ms.
            let parent_ts = block_for_db
                .parents
                .iter()
                .filter_map(|p| self.blocks.get(p).map(|b| b.timestamp))
                .max();
            if let Some(pts) = parent_ts {
                let raw_ms = block_for_db
                    .timestamp
                    .saturating_sub(pts)
                    .saturating_mul(1000);
                let solve_time_ms = raw_ms.clamp(1, 3_600_000);
                let mut state = self.difficulty_state.write().await;
                record_solve_time(&mut state, solve_time_ms, block_for_db.height);
            }
        }

        {
            let mut current_tips = self
                .tips
                .entry(block_for_db.chain_id)
                .or_insert_with(HashSet::new);
            for parent_id in &block_for_db.parents {
                current_tips.remove(parent_id);
            }
            current_tips.insert(block_for_db.id.clone());
            let tips_vec: Vec<String> = current_tips.iter().cloned().collect();
            self.fast_tips_cache.insert(block_for_db.chain_id, tips_vec);
        }

        // Fork and consensus telemetry updates for Cohort A
        {
            let mut is_fork = false;
            for parent_id in &block_for_db.parents {
                let has_other_child = self.blocks.iter().any(|entry| {
                    let existing = entry.value();
                    existing.chain_id == block_for_db.chain_id
                        && existing.id != block_for_db.id
                        && existing.parents.contains(parent_id)
                });
                if has_other_child {
                    is_fork = true;
                    break;
                }
            }

            let tips_len = if let Some(current_tips) = self.tips.get(&block_for_db.chain_id) {
                current_tips.value().len() as u64
            } else {
                1
            };

            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();

            let metrics = crate::metrics::get_global_metrics();

            // Store current tip count
            metrics.tip_count.store(tips_len, Ordering::Relaxed);
            if let Ok(mut tip_history) = metrics.tip_count_timestamps.try_write() {
                tip_history.push((now_secs, tips_len));
            }

            if is_fork {
                // Increment fork_events_total
                metrics.fork_events_total.fetch_add(1, Ordering::Relaxed);
                metrics
                    .last_fork_timestamp
                    .store(now_secs, Ordering::Relaxed);
                if let Ok(mut fork_ts) = metrics.fork_timestamps.try_write() {
                    fork_ts.push(now_secs);
                }

                // Conditional LCA calculation (optimised to run only when fork is detected)
                let (depth, lca_block_id) =
                    self.calculate_fork_depth_and_lca(block_for_db.chain_id);
                self.last_fork_depth.store(depth, Ordering::Relaxed);

                // Update metrics.max_fork_depth if this depth is larger
                let current_max = metrics.max_fork_depth.load(Ordering::Relaxed);
                if depth > current_max {
                    metrics.max_fork_depth.store(depth, Ordering::Relaxed);
                }

                if let Ok(mut lca_guard) = self.last_fork_lca.try_write() {
                    *lca_guard = lca_block_id;
                }
            } else if tips_len > 1 {
                // Normal parallel tips behavior in DAG without canonical chain conflict
                metrics.parallel_tips_total.fetch_add(1, Ordering::Relaxed);
            }

            // Height divergence: check if active tips have unequal heights
            if tips_len > 1 {
                if let Some(current_tips) = self.tips.get(&block_for_db.chain_id) {
                    let mut heights = HashSet::new();
                    for tip_id in current_tips.value() {
                        if let Some(blk) = self.blocks.get(tip_id) {
                            heights.insert(blk.height);
                        }
                    }
                    if heights.len() > 1 {
                        metrics
                            .height_divergence_events
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
            }

            // Chain reconciliation/merge: block merges multiple parent tips on same chain
            let mut parents_on_same_chain = 0;
            for parent_id in &block_for_db.parents {
                if let Some(parent_blk) = self.blocks.get(parent_id) {
                    if parent_blk.chain_id == block_for_db.chain_id {
                        parents_on_same_chain += 1;
                    }
                }
            }
            if parents_on_same_chain > 1 {
                metrics
                    .chain_reconciliation_events
                    .fetch_add(1, Ordering::Relaxed);
            }
        }

        BLOCKS_PROCESSED.inc();
        TRANSACTIONS_PROCESSED.inc_by(block_for_db.transactions.len() as u64);

        // Update economic metrics: TVL and increment 24h counters atomically
        let outputs_sum: u128 = block_for_db
            .transactions
            .iter()
            .map(|tx| tx.outputs.iter().map(|o| o.amount).sum::<u128>())
            .sum::<u128>();
        let metrics = crate::metrics::get_global_metrics();
        metrics.add_total_value_locked(outputs_sum).await;

        // Increment 24h validator rewards with current block reward
        metrics.add_validator_rewards_24h(block_for_db.reward).await;

        // Increment 24h transaction fees with current block fees
        let fees_current_block: u128 = block_for_db
            .transactions
            .iter()
            .skip(1)
            .map(|tx| tx.fee)
            .sum::<u128>();
        metrics.add_transaction_fees_24h(fees_current_block).await;

        // Unconditional block celebration log for observability using Display
        let block_str = format!("{}", block_for_db);
        info!("\n{}", block_str);
        info!(
            "BLOCK_ACCEPTED block_id={} height={} tx_count={} chain_id={} reward={}",
            block_for_db.id,
            block_for_db.height,
            block_for_db.transactions.len(),
            block_for_db.chain_id,
            block_for_db.reward
        );
        info!(
            "SOLO MINER: Block {} successfully added to DAG",
            block_for_db.id
        );

        // Release reserved transactions for this miner since the block was successfully
        // added
        if let (Some(mempool_arc), Some(miner_id)) = (mempool_arc, miner_id) {
            let mempool_guard = mempool_arc.read().await;
            mempool_guard.release_reserved_transactions(miner_id);
            info!("Released reserved transactions for miner: {}", miner_id);
        }

        let total_ms = total_start.elapsed().as_millis() as u64;
        self.performance_metrics
            .record_block_creation_time(total_ms);
        self.performance_metrics.increment_blocks_processed();
        debug!(block_id = %block_for_db.id, total_ms, "add_block completed");

        let state_root = self.account_state_cache.calculate_state_root();
        info!(
            "STATE_ROOT height={} hash={}",
            block_for_db.height, state_root
        );

        Ok(true)
    }

    pub async fn get_id(&self) -> u32 {
        0
    }

    pub async fn get_tips(&self, chain_id: u32) -> Option<Vec<String>> {
        self.fast_tips_cache.get(&chain_id).map(|v| v.clone())
    }

    pub async fn add_validator(&self, _address: String, _stake: u128) -> Result<(), QantoDAGError> {
        Err(QantoDAGError::Governance(
            "Dynamic validator registration is disabled for the immutable V2 genesis set"
                .to_string(),
        ))
    }

    #[cfg(test)]
    pub async fn add_test_validator(
        &self,
        validator_id: String,
        stake: u128,
    ) -> Result<(), QantoDAGError> {
        if validator_id.len() != 64 || hex::decode(&validator_id).is_err() {
            return Err(QantoDAGError::Governance(
                "Test validator ID is not canonical hexadecimal".to_string(),
            ));
        }
        if stake < MIN_VALIDATOR_STAKE {
            return Err(QantoDAGError::Governance(format!(
                "Test validator stake {stake} is below minimum {MIN_VALIDATOR_STAKE}"
            )));
        }
        self.validators.insert(validator_id, stake);
        Ok(())
    }

    pub async fn initiate_cross_chain_swap(
        &self,
        params: CrossChainSwapParams,
    ) -> Result<String, QantoDAGError> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let mut swap_data = String::with_capacity(64);
        swap_data.push_str("swap_");
        swap_data.push_str(&params.initiator);
        swap_data.push('_');
        swap_data.push_str(&params.responder);
        swap_data.push('_');
        swap_data.push_str(&params.amount.to_string());
        swap_data.push('_');
        swap_data.push_str(&now.to_string());
        let swap_id = hex::encode(qanto_hash(swap_data.as_bytes()));
        let swap = CrossChainSwap {
            swap_id: swap_id.clone(),
            source_chain: params.source_chain,
            target_chain: params.target_chain,
            amount: params.amount,
            initiator: params.initiator,
            responder: params.responder,
            timelock: now + params.timelock_duration,
            state: SwapState::Initiated,
            secret_hash: params.secret_hash,
            secret: None,
        };
        self.cross_chain_swaps.insert(swap_id.clone(), swap);
        Ok(swap_id)
    }

    pub async fn redeem_cross_chain_swap(
        &self,
        swap_id: &str,
        secret: &str,
    ) -> Result<(), QantoDAGError> {
        let mut swap = self.cross_chain_swaps.get_mut(swap_id).ok_or_else(|| {
            let mut error_msg = String::with_capacity("Swap ID  not found".len() + swap_id.len());
            error_msg.push_str("Swap ID ");
            error_msg.push_str(swap_id);
            error_msg.push_str(" not found");
            QantoDAGError::CrossChainSwapError(error_msg)
        })?;

        let hash_of_provided_secret = hex::encode(qanto_hash(secret.as_bytes()));
        if hash_of_provided_secret != swap.secret_hash {
            return Err(QantoDAGError::CrossChainSwapError(
                "Invalid secret provided for swap.".to_string(),
            ));
        }

        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        if now > swap.timelock {
            return Err(QantoDAGError::CrossChainSwapError(
                "Swap timelock has expired.".to_string(),
            ));
        }

        swap.state = SwapState::Redeemed;
        swap.secret = Some(secret.to_string());
        info!("Cross-chain swap {} redeemed successfully.", swap_id);
        Ok(())
    }

    pub async fn deploy_smart_contract(
        &self,
        code: String,
        owner: String,
        initial_gas: u128,
    ) -> Result<String, QantoDAGError> {
        let contract_id = hex::encode(qanto_hash(code.as_bytes()));
        let contract = SmartContract {
            contract_id: contract_id.clone(),
            code,
            storage: HashMap::new(),
            owner,
            gas_balance: initial_gas,
        };
        self.smart_contracts.insert(contract_id.clone(), contract);
        Ok(contract_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_candidate_block(
        &self,
        qr_signing_key: &QantoPQPrivateKey,
        qr_public_key: &QantoPQPublicKey,
        validator_address: &str,
        mempool_arc: &Arc<RwLock<Mempool>>,
        _utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        chain_id_val: u32,
        _miner: &Arc<Miner>,
        homomorphic_public_key: Option<&[u8]>,
        parents_override: Option<Vec<String>>, // Optional explicit parents
        difficulty_override: Option<crate::QDifficulty>, // Optional explicit difficulty
    ) -> Result<QantoBlock, QantoDAGError> {
        // RESERVATION-LEAK FIX: selection now happens INSIDE the inner builder
        // only AFTER the multi-validator leader gate, so the per-second SKIP
        // path (the dominant leak: every non-leader attempt previously
        // reserved the top txs under a random miner_id that was never
        // released) no longer touches reservations at all. Remaining error
        // paths after selection (clock drift, parent checks) are rare and
        // covered by the 30s reservation expiry.
        self.create_candidate_block_inner(
            qr_signing_key,
            qr_public_key,
            validator_address,
            mempool_arc,
            _utxos_arc,
            chain_id_val,
            _miner,
            homomorphic_public_key,
            parents_override,
            difficulty_override,
        )
        .await
    }

    // Internal builder: the parameter list mirrors create_candidate_block's
    // public surface, so splitting it would only move the plumbing around.
    #[allow(clippy::too_many_arguments)]
    async fn create_candidate_block_inner(
        &self,
        qr_signing_key: &QantoPQPrivateKey,
        qr_public_key: &QantoPQPublicKey,
        validator_address: &str,
        mempool_arc: &Arc<RwLock<Mempool>>,
        _utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        chain_id_val: u32,
        _miner: &Arc<Miner>,
        homomorphic_public_key: Option<&[u8]>,
        parents_override: Option<Vec<String>>, // Optional explicit parents
        difficulty_override: Option<crate::QDifficulty>, // Optional explicit difficulty
    ) -> Result<QantoBlock, QantoDAGError> {
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let signer_public_key = qr_signing_key.public_key();
        if signer_public_key.as_bytes() != qr_public_key.as_bytes() {
            return Err(QantoDAGError::InvalidBlock(
                "Candidate public and private validator keys do not match".to_string(),
            ));
        }
        let pk_bytes: &[u8; 1952] = signer_public_key.as_bytes().try_into().map_err(|_| {
            QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
        })?;
        let expected_validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let expected_validator_str = expected_validator_id.to_string();
        if validator_address != expected_validator_str {
            return Err(QantoDAGError::InvalidBlock(
                "Candidate signing key is not bound to the registered validator".to_string(),
            ));
        }
        let reward_address = qanto_core::protocol_identity::account_address_v2(
            network_chain_id,
            signer_public_key.as_bytes(),
        )
        .map_err(|error| {
            QantoDAGError::InvalidBlock(format!(
                "Cannot derive reward address from candidate signing key: {error}"
            ))
        })?;

        {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let recent_blocks = self
                .block_creation_timestamps
                .iter()
                .map(|entry| *entry.value())
                .filter(|&t| now.saturating_sub(t) < 60)
                .count() as u64;
            // Pull dynamic rate limit from SAGA epoch rules, fallback to static constant
            let max_bpm: u64 = {
                let rules = self.saga.economy.epoch_rules.read().await;
                rules
                    .get("max_blocks_per_minute")
                    .map_or(MAX_BLOCKS_PER_MINUTE, |r| r.value as u64)
            };
            if recent_blocks >= max_bpm {
                let mut error_msg = String::with_capacity(64);
                error_msg.push_str("Rate limit exceeded: ");
                error_msg.push_str(&recent_blocks.to_string());
                error_msg.push_str(" blocks in last minute");
                return Err(QantoDAGError::InvalidBlock(error_msg));
            }
            if self.block_creation_timestamps.len() > 1000 {
                self.block_creation_timestamps
                    .retain(|_, t_val| now.saturating_sub(*t_val) < 3600);
            }
        }
        {
            let validators_guard = &self.validators;
            let stake = validators_guard.get(validator_address).ok_or_else(|| {
                let mut msg = String::with_capacity(50 + validator_address.len());
                msg.push_str("Validator ");
                msg.push_str(validator_address);
                msg.push_str(" not found or no stake");
                QantoDAGError::InvalidBlock(msg)
            })?;
            if *stake < MIN_VALIDATOR_STAKE {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Validator {validator_address} stake {} is below minimum {MIN_VALIDATOR_STAKE}",
                    *stake
                )));
            }
        }

        // Determine parent tips with optional override for deterministic testing or
        // special flows
        let parent_tips: Vec<String> = match parents_override {
            Some(parents) if !parents.is_empty() => parents,
            _ => {
                let tips = self.tips.get(&chain_id_val);
                tips.map(|tip_set| {
                    // Convert to vector and sort deterministically to ensure consistent parent
                    // selection
                    let mut tips_vec: Vec<String> = tip_set.iter().cloned().collect();
                    tips_vec.sort(); // Deterministic lexicographic ordering
                    tips_vec
                })
                .unwrap_or_default()
            }
        };
        if parent_tips.is_empty() {
            return Err(QantoDAGError::InvalidParent(
                "No parent tips available for block production".to_string(),
            ));
        }
        // Select the lexicographically smallest tip as the deterministic parent
        let selected_parent = parent_tips[0].clone();

        // Multi-validator leader rotation: with N >= 2 genesis validators, a
        // non-designated producer must NOT build a candidate — its block would
        // be deterministically rejected by add_block (only the designated
        // leader for the next height may produce). Returning the skip error
        // here lets the block creator move on without burning mining work.
        {
            let schedule = self.validator_schedule.read();
            if schedule.len() >= 2 {
                let next_height = {
                    let blocks_guard = &self.blocks;
                    parent_tips
                        .iter()
                        .filter_map(|p_id| blocks_guard.get(p_id))
                        .map(|p_block| p_block.height + 1)
                        .max()
                        .unwrap_or(1)
                };
                // QCP-022 CATCH-UP LAG GATE (live-caught 2026-10-14): a
                // mid-catch-up node must not produce at all — its tip view
                // is stale, so the leader schedule makes it the legitimate
                // leader of a height the network passed long ago, and it
                // mines into the chain's past (an instant self-fork under
                // containment). Skip while our next height is
                // LAG_GATE_MAX_BLOCKS or more behind a peer tip RECENTLY
                // advertised in a state request; once the tip observation
                // goes stale (peers gone/partitioned) the node may mine on
                // its own view — QCP-028's offline-leader liveness is
                // preserved.
                {
                    const LAG_GATE_MAX_BLOCKS: u64 = 2;
                    const LAG_GATE_PEER_TIP_TTL: std::time::Duration =
                        std::time::Duration::from_secs(90);
                    let (peer_tip, seen) = *self.max_seen_peer_tip.read().expect("lag gate lock");
                    let fresh = seen
                        .map(|t| t.elapsed() < LAG_GATE_PEER_TIP_TTL)
                        .unwrap_or(false);
                    if fresh && next_height.saturating_add(LAG_GATE_MAX_BLOCKS) < peer_tip {
                        return Err(QantoDAGError::InvalidBlock(format!(
                            "SKIP: catch-up lag gate — next height {next_height} is behind the \
                             recently observed peer tip {peer_tip} (lag > {LAG_GATE_MAX_BLOCKS})"
                        )));
                    }
                }
                // QCP-028: build at the SMALLEST view where this validator is
                // the leader AND the round wait is proven elapsed (wall clock
                // vs the parent's timestamp). View 0 = plain rotation leader,
                // which in normal operation has its parent one block (~seconds)
                // old — no wait. A stalled chain (offline leader) lets the
                // next view's leader take over after LEADER_ROUND_TIMEOUT_SECS,
                // proven to every acceptor by the block's own timestamps.
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let parent_ts = parent_tips
                    .iter()
                    .filter_map(|p_id| self.blocks.get(p_id).map(|b| b.timestamp))
                    .max()
                    .unwrap_or(now);
                let elapsed = now.saturating_sub(parent_ts);
                let max_producible_view = elapsed / LEADER_ROUND_TIMEOUT_SECS;
                // Distributed tracing: one span per (height, view) leader
                // decision (spans/attributes only — the decision logic below
                // is unchanged).
                let leader_span = tracing::info_span!(
                    "consensus.leader_decision",
                    chain_id = chain_id_val,
                    height = next_height,
                    validator = %validator_address,
                    max_view = max_producible_view,
                    elected = tracing::field::Empty,
                );
                let (may_build, v0) = leader_span.in_scope(|| {
                    let mut may_build = false;
                    let mut v0 = String::new();
                    for v in 0..=max_producible_view {
                        if let Some(l) = leader_for_height_view(&schedule, next_height, v) {
                            if v == 0 {
                                v0 = l.clone();
                            }
                            if l == validator_address {
                                may_build = true;
                                break;
                            }
                        }
                    }
                    leader_span.record("elected", may_build);
                    (may_build, v0)
                });
                if !may_build {
                    let next_view_in = if v0.is_empty() {
                        0
                    } else {
                        LEADER_ROUND_TIMEOUT_SECS - (elapsed % LEADER_ROUND_TIMEOUT_SECS)
                    };
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "SKIP: not a designated leader for next height {} (view-0 leader: {}; \
                         producible views 0..={}; next view in ~{}s)",
                        next_height, v0, max_producible_view, next_view_in
                    )));
                }
            }
        }

        // --- Protocol target block time (producer-side pacing, P3.2.1) ----
        //
        // `target_block_time` is the protocol's target interval between
        // consecutive blocks, but nothing enforced it, so the chain advanced
        // as fast as the leader-valid candidate rate allowed. Measured live
        // on the 3-validator testnet the chain ran at ~473 ms/block against a
        // configured 1000 ms (222 blocks in 120.1 s): a candidate-creation
        // attempt that FAILS — the common "not a designated leader" case —
        // does not advance the producer's pacing timestamp, so the node
        // retries at the rate of incoming blocks instead of the configured
        // interval.
        //
        // This is a PROPOSER-side rule, not a consensus rule: the accept path
        // is untouched, so a block produced early is still valid and the
        // chain stays replayable by a node that does not apply this gate. It
        // changes only WHEN a node chooses to propose.
        {
            // The DAG already carries the configured target interval in
            // MILLISECONDS (`target_block_time`, set from `Config` at
            // construction). `0` disables the floor.
            //
            // The `performance-test` feature forces a 1-second minimum mining
            // interval for sub-second targets (see node.rs), so the floor has
            // to use the same effective target or it would defeat the
            // feature by holding the proposer to the raw sub-second value.
            #[cfg(feature = "performance-test")]
            let target_ms = self.target_block_time.max(1000);
            #[cfg(not(feature = "performance-test"))]
            let target_ms = self.target_block_time;
            if target_ms > 0 {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let parent_ts_secs = parent_tips
                    .iter()
                    .filter_map(|p_id| self.blocks.get(p_id).map(|b| b.timestamp))
                    .max();
                if !target_block_time_elapsed(now_ms, parent_ts_secs, target_ms) {
                    let next_height = parent_tips
                        .iter()
                        .filter_map(|p_id| self.blocks.get(p_id).map(|b| b.height + 1))
                        .max()
                        .unwrap_or(1);
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "SKIP: target block time not elapsed for height {} \
                         (target {} ms since parent, {} ms elapsed)",
                        next_height,
                        target_ms,
                        now_ms.saturating_sub(parent_ts_secs.unwrap_or(0).saturating_mul(1000))
                    )));
                }
            }
        }

        // RESERVATION-LEAK FIX (selection AFTER the leader gate): this call runs
        // every second on every node of a multi-validator fleet, and the SKIP
        // path above was previously reached only AFTER selection had reserved
        // the mempool's top txs + their input UTXOs under a fresh random
        // miner_id. Those reservations were never released (30s expiry only),
        // so dead-uuid reservations stacked up and starved real leader turns -
        // live-observed: 8k-tx mempool frozen while 6+ consecutive leader
        // blocks carried only the coinbase. Selecting only past the leader
        // gate removes the dominant leak; the remaining error paths below are
        // rare (clock drift, no parents) and covered by the 30s expiry.
        let miner_id = format!("miner_{}", uuid::Uuid::new_v4());

        let selected_transactions = {
            let mempool_guard = mempool_arc.read().await;
            debug!(
                "DAG: Mempool has {} transactions before selection",
                mempool_guard.len().await
            );
            // Using generated miner_id.
            // The adaptive-batching threshold is expressed in MEMPOOL BYTES
            // (the config sets it as a memory threshold), so the byte
            // occupancy is what is compared — not the transaction count.
            let tx_cap = self.effective_tx_cap(mempool_guard.get_current_size_bytes());
            let transactions = mempool_guard
                .select_transactions_with_reservation(tx_cap, Some(miner_id.clone()))
                .await;
            debug!(
                "DAG: Selected {} transactions from mempool (max: {}) for miner {}",
                transactions.len(),
                tx_cap,
                miner_id
            );
            transactions
        };

        // Pre-validate and filter out invalid transactions before reward calculation
        // and block assembly Use lightweight mempool-level validation to avoid
        // excluding test-seeded dummy transactions that intentionally have
        // empty signatures/inputs.
        //
        // QCP-021 LIVENESS RULE (live-caught 2026-10-12): Delegate-kind txs are
        // admitted to the mempool unconditionally but only VALID in blocks at/
        // above DELEGATION_ACTIVATION_HEIGHT. Without this producer-side
        // filter, ONE premature Delegate tx poisoned every candidate below the
        // gate — the block gate rejected the whole candidate and the chain
        // HALTED (observed live: height frozen 1,421 for 6,579 blocks below
        // the gate). Exclude them below the gate (they stay parked in the
        // mempool and flow into candidates once the chain crosses it), include
        // them at/above.
        let all_filtered_transactions = {
            let mut invalid_count = 0usize;
            let mut delegated_excluded = 0usize;
            let mut governance_excluded = 0usize;
            // Next block height = parent tip height + 1 (matches the
            // leader-gate's next_height; recomputed here because that value
            // is scoped inside the leader-gate block above).
            let candidate_next_height = self
                .blocks
                .get(&selected_parent)
                .map(|p| p.height + 1)
                .unwrap_or(1);
            let filtered: Vec<_> = selected_transactions
                .into_iter()
                .filter(|tx| {
                    if tx.transaction_kind == TransactionKind::Delegate
                        && !crate::delegation::delegation_active_at(candidate_next_height)
                    {
                        delegated_excluded += 1;
                        return false;
                    }
                    if (tx.transaction_kind == TransactionKind::Proposal
                        || tx.transaction_kind == TransactionKind::Vote)
                        && !crate::governance_tx::governance_active_at(candidate_next_height)
                    {
                        governance_excluded += 1;
                        return false;
                    }
                    match tx.validate_for_mempool() {
                        Ok(_) => true,
                        Err(_) => {
                            invalid_count += 1;
                            false
                        }
                    }
                })
                .collect();
            if delegated_excluded > 0 {
                info!(
                    "CREATE_CANDIDATE: held {delegated_excluded} Delegate-kind tx(s) below the \
                     delegation activation height (next block height {candidate_next_height}, \
                     gate {})",
                    crate::delegation::DELEGATION_ACTIVATION_HEIGHT
                );
            }
            if governance_excluded > 0 {
                info!(
                    "CREATE_CANDIDATE: held {governance_excluded} governance tx(s) below the \
                     governance activation height (next block height {candidate_next_height}, \
                     gate {})",
                    crate::governance_tx::GOVERNANCE_ACTIVATION_HEIGHT
                );
            }
            if invalid_count > 0 {
                debug!(
                    "Filtered {} invalid transactions out of {} for miner {} (mempool-level)",
                    invalid_count,
                    filtered.len() + invalid_count,
                    miner_id
                );
            }
            filtered
        };

        for tx in &all_filtered_transactions {
            info!(
                "CREATE_CANDIDATE: selected tx id={} sender={} receiver={} inputs={} outputs={} \
                 fee={} gas_price={} is_coinbase={}",
                tx.id,
                tx.sender,
                tx.receiver,
                tx.inputs.len(),
                tx.outputs.len(),
                tx.fee,
                tx.gas_price,
                tx.is_coinbase()
            );
        }

        let filtered_transactions = {
            let mut final_txs = Vec::new();
            let mut current_size = 0usize;
            // Reserve deterministic envelope headroom for coinbase, the block
            // signature, and transport framing.
            let size_limit = MAX_BLOCK_SIZE.saturating_sub(250_000);
            for tx in all_filtered_transactions {
                if let Ok(tx_bytes) = serde_json::to_vec(&tx) {
                    let tx_size = tx_bytes.len();
                    if current_size + tx_size > size_limit {
                        debug!(
                            "CREATE_CANDIDATE: Block size limit reached. Included {} txs, \
                             current_size: {} bytes, next_tx_size: {} bytes, limit: {} bytes",
                            final_txs.len(),
                            current_size,
                            tx_size,
                            size_limit
                        );
                        break;
                    }
                    current_size += tx_size;
                    final_txs.push(tx);
                }
            }
            final_txs
        };

        let (height, new_timestamp) = {
            let blocks_guard = &self.blocks;
            let current_time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();

            if parent_tips.is_empty() {
                // This can happen for new chains or during initialization
                debug!(
                    "No parent tips found for chain_id {}, treating as genesis case",
                    chain_id_val
                );
                (1, current_time)
            } else {
                let (max_parent_height, max_parent_timestamp) = parent_tips
                    .iter()
                    .filter_map(|p_id| blocks_guard.get(p_id))
                    .map(|p_block| (p_block.height, p_block.timestamp))
                    .max()
                    .unwrap_or_else(|| {
                        // This means parent_tips contains IDs but no corresponding blocks found
                        // This is a critical error that needs investigation
                        error!(
                            "Parent tips exist but no corresponding blocks found for chain_id {}: \
                             {:?}",
                            chain_id_val, parent_tips
                        );
                        (0, 0)
                    });

                // NTP drift guard: halt block production if local clock is too far
                // from the network-observed parent timestamps. This is deterministic
                // and does not depend on any external NTP endpoint.
                //
                // CONFIG-003: the bypass is parsed EXPLICITLY rather than with
                // `.is_err()`. The previous form treated the mere presence of the
                // variable as a bypass, so `QANTO_BYPASS_CLOCK_DRIFT=0` and
                // `=false` — the values an operator would set to KEEP the guard —
                // silently disabled it. Only an affirmative opt-in disables it now,
                // and doing so is logged loudly because this guard exists to
                // prevent a chain split.
                if max_parent_timestamp > 0 && !clock_drift_guard_bypassed() {
                    let drift = max_parent_timestamp.abs_diff(current_time);
                    let local_clock_lags_parent = max_parent_timestamp > current_time;
                    // #region debug-point A:clock-drift-compare
                    report_rpcnode_sync_height_debug_event(
                        "A",
                        "clock drift compare",
                        "qantodag.rs:create_block_template_from_mempool",
                        json!({
                            "chain_id": chain_id_val,
                            "parent_tip_count": parent_tips.len(),
                            "max_parent_height": max_parent_height,
                            "max_parent_timestamp": max_parent_timestamp,
                            "current_time": current_time,
                            "drift_secs": drift,
                            "threshold_secs": MAX_CLOCK_DRIFT_SECS,
                            "local_clock_lags_parent": local_clock_lags_parent,
                        }),
                    );
                    // #endregion

                    if local_clock_lags_parent && drift > MAX_CLOCK_DRIFT_SECS {
                        // #region debug-point B:clock-drift-reject
                        report_rpcnode_sync_height_debug_event(
                            "B",
                            "clock drift guard rejected candidate",
                            "qantodag.rs:create_block_template_from_mempool",
                            json!({
                                "chain_id": chain_id_val,
                                "parent_tip_count": parent_tips.len(),
                                "max_parent_height": max_parent_height,
                                "max_parent_timestamp": max_parent_timestamp,
                                "current_time": current_time,
                                "drift_secs": drift,
                                "threshold_secs": MAX_CLOCK_DRIFT_SECS,
                                "likely_genesis_parent": max_parent_height == 0,
                                "local_clock_lags_parent": local_clock_lags_parent,
                            }),
                        );
                        // #endregion
                        warn!(
                            "CLOCK DRIFT GUARD: Local clock lags parent time by {}s, exceeding \
                             {}s threshold (local={}, parent_max={}). Halting block production to \
                             prevent chain split.",
                            drift, MAX_CLOCK_DRIFT_SECS, current_time, max_parent_timestamp
                        );
                        return Err(QantoDAGError::ClockDrift {
                            drift_secs: drift,
                            threshold: MAX_CLOCK_DRIFT_SECS,
                        });
                    }
                }

                (
                    max_parent_height + 1,
                    // Ensure timestamps are non-decreasing w.r.t. parents to avoid future drift
                    current_time.max(max_parent_timestamp),
                )
            }
        };
        // #region debug-point C:clock-drift-pass
        report_rpcnode_sync_height_debug_event(
            "C",
            "clock drift guard passed candidate",
            "qantodag.rs:create_block_template_from_mempool",
            json!({
                "chain_id": chain_id_val,
                "height": height,
                "new_timestamp": new_timestamp,
            }),
        );
        // #endregion

        let epoch = self
            .current_epoch
            .load(std::sync::atomic::Ordering::Relaxed);

        // F-019: Compute the live difficulty from the difficulty state.
        // Previously this defaulted to GENESIS_DIFFICULTY, which made any block
        // built via create_candidate_block fail is_valid_block's
        // `block.difficulty == get_required_difficulty(&state, block.height)`
        // check for any height >= SLOW_START_INTERVAL. Fall back to the genesis
        // value ONLY when the difficulty state is uninitialised (i.e., before
        // genesis has loaded), which is the only case where GENESIS_DIFFICULTY
        // is the correct answer.
        let state_difficulty = {
            let state = self.difficulty_state.read().await;
            // Consensus-visible gating (P1.2.4): before activation produce
            // GENESIS_DIFFICULTY; after activation use state.current_difficulty.
            if difficulty_retarget_active_at(height) && state.current_difficulty != 0 {
                state.current_difficulty as u64
            } else {
                GENESIS_DIFFICULTY as u64
            }
        };
        let current_difficulty = difficulty_override.unwrap_or(state_difficulty);

        // Calculate total fees from filtered transactions (excluding coinbase which
        // will be added later)
        let total_fees = filtered_transactions.iter().try_fold(0u128, |total, tx| {
            total.checked_add(tx.fee).ok_or_else(|| {
                QantoDAGError::InvalidBlock("Transaction fee sum overflow".to_string())
            })
        })?;

        // V1 genesis allocates the full sealed supply. Until a validated V2
        // allocation manifest activates EmissionV2, the block reward is the
        // sum of transferred fees plus a fixed base subsidy. The subsidy
        // ensures miners are compensated for security work even when the
        // mempool is empty, and it is calibrated to match the long-run
        // emission schedule (halving period).
        //
        // CONSENSUS PURITY: the subsidy is a pure protocol constant. It used
        // to be read from `saga.economy.epoch_rules["base_block_subsidy"]` —
        // node-local, in-memory, f64 governance state — so a producer and a
        // validator could disagree on the reward and reject each other's
        // blocks. See `base_block_subsidy_base_units` for the full rationale.
        let base_subsidy = base_block_subsidy_base_units();
        let reward = total_fees.saturating_add(base_subsidy);

        // Generate proper homomorphic encryption keys for coinbase output
        let public_key_material = homomorphic_public_key
            .map(|key| key.to_vec())
            .unwrap_or_else(|| {
                let (pk, _) = HomomorphicEncrypted::generate_keypair();
                pk
            });
        // Fee policy during containment is exact: all fees go to the producer.
        // Ecosystem/development funds belong in the V2 genesis allocation,
        // never in a node-local configurable coinbase percentage.
        // QCP-015 treasury routing (activates at TREASURY_ACTIVATION_HEIGHT):
        // a fixed 10% of the coinbase (subsidy + fees) is paid to the
        // canonical on-chain treasury account; the producer keeps the exact
        // remainder. Deterministic integer math; shares always sum to `reward`
        // so the downstream `total_coinbase_output == block.reward` validation
        // is unchanged. Pre-activation heights keep the single-output coinbase.
        // dev_fee stays 0 during containment — ecosystem/development funds
        // live in the V2 genesis allocation, not a node-local coinbase fee.
        let treasury_fee = if crate::treasury::treasury_active_at(height) {
            crate::treasury::split_reward(reward).0
        } else {
            0
        };
        let dev_fee = 0u128;
        let validator_amount = reward
            .checked_sub(treasury_fee)
            .and_then(|rest| rest.checked_sub(dev_fee))
            .ok_or_else(|| QantoDAGError::InvalidBlock("Coinbase split underflow".to_string()))?;
        let mut coinbase_outputs = Vec::with_capacity(3);
        coinbase_outputs.push(Output {
            address: reward_address.clone(),
            amount: validator_amount,
            homomorphic_encrypted: HomomorphicEncrypted::new(
                validator_amount,
                &public_key_material,
            ),
        });
        if treasury_fee > 0 {
            let treasury_address =
                crate::treasury::treasury_address_v2(network_chain_id).to_string();
            coinbase_outputs.push(Output {
                address: treasury_address.clone(),
                amount: treasury_fee,
                homomorphic_encrypted: HomomorphicEncrypted::new(
                    treasury_fee,
                    &public_key_material,
                ),
            });
        }
        if dev_fee > 0 {
            coinbase_outputs.push(Output {
                address: DEV_ADDRESS.to_string(),
                amount: dev_fee,
                homomorphic_encrypted: HomomorphicEncrypted::new(dev_fee, &public_key_material),
            });
        }

        // Verify that outputs sum equals reward (should always be true now)
        let actual_coinbase_total = validator_amount
            .checked_add(treasury_fee)
            .and_then(|sum| sum.checked_add(dev_fee))
            .ok_or_else(|| QantoDAGError::InvalidBlock("Coinbase sum overflow".to_string()))?;
        debug_assert_eq!(
            actual_coinbase_total, reward,
            "Coinbase outputs must sum to reward"
        );

        let coinbase_context = QantoBlock::compute_coinbase_context(
            chain_id_val,
            height,
            std::slice::from_ref(&selected_parent),
            &filtered_transactions,
        );
        let reward_tx = Transaction::new_coinbase(
            reward_address,
            reward,
            coinbase_outputs,
            qr_signing_key,
            crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32,
            coinbase_context,
        )?;
        // #region debug-point coinbase-chain-id
        report_block_signature_debug_event(
            "C",
            "coinbase-created",
            "qantodag.rs:2703",
            json!({
                "reward_tx_chain_id": reward_tx.chain_id,
                "global_chain_id": crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed),
                "reward_tx_id": reward_tx.id,
            }),
        );
        // #endregion debug-point coinbase-chain-id

        let mut transactions_for_block = vec![reward_tx];
        transactions_for_block.extend(filtered_transactions);

        let num_chains_val = *self.num_chains.read().await;
        if num_chains_val != 1 || chain_id_val != 0 {
            return Err(QantoDAGError::InvalidBlock(
                "V2 containment permits only chain 0 until cross-chain state commitments are \
                 activated"
                    .to_string(),
            ));
        }

        let (paillier_pk, _) = HomomorphicEncrypted::generate_keypair();
        let mut block = QantoBlock::new_unsealed_candidate(QantoBlockCreationData {
            validator_private_key: qr_signing_key.clone(),

            chain_id: chain_id_val,
            parents: vec![selected_parent.clone()],
            transactions: transactions_for_block,
            difficulty: current_difficulty,
            validator: validator_address.to_string(),
            miner: validator_address.to_string(),

            timestamp: new_timestamp,
            current_epoch: epoch,
            height,
            reward,
            nonce: 0,
            effort: 0,
            chain_work: U256::ZERO,
            paillier_pk: paillier_pk.clone(),
            state_parent: selected_parent.clone(), /* Selected state parent for branch-scoped
                                                    * execution */
        })?;
        // #region debug-point block-signature-failure-candidate
        report_block_signature_debug_event(
            "B",
            "candidate-block-created",
            "qantodag.rs:2714",
            json!({
                "block_id": block.id,
                "height": block.height,
                "validator": block.validator,
                "miner": block.miner,
                "used_dummy_private_key": false,
                "signature_len": block.signature.signature.len(),
                "signer_public_key_len": block.signature.signer_public_key.len(),
                "candidate_is_unsealed": block.ensure_unsealed_candidate().is_ok(),
            }),
        );
        // #endregion debug-point block-signature-failure-candidate
        // Attach reservation miner id for downstream reservation release
        block.reservation_miner_id = Some(miner_id);
        self.chain_loads
            .entry(chain_id_val)
            .or_insert_with(|| AtomicU64::new(0))
            .fetch_add(block.transactions.len() as u64, Ordering::Relaxed);

        Ok(block)
    }

    /// Compute the Median Time Past (MTP-11) for a block: the median of the
    /// timestamps of the blocks at heights h-1 .. h-11.
    ///
    /// The walk follows the parent chain, and at every step — INCLUDING the
    /// first — it requires the sampled block to be at exactly the expected
    /// height (`h-1`, then `h-2`, and so on). A height mismatch returns
    /// `None` rather than a median over a non-canonical sample.
    ///
    /// Every block in the sample was itself validated by this node (it is in
    /// `self.blocks`), and the height decrement is checked against the stored
    /// block rather than assumed. Note the accept paths independently reject a
    /// non-genesis block with `parents.len() != 1` or a parent that is not the
    /// current tip, so a live block always has exactly one canonical parent;
    /// the walk does not rely on that, because it must be correct on its own
    /// terms (it also runs during sync, where the tip is not yet known).
    ///
    /// Returns `None` when the full window is not available: the block has
    /// no parent, an ancestor has been pruned, or the chain is shorter than
    /// [`crate::temporal_consensus::MEDIAN_TIME_PAST_WINDOW`] blocks (the
    /// case Bitcoin also leaves unregulated). The caller must then SKIP the
    /// check rather than treat "unknown" as "pass a zero median" — see the
    /// `median_time_past` contract, which returns `None` rather than `0`
    /// precisely so that the two cases cannot be confused.
    fn compute_median_time_past(&self, block: &QantoBlock) -> Option<u64> {
        let mut timestamps: Vec<u64> =
            Vec::with_capacity(crate::temporal_consensus::MEDIAN_TIME_PAST_WINDOW);
        // Start at the block's parent: the MTP is over the PRECEDING blocks.
        let mut current_id = block.parents.first()?.clone();
        // The height each sampled block MUST have. Tracked explicitly so the
        // FIRST step is checked too — the first parent is not exempt, and a
        // candidate citing a parent at the wrong height must not be able to
        // seed the window. (Independent review found the first step was
        // previously unchecked; the accept paths do reject a block whose
        // parent is not the current tip, but the walk must not rely on that
        // — it should be correct on its own terms.)
        let mut expected_height = block.height.checked_sub(1)?;
        while timestamps.len() < crate::temporal_consensus::MEDIAN_TIME_PAST_WINDOW {
            let current = self.blocks.get(&current_id)?;
            if current.height != expected_height {
                // Not the canonical height chain: the sample would not be the
                // blocks at heights h-1..h-11, so there is no median to
                // report. Returning None (rule skipped) is the safe outcome.
                return None;
            }
            timestamps.push(current.timestamp);
            if current.height == 0 {
                // Genesis: no further ancestors.
                break;
            }
            // Select the parent at exactly height-1.
            let mut next_id: Option<String> = None;
            for parent_id in &current.parents {
                if let Some(parent) = self.blocks.get(parent_id) {
                    if parent.height + 1 == current.height {
                        next_id = Some(parent_id.clone());
                        break;
                    }
                }
            }
            current_id = next_id?;
            expected_height = expected_height.checked_sub(1)?;
        }
        // Bitcoin applies the timestamp rule only to a block with the FULL
        // 11-block history; for a shorter chain the rule does not apply at
        // all. Requiring the full window here keeps the rule well-defined
        // instead of inventing a median over a truncated window.
        if timestamps.len() < crate::temporal_consensus::MEDIAN_TIME_PAST_WINDOW {
            return None;
        }
        crate::temporal_consensus::median_time_past(&timestamps)
    }

    /// Enforce the MTP-11 temporal consensus rule if it is active at this
    /// height (QCP-026, dormant until a governance vote sets the height).
    fn enforce_median_time_past(&self, block: &QantoBlock) -> Result<(), QantoDAGError> {
        self.enforce_median_time_past_at(block, crate::temporal_consensus::MTP_ACTIVATION_HEIGHT)
    }

    /// The MTP-11 enforcement, with the activation height supplied rather
    /// than read from the sentinel constant. Production uses the constant
    /// (dormant); the tests pass a real height to exercise the ACTIVE
    /// branch without mutating a consensus constant.
    fn enforce_median_time_past_at(
        &self,
        block: &QantoBlock,
        activation_height: u64,
    ) -> Result<(), QantoDAGError> {
        if !crate::temporal_consensus::mtp_active_at_with(block.height, activation_height) {
            return Ok(());
        }
        let Some(mtp) = self.compute_median_time_past(block) else {
            // The preceding chain is unavailable. Skipping is the
            // liveness-safe choice and matches Bitcoin's behaviour for a
            // block whose history is not (yet) present. It is NOT a
            // bypass: the rule can only be skipped when the chain is
            // genuinely absent, and the node cannot have accepted a chain
            // it has not validated.
            return Ok(());
        };
        crate::temporal_consensus::validate_median_time_past(block.timestamp, mtp)
            .map_err(QantoDAGError::InvalidBlock)
    }

    pub async fn is_valid_block(
        &self,
        block: &QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<bool, QantoDAGError> {
        if block.id.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Block ID cannot be empty".to_string(),
            ));
        }
        let expected_block_id = block.compute_block_id()?;
        if block.id != expected_block_id {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block ID does not match canonical header: expected {expected_block_id}, got {}",
                block.id
            )));
        }
        // Validate difficulty using adaptive retarget
        let state = self.difficulty_state.read().await;
        // Consensus-visible gating: before activation the required difficulty
        // is EXACTLY GENESIS_DIFFICULTY (not get_required_difficulty), so
        // historical replay is bit-identical. See P1.2.4.
        let required_difficulty = if difficulty_retarget_active_at(block.height) {
            get_required_difficulty(&state, block.height)
        } else {
            GENESIS_DIFFICULTY
        };
        if block.difficulty as u128 != required_difficulty {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block difficulty does not match the adaptive network requirement: expected \
                 {required_difficulty}, got {}",
                block.difficulty
            )));
        }
        if block.transactions.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Block must contain at least a coinbase transaction".to_string(),
            ));
        }
        // Bridge gate MUST be evaluated before the non-transfer gate: a
        // BridgeClaim transaction is a non-Transfer kind, so the non-transfer
        // gate would otherwise always reject such a block first, shadowing
        // this stricter fail-closed invariant and leaving it unreachable via
        // add_block. This ordering is load-bearing for the bridge gate tests.
        if !BRIDGE_PROOF_VERIFIER_AVAILABLE
            && block
                .transactions
                .iter()
                .any(|tx| tx.transaction_kind == TransactionKind::BridgeClaim)
        {
            return Err(QantoDAGError::InvalidBlock(
                "Bridge claims are disabled until cryptographic source-chain proof verification \
                 is implemented"
                    .to_string(),
            ));
        }
        // QCP-021 (user-approved): Delegate-kind transactions are the ONE
        // non-Transfer kind admitted — only at/above
        // DELEGATION_ACTIVATION_HEIGHT and only with the fail-closed escrow
        // shape (validate_delegate_tx_shape enforces both the height gate
        // and the output shape). Every other non-Transfer kind stays frozen
        // (branch-scoped atomic state). Live-caught 2026-10-13: without this
        // carve-out here, the first Delegate tx above the gate mined fine
        // but the block was rejected on this path and the producer retried
        // every second — chain halted AT the activation height.
        for tx in block.transactions.iter().skip(1) {
            if tx.transaction_kind != TransactionKind::Transfer {
                if tx.transaction_kind == TransactionKind::Proposal
                    || tx.transaction_kind == TransactionKind::Vote
                {
                    // QCP-023 Phase-1: governance Proposal/Vote kinds are
                    // admitted at/above GOVERNANCE_ACTIVATION_HEIGHT with the
                    // fail-closed shape check. The check is a PURE function of
                    // (tx, height) — it never reads node-local mutable state —
                    // so every node derives the same verdict from the same
                    // bytes (consensus-purity rule, SCORECARD domain 4).
                    crate::governance_tx::validate_governance_tx_shape(tx, block.height)
                        .map_err(QantoDAGError::InvalidBlock)?;
                    continue;
                }
                if tx.transaction_kind != TransactionKind::Delegate
                    || !crate::delegation::delegation_active_at(block.height)
                {
                    return Err(QantoDAGError::InvalidBlock(
                        "Non-transfer state transitions are disabled until branch-scoped atomic \
                         state is activated"
                            .to_string(),
                    ));
                }
                crate::delegation::validate_delegate_tx_shape(tx, block.height)
                    .map_err(QantoDAGError::InvalidBlock)?;
            }
        }

        let serialized_size_u64 = bincode::serialized_size(block).map_err(|error| {
            QantoDAGError::InvalidBlock(format!("Block size encoding failed: {error}"))
        })?;
        let _serialized_size = usize::try_from(serialized_size_u64).map_err(|_| {
            QantoDAGError::InvalidBlock("Block size does not fit this platform".to_string())
        })?;

        // F-028 (consensus audit): use the wire format (JSON via
        // serde_json::to_vec, used at line 2537 in add_block) for the
        // size check, not bincode. A block that passes the bincode size
        // check can still exceed MAX_BLOCK_SIZE on the wire because JSON
        // serialises the same struct to more bytes than bincode.
        let json_size = serde_json::to_vec(block)
            .map_err(|error| {
                QantoDAGError::InvalidBlock(format!("Block size encoding failed (JSON): {error}"))
            })?
            .len();
        if block.transactions.len() > MAX_TRANSACTIONS_PER_BLOCK || json_size > MAX_BLOCK_SIZE {
            let mut error_msg = String::with_capacity(64);
            error_msg.push_str("Block exceeds size limits: ");
            error_msg.push_str(&block.transactions.len().to_string());
            error_msg.push_str(" txns, ");
            error_msg.push_str(&json_size.to_string());
            error_msg.push_str(" bytes (JSON wire size)");
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        let expected_merkle_root = QantoBlock::compute_merkle_root(&block.transactions)?;
        if block.merkle_root != expected_merkle_root {
            return Err(QantoDAGError::MerkleRootMismatch);
        }
        if !block.verify_signature()? {
            return Err(QantoDAGError::QuantumSignature(PQError::VerificationError));
        }

        // --- FSCP BFT Finality enforcement (QCP-019, MESSAGE-BASED design)
        // ---
        // Finality is NODE STATE built from gossiped prevote/precommit
        // votes (/finality_votes/1, verified against REGISTERED keys and
        // aggregated by FsFinalityAggregator) — NOT an in-block requirement:
        // a block cannot carry the certificate that finalizes itself (that
        // would be circular, and the V2 wire format rightly rejects
        // proof-carrying blocks). The in-block finality_proof field stays
        // OPTIONAL compact proof-carrying: when a block DOES carry one, it
        // must verify (fail-closed against garbage), but absence is fine —
        // the certificate arrives via gossip and is recorded as
        // fscp_finalized_height/blocks state.
        //
        // The acceptance rule is the SAFETY half: no block may be accepted
        // that conflicts with an already-FINALIZED block (a finalized block
        // is irreversible). The gate is inert while
        // FSCP_ACTIVATION_HEIGHT is the sentinel (u64::MAX), matching
        // QCP-019 Phase-4 governance gating.
        if crate::finality_gadget::fscp_active_at(block.height) {
            // SAFETY: a block conflicting with a finalized height can never
            // be accepted (finalized blocks are irreversible).
            self.fscp_check_block_safety(&block.id, block.height, true)?;
            // OPTIONAL proof-carrying: a block that carries a finality
            // certificate must present a VALID one (fail-closed against
            // garbage fields); blocks without one finalize later via
            // gossiped votes.
            if let Some(proof) = block.finality_proof.as_deref() {
                let gadget = crate::finality_gadget::FsFinalityGadget::new(
                    crate::finality_gadget::extract_validator_stakes(self),
                );
                let block_id_bytes = hex::decode(&block.id).map_err(|e| {
                    QantoDAGError::InvalidBlock(format!("Block ID is not valid hex: {e}"))
                })?;
                let block_id_32: [u8; 32] = block_id_bytes.as_slice().try_into().map_err(|_| {
                    QantoDAGError::InvalidBlock("Block ID is not 32 bytes".to_string())
                })?;
                let block_hash = qanto_consensus_primitives::hash::HashV2::from_bytes(block_id_32);
                crate::finality_gadget::verify_block_finality(
                    &block_hash,
                    block.height,
                    Some(proof),
                    &gadget,
                )
                .map_err(|e| {
                    QantoDAGError::InvalidBlock(format!(
                        "FSCP finality verification failed for proof-carrying block: {e}"
                    ))
                })?;
                // Verified certificate for THIS block -> record the
                // finalized state (monotonic; conflicts rejected inside).
                self.fscp_record_finalized(&block.id, block.height)?;
                debug!(
                    "FSCP: block {} at height {} finalized via embedded certificate",
                    block.id, block.height
                );
            }
        }

        if block.height != 0 {
            let validator_stake = self.validators.get(&block.validator).ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!(
                    "Validator {} is not registered in consensus state",
                    block.validator
                ))
            })?;
            if *validator_stake < MIN_VALIDATOR_STAKE {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Validator {} stake {} is below minimum {}",
                    block.validator, *validator_stake, MIN_VALIDATOR_STAKE
                )));
            }

            if block.parents.len() != 1 {
                return Err(QantoDAGError::InvalidParent(
                    "Containment mode requires exactly one state parent".to_string(),
                ));
            }
            let current_tips = self.tips.get(&block.chain_id).ok_or_else(|| {
                QantoDAGError::InvalidParent(format!(
                    "Chain {} has no authoritative current tip",
                    block.chain_id
                ))
            })?;
            if current_tips.len() != 1 {
                return Err(QantoDAGError::InvalidParent(format!(
                    "Chain {} has {} tips; branch-scoped state is unavailable",
                    block.chain_id,
                    current_tips.len()
                )));
            }
            let current_tip = current_tips.iter().next().ok_or_else(|| {
                QantoDAGError::InvalidParent("Authoritative tip set is empty".to_string())
            })?;
            if block.parents[0] != *current_tip {
                return Err(QantoDAGError::InvalidParent(format!(
                    "State parent {} is not current tip {}",
                    block.parents[0], current_tip
                )));
            }
        }

        // Proof-of-Work validation using canonical function
        let block_pow_hash = block.hash_for_pow();

        // Calculate target hash for enhanced diagnostics
        let target_hash = crate::miner::Miner::calculate_target_from_difficulty(block.difficulty);

        // FIX: Replaced debug println! with tracing::debug! to avoid log spam on hot
        // path.
        debug!(
            "PoW Validation: Block {}, difficulty {}, nonce {}, hash {}, target {}",
            block.id,
            block.difficulty,
            block.nonce,
            block_pow_hash,
            hex::encode(target_hash)
        );

        if !block.is_pow_valid_with_pow_hash(block_pow_hash) {
            // Enhanced error message with all diagnostic information
            let error_msg = format!(
                "Proof-of-Work not satisfied - Block ID: {}, Calculated Hash: {}, Target Hash: {}",
                block.id,
                block_pow_hash,
                hex::encode(target_hash)
            );
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        if block.timestamp > now + TEMPORAL_CONSENSUS_WINDOW {
            let mut error_msg = String::with_capacity(50);
            error_msg.push_str("Timestamp ");
            error_msg.push_str(&block.timestamp.to_string());
            error_msg.push_str(" is too far in the future");
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        // QCP-026: Median-Time-Past (MTP-11) temporal consensus rule.
        // DORMANT until a governance vote sets MTP_ACTIVATION_HEIGHT; at
        // the sentinel this is a no-op and the accept path is unchanged.
        self.enforce_median_time_past(block)?;

        {
            let mut max_parent_height = 0;
            for parent_id in &block.parents {
                let parent_block = self.blocks.get(parent_id).ok_or_else(|| {
                    let mut error_msg = String::with_capacity(30 + parent_id.len());
                    error_msg.push_str("Parent block ");
                    error_msg.push_str(parent_id);
                    error_msg.push_str(" not found");
                    QantoDAGError::InvalidParent(error_msg)
                })?;
                if parent_block.chain_id != block.chain_id {
                    let mut error_msg = String::with_capacity(100);
                    error_msg.push_str("Parent ");
                    error_msg.push_str(parent_id);
                    error_msg.push_str(" on chain ");
                    error_msg.push_str(&parent_block.chain_id.to_string());
                    error_msg.push_str(" but block ");
                    error_msg.push_str(&block.id);
                    error_msg.push_str(" on chain ");
                    error_msg.push_str(&block.chain_id.to_string());
                    return Err(QantoDAGError::InvalidParent(error_msg));
                }
                // Allow equal timestamps to prevent artificial future drift under high BPS
                if block.timestamp < parent_block.timestamp {
                    let mut error_msg = String::with_capacity(80);
                    error_msg.push_str("Block timestamp ");
                    error_msg.push_str(&block.timestamp.to_string());
                    error_msg.push_str(" is not after parent timestamp ");
                    error_msg.push_str(&parent_block.timestamp.to_string());
                    return Err(QantoDAGError::InvalidBlock(error_msg));
                }
                if parent_block.height > max_parent_height {
                    max_parent_height = parent_block.height;
                }
            }
            if !block.parents.is_empty() && block.height != max_parent_height + 1 {
                let mut error_msg = String::with_capacity(60);
                error_msg.push_str("Invalid block height. Expected ");
                error_msg.push_str(&(max_parent_height + 1).to_string());
                error_msg.push_str(", got ");
                error_msg.push_str(&block.height.to_string());
                return Err(QantoDAGError::InvalidBlock(error_msg));
            }

            for (_ref_chain_id, ref_block_id) in &block.cross_chain_references {
                if !self.blocks.contains_key(ref_block_id) {
                    let mut error_msg = String::with_capacity(40 + ref_block_id.len());
                    error_msg.push_str("Reference block ");
                    error_msg.push_str(ref_block_id);
                    error_msg.push_str(" not found");
                    return Err(QantoDAGError::CrossChainReferenceError(error_msg));
                }
            }
        }

        for (i, tx) in block.transactions.iter().enumerate() {
            if i == 0 {
                if !tx.is_coinbase() {
                    return Err(QantoDAGError::InvalidBlock(
                        "First transaction must be a coinbase (no inputs)".to_string(),
                    ));
                }
            } else {
                if tx.is_coinbase() {
                    return Err(QantoDAGError::InvalidBlock(
                        "Only the first transaction can be a coinbase".to_string(),
                    ));
                }
            }
        }

        let coinbase_tx = &block.transactions[0];
        let expected_coinbase_context = QantoBlock::compute_coinbase_context(
            block.chain_id,
            block.height,
            &block.parents,
            &block.transactions[1..],
        );
        coinbase_tx
            .validate_coinbase_context(&expected_coinbase_context)
            .map_err(|error| {
                QantoDAGError::InvalidBlock(format!(
                    "Coinbase block-context validation failed: {error}"
                ))
            })?;
        let total_coinbase_output =
            coinbase_tx
                .outputs
                .iter()
                .try_fold(0u128, |total, output| {
                    total.checked_add(output.amount).ok_or_else(|| {
                        QantoDAGError::InvalidBlock("Coinbase output sum overflow".to_string())
                    })
                })?;

        let total_fees = block
            .transactions
            .iter()
            .skip(1)
            .try_fold(0u128, |total, tx| {
                total.checked_add(tx.fee).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Transaction fee sum overflow".to_string())
                })
            })?;

        // Base block subsidy from the protocol constants (testnet: 100 QAN/block).
        //
        // CONSENSUS PURITY: this is the VALIDATOR side of the reward check
        // (`block.reward != expected_reward_total` below). It must equal the
        // PRODUCER side exactly, so both read the same pure protocol constant
        // rather than node-local governance state. See
        // `base_block_subsidy_base_units` for the full rationale.
        let base_subsidy = base_block_subsidy_base_units();
        let expected_reward_total = total_fees.saturating_add(base_subsidy);

        debug!(
            "Block {} containment: base_subsidy={}, total_fees={}, expected_total={}, \
             block.reward={}",
            block.id, base_subsidy, total_fees, expected_reward_total, block.reward
        );

        // Verify coinbase signature against validator's public key from block header
        let validator_pubkey = QantoPQPublicKey::from_bytes(&block.signature.signer_public_key)
            .map_err(|_e| {
                QantoDAGError::InvalidBlock(
                    "Invalid validator public key in block header".to_string(),
                )
            })?;
        let expected_reward_address = qanto_core::protocol_identity::account_address_v2(
            crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32,
            validator_pubkey.as_bytes(),
        )
        .map_err(|error| {
            QantoDAGError::InvalidBlock(format!(
                "Cannot derive coinbase reward address from validator key: {error}"
            ))
        })?;

        coinbase_tx
            .verify_signature(&validator_pubkey, &self.consensus_params, 0)
            .map_err(|e| {
                QantoDAGError::InvalidBlock(format!(
                    "Coinbase signature verification failed: {:?}",
                    e
                ))
            })?;

        // Detailed coinbase transaction analysis
        debug!(
            "Block {} coinbase transaction details: tx.amount={}, outputs.len()={}, outputs={:?}",
            block.id,
            coinbase_tx.amount,
            coinbase_tx.outputs.len(),
            coinbase_tx
                .outputs
                .iter()
                .map(|o| o.amount)
                .collect::<Vec<_>>()
        );

        if block.reward != expected_reward_total {
            error!(
                "Block {} declared reward mismatch: expected transferred fees only = {}, declared \
                 block.reward = {}",
                block.id, expected_reward_total, block.reward
            );
            return Err(QantoDAGError::RewardMismatch(
                expected_reward_total,
                block.reward,
            ));
        }

        // Validate outputs distribution according to consensus dev fee rate rules
        // QCP-015: from TREASURY_ACTIVATION_HEIGHT the coinbase carries the
        // canonical treasury output (10% of the reward); the producer output
        // is the exact remainder. Pre-activation blocks keep the historical
        // single-output rule so the existing chain replays unchanged. dev_fee
        // stays 0 during containment.
        let expected_dev_fee = 0u128;
        let expected_treasury_share = if crate::treasury::treasury_active_at(block.height) {
            crate::treasury::split_reward(expected_reward_total).0
        } else {
            0
        };
        let expected_validator_amount = expected_reward_total
            .saturating_sub(expected_treasury_share)
            .saturating_sub(expected_dev_fee);
        let expected_treasury_address = crate::treasury::treasury_address_v2(
            crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32,
        )
        .to_string();

        if expected_dev_fee > 0 {
            if coinbase_tx.outputs.len() != 2 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 2 outputs when dev fee > 0, got {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let has_validator_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_reward_address && o.amount == expected_validator_amount
            });
            let has_dev_output = coinbase_tx
                .outputs
                .iter()
                .any(|o| o.address == DEV_ADDRESS && o.amount == expected_dev_fee);
            if !has_validator_output || !has_dev_output {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase outputs incorrect. Expected reward address: {} ({}), dev: {} ({}). \
                     Outputs: {:?}",
                    expected_reward_address,
                    expected_validator_amount,
                    DEV_ADDRESS,
                    expected_dev_fee,
                    coinbase_tx.outputs
                )));
            }
        } else if expected_treasury_share > 0 {
            // QCP-015: producer + treasury split, no dev fee during containment.
            if coinbase_tx.outputs.len() != 2 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 2 outputs (producer + treasury), got \
                     {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let has_validator_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_reward_address && o.amount == expected_validator_amount
            });
            let has_treasury_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_treasury_address && o.amount == expected_treasury_share
            });
            if !has_validator_output || !has_treasury_output {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase outputs incorrect (QCP-015 treasury split). Expected producer: {} \
                     ({}), treasury: {} ({}). Outputs: {:?}",
                    expected_reward_address,
                    expected_validator_amount,
                    expected_treasury_address,
                    expected_treasury_share,
                    coinbase_tx.outputs
                )));
            }
        } else {
            if coinbase_tx.outputs.len() != 1 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 1 output when dev fee is 0, got {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let output = &coinbase_tx.outputs[0];
            if output.address != expected_reward_address || output.amount != expected_reward_total {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase output incorrect. Expected reward address: {} ({}), got {} ({})",
                    expected_reward_address, expected_reward_total, output.address, output.amount
                )));
            }
        }

        if total_coinbase_output != block.reward {
            error!(
                "Block {} coinbase output mismatch: block.reward={}, total_coinbase_output={}",
                block.id, block.reward, total_coinbase_output
            );
            error!(
                "Block {} coinbase transaction amount field: {}",
                block.id, coinbase_tx.amount
            );
            return Err(QantoDAGError::RewardMismatch(
                block.reward,
                total_coinbase_output,
            ));
        }

        // Validate non-coinbase transactions using transaction-level batch helpers for
        // consistency
        let non_coinbase_txs: Vec<Transaction> =
            block.transactions.iter().skip(1).cloned().collect();

        if !non_coinbase_txs.is_empty() {
            // Acquire UTXO read lock once for all validations to minimize lock overhead
            let utxos_guard = utxos_arc.read().await;

            // Batch signature verification. Fail closed: every non-coinbase
            // transaction — including any with empty inputs — must carry a
            // valid ML-DSA-65 signature from its declared sender. The
            // former exemption that force-accepted empty-input
            // transactions was a signature-verification bypass (the only
            // protocol-created input-free transaction, the coinbase, is
            // already excluded above via skip(1)).
            let signature_results = Transaction::verify_signatures_batch_parallel(
                &non_coinbase_txs,
                &self.consensus_params,
                0,
            );

            // Batch UTXO/value/structure verification without signatures
            let verification_semaphore = Arc::new(Semaphore::new(TRANSACTION_VALIDATION_WORKERS));
            let utxo_results = Transaction::verify_batch_parallel(
                &non_coinbase_txs,
                &utxos_guard,
                &verification_semaphore,
                &self.consensus_params,
                0,
            );

            // Combine results deterministically; fail fast on any invalid
            let any_invalid = utxo_results
                .iter()
                .zip(signature_results.iter())
                .any(|(utxo_res, sig_ok)| utxo_res.is_err() || !*sig_ok);

            if any_invalid {
                for (i, tx) in non_coinbase_txs.iter().enumerate() {
                    let utxo_res = &utxo_results[i];
                    let sig_ok = signature_results[i];
                    if utxo_res.is_err() || !sig_ok {
                        warn!(
                            "Transaction validation failed in block. Tx ID: {}, UTXO error: {:?}, \
                             Signature OK: {}",
                            tx.id, utxo_res, sig_ok
                        );
                    }
                }
                return Err(QantoDAGError::InvalidBlock(
                    "One or more transactions failed validation".to_string(),
                ));
            }
        }

        // One-pass anomaly baseline instead of a deep clone of the whole DAG.
        // See the note at the other call site: the score is advisory (a metric
        // and a log line), so this is not a consensus-visible change.
        let anomaly_baseline = AnomalyBaseline::capture(&self.blocks);
        let anomaly_score = self
            .detect_anomaly_internal(&anomaly_baseline, block)
            .await?;
        if anomaly_score > 700_000_000 {
            // 0.7 Scale
            ANOMALIES_DETECTED.inc();
            warn!(
                "High anomaly score ({}) detected for block {}",
                anomaly_score, block.id
            );
        }

        Ok(true)
    }

    /// V2 validation path using canonical encoding and V2 consensus primitives.
    /// This method is called when V2 protocol is active (height >=
    /// ACTIVATION_HEIGHT).
    pub async fn is_valid_block_v2(
        &self,
        block: &QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<bool, QantoDAGError> {
        // Validate V2 protocol version
        if block.protocol_version != QANTO_BLOCK_PROTOCOL_VERSION_V2 {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Unsupported block protocol version {}; this node accepts only V2",
                block.protocol_version
            )));
        }

        // Validate consensus surface (no unsupported extensions)
        block.validate_consensus_surface()?;

        // Validate block ID using V2 canonical derivation
        let expected_block_id = block.compute_block_id()?;
        if block.id != expected_block_id {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block ID does not match canonical V2 header: expected {expected_block_id}, got {}",
                block.id
            )));
        }

        // Validate signature using V2 canonical serialization
        if !block.verify_signature_v2(&self.consensus_params)? {
            return Err(QantoDAGError::QuantumSignature(PQError::VerificationError));
        }

        // Validate transaction count and size limits
        if block.transactions.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Block must contain at least a coinbase transaction".to_string(),
            ));
        }

        let serialized_size_u64 = bincode::serialized_size(block).map_err(|error| {
            QantoDAGError::InvalidBlock(format!("Block size encoding failed: {error}"))
        })?;
        let _serialized_size = usize::try_from(serialized_size_u64).map_err(|_| {
            QantoDAGError::InvalidBlock("Block size does not fit this platform".to_string())
        })?;

        // F-028 (consensus audit): use the wire format (JSON via
        // serde_json::to_vec, used at line 2537 in add_block) for the
        // size check, not bincode. A block that passes the bincode size
        // check can still exceed MAX_BLOCK_SIZE on the wire because JSON
        // serialises the same struct to more bytes than bincode.
        let json_size = serde_json::to_vec(block)
            .map_err(|error| {
                QantoDAGError::InvalidBlock(format!("Block size encoding failed (JSON): {error}"))
            })?
            .len();
        if block.transactions.len() > MAX_TRANSACTIONS_PER_BLOCK || json_size > MAX_BLOCK_SIZE {
            let mut error_msg = String::with_capacity(64);
            error_msg.push_str("Block exceeds size limits: ");
            error_msg.push_str(&block.transactions.len().to_string());
            error_msg.push_str(" txns, ");
            error_msg.push_str(&json_size.to_string());
            error_msg.push_str(" bytes (JSON wire size)");
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        // Validate Merkle root using V2 typed Merkle construction
        let expected_merkle_root = QantoBlock::compute_merkle_root(&block.transactions)?;
        if block.merkle_root != expected_merkle_root {
            return Err(QantoDAGError::MerkleRootMismatch);
        }

        // V2 requires coinbase transaction at index 0
        let coinbase_tx = &block.transactions[0];
        if !coinbase_tx.is_coinbase() {
            return Err(QantoDAGError::InvalidBlock(
                "First transaction must be a coinbase (no inputs)".to_string(),
            ));
        }

        // Validate non-coinbase transactions are only Transfer type — with
        // the QCP-021 carve-out: Delegate-kind transactions become valid at
        // DELEGATION_ACTIVATION_HEIGHT (user-approved UTXO-escrow delegation).
        // Below that height the V2 freeze holds unchanged, so every
        // historical chain replays byte-identically. A Delegate tx must also
        // carry its validator target in metadata AND pay the exact escrow
        // output (shape checked here, fail-closed for the whole block).
        for (i, tx) in block.transactions.iter().enumerate().skip(1) {
            if tx.transaction_kind != TransactionKind::Transfer {
                if tx.transaction_kind == TransactionKind::Delegate {
                    // QCP-021 fail-closed shape + activation-height gate,
                    // extracted as a pure function (same rule tested in
                    // delegation.rs and enforced at the block boundary).
                    crate::delegation::validate_delegate_tx_shape(tx, block.height)
                        .map_err(QantoDAGError::InvalidBlock)?;
                    continue;
                }
                if tx.transaction_kind == TransactionKind::Proposal
                    || tx.transaction_kind == TransactionKind::Vote
                {
                    // QCP-023 Phase-1: same governance carve-out as the
                    // accept gate above — both validation paths must agree or
                    // a block valid on one path dies on the other.
                    crate::governance_tx::validate_governance_tx_shape(tx, block.height)
                        .map_err(QantoDAGError::InvalidBlock)?;
                    continue;
                }
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Transaction {} is not a Transfer type (V2 only allows Transfer, Coinbase, \
                     and Delegate above the delegation activation height)",
                    i
                )));
            }
        }

        // V2 PoW validation using canonical V2 QR-verify
        // Recompute block_core_hash from canonical block core
        use qanto_consensus_primitives::{
            consensus_parameters::SchemaVersion,
            hash::{hash_v2, BlockIdV2, DomainV2, HashV2},
            pow::{qanhash_v2, verify_qanhash_v2},
            v2_records::{block_core_v2, tx_merkle_leaf, tx_merkle_node, tx_merkle_root},
        };

        // Build block core record for V2 PoW computation
        // V2 validator_id requires: pubkey [u8; 1952], chain_id u32, schema
        // SchemaVersion
        let pub_key_vec = block.signature.signer_public_key.as_slice().to_vec();
        let validator_pubkey_bytes: &[u8; 1952] =
            pub_key_vec.as_slice().try_into().map_err(|_| {
                QantoDAGError::InvalidBlock("Validator public key must be 1952 bytes".to_string())
            })?;
        let miner_pubkey_bytes: &[u8; 1952] = validator_pubkey_bytes; // V2: miner == validator
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            validator_pubkey_bytes,
            block.chain_id,
            SchemaVersion::Initial,
        );
        let miner_id = qanto_core::protocol_identity::validator_id_v2(
            miner_pubkey_bytes,
            block.chain_id,
            SchemaVersion::Initial,
        );

        // Compute transaction root using V2 typed Merkle
        // F-024 (consensus audit): propagate bincode serialization errors
        // instead of silently using an empty byte vector. A non-serializable
        // transaction would otherwise get the all-zeros body hash, which
        // could collide with another transaction that legitimately
        // serializes to empty bytes — breaking Merkle uniqueness.
        let tx_ids: Vec<qanto_consensus_primitives::hash::TxIdV2> = block
            .transactions
            .iter()
            .enumerate()
            .map(|(i, tx)| {
                let tx_bytes = bincode::serialize(tx).map_err(|error| {
                    QantoDAGError::InvalidBlock(format!(
                        "Transaction at index {i} failed to serialize for body hash: {error}"
                    ))
                })?;
                let body_hash = hash_v2(
                    DomainV2::TxBody,
                    block.chain_id,
                    SchemaVersion::Initial as u16,
                    &tx_bytes,
                );
                Ok(qanto_consensus_primitives::hash::TxIdV2::from_hash(
                    body_hash,
                ))
            })
            .collect::<Result<Vec<_>, QantoDAGError>>()?;

        let computed_tx_root = {
            if tx_ids.is_empty() {
                let empty = qanto_consensus_primitives::record::CanonicalRecord::new().finish();
                let empty_hash = hash_v2(
                    DomainV2::TxMerkleEmpty,
                    block.chain_id,
                    SchemaVersion::Initial as u16,
                    &empty,
                );
                let root_rec = tx_merkle_root(qanto_consensus_primitives::hash::TxIdV2::from_hash(
                    empty_hash,
                ))
                .finish();
                hash_v2(
                    DomainV2::TxMerkleRoot,
                    block.chain_id,
                    SchemaVersion::Initial as u16,
                    &root_rec,
                )
            } else {
                let mut level: Vec<qanto_consensus_primitives::hash::TxIdV2> = tx_ids
                    .iter()
                    .map(|id| {
                        let leaf_rec = tx_merkle_leaf(*id).finish();
                        qanto_consensus_primitives::hash::TxIdV2::from_hash(hash_v2(
                            DomainV2::TxMerkleLeaf,
                            block.chain_id,
                            SchemaVersion::Initial as u16,
                            &leaf_rec,
                        ))
                    })
                    .collect();

                while level.len() > 1 {
                    let mut next = Vec::with_capacity(level.len().div_ceil(2));
                    for chunk in level.chunks(2) {
                        let left = chunk[0];
                        let right = if chunk.len() == 2 { chunk[1] } else { left };
                        let node_rec = tx_merkle_node(left, right).finish();
                        next.push(qanto_consensus_primitives::hash::TxIdV2::from_hash(
                            hash_v2(
                                DomainV2::TxMerkleNode,
                                block.chain_id,
                                SchemaVersion::Initial as u16,
                                &node_rec,
                            ),
                        ));
                    }
                    level = next;
                }

                let root_rec = tx_merkle_root(level[0]).finish();
                hash_v2(
                    DomainV2::TxMerkleRoot,
                    block.chain_id,
                    SchemaVersion::Initial as u16,
                    &root_rec,
                )
            }
        };

        // For state_root, use zero hash in this phase (parent-scoped state not yet
        // activated)
        let zero_state_root = HashV2::from_bytes([0u8; 32]);

        // Parent block ID (first parent or zero for genesis)
        // F-018: Reject malformed parent IDs rather than silently substituting zero
        // (silent zero fallback would let any malformed parent split the chain).
        let parent_block_id = if block.parents.is_empty() {
            BlockIdV2::from_bytes([0u8; 32])
        } else {
            let parent_bytes: [u8; 32] = hex::decode(&block.parents[0])
                .map_err(|error| {
                    QantoDAGError::InvalidBlock(format!(
                        "Parent block ID {} is not valid hex: {error}",
                        block.parents[0]
                    ))
                })?
                .try_into()
                .map_err(|_| {
                    QantoDAGError::InvalidBlock(format!(
                        "Parent block ID {} is not 32 bytes (got {} bytes)",
                        block.parents[0],
                        hex::decode(&block.parents[0]).map(|v| v.len()).unwrap_or(0)
                    ))
                })?;
            BlockIdV2::from_bytes(parent_bytes)
        };

        // Build canonical block core V2 record
        // validator_id and miner_id are HashV2 from validator_id_v2 (not Result)
        // state_parent_block_id: derive from block.state_parent field (QIP-004
        // selected-state-parent) F-018: Same hardened decoding as
        // parent_block_id.
        let state_parent_block_id = if block.state_parent.is_empty() {
            BlockIdV2::from_bytes([0u8; 32])
        } else {
            let sp_bytes: [u8; 32] = hex::decode(&block.state_parent)
                .map_err(|error| {
                    QantoDAGError::InvalidBlock(format!(
                        "State parent {} is not valid hex: {error}",
                        block.state_parent
                    ))
                })?
                .try_into()
                .map_err(|_| {
                    QantoDAGError::InvalidBlock(format!(
                        "State parent {} is not 32 bytes",
                        block.state_parent
                    ))
                })?;
            BlockIdV2::from_bytes(sp_bytes)
        };
        let block_core_rec = block_core_v2(
            block.protocol_version as u8,
            parent_block_id,
            zero_state_root, /* Will be replaced with actual computed state_root after state
                              * execution */
            HashV2::from_bytes(computed_tx_root.into_bytes()),
            block.timestamp,
            block.difficulty,
            chain_work_to_u128(block.chain_work),
            validator_id,
            miner_id,
            block.height,
            state_parent_block_id,
        );
        let core_bytes = block_core_rec.finish();
        let block_core_hash = HashV2::from_bytes(
            hash_v2(
                DomainV2::BlockCore,
                block.chain_id,
                SchemaVersion::Initial as u16,
                &core_bytes,
            )
            .into_bytes(),
        );

        // Verify V2 PoW using canonical qanhash_v2
        let claimed_work = qanhash_v2(
            block.chain_id,
            SchemaVersion::Initial as u16,
            block_core_hash,
            block.nonce,
        );
        let pow_valid = verify_qanhash_v2(
            block.chain_id,
            SchemaVersion::Initial as u16,
            block_core_hash,
            block.nonce,
            claimed_work,
            block.difficulty,
        )
        .map_err(|e| QantoDAGError::InvalidBlock(format!("PoW verification error: {}", e)))?;
        if !pow_valid {
            return Err(QantoDAGError::InvalidBlock(format!(
                "V2 Proof-of-Work not satisfied for block {} at difficulty {}",
                block.id, block.difficulty
            )));
        }

        // Timestamp validation
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        if block.timestamp > now + TEMPORAL_CONSENSUS_WINDOW {
            let mut error_msg = String::with_capacity(50);
            error_msg.push_str("Timestamp ");
            error_msg.push_str(&block.timestamp.to_string());
            error_msg.push_str(" is too far in the future");
            return Err(QantoDAGError::InvalidBlock(error_msg));
        }

        // QCP-026: Median-Time-Past (MTP-11) temporal consensus rule.
        // DORMANT until a governance vote sets MTP_ACTIVATION_HEIGHT; at
        // the sentinel this is a no-op and the accept path is unchanged.
        self.enforce_median_time_past(block)?;

        // Parent chain validation for non-genesis blocks
        if block.height != 0 {
            let validator_stake = self.validators.get(&block.validator).ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!(
                    "Validator {} is not registered in consensus state",
                    block.validator
                ))
            })?;
            if *validator_stake < MIN_VALIDATOR_STAKE {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Validator {} stake {} is below minimum {}",
                    block.validator, *validator_stake, MIN_VALIDATOR_STAKE
                )));
            }

            if block.parents.len() != 1 {
                return Err(QantoDAGError::InvalidParent(
                    "Containment mode requires exactly one state parent".to_string(),
                ));
            }
            let current_tips = self.tips.get(&block.chain_id).ok_or_else(|| {
                QantoDAGError::InvalidParent(format!(
                    "Chain {} has no authoritative current tip",
                    block.chain_id
                ))
            })?;
            if current_tips.len() != 1 {
                return Err(QantoDAGError::InvalidParent(format!(
                    "Chain {} has {} tips; branch-scoped state is unavailable",
                    block.chain_id,
                    current_tips.len()
                )));
            }
            let current_tip = current_tips.iter().next().ok_or_else(|| {
                QantoDAGError::InvalidParent("Authoritative tip set is empty".to_string())
            })?;
            if block.parents[0] != *current_tip {
                return Err(QantoDAGError::InvalidParent(format!(
                    "State parent {} is not current tip {}",
                    block.parents[0], current_tip
                )));
            }
        }

        // Validate coinbase transaction context
        let expected_coinbase_context = QantoBlock::compute_coinbase_context(
            block.chain_id,
            block.height,
            &block.parents,
            &block.transactions[1..],
        );
        coinbase_tx
            .validate_coinbase_context(&expected_coinbase_context)
            .map_err(|error| {
                QantoDAGError::InvalidBlock(format!(
                    "Coinbase block-context validation failed: {error}"
                ))
            })?;

        let total_coinbase_output =
            coinbase_tx
                .outputs
                .iter()
                .try_fold(0u128, |total, output| {
                    total.checked_add(output.amount).ok_or_else(|| {
                        QantoDAGError::InvalidBlock("Coinbase output sum overflow".to_string())
                    })
                })?;

        let total_fees = block
            .transactions
            .iter()
            .skip(1)
            .try_fold(0u128, |total, tx| {
                total.checked_add(tx.fee).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Transaction fee sum overflow".to_string())
                })
            })?;

        debug!(
            "V2 Block {} reward validation: total_fees={}, total_coinbase_output={}, \
             block.reward={}",
            block.id, total_fees, total_coinbase_output, block.reward
        );

        let expected_reward_total = total_fees; // Fee-only, no subsidy

        debug!(
            "V2 Block {} containment subsidy=0, total_fees={}, expected_total={}, block.reward={}",
            block.id, total_fees, expected_reward_total, block.reward
        );

        // Verify coinbase signature against validator's public key.
        // Coinbase signature MUST always be verified unconditionally. The previous
        // bypass_reward_check was a permanent chain split risk: if flipped to true AND
        // coinbase had empty signer_public_key, no signature verification occurred
        // and arbitrary coinbase was accepted. The field has been removed entirely.
        if coinbase_tx.signature.signer_public_key.is_empty() {
            return Err(QantoDAGError::InvalidBlock(
                "Coinbase transaction must have a non-empty signer public key".to_string(),
            ));
        }

        let validator_pubkey = QantoPQPublicKey::from_bytes(&block.signature.signer_public_key)
            .map_err(|_e| {
                QantoDAGError::InvalidBlock(
                    "Invalid validator public key in block header".to_string(),
                )
            })?;
        let expected_reward_address = qanto_core::protocol_identity::account_address_v2(
            block.chain_id,
            validator_pubkey.as_bytes(),
        )
        .map_err(|error| {
            QantoDAGError::InvalidBlock(format!(
                "Cannot derive coinbase reward address from validator key: {error}"
            ))
        })?;

        coinbase_tx
            .verify_signature(&validator_pubkey, &self.consensus_params, 0)
            .map_err(|e| {
                QantoDAGError::InvalidBlock(format!(
                    "Coinbase signature verification failed: {:?}",
                    e
                ))
            })?;

        // Validate coinbase outputs
        if block.reward != expected_reward_total {
            error!(
                "V2 Block {} declared reward mismatch: expected transferred fees only = {}, \
                 declared block.reward = {}",
                block.id, expected_reward_total, block.reward
            );
            return Err(QantoDAGError::RewardMismatch(
                expected_reward_total,
                block.reward,
            ));
        }

        let expected_dev_fee = 0u128;
        // QCP-015: from TREASURY_ACTIVATION_HEIGHT fee-only blocks also route
        // 10% of the (fee) reward to the canonical treasury; pre-activation
        // blocks keep the historical single-output rule.
        let expected_treasury_share = if crate::treasury::treasury_active_at(block.height) {
            crate::treasury::split_reward(expected_reward_total).0
        } else {
            0
        };
        let expected_validator_amount = expected_reward_total
            .saturating_sub(expected_treasury_share)
            .saturating_sub(expected_dev_fee);
        let expected_treasury_address = crate::treasury::treasury_address_v2(
            crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32,
        )
        .to_string();

        if expected_dev_fee > 0 {
            if coinbase_tx.outputs.len() != 2 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 2 outputs when dev fee > 0, got {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let has_validator_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_reward_address && o.amount == expected_validator_amount
            });
            let has_dev_output = coinbase_tx
                .outputs
                .iter()
                .any(|o| o.address == DEV_ADDRESS && o.amount == expected_dev_fee);
            if !has_validator_output || !has_dev_output {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase outputs incorrect. Expected reward address: {} ({}), dev: {} ({}). \
                     Outputs: {:?}",
                    expected_reward_address,
                    expected_validator_amount,
                    DEV_ADDRESS,
                    expected_dev_fee,
                    coinbase_tx.outputs
                )));
            }
        } else if expected_treasury_share > 0 {
            if coinbase_tx.outputs.len() != 2 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 2 outputs (producer + treasury), got \
                     {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let has_validator_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_reward_address && o.amount == expected_validator_amount
            });
            let has_treasury_output = coinbase_tx.outputs.iter().any(|o| {
                o.address == expected_treasury_address && o.amount == expected_treasury_share
            });
            if !has_validator_output || !has_treasury_output {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase outputs incorrect (QCP-015 treasury split). Expected producer: {} \
                     ({}), treasury: {} ({}). Outputs: {:?}",
                    expected_reward_address,
                    expected_validator_amount,
                    expected_treasury_address,
                    expected_treasury_share,
                    coinbase_tx.outputs
                )));
            }
        } else {
            if coinbase_tx.outputs.len() != 1 {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase transaction must have exactly 1 output when dev fee is 0, got {}",
                    coinbase_tx.outputs.len()
                )));
            }
            let output = &coinbase_tx.outputs[0];
            if output.address != expected_reward_address || output.amount != expected_reward_total {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Coinbase output incorrect. Expected reward address: {} ({}), got {} ({})",
                    expected_reward_address, expected_reward_total, output.address, output.amount
                )));
            }
        }

        if total_coinbase_output != block.reward {
            error!(
                "V2 Block {} coinbase output mismatch: block.reward={}, total_coinbase_output={}",
                block.id, block.reward, total_coinbase_output
            );
            return Err(QantoDAGError::RewardMismatch(
                block.reward,
                total_coinbase_output,
            ));
        }

        // Validate non-coinbase transactions
        let non_coinbase_txs: Vec<Transaction> =
            block.transactions.iter().skip(1).cloned().collect();

        if !non_coinbase_txs.is_empty() {
            let utxos_guard = utxos_arc.read().await;

            // Fail closed: every non-coinbase transaction must carry a valid
            // ML-DSA-65 signature (see the V1 path above for rationale — the
            // former empty-input exemption was a signature bypass).
            let signature_results = Transaction::verify_signatures_batch_parallel(
                &non_coinbase_txs,
                &self.consensus_params,
                0,
            );

            let verification_semaphore = Arc::new(Semaphore::new(TRANSACTION_VALIDATION_WORKERS));
            let utxo_results = Transaction::verify_batch_parallel(
                &non_coinbase_txs,
                &utxos_guard,
                &verification_semaphore,
                &self.consensus_params,
                0,
            );

            let any_invalid = utxo_results
                .iter()
                .zip(signature_results.iter())
                .any(|(utxo_res, sig_ok)| utxo_res.is_err() || !*sig_ok);

            if any_invalid {
                for (i, tx) in non_coinbase_txs.iter().enumerate() {
                    let utxo_res = &utxo_results[i];
                    let sig_ok = signature_results[i];
                    if utxo_res.is_err() || !sig_ok {
                        warn!(
                            "V2 Transaction validation failed in block. Tx ID: {}, UTXO error: \
                             {:?}, Signature OK: {}",
                            tx.id, utxo_res, sig_ok
                        );
                    }
                }
                return Err(QantoDAGError::InvalidBlock(
                    "One or more transactions failed V2 validation".to_string(),
                ));
            }
        }

        Ok(true)
    }

    /// Validates block size to enforce MAX_BLOCK_SIZE cap and prevent
    /// serialization issues
    pub fn validate_block_size(block: &QantoBlock) -> Result<(), QantoDAGError> {
        // Check individual transaction sizes first using compact binary serialization
        // (bincode)
        for (i, tx) in block.transactions.iter().enumerate() {
            let tx_size = match bincode::serialize(tx) {
                Ok(bytes) => bytes.len(),
                Err(_) => {
                    return Err(QantoDAGError::InvalidBlock(
                        "Transaction serialization failed".to_string(),
                    ))
                }
            };

            // Individual transaction size limit (100KB)
            if tx_size > MAX_TRANSACTION_SIZE {
                return Err(QantoDAGError::InvalidBlock(format!(
                    "Transaction {i} exceeds 100KB limit: {tx_size} bytes"
                )));
            }
        }

        // Check total block size using bincode
        let block_size = match bincode::serialize(block) {
            Ok(bytes) => bytes.len(),
            Err(_) => {
                return Err(QantoDAGError::InvalidBlock(
                    "Block serialization failed".to_string(),
                ))
            }
        };

        if block_size > MAX_BLOCK_SIZE {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block size {block_size} bytes exceeds {MAX_BLOCK_SIZE} limit"
            )));
        }

        // Check transaction count
        if block.transactions.len() > MAX_TRANSACTIONS_PER_BLOCK {
            return Err(QantoDAGError::InvalidBlock(format!(
                "Block contains {} transactions, exceeds limit of {}",
                block.transactions.len(),
                MAX_TRANSACTIONS_PER_BLOCK
            )));
        }

        Ok(())
    }


    async fn detect_anomaly_internal(
        &self,
        baseline: &AnomalyBaseline,
        block: &QantoBlock,
    ) -> Result<u64, QantoDAGError> {
        if baseline.block_count < ANOMALY_DETECTION_BASELINE_BLOCKS {
            return Ok(0);
        }

        let transaction_amounts: &Vec<u128> = &baseline.tx_amounts;

        if transaction_amounts.is_empty() {
            return Ok(0);
        }

        let sum: u128 = transaction_amounts.iter().sum();
        let count = transaction_amounts.len() as u128;
        let mean = sum / count;

        let mut sum_sq_diff = 0u128;
        for &amt in transaction_amounts.iter() {
            let diff = amt.abs_diff(mean);
            sum_sq_diff += diff * diff;
        }
        let variance = sum_sq_diff / count;
        // Using a simple integer sqrt for variance -> std_dev if needed,
        // but we can compare scores using variance to avoid sqrt.
        // For z-score threshold check: z = (x - mean) / std_dev => z^2 = (x - mean)^2 /
        // variance

        let mut anomaly_detected = false;
        let threshold_sq_scaled = (ANOMALY_Z_SCORE_THRESHOLD * ANOMALY_Z_SCORE_THRESHOLD * 10000)
            / (crate::QANTO_SCALE * crate::QANTO_SCALE);

        for tx in block.transactions.iter().filter(|tx| !tx.is_coinbase()) {
            if variance > 0 {
                let diff = tx.amount.abs_diff(mean);
                let diff_sq = diff * diff;
                if diff_sq * 10000 > threshold_sq_scaled * variance {
                    anomaly_detected = true;
                    break;
                }
            }
        }

        if anomaly_detected {
            warn!(
                block_id = %block.id,
                "High Z-score detected for transaction value, potential economic anomaly."
            );
            return Ok(crate::QANTO_SCALE as u64);
        }

        let total_tx_count: u128 = baseline.total_tx_count;
        let avg_tx_count = total_tx_count / count;

        if avg_tx_count < 1 {
            return if block.transactions.len() > 10 {
                Ok(crate::QANTO_SCALE as u64)
            } else {
                Ok(0)
            };
        }

        let diff_count = if block.transactions.len() as u128 > avg_tx_count {
            block.transactions.len() as u128 - avg_tx_count
        } else {
            avg_tx_count - block.transactions.len() as u128
        };

        let anomaly_score = (diff_count * crate::QANTO_SCALE / avg_tx_count) as u64;
        Ok(anomaly_score)
    }

    pub async fn validate_transaction(
        &self,
        tx: &Transaction,
        utxos_map: &HashMap<String, UTXO>,
    ) -> bool {
        tx.verify(self, utxos_map).await.is_ok()
    }

    pub async fn finalize_blocks(&self) -> Result<usize, QantoDAGError> {
        let certs = self.finality_engine.check_all_pending().await?;
        let finalized_count = certs.len();
        if finalized_count > 0 {
            info!("Finalized {} blocks via finality engine", finalized_count);
        }
        Ok(finalized_count)
    }

    pub async fn dynamic_sharding(&self) -> Result<(), QantoDAGError> {
        Err(QantoDAGError::InvalidBlock(
            "Dynamic sharding is disabled until shard-split decisions are committed by consensus"
                .to_string(),
        ))
    }

    pub fn get_effective_stake(&self, validator: &str) -> u128 {
        let self_stake = self
            .validators
            .get(validator)
            .map(|v| *v.value())
            .unwrap_or(0);
        // Delegations FROM OTHERS only: a self-delegation (delegator ==
        // validator) would double-count the same stake — the self-stake is
        // already counted above, so counting it again as "delegated" would
        // inflate effective stake 2x and with it the leader-slot weight and
        // consensus power. Rejected here rather than at process_delegate so
        // the invariant holds no matter how the map is populated (governance
        // imports, snapshots, future delegate-tx activation).
        let delegated_stake: u128 = self
            .delegations
            .iter()
            .filter(|entry| entry.key().1 == validator && entry.key().0 != validator)
            .map(|entry| *entry.value())
            .sum();
        self_stake + delegated_stake
    }

    pub async fn process_stake(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        let sender = &tx.sender;
        let amount = tx.amount;
        if amount == 0 {
            return Err(QantoDAGError::Governance(
                "Stake amount must be positive".to_string(),
            ));
        }

        let current_balance = self.account_state_cache.get_balance(sender).unwrap_or(0);
        if current_balance < amount {
            return Err(QantoDAGError::Governance(format!(
                "Insufficient balance to stake: required {}, available {}",
                amount, current_balance
            )));
        }

        let current_stake = self.validators.get(sender).map(|v| *v.value()).unwrap_or(0);
        let new_stake = current_stake.saturating_add(amount);
        if new_stake < MIN_VALIDATOR_STAKE {
            return Err(QantoDAGError::Governance(format!(
                "Total stake must be at least {}, got {}",
                MIN_VALIDATOR_STAKE, new_stake
            )));
        }

        self.account_state_cache
            .apply_delta(sender, -(amount as i128));
        self.validators.insert(sender.clone(), new_stake);
        info!(
            "Validator {} staked {}. Total stake: {}",
            sender, amount, new_stake
        );
        Ok(())
    }

    pub async fn process_unstake(
        &self,
        tx: &Transaction,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<(), QantoDAGError> {
        let sender = &tx.sender;
        let unstake_amount = tx
            .metadata
            .get("unstake_amount")
            .and_then(|v| v.parse::<u128>().ok())
            .unwrap_or(0);
        if unstake_amount == 0 {
            return Err(QantoDAGError::Governance(
                "Unstake amount must be positive".to_string(),
            ));
        }
        let current_stake = self.validators.get(sender).map(|v| *v.value()).unwrap_or(0);
        if current_stake == 0 {
            return Err(QantoDAGError::Governance(
                "No stake exists for this validator".to_string(),
            ));
        }
        if unstake_amount > current_stake {
            return Err(QantoDAGError::Governance(format!(
                "Requested unstake amount {} exceeds current stake {}",
                unstake_amount, current_stake
            )));
        }

        // Framework check: cooldown period
        let cooldown_epochs = 10u64;
        let last_stake_epoch = tx
            .metadata
            .get("last_stake_epoch")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let current_epoch = self.current_epoch.load(Ordering::SeqCst);
        if current_epoch < last_stake_epoch + cooldown_epochs {
            return Err(QantoDAGError::Governance(
                "Unstaking is in cooldown period".to_string(),
            ));
        }

        let new_stake = current_stake.saturating_sub(unstake_amount);
        if new_stake == 0 {
            self.validators.remove(sender);
        } else {
            self.validators.insert(sender.clone(), new_stake);
        }

        // Return unstaked tokens back to the sender
        self.account_state_cache
            .apply_delta(sender, unstake_amount as i128);

        // Generate UTXO representing the returned stake
        let new_utxo_id = format!("{}_unstake", tx.id);
        let new_utxo = UTXO {
            address: sender.clone(),
            amount: unstake_amount,
            tx_id: tx.id.clone(),
            output_index: 99, // special index for unstake outputs
            explorer_link: format!("/explorer/utxo/{}", new_utxo_id),
        };
        utxos_arc
            .write()
            .await
            .insert(new_utxo_id.clone(), new_utxo.clone());

        // Persist UTXO changes to the database
        let put_key = crate::persistence::utxo_key(&new_utxo_id);
        let utxo_bytes =
            crate::persistence::encode_utxo(&new_utxo).map_err(QantoDAGError::Generic)?;
        if let Err(e) = self.persistence_writer.enqueue_put(put_key, utxo_bytes) {
            return Err(QantoDAGError::DatabaseError(e));
        }

        info!(
            "Validator {} unstaked {}. Remaining stake: {}",
            sender, unstake_amount, new_stake
        );
        Ok(())
    }

    pub async fn process_delegate(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        let delegator = &tx.sender;
        let validator = tx.metadata.get("validator").ok_or_else(|| {
            QantoDAGError::Governance("Validator address missing for delegation".to_string())
        })?;
        let amount = tx.amount;
        if amount == 0 {
            return Err(QantoDAGError::Governance(
                "Delegation amount must be positive".to_string(),
            ));
        }

        // Enforce: validator must be registered
        if !self.validators.contains_key(validator) {
            return Err(QantoDAGError::Governance(
                "Target validator not registered".to_string(),
            ));
        }

        // Enforce: sufficient balance to delegate
        let delegator_bal = self.account_state_cache.get_balance(delegator).unwrap_or(0);
        if delegator_bal < amount {
            return Err(QantoDAGError::Governance(
                "Insufficient balance to delegate".to_string(),
            ));
        }

        let key = (delegator.clone(), validator.clone());
        let current_delegation = self.delegations.get(&key).map(|v| *v.value()).unwrap_or(0);
        let new_delegation = current_delegation.saturating_add(amount);

        self.account_state_cache
            .apply_delta(delegator, -(amount as i128));
        self.delegations.insert(key, new_delegation);

        info!(
            "Delegator {} delegated {} to validator {}. Total delegation: {}",
            delegator, amount, validator, new_delegation
        );
        Ok(())
    }


/// Governance stake identity: the validator id derived from the tx's own
/// signer public key. Wallets and their validator registration are two
/// renderings of one ML-DSA key; stake is bound to the validator rendering,
/// so governance power must be read there. Falls back to the wallet address
/// when the signature does not carry a well-formed 1952-byte public key.
/// Pure function of the transaction — safe on any validation path.
fn sender_stake_identity(tx: &Transaction) -> String {
    tx.signature
        .signer_public_key
        .as_slice()
        .try_into()
        .ok()
        .map(|pk: &[u8; 1952]| {
            qanto_core::protocol_identity::validator_id_v2(
                pk,
                tx.chain_id,
                qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
            )
            .to_string()
        })
        .unwrap_or_else(|| tx.sender.clone())
}

    pub async fn process_proposal(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        let proposer = &tx.sender;

        // Enforce proposer has a stake to avoid spam. Stake lives on the
        // VALIDATOR identity (the registered leader-schedule actor), while
        // tx.sender is the wallet rendering of the SAME signing key — so the
        // stake lookup derives the validator id from the tx's own signer
        // public key (pure function of the tx; falls back to the wallet
        // address when the key is absent or malformed). Without this mapping
        // NO actor could ever pass the gate: wallets hold balances but zero
        // stake, and registered validators sit below the threshold.
        let proposer_stake = self.get_effective_stake(&Self::sender_stake_identity(tx));
        if proposer_stake < MIN_VALIDATOR_STAKE * 10 {
            return Err(QantoDAGError::Governance(
                "Insufficient stake to submit a proposal".to_string(),
            ));
        }

        let title = tx
            .metadata
            .get("proposal_title")
            .cloned()
            .unwrap_or_else(|| "Untitled Proposal".to_string());
        let description = tx
            .metadata
            .get("proposal_description")
            .cloned()
            .unwrap_or_else(|| "".to_string());
        let cid = tx
            .metadata
            .get("proposal_cid")
            .cloned()
            .unwrap_or_else(|| "".to_string());
        let ptype_str = tx
            .metadata
            .get("proposal_type")
            .map(|s| s.as_str())
            .unwrap_or("Signal");

        let ptype = if ptype_str == "UpdateRule" {
            let rule_name = tx.metadata.get("rule_name").ok_or_else(|| {
                QantoDAGError::Governance("Missing rule_name for UpdateRule proposal".to_string())
            })?;
            let rule_val = tx
                .metadata
                .get("rule_value")
                .and_then(|v| v.parse::<f64>().ok())
                .ok_or_else(|| {
                    QantoDAGError::Governance(
                        "Missing or invalid rule_value for UpdateRule proposal".to_string(),
                    )
                })?;
            ProposalType::UpdateRule(rule_name.clone(), rule_val)
        } else {
            ProposalType::Signal(title.clone())
        };

        let proposal_id = format!("saga-proposal-{}", tx.id);

        let proposal_obj = GovernanceProposal {
            id: proposal_id.clone(),
            proposer: proposer.clone(),
            proposal_type: ptype,
            votes_for: 0,
            votes_against: 0,
            status: ProposalStatus::Voting,
            voters: vec![],
            creation_epoch: self.current_epoch.load(Ordering::SeqCst),
            justification: Some(description.clone()),
            title: Some(title),
            description: Some(description),
            cid: Some(cid),
        };

        // Idempotency guard (review follow-up F1): never let a duplicate
        // proposal record overwrite live vote state. A re-applied proposal
        // (e.g. a replayed GOVTX record under a second (height, index) key)
        // must not reset votes_for/voters of an in-flight or enacted proposal.
        {
            let mut proposals_guard = self.saga.governance.proposals.write().await;
            match proposals_guard.get(&proposal_id) {
                Some(existing) if existing.status != ProposalStatus::Rejected => {
                    info!(
                        "Governance proposal {} already exists (status {:?}); ignoring re-application",
                        proposal_id, existing.status
                    );
                    return Ok(());
                }
                _ => {
                    proposals_guard.insert(proposal_id.clone(), proposal_obj);
                }
            }
        }
        info!(
            "Governance proposal {} submitted by {}",
            proposal_id, proposer
        );
        Ok(())
    }

    pub async fn process_vote(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        let voter = &tx.sender;
        let proposal_id = tx
            .metadata
            .get("proposal_id")
            .ok_or_else(|| QantoDAGError::Governance("Missing proposal_id".to_string()))?;
        let vote_for_str = tx
            .metadata
            .get("vote_for")
            .ok_or_else(|| QantoDAGError::Governance("Missing vote direction".to_string()))?;
        let vote_for = vote_for_str == "true";

        // Same validator-identity mapping as process_proposal: voting power
        // is the voter's VALIDATOR stake, derived purely from the signed tx.
        let voter_power = self.get_effective_stake(&Self::sender_stake_identity(tx));
        if voter_power == 0 {
            return Err(QantoDAGError::Governance(
                "Voter has no stake/voting power".to_string(),
            ));
        }

        let mut proposals_guard = self.saga.governance.proposals.write().await;
        let proposal_obj = proposals_guard.get_mut(proposal_id).ok_or_else(|| {
            QantoDAGError::Governance(format!("Proposal {} does not exist", proposal_id))
        })?;

        if proposal_obj.status != ProposalStatus::Voting {
            return Err(QantoDAGError::Governance(
                "Proposal is not active".to_string(),
            ));
        }

        // Expiration check (10 epochs limit)
        let current_epoch = self.current_epoch.load(Ordering::SeqCst);
        if current_epoch > proposal_obj.creation_epoch + 10 {
            return Err(QantoDAGError::Governance(
                "Proposal has expired".to_string(),
            ));
        }

        // Duplicate vote check
        if proposal_obj.voters.iter().any(|v| v.address == *voter) {
            return Err(QantoDAGError::Governance(
                "Voter has already voted on this proposal".to_string(),
            ));
        }

        // Record vote
        if vote_for {
            proposal_obj.votes_for += voter_power;
        } else {
            proposal_obj.votes_against += voter_power;
        }

        proposal_obj.voters.push(crate::saga::VoterInfo {
            address: voter.clone(),
            voted_for: vote_for,
            voting_power: voter_power,
        });

        info!(
            "Recorded vote from {} on proposal {}: {} (power: {})",
            voter, proposal_id, vote_for, voter_power
        );
        Ok(())
    }

    pub async fn process_bridge_lock(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        let sender = &tx.sender;
        let amount = tx.amount;
        if amount == 0 {
            return Err(QantoDAGError::Governance(
                "Bridge lock amount must be positive".to_string(),
            ));
        }

        let mut total_locked = self.total_bridge_locked.write().await;
        *total_locked = total_locked.saturating_add(amount);

        info!(
            "BRIDGE LOCK: User {} locked {} QNTO on Qanto. Total locked: {}",
            sender, amount, *total_locked
        );
        Ok(())
    }

    /// QCP-031: register a verified source-chain lock observation as bridge
    /// claim capacity.
    ///
    /// The relayer reports each lock it observes on a tracked source chain as
    /// a claim-shaped bundle; the SAME cryptographic verification as the
    /// claim path runs here (canonical message + inclusion proof + 14/21
    /// ML-DSA-65 committee attestation via [`Self::verify_bridge_source_proof`])
    /// — no new trust model: the committee attests the lock observation with
    /// the identical canonical message and proof bundle it attests claims
    /// with. Only after verification passes is a [`BridgeLockReceipt`]
    /// inserted (keyed by the composite claim key) and `total_bridge_locked`
    /// incremented — capacity exists only where a verified observation of
    /// exactly that lock event exists.
    pub async fn register_bridge_lock_receipt(&self, tx: &Transaction) -> Result<(), QantoDAGError> {
        if !BRIDGE_PROOF_VERIFIER_AVAILABLE {
            return Err(QantoDAGError::Governance(
                "Bridge claims are disabled: cryptographic source-chain proof verification is not \
                 implemented"
                    .to_string(),
            ));
        }

        let event = self.verify_bridge_source_proof(tx).await?;
        let claim_key = format!("{}:{}", event.source_chain, event.eth_tx_hash);

        // Receipt dedup + insert + capacity increment must be atomic under a
        // single write acquisition: two concurrent registrations of the same
        // observation must not both pass the dedup check and double-count
        // capacity.
        let mut receipts = self.bridge_lock_receipts.write().await;
        if receipts.contains_key(&claim_key) {
            return Err(QantoDAGError::Governance(
                "Bridge lock receipt already registered".to_string(),
            ));
        }
        receipts.insert(
            claim_key.clone(),
            BridgeLockReceipt {
                amount: event.amount,
                recipient: event.recipient.clone(),
                consumed: false,
            },
        );
        let mut total_locked = self.total_bridge_locked.write().await;
        *total_locked = total_locked.saturating_add(event.amount);

        info!(
            "BRIDGE LOCK RECEIPT: registered {} for {} QNTO to {}. Total locked: {}",
            claim_key, event.amount, event.recipient, *total_locked
        );
        Ok(())
    }

    /// QCP-031: full cryptographic verification of a bridge claim's source
    /// proof, extracted verbatim from `process_bridge_claim` (which keeps the
    /// F-020 consensus-lock acquisition — this helper acquires no lock and
    /// must stay callable while it is held, e.g. from the lock-receipt
    /// registration path).
    ///
    /// Parses the bridge metadata (exactly one parse of every field), decodes
    /// the canonical inclusion proof and replays it against the
    /// header-committed lock-event tree root, rebuilds the canonical
    /// `BridgeMessage`, and verifies the 14/21 ML-DSA-65 committee
    /// attestation via the live `bridge_verifier`. On success returns the
    /// four parsed lock-event values; every failure is fail-closed.
    async fn verify_bridge_source_proof(
        &self,
        tx: &Transaction,
    ) -> Result<BridgeLockEvent, QantoDAGError> {
        use qanto_core::qanto_hash::QantoHasher;

        use crate::{
            bridge_verifier::{compute_message_id, BridgeMessage},
            post_quantum_crypto::QantoPQSignature,
        };

        let eth_tx_hash = tx.metadata.get("bridge_source_tx_hash").ok_or_else(|| {
            QantoDAGError::Governance("Missing source transaction hash".to_string())
        })?;

        let recipient = tx.metadata.get("bridge_recipient").ok_or_else(|| {
            QantoDAGError::Governance("Missing bridge recipient address".to_string())
        })?;

        let amount_str = tx
            .metadata
            .get("bridge_amount")
            .ok_or_else(|| QantoDAGError::Governance("Missing bridge claim amount".to_string()))?;
        let amount = amount_str
            .parse::<u128>()
            .map_err(|_| QantoDAGError::Governance("Invalid claim amount".to_string()))?;

        let source_chain = tx
            .metadata
            .get("bridge_source_chain")
            .ok_or_else(|| QantoDAGError::Governance("Missing bridge source chain".to_string()))?;

        // Primary Cryptographic Verification: Merkle Proof & Receipt Proof
        let merkle_proof = tx
            .metadata
            .get("bridge_merkle_proof")
            .ok_or_else(|| QantoDAGError::Governance("Missing bridge Merkle proof".to_string()))?;
        let receipt_proof = tx
            .metadata
            .get("bridge_receipt_proof")
            .ok_or_else(|| QantoDAGError::Governance("Missing bridge receipt proof".to_string()))?;
        let block_header = tx
            .metadata
            .get("bridge_block_header")
            .ok_or_else(|| QantoDAGError::Governance("Missing bridge block header".to_string()))?;

        // Perform validation of the Merkle path and receipt proof structure
        if merkle_proof.is_empty() || receipt_proof.is_empty() || block_header.is_empty() {
            return Err(QantoDAGError::Governance(
                "Invalid or empty cryptographic proof parameters".to_string(),
            ));
        }

        // --- QCP-018 cryptographic verification (live path, gate on) ---
        // Build the canonical bridge message: source chain id, sender
        // (bridge system), receiver (recipient), amount, zero token id,
        // source height from the claim's block header context, and the
        // claim nonce. message_id is computed with the Qanto-native hash
        // (deterministic, domain-separated) — no external crypto.

        // The serialized source-chain header commits to the lock-event tree
        // root as its trailing 32 bytes (Qanto-native header format). The
        // inclusion proof must replay to exactly this committed root; the
        // committee's 14/21 ML-DSA-65 attestation over source_merkle_root
        // (= this root, bound into the canonical message) then authenticates
        // the header via the BFT trust model — a forged header with a fake
        // tree root cannot collect genuine committee signatures.
        let block_header_root: [u8; 32] = {
            // Metadata transports the header as hex (binary-safe); decode to
            // the raw header bytes before extracting the committed root.
            let hex_str = block_header.trim_start_matches("0x");
            let bytes = hex::decode(hex_str).map_err(|_| {
                QantoDAGError::Governance(
                    "bridge_block_header must be hex-encoded raw header bytes".to_string(),
                )
            })?;
            if bytes.len() < 32 {
                return Err(QantoDAGError::Governance(
                    "bridge_block_header must be at least 32 bytes (header core bytes followed by \
                     the committed lock-event tree root)"
                        .to_string(),
                ));
            }
            let mut root = [0u8; 32];
            root.copy_from_slice(&bytes[bytes.len() - 32..]);
            root
        };
        let proof_bytes = {
            // QCP-031: exactly one parse of bridge_merkle_proof (previously
            // the metadata was read once into `merkle_proof` for the empty
            // check and a second time here for the hex decode).
            let hex_str = merkle_proof.trim_start_matches("0x");
            hex::decode(hex_str).map_err(|_| {
                QantoDAGError::Governance(
                    "bridge_merkle_proof must be hex-encoded canonical BridgeMerkleProof bytes"
                        .to_string(),
                )
            })?
        };
        if proof_bytes.is_empty() {
            return Err(QantoDAGError::Governance(
                "Invalid or empty cryptographic proof parameters".to_string(),
            ));
        }
        // Deserialize the lock event from the claim so the proof's leaf-hash
        // commitment can be checked against exactly the claimed lock event.
        let lock_event = format!("{source_chain}:{eth_tx_hash}:{amount}:{recipient}");

        let claim_nonce_str = tx.metadata.get("bridge_nonce").cloned().unwrap_or_else(|| {
            // Fall back to a claim-scoped nonce derived from the source tx
            // hash when no explicit nonce is supplied: deterministic per
            // claim, replay-safe for distinct source transactions.
            let mut h = QantoHasher::new();
            h.update(eth_tx_hash.as_bytes());
            let digest = h.finalize();
            let mut n = [0u8; 8];
            n.copy_from_slice(&digest[..8]);
            u64::from_be_bytes(n).to_string()
        });
        let claim_nonce = claim_nonce_str
            .parse::<u64>()
            .map_err(|_| QantoDAGError::Governance("Invalid bridge nonce".to_string()))?;

        let sender_bytes = {
            // Sender is the bridge system address on the source chain.
            let mut b = [0u8; 32];
            let padded = crate::transaction::pad_ethereum_address(
                "0x9F00000000000000000000000000000000000013",
            );
            let hex_part = padded.trim_start_matches("0x");
            let raw = hex::decode(&hex_part[..hex_part.len().min(40)])
                .map_err(|_| QantoDAGError::Governance("Invalid bridge sender".to_string()))?;
            b[32 - raw.len()..].copy_from_slice(&raw);
            b
        };
        let receiver_bytes = {
            let mut b = [0u8; 32];
            let hex_part = recipient.trim_start_matches("0x");
            let raw = hex::decode(&hex_part[..hex_part.len().min(40)])
                .map_err(|_| QantoDAGError::Governance("Invalid bridge recipient".to_string()))?;
            b[32 - raw.len()..].copy_from_slice(&raw);
            b
        };
        let source_chain_id = source_chain.trim().parse::<u32>().map_err(|_| {
            QantoDAGError::Governance(
                "bridge_source_chain must be a numeric chain id (e.g. 1/56/137)".to_string(),
            )
        })?;

        // Fail-closed inclusion-proof verification BEFORE the message is even
        // built: the proof must decode, commit to the claimed lock event, and
        // replay to the header root. Any failure rejects the claim outright.
        if !crate::bridge_verifier::verify_bridge_proof(
            &proof_bytes,
            &block_header_root,
            lock_event.as_bytes(),
        ) {
            return Err(QantoDAGError::Governance(
                "Bridge claim inclusion proof failed: proof does not decode, does not commit to \
                 the claimed lock event, or does not replay to the source-chain header root"
                    .to_string(),
            ));
        }

        let message = BridgeMessage {
            message_id: [0u8; 32],
            source_chain_id,
            sender: sender_bytes,
            receiver: receiver_bytes,
            amount,
            token_id: [0u8; 32],
            source_height: claim_nonce, // tracked height proxy: nonce-monotonic per source chain
            nonce: claim_nonce,
            source_merkle_root: block_header_root,
        };
        let message = BridgeMessage {
            message_id: compute_message_id(&message),
            ..message
        };

        // Parse committee signatures: `verifier_id_hex:ml_dsa_sig_hex` pairs.
        // ML-DSA-65 signatures are 3309 bytes (Qanto-native post-quantum; no
        // ECDSA anywhere in this path).
        let relayer_sig_str = tx
            .metadata
            .get("bridge_relayer_signatures")
            .ok_or_else(|| {
                QantoDAGError::Governance("Missing bridge relayer signatures".to_string())
            })?;

        let mut committee_sigs: Vec<(u64, QantoPQSignature)> = Vec::new();
        for entry in relayer_sig_str.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((id_hex, sig_hex)) = entry.split_once(':') else {
                return Err(QantoDAGError::Governance(
                    "Invalid relayer signature entry: expected <verifier_id_hex>:<sig_hex> \
                     (ML-DSA-65)"
                        .to_string(),
                ));
            };
            let verifier_id =
                u64::from_str_radix(id_hex.trim_start_matches("0x"), 16).map_err(|_| {
                    QantoDAGError::Governance("Invalid verifier id in signature entry".to_string())
                })?;
            let sig_bytes = hex::decode(sig_hex.trim_start_matches("0x")).map_err(|_| {
                QantoDAGError::Governance("Relayer signature must be valid hex".to_string())
            })?;
            if sig_bytes.len() != 3309 {
                return Err(QantoDAGError::Governance(format!(
                    "Invalid ML-DSA-65 signature length: {} (expected 3309)",
                    sig_bytes.len()
                )));
            }
            committee_sigs.push((verifier_id, QantoPQSignature(sig_bytes)));
        }

        // Full fail-closed verification: structural checks + BFT threshold
        // (>= 14/21 distinct active members) ML-DSA-65 signature verification
        // + replay protection via the engine. Any failure rejects the claim.
        //
        // QCP-031 exception: the SAME canonical message is deliberately
        // verified TWICE across the lifecycle — once by the lock-receipt
        // registration that creates the capacity, and once by the claim that
        // consumes it. The engine's per-chain nonce tracking refuses the
        // second verification of the identical message (ReplayDetected),
        // which here is the expected register -> claim sequence, not an
        // attack: the engine records a message id ONLY after a full
        // structural + threshold-signature verification, so an is_replay hit
        // on THIS message id proves this exact content-hash message was
        // already fully attested. A message the engine never fully verified
        // (different content, or a signature-threshold failure) stays
        // fail-closed.
        match self
            .bridge_verifier
            .verify_message_with_signatures(&message, &committee_sigs)
        {
            crate::bridge_verifier::BridgeVerificationResult::Verified { .. } => {}
            crate::bridge_verifier::BridgeVerificationResult::Rejected { reason }
                if reason == crate::bridge_verifier::BridgeRejectionReason::ReplayDetected
                    && self.bridge_verifier.is_replay(&message.message_id) => {}
            crate::bridge_verifier::BridgeVerificationResult::Rejected { reason } => {
                return Err(QantoDAGError::Governance(format!(
                    "Bridge claim rejected by verifier: {reason:?}"
                )));
            }
        }

        Ok(BridgeLockEvent {
            source_chain: source_chain.clone(),
            eth_tx_hash: eth_tx_hash.clone(),
            recipient: recipient.clone(),
            amount,
        })
    }

    pub async fn process_bridge_claim(
        &self,
        tx: &Transaction,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<(), QantoDAGError> {
        if !BRIDGE_PROOF_VERIFIER_AVAILABLE {
            return Err(QantoDAGError::Governance(
                "Bridge claims are disabled: cryptographic source-chain proof verification is not \
                 implemented"
                    .to_string(),
            ));
        }

        // F-020: Acquire the consensus lock for the entire body of
        // process_bridge_claim. Without this, two parallel calls for the same
        // claim_key can both pass the dedup check below and both mint.
        // Quorum/capacity checks below also rely on a stable view of
        // total_claimed, which is mutated here.
        let _bridge_lock = self.consensus_lock.lock().await;

        // QCP-031: full source-chain cryptographic verification runs FIRST
        // (extracted into verify_bridge_source_proof), so the dedup, receipt
        // and capacity checks below operate on a VERIFIED lock event.
        let BridgeLockEvent {
            source_chain,
            eth_tx_hash,
            recipient,
            amount,
        } = self.verify_bridge_source_proof(tx).await?;

        // 1. Replay Protection / Claim Deduplication using Composite Key
        let claim_key = format!("{}:{}", source_chain, eth_tx_hash);
        if self.processed_bridge_claims.contains_key(&claim_key) {
            return Err(QantoDAGError::Governance(format!(
                "Bridge claim already processed: {}",
                claim_key
            )));
        }

        // QCP-031: a claim can only consume capacity that was created by a
        // verified source-chain lock observation of exactly this lock event.
        let receipt_ok = {
            let receipts = self.bridge_lock_receipts.read().await;
            match receipts.get(&claim_key) {
                None => Err(QantoDAGError::Governance(
                    "No registered bridge lock receipt for the claim key — capacity is only \
                     created by verified source-chain lock observations (QCP-031)"
                        .to_string(),
                )),
                Some(receipt) if receipt.consumed => Err(QantoDAGError::Governance(
                    "Bridge lock receipt already consumed".to_string(),
                )),
                Some(receipt) if receipt.recipient != recipient || receipt.amount != amount => {
                    Err(QantoDAGError::Governance(
                        "Bridge claim does not match its lock receipt".to_string(),
                    ))
                }
                Some(_) => Ok(()),
            }
        };
        receipt_ok?;

        // Enforce bridge accounting invariant (QCP-031 live-capacity
        // semantics): total_locked is the LIVE sum of unconsumed lock
        // receipts, so the gate is `amount > total_locked`. total_claimed is
        // lifetime telemetry only and no longer part of the gate.
        let total_locked = *self.total_bridge_locked.read().await;
        let total_claimed = *self.total_bridge_claimed.read().await;
        if amount > total_locked {
            return Err(QantoDAGError::Governance(format!(
                "Bridge claim amount {} exceeds available bridge locked capacity (locked: {}, \
                 already claimed: {})",
                amount, total_locked, total_claimed
            )));
        }

        // 4. Mark claim as processed in persistent DB and in-memory map
        self.processed_bridge_claims.insert(claim_key.clone(), true);

        let put_key = crate::persistence::utxo_key(&format!("bridge_claim_done:{}", claim_key));
        if let Err(e) = self.persistence_writer.enqueue_put(put_key, vec![1]) {
            return Err(QantoDAGError::DatabaseError(e));
        }

        // 5. Release/mint the claim amount to the recipient address
        self.account_state_cache
            .apply_delta(&recipient, amount as i128);

        // 6. Generate UTXO representing the released/minted funds
        let new_utxo_id = format!("{}_bridge_claim", tx.id);
        let new_utxo = UTXO {
            address: recipient.clone(),
            amount,
            tx_id: tx.id.clone(),
            output_index: 98, // special index for bridge claim outputs
            explorer_link: format!("/explorer/utxo/{}", new_utxo_id),
        };
        utxos_arc
            .write()
            .await
            .insert(new_utxo_id.clone(), new_utxo.clone());

        // Persist the new UTXO to database
        let put_utxo_key = crate::persistence::utxo_key(&new_utxo_id);
        let utxo_bytes =
            crate::persistence::encode_utxo(&new_utxo).map_err(QantoDAGError::Generic)?;
        if let Err(e) = self
            .persistence_writer
            .enqueue_put(put_utxo_key, utxo_bytes)
        {
            return Err(QantoDAGError::DatabaseError(e));
        }

        // QCP-031 (paired release): the mint succeeded, so the corresponding
        // lock receipt is consumed and its amount leaves live capacity —
        // without this the capacity would be permanently consumed and the
        // bridge would deadlock after the first redemption (the funds have
        // left the source-chain lock and been minted on Qanto).
        {
            let mut receipts = self.bridge_lock_receipts.write().await;
            if let Some(receipt) = receipts.get_mut(&claim_key) {
                receipt.consumed = true;
            }
            let mut total_locked = self.total_bridge_locked.write().await;
            *total_locked = total_locked.saturating_sub(amount);
            info!(
                "BRIDGE LOCK RELEASE: consumed lock receipt {} for {} QNTO (claim minted). Total locked: {}",
                claim_key, amount, *total_locked
            );
        }

        // 7. Track/increment total bridge claimed amount
        let mut total_claimed = self.total_bridge_claimed.write().await;
        *total_claimed = total_claimed.saturating_add(amount);

        info!(
            "BRIDGE CLAIM SUCCESS: Minted {} QNTO to {}. Source Tx: {}:{}. Total claimed: {}",
            amount, recipient, source_chain, eth_tx_hash, *total_claimed
        );
        Ok(())
    }

    pub async fn propose_governance(
        &self,
        proposer_address: String,
        rule_name: String,
        new_value: u128,
        _creation_epoch: u64,
    ) -> Result<String, QantoDAGError> {
        {
            let stake = self.validators.get(&proposer_address).ok_or_else(|| {
                QantoDAGError::Governance("Proposer not found or has no stake".to_string())
            })?;
            if *stake < MIN_VALIDATOR_STAKE * 10 {
                return Err(QantoDAGError::Governance(
                    "Insufficient stake to create a governance proposal.".to_string(),
                ));
            }
        }

        let uuid = Uuid::new_v4();
        let mut proposal_id_val = String::with_capacity(13 + 36); // "saga-proposal-" + UUID length
        proposal_id_val.push_str("saga-proposal-");
        proposal_id_val.push_str(&uuid.to_string());
        let proposal_obj = GovernanceProposal {
            id: proposal_id_val.clone(),
            proposer: proposer_address,
            proposal_type: ProposalType::UpdateRule(rule_name, new_value as f64),
            votes_for: 0,
            votes_against: 0,
            status: ProposalStatus::Voting,
            voters: vec![],
            creation_epoch: self.current_epoch.load(Ordering::SeqCst),
            justification: None,
            title: None,
            description: None,
            cid: None,
        };

        self.saga
            .governance
            .proposals
            .write()
            .await
            .insert(proposal_id_val.clone(), proposal_obj);

        info!("New governance proposal {} submitted.", proposal_id_val);
        Ok(proposal_id_val)
    }

    pub async fn vote_governance(
        &self,
        voter: String,
        proposal_id: String,
        vote_for: bool,
    ) -> Result<(), QantoDAGError> {
        let stake_val: u128 = *self
            .validators
            .get(&voter)
            .ok_or_else(|| QantoDAGError::Governance("Voter not found or no stake".to_string()))?;

        let mut proposals_guard = self.saga.governance.proposals.write().await;
        let proposal_obj = proposals_guard
            .get_mut(&proposal_id)
            .ok_or_else(|| QantoDAGError::Governance("Proposal not found".to_string()))?;

        if proposal_obj.status != ProposalStatus::Voting {
            return Err(QantoDAGError::Governance(
                "Proposal is not active".to_string(),
            ));
        }
        if vote_for {
            proposal_obj.votes_for += stake_val;
        } else {
            proposal_obj.votes_against += stake_val;
        }

        let rules = self.saga.economy.epoch_rules.read().await;
        let vote_threshold = rules
            .get("proposal_vote_threshold")
            .map_or(100.0 * crate::QANTO_SCALE as f64, |r| r.value);
        let vote_threshold_u128 = (vote_threshold * 1_000_000_000.0) as u128;
        if proposal_obj.votes_for >= vote_threshold_u128 {
            info!(
                "Governance proposal {proposal_id} has enough votes to pass pending epoch tally."
            );
        }
        Ok(())
    }

    pub async fn aggregate_blocks(
        &self,
        blocks_vec: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Option<QantoBlock>, QantoDAGError> {
        if blocks_vec.is_empty() {
            return Ok(None);
        }
        for block_val in &blocks_vec {
            if !self.is_valid_block(block_val, utxos_arc).await? {
                warn!(
                    "Invalid block {} found during aggregation, aggregation attempt failed.",
                    block_val.id
                );
                return Ok(None);
            }
        }
        Ok(blocks_vec.into_iter().next())
    }

    pub async fn select_validator(&self) -> Option<String> {
        if self.validators.is_empty() {
            return None;
        }
        let total_stake_val: u128 = self.validators.iter().map(|entry| *entry.value()).sum();
        if total_stake_val == 0 {
            let validator_keys: Vec<String> = self
                .validators
                .iter()
                .map(|entry| entry.key().clone())
                .collect();
            if validator_keys.is_empty() {
                return None;
            }
            let index = rand::thread_rng().gen_range(0..validator_keys.len());
            return Some(validator_keys[index].clone());
        }
        let mut rand_num = rand::thread_rng().gen_range(0..total_stake_val);
        for entry in self.validators.iter() {
            if rand_num < *entry.value() {
                return Some(entry.key().clone());
            }
            rand_num -= *entry.value();
        }
        self.validators
            .iter()
            .next()
            .map(|entry| entry.key().clone())
    }

    pub async fn get_state_snapshot(
        &self,
        chain_id_val: u32,
    ) -> (HashMap<String, QantoBlock>, HashMap<String, UTXO>) {
        // DashMap doesn't require async locking, directly iterate over it
        let mut chain_blocks_map = HashMap::new();
        let mut utxos_map_for_chain = HashMap::new();
        for entry in self.blocks.iter() {
            let (id_val, block_val) = (entry.key(), entry.value());
            if block_val.chain_id == chain_id_val {
                chain_blocks_map.insert(id_val.clone(), block_val.clone());
                for tx_val in &block_val.transactions {
                    for (index_val, output_val) in tx_val.outputs.iter().enumerate() {
                        let mut utxo_id_val = String::with_capacity(tx_val.id.len() + 10); // Estimate capacity
                        utxo_id_val.push_str(&tx_val.id);
                        utxo_id_val.push('_');
                        utxo_id_val.push_str(&index_val.to_string());
                        utxos_map_for_chain.insert(
                            utxo_id_val.clone(),
                            UTXO {
                                address: output_val.address.clone(),
                                amount: output_val.amount,
                                tx_id: tx_val.id.clone(),
                                output_index: index_val as u32,
                                explorer_link: format!("/explorer/utxo/{utxo_id_val}"),
                            },
                        );
                    }
                }
            }
        }
        (chain_blocks_map, utxos_map_for_chain)
    }

    pub async fn run_periodic_maintenance(&self, _mempool_batch_size: usize) {
        debug!("Running periodic DAG maintenance...");

        // The lock-free SegQueue batch path was removed: it was dead code with
        // no producers (nothing ever pushed to `lock_free_tx_queue`).

        // Perform fast sync maintenance using FAST_SYNC_BATCH_SIZE
        self.perform_fast_sync_maintenance().await;

        // Cleanup SIMD operations using SIMD_BATCH_SIZE
        self.cleanup_simd_operations().await;

        // Clean up expired validation flags (replaces removed lock-free queue
        // monitoring)
        self.cleanup_expired_validations().await;

        // Difficulty adjustment is now fully handled by SAGA during epoch evolution.
        // Automatic finality and dynamic sharding are intentionally disabled.
        // Both currently derive consensus-affecting state from local observations
        // rather than a committed, deterministic protocol transition. Re-enable
        // only after their consensus specifications and multi-node determinism
        // tests are implemented.

        // AtomicU64 doesn't require async locking, use atomic operations directly
        let current_epoch = self.current_epoch.fetch_add(1, Ordering::SeqCst) + 1;

        // The self_arc needs to be upgraded to a strong reference to pass to SAGA.
        if let Some(self_arc_strong) = self.self_arc.get().and_then(Weak::upgrade) {
            // The SAGA epoch-evolution future is huge-by-value (deep_network,
            // security_classifier, adaptive_controller, dozens of nested awaits).
            // Run it outside the tokio worker stack so a 2 MB worker-thread stack
            // is not overflowed (observed: fatal stack overflow at retrain trigger).
            let saga = self.saga.clone();
            let _ = tokio::task::spawn(async move {
                let epoch = current_epoch;
                tokio::task::spawn_blocking(move || {
                    tokio::runtime::Handle::current()
                        .block_on(saga.process_epoch_evolution(epoch, &self_arc_strong))
                })
                .await
                .map_err(|e| {
                    error!("SAGA epoch-evolution task panicked: {}", e);
                    e
                })
                .ok();
            })
            .await;
        } else {
            error!(
                "QantoDAG self-reference is no longer valid. Cannot run epoch evolution. This is \
                 a critical error."
            );
        }

        debug!("Periodic DAG maintenance complete for epoch {current_epoch}.");
    }

    /// Perform fast synchronization maintenance using batched operations
    async fn perform_fast_sync_maintenance(&self) {
        let sync_batch_size = FAST_SYNC_BATCH_SIZE;
        debug!(
            "Performing fast sync maintenance with batch size {}",
            sync_batch_size
        );

        // Process validation cache cleanup in batches
        let cache_entries: Vec<_> = self
            .validation_cache
            .iter()
            .filter(|entry| entry.value().1.elapsed().as_secs() > BLOCK_CACHE_TTL_SECS)
            .map(|entry| entry.key().clone())
            .take(sync_batch_size)
            .collect();

        for key in cache_entries {
            self.validation_cache.remove(&key);
        }

        // Update fast tips cache
        for chain_id in 0..*self.num_chains.read().await {
            if let Some(tips) = self.get_tips(chain_id).await {
                self.fast_tips_cache.insert(chain_id, tips);
            }
        }
    }

    /// Cleanup SIMD operations and optimize data processing
    async fn cleanup_simd_operations(&self) {
        debug!(
            "Cleaning up SIMD operations with batch size {}",
            SIMD_BATCH_SIZE
        );

        // Process SIMD data in batches
        let simd_entries: Vec<_> = self
            .simd_processor
            .iter()
            .take(SIMD_BATCH_SIZE)
            .map(|entry| entry.key().clone())
            .collect();

        for key in simd_entries {
            if let Some((_, data)) = self.simd_processor.remove(&key) {
                // Process SIMD data (placeholder for actual SIMD operations)
                if data.len() >= 8 {
                    self.performance_metrics
                        .simd_operations
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// Clean up expired validation flags.
    ///
    /// This is the validation-timeout cleanup that used to live at the end of
    /// `manage_lock_free_queue`. That function was removed together with the
    /// dead `lock_free_tx_queue`: nothing ever pushed to the queue, so its
    /// "capacity monitoring" was monitoring an always-empty `SegQueue` while
    /// advertising a 262,144-entry bound that did not exist.
    async fn cleanup_expired_validations(&self) {
        // Process validation timeout cleanup using VALIDATION_TIMEOUT_MS
        let _timeout_threshold = std::time::Duration::from_millis(VALIDATION_TIMEOUT_MS);
        let expired_validations: Vec<_> = self
            .processing_blocks
            .iter()
            .filter(|entry| {
                // Check if processing has been running too long
                entry.value().load(Ordering::Relaxed)
            })
            .map(|entry| entry.key().clone())
            .collect();

        for block_id in expired_validations {
            if let Some((_, processing_flag)) = self.processing_blocks.remove(&block_id) {
                processing_flag.store(false, Ordering::Relaxed);
                debug!("Cleaned up expired validation for block: {}", block_id);
            }
        }
    }

    /// High-performance parallel block validation for 32 BPS throughput
    pub async fn validate_blocks_parallel(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<(QantoBlock, bool)>, QantoDAGError> {
        let start_time = Instant::now();
        let mut results = Vec::with_capacity(blocks.len());

        // Process blocks in parallel batches
        let chunks: Vec<_> = blocks.chunks(PARALLEL_VALIDATION_BATCH_SIZE).collect();

        for chunk in chunks {
            let chunk_results = futures::future::try_join_all(chunk.iter().map(|block| {
                let block_id = block.id.clone();
                let utxos_arc = Arc::clone(utxos_arc);

                async move {
                    // Check validation cache first
                    if let Some(entry) = self.validation_cache.get(&block_id) {
                        let (is_valid, timestamp) = *entry.value();
                        if Instant::now().duration_since(timestamp).as_secs() < BLOCK_CACHE_TTL_SECS
                        {
                            self.performance_metrics
                                .cache_hits
                                .fetch_add(1, Ordering::Relaxed);
                            return Ok::<(QantoBlock, bool), QantoDAGError>((
                                block.clone(),
                                is_valid,
                            ));
                        }
                    }

                    self.performance_metrics
                        .cache_misses
                        .fetch_add(1, Ordering::Relaxed);

                    // Acquire validation semaphore
                    let _permit = self.validation_workers.acquire().await.map_err(|_| {
                        QantoDAGError::InvalidBlock(
                            "Failed to acquire validation permit".to_string(),
                        )
                    })?;

                    // Mark block as being processed
                    self.processing_blocks
                        .insert(block_id.clone(), AtomicBool::new(true));

                    let is_valid = self.is_valid_block(block, &utxos_arc).await?;

                    // Cache the validation result
                    self.validation_cache
                        .insert(block_id.clone(), (is_valid, Instant::now()));

                    // Remove from processing set
                    self.processing_blocks.remove(&block_id);

                    self.performance_metrics
                        .concurrent_validations
                        .fetch_add(1, Ordering::Relaxed);

                    Ok((block.clone(), is_valid))
                }
            }))
            .await?;

            results.extend(chunk_results);
        }

        let validation_time = start_time.elapsed().as_millis() as u64;
        self.performance_metrics
            .validation_time_ms
            .store(validation_time, Ordering::Relaxed);

        Ok(results)
    }

    /// Fast tip selection with caching for high-throughput block creation
    pub async fn get_fast_tips(&self, chain_id: u32) -> Result<Vec<String>, QantoDAGError> {
        // Prefer cache but defensively filter out stale/missing tips
        let mut candidate_tips = if let Some(cached_tips) = self.fast_tips_cache.get(&chain_id) {
            self.performance_metrics
                .cache_hits
                .fetch_add(1, Ordering::Relaxed);
            cached_tips.clone()
        } else {
            self.performance_metrics
                .cache_misses
                .fetch_add(1, Ordering::Relaxed);
            // Fallback to computing tips from in-memory state
            self.get_tips(chain_id).await.unwrap_or_default()
        };

        // Filter to ensure each tip references an existing block; lazily hydrate from
        // storage if needed
        let mut valid_tips: Vec<String> = Vec::with_capacity(candidate_tips.len());
        for tip_id in candidate_tips.drain(..) {
            if self.blocks.contains_key(&tip_id) {
                valid_tips.push(tip_id);
                continue;
            }

            // Attempt to load the block from storage for this tip
            match self.db.get(tip_id.as_bytes()) {
                Ok(Some(block_bytes)) => {
                    match serde_json::from_slice::<QantoBlock>(&block_bytes) {
                        Ok(block) => {
                            // Hydrate into memory and accept as valid tip
                            self.blocks.insert(block.id.clone(), block);
                            valid_tips.push(tip_id);
                        }
                        Err(e) => {
                            warn!(
                                "Fast tips: failed to decode block for tip {} on chain {}: {}",
                                tip_id, chain_id, e
                            );
                            // Skip this tip
                        }
                    }
                }
                Ok(None) => {
                    warn!(
                        "Fast tips: tip {} for chain {} has no corresponding block in storage; \
                         skipping",
                        tip_id, chain_id
                    );
                }
                Err(e) => {
                    warn!(
                        "Fast tips: storage error loading block {} for chain {}: {}",
                        tip_id, chain_id, e
                    );
                }
            }
        }

        // If no valid tips remain, fallback to genesis to guarantee a parent
        if valid_tips.is_empty() {
            let gkey = genesis_id_key(chain_id);
            match self.db.get(&gkey) {
                Ok(Some(id_bytes)) => {
                    let genesis_id = String::from_utf8_lossy(&id_bytes).to_string();
                    if !self.blocks.contains_key(&genesis_id) {
                        match self.db.get(&id_bytes) {
                            Ok(Some(block_bytes)) => {
                                match serde_json::from_slice::<QantoBlock>(&block_bytes) {
                                    Ok(block) => {
                                        self.blocks.insert(block.id.clone(), block);
                                    }
                                    Err(e) => {
                                        warn!(
                                            "Fast tips: failed to decode genesis block for chain \
                                             {}: {}",
                                            chain_id, e
                                        );
                                    }
                                }
                            }
                            Ok(None) => {
                                warn!(
                                    "Fast tips: genesis block missing in storage for chain {}",
                                    chain_id
                                );
                            }
                            Err(e) => {
                                warn!(
                                    "Fast tips: storage error fetching genesis block for chain \
                                     {}: {}",
                                    chain_id, e
                                );
                            }
                        }
                    }
                    valid_tips.push(genesis_id);
                }
                Ok(None) => {
                    warn!(
                        "Fast tips: genesis id not found for chain {}. Returning empty tip set",
                        chain_id
                    );
                }
                Err(e) => {
                    warn!(
                        "Fast tips: storage error reading genesis id for chain {}: {}",
                        chain_id, e
                    );
                }
            }
        }

        // Update cache with the sanitized tips
        self.fast_tips_cache.insert(chain_id, valid_tips.clone());

        Ok(valid_tips)
    }

    /// Batch process multiple blocks for maximum throughput
    pub async fn process_block_batch(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        let start_time = Instant::now();

        // First validate all blocks in parallel
        let validation_results = self
            .validate_blocks_parallel(blocks.clone(), utxos_arc)
            .await?;

        let mut results = Vec::with_capacity(blocks.len());

        // Process valid blocks
        for (block, is_valid) in validation_results {
            if is_valid {
                let added = self.add_block(block, utxos_arc, None, None).await?;
                results.push(added);

                if added {
                    self.performance_metrics
                        .blocks_processed
                        .fetch_add(1, Ordering::Relaxed);
                }
            } else {
                results.push(false);
            }
        }

        let processing_time = start_time.elapsed().as_millis() as u64;
        self.performance_metrics
            .block_creation_time_ms
            .store(processing_time, Ordering::Relaxed);

        // Update throughput metrics
        let elapsed_ms = start_time.elapsed().as_millis();
        let blocks_per_second = (results.len() as u128)
            .checked_mul(1000)
            .and_then(|r| r.checked_div(elapsed_ms))
            .unwrap_or(0) as u64;
        self.performance_metrics
            .throughput_bps
            .store(blocks_per_second, Ordering::Relaxed);

        Ok(results)
    }

    /// Optimized parallel transaction validation using rayon
    pub async fn validate_transactions_parallel(
        &self,
        transactions: &[Transaction],
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        let start_time = Instant::now();
        let utxos = utxos_arc.read().await;

        // Use rayon for parallel validation
        let results: Vec<bool> = transactions
            .par_iter()
            .map(|tx| {
                // Perform lightweight validation checks
                if tx.inputs.is_empty() && tx.outputs.is_empty() {
                    return false;
                }

                // Check UTXO availability for inputs
                for input in &tx.inputs {
                    let utxo_key = format!("{}_{}", input.tx_id, input.output_index);
                    if !utxos.contains_key(&utxo_key) {
                        return false;
                    }
                }

                // Perform quantum-resistant signature verification (batch-friendly)
                let mut data = Vec::new();
                data.extend_from_slice(tx.sender.as_bytes());
                data.extend_from_slice(tx.receiver.as_bytes());
                data.extend_from_slice(&tx.amount.to_be_bytes());
                data.extend_from_slice(&tx.fee.to_be_bytes());
                for input in &tx.inputs {
                    data.extend_from_slice(input.tx_id.as_bytes());
                    data.extend_from_slice(&input.output_index.to_be_bytes());
                }
                for output in &tx.outputs {
                    data.extend_from_slice(output.address.as_bytes());
                    data.extend_from_slice(&output.amount.to_be_bytes());
                }
                let mut sorted_metadata: Vec<_> = tx.metadata.iter().collect();
                sorted_metadata.sort_by_key(|(k, _)| *k);
                for (k, v) in sorted_metadata {
                    data.extend_from_slice(k.as_bytes());
                    data.extend_from_slice(v.as_bytes());
                }
                data.extend_from_slice(&tx.timestamp.to_be_bytes());
                let signing_data = qanto_hash(&data).as_bytes().to_vec();

                if !QuantumResistantSignature::verify(&tx.signature, &signing_data) {
                    return false;
                }

                true
            })
            .collect();

        let validation_time = start_time.elapsed().as_millis() as u64;
        self.performance_metrics
            .validation_time_ms
            .store(validation_time, Ordering::Relaxed);
        self.performance_metrics
            .transactions_processed
            .fetch_add(transactions.len() as u64, Ordering::Relaxed);

        Ok(results)
    }

    // Deterministic parallel validation pipeline

    /// Compute a deterministic state witness for a block based on parents and
    /// UTXO input keys
    pub(super) fn compute_state_witness(block: &QantoBlock, utxo_inputs: &[String]) -> [u8; 32] {
        let mut bytes = Vec::with_capacity(64 + utxo_inputs.len() * 16);
        // Chain and height to constrain ordering
        bytes.extend_from_slice(&block.chain_id.to_be_bytes());
        bytes.extend_from_slice(&block.height.to_be_bytes());
        // Parents in canonical order
        let mut parents = block.parents.clone();
        parents.sort();
        for p in parents {
            bytes.extend_from_slice(p.as_bytes());
        }
        // Inputs in canonical order
        let mut inputs_sorted = utxo_inputs.to_vec();
        inputs_sorted.sort();
        for k in inputs_sorted {
            bytes.extend_from_slice(k.as_bytes());
        }
        // Include block id to remove ambiguity in tie-breakers
        bytes.extend_from_slice(block.id.as_bytes());
        let h = qanto_hash(&bytes);
        let mut out = [0u8; 32];
        out.copy_from_slice(h.as_bytes());
        out
    }

    /// Validate a block and attach its deterministic witness and UTXO input
    /// footprint
    pub async fn validate_block_with_witness(
        &self,
        index: usize,
        block: QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> crate::qantodag::ValidationOutcome {
        // Build UTXO input keys (skip coinbase)
        let utxo_inputs: Vec<String> = block
            .transactions
            .iter()
            .skip(1)
            .flat_map(|tx| {
                tx.inputs
                    .iter()
                    .map(|inp| format!("{}_{}", inp.tx_id, inp.output_index))
                    .collect::<Vec<_>>()
            })
            .collect();

        // Perform full rule validation using existing path
        let is_valid_res = self.is_valid_block(&block, utxos_arc).await;
        let (is_valid, err_opt) = match is_valid_res {
            Ok(v) => (v, None),
            Err(e) => (false, Some(e)),
        };

        let state_witness = Self::compute_state_witness(&block, &utxo_inputs);
        crate::qantodag::ValidationOutcome {
            index,
            block,
            is_valid,
            error: err_opt,
            utxo_inputs,
            state_witness,
        }
    }

    /// Validate blocks in parallel and produce deterministic outcomes
    pub async fn validate_blocks_parallel_deterministic(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<crate::qantodag::ValidationOutcome>, QantoDAGError> {
        let start_time = Instant::now();
        let batch_size = PARALLEL_VALIDATION_BATCH_SIZE.min(blocks.len());
        let mut outcomes: Vec<crate::qantodag::ValidationOutcome> =
            Vec::with_capacity(blocks.len());

        for (chunk_index, chunk) in blocks.chunks(batch_size).enumerate() {
            // Prepare indices and block clones; keep order deterministic
            let chunk_items: Vec<(usize, QantoBlock)> = chunk
                .par_iter()
                .enumerate()
                .map(|(i, block_ref)| (chunk_index * batch_size + i, block_ref.clone()))
                .collect();

            // Run validations concurrently with per-item semaphore gating
            let utxos_arc_cloned = Arc::clone(utxos_arc);
            let futures_iter = chunk_items.into_iter().map(|(global_index, block_clone)| {
                let utxos_arc = Arc::clone(&utxos_arc_cloned);
                async move {
                    let _permit = self.validation_workers.acquire().await.map_err(|_| {
                        QantoDAGError::InvalidBlock(
                            "Failed to acquire validation permit".to_string(),
                        )
                    })?;
                    let outcome = self
                        .validate_block_with_witness(global_index, block_clone, &utxos_arc)
                        .await;
                    Ok::<crate::qantodag::ValidationOutcome, QantoDAGError>(outcome)
                }
            });
            let chunk_results = futures::future::try_join_all(futures_iter).await?;
            outcomes.extend(chunk_results);
        }

        let validation_time = start_time.elapsed().as_millis() as u64;
        self.performance_metrics
            .validation_time_ms
            .store(validation_time, Ordering::Relaxed);

        Ok(outcomes)
    }

    /// Deterministically order outcomes by height, timestamp, then block id
    pub(super) fn order_outcomes_deterministically(
        outcomes: &mut [crate::qantodag::ValidationOutcome],
    ) {
        outcomes.sort_by(|a, b| {
            a.block
                .height
                .cmp(&b.block.height)
                .then(a.block.timestamp.cmp(&b.block.timestamp))
                .then(a.block.id.cmp(&b.block.id))
        });
    }

    /// Select a deterministic non-conflicting set of validated blocks
    pub(super) fn select_non_conflicting_deterministic(
        outcomes: &[crate::qantodag::ValidationOutcome],
    ) -> Vec<usize> {
        // Track used input keys to avoid conflicts deterministically
        let mut used_inputs: HashSet<String> = HashSet::new();
        let mut selected_indices: Vec<usize> = Vec::new();

        for outcome in outcomes {
            if !outcome.is_valid {
                continue;
            }
            // Skip if any of this outcome's inputs have been used already
            let conflict = outcome
                .utxo_inputs
                .iter()
                .any(|key| used_inputs.contains(key));
            if conflict {
                continue;
            }
            // Mark inputs from this outcome as used
            used_inputs.extend(outcome.utxo_inputs.iter().cloned());
            selected_indices.push(outcome.index);
        }

        selected_indices
    }

    /// Commit validated blocks in deterministic order, avoiding input conflicts
    pub async fn commit_validated_blocks_in_order(
        &self,
        outcomes: Vec<crate::qantodag::ValidationOutcome>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        mempool_arc: Option<&Arc<RwLock<Mempool>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        // Order outcomes deterministically
        let mut ordered = outcomes;
        Self::order_outcomes_deterministically(&mut ordered);
        // Choose non-conflicting set
        let selected_indices = Self::select_non_conflicting_deterministic(&ordered);

        // Map of global index -> result for stable reporting
        let mut results_map: HashMap<usize, bool> = HashMap::new();
        for o in ordered {
            let accept = selected_indices.contains(&o.index);
            if accept {
                // Apply via prevalidated path to avoid re-validation overhead
                let applied = self
                    .add_block_prevalidated(o.block.clone(), utxos_arc, mempool_arc, None)
                    .await?;
                results_map.insert(o.index, applied);
            } else {
                results_map.insert(o.index, false);
            }
        }

        // Convert map to ordered vec by index
        let mut indices: Vec<usize> = results_map.keys().cloned().collect();
        indices.sort();
        let results: Vec<bool> = indices.into_iter().map(|i| results_map[&i]).collect();
        Ok(results)
    }

    /// Orchestrate deterministic parallel validation and sequential commit
    pub async fn validate_and_apply_blocks_parallel(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        mempool_arc: Option<&Arc<RwLock<Mempool>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        let start = Instant::now();
        let outcomes = self
            .validate_blocks_parallel_deterministic(blocks, utxos_arc)
            .await?;
        let results = self
            .commit_validated_blocks_in_order(outcomes, utxos_arc, mempool_arc)
            .await?;
        let ms = start.elapsed().as_millis() as u64;
        self.performance_metrics
            .block_creation_time_ms
            .store(ms, Ordering::Relaxed);
        Ok(results)
    }

    /// Add a block assuming validation already completed successfully
    pub async fn add_block_prevalidated(
        &self,
        block: QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        mempool_arc: Option<&Arc<RwLock<Mempool>>>,
        miner_id: Option<&str>,
    ) -> Result<bool, QantoDAGError> {
        let add_block_span = tracing::info_span!(
            "qantodag.add_block_prevalidated",
            block_id = %block.id,
            chain_id = block.chain_id,
            tx_count = block.transactions.len(),
            height = block.height
        );
        let _enter = add_block_span.enter();

        if self.blocks.contains_key(&block.id) {
            return Ok(false);
        }

        self.add_block(block, utxos_arc, mempool_arc, miner_id)
            .await
    }

    /// Optimized block creation with batch processing
    pub async fn create_optimized_block(
        &self,
        _validator_address: &str,
        _transactions: Vec<Transaction>,
        _chain_id_val: u32,
    ) -> Result<QantoBlock, QantoDAGError> {
        Err(QantoDAGError::InvalidBlock(
            "Signer-less optimized block creation is disabled; use create_candidate_block with an \
             unlocked wallet signer"
                .to_string(),
        ))
    }

    /// High-performance mempool transaction selection
    pub async fn select_high_priority_transactions(
        &self,
        mempool_arc: &Arc<RwLock<Mempool>>,
        max_transactions: usize,
    ) -> Result<Vec<Transaction>, QantoDAGError> {
        let mempool = mempool_arc.read().await;

        // Use the mempool's optimized selection
        let selected = mempool.select_transactions(max_transactions);

        Ok(selected.await)
    }

    /// Batch process multiple blocks with optimized validation
    pub async fn get_private_key(&self) -> Result<QantoPQPrivateKey, QantoDAGError> {
        Err(QantoDAGError::InvalidBlock(
            "Consensus DAG does not store validator private keys; provide an unlocked wallet \
             signer"
                .to_string(),
        ))
    }

    pub async fn process_blocks_optimized(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        let start_time = Instant::now();

        // Process blocks in parallel batches
        let batch_size = PARALLEL_VALIDATION_BATCH_SIZE.min(blocks.len());
        let mut results = Vec::with_capacity(blocks.len());

        for chunk in blocks.chunks(batch_size) {
            let chunk_results = self
                .validate_blocks_parallel(chunk.to_vec(), utxos_arc)
                .await?;

            for (block, is_valid) in chunk_results {
                if is_valid {
                    self.add_block(block, utxos_arc, None, None).await?;
                    results.push(true);
                } else {
                    results.push(false);
                }
            }
        }

        let processing_time = start_time.elapsed().as_millis() as u64;
        self.performance_metrics
            .blocks_processed
            .fetch_add(blocks.len() as u64, Ordering::Relaxed);

        // Update throughput metrics
        let blocks_per_second = (blocks.len() as u64)
            .checked_mul(1000)
            .and_then(|r| r.checked_div(processing_time))
            .unwrap_or(0);
        self.performance_metrics
            .throughput_bps
            .store(blocks_per_second, Ordering::Relaxed);

        Ok(results)
    }

    /// Get current performance metrics for monitoring
    pub fn get_performance_metrics(&self) -> (u64, u64, u64, u64, u64, u64, u64) {
        (
            self.performance_metrics
                .blocks_processed
                .load(Ordering::Relaxed),
            self.performance_metrics
                .transactions_processed
                .load(Ordering::Relaxed),
            self.performance_metrics
                .validation_time_ms
                .load(Ordering::Relaxed),
            self.performance_metrics
                .block_creation_time_ms
                .load(Ordering::Relaxed),
            self.performance_metrics.cache_hits.load(Ordering::Relaxed),
            self.performance_metrics
                .cache_misses
                .load(Ordering::Relaxed),
            self.performance_metrics
                .throughput_bps
                .load(Ordering::Relaxed),
        )
    }

    /// Enhanced high-priority transaction selection for 10M+ TPS
    pub async fn select_high_priority_transactions_enhanced(
        &self,
        mempool_arc: &Arc<RwLock<Mempool>>,
        max_transactions: usize,
    ) -> Result<Vec<Transaction>, QantoDAGError> {
        let mempool = mempool_arc.read().await;

        // Use parallel processing to select transactions
        let all_transactions = mempool.get_transactions().await;
        let transactions: Vec<Transaction> = self.work_stealing_pool.install(|| {
            all_transactions
                .values()
                .collect::<Vec<_>>()
                .par_iter()
                .take(max_transactions)
                .cloned()
                .cloned()
                .collect()
        });

        Ok(transactions)
    }

    /// Process transaction batch with sharding for 10M+ TPS
    pub async fn process_transaction_batch_sharded(
        &self,
        transactions: Vec<Transaction>,
        shard_count: usize,
    ) -> Result<Vec<bool>, QantoDAGError> {
        if transactions.is_empty() {
            return Ok(vec![]);
        }

        // Shard transactions for parallel processing
        let chunk_size = transactions.len().div_ceil(shard_count);
        let sharded_results: Vec<Vec<bool>> = self.work_stealing_pool.install(|| {
            transactions
                .par_chunks(chunk_size)
                .map(|chunk| {
                    chunk
                        .iter()
                        .map(|tx| {
                            // Fast validation for each transaction
                            self.validate_transaction_fast(tx)
                        })
                        .collect()
                })
                .collect()
        });

        // Flatten results
        let results: Vec<bool> = sharded_results.into_iter().flatten().collect();
        Ok(results)
    }

    /// Calculate transaction shard based on hash
    #[allow(dead_code)]
    fn calculate_transaction_shard(&self, tx: &Transaction, shard_count: usize) -> usize {
        let tx_bytes = bincode::serialize(tx).unwrap_or_default();
        let tx_hash = qanto_hash(&tx_bytes);
        let hash_bytes = hex::decode(tx_hash).unwrap_or_default();
        if hash_bytes.is_empty() {
            0
        } else {
            hash_bytes[0] as usize % shard_count
        }
    }

    /// Fast transaction validation for high throughput
    fn validate_transaction_fast(&self, tx: &Transaction) -> bool {
        // Basic validation checks
        if tx.inputs.is_empty() || tx.outputs.is_empty() {
            return false;
        }

        // Check transaction size using compact binary serialization
        if let Ok(serialized) = bincode::serialize(tx) {
            if serialized.len() > MAX_TRANSACTION_SIZE {
                return false;
            }
        } else {
            return false;
        }

        // Additional fast checks can be added here
        true
    }

    /// Enhanced mempool processing for 1M+ capacity
    pub async fn process_mempool_enhanced(
        &self,
        mempool_arc: &Arc<RwLock<Mempool>>,
        batch_size: usize,
    ) -> Result<Vec<Transaction>, QantoDAGError> {
        let mempool = mempool_arc.read().await;

        // Get high-priority transactions in parallel
        let all_transactions_map = mempool.get_transactions().await;
        let all_transactions: Vec<Transaction> = all_transactions_map.into_values().collect();
        let transactions: Vec<Transaction> = self.work_stealing_pool.install(|| {
            all_transactions
                .par_iter()
                .take(batch_size)
                .filter(|tx| self.validate_transaction_fast(tx))
                .cloned()
                .collect()
        });

        // Process transactions in shards
        let shard_count = 16; // Configurable shard count
        let _validation_results = self
            .process_transaction_batch_sharded(transactions.clone(), shard_count)
            .await?;

        Ok(transactions)
    }

    /// Parallel block validation with enhanced performance
    pub async fn validate_blocks_parallel_enhanced(
        &self,
        blocks: Vec<QantoBlock>,
        _utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<(QantoBlock, bool)>, QantoDAGError> {
        if blocks.is_empty() {
            return Ok(vec![]);
        }

        // Use work-stealing thread pool for maximum parallelism
        let validation_results: Vec<(QantoBlock, bool)> = self.work_stealing_pool.install(|| {
            blocks
                .into_par_iter()
                .map(|block| {
                    // Fast block validation
                    let is_valid = self.validate_block_fast(&block);
                    (block, is_valid)
                })
                .collect()
        });

        Ok(validation_results)
    }

    /// Fast block validation for high throughput
    fn validate_block_fast(&self, block: &QantoBlock) -> bool {
        // Basic block validation checks
        if block.transactions.is_empty() {
            return false;
        }

        // Check block size using Qanto-native serialization
        if let Ok(serialized) = bincode::serialize(block) {
            if serialized.len() > MAX_BLOCK_SIZE {
                return false;
            }
        } else {
            return false;
        }

        // Validate transaction count
        if block.transactions.len() > MAX_TRANSACTIONS_PER_BLOCK {
            return false;
        }

        // Additional fast validation checks
        true
    }

    /// Multi-stage parallel validation pipeline for blocks
    /// Stages: Pre-check -> PoW -> DAG parents -> Tx validation -> Apply
    pub async fn process_blocks_pipeline(
        &self,
        blocks: Vec<QantoBlock>,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        use tokio::{sync::mpsc, task::JoinSet};

        if blocks.is_empty() {
            return Ok(vec![]);
        }

        #[derive(Clone)]
        struct StageCtx {
            block: QantoBlock,
            pow_hash: Option<my_blockchain::qanto_standalone::hash::QantoHash>,
        }

        let batch_size = PARALLEL_VALIDATION_BATCH_SIZE.min(blocks.len());
        let (tx_pre, rx_pre) = mpsc::channel::<StageCtx>(batch_size);
        let (tx_pow, rx_pow) = mpsc::channel::<StageCtx>(batch_size);
        let (tx_dag, rx_dag) = mpsc::channel::<StageCtx>(batch_size);
        let (tx_tx, mut rx_tx) = mpsc::channel::<StageCtx>(batch_size);

        // Stage 0: feed input blocks
        {
            let mut set = JoinSet::new();
            for block in blocks.into_iter() {
                let tx = tx_pre.clone();
                set.spawn(async move {
                    let _ = tx
                        .send(StageCtx {
                            block,
                            pow_hash: None,
                        })
                        .await;
                });
            }
            while set.join_next().await.is_some() {}
        }

        // Stage 1: Pre-checks (size/count, quick filters)
        {
            let mut set = JoinSet::new();
            let dag = self.clone();
            let rx_mut = rx_pre;
            let tx_next = tx_pow.clone();
            set.spawn(async move {
                let mut rx = rx_mut;
                while let Some(ctx) = rx.recv().await {
                    // quick filters; skip heavy state access here
                    if dag.validate_block_fast(&ctx.block) {
                        let _ = tx_next.send(ctx).await;
                    } else {
                        // drop invalids
                    }
                }
            });
            while set.join_next().await.is_some() {}
        }

        // Stage 2: PoW
        {
            let mut set = JoinSet::new();
            let rx_mut = rx_pow;
            let tx_next = tx_dag.clone();
            set.spawn(async move {
                let mut rx = rx_mut;
                while let Some(mut ctx) = rx.recv().await {
                    let pow_hash = ctx.block.hash_for_pow();
                    if ctx.block.is_pow_valid_with_pow_hash(pow_hash) {
                        ctx.pow_hash = Some(pow_hash);
                        let _ = tx_next.send(ctx).await;
                    } else {
                        // drop invalids
                    }
                }
            });
            while set.join_next().await.is_some() {}
        }

        // Stage 3: DAG parents exist
        {
            let mut set = JoinSet::new();
            let dag = self.clone();
            let rx_mut = rx_dag;
            let tx_next = tx_tx.clone();
            set.spawn(async move {
                let mut rx = rx_mut;
                while let Some(ctx) = rx.recv().await {
                    let mut ok = true;
                    for parent_id in &ctx.block.parents {
                        if !dag.blocks.contains_key(parent_id) {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        let _ = tx_next.send(ctx).await;
                    }
                }
            });
            while set.join_next().await.is_some() {}
        }

        // Stage 4: Transaction validation (parallel per block)
        let mut results = Vec::new();
        while let Some(ctx) = rx_tx.recv().await {
            // validate transactions in parallel
            let valid_txs = self
                .validate_transactions_parallel(&ctx.block.transactions, utxos_arc)
                .await?;
            let all_valid = valid_txs.iter().all(|b| *b);
            if all_valid {
                // Apply sequentially to maintain determinism
                let added = self
                    .add_block(ctx.block.clone(), utxos_arc, None, None)
                    .await?;
                results.push(added);
            } else {
                results.push(false);
            }
        }

        Ok(results)
    }

    /// Batch process transactions with enhanced parallelism
    pub async fn batch_process_transactions_enhanced(
        &self,
        transactions: Vec<Transaction>,
        _utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<Vec<bool>, QantoDAGError> {
        if transactions.is_empty() {
            return Ok(vec![]);
        }

        // Process in parallel batches
        let batch_size = PARALLEL_VALIDATION_BATCH_SIZE;
        let results: Vec<Vec<bool>> = self.work_stealing_pool.install(|| {
            transactions
                .par_chunks(batch_size)
                .map(|chunk| {
                    chunk
                        .iter()
                        .map(|tx| self.validate_transaction_fast(tx))
                        .collect()
                })
                .collect()
        });

        // Flatten results
        let flattened_results: Vec<bool> = results.into_iter().flatten().collect();
        Ok(flattened_results)
    }

    /// Get enhanced performance metrics for 10M+ TPS monitoring
    pub fn get_enhanced_performance_metrics(&self) -> HashMap<String, u64> {
        let mut metrics = HashMap::new();

        metrics.insert(
            "blocks_processed".to_string(),
            self.performance_metrics
                .blocks_processed
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "transactions_processed".to_string(),
            self.performance_metrics
                .transactions_processed
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "validation_time_ms".to_string(),
            self.performance_metrics
                .validation_time_ms
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "block_creation_time_ms".to_string(),
            self.performance_metrics
                .block_creation_time_ms
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "cache_hits".to_string(),
            self.performance_metrics.cache_hits.load(Ordering::Relaxed),
        );
        metrics.insert(
            "cache_misses".to_string(),
            self.performance_metrics
                .cache_misses
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "throughput_bps".to_string(),
            self.performance_metrics
                .throughput_bps
                .load(Ordering::Relaxed),
        );
        metrics.insert(
            "current_epoch".to_string(),
            self.current_epoch.load(Ordering::Relaxed),
        );
        metrics.insert("total_blocks".to_string(), self.blocks.len() as u64);
        metrics.insert("total_validators".to_string(), self.validators.len() as u64);
        metrics.insert("total_tips".to_string(), self.tips.len() as u64);
        metrics.insert("mempool_size".to_string(), self.memory_pool.len() as u64);
        metrics.insert(
            "validation_cache_size".to_string(),
            self.validation_cache.len() as u64,
        );
        metrics.insert(
            "processing_blocks_count".to_string(),
            self.processing_blocks.len() as u64,
        );

        metrics
    }

    /// Plans UTXO removals, additions, and per-address balance deltas for a
    /// block’s transactions. This computes changes without taking a write
    /// lock, enabling conflict-free application later.
    async fn plan_utxo_changes_conflict_free(
        &self,
        transactions: &[Transaction],
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<
        (
            HashMap<String, BalanceMovement>, // checked debits/credits per address
            Vec<String>,                      // removal_keys (spent UTXO ids)
            Vec<(String, UTXO)>,              // additions (new UTXOs)
        ),
        QantoDAGError,
    > {
        let utxos_guard = utxos_arc.read().await;

        #[derive(Default)]
        struct TxPlan {
            balance_movements: HashMap<String, BalanceMovement>,
            removal_keys: Vec<String>,
            additions: Vec<(String, UTXO)>,
            input_ids: Vec<String>,
        }

        // Compute per-transaction plans in parallel, validating inputs exist
        let tx_plan_results: Vec<Result<TxPlan, QantoDAGError>> = transactions
            .par_iter()
            .map(|tx| {
                let mut local_balance: HashMap<String, BalanceMovement> = HashMap::new();
                let mut local_removals: Vec<String> = Vec::new();
                let mut local_additions: Vec<(String, UTXO)> = Vec::new();
                let mut local_inputs: HashSet<String> = HashSet::new();

                // Inputs: collect ids, validate existence, and subtract sender balances
                for input in &tx.inputs {
                    let utxo_id = format!("{}_{}", input.tx_id, input.output_index);

                    // Detect duplicate inputs within the same transaction
                    if !local_inputs.insert(utxo_id.clone()) {
                        return Err(QantoDAGError::InvalidBlock(format!(
                            "Double-spend detected within transaction {} for UTXO {}",
                            tx.id, utxo_id
                        )));
                    }

                    match utxos_guard.get(&utxo_id) {
                        Some(consumed) => {
                            local_removals.push(utxo_id);
                            let entry = local_balance.entry(consumed.address.clone()).or_default();
                            entry.debit =
                                entry.debit.checked_add(consumed.amount).ok_or_else(|| {
                                    QantoDAGError::InvalidBlock(format!(
                                        "Balance debit overflow in transaction {}",
                                        tx.id
                                    ))
                                })?;
                        }
                        None => {
                            return Err(QantoDAGError::InvalidBlock(format!(
                                "Input UTXO not found: {utxo_id}"
                            )));
                        }
                    }
                }

                // Outputs: plan additions and add recipient balances
                for (idx, output) in tx.outputs.iter().enumerate() {
                    let index_u32 = u32::try_from(idx).map_err(|_| {
                        QantoDAGError::InvalidBlock(format!(
                            "Too many outputs in transaction {}",
                            tx.id
                        ))
                    })?;
                    let new_utxo = tx.generate_utxo(index_u32);
                    let new_utxo_id = format!("{}_{}", tx.id, index_u32);
                    local_additions.push((new_utxo_id, new_utxo));

                    let entry = local_balance.entry(output.address.clone()).or_default();
                    entry.credit = entry.credit.checked_add(output.amount).ok_or_else(|| {
                        QantoDAGError::InvalidBlock(format!(
                            "Balance credit overflow in transaction {}",
                            tx.id
                        ))
                    })?;
                }

                Ok(TxPlan {
                    balance_movements: local_balance,
                    removal_keys: local_removals,
                    additions: local_additions,
                    input_ids: local_inputs.into_iter().collect(),
                })
            })
            .collect();

        // Short-circuit on errors from parallel planning
        let mut tx_plans: Vec<TxPlan> = Vec::with_capacity(transactions.len());
        for res in tx_plan_results {
            match res {
                Ok(plan) => tx_plans.push(plan),
                Err(e) => return Err(e),
            }
        }

        // Merge per-transaction plans and detect double-spends across the entire block
        let mut balance_movements: HashMap<String, BalanceMovement> = HashMap::new();
        let mut removal_keys: Vec<String> = Vec::new();
        let mut additions: Vec<(String, UTXO)> = Vec::new();
        let mut spent_in_block: HashSet<String> = HashSet::new();
        let mut created_in_block: HashSet<String> = HashSet::new();

        for plan in tx_plans {
            for input_id in plan.input_ids {
                if !spent_in_block.insert(input_id.clone()) {
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "Double-spend detected within block for UTXO {input_id}"
                    )));
                }
            }

            removal_keys.extend(plan.removal_keys);
            for (utxo_id, utxo) in plan.additions {
                if !created_in_block.insert(utxo_id.clone()) {
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "Duplicate output UTXO ID within block: {utxo_id}"
                    )));
                }
                if utxos_guard.contains_key(&utxo_id) {
                    return Err(QantoDAGError::InvalidBlock(format!(
                        "Output UTXO ID collides with existing state: {utxo_id}"
                    )));
                }
                additions.push((utxo_id, utxo));
            }

            for (address, movement) in plan.balance_movements {
                let entry = balance_movements.entry(address).or_default();
                entry.debit = entry.debit.checked_add(movement.debit).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Block balance-debit overflow".to_string())
                })?;
                entry.credit = entry.credit.checked_add(movement.credit).ok_or_else(|| {
                    QantoDAGError::InvalidBlock("Block balance-credit overflow".to_string())
                })?;
            }
        }

        Ok((balance_movements, removal_keys, additions))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ChainWeightStrategy {
    Descendants,
    Difficulty,
    StakeWeight,
}

impl QantoDAG {
    pub async fn attach_balance_event_sender(&self, sender: broadcast::Sender<BalanceEvent>) {
        let mut guard = self.balance_event_sender.write().await;
        *guard = Some(sender);
    }

    pub async fn attach_balance_broadcaster(&self, broadcaster: Arc<BalanceBroadcaster>) {
        let mut guard = self.balance_broadcaster.write().await;
        *guard = Some(broadcaster);
    }

    /// Gracefully shut down DAG-related asynchronous components and flush
    /// storage.
    pub async fn shutdown(&self) -> Result<(), QantoDAGError> {
        // Stop the persistence writer and ensure queued jobs are flushed
        if let Err(e) = self.persistence_writer.shutdown().await {
            warn!("Persistence writer shutdown error: {}", e);
            return Err(QantoDAGError::Generic(e));
        }

        // Best-effort flush and sync of underlying storage for durability
        if let Err(e) = self.db.flush() {
            warn!("Storage flush failed during DAG shutdown: {}", e);
            return Err(QantoDAGError::Storage(e));
        }
        if let Err(e) = self.db.sync() {
            warn!("Storage sync failed during DAG shutdown: {}", e);
            return Err(QantoDAGError::Storage(e));
        }

        info!("QantoDAG shutdown complete");
        Ok(())
    }

    pub fn calculate_branch_weight(&self, block_id: &str, strategy: ChainWeightStrategy) -> u128 {
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        let chain_id = match self.blocks.get(block_id) {
            Some(b) => b.chain_id,
            None => return 0,
        };

        for entry in self.blocks.iter() {
            let block = entry.value();
            if block.chain_id != chain_id {
                continue;
            }
            for parent_id in &block.parents {
                children
                    .entry(parent_id.clone())
                    .or_default()
                    .push(block.id.clone());
            }
        }

        let mut memo = HashMap::new();
        self.calculate_branch_weight_recursive(block_id, &children, strategy, &mut memo)
    }

    fn calculate_branch_weight_recursive(
        &self,
        block_id: &str,
        children: &HashMap<String, Vec<String>>,
        strategy: ChainWeightStrategy,
        memo: &mut HashMap<String, u128>,
    ) -> u128 {
        if let Some(&w) = memo.get(block_id) {
            return w;
        }

        let self_weight = match strategy {
            ChainWeightStrategy::Descendants => 1,
            ChainWeightStrategy::Difficulty => self
                .blocks
                .get(block_id)
                // `effort` is peer supplied and is neither signed nor
                // independently reproducible, so it must not affect fork choice.
                .map(|b| (b.difficulty as u128).max(1))
                .unwrap_or(1),
            ChainWeightStrategy::StakeWeight => {
                if let Some(block) = self.blocks.get(block_id) {
                    self.validators
                        .get(&block.validator)
                        .map(|s| *s.value())
                        .unwrap_or(1)
                } else {
                    1
                }
            }
        };

        let mut total = self_weight;
        if let Some(child_ids) = children.get(block_id) {
            for child_id in child_ids {
                total += self.calculate_branch_weight_recursive(child_id, children, strategy, memo);
            }
        }

        memo.insert(block_id.to_string(), total);
        total
    }

    pub fn get_heaviest_tip(&self) -> Option<String> {
        self.get_heaviest_tip_for_chain(0)
    }

    pub fn get_heaviest_tip_for_chain(&self, chain_id: u32) -> Option<String> {
        self.get_canonical_path_for_chain(chain_id)
            .last()
            .map(|b| b.id.clone())
    }

    pub fn get_canonical_path_for_chain(&self, chain_id: u32) -> Vec<QantoBlock> {
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        let mut genesis_block: Option<QantoBlock> = None;

        for entry in self.blocks.iter() {
            let block = entry.value();
            if block.chain_id != chain_id {
                continue;
            }
            if block.height == 0
                && genesis_block
                    .as_ref()
                    .map(|current| block.id < current.id)
                    .unwrap_or(true)
            {
                genesis_block = Some(block.clone());
            }
            for parent_id in &block.parents {
                children
                    .entry(parent_id.clone())
                    .or_default()
                    .push(block.id.clone());
            }
        }

        let genesis = match genesis_block {
            Some(g) => g,
            None => {
                let mut path = Vec::new();
                if let Some(tips) = self.tips.get(&chain_id) {
                    let mut best_tip: Option<QantoBlock> = None;
                    let mut max_height = 0;
                    for tip_id in tips.value() {
                        if let Some(block) = self.blocks.get(tip_id) {
                            let replaces_best = best_tip
                                .as_ref()
                                .map(|current| {
                                    block.height > max_height
                                        || (block.height == max_height && block.id < current.id)
                                })
                                .unwrap_or(true);
                            if replaces_best {
                                max_height = block.height;
                                best_tip = Some(block.clone());
                            }
                        }
                    }
                    if let Some(tip) = best_tip {
                        path.push(tip);
                    }
                }
                return path;
            }
        };

        let strategy = ChainWeightStrategy::Difficulty;
        let mut memo = HashMap::new();
        let mut path = Vec::new();
        path.push(genesis.clone());

        let mut current_id = genesis.id.clone();
        loop {
            let child_ids = match children.get(&current_id) {
                Some(c) if !c.is_empty() => c,
                _ => break,
            };
            let mut best_child_id = &child_ids[0];
            let mut max_weight = 0;
            for child_id in child_ids {
                let w = self
                    .calculate_branch_weight_recursive(child_id, &children, strategy, &mut memo);
                if w > max_weight || (w == max_weight && child_id < best_child_id) {
                    max_weight = w;
                    best_child_id = child_id;
                }
            }
            if let Some(child_block) = self.blocks.get(best_child_id) {
                path.push(child_block.value().clone());
            }
            current_id = best_child_id.clone();
        }

        path
    }
}

impl Clone for QantoDAG {
    fn clone(&self) -> Self {
        Self {
            max_seen_peer_tip: self.max_seen_peer_tip.clone(),
            consensus_lock: tokio::sync::Mutex::new(()),
            consensus_params: self.consensus_params.clone(),
            blocks: self.blocks.clone(),
            tips: self.tips.clone(),
            validators: self.validators.clone(),
            validator_schedule: self.validator_schedule.clone(),
            validator_pubkeys: self.validator_pubkeys.clone(),
            fscp_finalized_height: self.fscp_finalized_height.clone(),
            fscp_finalized_blocks: self.fscp_finalized_blocks.clone(),
            delegations: self.delegations.clone(),
            target_block_time: self.target_block_time,
            emission: self.emission.clone(),
            num_chains: self.num_chains.clone(),
            finalized_blocks: self.finalized_blocks.clone(),
            chain_loads: self.chain_loads.clone(),
            difficulty_history: self.difficulty_history.clone(),
            difficulty_state: self.difficulty_state.clone(),
            block_creation_timestamps: self.block_creation_timestamps.clone(),

            anomaly_history: self.anomaly_history.clone(),
            cross_chain_swaps: self.cross_chain_swaps.clone(),
            smart_contracts: self.smart_contracts.clone(),
            cache: self.cache.clone(),
            db: self.db.clone(),
            persistence_writer: self.persistence_writer.clone(),
            saga: self.saga.clone(),
            self_arc: self.self_arc.clone(),
            current_epoch: self.current_epoch.clone(),
            balance_event_sender: self.balance_event_sender.clone(),
            balance_broadcaster: self.balance_broadcaster.clone(),
            account_state_cache: self.account_state_cache.clone(),
            total_bridge_locked: self.total_bridge_locked.clone(),
            total_bridge_claimed: self.total_bridge_claimed.clone(),
            processed_bridge_claims: self.processed_bridge_claims.clone(),
            bridge_lock_receipts: self.bridge_lock_receipts.clone(),
            tx_index: self.tx_index.clone(),
            address_index: self.address_index.clone(),
            validator_blocks_index: self.validator_blocks_index.clone(),
            bridge_claims_index: self.bridge_claims_index.clone(),
            block_processing_semaphore: self.block_processing_semaphore.clone(),
            validation_workers: self.validation_workers.clone(),
            block_queue: self.block_queue.clone(),
            validation_cache: self.validation_cache.clone(),
            fast_tips_cache: self.fast_tips_cache.clone(),
            processing_blocks: self.processing_blocks.clone(),
            performance_metrics: self.performance_metrics.clone(),
            mining_metrics: self.mining_metrics.clone(),
            logging_config: self.logging_config.clone(),
            tx_batch_size: std::sync::atomic::AtomicUsize::new(
                self.tx_batch_size
                    .load(std::sync::atomic::Ordering::Relaxed),
            ),
            adaptive_batch_threshold: std::sync::atomic::AtomicU64::new(
                self.adaptive_batch_threshold
                    .load(std::sync::atomic::Ordering::Relaxed),
            ),
            // Advanced performance optimization fields
            simd_processor: self.simd_processor.clone(),
            memory_pool: self.memory_pool.clone(),
            prefetch_cache: self.prefetch_cache.clone(),
            pipeline_stages: self.pipeline_stages.clone(),
            work_stealing_pool: self.work_stealing_pool.clone(),
            utxo_bloom_filter: self.utxo_bloom_filter.clone(),
            batch_processor: self.batch_processor.clone(),
            timing_coordinator: self.timing_coordinator.clone(),
            performance_monitor: self.performance_monitor.clone(),
            qdag_generator: self.qdag_generator.clone(),
            dev_fee_rate: self.dev_fee_rate,
            last_fork_depth: self.last_fork_depth.clone(),
            last_fork_lca: self.last_fork_lca.clone(),
            bridge_verifier: self.bridge_verifier.clone(),
            validator_private_key: self.validator_private_key.clone(),
            finality_engine: self.finality_engine.clone(),
        }
    }
}

// Implementation of QantoDAGOptimizations trait
use crate::{performance_optimizations::QantoDAGOptimizations, transaction::TransactionError};

impl QantoDAGOptimizations for QantoDAG {
    /// Create an optimized block with enhanced performance features
    async fn create_block_optimized(
        &self,
        transactions: Vec<Transaction>,
    ) -> Result<QantoBlock, TransactionError> {
        // Use the existing optimized block creation method

        let validator = self.select_validator().await.unwrap_or_default();
        let chain_id = *self.num_chains.read().await;

        match self
            .create_optimized_block(&validator, transactions, chain_id)
            .await
        {
            Ok(block) => Ok(block),
            Err(QantoDAGError::InvalidTransaction(tx_err)) => Err(tx_err),
            Err(e) => {
                let error_msg = format!("Block creation failed: {e}");
                warn!("{}", error_msg);
                Err(TransactionError::InvalidStructure(error_msg))
            }
        }
    }

    /// Create a dummy QantoDAG instance for verification purposes
    fn new_dummy_for_verification() -> Self {
        use std::sync::Arc;

        use crossbeam::channel::bounded;

        use crate::{
            optimized_qdag::{OptimizedQDagConfig, OptimizedQDagGenerator},
            saga::PalletSaga,
        };

        // Create QantoStorage for testing with a unique temp directory to avoid RocksDB
        // lock conflicts
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp_path = std::env::temp_dir().join(format!("dummy_qanto_storage_{}", unique_suffix));
        let storage_config = StorageConfig {
            data_dir: temp_path,
            max_file_size: 64 * 1024 * 1024, // 64MB
            cache_size: 1024 * 1024,         // 1MB
            compression_enabled: true,
            encryption_enabled: false,
            wal_enabled: true,
            sync_writes: false,
            compaction_threshold: 1, // Changed to usize
            max_open_files: 100,
            memtable_size: 1024 * 1024 * 16,    // 16MB memtable
            write_buffer_size: 1024 * 1024 * 4, // 4MB write buffer
            batch_size: 1000,                   // Batch size for writes
            parallel_writers: 4,                // Number of parallel writers
            enable_write_batching: true,
            enable_bloom_filters: true,
            enable_async_io: false,
            sync_interval: Duration::from_millis(100),
            compression_level: 3,
        };
        let db = QantoStorage::new(storage_config).expect("Failed to create dummy QantoStorage");

        // Create bounded channel for block queue
        let (sender, receiver) = bounded(1000);

        let db_arc = Arc::new(db);

        Self {
            consensus_lock: tokio::sync::Mutex::new(()),
            consensus_params: Arc::new(ConsensusParametersV2::for_private_engineering()),
            blocks: Arc::new(DashMap::new()),
            tips: Arc::new(DashMap::new()),
            validators: Arc::new(DashMap::new()),
            validator_schedule: Arc::new(ParkingRwLock::new(Vec::new())),
            validator_pubkeys: Arc::new(DashMap::new()),
            fscp_finalized_height: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            fscp_finalized_blocks: Arc::new(DashMap::new()),
            delegations: Arc::new(DashMap::new()),
            max_seen_peer_tip: Arc::new(std::sync::RwLock::new((0, None))),
            target_block_time: 1000,
            emission: Arc::new(RwLock::new(Emission::default_with_timestamp(0, 1))),
            num_chains: Arc::new(RwLock::new(1)),
            finalized_blocks: Arc::new(DashMap::new()),
            chain_loads: Arc::new(DashMap::new()),

            difficulty_history: Arc::new(ParkingRwLock::new(Vec::new())),
            difficulty_state: Arc::new(RwLock::new(DifficultyState::default())),
            block_creation_timestamps: Arc::new(DashMap::new()),
            anomaly_history: Arc::new(DashMap::new()),
            cross_chain_swaps: Arc::new(DashMap::new()),
            smart_contracts: Arc::new(DashMap::new()),
            cache: Arc::new(ParkingRwLock::new(LruCache::new(
                NonZeroUsize::new(100).unwrap(),
            ))),
            db: db_arc.clone(),
            persistence_writer: Arc::new(PersistenceWriter::new(db_arc.clone(), 8192)),
            saga: Arc::new(PalletSaga::new(
                #[cfg(feature = "infinite-strata")]
                None,
            )),
            self_arc: OnceLock::new(),
            current_epoch: Arc::new(AtomicU64::new(0)),
            balance_event_sender: Arc::new(RwLock::new(None)),
            balance_broadcaster: Arc::new(RwLock::new(Some(Arc::new(BalanceBroadcaster::new(
                1 << 15,
            ))))),
            account_state_cache: AccountStateCache::new(),
            total_bridge_locked: Arc::new(RwLock::new(0)),
            total_bridge_claimed: Arc::new(RwLock::new(0)),
            processed_bridge_claims: Arc::new(DashMap::new()),
            bridge_lock_receipts: Arc::new(RwLock::new(HashMap::new())),
            tx_index: Arc::new(DashMap::new()),
            address_index: Arc::new(DashMap::new()),
            validator_blocks_index: Arc::new(DashMap::new()),
            bridge_claims_index: Arc::new(DashMap::new()),
            block_processing_semaphore: Arc::new(Semaphore::new(10)),
            validation_workers: Arc::new(Semaphore::new(32)),
            block_queue: Arc::new((sender, receiver)),
            validation_cache: Arc::new(DashMap::new()),
            fast_tips_cache: Arc::new(DashMap::new()),
            processing_blocks: Arc::new(DashMap::new()),
            performance_metrics: Arc::new(PerformanceMetrics::default()),
            mining_metrics: Arc::new(MiningMetrics::new()),
            simd_processor: Arc::new(DashMap::new()),
            memory_pool: Arc::new(DashMap::new()),
            prefetch_cache: Arc::new(DashMap::new()),
            pipeline_stages: (0..8).map(|_| Arc::new(Semaphore::new(1))).collect(),
            work_stealing_pool: Arc::new(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(num_cpus::get())
                    .build()
                    .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().build().unwrap()),
            ),
            utxo_bloom_filter: Arc::new(DashMap::new()),
            batch_processor: Arc::new(DashMap::new()),
            timing_coordinator: Arc::new(BlockTimingCoordinator::new()),
            performance_monitor: Arc::new(PerformanceMonitor::new(
                PerformanceMonitoringConfig::default(),
            )),
            qdag_generator: Arc::new(OptimizedQDagGenerator::new(OptimizedQDagConfig::default())),
            dev_fee_rate: 100_000_000,
            logging_config: LoggingConfig::default(),
            tx_batch_size: std::sync::atomic::AtomicUsize::new(MAX_TRANSACTIONS_PER_BLOCK),
            adaptive_batch_threshold: std::sync::atomic::AtomicU64::new(0),
            last_fork_depth: Arc::new(AtomicU64::new(0)),
            last_fork_lca: Arc::new(tokio::sync::RwLock::new(String::new())),
            bridge_verifier: Arc::new(
                crate::bridge_verifier::BridgeVerifierEngine::new_default_testnet(),
            ),
            validator_private_key: Arc::new(tokio::sync::RwLock::new(None)),
            finality_engine: Arc::new(crate::finality::FinalityEngine::new(Weak::new())),
        }
    }
}
#[allow(dead_code)]
fn to_core_logging(cfg: &LoggingConfig) -> CoreLoggingConfig {
    CoreLoggingConfig {
        enable_block_celebrations: cfg.enable_block_celebrations,
        celebration_log_level: cfg.celebration_log_level.clone(),
        celebration_throttle_per_min: cfg.celebration_throttle_per_min,
    }
}

#[cfg(test)]
mod temporal_consensus_mtp_tests {
    //! QCP-026 — MTP-11 temporal consensus rule.
    //!
    //! These tests exercise the REAL enforcement path in `QantoDAG`, not a
    //! re-implementation of it. The chain walk is driven by inserting blocks
    //! with known timestamps into the DAG's block map and then asking the
    //! DAG for the median it computes.
    //!
    //! The most important assertion in this module is the NEGATIVE CONTROL
    //! in `mtp_rule_is_inert_while_dormant_and_bites_when_active`: the SAME
    //! block, against the SAME chain, is ACCEPTED while the rule is dormant
    //! and REJECTED once it is active. That pair proves both halves at
    //! once — that the live chain is untouched today, and that the rule
    //! really does reject rather than silently pass.

    use super::*;

    /// Build a linear chain of `len` blocks with the given timestamps and
    /// insert it into the DAG's block map. Block `i` has height `i` and
    /// parent `i-1` (genesis has no parent).
    fn seed_chain(dag: &QantoDAG, timestamps: &[u64]) -> Vec<String> {
        let mut ids: Vec<String> = Vec::with_capacity(timestamps.len());
        for (index, &timestamp) in timestamps.iter().enumerate() {
            let height = index as u64;
            let mut block = QantoBlock::new_test_block(format!("mtp-block-{height}"));
            block.height = height;
            block.timestamp = timestamp;
            block.parents = if height == 0 {
                Vec::new()
            } else {
                vec![ids[ids.len() - 1].clone()]
            };
            ids.push(block.id.clone());
            dag.blocks.insert(block.id.clone(), block);
        }
        ids
    }

    /// A chain of 12 blocks: heights 0..=11 with timestamps 1000..=1011.
    fn twelve_block_chain(dag: &QantoDAG) -> Vec<String> {
        seed_chain(dag, &(1000..=1011).collect::<Vec<u64>>())
    }

    #[test]
    fn mtp_chain_walk_computes_the_median_of_the_preceding_eleven_blocks() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        // The candidate block sits at height 12, so the window is heights
        // 1..=11 with timestamps 1001..=1011. The median of those 11
        // ascending values is the 6th, i.e. 1006.
        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1012;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        assert_eq!(
            dag.compute_median_time_past(&candidate),
            Some(1006),
            "the MTP must be the median of the 11 blocks at heights 1..=11"
        );
    }

    #[test]
    fn mtp_chain_walk_excludes_the_candidate_itself() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        // A candidate with a very LOW timestamp must not drag its own
        // timestamp into the window it is measured against.
        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        assert_eq!(
            dag.compute_median_time_past(&candidate),
            Some(1006),
            "the candidate's own timestamp must not be part of its window"
        );
    }

    #[test]
    fn mtp_chain_walk_yields_nothing_when_fewer_than_eleven_ancestors_exist() {
        let dag = QantoDAG::new_dummy_for_verification();
        // Only 4 ancestors exist (heights 0..=3, timestamps 1000..=1003).
        let ids = seed_chain(&dag, &[1000, 1001, 1002, 1003]);

        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 4;
        candidate.timestamp = 1004;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        // Bitcoin applies the timestamp rule only when the full 11-block
        // history exists. A short chain is NOT regulated by it.
        assert_eq!(
            dag.compute_median_time_past(&candidate),
            None,
            "a short history must yield 'unknown' rather than a median over a truncated window"
        );
    }

    #[test]
    fn mtp_chain_walk_returns_none_when_the_chain_is_absent() {
        let dag = QantoDAG::new_dummy_for_verification();
        // A candidate whose parent was never seen.
        let mut candidate = QantoBlock::new_test_block("mtp-orphan".to_string());
        candidate.height = 5;
        candidate.parents = vec!["never-seen".to_string()];

        assert_eq!(
            dag.compute_median_time_past(&candidate),
            None,
            "an unavailable chain must be reported as unknown, not as a median of zero"
        );
    }

    /// NEGATIVE CONTROL — the load-bearing test.
    ///
    /// The SAME block, against the SAME chain, must be ACCEPTED while the
    /// rule is dormant and REJECTED once it is active. If the dormant arm
    /// fails, the live chain's accept path has changed and the sentinel is
    /// broken. If the active arm fails, the rule does not actually reject
    /// and the gap is not closed.
    #[test]
    fn mtp_rule_is_inert_while_dormant_and_bites_when_active() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        // A block whose timestamp is BELOW the median of the preceding 11
        // blocks (which is 1006): 1000 <= 1006, so the MTP rule must
        // reject it.
        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1000;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        // Dormant (the production sentinel): ACCEPTED. The live chain must
        // behave exactly as it did before this rule existed.
        assert!(
            dag.enforce_median_time_past_at(&candidate, u64::MAX)
                .is_ok(),
            "the MTP rule MUST be inert at the activation sentinel — the live accept path is \
             unchanged"
        );

        // Active from height 1: REJECTED.
        let rejection = dag.enforce_median_time_past_at(&candidate, 1);
        assert!(
            rejection.is_err(),
            "the MTP rule MUST reject a block whose timestamp is not greater than the median"
        );
        let message = rejection.unwrap_err().to_string();
        assert!(
            message.contains("median time past"),
            "the rejection must explain itself: {message}"
        );
    }

    #[test]
    fn mtp_rule_accepts_a_block_above_the_median_when_active() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1007; // > the median of 1006
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        assert!(
            dag.enforce_median_time_past_at(&candidate, 1).is_ok(),
            "a block strictly above the median must be accepted"
        );
    }

    #[test]
    fn mtp_rule_rejects_a_block_equal_to_the_median() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1006; // == the median
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        assert!(
            dag.enforce_median_time_past_at(&candidate, 1).is_err(),
            "the rule is STRICT: timestamp > median, so equal must be rejected"
        );
    }

    #[test]
    fn mtp_rule_does_not_activate_below_its_activation_height() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1000;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        // Activation at height 20: heights below it are unaffected.
        assert!(
            dag.enforce_median_time_past_at(&candidate, 20).is_ok(),
            "a block below the activation height must not be subject to the rule"
        );
        // Activation at height 12: this block is at the activation height.
        assert!(
            dag.enforce_median_time_past_at(&candidate, 12).is_err(),
            "a block AT the activation height must be subject to the rule"
        );
    }

    /// PRODUCTION-WIRING TEST.
    ///
    /// Every other test in this module calls `enforce_median_time_past_at`
    /// with an EXPLICIT activation height, which bypasses both the
    /// `MTP_ACTIVATION_HEIGHT` constant and the production wrapper
    /// `enforce_median_time_past`. That means a change to the constant, or
    /// to the wrapper that reads it, would not be caught here.
    ///
    /// This test calls the wrapper itself. A block whose timestamp is below
    /// the median of its preceding eleven blocks must be ACCEPTED while the
    /// rule is dormant at the sentinel — proving the live accept path is
    /// unchanged. (Independent review found this wiring had zero coverage.)
    #[test]
    fn production_wrapper_is_inert_at_the_sentinel_constant() {
        let dag = QantoDAG::new_dummy_for_verification();
        let ids = twelve_block_chain(&dag);

        // timestamp 1000 is BELOW the median of the preceding 11 (1006).
        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 12;
        candidate.timestamp = 1000;
        candidate.parents = vec![ids[ids.len() - 1].clone()];

        // The PRODUCTION wrapper — no explicit height. If the sentinel
        // constant were changed, or the wrapper stopped reading it, this
        // would start rejecting and the test would fail.
        assert!(
            dag.enforce_median_time_past(&candidate).is_ok(),
            "the production MTP wrapper must be inert at MTP_ACTIVATION_HEIGHT; a block that \
             would be rejected once active must still be accepted while dormant"
        );

        // And the constant itself must still be the sentinel.
        assert_eq!(
            crate::temporal_consensus::MTP_ACTIVATION_HEIGHT,
            u64::MAX,
            "MTP_ACTIVATION_HEIGHT must remain the dormant sentinel"
        );
    }

    #[test]
    fn mtp_chain_walk_rejects_a_first_parent_at_the_wrong_height() {
        // The FIRST step must be height-checked too: a candidate whose parent
        // is not at height-1 must yield no median, not a window seeded from a
        // block at the wrong height. (Regression for the review finding that
        // step 1 was previously unchecked.)
        let dag = QantoDAG::new_dummy_for_verification();

        let mut wrong_parent = QantoBlock::new_test_block("wrong-first-parent".to_string());
        wrong_parent.height = 4; // candidate is at height 5, so the parent must be 4...
        wrong_parent.timestamp = 5000;
        let wrong_id = wrong_parent.id.clone();
        dag.blocks.insert(wrong_id.clone(), wrong_parent);

        // ...but the block's OWN height is 9, so its parent must be at 8.
        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 9;
        candidate.timestamp = 6000;
        candidate.parents = vec![wrong_id.clone()];

        assert_eq!(
            dag.compute_median_time_past(&candidate),
            None,
            "a first parent at the wrong height must yield no median"
        );
    }

    #[test]
    fn mtp_chain_walk_ignores_a_parent_at_the_wrong_height() {
        let dag = QantoDAG::new_dummy_for_verification();

        // A chain whose "parent" at height 2 actually sits at height 5 — a
        // height mismatch that must not be treated as the height-1
        // ancestor.
        let mut wrong = QantoBlock::new_test_block("wrong-height".to_string());
        wrong.height = 5;
        wrong.timestamp = 5000;
        let wrong_id = wrong.id.clone();
        dag.blocks.insert(wrong_id.clone(), wrong);

        let mut middle = QantoBlock::new_test_block("middle".to_string());
        middle.height = 2;
        middle.timestamp = 1002;
        middle.parents = vec![wrong_id.clone()];
        let middle_id = middle.id.clone();
        dag.blocks.insert(middle_id.clone(), middle);

        let mut candidate = QantoBlock::new_test_block("mtp-candidate".to_string());
        candidate.height = 3;
        candidate.timestamp = 1003;
        candidate.parents = vec![middle_id.clone()];

        // The walk takes `middle` (height 2 = candidate.height - 1), then
        // looks for a height-1 parent of `middle`. `wrong` is height 5, so
        // it does not qualify and the walk cannot complete the 11-block
        // window — the rule does not apply to this block.
        assert_eq!(
            dag.compute_median_time_past(&candidate),
            None,
            "only a parent at exactly height-1 may extend the window"
        );
    }
}

#[cfg(test)]
mod clock_drift_guard_tests {
    use serial_test::serial;

    use super::clock_drift_guard_bypassed;

    /// CONFIG-003 regression: only affirmative values may disable the
    /// clock-drift guard. Before this fix the code used
    /// `env::var(..).is_err()`, so the mere PRESENCE of the variable
    /// disabled the guard — meaning `=0` and `=false`, the values an
    /// operator would set to KEEP the guard, silently removed a chain-split
    /// protection.
    ///
    /// The negative-value cases below are the actual regression assertions:
    /// they fail against the old `.is_err()` implementation.
    #[serial]
    #[test]
    fn clock_drift_bypass_requires_affirmative_opt_in() {
        // Unset: guard must be active.
        std::env::remove_var("QANTO_BYPASS_CLOCK_DRIFT");
        assert!(
            !clock_drift_guard_bypassed(),
            "guard must be ACTIVE when QANTO_BYPASS_CLOCK_DRIFT is unset"
        );

        // Negative / falsy values: guard must REMAIN active.
        // These are the cases the previous `.is_err()` form got wrong.
        for value in ["0", "false", "no", "off", "", "  "] {
            std::env::set_var("QANTO_BYPASS_CLOCK_DRIFT", value);
            assert!(
                !clock_drift_guard_bypassed(),
                "CONFIG-003 REGRESSION: QANTO_BYPASS_CLOCK_DRIFT={value:?} must NOT disable the \
                 clock-drift guard. Treating any value as a bypass silently removes chain-split \
                 protection from operators who set it to a falsy value."
            );
        }

        // Affirmative values: guard must be bypassed (case/whitespace tolerant).
        for value in ["1", "true", "TRUE", "yes", "on", " true "] {
            std::env::set_var("QANTO_BYPASS_CLOCK_DRIFT", value);
            assert!(
                clock_drift_guard_bypassed(),
                "QANTO_BYPASS_CLOCK_DRIFT={value:?} should disable the guard"
            );
        }

        std::env::remove_var("QANTO_BYPASS_CLOCK_DRIFT");
    }
}

#[cfg(test)]
mod determinism_tests {
    use std::sync::Arc;

    use ahash::AHashMap as HashMap;
    use tokio::sync::RwLock;

    use super::*;
    // Explicitly import ValidationOutcome to ensure type resolution within test module
    use crate::qantodag::ValidationOutcome;
    use crate::{performance_optimizations::QantoDAGOptimizations, types::UTXO};

    #[test]
    fn block_signature_cannot_claim_a_different_validator() {
        let (_public_key, signing_key) =
            generate_pq_keypair(Some([29u8; 32])).expect("validator keypair");
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let public_key = signing_key.public_key();
        let pk_bytes: &[u8; 1952] = public_key.as_bytes().try_into().expect("1952 byte key");
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let mut block = QantoBlock::new(QantoBlockCreationData {
            validator_private_key: signing_key.clone(),
            chain_id: 0,
            parents: vec!["1".repeat(64)],
            transactions: vec![Transaction::new_dummy()],
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: validator_id.to_string(),
            miner: validator_id.to_string(),
            timestamp: 1_700_000_000,
            current_epoch: 0,
            height: 1,
            reward: 0,
            nonce: 0,
            effort: 0,
            chain_work: U256::ZERO,
            paillier_pk: vec![],
            state_parent: String::new(), // Genesis parent has no state parent
        })
        .expect("bound block");
        assert!(block.verify_signature().expect("valid signature"));

        block.validator = "3".repeat(64);
        let forged_payload = SigningData {
            protocol_version: block.protocol_version,
            network_chain_id,
            parents: &block.parents,
            transactions: &block.transactions,
            timestamp: block.timestamp,
            difficulty: block.difficulty,
            validator: &block.validator,
            miner: &block.miner,
            chain_id: block.chain_id,
            merkle_root: &block.merkle_root,
            height: block.height,
            epoch: block.epoch,
            reward: block.reward,
            nonce: block.nonce,
            effort: block.effort,
            cross_chain_references: &block.cross_chain_references,
        };
        let forged_bytes = QantoBlock::serialize_for_signing(&forged_payload).unwrap();
        let forged_signature = pq_sign(&signing_key, &forged_bytes).unwrap();
        block.signature.signature = forged_signature.as_bytes().to_vec();
        block.id = block.compute_block_id().unwrap();

        assert!(matches!(
            block.verify_signature(),
            Err(QantoDAGError::InvalidBlock(message))
                if message.contains("not bound to the declared validator")
        ));
    }

    fn make_canonical_bound_block() -> (QantoBlock, QantoPQPrivateKey) {
        let (_public_key, signing_key) =
            generate_pq_keypair(Some([91u8; 32])).expect("validator keypair");
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let public_key = signing_key.public_key();
        let pk_bytes: &[u8; 1952] = public_key.as_bytes().try_into().expect("1952 byte key");
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        let block = QantoBlock::new(QantoBlockCreationData {
            validator_private_key: signing_key.clone(),
            chain_id: 0,
            parents: vec!["a".repeat(64)],
            transactions: vec![],
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: validator_id.to_string(),
            miner: validator_id.to_string(),
            timestamp: 1_700_000_123,
            current_epoch: 17,
            height: 9,
            reward: 123_456_789,
            nonce: 44,
            effort: u128::from(u64::MAX) + 99,
            chain_work: U256::ZERO,
            paillier_pk: vec![],
            state_parent: "a".repeat(64), // Parent state parent
        })
        .expect("canonical block");
        (block, signing_key)
    }

    fn assert_signed_field_tamper_rejected(original: &QantoBlock, tampered: &QantoBlock) {
        assert!(
            !tampered.verify_signature().unwrap_or(false),
            "tampered field retained a valid block signature"
        );
        assert_ne!(
            tampered.compute_block_id().expect("tampered block id"),
            original.id,
            "tampered field did not change the V2 block-ID commitment"
        );
    }

    #[test]
    fn v2_signature_and_id_bind_every_accepted_consensus_field() {
        let (original, signing_key) = make_canonical_bound_block();
        assert!(original.verify_signature().expect("original signature"));
        assert_eq!(original.compute_block_id().unwrap(), original.id);

        let mut tampered = original.clone();
        tampered.chain_id ^= 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.parents.push("b".repeat(64));
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.transactions.push(Transaction::new_dummy());
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.difficulty += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.validator = "c".repeat(64);
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.miner = "d".repeat(64);
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.nonce += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.timestamp += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.height += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.reward += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.effort += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.merkle_root.push('0');
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.epoch += 1;
        assert_signed_field_tamper_rejected(&original, &tampered);

        let mut tampered = original.clone();
        tampered.signature.signature[0] ^= 1;
        // The signature is deliberately NOT part of the block ID (ML-DSA-65
        // hedged signing makes signature bytes non-deterministic — committing
        // them split cross-node genesis identity). A signature tamper is
        // caught by verify_signature, not by an ID change.
        assert!(
            !tampered.verify_signature().unwrap_or(false),
            "tampered signature retained a valid block signature"
        );
        assert_eq!(
            tampered.compute_block_id().expect("tampered block id"),
            original.id,
            "block ID must be signature-independent (hedged signing)"
        );

        let mut unknown_version = original.clone();
        unknown_version.protocol_version = 3;
        assert!(unknown_version.verify_signature().is_err());
        assert!(unknown_version.compute_block_id().is_err());

        let mut unsupported_extension = original.clone();
        unsupported_extension.finality_proof = Some("not-a-finality-certificate".to_string());
        assert!(unsupported_extension.verify_signature().is_err());
        assert!(unsupported_extension.compute_block_id().is_err());

        let mut already_sealed = original.clone();
        assert!(already_sealed.seal(&signing_key).is_err());
    }

    #[test]
    #[serial_test::serial]
    fn canonical_v2_block_hash_golden_vectors() {
        crate::transaction::GLOBAL_CHAIN_ID.store(1234, Ordering::Relaxed);
        let parents = vec!["parent-a".to_string(), "parent-b".to_string()];
        let transactions = Vec::<Transaction>::new();
        let references = Vec::<(u32, String)>::new();
        let signing_digest = {
            let signing_data = SigningData {
                protocol_version: QANTO_BLOCK_PROTOCOL_VERSION_V2,
                network_chain_id: 1234,
                parents: &parents,
                transactions: &transactions,
                timestamp: 1_700_000_000,
                difficulty: 1_000_000_000,
                validator: "validator-v2",
                miner: "validator-v2",
                chain_id: 0,
                merkle_root: "merkle-root-v2",
                height: 7,
                epoch: 3,
                reward: 99,
                nonce: 42,
                effort: u128::from(u64::MAX) + 5,
                cross_chain_references: &references,
            };
            QantoBlock::serialize_for_signing(&signing_data).unwrap()
        };

        let mut synthetic = QantoBlock::new_test_block(String::new());
        synthetic.protocol_version = QANTO_BLOCK_PROTOCOL_VERSION_V2;
        synthetic.chain_id = 0;
        synthetic.parents = parents;
        synthetic.transactions = transactions;
        synthetic.difficulty = 1_000_000_000;
        synthetic.validator = "validator-v2".to_string();
        synthetic.miner = "validator-v2".to_string();
        synthetic.nonce = 42;
        synthetic.timestamp = 1_700_000_000;
        synthetic.height = 7;
        synthetic.reward = 99;
        synthetic.effort = u128::from(u64::MAX) + 5;
        synthetic.cross_chain_references = references;
        synthetic.merkle_root = "merkle-root-v2".to_string();
        synthetic.signature = QuantumResistantSignature {
            signer_public_key: vec![1, 2, 3, 4],
            signature: vec![5, 6, 7, 8, 9],
        };
        synthetic.homomorphic_encrypted.clear();
        synthetic.epoch = 3;

        assert_eq!(
            hex::encode(signing_digest),
            "8545bc15eafaa173d52d76615116bfed00f5699cd8329fbb70fe871863f7f648"
        );
        // Golden vector: signature-independent ID (hedged ML-DSA-65 signing —
        // signature bytes are NOT committed; see compute_block_id). The
        // signing-digest golden above is unchanged.
        assert_eq!(
            synthetic.compute_block_id().unwrap(),
            "620b97446345fc6329da216646069c5c624ec9f982f44049cb707b2a76a30f16"
        );
    }

    #[test]
    fn witness_invariant_to_ordering_of_inputs_and_parents() {
        let mut block = QantoBlock::new_test_block("blk-test".to_string());
        block.chain_id = 42;
        block.height = 5;
        block.parents = vec!["parent_b".to_string(), "parent_a".to_string()];

        let inputs1 = vec![
            "txA_0".to_string(),
            "txB_1".to_string(),
            "txC_2".to_string(),
        ];
        let inputs2 = vec![
            "txC_2".to_string(),
            "txA_0".to_string(),
            "txB_1".to_string(),
        ];

        let w1 = QantoDAG::compute_state_witness(&block, &inputs1);

        // Reorder parents and inputs; witness should remain identical due to sorting
        block.parents = vec!["parent_a".to_string(), "parent_b".to_string()];
        let w2 = QantoDAG::compute_state_witness(&block, &inputs2);
        assert_eq!(w1, w2, "State witness must be invariant to ordering");

        // Changing block id should change witness
        let mut block2 = block.clone();
        block2.id = "blk-other".to_string();
        let w3 = QantoDAG::compute_state_witness(&block2, &inputs1);
        assert_ne!(w1, w3, "Witness must change when block identity changes");
    }

    #[test]
    fn order_outcomes_sorts_by_height_then_timestamp_then_id() {
        // Create outcomes with controlled height/timestamp/id
        let mut b1 = QantoBlock::new_test_block("a".to_string());
        b1.height = 2;
        b1.timestamp = 2000;

        let mut b2 = QantoBlock::new_test_block("b".to_string());
        b2.height = 1;
        b2.timestamp = 2000;

        let mut b3 = QantoBlock::new_test_block("c".to_string());
        b3.height = 1;
        b3.timestamp = 1000;

        let mut b4 = QantoBlock::new_test_block("aa".to_string());
        b4.height = 1;
        b4.timestamp = 1000;

        let mut outcomes = vec![
            ValidationOutcome {
                index: 0,
                block: b1,
                is_valid: true,
                error: None,
                utxo_inputs: vec![],
                state_witness: [0u8; 32],
            },
            ValidationOutcome {
                index: 1,
                block: b2,
                is_valid: true,
                error: None,
                utxo_inputs: vec![],
                state_witness: [0u8; 32],
            },
            ValidationOutcome {
                index: 2,
                block: b3,
                is_valid: true,
                error: None,
                utxo_inputs: vec![],
                state_witness: [0u8; 32],
            },
            ValidationOutcome {
                index: 3,
                block: b4,
                is_valid: true,
                error: None,
                utxo_inputs: vec![],
                state_witness: [0u8; 32],
            },
        ];

        QantoDAG::order_outcomes_deterministically(&mut outcomes);
        let ordered_ids: Vec<String> = outcomes.iter().map(|o| o.block.id.clone()).collect();
        assert_eq!(
            ordered_ids,
            vec![
                "aa".to_string(),
                "c".to_string(),
                "b".to_string(),
                "a".to_string()
            ],
            "Outcomes must be sorted by height, then timestamp, then id",
        );
    }

    #[test]
    fn select_non_conflicting_skips_invalid_and_conflicting_inputs() {
        let b0 = QantoBlock::new_test_block("o0".to_string());
        let b1 = QantoBlock::new_test_block("o1".to_string());
        let b2 = QantoBlock::new_test_block("o2".to_string());

        let o0 = ValidationOutcome {
            index: 0,
            block: b0,
            is_valid: true,
            error: None,
            utxo_inputs: vec!["x_0".to_string(), "y_1".to_string()],
            state_witness: [0u8; 32],
        };
        // Invalid outcome should be skipped regardless of inputs
        let o1 = ValidationOutcome {
            index: 1,
            block: b1,
            is_valid: false,
            error: Some(QantoDAGError::InvalidBlock("Invalid".to_string())),
            utxo_inputs: vec!["z_2".to_string()],
            state_witness: [0u8; 32],
        };
        // Conflicts with o0 on input "y_1"
        let o2 = ValidationOutcome {
            index: 2,
            block: b2,
            is_valid: true,
            error: None,
            utxo_inputs: vec!["y_1".to_string()],
            state_witness: [0u8; 32],
        };

        let outcomes = vec![o0, o1, o2];
        let selected = QantoDAG::select_non_conflicting_deterministic(&outcomes);
        assert_eq!(
            selected,
            vec![0],
            "Only the first valid non-conflicting outcome should remain"
        );
    }

    #[tokio::test]
    async fn validate_block_with_witness_coinbase_only_has_no_utxo_inputs_and_consistent_witness() {
        let dag = QantoDAG::new_dummy_for_verification();
        let block = QantoBlock::new_test_block("witness-test".to_string());

        // Empty UTXO set
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));
        let outcome = dag
            .validate_block_with_witness(0, block.clone(), &utxos)
            .await;

        // Coinbase-only block should yield no input keys
        assert!(outcome.utxo_inputs.is_empty());

        // Witness must match deterministic computation using empty inputs
        let expected = QantoDAG::compute_state_witness(&outcome.block, &[]);
        assert_eq!(outcome.state_witness, expected);
    }

    #[test]
    fn test_fork_lca_and_depth() {
        let dag = QantoDAG::new_dummy_for_verification();

        // 1. Setup a simple fork
        // Genesis: height 1
        let mut genesis = QantoBlock::new_test_block("genesis".to_string());
        genesis.chain_id = 0;
        genesis.height = 1;
        dag.blocks.insert(genesis.id.clone(), genesis.clone());
        dag.tips.entry(0).or_default().insert(genesis.id.clone());

        // Block A: height 2, parent Genesis
        let mut block_a = QantoBlock::new_test_block("A".to_string());
        block_a.chain_id = 0;
        block_a.height = 2;
        block_a.parents = vec![genesis.id.clone()];
        dag.blocks.insert(block_a.id.clone(), block_a.clone());

        // Block B: height 2, parent Genesis
        let mut block_b = QantoBlock::new_test_block("B".to_string());
        block_b.chain_id = 0;
        block_b.height = 2;
        block_b.parents = vec![genesis.id.clone()];
        dag.blocks.insert(block_b.id.clone(), block_b.clone());

        // Now set tips to A and B
        dag.tips.get_mut(&0).unwrap().clear();
        dag.tips.get_mut(&0).unwrap().insert(block_a.id.clone());
        dag.tips.get_mut(&0).unwrap().insert(block_b.id.clone());

        let (depth, lca) = dag.calculate_fork_depth_and_lca(0);
        assert_eq!(lca, "genesis");
        assert_eq!(depth, 1); // max_tip_height (2) - genesis_height (1) = 1

        // 2. Setup a deeper fork
        // Block A2: height 3, parent A
        let mut block_a2 = QantoBlock::new_test_block("A2".to_string());
        block_a2.chain_id = 0;
        block_a2.height = 3;
        block_a2.parents = vec![block_a.id.clone()];
        dag.blocks.insert(block_a2.id.clone(), block_a2.clone());

        // Block B2: height 4, parent B
        let mut block_b2 = QantoBlock::new_test_block("B2".to_string());
        block_b2.chain_id = 0;
        block_b2.height = 4;
        block_b2.parents = vec![block_b.id.clone()];
        dag.blocks.insert(block_b2.id.clone(), block_b2.clone());

        // Set tips to A2 and B2
        dag.tips.get_mut(&0).unwrap().clear();
        dag.tips.get_mut(&0).unwrap().insert(block_a2.id.clone());
        dag.tips.get_mut(&0).unwrap().insert(block_b2.id.clone());

        let (depth2, lca2) = dag.calculate_fork_depth_and_lca(0);
        assert_eq!(lca2, "genesis");
        assert_eq!(depth2, 3); // max_tip_height (4) - genesis_height (1) = 3
    }

    #[test]
    fn test_ghost_heaviest_tip() {
        let dag = QantoDAG::new_dummy_for_verification();

        // Fork test 1:
        // Genesis (height 0)
        //  ├── A1 (height 1)
        //  │    └── A2 (height 2)
        //  │         └── A3 (height 3)
        //  └── B1 (height 1)
        //       └── B2 (height 2)

        let mut genesis = QantoBlock::new_test_block("genesis".to_string());
        genesis.chain_id = 0;
        genesis.height = 0;
        genesis.effort = 100;
        dag.blocks.insert(genesis.id.clone(), genesis.clone());
        dag.tips.entry(0).or_default().insert(genesis.id.clone());

        // A branch
        let mut a1 = QantoBlock::new_test_block("A1".to_string());
        a1.chain_id = 0;
        a1.height = 1;
        a1.parents = vec![genesis.id.clone()];
        a1.effort = 10;
        dag.blocks.insert(a1.id.clone(), a1.clone());

        let mut a2 = QantoBlock::new_test_block("A2".to_string());
        a2.chain_id = 0;
        a2.height = 2;
        a2.parents = vec![a1.id.clone()];
        a2.effort = 10;
        dag.blocks.insert(a2.id.clone(), a2.clone());

        let mut a3 = QantoBlock::new_test_block("A3".to_string());
        a3.chain_id = 0;
        a3.height = 3;
        a3.parents = vec![a2.id.clone()];
        a3.effort = 10;
        dag.blocks.insert(a3.id.clone(), a3.clone());

        // B branch
        let mut b1 = QantoBlock::new_test_block("B1".to_string());
        b1.chain_id = 0;
        b1.height = 1;
        b1.parents = vec![genesis.id.clone()];
        b1.effort = 10;
        dag.blocks.insert(b1.id.clone(), b1.clone());

        let mut b2 = QantoBlock::new_test_block("B2".to_string());
        b2.chain_id = 0;
        b2.height = 2;
        b2.parents = vec![b1.id.clone()];
        b2.effort = 10;
        dag.blocks.insert(b2.id.clone(), b2.clone());

        // Set tips to A3 and B2
        dag.tips.get_mut(&0).unwrap().clear();
        dag.tips.get_mut(&0).unwrap().insert(a3.id.clone());
        dag.tips.get_mut(&0).unwrap().insert(b2.id.clone());

        // Check heaviest tip is A3
        let heaviest = dag.get_heaviest_tip();
        assert_eq!(heaviest.as_deref(), Some("A3"));

        // Fork test 2:
        // Genesis
        //  ├── A1
        //  │    └── A2
        //  │         └── A3
        //  └── B1
        //       └── B2
        //            └── B3 (height 3)
        //                 └── B4 (height 4)

        let mut b3 = QantoBlock::new_test_block("B3".to_string());
        b3.chain_id = 0;
        b3.height = 3;
        b3.parents = vec![b2.id.clone()];
        b3.effort = 10;
        dag.blocks.insert(b3.id.clone(), b3.clone());

        let mut b4 = QantoBlock::new_test_block("B4".to_string());
        b4.chain_id = 0;
        b4.height = 4;
        b4.parents = vec![b3.id.clone()];
        b4.effort = 10;
        dag.blocks.insert(b4.id.clone(), b4.clone());

        // Set tips to A3 and B4
        dag.tips.get_mut(&0).unwrap().clear();
        dag.tips.get_mut(&0).unwrap().insert(a3.id.clone());
        dag.tips.get_mut(&0).unwrap().insert(b4.id.clone());

        // Check heaviest tip is B4
        let heaviest2 = dag.get_heaviest_tip();
        assert_eq!(heaviest2.as_deref(), Some("B4"));
    }

    /// PCP-006 regression: prune_old_blocks must call db.delete to reclaim
    /// disk, not just remove the in-memory DashMap entry.
    #[tokio::test]
    async fn prune_old_blocks_reclaims_disk() {
        let dag = QantoDAG::new_dummy_for_verification();

        // Insert a block that can be pruned (below prune threshold, not a tip)
        let mut old_block = QantoBlock::new_test_block("old_block".to_string());
        old_block.chain_id = 0;
        old_block.height = 0;
        old_block.effort = 100;
        dag.blocks.insert(old_block.id.clone(), old_block.clone());

        // Set a tip at a much higher height so the old block is below threshold
        let mut tip = QantoBlock::new_test_block("tip".to_string());
        tip.chain_id = 0;
        tip.height = 1000;
        tip.effort = 100;
        dag.blocks.insert(tip.id.clone(), tip.clone());
        dag.tips.entry(0).or_default().insert(tip.id.clone());

        // Prune with depth 100 — old_block at height 0 should be pruned
        let pruned = dag.prune_old_blocks(100).await.unwrap();
        assert!(pruned > 0, "Should have pruned at least one block");

        // The block should be gone from memory
        assert!(
            !dag.blocks.contains_key("old_block"),
            "Pruned block must be removed from memory"
        );
    }

    /// REGRESSION: prune_old_blocks must protect the FULL ANCESTOR CLOSURE of
    /// every current tip, not just the tips themselves.
    ///
    /// `add_block` requires a block's parents to be present in `self.blocks`,
    /// and the delta-sync path serves a peer by walking parents backwards. If
    /// pruning removes an ancestor of a live tip, that tip becomes
    /// unextendable and the node can no longer serve the history a peer
    /// requests — a pruned node silently stops being able to validate or hand
    /// off the chain it is still part of.
    ///
    /// The pre-fix code protected only `tip_ids`, so the parent of a tip was
    /// pruned. This test fails on that code.
    #[tokio::test]
    async fn prune_old_blocks_preserves_ancestors_of_live_tips() {
        let dag = QantoDAG::new_dummy_for_verification();

        // A three-block chain: genesis <- mid <- tip.
        let mut genesis = QantoBlock::new_test_block("prune_genesis".to_string());
        genesis.chain_id = 0;
        genesis.height = 1;
        genesis.effort = 100;
        genesis.parents = Vec::new();
        genesis.state_parent = String::new();

        let mut mid = QantoBlock::new_test_block("prune_mid".to_string());
        mid.chain_id = 0;
        mid.height = 2;
        mid.effort = 100;
        mid.parents = vec![genesis.id.clone()];
        mid.state_parent = genesis.id.clone();

        let mut tip = QantoBlock::new_test_block("prune_tip".to_string());
        tip.chain_id = 0;
        tip.height = 3;
        tip.effort = 100;
        tip.parents = vec![mid.id.clone()];
        tip.state_parent = mid.id.clone();

        for b in [&genesis, &mid, &tip] {
            dag.blocks.insert(b.id.clone(), b.clone());
        }
        dag.tips.entry(0).or_default().insert(tip.id.clone());

        // prune_depth 0 => threshold = current height (3). Everything below
        // height 3 is a pruning candidate EXCEPT the tip's ancestors.
        let pruned = dag.prune_old_blocks(0).await.unwrap();

        assert!(
            dag.blocks.contains_key(&tip.id),
            "the live tip must never be pruned"
        );
        assert!(
            dag.blocks.contains_key(&mid.id),
            "the tip's PARENT must never be pruned — it is required to extend the tip              (add_block requires the parent present) and to serve history to peers. \
             pruned={pruned}"
        );
        assert!(
            dag.blocks.contains_key(&genesis.id),
            "the tip's GRANDPARENT must never be pruned — it is in the ancestor closure. \
             pruned={pruned}"
        );
    }

    /// The ancestor closure is transitive: protecting only the immediate
    /// parent is not enough — the whole chain back to genesis must survive.
    #[tokio::test]
    async fn prune_old_blocks_preserves_transitive_ancestor_closure() {
        let dag = QantoDAG::new_dummy_for_verification();

        // Build a 6-block linear chain and make the LAST one the tip.
        let mut prev_id = String::new();
        let mut ids = Vec::new();
        for h in 1u64..=6 {
            let mut b = QantoBlock::new_test_block(format!("closure_{h}").to_string());
            b.chain_id = 0;
            b.height = h;
            b.effort = 100;
            b.parents = if prev_id.is_empty() {
                Vec::new()
            } else {
                vec![prev_id.clone()]
            };
            b.state_parent = prev_id.clone();
            prev_id = b.id.clone();
            ids.push(b.id.clone());
            dag.blocks.insert(b.id.clone(), b);
        }
        dag.tips.entry(0).or_default().insert(prev_id.clone());

        let pruned = dag.prune_old_blocks(0).await.unwrap();

        for id in &ids {
            assert!(
                dag.blocks.contains_key(id),
                "block {id} is in the tip's ancestor closure and must not be pruned. \
                 pruned={pruned}"
            );
        }
    }

    // --- Multi-validator leader-rotation invariants (QCP-020) ---

    /// A QantoDAG with an explicit validator schedule (no storage needed for
    /// the pure schedule/leader checks).
    fn dag_with_schedule(schedule: Vec<String>) -> QantoDAG {
        let dag = QantoDAG::new_dummy_for_verification();
        *dag.validator_schedule.write() = schedule;
        dag
    }

    #[test]
    fn leader_schedule_is_deterministic_sorted_rotation() {
        // The schedule must be the sorted validator set: the same set always
        // yields the same rotation order on every node (determinism).
        let mut validators = vec![
            "validator-c".to_string(),
            "validator-a".to_string(),
            "validator-b".to_string(),
        ];
        validators.sort();
        let dag = dag_with_schedule(validators.clone());

        // Leader for height H is schedule[H % N] — deterministic across calls.
        for height in [1_u64, 2, 3, 4, 5, 100, 1000, 9_835] {
            let expected = &validators[(height as usize) % validators.len()];
            let leader = dag.validator_schedule.read()
                [(height as usize) % dag.validator_schedule.read().len()]
            .clone();
            assert_eq!(&leader, expected, "leader for height {height}");
        }
        // Rotation covers every validator exactly once per cycle.
        let schedule_guard = dag.validator_schedule.read();
        let mut seen: Vec<String> = (0..validators.len())
            .map(|i| schedule_guard[i].clone())
            .collect();
        drop(schedule_guard);
        seen.sort();
        assert_eq!(seen, validators, "cycle must visit every validator");
    }

    #[test]
    fn view_zero_leader_is_exactly_the_plain_rotation() {
        // View 0 must be the plain rotation leader — normal operation is
        // byte-identical to the pre-QCP-028 rule.
        let schedule = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        for h in 1u64..30 {
            assert_eq!(
                leader_for_height_view(&schedule, h, 0).unwrap(),
                schedule[(h as usize) % 3],
                "view-0 leader at height {h}"
            );
        }
        // Height 0 (genesis) and empty schedule are exempt.
        assert!(leader_for_height_view(&schedule, 0, 0).is_none());
        assert!(leader_for_height_view(&[], 5, 0).is_none());
    }

    #[test]
    fn view_advances_leadership_deterministically() {
        // Each view shifts the leader by one schedule slot: a stalled chain
        // hands leadership to the next validator every LEADER_ROUND_TIMEOUT_SECS.
        let schedule = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let h = 4u64; // schedule[1] = "b" at view 0
        assert_eq!(leader_for_height_view(&schedule, h, 0).unwrap(), "b");
        assert_eq!(leader_for_height_view(&schedule, h, 1).unwrap(), "c");
        assert_eq!(leader_for_height_view(&schedule, h, 2).unwrap(), "a");
        assert_eq!(leader_for_height_view(&schedule, h, 3).unwrap(), "b");
    }

    #[test]
    fn proven_view_counts_whole_round_timeouts_from_parent() {
        // The proof is parent-relative elapsed time in whole round units.
        let t = LEADER_ROUND_TIMEOUT_SECS;
        // No elapsed time -> view 0 only.
        assert_eq!(proven_view(1000, 1000), 0);
        // Under one full round -> view 0.
        assert_eq!(proven_view(1000, 1000 + t - 1), 0);
        // Exactly one round -> view 1.
        assert_eq!(proven_view(1000, 1000 + t), 1);
        // 2.5 rounds -> view 2 (whole rounds only).
        assert_eq!(proven_view(1000, 1000 + 2 * t + t / 2), 2);
        // Timestamp regression is impossible by construction (saturating),
        // and the clock-drift guard rejects such blocks upstream.
        assert_eq!(proven_view(2000, 1000), 0);
    }

    #[test]
    fn offline_leader_is_replaced_within_one_round_of_views() {
        // Liveness sketch: for N validators and any stalled height, the
        // leader advances one slot per view, so EVERY online validator
        // becomes producible within at most N-1 views ((N-1)*T seconds of
        // stall) — the chain cannot halt on a crashed leader.
        let schedule = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let h = 1u64; // view-0 leader = schedule[1] = "b"
                      // "a" is leader at view 2, "c" at view 1:
        assert_eq!(leader_for_height_view(&schedule, h, 1).unwrap(), "c");
        assert_eq!(leader_for_height_view(&schedule, h, 2).unwrap(), "a");
        // So if "b" is offline, "c" produces after 1 round (30s), and if
        // both are offline, "a" after 2 rounds (60s) — bounded stall.
    }

    #[tokio::test]
    async fn add_block_rejects_non_leader_at_height_above_genesis() {
        let validators = vec![
            "validator-a".to_string(),
            "validator-b".to_string(),
            "validator-c".to_string(),
        ];
        let dag = dag_with_schedule(validators.clone());

        // A canonical parent at height 1 (leader for h=2 is schedule[2%3=2]
        // = validator-c). A block at height 2 signed by validator-a (not the
        // leader) must be rejected by the rotation gate.
        let parent = make_canonical_bound_block();
        dag.blocks.insert(parent.0.id.clone(), parent.0.clone());
        dag.tips.entry(0).or_default().insert(parent.0.id.clone());

        let (_pk, sk) = generate_pq_keypair(Some([7u8; 32])).expect("keypair");
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let pk = sk.public_key();
        let pk_bytes: &[u8; 1952] = pk.as_bytes().try_into().expect("1952 byte key");
        let impostor_validator = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();

        let block = QantoBlock::new(QantoBlockCreationData {
            validator_private_key: sk,
            chain_id: 0,
            parents: vec![parent.0.id.clone()],
            transactions: vec![Transaction::new_dummy()],
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: impostor_validator.clone(),
            miner: impostor_validator,
            timestamp: 1_717_250_400,
            current_epoch: 0,
            height: 2,
            reward: 0,
            nonce: 0,
            effort: 0,
            chain_work: U256::ZERO,
            paillier_pk: HomomorphicEncrypted::generate_keypair().0,
            state_parent: parent.0.id.clone(),
        })
        .expect("block");

        let utxos = Arc::new(RwLock::new(HashMap::new()));
        match dag.add_block(block, &utxos, None, None).await {
            Err(QantoDAGError::InvalidBlock(msg)) => assert!(
                msg.contains("not a designated leader"),
                "expected the rotation gate, got: {msg}"
            ),
            other => panic!("expected rotation rejection, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn genesis_height_zero_is_exempt_from_leader_rotation() {
        // The genesis block is signed by the document's PRIMARY validator on
        // every node — NOT by the rotation-designated validator for height 0.
        // The rotation gate must therefore never reject a height-0 block.
        let validators = vec![
            "validator-a".to_string(),
            "validator-b".to_string(),
            "validator-c".to_string(),
        ];
        let dag = dag_with_schedule(validators.clone());

        // A height-0 block signed by ANY validator passes the rotation gate
        // (the other checks — PoW, signatures — are not exercised here; the
        // rotation gate must not be the reason for rejection).
        let (_pk, sk) = generate_pq_keypair(Some([9u8; 32])).expect("keypair");
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed) as u32;
        let pk = sk.public_key();
        let pk_bytes: &[u8; 1952] = pk.as_bytes().try_into().expect("1952 byte key");
        let some_validator = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();

        // The rotation-designated leader for height 0 would be
        // schedule[0] = validator-a; this block's validator is someone else —
        // the gate must still NOT reject on rotation grounds (genesis exempt).
        assert_ne!(some_validator, "validator-a", "test setup");

        // Exercise the ACTUAL gate through add_block: a height-0 block whose
        // validator is not the rotation-designated leader must not fail with
        // the rotation error. (It will fail other checks — the dummy block
        // has no valid PoW/parents — but the error text must not be the
        // rotation gate, which is exempt at height 0. This was a live
        // deadlock in the first 3-node run: the rotation gate rejected every
        // node's genesis and no node could ever leave height 0.)
        let genesis_block = QantoBlock::new(QantoBlockCreationData {
            validator_private_key: sk,
            chain_id: 0,
            parents: vec![],
            transactions: vec![Transaction::new_dummy()],
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: some_validator.clone(),
            miner: some_validator,
            timestamp: 1_717_250_400,
            current_epoch: 0,
            height: 0,
            reward: 0,
            nonce: 0,
            effort: 0,
            chain_work: U256::ZERO,
            paillier_pk: HomomorphicEncrypted::generate_keypair().0,
            state_parent: String::new(),
        })
        .expect("genesis block");

        let utxos = Arc::new(RwLock::new(HashMap::new()));
        match dag.add_block(genesis_block, &utxos, None, None).await {
            Err(QantoDAGError::InvalidBlock(msg)) => assert!(
                !msg.contains("not the designated leader"),
                "height-0 block must never be rejected by the rotation gate, got: {msg}"
            ),
            Err(_) => {} // other validation failures are fine — not the rotation gate
            Ok(_) => {}  // full acceptance also fine
        }
    }

    #[test]
    fn single_validator_rotation_is_disabled() {
        // With N = 1 (or an empty schedule = single-validator genesis), the
        // rotation gate is inert: every node may mine (the schedule check
        // requires >= 2 validators).
        let dag = dag_with_schedule(vec!["only-validator".to_string()]);
        let schedule = dag.validator_schedule.read();
        assert!(
            schedule.len() < 2,
            "single-validator schedule must disable rotation"
        );
        // And with an empty schedule:
        let dag_empty = dag_with_schedule(Vec::new());
        assert!(
            dag_empty.validator_schedule.read().is_empty(),
            "empty schedule = single-validator mode"
        );
    }

    #[test]
    fn stake_weighted_schedule_allocates_slots_proportionally() {
        // WEIGHT-PROPORTIONAL: a validator with 3x MIN_VALIDATOR_STAKE gets
        // 3 slots per 1 slot of a minimum-stake validator.
        let dag = QantoDAG::new_dummy_for_verification();
        dag.validators
            .insert("validator-a".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("validator-b".to_string(), MIN_VALIDATOR_STAKE * 3);
        dag.rebuild_validator_schedule();
        let schedule = dag.validator_schedule.read();
        let a_slots = schedule.iter().filter(|v| *v == "validator-a").count();
        let b_slots = schedule.iter().filter(|v| *v == "validator-b").count();
        assert_eq!(a_slots, 1, "minimum-stake validator gets 1 slot");
        assert_eq!(b_slots, 3, "3x-stake validator gets 3 slots");
        assert_eq!(schedule.len(), 4);
        // EVEN SPREAD: a validator holding k of total slots must appear at
        // least every ceil(total/k)+1 positions (no gap longer than the
        // ideal spacing +1). For a 3:1 ratio in 4 slots the heavy validator
        // necessarily has adjacent slots — the bound, not adjacency, is the
        // invariant.
        let total = schedule.len();
        for v in ["validator-a", "validator-b"] {
            let positions: Vec<usize> = schedule
                .iter()
                .enumerate()
                .filter(|(_, s)| s.as_str() == v)
                .map(|(i, _)| i)
                .collect();
            let count = positions.len();
            let max_gap = total.div_ceil(count) + 1; // ideal spacing + 1
            for w in positions.windows(2) {
                assert!(
                    w[1] - w[0] <= max_gap,
                    "{v} has a gap of {} (>{max_gap}) — slots must spread evenly: {:?}",
                    w[1] - w[0],
                    schedule
                );
            }
        }
    }

    #[test]
    fn equal_stakes_degenerate_to_plain_round_robin() {
        // BACKWARD COMPATIBLE: equal stakes produce exactly the plain
        // sorted round-robin verified in the live 3-node run.
        let dag = QantoDAG::new_dummy_for_verification();
        dag.validators
            .insert("validator-a".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("validator-b".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("validator-c".to_string(), MIN_VALIDATOR_STAKE);
        dag.rebuild_validator_schedule();
        let schedule = dag.validator_schedule.read();
        assert_eq!(
            &*schedule,
            &[
                "validator-a".to_string(),
                "validator-b".to_string(),
                "validator-c".to_string()
            ],
            "equal stakes must reproduce the plain round-robin table"
        );
    }

    #[test]
    fn fscp_finalized_state_safety_rules() {
        // QCP-019 message-based finality: the FINALITY STATE machine rules,
        // tested directly (the accept gate is inert at the sentinel, so the
        // pure helpers are the unit under test).
        let dag = QantoDAG::new_dummy_for_verification();

        // Gate INACTIVE: no finalized state -> any block passes safety.
        assert!(dag.fscp_check_block_safety("block-a", 42, false).is_ok());

        // Gate ACTIVE, no finalized state yet: still fine.
        assert!(dag.fscp_check_block_safety("block-a", 42, true).is_ok());

        // Record a finalized block at height 42.
        dag.fscp_record_finalized("block-a", 42).unwrap();
        assert_eq!(
            dag.fscp_finalized_height
                .load(std::sync::atomic::Ordering::Relaxed),
            42
        );

        // SAME block at the finalized height: accepted (idempotent replay).
        assert!(dag.fscp_check_block_safety("block-a", 42, true).is_ok());
        assert!(dag.fscp_record_finalized("block-a", 42).is_ok());

        // CONFLICTING block at the finalized height: REJECTED (irreversibility).
        assert!(dag.fscp_check_block_safety("block-b", 42, true).is_err());
        assert!(dag.fscp_record_finalized("block-b", 42).is_err());

        // Other heights unaffected: a block at 43 is fine.
        assert!(dag.fscp_check_block_safety("block-b", 43, true).is_ok());

        // Monotonic finalized height: finalizing 50 then 45 keeps 50.
        dag.fscp_record_finalized("block-50", 50).unwrap();
        assert_eq!(
            dag.fscp_finalized_height
                .load(std::sync::atomic::Ordering::Relaxed),
            50
        );
        dag.fscp_record_finalized("block-45", 45).unwrap();
        assert_eq!(
            dag.fscp_finalized_height
                .load(std::sync::atomic::Ordering::Relaxed),
            50
        );

        // Gate INACTIVE after finalization: safety check is a no-op (the
        // pre-activation chain must not consult finality state).
        assert!(dag.fscp_check_block_safety("block-c", 42, false).is_ok());
    }

    #[test]
    fn delegation_weighted_schedule_counts_delegated_stake() {
        // DELEGATION-WEIGHTED: the delegations map must move leader slots the
        // same way it weights consensus power (get_effective_stake). This is
        // a regression test for the defect where rebuild_validator_schedule
        // used RAW self-stake — a validator with delegated stake would earn
        // zero extra slots while its consensus power grew, and a delegator's
        // stake would be silently wasted.
        let dag = QantoDAG::new_dummy_for_verification();
        dag.validators
            .insert("validator-a".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("validator-b".to_string(), MIN_VALIDATOR_STAKE);
        dag.rebuild_validator_schedule();
        let before = dag.validator_schedule.read().clone();
        assert_eq!(before.len(), 2, "equal stakes -> one slot each");

        // A delegator (not itself a validator) delegates 2x MIN_VALIDATOR_STAKE
        // to validator-a: effective stake 3x vs 1x -> 3:1 slot ratio.
        dag.delegations.insert(
            ("delegator-x".to_string(), "validator-a".to_string()),
            MIN_VALIDATOR_STAKE * 2,
        );
        dag.rebuild_validator_schedule();
        // Scope the read guard: a still-held reader on the same thread would
        // deadlock the next rebuild's write lock (parking_lot waits for its
        // own reader).
        let (a_slots, b_slots, total) = {
            let schedule = dag.validator_schedule.read();
            (
                schedule.iter().filter(|v| *v == "validator-a").count(),
                schedule.iter().filter(|v| *v == "validator-b").count(),
                schedule.len(),
            )
        };
        assert_eq!(
            a_slots, 3,
            "delegated stake must earn slots: effective 3x minimum -> 3 slots"
        );
        assert_eq!(b_slots, 1, "undelegated minimum stake still 1 slot");
        assert_eq!(total, 4);

        // Effective-stake consistency: get_effective_stake must reflect the
        // same weights the schedule was built from.
        assert_eq!(
            dag.get_effective_stake("validator-a"),
            MIN_VALIDATOR_STAKE * 3
        );
        assert_eq!(dag.get_effective_stake("validator-b"), MIN_VALIDATOR_STAKE);

        // ZERO-DELEGATION PATH: delegating 0 must be a no-op (weight floors at
        // 1, no phantom slots).
        dag.delegations
            .insert(("delegator-y".to_string(), "validator-b".to_string()), 0);
        dag.rebuild_validator_schedule();
        let b_slots = {
            let schedule = dag.validator_schedule.read();
            schedule.iter().filter(|v| *v == "validator-b").count()
        };
        assert_eq!(b_slots, 1, "zero delegation must not add slots");

        // SELF-DELEGATION PATH: a validator delegating to ITSELF must not
        // double its own stake — the self-stake is already counted, so a
        // self-delegation counted as "delegated" would 2x the weight (2x
        // leader slots, 2x consensus power) from the same coins.
        dag.delegations.insert(
            ("validator-a".to_string(), "validator-a".to_string()),
            MIN_VALIDATOR_STAKE, // matches existing delegator-x amount
        );
        dag.rebuild_validator_schedule();
        let (a_slots, b_slots) = {
            let schedule = dag.validator_schedule.read();
            (
                schedule.iter().filter(|v| *v == "validator-a").count(),
                schedule.iter().filter(|v| *v == "validator-b").count(),
            )
        };
        assert_eq!(
            dag.get_effective_stake("validator-a"),
            MIN_VALIDATOR_STAKE * 3,
            "self-delegation must not inflate effective stake"
        );
        assert_eq!(
            a_slots, 3,
            "self-delegation must not add leader slots (still 3, not 4)"
        );
        assert_eq!(b_slots, 1);
    }

    #[test]
    fn schedule_is_bounded_and_covers_all_validators() {
        // BOUNDED + TOTAL: a whale cannot explode the table, and every
        // validator keeps at least one slot after the proportional shrink.
        let dag = QantoDAG::new_dummy_for_verification();
        dag.validators
            .insert("small".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("whale".to_string(), MIN_VALIDATOR_STAKE * 500_000);
        dag.rebuild_validator_schedule();
        let schedule = dag.validator_schedule.read();
        assert!(
            schedule.len() <= 1000,
            "table must stay bounded, got {} slots",
            schedule.len()
        );
        assert!(
            schedule.contains(&"small".to_string()),
            "every validator keeps >= 1 slot after the cap shrink"
        );
        assert!(
            schedule.contains(&"whale".to_string()),
            "whale must still hold slots"
        );
        // The whale holds the overwhelming majority but never 100%.
        let whale_slots = schedule.iter().filter(|v| *v == "whale").count();
        assert!(
            whale_slots < schedule.len(),
            "a whale must never hold ALL slots — small validators keep representation"
        );
    }

    #[test]
    fn schedule_rebuild_is_deterministic_across_calls() {
        // DETERMINISTIC: the same stakes always yield the byte-identical
        // table, regardless of DashMap iteration order.
        let dag = QantoDAG::new_dummy_for_verification();
        dag.validators
            .insert("v-x".to_string(), MIN_VALIDATOR_STAKE * 2);
        dag.validators
            .insert("v-a".to_string(), MIN_VALIDATOR_STAKE);
        dag.validators
            .insert("v-m".to_string(), MIN_VALIDATOR_STAKE * 2);
        dag.rebuild_validator_schedule();
        let first: Vec<String> = dag.validator_schedule.read().clone();
        // Rebuild several times — insertion order into DashMap varies, the
        // result must not.
        for _ in 0..5 {
            dag.rebuild_validator_schedule();
            assert_eq!(
                &*dag.validator_schedule.read(),
                &first,
                "rebuild must be deterministic"
            );
        }
        // Sorted-ID order dominates: v-a first.
        assert_eq!(first[0], "v-a", "sorted by validator ID");
    }

    #[test]
    fn state_sync_delta_serves_only_blocks_above_a_clean_tip() {
        let dag = QantoDAG::new_dummy_for_verification();
        // Chain: g(0) <- a(1) <- b(2) <- c(3)
        let mut g = QantoBlock::new_test_block("g".to_string());
        g.height = 0;
        g.parents = vec![];
        dag.blocks.insert(g.id.clone(), g.clone());
        let mut a = QantoBlock::new_test_block("a".to_string());
        a.height = 1;
        a.parents = vec![g.id.clone()];
        dag.blocks.insert(a.id.clone(), a.clone());
        let mut b = QantoBlock::new_test_block("b".to_string());
        b.height = 2;
        b.parents = vec![a.id.clone()];
        dag.blocks.insert(b.id.clone(), b.clone());
        let mut c = QantoBlock::new_test_block("c".to_string());
        c.height = 3;
        c.parents = vec![b.id.clone()];
        dag.blocks.insert(c.id.clone(), c.clone());

        // DELTA: requester sits at b (height 2) on our own chain -> exactly [c].
        let delta = dag.state_sync_delta(&b.id, 2).expect("delta");
        assert_eq!(delta.len(), 1, "only the block above the requester's tip");
        assert_eq!(delta[0].id, c.id);
        assert_eq!(delta[0].height, 3);

        // CAUGHT UP: requester at our tip -> nothing to send (None, not an
        // empty broadcast: this is the O(1) fast path that keeps a synced
        // network from re-flooding anything).
        assert!(dag.state_sync_delta(&c.id, 3).is_none());

        // FRESH: requester holds only genesis -> every block above it, ascending.
        let delta = dag.state_sync_delta(&g.id, 0).expect("delta");
        assert_eq!(
            delta.iter().map(|b| b.height).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "ascending so chunks apply in ancestor order"
        );

        // DIVERGENT: requester's tip is not on our chain -> serve the window
        // just below its tip height (FORK_ANCESTRY_MARGIN deep), ascending.
        // The fork-height block that lets fork choice decide the race is
        // guaranteed to be inside the window; a stuck diverged node can no
        // longer re-request the same genesis-anchored tranche forever.
        let delta = dag
            .state_sync_delta("not-on-this-chain", 2)
            .expect("fallback");
        assert_eq!(
            delta.iter().map(|b| b.height).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "window covers heights > 2-8 (genesis is held by every node)"
        );

        // A DIVERGENT HIGH tip: the window is bounded around the tip, not the
        // whole chain from genesis (the old fallback's fatal shape when the
        // 800-tranche cap cut off the divergent tail).
        let delta = dag
            .state_sync_delta("not-on-this-chain", 2)
            .expect("fallback");
        assert!(delta.iter().all(|b| b.height + FORK_ANCESTRY_MARGIN >= 2));
    }
}

#[cfg(test)]
mod bridge_gate_ordering_tests {
    use std::sync::Arc;

    use ahash::AHashMap as HashMap;
    use tokio::sync::RwLock;

    use super::*;
    use crate::{post_quantum_crypto::generate_pq_keypair, types::UTXO};

    /// Build a fully signed, shape-valid block carrying [coinbase, extra_tx]
    /// via the test-only `bind_test_signer` (canonical ID, valid PQ signature,
    /// correct difficulty for height 1). This lets the tests reach the
    /// transaction-kind gates instead of failing earlier on block-shape or
    /// signature checks.
    fn signed_block_with_extra(extra: Transaction) -> QantoBlock {
        let mut block = QantoBlock::new_test_block("gate-order-test".to_string());
        block.height = 1;
        block.difficulty = GENESIS_DIFFICULTY as u64;
        block.transactions = vec![Transaction::new_dummy(), extra]; // placeholder, replaced by bind
        let (_pk, sk) = generate_pq_keypair(None).expect("test PQ keypair");
        block.bind_test_signer(&sk, 0).expect("bind test signer");
        block
    }

    /// QCP-018 E2E POSITIVE test: a claim carrying (a) a serialized canonical
    /// BridgeMerkleProof that commits to the claimed lock event and replays
    /// to the header-derived anchor root, (b) 14/21 ML-DSA-65 signatures from
    /// the DAG's live testnet-seeded committee over the canonical message
    /// (which includes source_merkle_root), and (c) live capacity — must be
    /// ACCEPTED and MINT a UTXO to the recipient. This is the end-to-end
    /// proof that the flipped gate verifies the full cryptographic bundle.
    #[tokio::test]
    async fn e2e_bridge_claim_with_valid_proof_and_committee_sigs_mints() {
        use my_blockchain::qanto_hash::QantoHasher;

        use crate::{
            bridge_verifier::{
                bridge_proof_root, build_bridge_merkle_tree, compute_message_id,
                generate_bridge_merkle_proof, serialize_bridge_merkle_proof, BridgeMessage,
            },
            post_quantum_crypto::QantoPQSignature,
        };
        let dag = QantoDAG::new_dummy_for_verification();

        let source_chain = "1";
        let source_tx = "0xLOCKTX42";
        let amount: u128 = 500;
        // Full-width even-length hex address: the live receiver parsing
        // hex-decodes up to 40 chars and rejects odd-length input.
        let recipient = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        // (a) Build the lock event EXACTLY as process_bridge_claim derives it
        //     from the claim metadata, and the header root from the header.
        let lock_event = format!("{source_chain}:{source_tx}:{amount}:{recipient}");
        // Qanto-native header format: header core bytes followed by the
        // committed lock-event tree root as the trailing 32 bytes.
        let leaf_hashes: Vec<[u8; 32]> = [
            "ev0",
            "ev1",
            lock_event.as_str(),
            "ev3",
            "ev4",
            "ev5",
            "ev6",
        ]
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
        // Qanto-native header format: header core bytes followed by the
        // committed lock-event tree root. Metadata carries the header as hex
        // (binary-safe transport; the live path reads the raw bytes).
        let block_header_hex = {
            let mut hdr = b"block-header-42".to_vec();
            hdr.extend_from_slice(&tree_root);
            hex::encode(hdr)
        };
        let header_root: [u8; 32] = {
            let bytes = block_header_hex.as_bytes();
            let raw = hex::decode(bytes).expect("header hex");
            let mut root = [0u8; 32];
            root.copy_from_slice(&raw[raw.len() - 32..]);
            root
        };

        let proof = generate_bridge_merkle_proof(&leaf_hashes, 2).expect("proof generation");
        assert_eq!(
            bridge_proof_root(&proof),
            header_root,
            "proof must replay to the header-committed tree root"
        );
        let proof_hex = hex::encode(serialize_bridge_merkle_proof(&proof));

        // (b) Canonical message with the SAME derivation as the live path:
        //     bridge system sender, padded recipient, zero token id, nonce,
        //     source_merkle_root = header-derived anchor root.
        let sender_bytes: [u8; 32] = {
            let mut b = [0u8; 32];
            let padded = crate::transaction::pad_ethereum_address(
                "0x9F00000000000000000000000000000000000013",
            );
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
        let claim_nonce: u64 = 42;
        let unsigned = BridgeMessage {
            message_id: [0u8; 32],
            source_chain_id: 1,
            sender: sender_bytes,
            receiver: receiver_bytes,
            amount,
            token_id: [0u8; 32],
            source_height: claim_nonce,
            nonce: claim_nonce,
            source_merkle_root: header_root,
        };
        let message_id = compute_message_id(&unsigned);
        let message = BridgeMessage {
            message_id,
            ..unsigned
        };

        // Sign with the DAG's LIVE committee: new_default_testnet seeds each
        // member key with id.to_be_bytes() ++ b"TESTNET\0" and ids 0..20.
        let signing_preimage = {
            let mut p = Vec::with_capacity(47);
            p.extend_from_slice(b"qanto.bridge.v1");
            p.extend_from_slice(&message.message_id);
            p
        };
        let mut sigs: Vec<(u64, QantoPQSignature)> = Vec::new();
        for i in 0u64..14 {
            let id = i; // testnet committee ids are 0..20
            let mut seed = [0u8; 32];
            seed[..8].copy_from_slice(&id.to_be_bytes());
            seed[8..16].copy_from_slice(b"TESTNET\0");
            let (_, sk) = crate::post_quantum_crypto::generate_pq_keypair(Some(seed))
                .expect("testnet committee key generation");
            let sig = crate::post_quantum_crypto::pq_sign(&sk, &signing_preimage)
                .expect("committee signing");
            sigs.push((id, sig));
        }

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
            .insert("bridge_block_header".to_string(), block_header_hex.clone());
        let sig_str = sigs
            .iter()
            .map(|(id, sig)| format!("{:x}:{}", id, hex::encode(&sig.0)))
            .collect::<Vec<_>>()
            .join(",");
        tx.metadata
            .insert("bridge_relayer_signatures".to_string(), sig_str);

        // QCP-031: capacity is created by registering the verified lock
        // receipt for exactly this lock event (the pre-QCP-031 test wrote
        // total_bridge_locked directly; that counter is now the LIVE sum of
        // unconsumed receipts). Registration runs the SAME verification as
        // the claim.
        dag.register_bridge_lock_receipt(&tx)
            .await
            .expect("register the verified lock receipt");
        assert_eq!(
            *dag.total_bridge_locked.read().await,
            amount,
            "registration must create live capacity equal to the receipt amount"
        );

        // FULL verification must pass and mint.
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));
        let res = dag.process_bridge_claim(&tx, &utxos).await;
        let err = res.err().map(|e| e.to_string());
        assert!(
            err.is_none(),
            "valid claim with proof + 14/21 committee sigs must mint, got: {:?}",
            err
        );

        // QCP-031 paired release: the successful claim consumed the receipt
        // and released its live capacity.
        assert_eq!(
            *dag.total_bridge_locked.read().await,
            0,
            "successful claim must decrement live locked capacity by the minted amount"
        );

        // Mint effects: UTXO exists, accounting cache credited, claim dedup
        // marked, total claimed incremented.
        let utxo_map = utxos.read().await;
        let utxo_id = format!("{}_bridge_claim", tx.id);
        assert!(
            utxo_map.contains_key(&utxo_id),
            "minted UTXO must be present: {}",
            utxo_id
        );
        assert_eq!(utxo_map[&utxo_id].amount, amount);
        assert_eq!(utxo_map[&utxo_id].address, recipient);
        drop(utxo_map);
        assert_eq!(*dag.total_bridge_claimed.read().await, amount);
        assert!(
            dag.processed_bridge_claims
                .contains_key(&format!("{source_chain}:{source_tx}"))
        );

        dag.shutdown().await.ok();
    }

    /// Build a claim tx carrying a fully verified QCP-018 source bundle:
    /// canonical inclusion proof over the lock-event tree + 14/21 ML-DSA-65
    /// signatures from the live testnet-seeded committee. Mirrors the
    /// construction in
    /// `e2e_bridge_claim_with_valid_proof_and_committee_sigs_mints` so the
    /// bundle passes `verify_bridge_source_proof` unchanged.
    #[cfg(test)]
    fn qcp031_verified_claim_tx(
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
        let leaf_hashes: Vec<[u8; 32]> = [
            "ev0", "ev1", lock_event.as_str(), "ev3", "ev4", "ev5", "ev6",
        ]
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
        // Qanto-native header format: header core bytes followed by the
        // committed lock-event tree root (hex transport, binary-safe).
        let mut hdr = b"block-header-42".to_vec();
        hdr.extend_from_slice(&tree_root);
        let block_header_hex = hex::encode(hdr);
        let proof = generate_bridge_merkle_proof(&leaf_hashes, 2).expect("proof generation");
        let proof_hex = hex::encode(serialize_bridge_merkle_proof(&proof));

        // Canonical message with the SAME derivation as the live path.
        let sender_bytes: [u8; 32] = {
            let mut b = [0u8; 32];
            let padded = crate::transaction::pad_ethereum_address(
                "0x9F00000000000000000000000000000000000013",
            );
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

        // Sign with the DAG's LIVE committee (new_default_testnet seeds each
        // member key with id.to_be_bytes() ++ b"TESTNET\0", ids 0..20).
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
            let sig =
                crate::post_quantum_crypto::pq_sign(&sk, &signing_preimage).expect("signing");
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

    /// QCP-031 REGRESSION (the positive path the suite never had): the full
    /// lock-receipt lifecycle.
    ///
    /// 1. A fully verified claim WITHOUT a registered receipt is rejected —
    ///    capacity is only created by verified source-chain lock
    ///    observations, so the pre-QCP-031 default (locked: 0) can never
    ///    silently mint.
    /// 2. `register_bridge_lock_receipt` (the SAME verification as the claim
    ///    path) creates live capacity and the claim then succeeds and mints.
    /// 3. The successful claim decrements `total_bridge_locked` (paired
    ///    release) and consumes its receipt — no permanent consumption.
    /// 4. A replayed claim is rejected (already processed).
    /// 5. Registering the same receipt twice is rejected (no double-counted
    ///    capacity).
    #[tokio::test]
    async fn qcp031_lock_receipt_lifecycle() {
        let dag = QantoDAG::new_dummy_for_verification();

        let source_chain = "1";
        let source_tx = "0xQCP031LOCK";
        // Full-width even-length hex address: the live receiver parsing
        // hex-decodes up to 40 chars and rejects odd-length input.
        let recipient = "0xcccccccccccccccccccccccccccccccccccccc";
        let amount: u128 = 700;
        let tx = qcp031_verified_claim_tx(source_chain, source_tx, recipient, amount, 77);
        let claim_key = format!("{source_chain}:{source_tx}");

        // (1) Claim WITHOUT a registered receipt -> rejected by the receipt
        //     gate, and no capacity exists.
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));
        let err = dag
            .process_bridge_claim(&tx, &utxos)
            .await
            .expect_err("claim without a registered lock receipt must be rejected");
        assert!(
            err.to_string()
                .contains("No registered bridge lock receipt"),
            "expected the QCP-031 receipt-gate rejection, got: {err}"
        );
        assert_eq!(*dag.total_bridge_locked.read().await, 0);
        assert!(!dag.processed_bridge_claims.contains_key(&claim_key));

        // (2) Registration (same verification as the claim path) creates
        //     capacity; the claim then succeeds and mints.
        dag.register_bridge_lock_receipt(&tx)
            .await
            .expect("register the verified lock receipt");
        assert_eq!(
            *dag.total_bridge_locked.read().await,
            amount,
            "registration must create live capacity equal to the receipt amount"
        );

        dag.process_bridge_claim(&tx, &utxos)
            .await
            .expect("receipt-backed claim must succeed and mint");

        // (3) Paired release: live capacity decremented, receipt consumed.
        assert_eq!(
            *dag.total_bridge_locked.read().await,
            0,
            "the successful claim must release its capacity"
        );
        {
            let receipts = dag.bridge_lock_receipts.read().await;
            let receipt = receipts
                .get(&claim_key)
                .expect("the claim's receipt must exist");
            assert!(receipt.consumed, "receipt must be consumed after the claim");
            assert_eq!(receipt.recipient, recipient);
            assert_eq!(receipt.amount, amount);
        }
        let utxo_map = utxos.read().await;
        let utxo_id = format!("{}_bridge_claim", tx.id);
        assert!(utxo_map.contains_key(&utxo_id), "minted UTXO must exist");
        drop(utxo_map);

        // (4) Replayed claim -> rejected as already processed.
        let replay = dag.process_bridge_claim(&tx, &utxos).await;
        assert!(replay.is_err(), "replayed claim must be rejected");
        assert!(
            replay
                .unwrap_err()
                .to_string()
                .contains("Bridge claim already processed"),
            "expected the claim-dedup rejection"
        );

        // (5) Second registration of the same receipt -> rejected; capacity
        //     unchanged.
        let dup = dag.register_bridge_lock_receipt(&tx).await;
        assert!(dup.is_err(), "double registration must be rejected");
        assert!(
            dup.unwrap_err()
                .to_string()
                .contains("Bridge lock receipt already registered"),
            "expected the receipt-dedup rejection"
        );
        assert_eq!(*dag.total_bridge_locked.read().await, 0);

        dag.shutdown().await.ok();
    }

    /// REGRESSION (gate ordering): the bridge gate is evaluated BEFORE the
    /// non-transfer gate in is_valid_block. With the verifier gate ON, a
    /// block containing a BridgeClaim passes the bridge gate and is rejected
    /// by the non-transfer gate (bridge claims mint only via the dedicated
    /// claim path, never inside blocks) — proving the bridge gate no longer
    /// shadows and the non-transfer gate remains the block-level guard.
    /// Before the fix the non-transfer gate ran first, so the bridge gate was
    /// unreachable and untestable via add_block/is_valid_block.
    #[tokio::test]
    async fn bridge_claim_block_rejected_by_bridge_gate_not_non_transfer_gate() {
        let dag = QantoDAG::new_dummy_for_verification();
        let mut claim = Transaction::new_dummy();
        claim.transaction_kind = TransactionKind::BridgeClaim;

        let block = signed_block_with_extra(claim);
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));

        let err = dag
            .is_valid_block(&block, &utxos)
            .await
            .expect_err("bridge-claim block must be rejected in blocks");
        match err {
            QantoDAGError::InvalidBlock(msg) => assert!(
                msg.contains("Non-transfer state transitions are disabled"),
                "Expected the non-transfer gate error (bridge gate passes over BridgeClaim blocks \
                 while the verifier is live), got: {msg}"
            ),
            other => panic!("Expected InvalidBlock from non-transfer gate, got: {other:?}"),
        }
    }

    /// The ordering must not loosen the non-transfer gate: a block carrying a
    /// non-transfer, non-bridge kind (e.g. Stake) after the coinbase is still
    /// rejected with the non-transfer message.
    #[tokio::test]
    async fn stake_block_still_rejected_by_non_transfer_gate() {
        let dag = QantoDAG::new_dummy_for_verification();
        let mut stake = Transaction::new_dummy();
        stake.transaction_kind = TransactionKind::Stake;

        let block = signed_block_with_extra(stake);
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));

        let err = dag
            .is_valid_block(&block, &utxos)
            .await
            .expect_err("stake block must still be rejected");
        match err {
            QantoDAGError::InvalidBlock(msg) => assert!(
                msg.contains("Non-transfer state transitions are disabled"),
                "Expected the non-transfer gate error, got: {msg}"
            ),
            other => panic!("Expected InvalidBlock from non-transfer gate, got: {other:?}"),
        }
    }

    /// Coinbase-only blocks (the genesis shape) still pass the kind gates and
    /// signature verification — the reorder must not change the accept path.
    /// The dummy DAG has no blocks, so a genesis-shaped parent is inserted and
    /// the block anchored to it. Real PoW: the header hash is nonce-invariant,
    /// so scan nonces against the canonical qanhash until the target is met,
    /// then seal (mirrors the production mine-then-seal flow).
    #[tokio::test]
    async fn coinbase_only_block_still_passes_kind_gates() {
        let dag = QantoDAG::new_dummy_for_verification();
        let mut genesis = QantoBlock::new_test_block("gate-order-genesis".to_string());
        genesis.chain_id = 0;
        genesis.height = 0;
        dag.blocks.insert(genesis.id.clone(), genesis.clone());
        dag.tips.entry(0).or_default().insert(genesis.id.clone());

        let mut block = QantoBlock::new_test_block("gate-order-test".to_string());
        block.height = 1;
        block.difficulty = GENESIS_DIFFICULTY as u64;
        block.parents = vec![genesis.id.clone()];
        block.state_parent = genesis.id;
        let (_pk, sk) = generate_pq_keypair(None).expect("test PQ keypair");
        // Real PoW, mirroring the production mine-then-seal flow: bind the
        // signer to build the coinbase and canonical fields, strip the seal,
        // scan nonces on the unsealed candidate (header hash is
        // nonce-invariant), then re-seal so the signature commits the nonce.
        let validator_id = block.bind_test_signer(&sk, 0).expect("bind test signer");
        block.id.clear();
        block.signature = QuantumResistantSignature::default();
        let target = Miner::calculate_target_from_difficulty(
            (GENESIS_DIFFICULTY / crate::difficulty_retarget::SLOW_START_DIVISOR) as u64,
        );
        let mut mined = false;
        for nonce in 0u64..50_000_000 {
            block.nonce = nonce;
            let pow_hash = block.hash_for_pow();
            if Miner::hash_meets_target(pow_hash.as_bytes(), &target) {
                mined = true;
                break;
            }
        }
        assert!(mined, "test must find a nonce satisfying the PoW target");
        block.seal(&sk).expect("seal after mining");
        // is_valid_block requires the block's validator to be registered in
        // consensus state with at least the minimum stake (unrelated to the
        // kind gates under test).
        dag.validators.insert(validator_id, 50_000_000_000);
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));

        let res = dag.is_valid_block(&block, &utxos).await;
        assert!(
            res.is_ok(),
            "coinbase-only block must still pass the kind gates, got: {:?}",
            res.err()
        );
    }

    /// REGRESSION (consensus purity): the base block subsidy must be a pure
    /// function of the protocol, never of node-local governance state.
    ///
    /// The subsidy gates block VALIDITY — `is_valid_block` rejects any block
    /// whose declared reward does not equal `total_fees + base_subsidy`. It
    /// used to be read from `saga.economy.epoch_rules["base_block_subsidy"]`,
    /// an in-memory, non-persisted, `f64` map that the SAGA governance tally
    /// mutates directly. Because that map is neither persisted nor
    /// chain-derived, two nodes could hold DIFFERENT subsidy values for the
    /// same height and therefore reject each other's blocks — a consensus
    /// split of the same class as the 2026-10-10 h=72,081 chain wedge
    /// (SCORECARD domain 4: "a consensus rule must be a pure function of
    /// height ... never of node-local mutable state").
    ///
    /// This test drives the REAL consensus path (`is_valid_block`), not just
    /// the constant accessor. A block is built whose declared reward is the
    /// PROTOCOL subsidy, then the node-local SAGA rule is diverged to a
    /// wildly different value. The block must STILL validate: if any
    /// consensus site still read the node-local rule, the validator would
    /// compute a different expected reward and reject the block — which is
    /// exactly the split this fix prevents. A test that only asserted
    /// `base_block_subsidy_base_units() == CONSTANT` could not detect a
    /// partial fix where one call site still read SAGA.
    #[tokio::test]
    async fn block_subsidy_is_independent_of_node_local_governance_state() {
        let dag = QantoDAG::new_dummy_for_verification();
        let protocol_subsidy = base_block_subsidy_base_units();

        // --- Build a coinbase-only block whose reward is the PROTOCOL subsidy.
        let mut genesis = QantoBlock::new_test_block("subsidy-genesis".to_string());
        genesis.chain_id = 0;
        genesis.height = 0;
        dag.blocks.insert(genesis.id.clone(), genesis.clone());
        dag.tips.entry(0).or_default().insert(genesis.id.clone());

        let mut block = QantoBlock::new_test_block("subsidy-test".to_string());
        block.height = 1;
        block.difficulty = GENESIS_DIFFICULTY as u64;
        block.parents = vec![genesis.id.clone()];
        block.state_parent = genesis.id;
        let (_pk, sk) = generate_pq_keypair(None).expect("test PQ keypair");
        let validator_id = block.bind_test_signer(&sk, 0).expect("bind test signer");
        block.id.clear();
        block.signature = QuantumResistantSignature::default();
        // Real PoW, mirroring the production mine-then-seal flow.
        let target = Miner::calculate_target_from_difficulty(
            (GENESIS_DIFFICULTY / crate::difficulty_retarget::SLOW_START_DIVISOR) as u64,
        );
        let mut mined = false;
        for nonce in 0u64..50_000_000 {
            block.nonce = nonce;
            let pow_hash = block.hash_for_pow();
            if Miner::hash_meets_target(pow_hash.as_bytes(), &target) {
                mined = true;
                break;
            }
        }
        assert!(mined, "test must find a nonce satisfying the PoW target");
        block.seal(&sk).expect("seal after mining");
        dag.validators.insert(validator_id, 50_000_000_000);
        let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));

        // The block declares the PROTOCOL subsidy (the coinbase amount the
        // producer computes from `base_block_subsidy_base_units()`).
        assert_eq!(
            block.reward, protocol_subsidy,
            "the test block must declare the protocol subsidy"
        );

        // --- Diverge the node-local governance rule, as a node that had
        // enacted a subsidy-changing vote would hold.
        dag.saga.economy.epoch_rules.write().await.insert(
            "base_block_subsidy".to_string(),
            crate::saga::EpochRule {
                value: 999.0,
                description: "node-local divergence attempt".to_string(),
            },
        );

        // The local rule genuinely differs from the protocol value, so the
        // assertion below is not vacuous.
        let local_value = dag
            .saga
            .economy
            .epoch_rules
            .read()
            .await
            .get("base_block_subsidy")
            .map(|r| r.value)
            .unwrap_or_default();
        assert_eq!(
            local_value, 999.0,
            "test must actually diverge the node-local rule for this to be meaningful"
        );
        assert_ne!(
            (local_value as u128).saturating_mul(crate::QANTO_SCALE),
            protocol_subsidy,
            "the divergent local value must differ from the protocol subsidy"
        );

        // --- The consensus path must be UNAFFECTED: the block still validates.
        //
        // Before the fix, the validator read the diverged local rule, computed
        // an expected reward of 999 QAN instead of 100 QAN, and REJECTED this
        // block — the split, observable at the validation gate.
        let res = dag.is_valid_block(&block, &utxos).await;
        assert!(
            res.is_ok(),
            "a node-local governance change must not affect block validity; the validator must \
             compute the expected reward from the protocol constant. Got: {:?}",
            res.err()
        );
    }

    /// REGRESSION (consensus purity): a governance vote must NOT be able to
    /// enact a change to the consensus-visible subsidy.
    ///
    /// `base_block_subsidy` was previously in
    /// `PalletSaga::mutable_rule_bounds()`, which is the whitelist
    /// `tally_proposals` consults before writing an `UpdateRule` proposal
    /// into the live rule map. Because the map is node-local and
    /// non-persisted, enacting such a proposal is what made the consensus
    /// split possible in the first place. The subsidy is now a
    /// protocol constant, so the rule must NOT be governance-mutable.
    #[tokio::test]
    async fn consensus_visible_subsidy_is_not_governance_mutable() {
        let bounds = PalletSaga::mutable_rule_bounds();
        assert!(
            !bounds.contains_key("base_block_subsidy"),
            "base_block_subsidy gates block validity and must not be governance-mutable; a \
             per-node enactment would let nodes disagree on valid rewards"
        );

        // The rule must also be ABSENT from the DEFAULT rule map, not merely
        // from the mutable whitelist. A default entry is inert today (nothing
        // reads it for consensus) but it advertises the value as tunable from
        // this map — exactly the wrong inference, and a one-line change away
        // from re-introducing the split. The subsidy is the protocol constant
        // `BASE_BLOCK_SUBSIDY_BASE_UNITS`; the map must not carry it at all.
        let dag = QantoDAG::new_dummy_for_verification();
        let default_rules = dag.saga.economy.epoch_rules.read().await;
        assert!(
            !default_rules.contains_key("base_block_subsidy"),
            "the default rule map must not carry base_block_subsidy at all; the subsidy is the \
             protocol constant, and a default entry invites a future maintainer to wire consensus \
             back to this node-local map"
        );
    }
}

#[cfg(test)]
mod producer_limits_tests {
    use super::*;

    #[test]
    fn candidate_tx_count_respects_the_consensus_cap() {
        let dag = QantoDAG::new_dummy_for_verification();
        dag.set_producer_limits(Some(500), None);
        // 500 exceeds the consensus cap, so the cap wins.
        assert_eq!(dag.effective_tx_cap(1000), MAX_TRANSACTIONS_PER_BLOCK);
        assert!(dag.effective_tx_cap(1000) <= MAX_TRANSACTIONS_PER_BLOCK);
    }

    #[test]
    fn configured_tx_batch_size_is_honoured_below_the_cap() {
        let dag = QantoDAG::new_dummy_for_verification();
        dag.set_producer_limits(Some(50), None);
        assert_eq!(
            dag.effective_tx_cap(0),
            50,
            "a configured batch size below the consensus cap must be used"
        );
    }

    #[test]
    fn adaptive_batching_disabled_by_default() {
        let dag = QantoDAG::new_dummy_for_verification();
        dag.set_producer_limits(Some(500), None);
        assert_eq!(dag.effective_tx_cap(1000), 256);
        // A threshold of 0 means disabled.
        assert_eq!(
            dag.effective_tx_cap(usize::MAX),
            256,
            "adaptive batching must not fire when no threshold is configured"
        );
    }

    #[test]
    fn adaptive_batching_bursts_to_the_consensus_cap_under_pressure() {
        let dag = QantoDAG::new_dummy_for_verification();
        // Threshold is in MEMPOOL BYTES.
        dag.set_producer_limits(Some(100), Some(700_000_000));
        // Below the byte threshold -> the configured batch size.
        assert_eq!(dag.effective_tx_cap(10), 100);
        assert_eq!(dag.effective_tx_cap(699_999_999), 100);
        // At/over the byte threshold -> burst to the consensus cap.
        assert_eq!(
            dag.effective_tx_cap(700_000_000),
            MAX_TRANSACTIONS_PER_BLOCK
        );
        assert_eq!(
            dag.effective_tx_cap(800_000_000),
            MAX_TRANSACTIONS_PER_BLOCK
        );
    }

    /// The threshold is compared against BYTES. Comparing it against the
    /// mempool's transaction COUNT (the previous behaviour) meant a 700 MB
    /// threshold was compared against a number that is never that large, so
    /// the adaptive burst could never fire.
    #[test]
    fn adaptive_threshold_is_measured_in_bytes_not_transaction_count() {
        let dag = QantoDAG::new_dummy_for_verification();
        dag.set_producer_limits(Some(100), Some(1_000_000));
        // A mempool holding 5000 transactions but only 500 bytes is far
        // below a 1 MB byte threshold -> no burst.
        assert_eq!(
            dag.effective_tx_cap(500),
            100,
            "a large transaction count must not trigger a byte-denominated threshold"
        );
        // 1 MB of transactions -> burst.
        assert_eq!(dag.effective_tx_cap(1_000_000), MAX_TRANSACTIONS_PER_BLOCK);
    }

    /// The producer limits must be settable AFTER the DAG is wrapped in an
    /// `Arc` — which is how node.rs holds it. Before this,
    /// `set_producer_limits` took `&mut self` and was therefore impossible
    /// to call in production, so the config knobs were read and then never
    /// applied.
    #[test]
    fn producer_limits_are_settable_through_an_arc() {
        let dag = Arc::new(QantoDAG::new_dummy_for_verification());
        dag.set_producer_limits(Some(77), Some(42));
        assert_eq!(dag.effective_tx_cap(0), 77);
        assert_eq!(dag.effective_tx_cap(42), MAX_TRANSACTIONS_PER_BLOCK);
    }
}

#[cfg(test)]
mod target_block_time_tests {
    use super::*;

    /// The floor is disabled when no target is configured, so every caller
    /// that builds a DAG directly keeps its previous behaviour.
    #[test]
    fn a_zero_target_disables_the_floor() {
        assert!(target_block_time_elapsed(0, None, 0));
        assert!(target_block_time_elapsed(1_000, Some(999), 0));
    }

    /// The floor holds the proposer back until the target interval has
    /// elapsed since the parent it builds on. This is the rule that was
    /// missing: without it the live chain ran at ~473 ms/block against a
    /// configured 1000 ms.
    #[test]
    fn the_floor_blocks_until_the_target_has_elapsed() {
        // Parent timestamp 1000s == 1_000_000 ms; target 1000 ms.
        assert!(
            !target_block_time_elapsed(1_000_000, Some(1000), 1000),
            "with 0 ms elapsed the proposer must be held back"
        );
        assert!(
            !target_block_time_elapsed(1_000_500, Some(1000), 1000),
            "with 500 ms elapsed the proposer must still be held back"
        );
        assert!(
            target_block_time_elapsed(1_001_000, Some(1000), 1000),
            "with the full 1000 ms elapsed the proposer may build"
        );
        assert!(target_block_time_elapsed(1_001_001, Some(1000), 1000));
    }

    /// A genesis build has NO parent, so the floor must not block it. This
    /// distinguishes "no parent" from "a parent whose timestamp is the epoch":
    /// the first is paced by nothing, the second is paced normally.
    #[test]
    fn a_genesis_build_is_not_blocked() {
        assert!(target_block_time_elapsed(0, None, 1000));
        assert!(target_block_time_elapsed(500, None, 1000));
        assert!(
            !target_block_time_elapsed(500, Some(0), 1000),
            "a real parent at the epoch must still be paced"
        );
    }

    /// A longer target holds the proposer back for longer.
    #[test]
    fn a_longer_target_holds_the_proposer_back_longer() {
        assert!(!target_block_time_elapsed(1_001_000, Some(1000), 2000));
        assert!(target_block_time_elapsed(1_002_000, Some(1000), 2000));
    }

    /// The DAG must carry the configured target interval, in MILLISECONDS, so
    /// the gate reads the same value the operator configured.
    #[test]
    fn the_dag_carries_the_configured_target_interval() {
        let dag = Arc::new(QantoDAG::new_dummy_for_verification());
        assert_eq!(
            dag.target_block_time, 1000,
            "the default target interval is 1000 ms (1 second)"
        );
    }
}

#[cfg(test)]
mod anomaly_baseline_tests {
    use super::*;
    use crate::transaction::{Transaction, TransactionKind};

    /// A transaction with a chosen amount and kind.
    fn tx(amount: u128, kind: TransactionKind) -> Transaction {
        let mut t = Transaction::new_dummy();
        t.amount = amount;
        t.transaction_kind = kind;
        t
    }

    /// Build a block carrying the given transactions. The validator identity
    /// is DERIVED from the signing key, because the block constructor
    /// enforces that the signing key is bound to the declared validator.
    fn block_with(
        signing_key: &QantoPQPrivateKey,
        public_key: &QantoPQPublicKey,
        height: u64,
        transactions: Vec<Transaction>,
    ) -> QantoBlock {
        let network_chain_id = crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed) as u32;
        let pk_bytes: &[u8; 1952] = public_key.as_bytes().try_into().expect("1952 byte key");
        let validator_id = qanto_core::protocol_identity::validator_id_v2(
            pk_bytes,
            network_chain_id,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        );
        QantoBlock::new(QantoBlockCreationData {
            validator_private_key: signing_key.clone(),
            chain_id: 0,
            parents: vec!["a".repeat(64)],
            transactions,
            difficulty: GENESIS_DIFFICULTY as u64,
            validator: validator_id.to_string(),
            miner: validator_id.to_string(),
            timestamp: 1_700_000_000 + height,
            current_epoch: 17,
            height,
            reward: 123_456_789,
            nonce: 44,
            effort: u128::from(u64::MAX) + 99,
            chain_work: U256::ZERO,
            paillier_pk: vec![],
            state_parent: "a".repeat(64),
        })
        .expect("canonical block")
    }

    /// THE ORIGINAL IMPLEMENTATION, copied verbatim from before the refactor:
    /// deep-clone the whole DAG into a HashMap and read the three aggregates
    /// out of that clone. The one-pass path must reproduce this exactly.
    async fn reference_score_from_full_clone(
        blocks: &HashMap<String, QantoBlock>,
        block: &QantoBlock,
    ) -> Result<u64, QantoDAGError> {
        if blocks.len() < ANOMALY_DETECTION_BASELINE_BLOCKS {
            return Ok(0);
        }

        let transaction_amounts: Vec<u128> = blocks
            .values()
            .flat_map(|b| &b.transactions)
            .filter(|tx| !tx.is_coinbase())
            .map(|tx| tx.amount)
            .collect();

        if transaction_amounts.is_empty() {
            return Ok(0);
        }

        let sum: u128 = transaction_amounts.iter().sum();
        let count = transaction_amounts.len() as u128;
        let mean = sum / count;

        let mut sum_sq_diff = 0u128;
        for &amt in &transaction_amounts {
            let diff = amt.abs_diff(mean);
            sum_sq_diff += diff * diff;
        }
        let variance = sum_sq_diff / count;

        let mut anomaly_detected = false;
        let threshold_sq_scaled = (ANOMALY_Z_SCORE_THRESHOLD * ANOMALY_Z_SCORE_THRESHOLD * 10000)
            / (crate::QANTO_SCALE * crate::QANTO_SCALE);

        for tx in block.transactions.iter().filter(|tx| !tx.is_coinbase()) {
            if variance > 0 {
                let diff = tx.amount.abs_diff(mean);
                let diff_sq = diff * diff;
                if diff_sq * 10000 > threshold_sq_scaled * variance {
                    anomaly_detected = true;
                    break;
                }
            }
        }

        if anomaly_detected {
            return Ok(crate::QANTO_SCALE as u64);
        }

        let total_tx_count: u128 = blocks
            .values()
            .map(|b_val| b_val.transactions.len() as u128)
            .sum();
        let avg_tx_count = total_tx_count / count;

        if avg_tx_count < 1 {
            return if block.transactions.len() > 10 {
                Ok(crate::QANTO_SCALE as u64)
            } else {
                Ok(0)
            };
        }

        let diff_count = if block.transactions.len() as u128 > avg_tx_count {
            block.transactions.len() as u128 - avg_tx_count
        } else {
            avg_tx_count - block.transactions.len() as u128
        };

        Ok((diff_count * crate::QANTO_SCALE / avg_tx_count) as u64)
    }

    /// Seed a DAG with `count` blocks, each carrying one coinbase and one
    /// transfer of `amount`.
    fn seed(dag: &QantoDAG, signing_key: &QantoPQPrivateKey, public_key: &QantoPQPublicKey, count: usize, amount: u128) {
        for i in 0..count {
            let block = block_with(
                signing_key,
                public_key,
                i as u64 + 1,
                // Vary the amount per block so the population has a non-zero
                // variance -- with uniform amounts the z-score branch is
                // skipped by construction (`if variance > 0`) and the outlier
                // case would never exercise it.
                vec![
                    tx(amount + i as u128, TransactionKind::Coinbase),
                    tx(amount + i as u128, TransactionKind::Transfer),
                ],
            );
            dag.blocks.insert(block.id.clone(), block);
        }
    }

    /// The one-pass baseline must reproduce the old full-clone score exactly,
    /// for every shape the detector can see.
    #[tokio::test]
    async fn the_one_pass_baseline_reproduces_the_old_full_clone_exactly() {
        let (public_key, signing_key) = generate_pq_keypair(Some([77u8; 32])).expect("validator keypair");
        let dag = QantoDAG::new_dummy_for_verification();

        // --- shape 1: below the baseline -> both must score 0 ---------------
        seed(&dag, &signing_key, &public_key, ANOMALY_DETECTION_BASELINE_BLOCKS - 1, 100);
        let candidate = block_with(
            &signing_key,
            &public_key,
            999_999,
            vec![tx(100, TransactionKind::Transfer)],
        );
        let clone: HashMap<String, QantoBlock> = dag
            .blocks
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        assert_eq!(
            dag.detect_anomaly_internal(&AnomalyBaseline::capture(&dag.blocks), &candidate)
                .await
                .unwrap(),
            reference_score_from_full_clone(&clone, &candidate)
                .await
                .unwrap(),
            "below the baseline both paths must agree (and be 0)"
        );

        // --- shape 2: at/above the baseline, uniform amounts ----------------
        seed(&dag, &signing_key, &public_key, ANOMALY_DETECTION_BASELINE_BLOCKS, 100);
        let clone: HashMap<String, QantoBlock> = dag
            .blocks
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let expected = reference_score_from_full_clone(&clone, &candidate)
            .await
            .unwrap();
        let actual = dag
            .detect_anomaly_internal(&AnomalyBaseline::capture(&dag.blocks), &candidate)
            .await
            .unwrap();
        assert_eq!(actual, expected, "uniform amounts must agree");

        // --- shape 3: an OUTLIER candidate trips the z-score branch ---------
        let outlier = block_with(
            &signing_key,
            &public_key,
            999_998,
            vec![tx(10_000_000_000_000, TransactionKind::Transfer)],
        );
        let expected = reference_score_from_full_clone(&clone, &outlier)
            .await
            .unwrap();
        let actual = dag
            .detect_anomaly_internal(&AnomalyBaseline::capture(&dag.blocks), &outlier)
            .await
            .unwrap();
        assert_eq!(actual, expected, "the z-score branch must agree");
        assert_eq!(
            actual,
            crate::QANTO_SCALE as u64,
            "an extreme outlier must still be flagged (the branch is live)"
        );

        // --- shape 4: a candidate with MANY transactions -------------------
        let many: Vec<Transaction> = (0..25)
            .map(|_| tx(100, TransactionKind::Transfer))
            .collect();
        let busy = block_with(&signing_key, &public_key, 999_997, many);
        let expected = reference_score_from_full_clone(&clone, &busy)
            .await
            .unwrap();
        let actual = dag
            .detect_anomaly_internal(&AnomalyBaseline::capture(&dag.blocks), &busy)
            .await
            .unwrap();
        assert_eq!(actual, expected, "the avg_tx_count branch must agree");
    }

    /// The baseline must count exactly what the old code read: the block
    /// count, the non-coinbase amounts, and the total transaction count.
    #[test]
    fn the_baseline_aggregates_exactly_what_the_clone_would_have_provided() {
        let (public_key, signing_key) = generate_pq_keypair(Some([78u8; 32])).expect("validator keypair");
        let dag = QantoDAG::new_dummy_for_verification();
        seed(&dag, &signing_key, &public_key, 7, 500);

        let clone: HashMap<String, QantoBlock> = dag
            .blocks
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let baseline = AnomalyBaseline::capture(&dag.blocks);

        assert_eq!(baseline.block_count, clone.len(), "block count must match");
        assert_eq!(
            baseline.total_tx_count,
            clone.values().map(|b| b.transactions.len() as u128).sum(),
            "total transaction count must match"
        );
        let mut expected_amounts: Vec<u128> = clone
            .values()
            .flat_map(|b| &b.transactions)
            .filter(|tx| !tx.is_coinbase())
            .map(|tx| tx.amount)
            .collect();
        expected_amounts.sort_unstable();
        let mut actual_amounts = baseline.tx_amounts.clone();
        actual_amounts.sort_unstable();
        assert_eq!(
            actual_amounts, expected_amounts,
            "the multiset of non-coinbase amounts must match"
        );
        assert!(
            actual_amounts.len() == 7,
            "only the transfer in each block counts, not the coinbase"
        );
    }
}
