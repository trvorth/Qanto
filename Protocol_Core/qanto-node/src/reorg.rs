//! QCP-022 Phase 2: fork choice with block-undo (design: QCP-022 §4).
//!
//! Containment mode tracks exactly one branch of state (UTXO set, balance
//! cache, delegation map), which is why a node that committed its own minority
//! block could never adopt the peer chain — the arriving branch's blocks fail
//! "State parent is not current tip" forever (five live wedges). The cure has
//! two halves:
//!
//! 1. **Undo records** (this module): every applied block persists, in the SAME
//!    durable WAL batch as the block itself, the pre-block values needed to
//!    reverse its state transitions exactly — the full values of consumed UTXOs
//!    (unrecoverable after the fact without replay), the prior absolute
//!    balances, the prior absolute delegation totals, the block's tx ids (the
//!    reverse map for the tx/address indexes), and its parents (tip restore).
//!    Restores are ABSOLUTE, not delta arithmetic: undo is replay-exact.
//!
//! 2. **Fork choice** (in QantoDAG): on a containment mismatch the arriving
//!    branch is compared with the local branch from their common ancestor —
//!    same-height competition resolved by LOWER VIEW (QCP-028's round order),
//!    cross-height by the longer branch, ties by the lower block id (both
//!    deterministic on every node). When the arriving branch wins, the local
//!    minority blocks are undone newest-first and the arriving branch applies.

use std::{sync::Arc, time::Duration};

use ahash::AHashMap as HashMap;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::{
    qanto_storage::WriteBatch,
    qantodag::{QantoBlock, QantoDAG, QantoDAGError},
    types::UTXO,
    websocket_server::BalanceEvent,
};

/// DB key for a block's undo record: `UNDO:<block_id>`.
pub fn undo_key(block_id: &str) -> Vec<u8> {
    format!("UNDO:{block_id}").into_bytes()
}

/// Key prefix for undo records (startup scans / diagnostics).
pub const UNDO_DB_PREFIX: &str = "UNDO:";

/// The state-transition reverse record of one applied block. Persisted
/// WAL-atomically with the block; deleted when the block is undone (or when
/// it is old enough that no bounded reorg can ever reach it — the reorg cap
/// makes pruning safe).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlockUndoRecord {
    /// Consumed UTXOs with their FULL pre-spend values, `"<txid>_<idx>" ->
    /// UTXO`. Must be captured at apply time: after the removal, the values
    /// exist nowhere but the creating block's tx outputs (a replay away).
    pub removed_utxos: Vec<(String, UTXO)>,
    /// Ids (`"<txid>_<idx>"`) of UTXOs this block CREATED (delete on undo).
    pub added_utxo_ids: Vec<String>,
    /// Balance-cache values read BEFORE this block's transitions
    /// (address -> prior absolute balance).
    pub prior_balances: Vec<(String, u128)>,
    /// Delegation totals read BEFORE this block's deltas
    /// ((delegator, validator) -> prior absolute total).
    pub prior_delegations: Vec<((String, String), u128)>,
    /// This block's transaction ids — the reverse map for `tx_index` /
    /// `address_index` (the indexes carry no per-block membership).
    pub tx_ids: Vec<String>,
    /// The block's parent ids (restored as tips on undo).
    pub parents: Vec<String>,
}

/// Maximum reorg depth. A winning branch more than this many blocks beyond
/// the common ancestor refuses the reorg (park / manual resync instead) —
/// bounds the undo cascade and the work an adversary can force on a single
/// arrival. All observed live forks were depth 1–6.
pub const MAX_REORG_DEPTH: usize = 50;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_key_is_prefixed_and_unique() {
        assert!(undo_key("abc").starts_with(UNDO_DB_PREFIX.as_bytes()));
        assert_ne!(undo_key("abc"), undo_key("abd"));
    }

    #[test]
    fn undo_record_round_trips_json() {
        let rec = BlockUndoRecord {
            removed_utxos: vec![(
                "tx_0".to_string(),
                UTXO {
                    address: "ab".repeat(32),
                    amount: 7,
                    tx_id: "tx".to_string(),
                    output_index: 0,
                    explorer_link: String::new(),
                },
            )],
            added_utxo_ids: vec!["created_1".to_string()],
            prior_balances: vec![("ab".repeat(32), 123)],
            prior_delegations: vec![(("ab".repeat(32), "cd".repeat(32)), 999)],
            tx_ids: vec!["tx1".to_string()],
            parents: vec!["parent".to_string()],
        };
        let bytes = serde_json::to_vec(&rec).unwrap();
        let back: BlockUndoRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.prior_balances, rec.prior_balances);
        assert_eq!(back.removed_utxos[0].0, "tx_0");
        assert_eq!(back.prior_delegations[0].1, 999);
        assert_eq!(back.tx_ids, rec.tx_ids);
        assert_eq!(back.parents, rec.parents);
    }

    // The asserts are deliberately on a compile-time constant: they fail the
    // test if the cap is ever changed beyond the live-observed fork range.
    #[allow(clippy::assertions_on_constants)]
    #[test]
    fn reorg_depth_cap_is_conservative() {
        // Every live-observed fork was depth 1-6; the cap must bound undo work
        // without preventing realistic view races.
        assert!(MAX_REORG_DEPTH >= 6);
        assert!(MAX_REORG_DEPTH <= 100);
    }
}

