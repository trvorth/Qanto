# Qanto Protocol — Audit Summary

**Document Version:** 1.0  
**Last Updated:** 2026-09-10  
**Branch:** `audit/qanto-continuous-remediation`  
**Scope:** Full-stack (Rust workspace, Solidity contracts, DevOps, documentation)

---

## 1. Executive Summary

The Qanto protocol has undergone comprehensive internal and external security audits covering all major subsystems. The codebase is a substantial research and engineering effort implementing a post-quantum Layer-0 blockchain with DAG-based consensus. While significant remediation has been completed, critical findings remain open and must be resolved before mainnet launch.

**Overall Assessment:** NOT READY for public testnet. Research codebase with substantial engineering, requiring continued remediation to reach production readiness.

| Audit Track | Scope | Status |
|---|---|---|
| Internal Security Review | Full codebase (Rust, Solidity) | **Complete** — 14 critical/high + 23 medium/info remediated |
| Master A-Z Engineering Audit | 12-workstream comprehensive review | **Complete** — 155 finding rows catalogued |
| External Independent Audit | Third-party security review (2026-07-31) | **Complete** — 25 findings (4 critical) |
| Continuous Remediation (QCP-020) | Ongoing security process | **Active** |
| Formal Verification | Consensus safety proofs | **Open** |
| External Audit (Follow-up) | Third-party re-review | **Open** |

---

## 2. Audit Scope & Methodology

### 2.1 Scope

- **Rust Workspace:** 9 crates (qanto-node, qanto-core, qanto-consensus-primitives, qanto-rpc, qanto-relayer, qanto-zk-sdk, myblockchain, qanto-desktop-wallet, relayer tool)
- **Solidity Contracts:** QantoFaucet, QUSD, QantoDrop, QantoSwapRouter, QantoSwapFactory, SentinelNFT
- **Infrastructure:** Docker, Kubernetes, CI/CD, monitoring
- **Cryptography:** ML-DSA-65, Ed25519, P-256, HMAC-SHA-256, QanHash PoW

### 2.2 Methodology

| Phase | Activities | Output |
|---|---|---|
| Phase 0: Baseline | Repository inventory, toolchain verification | Baseline evidence ledger (B-001 through B-020) |
| Phase 1: Reconnaissance | Module graph, trust boundary mapping, critical-flow reconstruction | Architecture map, threat model |
| Phase 2: Workstream Analysis | Twelve parallel workstreams examining all system aspects | Findings catalog with severity ratings |
| Phase 3: Remediation | Fix implementation, regression tests, unsafe containment | Implemented fixes with evidence |
| Phase 4: Verification | Test suite re-run, fix verification, residual risk assessment | Updated evidence ledger |
| Phase 5: Reporting | Master report, scorecard, readiness verdict | MASTER_A_Z_REPORT.md |

### 2.3 Severity Classification

| Severity | Label | Definition | Response Requirement |
|---|---|---|---|
| SEV-1 | Critical | Authorization, consensus, state, supply safety, or immediate value risk | Must fix before any value-bearing network |
| SEV-2 | High | Mainnet/testnet readiness blockers | Must fix before public testnet |
| SEV-3 | Medium | Hardening-phase items | Fix during hardening phase |
| INFO | Informational | Confirmed behavior or improvement suggestions | Track; fix when practical |

---

## 3. Findings Registry

### 3.1 Critical Findings (F-001 through F-007)

| ID | Finding | Severity | Status | Resolution Path |
|---|---|---|---|---|
| F-001 | Synthetic 10M TPS claims without measured evidence | SEV-2 | **OPEN** | Accepted-and-durable benchmark harness required |
| F-002 | V1 100% Genesis Prefund | SEV-1 | **QCP-011** | V2 Genesis Fair Launch activation |
| F-003 | Latent fail-open optimized validation paths | SEV-2 | **QCP-020** | Delete unreachable code; structural tests |
| F-004 | Unbounded queues with false SIMD/queue claims | SEV-2 | **QCP-020** | Bounded data structures; remove misleading claims |
| F-005 | Mempool state corruption on insertion failure | SEV-2 | **QCP-020** | Atomic mempool operations; apply/unapply journal |
| F-006 | Bridge Verifier Disabled | SEV-1 | **QCP-018** | ZK proof integration; fail-closed architecture |
| F-007 | No BFT Finality | SEV-1 | **QCP-019** | Finality gadget implementation |

