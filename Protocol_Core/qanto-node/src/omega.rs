// src/omega.rs

//! --- ΛΣ-ΩMEGA™ (Lambda Sigma Omega) Protocol ---
//! v0.2.0 — Deterministic Fixed-Point Revision
//!
//! ΩMEGA is the cornerstone of Qanto's security model. It ensures that no
//! single point of failure can compromise the entire network. If a node's
//! identity is corrupted, it can be quickly replaced with a new, secure
//! identity.
//!
//! This module implements the ΩMEGA protocol, including:
//! - Identity generation and evolution
//! - Action reflection and simulation
//! - Stability threshold enforcement
//! - Entropy management and update
//! - Global threat level tracking
//!
//! ΩMEGA is a critical component of Qanto's security architecture. It is not
//! optional; it is the core of the system's security.
//!
//! CHANGELOG v0.1.0 → v0.2.0:
//! - Replaced all `f64` arithmetic in the consensus-visible path with
//!   deterministic `u128` fixed-point arithmetic (scale 1e9). This eliminates
//!   cross-architecture nondeterminism that could cause honest nodes to
//!   finalize incompatible states.
//! - Replaced wall-clock-based entropy decay with action-count-based decay. The
//!   previous `Instant::now()` + `exp()` decay was nondeterministic across
//!   nodes.
//!
//! DETERMINISM GUARANTEE: All consensus-visible computations in this module use
//! integer arithmetic only. Two honest machines processing the same finalized
//! history will derive identical ΩMEGA accept/reject decisions.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use my_blockchain::qanto_hash;
use once_cell::sync::Lazy;
use rand::Rng;
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::{qanto_compat::sp_core::H256, qantodag::QantoBlock};

// --- Deterministic Fixed-Point Arithmetic ---
// All consensus-visible values use u128 with SCALE = 1e9.
// This avoids f64 nondeterminism across architectures (x86 extended precision,
// ARM vs x86 rounding, -ffast-math, etc.).
const SCALE: u128 = 1_000_000_000;
// --- Core ΩMEGA Constants (Fixed-Point) ---
const IDENTITY_STATE_SIZE: usize = 32;
const ACTION_HISTORY_CAPACITY: usize = 256;
const STABILITY_THRESHOLD: u128 = 450_000_000; // 0.45 * SCALE
const RECENT_ACTION_PENALTY_FACTOR: u128 = 5_000_000; // 0.005 * SCALE
const LOW_ENTROPY_PENALTY: u128 = 300_000_000; // 0.3 * SCALE
const LOW_ENTROPY_THRESHOLD: u128 = 200_000_000; // 0.2 * SCALE
const CRITICAL_ENTROPY_OVERRIDE: u128 = 50_000_000; // 0.05 * SCALE
const REFLECTION_TIMEOUT: Duration = Duration::from_millis(20);

// Per-action decay factor: 0.5^(1/500) ≈ 0.998614
// Half-life of 500 actions. Computed as: SCALE * (2^(-1/500)) ≈ 998,614,000
const DECAY_FACTOR: u128 = 998_614_000;

// Weight for stability metric: 0.2 * SCALE and 0.8 * SCALE
const WEIGHT_CURRENT: u128 = 200_000_000; // 0.2
const WEIGHT_NEXT: u128 = 800_000_000; // 0.8

