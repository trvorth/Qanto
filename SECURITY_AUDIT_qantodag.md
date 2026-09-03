# Security & Correctness Audit: `qantodag.rs`

**Scope**: `Protocol_Core/qanto-node/src/qantodag.rs` (7682 lines)
**Audit type**: Read-only, no code modifications
**Date**: 2026-09-03
**Build status**: 0 errors, 335 tests pass (verified by parent)

---

## Executive Summary

The state machine is **well-defended** at the consensus boundary (PoW, signatures, Merkle root, validator binding, chain-id commitment). The previous fixes F-001…F-017 successfully closed the backdoor, DoS, and broadcast-cap paths. **No P0 issues were uncovered that would allow a remote attacker to forge blocks, mint unbacked QAN, or split the chain** under the current V2 containment regime.

The findings below are **defense-in-depth** issues: silent consensus-affecting `unwrap_or`/`unwrap_or_default` fallbacks that mask malformed input, a candidate-block creation path that defaults to genesis difficulty (causing valid blocks to be rejected unless an override is supplied), a missing race-condition guard around bridge-claim dedup, integer-overflow hazards on `as u64` truncations of `u128` totals used in metrics, and a few remaining `unwrap`/`expect` calls on test/diagnostic paths. None are exploitable in isolation, but each deserves hardening before mainnet.

Severity tally: 0× P0 · 3× P1 · 8× P2 · 6× P3.

---

## P1 — High-severity findings

### F-018 (P1) — `is_valid_block` consumes `parent_block_id` from V2 PoW via silent-zero fallback
**Where**: `is_valid_block_v2`, lines 4027-4050 (`/Users/cps/qanto/.worktrees/subagent-sa-0-d96185a6/Protocol_Core/qanto-node/src/qantodag.rs`)

```rust
let parent_block_id = if block.parents.is_empty() {
    BlockIdV2::from_bytes([0u8; 32])
} else {
    BlockIdV2::from_bytes(
        hex::decode(&block.parents[0])
            .unwrap_or_else(|_| vec![0u8; 32])
            .try_into()
            .unwrap_or([0u8; 32]),
    )
};
```

`is_valid_block_v2` derives `parent_block_id` and `state_parent_block_id` for V2 PoW from `block.parents[0]` / `block.state_parent` and feeds them straight into `block_core_v2`. **If `block.parents[0]` is malformed (not 64-char hex or wrong length), both `unwrap_or_else` and `try_into().unwrap_or` silently fall back to `[0u8; 32]`.** That zero hash is then committed by the canonical block-core record and affects `block_core_hash`, hence `qanhash_v2`, hence the PoW check. The attacker only has to supply a 33-byte parent to make every other node compute a different PoW over the same input — at minimum a **chain split on the V2 path**.

The same pattern repeats for `state_parent_block_id` at lines 4041-4050.

- **Fix**: `bail!` with `InvalidBlock` when `hex::decode` fails or `try_into` cannot produce a 32-byte array. Use the same `BlockIdV2::from_hex(...)` helper (or equivalent) that the producer uses; do not silently coerce.
- **Confidence**: CONFIRMED
- **Note**: The V1 path (`is_valid_block`) is unaffected because it pulls `parents[0]` directly from the in-memory `self.blocks` map, where malformed IDs never survive `serde_json` decode.

---

### F-019 (P1) — `create_candidate_block` defaults to `GENESIS_DIFFICULTY` when no override is supplied, mismatching `is_valid_block`
**Where**: `create_candidate_block`, line 3218

```rust
let current_difficulty = difficulty_override.unwrap_or(GENESIS_DIFFICULTY as u64);
```

`is_valid_block` (line 3388) validates `block.difficulty as u128 == get_required_difficulty(&state, block.height)`. For any height ≥ `SLOW_START_INTERVAL` the required value is `state.current_difficulty`, which diverges from `GENESIS_DIFFICULTY` after the first retarget. Without an explicit `difficulty_override`, every candidate this function builds is constructed with the wrong difficulty and rejected on validation. The fallback cannot even reach consensus.

This is the **primary reason** all three callers in `decoupled_producer.rs` pass `None` for `difficulty_override` (lines 278, 362, 1080) — the only way blocks actually become valid is if the override is supplied externally, but `adaptive_mining.rs` is the only call site that does so. Other call sites silently produce rejected blocks.

