# The Qanto Consensus: A Formal Specification of the Implemented Protocol

**Paper version:** 1.0-draft
**Date:** 2026-12-19
**Status:** Draft for internal review — not externally published
**Evidence base:** source code in `Protocol_Core/` (ground truth), the consensus review record in `Docs/reviews/finality-baseline-review-2026-12-16.md`, `Docs/security/CONSENSUS_INVARIANTS.md`, the protocol-change record in `Docs/protocol_changes/`, and the live-fleet records in `Docs/SCORECARD.md` / `Docs/TODO.md`, at the commit this branch was drafted from.

> **Method statement.** This paper describes what the Qanto consensus **actually implements**, not what is proposed or marketed. Every claim carries a citation to code (`file:line`), a named test, or a verified review document. Claims that could not be located in the repository are marked **[UNVERIFIED]** and are excluded from every conclusion. Where a document (the whitepaper executive summary, a QCP, or a tracker row) contradicts the code, the contradiction is recorded in §9 and Appendix B; code is ground truth throughout, per the canonical-implementation rule used by the sibling tokenomics paper (`Docs/papers/tokenomics.md`).
>
> **Scope note.** Two source documents named in the drafting task were not found in this repository at draft time and are therefore not cited: a leader-schedule design plan (`Docs/plans/leader-schedule-design.md` / `Docs/superpowers/references/leader-schedule-design.md` — neither exists; the leader schedule is documented in code at `qantodag.rs:3087-3231` and tested at `qantodag.rs:10348-10760`) and an agreement-analysis/fork-diagnosis reference (`Docs/superpowers/references/agreement-analysis-and-fork-diagnosis.md` — does not exist; the fork-choice agreement logic is documented in code at `reorg.rs:278-505` and `qantodag.rs:3013-3085`). The whitepaper executive summary (`Docs/whitepaper/Qanto-Protocol-Executive-Summary.md`) is used as a *contradicted* document: its consensus claims are restated formally where they match the code and recorded as contradictions where they do not (Appendix B).
>
> **Units.** Amounts are in QNTO with 9-decimal base units (`QANTO_SCALE = 1e9`, `consensus_parameters.rs:37`). Difficulty is a fixed-point `u64` at the same scale; the expected number of hashes per block is `difficulty / QANTO_SCALE` (`difficulty_retarget.rs:59-88`).

---

## Abstract

Qanto is a hybrid proof-of-work / stake-weighted-leader blockDAG protocol with post-quantum (ML-DSA-65) block and transaction signatures. This paper formalizes the consensus **as implemented** at the drafted commit. Block structure is DAG-shaped — every block carries a parent list and each chain keeps a tip set with lowest-common-ancestor and fork-depth machinery (`qantodag.rs:650-691, 1550, 3013-3085`) — but the live acceptance rule is **containment mode**: a non-genesis block must have exactly one parent equal to the chain's single current tip (`qantodag.rs:5230-5256`, `:6014-6040`), so the live ledger is a linear per-chain sequence with deterministic, bounded fork resolution rather than multi-parent block merging. Block production is gated by a stake-weighted leader rotation with single-leader-per-(height, view) semantics and timestamp-proven round views (QCP-028; `qantodag.rs:125-189, 3246-3311`); Proof-of-Work (QanHash, a memory-hard Q-DAG function, `qanhash.rs:1-9, 1425-1448`) is enforced against a difficulty that is, while the adaptive retarget is dormant, a protocol constant of 1e12 fixed-point — 1,000 expected hashes per block (`qantodag.rs:5046-5062`; `difficulty_retarget.rs:59-95, 110`). Finality is **not live in any BFT form**: the QCP-019 `FsFinalityAggregator` (two-round prevote/precommit, 2/3-of-stake, cross-bucket equivocation rejection) is fully implemented and wired behind an activation sentinel `u64::MAX` (`finality_gadget.rs:43, 215-432`; `qantodag.rs:5158-5214`), and the merged-baseline finality/slashing engine is dormant and triple-contained with recorded MUST-FIX defects (`Docs/reviews/finality-baseline-review-2026-12-16.md`). Effective finality is therefore probabilistic PoW depth, with a UI-only 6-block convention (`consensus.rs:97`). The consensus-purity principle — every consensus-visible parameter is a protocol constant or a governance-set activation height, never node-local mutable state — is enforced and was live-caught twice, for the block subsidy (2026-11-05 fix; regression test `qantodag.rs:11506-11650`) and the validator stake threshold (`consensus.rs:365-392`). The P2P consensus transport is wrapped in a hybrid ML-KEM-768 + P-256 key exchange with ChaCha20-Poly1305 directional frames (QPQ1 protocol, `consensus_wrap.rs`), live-verified on the 3-node fleet (`Docs/TODO.md` §5.1 ML-KEM transport row: `consensus_pq_wrapped_peers = 2/1/1`).

---

## 1. Introduction

### 1.1 Purpose and scope

Qanto's consensus documentation has drifted between three registers: marketing (the whitepaper executive summary), proposal (QCP documents, several dormant or draft), and code. This paper consolidates the third register. It covers: the blockDAG data structure and its containment-mode acceptance rule (§2), block production and Proof-of-Work (§3), the stake-weighted leader schedule (§4), finality — live and dormant (§5), the post-quantum transport (§6), determinism (§7), governance of consensus parameters (§8), and limitations recorded honestly (§9). §10 is a file:line reference index; Appendix A maps every quantitative claim to evidence; Appendix B lists code-vs-document contradictions.

### 1.2 Sources and method

1. **Code as ground truth.** `Protocol_Core/qanto-node/src/qantodag.rs` (12,077 lines), `consensus.rs`, `finality_gadget.rs`, `finality.rs`, `temporal_consensus.rs`, `difficulty_retarget.rs`, `reorg.rs`, `Protocol_Core/qanto-core/src/{hybrid_kex,frame_cipher,consensus_wrap,qanto_p2p,qanto_native_crypto}.rs`, `Protocol_Core/qanto-consensus-primitives/src/consensus_parameters.rs`, and `Protocol_Core/myblockchain/src/qanhash.rs`.
2. **Tests as evidence.** Every invariant claim names the test that pins it; grep was used to verify call-site counts (e.g. `finalize_blocks` has zero callers outside `finality.rs`; `Consensus::validate_block` has zero call sites).
3. **Verified documents.** `Docs/reviews/finality-baseline-review-2026-12-16.md` (independent read-only review), `Docs/security/CONSENSUS_INVARIANTS.md`, `Docs/SCORECARD.md` (measured live baselines), `Docs/TODO.md` (evidence-backed remediation tracker).
4. **Contradicted document.** `Docs/whitepaper/Qanto-Protocol-Executive-Summary.md` — restated formally where correct, recorded as contradiction where not.

### 1.3 Terminology

| Term | Definition (as implemented) |
|---|---|
| blockDAG | The `QantoBlock` graph: `parents: Vec<String>` per block, per-chain tip sets `tips: DashMap<u32, HashSet<String>>` (`qantodag.rs:650-691, 1550`) |
| Containment mode | The live acceptance rule: exactly one parent, equal to the chain's current single tip (`qantodag.rs:5230-5256`) |
| Leader schedule | The stake-weighted rotation table `validator_schedule` (`qantodag.rs:1559, 3106-3231`) |
| View / round | A QCP-028 round index proven by block timestamps: `(ts − parent_ts) / 30 s` (`qantodag.rs:164, 187-189`) |
| FSCP | The QCP-019 BFT finality gadget (`finality_gadget.rs`) — implemented, sentinel-gated |
| MTP-11 | Median-Time-Past temporal rule over 11 blocks (QCP-026) — implemented, sentinel-gated (`temporal_consensus.rs:94-100`) |
| Consensus purity | The rule that consensus-visible values are pure functions of the protocol/block, never node-local mutable state (`qantodag.rs:94-119`; SCORECARD domain 4) |
| Sentinel activation | `u64::MAX` activation heights (`FSCP_ACTIVATION_HEIGHT`, `MTP_ACTIVATION_HEIGHT`, `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT`, `RENT_ACTIVATION_HEIGHT`) that make a mechanism inert until a governance vote |

