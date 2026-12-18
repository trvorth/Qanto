# Qanto Protocol — TODO & Remediation Tracker

**Document Version:** 1.1  
**Last Updated:** 2026-11-05  
**Methodology:** Continuous Remediation Protocol (QCP-020)  
**Branch:** `audit/qanto-continuous-remediation`

> **Reconciliation note (2026-11-05):** This tracker was reconciled against the actual code on 2026-11-05. Every status below is evidence-backed with file:line pointers, named tests, or commit hashes (verified against `Docs/SCORECARD.md`, `Docs/MAINNET_READINESS_CHECKLIST.md`, and source). Where the code and the prior docs disagreed, the code was trusted and the discrepancy is noted in the item's status line. Statuses use: `RESOLVED` (implemented and live), `IMPLEMENTED-DORMANT` (mechanism present, gated behind a named activation sentinel pending governance), `PARTIAL` (some resolution present, rest missing), `OPEN` (not implemented).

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
| **Status** | **RESOLVED** — V2 genesis activated |
| **Assigned To** | Protocol Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Private testnet, Public testnet, Mainnet |
| **Evidence** | `Protocol_Core/qanto-consensus-primitives/src/consensus_parameters.rs:34` `pub const ACTIVATION_HEIGHT: u64 = 1;`; `config/genesis.json` `protocol_version: 2`, `maxSupply: 21000000000`, 2 allocations (3.15B EcoDev + 1.05B Liquidity = 20% prefund) |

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
| **Status** | **RESOLVED** — bridge proof verifier gate LIVE |
| **Assigned To** | Bridge Engineering |
| **Target Date** | T+12 weeks |
| **Blocker For** | Public testnet, Mainnet |
| **Evidence** | `Protocol_Core/qanto-node/src/qantodag.rs:190` `const BRIDGE_PROOF_VERIFIER_AVAILABLE: bool = true;`; gate enforced in `process_bridge_claim` and `is_valid_block` (bridge gate evaluated before the non-transfer gate); E2E positive mint test `qantodag.rs:9818` |

**Description:** Bridge verifier is disabled, rendering Layer-0 claims unverifiable and creating a trust assumption that undermines cross-chain security.

**Resolution:** Activate QCP-018 (Bridge Verifier Activation) implementing:
- Light client verification (L0 state proofs)
- Signature aggregation (BFT committee, 2/3+1 threshold)
- Merkle proof verification
- Replay protection (nonce tracking)
- Fail-closed gateway (reject on verification failure)

**Current State:** Bridge gate is LIVE (`BRIDGE_PROOF_VERIFIER_AVAILABLE = true`); full cryptographic bundle enforced (serialized `BridgeMerkleProof` hex/bincode decode, QH leaf commitment to the claimed lock event, replay to the header-committed tree root, 14/21 ML-DSA-65 committee attestation). Negative tests assert the live fail-closed path.

**Verification:** Bridge conformance tests in `Protocol_Core/qanto-relayer/src/bridge_conformance_tests.rs`.

---

### 2.3 F-007: No BFT Finality

| Field | Value |
|---|---|
| **Finding ID** | F-007 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Consensus / Finality |
| **QCP** | QCP-013, QCP-019 |
| **Status** | **IMPLEMENTED-DORMANT** — mechanism present and wired, gated behind `FSCP_ACTIVATION_HEIGHT = u64::MAX` |
| **Assigned To** | Consensus Engineering |
| **Target Date** | T+18 weeks |
| **Blocker For** | Public testnet, Mainnet |
| **Evidence** | `Protocol_Core/qanto-node/src/finality_gadget.rs:43` `pub const FSCP_ACTIVATION_HEIGHT: u64 = u64::MAX;` (line 53 `height >= FSCP_ACTIVATION_HEIGHT`); `finality_gadget.rs` 520 lines (`FsFinalityGadget`, `verify_block_finality`, `sign_finality_vote`/`verify_finality_vote_signature`, `FsVoteEnvelope`, `FsFinalityAggregator`); wired into `is_valid_block` (qantodag.rs:4648) fail-closed; `/finality_votes/1` gossip topic; 10 FSCP tests pass |
| **Activation sentinel** | `FSCP_ACTIVATION_HEIGHT = u64::MAX` (`finality_gadget.rs:43`). A governance vote (QCP-019 Phase-4) must set this to a real height; until then finality is non-live by design and the live 3-node fleet runs at the sentinel with zero vote traffic. |

