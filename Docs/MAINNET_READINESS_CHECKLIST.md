# Qanto Mainnet Readiness Checklist

> **Document Version:** 1.1  
> **Last Updated:** 2026-11-02  
> **Target:** Qanto Protocol Mainnet Launch  
> **Scope:** Safety, Liveness, Scalability, Optimization  
> **Methodology:** Evidence audit against `Docs/SCORECARD.md` + source/tests (read-only review of the working tree at HEAD `a0e80146f`; no test suite was re-run for this revision)

---

## How to read this checklist

Every row below carries exactly one status symbol plus a one-line evidence pointer. The audit was static (source, tests, configs) plus live-verified claims attributed to `Docs/SCORECARD.md`; where the repo contains no evidence either way the row says so rather than guessing.

| Symbol | Meaning |
|--------|---------|
| `✅ PASS` | Concrete in-repo evidence exists: a named test, a code constant with file:line, or a specific live-verified SCORECARD row. |
| `⚠️ PARTIAL` | The requirement is partly implemented/verified; the row states the exact gap. |
| `❌ FAIL` | Evidence shows the requirement is not met by the current implementation. |
| `🔒 DORMANT` | The feature is intentionally inert behind a governance activation sentinel — by design, not a failure. |
| `❓ NOT VERIFIED` | No evidence found either way; do not read this as a pass or a fail. |

**DORMANT count is 0 in this template**: none of the 52 requirement rows targets a sentinel-gated feature directly. The governance-sentinel mechanisms referenced by the template's own conventions — QCP-016 state rent (`RENT_ACTIVATION_HEIGHT = u64::MAX`, `qanto-node/src/state_rent.rs:37`), QCP-019 FSCP finality (`FSCP_ACTIVATION_HEIGHT = u64::MAX`, `finality_gadget.rs:44`), QCP-025 alternate PQ suites (`u64::MAX` sentinels in `pq_agility.rs`) — are dormant by design and are tracked in SCORECARD domains #1, #11 and #9 respectively; they are outside this checklist's row set.

**Evidence conventions used below:** `SCORECARD #N` = domain row N in `Docs/SCORECARD.md` §2; `SCORECARD §2c` = the live 3-node multi-validator verification table; `SCORECARD §3.x` = Phase-1 remediation evidence. All file paths are repo-relative under `Protocol_Core/` unless stated otherwise.

---

## Priority Definitions

| Priority | Meaning | Launch Blocker? |
|----------|---------|-----------------|
| **P0** | Safety-critical. Violation can cause fund loss, chain split, or consensus failure. | **YES — must pass** |
| **P1** | Liveness-critical. Violation can cause network halt, validator ejection, or economic attack. | **YES — must pass** |
| **P2** | Scalability. Violation degrades performance under load but does not halt the chain. | No — must have remediation plan |
| **P3** | Optimization. Nice-to-have improvements for throughput, latency, or DX. | No — can ship with known issues |

---

## P0 — Safety Requirements

