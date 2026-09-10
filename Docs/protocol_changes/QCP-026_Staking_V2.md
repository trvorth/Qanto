# QCP-026: Staking V2 — Liquid Staking and Auto-Compounding

**Status:** DRAFT — For Governance Review
**Created:** 2026-09-10
**Author:** Protocol Engineering
**Severity:** High (user experience, network security)
**Category:** Staking / Economics

---

## 1. Abstract

This proposal defines **Staking V2**, a comprehensive upgrade to Qanto's staking infrastructure. It introduces liquid staking derivatives (LSDs), auto-compounding rewards, flexible unbonding periods, slashing insurance, and a validator reputation system. These features significantly improve capital efficiency for stakers, enhance network security through better incentives, and create a foundation for DeFi composability with staked QNTO.

---

## 2. Motivation

### 2.1 Current Limitations

The current staking system has several limitations that reduce capital efficiency and user experience:

| Limitation | Impact | Current Behavior |
|------------|--------|------------------|
| **Illiquid staked tokens** | Capital inefficiency | Staked QNTO is locked and non-transferable |
| **No auto-compounding** | Suboptimal returns | Rewards must be manually claimed and re-staked |
| **No unbonding period** | Security risk | Unbonding not enforced (audit finding PTG-05) |
| **No slashing insurance** | Staker risk | Delegators bear full slashing risk |
| **Basic reputation** | Poor validator selection | Limited signals for delegator choice |
| **Fixed lockup** | Inflexibility | No options between full-lock and no-lock |

### 2.2 Design Goals

| Goal | Metric | Target |
|------|--------|--------|
| **Capital Efficiency** | Ratio of productive staked capital | >90% (from current ~60%) |
| **Reward Optimization** | Effective APR with compounding | +3-8% improvement |
| **Security** | Economic security per unit staked | Increase by 2x |
| **User Experience** | Time to manage staking position | < 30 seconds |
| **DeFi Composability** | Number of DeFi integrations using LSDs | 5+ within 6 months |

---

## 3. Liquid Staking Derivatives

### 3.1 Overview

When users stake QNTO via Staking V2, they receive **stQNTO** (Staked QNTO), a liquid staking derivative token representing their staking position. stQNTO can be freely transferred, traded, and used in DeFi protocols while the underlying QNTO continues earning staking rewards.

### 3.2 Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│              Liquid Staking Architecture                         │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  User Flow:                                                      │
│                                                                  │
│  ┌──────────┐         ┌─────────────────┐        ┌──────────┐  │
│  │  User    │ ──────▶ │  Staking V2     │ ─────▶ │  stQNTO  │  │
│  │  QNTO    │  Stake  │  Contract       │  Mint  │  Token   │  │
│  └──────────┘         └─────────────────┘        └──────────┘  │
│                              │                        │          │
│                              ▼                        ▼          │
│                     ┌─────────────────┐      ┌────────────────┐ │
│                     │  Validator Set  │      │  DeFi Protocols│ │
│                     │  (Active Stake) │      │  - Lending     │ │
│                     └─────────────────┘      │  - DEX         │ │
│                                               │  - Derivatives │ │
│                                               └────────────────┘ │
│                                                                  │
│  Exchange Rate:                                                  │
│  stQNTO/QNTO = (total_staked + total_rewards) / total_stQNTO   │
│  (Increases over time as rewards accrue)                        │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 3.3 stQNTO Token Standard

| Property | Value |
|----------|-------|
| **Token Standard** | ERC-4626 (via QEVM) + Native Qanto token |
| **Rebasing** | Non-rebasing (value accrues via exchange rate) |
| **Transferable** | Yes — freely transferable between addresses |
| **Composable** | Compatible with DeFi lending, DEXs, derivatives |
| **Redemption** | Instant (via liquidity pool) or unbonding period |
| **Reward Source** | Block rewards + transaction fees + state rent |

### 3.4 Exchange Rate Mechanism

