# QCP-020: Continuous Remediation

**Status:** Active
**Created:** 2026-09-07
**Author:** Protocol Engineering & Security Team
**Category:** Audit / Remediation Process
**Supersedes:** N/A (new process proposal)

---

## 1. Abstract

This document establishes the **Continuous Remediation Protocol (QCP-020)**, defining how Qanto integrates ongoing security auditing, findings tracking, and systematic remediation into its development lifecycle. It documents the audit process, summarizes findings from the Master A-Z audit, and provides a transparent remediation status tracker.

The goal is to move from a point-in-time audit mindset to a continuous security posture where findings are tracked, prioritized, and resolved with clear ownership and verification.

---

## 2. Audit Process Overview

### 2.1 Audit Methodology

Qanto audits follow a structured multi-workstream approach:

| Phase | Activities | Output |
|-------|-----------|--------|
| **Phase 0: Baseline** | Repository inventory, toolchain verification, dirty-tree preservation | Baseline evidence ledger (B-001 through B-020) |
| **Phase 1: Reconnaissance** | Module graph generation, trust boundary mapping, critical-flow reconstruction | Architecture map, trust model, threat model |
| **Phase 2: Workstream Analysis** | Twelve parallel workstreams examining all system aspects | Findings catalog with severity ratings |
| **Phase 3: Remediation** | Implement fixes, add regression tests, contain unsafe features | Implemented fixes with evidence |
| **Phase 4: Verification** | Re-run test suites, verify fixes, assess residual risks | Updated evidence ledger, regression test results |
| **Phase 5: Reporting** | Compile master report, scorecard, readiness verdict | MASTER_A_Z_REPORT.md, readiness verdict |

### 2.2 Workstream Structure

The audit is organized into **twelve mandatory workstreams**:

| # | Workstream | Focus Area |
|---|-----------|------------|
| 1 | Codebase & Dependencies | Supply chain, licensing, dependency health |
| 2 | Consensus | Block validation, fork choice, finality |
| 3 | Cryptography & PQC | Hash functions, signatures, post-quantum |
| 4 | Tokenomics & Emission | Supply integrity, reward distribution, economics |
| 5 | Networking & P2P | Peer discovery, sync, transport security |
| 6 | Transactions & Mempool | UTXO model, transaction lifecycle, mempool |
| 7 | SAGA/ΩMEGA | AI governance, adaptive control, heuristics |
| 8 | Smart Contracts | Solidity suite, deployment, contract security |
| 9 | Performance & Scalability | Throughput, benchmarks, resource utilization |
| 10 | DevOps & Operations | Deployment, monitoring, recovery |
| 11 | Testing & Formal Verification | Test coverage, invariants, formal methods |
| 12 | Documentation & Specification | Accuracy, completeness, spec compliance |

### 2.3 Severity Classification

| Severity | Label | Definition | Response Requirement |
|----------|-------|------------|---------------------|
| **SEV-1** | Critical | Loss of authorization, supply integrity, deterministic state, consensus safety, or product path putting value at immediate risk | Must fix before any value-bearing network |
| **SEV-2** | High | Mandatory before mainnet; required for public testnet if exposed to untrusted networks | Must fix before public testnet |
| **SEV-3** | Medium | Should be resolved during P1/P2 hardening | Fix during hardening phase |
| **INFO** | Informational | Confirmed behavior or improvement suggestions; does not override higher-severity findings | Track; fix when practical |

---

## 3. Master A-Z Audit Summary

### 3.1 Scope

- **Audit period**: 2026-08-08 to 2026-08-09
- **Target**: Effective working tree at `/Users/cps/qanto`
- **Baseline commit**: `0478b60368df86ece44b9ad30766a724dfc60d50`
- **Expanded-mandate verdict**: **NOT SAFE FOR PRIVATE TESTNET**
- **Twelve-workstream verdict**: **NOT READY**

### 3.2 Findings Catalog

**Total findings**: 155 mandatory-workstream finding rows