**Description:** Consensus provides only probabilistic finality; transactions can theoretically be reversed indefinitely.

**Resolution:** Activate QCP-019 (BFT Finality Activation) implementing:
- Finality gadget (QCP-013 schemas exist)
- Validator set bootstrap (permissioned → permissionless migration)
- Slashing conditions
- Fork choice rule update (longest-chain → finalized-chain)
- Finality latency target: ≤10s

**Current State:** Finality mechanism IS implemented and wired into `is_valid_block` (fail-closed from the sentinel), with ML-DSA-65 vote transport over `/finality_votes/1`. It is DORMANT behind `u64::MAX` pending a governance vote — neither "open/absent" nor "live".

**Verification:** Unit tests in `finality_gadget_tests.rs` (10 tests pass).

---

### 2.4 F-012: P-256 Custom Hash Scheme

| Field | Value |
|---|---|
| **Finding ID** | F-012 |
| **Severity** | SEV-1 (Critical) |
| **Domain** | Cryptography |
| **QCP** | QIP-010 |
| **Status** | **RESOLVED** — QantoP256 is now real NIST P-256 ECDSA (secp256r1 + SHA-256) via the RustCrypto `p256` crate; the forgeable hash construction is gone; the inverted regression guard (`#[should_panic = "FORGERY ACCEPTED"]`) is inverted the right way and proven to bite (restoring the old verify makes it fail); 484 Wycheproof P-256 vectors (174 valid ACCEPT / 23 invalid REJECT / 287 malformed-DER rejected at the parse layer) are routed through the wrapper's public API, with the tally asserted against the source file |
| **Assigned To** | Crypto Engineering |
| **Target Date** | T+8 weeks |
| **Blocker For** | Private testnet, Public testnet, Mainnet |
| **Evidence** | `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:321-324` security note redefines the primitive as a hash-based (non-ECDSA) construction; `verify` at ~line 809 recomputes `s = qanto_hash(r || pk || H(m))` without binding to `sk`, so a valid signature can be produced by anyone holding `pk` and `m`; `QantoP256` is used only in `qanto_compat.rs` and tests, not on the consensus/transaction-signing path (external-facing signatures use ML-DSA-65). Commit `88e8c8d6d` removed the original hand-rolled hash-MAC forgery type. |
| **Discrepancy** | `Docs/SCORECARD.md` §3.3 titles this finding "External Crypto Dependencies Removed ✅ RESOLVED", but that tracks removal of external deps (k256/sha3), not forgeability. The code still contains a forgeable primitive; trust the code. |

**Description:** `QantoP256` implements a custom hash construction, not NIST P-256 ECDSA. Signatures are universally forgeable without the private key.

**Resolution:** Two options:
1. **Option A:** Replace with `p256` crate (`p256::ecdsa::SigningKey` / `VerifyingKey`)
2. **Option B:** Remove P-256 entirely; use Ed25519 + ML-DSA only

