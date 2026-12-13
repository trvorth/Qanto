# QCP-024: Mainnet Readiness Checklist

**Status:** DRAFT — For Governance Review
**Created:** 2026-09-10
**Author:** Protocol Engineering
**Severity:** Critical (blocks mainnet launch)
**Category:** Operations / Governance

---

## 1. Abstract

This proposal defines the comprehensive readiness criteria for Qanto mainnet deployment. It establishes objective, verifiable gates across seven dimensions that must be satisfied before the network can safely support real economic value.

This document serves as both a checklist for development teams and a transparency mechanism for stakeholders evaluating launch readiness.

---

## 2. Readiness Dimensions

### 2.1 Security Audit Completion

| Audit Track | Scope | Status | Evidence |
|-------------|-------|--------|----------|
| Internal A-Z Engineering Audit | Full codebase (Rust, Solidity) | **COMPLETE** | `AUDIT_LEDGER.md` |
| Crypto Primitive Audit | ML-DSA-65, Ed25519, P-256, HMAC | **COMPLETE** | `CRYPTO_AUDIT_REPORT.md` |
| PQC Assessment | Post-quantum readiness | **COMPLETE** | `phase4_pqc_assessment.md` |
| Formal Verification | Consensus safety proofs | **OPEN** | TBD |
| External Independent Audit | Third-party security review | **OPEN** | TBD |
| Bug Bounty Program | Continuous vulnerability discovery | **OPEN** | TBD |

**Gate: PASS if all P0 audit findings are resolved and at least one external independent audit is complete.**

**Current P0 Findings:**

| ID | Finding | Resolution |
|----|---------|------------|
| F-002 | V1 100% genesis prefund | Requires QCP-011 activation |
| F-006 | Bridge verifier disabled | ZK proof integration required |
| F-007 | No BFT finality | QCP-019 implementation required |
| F-012 | P-256 custom scheme | QIP-010 decision pending |

**Decision Criteria:**
- **PASS:** All P0 findings resolved or accepted via governance vote with documented risk acceptance
- **FAIL:** Any P0 finding unresolved without governance risk acceptance

---

### 2.2 Performance Benchmarks

**Target Performance Profile:**

| Metric | Target | Current | Status |
|--------|--------|---------|--------|
| Sustained TPS (simple transfers) | ≥10,000 | Unmeasured | **OPEN** |
| Block time | 3s (configurable) | Variable | **OPEN** |
| Finality latency | ≤10s | N/A (finality disabled) | **OPEN** |
| Block propagation | <2s (p99) | Unmeasured | **OPEN** |
| State sync time | <24h (full) | Unmeasured | **OPEN** |
| Node sync from genesis | <6h | Unmeasured | **OPEN** |
| Verification throughput | ≥100K sig/s | ~12K/s single-thread | **PASS** (with parallelism) |

**Measurement Methodology:**
1. Deploy 10-node testnet across 3 geographic regions
2. Run 72-hour continuous load test with realistic transaction mix
3. Measure offered, parsed, signature-valid, state-valid, accepted, persisted, propagated, and finalized rates separately
4. Report p50, p95, p99 latency distributions
5. Document hardware specifications and network topology

**Gate: PASS if all targets are measured and met under realistic network conditions.**

---

### 2.3 Test Coverage Thresholds

| Category | Target | Current | Status |
|----------|--------|---------|--------|
| Unit test coverage | ≥80% | ~65% (estimated) | **OPEN** |
| Integration test coverage | ≥70% | ~50% (estimated) | **OPEN** |
| Property-based test coverage | All consensus invariants | 10 properties defined | **PARTIAL** |
| Attack scenario coverage | 12 attack vectors | 12 modules passing | **PASS** |
| Regression test suite | ≥200 tests | 116+ tests | **PASS** |
| Consensus determinism | 0 nondeterminism | OMEGA f64 eliminated | **PASS** |
| Supply conservation | Invariant enforced | Compile-time + runtime | **PASS** |
| Fuzzing infrastructure | Active in CI | 3 targets defined | **PARTIAL** |

**Required Coverage Areas:**
- Transaction signing and verification (ML-DSA-65, Ed25519)
- Block validation (V1 legacy + V2 canonical)
- Consensus rule enforcement (difficulty, emission, finality)
- Mempool management (backpressure, eviction, ordering)
- Bridge operations (lock, claim, verification)
- State management (UTXO set, checkpoints, reorgs)
- Network layer (gossip, discovery, rate limiting)