| Severity | Count | Description |
|----------|-------|-------------|
| SEV-1 | 40 | Critical: authorization, consensus, state, supply safety |
| SEV-2 | 69 | High: mainnet/testnet readiness blockers |
| SEV-3 | 24 | Medium: hardening-phase items |
| INFO | 22 | Informational: confirmed behavior, improvements |

*Note: Some rows describe the same architectural defect from different workstreams; 155 is a catalog count, not 155 independent root causes.*

### 3.3 Top Five Conclusions

1. **Authorization is broken**: A transaction's self-supplied ML-DSA key is not bound to its claimed sender, and a block signer is not bound to its claimed validator. This breaks native authorization even though the signature primitive itself is real.

2. **State is global and non-atomic**: Competing branches mutate one global UTXO state in arrival order, with no branch state, apply/unapply journal, or atomic block transaction. Honest nodes can diverge.

3. **Consensus is non-deterministic**: Consensus-visible reward and block-size decisions depend on process-local state and floating arithmetic. The standalone integer emission engine is not the live rule.

4. **Hash and mining are broken**: The custom hash has a trailing-zero collision, CPU/GPU mining implementations are not equivalent, active finality is disabled, and startup synchronization is not a valid request/response protocol.

5. **Product paths are contained**: Bridge claims, dynamic sharding, unsafe slashing, and incomplete AMM paths have been contained or disabled. Containment prevents immediate exploitation but does not create a working protocol.

---

## 4. Remediation Status

### 4.1 Evidence-Based Scorecard

| Domain | Score / 100 | Status | Key Blocker |
|--------|------------|--------|-------------|
| Consensus Safety | 20 | **OPEN** | Unbound validator identity, incomplete block commitment, global fork state |
| Consensus Liveness | 25 | **OPEN** | Broken bootstrap, blocking reconnect, no finality |
| Determinism | 20 | **OPEN** | Local/floating rewards, arrival-dependent state |
| Supply Integrity | 10 | **OPEN** | Full-cap genesis coexists with uncapped live issuance |
| P2P Security | 25 | **OPEN** | Weak peer/key binding, eclipse controls, sync trust |
| DoS Resistance | 30 | **OPEN** | Validation arithmetic, RPC bulkheads incomplete |
| Cryptography | 30 | **OPEN** | Identity binding fails; custom hash collides |
| Post-Quantum Readiness | 25 | **OPEN** | ML-DSA primitive only; no end-to-end PQ |
| Crypto Agility | 30 | **OPEN** | No ratified versioning or migration protocol |
| Interoperability Security | 10 | **CONTAINED** | Bridge disabled; proof/finality/binding missing |
| State Sustainability | 15 | **OPEN** | No measured byte ledger or pruning policy |
| Storage Architecture | 25 | **OPEN** | Live state not parent-rooted/atomic/reorg-safe |
| Performance | 15 | **OPEN** | 10M+ TPS is arithmetic/synthetic; benchmark fails |
| Scalability | 15 | **OPEN** | Sharding disabled; bottlenecks unmodeled |
| Fee Sustainability | 10 | **OPEN** | No resource pricing or spam proof |
| Validator Economics | 5 | **OPEN** | Revenue, costs, and scenarios undefined |
| Fair-Launch Integrity | 10 | **OPEN** | Full supply in genesis contradicts mining emission |
| Treasury Sustainability | 0 | **OPEN** | No treasury model exists |
| Decentralization | 20 | **OPEN** | Small peer mesh, no diversity policy |
| Operational Reliability | 20 | **OPEN** | Clean-host launch, restore, rollback unproven |
| Developer Experience | 40 | **OPEN** | Workspace/docs substantial but rough edges remain |
| Code Quality | 35 | **OPEN** | Default passes but coupled modules, warnings remain |
| Test Strength | 45 | **OPEN** | 207 Rust + 38 Solidity pass but critical gaps remain |
| Mainnet Readiness | 5 | **OPEN** | Multiple launch blockers across all domains |

