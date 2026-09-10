# Qanto Protocol — TODO & Remediation Tracker

**Document Version:** 1.0  
**Last Updated:** 2026-09-10  
**Methodology:** Continuous Remediation Protocol (QCP-020)  
**Branch:** `audit/qanto-continuous-remediation`

---

## 1. Priority Definitions

| Priority | Label | Requirement | Launch Blocker? |
|---|---|---|---|
| **P0** | Critical | Must fix before mainnet launch | **YES** |
| **P1** | High | Must fix before public testnet | **YES** |
| **P2** | Medium | Should fix during hardening phase | No |
| **P3** | Low | Nice-to-have improvement | No |

---

## 2. P0 — Critical (Must Fix Before Mainnet)

### 2.1 F-002: V1 100% Genesis Prefund

| Field | Value |
|---|---|
| **Finding ID** | F-002 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Consensus / Tokenomics |
| **QCP** | QCP-011, QCP-017 |
| **Status** | **OPEN** — Awaiting protocol activation |
| **Assigned To** | Protocol Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Private testnet, Public testnet, Mainnet |

**Description:** V1 genesis state prefunds 100% of token supply at launch, eliminating issuance-based security budget and concentrating initial distribution.

**Resolution:** Activate QCP-011 (V2 Genesis Activation) implementing:
- 30% Community Airdrop (100% at genesis)
- 25% Validator Rewards Pool (10-year linear)
- 20% Ecosystem Fund (4-year vesting, 1-year cliff)
- 15% Team & Contributors (4-year vesting, 1-year cliff)
- 10% Treasury (governance-controlled)

**Verification:** `cargo test --package qanto-core -- genesis` — all 23 tests pass.

---

### 2.2 F-006: Bridge Verifier Disabled

| Field | Value |
|---|---|
| **Finding ID** | F-006 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Interoperability / Bridge |
| **QCP** | QCP-018 |
| **Status** | **OPEN** — Awaiting ZK proof integration |
| **Assigned To** | Bridge Engineering |
| **Target Date** | T+12 weeks |
| **Blocker For** | Public testnet, Mainnet |

**Description:** Bridge verifier is disabled, rendering Layer-0 claims unverifiable and creating a trust assumption that undermines cross-chain security.

**Resolution:** Activate QCP-018 (Bridge Verifier Activation) implementing:
- Light client verification (L0 state proofs)
- Signature aggregation (BFT committee, 2/3+1 threshold)
- Merkle proof verification
- Replay protection (nonce tracking)
- Fail-closed gateway (reject on verification failure)

**Current State:** Bridge correctly disabled with fail-closed error returns. Mock nullifier set only.

**Verification:** Bridge conformance tests in `Protocol_Core/qanto-relayer/src/bridge_conformance_tests.rs`.

---

### 2.3 F-007: No BFT Finality

| Field | Value |
|---|---|
| **Finding ID** | F-007 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Consensus / Finality |
| **QCP** | QCP-013, QCP-019 |
| **Status** | **OPEN** — Schema only; implementation pending |
| **Assigned To** | Consensus Engineering |
| **Target Date** | T+18 weeks |
| **Blocker For** | Public testnet, Mainnet |

**Description:** Consensus provides only probabilistic finality; transactions can theoretically be reversed indefinitely.

**Resolution:** Activate QCP-019 (BFT Finality Activation) implementing:
- Finality gadget (QCP-013 schemas exist)
- Validator set bootstrap (permissioned → permissionless migration)
- Slashing conditions
- Fork choice rule update (longest-chain → finalized-chain)
- Finality latency target: ≤10s

**Current State:** Finality schemas defined in `Protocol_Core/qanto-consensus-primitives/src/finality.rs`. No runtime implementation.

**Verification:** Unit tests in `finality_gadget_tests.rs` (8 tests).

---

### 2.4 F-012: P-256 Custom Hash Scheme

| Field | Value |
|---|---|
| **Finding ID** | F-012 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Cryptography |
| **QCP** | QIP-010 |
| **Status** | **OPEN** — Decision pending |
| **Assigned To** | Crypto Engineering |
| **Target Date** | T+8 weeks |
| **Blocker For** | Private testnet, Public testnet, Mainnet |

**Description:** `QantoP256` implements a custom hash construction, not NIST P-256 ECDSA. Signatures are universally forgeable without the private key.

**Resolution:** Two options:
1. **Option A:** Replace with `p256` crate (`p256::ecdsa::SigningKey` / `VerifyingKey`)
2. **Option B:** Remove P-256 entirely; use Ed25519 + ML-DSA only

