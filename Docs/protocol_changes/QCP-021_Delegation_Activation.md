# QCP-021: Delegation Activation (UTXO-Escrow)

Status: **LIVE (2026-10-12)** — user-approved design (UTXO-escrow + activation height gate 8,000); live-proven: delegate/undelegate mined at the gate, weight==coins invariant, restart-restore, escrow exact arithmetic (re-verified 2026-10-18 sweep: escrow 57,000,000 = validator stake, weight==coins)
Scope: native on-chain delegation of stake to validators, weighting the existing
delegation-aware leader schedule (`rebuild_validator_schedule` /
`get_effective_stake` — live since 2026-10-09 but snapshot-populated only).

## 1. Problem

`process_delegate` exists but has zero production dispatch and would be UNSAFE to
dispatch as-is:

- It moves balance via an in-memory `AccountStateCache` delta with **no UTXO
  effects**, while the block-apply path is **pure UTXO accounting**
  (`plan.balance_movements` credits every tx's outputs unconditionally). A
  Delegate tx dispatched there would (a) break the block's debit/credit
  conservation checks, (b) double-count the delegated coins (still spendable as
  UTXOs AND recorded as delegated weight), (c) never survive a restart —
  `delegations` is a fresh in-memory `DashMap` at construction, and blocks are
  NOT reloaded from disk on restart.

## 2. Approved design

**UTXO-escrow delegation** — the delegated coins actually move, on-chain, to a
canonical derived escrow address; the `delegations` map records only the leader-
slot WEIGHT and is persisted atomically with the applying block.

1. **Canonical escrow address** (treasury pattern, QCP-015 §3):
   `delegation_escrow_address_v2(chain_id, delegator, validator)` — QantoHasher
   preimage `QANTO\0DELEGATE\0` ‖ scheme(2) ‖ chain_id(4) ‖ suite(2) ‖
   delegator(32 bytes) ‖ validator(32 bytes). Per-(delegator,validator) escrow:
   the escrow's UTXO balance IS the delegation amount, queryable via `/address`,
   and cannot collide with key-derived accounts (1952-byte-length domains differ).

2. **Delegate transaction**: `TransactionKind::Delegate`, V2 body kind byte `2`,
   payload = validator address (32 raw bytes, **signed** as part of the canonical
   body — the delegation target is signature-covered, unlike string metadata).
   UTXO shape: spends delegator coins, first output pays `amount` to the escrow
   address, change output back to the delegator, normal storage fee. It passes
   every existing conservation/UTXO check unchanged — it IS a transfer with a
   protocol-derived recipient.

3. **Undelegate transaction**: same kind byte, payload = `[0x01] ‖ validator`.
   Spends the escrow UTXO back to the delegator (signed by the DELEGATOR — the
   escrow key is the delegator's own key; the derived address only constrains the
   OUTPUT of a delegate tx, ownership is proven by spending the escrow's UTXO
   with the delegator key, which the mempool/block validates through the normal
   UTXO ownership rules). Weight decrement = the undelegate amount.

4. **Activation height gate**: `DELEGATION_ACTIVATION_HEIGHT = 8_000`
   (treasury-pattern proven safe): the block-path kind gate rejects
   Delegate-kind txs in blocks below the height and accepts them at/above it —
   historical chains replay byte-identically. The mempool admits Delegate txs
   only when the node's tip is at/above the gate (prevents mining them into
   blocks that would then fail the block gate).

5. **Apply-time weight update + atomic persistence**: in the same durable
   `WriteBatch` as the applying block, write `DELEGATION:<delegator>:<validator>`
   = new total (delegations are absolute values keyed by pair — last write wins,
   replay-safe). In-memory `delegations` updated the same way. If a Delegate tx's
   escrow output is missing/undersized, the BLOCK is rejected (fail-closed
   consensus rule, not an app-layer filter).

6. **Restart restore**: at node startup, load all `DELEGATION:` keys into the
   `delegations` map (mirrors `load_persisted_utxos`), then
   `rebuild_validator_schedule()`.

7. **Schedule rebuild**: after any block whose tx set contains a Delegate/
   Undelegate tx, rebuild the leader schedule from the updated effective stakes.

