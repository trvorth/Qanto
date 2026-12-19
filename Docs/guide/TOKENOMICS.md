# Qanto Tokenomics

> **Version:** 1.2.0  
> **Last Updated:** 2026-12-10  
> **Status:** Live on the 3-node private testnet (hybrid post-quantum transport; PQ-wrapped consensus)  
> **Related:** [QCP-021 Testnet Launch Plan](../protocol_changes/QCP-021_Testnet_Launch.md) | [Fee Model](../protocol_changes/fee-model.md) | [State Sustainability](./state-sustainability.md)
>
> **Changelog**
>
> - **1.2.1 (2026-12-19):** Corrected to match the implemented protocol
>   (every number re-verified against code — see
>   `Docs/papers/tokenomics.md` Appendix A): live block subsidy is a FLAT
>   100 QNTO/block (`consensus_parameters.rs:69`), not a 0.999 decay;
>   `MIN_TX_FEE` is 1 base unit + 5,000/byte storage component
>   (`transaction.rs:72-121`), not 100; minimum validator stake is 50 QAN
>   (`qantodag.rs:121`), not 10,000; the 70/20/10 fee split and all burn
>   mechanisms are design-only (nothing burns in the live path).
>
> - **1.2.0 (2026-12-10):** Emission changed from a decorative `0.999`/97-day
>   decay to **flat 50 QNTO/block with a hard stop at the 21B cap** (QCP-033).
>   The old factor was ~4% decline over the entire emission. See
>   `Docs/protocol_changes/QCP-033_Finite_Emission_Schedule.md`.
> - **1.1.0 (2026-12-10):** Corrected the allocation, supply and airdrop
>   descriptions to match the values actually compiled into the node. The
>   previous 30/25/20/15/10 split and the "no minting post-genesis" claim
>   described a model that was never implemented. See the supersession notice
>   under Genesis Allocation. The 80/15/5 model with a 20% genesis prefund and
>   80% emission is what the chain enforces.

---

## Canonical implementation note

The numbers in this document must always be read against the source of truth:
`Protocol_Core/qanto-node/src/lib.rs` (`MAX_TOTAL_SUPPLY`, `COMMUNITY_ALLOC`,
`ECO_DEV_ALLOC`, `LIQUIDITY_ALLOC`, `GENESIS_PREFUND`) and
`Protocol_Core/qanto-node/src/emission.rs` (`INITIAL_REWARD`,
`HALVING_FACTOR_FIXED`, `EMISSION_V2_COMMUNITY_CAP`). Those carry compile-time
assertions; this document does not. If this document and the source disagree,
the source wins and this document is wrong.

---

## Table of Contents