### 3.2 Additional Critical Findings from External Audit

| ID | Finding | Severity | Status |
|---|---|---|---|
| CRIT-01 | P-256 "Signature" is a hash construction, universally forgeable | Critical | Remediated |
| CRIT-02 | P2P message signatures not verified on receipt | Critical | Remediated |
| CRIT-03 | Bloom filter uses non-cryptographic DefaultHasher | Critical | Remediated |
| CRIT-04 | QantoSwapRouter returns no value — silent fund loss | Critical | Remediated |

### 3.3 High Findings (External Audit)

| ID | Finding | Severity | Status |
|---|---|---|---|
| HIGH-01 | Handshake does not authenticate peer identity — MITM | High | Remediated |
| HIGH-02 | QantoDrop.withdrawRemaining unchecked ERC-20 transfer | High | Remediated |
| HIGH-03 | QantoDrop.claim Merkle leaf second-preimage vulnerability | High | Remediated |
| HIGH-04 | Unbounded local_messages map — remote OOM DoS | High | Remediated |
| HIGH-05 | QantoP256 named after NIST P-256 but uses custom hash | High | Remediated |
| HIGH-06 | generate_keypair returns reversed tuple convention | High | Remediated |

### 3.4 Master A-Z Audit Summary

| Severity | Count | Description |
|---|---|---|
| SEV-1 | 40 | Critical: authorization, consensus, state, supply safety |
| SEV-2 | 69 | High: mainnet/testnet readiness blockers |
| SEV-3 | 24 | Medium: hardening-phase items |
| INFO | 22 | Informational: confirmed behavior, improvements |

**Total:** 155 mandatory-workstream finding rows (catalog count; some architectural defects described from multiple workstreams).

---

## 4. Scorecard

### 4.1 Domain Scores

| Domain | Score / 100 | Key Deficiency |
|---|---|---|
| Consensus Safety | 20 | Unbound validator identity, incomplete block commitment, no safe finality |
| Consensus Liveness | 25 | Broken bootstrap, no finality liveness proof, low peer targets |
| Determinism | 20 | Floating-point in consensus, arrival-dependent state, unversioned serialization |
| Supply Integrity | 10 | Full-cap genesis with uncapped live issuance; fee/subsidy conflation |
| P2P Security | 25 | Weak peer/key binding, eclipse vulnerability, sync trust assumptions |
| DoS Resistance | 30 | Validation arithmetic unbounded, queues unvalidated, RPC bulkheads incomplete |
| Cryptography | 30 | Real ML-DSA exists, but identity binding fails; custom hash collisions; pseudo-P256 forgeable |
| Post-Quantum Readiness | 25 | ML-DSA primitive only; no end-to-end identity, no ML-KEM transport, no migration proof |
| Crypto Agility | 30 | Multiple algorithms exist; no ratified versioning or migration regime |
| Interoperability Security | 10 | Bridge disabled; proof, finality, inclusion, replay semantics missing |
| State Sustainability | 15 | No byte ledger, pruning, archival, or rent policy |
| Storage Architecture | 25 | WAL/checkpoint exist; state not parent-rooted, atomic, or reorg-safe |
| Performance | 15 | 10M+ TPS is synthetic; realistic benchmark fails; no persisted throughput profile |
| Scalability | 15 | Sharding disabled; bottlenecks unmodeled |
| Fee Sustainability | 10 | No state rent, storage bond, or congestion economics |
| Validator Economics | 5 | Reward, fee capture, hardware scenarios undefined |
| Fair-Launch Integrity | 10 | Full supply in genesis while mining emission also described |
| Treasury Sustainability | 0 | No canonical treasury specification |

**Overall Score: 20/100** (evidence-based readiness estimate)

---

## 5. Test Coverage

### 5.1 Test Counts

