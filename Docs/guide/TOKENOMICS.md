# Qanto Tokenomics

> **Version:** 1.0.0  
> **Last Updated:** 2026-09-10  
> **Status:** Research codebase — not safe for testnet  
> **Related:** [QCP-021 Testnet Launch Plan](../protocol_changes/QCP-021_Testnet_Launch.md) | [Fee Model](../protocol_changes/fee-model.md) | [State Sustainability](./state-sustainability.md)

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
| **Total Supply** | 21,000,000,000 QNTO (21 billion) |
| **Decimal Precision** | 9 (1 QNTO = 1,000,000,000 base units) |
| **Supply Type** | Fixed cap — mathematically sealed at genesis |
| **Mint Authority** | None — no inflationary minting post-genesis |

### Genesis Allocation

| Allocation | Percentage | Amount (QNTO) | Vesting | Purpose |
|------------|------------|---------------|---------|---------|
| Community Airdrop | 30% | 6,300,000,000 | 100% at genesis | Broad distribution to early adopters, GitHub contributors, Discord community, bug reporters |
| Validator Rewards Pool | 25% | 5,250,000,000 | 10-year linear release | Security budget — block rewards and staking incentives |
| Ecosystem Fund | 20% | 4,200,000,000 | 4-year, 1-year cliff | Grants, developer tooling, partnerships, integrations |
| Team & Contributors | 15% | 3,150,000,000 | 4-year, 1-year cliff | Core team alignment with long-term protocol success |
| Treasury | 10% | 2,100,000,000 | Governance-controlled | Protocol operations, security bounties, emergency reserves |

### Vesting Schedule Detail

```
Year 0:  6.3B (airdrop) + 0.525B (validator) + 0 (ecosystem) + 0 (team) + 0.21B (treasury) = 7.035B
Year 1:  +0.525B (validator) + 1.05B (ecosystem) + 0.7875B (team) + 0.21B (treasury) = 9.6075B
Year 2:  +0.525B (validator) + 1.05B (ecosystem) + 0.7875B (team) + 0.21B (treasury) = 12.18B
Year 3:  +0.525B (validator) + 1.05B (ecosystem) + 0.7875B (team) + 0.21B (treasury) = 14.7525B
Year 4:  +0.525B (validator) + 0 (ecosystem) + 0.7875B (team) + 0.21B (treasury) = 16.275B
Year 5:  +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 17.01B
Year 6:  +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 17.745B
Year 7:  +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 18.48B
Year 8:  +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 19.215B
Year 9:  +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 19.95B
Year 10: +0.525B (validator) + 0 + 0 + 0.21B (treasury) = 20.685B
```

Remaining ~315M QNTO stays in treasury reserve for long-term protocol needs.

---

## Emission Schedule

### Block Reward Model

Qanto uses an **asymptotic reduction curve** rather than discrete halvings. This avoids the supply shocks and miner capitulation events associated with Bitcoin-style halving cycles.

```
Reward(t) = InitialReward × 0.999 ^ (elapsed_seconds / 8,400,000)
```

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| **Initial Reward** | 50 QAN per block | Competitive early miner incentive |
| **Reduction Interval** | 8,400,000 seconds (~97.2 days) | Smooth decay |
| **Reduction Factor** | 0.999 (0.1% per interval) | Predictable, gradual decline |
| **Block Time Target** | 1.0 second (testnet) / 60 seconds (mainnet initial) | High-throughput testing |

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
| Validators | 70% | Block production incentive |
| Development Fund | 20% | Protocol development |
| Burn | 10% | Deflationary pressure |

### Burn Mechanism

- **10% of all fees** are permanently burned (sent to `0x0000...0000`)
- **State rent** on pruned slots is partially burned (5%)
- **Slashing** penalties are 50% burned, 50% redistributed to honest validators
- Creates a **deflationary counter-force** to emission inflation

---

## Staking Rewards and Validator Economics

### Staking Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| `STAKE_AVERAGE_BASELINE` | 50,000 QAN | Average baseline for validator classification |
| `STAKE_SIGNIFICANT_THRESHOLD` | 200,000 QAN | Threshold for "Beneficial" classification |
| `MIN_TX_FEE` | 100 base units | Minimum transaction fee |
| Minimum Stake (testnet) | 10,000 QAN | Testnet entry threshold |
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
