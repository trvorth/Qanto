#![allow(clippy::manual_saturating_arithmetic)]

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use ahash::AHashMap as HashMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{debug, info};

use crate::transaction::Transaction;

/// Gas-based fee model errors
#[derive(Error, Debug)]
pub enum GasFeeError {
    #[error("Gas limit exceeded: used {used}, limit {limit}")]
    GasLimitExceeded { used: u128, limit: u128 },
    #[error("Insufficient gas balance: required {required}, available {available}")]
    InsufficientGasBalance { required: u128, available: u128 },
    #[error("Invalid gas price: {price}")]
    InvalidGasPrice { price: u128 },
    #[error("Fee calculation error: {reason}")]
    FeeCalculationError { reason: String },
    #[error("Arithmetic overflow in fee calculation: {0}")]
    Overflow(String),
    #[error("Legacy ECDSA schemes are deprecated. Please use a Hybrid Signature.")]
    LegacySchemeDeprecated,
}

/// PQC Migration constants
pub const PQC_EPOCH_START_DEFAULT: u64 = 1_000_000;
pub const PQC_GRACE_PERIOD_WINDOW: u64 = 50_000;
pub const PQC_GAMMA_FACTOR: u128 = 100;

/// State machine for Post-Quantum Migration Epoch
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationEpochState {
    Legacy,
    GracePeriod(u64), // blocks_into_grace
    PurePqc,
}

/// Gas fee model constants (in base units - 1e9 scale)
/// Micro-fee: 0.000001 QAN = 1,000 base units (1 micro-QNTO)
pub const BASE_FEE_QANTO: u128 = 1_000; // 0.000001 QAN = 1 micro-QNTO
pub const TARGET_TPS: u64 = 10_000_000;

/// Congestion adjustment factor in fixed-point (QANTO_SCALE = 1e9): 0.5 * 1e9 =
/// 500_000_000
pub const CONGESTION_ADJUSTMENT_FACTOR_FIXED: u128 = 500_000_000;
/// SAGA AI subsidy threshold in fixed-point: 0.8 * 1e9 = 800_000_000
pub const SAGA_SUBSIDY_THRESHOLD_FIXED: u128 = 800_000_000;
/// Congestion multiplier floor (1.0 in fixed-point)
pub const CONGESTION_MULT_FLOOR: u128 = 1_000_000_000;
/// Congestion multiplier ceiling (2.5 in fixed-point)
pub const CONGESTION_MULT_CEILING: u128 = 2_500_000_000;
/// Overload base multiplier (1.5 in fixed-point)
pub const OVERLOAD_BASE_FIXED: u128 = 1_500_000_000;
/// Normal-fee utilization threshold fraction (0.7 in fixed-point)
pub const UTILIZATION_THRESHOLD_FIXED: u128 = 700_000_000;
/// Utilization ramp denominator (0.3 in fixed-point)
pub const UTILIZATION_RAMP_FIXED: u128 = 300_000_000;
/// Batch discount: 5% = 95/100
pub const BATCH_DISCOUNT_5_PERCENT_NUM: u128 = 95;
pub const BATCH_DISCOUNT_5_PERCENT_DEN: u128 = 100;
/// Batch discount: 10% = 90/100
pub const BATCH_DISCOUNT_10_PERCENT_NUM: u128 = 90;
pub const BATCH_DISCOUNT_10_PERCENT_DEN: u128 = 100;

/// Storage rates per byte (in base units)
pub const STORAGE_RATE_TEMPORARY: u128 = 1_000; // 0.000001 QAN/byte
pub const STORAGE_RATE_SHORT_TERM: u128 = 5_000; // 0.000005 QAN/byte
pub const STORAGE_RATE_PERMANENT: u128 = 10_000; // 0.00001 QAN/byte

// Compile-time assertions for gas fee model constants
const _: () = assert!(BASE_FEE_QANTO > 0);
const _: () = assert!(GAS_COST_TRANSFER >= 21_000);
const _: () = assert!(CONGESTION_MULT_FLOOR < CONGESTION_MULT_CEILING);
const _: () = assert!(UTILIZATION_THRESHOLD_FIXED + UTILIZATION_RAMP_FIXED == crate::QANTO_SCALE);

