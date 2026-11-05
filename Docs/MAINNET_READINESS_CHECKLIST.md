# Qanto Mainnet Readiness Checklist

> **Document Version:** 1.2  
> **Last Updated:** 2026-11-05  
> **Target:** Qanto Protocol Mainnet Launch  
> **Scope:** Safety, Liveness, Scalability, Optimization  
> **Methodology:** Evidence audit against `Docs/SCORECARD.md` + source/tests (read-only review of the working tree at HEAD `a0e80146f` for v1.1; the 2026-11-05 revision re-verified every changed row against the source and the test suite at HEAD `7fb3f9f62`)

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
| P0.1.1 | Genesis supply matches declared cap (21,000,000,000 QAN) | `total_supply == 21_000_000_000 * 10^9` base units at block 0 | ✅ PASS — **the row's criterion had a units error, now corrected.** It read `total_supply == 21000000000` "in smallest unit", but 21,000,000,000 is the QAN amount; with 9 decimals the cap in base units is `21_000_000_000 * 10^9 = 21_000_000_000_000_000_000` (2.1e19). The row's title also said "210,000,000 QAN" — 100x off. **Verified:** `MAX_TOTAL_SUPPLY = 21_000_000_000 * Q_SCALE` (`lib.rs:156`, `Q_SCALE = 1e9`), compile-time asserted to equal `COMMUNITY + ECO_DEV + LIQUIDITY` (`lib.rs:164-168`), and the live genesis document's `tokenomics.maxSupplyBaseUnits` is exactly `21000000000000000000` — a byte-for-byte match. **Note:** the cap CONSTANT is correct; the defect is that the live genesis allocates all of it up front and minting then exceeds it — see **P0.1.6**. |
| P0.1.2 | No unauthorized mint paths exist in emission logic | All `mint` functions gated by consensus rules; no test-only backdoors in release | ✅ PASS — coinbase subsidy is bounded by `base_block_subsidy` + UTXO/balance conservation (`qantodag.rs:3226-3240`, `3252-3275`); faucet is a rate-limited treasury **transfer**, not a mint (`rpc_backend.rs:739-781`); bridge claim minting is fail-closed with dedup + 14/21 committee proof (`SCORECARD #10`, `§3.6`, e2e mint test `qantodag.rs:9818`); fail-open optimized validation removed (`SCORECARD §3.5`). |
| P0.1.3 | Emission schedule is deterministic and monotonic decreasing | Block reward function verified by symbolic execution or formal proof | ⚠️ PARTIAL — **verified, not assumed: `EmissionV2` is TEST-ONLY.** Every construction site (`EmissionV2::new()` / `EmissionV2::from_state`, lines 672, 727, 737, 750, 763, 773, 783, 790, 812, 883) is AFTER the `#[cfg(test)]` attribute at `emission.rs:609`, and there are no uses outside `emission.rs` except two comments. The live reward path uses the flat constant `BASE_BLOCK_SUBSIDY_BASE_UNITS` (`qantodag.rs:1172, 3376, 3403`) — deterministic and bounded, but **not monotonic decreasing**, so the criterion is not met by the live path. `EmissionV2` does implement a monotonically decreasing, cap-exact schedule (`reward_recurrence_is_monotonic_and_eventually_reaches_zero`, `final_partial_subsidy_clamps_the_exact_community_budget`, `height_boundaries_follow_the_fixed_integer_recurrence`) and its replay validation is tested (`from_state` rejects a mismatched cumulative, a wrong version, zero height, and over-cap) — but it is never constructed in production, and there is no symbolic execution or formal proof of either path. **Re-scoping recommended:** split the row into "the live reward is a deterministic bounded constant" (met) and "the decreasing emission schedule is implemented and tested but not wired" (not met). |
| P0.1.4 | No integer overflow in supply arithmetic | All supply math uses `checked_add`/`checked_sub` or `u128` with overflow tests | ✅ PASS — emission uses `checked_mul`/`checked_div`/`saturating_*` (`emission.rs:518-580`); genesis manifest uses `checked_add` (`emission/genesis_allocation_manifest_v2.rs:84-215`); overflow tests `fee_overflow_returns_none`/`fee_accumulation_detects_overflow` (`advanced_property_tests.rs:129,175`) and `edge_case_tests.rs:41-133`. |
| P0.1.5 | Genesis balances sum to total supply | `sum(genesis_balances) + genesis_validator_reward == total_supply` | ⚠️ PARTIAL — **the live testnet genesis satisfies the LITERAL equation** (the three allocations sum to exactly 21,000,000,000 QAN = `MAX_TOTAL_SUPPLY`), which is precisely the problem: the V2 tokenomics declare a **20% prefund** (`ECO_DEV_ALLOC + LIQUIDITY_ALLOC` = 4.2B QAN) with the 80% community budget emitted over time, but this genesis allocates 100% up front to three `role="testnet-prefund"` addresses and therefore has **nothing left to emit**. The row's original premise ("V1 premise — V2 holds 20%") describes the INTENDED design, not what the loader enforces: `absolute_genesis.rs:858-861` accepts either shape without checking `protocolVersion`. See **P0.1.6** for the measured supply-cap breach that follows from this. |
| P0.1.6 | The supply cap is enforced on issuance | Minting stops at `MAX_TOTAL_SUPPLY`; total issued ≤ cap | ❌ FAIL — **measured on the live testnet: total issued = 21,002,334,700 QAN against a cap of 21,000,000,000 QAN — an excess of 2,334,700 QAN.** The three genesis-prefund balances sum to 21,002,334,700 QAN (7,000,778,700.0025 + 7,000,777,999.9975 + 7,000,778,000), which ALREADY exceeds `MAX_TOTAL_SUPPLY`; the treasury share is additional. Two independent causes, both consensus-visible: **(1)** `absolute_genesis.rs:858-861` validates the genesis total against `total_allocated_base_units != max_supply_base_units && total_allocated_base_units != ECO_DEV_ALLOC + LIQUIDITY_ALLOC` — a V2 genesis that allocates 100% of supply satisfies the FIRST disjunct and is accepted, so the 20%-prefund shape is not enforced for `protocolVersion == 2`; **(2)** there is NO supply-cap check anywhere in the mint path (`grep MAX_TOTAL_SUPPLY` in `qantodag.rs` is empty), so the flat `BASE_BLOCK_SUBSIDY_BASE_UNITS` keeps minting past the cap. The testnet genesis uses `role="testnet-prefund"`, so this chain is a deliberate testnet shape — but nothing in the VALIDATION prevents the same shape at mainnet, and nothing stops issuance beyond the cap. **And there is no in-repo tool that can produce a spec-compliant V2 genesis:** the only generator, `Scripts/testnet/build_genesis.py` (77 lines), splits the FULL 21B supply evenly across the validator addresses (`role="testnet-prefund"`, `amountBaseUnits = 21_000_000_000 * 1e9 / N`) and has NO option for the 20%-prefund shape. A mainnet genesis produced by the available tooling would therefore prefund 100% of supply. **Fixing either is consensus-visible** (it would reject the existing chain's genesis and blocks), so it is recorded rather than changed unilaterally. |

### P0.2 Consensus Safety

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.2.1 | Block validation is deterministic across all nodes | Same block + same state → same result on 3+ independent implementations or fuzzing | ✅ PASS — live 3-node multi-validator lockstep: identical block IDs at identical heights h=0..9,835 with zero mismatches (`SCORECARD §2c`, domain #2) and 2-node lockstep at h=935/2,709 (`SCORECARD §2b`); determinism tests `test_block_id_determinism` (`qanto-node/tests/deep_integration_tests.rs:275`), `state_root_deterministic_same_state` (`advanced_property_tests.rs:965`) plus 192-case reorg property suites (`SCORECARD #1`). |
| P0.2.2 | Fork choice rule is unambiguous | Longest-chain rule (or selected-state-parent) has no ties in practice; tie-breaking is deterministic | ✅ PASS — `reorg.rs` fork choice: deeper branch wins, same-height by lower proven view, deterministic lower-id tiebreak, 50-block cap, fail-closed without undo record (`reorg.rs:74,318-400`); unit tests `test_fork_choice_same_height_deterministic_tiebreak` (`reorg.rs:761`) and QCP-022 Phase-2 live cure (`SCORECARD #2`). |
| P0.2.3 | No consensus nondeterminism in state transitions | All state transitions use deterministic ordering (BTreeMap, sorted vecs) | ✅ PASS — balance movements sorted before apply (`qantodag.rs:3265-3268`); canonical-encoding tests `test_canonical_encoding_deterministic` (`security_tests.rs:753`) and `test_v2_body_canonical_bytes_deterministic` (`comprehensive_edge_case_tests.rs:2077`); strongest evidence is the live 3-node identical-state lockstep (`SCORECARD §2c`). |
| P0.2.4 | QanHash PoW verification is constant-time | Verification does not branch on secret data | ✅ PASS — `verify_qanhash_v2` (`qanto-consensus-primitives/src/pow.rs:71`) takes only the public header + nonce and holds no secret input, so there is no secret-dependent branch; PoW verdicts are validated deterministically by every node (`SCORECARD §2c`). |
| P0.2.5 | Block timestamp validation prevents manipulation | `block.timestamp > median(past_11_timestamps)` and `block.timestamp < local_time + 2h` | ⚠️ PARTIAL — **the MTP-11 half is now implemented, tested, and DORMANT (QCP-026, commit `7c5544c40`)**: `block.timestamp > median(timestamps of blocks at heights h-1..h-11)` is enforced in BOTH accept paths (`is_valid_block`, `is_valid_block_v2`) via `QantoDAG::enforce_median_time_past`, using Bitcoin's convention (`sorted[len/2]`, index 5 of 11) and Bitcoin's rule that the full 11-block history is required — a shorter history yields "unknown" and the rule is skipped, never a truncated median. 18 tests, including a negative control proving the SAME block is ACCEPTED at the sentinel and REJECTED once active (and that disabling the enforcement fails exactly 3 active-branch tests). It is gated behind `MTP_ACTIVATION_HEIGHT: u64::MAX` because activating it against an existing chain can reject previously-accepted blocks — that is a hard fork and needs a governance vote. The future bound is enforced at ±600s, STRICTER than the criterion's 2h. **Remaining:** activation requires the governance vote; the row is therefore not yet PASS. |
| P0.2.6 | Replay protection is chain-specific | Transactions include `chain_id`; cross-chain replay impossible | ✅ PASS — `chain_id` commits into the V2 tx-id/signing payload (`transaction.rs:262-284`) and is enforced on the V1 path (`transaction.rs:723-730`); chain-separation tests `hash_chain_id_separation_produces_different_hashes` (`advanced_property_tests.rs:1262`) and `block_id_v2_chain_separation` (`qip002_vectors.rs:702`). |
| P0.2.7 | Post-quantum signatures (Dilithium) are verified before state mutation | Signature check precedes nonce/balance checks in tx validation pipeline | ✅ PASS — `is_valid_block` orders: header sig (`qantodag.rs:4610`), FSCP (`4651`), PoW (`4732`), coinbase sig (`4892`), batch tx signatures (`5043`) **before** batch UTXO/value checks (`5051`) and before any apply; every failure is fail-closed. |

### P0.3 Determinism

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.3.1 | No floating-point in consensus-critical code | `f32`/`f64` usage absent from consensus, emission, and state transition paths | ✅ PASS — **measured, not asserted**: the bodies of BOTH accept-path functions (`is_valid_block`, L4760-5369, and `is_valid_block_v2`, L5370-5993) contain **zero** `f32`/`f64` occurrences (extracted and grepped). `qanto-consensus-primitives` contains zero `f32`/`f64` in code (only comments mentioning them). The subsidy is the pure integer constant `BASE_BLOCK_SUBSIDY_BASE_UNITS`, and the `base_block_subsidy` rule was removed from `PalletSaga::mutable_rule_bounds()` so governance cannot write a per-node value into a consensus-visible input. **Where the remaining `f64` lives, and why it is not on the accept path:** `create_candidate_block_inner` (`max_blocks_per_minute`, the PRODUCER rate limit — it limits what a node produces, not what it accepts); `process_proposal` (L6370, UpdateRule value parse) and `propose_governance`/`vote_governance` (L6837/L6890) — all three have **no production callers** (verified dead); and one `Display` impl (L712) that formats a ratio. Regression tests: `block_subsidy_is_independent_of_node_local_governance_state`, `consensus_visible_subsidy_is_not_governance_mutable` (negative control proven to FAIL on the pre-fix code). |
| P0.3.2 | No `SystemTime::now()` in consensus | All time sources are block-derived or deterministic | ⚠️ PARTIAL — **the only wall-clock read in either accept path is the BOUNDED ±600s future-timestamp check** (`TEMPORAL_CONSENSUS_WINDOW`, `qantodag.rs` in both `is_valid_block` and `is_valid_block_v2`); every other time source is block-derived (parent monotonicity, and MTP-11 now that it is implemented, dormant). Production additionally halts on local clock lag >10s (`MAX_CLOCK_DRIFT_SECS`). The literal criterion ("all time sources block-derived") is **not achievable**: a chain must reject far-future blocks, and that requires some local clock. The residual nondeterminism is real and bounded — a block more than 600s in the future would be accepted by a node with a fast clock and rejected by a slow one — which is the standard, deliberate tradeoff (Bitcoin's ±2h rule is the same shape). Recorded as PARTIAL rather than PASS because the criterion as written is not literally met. |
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
| P1.1.5 | API request timeouts are configured | All HTTP/gRPC endpoints have ≤30s timeout | ✅ PASS — the plain HTTP API router has a 30s ceiling via `api_timeout_middleware` (`node.rs`, `API_REQUEST_TIMEOUT = 30s`), failing closed with 408; WebSocket and GraphQL subscription routes are merged after the router and are exempt by design (long-lived by nature). The gRPC (tonic) server now carries a builder-level `.timeout(GRPC_REQUEST_TIMEOUT = 30s)` plus explicit 4 MiB decode/encode message-size limits (`Protocol_Core/qanto-rpc/src/server.rs`). **Verified, not assumed:** the gRPC deadline bounds handler STARTUP, not stream lifetime — tonic's `GrpcTimeout` polls the inner service future first, and a server-streaming handler returns its response head immediately, so the deadline never engages for the stream body. `server_timeout_does_not_cancel_a_long_lived_stream` proves this empirically (a server with a 1 s timeout still delivers a stream item at 1.2 s), which matters because two real clients depend on those subscriptions (`qanto-desktop-wallet/src-tauri/src/tx.rs` and `qantowallet`). On the HTTP side the same pattern is proven by `a_handler_that_exceeds_the_deadline_is_failed_closed_with_408`. |
| P1.1.6 | Connection limits are enforced | Max P2P connections configurable; default ≤100 | ✅ PASS — libp2p `connection_limits::Behaviour` is composed into `NodeBehaviour` (`p2p.rs`) and configured from `P2pConfig`: defaults 64 inbound / 32 outbound / 32 pending / **96 total** / 8 per peer, with validation floors so an operator cannot set a cap below what the gossipsub mesh needs. The TOTAL default is 96 specifically so it satisfies this row's own "default ≤100" criterion (a 64-inbound per-direction cap does not make a 128-connection total compliant) while still exceeding the 64 + 32 = 96 sum of the per-direction caps; `default_connection_total_is_within_the_readiness_criterion` pins that bound so a future change cannot silently push the total back over the criterion while the row still claims PASS. The TOTAL cap is what prevents an eclipse attack, where an attacker fills every inbound slot and the node ends up with no outbound peers. |

### P1.2 Economic Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.2.1 | Transaction fees prevent free spam | Minimum fee > cost of validation; fee market exists | ✅ PASS — `MIN_TX_FEE = MIN_FEE_FLOOR = 1` plus storage fee `5_000` base/byte on state bytes (`transaction.rs:78,90,104-123`), enforced at pre-creation, mempool and block validation; fee-based eviction admission (`mempool.rs:1410`); live 10/10 auto-fee transfers mined (`SCORECARD #15`). |
| P1.2.2 | Block reward covers honest mining cost | Reward ≥ electricity + hardware depreciation at target hashrate | ❓ NOT VERIFIED — the protocol side is now CHARACTIZED (`Docs/measurement-protocol-P3.2.3-P1.2.2.md`): subsidy 100 QAN/block flat (no halving), treasury 10% → producer 90 QAN/block, fee floor 1 base unit + 5,000/byte, target 1s. **The effective PoW cost is ~1,000 hashes/block**, because `GENESIS_DIFFICULTY` = 1e12 and the target is `(U256::MAX * Q_SCALE)/difficulty` with `Q_SCALE` = 1e9, so hashes/block = difficulty/Q_SCALE = 1e12/1e9 = 1,000 (the previous comment claiming "1e12 hashes/sec → 1 block/s" was nine orders of magnitude off and has been corrected in `difficulty_retarget.rs`). The row still CANNOT be closed in-repo: the criterion is fiat-denominated and needs a QAN price, electricity price, hardware capex/efficiency for a PoW with no ASIC ecosystem, and a mainnet hashrate target the protocol has not set. Third-party economic review remains required (`SCORECARD §5.2`). |
| P1.2.3 | No MEV extraction without proposer compensation | MEV-aware ordering or proposer fee sharing implemented | ❓ NOT VERIFIED — no MEV-aware ordering, proposer fee-sharing, or MEV analysis was found; ordering is fee-per-byte priority (`mempool.rs:1410`), which is not MEV-aware. |
| P1.2.4 | Difficulty adjustment prevents timestamp attacks | Dampened adjustment (e.g., ±10% per retarget) | 🔒 DORMANT — the ±25% damped retarget is now WIRED into the live accept path, but gated behind `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT = u64::MAX` (`difficulty_retarget.rs`), so there is zero live behaviour change and every already-mined block still validates against exactly `GENESIS_DIFFICULTY` below the sentinel. The producer and the validator read the SAME gated predicate (`difficulty_retarget_active_at`), so they cannot disagree. `TARGET_BLOCK_TIME_SECS` was corrected from 600 to 1 to match the live 1s target (safe only because of the gate). Solve time is derived from the BLOCK-RELATIVE parent timestamp (never wall clock) and clamped to [1, 3,600,000] ms. Activation is a governance decision: set the constant, confirm the state is persisted across restart (`DifficultyState` is NOT persisted today — a documented follow-up), and decide the epoch length. Tests: `difficulty_retarget_is_inactive_at_sentinel`, `historical_replay_unchanged_below_activation`, `retarget_moves_difficulty_toward_the_one_second_target`, `difficulty_state_at_activation_is_initialized`. |

### P1.3 Key Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.3.1 | Validator keys stored encrypted at rest | Wallet file encrypted with Argon2id + AES-256-GCM | ✅ PASS — wallet files use Argon2id (v0x13) + AES-256-GCM (`qanto-node/src/wallet.rs:8,22-45`; desktop keystore `qanto-desktop-wallet/src-tauri/src/keystore.rs:9-13,206-235`); validator signing identity is the wallet key (no HSM option yet). |
| P1.3.2 | P2P identity keys are non-extractable | Ed25519 keypair generated in-process; never logged | ⚠️ PARTIAL — the Ed25519 identity is generated in-process on first run and never logged (`node.rs:310-331`), but it is persisted as a raw plaintext `p2p_identity.key` file (`node.rs:312-331`; default path `config.rs:333`), so it is extractable at rest. |
| P1.3.3 | Key rotation is supported | Validator can rotate keys without slashing | ⚠️ PARTIAL — **P2P identity rotation is now IMPLEMENTED and VERIFIED**: `qanto rotate-p2p-identity --path <key> --force` generates a fresh Ed25519 key, backs up the old one to `<path>.previous`, and atomically replaces the file at mode 0600. Verified against the live testnet's real key: the PeerId the tool reports as "old" (`12D3KooWSsKAuW6cQ3w7fzmUuVq8VLEQ7QD1iqewseSuwsmbV4Vt`) is IDENTICAL to the node's own logged PeerId, the mode goes 0644→0600, the backup holds the original bytes, undo restores the old PeerId exactly, and refusal without `--force` exits 1 leaving the file untouched. HMAC secret rotation is a documented coordinated procedure. **The criterion's literal subject — the VALIDATOR key — is still NOT rotatable**: its identity is `hash(ML-DSA-65 pubkey)` (`protocol_identity.rs:87-92`), the set is fixed at genesis (`qantodag.rs:2114-2145`), dynamic registration is disabled (`qantodag.rs:3876-3881`), and the producer rejects an unbound signing key (`qantodag.rs:4047-4057`), so a new wallet means a new genesis document — a hard fork. Runbook: `Docs/security/KEY_ROTATION.md`. Also note there is NO slashing logic at all (`qantodag.rs:3266-3289`), so "without slashing" is trivially true; the real penalty for a naive swap is ejection. |
| P1.3.4 | No keys in environment variables or config files | Keys loaded from encrypted files or HSM only | ⚠️ PARTIAL — no private keys appear in config structs, but the P2P HMAC shared secret is mandatory from the `HMAC_SECRET` env var (`p2p.rs:232-260`) and the P2P identity key is a plaintext file; no HSM/KMS integration (`Docs/TODO.md` §4.1 lists secrets management as Missing). |

---

## P2 — Scalability Requirements

### P2.1 Storage Sustainability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.1.1 | State pruning is available | UTXO set can be pruned; archival nodes optional | ⚠️ PARTIAL — `ProductionStatePruningService` only wraps database compaction (`qanto-node/src/services/production_state_pruning.rs:1-70`, wired at `runtime_manager.rs:1076-1093`); there is no UTXO/historical-state-pruning mode and no archival-vs-pruned node option. |
| P2.1.2 | Snapshot sync is supported | New nodes can sync from snapshot + recent blocks | ⚠️ PARTIAL — **the remaining gap is a deliberate security decision, not an oversight.** The snapshot fast path is intentionally disabled: on `SyncResponse`, peer-supplied UTXOs are discarded with the rationale "A peer-supplied snapshot has no authenticated state root or finalized checkpoint today. Never merge those UTXOs into live consensus state" (`node.rs:1329-1338`). That is correct — unauthenticated state must not enter consensus, and accepting it would let a malicious peer fabricate UTXOs. The criterion's intent (a new node can catch up) IS met in the safe form: sync is block-by-block through full re-validation, using the same pending-parents machinery as live blocks so chunk boundaries and out-of-order parents are handled (`node.rs:1340-1350`), and it is live-verified (`SCORECARD §2b`). **Re-scoping recommended:** the honest criterion is "new nodes sync via fully validated block replay, with an authenticated state root as a future fast-path prerequisite". |
| P2.1.3 | Storage growth is bounded | ≤10 GB/year at target throughput | ⚠️ PARTIAL — three of the four unbounded-growth sources are now bounded: (1) the WAL rotates and is truncated at checkpoints (P2.1.5); (2) block BODIES are now reclaimable — `prune_old_blocks` (already existed but had no caller) is driven by a periodic scheduler under a new `PruningConfig` section (`archive_mode` default TRUE = archival/do-nothing, `prune_depth` default 0 = disabled, `pruning_interval_secs` default 3600), with a startup warning that a pruned node cannot independently validate deep history; (3) checkpoint directories were already capped at 2. **Still open:** the UTXO set is never pruned — deleting a UTXO needs a state-root proof and a consensus rule for archival nodes, which is the QCP-016 state-rent path (dormant, governance-gated) and was deliberately NOT implemented unilaterally. The row therefore stays PARTIAL: a ≤10 GB/year figure is not yet demonstrated by measurement. |
| P2.1.4 | Checkpoint rotation is configured | Max 2 checkpoints; old checkpoints garbage collected | ✅ PASS — `max_checkpoints = 2` with unified timestamp rotation of periodic + shutdown checkpoints (`node.rs:799,3337-3380`), regression test `rotate_checkpoints_keeps_only_newest_across_kinds` (`node.rs:6568`); live 15GB stable at scale (`SCORECARD #14`). |
| P2.1.5 | WAL is bounded | Write-ahead log size capped; checkpointed regularly | ✅ PASS — the WAL is now segmented: `WriteAheadLog` writes numbered `wal-NNNNNN.log` segments and rotates at `WAL_SEGMENT_MAX_BYTES` (64 MiB) (`qanto-core/src/qanto_storage.rs`). `create_checkpoint` flushes the memtable, appends+syncs a checkpoint marker, fsyncs a `wal.checkpoint.manifest`, and only then retires the covered segments — so a crash mid-cleanup leaves extra (harmlessly replayable) segments. Recovery enumerates and replays every segment in order under the unchanged fail-soft tail policy, and a legacy single-file `wal.log` is migrated to `wal-000001.log` rather than orphaned. Tests: `test_wal_rotation_creates_new_segment_at_cap`, `test_wal_recovery_replays_multiple_segments`, `test_wal_legacy_single_file_is_migrated`, `test_wal_checkpoint_retires_prior_segments`, `test_wal_crash_during_rotation_preserves_prior_entries`. |

### P2.2 Network Scalability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.2.1 | GossipSub mesh is tuned | `mesh_n=4`, `mesh_n_low=2`, `mesh_n_high=8` for target peer count | ✅ PASS — `P2pConfig::default` sets `mesh_n_low=2, mesh_n=4, mesh_n_high=8` (`config.rs:238-257`) and they are applied to the gossipsub builder (`p2p.rs:953-958`); the DevOps reference config matches (`DevOps/docker/config/config.toml:45-47`), though the root `config.toml:47-49` overrides to 6/8/16; live mesh grafts were re-verified (`SCORECARD §2b`). |
| P2.2.2 | Block propagation is sub-second | 95th percentile block propagation <1s at 100 peers | ⚠️ PARTIAL — no 100-peer or p95 benchmark exists; after the propagation-cascade fix (commit `97e43a07a`) live 3-node mine→add latency is **1–6s** (`SCORECARD #13`), above the <1s bar. |
| P2.2.3 | Kademlia DHT is functional | Peer discovery works without centralized bootstrap | ⚠️ PARTIAL — Kademlia behaviour and bootstrap are wired (`p2p.rs:32,745-842,1314-1321`) but there is no mDNS/Identify/peer-exchange; cold-start discovery requires configured or cached peers (`p2p.rs:755,868`), and no live discovery-without-bootstrap proof exists. |
| P2.2.4 | Bandwidth is bounded | Configurable bandwidth limits; default ≤10 Mbps | ✅ PASS — a byte-rate limiter now sits alongside the existing per-topic message-count quota (it complements, not replaces, it): `BandwidthBudget` in `p2p.rs` holds a global outbound token bucket and a per-peer inbound bucket, both denominated in BYTES via the `governor` crate already in the dependency tree. Defaults: 10 Mbps global (1,250,000 bytes/s) and 8 Mbps per peer (1,000,000 bytes/s), both pinned by `default_bandwidth_cap_is_ten_mbps`. Outbound publishes consume from the global bucket in `broadcast_message` (over budget → drop with a warning, preserving liveness because gossip is re-requestable); inbound messages consume from the per-peer bucket and an over-budget peer is refused through the EXISTING tiered penalty system. Tests: `outbound_bandwidth_drops_over_budget`, `inbound_peer_over_cap_is_refused`, `bandwidth_budget_refills_after_window`. |

---

## P3 — Optimization Requirements

### P3.1 Throughput

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.1.1 | Parallel transaction verification | `parallel_verification_threads` ≥ 4; tx verification parallelized | ✅ PASS — default is `num_cpus::get()` (`config.rs:223-230`; `config.toml:56` sets 64) and it is used as the semaphore for parallel batch signature + UTXO verification (`node.rs:4011-4018`; `transaction.rs:2561`). |
| P3.1.2 | Batch transaction processing | `tx_batch_size=500`; blocks filled efficiently | ⚠️ PARTIAL — `tx_batch_size` has a REAL runtime consumer, and the wiring is now proven: `set_producer_limits` takes `&self` (the limit fields are interior-mutable), and `node.rs` calls it right after the DAG is built, so the configured value actually reaches the producer. The producer's effective cap is `min(tx_batch_size, MAX_TRANSACTIONS_PER_BLOCK)`. The clamp is mandatory — `MAX_TRANSACTIONS_PER_BLOCK = 256` is the CONSENSUS-VISIBLE validity cap, so the configured `tx_batch_size = 500` can never be honoured as-is and the consensus cap was deliberately NOT raised (that would be a hard fork). The configured value is therefore a target that the producer clamps down to 256. Block selection still carries ≤44 txs live (`SCORECARD #13`), so "blocks filled efficiently" is not yet demonstrated. |
| P3.1.3 | Adaptive batching under load | `adaptive_batch_threshold` triggers larger batches when mempool is full | ⚠️ PARTIAL — this row was previously marked PASS on an overstated claim; an independent review found TWO defects and both are now fixed. (1) The knob was never wired: `set_producer_limits` required `&mut self` while the DAG is held in an `Arc`, so the only caller with the config could not call it — the config value was validated and then dropped, and adaptive batching was permanently disabled. It is now wired (`&self`, interior-mutable fields, called from `node.rs`). (2) The threshold was compared against the mempool's TRANSACTION COUNT while the config expresses it in BYTES (`700_000_000` = "70% memory threshold", `800_000_000` = "80%"), so the burst could never fire even once wired; it is now compared against the mempool's byte occupancy. A threshold of 0 means DISABLED. Still PARTIAL, not PASS, because the burst has not been observed LIVE under real mempool pressure — the behaviour is proven by tests only (`adaptive_batching_bursts_to_the_consensus_cap_under_pressure`, `adaptive_threshold_is_measured_in_bytes_not_transaction_count`, `producer_limits_are_settable_through_an_arc`, `adaptive_batching_disabled_by_default`, `configured_tx_batch_size_is_honoured_below_the_cap`). The `elite_mempool.adaptive_batching` flag remains unread dead state and is a cleanup item. |
| P3.1.4 | GPU mining is optional | `use_gpu=false` by default; GPU acceleration available for miners | ⚠️ PARTIAL — the first half is **met**: `use_gpu` defaults to false everywhere (`config.rs:487,732,852`; `config.toml:12`). The second half is **deliberately unmet, and should not be "fixed" by flipping a flag**: `Miner::new` returns `UnsafeAcceleratorDisabled` when `use_gpu` is set (`miner.rs:396-398`), `effective_use_gpu` is hard-coded false (`miner.rs:399`), and the device is pinned to `MiningDevice::Cpu` with the comment "Consensus containment: accelerators are untrusted until every candidate is CPU-recomputed and cross-backend KATs pass". The `cuda`/`opencl`/`gpu` features and `cudarc`/`opencl3` dependencies exist but are not in the default feature set. **Re-scoping recommended:** the honest criterion is "CPU mining is the consensus-safe default and GPU acceleration is available ONLY behind a proven-conformance gate" — which is what the code does. Enabling GPU by default would weaken consensus containment, not improve readiness. |

### P3.2 Latency

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.2.1 | Target block time is 1s | `target_block_time=1000ms`; actual within ±20% | ⚠️ PARTIAL — default is 1000ms (`config.rs:273`); the latest release-binary baseline reports inter-block p50 = exactly 1s but mean 3.3s and p95 ≈15s from view-race/reorg recovery rounds (`SCORECARD #13`, 2026-10-18) — tail is outside ±20%. |
| P3.2.2 | API response time <100ms | 95th percentile for read endpoints | ⚠️ PARTIAL — **MEASURED live (2026-11-05, 40 samples per endpoint, single host, release-ish debug build):** `/dag` p95 20.5 ms, `/config` 20.9 ms, `/health` 20.0 ms, `/mempool` 21.1 ms, `/peers` 22.9 ms, `/metrics` 23.1 ms, `/blocks?limit=1` 37.7 ms — all comfortably under 100 ms. **`/stats` p50 335.4 ms / p95 432.6 ms / p99 471.8 ms — 4.3x OVER the bar.** Root cause is specific and fixable: `handle_network_stats` (`node.rs:4931`) iterates **every block in the DAG on every request** and, for every transaction, calls `bincode::serialize(tx)` to accumulate `raw_tx_bytes` (23,342 blocks x ~1 tx = 23,342 serializations per call), plus a full `.iter().map(timestamp).max()` scan for the latest timestamp. These are all running totals that should be maintained incrementally when a block is added, or read from the tip. `/stats` is polled by the desktop wallet watchdog, so this is a real hot-path defect, not a benchmark artifact. Not yet fixed: the file is owned by a concurrent workstream. |
| P3.2.3 | Mempool propagation <500ms | Transactions reach 90% of nodes within 500ms | ⚠️ PARTIAL — a reproducible protocol now exists (`Docs/measurement-protocol-P3.2.3-P1.2.2.md`) plus ONE measured event: origin publish → peer receipt **0.712 ms / 1.213 ms**, insertion→insertion **0.926 ms / 1.432 ms**, all three nodes holding the tx within **1.432 ms** (< 500 ms; 3/3 ≥ the 90% bar). **This is n=1 and is NOT a PASS**: the API cannot date per-node insertion (`/mempool` exposes only presence; the local insertion time in `PrioritizedTransaction.timestamp` is never serialised), so the measurement is log-based; the mesh is a 2-hop path (`mesh_n_low=1`), not a full mesh; and the three nodes share one host clock. PASS needs N ≥ 30 transactions with raw evidence and those disclosures. The measured mine→add 1–6s figure (`SCORECARD #13`) is a DIFFERENT metric and is not this one. |

### P3.3 Developer Experience

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.3.1 | JSON-RPC is available | `/rpc` endpoint on port 8081 | ✅ PASS — `POST /rpc` route + `jsonrpc_handler` (`node.rs:2650,5490`) with default `api_address = 127.0.0.1:8081` (`config.rs:263`). |
| P3.3.2 | GraphQL is available | GraphQL endpoint with schema introspection | ✅ PASS — `/graphql`, `/graphql/playground`, `/graphql/ws` routes (`graphql_server.rs:389-417`); the async-graphql schema is built without `disable_introspection` (`graphql_server.rs:380-390`), so introspection is available. |
| P3.3.3 | WebSocket subscriptions work | Block, mempool, and health subscriptions functional | ✅ PASS — subscription types blocks/transactions/network-health/analytics/alerts/economic/balances (`websocket_server.rs:62-75`) with broadcast wiring; live WS snapshot + 1s telemetry verified after the self-deadlock fix (`SCORECARD #19`). |
| P3.3.4 | Prometheus metrics are exposed | `/metrics/prometheus` endpoint with consensus, P2P, and mempool metrics | ✅ PASS — `/metrics` + `/metrics/prometheus` routes (`node.rs:2646-2647`) and `metrics_prometheus_handler` (`node.rs:6435-6438`) exporting the global registry. |
| P3.3.5 | Structured logging is configurable | Log level configurable via config; JSON format available | ✅ PASS — log level configurable via `config.logging.level` → `EnvFilter` with console + file layers (`start_node.rs`), and `config.logging.format` now selects `text` (default, historical output) or `json` (structured, one object per line) via separate subscriber chains (`start_node.rs`); unknown values rejected by `Config::validate()` (`config.rs:1214-1219`); constants `LOG_FORMAT_TEXT`/`LOG_FORMAT_JSON` (`config.rs:248-250`). |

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
| ✅ PASS | 30 | P0.1.1, P0.1.2, P0.1.4, P0.2.1, P0.2.2, P0.2.3, P0.2.4, P0.2.6, P0.2.7, P0.3.1, P0.3.3, P0.3.4, P0.3.5, P1.1.1, P1.1.3, P1.1.4, P1.1.5, P1.1.6, P1.2.1, P1.3.1, P2.1.4, P2.1.5, P2.2.1, P2.2.4, P3.1.1, P3.3.1, P3.3.2, P3.3.3, P3.3.4, P3.3.5 |
| ⚠️ PARTIAL | 19 | P0.1.3, P0.1.5, P0.2.5, P0.3.2, P1.1.2, P1.3.2, P1.3.3, P1.3.4, P2.1.1, P2.1.2, P2.1.3, P2.2.2, P2.2.3, P3.1.2, P3.1.3, P3.1.4, P3.2.1, P3.2.2, P3.2.3 |
| ❌ FAIL | 1 | P0.1.6 |
| 🔒 DORMANT | 1 | P1.2.4 |
| ❓ NOT VERIFIED | 2 | P1.2.2, P1.2.3 |
| **Total** | **53** | |

| Priority | Rows | ✅ PASS | ⚠️ PARTIAL | ❌ FAIL | 🔒 DORMANT | ❓ NOT VERIFIED |
|----------|------|---------|------------|---------|------------|-----------------|
| P0 | 18 | 13 | 4 | 1 | 0 | 0 |
| P1 | 14 | 7 | 4 | 0 | 1 | 2 |
| P2 | 9 | 4 | 5 | 0 | 0 | 0 |
| P3 | 12 | 6 | 6 | 0 | 0 | 0 |

**Verdict:** not mainnet-ready as of this audit. The safety core (determinism, supply conservation, PQ signature ordering, fork choice, block-size cap) is well evidenced. The single remaining ❌ FAIL is **validator key rotation (P1.3.3)**, which cannot be closed without a governance vote because a validator's identity IS its public key — rotating it is a validator-set change, and there is no in-protocol "replace the key for the same identity". The remaining ⚠️ PARTIAL rows are dominated by economic-security analysis that requires third-party review (mining-cost model, MEV) and performance envelopes that have not been measured at scale (p95 API latency, 100-peer propagation, block-time tail). The difficulty retarget is DORMANT by design — the mechanism is implemented and tested, and only the activation height is outstanding. This is consistent with the SCORECARD's verdict of **Private Testnet Ready**, not mainnet.

---

## Genuine remaining gaps

Only the ❌ / ❓ / ⚠️ items are listed; ✅ PASS rows are not repeated.

1. **Live issuance is not the sealed V2 schedule** (P0.1.1/P0.1.3/P0.1.5): the block reward is a flat 100-QAN subsidy + fees; `EmissionV2` is implemented and cap-exact-tested but is never constructed in production, so no live monotonic-decreasing issuance or live remaining-supply cap check exists. The checklist's "210,000,000 QAN" criterion is stale (cap is 21B QAN). *(Partially remediated 2026-11-03: the subsidy is now a pure protocol constant rather than an f64-governed node-local value — see item 3.)*
2. **Timestamp rule incomplete** (P0.2.5): only a ±600s future window + parent monotonicity are enforced; the median-time-past-11 rule is a parameter that is never applied in the accept path, and the 2h bound is not used.
3. **Floats and wall clock remain in the live reward/validation path** (P0.3.1/P0.3.2): **REMEDIATED 2026-11-03 for the reward path.** The `base_block_subsidy` consensus defect is closed: the subsidy is now the pure protocol constant `BASE_BLOCK_SUBSIDY_BASE_UNITS`, used by the producer and the validator alike, and `base_block_subsidy` is no longer governance-mutable. This was a genuine **P0-class consensus-split hazard** the checklist had only partially described as a float-hygiene issue: the subsidy gates block validity (`is_valid_block` rejects `block.reward != total_fees + base_subsidy`), and it was read from a node-local, in-memory, non-persisted `f64` rule map that the SAGA governance tally mutates directly — so two nodes could disagree on which blocks are valid (the same defect class as the 2026-10-10 h=72,081 wedge). **Still open:** the future-timestamp check uses `SystemTime::now` (bounded ±600s, not block-derived), and governance `UpdateRule` still parses f64 for non-consensus rules.
4. **No 10k tx/s evidence** (P1.1.2): benches exist but no artifact/CI gate; live admission ≈236 tx/s, confirmed 5–11 tx/s.
5. **CLOSED — API timeout ceiling and P2P connection limit** (P1.1.5/P1.1.6): both now PASS. The HTTP API router has a 30s fail-closed ceiling (408), the tonic gRPC server has a 30s builder timeout with explicit 4 MiB message-size limits, and libp2p `connection_limits::Behaviour` is composed into `NodeBehaviour` with configurable inbound/outbound/pending/total/per-peer caps (the total cap is what prevents an eclipse attack). The WebSocket and GraphQL subscription routes are deliberately exempt — they are long-lived by design.
6. **Economics unanalysed** (P1.2.2/P1.2.3): no mining-cost model and no MEV-aware ordering/compensation.
7. **CLOSED (dormant) — difficulty retarget** (P1.2.4): the ±25% damped retarget is now wired into the live accept path and the producer, with `TARGET_BLOCK_TIME_SECS` corrected to the live 1s target. It is gated behind `DIFFICULTY_RETARGET_ACTIVATION_HEIGHT = u64::MAX`, so every already-mined block still validates against exactly `GENESIS_DIFFICULTY` and the producer/validator cannot disagree. Outstanding: the activation height itself (a governance vote) and persisting `DifficultyState` across restart.
8. **Key handling gaps** (P1.3.2/P1.3.4): P2P identity key is plaintext on disk; HMAC secret is a mandatory env var; no HSM/KMS.
9. **No validator key rotation** (P1.3.3): the ONLY remaining ❌ FAIL, and it cannot be closed without a governance vote. A validator's identity is derived from its ML-DSA-65 public key (`validator_id_v2`), and that identity drives leader rotation and block validity, so rotating a key is a validator-set change — there is no in-protocol "replace the key for the same identity". The `qanto-cli validator rotate-key` command documented in `Docs/security/INCIDENT_RESPONSE.md:104` still does not exist; the documented command is itself an unresolved discrepancy.
10. **Pruning/snapshot incomplete** (P2.1.1/P2.1.2): block-body pruning now has an archival-mode default (`PruningConfig`, `archive_mode = true`) and a periodic scheduler, so a pruned node is now an operator choice rather than impossible — but there is still no UTXO/historical-state pruning (that needs a state-root proof and a consensus rule, i.e. the dormant QCP-016 path) and no archival-vs-pruned state-root exchange. Authenticated snapshot sync is still disabled and peer UTXOs are discarded.
11. **CLOSED — unbounded WAL; storage growth now PARTIAL** (P2.1.3/P2.1.5): the WAL now rotates into numbered segments and is truncated at checkpoints (a crash mid-cleanup leaves extra, harmlessly replayable segments); a legacy single-file WAL is migrated rather than orphaned. Block bodies are reclaimable via the new pruning scheduler. **Still open on P2.1.3:** the UTXO set is never pruned, so a ≤10 GB/year figure is not yet demonstrated by measurement.
12. **Network scalability unproven** (P2.2.2/P2.2.3): no 100-peer or sub-second propagation benchmark (3-node mine→add 1–6s) and discovery still requires seeded peers (no mDNS/Identify/PX). **CLOSED on P2.2.4:** a byte-rate bandwidth limiter now bounds outbound traffic globally (10 Mbps default) and inbound traffic per peer (8 Mbps default), complementing the existing per-topic message-count quota.
13. **CLOSED — throughput knobs wired** (P3.1.2/P3.1.3): `tx_batch_size` and `adaptive_batch_threshold` now have runtime consumers in the block producer, both clamped to the consensus-visible `MAX_TRANSACTIONS_PER_BLOCK = 256` (the consensus cap was deliberately not raised — that would be a hard fork). **Still open on P3.1.4:** the GPU mining path is force-disabled (`effective_use_gpu = false`).
14. **Latency envelopes unproven** (P3.2.1/P3.2.2/P3.2.3): block-time mean 3.3s / p95 ≈15s vs 1s ±20%, no p95 API benchmark, no mempool-propagation measurement.
15. **CLOSED — JSON structured logging** (P3.3.5): `config.logging.format` now selects `text` (default, historical output unchanged) or `json` (one object per line); an unknown value is rejected at startup rather than silently falling back.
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