**Evidence-based aggregate: 20/100**

---

### 4.2 Implemented Fixes (Verified in Worktree)

The following fixes have been implemented and verified with regression tests:

| Fix | Type | Evidence | Residual Risk |
|-----|------|----------|---------------|
| Recompute inbound block ID; enforce fixed difficulty | FIX | `qantodag.rs:2920-2937`; 2 tests pass | Block commitment domain incomplete |
| Enforce SAGA reward + fee equality and coinbase distribution | FIX | `qantodag.rs:3119-3254`; forged-reward regression passes | Base reward still local/float |
| Stop unbound validator-name slashing | CONTAINMENT | `qantodag.rs:1870-1908`; equivocation test | Identity binding still absent |
| Disable automatic finality | CONTAINMENT | `qantodag.rs:4414-4419` | No active finality |
| Disable dynamic sharding | CONTAINMENT | `qantodag.rs:4414-4419` | No working hyper-sharding |
| Remove unsigned effort from fork weight; add lexical tie-breaking | PARTIAL FIX | `qantodag.rs:5864-5987`; 6 determinism tests | Duplicate parents, global state remain |
| Reject inputless mempool transactions | FIX | `transaction.rs:1051-1060`; regression passes | Full reorg-safe economics incomplete |
| Discard peer-supplied snapshot UTXOs | CONTAINMENT | `node.rs:957-990` | Authenticated sync unavailable |
| Timestamp blacklist and 24h expiry | FIX | `p2p.rs:74,780-787,1224-1255`; 6 tests | Eclipse/reconnect still weak |
| Fail closed in unsupported PQ verifier | FIX/CONTAINMENT | `pq_crypto.rs:15-38`; regression passes | Identity binding unresolved |
| Fail closed in ZK bridge SDK | CONTAINMENT | `qanto-zk-sdk/src/lib.rs:240-250`; SDK 5/5 | Bridge unavailable |
| Fix CPU DAG little-endian decoding | FIX | `myblockchain/src/qanhash.rs:1396-1420` | Backend parity still broken |
| Upgrade vulnerable dependencies | FIX/PARTIAL | `cargo audit` 0 vulns; strict deny still red | License/unsound deps remain |
| Add cargo-deny and Nextest policies | FIX | `deny.toml`; `.config/nextest.toml` | Policy not yet green |
| Stabilize PQ migration E2E test | FIX | `e2e_pqc_migration.rs:35-37,116-155`; passes | Not a real partition test |
| Add emission boundary/cap tests | TEST FIX | `e2e_mining_reward.rs:11-120`; 9 pass | Live consensus bypasses engine |
| Async Prometheus export | FIX | `metrics.rs:802-809,881-892,1685-1697`; passes | Dashboards incomplete |
| Harden Docker build context | FIX | `.dockerignore:1-65` | Image provenance incomplete |
| Harden Solidity contracts (WQNTO, QUSD, TGE, Drop, Sentinel) | FIX/PARTIAL | Exact diffs in contract annex | Peg, vesting, governance absent |
| Force QantoSwap entry points to revert | CONTAINMENT | `QantoSwapFactory.sol:18-25` | No AMM exists |
| Rewrite WQNTO deployer with validation | FIX | `SmartContracts/deploy_wqnto.js:1-152` | No public deployment authorized |
| Remove implicit `.env` loading from Hardhat | FIX | `SmartContracts/hardhat.config.js:1,26-32` | Operators must use env vars |
| Standardize chain ID and CEX metadata | FIX/CONTAINMENT | `cex-listing-payload.json` | Listing prohibited |
| Correct README, security, bridge, airdrop documentation | DOCUMENTATION | Root docs + `Docs/bridge-wqnto.md` | Remaining deltas tracked |

---

### 4.3 Critical Open Findings (SEV-1 Root Causes)