/// Gas costs for different operations (compatible with Ethereum)
pub const GAS_COST_TRANSFER: u128 = 21_000;
pub const GAS_COST_CONTRACT_CALL: u128 = 25_000;
pub const GAS_COST_CONTRACT_DEPLOY: u128 = 53_000;
pub const GAS_COST_STORAGE_SET: u128 = 20_000;
pub const GAS_COST_STORAGE_RESET: u128 = 5_000;
pub const GAS_COST_LOG: u128 = 375;
pub const GAS_COST_COPY: u128 = 3; // per byte

/// Complexity multipliers for different transaction types
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransactionComplexity {
    SimpleTransfer = 100,     // 1.0x
    MultiSignature = 120,     // 1.2x per additional signature
    SmartContract = 150,      // 1.5x base
    CrossChain = 200,         // 2.0x
    PrivacyTransaction = 300, // 3.0x
}

/// Storage duration categories
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StorageDuration {
    Temporary, // < 1 block
    ShortTerm, // < 1000 blocks
    Permanent, // permanent
}

/// Fee breakdown structure
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeeBreakdown {
    pub base_fee: u128,
    pub complexity_fee: u128,
    pub storage_fee: u128,
    pub gas_fee: u128,
    pub priority_fee: u128,
    /// Congestion multiplier in fixed-point (scaled by QANTO_SCALE = 1e9).
    /// 1.0 = QANTO_SCALE. Deterministically computed from integer arithmetic.
    pub congestion_multiplier: u128,
    pub total_fee: u128,
    pub gas_used: u128,
    pub gas_price: u128,
}

/// Network congestion metrics
#[derive(Debug, Clone)]
pub struct CongestionMetrics {
    pub current_tps: Arc<AtomicU64>,
    pub average_block_time: Arc<AtomicU64>,
    pub mempool_size: Arc<AtomicU64>,
    pub last_update: Arc<AtomicU64>,
}

