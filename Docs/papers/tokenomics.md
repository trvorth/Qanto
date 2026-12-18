# The Qanto Token Economy: A Formal Specification of Implemented Tokenomics

**Paper version:** 1.0-draft
**Date:** 2026-12-19
**Status:** Draft for internal review — not externally published
**Evidence base:** source code in `Protocol_Core/`, deployed contract sources in `SmartContracts/contracts/`, and the protocol-change record in `Docs/protocol_changes/`, at the commit this branch was drafted from.

> **Method statement.** This paper describes what the Qanto protocol **actually implements**, not what is proposed or marketed. Every numeric claim carries a citation to code (`file:line`), a deployed contract, a test, or a verified review document. Claims that could not be located in code are marked **[UNVERIFIED]** and excluded from every quantitative conclusion. Where a document (whitepaper, guide, or QCP) contradicts the code, the contradiction is recorded in §9 and Appendix B. Per the canonical-implementation rule in `Docs/guide/TOKENOMICS.md` ("if this document and the source disagree, the source wins"), code is treated as ground truth throughout.
>
> **Units.** The native token is **QNTO** with **9 decimal places**: `DECIMALS_PER_QAN = 9`, `SMALLEST_UNITS_PER_QAN = 1_000_000_000` (`Protocol_Core/qanto-node/src/transaction.rs:133-135`), scale constant `Q_SCALE = 1_000_000_000` (`Protocol_Core/qanto-node/src/lib.rs:151`), both pinned by compile-time assertions (`transaction.rs:167-169`, `emission.rs:74`). Code comments variously say "QAN" and "QANTO"; both denote the same 9-decimal unit. All amounts below are given in QNTO with base-unit (1e-9 QNTO) precision where relevant.

---

## Abstract

Qanto (QNTO) is the native asset of a hybrid PoW/pos-finality DAG protocol with post-quantum (ML-DSA-65) transaction signatures. This paper formalizes the token economy **as implemented**. Total supply is sealed at 21,000,000,000 QNTO by compile-time assertion (`lib.rs:162,172-175`), with 20% (4.2B QNTO) prefunded at the V2 genesis into two auditable accounts (15% Ecosystem & Development, 5% Public Liquidity; `config/genesis.json`) and the remaining 80% (16.8B QNTO) designated as the community emission pool (`lib.rs:162-190`). Live block production pays a consensus-constant subsidy of **100 QNTO per block** (`qanto-consensus-primitives/src/consensus_parameters.rs:69`), enforced as a pure function of the block after a governance-mutability defect was removed (SCORECARD domain 4); the 10% treasury split of every coinbase is live since height 51,341 (`treasury.rs:33`, live-verified in SCORECARD domain 18). Transaction fees combine a 1-base-unit anti-spam floor with a deterministic state-bytes storage component of 5,000 base units/byte (`transaction.rs:78,90,104-122`), enforced identically in the mempool and block-validation paths. Consensus security rests on a 50-QNTO minimum validator stake with stake-weighted leader slots and UTXO-escrowed delegation (`qantodag.rs:121`, `delegation.rs:25`); the equivocation-slashing subsystem exists (event schema, persistence, percentage math) but is dormant with the finality engine it belongs to (`Docs/reviews/finality-baseline-review-2026-12-16.md`). Governance is two-layer: a Phase-1 **advisory** on-chain proposal/vote channel whose enacted rules can never touch consensus-visible parameters (`governance_tx.rs:25-33`), and a deployed OpenZeppelin Governor (10,000-QNTO proposal threshold, 10% quorum) that is not yet wired to QNTO voting power (QCP-023 §0.4). The bridge operates on verified lock receipts with live-capacity accounting and paired release (QCP-031), and the BSC-side token enforces the same 21B cap via a revert-on-overflow mint (`QANTO.sol:36,103-111`). We record honestly where the implemented economy is thinner than its documentation: no quorum-vs-supply check in the advisory tally, a dormant slashing subsystem, a dormant finality engine, and no cumulative-supply gate in the live mint path (per-block bounds only).

---

## 1. Introduction

### 1.1 Purpose and scope

Qanto's economic documentation has historically drifted between three registers: marketing (the whitepaper), proposal (QCP documents, several of which were never implemented), and code. This paper consolidates the third register into a single citable reference. It covers: the supply model (§2), the emission schedule actually enforced by consensus (§3), the fee model (§4), staking and delegation economics (§5), governance economics (§6), bridge economics (§7), and security considerations (§8). §9 lists limitations and documentation contradictions; §10 is a file:line reference index; Appendix A maps every quantitative claim to its evidence; Appendix B lists claims from earlier documents that the code contradicts.

### 1.2 Design goals

Three design goals shape the implemented economy:

1. **Fair launch (no 100% genesis prefund).** The V1 genesis prefunded 100% of supply, leaving zero issuance-based security budget — recorded as critical audit finding F-002 and repaired by QCP-011/QCP-017. The V2 genesis activated by `ACTIVATION_HEIGHT = 1` (`consensus_parameters.rs:34`) prefunds exactly 20% and reserves 80% for rule-bound emission; this invariant is enforced by compile-time assertion (`lib.rs:186-195`: `GENESIS_PREFUND == MAX_TOTAL_SUPPLY / 5` and `GENESIS_PREFUND < MAX_TOTAL_SUPPLY`). SCORECARD domain 17 scores the result: "V2 genesis: 80% supply via emission, 20% prefund (15% EcoDev + 5% Liquidity). No 100% prefund" (`Docs/SCORECARD.md`, Fair-Launch Integrity row).
2. **Post-quantum security.** Transaction signatures are ML-DSA-65; account addresses are derived from 1,952-byte public keys (`treasury.rs:300-301` notes key-derived identities "require the 1952-byte ML-DSA-65 length"). The P2P transport derives channel secrets from a hybrid of ML-KEM-768 and classical P-256 ECDH, explicitly for harvest-now-decrypt-later resistance (`Protocol_Core/qanto-core/src/hybrid_kex.rs:1-8`, self-check at `p2p.rs:1296-1302,1361`). §8.1 covers the economic consequence: state pricing is deliberately decoupled from wire size because the ~19 KB signatures are not retained state (`transaction.rs:97-103`).
3. **AI-governed rules, subordinate to consensus purity.** The SAGA subsystem maintains an epoch-rule map (karma, council, feedback parameters) that governance proposals may mutate within whitelisted numeric bounds (`saga.rs:4245-4287`). The architectural rule — learned from the 2026-10-10 chain wedge at height 72,081 (`Docs/SCORECARD.md` domain 4) — is that **no consensus-visible parameter may be governance-mutable or read node-local state**: the block subsidy was converted to a pure protocol constant for exactly this reason (`qantodag.rs:111-119`; `consensus_parameters.rs:60-72`), and SAGA's own documentation states its mutable-rule whitelist "deliberately excludes every consensus-visible parameter" (`governance_tx.rs:30-33`). The AI layer therefore governs advisory economics (karma, scheduling weights) while monetary parameters change only through protocol changes (QIP/QCP).

### 1.3 Terminology

| Term | Definition (as implemented) |
|---|---|
| QNTO / base unit | Native unit; 1 QNTO = 10^9 base units (`transaction.rs:133-135`) |
| Subsidy | Newly minted coinbase value permitted per block, bounded by `BASE_BLOCK_SUBSIDY_BASE_UNITS` (`consensus_parameters.rs:77`) |
| Coinbase reward | `total transaction fees + subsidy`, split 10% treasury / 90% producer (`treasury.rs:324-331`, `qantodag.rs:1201-1222`) |
| Effective stake | Self-stake + stake delegated **from others** (self-delegation excluded to prevent double counting) (`qantodag.rs:6435-6457`) |
| Treasury | Protocol-owned account derived from a domain-separated hash preimage, not a literal address (`treasury.rs:295-312`) |
| Community pool | The 80% of cap reserved for emission: `COMMUNITY_ALLOC = 16.8B QNTO` (`lib.rs:164`) |