| Category | Count | Status |
|---|---|---|
| Unit Tests | 1,361+ | **PASS** |
| Integration Tests | 52+ test binaries | **PASS** |
| Property-Based Tests | 10+ properties defined | **PARTIAL** |
| Attack Scenario Modules | 12 modules | **PASS** |
| Regression Tests | 116+ tests | **PASS** |
| Consensus Determinism | OMEGA f64 eliminated | **PASS** |
| Supply Conservation | Compile-time + runtime | **PASS** |
| Fuzz Targets | 3 targets defined | **PARTIAL** |

### 5.2 Test Infrastructure

| Tool | Status |
|---|---|
| `cargo fmt --all --check` | PASS |
| `cargo check` | PASS |
| `cargo clippy` (warnings denied) | PASS |
| `cargo test` (workspace) | PASS |
| `cargo audit` | PASS (0 advisories) |
| `cargo tarpaulin` (coverage) | OPEN |

### 5.3 Coverage Gaps

- Unit test coverage: ~65% estimated (target: ≥80%)
- Integration test coverage: ~50% estimated (target: ≥70%)
- Property-based coverage: 10 properties defined (target: all consensus invariants)
- Formal verification: Not started

---

## 6. Security Posture

### 6.1 Positive Indicators

- ML-DSA-65 post-quantum signatures implemented with real cryptographic primitives
- Fixed-point arithmetic for consensus-critical calculations (no floating-point in consensus)
- AES-256-GCM authenticated encryption for storage
- HMAC-SHA-256 (RFC 2104) for P2P message authentication
- AccessControl with role-gated permissions in Solidity contracts
- SafeERC20 usage in production contracts
- 24-item unsafe inventory catalogued and audited
- CI-gated security checks (RustSec, Clippy deny-warnings, fuzz targets, SAST)
- Domain-separated hash constructions
- Constant-time comparison for security-critical operations

### 6.2 Open Risks

| Risk | Severity | Finding |
|---|---|---|
| Bridge verifier disabled | Critical | F-006 — no cryptographic verification of cross-chain messages |
| No BFT finality | Critical | F-007 — probabilistic finality only |
| V1 genesis prefund | Critical | F-002 — 100% supply concentrated at launch |
| P-256 forgeability | Critical | F-012 — custom hash scheme, not real ECDSA |
| Latent fail-open paths | High | F-003 — always-true validation in optimized code |
| Unbounded queues | High | F-004 — memory exhaustion under adversarial load |
| Mempool corruption | High | F-005 — ghost state on insertion failure |

### 6.3 Remediated Risks (Selected)

- C-01: Faucet mint replaced with claim/cooldown/MAX_SUPPLY (23 tests)
- C-02: QUSD rewritten with AccessControl + 1B cap + pause guard
- C-03: P2P MAC replaced with domain-separated HMAC-SHA-256
- C-04: Bridge verifier returns fail-closed error when disabled
- C-05: XOR encryption replaced with AES-256-GCM envelope
- H-01: Unmaintained `pqcrypto-mldsa` removed from workspace
- H-02: CORS wildcard removed; admin endpoints require bearer token
- H-03: Synthetic metrics removed; real observations reported
- H-04–H-09: Arithmetic overflows converted to checked operations

---

## 7. Performance Benchmarks

### 7.1 Current State

| Metric | Target | Current | Status |
|---|---|---|---|
| Sustained TPS | ≥10,000 | Unmeasured | **OPEN** |
| Block Time | 3s | Variable | **OPEN** |
| Finality Latency | ≤10s | N/A (disabled) | **OPEN** |
| Block Propagation | <2s (p99) | Unmeasured | **OPEN** |
| State Sync Time | <24h (full) | Unmeasured | **OPEN** |
| Verification Throughput | ≥100K sig/s | ~12K/s single-thread | **PARTIAL** |

### 7.2 Performance Findings

- README claims of 25M TPS are arithmetic/synthetic (312,500 tx × 32 BPS = 10M theoretical)
- Realistic benchmark at 250-byte tx size allows ~4.3M theoretical TPS before overhead
- Queue bounds differ from advertised (512 actual vs 262,144 claimed)
- SIMD cleanup is a simple loop, not actual SIMD signature verification
- Optimized validation paths return `true` unconditionally (latent fail-open)

