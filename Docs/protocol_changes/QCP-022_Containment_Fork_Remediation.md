# QCP-022: Containment-Mode Fork-Race Remediation (Phase 1 — Prevention)

Status: **Phase 1 (prevention) + Phase 2 (block-undo/fork choice) LIVE** (10fc76f97, 907cd0b35) — Phase-2 committed-fork cure live-proven (REORG_UNDONE/REORG_EXECUTED), property-verified (4 proptest invariants, 192 cases), stability-run-hardened (912e66f59); Phase-2 reorg design fully implemented
is a pending user decision (clarify timed out 2026-10-14; see §5).

## 1. Background

Containment mode requires `block.parents[0] == THE single authoritative tip` — the
node's UTXO/balance/delegation state tracks exactly one branch (no branch-scoped
state). This makes a node that has COMMITTED its own minority block permanently
unable to adopt the peer chain: arriving blocks fail `State parent is not current
tip` forever. Five live reproductions across 2026-10-13/14:

1. Simultaneous fresh launches: every node's gate released on empty caught-up acks
   within ~45s; multiple nodes mined competing height-1 blocks (view rotation
   makes a late v0 block and an early v1 block BOTH locally valid).
2. Simultaneous data-preserving restarts: nodes resume at slightly different tips;
   pre-existing skew/divergence wedges.
3. A divergent node's 45s delta re-request triggered the FULL-chain fallback
   (374 chunks × 40 blocks) EVERY round — the flood drew rate penalties onto the
   server (B penalized A, then ignored A's BLOCK gossip) → network-wide halt.
4. A mid-chain joiner (fresh data) parked ~12k blocks: gossip dedups by content
   hash, so chunks lost in the first serve were NEVER redeliverable (re-serves
   produced identical message ids).
5. The same joiner scenario on the first-cut fix: the joiner's continuously
   advancing tip re-armed the full-chain serve every round (the per-(peer,tip)
   one-shot never suppressed a PROGRESSING peer), the repeated floods starved
   block gossip, and the view race forked all three nodes at h≈3,779.
6. Second-cut regression (caught live before commit): the anchor self-release
   counted empty ROUNDS, but a seconds-old joiner consumes a burst of stray
   topic-broadcast caught-up acks — node C self-released 6s after launch,
   mined its own 241/242 mid-catch-up, and containment-wedged itself.

## 2. Implemented prevention (Phase 1)

All liveness/DoS fixes; NO fork-choice semantics changed (a committed fork still
requires wipe+resync until Phase 2):

1. **Mine gate release on evidence, not acks** (`node.rs` sync handler): an empty
   sync round (caught-up ack / all duplicates) no longer releases the gate. The
   gate releases when a round APPLIES ≥1 peer block, or on anchor self-release:
   ≥3 consecutive empty rounds AND ≥135s since node start (wall-clock floor) —
   a true anchor still bootstraps; a seconds-old joiner cannot self-release.
   Any round with parked blocks / failures resets the empty-round counter.
2. **Serve-round nonce** (`StateSnapshot.serve_round`, proto tag 3,
   wire-compatible): every state-serve round stamps a fresh counter, so a
   re-serve of identical blocks produces fresh gossip message ids and lost
   chunks become redeliverable (kills the permanent-parking failure mode).
3. **One-shot full-chain fallback per (peer, tip), 90s window**: a divergent peer
   with a frozen tip no longer re-floods the chain every 45s (the self-DoS that
   drew penalties and halted the network). A PROGRESSING joiner's tip advances,
   so it is never suppressed.
4. **Serve cap — 1,600 blocks/round, lowest heights first** (`MAX_SERVE_BLOCKS_
   PER_ROUND`): a behind peer receives bounded tranches (40 chunks at the 250ms
   pacing ≈ 10s of gentle traffic) instead of the whole chain; its next request
   carries the advanced tip and the next tranche follows. Kills the
   repeated-flood → gossip starvation → view race → fleet fork cascade.

## 3. Verification matrix (live, release fleet)

| Scenario (previous outcome) | Result on final Phase-1 code |
|---|---|
| Simultaneous fresh launch (wedged 4× pre-fix) | ✅ FOUR consecutive convergences: 1,262 / 744 / 687 / 686 common ×3, transient 0 each; gates held, anchor self-release at the floor, designated leader followed |
| Mid-chain joiner, wiped data (parked 12k forever; then stalled h=1,602 on the limiter; then self-forked at h=241) | ✅ **CLEAN CATCH-UP**: C wiped at chain h=2,669 → caught up to 2,789 ×3 in ~3 min (tranches of 800), ZERO blocks mined below the tip (lag gate engaged 107×), mining resumed only at parity (~h=2,684+), perfect 3-way lockstep after |
| Committed fork (3-way at h≈3,779) | ✅ **CURED LIVE (Phase 2, commit 907cd0b35)**: C forked 1 block (stale-tip mine during a 150s freeze — the designed lag-gate bypass); the network's fork-height block arrived through the new serve window and fork choice fired autonomously — `FORK_CHOICE adopting the arriving branch: local_depth=1 remote_depth=1` → `REORG_UNDONE` (balances restored) → `REORG_EXECUTED` → 3-way lockstep with no operator action. Competing blocks after adoption are correctly kept out (`FORK_CHOICE kept local branch`). |

**Phase 2 status: IMPLEMENTED + LIVE-PROVEN (2026-10-15).** Three additional live-caught bugs
fixed during bring-up: (1) the ancestry walk ran to genesis and its length guard silently
refused every fork on a deep chain (the walk now stops at the common ancestor within the
reorg window); (2) the whole-chain serve × 800-tranche cap served only the lowest 800 blocks,
so the deciding fork-height block never arrived (serve now anchors on the requester's tip
HEIGHT minus `FORK_ANCESTRY_MARGIN=8`); (3) undo used the in-memory block's tx list instead
of the record's persisted `tx_ids`. Workspace 1,522/0; lib 337/0 with 9 reorg tests.

Hardening item for FSCP activation: `undo_block` must refuse finalized blocks (FSCP
finalized height) — dormant today (finality at sentinel), recorded for the activation
checklist.

## 4. Phase 2 — full fork choice with block-undo (design settled 2026-10-15; "option A")

A node that has already committed a minority block still cannot adopt the peer
chain; prevention reduces the races but only Phase 2 removes them (the mid-chain
view race — v0 block arriving after the v1 leader's 30s timeout — remains
possible under containment).

### 4.1 Undo record (WAL-atomic with each applied block)

Persisted in the SAME durable batch as the block, key `UNDO:<block_id>`:

- `removed_utxos: Vec<(String, UTXO)>` — full values of consumed UTXOs, captured
  from the UTXO set before deletion (this is why the record must be built at
  apply time: the values are unrecoverable afterwards without replay).
- `added_utxo_ids: Vec<String>` — ids of UTXOs this block created (delete on undo).
- `prior_balances: Vec<(String, u128)>` — the balance-cache values read BEFORE the
  block's transitions (absolute values → deterministic restore, no arithmetic).
- `prior_delegations: Vec<((String, String), u128)>` — delegation totals BEFORE
  this block's deltas (absolute).
- `tx_ids: Vec<String>` — the block's transaction ids (the tx/address indexes have
  no per-block reverse map; this list is the reverse map).
