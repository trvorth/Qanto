# QCP-033: Finite, Understandable Emission Schedule (replace decorative 0.999 decay)

**Status:** Proposed — monetary policy; requires protocol sign-off before mainnet
**Created:** 2026-12-10
**Severity:** High (monetary policy / issuance schedule)
**Category:** Tokenomics / Emission

---

## 1. Abstract

The current emission schedule uses a per-period multiplier of **0.999 every
97.2 days**. Over the ~40 periods needed to approach the supply cap, the
multiplier only moves from 1.000 to about 0.961 — the "decay" is decorative
and does almost nothing. The result is an effectively flat 50 QNTO/block
issuance that runs until the 21B cap, with a halving curve that misleads
readers into thinking there is a meaningful schedule.

This proposal replaces it with a **flat issuance to a hard cap**: a fixed
per-block reward, no decay, and a hard stop at the 21B supply cap. The total
is finite and deterministic; the schedule is one sentence long.

---

## 2. Review of the current model (measured, not estimated)

Constants (`emission.rs`): `INITIAL_REWARD = 50` QNTO/block,
`HALVING_PERIOD = 8,400,000s` (~97.2 days), `HALVING_FACTOR_FIXED = 0.999`,
`COMMUNITY_ALLOC = 16.8B`, `GENESIS_PREFUND = 4.2B` (20%), cap 21B.

At the **default 1s block time** (8.4M blocks/period):

| Metric | Value |
|---|---|
| Period-0 gross emission | 420,000,000 QNTO / 97 days (~1.58B/yr) |
| Factor at period 40 | 0.999^40 = 0.9608 (only ~4% down) |
| Time to reach 21B cap | ~40 periods ≈ **10.7 years** |

**Correction to a common assumption:** this is **not** a 200-year schedule at
default block time. The 0.999 decay is so weak that issuance is effectively
flat for ~10.7 years before the cap binds. The "200 years" impression comes
from the asymptotic framing and the long period length, not from the actual
math.

There is, however, a **real landmine**: the dormant V2 constants
(`EMISSION_V2_PERIOD_BLOCKS = 270,967,742`, derived from a **31ms** target
block time) would mint ~13.5B in the first 97 days — the cap in ~4 months —
if V2 were ever activated. V2 is documented as dormant and not wired into live
block acceptance, but the constants are a trap.

---

## 3. Proposed schedule: flat issuance to hard cap

- **Reward:** flat `INITIAL_REWARD` (50 QNTO/block) for every block, **no decay**.
- **Stop:** issuance ceases when total supply reaches the 21B cap (already
  enforced via `max_remaining`). No emission after the cap.
- **Prefund:** unchanged at 4.2B (20%) at genesis.
- **Community pool:** the remaining 16.8B is emitted at 50/block until the cap.

Properties:

- **Total supply is fixed at 21B.** No schedule can exceed it.
- **One rule to explain:** "50 QNTO per block until 21B, then zero."
- **Finite.** The cap is the stop condition, not an asymptote.
- **Honest about wall-clock duration:** at 1s blocks the cap is reached in
  ~10.7 years; at 2s in ~21 years; at 31ms in ~4 months. The *supply* schedule
  is deterministic; the *calendar* duration depends on block production rate.
  If a fixed calendar end is required instead, add an optional timestamp
  hard-stop (see §5).

### Why not keep 0.999?

Because it communicates a decay that does not exist. A reader seeing "0.999
halving" expects meaningful scarcity over time; the math shows ~4% decline
over the entire emission. That is a documentation and credibility problem, not
just an aesthetic one.

---

## 4. Alternatives considered

| Model | Description | Trade-off |
|---|---|---|
| **Flat to cap (recommended)** | 50/block, no decay, stop at 21B | Simplest; total fixed; calendar duration varies with block time |
| Flat for fixed N years, then 0 | e.g. 10 years at a rate sized to 16.8B at 1s, then 0 | Fixed calendar end; under-emits if blocks are slower than nominal |
| Block-count based | 16.8B over a fixed number of blocks, then 0 | Exact total regardless of block time; needs a height/counter in the reward path (more invasive) |
| Real halving (0.5) | True halvings | With 50/block and 97-day periods, emits only ~840M total — cannot fund the 16.8B community pool |

The block-count variant is the most robust to block-time variation but
requires threading a counter/height into the reward path; it is noted as the
follow-up if a calendar-exact schedule is required.

---

## 5. Optional calendar hard-stop

If the community requires a fixed end date regardless of block rate, add an
`emission_end_timestamp`: reward returns 0 after it. This must be set in the
genesis/config and is consensus-visible. Recommended value to be decided by
sign-off; the flat-to-cap model needs no such constant.

---

## 6. Dormant V2 constants

`EMISSION_V2_PERIOD_BLOCKS` assumes 31ms blocks. If V2 is ever activated, it
must use the same flat-to-cap rule and a block-time-correct period count, or it
will mint the community pool in ~4 months. This proposal recommends either
keeping V2 dormant or correcting its period constant to the production block
time before activation.

---

## 7. Acceptance criteria

1. Reward is flat at `INITIAL_REWARD` for every block before the cap (no decay).
2. Supply never exceeds 21B; issuance stops at the cap.
3. A test asserts the reward at genesis == 50*scale and remains 50*scale for
   several periods (no decay).
4. A test asserts supply stops at the cap.
5. The dormant V2 period constant is either corrected or explicitly documented
   as unusable with production block times.

---

*Reference: `Protocol_Core/qanto-node/src/emission.rs`
(`INITIAL_REWARD`, `HALVING_PERIOD`, `HALVING_FACTOR_FIXED`,
`EMISSION_V2_PERIOD_BLOCKS`), `calculate_reward`.*