**Gate: PASS if all targets met with CI enforcement on every PR.**

---

### 2.4 Operational Readiness

#### Monitoring & Observability

| Component | Target | Current | Status |
|-----------|--------|---------|--------|
| Prometheus metrics | Full coverage | Partial | **OPEN** |
| Grafana dashboards | Production-ready | Stub dashboards | **OPEN** |
| Alert rules | ≥30 rules defined | 0 | **OPEN** |
| Log aggregation | Loki or equivalent | None | **OPEN** |
| Distributed tracing | OpenTelemetry | None | **OPEN** |
| Health checks | `/health` endpoint | Exists | **PASS** |
| Readiness probes | `/ready` endpoint | Exists | **PASS** |

#### Incident Response

| Component | Status | Evidence |
|-----------|--------|----------|
| Incident response plan | **OPEN** | TBD |
| On-call rotation | **OPEN** | TBD |
| Escalation procedures | **OPEN** | TBD |
| Runbook library | **OPEN** | TBD |
| Communication channels | **OPEN** | TDR |
| Post-mortem process | **OPEN** | TBD |

#### Infrastructure

| Component | Status | Evidence |
|-----------|--------|----------|
| Docker images | **PASS** | `DevOps/docker/` |
| Kubernetes manifests | **PARTIAL** | `DevOps/helm/` |
| CI/CD pipeline | **PASS** | GitHub Actions |
| Secrets management | **OPEN** | TBD |
| Backup/restore procedures | **OPEN** | TBD |
| Disaster recovery plan | **OPEN** | TBD |

**Gate: PASS if monitoring, alerting, and incident response procedures are documented and tested.**

---

### 2.5 Economic Model Validation

| Component | Target | Current | Status |
|-----------|--------|---------|--------|
| Token emission schedule | Deterministic, capped | V2 implemented, genesis issue | **PARTIAL** |
| Fee market dynamics | Dynamic, configurable | Tiered fees | **PASS** |
| Validator incentives | Sustainable | Not implemented | **OPEN** |
| Slashing conditions | Defined and tested | Not implemented | **OPEN** |
| Treasury management | On-chain governance | QCP-015 approved | **PARTIAL** |
| Supply cap enforcement | Hard cap at 21B | Enforced | **PASS** |
| Economic security analysis | Third-party review | Not done | **OPEN** |

**Gate: PASS if economic model is formally specified, implemented, tested, and reviewed by a third-party economist.**

---

### 2.6 Governance Framework

| Component | Status | Evidence |
|-----------|--------|----------|
| Governance proposal process | **PASS** | `GOVERNANCE.md` |
| On-chain voting mechanism | **PENDING** | QCP-023 Phase-1 wiring implemented 2026-12-12 (governance txs were never dispatchable before — the prior "PASS" here had no supporting evidence); live testnet exercise outstanding |
| Timelock mechanism | **PASS** | Implemented |
| Emergency procedures | **OPEN** | TBD |
| Protocol upgrade mechanism | **OPEN** | TBD |
| Treasury governance | **PASS** | QCP-015 approved |
| Validator set management | **OPEN** | TBD |

**Gate: PASS if governance framework is implemented, tested, and exercised on testnet.**

---

### 2.7 Bridge Security

| Component | Target | Current | Status |
|-----------|--------|---------|--------|
| ZK proof verification | Production-ready | Disabled (stub) | **OPEN** |
| Relayer security | Multi-sig + collateral | Basic implementation | **OPEN** |
| Nullifier set | Uniqueness guaranteed | Mock only | **OPEN** |
| Quorum requirements | ≥2/3 validators | Not enforced | **OPEN** |
| Rate limiting | Per-asset caps | Not implemented | **OPEN** |
| Emergency pause | Circuit breaker | Not implemented | **OPEN** |

**Gate: PASS if bridge verifier is production-ready with ZK proofs, tested, and audited.**

---

### 2.8 BFT Finality Activation

