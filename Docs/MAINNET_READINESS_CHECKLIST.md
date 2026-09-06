# Qanto Mainnet Readiness Checklist

> **Document Version:** 1.0  
> **Last Updated:** 2026-09-06  
> **Target:** Qanto Protocol Mainnet Launch  
> **Scope:** Safety, Liveness, Scalability, Optimization  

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
| P0.1.1 | Genesis supply matches declared cap (210,000,000 QAN) | `total_supply == 21000000000` (in smallest unit) at block 0 | ☐ TBD |
| P0.1.2 | No unauthorized mint paths exist in emission logic | All `mint` functions gated by consensus rules; no test-only backdoors in release | ☐ TBD |
| P0.1.3 | Emission schedule is deterministic and monotonic decreasing | Block reward function verified by symbolic execution or formal proof | ☐ TBD |
| P0.1.4 | No integer overflow in supply arithmetic | All supply math uses `checked_add`/`checked_sub` or `u128` with overflow tests | ☐ TBD |
| P0.1.5 | Genesis balances sum to total supply | `sum(genesis_balances) + genesis_validator_reward == total_supply` | ☐ TBD |

### P0.2 Consensus Safety

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.2.1 | Block validation is deterministic across all nodes | Same block + same state → same result on 3+ independent implementations or fuzzing | ☐ TBD |
| P0.2.2 | Fork choice rule is unambiguous | Longest-chain rule (or selected-state-parent) has no ties in practice; tie-breaking is deterministic | ☐ TBD |
| P0.2.3 | No consensus nondeterminism in state transitions | All state transitions use deterministic ordering (BTreeMap, sorted vecs) | ☐ TBD |
| P0.2.4 | QanHash PoW verification is constant-time | Verification does not branch on secret data | ☐ TBD |
| P0.2.5 | Block timestamp validation prevents manipulation | `block.timestamp > median(past_11_timestamps)` and `block.timestamp < local_time + 2h` | ☐ TBD |
| P0.2.6 | Replay protection is chain-specific | Transactions include `chain_id`; cross-chain replay impossible | ☐ TBD |
| P0.2.7 | Post-quantum signatures (Dilithium) are verified before state mutation | Signature check precedes nonce/balance checks in tx validation pipeline | ☐ TBD |

### P0.3 Determinism

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P0.3.1 | No floating-point in consensus-critical code | `f32`/`f64` usage absent from consensus, emission, and state transition paths | ☐ TBD |
| P0.3.2 | No `SystemTime::now()` in consensus | All time sources are block-derived or deterministic | ☐ TBD |
| P0.3.3 | No randomness in consensus (unless VDF-based) | `rand` not used in block validation or state transition | ☐ TBD |
| P0.3.4 | Serialization is canonical | All consensus types use deterministic serialization (no HashMap iteration order) | ☐ TBD |
| P0.3.5 | OMEGA state uses fixed-point arithmetic | All OMEGA calculations use `u128` fixed-point, no float conversion | ☐ TBD |

---

## P1 — Liveness Requirements

### P1.1 DoS Resistance

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.1.1 | Mempool has bounded memory | `mempool_max_size_bytes` enforced; oldest txs evicted under pressure | ☐ TBD |
| P1.1.2 | Transaction validation is O(1) or O(log n) per tx | No O(n²) loops in tx validation; benchmarked at 10k tx/s | ☐ TBD |
| P1.1.3 | P2P message rate limits are enforced | Per-peer rate limits; no single peer can saturate node | ☐ TBD |
| P1.1.4 | Block size has hard cap | `MAX_BLOCK_SIZE` enforced; blocks exceeding cap rejected | ☐ TBD |
| P1.1.5 | API request timeouts are configured | All HTTP/gRPC endpoints have ≤30s timeout | ☐ TBD |
| P1.1.6 | Connection limits are enforced | Max P2P connections configurable; default ≤100 | ☐ TBD |

### P1.2 Economic Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.2.1 | Transaction fees prevent free spam | Minimum fee > cost of validation; fee market exists | ☐ TBD |
| P1.2.2 | Block reward covers honest mining cost | Reward ≥ electricity + hardware depreciation at target hashrate | ☐ TBD |
| P1.2.3 | No MEV extraction without proposer compensation | MEV-aware ordering or proposer fee sharing implemented | ☐ TBD |
| P1.2.4 | Difficulty adjustment prevents timestamp attacks | Dampened adjustment (e.g., ±10% per retarget) | ☐ TBD |

