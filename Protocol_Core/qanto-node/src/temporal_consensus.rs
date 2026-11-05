//! QCP-026 — Median-Time-Past (MTP-11) temporal consensus rule, DORMANT.
//!
//! Status: mechanism complete, ACTIVATION SENTINELLED. Nothing here runs on
//! the live chain until a governance vote sets `MTP_ACTIVATION_HEIGHT` to a
//! real block height (the FSCP / QCP-016 pattern). Before activation the
//! accept path is byte-identical to what it was before this module existed.
//!
//! # The gap this closes
//!
//! The mainnet readiness checklist row **P0.2.5** requires:
//!
//! ```text
//! block.timestamp > median(past_11_timestamps)
//! block.timestamp < local_time + 2h
//! ```
//!
//! Before this module:
//!
//!   * the FUTURE bound was enforced, at **±600s**
//!     (`TEMPORAL_CONSENSUS_WINDOW`), which is STRICTER than the checklist's 2h
//!     — so that half of the criterion was already satisfied, and more strongly
//!     than specified;
//!   * PARENT MONOTONICITY was enforced (`block.timestamp >=
//!     parent.timestamp`), which stops a single block from going backwards
//!     relative to its own parent;
//!   * but the **MTP-11 rule itself was NOT enforced anywhere**. The window
//!     size existed only as a parameter
//!     (`ConsensusParametersV2::median_time_past_window = 11`) that no accept
//!     path read.
//!
//! # Why parent monotonicity alone is not enough
//!
//! Monotonicity constrains a block against its IMMEDIATE parent only. A
//! producer that owns the next several heights can walk the timestamp
//! backwards one block at a time — each block is individually legal
//! against its parent, yet the chain's clock has been rolled back. MTP-11
//! closes that: the timestamp must exceed the MEDIAN of the preceding
//! eleven blocks, so a rollback cannot be sustained — the median resists
//! a minority of outliers, and a producer would have to control a
//! majority of the recent window to move it.
//!
//! # The median convention, and a DELIBERATE divergence on short histories
//!
//! Bitcoin Core's `CBlockIndex::GetMedianTimePast` (`src/chain.h`) collects
//! up to `nMedianTimeSpan` (= 11) ancestor timestamps into a fixed array,
//! sorts it, and returns `pbegin[(pend - pbegin) / 2]`. For a full window
//! that is index 5, the exact middle element — the same value this module
//! computes with `sorted[sorted.len() / 2]`.
//!
//! **This module deliberately diverges from Bitcoin on short histories, and
//! the earlier version of this comment falsely claimed otherwise.** Bitcoin
//! walks up to 11 ancestors and returns a median over however many exist;
//! `ContextualCheckBlockHeader` applies the rule unconditionally, so a block
//! at height 10 IS regulated by Bitcoin using a 10-element truncated
//! median. This module instead requires the FULL 11-block window: a shorter
//! history yields "unknown" and the rule is SKIPPED.
//!
//! That is a more lenient rule, chosen rather than inherited: it avoids
//! inventing a convention for a case this chain does not need to regulate
//! (the live chain is far past 11 blocks, and the rule is dormant anyway),
//! and it keeps "unknown" unmistakably distinct from "median is zero". It
//! is NOT what Bitcoin does, and must not be described as such.
//!
//! # Consensus-visible?
//!
//! **YES — conditionally.** Once activated, the rule can REJECT blocks
//! that the pre-activation rule accepted. That is why it is sentinelled
//! rather than switched on: switching it on against an existing chain is
//! a hard fork, and a governance vote is required to choose the height.
//! At the sentinel the accept path is unchanged.
//!
//! # Activation conditions (from independent review)
//!
//! Two conditions must be satisfied before `MTP_ACTIVATION_HEIGHT` is set to
//! a real height. Neither affects the dormant behaviour; both are
//! pre-activation work.
//!
//! 1. **Partially synced nodes.** The walk returns `None` when the full
//!    11-block history is absent, and a `None` median SKIPS the rule. A node
//!    that has the tip but fewer than 11 ancestors would therefore not enforce
//!    MTP while a fully synced node would — a validation divergence during
//!    sync. Before activation, either require the history for block acceptance,
//!    or prove that a node cannot reach the accept path without it
//!    (`populate_and_index_history` rehydrates on startup, and the live accept
//!    path requires the parent to be present).
//! 2. **Producer-side timestamp selection.** `create_candidate_block` sets
//!    `new_timestamp = current_time.max(max_parent_timestamp)` and never
//!    computes the MTP. Under normal monotonicity `max_parent_timestamp >=
//!    MTP`, so blocks pass — but if the last 11 blocks carry EQUAL timestamps,
//!    then `max_parent_timestamp == MTP` and the strict `>` rule would reject
//!    the producer's OWN block. Before activation, the producer must compute
//!    the MTP and set `new_timestamp = max(current_time, mtp + 1)`.

