# QCP-031: Bridge Claim Capacity Accounting Must Be Populated

**Status:** Proposed — blocks the BSC launch (a claim that is otherwise valid is
rejected because the capacity gate can never pass)
**Created:** 2026-12-08
**Author:** Protocol Engineering
**Severity:** High (P1 — blocks the bridge end to end)
**Category:** Bridge / Accounting

---

## 1. Abstract

`QantoDAG::process_bridge_claim` enforces a capacity gate:

```
if total_claimed.saturating_add(amount) > total_locked { /* reject */ }
```

`total_locked` is incremented only by `process_bridge_lock`. That function has
**zero call sites in the production tree** — every occurrence of
`total_bridge_locked` outside its initializers is a read, or a write inside a
test. `total_locked` therefore stays at its initial value of `0`
(`qantodag.rs:1788`), and **every real claim is rejected** with
`exceeds available bridge locked capacity (locked: 0, ...)`.

A second problem compounds it: the BSC-side lock never increments this counter,
so BSC → Qanto claims are structurally unable to pass even after the counter is
populated, unless the accounting is reworked to reflect locks observed on the
source chain.

---

## 2. Evidence

| Fact | Location |
|---|---|
| Gate reads `total_locked` | `Protocol_Core/qanto-node/src/qantodag.rs:6697-6706` |
| Increment site (uncalled) | `qantodag.rs:6634-6635` (`process_bridge_lock`) |
| Initial value | `qantodag.rs:1788` (`total_bridge_locked: 0`) |
| Call sites | none in production — verified by `grep -rn 'process_bridge_lock'` across `Protocol_Core/` |

`grep -rn 'process_bridge_lock' Protocol_Core/` returns the definition and its
own internal uses only; no caller exists.

---

## 3. Design

Three distinct problems, three distinct fixes:

**3.1 Make the counter live.** Wire `process_bridge_lock` to the path that
observes a source-chain lock event. The minimum correct wiring is to increment
`total_locked` when a lock is detected on a tracked source chain, and decrement
it when the corresponding claim succeeds (the funds have left the lock and been
minted on Qanto).

**3.2 Make BSC-derived locks visible.** BSC-side locks are observed by the
relayer, not by the node. Either the relayer reports each observed lock to the
node (new RPC/message), or the node derives locks from the same source the
relayer reads. The honest option is the former: an explicit lock-receipt with
`(chain_id, tx_hash, amount, recipient)` that the node validates against the
source chain before incrementing.

**3.3 Define the release path.** When a claim succeeds, the lock must be
released, or the capacity is permanently consumed and the bridge deadlocks
after the first redemption. This requires a paired decrement, not just an
increment.

---

## 4. Consequences of doing nothing

- BSC → Qanto claims never succeed (capacity 0).
- After the first successful claim (once fixed), a missing release decrements
  nothing, so total locked drifts and the bridge eventually rejects further
  claims for the same asset.

The failure is fail-closed (rejection, not theft), which is why this is
liveness, not a security incident.

---

## 5. Acceptance criteria

1. A claim on a tracked source chain is accepted when a valid lock receipt has
   been registered and capacity exists.
2. A claim without a matching lock receipt is rejected (no bypass).
3. A successful claim decrements the corresponding lock exactly once.
4. Replaying the same lock cannot double-spend capacity (lock id consumed).
5. Regression test asserts the gate **accepts** a valid claim — the current
   suite has no positive case, which is why the defect survived.

---

## 6. Scope note

This proposal does not change the signature scheme (that is QCP-032) and does
not change the supported source-chain set (that is QCP-029). It is confined to
accounting and lock lifecycle.

---

*Reference: `Protocol_Core/qanto-node/src/qantodag.rs`
(`process_bridge_lock`, `process_bridge_claim`, `total_bridge_locked`).*