The stQNTO/QNTO exchange rate increases over time as staking rewards accrue:

```
Exchange Rate(t) = (Total Staked QNTO + Accumulated Rewards) / Total stQNTO Supply

Initial Rate: 1 stQNTO = 1.000000 QNTO
After 1 year (10% APR): 1 stQNTO = 1.100000 QNTO
After 5 years: 1 stQNTO = 1.610510 QNTO
```

**Example:**
```
1. Alice stakes 1,000 QNTO → receives 1,000 stQNTO
2. After 1 year (10% APR): 1,000 stQNTO = 1,100 QNTO
3. Alice redeems 1,000 stQNTO → receives 1,100 QNTO
4. Profit: 100 QNTO (10% return)
```

### 3.5 Instant Redemption via Liquidity Pool

To avoid waiting for the unbonding period, stQNTO holders can redeem via an automated liquidity pool:

```rust
struct StakingLiquidityPool {
    qnto_reserves: u128,        // Available QNTO for instant redemption
    stqnto_reserves: u128,      // Available stQNTO for deposits
    fee_basis_points: u16,      // 10-50 bps (0.1%-0.5%)
    max_daily_redemption: u128, // Rate limit for security
}
```

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Slippage** | 0.1% – 1.0% | Based on pool utilization |
| **Fee** | 10 – 50 bps | Fee for instant redemption |
| **Daily Limit** | 5% of total staked | Maximum daily instant redemption |
| **Rebalance Threshold** | 20% reserves | Triggers validator rebalancing |

---

## 4. Auto-Compounding Rewards

### 4.1 Overview

Auto-compounding automatically reinvests staking rewards, converting simple interest into compound interest. This eliminates manual claiming and re-staking, improving effective APR by 3-8% depending on reward rate and compounding frequency.

### 4.2 Compounding Mechanism

```rust
struct AutoCompoundConfig {
    enabled: bool,              // User toggle for auto-compound
    frequency: CompoundFrequency, // How often to compound
    threshold: u128,            // Minimum reward amount to compound
    max_gas_fee: u128,          // Maximum gas fee willing to pay
}

enum CompoundFrequency {
    PerBlock,    // Every block (~60s) — highest return, highest gas
    PerEpoch,    // Every 1,000 blocks — balanced
    PerDay,      // Every ~1,440 blocks — gas efficient
    Custom(u64), // User-defined block interval
}
```

### 4.3 Compounding Frequency Analysis

| Frequency | Effective APR (10% base) | Gas Cost | Net Benefit |
|-----------|--------------------------|----------|-------------|
| **Per Block** | 10.517% | High | +0.517% - gas |
| **Per Epoch (1K blocks)** | 10.509% | Medium | +0.509% - gas |
| **Per Day** | 10.471% | Low | +0.471% - gas |
| **Manual (weekly)** | 10.380% | Lowest | +0.380% - gas |
| **No Compounding** | 10.000% | None | Baseline |

### 4.4 Auto-Compounding Contract

```solidity
// QEVM-compatible auto-compound contract
contract AutoCompound {
    mapping(address => CompoundConfig) public configs;
    
    // Called by keeper network or user
    compound(address user) external {
        CompoundConfig memory config = configs[user];
        require(config.enabled, "Auto-compound disabled");
        
        uint256 rewards = getRewards(user);
        if (rewards < config.threshold) return;
        
        uint256 gasCost = tx.gasprice * gasleft();
        if (gasCost > config.max_gas_fee) return;
        
        // Re-stake rewards
        stakingContract.stake{value: rewards}(user);
        emit Compounded(user, rewards, block.timestamp);
    }
}
```

### 4.5 Keeper Network

A decentralized keeper network incentivizes auto-compounding execution:

| Role | Responsibility | Incentive |
|------|----------------|-----------|
| **Keeper** | Monitors positions, triggers compounding | Small fee from compounder |
| **Validator** | Includes compound transaction | Transaction fee |
| **Delegator** | Configures auto-compound preference | Higher effective APR |

