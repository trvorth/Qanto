//! QCP-023 Phase-1 wiring: governance Proposal/Vote transactions on the live path.
//!
//! TODO.md §4.4 recorded the governance machinery as VERIFIED DEAD: the tx kinds
//! (`TransactionKind::Proposal`/`Vote`), the intake decoder (node.rs magic-receiver
//! convention) and the handlers (`QantoDAG::process_proposal`/`process_vote`) all
//! existed, but nothing ever dispatched the handlers, so no governance vote could
//! reach the SAGA tally. This module closes that gap following the QCP-021
//! delegation precedent exactly:
//!
//! 1. **Height sentinel** — `GOVERNANCE_ACTIVATION_HEIGHT`. Blocks below it reject
//!    Proposal/Vote kinds (the V2 freeze holds unchanged, so every historical chain
//!    replays byte-identically); blocks at/above admit them after fail-closed shape
//!    validation. The delegation roll-out live-caught the hazard this ordering
//!    prevents: a missing accept-path carve-out halts the chain exactly AT the
//!    activation height (the producer keeps mining the tx into blocks the
//!    validator rejects).
//! 2. **Fail-closed shape** — `validate_governance_tx_shape` is a PURE function of
//!    (tx, height): every node derives the same verdict from the same bytes. It
//!    deliberately does NOT read the in-memory proposal map (a validity rule that
//!    reads node-local mutable state would let two nodes accept different blocks
//!    for the same height — the consensus-purity rule from the 2026-10-10 wedge).
//!    Stake/proposal-existence checks stay in the handlers, which run POST-commit.
//! 3. **Atomic persistence** — raw governance txs are persisted in the applying
//!    block's durable batch (`GOVTX:` keys), so the governance state is a pure
//!    function of persisted chain data.
//! 4. **Boot replay** — `load_persisted_governance_txs` returns the persisted txs
//!    in (height, index) order; the node replays them through the SAME handlers
//!    the live apply path uses (no duplicated rebuild logic — one code path for
//!    live and restored state). The saga governance map is ADVISORY
//!    (non-consensus): it feeds `PalletSaga::tally_proposals`, whose mutable-rule
//!    whitelist deliberately excludes every consensus-visible parameter
//!    (`base_block_subsidy` was removed by commit 1f1c8c3d8), so a divergence in
//!    this map can never fork the chain.
//!
//! Known limitation (recorded, not hidden): a Proposal/Vote tx whose handler
//! fails post-commit (e.g. stake dropped below the proposal threshold between
//! admission and apply) is logged and skipped; its coins still moved to the
//! governance sink. The block is never re-opened — governance effects are
//! advisory, so this is an accounting wart, not a safety issue.

use crate::transaction::{Transaction, TransactionKind};
use qanto_core::qanto_storage::QantoStorage;

/// First block height at which governance Proposal/Vote transactions are VALID.
///
/// Same value as `DELEGATION_ACTIVATION_HEIGHT` (8,000): reachable within a few
/// hours on the 1-block/s local testnet, so the stability run crosses the gate
/// live and the governance exercise runs against the activated path. Blocks
/// below the sentinel reject both kinds (historical replay byte-identical).
pub const GOVERNANCE_ACTIVATION_HEIGHT: u64 = 8_000;

/// The protocol governance sink address (QCP-023 intake convention, node.rs).
/// A governance tx pays its dust here; the sink is keyless and unspendable.
pub const GOVERNANCE_SINK_ADDRESS: &str =
    "9f00000000000000000000000000000000000010000000000000000000000000";

/// DB key prefix for a persisted raw governance tx:
/// `GOVTX:<height zero-padded to 20>:<tx index>:<tx id>`. Zero-padding makes the
/// lexicographic key order equal the (height, index) application order, so the
/// boot replay replays votes after their proposals deterministically.
pub const GOVERNANCE_TX_DB_PREFIX: &str = "GOVTX:";

/// Whether governance Proposal/Vote transactions are valid in a block at `height`.
#[inline]
pub fn governance_active_at(height: u64) -> bool {
    height >= GOVERNANCE_ACTIVATION_HEIGHT
}

/// DB key for a governance tx mined at `(height, tx_index)`.
pub fn governance_tx_db_key(height: u64, tx_index: usize, tx_id: &str) -> Vec<u8> {
    format!(
        "{}{:020}:{}:{}",
        GOVERNANCE_TX_DB_PREFIX, height, tx_index, tx_id
    )
    .into_bytes()
}