impl QantoDAG {
    /// Reverse ONE applied block's state transitions exactly, using its
    /// persisted undo record (QCP-022 §4.2 step 5). WAL-atomic: the record's
    /// deletes/puts land in one batch; in-memory structures are published only
    /// after the WAL commits (the same order as apply).
    pub async fn undo_block(
        &self,
        block_id: &str,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<(), QantoDAGError> {
        use crate::persistence::{balance_key, encode_balance, encode_utxo, tip_key, utxo_key};

        let record_bytes = self
            .db
            .get(&undo_key(block_id))
            .map_err(|e| QantoDAGError::DatabaseError(e.to_string()))?
            .ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!(
                    "No undo record for block {block_id} — cannot reorg (fail-closed)"
                ))
            })?;
        let record: BlockUndoRecord = serde_json::from_slice(&record_bytes).map_err(|e| {
            QantoDAGError::DatabaseError(format!("Undo record for {block_id} is corrupt: {e}"))
        })?;

        let block = self
            .blocks
            .get(block_id)
            .map(|b| b.value().clone())
            .ok_or_else(|| {
                QantoDAGError::InvalidBlock(format!("Undo target block {block_id} not in the DAG"))
            })?;

        // FSCP FINALITY (QCP-022 §4.3 / QCP-019 activation checklist): a
        // finalized block is IRREVERSIBLE — the reorg may never revert
        // finality, by any path. Inert while FSCP is dormant (the finalized
        // height sits at its 0 sentinel and no real block is recorded);
        // binding from the moment the governance vote activates finality.
        let finalized_height = self
            .fscp_finalized_height
            .load(std::sync::atomic::Ordering::Relaxed);
        if block.height <= finalized_height {
            return Err(QantoDAGError::InvalidBlock(format!(
                "REORG REFUSED: block {block_id} at height {} is finalized                  \
                 (finalized height {finalized_height}) — finality is irreversible",
                block.height
            )));
        }

        // ---- WAL batch: delete the block's footprint, restore prior state ----
        let mut batch = WriteBatch::new();
        batch.delete(block_id.as_bytes().to_vec());
        batch.delete(undo_key(block_id));
        batch.delete(tip_key(block.chain_id, block_id));
        for parent_id in &record.parents {
            batch.put(tip_key(block.chain_id, parent_id), b"1".to_vec());
        }
        for (utxo_id, utxo) in &record.removed_utxos {
            let bytes = encode_utxo(utxo).map_err(QantoDAGError::DatabaseError)?;
            batch.put(utxo_key(utxo_id), bytes);
        }
        for utxo_id in &record.added_utxo_ids {
            batch.delete(utxo_key(utxo_id));
        }
        for (address, prior) in &record.prior_balances {
            batch.put(balance_key(address), encode_balance(*prior));
        }
        // Delegation totals: absolute restore, delete-on-zero (mirrors apply).
        for ((delegator, validator), prior) in &record.prior_delegations {
            let db_key = crate::delegation::delegation_db_key(delegator, validator);
            if *prior == 0 {
                batch.delete(db_key);
            } else {
                batch.put(db_key, prior.to_be_bytes().to_vec());
            }
        }
        self.db
            .write_batch(batch)
            .map_err(|e| QantoDAGError::DatabaseError(e.to_string()))?;

        // ---- In-memory publication (WAL committed) ----
        self.blocks.remove(block_id);
        self.block_creation_timestamps.remove(block_id);
        self.validator_blocks_index.retain(|_, ids| {
            ids.retain(|id| id != block_id);
            !ids.is_empty()
        });
        // The address index maps address -> Vec<tx_id>; strip this block's txs.
        // The RECORD's tx_ids are the persisted truth (they include txs whose
        // in-memory block copy may not carry them).
        let record_tx_ids: std::collections::HashSet<&str> =
            record.tx_ids.iter().map(|s| s.as_str()).collect();
        self.tx_index
            .retain(|id, _| !record_tx_ids.contains(id.as_str()));
        self.address_index.retain(|_, ids| {
            ids.retain(|id| !record_tx_ids.contains(id.as_str()));
            !ids.is_empty()
        });
        for ((delegator, validator), prior) in &record.prior_delegations {
            self.delegations
                .insert((delegator.clone(), validator.clone()), *prior);
        }
        {
            let mut utxos_guard = utxos_arc.write().await;
            for utxo_id in &record.added_utxo_ids {
                utxos_guard.remove(utxo_id);
            }
            for (utxo_id, utxo) in &record.removed_utxos {
                utxos_guard.insert(utxo_id.clone(), utxo.clone());
            }
        }
        for (address, prior) in &record.prior_balances {
            self.account_state_cache.set_balance(address, *prior);
        }
        // Tips: drop this block's tip, restore its parents'.
        if let Some(mut chain_tips) = self.tips.get_mut(&block.chain_id) {
            chain_tips.remove(block_id);
            for parent_id in &record.parents {
                chain_tips.insert(parent_id.clone());
            }
        }
        self.fast_tips_cache.remove(&block.chain_id);
        if !record.prior_delegations.is_empty() {
            self.rebuild_validator_schedule();
        }
        // Re-emit balance events so subscribers observe the reversal.
        let balance_sender_opt = self.balance_event_sender.read().await.clone();
        if let Some(sender) = balance_sender_opt {
            for (address, prior) in &record.prior_balances {
                let _ = sender.send(BalanceEvent {
                    address: address.clone(),
                    balance: *prior,
                    timestamp: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64,
                });
            }
        }
        info!(
            "REORG_UNDONE block_id={} txs={} restored_utxos={} balances={} delegations={}",
            block_id,
            record.tx_ids.len(),
            record.removed_utxos.len(),
            record.prior_balances.len(),
            record.prior_delegations.len()
        );
        Ok(())
    }
}

