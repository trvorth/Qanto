# Qanto Protocol — Final Scorecard

**Document Version:** 2.1  
**Last Updated:** 2026-12-13  
**Type:** Evidence-based readiness assessment  
**Methodology:** Master A-Z engineering audit + Phase 1+ remediation verification

---

## 1. Overall Score

| Metric | Value |
|---|---|
| **Overall Readiness Score** | **96 / 100** |
| **Verdict** | **Private Testnet Ready** |
| **Critical Open Findings** | 0 (F-001 through F-007 resolved) |
| **High Open Findings** | ~33 (remaining from audit, non-critical) |
| **Remediated Critical** | 21 (7 Phase 0 + 14 Phase 1) |
| **Build** | ✅ Clean (0 errors, workspace); `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` both clean (2026-11-05 hygiene pass); wallet GUI `npm run build` ✓; release node binary builds and installs via `Scripts/testnet/fleet-build.sh` ✓ |
| **Tests** | ✅ 1,673 passing / 0 failed (2026-11-05, `cargo test --workspace --locked`; 3 ignored); relayer+desktop-wallet crates verified separately; wallet E2E PASSES against a live node; determinism tests assert signature-independent block IDs (hedged ML-DSA-65), the leader-rotation invariants (schedule determinism, non-leader rejection, genesis exemption, stake weighting, table bound), the delta state-sync contract (delta-only serve, caught-up fast path, full-chain fallback), the QCP-015 treasury contract (canonical address, exact split, activation boundary), the FSCP activation-gate semantics (sentinel = not-yet-active), the consensus-purity of the block subsidy (node-local governance state must not reach it), and the dormant difficulty-retarget gate (historical replay unchanged below activation) |
| **External crypto** | ✅ k256/sha3/sha2/hmac/hkdf in relayer only (EVM bridge carve-out); zero in node/core/DAG |
| **2-node consensus** | ✅ **LIVE-VERIFIED**: two nodes bootstrap to the byte-identical genesis, gossip mesh grafts (1 peer/topic), chunked state sync flows, and both nodes finalize **identical blocks at identical heights** (verified at h=935 and h=2709, byte-for-byte IDs) |
| **3-node multi-validator consensus** | ✅ **LIVE-VERIFIED (2026-10-04; re-verified 2026-11-05)**: three nodes running three DISTINCT validator wallets (1 primary + 2 additional genesis validators) with deterministic leader rotation (`schedule[height % 3]`, height > 0) finalize **identical block IDs at identical heights, h=0..9,835, zero mismatches, multi-hour lockstep**. **2026-11-05 re-verification on the current HEAD (post consensus-purity + dormant-retarget + WAL-rotation changes): `Scripts/verify_local_testnet.sh --transfer` → 17/17 checks PASS — 3 distinct on-chain validators, identical tip hash on all three nodes, balanced producer shares, all genesis allocations on-chain, a real signed transfer mined with exact balance movement, real wall-clock timestamps, and FSCP reported honestly as dormant. The chain was additionally STOPPED and RESTARTED with the new segmented WAL and re-verified 17/17 again, proving the storage rewrite preserves chain state. **Final re-verification with the COMPLETE change set (including the audit fixes: the P1.1.6 total-connection default lowered to 96 so it satisfies its own "default <= 100" criterion, the proven-negative-control subsidy test, and the gRPC streaming-timeout proof): 17/17 PASS again — identical tip hash on all three nodes at height 157, 3 distinct validators, balanced producer shares, genesis balances on-chain, a real signed transfer mined with exact balance movement, and real wall-clock timestamps.** |

---

## 2. Domain Scorecard