---

## 5. Flexible Unbonding Periods

### 5.1 Overview

Staking V2 introduces configurable unbonding periods, allowing stakers to choose between faster access to funds and higher rewards. This replaces the binary staked/unstaked model with a spectrum of options.

### 5.2 Unbonding Tiers

| Tier | Unbonding Period | Reward Multiplier | Slashing Risk | Use Case |
|------|-----------------|-------------------|---------------|----------|
| **Instant** | 0 blocks (via liquidity pool) | 0.5x | Low | Active trading |
| **Fast** | 1,000 blocks (~17 hours) | 0.8x | Medium | Short-term |
| **Standard** | 10,000 blocks (~7 days) | 1.0x | Standard | General staking |
| **Extended** | 50,000 blocks (~35 days) | 1.2x | High | Long-term |
| **Maximum** | 100,000 blocks (~70 days) | 1.5x | Highest | Maximum yield |

### 5.3 Unbonding Queue Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                 Unbonding Queue Architecture                     │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Unbond Request ──▶ Queue Position ──▶ Unbonding Period ──▶ Complete
│                                                                  │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │                   Unbonding Queue                          │  │
│  │                                                            │  │
│  │  Position 1: [====        ] 40% complete, ~4 days left   │  │
│  │  Position 2: [====        ] 40% complete, ~4 days left   │  │
│  │  Position 3: [==          ] 20% complete, ~5.5 days left  │  │
│  │  Position 4: [=           ] 10% complete, ~6 days left   │  │
│  │  ...                                                       │  │
│  │  Position N: [=           ]  5% complete, ~6.5 days left │  │
│  │                                                            │  │
│  └───────────────────────────────────────────────────────────┘  │
│                                                                  │
│  Rate Limiting:                                                 │
│  - Max 10% of total stake can unbond per day (per validator)   │
│  - Max 5% of total stake can unbond per day (network-wide)     │
│  - Dynamic adjustment based on network conditions               │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 5.4 Unbonding Security

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| **Network-wide daily limit** | 5% of total stake | Prevents mass unbonding attacks |
| **Per-validator daily limit** | 10% of validator stake | Prevents validator exit scams |
| **Emergency unbonding** | 2x fee, bypasses queue | For Security Council interventions |
| **Queue acceleration** | Pay fee to move up queue | Optional fast-track |

---

## 6. Slashing Insurance

### 6.1 Overview

Slashing insurance protects delegators from losses due to validator misbehavior. A portion of staking rewards is diverted to an insurance fund that compensates affected delegators when slashing occurs.

### 6.2 Insurance Fund Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                  Slashing Insurance Fund                         │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Premium Collection (from staking rewards):                     │
│  ┌──────────┐   2-5% of    ┌─────────────────┐                │
│  │ Staking  │ ──────────▶  │ Insurance Fund   │                │
│  │ Rewards  │   rewards    │ (Smart Contract) │                │
│  └──────────┘              └────────┬──────────┘                │
│                                      │                           │
│                          ┌───────────┼───────────┐              │
│                          ▼           ▼           ▼              │
│                  ┌──────────┐ ┌──────────┐ ┌──────────┐       │
│                  │  Slash   │ │  Claim   │ │ Treasury │       │
│                  │  Event   │ │  Payout  │ │  Reserve │       │
│                  └──────────┘ └──────────┘ └──────────┘       │
│                                                                  │
│  Coverage:                                                      │
│  - Double signing: Up to 80% of slashed amount                │
│  - Downtime: Up to 50% of slashed amount                      │
│  - Invalid blocks: Up to 60% of slashed amount                │
│  - Eclipse attack: Up to 70% of slashed amount                │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 6.3 Insurance Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Premium Rate** | 2-5% of staking rewards | Deducted before auto-compounding |
| **Coverage Ratio** | 50-80% | Varies by offense type |
| **Deductible** | 10% of slash | Delegator absorbs first 10% |
| **Max Coverage** | 10,000,000 QNTO | Per-incident maximum |
| **Fund Minimum** | 1% of total staked | Before reducing premiums |
| **Fund Maximum** | 5% of total staked | Excess distributed to stakers |