---

## 2. The blockDAG structure

### 2.1 The data structure is DAG-shaped

Every block carries a parent list and chain identifier:

```rust
pub struct QantoBlock {
    pub protocol_version: u16,
    pub chain_id: u32,
    pub id: String,
    pub parents: Vec<String>,          // qantodag.rs:655
    ...
    pub state_parent: String,          // qantodag.rs:686 (QIP-004 selected state parent)
    pub state_root: String,            // qantodag.rs:690
}
```

The ledger keeps per-chain tip **sets** (`tips: DashMap<u32, HashSet<String>>`, `qantodag.rs:1550`), and insertion updates the tip set by removing the block's parents and inserting the block (`qantodag.rs:3857-3868`) — the classic DAG tip-set update. Fork telemetry counts parallel tips, height-divergent tips, and same-chain multi-parent merges as distinct events (`qantodag.rs:3870-3965`).

The DAG ancestry machinery is real and exercised:

- **Fork depth and LCA.** `calculate_fork_depth_and_lca(chain_id)` walks every tip's ancestor set with an **iterative BFS bounded at depth 100 with a visited set** — not a recursive walk: `queue.pop()` with `if depth > 100 { continue; }` and `ancestors.insert(block_id.clone())` as the dedup guard (`qantodag.rs:3035-3054`). Only same-chain parents are traversed (`:3047`). The LCA is the highest common ancestor across all tip ancestor sets (`:3062-3077`) and fork depth is `max_tip_height − lca_height` (`:3083`). The function runs only when a fork is detected (`:3915-3928`) and feeds `last_fork_depth` / `max_fork_depth` metrics.
- **Pruning protects the tip-ancestor closure.** `prune_old_blocks` protects not just tips but the transitive closure of `parents` **and** `state_parent` from every current tip, because `add_block` requires parents to exist and delta-sync walks parents backwards (`qantodag.rs:2352-2383`); the full-ancestor-closure protection is pinned by a regression test (`qantodag.rs:10248-10346`).

### 2.2 The live acceptance rule is containment mode (single parent)

Despite the DAG-shaped structure, both acceptance paths reject multi-parent blocks at non-genesis heights:

```rust
if block.parents.len() != 1 {
    return Err(QantoDAGError::InvalidParent(
        "Containment mode requires exactly one state parent".to_string()));  // qantodag.rs:5230-5234
}
// ... and the single parent must BE the chain's single current tip:
if current_tips.len() != 1 { /* reject: "branch-scoped state is unavailable" */ }
if block.parents[0] != *current_tip { /* reject */ }                          // qantodag.rs:5235-5256
```

The identical gate exists in the V2 path (`qantodag.rs:6014-6040`). Rationale (in-code): branch-scoped atomic state (UTXO/balance/delegation undo) is defined against a single state parent (`reorg.rs:241-274`); a tip set larger than one means "branch-scoped state is unavailable".

**Consequences, stated plainly:**

1. The live ledger is a linear per-chain sequence. Multi-parent blocks — the structure the DAG machinery supports — are not accepted by the live path. Fork choice (§2.3), not DAG merging, resolves competing branches.
2. Height is exactly `max(parent heights) + 1` and parent timestamps must be non-decreasing into the child (`qantodag.rs:5301-5340`, equal timestamps allowed at `:5323`).
3. `num_chains` genesis chains are independent sequences sharing one process; `chain_id` partitions blocks, tips, and parents (`qantodag.rs:1753, 1890-1937`; `consensus_parameters.rs:128,149` pins the network `chain_id = 0x5141_4E54` "QANT").

### 2.3 Fork choice: deterministic and bounded

When `add_block` meets an `InvalidParent` (state parent not the tip), it invokes fork choice before rejecting (`qantodag.rs:3328-3345`):

- **Rule (QCP-022 §4.2):** deeper branch above the common ancestor wins; at equal depth the fork-height block with the **lower proven view** wins (QCP-028 round order); ties break by lower block ID in byte order (`reorg.rs:279-306`).
- **Bounded:** the reorg window is `MAX_REORG_DEPTH = 50` blocks (`reorg.rs:75`; test asserts `6 ≤ MAX_REORG_DEPTH ≤ 100` at `:122-123`); ancestors beyond the window refuse the reorg.
- **Parked-subtree awareness:** a live-caught defect (2026-10-17) where a losing sibling's parked children hid a deeper winning branch — "the 2.5h mutual-refusal halt" — was fixed by counting parked blocks above the arriving block into the depth comparison (`reorg.rs:323-331`).
- **Peer-advanced override:** a recently observed peer tip far above the local tip is decisive in a same-height race (live-caught 2026-10-16: a restart-forked node refused the network branch 700 blocks ahead; `reorg.rs:440-449`; SCORECARD domain 7).
- **Catch-up lag gate:** the producer refuses to build while its next height is far behind a recently observed peer tip — live-caught 2026-10-14 (a mid-catch-up joiner mined into height 241 when the network was 2,600 blocks ahead; `qantodag.rs:1578-1586`).

**Honest structural statement:** the "Quantum DAG consensus" of the whitepaper (§3.1, "enables parallel transaction processing") is, as implemented, a single-parent chain with deterministic fork repair. The DAG structures (multi-parent, tip sets, LCA) exist and are maintained, but no live rule currently accepts a block with two parents. See Appendix B, row B1.

---

## 3. Block production and Proof-of-Work

### 3.1 The production pipeline

A block is produced by `create_candidate_block` → `new_unsealed_candidate` → mine (nonce/effort) → `seal` (`qantodag.rs:848-878, 1091-1125`). Sealing recomputes the Merkle root, binds the signer identity, signs with ML-DSA-65, and computes the block ID once (`qantodag.rs:1093-1124`). The producer reads its difficulty from the same gated state as the validator (`qantodag.rs:4736-4745`), so the equality check below cannot desynchronize the two sides.

Production is further gated by:

- **Leader rotation** (§4) — only the designated leader may produce a block (`qantodag.rs:3246-3311`).
- **Target block-time pacing.** `target_block_time_elapsed(now_ms, parent_ts, target_ms)` is a pure floor: a candidate is not built before `target_ms` after the parent (`qantodag.rs:206-218`). The in-code measurement note records the pre-pacing live cadence at **~473 ms/block against a configured 1,000 ms** (`qantodag.rs:191-197`); the configured target is `target_block_time: 1000` ms in the shipped testnet config (`config.rs:484`, as recorded in the sibling tokenomics paper §3.1). The **31 ms** figure that appears in the whitepaper and in stale performance comments (`qantodag.rs:232-247`) and in the *dormant* V2 emission constants (`emission.rs:29-36`) corresponds to no live consensus timing.
- **Clock-drift guard.** Local production halts if the local clock lags parent timestamps by more than `MAX_CLOCK_DRIFT_SECS = 10` (`qantodag.rs:249-255`); the bypass env var is explicitly opt-in-parsed and loudly logged, after a fix where the guard's *presence* silently disabled it (`qantodag.rs:257-291`).

### 3.2 QanHash: the Proof-of-Work function