/// QCP-023 §1 fail-closed governance-tx shape validation, a pure function of
/// (tx, height) enforced identically at BOTH block-validation sites and tested
/// directly. Returns Err(reason) when the tx is not a well-formed governance
/// transaction for a block at `height`.
pub fn validate_governance_tx_shape(tx: &Transaction, height: u64) -> Result<(), String> {
    // Activation height gate: below it the V2 freeze holds unchanged.
    if !governance_active_at(height) {
        return Err(format!(
            "governance tx {} is invalid below the governance activation height {} \
             (block height {height})",
            tx.id, GOVERNANCE_ACTIVATION_HEIGHT
        ));
    }

    // The tx must pay the governance sink: governance messages are signal
    // transactions whose dust is burned to a keyless protocol address, never a
    // payment to an attacker-controlled recipient.
    if tx.receiver != GOVERNANCE_SINK_ADDRESS {
        return Err(format!(
            "governance tx {} must target the governance sink address, got {}",
            tx.id, tx.receiver
        ));
    }
    if tx.amount == 0 {
        return Err(format!(
            "governance tx {} must carry a positive amount (the sink dust)",
            tx.id
        ));
    }

    match tx.transaction_kind {
        TransactionKind::Proposal => {
            // At least one proposal payload field must have decoded (the intake
            // parser inserts these from the JSON data payload). A Proposal tx
            // with an empty metadata set is a malformed payload, not a signal.
            let has_payload = ["proposal_type", "proposal_title", "proposal_description", "proposal_cid"]
                .iter()
                .any(|k| tx.metadata.contains_key(*k));
            if !has_payload {
                return Err(format!(
                    "Proposal tx {} carries no proposal payload metadata",
                    tx.id
                ));
            }
            // UpdateRule proposals must carry the rule fields the tally
            // enforces against; reject the malformed ones at the block boundary
            // rather than failing the handler post-commit.
            if tx.metadata.get("proposal_type").map(|s| s.as_str()) == Some("UpdateRule") {
                if !tx.metadata.contains_key("rule_name") || !tx.metadata.contains_key("rule_value")
                {
                    return Err(format!(
                        "UpdateRule proposal tx {} is missing rule_name/rule_value",
                        tx.id
                    ));
                }
            }
            Ok(())
        }
        TransactionKind::Vote => {
            let proposal_id = tx
                .metadata
                .get("proposal_id")
                .map(|s| s.trim())
                .unwrap_or("");
            if proposal_id.is_empty() {
                return Err(format!("Vote tx {} carries no proposal_id", tx.id));
            }
            if !tx.metadata.contains_key("vote_for") {
                return Err(format!("Vote tx {} carries no vote_for direction", tx.id));
            }
            Ok(())
        }
        other => Err(format!(
            "validate_governance_tx_shape called on non-governance kind {other:?} (tx {})",
            tx.id
        )),
    }
}

