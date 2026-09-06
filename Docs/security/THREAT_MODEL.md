# QANTO Protocol — Comprehensive Threat Model

**Version**: 2.0
**Date**: September 2026
**Scope**: Protocol Core (`qanto-node`, `qanto-core`, `qanto-consensus-primitives`), Bridge, Governance, Cryptographic primitives, P2P Network
**Audience**: Security auditors, protocol reviewers, node operators

---

## 1. System Architecture Overview

QANTO is a DAG-based L1 blockchain with hybrid PoW/PoS consensus. The following subsystems are in scope:

| Subsystem | Module | Key Files |
|-----------|--------|-----------|
| Consensus | Hybrid PoW/PoS with SAGA scoring | `qantodag.rs`, `consensus.rs`, `saga.rs` |
| Cryptography | EVM-compatible secp256k1 + Post-Quantum (Dilithium/Falcon) | `qanto_native_crypto.rs`, `post_quantum_crypto.rs`, `transaction.rs` |
| Bridge | Cross-chain asset transfer (Ethereum ↔ QANTO) | `interoperability.rs`, `qantodag.rs` (bridge claims) |
| Tokenomics | Fixed 21B supply, emission schedule with halving | `emission.rs`, `lib.rs` (constants) |
| Storage | Custom LSM-tree with WAL, segment files | `qanto_storage` crate, `persistence.rs` |
| Networking | libp2p-based P2P with gossip | `p2p.rs`, `node.rs` |
| Governance | Stake-weighted voting, delegation, slashing | `qantodag.rs` (governance handlers) |
| API Surface | REST, GraphQL, WebSocket, IPC, JSON-RPC | `node.rs`, `graphql_server.rs`, `websocket_server.rs`, `ipc_server.rs` |
| V2 Primitives | Canonical record encoding, V2 hashing, identity | `qanto-consensus-primitives` crate |

### Data Flow

```
External TX (EVM/PQ) → Mempool → Block Producer → DAG → Finalization → Persistence
                                                    ↑
Bridge Claim (ETH) → Relayer Signatures → Quorum Check → UTXO Mint
```

---

## 2. Trust Boundaries

### Boundary 1: Network ↔ Node
- **P2P Layer**: All inbound blocks and transactions from peers are untrusted.
- **API Layer**: All HTTP/WS/IPC endpoints are publicly exposed and accept arbitrary input.

### Boundary 2: Mempool ↔ Consensus
- Transactions in the mempool have been syntactically validated but are not yet state-validated.
- Block producers select transactions from the mempool and must re-validate during block construction.

### Boundary 3: Bridge ↔ Native Chain
- Bridge claims originate from external chains (Ethereum). The relayer signature quorum is the sole trust anchor.
- The bridge is collateral-capped: claims exceeding `total_bridge_locked` are rejected.

### Boundary 4: Validator ↔ Validator
- Each validator is assumed to be independently adversarial.
- Consensus safety relies on a 2/3 (67%) stake-weighted quorum for finality.

---

## 3. Attack Vectors & Mitigations

### 3.1 Sybil Attacks

**Description**: An attacker creates a large number of fake identities (nodes/validators) to gain disproportionate influence over the network, consensus, or governance.

**Attack Scenarios**:
1. **P2P Sybil**: Attacker floods the network with malicious peers to eclipse honest nodes.
2. **Validator Sybil**: Attacker splits stake across many small validators to evade concentration detection.
3. **Governance Sybil**: Attacker creates many small stake holders to influence governance votes.

**Mitigations**:
| Mitigation | Implementation | Status |
|------------|---------------|--------|
| **Stake-weighted consensus** | 67% quorum required for finality; influence proportional to stake | ✓ Implemented |
| **Minimum stake threshold** | Validators must meet minimum stake requirement to participate | ✓ Implemented |
| **Identity derivation** | AccountIdV2 = hash_v2(DomainV2::AccountId, chain_id, schema, pubkey) | ✓ Implemented |
| **P2P connection limits** | Maximum peer connections per IP/subnet | Partial |
| **Peer scoring** | libp2p peer scoring to deprioritize low-reputation peers | Partial |

**Residual Risk**: P2P layer does not fully stake-gate peer connections. A Sybil attacker could eclipse a node with many low-cost peers. Mitigation: implement stake-weighted peer selection.