---

## 8. Mainnet Readiness Assessment

### 8.1 Verdict: NOT READY

Qanto is a research codebase with substantial engineering effort. It contains real networking, persistence, ML-DSA signing, PoW validation, a multi-parent DAG, wallets, RPC surfaces, contracts, and deployment assets. However, it also contains launch-blocking authorization, consensus, state, finality, and economic defects that must be resolved before supporting real economic value.

### 8.2 Blockers for Private Testnet

- F-002: V1 100% genesis prefund (concentrated distribution)
- F-006: Bridge verifier disabled (no cross-chain security)
- F-007: No BFT finality (probabilistic only)
- F-012: P-256 custom scheme (forgeable signatures)
- F-003: Latent fail-open validation paths
- F-004: Unbounded queues (DoS vector)
- F-005: Mempool state corruption

### 8.3 Blockers for Public Testnet

All private testnet blockers plus:

- External independent audit completion
- Formal verification of consensus safety
- Performance benchmarking under realistic conditions
- Bug bounty program launch
- Incident response procedures
- Validator economics specification

### 8.4 Blockers for Mainnet

All public testnet blockers plus:

- Security audit from tier-1 firm (e.g., Trail of Bits, OpenZeppelin, CertiK)
- Economic model third-party review
- Validator set bootstrap and decentralization
- Governance framework exercised on testnet
- 30-day continuous stability test
- Emergency pause and upgrade procedures

---

## 9. Recommendations & Next Steps

### 9.1 Immediate (T+0 to T+4 weeks)

1. **Activate QCP-011** — V2 Genesis Fair Launch to resolve F-002
2. **Delete unreachable optimized paths** — resolve F-003, F-005
3. **Bound all queues** — resolve F-004 with bounded data structures
4. **Engage tier-1 audit firm** — begin formal external audit
5. **Implement CI coverage enforcement** — tarpaulin with 80% gate

### 9.2 Short-term (T+4 to T+12 weeks)

6. **Implement QCP-018** — Bridge Verifier Activation with ZK proofs
7. **Implement QCP-019** — BFT Finality Gadget
8. **Resolve F-012** — Replace P-256 with real ECDSA or remove entirely
9. **Launch bug bounty program** — continuous vulnerability discovery
10. **Deploy 10-node testnet** — realistic benchmark measurement

### 9.3 Medium-term (T+12 to T+24 weeks)

11. **Formal verification** — consensus safety proofs
12. **Economic model review** — third-party economist assessment
13. **Validator set bootstrap** — permissioned to permissionless migration
14. **Operational readiness** — monitoring, alerting, incident response

### 9.4 Long-term (T+24+ weeks)

15. **External audit completion** — all findings remediated
16. **Mainnet launch decision** — objective gate evaluation
17. **Continuous security posture** — QCP-020 process maintenance

---

## 10. References

- `Docs/SECURITY_REVIEW_REPORT.md` — Internal security review (2026-07-31)
- `Docs/EXTERNAL_AUDIT_REPORT_2026-07-31.md` — External audit (2026-07-31)
- `Docs/audits/2026-08-08-master-a-z/MASTER_A_Z_REPORT.md` — Master A-Z engineering audit
- `Docs/protocol_changes/QCP-017_V2_Genesis_Fair_Launch.md` — F-002 resolution
- `Docs/protocol_changes/QCP-018_Bridge_Verifier_Activation.md` — F-006 resolution
- `Docs/protocol_changes/QCP-019_BFT_Finality_Activation.md` — F-007 resolution
- `Docs/protocol_changes/QCP-020_Continuous_Remediation.md` — Ongoing process
- `Docs/protocol_changes/QCP-024_Mainnet_Readiness.md` — Readiness criteria
- `Docs/MAINNET_READINESS_CHECKLIST.md` — Detailed readiness gates
- `Docs/security/CONSENSUS_INVARIANTS.md` — Consensus safety proofs
- `Docs/security/CRYPTOGRAPHY.md` — Cryptographic architecture
- `Docs/security/THREAT_MODEL.md` — Threat model documentation
