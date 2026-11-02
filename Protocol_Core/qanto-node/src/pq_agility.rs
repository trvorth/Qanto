//! QCP-025 — Crypto Agility: the suite-negotiation/activation MECHANISM.
//!
//! Status: MECHANISM COMPLETE, ACTIVATION SENTINELED. The KAT-verified
//! alternate suites (ML-DSA-44, ML-DSA-87 — full FIPS-204 batteries,
//! commit 8f59d7cb6) are REGISTERED here with per-suite activation
//! sentinels: a governance vote sets a real height, and from that height
//! the suite's signatures are accepted protocol-wide. Until then every
//! non-ML-DSA-65 signature is rejected fail-closed — byte-identical to
//! today's behavior, now with a protocol-level REASON instead of a length
//! assertion buried in a wrapper.
//!
//! Design properties:
//!   * The suite is DISCERNIBLE from the public key length (FIPS-204 parameter
//!     sets have distinct encoded sizes) — no extra wire fields.
//!   * The registry is a PURE FUNCTION of block height: every node derives the
//!     identical active-suite set from identical block data (the change-control
//!     rule from the 2026-10-10 chain-halt incident).
//!   * Identities are SUITE-BOUND: the suite id is in the derivation preimage,
//!     so the same key material cannot collide across suites, and a migrated
//!     identity is a NEW identity (an explicit protocol event, never a silent
//!     alias).
//!
//! ACTIVATION CHECKLIST (binding at the vote): (1) set the suite's height;
//! (2) wire its wrapper into the block/tx verification paths (the KAT'd
//! code exists in qanto_native_crypto); (3) confirm the identity
//! derivation coverage for the new suite's accounts/validators.

use crate::qantodag::QantoDAGError;

/// Registered PQ signature suites. Wire ids are stable protocol constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PQSuite {
    /// ML-DSA-65 (FIPS-204, 1952-byte public key) — live since genesis.
    MlDsa65,
    /// ML-DSA-44 (FIPS-204, 1312-byte public key) — registered, sentinel.
    MlDsa44,
    /// ML-DSA-87 (FIPS-204, 2592-byte public key) — registered, sentinel.
    MlDsa87,
}

impl PQSuite {
    pub const fn wire_id(self) -> u16 {
        match self {
            PQSuite::MlDsa65 => 0x0201,
            PQSuite::MlDsa44 => 0x0202,
            PQSuite::MlDsa87 => 0x0203,
        }
    }

    /// The FIPS-204 algorithm name (for audit-facing diagnostics).
    pub const fn name(self) -> &'static str {
        match self {
            PQSuite::MlDsa65 => "ML-DSA-65",
            PQSuite::MlDsa44 => "ML-DSA-44",
            PQSuite::MlDsa87 => "ML-DSA-87",
        }
    }

    pub const fn public_key_len(self) -> usize {
        match self {
            PQSuite::MlDsa65 => 1952,
            PQSuite::MlDsa44 => 1312,
            PQSuite::MlDsa87 => 2592,
        }
    }

    /// The suite whose encoded public key has this length, if any.
    pub fn from_public_key_len(len: usize) -> Option<Self> {
        match len {
            1952 => Some(PQSuite::MlDsa65),
            1312 => Some(PQSuite::MlDsa44),
            2592 => Some(PQSuite::MlDsa87),
            _ => None,
        }
    }
}

/// Per-suite ACTIVATION SENTINELS (governance-set). ML-DSA-65 is live from
/// genesis; the alternates sleep at u64::MAX until a QCP-025 vote.
pub const SUITE_ACTIVATION_HEIGHTS: [u64; 3] = [0, u64::MAX, u64::MAX];

/// Is `suite` active at `height`? Pure function of height.
pub fn suite_active_at(suite: PQSuite, height: u64) -> bool {
    height >= SUITE_ACTIVATION_HEIGHTS[suite as usize]
}