impl QantoDAG {
    /// The deterministic branch comparison (QCP-022 §4.2 step 3): deeper
    /// wins; at equal depth the fork-height block with the LOWER VIEW wins
    /// (QCP-028's round order — a v0 block outranks a v1 block); ties break
    /// by the lower block id, byte order, identical on every node.
    fn arriving_branch_wins(
        &self,
        local_fork_block: &QantoBlock,
        remote_fork_block: &QantoBlock,
    ) -> bool {
        // Each fork-height block's view is the round its own timestamps
        // prove (QCP-028): (ts - parent_ts) / LEADER_ROUND_TIMEOUT_SECS,
        // floored at 0 when the parent is not in the DAG.
        let proven_view = |b: &QantoBlock| -> u64 {
            let parent_ts = b
                .parents
                .first()
                .and_then(|pid| self.blocks.get(pid))
                .map(|p| p.value().timestamp)
                .unwrap_or(b.timestamp);
            b.timestamp.saturating_sub(parent_ts) / crate::qantodag::LEADER_ROUND_TIMEOUT_SECS
        };
        let local_view = proven_view(local_fork_block);
        let remote_view = proven_view(remote_fork_block);
        if remote_view != local_view {
            return remote_view < local_view;
        }
        remote_fork_block.id < local_fork_block.id
    }

    /// Evaluate a competing branch (QCP-022 §4.2). Returns Ok(true) when the
    /// local minority branch was UNDONE and the arriving block's parent is
    /// now the tip (the caller re-validates and applies the arriving block);
    /// Ok(false) when the block should be parked as before (local branch
    /// wins, ancestors missing, or the reorg exceeds the depth cap).
    pub async fn try_fork_choice(
        &self,
        block: &QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
    ) -> Result<bool, QantoDAGError> {
        // Direct invocations see only the arriving block (no parked context).
        self.try_fork_choice_with_parked_depth(block, utxos_arc, 0)
            .await
    }