1. [Overview](#overview)
2. [Total Supply and Distribution](#total-supply-and-distribution)
3. [Emission Schedule](#emission-schedule)
4. [Fee Structure](#fee-structure)
5. [Staking Rewards and Validator Economics](#staking-rewards-and-validator-economics)
6. [Treasury and Governance Fund Allocation](#treasury-and-governance-fund-allocation)
7. [Inflation/Deflation Dynamics](#inflationdeflation-dynamics)
8. [Long-Term Sustainability Analysis](#long-term-sustainability-analysis)
9. [Glossary](#glossary)

---

## Overview

Qanto (QNTO) is the native utility and governance token of the Qanto Layer-0 blockchain. The tokenomics model is designed to balance **security incentives**, **decentralized governance**, **ecosystem growth**, and **long-term sustainability** while maintaining a mathematically sealed fixed supply cap.

### Design Principles

| Principle | Description |
|-----------|-------------|
| **Fixed Supply** | Hard cap of 21B QNTO — no minting beyond genesis allocation |
| **Asymptotic Emission** | Smooth reward decay (not halving) avoids supply shocks |
| **Multi-Dimensional Fees** | Costs reflect computational, storage, and congestion externalities |
| **Deflationary Pressure** | Fee burns and state rent create counter-inflationary forces |
| **Aligned Incentives** | Validators, delegators, and users share protocol success |

---

## Total Supply and Distribution

### Supply Cap

| Parameter | Value |
|-----------|-------|
| **Total Supply (cap)** | 21,000,000,000 QNTO (21 billion) |
| **Decimal Precision** | 9 (1 QNTO = 1,000,000,000 base units) |
| **Supply Model** | Hard cap of 21B, but **not** fully issued at genesis. 20% is prefunded at genesis; the remaining 80% is emitted over time by block rewards (asymptotic decay, bounded by the cap). Supply therefore grows from 20% to 100% of cap over time and never exceeds 21B. |
| **Mint Authority** | No discretionary mint. Emissions are the only issuance, they are rule-bound (see Emission Schedule), and they stop at the 21B cap. There is no admin mint key. |

### Genesis Allocation (canonical, enforced)

The following are the values **compiled into the node and asserted at compile
time** (`qanto-node/src/lib.rs`, `qanto-node/src/emission.rs`). They are the
single source of truth; any document that disagrees with them is wrong.

| Allocation | Percentage | Amount (QNTO) | When | Purpose |
|------------|------------|---------------|------|---------|
| Community Emission Pool | 80% | 16,800,000,000 | Emitted over time by block rewards (asymptotic decay), capped | Security budget, validator/staking rewards, public distribution |
| Ecosystem & Development Fund | 15% | 3,150,000,000 | Prefunded at genesis | Grants, developer tooling, partnerships, integrations |
| Public Liquidity | 5% | 1,050,000,000 | Prefunded at genesis | DEX bootstrapping |
| **Genesis prefund (total)** | **20%** | **4,200,000,000** | At genesis | ECO_DEV (15%) + LIQUIDITY (5%) |

The compile-time assertion `COMMUNITY_ALLOC + ECO_DEV_ALLOC + LIQUIDITY_ALLOC
== MAX_TOTAL_SUPPLY` must hold or the crate will not build, and
`GENESIS_PREFUND == MAX_TOTAL_SUPPLY / 5` must hold. A genesis that prefunds
the full 21B would leave nothing to emit and cause block rewards to mint on an
already-full supply, so only 20% is prefunded.

> **Supersedes an earlier schedule.** A previous draft of this document described
> a 30% airdrop / 25% validator / 20% ecosystem / 15% team / 10% treasury split
> (6.3B / 5.25B / 4.2B / 3.15B / 2.1B). **That schedule was never implemented
> and does not exist on-chain.** If you intend to adopt it, it requires a
> protocol-change proposal and code changes — it must not be described as the
> current distribution in the meantime. Note also that the "Community Airdrop"
> is not a 6.3B pool in the code: `qanto_claimAirdrop` is a **testnet faucet**
> paying 100 QNTO once per address (see the note below), not an allocation of a
> 6.3B pool.

### Issuance / Vesting Schedule (canonical)

The earlier per-year vesting table was derived from the superseded 30/25/20/15/10
schedule and is void. The actual issuance is rule-bound emission, not a
manual vesting table:

- **Genesis:** 4.2B QNTO (20%) exists at launch — 3.15B Ecosystem & Development
  Fund plus 1.05B Public Liquidity.
- **Then:** the 16.8B Community Emission Pool (80%) is released by block
  rewards at a **flat 50 QNTO per block, with no decay**. Issuance stops when
  total supply reaches the 21B hard cap. (This is the QCP-033 model, adopted
  2026-12-10. The previous `0.999`-per-period multiplier was decorative —
  `0.999^40 = 0.9608`, only ~4% decline across the whole emission — and was
  replaced by a single flat rule that cannot exceed the cap.)
- **No manual cliffs or team vesting exist in the code.** There is no team
  allocation and no treasury allocation in the sealed constants. If a team or
  treasury allocation is desired, it is a new allocation requiring a protocol
  change and corresponding code — it cannot be described as existing today.

### Airdrop: what the code actually does

`qanto_claimAirdrop` is a **testnet faucet**, not the 6.3B community airdrop
described in earlier drafts. It grants **100 QNTO once per address** via the
faucet path and records the address as claimed. There is no eligibility list
and no 6.3B pool behind it. Consequently:

- It is suitable for testnet bootstrapping only.
- A mainnet airdrop requires an eligibility/allowlist mechanism and a funded
  pool — neither exists yet. This is a backlog item, not a shipping feature.

---

## Emission Schedule

### Block Reward Model

**Live model (implemented):** a flat block subsidy.

```
BASE_BLOCK_SUBSIDY_QAN = 100   // consensus_parameters.rs:69
```

Every produced block pays exactly 100 QNTO (10¹¹ base units) to the
producer plus fees, bounded by the 21B compile-time supply cap
(`lib.rs:162-175`). No decay is implemented.

| Parameter | Value | Evidence |
|-----------|-------|----------|
| **Live block subsidy** | 100 QNTO/block, flat | `consensus_parameters.rs:69`; paid in `add_block` |
| **Supply cap** | 21,000,000,000 QNTO, compile-time asserted | `lib.rs:162-175` |
| **Block time target** | 1.0 s (testnet), difficulty 1000 | `consensus_parameters.rs`; QCP-012 |

**Design-only (NOT implemented):** the asymptotic decay curve below is
retained from the design documents. `emission.rs` carries an
`INITIAL_REWARD = 50` constant and the 0.999/97-day decay formula, but the
live consensus path pays the flat 100 QNTO subsidy above — QCP-033 (flat
50) remains `Proposed` and was never activated.

```
Reward(t) = InitialReward × 0.999 ^ (elapsed_seconds / 8,400,000)   // design-only
```

| Parameter | Value (design) | Status |
|-----------|-------|-----------|
| **Initial Reward** | 50 QAN per block | `emission.rs` constant; not in the live path |
| **Reduction Interval** | 8,400,000 seconds (~97.2 days) | design-only |
| **Reduction Factor** | 0.999 (0.1% per interval) | design-only |
| **Block Time Target** | 1.0 second (testnet) / 60 seconds (mainnet initial) | testnet live at 1.0 s |

### Reward Decay Table (Mainnet, 60s block time)

| Epoch | Blocks | Years | Reward (QAN) | Annual Emission |
|-------|--------|-------|--------------|-----------------|
| 0 | 0–525,600 | 0–1 | 50.00 | 2,628,000 |
| 1 | 525,600–1,051,200 | 1–2 | 49.95 | 2,625,372 |
| 2 | 1,051,200–1,576,800 | 2–3 | 49.90 | 2,622,747 |
| 5 | 2,628,000–3,153,600 | 5–6 | 49.75 | 2,614,884 |
| 10 | 5,256,000–5,781,600 | 10–11 | 49.50 | 2,601,768 |
| 50 | 26,280,000–26,805,600 | 50–51 | 47.56 | 2,499,468 |
| 100 | 52,560,000–53,085,600 | 100–101 | 45.29 | 2,380,404 |

### Comparison: Halving vs Asymptotic

| Property | Bitcoin (Halving) | Qanto (Asymptotic) |
|----------|-------------------|---------------------|
| Supply shock | Every 4 years | None |
| Miner predictability | Step function | Smooth curve |
| Long-term security | Fee-dependent earlier | Gradual fee transition |
| Volatility | High around halving | Low, predictable |

---

## Fee Structure

### Multi-Dimensional Fee Formula

```
Total Fee = (Base Fee + Complexity Fee + Storage Fee) × Congestion Multiplier + Priority Fee
```

### Fee Components

| Component | Description | Default Value |
|-----------|-------------|---------------|
| **Base Fee** | Fixed cost for any transaction | 0.0001 QANTO |
| **Complexity Fee** | Multiplier based on operation type | 1.0x–5.0x |
| **Storage Fee** | Per-byte cost for on-chain data | 0.000001–0.00001 QANTO/byte |
| **Congestion Multiplier** | Dynamic based on network load | 1.0x–3.0x |
| **Priority Fee** | Optional tip for faster inclusion | User-defined |

### Complexity Multipliers

| Operation Type | Multiplier | Rationale |
|----------------|------------|-----------|
| Simple Transfer | 1.0x | Minimal computation |
| Smart Contract Call | 1.5x–5.0x | EVM execution cost |
| Multi-Signature | 1.2x per additional sig | Signature verification |
| Cross-Chain | 2.0x | Bridge proof verification |
| Privacy (ZK) | 3.0x | ZK proof verification |
| Post-Quantum Sig | 1.5x | ML-DSA-65 verification overhead |

### Congestion Pricing

| Network Load | Multiplier | Description |
|--------------|------------|-------------|
| <70% of target TPS | 1.0x | Normal operations |
| 70%–100% | 1.0x–1.5x | Linear increase |
| >100% | 1.5x–3.0x | Exponential (quadratic) |

### Fee Distribution

| Recipient | Share | Purpose |
|-----------|-------|---------|
| Validators | 70% | Block production incentive — *design-only split* |
| Development Fund | 20% | Protocol development — *design-only split* |
| Burn | 10% | Deflationary pressure — *design-only; no burn exists live* |

### Burn Mechanism (design-only — nothing burns in the live path)

**No fee-burn mechanism exists in the implemented protocol.** The live fee
path collects fees with the block producer (plus a configurable dev-fee
component, `QantoDagConfig.dev_fee_rate`); no portion is sent to
`0x0000...0000`. The design items below are unimplemented:

- *Design:* 10% of all fees permanently burned — **not implemented**
- *Design:* state-rent burn on pruned slots (5%) — **dormant**
  (`RENT_ACTIVATION_HEIGHT = u64::MAX`, `state_rent.rs`)
- *Design:* slashing 50% burned / 50% redistributed — **dormant** (the
  legacy finality engine's slashing is merged but contained; see
  `Docs/reviews/finality-baseline-review-2026-12-16.md`)

---

## Staking Rewards and Validator Economics

### Staking Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| `STAKE_AVERAGE_BASELINE` | 50,000 QAN | Average baseline for validator classification |
| `STAKE_SIGNIFICANT_THRESHOLD` | 200,000 QAN | Threshold for "Beneficial" classification |
| `MIN_TX_FEE` | **1 base unit** (+ 5,000/byte storage component) | Unified anti-spam floor, PCP-005 (`transaction.rs:72-121`) |
| Minimum Stake (testnet) | **50 QAN** (`MIN_VALIDATOR_STAKE`, `qantodag.rs:121`) | Validator entry threshold; governance-proposal gate is 500 QAN (×10) |
| Unbonding Period | TBD (not yet enforced) | Security lockup (audit finding PTG-05) |

### Reward Multiplier (SAGA)

SAGA (Stochastic Adaptive Governance Algorithm) adjusts rewards based on validator performance:

```rust
// Clamped between 0.1x and 2.0x
cached_multiplier = avg_performance.clamp(QANTO_SCALE / 10, QANTO_SCALE * 2);
```

| Performance Score | Multiplier | Classification |
|-------------------|------------|----------------|
| <0.2 | 0.1x | Malicious |
| 0.2–0.5 | 0.5x | Underperforming |
| 0.5–0.9 | 1.0x | Neutral |
| >0.9 | 1.5x–2.0x | Beneficial |

### Validator Revenue Streams

| Source | Description | Estimated APR |
|--------|-------------|---------------|
| Block Rewards | Base emission + SAGA multiplier | 5%–15% |
| Transaction Fees | 70% of fee pool | 2%–8% |
| Priority Fees | User tips for fast inclusion | 1%–5% |
| State Rent | Storage fees from state rent | 3%–10% |
| Green Mining Bonus | Karma-based fee reduction | Variable |

### Delegation Economics

- Delegators can stake to validators via `TransactionKind::Delegate`
- Delegated stake counts toward validator weight in DPoS finality
- Delegators receive proportional rewards minus validator commission (typically 5%–20%)
- No minimum delegation amount (dust limits apply)

### Slashing Conditions

| Offense | Penalty | Detection |
|---------|---------|-----------|
| Double Signing | 100% of stake | BFT finality gadget |
| Extended Downtime (>1hr) | 1% of stake per hour | Validator set monitoring |
| Invalid Block Production | Warning → 10% slash | Peer validation |
| Eclipse Attack | Peer blacklist (24h TTL) | SAGA heuristics |

---

## Treasury and Governance Fund Allocation

### Treasury Address

```
qanto1treasury000000000000000000000000000000000
```

### Treasury Revenue Sources

| Source | Allocation | Description |
|--------|------------|-------------|
| Block Rewards | 10% of block reward | Routed per-block (QCP-015) |
| Fee Revenue | 20% of fees | Development fund portion |
| Slashing Penalties | 50% of slashed funds | Redistribution to treasury |
| State Rent | 10% of rent on pruned slots | Archival node compensation |

### Governance Fund Allocation

| Category | Allocation | Purpose |
|----------|------------|---------|
| Security Bounties | 30% | Bug bounties, audit funding |
| Developer Grants | 25% | Core protocol development |
| Ecosystem Grants | 20% | dApp development, integrations |
| Research | 15% | Cryptography, consensus research |
| Emergency Reserve | 10% | Critical bug fixes, security incidents |

### Disbursement Process

1. **Proposal Submission**: Any staked address can submit a disbursement proposal
2. **Voting Period**: 1000 blocks (~1 week)
3. **Quorum**: 10% of total stake must vote
4. **Approval Threshold**: 2/3+1 of votes in favor
5. **Timelock**: 100 blocks between approval and execution

---

## Inflation/Deflation Dynamics

### Inflation Sources

| Source | Annual Inflation | Notes |
|--------|------------------|-------|
| Block Rewards | ~1.25% initially | Decays asymptotically |
| Validator Rewards Pool | ~0.26% per year | 10-year linear release |
| Ecosystem/Team Vesting | Variable | Cliff + linear vesting |

### Deflationary Sources

| Source | Annual Deflation | Notes |
|--------|------------------|-------|
| Fee Burns | Variable | 10% of all fees burned |
| State Rent Burns | Variable | 5% of pruned rent burned |
| Slashing Burns | Variable | 50% of slashed funds burned |
| Lost Tokens | ~0.1%–0.5% | Estimated permanent loss |

### Net Inflation Projection

| Year | Gross Emission | Burns + Losses | Net Inflation |
|------|----------------|----------------|---------------|
| 1 | ~1.5% | ~0.3% | ~1.2% |
| 2 | ~1.4% | ~0.4% | ~1.0% |
| 5 | ~1.2% | ~0.5% | ~0.7% |
| 10 | ~1.0% | ~0.6% | ~0.4% |
| 20 | ~0.7% | ~0.7% | ~0.0% (equilibrium) |
| 50 | ~0.3% | ~0.5% | ~-0.2% (deflationary) |

### Equilibrium Analysis

The protocol reaches **inflation equilibrium** around year 20, where fee burns and token losses offset new emission. Beyond this point, QNTO becomes **mildly deflationary**, increasing scarcity and potentially appreciating value as network usage grows.

---

## Long-Term Sustainability Analysis

### Security Budget

The long-term security budget transitions from **block-reward-dominated** to **fee-dominated**:

| Phase | Timeframe | Primary Security Budget |
|-------|-----------|------------------------|
| Bootstrap | Years 0–5 | Block rewards (emission) |
| Transition | Years 5–15 | Mixed rewards + fees |
| Mature | Years 15+ | Transaction fees + state rent |

### Fee Market Sustainability

At maturity, the security budget must cover:

1. **Validator operational costs** (hardware, bandwidth, power)
2. **Opportunity cost of staking** (risk-free rate + risk premium)
3. **Slashing risk premium** (expected loss from downtime/misbehavior)

### State Rent as Sustainable Revenue

State rent (QCP-014/QCP-016) creates a **recurring revenue stream** independent of transaction volume:

```
Daily Rent Revenue = State Creation Rate × Rent Rate × (1 epoch / 7 days)
```

At 10K TPS with 1,200 bytes/tx:
- Daily state creation: 1.04 TB
- Daily rent revenue: ~14,800 QANTO/day
- Annual rent revenue: ~5.4M QANTO/year

This provides a **baseline security budget** even during low-transaction periods.

### Post-Quantum Security Costs

The transition to post-quantum cryptography introduces additional costs:

| Cost Factor | Impact | Mitigation |
|-------------|--------|------------|
| Larger signatures (3,293 bytes vs 64 bytes) | Higher bandwidth | Signature aggregation |
| Slower verification | Higher CPU requirements | Hardware acceleration (AVX-512) |
| Larger key sizes (1,952 bytes vs 32 bytes) | Higher storage | Key caching, compression |
| Hybrid scheme overhead | 2x signature cost | Phased migration to pure PQ |

### Risk Factors

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| Low fee revenue at maturity | Medium | High | State rent floor, MEV capture |
| Validator centralization | Medium | High | Delegation incentives, anti-cartel measures |
| Quantum computing breakthrough | Low | Critical | ML-DSA-65 hybrid, crypto-agility |
| Regulatory uncertainty | Medium | Medium | Decentralized governance, compliance tools |
| Smart contract exploits | Medium | High | Formal verification, bug bounties |

### Sustainability Scorecard

| Metric | Target | Current Status |
|--------|--------|----------------|
| Validator count | >1,000 | Testnet phase |
| Staking ratio | >60% circulating | Pre-launch |
| Fee revenue / security budget | >50% at maturity | N/A (pre-launch) |
| Treasury runway | >2 years | 10% allocation |
| Decentralization (Nakamoto coefficient) | >100 | Testnet phase |

---

## Glossary

| Term | Definition |
|------|------------|
| QNTO | Native token of the Qanto blockchain |
| Base Unit | Smallest indivisible unit (1 QNTO = 10^9 base units) |
| Emission | New tokens released as block rewards |
| Burn | Permanent removal of tokens from circulation |
| Staking | Locking tokens to participate in consensus |
| Delegation | Assigning staking weight to a validator |
| Slashing | Penalty for validator misbehavior |
| State Rent | Recurring fee for on-chain storage |
| SAGA | Stochastic Adaptive Governance Algorithm |
| QIP | Qanto Improvement Proposal |
| QCP | Qanto Change Proposal |
| BFT | Byzantine Fault Tolerance |
| DPoS | Delegated Proof of Stake |
| PoSe | Proof of Service Execution |
| MEV | Maximal Extractable Value |

---

*Related: [QCP-015 On-Chain Treasury](../protocol_changes/QCP-015_OnChain_Treasury.md) | [QCP-014 State Rent and Storage Bonds](../protocol_changes/QCP-014_State_Rent_Storage_Bonds.md) | [Fee Model](../protocol_changes/fee-model.md) | [Validator Guide](./VALIDATOR_GUIDE.md)*