/// Load all persisted raw governance txs in (height, index) application order.
///
/// Mirrors `load_persisted_delegations`: scans `GOVTX:` keys and decodes the
/// serialized transactions. Keys are zero-padded, so lexicographic order equals
/// application order — the boot replay feeds them to the same handlers the live
/// apply path uses. A malformed entry fails the load (fail-closed).
pub fn load_persisted_governance_txs(
    db: &QantoStorage,
) -> Result<Vec<(u64, usize, Transaction)>, String> {
    let prefix = GOVERNANCE_TX_DB_PREFIX.as_bytes().to_vec();
    let keys = db
        .keys_with_prefix(&prefix)
        .map_err(|e| format!("governance restore: storage scan failed: {e}"))?;
    let mut entries: Vec<(u64, usize, Transaction)> = Vec::with_capacity(keys.len());
    for key in keys {
        let text = String::from_utf8(key[prefix.len()..].to_vec())
            .map_err(|_| "governance restore: key suffix is not UTF-8".to_string())?;
        let mut parts = text.split(':');
        let height = parts
            .next()
            .and_then(|h| h.parse::<u64>().ok())
            .ok_or_else(|| format!("governance restore: malformed key suffix {text:?}"))?;
        let index = parts
            .next()
            .and_then(|i| i.parse::<usize>().ok())
            .ok_or_else(|| format!("governance restore: malformed key suffix {text:?}"))?;
        let raw = db
            .get(&key)
            .map_err(|e| format!("governance restore: read failed: {e}"))?
            .ok_or_else(|| format!("governance restore: key exists but value missing: {text}"))?;
        let tx: Transaction = serde_json::from_slice(&raw).map_err(|e| {
            format!("governance restore: tx deserialization failed for {text:?}: {e}")
        })?;
        entries.push((height, index, tx));
    }
    // Keys are already ordered, but sort defensively: the replay order is a
    // correctness property (votes must replay after their proposals).
    entries.sort_by_key(|(height, index, _)| (*height, *index));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
        fn governance_tx(kind: TransactionKind, metadata: &[(&str, &str)]) -> Transaction {
        let mut tx = Transaction::new_dummy();
        tx.transaction_kind = kind;
        tx.receiver = GOVERNANCE_SINK_ADDRESS.to_string();
        tx.amount = 1;
        for (k, v) in metadata {
            tx.metadata.insert(k.to_string(), v.to_string());
        }
        tx
    }

    #[test]
    fn governance_txs_are_rejected_below_the_activation_height() {
        let tx = governance_tx(
            TransactionKind::Proposal,
            &[("proposal_type", "Signal")],
        );
        let below = GOVERNANCE_ACTIVATION_HEIGHT - 1;
        assert!(validate_governance_tx_shape(&tx, below).is_err());
        assert!(validate_governance_tx_shape(&tx, GOVERNANCE_ACTIVATION_HEIGHT).is_ok());
    }

    #[test]
    fn proposal_shape_requires_a_payload_and_update_rule_fields() {
        let empty = governance_tx(TransactionKind::Proposal, &[]);
        assert!(validate_governance_tx_shape(&empty, GOVERNANCE_ACTIVATION_HEIGHT).is_err());

        let signal = governance_tx(
            TransactionKind::Proposal,
            &[("proposal_title", "Test signal proposal")],
        );
        assert!(validate_governance_tx_shape(&signal, GOVERNANCE_ACTIVATION_HEIGHT).is_ok());

        let update_rule_missing_fields = governance_tx(
            TransactionKind::Proposal,
            &[("proposal_type", "UpdateRule")],
        );
        assert!(validate_governance_tx_shape(&update_rule_missing_fields, GOVERNANCE_ACTIVATION_HEIGHT).is_err());

        let update_rule = governance_tx(
            TransactionKind::Proposal,
            &[
                ("proposal_type", "UpdateRule"),
                ("rule_name", "proposal_vote_threshold"),
                ("rule_value", "500"),
            ],
        );
        assert!(validate_governance_tx_shape(&update_rule, GOVERNANCE_ACTIVATION_HEIGHT).is_ok());
    }

    #[test]
    fn vote_shape_requires_proposal_id_and_direction() {
        let missing_id = governance_tx(TransactionKind::Vote, &[("vote_for", "true")]);
        assert!(validate_governance_tx_shape(&missing_id, GOVERNANCE_ACTIVATION_HEIGHT).is_err());

        let missing_direction = governance_tx(
            TransactionKind::Vote,
            &[("proposal_id", "saga-proposal-abc")],
        );
        assert!(validate_governance_tx_shape(&missing_direction, GOVERNANCE_ACTIVATION_HEIGHT).is_err());

        let valid = governance_tx(
            TransactionKind::Vote,
            &[("proposal_id", "saga-proposal-abc"), ("vote_for", "true")],
        );
        assert!(validate_governance_tx_shape(&valid, GOVERNANCE_ACTIVATION_HEIGHT).is_ok());
    }

    #[test]
    fn governance_txs_must_target_the_sink_and_carry_dust() {
        let mut wrong_recipient = governance_tx(
            TransactionKind::Proposal,
            &[("proposal_type", "Signal")],
        );
        wrong_recipient.receiver = "aaaa".to_string();
        assert!(validate_governance_tx_shape(&wrong_recipient, GOVERNANCE_ACTIVATION_HEIGHT).is_err());

        let mut zero_amount = governance_tx(
            TransactionKind::Proposal,
            &[("proposal_type", "Signal")],
        );
        zero_amount.amount = 0;
        assert!(validate_governance_tx_shape(&zero_amount, GOVERNANCE_ACTIVATION_HEIGHT).is_err());
    }

    #[test]
    fn non_governance_kinds_are_rejected_by_the_shape_validator() {
        let transfer = governance_tx(TransactionKind::Transfer, &[]);
        assert!(validate_governance_tx_shape(&transfer, GOVERNANCE_ACTIVATION_HEIGHT).is_err());
    }

    #[test]
    fn db_keys_order_lexicographically_by_height_then_index() {
        let early = governance_tx_db_key(9_999, 3, "a");
        let later_height = governance_tx_db_key(10_000, 0, "b");
        let same_height_later_index = governance_tx_db_key(9_999, 4, "c");
        assert!(early < same_height_later_index);
        assert!(same_height_later_index < later_height);
    }
}