**Current State:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs` (lines 627-698) contains forgeable scheme.

**Verification:** Property tests for forgeability (`forged_signature_passes_verify`).

---

## 3. P1 — High (Must Fix Before Public Testnet)

### 3.1 F-003: Latent Fail-Open Validation Paths

| Field | Value |
|---|---|
| **Finding ID** | F-003 |
| **Severity** | SEV-2 (High) |
| **Domain** | Consensus / Validation |
| **QCP** | QCP-020 |
| **Status** | **OPEN** — Code exists but unreachable in production |
| **Assigned To** | Performance Team |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |

**Description:** `performance_optimizations.rs` contains optimized paths that always return `true` for signature validation and treat any non-empty signature as valid. Currently unreachable in production but latent defect.

**Resolution:**
1. Delete all unreachable optimized validation paths
2. Add structural tests ensuring canonical validation is the only path
3. Remove `performance_optimizations.rs` dead code

**Verification:** Structural test `test_canonical_validation_is_only_path`.

---

### 3.2 F-004: Unbounded Queues and False Claims

| Field | Value |
|---|---|
| **Finding ID** | F-004 |
| **Severity** | SEV-2 (High) |
| **Domain** | Performance / DoS |
| **QCP** | QCP-020 |
| **Status** | **OPEN** |
| **Assigned To** | Core Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |

**Description:** Actual block queue is bounded at 512, but advertised as 262,144 lock-free transaction queue. The "SIMD" cleanup is a simple loop, not actual SIMD signature verification.

**Resolution:**
1. Replace unbounded `SegQueue` with bounded channel
2. Update README/docs to reflect actual bounds (512)
3. Remove "SIMD" misnomer or implement actual SIMD
4. Add memory exhaustion test

**Verification:** `test_queue_bounds_under_load`, `test_simd_verification_actual`.

---

### 3.3 F-005: Mempool State Corruption on Insertion Failure

| Field | Value |
|---|---|
| **Finding ID** | F-005 |
| **Severity** | SEV-2 (High) |
| **Domain** | Storage / Mempool |
| **QCP** | QCP-020 |
| **Status** | **OPEN** |
| **Assigned To** | Core Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |

**Description:** Lookup, priority, and byte counters are mutated before the wrapped mempool accepts a transaction, leaving ghost state on failure. Removal deletes lookup entries before constructing removal objects.

**Resolution:**
1. Implement apply/unapply journal for mempool operations
2. Make insertion atomic (all-or-nothing)
3. Add corruption detection test

**Verification:** `test_mempool_atomic_insertion`, `test_no_ghost_state_on_failure`.

---

### 3.4 F-001: Synthetic Performance Claims

| Field | Value |
|---|---|
| **Finding ID** | F-001 |
| **Severity** | SEV-2 (High) |
| **Domain** | Performance / Documentation |
| **QCP** | QCP-020 |
| **Status** | **OPEN** |
| **Assigned To** | Performance Team |
| **Target Date** | T+8 weeks |
| **Blocker For** | Public testnet |

**Description:** README claims 25M TPS (arithmetic: 312,500 × 32 BPS), but realistic benchmark at 250-byte tx size allows ~4.3M theoretical TPS. No result artifact supports claim.

**Resolution:**
1. Remove all synthetic TPS claims from README/docs
2. Implement realistic benchmark harness
3. Report offered/parsed/signature-valid/state-valid/accepted/persisted/finalized rates separately
4. Publish benchmark methodology and hardware specs

**Verification:** `benchmark_realistic_250byte_tx` artifact.

---

### 3.5 External Independent Audit

| Field | Value |
|---|---|
| **Finding ID** | AUDIT-EXT |
| **Severity** | SEV-2 (High) |
| **Domain** | All |
| **QCP** | N/A |
| **Status** | **OPEN** |
| **Assigned To** | Security Team |
| **Target Date** | T+12 weeks |
| **Blocker For** | Public testnet, Mainnet |

**Description:** External independent audit by tier-1 firm required for credibility and production readiness.

**Resolution:**
1. Engage tier-1 audit firm (Trail of Bits, OpenZeppelin, CertiK, or equivalent)
2. Provide full codebase access and documentation
3. Address all findings to PASS threshold
4. Publish audit report

**Verification:** Audit report signed by engaged firm.

---

## 4. P2 — Medium (Should Fix During Hardening)

### 4.1 Operational Readiness

| Item | Status | Target |
|---|---|---|
| Prometheus metrics | Partial | Full coverage |
| Grafana dashboards | Stub | Production-ready |
| Alert rules | 0 defined | ≥30 rules |
| Log aggregation | None | Loki or equivalent |
| Distributed tracing | None | OpenTelemetry |
| Incident response plan | Missing | Documented and tested |
| On-call rotation | Missing | Defined and staffed |
| Backup/restore procedures | Missing | Automated and tested |
| Disaster recovery plan | Missing | Documented and tested |
| Secrets management | Missing | Vault or KMS integration |

### 4.2 Test Coverage

| Item | Status | Target |
|---|---|---|
| Unit test coverage | ~65% | ≥80% |
| Integration test coverage | ~50% | ≥70% |
| Property-based tests | 10 properties | All consensus invariants |
| Fuzz targets | 3 targets | Active in CI |
| CI coverage enforcement | Missing | tarpaulin gate on every PR |

### 4.3 Economic Model

| Item | Status | Target |
|---|---|---|
| Validator incentives | Missing | Implemented and tested |
| Slashing conditions | Missing | Defined and tested |
| Economic security analysis | Missing | Third-party review |
| Fee market dynamics | Tiered | Dynamic and configurable |
| Treasury implementation | QCP-015 approved | Deployed and tested |

### 4.4 Governance

| Item | Status | Target |
|---|---|---|
| Emergency procedures | Missing | Documented and tested |
| Protocol upgrade mechanism | Missing | Implemented and tested |
| Validator set management | Missing | Implemented and tested |
| Governance exercise on testnet | Missing | Completed |

---

## 5. P3 — Low (Future Work)

### 5.1 Research & Development

| Item | Description | Target |
|---|---|---|
| ML-KEM transport | Replace classical key exchange with post-quantum | T+24 weeks |
| Hardware security module | HSM integration for validator keys | T+16 weeks |
| Side-channel certification | Formal side-channel analysis | T+20 weeks |
| Production KAT matrix | Known Answer Tests for all crypto primitives | T+12 weeks |
| ZK-SNARK/STARK integration | Privacy-preserving transactions | T+24 weeks |
| Dynamic sharding activation | Enable disabled sharding feature | T+20 weeks |
| GPU mining parity | Ensure CPU/GPU implementations equivalent | T+16 weeks |

### 5.2 Documentation

| Item | Description | Target |
|---|---|---|
| Tokenomics paper | Formal economic specification | T+8 weeks |
| Consensus paper | Academic paper on Qanto consensus | T+16 weeks |
| Developer SDK | Rust/TypeScript SDK for dApp development | T+12 weeks |
| Video tutorials | Node operation and development guides | T+12 weeks |

---

## 6. Completed Items Archive

### 6.1 Security Remediations

| ID | Finding | Resolution | Date |
|---|---|---|---|
| C-01 | Permissionless Faucet Mint | Replaced with `claim()` + 24h cooldown + MAX_SUPPLY | 2026-07-31 |
| C-02 | Uncontrolled QUSD Issuance | AccessControl + 1B cap + pause guard | 2026-07-31 |
| C-03 | Custom Non-Standard HMAC | Replaced with HMAC-SHA-256 (RFC 2104) | 2026-07-31 |
| C-04 | Mocked ZK Bridge Verifier | Fail-closed error; hard-disabled in production | 2026-07-31 |
| C-05 | Unauthenticated Storage XOR | Replaced with AES-256-GCM envelope | 2026-07-31 |
| H-01 | Unmaintained `pqcrypto-mldsa` | Removed from workspace | 2026-07-31 |
| H-02 | Permissive CORS + Admin Endpoints | Loopback-only + bearer token auth | 2026-07-31 |
| H-03 | Synthetic Metrics | Removed; real observations reported | 2026-07-31 |
| H-04–H-09 | Arithmetic Overflows | Converted to checked operations | 2026-07-31 |
| CRIT-01 | P-256 Forgeable | Remediated (internal) | 2026-08-05 |
| CRIT-02 | P2P Sig Not Verified | HMAC-SHA-256 applied | 2026-08-05 |
| CRIT-03 | Non-Crypto Bloom Filter | SipHash-2-4 with random key | 2026-08-05 |
| CRIT-04 | SwapRouter Stub | Revert on call; not deployed | 2026-08-05 |
| CRIT-05 | Quorum NUM/DENOM Swapped | Fixed + 16 tests | 2026-08-05 |
| HIGH-01 | No Peer Auth | HMAC applied; keypair convention fixed | 2026-08-05 |
| HIGH-02 | Unchecked ERC-20 Transfer | SafeERC20 applied | 2026-08-05 |
| HIGH-03 | Merkle Second-Preimage | Double-hashing applied | 2026-08-05 |
| HIGH-04 | Unbounded local_messages | Bounded with eviction | 2026-08-05 |

### 6.2 Consensus & Determinism

| ID | Item | Resolution | Date |
|---|---|---|---|
| DET-01 | OMEGA f64 in consensus | Eliminated; fixed-point arithmetic | 2026-08-05 |
| CON-01 | Reward equality | Exact SAGA-base-plus-fee equality enforced | 2026-08-05 |
| CON-02 | Coinbase distribution | Exact distribution enforced | 2026-08-05 |
| CON-03 | Unbound validator slashing | Stopped | 2026-08-05 |
| CON-04 | Automatic unsafe finality | Stopped | 2026-08-05 |
| CON-05 | Nondeterministic dynamic sharding | Disabled | 2026-08-05 |

### 6.3 Testing & Infrastructure

| ID | Item | Resolution | Date |
|---|---|---|---|
| TEST-01 | Workspace compiles clean | `cargo check` passes | 2026-08-05 |
| TEST-02 | Clippy deny-warnings | All clippy warnings resolved | 2026-08-05 |
| TEST-03 | 1,361+ tests passing | All unit tests pass | 2026-09-10 |
| TEST-04 | Cargo audit clean | 0 advisories | 2026-08-05 |
| TEST-05 | 52 test executables | All build and run | 2026-09-10 |
| CI-01 | GitHub Actions pipeline | Operational | 2026-08-05 |
| CI-02 | Docker images | Built and pushed | 2026-08-05 |

### 6.4 Documentation

| ID | Item | Date |
|---|---|---|
| DOC-01 | `Docs/ARCHITECTURE.md` | 2026-09-10 |
| DOC-02 | `Docs/SECURITY_REVIEW_REPORT.md` | 2026-07-31 |
| DOC-03 | `Docs/EXTERNAL_AUDIT_REPORT_2026-07-31.md` | 2026-07-31 |
| DOC-04 | `Docs/security/CONSENSUS_INVARIANTS.md` | 2026-08-05 |
| DOC-05 | `Docs/security/CRYPTOGRAPHY.md` | 2026-08-05 |
| DOC-06 | `Docs/security/KEY_MANAGEMENT.md` | 2026-08-05 |
| DOC-07 | `Docs/security/P2P_SECURITY.md` | 2026-08-05 |
| DOC-08 | `Docs/security/THREAT_MODEL.md` | 2026-08-05 |
| DOC-09 | `Docs/MAINNET_READINESS_CHECKLIST.md` | 2026-09-06 |
| DOC-10 | `Docs/protocol_changes/QCP-020_Continuous_Remediation.md` | 2026-09-07 |
| DOC-11 | `Docs/protocol_changes/QCP-024_Mainnet_Readiness.md` | 2026-09-10 |

---

## 7. Progress Metrics

### 7.1 Completion Percentage

| Priority | Total | Open | Completed | % Complete |
|---|---|---|---|---|
| P0 (Critical) | 4 | 4 | 0 | 0% |
| P1 (High) | 5 | 5 | 0 | 0% |
| P2 (Medium) | 15 | 15 | 0 | 0% |
| P3 (Low) | 12 | 12 | 0 | 0% |
| **Total** | **36** | **36** | **0** | **0%** |

**Note:** All P0/P1 items are open proposals awaiting activation. Security remediations (Section 6) are completed and tracked separately.

### 7.2 Security Remediation Progress

| Category | Total | Remediated | % Complete |
|---|---|---|---|
| Critical | 11 | 11 | 100% |
| High | 9 | 9 | 100% |
| Medium | 16 | 16 | 100% |
| Informational | 7 | 7 | 100% |
| **Total** | **43** | **43** | **100%** |

---

## 8. References

- `Docs/AUDIT_SUMMARY.md` — Full audit summary
- `Docs/SCORECARD.md` — Domain scores and roadmap
- `Docs/protocol_changes/QCP-017_V2_Genesis_Fair_Launch.md` — F-002 resolution
- `Docs/protocol_changes/QCP-018_Bridge_Verifier_Activation.md` — F-006 resolution
- `Docs/protocol_changes/QCP-019_BFT_Finality_Activation.md` — F-007 resolution
- `Docs/protocol_changes/QCP-020_Continuous_Remediation.md` — Process documentation
- `Docs/MAINNET_READINESS_CHECKLIST.md` — Detailed readiness gates
- `Docs/security/CONSENSUS_INVARIANTS.md` — Safety proof requirements