/// ACTIVATION SENTINEL (QCP-026): `u64::MAX` until a governance vote sets
/// a real height. Everything in this module branches on
/// `mtp_active_at(height)` and is inert at the sentinel.
pub const MTP_ACTIVATION_HEIGHT: u64 = u64::MAX;

/// The number of preceding blocks whose timestamps form the median.
pub const MEDIAN_TIME_PAST_WINDOW: usize = 11;

/// Is the MTP rule active at this block height? Pure function of height.
#[allow(clippy::absurd_extreme_comparisons)] // sentinel activation height; see above
pub fn mtp_active_at(height: u64) -> bool {
    mtp_active_at_with(height, MTP_ACTIVATION_HEIGHT)
}

/// The activation test with the activation height supplied. Production uses
/// [`mtp_active_at`]; the tests pass a real height to exercise the ACTIVE
/// branch without mutating a consensus constant.
#[allow(clippy::absurd_extreme_comparisons)] // sentinel activation height; see above
pub fn mtp_active_at_with(height: u64, activation_height: u64) -> bool {
    height >= activation_height
}

/// The median of an ascending-or-unsorted sample: the element at index
/// `len / 2` of the sorted sample.
///
/// For the full 11-element window this is index 5, the exact middle
/// element — the same value as Bitcoin Core's
/// `CBlockIndex::GetMedianTimePast`, which returns
/// `pbegin[(pend - pbegin) / 2]` over up to `nMedianTimeSpan` ancestors
/// (`src/chain.h`).
///
/// Returns `None` for an empty sample: there is no median of nothing, and
/// the caller must not silently treat "unknown" as "pass".
pub fn median_time_past(timestamps: &[u64]) -> Option<u64> {
    if timestamps.is_empty() {
        return None;
    }
    let mut sorted = timestamps.to_vec();
    sorted.sort_unstable();
    Some(sorted[sorted.len() / 2])
}

/// Validate a block timestamp against a computed MTP.
///
/// The rule is STRICT: the block's timestamp must be GREATER than the
/// median. A block whose timestamp equals the median is rejected — the
/// criterion is `block.timestamp > median(past_11_timestamps)`.
pub fn validate_median_time_past(block_timestamp: u64, mtp: u64) -> Result<(), String> {
    if block_timestamp > mtp {
        Ok(())
    } else {
        Err(format!(
            "Block timestamp {} is not greater than the median time past {} (MTP-{} temporal \
             consensus rule)",
            block_timestamp, mtp, MEDIAN_TIME_PAST_WINDOW
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_of_the_full_window_is_the_exact_middle() {
        // 11 ascending samples: the median is the 6th (index 5).
        let ts: Vec<u64> = (1..=11).collect();
        assert_eq!(median_time_past(&ts), Some(6));
    }

    #[test]
    fn the_median_is_the_sixth_of_eleven_values() {
        // The canonical MTP-11 shape: the middle of eleven.
        let ts: Vec<u64> = (0..11).collect();
        assert_eq!(median_time_past(&ts), Some(5));
    }

    #[test]
    fn median_is_order_independent() {
        let ts = [9u64, 1, 7, 3, 11, 2, 8, 4, 10, 5, 6];
        assert_eq!(median_time_past(&ts), Some(6));
    }

    #[test]
    fn median_takes_the_element_at_index_len_over_two() {
        // Bitcoin: pmedian[nMedianTimeSpan / 2] -> index 5 of 0..9.
        let ts: Vec<u64> = (0..10).collect();
        assert_eq!(median_time_past(&ts), Some(5));
    }

    #[test]
    fn median_of_an_empty_sample_is_none_not_zero() {
        // A zero would silently read as "epoch", which would reject every
        // real block. "Unknown" must be distinguishable from "median 0".
        assert_eq!(median_time_past(&[]), None);
    }

    #[test]
    fn a_single_sample_is_its_own_median() {
        assert_eq!(median_time_past(&[42]), Some(42));
    }

    #[test]
    fn the_rule_requires_strictly_greater_than_the_median() {
        assert!(validate_median_time_past(101, 100).is_ok());
        // Equal is NOT greater: rejected.
        assert!(validate_median_time_past(100, 100).is_err());
        assert!(validate_median_time_past(99, 100).is_err());
    }

    #[test]
    fn the_rule_is_dormant_at_the_sentinel() {
        // The sentinel must keep the rule inert: nothing before
        // u64::MAX may be affected.
        assert!(!mtp_active_at(0));
        assert!(!mtp_active_at(1));
        assert!(!mtp_active_at(1_000_000));
        assert!(!mtp_active_at(u64::MAX - 1));
        // At the sentinel itself it would be active; the governance vote
        // would set a real, finite height instead.
        assert!(mtp_active_at(u64::MAX));
    }

    #[test]
    fn the_error_message_names_the_median_and_the_window() {
        let err = validate_median_time_past(10, 20).unwrap_err();
        assert!(err.contains("10"), "actual timestamp missing: {err}");
        assert!(err.contains("20"), "median missing: {err}");
        assert!(err.contains("MTP-11"), "window size missing: {err}");
    }
}