- **Fix**: replace the fallback with `self.difficulty_state.read().await.current_difficulty as u64` (or call the existing `self.get_current_difficulty().await`). Drop the `difficulty_override` parameter or restrict it to the testnet-only slow-start window.
- **Confidence**: CONFIRMED
- **Severity rationale**: P1 because it is a deterministic loss-of-liveness for any miner not running `adaptive_mining`, and the user mandate calls out missing validation in `is_valid_block`/`create_candidate_block`. It does not reach P0 because consensus still rejects the block.

---

### F-020 (P1) — `process_bridge_claim` is not under `consensus_lock`; check-then-insert is racy
**Where**: `process_bridge_claim`, lines 4887-5028

```rust
if self.processed_bridge_claims.contains_key(&claim_key) {        // line 4887
    return Err(...);
}
// ... quorum checks, merkle/proof checks ...
self.processed_bridge_claims.insert(claim_key.clone(), true);      // line 5028
```

Between the `contains_key` check (line 4887) and the `insert` (line 5028), two concurrent calls for the same `claim_key` (e.g., from two parallel block-application threads or two competing parallel-validated blocks) **both pass the dedup check and both mint**. Worse, the quorum check (`total_claimed + amount <= total_locked`) at lines 4897-4901 is also outside the lock, so two parallel claims can both observe the pre-increment `total_claimed`, both pass the capacity check, and both mint. Bridge proofs are post-quantum-signed, so an attacker cannot trivially forge one, but **a legitimate relayer broadcasting the same claim twice in two different blocks within the consensus window** would mint twice. The `consensus_lock` mutex at line 1282 is held in `add_block` but **not** around `process_bridge_claim`.

- **Fix**: wrap `process_bridge_claim` body in `self.consensus_lock.lock().await`, or move claim-state mutation into the `add_block` path so the existing lock covers it.
- **Confidence**: CONFIRMED (read of `process_bridge_claim` vs `consensus_lock` scope; `BRIDGE_PROOF_VERIFIER_AVAILABLE = false` makes this currently unreachable on mainnet, but the path is reachable on testnet/dev and the gate is a single constant flip).
- **Severity rationale**: P1 because (a) the user mandate requires no validation bypasses and (b) the comment at line 91-92 indicates bridge is "to stay disabled until…" — i.e., this code is expected to be activated. Now is the time to harden it.

---

## P2 — Medium-severity findings

### F-021 (P2) — `pq_verify(...).unwrap_or_default()` swallows verification errors as `false`
**Where**: `verify_signature_v1`, line 1167

```rust
Ok(pq_verify(&pk, &data_to_verify, &sig).unwrap_or_default())
```

`pq_verify` returns `Result<bool, PQError>`. `unwrap_or_default()` returns `false` on `Err`. The conservative outcome (reject) is preserved, so this is **not a forge vector**. The problem is **observability**: a malformed public key, deserialization failure, or library-internal error is collapsed to "signature invalid" with no telemetry. On a multi-node network this makes it impossible to distinguish "real invalid sig" from "node bug" — both look the same to operators. If a future change wraps `pq_verify` in something that can panic on certain malformed inputs, this `.unwrap_or_default()` is on a `bool` default and would not panic, but it does mask the panic-recovery path.

- **Fix**: `pq_verify(...).map_err(QantoDAGError::QuantumSignature)?` — propagate the error so callers and operators can see why.
- **Confidence**: SUPPORTED

### F-022 (P2) — `bind_test_signer` (`#[cfg(test)]`) uses `total_reward = reward.saturating_add(base_subsidy)` to recompute coinbase
**Where**: lines 1052-1053

```rust
let base_subsidy = crate::QANTO_SCALE * 100;
let total_reward = reward.saturating_add(base_subsidy);
```