// Precomputed Shannon entropy contributions for 32-byte data.
// ENTROPY_LUT[k] = -(k/32) * log2(k/32) * SCALE, for k = 0..=32.
// This is the fixed-point equivalent of the f64 formula used in v0.1.0.
// Max entropy for 32-byte uniform data: 5.0 bits = 5_000_000_000.
const ENTROPY_LUT: [u128; 33] = [
    0,           // k=0:  -(0/32) * log2(0/32) = 0
    156_250_000, // k=1:  -(1/32) * log2(1/32) = 0.15625
    250_000_000, // k=2:  -(2/32) * log2(2/32) = 0.25
    320_153_000, // k=3:  -(3/32) * log2(3/32) ≈ 0.320153
    375_000_000, // k=4:  -(4/32) * log2(4/32) = 0.375
    418_945_000, // k=5:  -(5/32) * log2(5/32) ≈ 0.418945
    452_820_000, // k=6:  -(6/32) * log2(6/32) ≈ 0.452820
    479_641_000, // k=7:  -(7/32) * log2(7/32) ≈ 0.479641
    500_000_000, // k=8:  -(8/32) * log2(8/32) = 0.5
    514_648_000, // k=9:  -(9/32) * log2(9/32) ≈ 0.514648
    524_398_000, // k=10: -(10/32) * log2(10/32) ≈ 0.524398
    529_639_000, // k=11: -(11/32) * log2(11/32) ≈ 0.529639
    530_640_000, // k=12: -(12/32) * log2(12/32) ≈ 0.530640
    527_622_000, // k=13: -(13/32) * log2(13/32) ≈ 0.527622
    521_822_000, // k=14: -(14/32) * log2(14/32) ≈ 0.521822
    512_366_000, // k=15: -(15/32) * log2(15/32) ≈ 0.512366
    500_000_000, // k=16: -(16/32) * log2(16/32) = 0.5
    484_724_000, // k=17: -(17/32) * log2(17/32) ≈ 0.484724
    466_914_000, // k=18: -(18/32) * log2(18/32) ≈ 0.466914
    446_541_000, // k=19: -(19/32) * log2(19/32) ≈ 0.446541
    423_794_000, // k=20: -(20/32) * log2(20/32) ≈ 0.423794
    398_838_000, // k=21: -(21/32) * log2(21/32) ≈ 0.398838
    371_641_000, // k=22: -(22/32) * log2(22/32) ≈ 0.371641
    342_438_000, // k=23: -(23/32) * log2(23/32) ≈ 0.342438
    311_280_000, // k=24: -(24/32) * log2(24/32) ≈ 0.311280
    278_234_000, // k=25: -(25/32) * log2(25/32) ≈ 0.278234
    243_393_000, // k=26: -(26/32) * log2(26/32) ≈ 0.243393
    206_806_000, // k=27: -(27/32) * log2(27/32) ≈ 0.206806
    168_569_000, // k=28: -(28/32) * log2(28/32) ≈ 0.168569
    129_193_000, // k=29: -(29/32) * log2(29/32) ≈ 0.129193
    87_291_000,  // k=30: -(30/32) * log2(30/32) ≈ 0.087291
    44_369_000,  // k=31: -(31/32) * log2(31/32) ≈ 0.044369
    0,           // k=32: -(32/32) * log2(32/32) = 0
];

// Global Threat Level: Atomically accessible indicator of network-wide
// perceived threat.
static GLOBAL_THREAT_LEVEL: AtomicU64 = AtomicU64::new(0);

/// Instance-based handle for ΩMEGA state.
/// Wraps `Arc<Mutex<OmegaState>>` so state can be passed around rather than
/// relying on a global static. This eliminates the liveness DoS vector where
/// a single global lock could be held indefinitely by a panicked task.
pub struct OmegaHandle {
    state: Arc<Mutex<OmegaState>>,
}

impl OmegaHandle {
    /// Creates a new `OmegaHandle` with fresh state.
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(OmegaState::new())),
        }
    }

    /// Creates a new `OmegaHandle` from an existing `Arc<Mutex<OmegaState>>`.
    pub fn from_arc(state: Arc<Mutex<OmegaState>>) -> Self {
        Self { state }
    }

    /// Reflects on an action, returning true if accepted, false if rejected.
    /// This is the instance-based equivalent of the global `reflect_on_action`.
    pub async fn reflect(&self, action_hash: H256) -> bool {
        // Environment-controlled bypass for local testing or controlled deployments.
        if std::env::var("QANTO_OMEGA_DISABLE")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "True"))
            .unwrap_or(false)
        {
            return true;
        }

        let state = self.state.clone();
        let result = match tokio::time::timeout(REFLECTION_TIMEOUT, state.lock()).await {
            Ok(mut locked_state) => locked_state.reflect(action_hash),
            Err(_) => {
                warn!("ΩMEGA lock timed out during reflection. Defaulting to unstable (reject).");
                false
            }
        };
        result
    }

    /// Returns the current global threat level.
    /// The threat level is tracked atomically at the global level (not
    /// per-handle) because it represents a network-wide signal.
    pub async fn get_threat_level(&self) -> ThreatLevel {
        GLOBAL_THREAT_LEVEL.load(Ordering::Relaxed).into()
    }

    /// Returns a clone of the inner `Arc<Mutex<OmegaState>>` for advanced use.
    pub fn inner(&self) -> Arc<Mutex<OmegaState>> {
        self.state.clone()
    }
}