### P0.1 Supply Integrity

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.1.1 | Genesis supply matches declared cap (210,000,000 QAN) | `total_supply == 21000000000` (in smallest unit) at block 0 | ⚠️ PARTIAL — declared cap is verified as **21,000,000,000 QAN = 21×10^18 base units** (`qanto-node/src/lib.rs:156`, compile-time seal `lib.rs:164-168`; `config/genesis.json` `maxSupplyBaseUnits`), but this row's 210,000,000-QAN text is stale (100× off) and V2 genesis deliberately starts at the 20% prefund (4.2B QAN), not the cap. |
| P0.1.2 | No unauthorized mint paths exist in emission logic | All `mint` functions gated by consensus rules; no test-only backdoors in release | ✅ PASS — coinbase subsidy is bounded by `base_block_subsidy` + UTXO/balance conservation (`qantodag.rs:3226-3240`, `3252-3275`); faucet is a rate-limited treasury **transfer**, not a mint (`rpc_backend.rs:739-781`); bridge claim minting is fail-closed with dedup + 14/21 committee proof (`SCORECARD #10`, `§3.6`, e2e mint test `qantodag.rs:9818`); fail-open optimized validation removed (`SCORECARD §3.5`). |
| P0.1.3 | Emission schedule is deterministic and monotonic decreasing | Block reward function verified by symbolic execution or formal proof | ⚠️ PARTIAL — a deterministic fixed-point, monotonically decreasing V2 schedule exists with cap-exact tests (`emission.rs:612-730`: `height_boundaries_follow_the_fixed_integer_recurrence`, `reward_recurrence_is_monotonic_and_eventually_reaches_zero`, `final_partial_subsidy_clamps_the_exact_community_budget`), but `EmissionV2` is **never constructed in production** (grep: only `emission.rs`); the live reward is a flat 100-QAN SAGA subsidy + fees (`qantodag.rs:4335-4352`) and there is no formal/symbolic proof. |
| P0.1.4 | No integer overflow in supply arithmetic | All supply math uses `checked_add`/`checked_sub` or `u128` with overflow tests | ✅ PASS — emission uses `checked_mul`/`checked_div`/`saturating_*` (`emission.rs:518-580`); genesis manifest uses `checked_add` (`emission/genesis_allocation_manifest_v2.rs:84-215`); overflow tests `fee_overflow_returns_none`/`fee_accumulation_detects_overflow` (`advanced_property_tests.rs:129,175`) and `edge_case_tests.rs:41-133`. |
| P0.1.5 | Genesis balances sum to total supply | `sum(genesis_balances) + genesis_validator_reward == total_supply` | ⚠️ PARTIAL — sealed-supply equation is compile-time asserted (`COMMUNITY + ECO_DEV + LIQUIDITY == MAX_TOTAL_SUPPLY`, `lib.rs:164-168`) and manifest validation enforces exact bucket totals + sealed sum (test `validates_exact_reserved_allocations_and_sealed_sum`, `emission/genesis_allocation_manifest_v2.rs:272`); the literal "genesis balances == total supply" check is obsolete V1 premise — V2 genesis holds 20% (4.2B) and the 80% community budget is emitted over time. |

