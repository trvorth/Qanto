# Qanto Validator Guide

> **Version:** 0.1.0 (Pre-Release)  
> **Last Updated:** 2026-09-06  
> **Status:** Research codebase — not safe for testnet

---

## Table of Contents

1. [Overview](#overview)
2. [Prerequisites](#prerequisites)
3. [Hardware Requirements](#hardware-requirements)
4. [Network Requirements](#network-requirements)
5. [Staking](#staking)
6. [Running a Validator](#running-a-validator)
7. [Rewards](#rewards)
8. [Slashing Conditions](#slashing-conditions)
9. [Monitoring](#monitoring)
10. [Troubleshooting](#troubleshooting)

---

## Overview

Qanto uses a **hybrid consensus mechanism** combining four layers:

| Layer | Role | Description |
|-------|------|-------------|
| **PoW** | Leader Election | Permissionless block production via Qanhash |
| **DPoS** | Finality Helper | Validators sign finality proofs for sub-second settlement |
| **PoSe** | Resource Proof | Validates storage and execution capacity |
| **SAGA** | AI Governance | Dynamic parameter adjustment and threat mitigation |

Validators participate in DPoS finality and must maintain stake, uptime, and honest behavior.

---

## Prerequisites

Before running a validator, ensure you have:

- **Rust toolchain** (latest stable, `rustup`)
- **Cargo** package manager
- **OpenSSL** development libraries
- **Clang** (for RocksDB compilation)
- A **Qanto wallet** with PQ-bound identity (ML-DSA-65 keys)
- Minimum stake (see [Staking](#staking))
- Static IP address or reliable DNS

---

## Hardware Requirements

### Minimum

| Component | Specification |
|-----------|---------------|
| **CPU** | 4 cores, 2.5 GHz+ (x86_64 or ARM64) |
| **RAM** | 16 GB DDR4 |
| **Storage** | 500 GB NVMe SSD (10,000+ IOPS) |
| **Network** | 100 Mbps symmetric, <50ms latency |
| **GPU** | Optional (CPU-only Qanhash supported) |

### Recommended

| Component | Specification |
|-----------|---------------|
| **CPU** | 8+ cores, 3.5 GHz+ (AMD EPYC / Intel Xeon) |
| **RAM** | 32 GB DDR4 ECC |
| **Storage** | 1 TB NVMe SSD (100,000+ IOPS) |
| **Network** | 1 Gbps symmetric, <10ms latency |
| **GPU** | NVIDIA RTX 3080+ or Apple M1/M2 (Metal) |

### Storage Growth

The Qanto ledger uses **RocksDB** with the following column families:

- `blocks` — Full block data
- `transactions` — Transaction index
- `utxos` — UTXO set
- `accounts` — Account state cache
- `validators` — Validator stake records
- `state_roots` — Block height to state root mapping
- `checkpoints` — Periodic snapshots

> **Note:** The UTXO set grows linearly with transaction volume. Plan for 100+ GB/year at moderate load.

---

## Network Requirements

| Requirement | Value |
|-------------|-------|
| **Inbound Ports** | 4001 (P2P), 8080 (API), 50051 (gRPC) |
| **Outbound Ports** | All (for peer discovery) |
| **Peers** | 50+ for mainnet stability |
| **Bandwidth** | 10 TB/month estimated |
| **NAT** | Must be publicly reachable or use UPnP |

---

## Staking

### Minimum Stake

| Parameter | Value | Description |
|-----------|-------|-------------|
| `STAKE_AVERAGE_BASELINE` | 50,000 QAN | Average baseline for validator classification |
| `STAKE_SIGNIFICANT_THRESHOLD` | 200,000 QAN | Threshold for "Beneficial" classification |
| `MIN_TX_FEE` | 100 base units | Minimum transaction fee |

> **Note:** The codebase does not enforce a hard minimum stake for validator registration. However, validators with stake below `STAKE_AVERAGE_BASELINE` and low performance are classified as **Malicious** by SAGA heuristics.

### Staking Transaction

```rust
// TransactionKind::Stake
// Fields: amount, validator_address, lockup_period
```

### Delegation

Delegators can stake to validators via `TransactionKind::Delegate`. Delegated stake counts toward validator weight in DPoS finality.

### Unstaking

- `TransactionKind::Unstake` initiates unbonding
- Unbonding period: **not yet enforced** in current codebase (see audit finding PTG-05)
- During unbonding, stake does not earn rewards

---

## Running a Validator

### 1. Build from Source

```bash
git clone https://github.com/qanto/qanto.git
cd qanto
cargo build --release -p qanto-node
```

### 2. Generate Validator Identity

```bash
# Generate PQ-bound keypair
cargo run -p qanto-node -- wallet generate

# Output: 24-word BIP-39 seed + ML-DSA-65 keypair
# Address derived via: hash_v2(pubkey, Domain::Account, chain_id)
```

### 3. Configure Node

Create `config.toml`:

```toml
[network]
network_id = "qanto-testnet"
chain_id = 1234
genesis_validator = "your-64-char-hex-address"

[p2p]
address = "/ip4/0.0.0.0/tcp/4001"
peers = ["/ip4/bootnode.qanto.org/tcp/4001/p2p/..."]

[api]
address = "0.0.0.0:8080"

[rpc]
address = "0.0.0.0:50051"

[mining]
enabled = true
adaptive_mining_enabled = false
target_block_time = 600000  # milliseconds
mining_threads = 0          # 0 = auto (cpus - 1)
use_gpu = false

[mempool]
capacity = 100000
max_size_bytes = 1073741824  # 1 GB
max_age_secs = 3600

[storage]
data_dir = "./data"
block_cache_size_mb = 128
write_buffer_size_mb = 64

[logging]
level = "info"
format = "json"
```

### 4. Start the Node

```bash
./target/release/qanto-node --config config.toml
```

### 5. Verify Validator Registration

```bash
# Check validator status
curl http://localhost:8080/info

# Expected response includes:
# - validator_count
# - your address in validators list
```

---

## Rewards

### Block Reward

| Parameter | Value |
|-----------|-------|
| **Base Reward** | 50 QAN per block |
| **Decimal Precision** | 9 (1 QAN = 1,000,000,000 base units) |
| **Coinbase Address** | `0x0000...0000` (64-char hex zero address) |

### Emission Schedule

Qanto uses an **asymptotic reduction curve** (not halving):

```
Reward(t) = InitialReward × 0.999 ^ (elapsed_seconds / 8,400,000)
```

| Parameter | Value |
|-----------|-------|
| **Reduction Interval** | 8,400,000 seconds (~97.2 days) |
| **Reduction Factor** | 0.999 (0.1% reduction per interval) |
| **Initial Reward** | 50 QAN |

### Reward Multiplier

SAGA adjusts rewards based on validator performance:

```rust
// Clamped between 0.1x and 2.0x
cached_multiplier = avg_performance.clamp(QANTO_SCALE / 10, QANTO_SCALE * 2);
```

### Fee Revenue

Validators also earn transaction fees:

| Amount Tier | Fee Rate |
|-------------|----------|
| < 1,000,000 QAN | 0% |
| 1,000,000 – 10,000,000 QAN | 1% |
| 10,000,000 – 100,000,000 QAN | 2% |
| > 100,000,000 QAN | 3% |

**Minimum fee:** 100 base units (0.000000001 QAN)

### Green Mining Bonus

Validators with verified carbon offset credentials receive **Karma**, which:
- Reduces transaction priority fees
- Increases reputation score in DPoS selection

---

## Slashing Conditions

> **⚠️ Warning:** The current codebase has **limited slashing enforcement**. Finality is disabled (audit finding PTG-05), and slashing logic is primarily heuristic via SAGA classification.

### Classification-Based Penalties

```rust
fn classify_validator_behavior(metrics: &ValidatorMetrics) -> BehaviorClassification {
    if metrics.historical_performance < 0.2 && metrics.stake_amount < 50_000 {
        BehaviorClassification::Malicious
    } else if metrics.historical_performance > 0.9 
        && metrics.stake_amount >= 200_000 
        && metrics.has_poco_credentials {
        BehaviorClassification::Beneficial
    } else {
        BehaviorClassification::Neutral
    }
}
```

### Slashing Triggers

| Condition | Evidence | Penalty |
|-----------|----------|---------|
| **Downtime** | Missing heartbeats (>30s) | Reduced reward multiplier |
| **Double Signing** | Conflicting block signatures | Stake slashing (not yet enforced) |
| **Invalid Block** | Failed V2 validation | Block rejected, reputation loss |
| **Low Performance** | <20% performance score | Malicious classification |
| **Eclipse Attack** | Fixed topic exploitation | Peer blacklist (24h TTL) |

### Appeal Process

1. **Governance Proposal:** Submit via `QantoGovernor` contract
2. **Timelock:** 48-hour review period
3. **Voting:** Token holders vote on appeal
4. **Execution:** If approved, stake is restored via `QantoTGE`

> **Note:** The appeal process is managed through the `QantoGovernor` and `QantoTimelock` Solidity contracts in `SmartContracts/`.

---

## Monitoring

### Prometheus Metrics

```
http://localhost:8080/metrics/prometheus
```

### Key Metrics

| Metric | Description |
|--------|-------------|
| `qanto_validator_count` | Active validators |
| `qanto_block_height` | Current chain height |
| `qanto_tps` | Transactions per second |
| `qanto_mempool_size` | Pending transactions |
| `qanto_peer_count` | Connected peers |

### WebSocket Events

```javascript
const ws = new WebSocket('ws://localhost:8080/ws');
ws.onmessage = (event) => {
    const data = JSON.parse(event.data);
    // Types: block, transaction, health, mempool
};
```

---

## Troubleshooting

### Common Issues

| Issue | Cause | Solution |
|-------|-------|----------|
| **Sync stalled** | Peer disconnect | Check `peers` config, restart node |
| **Low hashrate** | CPU-only mining | Enable GPU (`use_gpu = true`) |
| **High memory** | UTXO set growth | Increase RAM, enable pruning |
| **Block rejection** | Invalid PQ signature | Regenerate validator keys |
| **RPC timeout** | Thread pool exhaustion | Increase `mining_threads` |

### Log Levels

```toml
[logging]
level = "debug"  # for troubleshooting
format = "json"
```

---

## See Also

- [Architecture Reference](../../ARCHITECTURE.md)
- [System Overview](../../OVERVIEW.md)
- [Slashing Conditions](../security/SLASHING_CONDITIONS.md)
- [Developer Guide](DEVELOPER_GUIDE.md)