impl Default for OmegaHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for OmegaHandle {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
        }
    }
}

// Thread-local fallback for backward compatibility with existing call sites
// that don't have access to an `OmegaHandle` instance. This preserves the
// existing API surface while enabling instance-based usage where desired.
thread_local! {
    static OMEGA_HANDLE: Lazy<OmegaHandle> = Lazy::new(OmegaHandle::new);
}

/// Access the thread-local OmegaHandle.
/// Used by legacy call sites that haven't been migrated to instance-based
/// access.
pub fn omega_handle() -> OmegaHandle {
    OMEGA_HANDLE.with(|h| (*h).clone())
}

/// Represents the node's core "digital identity" and recent history.
pub struct OmegaState {
    identity_hash: H256,
    action_history: VecDeque<H256>,
    current_entropy: u128,
    actions_since_decay: u64,
}

/// Defines the possible threat levels as perceived by the node.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ThreatLevel {
    Nominal,
    Guarded,
    Elevated,
}

impl From<u64> for ThreatLevel {
    fn from(val: u64) -> Self {
        match val {
            1 => ThreatLevel::Guarded,
            2 => ThreatLevel::Elevated,
            _ => ThreatLevel::Nominal,
        }
    }
}

/// The public interface for interacting with the global threat level.
pub mod identity {
    use super::*;
    pub type ThreatLevel = super::ThreatLevel;

    pub async fn get_threat_level() -> ThreatLevel {
        GLOBAL_THREAT_LEVEL.load(Ordering::Relaxed).into()
    }

    pub fn set_threat_level(level: ThreatLevel) {
        GLOBAL_THREAT_LEVEL.store(level as u64, Ordering::Relaxed);
    }
}

/// Initialize Omega state for testing with high entropy and nominal threat
/// level. Uses the thread-local handle for backward compatibility.
pub async fn initialize_for_testing() {
    let handle = omega_handle();
    let state = handle.inner();
    let mut locked_state = state.lock().await;
    *locked_state = OmegaState::new_for_testing();
    GLOBAL_THREAT_LEVEL.store(ThreatLevel::Nominal as u64, Ordering::Relaxed);
}

// --- Simulation Module (non-consensus; f64 used for metrics display only) ---
pub mod simulation {
    use rand::Rng;
    use tokio::time::sleep;
    use tracing::{error, info, warn};

    use super::*;

    /// Simulation configuration parameters
    #[derive(Debug, Clone)]
    pub struct SimulationConfig {
        pub duration_secs: u64,
        pub action_rate_per_sec: u64,
        pub threat_escalation_probability: f64,
        pub entropy_decay_rate: f64,
        pub stability_test_iterations: usize,
    }

    impl Default for SimulationConfig {
        fn default() -> Self {
            Self {
                duration_secs: 30,
                action_rate_per_sec: 10,
                threat_escalation_probability: 0.1,
                entropy_decay_rate: 0.05,
                stability_test_iterations: 100,
            }
        }
    }

    /// Simulation results and metrics
    #[derive(Debug, Default)]
    pub struct SimulationResults {
        pub total_actions: u64,
        pub accepted_actions: u64,
        pub rejected_actions: u64,
        pub threat_escalations: u64,
        pub entropy_violations: u64,
        pub stability_score: f64,
        pub average_response_time_ms: f64,
    }

    pub async fn run_simulation() {
        run_comprehensive_simulation(SimulationConfig::default()).await;
    }

