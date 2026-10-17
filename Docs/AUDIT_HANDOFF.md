# Qanto Protocol — External Audit Handoff Package

**Prepared:** 2026-10-17
**Purpose:** everything an external auditor needs to start a full-stack review
from the current HEAD, without reverse-engineering months of remediation
history from the git log.
**HEAD at preparation:** ~202 commits ahead of `origin/main` (push gated on
the owner's word); all work committed on `main`, clean tree.

---

## 1. Current state in one paragraph

Qanto is a Rust L0 with Qanto-native post-quantum cryptography only (ML-DSA-65
signatures, QantoHash/qanhash32x everywhere; no sha2/sha3/k256 in consensus
paths). The testnet runs as a 3-validator fleet (durable bootstrap:
`Scripts/testnet/`, fleet at `~/.hermes/testnet-fleet/`), currently ~17.9k
blocks in 3-way lockstep with the fork-choice machinery autonomously curing
the frequent 1-deep view-boundary races of the 1s block time. Workspace
tests: **352/0** in `qanto-node` lib (incl. 4 proptest property suites),
**1,522/0** workspace-wide at the last full sweep.

## 2. Scorecard (the honest ledger)

`Docs/SCORECARD.md` — 19 domains, headline 96/100, never rounded up; every
row cites commits and live evidence. Key domains: Consensus Safety **65**,
Consensus Liveness **90**, Cryptography **72**, DoS Resistance **60**, State
Sustainability **40**. The scorecard's discipline: a domain score moves only
with committed, evidenced work; stale claims are corrected rather than kept.

## 3. What changed since the 2026-07-31 external audit

The prior external audit (`EXTERNAL_AUDIT_REPORT_2026-07-31.md`) and the
continuous-remediation summary (`AUDIT_SUMMARY.md`) predate the following —
each item is committed with evidence in the message and the QCP doc:

| Workstream | Commits | Live proof |
|---|---|---|
| QCP-021 UTXO-escrow delegation (activation-gated, restart-restored) | QCP-021 doc trail | mined at the gate height exactly; escrow arithmetic exact |
| QCP-022 Phase 1 — six fork-race prevention mechanisms | `10fc76f97` | 4× simultaneous-launch convergence; joiner catch-up with zero blocks mined below tip |
| QCP-022 Phase 2 — block-undo + fork choice (the committed-fork cure) | `907cd0b35` | 1-block fork autonomously undone + majority adopted, no operator |
| FSCP finality x reorg guard (finalized blocks refuse undo) | `0bdef808a` | property-proven iff-invariant |
| Fee-malleability closure (V2 full-payload signing + regression pins) | `99f387680`, `605d2914d` | tamper tests both paths; wallet journey exact arithmetic |
| Outbound gossip quota (amplification protection) | `8b6e318bc` | 12k+ blocks, zero quota trips |
| Property-based verification of the reorg machinery | `3369fbe4f` | 192 generated cases, 4 invariants |
| QCP-016 epoch-rent, DORMANT + owner-ratified | `8d2c43dcf`, `eeda1af31` | sentinel silent on the live fleet |

## 4. Known-open items (auditors should verify, not discover)

The honest TODO ledger — every known gap, with its owner-gated status:

1. **FSCP round-timeout tuning** (QCP-019 §3.2: 5s/retry at production scale)
   — inactive while FSCP is dormant at its sentinel.
2. **Slashing enforcement beyond evidence collection** — the aggregator
   records drainable evidence; on-chain enforcement is a follow-up.
3. **Epoch-rent activation checklist** (QCP-016): set the height, wire
   servability enforcement into the verify paths, finalize post-activation
   state-bytes accounting. All dormant at the sentinel by design.
4. **Machine-checked formal proofs** (TLA+/Coq) — the property-based suites
   (`reorg_property_tests.rs`) are the current verification ceiling.
5. **Crypto agility mechanism** — alternate PQ suites are KAT-verified; the
   suite-negotiation/activation plumbing is a design item.
6. **Bridge** (QCP-018): k256+sha3 retained for the EVM side by owner-approved
   carve-out; the verifier engine is wired into the DAG.

## 5. Evidence map for an auditor's first day

- **Live fleet:** `Scripts/testnet/fleet-launch.sh` (two-pass bootstrap);
  health via `/blocks?limit=1&offset=0` `.total` on ports 8181/8183/8185;
  logs under `~/.hermes/testnet-fleet/logs/` — grep `FORK_CHOICE`,
  `REORG_EXECUTED`, `STATE_RENT`, `BOND_POSTED`.
- **Consensus-critical code:** `qantodag.rs` (add_block's atomic WAL batch,
  undo-record capture), `reorg.rs` (undo_block, try_fork_choice),
  `reorg_property_tests.rs` (invariants P1–P4).
- **Signature coverage:** `transaction.rs` — `signing_payload_for_transaction`
  is the security boundary; tamper regression tests pin both paths.
- **Rate limiting:** `p2p.rs` — inbound `GossipRateLimiters` (per-peer,
  strike/penalty) and outbound `OutboundGossipQuota` (per-topic).
- **Activation gates (consensus purity):** every rule is a pure function of
  block height/timestamp — `TREASURY_ACTIVATION_HEIGHT` (treasury.rs),
  `DELEGATION_ACTIVATION_HEIGHT` (delegation.rs), `RENT_ACTIVATION_HEIGHT`
  (state_rent.rs), the FSCP sentinel. No node-local mutable consensus state.
- **Testnet reproducibility:** `Scripts/testnet/build_genesis.py` reproduces
  the genesis manifest hash byte-identically; `dump_default_config` example
  serializes `Config::default()` as the only config template.

## 6. Remediation history discipline

Change control: commits land as work completes with evidence in the message;
no provenance-less WIP is ever committed; a narrow patch never carries large
untracked files. The 2026-10-10 chain-halt incident (an uncommitted supply-cap
experiment reaching the fleet binary) is the recorded reason consensus rules
must be pure functions of block data — auditors should test this invariant
against any height-gated logic they find.
