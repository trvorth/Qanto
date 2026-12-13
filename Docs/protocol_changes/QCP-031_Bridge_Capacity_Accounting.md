# QCP-031: Bridge Claim Capacity Accounting Must Be Populated

**Status:** Implemented (2026-12-13) — the capacity gate is live-capacity
accounting over registered, verified source-chain lock receipts; see section 7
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

## 7. Implementation notes (shipped)

Shipped in `Protocol_Core/qanto-node/src/qantodag.rs`, `rpc_backend.rs`,
`node.rs`:

| What shipped | Where | Behaviour |
|---|---|---|
| Lock-receipt registry | `qantodag.rs` — `BridgeLockReceipt`, `QantoDAG::bridge_lock_receipts` (`Arc<RwLock<HashMap<String, BridgeLockReceipt>>>`, key `source_chain:eth_tx_hash` = the composite claim key), initialized in every `QantoDAG` constructor and carried through `Clone` | A claim can only consume capacity that a verified observation of exactly its own lock event created; receipt checks: must exist, must not be consumed, recipient and amount must match the verified claim event |
| Verification helper extraction | `qantodag.rs` — `verify_bridge_source_proof(&self, tx) -> Result<BridgeLockEvent, QantoDAGError>` (`BridgeLockEvent = { source_chain, eth_tx_hash, recipient, amount }`) | The claim path's crypto verification moved verbatim out of `process_bridge_claim`; the F-020 consensus-lock acquisition stays in the claim path so the helper is callable while it is held. Exactly one parse of every metadata field (the duplicate `bridge_merkle_proof` read is gone); all error messages unchanged |
| Live-capacity gate | `qantodag.rs` — `process_bridge_claim` gate changed from `total_claimed.saturating_add(amount) > total_locked` to `amount > total_locked` | `total_bridge_locked` is the LIVE sum of unconsumed receipts; `total_bridge_claimed` is lifetime telemetry (still incremented on success, same error message) |
| Paired decrement | `qantodag.rs` — after the mint succeeds: receipt marked `consumed = true` and `total_bridge_locked.saturating_sub(amount)` | Section 3.3's release path: a redeemed claim frees its capacity instead of permanently consuming it (`BRIDGE LOCK RELEASE` info log) |
| Capacity creation | `qantodag.rs` — `register_bridge_lock_receipt(&self, tx)`: runs the SAME verification as the claim path (no new trust model), then inserts the receipt with `consumed: false` and `total_bridge_locked.saturating_add(amount)` under one atomic write acquisition (dedup rejects `Bridge lock receipt already registered`) | Section 3.2's explicit lock receipt: capacity exists only where a verified source-chain lock observation exists (`BRIDGE LOCK RECEIPT` info log) |
| Replay protection | Two layers: the existing claim-dedup map (`claim_key` → processed) and receipt `consumed` flags; plus the verifier-engine nonce-replay tolerance | Re-verifying the SAME canonical message across register → claim is expected: the engine refuses a second verification of one message (`ReplayDetected`), so the helper tolerates that rejection ONLY when `bridge_verifier.is_replay(message_id)` proves the engine already fully verified (structure + 14/21 ML-DSA-65) this exact content-hash message. Any other rejection stays fail-closed |
| New RPC intake route | `rpc_backend.rs` — `handle_bridge_lock_registration(dag, _utxos_arc, BridgeMintRequest) -> BridgeLockRegistration { tx_id, source_chain, source_tx_hash, amount }`; `node.rs` — `POST /bridge/lock-receipt` (`handle_bridge_lock_receipt_registration`, `ApiError`-shaped 400 on rejection) | The relayer reports each observed lock with the same payload shape the claim path uses; registration never mints |
| Regression coverage | `qantodag.rs` tests — `qcp031_lock_receipt_lifecycle` (claim without receipt rejected → registration creates capacity → claim mints → locked decremented + receipt consumed → replayed claim rejected → duplicate registration rejected); the direct-set e2e test now registers its receipt and asserts the paired decrement; `security_tests.rs` — capacity-gate and replay tests rebuilt to pass a fully verified bundle | Section 5's acceptance criteria, including the previously missing POSITIVE case |

---

*Reference: `Protocol_Core/qanto-node/src/qantodag.rs`
(`register_bridge_lock_receipt`, `verify_bridge_source_proof`,
`process_bridge_claim`, `total_bridge_locked`, `bridge_lock_receipts`).*
