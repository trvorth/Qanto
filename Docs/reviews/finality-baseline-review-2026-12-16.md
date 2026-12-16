# Finality Baseline Review — 2026-12-16 (independent, read-only)

**Scope:** `finality.rs` (826 lines) + `distributed_consensus_tests.rs` (3,735 lines), merged dormant via `a85c009` from `f0-baseline-core`.
**Verdict:** PASS WITH CONDITIONS — **safe to leave dormant as-is**; triple containment verified (`finalize_blocks` has zero callers; the engine's DAG weak-ref is permanently null so every call fails closed; `FinalityVote`/`FinalityCertificate` have no network surface). Live finality is QCP-019 `FsFinalityAggregator`.

## MUST-FIX before any activation QCP

1. **[C1] Equivocation is slash-and-count, not reject** — an equivocating vote counts toward the second block's quorum; two conflicting blocks can both seal in one round (`finality.rs:126-167,246-249`). Reject equivocating votes; keep evidence finalized-aware; make scan+insert one atomic critical section (**[C2]** TOCTOU + post-finalization evidence destruction at `:326-329`).
2. **[H1] No round-currency / block-existence / timestamp validation** in `submit_vote` — stale or fabricated block IDs finalize normally.
3. **[H2] Finality state is memory-only** — restart wipes it; persist the finalized set or formally adopt recovery-from-genesis.
4. **[H3] Equivocation predicate conflicts with DAG semantics** — one round legitimately holds multiple blocks; define the vote-slot identity first.
5. **[M1/M2/M3/M5] Wiring + accounting**: single-slash (currently double), error-tolerant `process_equivocations` (evidence destroyed on first error), bound `pending_votes` (O(n²) scan, no eviction), checked stake sums.
6. Wire-up: construct the engine with a real `Arc::downgrade(&dag)`; make `set_persistence_writer` callable.

## Quorum math (independently re-verified)

`Q = T - T/3 + (1 if T%3==0 else 0)` = floor(2T/3)+1 for all T in 0..5000; overflow-safe; fails closed at T=0; any two same-round quorums intersect in strictly > T/3 stake. The strict >2/3 core is correct.

## Harness quality (52 tests)

Far above non-panic — exact quorum boundaries per residue class, quorum-intersection invariant, partition-heal-replay. Gaps found and ACTIONED: `test_quorum_boundary_n1` was compiler-dead (missing `#[tokio::test]`) **and** built its validator below `MIN_VALIDATOR_STAKE`; revived and fixed 2026-12-16 — the n=1 edge now runs and passes. Remaining known gaps (documented, non-blocking): T2 legacy DropVote is a no-op, T3 equivocation tests assert disjunctions, no slashing encode/decode round-trip test.

## Test counts at review time

52/52 distributed_consensus; 75/75 finality lib tests. The n=1 fix postdates this review's runs (see commit).