## 3. Explicit non-goals

- No slashing-on-delegation changes (slashing remains Phase-3 evidence-only).
- No reward routing to delegators (validator economics policy, QCP-026).
- Stake/Unstake/Proposal/Vote kinds stay frozen (this QCP activates delegation only).
- No migration of snapshot-populated delegations (none exist on live chains).

## 4. Verification plan

- Unit: escrow derivation determinism + collision-freedom; delegate-tx build/sign/
  verify; block gate below/above activation height; escrow-output fail-closed;
  undelegate round-trip weight; persistence + restart restore; schedule rebuild
  sensitivity (delegated 2x-min → 3:1 slots, matching the 2026-10-09 regression).
- Live: fresh 3-node fleet crosses height 8,000; A delegates to B; the schedule
  rebuild moves B's slots; /address shows escrow balances; restart restores the
  delegations map; undelegate returns coins; fleet stays in lockstep.

## 5. LIVE VERIFICATION (2026-10-13/14, release fleet, chain 1234)

Status: **VERIFIED LIVE** — commits e7b02e531, 48558ddf4, 0127d8a3f.

- Delegate 1 QNTO (1e9 base) from A's wallet to validator B: submitted BELOW the
  gate; the producer HELD it (liveness rule: premature Delegate txs are excluded
  from candidates, not mined-and-rejected — the first cut halted the chain at the
  gate and was fixed); at the crossing the tx flowed into the FIRST gate block
  (h=8,000). Escrow `650ed448…` = exactly 1,000,000,000; DELEGATION_UPDATED
  total=1,000,000,000.
- Undelegate 400M: mined h=14,939. Escrow = 598,499,999 = 1e9 − 400M − 1,500,001
  fee (EXACT); DELEGATION_UPDATED total=598,499,999 — the weight==escrow-coins
  invariant holds live.
- Restart restore: all nodes logged "Restored 1 persisted delegation(s) and
  rebuilt the validator schedule" on data-preserving restarts.
- Live-caught and fixed during verification (each with tests):
  (a) V1 id payload hardcoded kind=Transfer → Delegate ids failed canonical
  verification; (b) escrow derivation used the block's chain INDEX (0) instead of
  the tx's signed network chain id (1234) → every node rejected the first live
  delegate; (c) the producer needed the hold-below-gate filter (one premature tx
  otherwise halted block production); (d) the block path has TWO kind-freeze sites
  (is_valid_block AND is_valid_block_v2) — both carved out; (e) the undelegate
  accounting divergence (weight decremented, coins unmoved) fixed with the
  escrow-owned-inputs rule across ALL THREE verify variants; (f) weight delta =
  amount + fee so delegations[(d,v)] == escrow balance(d,v).

## 6. PRE-EXISTING OPS DEFECTS RECORDED (not part of this QCP — separate workstream)

Live fleet operations during verification reproduced and characterized the
containment-mode fork-resolution gap four times (restart races, joiner sync):

1. **Fork resolution on containment mismatch**: containment mode requires
   block.parent == THE single authoritative tip. A node that solo-mines a
   different block at a shared height (restart race) can never adopt the peer
   chain — arriving blocks fail "State parent is not current tip" forever. Needs
   real fork resolution (weight/height comparison at the common ancestor, tip
   switch, re-apply).
2. **Full-chain fallback re-request loop**: a divergent node's 45s delta request
   triggers the FULL chain (374 chunks x 40 blocks) EVERY round — a self-DoS that
   saturates peer rate limits (observed: B penalized A for the chunk flood and
   ignored A's BLOCK gossip -> chain halt). The fallback must be one-shot per
   (peer, tip) or aggressively rate-limited.
3. **Mid-chain joiner parking**: a fresh node joining a 15k-block chain parks
   ~12k blocks and the parent-unlock cascade did not converge within 15 min
   (chunk order is scrambled by the HashMap on the serve side; the unlock path
   needs investigation at this scale).

Interim ops procedure: staggered fresh launches (anchor node first, joiners
sync-gated) converge perfectly; a forked node is wiped and re-synced from a
healthy anchor.