This is test-only (`#[cfg(test)]` at line 1027), but it **bakes the production subsidy rule into a test helper**. If the rule ever changes (and the comments at lines 3230-3232 indicate it's actively being tuned), this test helper will diverge and tests that round-trip through `bind_test_signer` will produce blocks the production validator would reject for reward mismatch.

- **Fix**: read `base_subsidy` from `self.saga.economy.epoch_rules` (the same path used at lines 3233-3240) so the test helper tracks the live rule.
- **Confidence**: PLAUSIBLE (the divergence is latent today; will manifest the first time subsidy is re-tuned)

### F-023 (P2) — Inconsistent subsidy rule between `is_valid_block` and `is_valid_block_v2`
**Where**: `is_valid_block` line 3642 (`expected_reward_total = total_fees.saturating_add(base_subsidy)`) vs `is_valid_block_v2` line 4192 (`expected_reward_total = total_fees;`)

The two validation paths enforce **different reward formulas**:
- V1 expects `fees + base_subsidy` (subsidy of ~100 QAN).
- V2 expects `fees` only (no subsidy).

The container at line 3314 (`if num_chains_val != 1 || chain_id_val != 0`) means V2 is the only path live in production. But the V1 path is still active in any code path that routes through `is_valid_block` directly (e.g., `process_blocks_optimized` at line 5994, `validate_blocks_parallel` at line 5416, `aggregate_blocks` at line 5163, the `BlockProposer` path in `block_producer.rs`, and the `validate_block_fast`+`is_valid_block` combined paths).

A block built by `create_candidate_block` (which uses the V1-style fee+subsidy rule at line 3241) routed through `is_valid_block_v2` would be rejected with `RewardMismatch`. The reverse — a block with `reward == total_fees` routed through `is_valid_block` — would also be rejected. **Today only one path runs, so it doesn't manifest.** Cross-validation paths in `validate_and_apply_blocks_parallel` (`is_valid_block` only) and `is_valid_block_v2` callers can diverge as soon as a migration is staged.

- **Fix**: pick one canonical rule and apply it in both paths; add a `BlockProposer::v2_only()` flag or guard the V1 path with a feature flag.
- **Confidence**: CONFIRMED

### F-024 (P2) — `bincode::serialize(tx).unwrap_or_default()` for transaction body hash in V2 PoW
**Where**: `is_valid_block_v2`, line 3951

```rust
let tx_bytes = bincode::serialize(tx).unwrap_or_default();
let body_hash = hash_v2(DomainV2::TxBody, block.chain_id, ..., &tx_bytes);
```

If `bincode::serialize` fails for any reason (recursion limit, type that can't be encoded), the function silently hashes an empty byte string. Every valid transaction in the block gets a deterministic body hash from its actual bytes; a single non-serializable transaction would get the all-zeros body hash, and **two transactions that happened to share the all-zero body hash would collide on `tx_ids`** → break Merkle uniqueness → silently allow a block that the producer and validator disagree on.

The risk is bounded because `is_valid_block` (V1) has already passed a `compute_merkle_root` check at line 3441 that recomputes from `tx.id`, and tx IDs are derived from hash of `qanto_hash(tx.id.as_bytes())` — but **the V2 path recomputes Merkle from `tx_bytes` via `bincode::serialize`, not from `tx.id`**. The two Merkle trees can diverge.

- **Fix**: `let tx_bytes = bincode::serialize(tx).map_err(|e| QantoDAGError::InvalidBlock(format!("Transaction serialization failed at index {i}: {e}")))?;`
- **Confidence**: SUPPORTED

### F-025 (P2) — `cross_chain_references` validation is performed *after* `validate_consensus_surface` rejects them
**Where**: `validate_consensus_surface` lines 917-928 reject any non-empty `cross_chain_references`; `is_valid_block` lines 3572-3580 then re-check `self.blocks.contains_key(ref_block_id)`.

The redundant check is dead code that adds latency and creates the impression that cross-chain refs are validated. **More importantly**, the `cross_chain_references` content is excluded from the canonical V2 serialization (`serialize_block_core` at lines 818-835 still includes them) — wait, re-reading: it **does** include them in field 14. So the field is in the signed payload and `validate_consensus_surface` correctly rejects the entire block if any reference is set. The redundancy at 3572-3580 is harmless but misleading.

- **Fix**: remove the now-dead `cross_chain_references` validation at lines 3572-3580 in `is_valid_block`, or document that `validate_consensus_surface` is the gate.
- **Confidence**: SUPPORTED

### F-026 (P2) — `epoch += 1` in `run_periodic_maintenance` is not under any lock
**Where**: line 5270

```rust
let current_epoch = self.current_epoch.fetch_add(1, Ordering::SeqCst) + 1;
```

If two tasks call `run_periodic_maintenance` concurrently (e.g., from the loop runtime and the test harness), they both bump `current_epoch` and both call `process_epoch_evolution`. `process_epoch_evolution` reads `current_epoch` from outside the lock at lines 4597, 4746, 4797, 5105. The atomic `fetch_add` is correct, but **the SAGA side-effects of running evolution twice for the same epoch can double-mutate SAGA state**.

- **Fix**: gate `run_periodic_maintenance` body behind `self.consensus_lock.lock().await`, or use a `tokio::sync::Mutex` dedicated to maintenance.
- **Confidence**: PLAUSIBLE (depends on call-site patterns; `loop_runtime.rs` may already serialize)

### F-027 (P2) — `current_tip.value().len() as u64` truncation silently when `len() > u64::MAX`
**Where**: line 2647

`u64::try_from(usize)` would refuse truncation. In practice no chain has 2^64 tips, but `as u64` is the kind of cast that lives forever in audit reports. `len()` of a `DashMap<u32, HashSet<String>>` is bounded by the chain's lifetime, so the practical risk is zero, but the **same pattern appears at lines 1946 (`as u128`), 1957/1963 (`as u64`), 2647 (`as u64`), 2649 (hardcoded `1` to compensate for `None`), 2728/2958/3364 (`as u64` for `transactions.len()`), and 5390/5393/5642 (`as u64` for `queue_size`)**. The u128 truncation at 1946 (`total_txs * Q_SCALE / blocks.len()`) is benign because `total_txs * Q_SCALE` overflows u128 well before `blocks.len()` approaches u128::MAX.

- **Fix**: replace `len() as u64` with `u64::try_from(len).unwrap_or(u64::MAX)` for metrics paths, and saturating arithmetic where the result feeds into a downstream invariant.
- **Confidence**: SUPPORTED (no live exploit, but the cast is on the metrics side, not consensus)

### F-028 (P2) — `bincode::serialized_size(block)` for block size uses *bincode* not *consensus wire format*
**Where**: `is_valid_block` line 3423, `is_valid_block_v2` line 3876

`bincode::serialized_size` measures the bincode length, but the on-wire format is `serde_json` (see `add_block` line 2538 `serde_json::to_vec(&block_for_db)?`). A block that passes the bincode size check can still exceed `MAX_BLOCK_SIZE` on the wire. Today `MAX_BLOCK_SIZE = 1_500_000` is set generously, but the gate should use the format the rest of the codebase uses.

- **Fix**: `let json_bytes = serde_json::to_vec(block)?; if json_bytes.len() > MAX_BLOCK_SIZE { ... }`.
- **Confidence**: CONFIRMED (json vs bincode length divergence is real; today's 1.5 MB cap leaves room, but the check is miscalibrated)

---

## P3 — Low-severity / defense-in-depth findings

### F-029 (P3) — `unwrap()` on `SystemTime::now()` in `new_test_block` (test path)
**Where**: line 996-998

```rust
timestamp: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs(),
```

Test-only. Pre-1970 hosts panic instead of returning a sensible default. Cosmetic.

### F-030 (P3) — `unwrap_or_default()` on `current_val: u64 = counter_str.parse().unwrap_or_default()`
**Where**: line 495 (smart-contract `increment_counter` path)

If `storage["counter"]` is non-numeric, the counter silently resets to `0` and increments to `1`. This is observable only if someone hand-crafts a contract storage entry with non-numeric value (and the smart-contract surface is gated off by `validate_consensus_surface`).

### F-031 (P3) — `unwrap()` on `leaves.last()` in Merkle duplicate-tail path
**Where**: line 1108

`leaves.last().unwrap()` is unreachable in practice because `leaves.len() > 1` is the loop guard at line 1106 and we just pushed `leaves.last()` which is non-empty. The `unwrap()` is safe today but is the only panic in the Merkle path; should be `expect("loop guard ensures non-empty")` or rewritten to avoid the lookup.

### F-032 (P3) — `f64` use in `Display` for block difficulty
**Where**: line 602

```rust
writeln!(f, "║ 🎯 Difficulty:    {:.4}", self.difficulty as f64 / crate::QANTO_SCALE as f64)?;
```

Display formatting only, never consensus. Same pattern in `graphql_api.rs:115`. The user mandate is "no f64 in **consensus** paths"; this is `Display`, not consensus. Still flagging per the user's explicit listing (item 2 in the audit brief).

### F-033 (P3) — `f64` use in `propose_governance` / `vote_governance`
**Where**: lines 4725, 5100, 5153-5154

```rust
let rule_val = tx.metadata.get("rule_value").and_then(|v| v.parse::<f64>().ok())
proposal_type: ProposalType::UpdateRule(rule_name, new_value as f64),
let vote_threshold = rules.get("proposal_vote_threshold").map_or(100.0 * crate::QANTO_SCALE as f64, |r| r.value);
let vote_threshold_u128 = (vote_threshold * 1_000_000_000.0) as u128;
```

Governance — not consensus-critical today, but governance parameters *are* loaded by `epoch_rules` and read in `is_valid_block` (lines 2461, 2492, 3238, 3639). The `f64 → u128` cast at line 5154 silently truncates and the round-trip `100.0 * crate::QANTO_SCALE as f64` is `100 * 1e9 = 1e11`, well within `u128::MAX`, so today it's safe. The `parse::<f64>()` at line 4725 produces non-deterministic `f64` from a string. **The minute governance starts setting `base_block_subsidy` via this path, the `f64 → u128 → u128` chain will silently lose precision** at the ~2^53 threshold.

- **Fix**: store `epoch_rules` values as `u128` (or fixed-point `int) end-to-end; remove the `f64` from `ProposalType::UpdateRule` and the surrounding parse.
- **Confidence**: SUPPORTED (latent; activates the moment a rule exceeds 9e15)

### F-034 (P3) — `unwrap()` in `new_dummy_for_verification`
**Where**: lines 6911, 6934, 6961, 7000

Test-only. The `unwrap()` on `as_nanos()` (line 6911) is the only one that could realistically panic (system clock anomaly). All others are on infallible constructors. Cosmetic.

### F-035 (P3) — `unwrap()` on `dag.tips.get_mut(&0)` in tests
**Where**: lines 7519, 7520, 7521, 7543, 7544, 7545, 7609, 7610, 7611, 7642, 7643, 7644

Test-only. Safe because the tests always insert a tip for chain 0 first. Cosmetic.

---

## What's already well-defended

For completeness — the audit confirmed these protections are intact and do not need fixes:

1. **Block signature binding**: `verify_signature_v1` (line 1131) and the seal path (line 945) enforce the V2 validator-ID → public-key → declared-validator identity chain. The `block_signature_cannot_claim_a_different_validator` test at line 7086 covers this.
2. **PoW canonicalization**: a single source-of-truth `hash_for_pow` at line 1209 is reused by miner and validator.
3. **UTXO planning**: `plan_utxo_changes_conflict_free` (line 6454) checks duplicate inputs within a tx, duplicate inputs across the block, double-creation of UTXOs, and double-spend against existing UTXOs.
4. **Coinbase context**: `compute_coinbase_context` binds `(chain_id, height, parents, txs)`; `validate_coinbase_context` is called from `is_valid_block` (line 3607) and `is_valid_block_v2` (line 4160).
5. **Clock-drift guard**: CONFIG-003 hardens `QANTO_BYPASS_CLOCK_DRIFT` to require affirmative opt-in (line 136).
6. **Self-referential cycle**: SELF-ARC-001 uses `OnceLock` (line 1318, 1854) — no UB.
7. **Consensus lock**: `add_block` (line 2326) and `add_block_prevalidated` (line 5955) both hold `consensus_lock` across the entire UTXO + balance commit path.
8. **Pruning**: PCP-006 (line 1919) calls `db.delete`, reclaiming disk.

---

## Recommended fix ordering

1. **F-018** — fix the silent-zero parent/state-parent decoding in `is_valid_block_v2` before any V2 activation.
2. **F-019** — wire `create_candidate_block` to live difficulty; this restores miner liveness.
3. **F-020** — wrap `process_bridge_claim` in `consensus_lock` before flipping `BRIDGE_PROOF_VERIFIER_AVAILABLE`.
4. **F-023, F-024** — collapse the V1/V2 validation divergence before the next consensus-schedule cutover.
5. The remaining items are defense-in-depth and can be batched into a single hardening PR.

---

## Audit methodology

- Read-only traversal of `qantodag.rs` from line 1 to 7682.
- Cross-checked `is_valid_block`, `is_valid_block_v2`, `add_block`, `add_block_prevalidated`, `create_candidate_block`, `prune_old_blocks`, `process_bridge_claim`, `process_stake`, `process_unstake`, `process_delegate`, `process_proposal`, `process_vote`, `plan_utxo_changes_conflict_free`, `verify_signature_v1`, `seal`, `compute_block_id`, `compute_merkle_root`, `compute_state_witness`, `run_periodic_maintenance`, `get_canonical_path_for_chain`, `calculate_branch_weight_recursive`, `calculate_fork_depth_and_lca`, `select_validator`, `select_non_conflicting_deterministic`, `commit_validated_blocks_in_order`.
- Verified supporting modules: `difficulty_retarget.rs::get_required_difficulty`, `consensus.rs::is_pow_valid`, `Miner::calculate_target_from_difficulty`.
- No tests were modified, no code was modified.