---

### 3.2 DDoS Attacks

**Description**: An attacker floods the network, node, or API with excessive requests to degrade performance or cause downtime.

**Attack Scenarios**:
1. **Network Flood**: Attacker sends massive volume of invalid transactions/blocks to exhaust bandwidth.
2. **API Flood**: Attacker targets REST/GraphQL endpoints with high request rates.
3. **Mempool Flood**: Attacker floods mempool with low-fee transactions to displace legitimate ones.
4. **Storage Flood**: Attacker creates many small UTXOs to bloat the state.

**Mitigations**:
| Mitigation | Implementation | Status |
|------------|---------------|--------|
| **Rate limiting** | Governor-based rate limiter on all REST endpoints | ✓ Implemented |
| **Transaction size limits** | Maximum transaction size enforced in mempool admission | ✓ Implemented |
| **Block weight limits** | `max_block_weight: 1_000_000` in consensus parameters | ✓ Implemented |
| **Mempool fee minimum** | Minimum gas price required for mempool inclusion | ✓ Implemented |
| **Connection limits** | Maximum concurrent connections per peer | Partial |
| **Request timeouts** | API request timeouts to prevent resource exhaustion | ✓ Implemented |

**Residual Risk**: No formal verification of rate limiter correctness under adversarial conditions.

---

### 3.3 Eclipse Attacks

**Description**: An attacker isolates a target node by controlling all of its peer connections, allowing the attacker to feed the node a filtered/censored view of the blockchain.

**Attack Scenarios**:
1. **Node Eclipse**: Attacker monopolizes all inbound/outbound connections of a validator node.
2. **Validator Eclipse**: Attacker isolates a validator to prevent it from participating in consensus.
3. **Bridge Eclipse**: Attacker isolates bridge relayers to prevent claim processing.

**Mitigations**:
| Mitigation | Implementation | Status |
|------------|---------------|--------|
| **Diverse peer selection** | Random peer selection across IP ranges | Partial |
| **Persistent peers** | Configurable trusted peers that cannot be eclipsed | ✓ Implemented |
| **Peer rotation** | Periodic peer rotation to prevent long-term eclipse | Partial |
| **Inbound connection minimum** | Minimum number of inbound connections required | Not implemented |
| **Network diversity** | Encourage geographically distributed node deployment | Operational |

**Residual Risk**: P2P layer does not enforce stake-weighted peer selection. Eclipse attacks remain feasible for well-resourced attackers.

---

### 3.4 Long-Range Attacks

**Description**: An attacker with historical stake (or compromised old keys) attempts to rewrite historical blocks by creating an alternative chain from a past block.

**Attack Scenarios**:
1. **Stake Reuse**: Attacker who once held significant stake uses old keys to create an alternative chain.
2. **Checkpoint Bypass**: Attacker creates a longer alternative chain that bypasses recent checkpoints.
3. **History Rewrite**: Attacker rewrites deep history to alter state or transaction history.

**Mitigations**:
| Mitigation | Implementation | Status |
|------------|---------------|--------|
| **Finalized block immutability** | Finalized blocks are never reverted or removed | ✓ Implemented |
| **Checkpoint system** | Periodic checkpoints for light client verification | Partial |
| **Finality gadget** | 67% quorum finality prevents deep reorgs | ✓ Implemented |
| **Key rotation** | Validator key rotation reduces exposure window | Operational |
| **Slashing on equivocation** | 30% stake slashing for double-signing | ✓ Implemented |

**Residual Risk**: Long-range attacks on very deep history (>1000 blocks) are theoretically possible if an attacker acquires a majority of historical keys. Mitigation: implement periodic finality checkpoints.

---

### 3.5 Nothing-at-Stake Attacks

**Description**: In PoS systems, validators may be incentivized to sign on multiple forks simultaneously because signing is costless, potentially preventing consensus finality.

**Attack Scenarios**:
1. **Multi-fork signing**: Validator signs blocks on multiple forks to maximize reward chances.
2. **Equivocation for profit**: Validator deliberately creates conflicting blocks to earn rewards on whichever fork wins.
3. **Cartel formation**: Group of validators collude to sign on multiple forks.