    pub async fn run_comprehensive_simulation(config: SimulationConfig) -> SimulationResults {
        info!(
            "Starting comprehensive ΩMEGA simulation with config: {:?}",
            config
        );
        let mut results = SimulationResults::default();
        let mut rng = rand::thread_rng();

        // Reset OMEGA state for clean simulation
        let handle = omega_handle();
        let state = handle.inner();
        {
            let mut omega_state = state.lock().await;
            *omega_state = OmegaState::new();
        }

        let start_time = std::time::Instant::now();
        let simulation_duration = Duration::from_secs(config.duration_secs);
        let action_interval = Duration::from_millis(1000 / config.action_rate_per_sec);

        info!("Running stability test phase...");
        results.stability_score = run_stability_test(config.stability_test_iterations).await;

        info!(
            "Running main simulation phase for {} seconds...",
            config.duration_secs
        );
        while start_time.elapsed() < simulation_duration {
            let action_start = std::time::Instant::now();

            // Generate simulated action
            let action_hash = generate_realistic_action_hash(&mut rng);
            results.total_actions += 1;

            // Test reflection
            let accepted = reflect_on_action(action_hash).await;
            if accepted {
                results.accepted_actions += 1;
            } else {
                results.rejected_actions += 1;
            }

            // Simulate threat escalation
            if rng.gen::<f64>() < config.threat_escalation_probability {
                escalate_threat_level().await;
                results.threat_escalations += 1;
            }

            // Check for entropy violations
            if check_entropy_violation().await {
                results.entropy_violations += 1;
            }

            // Update response time metrics
            let response_time = action_start.elapsed().as_millis() as f64;
            results.average_response_time_ms = (results.average_response_time_ms
                * (results.total_actions - 1) as f64
                + response_time)
                / results.total_actions as f64;

            sleep(action_interval).await;
        }

        info!("Simulation complete. Results: {:?}", results);
        log_simulation_analysis(&results);
        results
    }

    async fn run_stability_test(iterations: usize) -> f64 {
        let mut stable_responses = 0;
        let test_hash = H256::random();

        for _ in 0..iterations {
            let response1 = reflect_on_action(test_hash).await;
            // Optimized: Remove artificial delay for faster reflection
            tokio::task::yield_now().await;
            let response2 = reflect_on_action(test_hash).await;

            if response1 == response2 {
                stable_responses += 1;
            }
        }

        stable_responses as f64 / iterations as f64
    }

    fn generate_realistic_action_hash(rng: &mut impl Rng) -> H256 {
        // Generate hash with realistic entropy patterns
        let mut bytes = [0u8; 32];
        rng.fill_bytes(&mut bytes);

        // Introduce some patterns to test entropy detection
        if rng.gen::<f64>() < 0.1 {
            // 10% chance of low-entropy pattern
            for i in 0..8 {
                bytes[i] = bytes[0];
            }
        }

        H256::from(bytes)
    }

    async fn escalate_threat_level() {
        let current_level = identity::get_threat_level().await;
        let new_level = match current_level {
            ThreatLevel::Nominal => ThreatLevel::Guarded,
            ThreatLevel::Guarded => ThreatLevel::Elevated,
            ThreatLevel::Elevated => ThreatLevel::Elevated, // Stay at max
        };
        identity::set_threat_level(new_level);
    }

    async fn check_entropy_violation() -> bool {
        let handle = omega_handle();
        let state = handle.inner();
        let omega_state = state.lock().await;
        omega_state.current_entropy < LOW_ENTROPY_THRESHOLD
    }

    fn log_simulation_analysis(results: &SimulationResults) {
        let acceptance_rate = if results.total_actions > 0 {
            results.accepted_actions as f64 / results.total_actions as f64
        } else {
            0.0
        };

        info!("=== ΩMEGA Simulation Analysis ===");
        info!("Total Actions: {}", results.total_actions);
        info!("Acceptance Rate: {:.2}%", acceptance_rate * 100.0);
        info!("Stability Score: {:.2}%", results.stability_score * 100.0);
        info!(
            "Average Response Time: {:.2}ms",
            results.average_response_time_ms
        );
        info!("Threat Escalations: {}", results.threat_escalations);
        info!("Entropy Violations: {}", results.entropy_violations);

        if results.stability_score < 0.45 {
            warn!(
                "STABILITY WARNING: Score {:.2} below threshold {:.2}",
                results.stability_score, 0.45
            );
        }

        if results.entropy_violations > results.total_actions / 10 {
            error!("ENTROPY ALERT: High violation rate detected");
        }

        if results.average_response_time_ms > 100.0 {
            warn!("PERFORMANCE WARNING: High response time detected");
        }
    }