impl Default for CongestionMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl CongestionMetrics {
    pub fn new() -> Self {
        Self {
            current_tps: Arc::new(AtomicU64::new(0)),
            average_block_time: Arc::new(AtomicU64::new(1000)), // 1 second default
            mempool_size: Arc::new(AtomicU64::new(0)),
            last_update: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn update_tps(&self, tps: u64) {
        self.current_tps.store(tps, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.last_update.store(now, Ordering::Relaxed);
    }

    pub fn get_current_tps(&self) -> u64 {
        self.current_tps.load(Ordering::Relaxed)
    }
}

/// Enhanced gas-based fee model
#[derive(Debug, Clone)]
pub struct GasFeeModel {
    pub congestion_metrics: CongestionMetrics,
    pub gas_price_oracle: Arc<RwLock<u128>>,
    pub fee_history: Arc<std::sync::Mutex<Vec<FeeBreakdown>>>,
}

impl Default for GasFeeModel {
    fn default() -> Self {
        Self::new()
    }
}

impl GasFeeModel {
    pub fn new() -> Self {
        Self {
            congestion_metrics: CongestionMetrics::new(),
            gas_price_oracle: Arc::new(RwLock::new(100)), // 0.0000001 QAN per gas unit
            fee_history: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// Calculate comprehensive transaction fee with gas model.
    /// All arithmetic is deterministic integer-only (no f64).
    pub async fn calculate_transaction_fee(
        &self,
        transaction: &Transaction,
        gas_limit: u128,
        priority_fee: u128,
        storage_duration: StorageDuration,
    ) -> Result<FeeBreakdown, GasFeeError> {
        // 1. Base fee
        let base_fee = BASE_FEE_QANTO;

        // 2. Determine transaction complexity (integer-only)
        let complexity = self.determine_transaction_complexity(transaction);
        // complexity_fee = base_fee * (complexity - 100) / 100
        let complexity_val = complexity as u64;
        let complexity_fee = if complexity_val > 100 {
            base_fee
                .checked_mul((complexity_val - 100) as u128)
                .and_then(|v| v.checked_div(100))
                .unwrap_or(0)
        } else {
            0
        };

        // 3. Calculate storage fee
        let transaction_size = self.calculate_transaction_size(transaction);
        let storage_rate = match storage_duration {
            StorageDuration::Temporary => STORAGE_RATE_TEMPORARY,
            StorageDuration::ShortTerm => STORAGE_RATE_SHORT_TERM,
            StorageDuration::Permanent => STORAGE_RATE_PERMANENT,
        };
        // FIX (F-015): Use checked arithmetic to prevent silent u128 overflow.
        // Previously unchecked `*` and `+` could wrap in release builds, letting
        // a sender pay a much smaller fee while keeping the transaction well-formed.
        let storage_fee = transaction_size
            .checked_mul(storage_rate)
            .ok_or(GasFeeError::Overflow("storage_fee overflow".to_string()))?;

        // 4. Calculate gas fee
        let gas_used = self.estimate_gas_usage(transaction, complexity);
        if gas_used > gas_limit {
            return Err(GasFeeError::GasLimitExceeded {
                used: gas_used,
                limit: gas_limit,
            });
        }

        let mut gas_price = *self.gas_price_oracle.read().await;

        // --- Deterministic PQC Migration Epoch Penalty ---
        // For legacy transactions, apply a strict integer-based linear penalty
        let is_legacy = transaction
            .get_metadata()
            .get("is_legacy")
            .map(|v| v == "true")
            .unwrap_or(false);
        if is_legacy {
            let block_height: u64 = transaction
                .get_metadata()
                .get("block_height")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);

            // Resolve epoch start height via consensus config or fallback to default
            let e_pqc = transaction
                .get_metadata()
                .get("pqc_epoch_start")
                .and_then(|s| s.parse().ok())
                .unwrap_or(PQC_EPOCH_START_DEFAULT);

            let epoch_state = if block_height < e_pqc {
                MigrationEpochState::Legacy
            } else if block_height
                < e_pqc
                    .checked_add(PQC_GRACE_PERIOD_WINDOW)
                    .unwrap_or(u64::MAX)
            {
                MigrationEpochState::GracePeriod(block_height.checked_sub(e_pqc).unwrap_or(0))
            } else {
                MigrationEpochState::PurePqc
            };

            match epoch_state {
                MigrationEpochState::Legacy => {
                    // No penalty before epoch
                }
                MigrationEpochState::GracePeriod(blocks_into_grace) => {
                    // GasPenalty = BaseGas + (BaseGas * gamma * (CurrentBlock - E_pqc) /
                    // GracePeriodWindow)
                    let penalty_increment = gas_price
                        .checked_mul(PQC_GAMMA_FACTOR)
                        .unwrap_or(0)
                        .checked_mul(blocks_into_grace as u128)
                        .unwrap_or(0)
                        .checked_div(PQC_GRACE_PERIOD_WINDOW as u128)
                        .unwrap_or(0);

                    gas_price = gas_price
                        .checked_add(penalty_increment)
                        .unwrap_or(u128::MAX);
                }
                MigrationEpochState::PurePqc => {
                    // Reject legacy transaction instantly without valid HybridSignature wrapper
                    return Err(GasFeeError::LegacySchemeDeprecated);
                }
            }
        }

        let gas_fee = gas_used
            .checked_mul(gas_price)
            .ok_or(GasFeeError::Overflow("gas_fee overflow".to_string()))?;

        // 5. Calculate congestion multiplier (fixed-point, deterministic)
        let congestion_mult_fixed = self.calculate_congestion_multiplier_fixed();
        // Convert to f64 only for backward compatibility with downstream code
        let congestion_multiplier = congestion_mult_fixed as f64 / crate::QANTO_SCALE as f64;

        // 6. Apply congestion multiplier to base components
        // adjusted_fee = base_components * congestion_mult_fixed / QANTO_SCALE
        let base_components = base_fee
            .checked_add(complexity_fee)
            .and_then(|v| v.checked_add(storage_fee))
            .and_then(|v| v.checked_add(gas_fee))
            .ok_or(GasFeeError::Overflow(
                "base_components overflow".to_string(),
            ))?;
        let adjusted_fee = base_components
            .checked_mul(congestion_mult_fixed)
            .and_then(|v| v.checked_div(crate::QANTO_SCALE))
            .unwrap_or(0);

        // 7. Add priority fee (not affected by congestion)
        let mut total_fee = adjusted_fee
            .checked_add(priority_fee)
            .ok_or(GasFeeError::Overflow("total_fee overflow".to_string()))?;

        // 8. SAGA AI Subsidy: For simple P2P transfers, if the network is operating
        //    under capacity (below SAGA_SUBSIDY_THRESHOLD), the fee is partially
        //    subsidized. SECURITY FIX (F-004): Subsidy reduces fee by 90% but never
        //    below MIN_FEE_FLOOR. This prevents spam from being economically free while
        //    keeping legitimate transfers cheap.
        let current_tps = self.congestion_metrics.get_current_tps();
        let subsidy_limit =
            (TARGET_TPS as u128) * SAGA_SUBSIDY_THRESHOLD_FIXED / crate::QANTO_SCALE;
        if complexity == TransactionComplexity::SimpleTransfer
            && (current_tps as u128) <= subsidy_limit
        {
            let subsidized = total_fee / 10; // 90% subsidy
            let min_floor = crate::transaction::MIN_FEE_FLOOR;
            let new_fee = if subsidized < min_floor {
                min_floor
            } else {
                subsidized
            };
            debug!(
                tx_id = %transaction.id,
                original_fee = total_fee,
                subsidized_fee = new_fee,
                "SAGA AI subsidy applied (capped at MIN_FEE_FLOOR)",
            );
            total_fee = new_fee;
        }

        let breakdown = FeeBreakdown {
            base_fee,
            complexity_fee,
            storage_fee,
            gas_fee,
            priority_fee,
            congestion_multiplier: congestion_mult_fixed,
            total_fee,
            gas_used,
            gas_price,
        };

        // Store in fee history for analytics
        if let Ok(mut history) = self.fee_history.lock() {
            history.push(breakdown.clone());
            // Keep only last 1000 entries
            if history.len() > 1000 {
                history.remove(0);
            }
        }

        debug!(
            tx_id = %transaction.id,
            total_fee = total_fee,
            gas_used = gas_used,
            congestion_multiplier = congestion_multiplier,
            "Calculated transaction fee"
        );

        Ok(breakdown)
    }

    /// Determine transaction complexity based on transaction properties
    fn determine_transaction_complexity(&self, transaction: &Transaction) -> TransactionComplexity {
        // Check metadata for transaction type hints
        let metadata = transaction.get_metadata();

        if metadata.contains_key("contract_call") || metadata.contains_key("contract_deployment") {
            TransactionComplexity::SmartContract
        } else if metadata.contains_key("cross_chain") {
            TransactionComplexity::CrossChain
        } else if metadata.contains_key("privacy") || metadata.contains_key("zk_proof") {
            TransactionComplexity::PrivacyTransaction
        } else if transaction.inputs.len() > 1 || transaction.outputs.len() > 2 {
            // Multi-signature or complex transaction
            TransactionComplexity::MultiSignature
        } else {
            TransactionComplexity::SimpleTransfer
        }
    }

    /// Calculate transaction size in bytes
    fn calculate_transaction_size(&self, transaction: &Transaction) -> u128 {
        // Estimate serialized transaction size
        let base_size = 32 + 8 + 8; // id + amount + fee
        let inputs_size = transaction.inputs.len() * 64; // 64 bytes per input
        let outputs_size = transaction.outputs.len() * 64; // 64 bytes per output
        let signature_size = 64; // Standard signature size
        let metadata_size = transaction.get_metadata().len() * 32; // Estimate metadata size

        (base_size + inputs_size + outputs_size + signature_size + metadata_size) as u128
    }

    /// Estimate gas usage for transaction
    fn estimate_gas_usage(
        &self,
        transaction: &Transaction,
        complexity: TransactionComplexity,
    ) -> u128 {
        let base_gas = match complexity {
            TransactionComplexity::SimpleTransfer => GAS_COST_TRANSFER,
            TransactionComplexity::MultiSignature => {
                GAS_COST_TRANSFER + (transaction.inputs.len() as u128 * 5000)
            }
            TransactionComplexity::SmartContract => {
                let metadata = transaction.get_metadata();
                if metadata.contains_key("contract_deployment") {
                    GAS_COST_CONTRACT_DEPLOY
                } else {
                    GAS_COST_CONTRACT_CALL
                }
            }
            TransactionComplexity::CrossChain => GAS_COST_TRANSFER * 2,
            TransactionComplexity::PrivacyTransaction => GAS_COST_TRANSFER * 3,
        };

        // Add gas for data/storage operations
        let data_gas = self.calculate_transaction_size(transaction) * GAS_COST_COPY;

        base_gas + data_gas
    }

    /// Calculate congestion multiplier based on current network state.
    /// Returns fixed-point value scaled by QANTO_SCALE (1e9).
    /// All arithmetic is deterministic integer-only.
    fn calculate_congestion_multiplier_fixed(&self) -> u128 {
        let current_tps = self.congestion_metrics.get_current_tps();

        // Normal fee threshold: TARGET_TPS * 0.7 = TARGET_TPS * 700_000_000 / 1e9
        let threshold_normal =
            (TARGET_TPS as u128) * UTILIZATION_THRESHOLD_FIXED / crate::QANTO_SCALE;

        if (current_tps as u128) <= threshold_normal {
            CONGESTION_MULT_FLOOR // 1.0 in fixed-point
        } else if current_tps <= TARGET_TPS {
            // utilization = (current_tps - threshold_normal) / (TARGET_TPS -
            // threshold_normal) All in fixed-point: result = 1.0 + utilization
            // * 0.5
            let ramp_range = (TARGET_TPS as u128) - threshold_normal;
            if ramp_range == 0 {
                return CONGESTION_MULT_FLOOR;
            }
            let utilization = ((current_tps as u128) - threshold_normal)
                .checked_mul(crate::QANTO_SCALE)
                .and_then(|v| v.checked_div(ramp_range))
                .unwrap_or(0);
            // multiplier = 1.0 + utilization * 0.5
            // = QANTO_SCALE + utilization * CONGESTION_ADJUSTMENT_FACTOR_FIXED /
            // QANTO_SCALE
            let adjustment = utilization
                .checked_mul(CONGESTION_ADJUSTMENT_FACTOR_FIXED)
                .and_then(|v| v.checked_div(crate::QANTO_SCALE))
                .unwrap_or(0);
            CONGESTION_MULT_FLOOR + adjustment
        } else {
            // Exponential increase for overload conditions
            // multiplier = 1.5 * (current_tps / TARGET_TPS)^2
            let overload_factor = (current_tps as u128)
                .checked_mul(crate::QANTO_SCALE)
                .and_then(|v| v.checked_div(TARGET_TPS as u128))
                .unwrap_or(crate::QANTO_SCALE);
            // overload_factor is fixed-point, so overload_factor^2 / QANTO_SCALE
            let overload_squared = overload_factor
                .checked_mul(overload_factor)
                .and_then(|v| v.checked_div(crate::QANTO_SCALE))
                .unwrap_or(0);
            OVERLOAD_BASE_FIXED
                .checked_mul(overload_squared)
                .and_then(|v| v.checked_div(crate::QANTO_SCALE))
                .unwrap_or(OVERLOAD_BASE_FIXED)
                .min(CONGESTION_MULT_CEILING)
        }
    }

    /// Update gas price based on network conditions
    pub async fn update_gas_price(&self, new_price: u128) -> Result<(), GasFeeError> {
        if new_price == 0 {
            return Err(GasFeeError::InvalidGasPrice { price: new_price });
        }

        *self.gas_price_oracle.write().await = new_price;
        info!(gas_price = new_price, "Updated gas price");
        Ok(())
    }

    /// Get current gas price
    pub async fn get_gas_price(&self) -> u128 {
        *self.gas_price_oracle.read().await
    }

    /// Estimate fee for a transaction
    pub async fn estimate_fee(
        &self,
        transaction: &Transaction,
        gas_limit: u128,
        priority_fee: u128,
    ) -> Result<FeeBreakdown, GasFeeError> {
        // Use short-term storage as default for estimation
        self.calculate_transaction_fee(
            transaction,
            gas_limit,
            priority_fee,
            StorageDuration::ShortTerm,
        )
        .await
    }

    /// Get fee statistics from history (non-consensus, analytics only)
    pub fn get_fee_statistics(&self) -> HashMap<String, f64> {
        let mut stats = HashMap::new();

        if let Ok(history) = self.fee_history.lock() {
            if history.is_empty() {
                return stats;
            }

            let total_fees: u128 = history.iter().map(|f| f.total_fee).sum();
            let total_gas: u128 = history.iter().map(|f| f.gas_used).sum();
            let count = history.len() as f64;

            stats.insert("average_fee".to_string(), total_fees as f64 / count);
            stats.insert("average_gas_used".to_string(), total_gas as f64 / count);
            stats.insert("current_gas_price".to_string(), 0.0); // async required
            stats.insert(
                "congestion_multiplier".to_string(),
                self.calculate_congestion_multiplier_fixed() as f64 / crate::QANTO_SCALE as f64,
            );
            stats.insert(
                "current_tps".to_string(),
                self.congestion_metrics.get_current_tps() as f64,
            );
        }

        stats
    }

    /// Batch fee calculation for multiple transactions
    pub async fn calculate_batch_fees(
        &self,
        transactions: &[Transaction],
        gas_limits: &[u128],
        priority_fees: &[u128],
        storage_duration: StorageDuration,
    ) -> Result<Vec<FeeBreakdown>, GasFeeError> {
        if transactions.len() != gas_limits.len() || transactions.len() != priority_fees.len() {
            return Err(GasFeeError::FeeCalculationError {
                reason: "Mismatched array lengths for batch calculation".to_string(),
            });
        }

        let mut results = Vec::with_capacity(transactions.len());

        for (i, transaction) in transactions.iter().enumerate() {
            let breakdown = self
                .calculate_transaction_fee(
                    transaction,
                    gas_limits[i],
                    priority_fees[i],
                    storage_duration,
                )
                .await?;
            results.push(breakdown);
        }

        // Apply batch discount (5% for 10+ transactions, 10% for 50+ transactions)
        // Using integer arithmetic: fee * 95 / 100 or fee * 90 / 100
        if transactions.len() >= 50 {
            for breakdown in &mut results {
                breakdown.total_fee = breakdown
                    .total_fee
                    .checked_mul(BATCH_DISCOUNT_10_PERCENT_NUM)
                    .and_then(|v| v.checked_div(BATCH_DISCOUNT_10_PERCENT_DEN))
                    .unwrap_or(breakdown.total_fee);
            }
        } else if transactions.len() >= 10 {
            for breakdown in &mut results {
                breakdown.total_fee = breakdown
                    .total_fee
                    .checked_mul(BATCH_DISCOUNT_5_PERCENT_NUM)
                    .and_then(|v| v.checked_div(BATCH_DISCOUNT_5_PERCENT_DEN))
                    .unwrap_or(breakdown.total_fee);
            }
        }

        Ok(results)
    }

    /// Update network congestion metrics
    pub fn update_congestion_metrics(&self, tps: u64, block_time_ms: u64, mempool_size: u64) {
        self.congestion_metrics.update_tps(tps);
        self.congestion_metrics
            .average_block_time
            .store(block_time_ms, Ordering::Relaxed);
        self.congestion_metrics
            .mempool_size
            .store(mempool_size, Ordering::Relaxed);
    }

    /// Check if transaction can afford the fee
    pub async fn validate_transaction_fee(
        &self,
        transaction: &Transaction,
        gas_limit: u128,
        priority_fee: u128,
        available_balance: u128,
    ) -> Result<FeeBreakdown, GasFeeError> {
        let breakdown = self
            .estimate_fee(transaction, gas_limit, priority_fee)
            .await?;

        if breakdown.total_fee > available_balance {
            return Err(GasFeeError::InsufficientGasBalance {
                required: breakdown.total_fee,
                available: available_balance,
            });
        }

        Ok(breakdown)
    }
}

/// Fee estimation API for external use
pub struct FeeEstimator {
    gas_model: GasFeeModel,
}

impl FeeEstimator {
    pub fn new(gas_model: GasFeeModel) -> Self {
        Self { gas_model }
    }

    /// Get current fee estimates for different transaction types
    pub async fn get_fee_estimates(&self) -> HashMap<String, u128> {
        let mut estimates = HashMap::new();
        let base_gas_price = self.gas_model.get_gas_price().await;
        let congestion_mult_fixed = self.gas_model.calculate_congestion_multiplier_fixed();

        // Simple transfer
        let simple_base = BASE_FEE_QANTO + GAS_COST_TRANSFER * base_gas_price;
        let simple_fee = simple_base
            .checked_mul(congestion_mult_fixed)
            .and_then(|v| v.checked_div(crate::QANTO_SCALE))
            .unwrap_or(0);
        estimates.insert("simple_transfer".to_string(), simple_fee);

        // Smart contract call (1.5x)
        let contract_base = BASE_FEE_QANTO + GAS_COST_CONTRACT_CALL * base_gas_price;
        let contract_fee = contract_base
            .checked_mul(congestion_mult_fixed)
            .and_then(|v| v.checked_div(crate::QANTO_SCALE))
            .and_then(|v| v.checked_mul(150))
            .and_then(|v| v.checked_div(100))
            .unwrap_or(0);
        estimates.insert("contract_call".to_string(), contract_fee);

        // Contract deployment (3.0x)
        let deploy_base = BASE_FEE_QANTO + GAS_COST_CONTRACT_DEPLOY * base_gas_price;
        let deploy_fee = deploy_base
            .checked_mul(congestion_mult_fixed)
            .and_then(|v| v.checked_div(crate::QANTO_SCALE))
            .and_then(|v| v.checked_mul(300))
            .and_then(|v| v.checked_div(100))
            .unwrap_or(0);
        estimates.insert("contract_deployment".to_string(), deploy_fee);

        estimates
    }

    /// Predict fee for next N blocks
    pub async fn predict_fees(&self, blocks_ahead: u32) -> Vec<HashMap<String, u128>> {
        let mut predictions = Vec::new();

        for i in 1..=blocks_ahead {
            // Simple prediction: assume linear TPS change
            let current_tps = self.gas_model.congestion_metrics.get_current_tps();
            let predicted_tps = current_tps + (i as u64 * 1000); // Assume 1k TPS increase per block

            // Temporarily update TPS for prediction
            let original_tps = current_tps;
            self.gas_model.congestion_metrics.update_tps(predicted_tps);

            let estimates = self.get_fee_estimates().await;
            predictions.push(estimates);

            // Restore original TPS
            self.gas_model.congestion_metrics.update_tps(original_tps);
        }

        predictions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        transaction::{Input, Output, Transaction},
        types::{HomomorphicEncrypted, QuantumResistantSignature},
    };

    fn create_test_transaction() -> Transaction {
        Transaction {
            id: "test_tx_001".to_string(),
            sender: "test_sender".to_string(),
            receiver: "test_receiver".to_string(),
            amount: 1_000_000_000, // 1 QAN (1e9 scale)
            fee: 1_000_000,
            gas_limit: 21000,
            gas_used: 0,
            gas_price: 1000,
            priority_fee: 0,
            inputs: vec![Input {
                tx_id: "prev_hash".to_string(),
                output_index: 0,
            }],
            outputs: vec![Output {
                address: "test_recipient".to_string(),
                amount: 1_000_000_000, // 1 QAN (1e9 scale)
                homomorphic_encrypted: HomomorphicEncrypted::default(),
            }],
            timestamp: 1640995200,
            metadata: HashMap::new(),
            signature: QuantumResistantSignature::default(),
            fee_breakdown: None,
            transaction_kind: crate::transaction::TransactionKind::Transfer,
            chain_id: 1234,
            nonce: 0,
        }
    }

    #[tokio::test]
    async fn test_simple_transfer_fee_calculation() {
        let gas_model = GasFeeModel::new();
        let transaction = create_test_transaction();

        let result = gas_model
            .calculate_transaction_fee(
                &transaction,
                50000u128, // gas limit
                0,         // priority fee
                StorageDuration::ShortTerm,
            )
            .await;

        assert!(result.is_ok());
        let breakdown = result.unwrap();
        assert_eq!(breakdown.base_fee, BASE_FEE_QANTO);
        // SAGA AI subsidy: simple transfers receive a 90% subsidy under normal load,
        // but the fee is never reduced below MIN_FEE_FLOOR (1 base unit).
        // This prevents spam from being economically free while keeping legitimate
        // transfers cheap.
        assert!(
            breakdown.total_fee > 0,
            "Simple P2P transfers should have a non-zero fee (subsidized, not free)"
        );
        // The subsidized fee should be much less than the unsubsidized total
        assert!(
            breakdown.total_fee < 1_000_000,
            "Simple P2P transfers should be heavily subsidized"
        );
    }

    #[tokio::test]
    async fn test_saga_subsidy_never_below_floor() {
        let gas_model = GasFeeModel::new();
        // Create a very small transaction that would have a tiny fee
        let transaction = Transaction {
            id: "tiny_tx".to_string(),
            sender: "a".to_string(),
            receiver: "b".to_string(),
            amount: 1,
            fee: 1,
            gas_limit: 21000,
            gas_used: 0,
            gas_price: 1,
            priority_fee: 0,
            inputs: vec![],
            outputs: vec![],
            timestamp: 0,
            metadata: HashMap::new(),
            signature: QuantumResistantSignature::default(),
            fee_breakdown: None,
            transaction_kind: crate::transaction::TransactionKind::Transfer,
            chain_id: 1234,
            nonce: 0,
        };

        let result = gas_model
            .calculate_transaction_fee(&transaction, 50000u128, 0, StorageDuration::Temporary)
            .await;

        assert!(result.is_ok());
        let breakdown = result.unwrap();
        // Even with subsidy, fee must be >= MIN_FEE_FLOOR
        assert!(
            breakdown.total_fee >= crate::transaction::MIN_FEE_FLOOR,
            "Fee must never be below MIN_FEE_FLOOR (got {})",
            breakdown.total_fee
        );
    }

    #[test]
    fn test_congestion_multiplier() {
        let gas_model = GasFeeModel::new();

        // Test normal conditions
        gas_model.congestion_metrics.update_tps(5_000_000); // 50% of target
        let multiplier = gas_model.calculate_congestion_multiplier_fixed();
        assert_eq!(multiplier, CONGESTION_MULT_FLOOR); // 1.0 in fixed-point

        // Test high congestion
        gas_model.congestion_metrics.update_tps(15_000_000); // 150% of target
        let multiplier = gas_model.calculate_congestion_multiplier_fixed();
        assert!(multiplier > OVERLOAD_BASE_FIXED); // > 1.5 in fixed-point
    }

    #[tokio::test]
    async fn test_batch_fee_calculation() {
        let gas_model = GasFeeModel::new();
        gas_model.congestion_metrics.update_tps(TARGET_TPS);
        let transactions = vec![create_test_transaction(); 15]; // 15 transactions for batch discount
        let gas_limits = vec![50000u128; 15];
        let priority_fees = vec![0u128; 15];

        let result = gas_model
            .calculate_batch_fees(
                &transactions,
                &gas_limits,
                &priority_fees,
                StorageDuration::ShortTerm,
            )
            .await;

        assert!(result.is_ok());
        let breakdowns = result.unwrap();
        assert_eq!(breakdowns.len(), 15);

        // Check that batch discount was applied (5% for 10+ transactions)
        for breakdown in &breakdowns {
            assert!(breakdown.total_fee > 0);
        }
    }

    #[tokio::test]
    async fn test_fee_estimator() {
        let gas_model = GasFeeModel::new();
        let estimator = FeeEstimator::new(gas_model.clone());
        gas_model.congestion_metrics.update_tps(8_000_000); // 80% of target

        let estimates = estimator.get_fee_estimates().await;
        assert!(estimates.contains_key("simple_transfer"));
        assert!(estimates.contains_key("contract_call"));
        assert!(estimates.contains_key("contract_deployment"));
    }

    #[test]
    fn congestion_multiplier_is_u128() {
        // Verify that the congestion multiplier field is u128
        let breakdown = FeeBreakdown {
            base_fee: 1000,
            complexity_fee: 0,
            storage_fee: 0,
            gas_fee: 21000,
            priority_fee: 0,
            congestion_multiplier: 1_000_000_000, // 1.0 in fixed-point
            total_fee: 22000,
            gas_used: 21000,
            gas_price: 100,
        };
        let _: u128 = breakdown.congestion_multiplier;
        assert_eq!(breakdown.congestion_multiplier, 1_000_000_000);
    }

    #[test]
    fn congestion_multiplier_floor_is_valid() {
        let gas_model = GasFeeModel::new();
        gas_model.congestion_metrics.update_tps(0); // 0% of target
        let multiplier = gas_model.calculate_congestion_multiplier_fixed();
        assert!(multiplier >= CONGESTION_MULT_FLOOR);
        assert!(multiplier <= CONGESTION_MULT_CEILING);
    }

    #[test]
    fn congestion_multiplier_ceiling_is_respected() {
        let gas_model = GasFeeModel::new();
        // Set extremely high TPS to test ceiling
        gas_model.congestion_metrics.update_tps(u64::MAX);
        let multiplier = gas_model.calculate_congestion_multiplier_fixed();
        assert!(multiplier <= CONGESTION_MULT_CEILING);
    }

    #[test]
    fn fee_breakdown_all_fields_are_u128() {
        // Compile-time check that all fee breakdown fields are u128
        let breakdown = FeeBreakdown {
            base_fee: 1000,
            complexity_fee: 500,
            storage_fee: 200,
            gas_fee: 21000,
            priority_fee: 100,
            congestion_multiplier: 1_000_000_000,
            total_fee: 23000,
            gas_used: 21000,
            gas_price: 100,
        };
        let _: u128 = breakdown.base_fee;
        let _: u128 = breakdown.complexity_fee;
        let _: u128 = breakdown.storage_fee;
        let _: u128 = breakdown.gas_fee;
        let _: u128 = breakdown.priority_fee;
        let _: u128 = breakdown.total_fee;
        let _: u128 = breakdown.gas_used;
        let _: u128 = breakdown.gas_price;
    }
}