| Root Cause | Finding IDs | Impact | Status |
|------------|-------------|--------|--------|
| Native signer not bound to sender | PQC-001, TX-001 | Attacker can authenticate as victim sender | **OPEN** — QIP-001 required |
| Block signer not bound to validator | PQC-002, CNS-001 | Attacker can forge validator identity | **OPEN** — slashing contained |
| Collision-prone canonical hash | CRY-002 | Trailing-zero hash collision | **OPEN** — QIP-002 required |
| Block auth domain incomplete | CNS-005, CNS-007 | Accepted fields outside ID/signature | **OPEN** — versioned format required |
| Global arrival-dependent branch state | CNS-008, TX-003, TX-004 | Forks diverge honest nodes | **OPEN** — architecture rebuild |
| Non-atomic block application | CNS-009, TX-005 | Partial state after failure | **OPEN** — architecture rebuild |
| Process-local consensus inputs | CNS-003, CNS-006, SAGA-001 | Local state affects rewards/size | **OPEN** — SAGA must be advisory |
| No active safe finality | CNS-010, SPEC-002 | No signed irreversible checkpoint | **CONTAINED** — feature absent |
| Startup sync non-viable | NET-003-005 | Bootstrap broadcasts own state | **OPEN** — UTXOs discarded |
| QanHash backend divergence | POW-001, POW-002 | GPU/CPU compute different functions | **OPEN** — GPU must stay disabled |
| Incoherent live issuance/cap | ECO-003-006 | Genesis + emission both active | **OPEN** — QIP-003 required |
| Bridge proof authorization absent | ZK-001-002 | No real bridge verification | **CONTAINED** — claims fail closed |
| Incomplete financial products | SC-001-004 | No peg/AMM/vesting/governance | **CONTAINED** — in contracts/docs |
| Unsafe release paths | OPS-001-002, OPS-004 | Broken bootstrap, K8s, Helm | **OPEN** — launch blocker |
| Missing consensus regression oracle | WS11-001-002 | No permutation/reorg test corpus | **OPEN** — test gate blocker |

---

### 4.4 Remediation Roadmap

#### P0 — Regain Protocol Safety (Before Any Private Value Network)

1. Approve QIP-001 through QIP-006 design choices; keep bridge/AMM/sharding/finality disabled
2. Implement identity binding, complete typed block commitments, canonical roots/parents, one canonical hash with KATs
3. Implement branch-scoped immutable state, atomic batches, apply/unapply, deterministic reorg, crash recovery
4. Adopt one integer-only issuance/cap/genesis ledger; remove local/floating SAGA inputs
5. Align block size/wire encoding, nonblocking P2P recovery, authenticated sync
6. Restore all default/alternate build gates needed; disable optional backends that cannot pass
7. Run adversarial multi-process safety/liveness tests; obtain independent review

#### P1 — Public Testnet Hardening

1. Implement signed finality certificates and validator eligibility after P0
2. Add eclipse diversity, connection budgets, peer scoring, RPC rate limits
3. Produce resource-by-workload accounting, state-growth model, fee simulations
4. Make Ubuntu/Docker/Kubernetes deployment reproducible; add signed images, secrets management, monitoring
5. Retire unsound/unmaintained dependencies; resolve first-party license declarations
6. Raise Solidity coverage; add SAST, fuzz/invariant tests, independent contract review

#### P2 — Feature Completion (After Stable Public Testnet)

1. Implement approved product features: AMM, QUSD, vesting, governance lifecycle
2. Implement QIP-007 bridge on audited primitives; run replay/reorg/nullifier game days
3. Design sharding from canonical state roots and cross-shard atomicity
4. Establish crypto-agility governance, algorithm deprecation windows, dual-signature migration
5. Improve SDK/RPC specifications, developer fixtures, support/runbooks

#### P3 — Scale and Commercial Expansion (After Safety Gates)

1. Optimize measured bottlenecks with before/after profiles
2. Add provider/region diversity, archival/pruned roles, state rent if justified
3. Launch managed validators, RPC, indexing, monitoring without hidden extraction
4. Reassess governance concentration, MEV policy, hardware accessibility, economics