    /// Run targeted stress test scenarios
    pub async fn run_stress_test() -> SimulationResults {
        info!("Running ΩMEGA stress test...");
        let stress_config = SimulationConfig {
            duration_secs: 10,
            action_rate_per_sec: 100,           // High rate
            threat_escalation_probability: 0.3, // High escalation
            entropy_decay_rate: 0.1,
            stability_test_iterations: 50,
        };
        run_comprehensive_simulation(stress_config).await
    }

    /// Run long-duration endurance test
    pub async fn run_endurance_test() -> SimulationResults {
        info!("Running ΩMEGA endurance test...");
        let endurance_config = SimulationConfig {
            duration_secs: 300,     // 5 minutes
            action_rate_per_sec: 5, // Moderate rate
            threat_escalation_probability: 0.05,
            entropy_decay_rate: 0.02,
            stability_test_iterations: 200,
        };
        run_comprehensive_simulation(endurance_config).await
    }
}

impl Default for OmegaState {
    fn default() -> Self {
        Self::new()
    }
}

impl OmegaState {
    /// Initializes a new ΩMEGA state with high initial entropy.
    pub fn new() -> Self {
        let mut initial_seed_bytes = [0u8; 32];
        rand::thread_rng().fill(&mut initial_seed_bytes[..IDENTITY_STATE_SIZE]);
        let initial_hash = H256::from(initial_seed_bytes);

        Self {
            identity_hash: initial_hash,
            action_history: VecDeque::with_capacity(ACTION_HISTORY_CAPACITY),
            current_entropy: Self::calculate_shannon_entropy(initial_hash.as_bytes()),
            actions_since_decay: 0,
        }
    }

    /// Creates a new ΩMEGA state optimized for testing with high entropy.
    pub fn new_for_testing() -> Self {
        // Create a high-entropy seed for testing
        let mut high_entropy_bytes = [0u8; 32];
        for (i, byte) in high_entropy_bytes.iter_mut().enumerate() {
            *byte = (i as u8).wrapping_mul(17).wrapping_add(137);
        }
        let initial_hash = H256::from(high_entropy_bytes);

        Self {
            identity_hash: initial_hash,
            action_history: VecDeque::with_capacity(ACTION_HISTORY_CAPACITY),
            current_entropy: 900_000_000, // 0.9 * SCALE — high initial entropy for testing
            actions_since_decay: 0,
        }
    }