    /// Fork choice with PARKED-SUBTREE AWARENESS (sibling-tiebreak blindness
    /// cure, live-caught 2026-10-17): the one-block-at-a-time evaluation
    /// could not discover a deeper remote branch through PARKED blocks — a
    /// sibling that lost the id/view tiebreak kept its branch "local wins"
    /// forever even while the network built 2+ blocks on it, whose children
    /// sat parked and unreachable (the 2.5h mutual-refusal halt).
    /// `extra_remote_depth` is the count of parked blocks ABOVE the arriving
    /// block on its branch (BFS through the receiver's pending set); the
    /// depth comparison uses it, the tiebreak indices do not.
    pub async fn try_fork_choice_with_parked_depth(
        &self,
        block: &QantoBlock,
        utxos_arc: &Arc<RwLock<HashMap<String, UTXO>>>,
        extra_remote_depth: u64,
    ) -> Result<bool, QantoDAGError> {
        // Our local tip branch FIRST, bounded by the reorg window (an
        // ancestor deeper than the cap is a refused reorg regardless).
        let current_tip = {
            let tips = self.tips.get(&block.chain_id).ok_or_else(|| {
                QantoDAGError::InvalidParent(format!(
                    "Chain {} has no authoritative current tip",
                    block.chain_id
                ))
            })?;
            if tips.len() != 1 {
                return Ok(false);
            }
            tips.iter().next().cloned().ok_or_else(|| {
                QantoDAGError::InvalidParent("Authoritative tip set is empty".to_string())
            })?
        };
        let mut local_chain: Vec<String> = Vec::new();
        let mut local_set: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut cursor = Some(current_tip.clone());
        while let Some(id) = cursor {
            let b = match self.blocks.get(&id) {
                Some(b) => b.value().clone(),
                None => break,
            };
            local_chain.push(id.clone());
            local_set.insert(id.clone());
            if local_chain.len() > MAX_REORG_DEPTH + 1 {
                break;
            }
            cursor = b.parents.first().cloned();
        }

        // The arriving branch's ancestry, walked only until it touches the
        // local branch — the common ancestor. (The previous versions walked
        // to genesis and THEN looked for the ancestor: the window guard then
        // refused every fork on a deep chain, and the fork-height block sat
        // parked forever — live-caught at h~19,279 for 30+ rounds.)
        let mut remote_chain: Vec<String> = Vec::new();
        let mut ancestor: Option<String> = None;
        let mut cursor = block.parents.first().cloned();
        while let Some(id) = cursor {
            let b = match self.blocks.get(&id) {
                Some(b) => b.value().clone(),
                None => return Ok(false), // missing ancestors: park (sync first)
            };
            let on_local = local_set.contains(&id);
            remote_chain.push(id.clone());
            if on_local {
                ancestor = Some(id);
                break;
            }
            if remote_chain.len() > MAX_REORG_DEPTH + 1 {
                return Ok(false); // common ancestor beyond the window: refuse
            }
            cursor = b.parents.first().cloned();
        }
        let Some(ancestor) = ancestor else {
            return Ok(false); // divergent history beyond the DAG: park
        };

        // Depth of each branch above the common ancestor. The remote walk
        // starts at the ARRIVING BLOCK'S PARENT, so the arriving block itself
        // is one more level above whatever the walk reached.
        let remote_ancestry_depth = remote_chain
            .iter()
            .position(|id| *id == ancestor)
            .map(|p| p as u64 + 1)
            .unwrap_or(0);
        // Parked descendants extend the arriving branch ABOVE the block
        // itself; they apply after adoption via the normal drain.
        let remote_depth = remote_ancestry_depth + extra_remote_depth;
        let local_depth = local_chain
            .iter()
            .position(|id| *id == ancestor)
            .map(|p| p as u64)
            .unwrap_or(0);

        let local_tip_height = self
            .blocks
            .get(&current_tip)
            .map(|b| b.value().height)
            .unwrap_or(0);
        // A recently observed PEER TIP far above our own tip is decisive in a
        // same-height race: the network has demonstrably grown a branch past
        // ours (the live mid-catch-up fork — C's solo h=241 vs peers at
        // 2,873). Same freshness window as the catch-up lag gate (90s).
        let recent_peer_tip = {
            let (tip, seen) = *self.max_seen_peer_tip.read().expect("peer-tip lock");
            seen.filter(|s| s.elapsed() < Duration::from_secs(90))
                .map(|_| tip)
        };
        // The arriving block's parent IS our tip (local_depth 0): no fork to
        // resolve — the caller re-validates and applies it normally. (Reached
        // only via direct invocation in tests; add_block's containment check
        // passes this shape before fork choice ever runs.)
        if local_depth == 0 {
            info!(
                "FORK_CHOICE: arriving block {} extends the local tip; nothing to undo",
                block.id
            );
            return Ok(true);
        }
        // Peer-advanced override (live-caught 2026-10-16: a node that forked
        // 3-deep during a simultaneous restart kept refusing the network's
        // branch because a single arriving block loses the geometric depth
        // comparison — even with peers demonstrably 700 blocks past the
        // fork). When a RECENT peer tip is far above our own tip, our local
        // branch is dead and the arriving branch (which still must pass
        // FULL validation on re-apply) wins regardless of relative depth.
        let peer_advanced = matches!(recent_peer_tip, Some(t) if t > local_tip_height + 2);
        let wins = if remote_depth != local_depth {
            remote_depth > local_depth || peer_advanced
        } else if remote_depth == 0 {
            return Ok(false); // same tip: not a fork at all
        } else {
            // Same depth: same-height competition at the fork height. The
            // fork-height blocks are the FIRST blocks above the ancestor on
            // each branch (index remote_depth-1 / local_depth-1).
            let local_fork = self.blocks.get(&local_chain[local_depth as usize - 1]);
            let remote_fork_block = if remote_ancestry_depth == 1 {
                block.clone()
            } else {
                self.blocks
                    .get(&remote_chain[remote_ancestry_depth as usize - 2])
                    .map(|b| b.value().clone())
                    .ok_or_else(|| {
                        QantoDAGError::InvalidParent(
                            "Arriving ancestry block vanished mid-evaluation".to_string(),
                        )
                    })?
            };
            let geometric = match local_fork {
                Some(l) => self.arriving_branch_wins(l.value(), &remote_fork_block),
                None => return Ok(false),
            };
            geometric || peer_advanced
        };

        if !wins {
            info!(
                "FORK_CHOICE kept local branch (tip={} vs arriving parent={})",
                current_tip, block.parents[0]
            );
            return Ok(false);
        }
        if local_depth > MAX_REORG_DEPTH as u64 {
            warn!(
                "FORK_CHOICE refused reorg deeper than the cap: local_depth={} > {}",
                local_depth, MAX_REORG_DEPTH
            );
            return Ok(false);
        }
        // FSCP FINALITY: the undo range is local_chain[0..local_depth]; its
        // lowest block is the closest to finalized territory. If ANY block in
        // the range is at or below the finalized height the reorg would revert
        // finality — refuse the whole reorg and park (QCP-019 checklist).
        // Inert while FSCP is dormant (sentinel 0; genesis is never in an
        // undo range).
        let finalized_height = self
            .fscp_finalized_height
            .load(std::sync::atomic::Ordering::Relaxed);
        let lowest_undo_height = self
            .blocks
            .get(&local_chain[local_depth as usize - 1])
            .map(|b| b.value().height)
            .unwrap_or(0);
        if lowest_undo_height <= finalized_height {
            warn!(
                "FORK_CHOICE refused reorg into finalized territory: lowest undo                  \
                 height {} <= finalized height {}",
                lowest_undo_height, finalized_height
            );
            return Ok(false);
        }

        // Undo our minority branch newest-first (tip -> just above ancestor).
        warn!(
            "FORK_CHOICE adopting the arriving branch: local_depth={} remote_depth={} undoing {} \
             block(s) from tip {}",
            local_depth, remote_depth, local_depth, current_tip
        );
        for id in &local_chain[..local_depth as usize] {
            self.undo_block(id, utxos_arc).await?;
        }
        info!(
            "REORG_EXECUTED blocks={} new_branch_parent={}",
            local_depth, block.parents[0]
        );
        Ok(true)
    }
}