### 6.4 Claim Process

```rust
struct SlashingClaim {
    delegator: Address,
    validator: Address,
    slashing_event_id: Hash,
    slashed_amount: u128,
    claimable_amount: u128,
    evidence: Vec<u8>,
    deadline: u64, // Must claim within 30 days
}

fn process_claim(claim: SlashingClaim) -> Result<u128, Error> {
    // Verify slashing event
    let event = verify_slashing_event(claim.slashing_event_id)?;
    
    // Calculate coverage
    let coverage_ratio = match event.offense_type {
        OffenseType::DoubleSign => 0.80,
        OffenseType::Downtime => 0.50,
        OffenseType::InvalidBlock => 0.60,
        OffenseType::Eclipse => 0.70,
    };
    
    let deductible = claim.slashed_amount * 10 / 100;
    let claimable = (claim.slashed_amount - deductible) * coverage_ratio;
    
    // Ensure fund solvency
    let fund_balance = insurance_fund.balance();
    let actual_payout = std::cmp::min(claimable, fund_balance);
    
    // Transfer to delegator
    insurance_fund.transfer(claim.delegator, actual_payout)?;
    
    Ok(actual_payout)
}
```

### 6.5 Fund Sustainability

| Scenario | Fund Impact | Premium Adjustment |
|----------|-------------|-------------------|
| Low slashing activity (<1%/year) | Fund grows | Premium decreases |
| Normal slashing activity (1-3%/year) | Fund stable | Premium stable |
| High slashing activity (>5%/year) | Fund depletes | Premium increases |
| Mass slashing event (>10% of stake) | Fund exhausted | Emergency governance intervention |

---

## 7. Validator Reputation System

### 7.1 Overview

The validator reputation system provides delegators with comprehensive, on-chain metrics to evaluate validators. It goes beyond simple stake-weighted selection to include performance history, community contributions, and security practices.

### 7.2 Reputation Score Components

```
Reputation Score = Σ(Component_i × Weight_i)

Components:
┌─────────────────────────────────────────────────────────────────┐
│  Component              │ Weight │ Metric                       │
├─────────────────────────┼────────┼──────────────────────────────┤
│  Uptime Score           │  25%   │ Blocks signed / blocks expected│
│  Slashing History       │  20%   │ Inverse of slashing events    │
│  Commission Stability   │  10%   │ Low variance in commission     │
│  Stake Decentralization │  10%   │ Gini coefficient of stake      │
│  Green Mining           │  10%   │ Carbon offset verification     │
│  Community Contribution │  10%   │ Governance participation       │
│  Security Practices     │  10%   │ HSM usage, sentry nodes        │
│  Karma                  │   5%   │ Community reputation           │
└─────────────────────────┴────────┴──────────────────────────────┘
```

### 7.3 Reputation Tiers

| Tier | Score Range | Benefits | Delegator Incentive |
|------|-------------|----------|---------------------|
| **Diamond** | 95-100 | Priority block production, bonus rewards | +15% staking rewards |
| **Platinum** | 85-94 | Standard block production | +10% staking rewards |
| **Gold** | 70-84 | Standard block production | +5% staking rewards |
| **Silver** | 50-69 | Reduced block production | Baseline rewards |
| **Bronze** | 30-49 | Minimal block production | -10% rewards |
| **Probation** | 0-29 | No block production | Slashing risk |

### 7.4 Reputation Tracking