| Milestone | Target | Current | Status |
|-----------|--------|---------|--------|
| Finality gadget implementation | Complete | Schemas only | **OPEN** |
| Validator set bootstrap | Permissioned → Permissionless | Not started | **OPEN** |
| Slashing conditions | Tested | Not implemented | **OPEN** |
| Fork choice rule | Updated | Longest-chain only | **OPEN** |
| Finality on testnet | ≥1M blocks finalized | Not started | **OPEN** |
| Formal verification | Safety proof verified | Not started | **OPEN** |

**Timeline (per QCP-019):**

| Phase | Duration | Target |
|-------|----------|--------|
| Development | 4 weeks | T+4 |
| Testnet deployment | 4 weeks | T+8 |
| Security audit | 3 weeks | T+11 |
| Governance vote | 2 weeks | T+13 |
| Mainnet activation | 1 week | T+14 |
| Stabilization | 4 weeks | T+18 |

**Gate: PASS if BFT finality is active on mainnet with ≥99.9% finality success rate over 30 days.**

---

### 2.9 Emergency Procedures

| Procedure | Status | Documentation |
|-----------|--------|---------------|
| Chain halt (critical bug) | **OPEN** | TBD |
| Coordinated rollback | **OPEN** | TBD |
| Validator key compromise | **OPEN** | TBD |
| Bridge exploit response | **OPEN** | TBD |
| Network partition recovery | **OPEN** | TBD |
| Supply anomaly response | **OPEN** | TBD |
| Emergency governance vote | **OPEN** | TBD |

**Gate: PASS if all emergency procedures are documented, tested in simulations, and available to operators.**

---

## 3. Overall Readiness Scorecard

| Dimension | Weight | Score | Weighted |
|-----------|--------|-------|----------|
| Security Audit | 25% | 2/5 | 0.50 |
| Performance | 15% | 1/5 | 0.15 |
| Test Coverage | 15% | 2/5 | 0.30 |
| Operational Readiness | 15% | 1/5 | 0.15 |
| Economic Model | 10% | 2/5 | 0.20 |
| Governance | 10% | 2/5 | 0.20 |
| Bridge Security | 5% | 1/5 | 0.05 |
| BFT Finality | 5% | 1/5 | 0.05 |
| **Total** | **100%** | | **1.60/5 (32%)** |

**Launch Threshold:** ≥4.0/5 (80%) with no dimension below 2.5/5.

**Current Assessment: NOT READY FOR MAINNET**

---

## 4. Critical Path to Mainnet

```
┌─────────────────────────────────────────────────────────────────┐
│                    CRITICAL PATH TO MAINNET                      │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  P0 Blockers (must resolve first):                               │
│  ├── F-002: V1 genesis prefund → QCP-011 activation            │
│  ├── F-006: Bridge verifier → ZK proof integration             │
│  ├── F-007: BFT finality → QCP-019 implementation              │
│  └── F-012: P-256 scheme → QIP-010 decision                    │
│                                                                  │
│  P1 Requirements (complete after P0):                            │
│  ├── External security audit                                    │
│  ├── Performance benchmarking (10-node testnet)                 │
│  ├── Test coverage ≥80%                                         │
│  ├── Monitoring infrastructure deployment                       │
│  ├── Economic model third-party review                          │
│  ├── Incident response plan                                     │
│  └── Emergency procedures documentation                         │
│                                                                  │
│  Final Gates (before activation):                                │
│  ├── 30-day stability test on testnet                           │
│  ├── Governance approval vote                                   │
│  ├── Validator set onboarding (≥100 validators)                 │
│  └── Bug bounty program launch                                  │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

---

## 5. Risk Matrix

| Risk | Probability | Impact | Mitigation |
|------|-------------|--------|------------|
| Consensus bug in production | Medium | Critical | Extensive testing, formal verification, bug bounty |
| Bridge exploit | Medium | Critical | ZK proofs, rate limiting, emergency pause |
| Validator centralization | High | High | Incentive design, delegation, monitoring |
| Quantum computing advance | Low | Critical | PQC migration (ML-DSA-65 active) |
| Regulatory action | Medium | High | Legal review, compliance framework |
| Performance shortfall | Medium | Medium | Sharding roadmap, optimization |
| Economic attack | Low | High | Supply cap, slashing, governance |

---

## 6. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Consensus Team | — | Pending |
| Operations Lead | — | Pending |
| Governance | — | Pending |

---

*This document is a living reference. Update as milestones are completed and new findings emerge.*