---

## 5. Regression Test Inventory

### 5.1 Tests Added or Repaired

| Test Suite | Result | Coverage |
|------------|--------|----------|
| Forged block ID and zero difficulty | 2/2 pass | Ingress containment; not full auth |
| SAGA reward/coinbase distribution | Passes | Equality/distribution only |
| Unbound equivocation slashing | 1/1 pass | Identity binding still absent |
| DAG determinism helpers | 6/6 pass | Well-formed sets only |
| P2P blacklist/envelope/rate-limit | 6/6 pass | Covered invalid messages only |
| Inputless mempool admission | 1/1 pass | Peer coinbase poisoning rejected |
| Unsupported PQ verification | In final suite | Fails closed |
| ZK SDK fail-closed pipeline | 5/5 pass | Nonzero proof rejected |
| Emission recurrence boundaries/cap | 9/9 pass | Standalone engine only |
| PQ migration/governor scheduling | Repaired | Not WAN/partition evidence |
| Async Prometheus handler | 1/1 pass | No blocking_read on async path |
| Hardhat current-source suite | 38/38 pass | 42.45% line coverage |
| Full Rust workspace | 207/207 pass, 1 skipped | Not consensus invariants |

### 5.2 Critical Missing Regressions

The following test categories remain absent and are required for production:

- Sender/validator key binding and migration tests
- Canonical block commitment vectors
- Trailing-zero hash separation tests
- CPU/OpenCL/CUDA/Metal KAT parity corpus
- Permutation-based fork/reorg/state-root property tests
- Atomic crash recovery under power loss
- Signed-finality safety/liveness proofs
- Multi-process P2P partition/snapshot tests
- State-growth/load/soak benchmarks
- Solidity invariant/fuzz/SAST coverage

---

## 6. Protocol Change Proposals

Seven approval-gated protocol changes require explicit design decisions:

| Proposal | Decision Required | Impact |
|----------|-------------------|--------|
| **QIP-001** | Bind versioned sender/validator identities to PQ keys | Changes who may spend and produce blocks |
| **QIP-002** | Adopt canonical collision-resistant hash with byte-exact QanHash | Changes IDs, Merkle roots, PoW, hardware kernels |
| **QIP-003** | Choose one genesis/allocation/emission/cap ledger | Changes monetary authorization |
| **QIP-004** | Introduce parent-rooted branch state, atomic commit/reorg, signed finality | Reconstructs state and finality semantics |
| **QIP-005** | Version block/wire/sync protocol with authenticated snapshots | Changes peer compatibility and bootstrap trust |
| **QIP-006** | Move SAGA/ΩMEGA outside consensus or commit integer edicts | Changes reward/fee/size governance |
| **QIP-007** | Define real bridge verification with source-finality, inclusion, nullifiers | Changes cross-chain mint authorization |

Each proposal includes: invariants, alternatives, compatibility, migration, rollback/halt, test plan, and explicit approval fields. None should be approved without simulations and independent design review.

---

## 7. Review Limitations & Honest Disclosure

This audit is an **internal engineering review**, not an independent audit. Key limitations:

1. **Unauthorized value remains possible** through unbound transaction and validator identities
2. **Honest-state convergence is not established** — branch state, canonical apply/unapply, and atomic persistence do not exist
3. **Consensus determinism is not established** — rewards and size depend on local state
4. **Supply integrity is not coherent** across genesis, live issuance, fees, restart, and cap
5. **No active finality or authenticated bootstrap** — fresh nodes cannot obtain proven canonical state
6. **Hash/mining contract is not portable** — GPU paths must remain disabled
7. **Bridge, AMM, sharding, stablecoin claims** are availability gaps, not completed features
8. **DoS and eclipse resistance are unproven** — needs real adversarial tests
9. **Alternate build assurance is red** — all-target, no-default, CUDA, Clippy, format gates fail
10. **Operational recovery is unproven** — no clean-host launch, restore, rollback, or soak passed
11. **Smart-contract assurance is shallow** — coverage and analyzer/fuzz/invariant evidence inadequate
12. **All reviewers shared the same repository, context, and organization boundary** — no external sign-off