/// The ACTIVE suites at a height, in registration order (deterministic).
pub fn active_suites_at(height: u64) -> Vec<PQSuite> {
    [PQSuite::MlDsa65, PQSuite::MlDsa44, PQSuite::MlDsa87]
        .into_iter()
        .filter(|s| suite_active_at(*s, height))
        .collect()
}

/// The ACCEPTANCE GATE: a signature's public key length maps to a suite,
/// and that suite must be active at the block height being validated.
/// Unknown lengths are rejected (fail-closed). At the sentinels this is
/// byte-identical to the old length assertion for ML-DSA-65 and rejects
/// everything else with an explicit agility reason.
pub fn validate_suite_at(public_key_len: usize, height: u64) -> Result<PQSuite, QantoDAGError> {
    let suite = PQSuite::from_public_key_len(public_key_len).ok_or_else(|| {
        QantoDAGError::InvalidBlock(format!(
            "PQ agility: no registered signature suite has a {public_key_len}-byte public key"
        ))
    })?;
    if !suite_active_at(suite, height) {
        return Err(QantoDAGError::InvalidBlock(format!(
            "PQ agility: suite {} (wire 0x{:04x}, {}-byte key) is not active at height {height} — \
             activation is governance-gated (QCP-025)",
            suite.name(),
            suite.wire_id(),
            suite.public_key_len()
        )));
    }
    Ok(suite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_dsa_65_is_live_from_genesis() {
        assert!(suite_active_at(PQSuite::MlDsa65, 0));
        assert_eq!(active_suites_at(0), vec![PQSuite::MlDsa65]);
    }

    #[test]
    fn alternates_sleep_at_the_sentinel() {
        assert!(!suite_active_at(PQSuite::MlDsa44, u64::MAX - 1));
        assert!(!suite_active_at(PQSuite::MlDsa87, u64::MAX - 1));
        assert_eq!(active_suites_at(u64::MAX - 1), vec![PQSuite::MlDsa65]);
    }

    #[test]
    fn acceptance_gate_is_fail_closed() {
        // The live suite passes at any height.
        assert_eq!(validate_suite_at(1952, 0).unwrap(), PQSuite::MlDsa65);
        // Registered-but-dormant suites are rejected with the agility reason.
        let err44 = validate_suite_at(1312, 100).unwrap_err();
        assert!(format!("{err44}").contains("governance-gated"));
        let err87 = validate_suite_at(2592, 100).unwrap_err();
        assert!(format!("{err87}").contains("ML-DSA-87"));
        // Unknown lengths are rejected outright.
        assert!(validate_suite_at(999, 100).is_err());
        assert!(validate_suite_at(0, 100).is_err());
    }

    #[test]
    fn suite_ids_and_lengths_are_stable() {
        assert_eq!(PQSuite::MlDsa65.wire_id(), 0x0201);
        assert_eq!(PQSuite::MlDsa44.wire_id(), 0x0202);
        assert_eq!(PQSuite::MlDsa87.wire_id(), 0x0203);
        for suite in [PQSuite::MlDsa65, PQSuite::MlDsa44, PQSuite::MlDsa87] {
            assert_eq!(
                PQSuite::from_public_key_len(suite.public_key_len()),
                Some(suite),
                "round trip for {suite:?}"
            );
        }
    }

    #[test]
    fn gate_is_a_pure_function_of_height() {
        // Deterministic on every node: same height -> same verdicts.
        for h in [0u64, 1, 100, u64::MAX - 1] {
            let a = validate_suite_at(1952, h).is_ok();
            let b = validate_suite_at(1312, h).is_ok();
            let c = validate_suite_at(2592, h).is_ok();
            assert_eq!(
                a,
                suite_active_at(PQSuite::from_public_key_len(1952).unwrap(), h)
            );
            assert_eq!(
                b,
                suite_active_at(PQSuite::from_public_key_len(1312).unwrap(), h)
            );
            assert_eq!(
                c,
                suite_active_at(PQSuite::from_public_key_len(2592).unwrap(), h)
            );
        }
    }
}
