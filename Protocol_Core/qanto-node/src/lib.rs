#![recursion_limit = "512"]
// The primary modules that define the Qanto node and its behavior.
#![allow(clippy::incompatible_msrv)]

pub mod adaptive_mining;
pub mod analytics_dashboard;
pub mod block_producer;
pub mod bridge_verifier;
pub mod config;
pub mod consensus;
pub mod decentralization;
pub mod decoupled_producer;
pub mod deterministic_mining;
pub mod diagnostics;
pub mod elite_mempool;
pub mod emission;
pub mod finality_gadget;
pub mod gas_fee_model;
pub mod governance_tx;
pub mod graphql_api;
pub mod graphql_server;
pub mod interoperability;
pub mod interplanetary;
pub mod mempool;
pub mod metrics;
pub mod miner;
pub mod mining_celebration;
pub mod mining_metrics;
pub mod node;
pub mod omega;
pub mod optimized_qdag;
pub mod otel;
pub mod p2p;
pub mod p2p_mesh;
pub mod password_utils;
pub mod performance_monitoring;
pub mod performance_optimizations;
pub mod performance_validation;
pub mod persistence;
pub mod pipeline;
pub mod post_quantum_crypto;
pub mod pq_agility;
pub mod privacy;
pub mod protocol;
pub mod resource_cleanup;
pub mod saga_ai;
pub mod shutdown;
pub mod telemetry;
pub mod timing;

// --- Added unreferenced modules ---
pub mod absolute_genesis;
pub mod config_validation;

pub mod derive_genesis_key;
pub mod difficulty_retarget;
pub mod finality;
pub mod generate_wallet;
pub mod get_address;
pub mod import_wallet;
pub mod metrics_server;
pub mod qanto;
pub mod qanto_ai_metrics;
// Re-export core modules from the `qanto-core` crate instead of duplicating
// them.
pub use qanto_core::{
    qanto_compat, qanto_native_crypto, qanto_net, qanto_p2p, qanto_serde, qanto_storage,
    storage_adapter, storage_traits,
};
pub mod qantodag;
pub mod rpc_backend;
pub mod saga;
pub mod transaction;
pub mod types;
pub mod wallet;
pub mod websocket_server;

// Conditionally compiled modules for extended features.
#[cfg(feature = "infinite-strata")]
pub mod infinite_strata_node;

// Use the full zkp module when the `zk` feature is enabled
#[cfg(feature = "zk")]
pub mod zkp;

// Provide a lightweight stub for the `zkp` module when the `zk` feature is
// disabled, so dependent modules can compile without pulling in heavy Arkworks
// dependencies.
#[cfg(not(feature = "zk"))]
#[path = "zkp_stub.rs"]
pub mod zkp;

pub mod memory_optimization;
pub use my_blockchain::qanhash;

pub mod delegation;
pub mod qantowallet;
pub mod qds;
pub mod reorg;
pub mod signature_verification;
pub mod state_rent;
pub mod temporal_consensus;
pub mod treasury;

#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
pub mod distributed_consensus_tests;
#[cfg(test)]
#[cfg(test)]
pub mod reorg_property_tests;
#[cfg(test)]
pub mod security_tests;
pub mod start_node;
pub mod state_sync;

// Test-safe tracing initialization to avoid double-init panics in tests
use std::sync::Once;
static INIT_TRACING: Once = Once::new();

/// Initialize tracing subscriber once for tests.
/// Uses `RUST_LOG` via `EnvFilter` when set; otherwise defaults to `info`.
pub fn init_test_tracing() {
    use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

    INIT_TRACING.call_once(|| {
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
        // Try init; ignore error if already initialized by other harness
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(fmt::layer())
            .try_init();
    });
}
pub mod ipc_server;

pub const Q_SCALE: u128 = 1_000_000_000;
pub const QANTO_SCALE: u128 = Q_SCALE;
pub const SCORE_SCALE: i128 = 1_000_000_000;

// ═══════════════════════════════════════════════════════════════════════════════
// CANONICAL TOKENOMICS — MATHEMATICALLY SEALED AT THE KERNEL LEVEL
// These constants are the single source of truth for QNTO supply distribution.
// Any module that needs supply constants MUST reference these or
// emission::TOTAL_SUPPLY.
// ═══════════════════════════════════════════════════════════════════════════════
/// 21 Billion QNTO total supply (9-decimal fixed-point)
pub const MAX_TOTAL_SUPPLY: u128 = 21_000_000_000 * Q_SCALE;
/// 80% → Community (mining, public rewards, fair launch distribution)
pub const COMMUNITY_ALLOC: u128 = 16_800_000_000 * Q_SCALE;
/// 15% → Ecosystem & Development Fund (2-year vest, 1-year cliff)
pub const ECO_DEV_ALLOC: u128 = 3_150_000_000 * Q_SCALE;
/// 5% → Public Liquidity (DEX bootstrapping)
pub const LIQUIDITY_ALLOC: u128 = 1_050_000_000 * Q_SCALE;

// Compile-time proof: allocations MUST sum exactly to MAX_TOTAL_SUPPLY.
// If this assertion fails, the crate will not compile.
const _: () = assert!(
    COMMUNITY_ALLOC + ECO_DEV_ALLOC + LIQUIDITY_ALLOC == MAX_TOTAL_SUPPLY,
    "FATAL: Tokenomics allocations do not sum to MAX_TOTAL_SUPPLY (21B QNTO)"
);