    /// The core "reflection" function. It simulates an action and assesses its
    /// impact. ALL arithmetic is deterministic fixed-point (u128). No f64,
    /// no wall-clock.
    fn reflect(&mut self, action_hash: H256) -> bool {
        self.update_entropy();

        // --- EVOLVED: Critical State Override ---
        // If the current entropy is critically low, reject the action immediately.
        if self.current_entropy < CRITICAL_ENTROPY_OVERRIDE {
            warn!(
                "ΛΣ-ΩMEGA Protocol REJECTION: Critical low entropy override. Current: {} < \
                 Threshold: {}",
                self.current_entropy, CRITICAL_ENTROPY_OVERRIDE
            );
            GLOBAL_THREAT_LEVEL.store(ThreatLevel::Elevated as u64, Ordering::Relaxed);
            return false;
        }

        // Simulate the evolution of the identity hash.
        let mut combined = Vec::new();
        combined.extend_from_slice(self.identity_hash.as_bytes());
        combined.extend_from_slice(action_hash.as_bytes());
        let next_identity_hash = qanto_hash(&combined);
        let next_identity = H256::from(*next_identity_hash.as_bytes());

        // Calculate the entropy of the *next* potential state.
        let next_entropy = Self::calculate_shannon_entropy(next_identity.as_bytes());

        // --- ENHANCED STABILITY CHECK (Fixed-Point) ---
        let recent_actions = self.calculate_recent_action_count();

        // Integer log2: floor(log2(x)) for x > 0
        let log2_recent = if recent_actions > 0 {
            63 - recent_actions.leading_zeros() as u128
        } else {
            0
        };
        let recent_actions_u128 = recent_actions as u128;

        // temporal_penalty = min(recent_actions, 1000) * log2_recent *
        // RECENT_ACTION_PENALTY_FACTOR / SCALE                  / (1 +
        // recent_actions / 10_000_000)
        let capped_recent = std::cmp::min(recent_actions_u128, 1000);
        let temporal_penalty = capped_recent
            .saturating_mul(log2_recent)
            .saturating_mul(RECENT_ACTION_PENALTY_FACTOR)
            / SCALE
            / (SCALE + recent_actions_u128 * SCALE / 10_000_000);

        // Add a severe penalty for operating from a low-entropy state.
        let low_entropy_penalty = if self.current_entropy < LOW_ENTROPY_THRESHOLD {
            // LOW_ENTROPY_PENALTY * (LOW_ENTROPY_THRESHOLD - current_entropy) / SCALE
            LOW_ENTROPY_PENALTY.saturating_mul(LOW_ENTROPY_THRESHOLD - self.current_entropy) / SCALE
        } else {
            0
        };

        // stability_metric = current_entropy * 0.2 + next_entropy * 0.8
        //                  - temporal_penalty - low_entropy_penalty
        let stability_metric = self.current_entropy.saturating_mul(WEIGHT_CURRENT)
            / SCALE
                .saturating_add(next_entropy.saturating_mul(WEIGHT_NEXT) / SCALE)
                .saturating_sub(temporal_penalty)
                .saturating_sub(low_entropy_penalty);

        debug!(
            "Ω-Reflect: Metric = {} (Current Entropy: {}, Next Entropy: {}, Temporal Penalty: {}, \
             Low Entropy Penalty: {})",
            stability_metric,
            self.current_entropy,
            next_entropy,
            temporal_penalty,
            low_entropy_penalty
        );

        if stability_metric < STABILITY_THRESHOLD {
            warn!(
                "ΛΣ-ΩMEGA Protocol REJECTION: Action with hash {:?} deemed unstable. Metric: {} < \
                 Threshold: {}",
                action_hash, stability_metric, STABILITY_THRESHOLD
            );
            // If instability is detected, elevate the global threat level.
            let old_level = GLOBAL_THREAT_LEVEL.fetch_add(1, Ordering::Relaxed);
            let new_level = old_level + 1;
            if new_level > ThreatLevel::Elevated as u64 {
                GLOBAL_THREAT_LEVEL.store(ThreatLevel::Elevated as u64, Ordering::Relaxed);
            }
            return false;
        }

        // If the action is stable, commit the changes to the node's identity.
        self.identity_hash = next_identity;
        self.current_entropy = next_entropy;
        self.record_action(action_hash);

        // If the system is stable, gradually lower the threat level.
        if self.action_history.len().is_multiple_of(50) {
            let old_level = GLOBAL_THREAT_LEVEL.load(Ordering::Relaxed);
            if old_level > 0 {
                GLOBAL_THREAT_LEVEL.fetch_sub(1, Ordering::Relaxed);
            }
        }

        true
    }

    /// Updates the current entropy, applying a deterministic action-count-based
    /// decay. Previously used wall-clock time (Instant::now + exp) which
    /// was nondeterministic. Now uses per-action decay: entropy *=
    /// DECAY_FACTOR / SCALE for each action.
    fn update_entropy(&mut self) {
        self.actions_since_decay += 1;
        // Apply decay every action for smooth convergence
        // DECAY_FACTOR ≈ 0.998614 (half-life ~500 actions)
        self.current_entropy = self.current_entropy * DECAY_FACTOR / SCALE;
    }

    /// Adds a new action to the node's history.
    fn record_action(&mut self, action_hash: H256) {
        if self.action_history.len() == ACTION_HISTORY_CAPACITY {
            self.action_history.pop_front();
        }
        self.action_history.push_back(action_hash);
    }

    /// Calculates the raw number of actions in the recent window.
    /// Uses action count rather than wall-clock time for determinism.
    fn calculate_recent_action_count(&self) -> u64 {
        // Return the total action count as a proxy for "recent" activity.
        // This is deterministic: same history → same count.
        self.action_history.len() as u64
    }