---

## 2. Supply model

### 2.1 The sealed cap

Total supply is capped at **21,000,000,000 QNTO** = `21_000_000_000 * Q_SCALE` base units:

```rust
pub const MAX_TOTAL_SUPPLY: u128 = 21_000_000_000 * Q_SCALE;   // lib.rs:162
```

The cap is sealed at three independent layers:

1. **Rust kernel, compile time.** The three allocations must sum exactly to the cap or the crate does not build (`lib.rs:170-175`), and `emission.rs` independently asserts `TOTAL_SUPPLY == 21_000_000_000 * 1_000_000_000` (`emission.rs:17,61`). The genesis-document builder emits these constants verbatim, including `maxSupplyBaseUnits = 21_000_000_000_000_000_000` (`lib.rs:198-205`).
2. **Genesis document.** `config/genesis.json` declares `protocolVersion: 2`, `tokenomics.maxSupply = "21000000000"`, `tokenDecimals: 9`, `smallestUnitsPerQanto: "1000000000"`, and exactly **two** allocation accounts whose base-unit amounts sum to 4.2e18 (the 20% prefund).
3. **BSC representation.** The bridged token enforces the same ceiling in `_mintChecked`: `uint256 remaining = MAX_SUPPLY - totalSupply(); if (amount > remaining) revert SupplyCapExceeded(amount, remaining);` (`SmartContracts/contracts/QANTO.sol:103-111`, error declared at `:48`), with `MAX_SUPPLY = 21_000_000_000 * 10 ** 9` (`:36`) and 9 decimals on every chain (`:72-74`). Minting is additionally bounded by `MAX_MINT_AMOUNT = type(uint128).max` — the ceiling the Rust relayer itself enforces (`:20-24,44`).

### 2.2 Genesis allocation

The allocation actually compiled into the node (`lib.rs:162-190`):

| Allocation | Constant | Share | Amount (QNTO) | Disposition |
|---|---|---|---|---|
| Community emission pool | `COMMUNITY_ALLOC` | 80% | 16,800,000,000 | Not created at genesis; released only by rule-bound emission (§3) |
| Ecosystem & Development | `ECO_DEV_ALLOC` | 15% | 3,150,000,000 | Prefunded at genesis (`genesis.json` role `ecosystem-development`) |
| Public Liquidity | `LIQUIDITY_ALLOC` | 5% | 1,050,000,000 | Prefunded at genesis (`genesis.json` role `liquidity`) |
| **Genesis prefund** | `GENESIS_PREFUND` | **20%** | **4,200,000,000** | `ECO_DEV_ALLOC + LIQUIDITY_ALLOC` (`lib.rs:184`) |

Compile-time proofs: `COMMUNITY_ALLOC + ECO_DEV_ALLOC + LIQUIDITY_ALLOC == MAX_TOTAL_SUPPLY` (`lib.rs:172-175`); `GENESIS_PREFUND == MAX_TOTAL_SUPPLY / 5` (`lib.rs:188-191`); `GENESIS_PREFUND < MAX_TOTAL_SUPPLY` — "a genesis prefund of 100% leaves nothing to emit" (`lib.rs:192-195`). A test asserts the prefunded manifest total equals `GENESIS_PREFUND` and is strictly below the cap (`lib.rs:275-276`), and that no single allocation equals the whole supply (`lib.rs:283`).

There is **no team allocation and no discretionary mint key** in the sealed constants (the earlier draft schedules describing one are void — `Docs/guide/TOKENOMICS.md` "Supersedes an earlier schedule" note; see Appendix B).

### 2.3 Where the cap is — and is not — enforced at runtime

- **Emission models (test/reference).** The V1 `Emission::update_supply` clamps `current_supply` at `total_supply` and stops issuance ("Entering non-inflationary phase") (`emission.rs:581-600`); the V2 engine rejects persisted state whose cumulative subsidy exceeds `EMISSION_V2_COMMUNITY_CAP` with `CommunityCapExceeded` (`emission.rs:81-83,203-208,196-215`) and clamps the final emission period to the exact remaining budget (`emission.rs:259-293`).
- **Live consensus path.** The live accept path bounds issuance **per block** — a coinbase whose subsidy exceeds `BASE_BLOCK_SUBSIDY_BASE_UNITS` is rejected, and the credit surplus (newly minted value) may not exceed `total_fees + base_subsidy` (`qantodag.rs:3478,3493-3506,3517-3533`). The live path performs **no cumulative-supply check**: `calculate_reward`/`update_supply` have zero production call sites (verified by grep across `Protocol_Core/`), and the DAG holds a `legacy_full_supply_with_timestamp` Emission instance purely as genesis bookkeeping (`qantodag.rs:1739-1743`). The practical ceiling is therefore 100 QNTO/block (§3.1) rather than a runtime cumulative cap — recorded as a limitation in §9.5.

---

## 3. Emission schedule

### 3.1 The live rule: a consensus-constant per-block subsidy

The only subsidy value consensus may use is:

```rust
pub const BASE_BLOCK_SUBSIDY_QAN: u128 = 100;                       // consensus_parameters.rs:69
pub const BASE_BLOCK_SUBSIDY_BASE_UNITS: u128 =
    BASE_BLOCK_SUBSIDY_QAN * QANTO_SCALE;                           // consensus_parameters.rs:77
```

i.e. **100 QNTO per block** (100 × 10^9 base units). Enforcement is a pure function of the block at every consensus site:

- The subsidy upper bound: the coinbase subsidy (`block.reward − total_fees`, extracted at `qantodag.rs:3478`) is rejected when it exceeds the constant: `if subsidy > base_subsidy_for_check { reject "Block subsidy … exceeds maximum allowed …" }` (`qantodag.rs:3493-3506`).
- The balance-conservation bound: `credit_surplus ≤ total_fees + base_subsidy` (`qantodag.rs:3517-3533`).
- The coinbase construction path reads the same constant (`qantodag.rs:1201`), as do both validation paths (`qantodag.rs:4768,5413`).

A dedicated regression test proves subsidy validation is independent of node-local SAGA governance state: it builds a block at the protocol subsidy, deliberately diverges the node-local rule, and requires the block to still validate (`qantodag.rs:11510-11650`, test fn at `:11529`). History: the subsidy was previously read from an in-memory, non-persisted `f64` governance map — the mechanism of the 2026-10-10 wedge at h=72,081 (`Docs/SCORECARD.md` domain 4; fix recorded as commit `1f1c8c3d8`). Changing the subsidy now requires a QIP/QCP that changes the constant (`consensus_parameters.rs:60-71`).

**At the configured 1-second target block time** (`config.rs:484`, `target_block_time: 1000` ms), 100 QNTO/block implies a maximum gross issuance of 8,640,000 QNTO/day and ~3.1548B QNTO/year while the community pool lasts; the 16.8B community pool would take ≥ 5.3 years at that maximum rate. These are arithmetic consequences of the two cited constants, not separately measured quantities. Note the observed production cadence is difficulty- and persistence-bound (8–16 blocks/min at scale, SCORECARD domain 13), so realized issuance tracks block production, not the configured target.

### 3.2 Treasury routing (live)