QanHash is a **memory-hard, Q-DAG-based hash function** — a dynamically generated dataset regenerated over time, favoring memory bandwidth (`qanhash.rs:1-9`), with the mining function `hash(header_hash, nonce, block_index)` performing 32 mix rounds over DAG entries and finalizing through `qanto_hash` (`qanhash.rs:1425-1448`). The PoW input is the domain-separated canonical V2 `BlockCore` header digest; the nonce and height feed QanHash separately (`qantodag.rs:1357-1391`). This is a hash/DAG construction — **not** a lattice problem, contrary to the whitepaper's "based on lattice problems" (Appendix B, row B2). The canonical PoW validity function is a single source of truth used by both mining and validation (`consensus.rs:107-122`; `qantodag.rs:1407-1421`).

### 3.3 Difficulty: a live constant, a dormant retarget

The live accept path requires the block's declared difficulty to equal the required difficulty **exactly**:

```rust
let required_difficulty = if difficulty_retarget_active_at(block.height) {
    get_required_difficulty(&state, block.height)
} else {
    GENESIS_DIFFICULTY
};
if block.difficulty as u128 != required_difficulty { /* reject */ }   // qantodag.rs:5046-5062
```

While the retarget is dormant, the required difficulty is exactly `GENESIS_DIFFICULTY = QANTO_SCALE * 1000 = 1e12` fixed-point (`difficulty_retarget.rs:95`). The in-code corrected semantics: `target = (U256::MAX * Q_SCALE) / difficulty`, so expected hashes per block = `difficulty / Q_SCALE` = **1,000 hashes** — the module doc explicitly records that the previous comment claiming "~1e12 hashes/block" was nine orders of magnitude wrong and that mining-cost analysis must use `difficulty / Q_SCALE` (`difficulty_retarget.rs:59-94`). The constant is testnet-calibrated "high enough to prevent trivial nonce-guess mining (de facto premine) while remaining practical" (`difficulty_retarget.rs:93-94`).

The **adaptive retarget is dormant**: epoch-based EMA (α = 18/100), 2,016-block epochs, ±25% per-epoch bounds, absolute difficulty bounds [1e9, 1e15], and slow-start constants all exist and are unit-tested, but every consensus-visible branch is inert behind `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT = u64::MAX` (`difficulty_retarget.rs:32-41, 54-57, 105-118`; tests `:388-424`, including `historical_replay_unchanged_below_activation` proving bit-identical replay for heights 0..10,000). Solve-time recording on the accept path is equally gated and derives solve time purely from block timestamps, clamped [1 ms, 1 h] (`qantodag.rs:3827-3854`). Two recorded dormancy limitations: `DifficultyState` is **not persisted** — a restart resets the (dormant) accumulator (`difficulty_retarget.rs:130-137, 164-174`) — and the producer/validator read the same gated predicate so activation cannot fork producer vs validator behavior (`qantodag.rs:4736-4745, 5046-5062`).

QCP-012 ("Genesis Difficulty Calibration", proposing 6e15 at a 60 s target with a 100-block slow start) is **DRAFT** — its proposed constant is not the live one (Appendix B, row B3).

### 3.4 Temporal rules