- `parents: Vec<String>` + chain id — to restore the tip set.

### 4.2 Fork-choice rule (evaluated on containment mismatch)

Trigger: a fully valid block whose `parents[0]` is in the DAG but is NOT the
current tip (today: hard reject "State parent is not current tip"). Then:

1. Walk the arriving block's ancestry (missing ancestors → park as today).
2. Find the common ancestor with the current tip.
3. Branch comparison: (a) same-height competition — the LOWER VIEW wins (QCP-028:
   view = parent-relative timestamp evidence; a v0 chain outranks v1), tie broken
   by the lower block id (deterministic, same on every node); (b) across heights —
   the branch with MORE blocks from the common ancestor wins (the v0 chain had a
   head start; ties by the same id rule).
4. If the LOCAL branch wins: keep it, park the arriving branch (nothing changes).
5. If the ARRIVING branch wins: `undo_block()` in reverse height order from the
   local tip down to the common ancestor (each undo is one WAL batch: delete the
   block/its created UTXOs/tip key/undo key, restore removed UTXOs + prior
   balances + prior delegations + parent tip; in-memory: remove block, reverse
   the tx/address indexes via `tx_ids`, fix tips and caches, re-emit balance
   events, rebuild the leader schedule), then apply the arriving branch and
   re-request a delta sync for anything above it.

### 4.3 Safety invariants

- Undo depth is bounded by the fork window (reorgs deeper than, say, 50 blocks
  refuse and fall back to park/wipe — conservative cap, re-verified at apply).
- Every restored value is ABSOLUTE (read before write at apply time) — undo is
  replay-exact, not delta arithmetic.
- The undo batch is atomic with nothing else; a crash mid-undo leaves the pre-undo
  WAL state intact (the undo keys survive for a later retry).
- Consensus purity: fork choice is a pure function of (local DAG contents,
  arriving block bytes) — no wall-clock, no node-local mutable state.

## 5. Interim ops procedure

Simultaneous fresh launches now converge reliably (verified twice). A committed
fork still means: wipe the forked node's data and let it rejoin (the capped
tranche sync makes this non-disruptive); if ALL nodes forked, wipe all and relaunch
simultaneously — convergence is now the expected outcome.