/// The DECLARED genesis prefund: `ECO_DEV_ALLOC` (15%) + `LIQUIDITY_ALLOC`
/// (5%) = 20% of `MAX_TOTAL_SUPPLY`.
///
/// The remaining 80% (`COMMUNITY_ALLOC`) is emitted over time, so a genesis
/// document MUST NOT allocate it. A genesis that prefunds the entire supply
/// leaves nothing to emit, and block rewards then mint on top of an
/// already-full supply.
pub const GENESIS_PREFUND: u128 = ECO_DEV_ALLOC + LIQUIDITY_ALLOC;

// Compile-time proof: the prefund is exactly the 20% the V2 tokenomics declare,
// and it strictly under-fills the supply so the community budget remains.
const _: () = assert!(
    GENESIS_PREFUND == MAX_TOTAL_SUPPLY / 5,
    "FATAL: the genesis prefund must be exactly 20% of MAX_TOTAL_SUPPLY"
);
const _: () = assert!(
    GENESIS_PREFUND < MAX_TOTAL_SUPPLY,
    "FATAL: a genesis prefund of 100% leaves nothing to emit"
);

/// The genesis `tokenomics` object, derived from the canonical constants.
pub fn genesis_tokenomics_json() -> serde_json::Value {
    serde_json::json!({
        "symbol": "QNTO",
        "maxSupply": (MAX_TOTAL_SUPPLY / Q_SCALE).to_string(),
        "tokenDecimals": 9u32,
        "smallestUnitsPerQanto": Q_SCALE.to_string(),
        "maxSupplyBaseUnits": MAX_TOTAL_SUPPLY.to_string()
    })
}

/// Build the genesis `allocations` array for a newly created chain.
///
/// `create_genesis` and the node's first-run bootstrap BOTH call this, so the
/// two paths cannot diverge again. They previously each emitted a SINGLE
/// allocation of the ENTIRE 21B supply with `role = "testnet-prefund"`, which
/// contradicts the declared tokenomics and is the shape that the total-supply
/// disjunction in `absolute_genesis` accepts.
pub fn genesis_prefund_allocations_json(
    address: &str,
    public_key_hex: &str,
) -> serde_json::Value {
    serde_json::json!([
        {
            "address": address,
            "accountPublicKey": public_key_hex,
            "amountQanto": (ECO_DEV_ALLOC / Q_SCALE).to_string(),
            "amountBaseUnits": ECO_DEV_ALLOC.to_string(),
            "role": "ecosystem-development"
        },
        {
            "address": address,
            "accountPublicKey": public_key_hex,
            "amountQanto": (LIQUIDITY_ALLOC / Q_SCALE).to_string(),
            "amountBaseUnits": LIQUIDITY_ALLOC.to_string(),
            "role": "liquidity"
        }
    ])
}

/// QAmount: Fixed-point u128 representing a decimal quantity (scale 1e9).
/// Used for balances, rewards, fees, and stakes.
pub type QAmount = u128;

/// QScore: Fixed-point i128 representing a signed score (scale 1e9).
/// Used for Saga scoring and reputation.
pub type QScore = i128;

/// QDifficulty: Mining difficulty ONLY.
pub type QDifficulty = u64;

pub mod math;


#[cfg(test)]
mod genesis_prefund_tests {
    use super::*;

    /// Regression: both genesis emitters used to produce a SINGLE allocation of
    /// the ENTIRE supply with `role = "testnet-prefund"`. That shape contradicts
    /// the declared tokenomics (nothing left to emit) and is what the
    /// total-supply disjunction in `absolute_genesis` accepts.
    #[test]
    fn the_genesis_prefund_is_the_declared_twenty_percent() {
        let allocs = genesis_prefund_allocations_json("addr", "pk");
        let allocs = allocs.as_array().expect("allocations must be an array");
        assert_eq!(allocs.len(), 2, "the prefund is two declared allocations");

        let total: u128 = allocs
            .iter()
            .map(|a| {
                a["amountBaseUnits"]
                    .as_str()
                    .unwrap()
                    .parse::<u128>()
                    .unwrap()
            })
            .sum();
        assert_eq!(total, GENESIS_PREFUND);
        assert!(total < MAX_TOTAL_SUPPLY, "a 100% prefund leaves nothing to emit");

        let roles: Vec<&str> = allocs.iter().map(|a| a["role"].as_str().unwrap()).collect();
        assert_eq!(roles, vec!["ecosystem-development", "liquidity"]);

        for a in allocs {
            let amount: u128 = a["amountBaseUnits"].as_str().unwrap().parse().unwrap();
            assert_ne!(amount, MAX_TOTAL_SUPPLY, "no allocation may be the whole supply");
            // QAN and base-unit amounts must agree at 9 decimals.
            let qan: u128 = a["amountQanto"].as_str().unwrap().parse().unwrap();
            assert_eq!(qan * Q_SCALE, amount, "QAN and base units disagree");
        }
    }

    #[test]
    fn tokenomics_matches_the_canonical_constants() {
        let tok = genesis_tokenomics_json();
        assert_eq!(
            tok["maxSupplyBaseUnits"].as_str().unwrap(),
            MAX_TOTAL_SUPPLY.to_string()
        );
        assert_eq!(
            tok["maxSupply"].as_str().unwrap(),
            (MAX_TOTAL_SUPPLY / Q_SCALE).to_string()
        );
        assert_eq!(tok["tokenDecimals"].as_u64(), Some(9));
        assert_eq!(
            tok["smallestUnitsPerQanto"].as_str().unwrap(),
            Q_SCALE.to_string()
        );
    }
}