Every coinbase at/above `TREASURY_ACTIVATION_HEIGHT = 51,341` (`treasury.rs:33`) is split by a deterministic integer rule — `reward / 100 * 10` to the treasury, exact remainder to the producer, so shares always sum to the reward (`treasury.rs:318-331`, `split_reward` at `:324`). The split is enforced at three sites: coinbase construction (`qantodag.rs:1201-1222`) and both coinbase validation paths (`qantodag.rs:4790`, `5480-5486`). The treasury address is not the draft's literal `qanto1treasury…` placeholder (`treasury.rs:17`, explicitly called a placeholder at `:295-299`); it is derived from the domain-separated preimage `QANTO\0TREASURY\0` ‖ scheme ‖ chain-id ‖ ML-DSA-65 suite ‖ zero-length key (`treasury.rs:306-312`), making it replay-proof and non-colliding with key-derived accounts. Live verification: the 3-node fleet crossed height 51,341 and accrued 6,940+ QNTO at exactly 10 QNTO/block (`Docs/SCORECARD.md` domain 18) — consistent with the 100-QNTO subsidy and 10% split.

### 3.3 Reference models not wired to consensus

Two further emission models exist in `emission.rs` but are **not part of live block acceptance** (SCORECARD: "EmissionV2 is test-only … The live reward is a flat constant — deterministic and bounded, not decreasing", `Docs/SCORECARD.md` appendix row; the test module opens at `#[cfg(test)]`, `emission.rs:626` — SCORECARD's older pointer `:609` has drifted):

- **V1 timestamp model** (`Emission::calculate_reward`, `emission.rs:537-577`): initial reward 50 QNTO (`INITIAL_REWARD = 50 * 1e9`, `emission.rs:16`), multiplied by `HALVING_FACTOR_FIXED = 0.999` (9-decimal fixed point, `emission.rs:19`) every `HALVING_PERIOD = 8,400,000 s` (~97.2 days, `emission.rs:18`), divided across `num_chains` with a floor of 1 base unit (`emission.rs:557-563`), and clamped to `total_supply - current_supply` (`emission.rs:564-571`). QCP-033 measured this "decay" as decorative: `0.999^40 ≈ 0.9608`, ~4% decline across the whole emission (`Docs/protocol_changes/QCP-033_Finite_Emission_Schedule.md` §2).
- **V2 height model** (`EmissionV2`, QIP-003, dormant): chain-0-only subsidy starting at 50 QNTO (`EMISSION_V2_INITIAL_REWARD = INITIAL_REWARD`, `emission.rs:46`) with the same 0.999 per-period recurrence (`emission.rs:49-50`, `next_reward_v2` at `:392-397`), periods of `EMISSION_V2_PERIOD_BLOCKS = 270,967,742` blocks — compile-time asserted (`emission.rs:35-36,67`) and derived from a **31 ms** target block time (`EMISSION_V2_TARGET_BLOCK_TIME_MS = 31`, `emission.rs:29-31`). The code itself carries a coupling warning that activating V2 on a slower chain without recomputing the period would over-issue — at 1 s blocks the pool would exhaust in ~4 months rather than years (`emission.rs:27-35`; QCP-033 §6).

QCP-033 ("flat 50 QNTO/block to the 21B cap, no decay") is **Proposed**, not adopted: its acceptance test ("reward at genesis == 50×scale for several periods") does not match the live 100-QNTO constant, and `INITIAL_REWARD`/the 0.999 factor remain in the code as the dormant models' parameters. See Appendix B for the resulting documentation contradiction.

---

## 4. Fee model

### 4.1 The fee floor: anti-spam + state-bytes storage pricing

The minimum fee a user transaction must carry is a pure function of its serialized bytes:

```rust
pub fn min_tx_floor_total(state_bytes: usize) -> u128 {
    MIN_TX_FEE.saturating_add((state_bytes as u128)
        .saturating_mul(STORAGE_FEE_RATE_PER_BYTE))               // transaction.rs:120-122
}
```

with `MIN_TX_FEE = MIN_FEE_FLOOR` (`transaction.rs:78`) and `MIN_FEE_FLOOR = 1` base unit (`transaction.rs:164` — 10^-9 QNTO; the unified-floor fix PCP-005 notes the previous value of 100 contradicted the mempool floor of 1 and caused wallet transfers never to confirm, `transaction.rs:71-78`). The storage rate is `STORAGE_FEE_RATE_PER_BYTE = 5,000` base units/byte = 0.000005 QNTO/byte, the ShortTerm class of the gas fee model (`transaction.rs:80-90`; `gas_fee_model.rs:78`).

Crucially, the floor is priced on **retained state**, not wire size: `required_fee()` computes `state_bytes` from inputs (`tx_id` length + 4) plus outputs (address length + 16 + 32) (`transaction.rs:104-116`). The rationale is recorded in-code: the ~19 KB ML-DSA-65 signature and public key dominate wire size but are not retained UTXO state, and "pricing the wire would tax post-quantum security itself" — a wire-priced fee came to ~0.1 QNTO/tx, ~100× the approved estimate, versus ~0.0006 QNTO for a typical 1-input/2-output transfer (`transaction.rs:97-103`).

**Enforcement is uniform and consensus-pure** — the identical `required_fee()` check runs in:

1. `validate_for_mempool` (admission): `fee >= MIN_TX_FEE + serialized_size × STORAGE_FEE_RATE_PER_BYTE`, exempting only coinbase and internal transfers (`transaction.rs:1884-1900`);
2. the block-validation path, with the same exemption and the same computation "so a tx that passes admission cannot die at block validation" (`transaction.rs:1630-1645`);
3. the wallet's fee selection (`qantowallet.rs:901`) and the node's transfer APIs (`node.rs:3961,4171,4428`).

A minimum gas limit of `MIN_TX_GAS = 21,000` is enforced on the same paths (`transaction.rs:69`, check at `:1646-1650`).

### 4.2 Value-proportional tiers (auxiliary)

A tiered schedule `calculate_dynamic_fee(amount)` exists (`transaction.rs:332-356`): 0% below 1M QNTO (`FEE_TIER1_THRESHOLD = 1_000_000 * Q_SCALE`, rate 0), 1% for 1M–10M (`FEE_RATE_TIER2_FIXED = 10_000_000` base units per QNTO, i.e. 0.01 × scale), 2% for 10M–100M, 3% above 100M (`transaction.rs:137-149`), in 9-decimal fixed point. Its live consumer is the mempool's backpressure fee threshold (`mempool.rs:1209`, used at `:650`); it is not the mechanism that prices normal transfers — the floor of §4.1 is.

### 4.3 Reward split and the dev-fee parameter

The live split of every coinbase reward (subsidy + fees) is **10% treasury / 90% producer** (§3.2). A separate `dev_fee_rate` parameter exists on `QantoDagConfig` ("fixed-point, scale 1e9, e.g. 0.10 = 100_000_000", `qantodag.rs:1433-1434`), defaulted to 10% in node wiring (`node.rs:617`) but set to **0** in the V2 configuration presets on the explicit rationale that "V2 allocations replace configurable coinbase dev fees" (`config.rs:536,783,906`), with range validation `[0, 1.0]` (`config.rs:1239-1243`). Its only consumer is SAGA's dynamic-reward computation (`saga.rs:3897-3902`), which splits `block_reward_total = dynamic_reward + total_fees` into a dev share and miner share — and that computation is reached only from `validate_block_reward`, marked `#[allow(dead_code)]` and not part of the live accept path (`consensus.rs:333-366`, attribute at `:334`). The e2e mining-reward test exercises the split with a 2.5% rate (`tests/e2e_mining_reward.rs:147-151`). **Consequently no dev-fee deduction occurs on the live path today**: a producer receives 90% of subsidy + fees, the treasury 10%.

### 4.4 Storage bonds and state rent (dormant)

The epoch-rent storage-bond mechanism (QCP-014/QCP-016: bond escrow, per-epoch rent deduction, grace, pruning) is implemented behind a sentinel: `RENT_ACTIVATION_HEIGHT = u64::MAX` (`state_rent.rs:37`), i.e. never active until a governance vote sets a height. Bonds are escrowed via Transfer metadata, rent is deducted from the posted bond only (never spendable balance), and grandfathering applies to pre-activation state (`Docs/SCORECARD.md` domain 11, QCP-016 entry). The one-time storage component (§4.1) is the live portion of storage pricing; the recurring rent is not.

---

## 5. Staking and delegation economics

### 5.1 Validator stake

The minimum validator stake is:

```rust
pub(crate) const MIN_VALIDATOR_STAKE: u128 = 50 * crate::transaction::SMALLEST_UNITS_PER_QAN;
                                                                    // qantodag.rs:121
```

i.e. **50 QNTO**. It gates consensus participation at multiple sites: block acceptance rejects validators whose registered stake is below the minimum (`qantodag.rs:5223-5226,6007-6010`), stake registration rejects new stakes below it (`qantodag.rs:6476-6479`), and the PoS confidence helper reads the same constant rather than the (governance-mutable, retired) rule (`consensus.rs:371-395`, constant read at `:377`). For context, SAGA's validator classification uses `STAKE_AVERAGE_BASELINE = 50_000` and `STAKE_SIGNIFICANT_THRESHOLD = 200_000` QNTO (`saga.rs:199-200`) — advisory classification thresholds, distinct from the consensus minimum.

### 5.2 Stake-weighted leader selection

Leader slots are allocated by effective stake: the rotation table grants `weight = clamp(stake / MIN_VALIDATOR_STAKE, 1, cap)` slots per validator, interleaved so heavier validators spread evenly, with the total table capped (1,000 slots) so a whale cannot monopolize scheduling (`qantodag.rs:3091-3119` weight computation; table construction and cap described in `Docs/SCORECARD.md` domain 16). The schedule reads **effective** stake, not raw self-stake, so delegated weight is visible to leader selection (`qantodag.rs:3109-3118`). Equal stakes degenerate byte-identically to round-robin; live 3-node verification with a 6-slot weighted table over 44,430 blocks showed identical block-ID sets and zero forks (SCORECARD domain 16).

### 5.3 Delegation: UTXO escrow

Delegation is live from `DELEGATION_ACTIVATION_HEIGHT = 8,000` (`delegation.rs:25`). Design (QCP-021): a Delegate transaction **moves coins on-chain** to a canonical per-pair escrow address derived from the domain-separated preimage binding scheme version, chain id, signature suite, and both 32-byte party addresses (`delegation.rs:44-70`) — keyless, so it can never collide with key-derived accounts (`delegation.rs:63-70`). The governing invariant is `delegations[(delegator, validator)] == escrow balance(delegator, validator)` (`delegation.rs:38-42`, live-verified: a 1-QNTO delegate produced escrow exactly 1e9 base units; an undelegate of 400M produced escrow exactly `1e9 − 400,000,000 − 1,500,001` fee, SCORECARD domain 16).

Effective stake is the economic weight:

```rust
pub fn get_effective_stake(&self, validator: &str) -> u128 {
    let self_stake = …;                       // registered stake
    let delegated_stake = …                   // delegations FROM OTHERS only
        .filter(|entry| entry.key().1 == validator && entry.key().0 != validator)
        .sum();
    self_stake + delegated_stake              // qantodag.rs:6435-6457
}
```

Self-delegation is excluded by construction — counting it would double-count the same coins and inflate both leader slots and consensus power 2× (`qantodag.rs:6435-6457`; regression-tested at `:10721-10790`). Delegation totals persist atomically with the applying block (WAL batch) and are restored with schedule rebuild on restart (`qantodag.rs:3570-3690`, `:3798-3812`).

Two honest boundaries: (a) **no delegator reward routing exists** — reward distribution to delegators is recorded as QCP-026 governance work, not implemented (SCORECARD domain 16, "Remaining in this domain"); (b) delegators bear no slashing exposure today because the slashing subsystem is dormant (§5.4).

### 5.4 Slashing events: implemented schema, dormant subsystem

The slashing data plane exists and is concrete:

- **Event schema** (`finality.rs:19-28`): `SlashingEvent { validator, amount, percentage, block_height, round, timestamp, reason }` with `reason = "equivocation"` (`finality.rs:466,524`).
- **Amount computation**: `slash_amount = current_stake * slash_percentage / 100` (`finality.rs:446,543`) — percentage-based, applied against registered stake.
- **Persistence**: `SLASHING_EVENTS_KEY_PREFIX = "slashing_event:"` with `slashing_event_key(validator, block_height, round)` and binary `encode_slashing_event`/`decode_slashing_event` (`persistence.rs:468-486`); events are written through the durable writer on slash (`finality.rs:473-497`).
- **Processing**: `process_equivocations` keeps only the first equivocation per validator (single-slash, not double) (`finality.rs:500-560`).

However, the subsystem is **dormant end to end**. It belongs to the baseline finality engine, whose review verdict was "PASS WITH CONDITIONS — safe to leave dormant as-is": `finalize_blocks` has zero callers, the engine's DAG weak-reference is permanently null (every call fails closed), and `FinalityVote`/`FinalityCertificate` have no network surface (`Docs/reviews/finality-baseline-review-2026-12-16.md`). SCORECARD domain 16 records slashing as Phase-3 work ("Remaining in this domain: slashing is Phase-3"). No slashing percentage is configured anywhere on a live path; the review's MUST-FIX list ([C1] equivocation is slash-and-count rather than reject; [C2] TOCTOU + post-finalization evidence destruction; [M1/M2] single-slash accounting) defines what must change before activation (§8.2). The staking-economics consequence is stated plainly: **at present no validator can actually lose stake to protocol enforcement.**

---

## 6. Governance economics

### 6.1 Phase-1: advisory on-chain rule governance (live)

Governance transactions (`TransactionKind::Proposal`/`Vote`) are valid from `GOVERNANCE_ACTIVATION_HEIGHT = 8,000` (`governance_tx.rs:46-50`). The wiring follows the delegation precedent: fail-closed shape validation that is a pure function of `(tx, height)` (never reading node-local mutable state — `governance_tx.rs:14-22`), atomic persistence under `GOVTX:` keys, and boot replay in `(height, index)` order (`governance_tx.rs:4-10,47-50`).

**Economic gates (verified):**

| Gate | Value | Evidence |
|---|---|---|
| Proposer stake | ≥ **500 QNTO** = `MIN_VALIDATOR_STAKE * 10` | `qantodag.rs:6654-6658` (tx path, error at `:6656`), `:7304-7310` (API path) |
| Voter power | > 0 effective stake | `qantodag.rs:6748-6760` |
| Enactment threshold | `proposal_vote_threshold`, **default 100** (stake-weighted `votes_for`), governance-mutable within **[10, 1000]** | rule default `saga.rs:3537-3544`; bounds `saga.rs:4257`; read at `qantodag.rs:7370-7374` |
| Proposal expiry | Rejected after `creation_epoch + 10` epochs | `saga.rs:4339-4344` |
| Governance intake dust | Keyless unspendable sink address | `governance_tx.rs:53-55` |

**Karma** is the reputational accounting unit (`KarmaLedger.total_karma`, `saga.rs:3275,3282`). Accrual: +250 karma to a proposer whose proposal is enacted, +25 to each voter who voted for an enacted proposal (`saga.rs:4282-4283`, award at `:4348-4355`). Decay: multiplicative per epoch at `karma_decay_rate` (default 0.995, `saga.rs:3533-3539`; decay applied at `:4356+`). Declared costs: `proposal_creation_cost = 500` karma and `guidance_karma_cost = 5` (`saga.rs:3518-3531`). **Verified gap:** `proposal_creation_cost` is declared but never read outside its insertion (grep across `Protocol_Core/`), so no karma charge is actually levied for proposal creation — the binding anti-spam gate is the 500-QNTO stake requirement. Karma does feed SAGA's consensus-adjacent scoring weights (trust 0.55 / karma 0.2 / stake 0.2 / environmental 0.05 defaults, `saga.rs:4056-4063`), which remain advisory.

**The critical economic property is that this layer cannot move money or consensus parameters.** Its mutable-rule whitelist excludes every consensus-visible parameter — `base_block_subsidy` was removed by commit `1f1c8c3d8` — so "a divergence in this map can never fork the chain" (`governance_tx.rs:25-33`). Known limitation, recorded not hidden: a Proposal/Vote tx whose handler fails post-commit is logged and skipped while its dust still moved to the sink — an accounting wart, not a safety issue (`governance_tx.rs:35-38`).

**Verified gap (quorum):** the enactment bar is `votes_for >= threshold` against the advisory tally with **no quorum-vs-total-supply check**; the Treasury struct's `PROPOSAL_QUORUM_PERCENT`/`PROPOSAL_APPROVAL_THRESHOLD` constants exist (`treasury.rs:42-45`) but are "not yet [wired] to compute a quorum against" (`Docs/protocol_changes/QCP-023_Onchain_Governance.md` §0.2-0.3). This is recorded as a limitation (§9.2), consistent with the task's framing.

The Treasury struct's disbursement governance (voting period 1,000 blocks, quorum 10%, approval 67%, timelock 100 blocks — `treasury.rs:42-45`, proposed in QCP-015 §2) "remains available for disbursement policy once staking txs are enabled (still dead code pending branch-scoped atomic state)" (`Docs/SCORECARD.md` domain 18). Treasury **routing** is live (§3.2); treasury **disbursement** is not.

### 6.2 Phase-2: the deployed on-chain Governor (not yet wired to QNTO)

The QCP-023 spec (codename Demos) and its deployed Solidity instantiation define the target governance economics (`SmartContracts/contracts/QantoGovernor.sol`):

| Parameter | Value | Evidence |
|---|---|---|
| Proposal threshold | **10,000 QNTO** (`10_000 * 10 ** 9` base units) | `QantoGovernor.sol:27`; QCP-023 §11.1, §4.3 |
| Voting delay | 1,000 blocks | `QantoGovernor.sol:25`; QCP-023 §11.1 |
| Voting period | 2,000 blocks | `QantoGovernor.sol:26`; QCP-023 §11.1 |
| Quorum | **10%** of token supply at the proposal snapshot (`GovernorVotesQuorumFraction(10)` at `QantoGovernor.sol:33`, encoding QCP-023 §5.4's numerator 1 / denominator 10) | `QantoGovernor.sol:30-36`; QCP-023 §11.1, §5.4 |
| Timelock | `QantoTimelockControl` (spec: 2,880 blocks / ~48 h delay, §11.1) | `QantoGovernor.sol:13,36` |

Status, stated exactly as QCP-023 records it: the Governor is implemented and tested ("QantoGovernor.t.sol, 17 tests; suite 94/94"), **but the QNTO voting-token surface does not exist on Qanto as deployed** — there is no delegation-based voting power to wire, so "`QantoGovernor` cannot be wired to QNTO as deployed" (`Docs/protocol_changes/QCP-023_Onchain_Governance.md` §0.4). The Governor's threshold (10,000 QNTO) and quorum (10%) are therefore specified-and-deployed-in-Solidity economics, pending a voting-token mechanism; Phase-1 advisory governance (§6.1) is what actually runs.

---

## 7. Bridge economics

### 7.1 The capacity model: verified lock receipts, live-capacity accounting

Inbound (BSC → Qanto) minting is gated by **verified lock receipts** (QCP-031, shipped 2026-12-13):

- **Capacity creation.** `register_bridge_lock_receipt` runs the *same* source-proof verification as the claim path (no new trust model), then inserts a receipt keyed `source_chain:eth_tx_hash` with `consumed: false` and increments `total_bridge_locked` atomically (`qantodag.rs:6841-6890`; QCP-031 §7). Duplicate registration is rejected ("Bridge lock receipt already registered").
- **The gate.** A claim may mint only `amount <= total_bridge_locked`, where `total_bridge_locked` is the **live sum of unconsumed receipts**:

```rust
if amount > total_locked {
    return Err(… "Bridge claim amount {} exceeds available bridge locked capacity
                  (locked: {}, already claimed: {})")                    // qantodag.rs:7217-7225
}
```

  `total_bridge_claimed` is lifetime telemetry only, no longer part of the gate (QCP-031 §7; initializer `total_bridge_locked: 0` at `qantodag.rs:1823`).
- **Paired release.** After the mint, the receipt is marked `consumed = true` and `total_bridge_locked` is decremented by the amount, so redeemed capacity is freed rather than permanently consumed (the deadlock QCP-031 §3.3 was written to prevent) (`qantodag.rs:7272-7283`).
- **Replay protection.** Two layers: the persistent claim-dedup map plus receipt `consumed` flags; re-verification of the same canonical message across register → claim is tolerated only when the verifier engine proves it already fully verified (structure + 14/21 ML-DSA-65) that exact content-hash message; every other rejection is fail-closed (QCP-031 §7, "Replay protection").
- **Intake.** The relayer reports observed locks via `POST /bridge/lock-receipt` (`node.rs` handler; `rpc_backend.rs` `handle_bridge_lock_registration`), registration never mints (QCP-031 §7). Regression coverage includes the previously missing positive case (`qcp031_lock_receipt_lifecycle`: claim without receipt rejected → registration creates capacity → claim mints → locked decremented + receipt consumed → replayed claim rejected → duplicate registration rejected; QCP-031 §5, §7).

Economic property: **claimable supply is bounded by verified, unconsumed source-chain locks at all times** — the bridge cannot mint more QNTO representation than value demonstrably locked, and minting is fail-closed on any verification failure. (The pre-QCP-031 defect — zero call sites for lock creation, every claim rejected with locked: 0 — was a liveness failure, fail-closed by construction; QCP-031 §1, §4.)

### 7.2 The BSC representation and its cap

Outbound, QNTO leaving Qanto burns escrowed representation. The BSC token `QANTO.sol` mirrors native QNTO at 9 decimals (`QANTO.sol:17-24,72-74`); only the bridge role may mint (`mint` gated `onlyRole(BRIDGE_ROLE) whenNotPaused nonReentrant`, `:80-81`), every mint path funnels through `_mintChecked` which reverts `SupplyCapExceeded(requested, remaining)` when the mint would exceed `MAX_SUPPLY - totalSupply()` (`:103-111`), and `burnFromBridge` restores headroom when assets return (`:119-133`). The relayer-side u128 ceiling (`MAX_MINT_AMOUNT`, `:44`) ensures no mint can produce an amount the Rust relayer would reject (`:20-24`). Faucet-style testnet distribution is separately capped by the same error pattern (`QantoFaucet.sol:57,115,157`). Related claim-signature alignment work is QCP-032/QCP-034; source-chain set expansion is QCP-029 — out of scope here (QCP-031 §6).

---

## 8. Security considerations

### 8.1 Harvest-now-decrypt-later resistance and fee design

The economic surface of post-quantum security is deliberate in two places:

1. **Transport.** The P2P handshake derives channel secrets from both ML-KEM-768 and P-256 ECDH — "Security is max(both): harvest-now-decrypt-later resistance from ML-KEM, algorithm diversity from the classical path" (`hybrid_kex.rs:1-8`). Negotiation never downgrades silently to plaintext: PQ-incapable peers fall back to classical with a loud warning, and no shared algorithm aborts the handshake (`hybrid_kex.rs:14-27`; self-check `p2p.rs:1296-1361`). A recorded transport-coverage metric (`hybrid_pq_peers`) makes fleet PQ coverage observable (`node.rs:5789`).
2. **Fee base.** State-bytes fee pricing (§4.1) exists precisely so that the ~19 KB ML-DSA-65 artifacts are not taxed as if they were permanent state — a design choice that keeps PQ signatures economically neutral for users (`transaction.rs:97-103`).

### 8.2 Equivocation slashing: design gaps recorded from the finality review

The equivocation-slashing design has recorded defects that any activation QCP must close (cited verbatim from `Docs/reviews/finality-baseline-review-2026-12-16.md`, which reviewed `finality.rs` (826 lines) + 3,735 lines of consensus tests merged dormant):

- **[C1] Slash-and-count, not reject.** An equivocating vote currently *counts toward the second block's quorum*; two conflicting blocks can both seal in one round (`finality.rs:126-167,246-249`). Economically, this means the slashing event would be recorded while the Byzantine weight still buys finality — the penalty does not prevent the harm it punishes.
- **[C2] TOCTOU + evidence destruction.** Scan+insert are not one atomic critical section, and evidence is destroyed post-finalization at `finality.rs:326-329`.
- **[M1/M2] Accounting.** Single-slash handling (`process_equivocations`, `finality.rs:500-560`) is correct per-validator, but `process_equivocations` is error-intolerant (evidence destroyed on first error) and stake sums are unchecked.
- **Quorum math is sound.** Independently re-verified: `Q = floor(2T/3) + 1` for all T in 0..5000, overflow-safe, fails closed at T=0, and any two same-round quorums intersect in strictly > T/3 stake (review §"Quorum math").
- **Dormancy containment.** Triple containment verified: zero callers of `finalize_blocks`, a permanently null DAG weak-reference (every call fails closed), and no network surface for finality votes — hence "safe to leave dormant as-is"; live finality is the QCP-019 `FsFinalityAggregator` (`qantodag.rs:5162`).

Because the engine is dormant, none of these gaps is exploitable today; they are preconditions, not open vulnerabilities. The honest economic statement: equivocation penalties are specified (percentage-of-stake events, persisted) but unenforceable until the review's MUST-FIX items land.

### 8.3 Consensus purity as economic security

The h=72,081 incident (SCORECARD domain 4) is the paradigm: a supply-cap rule that read node-local mutable emission state produced two blocks no single subsidy rule could validate, wedging the chain. The standing rule — every monetary parameter is either a protocol constant (`BASE_BLOCK_SUBSIDY_BASE_UNITS`, `MIN_VALIDATOR_STAKE`) or a height sentinel (`TREASURY_ACTIVATION_HEIGHT`, `DELEGATION_ACTIVATION_HEIGHT`, `GOVERNANCE_ACTIVATION_HEIGHT`, `RENT_ACTIVATION_HEIGHT`) — is itself an economic-security control: it makes the token economy replayable byte-identically from genesis and removes governance state from attack surface.

---

## 9. Limitations

Recorded honestly, each with its evidence:

1. **Advisory governance has no quorum-vs-supply check.** Enactment is `votes_for ≥ proposal_vote_threshold` (default 100, mutable [10, 1000]) with no participation floor; the quorum constants exist but are unwired (QCP-023 §0.2-0.3; `treasury.rs:42-45`). A low-participation tally could enact advisory rules; blast radius is bounded because the whitelist excludes consensus parameters (`governance_tx.rs:25-33`).
2. **The slashing subsystem is dormant** (§5.4, §8.2): event schema and persistence exist; no live path reduces stake, and the equivocation predicate needs the review's C1/C2/H3 fixes before activation (`finality-baseline-review-2026-12-16.md`).
3. **The baseline finality engine is dormant**; live finality is QCP-019's aggregator (review verdict; `qantodag.rs:5162`).
4. **Delegators earn no rewards and bear no slashes today**: reward routing to delegators is unimplemented QCP-026 work (SCORECARD domain 16), and slashing dormancy (§9.2) removes delegator downside symmetrically.
5. **No cumulative-supply gate on the live mint path.** The live node bounds issuance per block (100 QNTO max subsidy, `qantodag.rs:3493-3506`) but performs no running-sum check against 21B; the sealed cap is enforced compile-time (allocations), in the dormant emission models, and in the BSC token. With a per-block ceiling, reaching the cap requires ~168M blocks; the gap is a missing defense-in-depth check, not an inflation path. The 2026-10-10 attempt to add a live cap failed for the opposite reason (node-local state, non-pure) — a correct cumulative check must be a pure function of height, which is future QIP work.
6. **Karma is declared-cost, not enforced-cost.** `proposal_creation_cost = 500` karma is never charged (§6.1); karma affects advisory scoring only.
7. **Treasury disbursement governance is dead code** (`Docs/SCORECARD.md` domain 18): routing is live and verified; spending requires the (dormant) proposal/quorum/timelock machinery.
8. **Documentation drift** (Appendix B): the whitepaper's supply/distribution section, the tokenomics guide's emission table, and QCP-017's allocation table all describe models the code does not implement. Readers must treat this paper's citations, not those documents, as current.
9. **No unbonding period is enforced** for validator stake exit (the guide itself lists it "TBD (not yet enforced)"; no unbonding constant exists in `qantodag.rs` — [UNVERIFIED] as to any exit-delay mechanism).
10. **Issuance-vs-calendar coupling.** All emission timing is block-count-based; calendar duration varies with realized block cadence (8–16 blocks/min observed at scale, SCORECARD domain 13), so "time to cap" claims are configuration-dependent (QCP-033 §3 makes the same point for its proposed schedule).

---

## 10. References (file:line index)

**Rust — supply and emission**
- `Protocol_Core/qanto-node/src/lib.rs:151` — `Q_SCALE = 1e9`
- `lib.rs:162,164,166,168` — `MAX_TOTAL_SUPPLY`, `COMMUNITY_ALLOC`, `ECO_DEV_ALLOC`, `LIQUIDITY_ALLOC`
- `lib.rs:170-195` — compile-time seals (sum, 20% prefund, strict under-fill)
- `lib.rs:198-205` — genesis `tokenomics` JSON derived from constants
- `Protocol_Core/qanto-node/src/emission.rs:16-20` — `INITIAL_REWARD = 50 QNTO`, `TOTAL_SUPPLY`, `HALVING_PERIOD`, `HALVING_FACTOR_FIXED = 0.999`, `SCALE`
- `emission.rs:29-36,67` — dormant V2 period constants, the 31 ms coupling warning, and the period assert
- `emission.rs:81-83,196-215,259-293,392-406,412-415` — V2 cap checks, replay, recurrence, treasury share
- `emission.rs:537-577,581-600` — V1 `calculate_reward`, `update_supply` clamp (test-only); test module `:626`
- `Protocol_Core/qanto-consensus-primitives/src/consensus_parameters.rs:34,69,77` — `ACTIVATION_HEIGHT = 1`, `BASE_BLOCK_SUBSIDY_QAN = 100`, `BASE_BLOCK_SUBSIDY_BASE_UNITS`

**Rust — fees**
- `Protocol_Core/qanto-node/src/transaction.rs:69,71-78,80-90,97-122,133-149,164,332-356,1630-1650,1744,1884-1900`
- `Protocol_Core/qanto-node/src/gas_fee_model.rs:77-88` — storage class rates, gas costs
- `Protocol_Core/qanto-node/src/node.rs:3961,4171,4428`; `qantowallet.rs:901` — floor enforcement call sites
- `Protocol_Core/qanto-node/src/mempool.rs:1209,650` — backpressure dynamic fee threshold

**Rust — treasury**
- `Protocol_Core/qanto-node/src/treasury.rs:17,20-23,33,37-45,295-312,318-331`
- `Protocol_Core/qanto-node/src/qantodag.rs:1201-1222,4768-4790,5413,5480-5486` — split enforcement sites

**Rust — staking, delegation, slashing**
- `Protocol_Core/qanto-node/src/qantodag.rs:121` — `MIN_VALIDATOR_STAKE = 50 QNTO`
- `qantodag.rs:3091-3119,5223-5226,6007-6010,6435-6457,6476-6479` — weighting, gates, effective stake
- `Protocol_Core/qanto-node/src/delegation.rs:25,38-42,44-70` — activation, invariant, escrow derivation
- `Protocol_Core/qanto-node/src/finality.rs:19-28,126-167,246-249,326-329,440-497,500-560` — slashing events and gaps
- `Protocol_Core/qanto-node/src/persistence.rs:468-486` — slashing event persistence
- `Protocol_Core/qanto-node/src/consensus.rs:333-366,371-395` — dead dynamic-reward validator; PoS confidence

**Rust — governance**
- `Protocol_Core/qanto-node/src/governance_tx.rs:4-38,46-61` — Phase-1 wiring, advisory property, activation, sink
- `Protocol_Core/qanto-node/src/qantodag.rs:6642-6658,6742-6760,7304-7310,7370-7374` — proposal/vote gates, threshold read
- `Protocol_Core/qanto-node/src/saga.rs:199-200,3275,3518-3544,4056-4063,4245-4287,4339-4356` — rules, karma, bounds, tally

**Rust — bridge and transport**
- `Protocol_Core/qanto-node/src/qantodag.rs:1623,1823,6809,6841-6890,7151,7217-7225,7272-7283` — receipts, gate, release
- `Protocol_Core/qanto-core/src/hybrid_kex.rs:1-27`; `Protocol_Core/qanto-node/src/p2p.rs:1062-1065,1296-1361`; `node.rs:5789` — hybrid PQ transport

**Solidity**
- `SmartContracts/contracts/QANTO.sol:20-24,36,44,48,72-74,80-81,103-111,119-133`
- `SmartContracts/contracts/QantoGovernor.sol:22-36`
- `SmartContracts/contracts/QantoFaucet.sol:57,115,157`

**Documents**
- `Docs/protocol_changes/QCP-011` (V2 genesis activation), `QCP-012` (genesis difficulty calibration), `QCP-014` (state rent/storage bonds), `QCP-015` (on-chain treasury), `QCP-017` (fair launch), `QCP-023` (on-chain governance, §0 status, §11 parameters), `QCP-031` (bridge capacity accounting), `QCP-033` (finite emission schedule)
- `Docs/SCORECARD.md` — domains 4 (supply integrity/wedge), 11 (state sustainability), 13 (performance), 16 (validator economics), 17 (fair launch), 18 (treasury); appendix row "EmissionV2 is test-only"
- `Docs/reviews/finality-baseline-review-2026-12-16.md`
- `Docs/guide/TOKENOMICS.md` (superseded in part; see Appendix B)
- `docs/whitepaper/Qanto-Protocol-Executive-Summary.md` (marketing source; contradictions in Appendix B)

---

## Appendix A. Verification appendix — claim → evidence

| # | Claim | Value | Evidence |
|---|---|---|---|
| A1 | Total supply cap | 21,000,000,000 QNTO | `lib.rs:162`; compile assert `lib.rs:172-175`; `QANTO.sol:36` |
| A2 | Decimal precision | 9 (1e9 base units/QNTO) | `transaction.rs:133-135`; `lib.rs:151`; `QANTO.sol:72-74`; `genesis.json` `tokenDecimals: 9` |
| A3 | Community pool | 16.8B QNTO (80%) | `lib.rs:164` |
| A4 | EcoDev prefund | 3.15B QNTO (15%) | `lib.rs:166`; `genesis.json` role `ecosystem-development` |
| A5 | Liquidity prefund | 1.05B QNTO (5%) | `lib.rs:168`; `genesis.json` role `liquidity` |
| A6 | Genesis prefund | 4.2B QNTO (20%), asserted | `lib.rs:184,188-195`; `genesis.json` two accounts sum 4.2e18 |
| A7 | No team/treasury allocation | absent from sealed constants | `lib.rs:162-190` (only three allocations); guide supersession note |
| A8 | Live per-block subsidy | 100 QNTO | `consensus_parameters.rs:69,77` |
| A9 | Subsidy bound enforced | reject `subsidy > base_subsidy` | `qantodag.rs:3478,3493-3506` |
| A10 | Mint bound enforced | `credit_surplus ≤ fees + subsidy` | `qantodag.rs:3517-3533` |
| A11 | Subsidy not governance-mutable | purity test passes | `qantodag.rs:11510-11650` (fn `:11529`); SCORECARD domain 4 (commit `1f1c8c3d8`) |
| A12 | Treasury share | 10% integer split | `treasury.rs:20-23,324-331` |
| A13 | Treasury activation | height 51,341; live-verified 10 QNTO/block accrual | `treasury.rs:33`; SCORECARD domain 18 |
| A14 | Treasury address derivation | domain-separated hash, not literal | `treasury.rs:295-312`; literal placeholder at `:17` |
| A15 | V1 emission model | 50 QNTO × 0.999 / 8.4M s, test-only | `emission.rs:16-18,537-577`; zero production callers (grep) |
| A16 | V2 emission model | 50 QNTO, 0.999, 270,967,742-block periods, dormant | `emission.rs:29-51,67`; SCORECARD appendix "test-only" |
| A17 | QCP-033 flat-50 proposal | Proposed, not implemented | `QCP-033` header "Proposed"; live constant is 100 (A8) |
| A18 | Fee floor | 1 base unit | `transaction.rs:164,78` |
| A19 | Storage component | 5,000 base units/byte on retained state bytes | `transaction.rs:90,104-122` |
| A20 | Floor enforcement | mempool + block path, identical computation | `transaction.rs:1884-1900,1630-1650`; `node.rs:3961,4171,4428`; `qantowallet.rs:901` |
| A21 | Minimum gas | 21,000 | `transaction.rs:69,1646-1650` |
| A22 | Tiered dynamic fee | 0/1/2/3% at 1M/10M/100M QNTO | `transaction.rs:137-149,329-351` |
| A23 | Dev fee on live path | none (parameter dead on live path) | `config.rs:536,783,906`; `consensus.rs:333-366` `#[allow(dead_code)]`; consumer `saga.rs:3897-3902` |
| A24 | Min validator stake | 50 QNTO | `qantodag.rs:121,5223-5226,6476-6479` |
| A25 | Proposal stake gate | 500 QNTO (= 10 × min stake) | `qantodag.rs:6654-6658,7304-7310` |
| A26 | Vote power gate | > 0 effective stake | `qantodag.rs:6748-6760` |
| A27 | Enactment threshold | default 100, mutable [10, 1000] | `saga.rs:3537-3544,4257`; read `qantodag.rs:7370-7374` |
| A28 | No quorum-vs-supply check | recorded gap | QCP-023 §0.2-0.3; `treasury.rs:42-45` unwired |
| A29 | Karma rewards | +250 proposer / +25 voter; decay 0.995/epoch | `saga.rs:4282-4283,3533-3539,4348-4355` |
| A30 | Karma proposal cost unenforced | declared 500, never read | `saga.rs:3518-3523`; grep: zero reads |
| A31 | Effective stake | self + delegated-from-others, self-delegation excluded | `qantodag.rs:6435-6457`; tests `:10721-10790` |
| A32 | Delegation activation/escrow | height 8,000; per-pair keyless escrow address | `delegation.rs:25,44-70`; SCORECARD domain 16 live proof |
| A33 | Leader-slot weighting | clamp(stake/50 QNTO, 1, cap), effective-stake based | `qantodag.rs:3091-3119`; SCORECARD domain 16 |
| A34 | Slashing events | schema + persistence + %-math implemented | `finality.rs:19-28,446,466`; `persistence.rs:468-486` |
| A35 | Slashing dormant | engine fail-closed, zero `finalize_blocks` callers | finality review §Verdict; SCORECARD domain 16 "Phase-3" |
| A36 | Advisory governance activation | height 8,000; consensus-exclusion whitelist | `governance_tx.rs:10,30-33,46-50` |
| A37 | Governor parameters | threshold 10,000 QNTO; delay 1,000; period 2,000 blocks; quorum 10% | `QantoGovernor.sol:24-36`; QCP-023 §11.1 |
| A38 | Governor not wired to QNTO | no voting-token surface | QCP-023 §0.4 |
| A39 | Bridge capacity gate | `amount ≤ live unconsumed receipts` | `qantodag.rs:7217-7225`; QCP-031 §7 |
| A40 | Bridge paired release | consume receipt + decrement on success | `qantodag.rs:7272-7283`; QCP-031 §7 |
| A41 | Bridge receipt verification | same verifier as claim path; 14/21 ML-DSA-65 | QCP-031 §7; `qantodag.rs:6841-6890` |
| A42 | BSC mint cap + role gate | `SupplyCapExceeded`; bridge-role-only mint | `QANTO.sol:48,80-81,103-111` |
| A43 | Hybrid PQ transport | ML-KEM-768 + P-256, HNDL resistance, no silent downgrade | `hybrid_kex.rs:1-27`; `p2p.rs:1296-1361` |
| A44 | Quorum math of finality votes | Q = floor(2T/3)+1, > T/3 intersection | finality review §"Quorum math" |
| A45 | Storage rent dormant | `RENT_ACTIVATION_HEIGHT = u64::MAX` | `state_rent.rs:37`; SCORECARD domain 11 |
| A46 | Treasury disbursement governance dead code | constants present, unwired | `treasury.rs:42-45`; SCORECARD domain 18 |
| A47 | Validator classification thresholds | 50,000 / 200,000 QNTO (advisory) | `saga.rs:199-200` |

**[UNVERIFIED] items:** (i) any unbonding/unstake delay mechanism (§9.9 — searched, none found; recorded as absent rather than guessed); (ii) the tokenomics guide's SAGA reward-multiplier clamp `0.1×–2.0×` (`Docs/guide/TOKENOMICS.md` §"Reward Multiplier (SAGA)") — the cited clamp expression was not located in `saga.rs` (the code's clamps are congestion/market-specific, e.g. `(premium * green_premium * volatility_damper).clamp(0.8, 2.5)` at `saga.rs:2223`), and the dynamic-reward path is dead code anyway; (iii) the guide's fee-distribution split "70% validators / 20% development / 10% burn" — **no fee-burn mechanism exists in the live path** (fees are transferred to the producer; the only live split is treasury 10% of the coinbase reward, §3.2/§4.3); these guide claims are treated as void. No other numeric claim in this paper is uncited.

---

## Appendix B. Code-vs-documentation contradictions (recorded per task)

| # | Document claim | Code reality | Assessment |
|---|---|---|---|
| B1 | Whitepaper §5.2: "Total Supply: 1 billion QANTO"; distribution "40% community, 25% development, 20% ecosystem, 15% team/advisors" (`docs/whitepaper/Qanto-Protocol-Executive-Summary.md:385-389`) | 21B cap, 80/15/5 split, no team allocation (`lib.rs:162-190`) | Whitepaper is wrong and pre-dates V2 tokenomics; superseded |
| B2 | Guide §Emission: asymptotic decay table, `Reward(t) = 50 × 0.999^(t/8.4M s)` (`Docs/guide/TOKENOMICS.md:137-173`) | Live subsidy is flat 100 QNTO/block (`consensus_parameters.rs:69`); the 50×0.999 model is test-only (`emission.rs:537-577`) | Guide's own changelog says QCP-033 replaced decay with flat-to-cap, but (a) the decay table was left in place, (b) the "flat 50" it adopted is not the live constant (100), and (c) QCP-033 itself is still "Proposed" |
| B3 | Guide §Fee Structure: "Validators 70% / Development 20% / Burn 10%" and "10% of all fees are permanently burned" (`Docs/guide/TOKENOMICS.md:214-227`) | No fee-burn path exists; fees transfer to the producer; live split is treasury 10% of the coinbase reward (`treasury.rs:324-331`, `qantodag.rs:1201-1222`) | Guide describes an unimplemented burn model |
| B4 | Guide §Staking: "`MIN_TX_FEE` 100 base units" (`Docs/guide/TOKENOMICS.md:239`) | `MIN_TX_FEE = MIN_FEE_FLOOR = 1` base unit (`transaction.rs:78,164`) | Guide stale; PCP-005 unified the floor at 1 |
| B5 | QCP-017 §3.2: 30% airdrop / 25% validators / 20% ecosystem / 15% team / 10% treasury allocation (`Docs/protocol_changes/QCP-017_V2_Genesis_Fair_Launch.md:45-53`) | Never implemented; sealed constants are 80/15/5 (`lib.rs:162-190`); guide's supersession note says the same | QCP-017 §3.2-3.3 is proposal history, not implemented economics |
| B6 | QCP-011 §3.2: V2 state "Block reward 50 QNTO initial" (`Docs/protocol_changes/QCP-011_V2_Genesis_Activation.md:45`) | Dormant V2 model starts at 50 (`emission.rs:46`), but the **live** subsidy constant is 100 (`consensus_parameters.rs:69`) | QCP-011 described the then-current V2 constants; the live rule has since diverged (100), which QCP-011 does not reflect |
| B7 | Guide §Treasury: literal address `qanto1treasury000000000000000000000000000000000` (`Docs/guide/TOKENOMICS.md:291-293`) | The literal is an explicitly-noncanonical placeholder; the real address is hash-derived (`treasury.rs:295-312`, literal flagged at `:17`) | Guide copies the QCP-015 draft placeholder |
| B8 | Guide §Slashing table: double-sign 100%, downtime 1%/h, invalid block 10% (`Docs/guide/TOKENOMICS.md:276-283`) | Only an equivocation-slashing event path exists, percentage-parameterized, dormant (`finality.rs:440-560`); no downtime/invalid-block slashing code found | Guide's slashing economics are [UNVERIFIED]/aspirational |

---

*End of paper. Draft prepared for protocol review; not externally published. Corrections should be filed against the cited locations, and any code change that touches a cited constant should update Appendix A in the same commit.*