**Mitigations**:
| Mitigation | Implementation | Status |
|------------|---------------|--------|
| **Equivocation detection** | Detection in `add_block` for conflicting blocks at same height | ✓ Implemented |
| **Slashing** | 30% stake slashing for equivocation | ✓ Implemented |
| **Finality requirement** | Blocks must be built on to count toward finality | ✓ Implemented |
| **Reward withholding** | Rewards withheld until finality is achieved | Partial |

**Residual Risk**: Coordinated cartel of >33% stake could theoretically sign on multiple forks without immediate detection. Mitigation: implement real-time equivocation monitoring.

---

### 3.6 Consensus Attacks

| Threat | Description | Mitigation | Tested |
|--------|-------------|------------|--------|
| **51% Attack** | Attacker with majority stake attempts to finalize blocks | 67% quorum requirement (not 50%) | `test_stake_concentration` |
| **Equivocation (Double-Signing)** | Validator signs two conflicting blocks at same height | Equivocation detection in `add_block`; 30% stake slashing | `test_byzantine_double_signing_slashing` |
| **Forged Coinbase** | Validator inflates block reward beyond emission schedule | Reward mismatch check against `calculate_block_reward()` | `test_byzantine_forged_coinbase_reward` |
| **Invalid Merkle Root** | Validator mutates Merkle root to hide tx manipulation | Recomputed and compared in `add_block` | `test_byzantine_invalid_merkle_root` |

---

### 3.7 Bridge Attacks

| Threat | Description | Mitigation | Tested |
|--------|-------------|------------|--------|
| **Bridge Drain** | Attacker submits claims exceeding collateral | Claim amount checked against `total_bridge_locked` | `test_bridge_drain_attempts` |
| **Forged Relayer Signatures** | Attacker submits claims with invalid relayer sigs | ECDSA recovery + validator set membership check | Yes (integrated) |
| **Double-Claim** | Same source TX hash claimed twice | `processed_bridge_claims` DashSet; persisted across restarts | Yes (Sprint 7) |
| **Quorum Bypass** | Insufficient relayer signatures accepted | Strict stake-weighted quorum enforcement (testnet bypass removed) | Yes (Sprint 7) |

---

### 3.8 Economic Attacks

| Threat | Description | Mitigation | Tested |
|--------|-------------|------------|--------|
| **Stake Concentration** | Single entity accumulates >67% stake | Governance monitoring; 67% threshold is mathematically sound | `test_stake_concentration` |
| **Delegation Cartel** | Delegators concentrate power to one validator | Delegation properly debits delegator balance; effective stake tracked | `test_delegation_cartels` |
| **Reward Farming** | Stake-then-immediately-unstake to farm rewards | Unstake cooldown enforced (10 epoch minimum) | `test_reward_farming` |
| **Inflation Bug** | Emission schedule produces tokens beyond 21B cap | `Emission::update_supply` rejects if `current_supply + amount > TOTAL_SUPPLY` | Compile-time assertion + runtime check |

---

### 3.9 Storage & Persistence Attacks

| Threat | Description | Mitigation | Tested |
|--------|-------------|------------|--------|
| **WAL Corruption** | Appended garbage or truncated WAL on crash | WAL replay discards corrupted tail; intact records recovered | `test_wal_tail_corruption_recovery`, `test_wal_mid_record_corruption_recovery` |
| **Segment Corruption** | Tampered `.qdb` segment files | Magic number validation; corrupted segments skipped | `test_segment_file_corruption_detection` |
| **Crash Consistency** | Abrupt termination without shutdown | WAL replay recovers unflushed memtable entries | `test_crash_consistency` |

---

### 3.10 API / Input Validation Attacks

| Threat | Description | Mitigation |
|--------|-------------|------------|
| **RLP Parsing Exploits** | Malformed EVM transactions crash the node | Length checks, item count validation, fuzz-tested |
| **Oversized Transactions** | Giant payloads exhaust memory | Transaction size limits in mempool admission |
| **Rate Limiting Bypass** | Flood API endpoints | Governor-based rate limiter on all REST endpoints |
| **JSON-RPC Injection** | Malicious method calls | Method whitelist; parameter validation |

---

## 4. Cryptographic Primitives

