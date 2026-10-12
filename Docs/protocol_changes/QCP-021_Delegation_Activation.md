# QCP-021: Delegation Activation (UTXO-Escrow)

Status: **IMPLEMENTING** (user-approved design 2026-10-12: UTXO-escrow + activation height gate)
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