- **Future bound (live):** `block.timestamp > now + 600 s` rejects (`qantodag.rs:92, 5287-5294`).
- **Parent monotonicity (live):** `block.timestamp >= parent.timestamp` (`qantodag.rs:5323-5331`; equal allowed deliberately against artificial-future drift at high block rates).
- **MTP-11 (dormant, QCP-026):** the timestamp must exceed the median of the preceding 11 blocks. The walk (`compute_median_time_past`, `qantodag.rs:4949-4996`) is height-checked at every step, requires the **full** 11-block window (a deliberate divergence from Bitcoin's truncated-window rule, `temporal_consensus.rs:50-62`), and returns `None` rather than a truncated median; a `None` median **skips** the rule rather than failing it (`qantodag.rs:5016-5024`). The enforcement is inert behind `MTP_ACTIVATION_HEIGHT = u64::MAX` (`temporal_consensus.rs:94-100`). The module records two activation preconditions from review: partially-synced-node divergence and producer-side timestamp selection (`temporal_consensus.rs:72-92`). The MTP machinery is thoroughly unit-tested on the active branch without mutating the constant (`qantodag.rs:9313-9566`).

---

## 4. The leader schedule

### 4.1 Construction and the five invariants

`rebuild_validator_schedule` builds the rotation table from current effective stakes. The five documented invariants, each test-pinned (`qantodag.rs:3087-3105`):

1. **Weight-proportional** — slots per validator = `clamp(stake / MIN_VALIDATOR_STAKE, 1, cap)`; a 3×-minimum validator gets 3× slots (`:3114-3122`; test `stake_weighted_schedule_allocates_slots_proportionally`, `:10595-10634`, which also asserts the even-spread gap bound).
2. **Bounded** — total slots capped at `MAX_SCHEDULE_SLOTS = 1000`; proportional shrink preserves order and every validator keeps ≥ 1 slot; excess from the +1 minimum is removed one slot at a time from the largest holder, deterministically (`:3131-3171`).
3. **Interleaved** — slots are spread by the largest-reserve (Bresenham-style) method, not contiguous runs; ties resolve to the lexicographically smallest ID (`:3172-3222`).
4. **Deterministic** — input order is the sorted validator-ID set, so every node builds the byte-identical table from the same stakes (`:3123-3124`; test `leader_schedule_is_deterministic_sorted_rotation`, `:10359-10386`).
5. **Backward-compatible** — equal stakes degenerate exactly to plain sorted round-robin (`:3178-3180`; test `equal_stakes_degenerate_to_plain_round_robin`, `:10637-10658`).

The weights read **effective stake** (self-stake + delegated-from-others), so delegated weight moves leader slots the same way it weights consensus power; a regression test pins the fix where raw self-stake made delegations invisible to scheduling (`:3108-3113`, test `:10712-10760`). Delegation deltas in an applying block trigger a schedule rebuild in the same block's post-commit (`:3800-3819`). Fewer than two validators disables rotation (every node may mine; `:3125-3130`).

### 4.2 Single leader per (height, view): QCP-028

The strict `schedule[height % N]` rule was live-observed to halt the chain whenever the designated leader was offline — every fleet restart wedged at the missing validator's slot (`qantodag.rs:125-131`). The implemented design:

- `leader(height, view) = schedule[(height + view) % N]`; **one leader per (height, view)** (`:174-180`).
- The producer may build at the smallest view `v` at which it leads **and** whose round timeout is proven elapsed: `proven_view = (block.ts − parent.ts) / 30 s` (`LEADER_ROUND_TIMEOUT_SECS = 30`, `:164, 187-189`). The block's own timestamps carry the proof.
- Acceptance accepts the block iff its validator is the leader for **some** `v ≤ proven_view` (`add_block` gate, `:3255-3310`). View 0 is byte-identical to the pre-QCP-028 rule (test `view_zero_leader_is_exactly_the_plain_rotation`, `:10389-10403`).
- **Liveness sketch, tested:** leadership advances one slot per view, so every online validator becomes producible within N−1 rounds (`offline_leader_is_replaced_within_one_round_of_views`, `:10435-10447`); the acceptance gate is itself tested (`add_block_rejects_non_leader_at_height_above_genesis`, `:10450-10503`) and genesis (height 0, signed by the document's primary validator on every node) is exempt (`:10507-10576`; view mechanics tests `:10406-10430`).

**Design history recorded in-code:** the alternative "pure-set" design (all round-eligible validators may build) was **falsified live on 2026-10-11** — it let both online validators build the same height, producing divergent parallel chains (57 vs 61 blocks observed with one node down) (`qantodag.rs:152-157`).

**Honest scope note (in-code):** timestamp-proven views are weaker than FSCP 2f+1 timeout-vote certificates — a colluding clock could take over one round early. The FSCP Phase-4 governance vote replaces this when activated (`qantodag.rs:159-163`).

---

## 5. Finality

### 5.1 What is live today

**No BFT finality is live.** The FSCP gate is wired into the live accept path (`is_valid_block` → `fscp_active_at` check, `qantodag.rs:5158-5214`) but `FSCP_ACTIVATION_HEIGHT = u64::MAX` makes it inert (`finality_gadget.rs:30-54`); no producible block can reach the sentinel. Effective finality is probabilistic PoW depth; `CONFIRMATION_DEPTH = 6` is explicitly a UI/UX convention, "no consensus change" (`consensus.rs:92-97`). Additionally, the helper `Consensus::validate_block` — which would verify proof-carrying blocks against the gadget (`consensus.rs:126-185`) — has **zero call sites** in the node (grep-verified); the only FSCP enforcement point is the (inert) in-accept-path gate, plus the pure safety helpers (§5.2).

### 5.2 The live-wired FSCP machinery (QCP-019) — implemented, sentinel-gated

- **Votes and identity.** `FsVoteEnvelope` carries (validator_id, round, height, block_id, ML-DSA-65 signature) (`finality_gadget.rs:163-205`). Vote signatures commit to the domain-separated preimage `"QANTO\0FSCP-VOTE\0" || round || height || block_hash`, so a prevote cannot be replayed as a precommit (`:56-97`). Verification checks the signature against the validator's **REGISTERED** genesis key and derive-checks that the key IS the claimed validator identity — a vote signed by any other key claiming the ID is a forgery attempt, rejected (`:115-161`; registered keys are loaded at genesis from derive-checked entries, `qantodag.rs:2280-2291`, and carried per-validator in `FsValidator.registered_pubkey`, `:435-448`).
- **Two-round commit rule.** Prevotes are always admissible; a precommit is admissible only for a block that already has 2/3 prevote supermajority (`:288-296, 345-356`). Finality is decided by the precommit round (`:364-373`).
- **Quorum.** Supermajority is `voting * 3 >= total * 2` over verified votes (`round_stake`/`supermajority`, `:256-286`); certificate construction re-checks `voting_stake * 3 < total_stake * 2 → InsufficientStake` (`:402-432`).
- **Equivocation.** Cross-bucket detection: a second vote by the same (validator, round) for a **different** block at the same height is rejected (`EquivocationDetected`) and both conflicting votes are recorded as slashing evidence (`:222-233, 308-339`). Duplicate votes in the same bucket are idempotent no-ops (`:360-363`). Finalized heights drop late votes (`:305-307`) and are memory-bounded on `mark_finalized` (`:394-400`).
- **Accept-path semantics (message-based design).** Finality is node state from gossiped votes — a block cannot carry the certificate that finalizes itself; the in-block `finality_proof` field is optional proof-carrying, must verify if present (fail-closed), and absence is fine (`qantodag.rs:5158-5214`). The safety half — no block may be accepted that conflicts with an already-finalized height — is a pure, unit-tested helper: `fscp_check_block_safety` + monotonic `fscp_record_finalized` (one finalization per height, conflicting block rejected; `qantodag.rs:2554-2600`; test `fscp_finalized_state_safety_rules`, `:10661-10709`).
- **Deliberate single-validator carve-out:** `verify_block_finality` returns Ok for a ≤1-validator set or any validator holding ≥2/3 of stake — "PoW serves as finality" for single-entity deployments (`:848-902`, carve-out at `:871-879`). This is a documented weakening for the development case, not a production posture.

### 5.3 The dormant baseline engine (finality.rs) and its containment

A second, legacy finality engine (`finality.rs`, 826 lines) was merged dormant from `f0-baseline-core` (commit `a85c009`) and independently reviewed on 2026-12-16. Verdict: **"PASS WITH CONDITIONS — safe to leave dormant as-is"**, with triple containment verified: (1) `finalize_blocks` has zero callers (re-verified by grep at draft time); (2) the engine's DAG weak-reference is permanently null — constructed with `Weak::new()` at `qantodag.rs:1878` — so every call fails closed; (3) `FinalityVote`/`FinalityCertificate` have no network surface (`Docs/reviews/finality-baseline-review-2026-12-16.md`, header).

The review's honest findings, which any activation QCP must close:

- **[C1] Equivocation is slash-and-count, not reject.** The engine detects the equivocation and records it (`finality.rs:124-153`) but **still stores and counts the vote** (`:155-168`) — two conflicting blocks can both seal in one round (`:126-167, 246-249` per the review).
- **[C2] TOCTOU + evidence destruction.** Scan and insert are not one atomic critical section, and pending votes are destroyed post-finalization (`finality.rs:326-329`).
- **[H1] No round-currency / block-existence / timestamp validation** in `submit_vote` — stale or fabricated block IDs finalize normally.
- **[H2] Finality state is memory-only** — restart wipes it.
- **[H3] The equivocation predicate conflicts with DAG semantics** — one round legitimately holds multiple blocks; the vote-slot identity must be defined first.
- **[M1/M2/M3/M5] Wiring + accounting** — single-slash handling, error-intolerant `process_equivocations`, unbounded `pending_votes` (O(n²) scan), unchecked stake sums.
- **Slashing data plane exists** (event schema `SlashingEvent {validator, amount, percentage, block_height, round, timestamp, reason:"equivocation"}`, `finality.rs:19-27`; percentage math `slash = stake * pct / 100` with event emission, `:440-470`; persistence prefix `slashing_event:`, `persistence.rs:468-486` as recorded in the tokenomics paper §5.4).
- **Quorum math independently re-verified:** `Q = floor(2T/3) + 1` for all T in 0..5000, overflow-safe, fails closed at T=0, and any two same-round quorums intersect in strictly > T/3 stake (review §"Quorum math"). This matches `CONSENSUS_INVARIANTS.md` invariants 1-4 (status FIXED with named tests).

### 5.4 Live equivocation handling (the honest picture)

On the **live** path, equivocation is handled by rejection without penalty: `add_block` detects a second block at the same (chain, height) by the same validator with a different ID and rejects it — "Reject now; slash only after certificate-based finality is activated" (`qantodag.rs:3375-3398`). Advisory anomaly scores never mutate consensus stake (`qantodag.rs:3400-3422`). Consequently **no validator can currently lose stake to protocol enforcement** (the tokenomics paper §5.4 states the same from the economic side); the slashing designs (both engines) are unenforceable until their respective activation defects are fixed.

---

## 6. Networking: the hybrid post-quantum consensus transport

### 6.1 The layered design

1. **Hybrid KEX** (`hybrid_kex.rs`): the P2P handshake derives the channel secret from **both** ML-KEM-768 and NIST P-256 ECDH via HKDF-SHA-256 — "Security is max(both): harvest-now-decrypt-later resistance from ML-KEM, algorithm diversity from the classical path" (`hybrid_kex.rs:1-9`). Two flights, no extra round trip; the responder's key-confirmation tag lets the initiator detect any PQ-side mismatch and abort — a KEM failure is never silently downgraded (`:11-29`). Negotiation picks the strongest common mode; classical-only fallback logs loudly; no shared algorithm aborts the handshake (`:31-42`). The combination recipe is domain-separated per mode (`salt/info = "qanto-p2p-hybrid-v1[/ML-KEM-768/P-256-ECDH]"` vs `"qanto-p2p-classical-v1"`, `:44-60`) and KAT-pinned.
2. **Frame cipher** (`frame_cipher.rs`): every post-handshake frame is ChaCha20-Poly1305 (RFC 8439) with per-direction keys HKDF-derived under a dedicated domain (`:10-27`); wire format `4-byte BE ciphertext length || ct || 16-byte tag`, plaintext `payload || 8-byte LE seq`, seq also as AAD, 96-bit nonces = 4-byte direction tag ‖ seq (`:29-41, 47-53`); **strict in-order** sequence policy — replay, duplicate, gap, or reorder is dropped (`:55-60`; wire-level tests in `qanto_p2p.rs:1940-2010` reject length anomalies, bit flips, and replays).
3. **QPQ1 consensus wrap** (`consensus_wrap.rs`): the libp2p consensus transport (Noise XX over X25519) runs **inside** the same hybrid channel — the wrapper is a plain `AsyncRead + AsyncWrite` adapter over the swarm's TCP/WS stream; Noise, yamux, and multistream-select run unchanged on top (`:1-14`). Wire protocol: responder sends the 4-byte `QPQ1` magic as its first write on the inner established connection (inside the first WebSocket data frame after HTTP 101), then the two hybrid-KEX flights, then AEAD frames carrying opaque libp2p bytes — outer hybrid AEAD + inner classical Noise = defense in depth (`:16-49`). Protocol detection is fail-visible: a pre-wrapper peer passes through with consumed bytes replayed and a loud warning; a plausible-but-invalid hello, KEM, or AEAD failure in wrapped mode **aborts** — wrapped-mode bytes are never re-interpreted as plaintext (`:69-105`).

### 6.2 The flush-discipline lesson (recorded as a defect class)

Two wrap attempts (commits `9d1605a`, re-landed `bb09740`) were reverted (`0c4a866`). The originally recorded root cause ("QPQ1 magic at TCP-accept time, before the WS HTTP upgrade") was **wrong**; the actual defect: the wrap's handshake flights and post-handshake AEAD frames were written **without flush**, and over WebSocket the upgraded stream's sink (libp2p `RwStreamSink` → quicksink → soketto) transmits a frame only on `poll_flush` — nothing ever left the host, both handshake sides stalled to their 10 s timeouts, every `/ws` dial failed, and nodes mined alone with diverging heights. Plain TCP (socket-buffer writes) hid this from every in-process test (`consensus_wrap.rs:51-67`; `Docs/TODO.md` §5.1 ML-KEM transport row). The fix is the standing **flush discipline**: every write — magic, flights, and each AEAD frame — is explicitly flushed before control returns (`consensus_wrap.rs:63-67`), the handshake runs strictly after the inner transport yields the established (HTTP-upgraded) connection, and a WebSocket regression test fails on pre-fix code (`consensus_transport_wrapped_pair_establishes_over_websocket`, per the TODO row).

**Live verification:** on the resumed 3-node fleet the mesh forms and converges in lockstep with `consensus_pq_wrapped_peers = 2/1/1 > 0`, zero "lacks PQ consensus wrap" fallbacks, and both roles logging "consensus transport PQ wrap established (hybrid ML-KEM-768 + P-256)" (`Docs/TODO.md` §5.1). The task context reports this proof at fleet height ≈16,400 [UNVERIFIED-in-repo — the repository record carries the counters and logs but no height figure].

---

## 7. Determinism

### 7.1 Hedged signatures and signature-independent block IDs

Block signatures are ML-DSA-65 (FIPS 204; `dilithium-rs =0.2.0`, `ML_DSA_65`, `qanto_native_crypto.rs:12-20, 701-713`; pk 1952 B / sk 4032 B / sig length constants at `:148-152` and `post_quantum_crypto.rs:35-36`). ML-DSA-65 signing is **hedged** — fresh randomness per signature — so signature bytes differ between two runs over identical content (`qantodag.rs:1038-1046`). The block ID therefore deliberately **excludes** the signature: it commits to the signing digest (field 2) and signer public key (field 3) of a canonical record (`qantodag.rs:1016-1053`). Committing signature bytes was observed live to split cross-node genesis identity — two nodes produced different genesis IDs (0e3029… vs b3c36e…) for the same chain (`:1042-1044`).

Pinned by tests: a signature tamper must fail `verify_signature` while leaving `compute_block_id` unchanged — "block ID must be signature-independent (hedged signing)" (`qantodag.rs:9802-9816`) — and golden vectors fix the exact signing digest and block ID (`canonical_v2_block_hash_golden_vectors`, `:9832-9894`). Signature verification propagates errors instead of collapsing to `false` (F-021, `:1335-1342`).

### 7.2 Canonical encoding and identity binding

Every consensus-relevant field is committed through a length-framed canonical record with domain-separated hashing (`serialize_block_core` fields 1-14, `qantodag.rs:905-977`; signing record over the core hash + nonce + effort, `:990-1014`). The V2 surface rejects legacy extension fields (cross-chain, homomorphic, smart contracts, carbon, ad-hoc finality) outright (`validate_consensus_surface`, `:1055-1076`) — the accepted schema is closed. Block signing keys are bound to declared identities: the validator field must equal `validator_id_v2(pk, chain_id, schema)` derived from the signing key, and `miner == validator` is required (`:781-804, 1099-1115, 1308-1329`).

### 7.3 Byte-identical genesis

Genesis determinism is enforced, not assumed: on load, the stored genesis block's ID is recomputed and must match ("Genesis fingerprint verification failed"), its chain ID and validator must match the genesis document (primary or the additional-validator set), or startup fails (`qantodag.rs:1899-1937`). The genesis document's primary-validator ID override makes every node produce the byte-identical genesis regardless of which validator wallet the node runs (`QantoDagConfig.genesis_validator_id`, `:1446-1453`). The global chain ID (default 1234, `transaction.rs:2056`) is part of every identity derivation.

### 7.4 Deterministic state transition and delta sync

The accept path plans the entire state transition before mutating visible state, under the consensus lock (`qantodag.rs:3424-3452`); UTXO and balance conservation are checked with exact arithmetic (surplus bounded by `total_fees + base_subsidy`; `:3453-3477, 3499-3528`); undo records capture full consumed-UTXO values and prior balances for bounded reorgs (`:3432-3452`; `reorg.rs:241-274`). The state witness is invariant to input/parent ordering (`witness_invariant_to_ordering_of_inputs_and_parents`, `qantodag.rs:9897+`). Delta state-sync serves a divergent peer a bounded window: blocks above a clean graft point, or from `tip_height − FORK_ANCESTRY_MARGIN (8)` downward-inclusive when tips diverge — deep enough to deliver the fork-deciding block (margin 8 > deepest live-observed fork 6, `qantodag.rs:166-170`); the contract and its live-caught motivation (a diverged node stuck re-requesting the lowest 800 blocks, parked at h≈19,280 for 30+ rounds, 2026-10-15) are recorded at `:2736-2752` and pinned by `state_sync_delta_serves_only_blocks_above_a_clean_tip` (`:10860`).

### 7.5 What is deliberately not deterministic

Two node-local inputs are intentionally excluded from consensus identity, and the code says so: the block's `reservation_miner_id` is "local mempool bookkeeping only … never persisted, signed, or placed on the wire and cannot affect block validity" (`qantodag.rs:678-681`), and the anomaly detector's score is an advisory heuristic that "must never mutate consensus stake" (`qantodag.rs:3415-3422`). Likewise the clock-drift guard gates *production* (a liveness control), not *acceptance* — a node whose clock lags halts its own mining rather than changing what it accepts (`qantodag.rs:249-291`). The testnet-only bypass for the guard is explicitly opt-in-parsed and loudly logged (`:257-291`), so an operator cannot silently disable a safety control by setting an env var to `0`.

---

## 8. Governance of consensus parameters: the consensus-purity principle

### 8.1 What is pure vs governance-mutable

**Pure protocol constants (not governance-mutable):**

| Parameter | Value | Evidence |
|---|---|---|
| Base block subsidy | 100 QNTO (`BASE_BLOCK_SUBSIDY_QAN`) | `consensus_parameters.rs:69,77`; accessor `qantodag.rs:116-119` |
| Minimum validator stake | 50 QNTO (`MIN_VALIDATOR_STAKE`) | `qantodag.rs:121`; read by the PoS helper `consensus.rs:377` |
| Genesis difficulty (while retarget dormant) | 1e12 fixed-point | `difficulty_retarget.rs:95`; enforced `qantodag.rs:5046-5062` |
| Block limits | 256 tx / 1.5 MB JSON wire | `qantodag.rs:83-84, 5140-5148` |
| Leader round timeout | 30 s | `qantodag.rs:164` |
| Schedule cap | 1,000 slots | `qantodag.rs:3132` |
| Reorg window | 50 blocks | `reorg.rs:75` |
| MTP window | 11 blocks | `temporal_consensus.rs:100` |
| Chain ID / network identity | `0x5141_4E54` "QANT"; `GLOBAL_CHAIN_ID` default 1234 | `consensus_parameters.rs:128,149`; `transaction.rs:2056` |

**Governance-gated activation heights (sentinels, each `u64::MAX` until a governance vote):** `FSCP_ACTIVATION_HEIGHT` (`finality_gadget.rs:43`), `MTP_ACTIVATION_HEIGHT` (`temporal_consensus.rs:97`), `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT` (`difficulty_retarget.rs:110`), `RENT_ACTIVATION_HEIGHT` (`state_rent.rs:37`, per the tokenomics paper §4.4). The V2 parameter set itself is versioned and committed in genesis (`consensus_parameters.rs:1-3, 93-207`): "A new version requires a QIP, new genesis, and human approval."

**Advisory-only (cannot gate validity):** SAGA epoch rules (karma, scheduling weights, advisory thresholds); the in-code whitelist statement and its fork-safety consequence are recorded at `governance_tx.rs:25-33` (as cited in the tokenomics paper §6.1), and the anomaly detector's score is advisory-only on the accept path (`qantodag.rs:3415-3422`).

### 8.2 The two live-caught defect classes

The consensus-purity principle is not aspirational; both of its violations were caught and fixed with regression tests:

1. **`base_block_subsidy` (fixed 2026-11-05).** The subsidy used to be read from `saga.economy.epoch_rules["base_block_subsidy"]` — an in-memory, non-persisted, f64 map that the SAGA tally mutates directly. Because the subsidy gates validity (`reward != total_fees + base_subsidy` rejects), two nodes holding different values reject each other's blocks: a consensus split of the same class as the 2026-10-10 h=72,081 wedge (SCORECARD domain 4). The value moved to the pure constant (`consensus_parameters.rs:39-68`; `qantodag.rs:94-119, 3483-3498`). The regression test drives the **real** accept path: a block at the protocol subsidy must still validate after the node-local rule is diverged (`block_subsidy_is_independent_of_node_local_governance_state`, `qantodag.rs:11506-11628`), and a companion test pins that the constant is not governance-mutable (`:11630+`).
2. **`min_validator_stake` (QCP-023 Phase-1 hardening).** `validate_proof_of_stake` read the governance-mutable `min_validator_stake` epoch rule — "the exact defect class as the 2026-11-05 base_block_subsidy fix". It now reads the pure constant, "so no governance vote can move a consensus-relevant stake threshold" (`consensus.rs:365-392`, comment at `:370-377`).

The standing rule, as recorded in SCORECARD domain 4 and applied throughout: a consensus rule must be a pure function of the protocol/height — never of node-local mutable state. The sentinel-activation pattern (§8.1) is the corollary: a governance vote changes a height constant in a release; it never mutates running nodes' rule maps.

---

## 9. Limitations (recorded honestly)

1. **No BFT finality is live.** The QCP-019 gadget is implemented and wired but inert at the sentinel; live finality is probabilistic PoW depth with a UI-only 6-block convention (§5.1). The tracker row F-007 correctly records this as IMPLEMENTED-DORMANT (`Docs/TODO.md` §2.3).
2. **The dormant legacy finality engine carries recorded equivocation defects** — [C1] slash-and-count, [C2] TOCTOU + evidence destruction, [H1-H3], [M1/M2/M3/M5] — all preconditions for any activation QCP, contained by the verified triple containment (§5.3). The equivocation predicate [H3] is unsound against DAG semantics and must be redesigned, not patched.
3. **Live equivocation handling is reject-only, no penalty** (§5.4): safety is preserved by rejection, but the economic deterrent does not exist yet.
4. **The blockDAG is structure, not (yet) protocol.** Multi-parent acceptance is implemented in the data structures but rejected by the live acceptance rule (§2.2). Claims of DAG-parallel block processing are unsupported by the live path (Appendix B, B1).
5. **The 2026-12-17 fleet crashes are not root-caused in-repo.** Two role-dependent stack-overflow crashes occurred on the old large chain where state sync pushes multi-megabyte payloads, and never on a fresh chain; the code's mitigation is the sized-frame regression test driving 30 MiB payloads (under the 32 MiB cap) through the production path in both directions (`qanto_p2p.rs:1904-1937`), on top of the pre-existing 16 MB tokio worker stacks (`bin/qanto.rs:8-18`; the separate 2026-10-01 SAGA stack-overflow fix is SCORECARD domain 2b). Per the drafting task context, the crashes never recurred after the WS-flush fix with core dumps armed — that recurrence claim is operational history not recorded in this repository and is **[UNVERIFIED-in-repo]**.
6. **Timestamp-proven leader views are weaker than BFT timeout certificates** — a colluding clock can take over one round early; the FSCP Phase-4 vote replaces this on activation (§4.2, in-code scope note `qantodag.rs:159-163`).
7. **Dormant mechanisms have dormancy debts:** `DifficultyState` is not persisted (restart resets the dormant accumulator, `difficulty_retarget.rs:164-174`); MTP activation requires closing the partially-synced-node and producer-timestamp preconditions (`temporal_consensus.rs:72-92`); the difficulty retarget's own doc requires persisting state before activation.
8. **The FSCP single-validator carve-out** means a one-validator (or ≥2/3-single-holder) deployment gets implicit finality without any certificate (§5.2) — correct for development, a documented weakening for production.
9. **`Consensus::validate_block` has zero callers** (§5.1): the canonical-path comment ("No alternate consensus API may omit identity, stake, reward, state, or FSCP finality checks", `consensus.rs:124-125`) describes a function the node does not invoke; the live path is `add_block → is_valid_block`. The unreachable legacy validator and dead reward check remain as `#[allow(dead_code)]` reference code (`consensus.rs:189-289, 333-366`).
10. **Measured performance is far from the whitepaper claims.** The measured live baseline is 28.0 blocks/min (~2.14 s block time) on the 3-node fleet and ~88 tx/s single-client bursts (`Docs/SCORECARD.md` domain 13); the whitepaper's 10.2M+ TPS / 31 ms finality figures were retracted from README/plans per TODO F-001 and must not be attributed to consensus.

---

## 10. References (file:line index)

**Rust — blockDAG and accept path (`Protocol_Core/qanto-node/src/qantodag.rs` unless noted)**
- `:83-85` block limits (256 tx / 1.5 MB / 100 KB) · `:94-119` subsidy purity accessor · `:121` `MIN_VALIDATOR_STAKE` · `:125-189` QCP-028 doc, leader/view functions · `:191-218` target-block-time pacing · `:249-291` clock-drift guard + opt-in bypass · `:650-691` `QantoBlock` (parents, state_parent/state_root, finality_proof) · `:905-1053` canonical core/signing records + `compute_block_id` (signature excluded, `:1038-1046`) · `:1055-1076` closed V2 surface · `:1091-1125` `seal` · `:1265-1291` Merkle root · `:1335-1342` F-021 error propagation · `:1357-1421` PoW header/hash + canonical `is_pow_valid` · `:1446-1453` genesis validator ID override · `:1550,1559,1564,1572-1576,1586` tips, schedule, vote keys, FSCP state, catch-up gate · `:1899-1937` genesis fingerprint verification · `:2280-2295` vote-key registration + schedule rebuild at startup · `:2325-2400` `prune_old_blocks` ancestor-closure protection · `:2554-2600` FSCP safety/record helpers · `:2720-2760` `state_sync_delta` · `:3013-3085` `calculate_fork_depth_and_lca` (BFS ≤100, visited set) · `:3087-3231` `rebuild_validator_schedule` (5 invariants) · `:3233-3311` `add_block` leader gate + parent-unknown bypass · `:3328-3345` fork-choice hook · `:3375-3398` live equivocation reject · `:3424-3528` state-transition planning, UTXO/balance conservation, subsidy bound · `:3800-3854` delegation-triggered rebuild; gated solve-time recording · `:3857-3868` tip-set update · `:3870-3965` fork/parallel-tip telemetry + LCA call · `:4736-4745` producer difficulty gate · `:4949-5027` MTP walk + enforcement · `:5034-5062` block-ID recheck + difficulty equality gate · `:5123-5156` size/merkle/signature checks · `:5158-5214` FSCP gate (message-based, inert at sentinel) · `:5216-5285` stake gate + containment single-parent + PoW · `:5287-5340` temporal bounds + parent monotonicity · `:5960-6056` V2 path (PoW, containment, coinbase context) · `:9802-9894` signature-independence + golden vectors · `:10216-10346` prune regression tests · `:10348-10760` leader-rotation, weighted-schedule, FSCP-safety, delegation-weight tests · `:10860` delta-sync test · `:11506-11650` subsidy-purity regression tests

**Rust — consensus, finality, temporal, difficulty, reorg**
- `consensus.rs:92-122` confirmation depth + canonical PoW · `:126-185` uncalled `validate_block` · `:333-366` dead reward validator · `:365-392` PoS helper purity fix
- `finality_gadget.rs:30-54` sentinel · `:56-97` vote domain + rounds · `:99-161` vote sign/verify (registered-key derive check) · `:163-205` envelope · `:215-286` aggregator + quorum · `:288-374` ingest (two-round gate, cross-bucket equivocation) · `:376-432` finalize/certificate · `:435-481` validator/vote/cert types · `:729-761` stake extraction · `:848-902` `verify_block_finality` + single-validator carve-out
- `finality.rs:19-27` slashing event schema · `:124-175` equivocation counted-not-rejected ([C1]) · `:326-329` evidence destruction ([C2]) · `:440-470` slash math + event
- `temporal_consensus.rs:1-114` MTP-11 module (deliberate Bitcoin divergence `:50-62`; preconditions `:72-92`; sentinel/window `:94-100`)
- `difficulty_retarget.rs:32-57` epoch/bounds/EMA · `:59-95` genesis difficulty + corrected semantics · `:98-118` slow-start + sentinel · `:130-146,164-174` state init + non-persistence · `:203-287` required difficulty, EMA, retarget, validation · `:388-424` dormancy + replay tests
- `reorg.rs:75` `MAX_REORG_DEPTH` · `:122-123` bounds test · `:279-306` tiebreak rule · `:308-505` fork choice (parked-subtree cure `:323-331`; peer-advanced override `:440-449`)
- `Protocol_Core/qanto-consensus-primitives/src/consensus_parameters.rs:34,37,39-91,93-207,212-243` activation height, scale, subsidy + rationale, V2 params, domain registry
- `Protocol_Core/myblockchain/src/qanhash.rs:1-9,1425-1448` QanHash Q-DAG PoW
- `Protocol_Core/qanto-core/src/hybrid_kex.rs:1-60` · `frame_cipher.rs:1-60` · `consensus_wrap.rs:1-114` (flush discipline `:51-67`; fail-visible detection `:69-105`) · `qanto_native_crypto.rs:12-20,148-152,701-713` ML-DSA-65 · `qanto_p2p.rs:1904-2010` sized-frame + wire rejection tests
- `Protocol_Core/qanto-node/src/bin/qanto.rs:8-18` 16 MB worker stacks · `transaction.rs:2056` `GLOBAL_CHAIN_ID`

**Documents**
- `Docs/reviews/finality-baseline-review-2026-12-16.md` — verdict, MUST-FIX list, quorum re-verification
- `Docs/security/CONSENSUS_INVARIANTS.md` — invariants 1-4 (FIXED), 5-19 (DESIGNED)
- `Docs/SCORECARD.md` — domains 2b (stack overflow fix), 4 (consensus purity / h=72,081 wedge), 7 (fork-choice fixes), 13 (measured baseline)
- `Docs/TODO.md` — §2.3 F-007 (FSCP dormant), §5.1 ML-KEM transport row (flush lesson, live `2/1/1` proof), §4.4 P1.2.4 (difficulty retarget dormant)
- `Docs/protocol_changes/QCP-012` (DRAFT difficulty calibration), `QCP-019` (BFT finality), `QCP-022` (containment fork remediation), `QCP-026` (MTP), `QCP-028` (round-timeout rotation)
- `Docs/whitepaper/Qanto-Protocol-Executive-Summary.md` — contradicted source (Appendix B)

---

## Appendix A. Verification appendix — claim → evidence

| # | Claim | Value | Evidence |
|---|---|---|---|
| A1 | Block structure carries parent list + chain id | `parents: Vec<String>`, `chain_id: u32` | `qantodag.rs:650-691` |
| A2 | Per-chain tip sets with DAG tip update | `tips: DashMap<u32, HashSet>`; parents removed, self inserted | `qantodag.rs:1550, 3857-3868` |
| A3 | Fork depth/LCA is iterative, depth-capped, deduped | BFS `depth > 100` skip + visited set | `qantodag.rs:3035-3054` |
| A4 | Live acceptance requires exactly one parent = tip | containment gate, both paths | `qantodag.rs:5230-5256, 6014-6040` |
| A5 | Fork-choice rule deterministic + bounded | deeper → lower view → lower id; cap 50 | `reorg.rs:75, 279-306` |
| A6 | Leader schedule invariants 1-5 | weight-prop, bounded 1000, interleaved, deterministic, round-robin degenerate | `qantodag.rs:3087-3231`; tests `:10359-10658` |
| A7 | Leader weights use effective (delegation-inclusive) stake | `get_effective_stake` in weight | `qantodag.rs:3114-3122`; test `:10712` |
| A8 | Single leader per (height, view); timeout 30 s | `schedule[(h+v) % N]`; `proven_view` | `qantodag.rs:164-189, 3255-3310` |
| A9 | Offline leader cannot halt the chain | N−1-round takeover sketch | test `qantodag.rs:10435-10447` |
| A10 | Pure-set alternative falsified live | 57 vs 61-block divergent chains, 2026-10-11 | `qantodag.rs:152-157` |
| A11 | PoW function is Q-DAG memory-hard (not lattice) | QanHash doc + mix function | `qanhash.rs:1-9, 1425-1448` |
| A12 | Difficulty equality-gated to `GENESIS_DIFFICULTY` while dormant | 1e12 fixed-point = 1,000 expected hashes | `qantodag.rs:5046-5062`; `difficulty_retarget.rs:59-95` |
| A13 | Adaptive retarget dormant at sentinel, replay bit-identical | `u64::MAX`; heights 0..10,000 unchanged | `difficulty_retarget.rs:110, 388-409` |
| A14 | Retarget bounds ±25%, EMA α=18/100, epoch 2,016 | constants | `difficulty_retarget.rs:32-41` |
| A15 | DifficultyState not persisted | restart resets (dormant) accumulator | `difficulty_retarget.rs:164-174` |
| A16 | MTP-11 implemented, full-window, None-skips, dormant | window 11; sentinel `u64::MAX` | `qantodag.rs:4949-5027`; `temporal_consensus.rs:50-100` |
| A17 | Future-timestamp bound ±600 s; parent monotonicity live | checks in accept path | `qantodag.rs:5287-5294, 5323-5331` |
| A18 | FSCP two-round commit with prevote-gated precommit | 2/3 prevote required before precommit | `finality_gadget.rs:288-296, 345-356` |
| A19 | FSCP quorum `voting*3 >= total*2` over verified votes | aggregator + certificate re-check | `finality_gadget.rs:256-286, 416-424` |
| A20 | FSCP equivocation: reject + both votes as evidence | cross-bucket index | `finality_gadget.rs:222-233, 308-339` |
| A21 | Vote identity bound to registered genesis key | derive-check or reject | `finality_gadget.rs:115-161`; `qantodag.rs:2280-2291` |
| A22 | FSCP accept gate inert at sentinel; safety helpers pure + tested | `fscp_active_at`; monotonic record | `finality_gadget.rs:43`; `qantodag.rs:2554-2600`; test `:10661-10709` |
| A23 | Legacy finality engine dormant, triple-contained | zero `finalize_blocks` callers; null DAG weak-ref; no vote network surface | review header; grep at draft time; `qantodag.rs:1878` |
| A24 | Legacy engine equivocation is slash-and-count | vote stored after equivocation detected | `finality.rs:124-175` |
| A25 | Live equivocation rejected without slashing | "Reject now; slash only after certificate-based finality" | `qantodag.rs:3375-3398` |
| A26 | No live slashing anywhere | advisory scores never mutate stake | `qantodag.rs:3400-3422`; SCORECARD domain 16 |
| A27 | Block IDs exclude signature bytes (hedged ML-DSA-65) | ID commits digest + pubkey only | `qantodag.rs:1016-1053`; tests `:9802-9816, 9832-9894` |
| A28 | Genesis byte-identical or startup fails | fingerprint verification | `qantodag.rs:1899-1937` |
| A29 | Validator identity derived from signing key; miner == validator | `validator_id_v2` binding | `qantodag.rs:781-804, 1099-1115` |
| A30 | Delta-sync serves fork-deciding window (margin 8 > deepest fork 6) | `FORK_ANCESTRY_MARGIN`; live-caught 2026-10-15 case | `qantodag.rs:166-170, 2720-2760`; test `:10860` |
| A31 | Subsidy purity regression drives real accept path | node-local rule divergence cannot reject | `qantodag.rs:11506-11628` |
| A32 | PoS threshold reads pure constant, not governance rule | QCP-023 Phase-1 fix | `consensus.rs:365-392` |
| A33 | Hybrid PQ transport live on consensus links | `consensus_pq_wrapped_peers = 2/1/1`, zero fallbacks | `Docs/TODO.md` §5.1 (h≈16,400 [UNVERIFIED-in-repo]) |
| A34 | Flush-discipline fix + WS regression test | every write flushed; test fails pre-fix | `consensus_wrap.rs:51-67`; TODO §5.1 |
| A35 | Wrapped-mode failures abort (never downgrade) | fail-visible detection | `consensus_wrap.rs:69-105` |
| A36 | Frame cipher strict in-order; wire-level replay/bitflip/length tests | drop on replay/dup/gap/reorder | `frame_cipher.rs:55-60`; `qanto_p2p.rs:1940-2010` |
| A37 | 16 MB tokio worker stacks | runtime builder | `bin/qanto.rs:8-18` |
| A38 | 2026-12-17 stack overflows: role-dependent, large-chain state-sync only; mitigation test drives 30 MiB frames | in-code test doc | `qanto_p2p.rs:1904-1937` |
| A39 | Measured cadence 28 blocks/min (~2.14 s) | live 3-node baseline | SCORECARD domain 13 |
| A40 | `Consensus::validate_block` uncalled | zero call sites (grep) | `consensus.rs:126-185` |
| A41 | UTXO/balance conservation exact; undo capture full values | accept-path checks | `qantodag.rs:3424-3528` |
| A42 | Prune protects tip-ancestor closure (incl. `state_parent`) | transitive-closure guard + test | `qantodag.rs:2352-2383, 10248-10346` |
| A43 | Node-local bookkeeping excluded from consensus identity | `reservation_miner_id` unsigned/unwired; anomaly score advisory-only | `qantodag.rs:678-681, 3415-3422` |

**[UNVERIFIED] items:** (i) the fleet height ≈16,400 at which the `consensus_pq_wrapped_peers = 2/1/1` proof was taken (task context; the repository record carries counters and logs but no height); (ii) the claim that the 2026-12-17 stack overflow never recurred post-WS-flush-fix with cores armed (task context; the in-repo record is the sized-frame test and the crash description at `qanto_p2p.rs:1904-1909`); (iii) any recurrence data for the "benign boot-edge Insufficient mesh peers" line noted in the TODO row. All other claims are cited above.

---

## Appendix B. Code-vs-documentation contradictions (consensus-specific)

| # | Document claim | Code reality | Assessment |
|---|---|---|---|
| B1 | Whitepaper §3.1/§A.1: "Quantum DAG Consensus … enables parallel transaction processing"; glossary defines a DAG consensus | Live acceptance rejects multi-parent blocks (containment mode); the ledger is a linear per-chain sequence with deterministic bounded fork choice; the DAG structures exist but no live rule merges blocks | Whitepaper overstates the implemented structure (§2.2) |
| B2 | Whitepaper §3.2.1: QanHash "based on lattice problems" | QanHash is a Q-DAG memory-hard **hash** function (dataset + mix rounds + `qanto_hash`); no lattice assumption in the PoW | Whitepaper mischaracterizes the PoW |
| B3 | Whitepaper §3.2.2/§A.2: "31ms finality / 2-3 s deterministic finality through CRYSTALS-Dilithium"; DPoS finality | No BFT finality is live (FSCP inert at sentinel); measured cadence ~2.14 s; the only "31 ms" in code is a dormant emission constant and stale comments; block signatures are ML-DSA-65 (a different label for Dilithium-class, but they sign blocks, they do not finalize them) | Whitepaper claims unimplemented finality; retracted figures per TODO F-001 |
| B4 | Whitepaper §3.2.3: "SAGA AI: real-time difficulty adjustment" | Difficulty is a fixed equality-gated constant; the EMA retarget is dormant; SAGA-derived scores are advisory-only and never mutate consensus state | Whitepaper attributes governance-adjacent behavior to code that is inert by design |
| B5 | Whitepaper §A.2: "Formal Verification: Mathematical proofs of security properties" | `CONSENSUS_INVARIANTS.md` marks most invariants DESIGNED (not verified); the verified subset is named tests (quorum math, purity, rotation invariants) | No formal proofs exist in-repo |
| B6 | QCP-012 (DRAFT): genesis difficulty 6e15 at a 60 s target | Live `GENESIS_DIFFICULTY = 1e12` (~1,000 expected hashes; 1 s configured target) | QCP-012 is an unadopted draft; the code comment records its own corrected semantics |
| B7 | `Docs/TODO.md` §2.3 F-007 evidence line cites the FSCP gate at `qantodag.rs:4648` | The gate now sits at `qantodag.rs:5158-5214` (line drift as the accept path grew) | Pointer drift only; the row's substance (dormant, fail-closed) is correct |
| B8 | Whitepaper §5.2: 1B supply / distribution split | Already recorded in the tokenomics paper Appendix B (B1): 21B cap, 80/15/5 | Cross-reference; not re-adjudicated here |

---

*End of paper. Draft prepared for protocol review; not externally published. Corrections should be filed against the cited locations; any code change touching a cited constant, gate, or test should update Appendix A in the same commit.*