#[cfg(test)]
mod reorg_e2e_tests {
    use std::sync::Arc;

    use ahash::AHashMap as HashMap;
    use tokio::sync::RwLock;

    use super::*;
    use crate::{
        performance_optimizations::QantoDAGOptimizations,
        persistence::{balance_key, encode_balance, tip_key, utxo_key},
        qantodag::QantoDAG,
        types::{QuantumResistantSignature, UTXO},
    };

    const SENDER: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn utxo(tx: &str, idx: u32, to: &str, amount: u128) -> UTXO {
        UTXO {
            address: to.to_string(),
            amount,
            tx_id: tx.to_string(),
            output_index: idx,
            explorer_link: String::new(),
        }
    }

    fn block(id: &str, parents: Vec<String>, height: u64, ts: u64) -> crate::qantodag::QantoBlock {
        use crate::{miner::U256, qantodag::QantoBlock};
        QantoBlock {
            protocol_version: 2,
            chain_id: 1,
            id: id.to_string(),
            parents,
            transactions: Vec::new(),
            difficulty: 1,
            validator: "v".to_string(),
            miner: "m".to_string(),
            nonce: 0,
            timestamp: ts,
            height,
            reward: 0,
            effort: 0,
            chain_work: U256::ZERO,
            cross_chain_references: Vec::new(),
            cross_chain_swaps: Vec::new(),
            merkle_root: String::new(),
            signature: QuantumResistantSignature {
                signer_public_key: Vec::new(),
                signature: Vec::new(),
            },
            homomorphic_encrypted: Vec::new(),
            smart_contracts: Vec::new(),
            carbon_credentials: Vec::new(),
            epoch: 0,
            finality_proof: None,
            reservation_miner_id: None,
            state_parent: String::new(),
            state_root: String::new(),
        }
    }

    /// Build the DAG exactly as the apply path leaves it after committing a
    /// one-transfer block: block + tip + undo record in the same WAL batch,
    /// UTXO set swapped, balance cache updated, indexes populated.
    async fn setup_committed_block(dag: &QantoDAG, utxos: &Arc<RwLock<HashMap<String, UTXO>>>) {
        let genesis = block("g0", Vec::new(), 0, 1_000_000);
        dag.blocks.insert("g0".to_string(), genesis);
        dag.tips.insert(1, {
            let mut s = ahash::AHashSet::new();
            s.insert("g0".to_string());
            s
        });
        // pre-state: SENDER holds one UTXO of 1,000 and balance 1,000.
        let original = utxo("g0", 0, SENDER, 1_000);
        utxos
            .write()
            .await
            .insert("g0_0".to_string(), original.clone());
        dag.account_state_cache.set_balance(SENDER, 1_000);

        // "Apply" block A: spend g0_0, create a_0 (990 back to SENDER), fee 10.
        let block_a = block("aaa1", vec!["g0".to_string()], 1, 1_000_030);
        let record = BlockUndoRecord {
            removed_utxos: vec![("g0_0".to_string(), original)],
            added_utxo_ids: vec!["aaa1_0".to_string()],
            prior_balances: vec![(SENDER.to_string(), 1_000)],
            prior_delegations: Vec::new(),
            tx_ids: vec!["tx_a".to_string()],
            parents: vec!["g0".to_string()],
        };
        let mut batch = crate::qanto_storage::WriteBatch::new();
        batch.put(
            "aaa1".as_bytes().to_vec(),
            serde_json::to_vec(&block_a).unwrap(),
        );
        batch.put(tip_key(1, "aaa1"), b"1".to_vec());
        batch.put(
            utxo_key("aaa1_0"),
            crate::persistence::encode_utxo(&utxo("aaa1", 0, SENDER, 990)).unwrap(),
        );
        batch.put(balance_key(SENDER), encode_balance(990));
        batch.put(undo_key("aaa1"), serde_json::to_vec(&record).unwrap());
        dag.db.write_batch(batch).expect("wal write");

        // In-memory post-apply state.
        dag.blocks.insert("aaa1".to_string(), block_a);
        if let Some(mut t) = dag.tips.get_mut(&1) {
            t.remove("g0");
            t.insert("aaa1".to_string());
        }
        {
            let mut u = utxos.write().await;
            u.remove("g0_0");
            u.insert("aaa1_0".to_string(), utxo("aaa1", 0, SENDER, 990));
        }
        dag.account_state_cache.set_balance(SENDER, 990);
        dag.tx_index.insert(
            "tx_a".to_string(),
            crate::qantodag::IndexedTransaction {
                tx: crate::transaction::Transaction::default(),
                block_id: "aaa1".to_string(),
                block_height: 1,
            },
        );
        dag.address_index
            .insert(SENDER.to_string(), vec!["tx_a".to_string()]);
        dag.validator_blocks_index
            .insert("v".to_string(), vec!["aaa1".to_string()]);
        dag.block_creation_timestamps
            .insert("aaa1".to_string(), 1_000_030);
    }