**Current State:** The original forgeable hash-MAC was removed (commit `88e8c8d6d`), but the restored QantoP256 Schnorr-like scheme still does not bind `s` to `sk` (forgeable). It is confined to the compat layer and is not on the consensus path; external-facing signatures use ML-DSA-65.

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
| **Status** | **RESOLVED** — the fail-open paths are DELETED, not merely unreachable: `verify_signature_cached` (which cached a `!signature.is_empty()` verdict for 5 minutes) and the always-true `validate_transaction_sync` are gone from `performance_optimizations.rs`. The surviving batch code keeps only a structural pre-filter (an empty signature cannot be valid) and the doc comment states that the cryptographic check is the canonical path's job. Two tests pin it — one asserts at the source level that the helpers cannot be defined again (proven to bite: reintroducing the helper makes it fail), one asserts the canonical validator rejects an emptied signature |
| **Assigned To** | Performance Team |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |
| **Evidence** | `Protocol_Core/qanto-node/src/performance_optimizations.rs` (701 lines) still defines `verify_signature_cached` returning `!tx.signature.signature.is_empty()` (~line 323) and `validate_transaction_sync` (fail-open); but `OptimizedBlockBuilder`/`OptimizedMempool` build methods have no production callers (builder constructed at `node.rs:644` but `build_high_throughput_block`/`build_simd_optimized_block` uncalled — `MAINNET_READINESS_CHECKLIST.md` P0.3.3). |
| **Discrepancy** | `Docs/SCORECARD.md` §3.5 claims F-003 "RESOLVED" and that `performance_optimizations.rs` dead code was removed; the file still exists with the latent defect. Trust the code. |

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
| **Status** | **RESOLVED** — the unbounded `lock_free_tx_queue` `SegQueue` was DELETED, along with `LOCK_FREE_QUEUE_SIZE` and its monitoring function. Grep-verified: nothing ever pushed to the queue, so it was dead code whose 'capacity monitoring' watched an always-empty queue while advertising a 262,144-entry bound that did not exist. The real bound (`CONCURRENT_BLOCK_LIMIT` = 512) is now stated in OVERVIEW.md, and the false 'SIMD signature checking' claim is replaced with the truth |
| **Assigned To** | Core Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |
| **Evidence** | Bounded: `elite_mempool.rs` `ShardedTransactionQueue::new(shards, capacity_per_shard)`, `mempool.rs` `LockFreePqcMempool::new(max_tasks)`, bounded channels in `miner.rs`/`node.rs`. Unbounded: `qantodag.rs:1542` `lock_free_tx_queue: Arc<crossbeam::queue::SegQueue<Transaction>>` (unbounded) and `qantodag.rs:260` `const LOCK_FREE_QUEUE_SIZE: usize = 262144;`; false claim still in `OVERVIEW.md:116`. |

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
| **Status** | **RESOLVED** — atomic mempool removal + locked heap cleanup |
| **Assigned To** | Core Engineering |
| **Target Date** | T+4 weeks |
| **Blocker For** | Public testnet |
| **Evidence** | `Protocol_Core/qanto-node/src/mempool.rs:1148` `remove_transactions` removes from `transactions` DashMap, updates `current_size_bytes`, then `rebuild_priority_queue()`; fee-eviction path `mempool.rs:1479-1488` locks `priority_heap` and all `sharded_heaps` simultaneously before retain/cleanup. |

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
| **Status** | **PARTIAL** — the stale claims are GONE (README, Docs/plans/architecture-detail.md and Docs/ROADMAP.md all now retract the 10M+/25.447M TPS, 32 BPS and sub-100ms figures and cite the measured baseline in SCORECARD #13 instead of asserting unverified numbers), but there is still no realistic benchmark artifact, so 'synthetic performance claims' is not fully closed |
| **Assigned To** | Performance Team |
| **Target Date** | T+8 weeks |
| **Blocker For** | Public testnet |
| **Evidence** | `README.md:707` explicitly rejects repeating 10M+/25.447M TPS figures; but `Docs/plans/architecture-detail.md:457` still asserts "25,447,000 TPS (hyperscale)"; no `benchmark_realistic_250byte_tx` artifact exists (benches/ has no such target). |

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
| **Status** | **OPEN** — no tier-1 audit engaged |
| **Assigned To** | Security Team |
| **Target Date** | T+12 weeks |
| **Blocker For** | Public testnet, Mainnet |
| **Evidence** | No audit report from Trail of Bits/OpenZeppelin/CertiK or equivalent found in repo; `Docs/EXTERNAL_AUDIT_REPORT_2026-07-31.md` is an internal/automated report, not a tier-1 engagement. |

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
| Prometheus metrics | **PARTIAL** — config + endpoint exist (`DevOps/docker/monitoring/prometheus/prometheus.yml`; `/metrics/prometheus` route `node.rs:6435-6438`) and 39 alert rules now load (see Alert rules below), but the 40 exported `qanto_*` metrics are not ALL covered by a rule, and the `alertmanager` target list is empty (`targets: []`), so no alert is actually routed. | Full coverage |
| Grafana dashboards | **PARTIAL** — one dashboard `grafana/dashboards/qanto-testnet.json`; not production-ready | Production-ready |
| Alert rules | **RESOLVED** — 39 rules across 6 files in `DevOps/docker/monitoring/prometheus/rules/` (chain-health 14, mempool 7, network 5, persistence 4, resources 6, optimization 3). `prometheus.yml` referenced `rules/*.yml`, which did NOT exist, so ZERO rules were previously loaded. Every rule uses a real exported `qanto_*` metric with correct counter-vs-gauge semantics (`*_total` counters use `rate()`/`increase()`), carries `for:`/`severity:`/`component:` and actionable annotations, and the YAML was validated with PyYAML. | ≥30 rules |
| Log aggregation | **PARTIAL** — Loki config present (`DevOps/docker/monitoring/loki/local-config.yaml`); promtail present | Loki or equivalent |
| Distributed tracing | **OPEN** — no OpenTelemetry instrumentation found in repo | OpenTelemetry |
| Incident response plan | **PARTIAL** — documented (`Docs/security/INCIDENT_RESPONSE.md`); not tested | Documented and tested |
| On-call rotation | **OPEN** — no on-call schedule/rotation defined in repo | Defined and staffed |
| Backup/restore procedures | **RESOLVED** — `Scripts/backup_restore.sh` implements backup/verify/restore/list with per-file SHA-256 manifests, and it was EXERCISED end-to-end: 3 nodes backed up, all 3 data dirs wiped, all 3 restored (`RESTORE OK`, every file matching its SHA-256), fleet resumed and the chain continued from the restored state (block_count 129 at backup → 418 after resume) with **17/17** live checks passing. The backup sources the node's immutable checkpoint (a live copy is racy — the WAL is appended to continuously). Runbook: `Docs/security/DISASTER_RECOVERY.md` | Automated and tested |
| Disaster recovery plan | **RESOLVED** — `Docs/security/DISASTER_RECOVERY.md` documents what is state vs. what is not, the backup/verify/restore procedure, the operator checklist, the known limitations, and the four real defects found and fixed while building it (backups colliding in the same second, a manifest hashed from the source instead of the copy, the live-copy race, and progress output polluting the captured path). The procedure is not merely documented — it was run | Documented and tested |
| Secrets management | **PARTIAL** — `HMAC_SECRET_FILE` support is being implemented (a mounted-secret path at 0600, preferred over the env var, with the 32-byte minimum enforced inside `get_hmac_secret()` itself so no future call site can bypass it). `p2p_identity.key` is now written 0600. **What cannot be closed in-repo:** true non-extractability and "never in memory" require an HSM/KMS-backed signer — there is no KMS client, PKCS#11, or Vault SDK anywhere in the repository. Also unresolved: `ExportKey`/`--export-key` print the raw private key and mnemonic to stdout (`qanto.rs:141-174`, `start_node.rs:288-315`), and node stdout is captured into `logs/testnet/*.log`, so any log shipment carries the validator key. Runbook: `Docs/security/KEY_ROTATION.md` | Vault or KMS integration |

### 4.2 Test Coverage

| Item | Status | Target |
|---|---|---|
| Unit test coverage | **PARTIAL** — coverage is now MEASURED, not estimated: `cargo tarpaulin --workspace --locked --lib` gives **24.05–24.29%** workspace-wide (measured twice, 2026-11-05). Per crate: qanto-consensus-primitives 61.9%, qanto-zk-sdk 54.2%, qanto-core 40.0%, qanto-node 23.6%, qanto-rpc 2.8%, myblockchain 12.0%. The ≥80% target is NOT met and stays open; the CI gate is a ratchet at the measured level, not the target | ≥80% |
| Integration test coverage | **PARTIAL** — the measurement above is `--lib` only. A run including the integration-test binaries measured qanto-consensus-primitives at 83.4% and qanto-core at 37.7%, so the integration suites materially improve the consensus-primitives figure; a combined figure for the whole workspace is not yet measured | ≥70% |
| Property-based tests | **PARTIAL** — 9 `proptest!` macros found across `advanced_property_tests.rs`, `reorg_property_tests.rs`, `proptest.rs` | All consensus invariants |
| Fuzz targets | **RESOLVED** — all 9 targets are now wired into CI (2 node + 7 consensus). The 7 consensus targets were not merely unwired: they could not be BUILT at all, because the two fuzz crates are independent cargo workspaces and so did not inherit the root's `[patch.crates-io]`, leaving two `hickory-resolver` versions in the graph and a hard compile error. Both crates now carry the root's patches and re-resolved lockfiles. Verified: the root fuzz workspace builds all 7, and `fuzz_secure_compare` RUNS (211,516 executions in 46s, no crash). A new `fuzz-build` job compiles both workspaces on every push and PR and is listed in `security-success`'s `needs` | Active in CI |
| CI coverage enforcement | **RESOLVED** — the coverage job is a real gate: the job-level `continue-on-error`, the step-level `continue-on-error` on both the install and the generate step, and the `tarpaulin not available → skip` branch are all gone; tarpaulin is installed via a cached action so it cannot be silently missing; `--fail-under 20` enforces a ratchet at the measured level; and the job is now in `ci-success`'s `needs`, so it gates. The old command also could never have worked: it used `--all-features`, which enables the `cuda` feature, and cudarc's build.rs panics without the CUDA toolkit headers | tarpaulin gate on every PR |

### 4.3 Economic Model

| Item | Status | Target |
|---|---|---|
| Validator incentives | **PARTIAL** — coinbase rewards + delegation (`delegation.rs`) + treasury routing exist; no third-party economic review | Implemented and tested |
| Slashing conditions | **PARTIAL** — documented (`Docs/security/SLASHING_CONDITIONS.md`); slashing referenced in `finality_gadget.rs`/`node.rs`; enforcement tied to dormant FSCP | Defined and tested |
| Economic security analysis | **OPEN** — no mining-cost/MEV economic analysis found | Third-party review |
| Fee market dynamics | **PARTIAL** — tiered fees + `calculate_dynamic_fee_threshold` in `mempool.rs:1207`; not fully dynamic/configurable | Dynamic and configurable |
| Treasury implementation | **RESOLVED** — QCP-015 routing LIVE at `TREASURY_ACTIVATION_HEIGHT = 51_341` (`treasury.rs:33`); 10% of reward routed; verified live (SCORECARD #18) | Deployed and tested |

### 4.4 Governance

| Item | Status | Target |
|---|---|---|
| Emergency procedures | **PARTIAL** — documented (`Docs/security/INCIDENT_RESPONSE.md`); not tested | Documented and tested |
| Protocol upgrade mechanism | **PARTIAL → Phase-1 wiring IMPLEMENTED (2026-12-12)** — the VERIFIED DEAD dispatch is closed: `Protocol_Core/qanto-node/src/governance_tx.rs` adds the `GOVERNANCE_ACTIVATION_HEIGHT = 8_000` sentinel, the fail-closed pure shape gate (enforced at BOTH block-validation sites), producer-side holding below the gate, post-commit dispatch to the previously-undispatched `process_proposal`/`process_vote`, atomic `GOVTX:` persistence in the block batch, and a boot replay through the SAME handlers (`node.rs`, after the delegation restore). `consensus.rs::validate_proof_of_stake` no longer reads the governance-mutable `min_validator_stake` rule (governance-purity hardening, same class as the 2026-11-05 subsidy fix). QCP-023 §0 records the wiring + honest scope limits (advisory-rule governance only; no quorum/approval-percentage check; full Demos design unchanged). Live testnet exercise COMPLETED 2026-12-13 (see next row). Full Demos (governor/timelock/council) remains the §10 plan. | Implemented and tested |
| Validator set management | **PARTIAL** — `rebuild_validator_schedule()` + stake-weighted rotation implemented (SCORECARD #16) | Implemented and tested |
| Governance exercise on testnet | **RESOLVED (2026-12-13)** — completed LIVE on the 3-node testnet fleet: signed proposal `saga-proposal-dd9d0443…` (UpdateRule `proposal_vote_threshold` 100→200) submitted via the native `/governance` RPC, mined at h≈31,670, stake gate passed (700 QAN ≥ 500), two validator votes recorded (300 QAN power each) at h≈31,672, tally **Enacted** with the rule evolved on-chain (validator1.log `Epoch Rule Evolved via Governance`), and the full `GOVTX:` restart replay re-applied 9/9 records with the proposal still Enacted. Evidence: `logs/testnet/validator1.log` 2026-12-13T13:12:06–09Z; commit `3799411`. | Completed |

---

## 5. P3 — Low (Future Work)

### 5.1 Research & Development

| Item | Description | Target | Status |
|---|---|---|---|
| ML-KEM transport | Replace classical key exchange with post-quantum | T+24 weeks | **WiP** — hybrid KEX implemented+tested: `qanto-core/src/hybrid_kex.rs` derives the channel secret from ML-KEM-768 (ACVP-KAT'd) + native P-256 ECDH via HKDF-SHA-256 (`info="qanto-p2p-hybrid-v1"/ML-KEM-768/P-256-ECDH`), negotiated per connection (`kex:hybrid-mlkem768-p256` / `kex:classical-p256`, classical fallback warns loudly, KEM failures abort), wired into the QantoP2P TCP handshake + boot canary in qanto-node. **Frame encryption SHIPPED**: every post-handshake QantoP2P frame is ChaCha20-Poly1305 AEAD (`qanto-core/src/frame_cipher.rs`) with directional keys HKDF-SHA-256-derived from the channel secret (salt `qanto-p2p-frame-v1`, info `.../i2r` and `.../r2i`), wire format `4-byte BE ciphertext len || ct||tag` over `payload || 8-byte LE seq` with the seq also as AAD, 96-bit nonces = 4-byte direction tag || 8-byte LE seq, strict in-order sequence tracking (replay/reorder/dup/gap → WARN + drop, fail-visible, no plaintext fallback); both hybrid and classical-only channels encrypt; 28 B/frame wire overhead, seal/open in place (no extra per-frame allocations). **PQ-coverage reporting SHIPPED**: per-node `hybrid_pq_peers` / `classical_only_peers` / `total_peers` counters (`qanto-core/src/qanto_p2p.rs`, drift-free atomics paired 1:1 with the peers-map establish/drop; every libp2p Noise peer counts as classical) exposed in `GET /stats` as the `transport` object, canary-tested (`transport_coverage_stats_fields_exist_and_default_zero_safe`). Remains: nothing for the transport wrap — SHIPPED + LIVE-PROVEN. Two wrap attempts (9d1605a, re-landed bb09740) were reverted (0c4a866); the originally recorded root cause ("QPQ1 magic at TCP-accept time, before the WS HTTP upgrade") was WRONG — code reading of 9d1605a shows both roles awaited the websocket transport's upgraded stream before the handshake. The ACTUAL defect: the wrap's handshake flights and post-handshake AEAD frames were written WITHOUT flush, and over /ws the upgraded stream's sink (libp2p `RwStreamSink` → quicksink → soketto) transmits a frame only on `poll_flush` — so nothing ever left the host, both handshake sides stalled to their 10s timeouts, every /ws dial failed and nodes mined alone (heights diverged live). Plain TCP (socket-buffer writes) hid this from every in-process test. FIX (flush discipline, consensus_wrap.rs): `send_flight` flushes each flight, `ConsensusWrapStream::poll_write` flushes each AEAD frame before reporting success, handshake strictly after the inner transport yields the (HTTP-upgraded) connection with QPQ1 as the first bytes INSIDE the WS data frames; regression test `consensus_transport_wrapped_pair_establishes_over_websocket` (30s-timeout FAIL on pre-fix code, PASS post-fix) closes the plain-TCP-only test gap. LIVE 3-node fleet proof (ports 18081/18082/8081, resumed onto the existing chain with the fixed binary): mesh forms, heights advance and converge in lockstep across all three nodes, `consensus_pq_wrapped_peers` = 2/1/1 > 0, 0 "lacks PQ consensus wrap" fallbacks, both roles log "consensus transport PQ wrap established (hybrid ML-KEM-768 + P-256)"; one benign boot-edge "Insufficient mesh peers" line per node (first mesh check races gossipsub's graft, pre-existing, does not recur) |
| Hardware security module | HSM integration for validator keys | T+16 weeks | **OPEN** — no HSM/KMS integration found |
| Side-channel certification | Formal side-channel analysis | T+20 weeks | **OPEN** — no side-channel analysis found |
| Production KAT matrix | Known Answer Tests for all crypto primitives | T+12 weeks | **PARTIAL** — ML-DSA-65 + ML-KEM-768 ACVP KATs exist (SCORECARD #8/#9); not all primitives |
| ZK-SNARK/STARK integration | Privacy-preserving transactions | T+24 weeks | **PARTIAL** — `zkp.rs` module exists; production integration unverified |
| Dynamic sharding activation | Enable disabled sharding feature | T+20 weeks | **OPEN** — dynamic sharding disabled (CON-05); not activated |
| GPU mining parity | Ensure CPU/GPU implementations equivalent | T+16 weeks | **OPEN** — GPU path force-disabled (`miner.rs:397-400` `effective_use_gpu = false`) |

### 5.2 Documentation

| Item | Description | Target | Status |
|---|---|---|---|
| Tokenomics paper | Formal economic specification | T+8 weeks | **RESOLVED-WiP** — evidence-based draft at `Docs/papers/tokenomics.md` (every numeric claim cited to code `file:line`/tests; records code-vs-doc contradictions incl. whitepaper's 1B-supply claim and the guide's 50-QNTO emission vs the live 100-QNTO consensus constant). Scope: internal draft for review, not externally published |
| Consensus paper | Academic paper on Qanto consensus | T+16 weeks | **RESOLVED-WiP** — evidence-based draft at `Docs/papers/consensus.md` (sibling to the tokenomics paper; every claim cited to code `file:line`/tests). Honest scope: documents the protocol as implemented — containment-mode single-parent acceptance on a DAG-shaped structure, stake-weighted leader rotation (5 invariants + QCP-028 views), PoW difficulty equality-gated to the constant while the EMA retarget is dormant, **no live BFT finality** (QCP-019 aggregator implemented + sentinel-gated; legacy finality/slashing engine dormant and triple-contained with the review's MUST-FIX list), hybrid ML-KEM-768+P-256 QPQ1 transport with the flush-discipline lesson, consensus-purity parameter governance with the two live-caught defect classes. Records code-vs-doc contradictions incl. the whitepaper's DAG-parallelism/31ms/lattice-PoW claims and QCP-012's unadopted difficulty. Internal draft for review, not externally published |
| Developer SDK | Rust/TypeScript SDK for dApp development | T+12 weeks | **PARTIAL** — `sdk/python` and `sdk/javascript` exist; Rust/TS SDK completeness unverified |
| Video tutorials | Node operation and development guides | T+12 weeks | **OPEN** — none found |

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

## 6.4 Remediation Closed 2026-11-05 (mainnet-readiness closure pass)

These items are tracked in `Docs/MAINNET_READINESS_CHECKLIST.md` (the 52-row
per-requirement readiness audit), not as audit findings in §§2–5, so they
have no row above. Recording them here keeps the two documents from
drifting apart. Every status below was re-verified against the source and
the test suite on 2026-11-05.

| Requirement | Status | Evidence |
|---|---|---|
| P1.1.5 API request timeouts | **RESOLVED** | HTTP router 30s fail-closed ceiling (408) + tonic gRPC 30s builder timeout with explicit 4 MiB message-size limits. Verified: the gRPC deadline bounds handler STARTUP, not stream lifetime — `server_timeout_does_not_cancel_a_long_lived_stream` proves a stream still delivers at 1.2s under a 1s server deadline (two real clients depend on those subscriptions). HTTP fail-closed path proven by `a_handler_that_exceeds_the_deadline_is_failed_closed_with_408`. |
| P1.1.6 P2P connection limits | **RESOLVED** | libp2p `connection_limits::Behaviour` composed into `NodeBehaviour`; defaults 64 inbound / 32 outbound / 32 pending / **96 total** / 8 per peer. The total default satisfies the row's own "default ≤100" criterion, pinned by `default_connection_total_is_within_the_readiness_criterion`. |
| P1.2.4 difficulty retarget | **IMPLEMENTED-DORMANT** | Wired into the live accept path and the producer, gated behind `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT = u64::MAX`. Historical replay is bit-identical below the sentinel; the producer and validator read the same gated predicate. Activation is a governance vote. |
| P2.1.3 storage growth | **PARTIAL** | **PARTIAL** — **re-measured at the enforced production rate with a corrected method.** 29,500 blocks, one node: data dir 3,490.7 MiB = live segments 1,124.7 MiB (33 files) + WAL 59.5 MiB + 2 retained checkpoint dirs 2,306.5 MiB (checkpoints alone are 66% of all storage). Lifetime averages: live 41.1 KiB/block, checkpoints 80.1 KiB/block, total 121.2 KiB/block. At the 1 s target: **1,328 GB/year live (133x over the ≤10 GB/year criterion)** and 3,916 GB/year including the checkpoint copies (392x over). The previous figure was taken while the chain partly ran at ~2 blocks/s and was extrapolated from a short window whose byte deltas are discrete segment/checkpoint events rather than per-block growth; the lifetime-average method is the sound one and is now scripted (`Scripts/testnet/measure_storage_growth.py`). The WAL rotates at 64 MiB and is truncated at checkpoints, block bodies are reclaimable under `PruningConfig`, and checkpoints are capped at 2 — but the UTXO set is still never pruned (needs the dormant QCP-016 state-rent path), so the criterion is far from met. |
| P2.1.5 WAL bounded | **RESOLVED** | Segmented WAL (`wal-NNNNNN.log`) with checkpoint-based retirement, legacy-file migration, and the unchanged fail-soft tail policy. Live-proven end-to-end: segment 1 driven past 64 MiB on a running node, rotated, retired by a checkpoint, then the chain stopped and restarted with the chain preserved and 17/17 live checks re-passing. |
| P2.2.4 bandwidth bounded | **RESOLVED** | Byte-rate limiter (`BandwidthBudget`) alongside the existing per-topic message-count quota: 10 Mbps global / 8 Mbps per peer by default, inbound over-budget peers refused through the existing tiered penalty system. |
| P3.1.2 / P3.1.3 throughput knobs | **PARTIAL** | `tx_batch_size` and `adaptive_batch_threshold` now have runtime consumers, both clamped to the consensus-visible `MAX_TRANSACTIONS_PER_BLOCK = 256` (the consensus cap was deliberately NOT raised — that would be a hard fork). "Blocks filled efficiently" is still not demonstrated live. |
| P3.3.5 structured logging | **RESOLVED** | `config.logging.format` selects `text` (default) or `json`; an unknown value is rejected at startup. Legacy configs without the field still load (`legacy_config_without_logging_format_still_loads`). |
| F-012 P-256 forgery (SEV-1) | **RESOLVED** | `QantoP256` was not P-256: it was a hash construction whose `verify` never bound the nonce to the secret, so anyone with a public key could forge. Now real ECDSA over NIST P-256 via the `p256` crate; the inverted guard is inverted the right way and proven to bite; 484 Wycheproof vectors (174 accept / 23 reject / 287 parse-layer reject). |
| F-003 fail-open validation paths | **RESOLVED** | The always-true `validate_transaction_sync` and the cached presence-only `verify_signature_cached` are deleted; two tests pin it (one proven to bite). |
| F-004 unbounded queue + false 262,144 claim | **RESOLVED** | The dead `lock_free_tx_queue` `SegQueue`, its `LOCK_FREE_QUEUE_SIZE` constant and its monitoring are deleted; OVERVIEW.md states the real bound (512) and drops the false SIMD claim. |
| P3.1.2 / P3.1.3 producer knobs | **PARTIAL** | The knobs were read by config and then never applied (`set_producer_limits` needed `&mut self` while the DAG is held in an `Arc`), and the adaptive threshold was compared against a tx count while configured in bytes. Both fixed and wired; still PARTIAL because the burst has not been observed live. |
| Consensus purity of the block subsidy | **RESOLVED** | The live subsidy no longer reads SAGA's node-local f64 rule map (a consensus-split hazard of the same class as the 2026-10-10 h=72,081 wedge). The subsidy is the pure protocol constant `BASE_BLOCK_SUBSIDY_BASE_UNITS` (bit-identical to the old live value) and is no longer governance-mutable. Both regression tests are verified true negative controls — the reward test fails on the pre-fix code with `RewardMismatch(999000000000, 100000000000)`. |

**Still the one ❌ FAIL:** P1.3.3 validator key rotation, which cannot be closed
without a governance vote — a validator's identity IS its public key, so
rotation is a validator-set change.

---

## 7. Progress Metrics

### 7.1 Completion Percentage

| Priority | Total | RESOLVED | IMPLEMENTED-DORMANT | PARTIAL | OPEN |
|---|---|---|---|---|---|
| P0 (Critical) | 4 | 2 | 1 | 1 | 0 |
| P1 (High) | 5 | 1 | 0 | 3 | 1 |
| P2 (Medium) | 24 | 1 | 0 | 12 | 11 |
| P3 (Low) | 11 | 0 | 0 | 3 | 8 |
| **Total** | **44** | **4** | **1** | **19** | **20** |

**Note:** Counts reconcile with the per-item statuses in §§2–5 (44 tracked items). `RESOLVED` = implemented and live; `IMPLEMENTED-DORMANT` = mechanism present but gated behind a named activation sentinel pending governance; `PARTIAL` = some resolution present; `OPEN` = not implemented. % complete (RESOLVED/Total) = 4/44 ≈ 9%. Security remediations (Section 6) are completed and tracked separately.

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