### P1.3 Key Security

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P1.3.1 | Validator keys stored encrypted at rest | Wallet file encrypted with Argon2id + AES-256-GCM | ☐ TBD |
| P1.3.2 | P2P identity keys are non-extractable | Ed25519 keypair generated in-process; never logged | ☐ TBD |
| P1.3.3 | Key rotation is supported | Validator can rotate keys without slashing | ☐ TBD |
| P1.3.4 | No keys in environment variables or config files | Keys loaded from encrypted files or HSM only | ☐ TBD |

---

## P2 — Scalability Requirements

### P2.1 Storage Sustainability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.1.1 | State pruning is available | UTXO set can be pruned; archival nodes optional | ☐ TBD |
| P2.1.2 | Snapshot sync is supported | New nodes can sync from snapshot + recent blocks | ☐ TBD |
| P2.1.3 | Storage growth is bounded | ≤10 GB/year at target throughput | ☐ TBD |
| P2.1.4 | Checkpoint rotation is configured | Max 2 checkpoints; old checkpoints garbage collected | ☐ TBD |
| P2.1.5 | WAL is bounded | Write-ahead log size capped; checkpointed regularly | ☐ TBD |

### P2.2 Network Scalability

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P2.2.1 | GossipSub mesh is tuned | `mesh_n=4`, `mesh_n_low=2`, `mesh_n_high=8` for target peer count | ☐ TBD |
| P2.2.2 | Block propagation is sub-second | 95th percentile block propagation <1s at 100 peers | ☐ TBD |
| P2.2.3 | Kademlia DHT is functional | Peer discovery works without centralized bootstrap | ☐ TBD |
| P2.2.4 | Bandwidth is bounded | Configurable bandwidth limits; default ≤10 Mbps | ☐ TBD |

---

## P3 — Optimization Requirements

### P3.1 Throughput

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.1.1 | Parallel transaction verification | `parallel_verification_threads` ≥ 4; tx verification parallelized | ☐ TBD |
| P3.1.2 | Batch transaction processing | `tx_batch_size=500`; blocks filled efficiently | ☐ TBD |
| P3.1.3 | Adaptive batching under load | `adaptive_batch_threshold` triggers larger batches when mempool is full | ☐ TBD |
| P3.1.4 | GPU mining is optional | `use_gpu=false` by default; GPU acceleration available for miners | ☐ TBD |

### P3.2 Latency

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.2.1 | Target block time is 1s | `target_block_time=1000ms`; actual within ±20% | ☐ TBD |
| P3.2.2 | API response time <100ms | 95th percentile for read endpoints | ☐ TBD |
| P3.2.3 | Mempool propagation <500ms | Transactions reach 90% of nodes within 500ms | ☐ TBD |

### P3.3 Developer Experience

| # | Requirement | Pass/Fail Criteria | Status |
|---|-------------|-------------------|--------|
| P3.3.1 | JSON-RPC is available | `/rpc` endpoint on port 8081 | ☐ TBD |
| P3.3.2 | GraphQL is available | GraphQL endpoint with schema introspection | ☐ TBD |
| P3.3.3 | WebSocket subscriptions work | Block, mempool, and health subscriptions functional | ☐ TBD |
| P3.3.4 | Prometheus metrics are exposed | `/metrics/prometheus` endpoint with consensus, P2P, and mempool metrics | ☐ TBD |
| P3.3.5 | Structured logging is configurable | Log level configurable via config; JSON format available | ☐ TBD |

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

---

## Sign-off

| Role | Name | Date | Signature |
|------|------|------|-----------|
| Lead Engineer | | | |
| Security Auditor | | | |
| Operations Lead | | | |
| Product Owner | | | |

---

## References

- `ARCHITECTURE.md` — Full protocol architecture
- `AUDIT_FINAL_REPORT.md` — A-Z engineering audit (2026-09-04)
- `AUDIT_LEDGER.md` — Audit findings ledger
- `AUDIT_DONT_ATTACK_SURFACE.md` — Attack surface analysis
- `DevOps/docker/README.md` — Docker deployment guide
- `DevOps/docker/config/config.toml` — Reference configuration