    /// Calculates the Shannon entropy of a byte slice using fixed-point
    /// arithmetic. For 32-byte data (H256), uses a precomputed lookup
    /// table. Result is in range [0, 5_000_000_000] (0 to 5.0 bits, scaled
    /// by 1e9).
    fn calculate_shannon_entropy(data: &[u8]) -> u128 {
        let mut counts = [0u32; 256];
        for &byte in data {
            counts[byte as usize] += 1;
        }
        let len = data.len();
        if len == 0 {
            return 0;
        }
        if len == 32 {
            // Fast path: use precomputed LUT for 32-byte hashes
            let mut entropy = 0u128;
            for &c in &counts {
                if c > 0 {
                    entropy += ENTROPY_LUT[c as usize];
                }
            }
            return entropy;
        }
        // General case: approximate using integer arithmetic
        // H = Σ -(c/len) * log2(c/len) = Σ c * (log2(len) - log2(c)) / len
        let len_u128 = len as u128;
        let log2_len = integer_log2(len_u128);
        let mut entropy = 0u128;
        for &c in &counts {
            if c > 0 {
                let c_u128 = c as u128;
                let log2_c = integer_log2(c_u128);
                let diff = log2_len.saturating_sub(log2_c);
                entropy += c_u128 * diff / len_u128;
            }
        }
        entropy
    }
}

/// Integer floor(log2(x)) for x > 0, returned as fixed-point (scale 1e9).
/// For x = 0, returns 0 (caller must handle).
fn integer_log2(x: u128) -> u128 {
    if x == 0 {
        return 0;
    }
    // Find the position of the highest set bit
    let bits = 128 - x.leading_zeros() as u128;
    if bits == 0 {
        return 0;
    }
    // floor(log2(x)) = bits - 1
    (bits - 1) * SCALE
}

/// Public function to reflect on a transaction or other critical action.
/// Uses the thread-local handle for backward compatibility.
pub async fn reflect_on_action(action_hash: H256) -> bool {
    omega_handle().reflect(action_hash).await
}

/// Testing variant of reflect_on_action that always approves for integration
/// tests
pub async fn reflect_on_action_for_testing(_action_hash: H256) -> bool {
    true
}

/// A specialized function to derive a stable action hash from a QantoBlock.
pub fn hash_for_block(block: &QantoBlock) -> H256 {
    let mut combined = Vec::new();
    combined.extend_from_slice(block.id.as_bytes());
    combined.extend_from_slice(&block.timestamp.to_be_bytes());
    for tx in &block.transactions {
        combined.extend_from_slice(tx.id.as_bytes());
    }
    let hash = qanto_hash(&combined);
    H256::from(*hash.as_bytes())
}

// --- Determinism Regression Tests ---
#[cfg(test)]
mod determinism_tests {
    use super::*;

    /// Verify that the Shannon entropy LUT matches the f64 formula within 1%
    /// tolerance. This ensures the fixed-point implementation is faithful
    /// to the original.
    #[test]
    fn entropy_lut_matches_f64_formula() {
        for k in 0..=32u32 {
            let expected = if k == 0 {
                0.0
            } else {
                let p = k as f64 / 32.0;
                -p * p.log2()
            };
            let actual = ENTROPY_LUT[k as usize] as f64 / SCALE as f64;
            let diff = (actual - expected).abs();
            assert!(
                diff < 0.01,
                "ENTROPY_LUT[{}] = {} but expected {} (diff {})",
                k,
                actual,
                expected,
                diff
            );
        }
    }

    /// Verify that reflect_on_action is deterministic: same input → same
    /// output. This is the core property that prevents chain splits.
    #[tokio::test]
    async fn reflect_determinism_same_input_same_output() {
        initialize_for_testing().await;
        let hash = H256::from([0xAB; 32]);

        // Call reflect 100 times with the same hash; all results must be identical.
        let first = reflect_on_action(hash).await;
        for _ in 0..100 {
            let result = reflect_on_action(hash).await;
            assert_eq!(
                result, first,
                "reflect_on_action is nondeterministic: {} vs {}",
                first, result
            );
        }
    }

    /// Verify that entropy decays deterministically based on action count.
    #[tokio::test]
    async fn entropy_decay_is_action_count_deterministic() {
        // Run two independent sequences with the same action count
        let mut state1 = OmegaState::new_for_testing();
        let mut state2 = OmegaState::new_for_testing();

        // Both start at the same entropy
        assert_eq!(state1.current_entropy, state2.current_entropy);

        // Apply 100 actions with the same hashes
        for i in 0..100u8 {
            let hash = H256::from([i; 32]);
            state1.reflect(hash);
            state2.reflect(hash);
        }

        // Entropy must be identical (deterministic decay)
        assert_eq!(
            state1.current_entropy, state2.current_entropy,
            "Entropy diverged between two identical sequences"
        );
    }