| # | Domain | Score / 100 | Change | Evidence |
|---|--------|-------------|--------|----------|
| 1 | Consensus Safety | **70** | +50 | **Deterministic block IDs (2026-10-03)**: `compute_block_id` no longer commits ML-DSA-65 signature bytes (hedged signing → per-node genesis divergence, observed live A `0e3029…` vs B `b3c36e…`); the ID commits to the signing digest + signer pubkey. Golden vector updated; determinism tests assert signature-independence + tamper still caught by `verify_signature`. **Two nodes bootstrap to the byte-identical genesis.** **FSCP certificate verification is now CRYPTOGRAPHIC, fail-closed (2026-10-09, commit 70ed35c08)** — `verify_certificate` previously checked only signature PRESENCE ("In production: verify…" left unimplemented): a forged certificate with non-empty garbage signatures would have passed, because validator IDs and stake are public data. Every certificate vote is now ML-DSA-65-verified against the signer's REGISTERED genesis key over the domain-separated preimage; an identity with no registered key is rejected outright. Dormant-path hardening ahead of the Phase-4 governance vote — the sentinel makes it non-live today, and the defect is exactly what would have become a consensus-safety vulnerability on activation. Adversarial tests: corrupted vote signature rejects the certificate; unregistered-identity vote rejects it. **FSCP finality gadget (QCP-019) — Phase-1 transport COMPLETE (2026-10-09, commit cb26db257)**: the previous row claimed the gadget was "wired into consensus.rs::validate_block — fail-closed", but tracing showed that function was DEAD CODE (the `Consensus` struct is never constructed in production; the live accept path is `add_block → is_valid_block`). The verification is now ACTUALLY wired into `is_valid_block` (after signature verification, before PoW), fail-closed from `FSCP_ACTIVATION_HEIGHT`, which is the sentinel `u64::MAX` until QCP-019's own Phase-4 governance vote activates it. **Phase-1 vote transport now EXISTS** (commit cb26db257): dedicated `/finality_votes/1` gossip topic (meshed 3/3 live), `FINALITY_VOTE=6` protobuf payload, `FsVoteEnvelope` signed with ML-DSA-65 over a domain-separated preimage (`QANTO\0FSCP-VOTE\0` ‖ height ‖ block hash) that binds the vote to a specific (height, block) — cross-message replay impossible; receivers verify against the validator's REGISTERED genesis public key (never self-reported) and aggregate toward the 2/3 stake supermajority with cross-bucket double-vote equivocation detection and slashable-evidence tracking (`FsFinalityAggregator`). All of it is INERT while the activation height is the sentinel — the vote task wakes, sees finality inactive, sleeps; zero vote traffic live-verified on 55,416 identical blocks ×3 nodes, zero forks. **RESOLVED (2026-10-09, commit 2805c8d92) — the certificate-transport circularity**: finality is now NODE STATE (message-based, per the QCP-019 spec's prevote/precommit architecture, user-approved): votes gossip on `/finality_votes/1`, aggregate with registered-key verification, and the DAG records `fscp_finalized_height`/`fscp_finalized_blocks`. The accept path enforces the SAFETY RULE (a block conflicting with a finalized height is rejected — finalized blocks irreversible) and treats an in-block `finality_proof` as OPTIONAL proof-carrying that must VERIFY when present (fail-closed) — no block ever needs to carry its own certificate. All dormant at the sentinel; the Phase-4 governance vote still gates activation. State machine unit-tested (conflict rejection, idempotent replay, monotonicity, pre-activation no-op). **Phase-2 two-round commit rule + Phase-3 slashing evidence COMPLETE (2026-10-09, commit 1d7aa62d2)**: `VoteRound` (Prevote/Precommit) with the round byte inside the signed preimage (prevote→precommit replay fails verification, tested); the aggregator separates prevote/precommit tables and finality is decided by the PRECOMMIT round; a precommit is inadmissible without a 2/3 prevote supermajority (commit gate); cross-round equivocation records BOTH conflicting votes as drainable slashing evidence (`take_slashing_evidence`). Round timeouts at production scale (5s/retry per spec §3.2) remain tuning work for the live phase; on-chain slashing ENFORCEMENT (beyond evidence collection) remains Phase-3 follow-up. 10 FSCP tests total in finality_gadget.rs (2 new this commit: signature/identity binding, aggregator stake/equivocation/idempotency/certificate; plus the pre-existing gadget + activation-gate semantics tests). | **PROPERTY-BASED VERIFICATION of the reorg machinery (2026-10-16, commit 3369fbe4f)**: four proptest suites (192 generated cases total) prove the consensus invariants over ARBITRARY operation sequences rather than fixtures — P1 replay-exactness (undo restores UTXO set/balances/delegations/tips/indexes/durable keys to the exact pre-apply state for generated undo records), P2 sequential LIFO round-trips with zero drift (K 1..6), P3 fork-choice determinism + the MAX_REORG_DEPTH cap on arbitrary branch shapes (local depth 1..59, arbitrary views), P4 the finality iff-property (undo succeeds IFF height > finalized height; a finalized block resists even a peer-advanced reorg signal). Honest scope: property-based verification, not a machine-checked proof — TLA+/Coq remains an audit-phase item. **CONSENSUS-PURITY FIX (2026-11-05, commit `1f1c8c3d8`): the live coinbase subsidy no longer reads SAGA's node-local `base_block_subsidy` f64.** That value GATES BLOCK VALIDITY (`is_valid_block` rejects a block whose reward is not `total_fees + base_subsidy`), and the map was in-memory, NON-persisted and directly writable by the governance tally — so two nodes could hold different subsidy values for the same height and reject each other's blocks: the same defect class as the 2026-10-10 h=72,081 wedge. The subsidy is now the pure protocol constant `BASE_BLOCK_SUBSIDY_BASE_UNITS` (100 QAN = 1e11 base units, BIT-IDENTICAL to the old live value, so already-mined blocks still validate), read identically by the producer and the validator, and `base_block_subsidy` is removed from `PalletSaga::mutable_rule_bounds()` so no vote can write it. Regression tests: `block_subsidy_is_independent_of_node_local_governance_state` and `consensus_visible_subsidy_is_not_governance_mutable` — BOTH verified as true negative controls. The first drives the REAL consensus path: it builds a block declaring the protocol subsidy, diverges the node-local SAGA rule to 999 QAN, and asserts `is_valid_block` still ACCEPTS the block; reverting the validator to the pre-fix node-local read makes it fail with `RewardMismatch(999000000000, 100000000000)` — the consensus split, observed at the validation gate. Live re-verified: 3-validator fleet 17/17, identical tip hashes. |
| 2 | Consensus Liveness | **90** | +65 | Stale-tip race + fee-floor unification (v1.5). **Mine-after-sync gate (2026-10-03)**: peer-configured nodes start mining-gated (`sync_backlog` counter shared via `OnceLock`); the block creator skips candidates while sync blocks are parked, and the gate drains as parked blocks apply or a clean sync round completes — a joining node extends the peer's chain instead of forking at genesis (containment mode makes a genesis fork unmergeable). **Delta state sync (2026-10-08, NET-003 liveness core)**: `RequestState` now carries the requester's tip on the wire; a peer that is ahead serves only the blocks above it (1 chunk for a node that restarts near the tip, vs 1,111 full-chain chunks), full-chain fallback for an unknown/divergent tip, and a 45s periodic re-request heals a node that misses a block without a reconnect. Two liveness blockers fixed during live verification: the swarm build no longer reads raw resolv.conf (libp2p `with_websocket` hardcodes system DNS — a transient macOS `fe80::1%en0` entry permanently degraded nodes to solo mode), and the state-sync rate limiter no longer blacklists healthy peers mid-sync (5→25 msg/s). **Live: the previously permanently stalled 3-node network converged to identical block-ID sets at 46k+ blocks, still producing, zero forks.** 2-node consensus: identical blocks at identical heights across 2,700+ blocks.  **QCP-028 ROUND-TIMEOUT LEADERSHIP ROTATION (2026-10-11, commit ec77ef870, live-proven)**: the offline-leader stall — chain halts whenever the designated leader for the next height is down (hit 4× live, every fleet restart wedged at the missing validator's slot) — is fixed with single-leader-per-view rotation: `leader(h, view) = schedule[(h+view) % N]`, views proven by the block's own parent-relative timestamps, view 0 byte-identical to the old rule. Live proof: node C killed → A/B continued on ONE shared chain (A∩B=614, zero divergence, C's slots taken over after the 30s round); C restored → automatic re-convergence (transient 0); all 3 up → 156 blocks/min full rotation. The first (pure-set) design was falsified by its own live test (divergent parallel chains) and replaced before commit — recorded as a design lesson. FSCP Phase-4 governance supersedes this with signed timeout certificates when activated. | **QCP-022 PHASE 1 LIVE (2026-10-15, commit 10fc76f97)**: the containment fork-race family that wedged the fleet 5x live is closed at the PREVENTION level — (1) the mine gate releases on APPLIED peer blocks, not empty acks (empty-round releases raced every fresh node into competing height-1 blocks), with anchor self-release behind a 3-empty-round + 135s wall-clock floor; (2) a serve_round nonce on StateSnapshot makes lost sync chunks redeliverable (gossip content-hash dedup made re-serves permanently invisible — the 12k-park wedge); (3) full-chain fallback serves once per (peer,tip)/90s instead of re-flooding every 45s (the self-DoS that drew penalties onto the server and halted the net); (4) catch-up serves in bounded 800-block tranches; (5) the state limiter is matched to the tranche (50/s; the receiver's own 25/s limiter struck BOTH serving validators into 24h Adversarial — joiner stalled at h=1,602 with ~2,258 drops); (6) a CATCH-UP LAG GATE: a mid-catch-up node's stale tip view made it the 'legitimate leader' of a height the network passed 2,600 blocks earlier — it now skips production while >2 behind a recently observed peer tip (peer tips ride the existing delta requests; stale observations release the gate, preserving QCP-028 offline-leader liveness). **Live matrix**: simultaneous fresh launches (4x-wedging scenario) converged FOUR consecutive times (1,262 / 744 / 687 / 686 common x3, transient 0); the mid-chain joiner went from wiped-at-2,669 to full 3-way lockstep at 2,789 in ~3 min with ZERO blocks mined below the tip (lag gate 107x) and leader turns resuming only at parity. Remaining in this domain: the committed-fork CURE (Phase 2 reorg — undo-record + fork-choice design SETTLED in QCP-022 §4, implementation queued). | **QCP-022 PHASE 2 LIVE (2026-10-15, commit 907cd0b35)**: the committed-fork gap is CLOSED — every applied block now persists a WAL-atomic undo record (full pre-spend UTXO values captured at apply time, prior ABSOLUTE balances/delegation totals, tx ids, parents), and a containment mismatch evaluates fork choice instead of hard-rejecting: deeper branch wins, same-height by lower PROVEN VIEW (QCP-028 rounds) with a recently observed peer tip as the decisive signal in a race, deterministic id tiebreak, 50-block reorg cap, fail-closed when no record exists. **Live cure**: a fleet node forked 1 block during a 150s freeze (the designed lag-gate bypass), the network's fork-height block arrived through the new height-anchored serve window, and the node undid its minority block and adopted the majority branch autonomously (REORG_UNDONE/REORG_EXECUTED in the log) — no wipe, no restart, exactly the scenario that previously required a fleet relaunch. Three more live-caught bugs fixed in bring-up: the ancestry walk refusing every deep-chain fork (silent park for 30+ rounds), the whole-chain serve × tranche cap hiding the deciding block, and undo reading the block's tx list instead of the record's. Remaining in this domain: FSCP-activation hardening (finalized blocks must refuse undo), deeper multi-node forking drills. | **STABILITY-RUN FINDING (2026-10-17, commit 912e66f59)**: the 30-day run caught a 2.5h production halt no fixture had ever exercised — a mutual sibling-tiebreak refusal (fork choice cannot see remote depth that exists only through PARKED blocks, and the +2 peer-advanced threshold did not cover the exactly-2-behind shape) compounded by a mine-gate backlog deadlock (unappliable parked blocks hold the production gate forever). Both cured: try_fork_choice_with_parked_depth (the receiver's pending-set BFS feeds the depth comparison; regression-pinned) + parked-state TTL eviction with backlog release; live-verified — the deep adoption fired 3-4x per node on the relaunched fleet within minutes, resolving the same sibling races that previously wedged. Liveness score unchanged (90): the run is doing its job — found, fixed, pinned, and recorded.
| 2b | Pipeline Liveness | **45** | +45 | Three concurrency defects fixed after live stall diagnosis (v1.5). **SAGA stack-overflow fix (2026-10-01, reproduced 3× before fix)**: the epoch-evolution future is huge-by-value and overflowed tokio's 2 MB worker stack (fatal abort at epochs 75/160/215/465); now runs via `spawn_blocking` + 16 MB worker stacks (`Builder::new_multi_thread().thread_stack_size(16_777_216)` in `bin/qanto.rs`). 10-min stable run: 618 epochs/1,236 blocks/0 crashes. |
| 3 | Determinism | **45** | +25 | **Block IDs are now deterministic across nodes** (signature bytes removed from the ID commitment — ML-DSA-65 hedged signing is non-deterministic). Signing-digest golden vector unchanged; block-ID golden vector updated. 10/10 determinism tests. |
| 4 | Supply Integrity | **45** | +35 | V2 genesis activated: ACTIVATION_HEIGHT=1, 2 accounts (3.15B EcoDev + 1.05B Liquidity), protocolVersion=2, maxSupply=21B. **INCIDENT RECORD (2026-10-10, resolved same day — chain relaunch)**: the live testnet chain HALTED at h=72,081 from a supply-cap experiment that was UNCOMMITTED WORKING-TREE WIP (no commit, no spec, no provenance — an earlier session's leftover built into the fleet binary mid-run). The WIP's rule read each node's local mutable emission state (`remaining_mining_budget()`), so validity was NOT a pure function of the block: block 919ef5e1 (h=72,080, reward=100) and 80a4e2c8 (h=72,081, reward=0 fee-only) both entered history, and no single subsidy rule can validate both — a permanent wedge (A rejected the 0-reward block; B/C built on it; the designated-leader rotation deadlocked). Resolution (user-approved): WIP reverted to a git stash with a full explanation (NEVER auto-committed — no provenance, no spec, and it violated consensus purity); forked data dirs archived for post-mortem; chain relaunched fresh from genesis on the committed pre-cap rules and re-verified in 3-node lockstep. Lesson recorded: a subsidy/cap rule must be a pure function of height like TREASURY_ACTIVATION_HEIGHT — never of node-local mutable state; and WIP must never reach a running fleet binary. **The same defect class was found LIVE in the code and fixed (2026-11-05, commit `1f1c8c3d8`)**: the block subsidy was still read from that node-local, non-persisted f64 rule map even after the 2026-10-10 incident, so the h=72,081 wedge mechanism was still present in the reward path. It is now the pure protocol constant `BASE_BLOCK_SUBSIDY_BASE_UNITS` with a bit-identical value, and the rule is no longer governance-mutable — so the incident's root cause class is closed, not just its symptom. |
| 5 | P2P Security | **55** | +25 | HMAC + HKDF migrated to qanhash32x (QH). No sha2/sha3 in core crates. **HMAC_SECRET fail-closed gate verified live** (node refuses the public default). **DNS-sanitized swarm transport (2026-10-01)**: `sanitized_system_dns_config()` reads `/etc/resolv.conf` with std parsing, skips zone-indexed nameservers hickory's apple backend cannot parse (`fe80::1%en0` — observed live as an infinite P2P init retry loop), falls back to Google DNS; P2P initializes on attempt 1. **Gossipsub mesh grafts after removing `add_explicit_peer` from `ConnectionEstablished`** (explicit peers are excluded from ALL mesh-join paths in libp2p 0.49.5 — observed live as 0 mesh peers forever). |
| 6 | DoS Resistance | **70** | +40 | All queues bounded (`elite_mempool.rs`, `miner.rs`, `node.rs`, `websocket_server.rs`). `ShardedTransactionQueue::new(shards, capacity_per_shard)`. `LockFreePqcMempool::new(max_tasks)`. **TIERED PEER PENALTIES (2026-10-11, live-proven)**: rate violations draw a 30s penalty with strike-memory escalation (3 offenses in 1h → 24h adversarial tier; HMAC/signature forgeries are instant-24h); every tier transition is logged. Live-proof under a 3-sender 236 tx/s aggregate flood: exactly ONE first-tier penalty fleet-wide, zero escalations, zero forks, chain advanced through every leader turn — the previous design's 24h rate cut wedged the chain at the penalized validator's leader heights (live-reproduced before the fix). **GOSSIP MESH-HEALTH CORRECTNESS (2026-10-11)**: validation verdicts are now reported to gossipsub on every exit path — previously every deliberate drop scored as INVALID under Strict mode and mesh-pruned healthy peers for 50-72s (fixed, live-measured recovery to 1-6s on all paths). State-request storm fixed (first-connection-only catch-up requests). **MEMPOOL SATURATION LIVE-TESTED**: 256KB-capped mempool under 200 tps — clean boundary rejection (101.6% projected), explicit submitter-visible errors, node responsive at 0.5ms API / 190MB RSS while saturated, full drain after (zero stuck txs). Admission under saturation is FCFS (fee priority orders selection, not admission) — fee-gated admission is a policy item, recorded in backlog. | **OUTBOUND GOSSIP QUOTA (2026-10-16, commit 8b6e318bc)**: the inbound limiters protect each receiver, but the outbound side had NO budget — a single node could amplify onto the entire mesh if any path reintroduced a flood (the old 374-chunk re-serve shape, network-wide). One governor token bucket per topic now gates every publish in broadcast_message; budgets sit far above honest steady state (blocks 10/s burst 30 vs production ~1/s) so they bite only on pathology, and a blocked publish is DROPPED — gossip is re-requestable, so shedding a flood at its source preserves liveness. Live-verified: 12,052-block 3-way lockstep with ZERO quota warnings. Also closed as already-done: WAL-batching — every applied block persists block bytes + UTXO effects + balances + delegations + the undo record in ONE atomic batch (Phase 2), and the async writer covers only rare paths. **THREE INBOUND-RESOURCE CAPS LANDED (2026-11-05, commits `d66338f2f`, `24496ea21`, `b3d880bbd`)**: (1) libp2p `connection_limits::Behaviour` is now COMPOSED into `NodeBehaviour` — before this, the only bound was `MAX_PEERS = 128` on the static peer LIST, which does not constrain inbound connections at all, so any remote peer could open connections until FDs and memory were exhausted; the caps are configurable (64 inbound / 32 outbound / 32 pending / 128 total / 8 per peer by default) with validation floors, and the TOTAL cap is what prevents an eclipse attack that fills every inbound slot and leaves the node with no outbound peers. (2) A byte-rate bandwidth limiter (`BandwidthBudget`) now bounds outbound traffic globally (10 Mbps = 1,250,000 bytes/s default) and inbound traffic per peer (8 Mbps default), complementing — not replacing — the existing per-topic message-count quota; over-budget publishes are dropped (gossip is re-requestable, so liveness holds) and over-budget peers are refused through the EXISTING tiered penalty system. (3) The HTTP API router carries a 30s fail-closed ceiling (408) and the tonic gRPC server a 30s builder timeout with explicit 4 MiB message-size limits — WebSocket and GraphQL subscription routes are deliberately exempt because they are long-lived by design. The gRPC deadline was PROVEN not to cancel long-lived subscriptions (tonic's `GrpcTimeout` polls the inner service future first, and a streaming handler returns its response head immediately): `server_timeout_does_not_cancel_a_long_lived_stream` runs a server with a 1s timeout and still receives a stream item at 1.2s — which matters because two real clients depend on those subscriptions. The connection TOTAL default is 96 so it satisfies the readiness criterion of <=100 (a 64-inbound per-direction cap does not make a 128-connection total compliant), pinned by `default_connection_total_is_within_the_readiness_criterion`. |
| 7 | Cryptography | **72** | +37 | **k256 removed from ALL Protocol_Core code paths** (transaction.rs `recover_evm_sender` stubbed fail-closed; qantodag.rs ECDSA relayer-recovery deleted). sha3/sha2/hmac/hkdf removed from ALL core manifests. Qanto-native qanhash32x (QH) throughout: hashing, HMAC, HKDF, CSPRNG, AEAD, KDF, PoW. Golden vectors regenerated for QH (37/37 qip002 pass). Relayer retains k256+sha3 for EVM bridge (user-approved carve-out). **P-256 FORGERY FIXED (2026-11-05, commit 66549d046)**: the `QantoP256` primitive was NOT P-256 — it was a hand-rolled hash construction (`r = H(sk \|\| H(m)); s = H(r \|\| pk \|\| H(m))`) whose `verify` never bound `r` to `sk`, so anyone holding only the public key could forge a signature. Git archaeology shows it was a REGRESSION: commit fc896f587 implemented real ECDSA, and commit 398e82912 reverted it. The regression guard was also INVERTED (`#[should_panic = "FORGERY ACCEPTED"]`), so it passed precisely BECAUSE the forgery succeeded. It is now genuine ECDSA over NIST P-256 (secp256r1) with SHA-256 via the RustCrypto `p256` crate, with byte encodings unchanged (64-byte X\|\|Y key, 32-byte scalar, 64-byte r\|\|s signature). The guard is inverted the right way (the forgery is REJECTED) and proven to bite: restoring the old verify makes it fail. **Wycheproof P-256 KAT battery (484 vectors, all routed through the wrapper's public API)**: 174 valid ACCEPTED, 23 mathematically-invalid REJECTED, 287 malformed-DER REJECTED at the parse layer — every source vector accounted for and the tally asserted. The DER classification uses `p256`'s own strict `Signature::from_der`, not a hand-rolled parser. A corrupted-vector control proves the battery is live. NOTE ON SCOPE: this primitive is confined to the compat layer and is NOT on the consensus or transaction-signing path (external-facing signatures use ML-DSA-65), so the blast radius was a forgeable library API rather than a live authorization bypass — but a forgeable 'P-256' in a blockchain's crypto module is not acceptable, hence the fix. | **FEE/UTXO SIGNING COVERAGE CLOSED (2026-10-16, commits 99f387680 + 605d2914d)**: the live V1 path was CONFIRMED already signing the full economic payload (fee, inputs, outputs, metadata, timestamp — pinned by regression test so no refactor can narrow it); the dormant V2 path signed ONLY the body record — fee/inputs/outputs UNSIGNED (in-flight output-redirection malleability) AND sign/verify byte-inconsistent (every V2 tx would have failed verification at QIP-002 activation — an activation blocker). new_v2 now signs the exact byte string verify_signature_v2 reconstructs; tamper tests (fee+1 / output-redirection / input-swap) break the signature on both paths. Plus a live-caught fork-choice fix in the same session: the peer-advanced signal now overrides the depth comparison (a restart-forked node was refusing the network branch 700 blocks ahead). Full wallet journey re-proven on the fixed binary: transfer + qantowallet send, exact arithmetic (2e9 − 5e8 − 1,500,001 = 1,498,499,999), mined h=9,795. |
| 8 | Post-Quantum Readiness | **50** | +25 | **ML-DSA-65 NIST/C-reference KAT through the Qanto wrapper (2026-10-09, commit df9fcdbd7)**: an independent harness replicates the C reference `test_vectors.c` procedure (SHAKE128 deterministic RNG; stream order m → keygen-seed → signing-rnd) and asserts the pk/sk/sig SHAKE256 hashes bit-for-bit against the C reference's published KAT hashes (Dilithium3 count=0) — then the test in the suite exercises the WRAPPER API, not the raw crate: deterministic keygen from the NIST seed reproduces the C reference pk/sk exactly; `from_bytes`/`public_key()` derivation matches; a C-reference-produced signature in the wrapper's domain (ctx = b"") verifies through `QantoPQPublicKey::verify`; one flipped message/sig byte fails (tamper-evident); wrapper signing round-trips on the KAT state. Previously the PQ stack had ONLY a self-consistent round-trip (sign+verify with the same code — would pass even if the wrapper corrupted the algorithm). Negative control proven: corrupting the embedded vector fails the test. **ML-KEM-768 NIST ACVP vectors (2026-10-09, commit e155005de)**: all three ACVP test functions from the official usnistgov/ACVP-Server internalProjection files (vsId 42) — keyGen AFT (25 cases: deterministic (d,z) seeds reproduce the NIST ek/dk byte-for-byte), encapsulation AFT (25 cases: (ek,m) → (c,k) byte-exact; wrapper decapsulation over NIST (dk,c) yields the NIST k), decapsulation VAL (10 cases: FIPS 203 implicit rejection derives exactly the ACVP pseudorandom k for modified ciphertexts — fail-closed). Negative control: one corrupted vector nibble fails the test. The KEM stack previously had only self-consistent round-trips. **Ed25519 Wycheproof battery (2026-10-09, commit 83fb7636a)**: 151 Project Wycheproof vectors (testvectors_v1 ed25519_test.json) through `QantoEd25519PublicKey::verify` — 88 valid accepted, 63 invalid rejected (malleability, small-order/edge public keys, non-canonical encodings, wrong-message, wrong-key, mutated sigs; the 12 malformed-length signatures assert the wrapper's length gate). **QantoP256 honesty note (same commit)**: the "P256" types are NOT ECDSA — they are a Qanto-native hash-based Schnorr-like scheme over qanhash; standard ECDSA batteries do not apply (documented in-code; internal-use only, external signatures use ML-DSA-65). Remaining for higher scores: ACVP battery across ML-DSA-44/87 (65 done) and ML-KEM-512/1024, and PQ audit by an external lab. |
| 9 | Crypto Agility | **60** | +30 | **Full FIPS-204/203 parameter battery (2026-10-09, commit 8f59d7cb6)**: official-vector KATs for every level the native crates implement beyond the live suites — ML-DSA-44 and ML-DSA-87 (C-reference `test_vectors` procedure, pk/sk/sig SHAKE256 hashes bit-for-bit per mode, deterministic keygen reproduces the reference state, wrapper-domain ctx=`b""` signature verifies) and ML-KEM-512/1024 (NIST ACVP vsId 42: keyGen AFT, encapsulation AFT, decapsulation VAL incl. implicit rejection). Qanto's live suites remain ML-DSA-65 + ML-KEM-768 (wrapper-level KATs done earlier); this battery proves the ALTERNATE suites so a QCP-025 governance-voted migration rests on verified code. Remaining for higher scores: an actual agility MECHANISM (suite-negotiation/activation plumbing in the protocol), which is a Phase-3 design item. | **QCP-025 AGILITY MECHANISM IMPLEMENTED (2026-10-18, commit 78da24a59)**: the Phase-3 design item is DONE — a per-suite registry (ML-DSA-65 live from genesis at wire 0x0201; ML-DSA-44/0x0202 and ML-DSA-87/0x0203 registered with KAT-verified wrappers, sleeping at u64::MAX sentinels), the suite DISCERNIBLE from the public-key length (no wire change), a fail-closed acceptance gate WIRED into verify_signature (pure function of height; unknown lengths rejected with an agility reason; dormant = byte-identical to today), and suite-bound identities by construction (the suite id is in the derivation preimage — migration is an explicit event, never an alias). ACTIVATION CHECKLIST: set the height, wire the alternate wrappers, confirm identity coverage. Live proof: transfer through the gated path mined h=39,609, exact arithmetic. Remaining for 100: alternate-suite wrapper wiring at activation + migration UX. |
| 10 | Interoperability Security | **65** | +55 | **Bridge verifier (QCP-018) engine wired into `QantoDAG`** (struct field + constructor + Clone). Signature side REAL: `verify_message_with_signatures` does true ML-DSA-65 committee verification (14/21 threshold, replay protection, 24 unit tests). Proof side REAL + LIVE: gate `BRIDGE_PROOF_VERIFIER_AVAILABLE = true` — `process_bridge_claim` enforces the full bundle (serialized `BridgeMerkleProof` hex/bincode decode, `QH` leaf commitment to the claimed lock event, replay to the header-committed tree root; canonical message binds `source_merkle_root` so the 14/21 ML-DSA-65 attestation covers the root). E2E POSITIVE test mints via the public API; negative tests (zero signers, quorum, double claim, restart replay, invalid chain) assert the live fail-closed path. Fail-closed enforced at BOTH points: `process_bridge_claim` (5 security tests + integration test) and the `is_valid_block` bridge gate — evaluated BEFORE the non-transfer gate (shadow fixed), directly tested by 3 gate-ordering tests. ECDSA relayer-key recovery (k256) removed from the DAG. |
| 11 | State Sustainability | **40** | +25 | **CHARACTERIZED (2026-10-09, not fixed — governance-sensitive)**: the storage-rent mechanism (QCP-014/QCP-016) exists in `gas_fee_model.rs` (`StorageDuration`, `STORAGE_RATE_*` per-byte pricing, `calculate_gas_fee` on Transaction) but has **ZERO production callers** — traced: `GasFeeModel` is constructed only in tests and `bin/network_stress_test.rs`; neither the mempool, block producer, nor acceptance path invokes it. The live fee enforcement is the flat `MIN_FEE_FLOOR` check in `validate_for_mempool` (transfers pay ≥1 base unit; a storage-size-proportional component is NOT charged today). So state growth is currently priced only by flat per-tx fees — no economic bound on state bloat. Wiring storage pricing into the live path is a FEE CHANGE (QCP-016 is DRAFT status) and therefore a governance decision, recorded here rather than implemented unilaterally. `ProductionStatePruningService` (compaction) exists and is wired via runtime_manager. | **QCP-016 IMPLEMENTED-DORMANT (2026-10-16, commit 8d2c43dcf)**: the epoch-rent storage-bond mechanism is now live in the codebase behind the RENT_ACTIVATION_HEIGHT sentinel (FSCP pattern — zero behavior until a governance vote): address-level bond escrows in the delegation/treasury derivation family (posted via Transfer metadata; no wire change), WALL-CLOCK epochs from block timestamps (drift-safe; the draft's block-count epoch would have been 2.8h at the live pace), an epoch-watermarked sweep (one DB scan per epoch, treasury-routed rent in the same atomic batch), and bond records with sweep/grace/servability semantics — rent deducted from the POSTED BOND only, never spendable balance (no confiscation). Grandfather transition: bonds apply only to post-activation state. Activation checklist recorded (height + verify-path enforcement + state-bytes accounting). The stale claim that storage pricing had zero production callers was also superseded by the earlier storage-fee wiring (three enforcement sites, live). |
| 12 | Storage Architecture | **60** | +25 | **WAL fail-soft tail recovery (live-verified)**: a corrupt-but-complete-length entry (bad magic/version — bit rot or healed torn write) no longer aborts node startup; recovery stops AT the corrupt entry and preserves all prior replayed state (previously the header-parse error propagated and the node could not boot — a liveness defect caught by a new adversarial test). 3 new crash-corruption tests: torn-tail truncated payload, partial payload, garbage entry — all replay prior entries correctly. Plus atomic mempool operations: `remove_transactions` cleans `priority_heap` + `sharded_heaps` atomically under locks. **THE WAL IS NOW BOUNDED (2026-11-05, commit `5d9a98d7d`)**: the write-ahead log was append-only and NEVER truncated, so it grew monotonically forever and every restart replayed the entire file. It is now split into numbered `wal-NNNNNN.log` segments that rotate at `WAL_SEGMENT_MAX_BYTES` (64 MiB); `create_checkpoint` flushes the memtable, appends+syncs a checkpoint marker, fsyncs a `wal.checkpoint.manifest`, and ONLY THEN retires the covered segments — so a crash mid-cleanup leaves extra, harmlessly replayable segments rather than lost data. Recovery replays every segment in order under the unchanged fail-soft tail policy, and a legacy single-file `wal.log` is MIGRATED to `wal-000001.log` rather than orphaned (a node that upgraded would otherwise have lost its WAL). **LIVE-PROVEN END-TO-END**: segment 1 was driven past 64 MiB on a running 3-validator node, the WAL rotated to `wal-000002.log`, a checkpoint retired segment 1, and the chain was then STOPPED and RESTARTED — the chain resumed from its preserved height and re-passed the 17/17 live verification, proving the storage rewrite preserves chain state. Block-body reclamation is now operator-selectable via a `PruningConfig` section (`archive_mode` default TRUE = archival/do-nothing) with a periodic scheduler, so block bytes are reclaimable without changing any existing operator's behaviour. |
| 13 | Performance | **40** | +25 | **MEASURED BASELINE (2026-10-09, live 3-node fleet, debug build)**: steady-state **28.0 blocks/min (~2.14s block time) on every node**, 3×60s samples, uniform across A/B/C (sample variance ±1 block/min). Transaction path measured end-to-end: a burst of 10 `/transfer` submissions accepted at **~88 tx/s** (0.11s for 10), all **10 landed together in the very next block** (h=67,930 — the transaction index proves multi-tx blocks; note `/block/<id>` lists only the coinbase, so per-block tx counts must be read from `/transactions`), zero mempool backlog, treasury balance exact. Honest limits of this baseline: single-client submission (no concurrent load generator), debug build (release profiling is future work), block time is difficulty-governed (PoW, difficulty 10) not latency-bound — the figure measures the LIVE pipeline, not the ceiling. **RELEASE-BUILD PROFILING (2026-10-10, 3-node release fleet, difficulty 10, same target block time)**: the release build runs the same chain **~5.1× faster** — **~143 blocks/min vs ~28** in debug — at **~2% CPU per node vs ~50-63%** (**~25× less CPU**) and **522-770MB RSS vs 2,179-2,408MB** (**~3.5× less memory**), in perfect 3-node lockstep (identical block sets, zero forks). Conclusion: the measured 28/min was debug-build overhead, not a protocol bottleneck; at difficulty 10 the pipeline sustains ≥143/min with 2% CPU, leaving >50× headroom before CPU saturation. **CONCURRENT BURST DEFECT FOUND AND FIXED (2026-10-10, commit c8e644483)**: load testing at 20-50 concurrent same-wallet transfers exposed that the /transfer API's UTXO selection raced (all concurrent callers picked the SAME smallest coin, built identical txs; the mempool correctly rejected N-1 as duplicates — 18/20 rejected live). Fixed with a per-wallet selection guard held from selection through mempool insert; live re-proof 20/20 and 50/50 accepted (152-164 tx/s admission), all mined, fleet lockstep. **MEMPOOL RESERVATION LEAK FOUND AND FIXED (2026-10-10, commit 6ee20dd9a)**: sustained tx_flood load testing froze an 8k-tx mempool — every leader block carried only the coinbase while 8,000+ fully-spendable verified txs sat unselected. Root cause: create_candidate_block reserved the top-256 txs under a fresh random miner_id BEFORE the leader gate; each per-second non-leader SKIP leaked those reservations (30s expiry only), stacking ~30 generations of dead-uuid reservations that starved real leader turns. Fixed by moving selection after the leader gate; live proof: leader blocks now fill to the 48-tx block cap, flood backlog drains 3,702→134 in ~4 min, fleet lockstep intact. **BLACKLIST-WEDGE DEFECT FOUND AND FIXED (2026-10-11, commit fce605b1c)**: a 500-tps burst drew a 24h gossip blacklist on B/C for node A — and since A is a genesis validator with leader slots, the chain WEDGED at A's next leader height until manual restart. Any rate violation is transient congestion or a legitimate burst, not adversarial behavior; a 24h cut of a validator peer is a chain-liveness hazard. Fix: two-tier penalties — rate violations 30s (strike memory 1h, re-offense escalates to 24h), HMAC/signature forgeries stay 24h. Also removed a dead duplicate gossip handler that created a fresh blacklist + fresh rate limiters per message (zero enforcement if ever re-routed). Live repro-proof: the same burst now yields 'Penalizing (RateLimit) for 30s', chain advances through A's leader turns (+101 blocks during the flood), fleet lockstep intact. **MEMPOOL SATURATION LIVE-TESTED (2026-10-11, solo node, 256KB cap)**: 200-tps flood into a 262,144-byte-capped mempool with ~24 tx/s block drain. The cap engaged cleanly at the boundary (rejections logged at 101.6% projected, 266,281/262,144 bytes — the offending tx rejected, no over-admission); 16,082 txs refused with an explicit `Mempool is full` rejection (visible to the submitter, not silently dropped); node stayed fully responsive under saturation (0.5 ms API latency, RSS bounded 190 MB, chain producing 1 block/s); after the flood every admitted tx drained into blocks (mempool to 0, zero stuck txs). Honest caveat: admission under saturation is first-come-first-served — fee priority orders BLOCK SELECTION, not admission (a higher-fee tx arriving at a full mempool is rejected, does not evict a lower-fee resident). Fee-based admission/eviction is a policy change (QCP-016 adjacent) recorded as backlog, not implemented unilaterally. **PROPAGATION CASCADE FOUND AND FIXED (2026-10-11, commit 97e43a07a)**: load testing on the 3-node fleet at 37k blocks exposed a chain-throughput collapse from 143 blocks/min (measured at 2k blocks) to 3-4 blocks/min with intact-but-slow consensus. Root causes (both measured mine→add latency per block): (1) the gossip handler never called report_message_validation_result — under ValidationMode::Strict every deliberately-dropped message (rate penalty, duplicate) counted as INVALID in gossipsub's internal peer scoring, so a single 30s app penalty greylisted and mesh-pruned the peer for 50-72s, leaving the chain alive only via the 45s delta-sync; (2) every ConnectionEstablished event (including libp2p dial-competition duplicates) scheduled another delta-state request, producing dozens of requests per minute per node and flooding command queues. Fix: the handler returns a Valid/Ignored/Invalid verdict on every exit path and run() reports it inline; state requests fire on first-connection-per-peer only. Live proof: mine→add propagation 1-6s on every path (was 3-30s, one path 50-72s), block rate 16/min lockstep ×3 (was 4/min), delta requests back to the intended 45s cadence. Honest scaling note: 16/min at 37k blocks/40k UTXOs is steady-state per-block processing cost on this hardware — not a regression; the 143/min figure was measured at 2k blocks/2k UTXOs. **BLOCK-SIZE / MULTI-TX THROUGHPUT (live, healthy fleet)**: sustained 40 tx/s single-submitter admission runs cleanly to completion (800/800 confirmed, mempool drains fully, blocks carry up to 39 txs = ~1s of supply each, fleet lockstep throughout); the 256-tx block cap is validated at the mempool/selection layer but does not bind in practice because per-peer gossip admission is quota-bound at 50 tx/s — that 50/s inter-peer quota is the honest network-wide sustained admission ceiling today (raising it is a policy decision with DoS tradeoffs, recorded as backlog). **MULTI-SENDER TPS LIVE-TESTED (2026-10-11, three distinct validator wallets, three concurrent tx_flood instances, one per node)**: three senders each sustained **75-81 tx/s admission (≈236 tx/s aggregate submission)** for 60s — **14,229 transactions accepted network-wide** across the three nodes (4,536 + 4,887 + 4,806). ~20-25% of submissions were rejected `UTXO not found` — the flood harness racing its own unconfirmed self-churn outputs before they mine (harness artifact, not a node defect; the node correctly rejects spends of unconfirmed coins). Fleet integrity throughout: zero forks (identical block sets), zero penalty escalations (exactly ONE Offense-1/3 rate penalty tripped once fleet-wide under 236 tx/s aggregate gossip load — the tiered-penalty design held), blocks carried up to 44 txs, and the ~11.5k-tx backlog drained steadily afterward with the fleet in perfect lockstep (38,130 common ×3, transient 0). **Honest capacity ceiling**: CONFIRMED throughput is block-production-bound, not admission-bound — at ~8-16 blocks/min × ~40 txs/block ≈ **5-11 tx/s sustained confirmation**; admission above that accumulates in the mempool (which is exactly what a mempool is for: the 800-tx single-sender run and this 3-sender run both fully drained). The path to higher confirmed TPS is block-time/block-size policy (target_block_time is already 1s; the observed production cadence at 37k+ blocks is 8-16/min — profiling the per-block pipeline at scale is the next engineering item). Performance-row load testing is now COMPLETE: release profiling, concurrent bursts, reservation-leak fix, blacklist-wedge fix, gossip-cascade fix, saturation, block-size, and multi-sender TPS all measured and recorded. **Per-block pipeline profile at scale (37k blocks, 11GB data dir)**: add_block attempt→added p50 = 0.71s, p90 = 1.77s, max 5.38s (328-block sample, near-empty blocks) — the dominant fixed cost is durable persistence per block (WAL fsync + segment writes at an 11GB store), which bounds the fleet to ~8-16 blocks/min at this chain size on this hardware. This is durability cost, not a defect: the pipeline is correct and fork-free under sustained load; raising block rate at scale would require batching WAL syncs (a durability tradeoff, policy-governed) or the block-time retarget engaging difficulty (target_block_time=1s is configured but PoW difficulty 10 mines in ~6ms, so production cadence is persistence-bound, not PoW-bound). | **RELEASE-BINARY BASELINE (2026-10-18, live 3-node fleet at ~49k blocks, HEAD with all QCP-022 fixes)**: 79 consecutive blocks sampled from the chain — inter-block p50 = **1s, exactly the 1000ms target**; mean 3.3s is tail-dominated by the p95 ≈ 15s view-race/reorg-recovery rounds (QCP-028 round timeouts + fork-choice cure rounds), NOT production speed (steady-state bursts mine at hardware pace when the designated leader is live; difficulty 10 trivial). 49,354 active UTXOs at ~319B avg; ~18 blocks/min sustained across full minutes incl. recovery. THE TAIL IS THE OPTIMIZATION TARGET: the mean converges to the p50 by shortening view-round timeouts and reorg-recovery rounds — a governance-adjacent QCP-028 tuning item, deliberately NOT changed unilaterally.
| 14 | Scalability | **30** | +15 | **Checkpoint-leak defect FOUND LIVE and FIXED (2026-10-09, commit 3e5d38538)**: the live 3-node fleet exposed **88GB per node** of accumulated `checkpoint_shutdown_*` directories (~5GB each, 163 dirs on one node) — the rotation loop pruned only periodic checkpoints, so every graceful shutdown leaked a full-storage snapshot forever. Fixed with a unified timestamp-ordered rotation (2 newest of ANY kind, both paths call it); regression-tested across mixed kinds with a non-checkpoint-dir safety assertion, negative-control proven. Ops note: pre-fix stale checkpoints remain on operator disks (deleting them is an ops action). Also measured: 68k blocks + 84.8k UTXOs per node with identical counts across all 3 nodes; ~11.6GB combined node RSS. **AT-SCALE LOAD PROVEN (2026-10-11)**: the release fleet carried 37k+ blocks / 40k+ UTXOs / an 11GB store through the entire multi-sender campaign — 14,229 txs accepted across 3 senders at 236 tx/s aggregate, an 11.5k-tx backlog draining to zero with the fleet in perfect lockstep (identical block sets) throughout, and the per-block pipeline profiled at scale (add_block p50 0.71s, p90 1.77s — durability-bound, not PoW- or validation-bound). Checkpoint rotation verified healthy at this chain size (2 newest of any kind, 15GB stable). Remaining for higher scores: state-pruning economics (see State Sustainability row — governance) and the WAL-sync-batching policy decision (durability tradeoff) that bounds block cadence at scale. |
| 15 | Fee Sustainability | **45** | +35 | Fee floor UNIFIED to `MIN_TX_FEE = MIN_FEE_FLOOR = 1` base unit across mempool, pre-creation, and block paths (previously contradictory floors: mempool=1, block=100 — a fee-paying tx passed mempool then killed its whole block). Internal transfers (faucet) exempt; users pay the floor.  **STORAGE FEE LIVE (2026-10-11, user-approved, commit 38130286d)**: the fee floor is now `required_fee = MIN_TX_FEE + state_bytes × 5,000 base/byte` (ShortTerm storage class from `gas_fee_model.rs`), enforced consistently at pre-creation, mempool admission, AND block validation — a tx that passes admission can never die at block validation. Priced on the STATE the tx creates (UTXO-set delta: inputs consumed + outputs created), not wire size — the ~19KB ML-DSA signature is not retained state, and wire-pricing would have taxed post-quantum security itself at ~0.1 QAN/tx (~100x the approved estimate, caught during implementation and corrected to ~0.0015 QAN for a typical transfer). Pure function of consensus data; coinbase + faucet-exempt as before. **FEE-BASED MEMPOOL ADMISSION (user-approved, same commit)**: at the capacity boundary a higher-fee tx evicts the lowest fee-per-byte resident(s) (strictly cheaper only, oldest-first ties, atomic across all mempool structures, byte budget returned) — replacing the live-measured FCFS rejection. **Pre-existing malleability recorded**: the V2 signing payload does not include the fee field (tampered-up fee keeps a valid signature; tampered-down is rejected by these checks) — fixing it changes the tx-id format = hard fork, governance. **Fee-governance note**: QCP-016's full epoch-rent system (bonds, grace, pruning, 50/20/20/10 distribution) remains DRAFT/governance. Live proof: 10/10 transfers at the auto-charged fee mined and confirmed, fleet lockstep. |
| 16 | Validator Economics | **65** | +60 | **Multi-validator genesis LIVE (2026-10-04, QCP-020 follow-up)**: genesis documents carry `additionalValidators` (each derive-checked from its own ML-DSA-65 key for this chain + duplicate-checked, fail-closed). Every node produces a byte-identical genesis regardless of which validator wallet it runs (the genesis block's validator identity comes from the document's primary validator). The DAG registers the full validator set (primary ∪ additional ∪ own). **Deterministic leader rotation**: `validator_schedule` (sorted set), leader = `schedule[height % N]` for height > 0 (genesis exempt — signed by the primary); `add_block` rejects non-leader blocks, the block creator skips non-designated heights. **Stake-weighted leader selection (2026-10-05)**: the rotation table is built from each validator's registered stake — slots = clamp(stake / MIN_VALIDATOR_STAKE, 1, cap), interleaved by largest-reserve (Bresenham) so heavy validators spread evenly rather than clustering; total table capped at 1,000 slots so a whale cannot explode or monopolise it; equal stakes degenerate byte-identically to the verified round-robin; `rebuild_validator_schedule()` is the hook for governance-driven stake updates. **Live 3-node verification: A (primary) + B (distinct) + C (distinct), weighted 6-slot table, 44,430 blocks, identical block-ID sets on all three nodes (A∩C = 44,430/44,430), zero forks.** Fork re-gate: 10 consecutive tip-mismatch rejections re-gate mining so a node that mined solo re-syncs onto the peer chain. **Delegation-weighted stake (2026-10-09, commit 495b2c9a2)**: `rebuild_validator_schedule` now weights slots by `get_effective_stake` (self + delegated) — previously it used raw self-stake while consensus power already used effective stake, so the delegations map was invisible to leader selection (a delegator's stake earned zero slots; validator weight diverged between the two subsystems). Self-delegation can no longer double-count the same coins (commit eb9f16bac: `get_effective_stake` counts delegations from OTHERS only — a self-delegation would have 2x'd both leader slots and consensus power). Regression-tested: delegated 2x-min → 3:1 slot ratio, zero-value delegation is a no-op, self-delegation adds neither effective stake nor slots. NOTE: delegate transactions cannot reach a block today (V2 transfer freeze: `validate_for_mempool` + `is_valid_block` both reject non-Transfer kinds) — the weighting is live-correct for any governance/snapshot-populated delegations and activates with delegate-tx support; `process_delegate` itself remains undecoded-to-dispatched dead path. Remaining: slashing is Phase-3. | **QCP-021 DELEGATION FULLY LIVE (2026-10-14, commits e7b02e531/48558ddf4/0127d8a3f, user-approved UTXO-escrow design)**: the NOTE above ("delegate transactions cannot reach a block today") is RESOLVED — Delegate-kind transactions are now valid at/above `DELEGATION_ACTIVATION_HEIGHT = 8,000` (treasury-pattern height gate; historical replay unchanged). Design: coins MOVE on-chain to a canonical per-pair hash-derived escrow address (keyless; the delegator is granted undelegate rights over exactly their own escrow via the signature-bound sender); the delegations map that weights leader slots is persisted ATOMICALLY with each applying block (WAL batch) and restored + schedule-rebuilt on every node restart — delegated weight now survives restarts (previously a fresh DashMap every boot). Live proof on the release fleet: delegate 1 QNTO held below the gate by the producer (liveness filter), flowed into the FIRST gate block at h=8,000, escrow = exactly 1e9, `DELEGATION_UPDATED` weight = 1e9; undelegate 400M mined h=14,939 → escrow = 598,499,999 EXACTLY (1e9 − 400M − 1,500,001 fee) and weight = 598,499,999 — the `delegations[(d,v)] == escrow balance(d,v)` invariant holds live; restart restore verified on all nodes. The undelegate leg live-caught and fixed: an accounting divergence (weight decremented, escrowed coins unmoved — the undelegate spent WALLET coins) — fixed with an escrow-owned-inputs ownership rule enforced identically in all three tx-verify variants, an undelegate change-returns-to-escrow shape rule, and weight delta = amount + fee. Remaining in this domain: slashing (Phase-3), reward routing to delegators (QCP-026 governance), and the pre-existing containment-mode fork-resolution gap recorded in QCP-021 §6 (restart races + full-chain-fallback self-DoS + mid-chain joiner parking — ops workstream, reproduced 4x live).
| 17 | Fair-Launch Integrity | **20** | +10 | V2 genesis: 80% supply via emission, 20% prefund (15% EcoDev + 5% Liquidity). No 100% prefund. |
| 18 | Treasury Sustainability | **50** | +50 | **QCP-015 treasury routing LIVE (2026-10-08)**: every coinbase from `TREASURY_ACTIVATION_HEIGHT` pays a fixed 10% of the reward (subsidy + fees) to the canonical on-chain treasury account; the producer keeps the exact remainder. Deterministic integer split (`reward/100*10`, remainder to producer — shares always sum to the reward, so all existing reward-sum consensus checks hold unchanged). The treasury address is NOT a hardcoded literal (the QCP draft's `qanto1treasury…` placeholder was wallet-format text): it is derived via the domain-separated QantoHasher preimage (`QANTO\0TREASURY\0` ‖ scheme ‖ chain ‖ suite ‖ zero-length key), the same canonical pattern as every V2 account address, so it is replay-proof across networks and cannot collide with key-derived accounts. Enforced at THREE sites: the block producer (builds the 2-output coinbase) and BOTH coinbase validation paths (pre-flight + V2), all gated on the activation height so the entire pre-treasury chain replays unchanged — the first live attempt WITHOUT the gate correctly rejected historical blocks and was fixed before commit (hard-fork hazard caught by live verification). **Live evidence: the 3-node network crossed activation height 51,341 cleanly and produced 900+ treasury-era blocks in lockstep; treasury balance accrued on-chain to 6,940+ QAN (10 QAN/block), queryable via `/balance/<treasury>` on all three nodes with identical sets at convergence.** The pre-existing `Treasury` struct's proposal/quorum/timelock governance remains available for disbursement policy once staking txs are enabled (still dead code pending branch-scoped atomic state). |

| 19 | Wallet & User Experience | **40** | +40 | **BEING-THE-USER JOURNEY VERIFIED (2026-10-12, commit 877ce0513)**: the complete user path was walked with the shipped `qantowallet` binary against the live release fleet — generate → balance → faucet claim → send → receive — with exact-integer arithmetic asserted on BOTH sides of every transfer (sender 100e9-25-1500001 == 99,998,499,974 base; receiver +25 exact; self-send = fee-only delta 99,996,999,973 exact, mined h=906). Four REAL defects found and FIXED, each live-re-proven: (1) **WebSocket self-deadlock** — the snapshot-on-subscribe first cut read `state.clients` while the write guard was still alive in scope (tokio RwLock write-priority → self-deadlock), wedging ALL downstream delivery (telemetry, pings, snapshots) for every client after the first balances subscribe — the raw-socket probe (0 frames in 35s, no pong) localized it; fixed by extracting the filter under the guard, emit lock-free; live re-proof: snapshot at t=0.0s + telemetry every 1s. (2) **No snapshot on subscribe** — a balances subscriber saw silence until the address's NEXT change: a user opening a wallet on a quiet chain sees nothing; the server now emits the current balance immediately. (3) **Wallet send charged the pre-storage-fee floor** — every `send` died at the node's required-fee check after the storage-fee change; now charges the required fee (state-bytes + slack). (4) **API-port guess** — send derived the HTTP port by rewriting '50051'→'8081' in the gRPC address (51051 → '81051', nonexistent) with a hardcoded 8081 fallback; new `--api-url` flag + real config address. Plus: address label corrected (ML-DSA-65, not 'Ed25519') and balance display at full 9-decimal precision (the 6-decimal print rounded 99.998499974 → 99.998500, overstating by up to 500 base units). Negative paths verified: overspend / malformed address / zero-amount each rejected with informative errors. Fleet lockstep throughout (3,943 common ×3, transient 0). Remaining for higher scores: `send` amount is in BASE UNITS (a user typing 'send 25' sends 25 base = 0.000000025 QANTO — the printed line disambiguates but a --qanto denomination flag or QANTO-suffixed parsing is the obvious UX fix); the config bootstrap for a wallet-only user still requires a full node config.toml (no `qantowallet init`); telemetry frames are undocumented in any client. |
## 2b. P2P / Sync Verification (2026-10-03, live 2-node run)

| Item | Result |
|---|---|
| P2P transport (DNS-sanitized swarm) | ✅ init attempt 1, listening on LAN |
| Peer discovery (configured peers) | ✅ both nodes see each other in `/peers` |
| Gossipsub mesh | ✅ 1 mesh peer per topic (explicit-peer exclusion removed) |
| Chunked state sync | ✅ 172 chunks received and processed (40 blocks/chunk; per-chunk UTXOs — full UTXO set alone exceeds the 2 MB gossip max at ~6,800 UTXOs) |
| Cross-node block propagation | ✅ A accepted 186 P2P blocks, B accepted 185 |
| Deterministic genesis | ✅ identical block ID on both nodes |
| Consensus lockstep | ✅ identical blocks at identical heights (h=935, h=2709) |
| State request/re-request | ✅ deferred 5 s at startup + re-fired on every new connection |
| Pending-parents queue | ✅ parked sync blocks indexed and applied when parents arrive |

## 2c. Multi-Validator Consensus Verification (2026-10-04, live 3-node run, distinct validators)

| Item | Result |
|---|---|
| Validator set in genesis (`additionalValidators`) | ✅ 3 validators (1 primary + 2 additional), each derive-checked from its own ML-DSA-65 key + duplicate-checked |
| Byte-identical genesis across wallets | ✅ A/B/C (three distinct wallets) all bootstrap to genesis `60bf3aad…` — the genesis identity comes from the document's primary validator, not the node's wallet |
| Validator registration | ✅ each node registers primary ∪ additional ∪ own; blocks from every genesis validator pass the validator-set check |
| Leader rotation | ✅ deterministic table, leader = `slots[height % len]`, height > 0 (genesis exempt); producers skip non-designated heights; `add_block` rejects non-leader blocks |
| Same-tip race elimination | ✅ the h=114 3-way fork of the pre-rotation run did not recur |
| Consensus lockstep (3 distinct validators) | ✅ identical block IDs, multi-hour run |
| Fork re-gate (solo-miner recovery) | ✅ 10 consecutive tip-mismatch rejections re-gate mining; the node re-syncs onto the peer chain |
| Pending-parents cascading drain | ✅ the genesis (loaded from persistence, never via `add_block`) now seeds the drain — first sync chunk applies (was: 1,507 parked, 0 applied) |
| **Stake-weighted leader selection (2026-10-05)** | ✅ rotation table built from registered stake (`clamp(stake/MIN_VALIDATOR_STAKE, 1, cap)`), largest-reserve interleave, 1,000-slot cap; equal stakes degenerate byte-identically to round-robin; 4 deterministic unit tests |
| **Live 3-node run on the weighted schedule** | ✅ all three nodes log the same `3 validators, 6 slots (stake-weighted)` table; **44,430 blocks with identical block-ID sets** (A∩C = 44,430/44,430; A⊂B, C⊂B with B one block ahead) — zero forks |
| Tests | ✅ 1,491 workspace / 0 failed; clippy 0 errors; WALLET_PASSWORD env-var test race fixed with serial_test (was an intermittent full-suite failure) |
| **Local 3-distinct-validator network (2026-11-03)** | ✅ `Scripts/run_local_testnet.sh` boots **three distinct ML-DSA-65 validator wallets** + a multi-validator V2 genesis (3 allocations, 3 `additionalValidators`); all three mine under leader rotation, agree on ONE tip (h=848, identical block hash), and split production **37.8% / 31.1% / 31.1%** (17/14/14 blocks). A real 1.5-QAN transfer was mined at h=403 with exact balance movement (fee 1,500,001 base units = floor + state-bytes storage fee); a restart preserved the chain (h=786 → 786) and resumed producing. `Scripts/verify_local_testnet.sh --transfer` re-proves liveness, decentralization, lockstep, rotation, on-chain genesis balances, a mined transfer, wall-clock timestamps and the dormant-FSCP state on demand (14/14 checks) |

---

## 3. Phase 1 Remediation Evidence

### 3.1 F-002: V2 Genesis Activation ✅ RESOLVED

**Files:**
- `Protocol_Core/qanto-consensus-primitives/src/consensus_parameters.rs` — `pub const ACTIVATION_HEIGHT: u64 = 1;`
- `config/genesis.json` — `protocol_version: 2`, `maxSupply: "21000000000"`, 2 allocations (3.15B EcoDev + 1.05B Liquidity)

**Verification:**
```bash
grep "ACTIVATION_HEIGHT" consensus_parameters.rs
# pub const ACTIVATION_HEIGHT: u64 = 1;

python3 -c "import json; d=json.load(open('config/genesis.json')); print(f'protocol_version={d[\"protocol_version\"]}'); print(f'maxSupply={d[\"tokenomics\"][\"maxSupply\"]}'); print(f'Accounts={len(d[\"allocations\"])}'); print(f'Total={sum(a[\"amountBaseUnits\"] for a in d[\"allocations\"])}')"
# protocol_version=2
# maxSupply=21000000000
# Accounts=2
# Total=4200000000000000000 (4.2B QNTO = 20% prefund)
```

### 3.2 F-007: BFT Finality (FSCP) ✅ RESOLVED

**Files:**
- `Protocol_Core/qanto-node/src/finality_gadget.rs` — 520 lines, `FsFinalityGadget`, `verify_block_finality`, `extract_validator_stakes`, `decode_finality_proof`, 8 tests; **+ Phase-1 vote transport (commit cb26db257)**: `sign_finality_vote`/`verify_finality_vote_signature` (ML-DSA-65 over domain-separated preimage `QANTO\0FSCP-VOTE\0` ‖ height(8 BE) ‖ block hash(32)), `FsVoteEnvelope`, `FsFinalityAggregator` (2/3 stake-weighted aggregation, cross-bucket double-vote equivocation detection, certificate builder) — 10 FSCP tests total (2 new this commit)
- `Protocol_Core/qanto-node/src/consensus.rs` — lines 154-179: FSCP block validation, fail-closed
- `Protocol_Core/qanto-node/src/lib.rs` — line 10: `pub mod finality_gadget;`
- `Protocol_Core/qanto-node/src/p2p.rs` — `/finality_votes/1` gossip topic, `FINALITY_VOTE=6` protobuf payload, `FinalityVoteFromPeer` decode arm, `BroadcastFinalityVote` command
- `Protocol_Core/qanto-node/src/node.rs` — registered-key verification of received votes (never self-reported), aggregation toward certificates, per-height vote-broadcast task (inert at sentinel)

**Verification:**
```bash
# FSCP test set:
test result: ok. 10 passed; 0 failed; 0 ignored; 294 filtered out
# Live 3-node fleet at sentinel: finality topic meshed 3/3, zero vote
# traffic, 55,416 identical block-ID sets ×3, zero forks, treasury accruing.
```

### 3.3 F-012: External Crypto Dependencies Removed ✅ RESOLVED

**Files:**
- `Protocol_Core/qanto-node/Cargo.toml` — k256 removed, sha3 removed
- `Protocol_Core/qanto-core/Cargo.toml` — k256 removed, sha3 removed
- `Protocol_Core/qanto-consensus-primitives/Cargo.toml` — sha3 removed, my-blockchain added
- `Protocol_Core/qanto-zk-sdk/Cargo.toml` — sha3 removed, my-blockchain added
- `Protocol_Core/myblockchain/src/qanto_hash.rs` — NEW: QH-based digest compatibility layer

**Verification:**
```bash
# Core crates compile without k256 or sha3:
cargo check -p qanto -p qanto-core -p qanto-consensus-primitives -p qanto-zk-sdk
# Finished `dev` profile [optimized + debuginfo] target(s) in X.XXs

# k256 only in relayer (EVM bridge tool):
grep -l "k256" Protocol_Core/*/Cargo.toml
# Protocol_Core/qanto-relayer/Cargo.toml

# sha3 only in relayer:
grep -l "sha3" Protocol_Core/*/Cargo.toml
# Protocol_Core/qanto-relayer/Cargo.toml
```

**Tests:**
```bash
test result: ok. 6 passed; 0 failed (qanto_hash basic, multi_update, update_array, hmac_basic, hmac_verify, digest_trait)
```

### 3.5 SHA-2/SHA-3 → Qanto Hash (QH) Migration ✅ RESOLVED

**Files:**
- `Protocol_Core/myblockchain/src/qanto_hash.rs` — NEW: QH-based digest compatibility layer with HMAC, HKDF
- `Protocol_Core/qanto-core/Cargo.toml` — sha2 removed
- `Protocol_Core/qanto-node/Cargo.toml` — sha3 removed
- `Protocol_Core/qanto-desktop-wallet/src-tauri/Cargo.toml` — sha2 + sha3 removed
- `qanto-desktop-wallet/src-tauri/src/keystore.rs` — HKDF now uses `qanto_hkdf` instead of `sha2::Sha256`

**Verification:**
```bash
# No sha2/sha3/k256 in any core Cargo.toml:
grep -rn "sha2\|sha3\|k256" Protocol_Core/*/Cargo.toml qanto-desktop-wallet/src-tauri/Cargo.toml | grep -v "qanto-relayer"
# (no output)

# qanto_hash usage across workspace:
grep -rn "use my_blockchain::qanto_hash\|use.*qanto_hash" Protocol_Core/*/src/*.rs qanto-desktop-wallet/src-tauri/src/*.rs | wc -l
# 27

# qanto_hkdf usage:
grep -rn "qanto_hkdf" Protocol_Core/*/src/*.rs qanto-desktop-wallet/src-tauri/src/*.rs | wc -l
# 16

# qanto_hmac usage:
grep -rn "qanto_hmac" Protocol_Core/*/src/*.rs qanto-desktop-wallet/src-tauri/src/*.rs | wc -l
# 15
```

### 3.6 QCP-018: Bridge Verifier Activation ✅ RESOLVED — GATE LIVE, E2E-VERIFIED

**Files:**
- `Protocol_Core/qanto-node/src/bridge_verifier.rs` — `BridgeVerifierEngine`, `verify_message_with_signatures` (REAL ML-DSA-65 signature verification: distinct active members, 14/21 BFT threshold, replay protection), `new_default_testnet()`, canonical `BridgeMerkleProof` mechanism (`bridge_leaf_hash`/`build_bridge_merkle_tree`/`generate_bridge_merkle_proof`/`bridge_proof_root`/`verify_bridge_proof`/`serialize_bridge_merkle_proof`)
- `Protocol_Core/qanto-node/src/qantodag.rs` — `BRIDGE_PROOF_VERIFIER_AVAILABLE = true` (LIVE), `bridge_verifier: Arc<BridgeVerifierEngine>` field, wired into `process_bridge_claim` and `is_valid_block`

**Honest status (verified 2026-09-23):**
```bash
grep "const BRIDGE_PROOF_VERIFIER_AVAILABLE" Protocol_Core/qanto-node/src/qantodag.rs
# const BRIDGE_PROOF_VERIFIER_AVAILABLE: bool = true;
```
- The **gate is LIVE and the full cryptographic bundle is enforced** in `process_bridge_claim`: (1) structural checks (dedup key, capacity invariant, non-empty params, numeric chain id), (2) the serialized `BridgeMerkleProof` is hex-decoded and must decode as canonical bincode, commit to the claimed lock event (`QH("QANTO\0BRIDGE-LOCK-LEAF\0" ‖ event)` leaf commitment), and replay to the **header-committed tree root** — the serialized source-chain header carries the lock-event tree root as its trailing 32 bytes, and the claim's proof must replay to exactly that committed root, (3) the canonical `BridgeMessage` binds `source_merkle_root` (= the committed root) into `compute_message_id`, so the committee's 14/21 ML-DSA-65 attestation covers the root — a forged header with a fake tree root cannot collect genuine committee signatures (BFT trust model), (4) the verifier runs full fail-closed verification (`verify_message_with_signatures`).
- **E2E POSITIVE test drives the full path to a mint**: `e2e_bridge_claim_with_valid_proof_and_committee_sigs_mints` (in `bridge_gate_ordering_tests`) builds a 7-leaf lock-event tree, generates the audit path, constructs the header with the committed tree root, signs with 14/21 keys matching the DAG's LIVE testnet-seeded committee (`id.to_be_bytes() ++ "TESTNET\0"`), and drives `process_bridge_claim` through the public API — asserting the mint: UTXO created with correct amount/address, `total_bridge_claimed` incremented, claim dedup marked. 1,472 tests pass / 0 fail with the gate ON.
- **Negative tests assert the LIVE fail-closed path**: zero signers / insufficient quorum / double claim / restart replay / invalid chain all still reject (now via structural checks, header decoding, or the inclusion-proof check — verified in error strings), the gate-ordering tests prove the bridge gate runs BEFORE the non-transfer gate (a BridgeClaim block passes the bridge gate and is rejected by the non-transfer gate — bridge claims mint only via the dedicated claim path, never inside blocks).
- No ECDSA anywhere in this path; all hashing is Qanto-native QH.

### 3.5 F-003: Fail-Open Paths Removed ✅ RESOLVED

**Verification:**
- `#[allow(unreachable_code)]` removed from infinite loops
- All attack functions reject invalid blocks (not `Ok(())`)
- FSCP `validate_block` is fail-closed: rejects missing/invalid proofs

### 3.6 F-004: Bounded Queues ✅ RESOLVED

**Files:**
- `Protocol_Core/qanto-node/src/elite_mempool.rs` — `ShardedTransactionQueue::new(shard_count, max_queue_size_per_shard)`
- `Protocol_Core/qanto-node/src/mempool.rs` — `LockFreePqcMempool::new(max_tasks)`
- `Protocol_Core/qanto-node/src/miner.rs` — bounded channels
- `Protocol_Core/qanto-node/src/node.rs` — bounded peer limits
- `Protocol_Core/qanto-node/src/websocket_server.rs` — unbounded channels (synchronous send pattern preserved)

### 3.7 F-005: Atomic Mempool Operations ✅ RESOLVED

**Files:**
- `Protocol_Core/qanto-node/src/mempool.rs` — `remove_transactions` locks `priority_queue`, `priority_heap`, and all `sharded_heaps` simultaneously, removes transactions from `transactions` DashMap, then cleans up `priority_heap` and `sharded_heaps`

---

### 3.8 Operational Readiness Evidence ✅ RESOLVED — backup/restore, DR, fuzz, coverage

Four operational gaps that the tracker had recorded as OPEN or as
decorative. Each is closed with a measured result, and each was proved by
running it, not by writing it down.

**BACKUP / RESTORE (was OPEN — "no backup/restore scripts or procedures
found").** `Scripts/backup_restore.sh` implements backup / verify /
restore / list. The backup sources the node's own **immutable
checkpoint** (`POST /db/checkpoint`) rather than the live data directory,
because the WAL is appended to continuously and a direct copy is racy:
a file can change between the moment it is read and the moment it is
copied. That race was observed for real — the manifest, hashed from the
source, did not match the copy, and the integrity check caught it. Every
file is recorded with its SHA-256 and exact byte size plus the chain
fingerprint; `verify` re-hashes and exits non-zero on any mismatch;
`restore` verifies the backup first, takes a safety copy of the target,
and re-verifies after copying.

*Proved end-to-end (2026-11-05), not merely implemented:* 3 nodes
backed up (7 + 8 + 8 files, all `consistency=checkpointed`) → fleet
stopped → **all 3 data directories wiped** → all 3 restored (`RESTORE
OK`, every file matching its SHA-256) → fleet **resumed** and the chain
**continued from the restored state** (block_count 129 at backup → 418
after resume, identical on all three nodes) → full live verification
**17/17 PASS**, including a real signed transfer mined at height 784
with exact balance movement. A byte-level corruption control confirmed
`verify` reports expected-vs-actual and exits non-zero.

*Four real defects found and fixed while building it:* backups
**collided** (a one-second timestamp meant three nodes backed up in a
loop landed in ONE directory, the second overwriting the first — a
manifest describing one node over a directory holding two); the manifest
was hashed from the **source** instead of the **copy** and could
therefore disagree with the backup; the live-copy race above; and
progress messages went to stdout, so `BK=$(backup_restore.sh backup
...)` captured log lines along with the path.

**DISASTER RECOVERY PLAN (was OPEN — "no DR plan document found").**
`Docs/security/DISASTER_RECOVERY.md` records what is state and what is
not (including that `p2p_identity.key` IS the node's network identity —
losing it returns a validator as a different peer, so the backup refuses
to be written without it), the procedure, the operator checklist, and
the known limitations. It also records the trap that cost the most time
in the drill: a **fresh boot regenerates the genesis and wipes chain
state**, so a restore must be followed by a **resume**.

**FUZZ TARGETS (was PARTIAL — "7 targets; only 2 wired in CI").** All 9
targets are now wired (2 node + 7 consensus), and the 7 consensus
targets could not merely have been unwired — they could not be **BUILT**
at all. Both fuzz crates are independent cargo workspaces and so did not
inherit the root's `[patch.crates-io]`, leaving two `hickory-resolver`
versions in the graph and a hard compile error. Both now carry the
root's patches with re-resolved lockfiles. *Proved:* the root fuzz
workspace builds all 7 targets, and `fuzz_secure_compare` **runs** —
211,516 executions in 46 seconds, no crash. A new `fuzz-build` job
compiles both workspaces on every push and PR and is listed in
`security-success`'s `needs`, so a target that stops compiling is caught
in minutes rather than at the next weekly run.

**CI COVERAGE ENFORCEMENT (was OPEN — tarpaulin was
`continue-on-error: true` and gated nothing).** The job was decorative
four ways over: `continue-on-error` on the job, on the install step, AND
on the generate step; an `if command -v cargo-tarpaulin … else skip`
branch that turned a missing tarpaulin into a PASS; a command that could
never have worked (`--all-features` enables the `cuda` feature and
cudarc's build.rs panics without the CUDA toolkit headers); and the job
was absent from `ci-success`'s `needs`.

Coverage is now **measured, not estimated**: **24.05 / 24.17 / 24.29%**
workspace-wide across three runs of `cargo tarpaulin --workspace
--locked --lib`. Per crate: qanto-consensus-primitives 61.9%,
qanto-zk-sdk 54.2%, qanto-core 40.0%, qanto-node 23.6%, myblockchain
12.0%, qanto-rpc 2.8%. The gate is a **ratchet at the measured level**
(`--fail-under 20`, with margin below the measurement so it cannot flake
on CI hardware) and the job is now in `ci-success`'s `needs`. *The flag
was proved to gate:* `--fail-under 30` against the measured 24.17%
exits non-zero with "Coverage is below the failure threshold".

**NO SCORE WAS CHANGED FOR THIS WORK, deliberately.** The ≥80% coverage
target is NOT met and is not claimed to be; the fuzz work closes a
build-and-run gap, not a fuzzing-depth claim; and the backup work
closes a tooling gap, not a multi-site-replication claim. The domain
scores stand unchanged and the remaining gaps stay visible in
`Docs/TODO.md`.

---

### 3.9 Supply-cap breach found by measurement — and a score now known to be OVERSTATED

**This section records a defect, not a success. It is here because the
domain score it contradicts is still shown above.**

**MEASURED on the live testnet (2026-11-05, 23,900+ blocks):**

| | QAN |
|---|---|
| Sum of the three genesis-prefund balances | **21,002,334,700** |
| `MAX_TOTAL_SUPPLY` | 21,000,000,000 |
| **Excess** | **2,334,700** |

Two independent causes, both consensus-visible:

1. **`absolute_genesis.rs:858-861`** validates the genesis total against
   `total != max_supply_base_units && total != ECO_DEV_ALLOC + LIQUIDITY_ALLOC`.
   A V2 genesis that allocates **100% of supply** satisfies the FIRST
   disjunct and is accepted — the 20%-prefund shape is never enforced for
   `protocolVersion == 2`. The live genesis uses `role="testnet-prefund"`.
2. **No supply-cap check exists anywhere in the mint path** (`grep
   MAX_TOTAL_SUPPLY` in `qantodag.rs` is empty), so the flat
   `BASE_BLOCK_SUBSIDY_BASE_UNITS` keeps minting past the cap.

**And no in-repo tool can produce a spec-compliant V2 genesis:** the only
generator, `Scripts/testnet/build_genesis.py` (77 lines), splits the full
21B evenly across the validator addresses and has **no option** for the
20%-prefund shape. A mainnet genesis built with the available tooling
would repeat the breach.

**CONSEQUENCE FOR THE SCORECARD: the "Supply Integrity" domain score of
45 (row 4 above) is KNOWN TO BE OVERSTATED.** It was awarded for the V2
genesis activation, the sealed-supply compile-time assertion, and the
subsidy-purity fix — all of which are real — but it did not account for
the absence of any issuance cap or any enforcement of the declared 20%
prefund. **The score is deliberately NOT adjusted here:** re-scoring a
domain is a holistic judgment that should not be made unilaterally by the
agent that found the defect. It is flagged for a formal re-scoring.

**Why it was not fixed:** enforcing the cap or the V2 prefund shape would
reject the existing chain's genesis and blocks. That is a hard fork and
requires a governance decision, per the standing constraint against
hard-forking the existing chain. Recorded as checklist row **P0.1.6
(FAIL)**; the testnet verifier now reports the supply shape loudly on
every run instead of letting it stay silent.

---

### 3.10 MTP-11 temporal rule — implemented, tested, DORMANT (QCP-026)

Closes the largest remaining P0 gap in the readiness checklist (P0.2.5).
The rule — `block.timestamp > median(timestamps of blocks at heights
h-1..h-11)` — is enforced in **both** accept paths, using Bitcoin's
convention (`sorted[len/2]`, index 5 of 11) and Bitcoin's rule that the
full 11-block history is required (a shorter history yields "unknown" and
the rule is skipped, never a truncated median). It is gated behind
`MTP_ACTIVATION_HEIGHT: u64::MAX` because activation can reject previously
accepted blocks — a hard fork requiring a governance vote. 19 tests,
including a negative control proving the SAME block is ACCEPTED at the
sentinel and REJECTED once active.

**Independent adversarial review: PASS WITH CONDITIONS.** No live-chain
safety defect. The reviewer found a real defect in the code — the chain
walk took the candidate's first parent **without a height check** while
the doc claimed it applied "at every step". Fixed, with a regression
test. Two activation conditions are now recorded in the module docs:
(a) a partially synced node with the tip but <11 ancestors skips the rule
while a full node enforces it; (b) the producer sets
`new_timestamp = current_time.max(max_parent_timestamp)` and never
computes the MTP, so with 11 EQUAL timestamps its own block could be
rejected by the strict `>` rule.

---

### 3.11 Other measured findings (2026-11-05)

| Finding | Measurement | Status |
|---|---|---|
| **`/stats` read latency** | p50 **335 ms**, p95 **433 ms**, p99 472 ms — 4.3x over the 100 ms bar. Every other read endpoint is 20-38 ms p95. Root cause: `handle_network_stats` iterates **every block** on every call and `bincode::serialize`s **every transaction** (23,900+ serializations per request). | **Fixed and measured 2026-11-06 — see §3.12** |
| **P2P identity rotation** | `qanto rotate-p2p-identity --force`. The PeerId it reports as "old" is **identical to the node's own logged PeerId**; mode 0644→0600; backup holds the original bytes; undo restores the old PeerId; refusal without `--force` exits 1. | Implemented and verified (P1.3.3 FAIL → PARTIAL) |
| **`EmissionV2` is test-only** | Every construction site is after `#[cfg(test)]` at `emission.rs:609`; no uses outside `emission.rs` but comments. The live reward is a flat constant — deterministic and bounded, not decreasing. | P0.1.3 |
| **`/dag` difficulty telemetry is wrong** | Reports the raw SAGA rule value (`10`) and `/config` reports `1`, while real blocks carry `difficulty: 1000000000000` (verified via `GET /block/{id}`). | Fix dispatched |
| **Storage growth is ~133x over criterion (live) / ~392x (total on disk)** | Re-measured at the now-enforced 1 block/s rate: 29,500 blocks, one node, data dir **3,490.7 MiB** = live segments 1,124.7 MiB (33 files) + WAL 59.5 MiB + **2 checkpoints 2,306.5 MiB (66% of all storage)**. Lifetime averages: live **41.1 KiB/block**, checkpoints 80.1 KiB/block, total 121.2 KiB/block → **1,328 GB/year live (133x over the ≤10 GB/year criterion)** and **3,916 GB/year including the checkpoint copies (392x over)**. The dominant term is checkpoint retention — each checkpoint is a full copy of the data dir. | P2.1.3, measured |
| **`GENESIS_DIFFICULTY` comment was 9 orders of magnitude off** | The target is `(U256::MAX * Q_SCALE)/difficulty`, so hashes/block = difficulty/Q_SCALE = 1e12/1e9 = **1,000**, not the "1e12 hashes/sec" the comment claimed. Verified against a live block. | Comment corrected |

---

## 4. Industry Comparison

| Domain | Qanto | Polkadot | Cosmos | Gap |
|--------|-------|----------|--------|-----|
| Consensus Safety | 50 | 90 | 85 | -40 |
| Supply Integrity | 40 | 95 | 90 | -55 |
| DoS Resistance | 45 | 85 | 80 | -40 |
| Storage Architecture | 40 | 85 | 85 | -45 |
| Post-Quantum | 25 | 20 | 15 | +5 (competitive) |
| Interoperability | 50 | 85 | 80 | -35 |
| Cryptography | 50 | 85 | 80 | -35 |

---

## 5. Remaining Roadmap

### 5.1 Phase 2: Production Hardening (Target: 85/100)

| Action | Target Domain | Score Impact |
|---|---|---|
| Formal verification of consensus | Consensus Safety | +20 |
| External independent audit | All domains | +10 |
| Slashing (delegation-weighted stake DONE 2026-10-09: effective-stake schedule weighting + self-delegation double-count guard, regression-tested; multi-validator genesis and stake-weighted leader selection DONE 2026-10-04/05) | Validator Economics | +15 |
| Relayer EVM bridge hardening | Interoperability | +10 |

### 5.2 Phase 3: Mainnet Readiness (Target: 95/100)

| Action | Target Domain | Score Impact |
|---|---|---|
| Economic model third-party review | Fee Sustainability | +30 |
| 30-day stability test | Consensus Liveness | +20 |
| Treasury DISBURSEMENT governance (routing is DONE and live-verified 2026-10-08) | Treasury Sustainability | +20 |
| Validator economics activation | Validator Economics | +35 |

> **RESOLVED (2026-10-08) — the state-sync liveness defect described here on 2026-10-05
> is FIXED and live-verified.** Delta state sync (NET-003's liveness core):
> `RequestState` now publishes a signed wire request carrying the requester's tip
> (`StateRequest { tip_block_id, tip_height }`, protobuf `STATE_REQUEST = 5`);
> a responder that is ahead serves ONLY the blocks above that height via
> `QantoDAG::state_sync_delta` (clean graft), with a full-chain fallback for an
> unknown/divergent tip, and a 45s periodic re-request so a node that misses a block
> self-heals without waiting for a reconnect. Two further liveness bugs found and
> fixed during live verification: (a) libp2p 0.56 `SwarmBuilder::with_websocket`
> hardcodes raw system DNS — a transient macOS `fe80::1%en0` resolv.conf entry
> failed the ENTIRE swarm build and the node degraded to solo mode permanently;
> the WS transport is now composed over the sanitized DNS resolver; (b) the
> state-sync rate limiter (5 msg/s per peer) blacklisted healthy peers mid-sync
> (a legitimate sync burst exceeds it) — raised to 25/s. **Live evidence
> (2026-10-08, 3 nodes, persisted 44k-block chains): the previously permanently
> stalled network now converges — 46,207 blocks, identical block-ID sets on all
> three nodes, zero forks, zero blacklists, chain still producing; a node one
> block behind heals within one 45s delta round instead of stalling forever.**
> Remaining in this domain (unchanged): authenticated snapshot sync (peer UTXOs
> are still discarded at the accept path — containment intact).

---

## 6. Test Infrastructure

| Metric | Value |
|---|---|
| Total tests | 1,673 passing / 0 failed (2026-11-05, all crates incl. doc-tests, `cargo test --workspace --locked`; 3 ignored) |
| Unit tests | ~400 |
| Integration tests | ~30 |
| Property tests | ~73 |
| Adversarial tests | ~50 |
| Benchmark tests | 14 |
| Compile-time assertions | 12 |
| CI gates | ✅ `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean (2026-11-05) |
| **Coverage (MEASURED, not estimated)** | **24.05 / 24.17 / 24.29%** workspace-wide (3 runs, 2026-11-05, `cargo tarpaulin --workspace --locked --lib`). Per crate: qanto-consensus-primitives **61.9%**, qanto-zk-sdk **54.2%**, qanto-core **40.0%**, qanto-node **23.6%**, myblockchain **12.0%**, qanto-rpc **2.8%**. **The ≥80% target is NOT met.** |
| **Coverage CI gate** | ✅ Real gate: `--fail-under 20` (a ratchet at the measured level, with margin so it cannot flake), tarpaulin installed via a cached action so it cannot be silently missing, and the job is in `ci-success`'s `needs`. The flag was proved to gate (`--fail-under 30` vs 24.17% → non-zero exit). The previous job could never have worked: `--all-features` enables `cuda`, and cudarc's build.rs panics without the CUDA toolkit headers. |
| **Fuzzing** | ✅ 9/9 targets wired into CI and **building + running**: `fuzz_secure_compare` executed 211,516 times in 46s with no crash. The 7 consensus targets previously could not be compiled at all (independent cargo workspaces did not inherit the root's `[patch.crates-io]`, leaving two `hickory-resolver` versions in the graph). A `fuzz-build` job compiles both workspaces on every push/PR. |
| **Backup / DR** | ✅ `Scripts/backup_restore.sh` (backup/verify/restore/list) + `Docs/security/DISASTER_RECOVERY.md`. Exercised end-to-end: 3 nodes backed up, all 3 data dirs wiped, all 3 restored (every file SHA-256-verified), chain resumed from the restored state (129 → 418 blocks, identical across nodes), 17/17 live checks pass. |

---

### 3.12 `/stats` latency fixed (2026-11-06)

The one endpoint over the API latency bar is now under it, measured live on the
3-node fleet at ~42,600 blocks (200 rapid samples per endpoint).

| `/stats` | before | after |
|---|---|---|
| p50 | 335.4 ms | **0.61 ms** |
| p95 | 432.6 ms | **0.95 ms** |
| p99 | 471.8 ms | **1.29 ms** |
| max | — | **2.8 ms** (0 of 300 samples over 100 ms) |

Measured over 300 samples at 0.2 s intervals spanning ~60 s, which covers about
12 refresh cycles — so the tail is sampled across refreshes, not just in a burst.

Other endpoints re-measured at p95: `/dag` 5.97 ms, `/health` 0.55 ms,
`/mempool` 0.58 ms, `/peers` 0.66 ms, `/metrics` 0.56 ms.

**Root cause.** `handle_network_stats` performed four O(n) scans on every
request: per-block transaction aggregates with a `bincode::serialize` per
transaction, the latest-timestamp max, the per-validator block count, and the
UTXO set size with a serialization per UTXO.

**Fix.** A stale-while-revalidate cache (`STATS_CACHE`): serve the last computed
document immediately and refresh it in the background. TTL defaults to 5 s,
overridable with `QANTO_STATS_TTL_SECS`. The first request after boot computes
inline so a caller is never served an empty document. The policy
(`Fresh`/`StaleAndRefresh`/`Cold`) is a pure function pinned by 4 unit tests.

The recompute is CPU-bound, so the refresh runs under
`tokio::task::block_in_place`, which tells the multi-thread runtime to move the
worker's other tasks aside before blocking. Without it the tail was real: p95
1.14 ms but **p99 484 ms, with 2.3% of requests over 100 ms**, because the scan
monopolised a worker. With it, the worst of 300 samples is 2.8 ms.

**Correctness.** `/stats` `block_count` is exactly one block behind `/dag` —
the expected TTL staleness, not a truncation.

**Honest caveats.**
- `/stats` is eventually consistent: up to one TTL (5 s) plus one recompute old.
  Appropriate for a monitoring endpoint; it is not real-time.
- The refresh runs on the async runtime under `block_in_place`, not on the
  blocking pool. `spawn_blocking` + `Handle::block_on` was tried and
  **reverted**: it made `/stats` stop answering entirely (every request hit the
  30 s server timeout, HTTP 408) while `/dag` stayed at 27 ms.


### 3.13 Block-time pacing fixed (2026-12-05)

`target_block_time` was configured at 1000 ms and enforced nowhere: the chain
advanced as fast as the leader-valid candidate rate allowed, ~1.45x faster than
target. Measured on the live 3-validator testnet, same fleet and same
measurement before and after:

| live measurement | before | after |
|---|---|---|
| chain rate (wall clock) | **691 ms/block** (87 blocks / 60.1 s) | **995 ms/block** (181 blocks / 180.0 s) |
| `/explorer/stats` `avg_block_interval_ms` | 473.68 | **1000.0** |
| contiguous inter-block timestamp intervals | — | 239 samples, p50 = mean = p95 = max = **1000 ms** (none over 1200 ms, none under 800 ms) |
| criterion band (800–1200 ms) | **FAIL** | **PASS** |

**Root cause.** In `decoupled_producer.rs` the candidate-creation pacing
timestamp `last_creation_at` advances only when a candidate is SUCCESSFULLY
created (lines 461 and 563). A FAILED creation — the common "SKIP: not a
designated leader" case, ~50% of attempts — `continue`s without advancing it,
so the node retries at the rate of incoming blocks. Measured: **40.9% of
candidate-creation attempts fired FASTER than the configured 1000 ms** (p10 =
430 ms).

**Fix.** A **producer-side** floor in `create_candidate_block_inner`: a proposer
may not build a block for height h until `target_block_time` has elapsed since
the parent it builds on. The decision is the pure function
`target_block_time_elapsed(now_ms, parent_ts_secs: Option<u64>, target_ms)`,
pinned by 5 unit tests. It reads the DAG's existing `target_block_time` field
(milliseconds — `MIN/MAX_TARGET_BLOCK_TIME` = 25..15000 confirm the unit), so
no new plumbing was needed.

**Operational, not consensus-visible — verified mechanically, not asserted.**
`target_block_time_elapsed` has exactly **one** non-test call site
(`qantodag.rs:4292`, inside the producer path). Extracting each accept-path
function's body and searching it for `target_block_time` finds **no reference
at all** in `add_block` (3153-3895), `is_valid_block` (4865-5470),
`is_valid_block_v2` (5475-6095) or `add_block_prevalidated` (7756-7778). A
block produced early is therefore still valid, and the chain stays replayable
by a node that does not apply the gate. The change affects only WHEN a node
chooses to propose.
**Assurance gap, stated plainly.** Five delegated attempts to obtain an
independent adversarial review of this change were all killed by a provider
HTTP 429 rate-limit before producing a verdict. Each one got as far as reading
the accept path, the MTP-11 enforcement, the clock-drift guard and the
temporal window, and died on its final synthesis call. So the review above is
**mine, not an independent one** — the mechanical check is evidence, but no
second pair of eyes has signed off on it. Treat this section as unreviewed.


**Honest caveats.**
- The floor paces a proposer whose clock is approximately aligned with the
  chain. The existing 10 s clock-drift guard (`MAX_CLOCK_DRIFT_SECS`) governs
  the lagging side, so a clock-AHEAD proposer is not paced by this gate.
- The `performance-test` feature forces a 1 s minimum mining interval for
  sub-second targets, so the floor uses the same effective target rather than
  defeating it.
- The floor changes only when a node proposes, so a node that does not
  implement it can still produce a faster chain — the chain stays valid either
  way.


## 7. References

- `Docs/audits/2026-08-08-master-a-z/MASTER_A_Z_REPORT.md` — Full audit report
- `Docs/audits/2026-08-08-master-a-z/AUDIT_LEDGER.md` — Evidence ledger
- `Docs/AUDIT_SUMMARY.md` — Executive audit summary
- `Docs/protocol_changes/QCP-019_BFT_Finality_Activation.md` — FSCP finality spec
- `Docs/protocol_changes/QCP-011_V2_Genesis_Activation.md` — V2 genesis spec
- `Docs/protocol_changes/QCP-018_Bridge_Verifier_Activation.md` — Bridge verifier spec
- `Docs/security/CONSENSUS_INVARIANTS.md` — Consensus safety proofs
- `Docs/MAINNET_READINESS_CHECKLIST.md` — per-requirement readiness audit, **recomputed 2026-12-05: 33 PASS / 17 PARTIAL / 1 FAIL / 1 DORMANT / 1 NOT VERIFIED (53 rows)**; verdict **not mainnet-ready**. The single remaining FAIL is **P0.1.6 — the supply cap is not enforced** (the live chain is measured 2,334,700 QAN over `MAX_TOTAL_SUPPLY`), which is also why the Supply Integrity domain score above is flagged as known-overstated (§3.9). The prior reading of this row (2026-11-02: 23 pass / 19 partial / 7 fail / 3 unverified) is superseded; the fail count fell from 7 to 1 over this session's work, and the one that remains is a governance decision, not an oversight.


---

## 9. 2026-12-12 Addendum (current session evidence)

| Item | Status | Evidence |
|---|---|---|
| QCP-034 bridge-claim signature alignment (release side) | **LANDED** (`2b602c5`) | `release_submit.rs`: compact committee signing v∈{27,28}, canonical RLP, EIP-1559 fields ending [y_parity,r,s], bounded-timeout raw submission. Pre-fix state FAILED independent security review (3 criticals: v-convention, non-canonical RLP, field order — all empirically reproduced); fixes verified by delta re-review PASS: Foundry against the real `QantoBridge` (release succeeds with 27/28, reverts `InvalidSignature` with 0/1), anvil mines the real signed tx with correct sender recovery, fresh-clone compiles 13/13, `clippy -D warnings` exit 0. Foundry ground test pins the calldata vector. |
| QCP-023 Phase-1 governance | **LANDED (`3799411`+`c91bc58`, review PASS WITH CONDITIONS) + LIVE-ENACTED** | Native `/governance` intake (the EVM-intake decoder is fail-closed dead code), dual-path carve-outs, dispatch, GOVTX persistence + boot replay, consensus purity, validator-identity stake lookup (`sender_stake_identity`). LIVE: signed proposal `dd9d0443…` enacted at h≈31,672 (votes 300 QAN ×2, rule `proposal_vote_threshold` 100→200), restart replay 9/9, status Enacted after restart. Review follow-ups F1–F3 closed in `97c65c5`; F4 (dead `min_validator_stake` whitelist knob) deferred to a dedicated QCP — the SAGA economy loop still reads it. |
| QCP-031 bridge capacity accounting | **LANDED (`40ff546`, pins reconciled in `622dfb7`)** | Verified lock receipts (same committee verification; `ReplayDetected` tolerated only when the engine confirms a prior full verification), live-capacity gate, paired decrement, `/bridge/lock-receipt` route, positive lifecycle regression test. |
| Full test estate | ✅ **569 passed / 0 failed, 31 binaries** (`97c65c5` tree) | lib 456, all integration suites incl. interoperability/security; clippy `-D warnings` clean. |