**Unavailable tools** (evidence gaps, not passes): Slither, Mythril, Foundry/Echidna, Miri, Docker, Helm, kubectl, ShellCheck, Terraform.

**Internal score artifact**: The self-reported 5.0/5.0 score is mechanically valid under its own verifier but is contradicted by reproduced source evidence. It is **not accepted as security certification**.

---

## 8. Continuous Remediation Process

### 8.1 Ongoing Activities

| Activity | Frequency | Owner | Evidence |
|----------|-----------|-------|----------|
| Dependency audit | Weekly | Maintainers | `cargo audit`, `cargo deny` |
| Regression test run | Every commit | CI | Nextest results |
| Clippy/format check | Every commit | CI | `cargo clippy`, `cargo fmt` |
| Coverage tracking | Weekly | Testing team | tarpaulin/solidity coverage |
| Security review | Monthly | Security lead | Findings review meeting |
| Penetration testing | Quarterly | External | Pen test report |
| Full re-audit | Annually | Independent | External audit report |

### 8.2 Finding Lifecycle

```
┌─────────────┐    ┌─────────────┐    ┌─────────────┐    ┌─────────────┐    ┌─────────────┐
│  DISCOVERED  │───▶│  TRIAGED    │───▶│  ASSIGNED   │───▶│  FIXED      │───▶│  VERIFIED   │
└─────────────┘    └─────────────┘    └─────────────┘    └─────────────┘    └─────────────┘
                         │                                       │
                         ▼                                       ▼
                   ┌─────────────┐                         ┌─────────────┐
                   │  DEFERRED   │                         │  REGRESSION  │
                   │  (with      │                         │  TEST ADDED  │
                   │   rationale)│                         └─────────────┘
                   └─────────────┘
```

### 8.3 Escalation Criteria

Findings must be escalated when:
- A SEV-1 remains open for more than 30 days
- A SEV-2 remains open for more than 90 days
- Regression tests fail on the main branch
- New dependencies introduce advisories
- External audits identify new critical findings

### 8.4 Reporting Transparency

- All findings are documented in `Docs/audits/` with evidence
- Fix evidence includes exact file paths and line numbers
- Remediation progress is tracked in this document (QCP-020)
- Monthly status updates are published to the community
- Critical findings are disclosed responsibly per SECURITY.md

---

## 9. References

- [MASTER_A_Z_REPORT.md](../audits/2026-08-08-master-a-z/MASTER_A_Z_REPORT.md) — Full audit report
- [AUDIT_LEDGER.md](../audits/2026-08-08-master-a-z/AUDIT_LEDGER.md) — Evidence and command log
- [PROTOCOL_CHANGE_PROPOSALS.md](../audits/2026-08-08-master-a-z/PROTOCOL_CHANGE_PROPOSALS.md) — QIP-001 through QIP-007
- [REMEDIATION_ROADMAP.md](../audits/2026-08-08-master-a-z/REMEDIATION_ROADMAP.md) — Detailed execution plan
- [MAINNET_READINESS.md](../audits/2026-08-08-master-a-z/MAINNET_READINESS.md) — Public testnet and mainnet gates
- [QCP-019: BFT Finality Activation](QCP-019_BFT_Finality_Activation.md) — Finality gadget proposal

---

## 10. Approval & Maintenance

| Role | Responsibility |
|------|----------------|
| Security Lead | Maintains this document, owns finding triage |
| Protocol Lead | Approves protocol change proposals (QIP-001 through QCP-007) |
| CI Pipeline | Runs automated checks on every commit |
| Independent Auditor | Annual external review (not yet engaged) |

**Document status**: Living document. Updated as findings are discovered, triaged, and resolved. Last updated: 2026-09-07.