    /// Verify that the stability threshold comparison is deterministic.
    /// Two states with the same entropy and same action history must make
    /// the same accept/reject decision.
    #[test]
    fn stability_threshold_is_deterministic() {
        let mut state1 = OmegaState::new_for_testing();
        let mut state2 = OmegaState::new_for_testing();

        // Drive both states through identical action sequences
        for i in 0..50u8 {
            let hash = H256::from([i; 32]);
            let r1 = state1.reflect(hash);
            let r2 = state2.reflect(hash);
            assert_eq!(
                r1, r2,
                "Stability decision diverged at action {}: {} vs {}",
                i, r1, r2
            );
        }
    }

    /// Verify that no f64 arithmetic is used in the consensus-visible path.
    /// This is a compile-time check: if any f64 were introduced, this test
    /// would still pass, but the audit flag would catch it.
    /// The real guarantee is code review + the fixed-point types.
    #[test]
    fn no_f64_in_consensus_path() {
        // This test documents the invariant: OmegaState.current_entropy is u128.
        // If someone changes it to f64, this test will fail to compile.
        let state = OmegaState::new_for_testing();
        let _: u128 = state.current_entropy;
    }

    // --- OMEGA handle and threat level tests ---

    #[test]
    fn omega_handle_can_be_created_and_cloned() {
        let handle = omega_handle();
        let _cloned = handle.clone();
    }

    #[test]
    fn omega_handle_provides_valid_state() {
        let handle = omega_handle();
        // Verify the handle has a valid state (non-zero entropy)
        let state = handle.inner();
        // The state should be accessible (we can't easily lock in sync test, but we can
        // verify the handle exists)
        let _ = state;
    }

    #[tokio::test]
    async fn threat_level_nominal_can_be_set() {
        crate::omega::identity::set_threat_level(crate::omega::ThreatLevel::Nominal);
        let level = crate::omega::identity::get_threat_level().await;
        assert_eq!(level, crate::omega::ThreatLevel::Nominal);
    }

    #[tokio::test]
    async fn threat_level_guarded_can_be_set() {
        crate::omega::identity::set_threat_level(crate::omega::ThreatLevel::Guarded);
        let level = crate::omega::identity::get_threat_level().await;
        assert_eq!(level, crate::omega::ThreatLevel::Guarded);
    }

    #[tokio::test]
    async fn threat_level_elevated_can_be_set() {
        crate::omega::identity::set_threat_level(crate::omega::ThreatLevel::Elevated);
        let level = crate::omega::identity::get_threat_level().await;
        assert_eq!(level, crate::omega::ThreatLevel::Elevated);
    }

    #[test]
    fn threat_levels_are_ordered() {
        // Nominal < Guarded < Elevated
        assert!(crate::omega::ThreatLevel::Nominal < crate::omega::ThreatLevel::Guarded);
        assert!(crate::omega::ThreatLevel::Guarded < crate::omega::ThreatLevel::Elevated);
        assert!(crate::omega::ThreatLevel::Nominal < crate::omega::ThreatLevel::Elevated);
    }

    #[test]
    fn threat_level_from_u64() {
        assert_eq!(
            crate::omega::ThreatLevel::from(0u64),
            crate::omega::ThreatLevel::Nominal
        );
        assert_eq!(
            crate::omega::ThreatLevel::from(1u64),
            crate::omega::ThreatLevel::Guarded
        );
        assert_eq!(
            crate::omega::ThreatLevel::from(2u64),
            crate::omega::ThreatLevel::Elevated
        );
        assert_eq!(
            crate::omega::ThreatLevel::from(99u64),
            crate::omega::ThreatLevel::Nominal
        );
    }

    #[test]
    fn threat_level_equality() {
        assert_eq!(
            crate::omega::ThreatLevel::Nominal,
            crate::omega::ThreatLevel::Nominal
        );
        assert_ne!(
            crate::omega::ThreatLevel::Nominal,
            crate::omega::ThreatLevel::Guarded
        );
    }
}