```rust
struct ValidatorReputation {
    validator: Address,
    overall_score: u128,         // 0-10000 (0-100.00 with 2 decimals)
    components: ReputationComponents,
    history: Vec<ReputationSnapshot>,
    last_updated: u64,
}

struct ReputationComponents {
    uptime_score: u128,          // 0-10000
    slashing_score: u128,        // 0-10000
    commission_score: u128,      // 0-10000
    decentralization_score: u128,// 0-10000
    green_mining_score: u128,    // 0-10000
    community_score: u128,       // 0-10000
    security_score: u128,        // 0-10000
    karma: u128,                 // 0-10000
}

fn calculate_reputation(v: &Validator) -> u128 {
    let c = &v.reputation.components;
    let score = c.uptime_score * 25
        + c.slashing_score * 20
        + c.commission_score * 10
        + c.decentralization_score * 10
        + c.green_mining_score * 10
        + c.community_score * 10
        + c.security_score * 10
        + c.karma * 5;
    score / 100 // Weighted average
}
```

### 7.5 Reputation Decay

Reputation decays over time to ensure validators maintain performance:

| Component | Decay Period | Decay Rate |
|-----------|--------------|------------|
| **Uptime** | Rolling 30 days | Immediate |
| **Slashing** | 365 days | -10% per year |
| **Commission** | Rolling 90 days | Immediate |
| **Community** | Rolling 180 days | -20% per year |
| **Green Mining** | 365 days | -50% per year |

### 7.6 Reputation-Based Reward Adjustment

```rust
fn calculate_reward_multiplier(reputation: u128) -> u128 {
    match reputation {
        9500..=10000 => 1500, // 1.5x (Diamond)
        8500..=9499  => 1300, // 1.3x (Platinum)
        7000..=8499  => 1100, // 1.1x (Gold)
        5000..=6999  => 1000, // 1.0x (Silver)
        3000..=4999  => 900,  // 0.9x (Bronze)
        _            => 500,  // 0.5x (Probation)
    }
}
```

---

## 8. Migration from Staking V1

### 8.1 Migration Path

| Phase | Action | Timeline |
|-------|--------|----------|
| **Phase 1** | Deploy Staking V2 contracts alongside V1 | T+4 weeks |
| **Phase 2** | Users opt-in to migrate positions | T+4 to T+12 weeks |
| **Phase 3** | Default new stakes to V2 | T+12 weeks |
| **Phase 4** | V1 stakes auto-migrate at maturity | T+24 weeks |
| **Phase 5** | V1 deprecated | T+36 weeks |

### 8.2 Backward Compatibility

- Existing staking positions continue to function
- No forced migration — users choose when to upgrade
- V1 rewards continue until migration
- Same validator set for both V1 and V2 during transition

---

## 9. Implementation Plan

| Component | Effort | Dependencies |
|-----------|--------|--------------|
| **Liquid Staking (stQNTO)** | 6 weeks | QEVM compatibility |
| **Auto-Compounding** | 3 weeks | Liquid staking |
| **Unbonding Queue** | 2 weeks | None |
| **Slashing Insurance** | 4 weeks | Slashing conditions (QCP-019) |
| **Reputation System** | 4 weeks | Validator metrics |
| **Testing & Audit** | 6 weeks | All components |
| **Governance Vote** | 2 weeks | Audit complete |
| **Total** | **27 weeks** | Sequential + parallel |

---

## 10. Security Considerations

| Risk | Probability | Impact | Mitigation |
|------|-------------|--------|------------|
| LSD depeg | Medium | High | Over-collateralization, instant redemption |
| Auto-compound exploit | Low | High | Formal verification, timelock |
| Insurance fund drain | Low | Medium | Coverage limits, premium adjustment |
| Reputation manipulation | Medium | Medium | Multiple independent signals |
| Smart contract bug | Low | Critical | Audit, formal verification, bug bounty |

---

## 11. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Economics Team | — | Pending |
| Security Team | — | Pending |
| Governance | — | Pending |

---

*Related: [QCP-024 Mainnet Readiness](../protocol_changes/QCP-024_Mainnet_Readiness.md) | [Validator Guide](../guide/VALIDATOR_GUIDE.md) | [Tokenomics](../guide/TOKENOMICS.md) | [Security Best Practices](../guide/SECURITY_BEST_PRACTICES.md)*
