# QCP-028: Round-Timeout Leadership Rotation (Offline-Leader Liveness)

**Status:** LIVE — implemented in commit `ec77ef870`, live-proven on a 3-node fleet
**Created:** 2026-10-11
**Author:** Protocol Engineering
**Severity:** High (liveness — chain halts when the designated leader is offline)
**Category:** Consensus / Leader Schedule

---

## 1. Abstract

The leader schedule selects a single designated leader per block height. Under
the original rule, that leader was fixed by height alone, so a chain **halted
whenever the designated leader for the next height was down** — every fleet
restart wedged at the missing validator's slot. This proposal replaces the
height-only schedule with a **single leader per (height, view)** pair, where the
view advances deterministically from the parent block's timestamp. A node whose
designated leader is unreachable is now superseded within one round of views,
restoring liveness without introducing forking.

---

## 2. Problem

Live observation (2026-10-11, 4 occurrences across fleet restarts):

- The chain halts at the height whose designated leader is offline.
- The halt is not transient: every node independently refuses to mine the
  height because the leader is unavailable, and there is no fallback.
- Recovery requires manual intervention and a fleet restart.

Root cause: the leader selection had **no view dimension**. There was exactly one
candidate per height, so "no leader available" and "no way to progress" were the
same condition.

---

## 3. Design

### 3.1 Leader per (height, view)

```
leader(h, view) = schedule[(h + view) % N]
```

where `N` is the active validator set size and `view` is a deterministic
counter that advances as the round timeout expires.

### 3.2 View determination

A block's view is derived from its **parent-relative timestamps**, not from wall
clock, so all honest nodes compute the same view without a shared clock:

```
proven_view(parent_ts, block_ts) = rounds of LEADER_ROUND_TIMEOUT_SECS
                                  elapsed between parent_ts and block_ts
```

A node that cannot produce a block in time simply moves to the next view, where
a different validator is designated. Views are proven by the block's own
parent-relative timestamps, which are themselves validated by the existing
timestamp rules — the derivation cannot be used to fabricate a view.

### 3.3 Backward compatibility

**View 0 is byte-identical to the pre-QCP-028 rule.** When `view == 0` the
selection reduces to the original single-leader-per-height rule. This means any
block already accepted under the old schedule remains valid, and the change is
not a fork for nodes that have not yet adopted the new rule.

---

## 4. Determinism

Leader selection is a pure function of `(schedule, height, view)`. The view is
derived from block timestamps already committed in the parent. Therefore:

- Two honest nodes with the same parent block compute the same leader.
- No randomness, no peer-state dependence, no local-clock dependence.
- The rule is pinned by determinism tests (`view_zero_leader_is_exactly_the_plain_rotation`,
  `view_advances_leadership_deterministically`, `proven_view_counts_whole_round_timeouts_from_parent`,
  `offline_leader_is_replaced_within_one_round_of_views`).

---

## 5. Acceptance criteria and live evidence

| Criterion | Evidence |
|---|---|
| Offline leader does not halt the chain | Node C killed → A/B continued on ONE shared chain (`A∩B = 614`, zero divergence); C's slots taken over after the 30s round |
| Automatic re-convergence | C restored → automatic re-convergence (transient 0) |
| Full rotation when all healthy | All 3 up → 156 blocks/min, full rotation |
| No new forking family | Zero divergence across the live test |
| Liveness score | Unchanged at 90 — the run is doing its job |

The first (pure-set) design was **falsified by its own live test** (divergent
parallel chains) and replaced by the view-based design before commit. Recorded
as a design lesson: an untested variant of a liveness fix must not ship.

---

## 6. Follow-up

FSCP Phase-4 governance supersedes this with signed timeout certificates when
activated. This QCP documents the current interim rule only.

---

*Reference: `Protocol_Core/qanto-node/src/qantodag.rs`, `leader_for_height_view`,
`proven_view`, and the `determinism_tests` module.*