### 4.1 EVM Transaction Signatures (secp256k1)

| Property | Implementation |
|----------|---------------|
| Curve | secp256k1 via `k256` crate |
| Signature format | ECDSA with Recovery ID (EIP-155 / EIP-1559) |
| Replay protection | `chain_id` embedded in RLP signing payload |
| Malleability | **High-S rejection** enforced — signatures with `s > n/2` are rejected |
| Key recovery | `VerifyingKey::recover_from_prehash()` |

**Attack surface**: RLP parsing of raw transaction bytes. Fuzz targets exist at `fuzz/fuzz_targets/fuzz_tx_parsing.rs`.

### 4.2 Post-Quantum Signatures (Block Signing)

| Property | Implementation |
|----------|---------------|
| Algorithm | CRYSTALS-Dilithium (ML-DSA) via `pqcrypto-dilithium` |
| Usage | Block header signing, coinbase transaction signing |
| Key format | `QantoPQPublicKey` / `QantoPQPrivateKey` |

**Attack surface**: PQ key generation and signing correctness. Key sizes are verified on deserialization.

### 4.3 Hash Functions

| Hash | Usage |
|------|-------|
| `qanto_hash` (custom) | Block IDs, Merkle roots, content addressing |
| Keccak-256 | EVM sender recovery, bridge message hashing |
| SHA3-256 (V2) | V2 canonical record hashing via `hash_v2()` |

### 4.4 V2 Hash Frame Construction

```
Layout: QANTO-V2 || suite:u16 || domain:u16 || chain:u32 || schema:u16 || payload_length:u64 || payload
```

- **Domain separation**: Each hash domain has a unique code preventing cross-domain collisions
- **Chain ID binding**: Prevents cross-chain replay of V2 records
- **Schema versioning**: Allows future schema evolution without breaking existing hashes

---

## 5. Security Parameters & Rationale

### 5.1 Consensus Parameters

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| **Quorum threshold** | 67% (2/3) | Byzantine fault tolerance: tolerates up to 1/3 malicious validators |
| **Equivocation slash** | 30% of stake | Sufficient to deter double-signing while not being overly punitive |
| **Unstake cooldown** | 10 epochs | Prevents reward farming while allowing reasonable liquidity |
| **Block interval** | 15,000 ms (15s) | Balance between throughput and finality time |
| **Max block weight** | 1,000,000 | Prevents resource exhaustion from oversized blocks |
| **Difficulty adjustment** | ±25% per window | Prevents dramatic difficulty swings while allowing adaptation |
| **Median time past window** | 11 blocks | Bitcoin-style median time past for timestamp validation |
| **Future timestamp drift** | 2,000 ms (2s) | Prevents timestamp manipulation while allowing clock skew |

### 5.2 Cryptographic Parameters

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| **EVM signature curve** | secp256k1 | EVM compatibility, well-studied security |
| **PQ signature algorithm** | ML-DSA-65 (Dilithium3) | NIST standardized, 128-bit post-quantum security |
| **PQ public key length** | 1,952 bytes | ML-DSA-65 public key size |
| **Hash function (V2)** | SHA3-256 | NIST standardized, 128-bit security |
| **Hash frame magic** | `QANTO-V2` (8 bytes) | Domain separation from other protocols |
| **Chain ID** | `0x51414E54` ("QANT") | Unique chain identifier for replay protection |

### 5.3 Network Parameters

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| **Max peer connections** | Configurable | Prevents resource exhaustion |
| **Rate limit (REST)** | Governor-based | Prevents API abuse |
| **Transaction size limit** | Enforced in mempool | Prevents memory exhaustion |
| **Mempool minimum fee** | Configurable | Prevents spam transactions |

---

## 6. Invariants

The following invariants must hold at all times:

1. **Supply Invariant**: `emission.current_supply + all_unmined_rewards == TOTAL_SUPPLY` (21B QNTO)
2. **Finality Invariant**: A finalized block is never reverted or removed from `finalized_blocks`
3. **Quorum Invariant**: No block is finalized unless validators representing ≥ 67% stake have built on its chain
4. **UTXO Conservation**: For every non-coinbase transaction, `sum(inputs) == sum(outputs) + fee`
5. **Equivocation Detection**: If a validator signs two different blocks at the same height on the same chain, the second is rejected and the validator is slashed
6. **Bridge Solvency**: `sum(all_outstanding_claims) <= total_bridge_locked`
7. **Delegation Balance**: `delegator.balance` is debited when delegating; effective stake is self_stake + delegated_stake
8. **Cooldown Enforcement**: Unstaking requires `current_epoch >= stake_epoch + COOLDOWN_EPOCHS`
9. **Canonical Record Ordering**: Fields must be in strictly increasing ID order
10. **Hash Frame Integrity**: V2 hash frames must include all header fields (magic, suite, domain, chain_id, schema, payload_length)

---

## 7. Known Residual Risks

### 7.1 Upstream Dependency Risks
- **`k256` / `generic-array`**: Deprecation warnings on `as_slice()`. Functionally safe but should track upgrades.
- **`pqcrypto-dilithium`**: NIST standardization is finalized (ML-DSA); library tracks the standard but binding update cadence should be monitored.

### 7.2 Not Yet Addressed
- **MEV / Front-Running**: Transaction ordering within blocks is currently FIFO. No commit-reveal or encrypted mempool.
- **Sybil Resistance at P2P Layer**: Peer connections are not stake-gated. A Sybil attacker could eclipse a node with many low-cost peers.
- **Time Manipulation**: Block timestamps are self-reported by validators. Median timestamp checks are not enforced beyond basic ordering.
- **Smart Contract Vulnerabilities**: If/when EVM execution is enabled, contract-level vulnerabilities become in-scope.

### 7.3 Operational Risks
- **Single-Binary Architecture**: All subsystems run in one process. A panic in one module can crash the entire node.
- **No Formal Verification**: Consensus and finality logic are tested but not formally verified (e.g., TLA+, Coq).

---

## 8. Security Testing Coverage

| Test Suite | File | Tests | Coverage Area |
|------------|------|-------|---------------|
| Fuzz Testing | `fuzz/fuzz_targets/` | 2 targets | TX parsing, bridge proofs |
| Byzantine Simulation | `byzantine_tests.rs` | 4 tests | Double-signing, forged rewards, invalid Merkle, bad coinbase sig |
| Partition Simulation | `partition_tests.rs` | 4 tests | 60/40, 70/30, 34/33/33 partitions + healing |
| Economic Attack | `economic_attack_tests.rs` | 4 tests | Stake concentration, delegation cartels, reward farming, bridge drain |
| Corruption Recovery | `corruption_tests.rs` | 4 tests | WAL tail, WAL mid-record, segment corruption, crash consistency |
| Security Core | `security_tests.rs` | Multiple | EVM signature recovery, high-S rejection, chain_id replay |
| V2 Primitives | `qanto-consensus-primitives/tests/` | Multiple | Canonical record encoding, V2 hashing, identity derivation |
| Soak Testing | `Scripts/soak_test.sh` | 1 harness | Multi-hour resource monitoring under load |

**Total adversarial test coverage**: 20+ dedicated tests across 5 test files + fuzz targets + soak harness.

---

## 9. Recommendations for External Auditors

1. **Start with `qantodag.rs`** (~5300 lines). This is the monolithic state machine containing block validation, finalization, bridge claim processing, governance, and reward calculation. Most critical paths flow through `add_block()`.

2. **Focus areas**:
   - `add_block()` → block validation, equivocation detection, reward calculation
   - `process_bridge_claim()` → relayer signature recovery, quorum check, collateral cap
   - `finalize_blocks()` → stake-weighted quorum calculation, finality determination
   - `process_delegate()` / `process_unstake()` → balance accounting, cooldown enforcement

3. **Verify the 67% quorum math**: Ensure the finality calculation correctly handles rounding, especially with non-uniform stake distributions.

4. **Check emission arithmetic**: All calculations use `u128` fixed-point with `SCALE = 1e9`. Verify no overflow or precision loss in reward calculation and halving logic.

5. **Bridge trust model**: The bridge relies entirely on relayer signature quorum. Verify that the recovered Ethereum addresses correctly map to the validator set and that stake weighting is applied accurately.

6. **V2 Primitives**: Verify canonical record encoding/decoding correctness, hash frame construction, and identity derivation. These are the foundation for V2 consensus safety.
