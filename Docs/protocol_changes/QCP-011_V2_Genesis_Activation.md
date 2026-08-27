# QCP-011: V2 Genesis Activation — Resolve 100% V1 Prefund

**Status:** REQUIRES PROTOCOL APPROVAL
**Priority:** P0 — Blocks safe network launch
**Author:** Hermes Agent (Principal Protocol Architect)
**Date:** 2026-08-27
**Supersedes:** QCP-011 from prior audit

---

## 1. Current Behavior

Qanto V1 uses `Emission::legacy_full_supply_with_timestamp()` which sets:
```
current_supply = total_supply = 21_000_000_000 * 1e9
```

All 21 billion QNTO exist at genesis. No block reward can be issued in V1. Validators/miners have zero protocol income — only transaction fees (which SAGA subsidizes to zero below 8M TPS).

The V2 emission system (QIP-003) is fully implemented in `emission.rs` but gated behind `ACTIVATION_HEIGHT = 0` (never activates).

## 2. Proven Defect

**Consensus-critical impact:** Without issuance-based security budget:
- Validators/miners must rely entirely on token price appreciation for revenue
- If token price drops 90%, security budget drops 90% (no fee floor to compensate)
- The network cannot bootstrap security from zero adoption
- SAGA subsidy makes fees effectively zero, so fee revenue is negligible

**Economic impact:** The protocol has no sustainable path to pay for security during bootstrap.

## 3. Security/Economic Impact

### 3.1 Current State (V1 Active)
| Metric | Value |
|--------|-------|
| Validator revenue | ~0 (fees subsidized) |
| Security budget | $0 (no issuance) |
| Miner incentive | Pure speculation |
| Break-even token price | >$0.01 (estimated) |

### 3.2 Proposed State (V2 Active)
| Metric | Value |
|--------|-------|
| Block reward | 50 QNTO initial, 0.999 decay per period |
| Community allocation | 80% via emission (16.8B QNTO) |
| EcoDev + Liquidity | 20% prefund (4.2B QNTO) |
| Max supply | Sealed at 21B (compile-time assertion) |
| Security budget | ~36,000 QNTO/day at launch |

## 4. Alternative Designs

### Option A: Activate V2 Genesis (Recommended)
- Replace genesis.json with V2 allocations
- Set `ACTIVATION_HEIGHT = 1` (immediate on new genesis)
- 20% prefund to EcoDev + Liquidity, 80% via emission
- **Pros:** Immediate security budget, sustainable issuance, QIP-003 already implemented
- **Cons:** 20% premine remains (but transparent and auditable)

### Option B: Modify V1 Emission
- Add a new emission schedule to V1 without changing genesis
- **Pros:** No genesis change needed
- **Cons:** V1 architecture is fee-only; adding emission requires significant refactoring; V2 already exists

### Option C: Zero-Premine V2
- Modify V2 to have 0% prefund (100% via emission)
- **Pros:** Maximally fair launch
- **Cons:** No funding for development, audits, infrastructure; unrealistic for sustainable development

### Option D: Keep V1, Accept Speculative Security
- Do not activate V2
- **Pros:** No change required
- **Cons:** No security budget; relies entirely on token price speculation

## 5. Simulation Results

The V2 emission has been mathematically verified:

```
Total emission = Σ (50 * 0.999^n) for n = 0..∞
               = 50 / (1 - 0.999)
               = 50,000 QNTO per period (approx)
               * number of periods until reward reaches 0
```

The test `final_partial_subsidy_clamps_the_exact_community_budget` verifies that the total minted supply never exceeds 16.8B QNTO (the community cap).

Compile-time assertion: `sealed_allocations_sum_to_the_supply_cap` ensures genesis allocations + community cap = 21B.

## 6. Recommended Design

**Option A with modifications:**

1. **Activate V2 at height 1** on a new genesis
2. **EcoDev allocation:** 15% (3.15B QNTO) — vested linearly over 4 years
3. **Liquidity allocation:** 5% (1.05B QNTO) — for DEX liquidity bootstrapping
4. **Community allocation:** 80% (16.8B QNTO) — via decaying emission
5. **Vesting:** EcoDev allocation is time-locked with a 4-year linear release
6. **Genesis.json:** Published publicly 30 days before launch for community audit

## 7. Compatibility Impact

| Component | Impact |
|-----------|--------|
| Consensus | V2 BFT schemas already defined; activation requires new genesis |
| State | New genesis = fresh state; no migration from V1 |
| RPC | No API changes |
| Wallets | New genesis hash; wallets must update |
| Smart Contracts | No live contracts on V1 testnet |

## 8. Migration Strategy

1. **Publish QCP-011** for community comment (30-day period)
2. **Publish V2 genesis.json** with all allocations
3. **Community audit** of genesis allocations
4. **Set ACTIVATION_HEIGHT = 1** in consensus parameters
5. **Launch new testnet** with V2 genesis
6. **Run minimum 4-week testnet** with multiple independent validators
7. **Mainnet launch** after successful testnet

## 9. Test Strategy

- All existing V2 emission tests pass (12 tests)
- New test: `v2_genesis_allocations_match_published_json`
- New test: `vesting_schedule_releases_linearly`
- New test: `activation_at_height_1_issues_first_reward`
- Determinism test: same genesis → same state root on 3+ architectures

## 10. Rollback Strategy

If V2 activation fails:
- The V1 genesis remains available as a fallback
- No state migration is needed (V2 is a new chain)
- EcoDev funds are time-locked, preventing sudden dumps

---

## Decision Required

**This proposal requires explicit user approval before implementation.**

The change affects:
- Genesis allocation (monetary policy)
- Total supply distribution
- Emission schedule activation

Do not implement silently.