### P0.2 Consensus Safety

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.2.1 | Block validation is deterministic across all nodes | Same block + same state → same result on 3+ independent implementations or fuzzing | ✅ PASS — live 3-node multi-validator lockstep: identical block IDs at identical heights h=0..9,835 with zero mismatches (`SCORECARD §2c`, domain #2) and 2-node lockstep at h=935/2,709 (`SCORECARD §2b`); determinism tests `test_block_id_determinism` (`qanto-node/tests/deep_integration_tests.rs:275`), `state_root_deterministic_same_state` (`advanced_property_tests.rs:965`) plus 192-case reorg property suites (`SCORECARD #1`). |
| P0.2.2 | Fork choice rule is unambiguous | Longest-chain rule (or selected-state-parent) has no ties in practice; tie-breaking is deterministic | ✅ PASS — `reorg.rs` fork choice: deeper branch wins, same-height by lower proven view, deterministic lower-id tiebreak, 50-block cap, fail-closed without undo record (`reorg.rs:74,318-400`); unit tests `test_fork_choice_same_height_deterministic_tiebreak` (`reorg.rs:761`) and QCP-022 Phase-2 live cure (`SCORECARD #2`). |
| P0.2.3 | No consensus nondeterminism in state transitions | All state transitions use deterministic ordering (BTreeMap, sorted vecs) | ✅ PASS — balance movements sorted before apply (`qantodag.rs:3265-3268`); canonical-encoding tests `test_canonical_encoding_deterministic` (`security_tests.rs:753`) and `test_v2_body_canonical_bytes_deterministic` (`comprehensive_edge_case_tests.rs:2077`); strongest evidence is the live 3-node identical-state lockstep (`SCORECARD §2c`). |
| P0.2.4 | QanHash PoW verification is constant-time | Verification does not branch on secret data | ✅ PASS — `verify_qanhash_v2` (`qanto-consensus-primitives/src/pow.rs:71`) takes only the public header + nonce and holds no secret input, so there is no secret-dependent branch; PoW verdicts are validated deterministically by every node (`SCORECARD §2c`). |
| P0.2.5 | Block timestamp validation prevents manipulation | `block.timestamp > median(past_11_timestamps)` and `block.timestamp < local_time + 2h` | ⚠️ PARTIAL — future-timestamp bound is enforced at ±600s (`TEMPORAL_CONSENSUS_WINDOW`, `qantodag.rs:88,4744`), parent monotonicity at `qantodag.rs:4775`, and production halts on local clock lag >10s (`MAX_CLOCK_DRIFT_SECS`, `qantodag.rs:195`); the MTP-11 rule exists only as a parameter (`consensus_parameters.rs:93`, `median_time_past_window=11`) and is **not enforced in the accept path**, and no 2h bound is used. |
| P0.2.6 | Replay protection is chain-specific | Transactions include `chain_id`; cross-chain replay impossible | ✅ PASS — `chain_id` commits into the V2 tx-id/signing payload (`transaction.rs:262-284`) and is enforced on the V1 path (`transaction.rs:723-730`); chain-separation tests `hash_chain_id_separation_produces_different_hashes` (`advanced_property_tests.rs:1262`) and `block_id_v2_chain_separation` (`qip002_vectors.rs:702`). |
| P0.2.7 | Post-quantum signatures (Dilithium) are verified before state mutation | Signature check precedes nonce/balance checks in tx validation pipeline | ✅ PASS — `is_valid_block` orders: header sig (`qantodag.rs:4610`), FSCP (`4651`), PoW (`4732`), coinbase sig (`4892`), batch tx signatures (`5043`) **before** batch UTXO/value checks (`5051`) and before any apply; every failure is fail-closed. |

### P0.3 Determinism

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.3.1 | No floating-point in consensus-critical code | `f32`/`f64` usage absent from consensus, emission, and state transition paths | ⚠️ PARTIAL — `qanto-consensus-primitives` has zero `f32`/`f64` (grep empty) and OMEGA is `u128` fixed-point (`omega.rs:52-78`), but the live coinbase reward reads SAGA's `base_block_subsidy` as **f64** and casts to u128 (`qantodag.rs:4343-4352`), and governance `UpdateRule` parses f64 (`qantodag.rs:6102-6104`) — floats remain in a state-transition input path. |
| P0.3.2 | No `SystemTime::now()` in consensus | All time sources are block-derived or deterministic | ⚠️ PARTIAL — consensus primitives are clean; the live accept path uses wall clock only for the bounded ±600s future-timestamp check (`qantodag.rs:4744`), which is bounded but not block-derived. |
| P0.3.3 | No randomness in consensus (unless VDF-based) | `rand` not used in block validation or state transition | ✅ PASS — no `rand` in `qanto-consensus-primitives` or in the validation path; randomness appears only in mining-nonce generation and in the unused `OptimizedBlockBuilder` route (`select_validator` random pick, `qantodag.rs:6649`; builder is constructed in `node.rs:631` but its `build_high_throughput_block`/`build_simd_optimized_block` methods have no callers). |
| P0.3.4 | Serialization is canonical | All consensus types use deterministic serialization (no HashMap iteration order) | ✅ PASS — tx-id/signing payloads use `BTreeMap` (`transaction.rs:262`), canonical-encoding tests `security_tests.rs:753` / `comprehensive_edge_case_tests.rs:2077`, and QIP-002 canonical body vectors with golden values (`qip002_vectors.rs`). |
| P0.3.5 | OMEGA state uses fixed-point arithmetic | All OMEGA calculations use `u128` fixed-point, no float conversion | ✅ PASS — consensus-visible OMEGA math uses `SCALE=1e9` u128 fixed-point with an entropy LUT (`omega.rs:52-78`), determinism tests `reflect_determinism_same_input_same_output` (`omega.rs:763`); f64 is confined to the explicitly non-consensus simulation/metrics module (`omega.rs:254`). |

---

## P1 — Liveness Requirements

### P1.1 DoS Resistance

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.1.1 | Mempool has bounded memory | `mempool_max_size_bytes` enforced; oldest txs evicted under pressure | ✅ PASS — `max_size_bytes` enforced with eviction (`mempool.rs:692-710,774`) and fee-based admission eviction (`mempool.rs:1410`); default 64MB (`config.toml:24`); live 256KB-cap saturation test produced explicit `Mempool is full` rejections, bounded RSS, zero stuck txs (`SCORECARD #6`/row 37). |
| P1.1.2 | Transaction validation is O(1) or O(log n) per tx | No O(n²) loops in tx validation; benchmarked at 10k tx/s | ⚠️ PARTIAL — validation is per-tx over its own inputs (no O(n²) loops found) and Criterion benches exist (`qanto-node/benches/comprehensive_bench.rs:45-110`), but there is no 10k-tx/s benchmark artifact or CI gate and live measured throughput is far below it (≈236 tx/s admission, 5–11 tx/s confirmed; `SCORECARD #13`). |
| P1.1.3 | P2P message rate limits are enforced | Per-peer rate limits; no single peer can saturate node | ✅ PASS — governor keyed per-peer limiters per topic (`p2p.rs:1101-1118`), tiered 30s/24h penalties with strike memory (`p2p.rs:89-102`), outbound per-topic quota (commit `8b6e318bc`); live-proven under a 3-sender 236 tx/s flood (`SCORECARD #6`). |
| P1.1.4 | Block size has hard cap | `MAX_BLOCK_SIZE` enforced; blocks exceeding cap rejected | ✅ PASS — `MAX_BLOCK_SIZE = 1_500_000` and `MAX_TRANSACTIONS_PER_BLOCK = 256` (`qantodag.rs:79-81`), enforced inline in both accept paths (`qantodag.rs:4596`, `5158`) and in producer sizing (`qantodag.rs:4170`); note the standalone `validate_block_size` helper is currently uncalled (minor dead code). |
| P1.1.5 | API request timeouts are configured | All HTTP/gRPC endpoints have ≤30s timeout | ⚠️ PARTIAL — no global `tower` TimeoutLayer and no per-endpoint 30s cap; only selected handlers bound internal P2P awaits at 1–2s (`node.rs:3307`, `5075`); no gRPC server timeout configuration found. |
| P1.1.6 | Connection limits are enforced | Max P2P connections configurable; default ≤100 | ❌ FAIL — no libp2p `ConnectionLimits` or configurable max-connections exists; the only bound is `MAX_PEERS = 128` on the static peer **list** (`config.rs:35`), which does not cap inbound connections. |

### P1.2 Economic Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.2.1 | Transaction fees prevent free spam | Minimum fee > cost of validation; fee market exists | ✅ PASS — `MIN_TX_FEE = MIN_FEE_FLOOR = 1` plus storage fee `5_000` base/byte on state bytes (`transaction.rs:78,90,104-123`), enforced at pre-creation, mempool and block validation; fee-based eviction admission (`mempool.rs:1410`); live 10/10 auto-fee transfers mined (`SCORECARD #15`). |
| P1.2.2 | Block reward covers honest mining cost | Reward ≥ electricity + hardware depreciation at target hashrate | ❓ NOT VERIFIED — no mining-cost/electricity/hashrate economic model or analysis exists in the repo; third-party economic review is an open Phase-3 item (`SCORECARD §5.2`). |
| P1.2.3 | No MEV extraction without proposer compensation | MEV-aware ordering or proposer fee sharing implemented | ❓ NOT VERIFIED — no MEV-aware ordering, proposer fee-sharing, or MEV analysis was found; ordering is fee-per-byte priority (`mempool.rs:1410`), which is not MEV-aware. |
| P1.2.4 | Difficulty adjustment prevents timestamp attacks | Dampened adjustment (e.g., ±10% per retarget) | ❌ FAIL — a damped ±25% retarget is implemented (`difficulty_retarget.rs:27-30,105-160`) but `record_solve_time`/`retarget` are **never called in production** (only unit tests) and the required difficulty stays at the `GENESIS_DIFFICULTY` constant (`difficulty_retarget.rs:52,91-99`); the retarget target is `TARGET_BLOCK_TIME_SECS = 600`, inconsistent with the 1s target. |

### P1.3 Key Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.3.1 | Validator keys stored encrypted at rest | Wallet file encrypted with Argon2id + AES-256-GCM | ✅ PASS — wallet files use Argon2id (v0x13) + AES-256-GCM (`qanto-node/src/wallet.rs:8,22-45`; desktop keystore `qanto-desktop-wallet/src-tauri/src/keystore.rs:9-13,206-235`); validator signing identity is the wallet key (no HSM option yet). |
| P1.3.2 | P2P identity keys are non-extractable | Ed25519 keypair generated in-process; never logged | ⚠️ PARTIAL — the Ed25519 identity is generated in-process on first run and never logged (`node.rs:310-331`), but it is persisted as a raw plaintext `p2p_identity.key` file (`node.rs:312-331`; default path `config.rs:333`), so it is extractable at rest. |
| P1.3.3 | Key rotation is supported | Validator can rotate keys without slashing | ❌ FAIL — no validator key-rotation path exists; only an experimental `infinite_strata_node::rotate_keys` (`infinite_strata_node.rs:163`), and `Docs/security/INCIDENT_RESPONSE.md:104` documents a `qanto-cli validator rotate-key` command that is absent from the repo. |
| P1.3.4 | No keys in environment variables or config files | Keys loaded from encrypted files or HSM only | ⚠️ PARTIAL — no private keys appear in config structs, but the P2P HMAC shared secret is mandatory from the `HMAC_SECRET` env var (`p2p.rs:232-260`) and the P2P identity key is a plaintext file; no HSM/KMS integration (`Docs/TODO.md` §4.1 lists secrets management as Missing). |

---

## P2 — Scalability Requirements

### P2.1 Storage Sustainability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.1.1 | State pruning is available | UTXO set can be pruned; archival nodes optional | ⚠️ PARTIAL — `ProductionStatePruningService` only wraps database compaction (`qanto-node/src/services/production_state_pruning.rs:1-70`, wired at `runtime_manager.rs:1076-1093`); there is no UTXO/historical-state-pruning mode and no archival-vs-pruned node option. |
| P2.1.2 | Snapshot sync is supported | New nodes can sync from snapshot + recent blocks | ⚠️ PARTIAL — chunked/delta state sync is live-verified (`SCORECARD #2`, `§2b`) and snapshot chunks are served (`p2p.rs:2202`), but peer-supplied snapshot UTXOs are discarded: "authenticated snapshot sync is disabled" (`node.rs:1253-1259`), so sync is block-by-block only. |
| P2.1.3 | Storage growth is bounded | ≤10 GB/year at target throughput | ❌ FAIL — no storage bound exists; an 11GB data directory was measured at 37k blocks (`SCORECARD #14`) and the validator guide plans for "100+ GB/year at moderate load" (`Docs/guide/VALIDATOR_GUIDE.md:87`). |
| P2.1.4 | Checkpoint rotation is configured | Max 2 checkpoints; old checkpoints garbage collected | ✅ PASS — `max_checkpoints = 2` with unified timestamp rotation of periodic + shutdown checkpoints (`node.rs:799,3337-3380`), regression test `rotate_checkpoints_keeps_only_newest_across_kinds` (`node.rs:6568`); live 15GB stable at scale (`SCORECARD #14`). |
| P2.1.5 | WAL is bounded | Write-ahead log size capped; checkpointed regularly | ❌ FAIL — the custom WAL is append-only and never rotated or truncated: `WriteAheadLog::append`/`checkpoint` only write/flush/sync (`qanto-core/src/qanto_storage.rs:495-545`) and recovery replays the whole file (`qanto_storage.rs:1532-1648`); WAL size grows monotonically. |

### P2.2 Network Scalability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.2.1 | GossipSub mesh is tuned | `mesh_n=4`, `mesh_n_low=2`, `mesh_n_high=8` for target peer count | ✅ PASS — `P2pConfig::default` sets `mesh_n_low=2, mesh_n=4, mesh_n_high=8` (`config.rs:238-257`) and they are applied to the gossipsub builder (`p2p.rs:953-958`); the DevOps reference config matches (`DevOps/docker/config/config.toml:45-47`), though the root `config.toml:47-49` overrides to 6/8/16; live mesh grafts were re-verified (`SCORECARD §2b`). |
| P2.2.2 | Block propagation is sub-second | 95th percentile block propagation <1s at 100 peers | ⚠️ PARTIAL — no 100-peer or p95 benchmark exists; after the propagation-cascade fix (commit `97e43a07a`) live 3-node mine→add latency is **1–6s** (`SCORECARD #13`), above the <1s bar. |
| P2.2.3 | Kademlia DHT is functional | Peer discovery works without centralized bootstrap | ⚠️ PARTIAL — Kademlia behaviour and bootstrap are wired (`p2p.rs:32,745-842,1314-1321`) but there is no mDNS/Identify/peer-exchange; cold-start discovery requires configured or cached peers (`p2p.rs:755,868`), and no live discovery-without-bootstrap proof exists. |
| P2.2.4 | Bandwidth is bounded | Configurable bandwidth limits; default ≤10 Mbps | ❌ FAIL — no bandwidth limiter or configurable bandwidth cap exists (only per-peer message-rate limits); `network_bandwidth`/`bandwidth_utilization` are display-only metrics (`metrics.rs:106,130`). |

---

## P3 — Optimization Requirements

### P3.1 Throughput

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.1.1 | Parallel transaction verification | `parallel_verification_threads` ≥ 4; tx verification parallelized | ✅ PASS — default is `num_cpus::get()` (`config.rs:223-230`; `config.toml:56` sets 64) and it is used as the semaphore for parallel batch signature + UTXO verification (`node.rs:4011-4018`; `transaction.rs:2561`). |
| P3.1.2 | Batch transaction processing | `tx_batch_size=500`; blocks filled efficiently | ⚠️ PARTIAL — `tx_batch_size=500` is configured and validated (`config.rs:167,983-990`; `Protocol_Core/qanto-node/config.toml:27`) but no runtime consumer was found; block selection is capped by `MAX_TRANSACTIONS_PER_BLOCK=256` and live blocks carried ≤44 txs (`SCORECARD #13`). |
| P3.1.3 | Adaptive batching under load | `adaptive_batch_threshold` triggers larger batches when mempool is full | ❌ FAIL — `adaptive_batch_threshold` exists only in config + validation (`config.rs:168`; `config_validation.rs:334`); no runtime consumer exists, and the `elite_mempool.adaptive_batching` flag is never read (`elite_mempool.rs:219,278`). |
| P3.1.4 | GPU mining is optional | `use_gpu=false` by default; GPU acceleration available for miners | ⚠️ PARTIAL — default is false (`config.rs:276`; `config.toml:12`), but the GPU path is force-disabled (`effective_use_gpu = false`, `miner.rs:397-400`), so GPU acceleration is not actually available. |

### P3.2 Latency

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.2.1 | Target block time is 1s | `target_block_time=1000ms`; actual within ±20% | ⚠️ PARTIAL — default is 1000ms (`config.rs:273`); the latest release-binary baseline reports inter-block p50 = exactly 1s but mean 3.3s and p95 ≈15s from view-race/reorg recovery rounds (`SCORECARD #13`, 2026-10-18) — tail is outside ±20%. |
| P3.2.2 | API response time <100ms | 95th percentile for read endpoints | ⚠️ PARTIAL — no p95 read-endpoint benchmark exists; only live datapoints are 0.5ms API latency under mempool saturation (`SCORECARD #6`) and 10 transfers accepted in 0.11s (`SCORECARD #13`). |
| P3.2.3 | Mempool propagation <500ms | Transactions reach 90% of nodes within 500ms | ❓ NOT VERIFIED — no measurement of mempool propagation to 90% of nodes exists; the measured mine→add 1–6s figure (`SCORECARD #13`) is a different metric. |

### P3.3 Developer Experience

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.3.1 | JSON-RPC is available | `/rpc` endpoint on port 8081 | ✅ PASS — `POST /rpc` route + `jsonrpc_handler` (`node.rs:2650,5490`) with default `api_address = 127.0.0.1:8081` (`config.rs:263`). |
| P3.3.2 | GraphQL is available | GraphQL endpoint with schema introspection | ✅ PASS — `/graphql`, `/graphql/playground`, `/graphql/ws` routes (`graphql_server.rs:389-417`); the async-graphql schema is built without `disable_introspection` (`graphql_server.rs:380-390`), so introspection is available. |
| P3.3.3 | WebSocket subscriptions work | Block, mempool, and health subscriptions functional | ✅ PASS — subscription types blocks/transactions/network-health/analytics/alerts/economic/balances (`websocket_server.rs:62-75`) with broadcast wiring; live WS snapshot + 1s telemetry verified after the self-deadlock fix (`SCORECARD #19`). |
| P3.3.4 | Prometheus metrics are exposed | `/metrics/prometheus` endpoint with consensus, P2P, and mempool metrics | ✅ PASS — `/metrics` + `/metrics/prometheus` routes (`node.rs:2646-2647`) and `metrics_prometheus_handler` (`node.rs:6435-6438`) exporting the global registry. |
| P3.3.5 | Structured logging is configurable | Log level configurable via config; JSON format available | ⚠️ PARTIAL — log level is configurable via `config.logging.level` → `EnvFilter` with console + file layers (`start_node.rs:154-179`), but there is no JSON log-format option (only `fmt` layers); `Docs/TODO.md` §4.1 still lists log aggregation as Missing. |

---

## Verification Commands

```bash
# Build release binary
cargo build --release -p qanto-node

# Run all tests
cargo test --workspace

# Run clippy (zero warnings required)
cargo clippy --workspace -- -D warnings

# Check for floating-point in consensus code
grep -rn "f32\|f64" Protocol_Core/qanto-consensus-primitives/src/ || echo "PASS: no float in consensus"

# Check for SystemTime in consensus code
grep -rn "SystemTime\|Instant::now\|elapsed()" Protocol_Core/qanto-consensus-primitives/src/ || echo "PASS: no wall clock in consensus"

# Verify genesis supply
cargo run --bin qanto-node -- verify-genesis --config config.toml

# Run integration tests
cargo test --test '*' --workspace
```

> **Audit note (2026-11-02):** the `verify-genesis` subcommand in this block was not found in the current node binary (read-only audit); the genesis-supply equation is instead covered by the compile-time assertion in `qanto-node/src/lib.rs:164-168` and the manifest tests in `emission/genesis_allocation_manifest_v2.rs:239+`. The two grep checks above were re-run for this revision and return no matches for the consensus-primitives crate.

---

## Sign-off

| Role | Name | Date | Signature |
|------|------|------|-----------|
| Lead Engineer | | | |
| Security Auditor | | | |
| Operations Lead | | | |
| Product Owner | | | |

---

## Summary

| Status | Count | Rows |
|--------|-------|------|
| ✅ PASS | 23 | P0.1.2, P0.1.4, P0.2.1, P0.2.2, P0.2.3, P0.2.4, P0.2.6, P0.2.7, P0.3.3, P0.3.4, P0.3.5, P1.1.1, P1.1.3, P1.1.4, P1.2.1, P1.3.1, P2.1.4, P2.2.1, P3.1.1, P3.3.1, P3.3.2, P3.3.3, P3.3.4 |
| ⚠️ PARTIAL | 19 | P0.1.1, P0.1.3, P0.1.5, P0.2.5, P0.3.1, P0.3.2, P1.1.2, P1.1.5, P1.3.2, P1.3.4, P2.1.1, P2.1.2, P2.2.2, P2.2.3, P3.1.2, P3.1.4, P3.2.1, P3.2.2, P3.3.5 |
| ❌ FAIL | 7 | P1.1.6, P1.2.4, P1.3.3, P2.1.3, P2.1.5, P2.2.4, P3.1.3 |
| 🔒 DORMANT | 0 | — (no row in this template targets a sentinel-gated feature directly; see "How to read this checklist") |
| ❓ NOT VERIFIED | 3 | P1.2.2, P1.2.3, P3.2.3 |
| **Total** | **52** | |

| Priority | Rows | ✅ PASS | ⚠️ PARTIAL | ❌ FAIL | 🔒 DORMANT | ❓ NOT VERIFIED |
|----------|------|---------|------------|---------|------------|-----------------|
| P0 | 17 | 11 | 6 | 0 | 0 | 0 |
| P1 | 14 | 5 | 4 | 3 | 0 | 2 |
| P2 | 9 | 2 | 4 | 3 | 0 | 0 |
| P3 | 12 | 5 | 5 | 1 | 0 | 1 |

**Verdict:** not mainnet-ready as of this audit. The safety core (determinism, supply conservation, PQ signature ordering, fork choice, block-size cap) is well evidenced; the blockers that remain are economic-security/liveness mechanics (difficulty retarget not wired, no P2P connection cap, unbounded WAL/storage growth, no key rotation, no mining-cost/MEV analysis) and unproven performance/latency envelopes. This is consistent with the SCORECARD's current verdict of **Private Testnet Ready** (96/100), not mainnet.

---

## Genuine remaining gaps

Only the ❌ / ❓ / ⚠️ items are listed; ✅ PASS rows are not repeated.

1. **Live issuance is not the sealed V2 schedule** (P0.1.1/P0.1.3/P0.1.5): the block reward is a flat 100-QAN SAGA subsidy + fees with an f64-governed ceiling; `EmissionV2` is implemented and cap-exact-tested but is never constructed in production, so no live monotonic-decreasing issuance or live remaining-supply cap check exists. The checklist's "210,000,000 QAN" criterion is stale (cap is 21B QAN).
2. **Timestamp rule incomplete** (P0.2.5): only a ±600s future window + parent monotonicity are enforced; the median-time-past-11 rule is a parameter that is never applied in the accept path, and the 2h bound is not used.
3. **Floats and wall clock remain in the live reward/validation path** (P0.3.1/P0.3.2): `base_block_subsidy` is f64 in a state-transition input and the future-timestamp check uses `SystemTime::now` (bounded).
4. **No 10k tx/s evidence** (P1.1.2): benches exist but no artifact/CI gate; live admission ≈236 tx/s, confirmed 5–11 tx/s.
5. **No API timeout ceiling and no P2P connection limit** (P1.1.5/P1.1.6): no global/per-endpoint 30s cap; no libp2p connection cap (only a 128-entry static peer-list bound).
6. **Economics unanalysed** (P1.2.2/P1.2.3): no mining-cost model and no MEV-aware ordering/compensation.
7. **Difficulty retarget is dead code in production** (P1.2.4): ±25% damped retarget exists but is never invoked; live difficulty is the genesis constant and the retarget target constant is 600s.
8. **Key handling gaps** (P1.3.2/P1.3.4): P2P identity key is plaintext on disk; HMAC secret is a mandatory env var; no HSM/KMS.
9. **No validator key rotation** (P1.3.3): only an experimental module; the documented `qanto-cli validator rotate-key` command does not exist.
10. **Pruning/snapshot incomplete** (P2.1.1/P2.1.2): pruning is DB compaction only (no UTXO/historical pruning or archival mode); authenticated snapshot sync is disabled and peer UTXOs are discarded.
11. **Unbounded storage and WAL** (P2.1.3/P2.1.5): 11GB at 37k blocks with 100+GB/year guidance, and an append-only WAL that is never truncated.
12. **Network scalability unproven** (P2.2.2/P2.2.3/P2.2.4): no 100-peer or sub-second propagation benchmark (3-node mine→add 1–6s), discovery requires seeded peers (no mDNS/Identify/PX), and there is no bandwidth limiter.
13. **Throughput knobs not wired** (P3.1.2/P3.1.3/P3.1.4): `tx_batch_size`/`adaptive_batch_threshold` have no runtime consumer; GPU path is force-disabled.
14. **Latency envelopes unproven** (P3.2.1/P3.2.2/P3.2.3): block-time mean 3.3s / p95 ≈15s vs 1s ±20%, no p95 API benchmark, no mempool-propagation measurement.
15. **No JSON structured logging** (P3.3.5): level is configurable but only text `fmt` layers are available.
16. **Shipped default genesis sample is stale** (release hygiene; local tooling fixed 2026-11-02): `config/genesis.json`'s ML-DSA public key is truncated (986 bytes, not 1952) and two allocations share one address, so a node using that file fails validation. `Scripts/run_local_testnet.sh` now generates a valid V2 document per run, the first-run bootstrap regenerates when the document is invalid or bound to another wallet, and `TROUBLESHOOTING.md` documents the rules — but the committed sample still needs regeneration or removal per deployment.

---

## References

- `ARCHITECTURE.md` — Full protocol architecture
- `AUDIT_FINAL_REPORT.md` — A-Z engineering audit (2026-09-04)
- `AUDIT_LEDGER.md` — Audit findings ledger
- `AUDIT_DONT_ATTACK_SURFACE.md` — Attack surface analysis
- `Docs/SCORECARD.md` — Evidence-based readiness assessment used as the live/verification source for this revision
- `Docs/TODO.md` — Open remediation tracker (operational/economics items)
- `DevOps/docker/README.md` — Docker deployment guide
- `DevOps/docker/config/config.toml` — Reference configuration