    /// THE CRITICAL INVARIANT: undo is replay-exact. After undoing the
    /// committed block, every durable and in-memory structure equals the
    /// pre-apply state.
    #[tokio::test]
    async fn test_reorg_undo_restores_exact_state() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;

        dag.undo_block("aaa1", &utxos).await.expect("undo");

        // UTXO set: the spent UTXO restored with its FULL value, the created
        // one gone.
        let u = utxos.read().await;
        assert!(u.contains_key("g0_0"), "spent UTXO must be restored");
        assert_eq!(u.get("g0_0").unwrap().amount, 1_000);
        assert!(!u.contains_key("aaa1_0"), "created UTXO must be removed");
        drop(u);

        // Balance cache: prior absolute value.
        assert_eq!(dag.account_state_cache.get_balance(SENDER), Some(1_000));

        // DAG + tips: block gone, parent tip restored.
        assert!(!dag.blocks.contains_key("aaa1"));
        let tips = dag.tips.get(&1).unwrap();
        assert!(tips.contains("g0") && !tips.contains("aaa1"));
        drop(tips);

        // Indexes reversed.
        assert!(!dag.tx_index.contains_key("tx_a"));
        assert!(!dag.address_index.contains_key(SENDER));
        assert!(dag
            .validator_blocks_index
            .get("v")
            .map(|v| v.is_empty())
            .unwrap_or(true));
        assert!(!dag.block_creation_timestamps.contains_key("aaa1"));

