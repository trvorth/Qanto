//! --- Consensus Safety Attack Tests ---
//!
//! This module demonstrates CRITICAL vulnerabilities in the Qanto consensus layer
//! as identified during the ANALYZE phase of the A-Z engineering audit.
//!
//! Each test demonstrates a concrete attack vector that violates safety or liveness.
//! These tests MUST FAIL (demonstrating the vulnerability exists) before fixes are applied,
//! and MUST PASS (vulnerability fixed) after remediation.
//!
//! Vulnerabilities demonstrated:
//! 1. Single-parent DAG safety violation under partial synchrony (CRITICAL)
//! 2. Liveness failure with fixed difficulty under hashrate drop (CRITICAL)
//! 3. Finality absence - reorg any depth, no checkpointing (CRITICAL)
//! 4. EVM raw tx path bypassing PQ verification (HIGH)
//! 5. BridgeClaim with forged SignatureProof using user-provided validators (HIGH)
//! 6. RPC/WS unauthenticated attacks: faucet drain, GraphQL DoS, gRPC submit_tx (HIGH)
//! 7. P2P eclipse attack on fixed gossipsub topics (MEDIUM)
//! 8. Miner reservation griefing - reserve all mempool capacity (MEDIUM)
//! 9. Consensus lock serialization bottleneck under load (MEDIUM)
//! 10. O(n) blocks map clone performance at 10k+ blocks (MEDIUM)
//! 11. SAGA f64 non-determinism in reward calculation (LOW)
//! 12. ΩMEGA threat level manipulation via global atomic (LOW)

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
// The attack modules are declared as `pub mod` in lib.rs (under #[cfg(test)]),
// so no explicit `use` is needed here.

// Re-export the attack test modules