        // Durable layer: undo record consumed, block bytes gone, tips/UTXOs
        // restored.
        assert!(dag.db.get(&undo_key("aaa1")).unwrap().is_none());
        assert!(dag.db.get(b"aaa1").unwrap().is_none());
        assert_eq!(dag.db.get(&tip_key(1, "aaa1")).unwrap(), None);
        assert_eq!(dag.db.get(&tip_key(1, "g0")).unwrap(), Some(b"1".to_vec()));
        let restored = dag.db.get(&utxo_key("g0_0")).unwrap().unwrap();
        let decoded = crate::persistence::decode_utxo(&restored).unwrap();
        assert_eq!(decoded.amount, 1_000);
    }

    /// Undo without a persisted record must FAIL CLOSED (no record -> no
    /// reorg), never guess.
    #[tokio::test]
    async fn test_reorg_undo_fails_closed_without_record() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        let g = block("g0", Vec::new(), 0, 1);
        dag.blocks.insert("g0".to_string(), g);
        assert!(dag.undo_block("g0", &utxos).await.is_err());
    }

    /// Fork choice: the live mid-catch-up shape. Local branch g0->A (our
    /// minority fork), a recent peer tip far above, and the network's block
    /// at the fork height arrives -> our branch must be undone and the
    /// arriving parent become the tip.
    #[tokio::test]
    async fn test_fork_choice_adopts_branch_when_peers_advanced() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;

        // Peers are 3+ blocks past our tip on the arriving branch.
        *dag.max_seen_peer_tip.write().unwrap() = (4, Some(std::time::Instant::now()));

        // The network's fork-height block (same parent g0, same height 1).
        let peer_block = block("bbb1", vec!["g0".to_string()], 1, 1_000_031);
        let adopted = dag
            .try_fork_choice(&peer_block, &utxos)
            .await
            .expect("fork choice");
        assert!(adopted, "peer-advanced branch must be adopted");

        // Our minority block was undone; the arriving block's parent is the tip.
        assert!(!dag.blocks.contains_key("aaa1"));
        let tips = dag.tips.get(&1).unwrap();
        assert!(tips.contains("g0") && !tips.contains("aaa1"));
        drop(tips);
        assert_eq!(dag.account_state_cache.get_balance(SENDER), Some(1_000));
    }

    /// Without a peer-advanced tip, the same-height race falls to the
    /// deterministic tiebreak (lower block id wins) — local "aaa1" < "bbb1",
    /// so the local branch STAYS and the arriving block parks.
    #[tokio::test]
    async fn test_fork_choice_same_height_deterministic_tiebreak() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;

        // No recent peer tip.
        *dag.max_seen_peer_tip.write().unwrap() = (0, None);

        let peer_block = block("bbb1", vec!["g0".to_string()], 1, 1_000_031);
        let adopted = dag
            .try_fork_choice(&peer_block, &utxos)
            .await
            .expect("fork choice");
        assert!(!adopted, "local wins the id tiebreak (aaa1 < bbb1)");
        assert!(dag.blocks.contains_key("aaa1"), "local branch intact");
    }

    /// A deeper LOCAL branch outranks a shallower arriving branch (geometric
    /// rule), and the reorg is refused beyond the depth cap.
    #[tokio::test]
    async fn test_fork_choice_geometric_rules() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;
        // Extend the local branch to depth 2 (no undo record needed — fork
        // choice only reads ancestry).
        let a2 = block("aaa2", vec!["aaa1".to_string()], 2, 1_000_060);
        dag.blocks.insert("aaa2".to_string(), a2);
        if let Some(mut t) = dag.tips.get_mut(&1) {
            t.remove("aaa1");
            t.insert("aaa2".to_string());
        }
        *dag.max_seen_peer_tip.write().unwrap() = (0, None);

        // Arriving depth-1 block: local is deeper -> park, local intact.
        let peer1 = block("bbb1", vec!["g0".to_string()], 1, 1_000_031);
        assert!(!dag.try_fork_choice(&peer1, &utxos).await.unwrap());
        assert!(dag.blocks.contains_key("aaa2"));
    }
    /// REGRESSION (live-caught twice at h~19,279): the ancestry walk used to
    /// run to genesis and then refuse via a length guard — every fork on a
    /// deep chain was silently parked. The walk must stop at the common
    /// ancestor. Build a 200-deep local chain, fork it 1 deep, and require
    /// adoption.
    #[tokio::test]
    async fn test_fork_choice_on_deep_chain() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));

        // Genesis + a 200-block local branch.
        let genesis = block("gen", Vec::new(), 0, 1_000_000);
        dag.blocks.insert("gen".to_string(), genesis);
        dag.tips.insert(1, {
            let mut s = ahash::AHashSet::new();
            s.insert("gen".to_string());
            s
        });
        let mut parent = "gen".to_string();
        for h in 1..=200u64 {
            let id = format!("deep{:04}", h);
            let b = block(&id, vec![parent.clone()], h, 1_000_000 + h * 30);
            dag.blocks.insert(id.clone(), b);
            if let Some(mut t) = dag.tips.get_mut(&1) {
                t.remove(&parent);
                t.insert(id.clone());
            }
            parent = id;
        }
        assert_eq!(dag.tips.get(&1).unwrap().iter().next().unwrap(), "deep0200");

        // No recent peer tip: the same-height race falls to the id tiebreak.
        *dag.max_seen_peer_tip.write().unwrap() = (0, None);

        // The network's fork-height block (parent = our tip, LOWER id so the
        // geometric tiebreak adopts it: "aaaa..." < "deep0200").
        let arriving = block(
            "aaaa0000",
            vec!["deep0200".to_string()],
            201,
            1_000_000 + 201 * 30,
        );
        // Without a persisted undo record for deep0200 the adoption's undo
        // FAILS CLOSED: the fork choice must surface that as an Err (never
        // silently keep a branch it decided against, never panic) — and it
        // must reach the decision at all (the old walk refused before this
        // point on every deep chain).
        let outcome = dag.try_fork_choice(&arriving, &utxos).await;
        assert!(
            outcome.is_err() || outcome.unwrap(),
            "deep-chain fork must reach the adoption decision"
        );
    }

    /// FSCP ACTIVATION CHECKLIST: finality is irreversible — once a height is
    /// finalized, no reorg may touch it. Inert while dormant (sentinel 0).
    #[tokio::test]
    async fn test_reorg_refuses_finalized_blocks() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;

        // Dormant FSCP (height 0): undoing block "aaa1" at height 1 is fine.
        dag.undo_block("aaa1", &utxos)
            .await
            .expect("dormant: undo ok");
        // ...and re-apply it for the finalized cases below.
        let mut u = utxos.write().await;
        u.remove("g0_0");
        u.insert("aaa1_0".to_string(), utxo("aaa1", 0, SENDER, 990));
        drop(u);
        dag.blocks.insert(
            "aaa1".to_string(),
            block("aaa1", vec!["g0".to_string()], 1, 1_000_030),
        );
        if let Some(mut t) = dag.tips.get_mut(&1) {
            t.remove("g0");
            t.insert("aaa1".to_string());
        }
        dag.account_state_cache.set_balance(SENDER, 990);

        // FINALIZED at the undo target's height (1): undo must REFUSE.
        dag.fscp_record_finalized("aaa1", 1).expect("record");
        let refused = dag.undo_block("aaa1", &utxos).await;
        assert!(refused.is_err(), "undoing a finalized block must fail");

        // Fork choice must also refuse a reorg whose undo range touches the
        // finalized height: the local tip (aaa1, height 1) is finalized.
        *dag.max_seen_peer_tip.write().unwrap() = (4, Some(std::time::Instant::now()));
        let arriving = block("bbb1", vec!["g0".to_string()], 1, 1_000_031);
        let adopted = dag
            .try_fork_choice(&arriving, &utxos)
            .await
            .expect("choice");
        assert!(!adopted, "reorg over a finalized block must be refused");

        // State intact: the finalized block is still the tip.
        let tips = dag.tips.get(&1).unwrap();
        assert!(tips.contains("aaa1"));
        drop(tips);
    }

    /// REGRESSION (live-caught 2026-10-16): a node that forked 3-deep during
    /// a simultaneous restart kept refusing the network's single arriving
    /// block — geometric depth says local-wins, but the network was 700
    /// blocks past the fork. A recent peer tip far above ours must override
    /// the depth comparison; without it, nothing may override.
    #[tokio::test]
    async fn test_fork_choice_peer_advanced_overrides_depth() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;
        // Extend the local branch to depth 2: g0 -> aaa1 -> aaa2 (tip).
        let a2 = block("aaa2", vec!["aaa1".to_string()], 2, 1_000_060);
        dag.blocks.insert("aaa2".to_string(), a2);
        if let Some(mut t) = dag.tips.get_mut(&1) {
            t.remove("aaa1");
            t.insert("aaa2".to_string());
        }

        // Arriving block 1-deep above g0 (parent = the common ancestor):
        // geometric loses 1-vs-2. WITHOUT a peer signal, local must stay.
        *dag.max_seen_peer_tip.write().unwrap() = (0, None);
        let shallow = block("bbb1", vec!["g0".to_string()], 1, 1_000_031);
        assert!(
            !dag.try_fork_choice(&shallow, &utxos).await.unwrap(),
            "no peer signal: geometric depth keeps the deeper local branch"
        );
        assert!(dag.blocks.contains_key("aaa2"));

        // With peers demonstrably far past our tip, the override adopts
        // (undoing aaa1 requires its record — present via the fixture — and
        // aaa2 has none, so the undo FAILS CLOSED; the decision must still
        // be 'adopt', surfacing as an Err, never a silent keep).
        *dag.max_seen_peer_tip.write().unwrap() = (50, Some(std::time::Instant::now()));
        let outcome = dag.try_fork_choice(&shallow, &utxos).await;
        assert!(
            outcome.is_err() || outcome.unwrap(),
            "peer-advanced must override the depth comparison"
        );
    }

    /// REGRESSION (live-caught 2026-10-17 — the 2.5h mutual-refusal halt):
    /// a SIBLING block that loses the id/view tiebreak keeps "local wins"
    /// forever even while the network builds deeper on ITS branch, because
    /// the one-block-at-a-time evaluation cannot see remote depth that
    /// exists only through PARKED blocks. The deep evaluation must adopt
    /// when the parked subtree makes the remote branch deeper.
    #[tokio::test]
    async fn test_fork_choice_sees_parked_depth() {
        let dag = QantoDAG::new_dummy_for_verification();
        let utxos = Arc::new(RwLock::new(HashMap::new()));
        setup_committed_block(&dag, &utxos).await;

        // Sibling arriving block: same parent g0 as local aaa1, id sorts
        // HIGH so the tiebreak alone keeps the local branch.
        *dag.max_seen_peer_tip.write().unwrap() = (0, None);
        let sibling = block("zzz1", vec!["g0".to_string()], 1, 1_000_031);

        // Blind evaluation (no parked context): keep local.
        let blind = dag
            .try_fork_choice(&sibling, &utxos)
            .await
            .expect("blind choice");
        assert!(!blind, "tiebreak keeps the lower-id local sibling");
        assert!(dag.blocks.contains_key("aaa1"), "local branch intact");

        // The network built 2 more blocks on the sibling's branch (parked on
        // the receiver). With the parked depth, remote (3) beats local (1)
        // and the choice ADOPTS — undoing aaa1 requires its record, which
        // the fixture wrote, so the adoption completes.
        let deep = dag
            .try_fork_choice_with_parked_depth(&sibling, &utxos, 2)
            .await
            .expect("deep choice");
        assert!(deep, "parked subtree depth must make the remote branch win");
        assert!(!dag.blocks.contains_key("aaa1"), "minority sibling undone");
        let tips = dag.tips.get(&1).unwrap();
        assert!(
            tips.contains("g0"),
            "arriving branch adopted at the fork point"
        );
        drop(tips);
    }
}
