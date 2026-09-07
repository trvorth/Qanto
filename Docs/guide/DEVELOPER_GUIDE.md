# Qanto Developer Guide

> **Version:** 0.1.0 (Pre-Release)  
> **Last Updated:** 2026-09-06  
> **Status:** Research codebase — APIs subject to change

---

## Table of Contents

1. [Overview](#overview)
2. [Getting Started](#getting-started)
3. [Network Architecture](#network-architecture)
4. [RPC API Reference](#rpc-api-reference)
5. [Smart Contract Development](#smart-contract-development)
6. [Transaction Types](#transaction-types)
7. [SDK Overview](#sdk-overview)
8. [Wallet Integration](#wallet-integration)
9. [Cross-Chain Bridge](#cross-chain-bridge)
10. [Testing](#testing)

---

## Overview

Qanto is a **Layer-0 protocol** with EVM compatibility, post-quantum security, and AI governance. Developers can:

- Build **dApps** using Solidity smart contracts
- Interact via **gRPC, REST, GraphQL, and WebSocket**
- Bridge assets from Ethereum/BSC
- Participate in governance via on-chain proposals

---

## Getting Started

### Prerequisites

- Node.js 18+ (for frontend/tooling)
- Rust toolchain (for node interaction)
- Hardhat or Foundry (for smart contracts)
- `qanto-cli` (optional wallet tool)

### Quick Start

```bash
# Clone repository
git clone https://github.com/qanto/qanto.git
cd qanto

# Start local node
cargo run -p qanto-node -- --config DevOps/docker/config/config.toml

# Check node info
curl http://localhost:8080/info
```

---

## Network Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                        Application Layer                         │
│         dApp / QantoWallet / EVM AMMs / Carbon Registry         │
└──────────────────────────────────┬──────────────────────────────┘
                                   │ gRPC / JSON-RPC
┌──────────────────────────────────▼──────────────────────────────┐
│                      Protocol Core (Layer-0)                     │
│  ┌──────────────────────────────────────────────────────────┐   │
│  │                    Consensus Engine                       │   │
│  │        PoW Leader Election + DPoS Byzantine Finality     │   │
│  └────────────────────────────────┬─────────────────────────┘   │
│                                   │                              │
│  ┌────────────────────────────────▼─────────────────────────┐   │
│  │                   Synaptic DAG Ledger                     │   │
│  │          Topological Sorting + Linearized Shards          │   │
│  └────────────────────────────────┬─────────────────────────┘   │
│                                   │                              │
│  ┌────────────────────────────────▼─────────────────────────┐   │
│  │                   SAGA AI Governance                      │   │
│  │         Anomalous Threat Mitigation & Auto-Scaling        │   │
│  └──────────────────────────────────────────────────────────┘   │
└──────────────────────────────────┬──────────────────────────────┘
                                   │ P2P Mesh Gossip
┌──────────────────────────────────▼──────────────────────────────┐
│                       Cryptographic Core                         │
│    Dilithium Signatures + Kyber Key Exchange + Qanhash GPU      │
└─────────────────────────────────────────────────────────────────┘
```

---

## RPC API Reference

### REST Endpoints

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/info` | GET | Node version, chain_id, peers |
| `/balance/{addr}` | GET | Balance + UTXOs |
| `/utxos/{addr}` | GET | Spendable UTXOs |
| `/transaction` | POST | Submit single transaction |
| `/submit-transactions` | POST | Batch submit transactions |
| `/block/{id}` | GET | Block details |
| `/dag` | GET | DAG snapshot |
| `/health` | GET | Readiness probe |
| `/mempool` | GET | Mempool contents |
| `/analytics/dashboard` | GET | SAGA analytics |
| `/metrics` | GET | Prometheus exposition |
| `/metrics/prometheus` | GET | Prometheus format |
| `/rpc` | POST | JSON-RPC 2.0 proxy |

### gRPC Endpoints

| Method | Request | Response | Description |
|--------|---------|----------|-------------|
| `GetBalance` | `{address}` | `{base_units}` | Account balance |
| `GetUtxos` | `{address}` | `{utxos[]}` | Spendable UTXOs |
| `SubmitTx` | `{tx_bytes}` | `{tx_id, accepted}` | Mempool submission |
| `GetBlock` | `{height/hash}` | `{block}` | Block query |
| `GetNetworkStats` | `{}` | `{stats}` | Health metrics |
| `SubscribeBlocks` | (stream) | `BlockSummary` | Real-time blocks |
| `SubscribeTransactions` | `{address}` | `TransactionUpdate` | Address activity |

### GraphQL

```
http://localhost:8080/graphql
```

### WebSocket

```
ws://localhost:8080/ws
```

**Event Types:**
- `block` — New block mined
- `transaction` — Transaction confirmed
- `health` — Network health update
- `mempool` — Mempool size change

### JSON-RPC 2.0

```bash
curl -X POST http://localhost:8080/rpc \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "method": "qanto_getBalance",
    "params": {"address": "your-address"},
    "id": 1
  }'
```

---

## Smart Contract Development

### Supported Contracts

| Contract | File | Purpose |
|----------|------|---------|
| **WQNTO** | `WQNTO.sol` | Wrapped QANTO (ERC-20, 9 decimals) |
| **QUSD** | `QUSD.sol` | Pegged stablecoin |
| **QantoGovernor** | `QantoGovernor.sol` | DAO governance |
| **QantoTGE** | `QantoTGE.sol` | Token generation event |
| **QantoTimelock** | `QantoTimelock.sol` | Vesting schedules |
| **QantoSwapFactory** | `QantoSwapFactory.sol` | AMM factory |
| **QantoSwapRouter** | `QantoSwapRouter.sol` | AMM router |
| **QantoFaucet** | `QantoFaucet.sol` | Testnet faucet |
| **QantoDrop** | `QantoDrop.sol` | Airdrop distribution |
| **SentinelNFT** | `SentinelNFT.sol` | Validator NFT |

### Hardhat Setup

```bash
cd SmartContracts
npm install
npx hardhat compile
npx hardhat test
```

### Deploy

```javascript
const hre = require("hardhat");

async function main() {
    const WQNTO = await hre.ethers.getContractFactory("WQNTO");
    const wqnto = await WQNTO.deploy();
    await wqnto.deployed();
    console.log("WQNTO deployed to:", wqnto.address);
}

main().catch(console.error);
```

### EVM Compatibility

- **Chain ID:** 1234 (testnet)
- **Block Gas Limit:** Dynamic (SAGA-adjusted)
- **Precompiles:** EIP-196, EIP-197 (alt_bn128)
- **Opcode Support:** Full Shanghai + Cancun

---

## Transaction Types

### UTXO Model

```rust
pub struct Input {
    tx_id: String,      // Previous output txid
    output_index: u32,  // Index in that tx's outputs
}

pub struct Output {
    address: String,     // 64-char hex (PQ address in V2)
    amount: u128,        // Base units (1 QAN = 1e9)
}
```

### Transaction Kinds

| Kind | Purpose | Fee | Coinbase |
|------|---------|-----|----------|
| `Coinbase` | Block reward | 0 | Yes |
| `Transfer` | QAN transfer | Tiered | No |
| `Stake` | Validator stake | Tiered | No |
| `Unstake` | Unbond stake | Tiered | No |
| `Delegate` | Delegated stake | Tiered | No |
| `Vote` | Governance vote | Tiered | No |
| `Proposal` | Governance proposal | Tiered | No |
| `BridgeLock` | Cross-chain lock | Tiered | No |
| `BridgeClaim` | Cross-chain claim | Tiered | No |
| `AirdropClaim` | Token claim | Tiered | No |

### V2 Transaction Format (QIP-001)

```rust
TransactionEnvelopeV2 {
    body: TransactionBodyV2 {
        sender: AccountIdV2,      // = hash_v2(pubkey, Domain::Account, chain_id)
        receiver: AccountIdV2,
        amount, fee, gas_limit,
        inputs: Vec<Input>,
        outputs: Vec<Output>,
        nonce: u64,               // Replay protection
        chain_id: u32,
    },
    signing: TransactionSigningV2 {
        signer_pk: QantoPQPublicKey,  // ML-DSA-65
        signature: QantoPQSignature,  // Over hash_v2(body)
    }
}
```

### Fee Calculation

```rust
pub fn calculate_dynamic_fee(amount: u128) -> u128 {
    let rate = if amount < 1_000_000 * Q_SCALE { 0 }      // 0%
                else if amount < 10_000_000 * Q_SCALE { 10_000_000 } // 1%
                else if amount < 100_000_000 * Q_SCALE { 20_000_000 } // 2%
                else { 30_000_000 };                        // 3%
    amount * rate / QANTO_SCALE
}
```

**Minimum fee:** 100 base units  
**Minimum gas:** 21,000

---

## SDK Overview

### qanto-core

Core Rust primitives:

- `qanto_native_crypto.rs` — ML-DSA-65, Kyber KEM
- `qanto_storage.rs` — RocksDB wrapper
- `qanto_serde.rs` — Serialization protocols
- `protocol_identity.rs` — PQ address derivation

### qanto-rpc

gRPC communication layer:

- Protobuf schemas: `qanto.proto`
- Server: `server.rs`
- Generated code: `generated/`

### qanto-zk-sdk

Zero-knowledge proof circuits:

| Circuit | Status | Purpose |
|---------|--------|---------|
| `QanHashZK` | Stub | Prove PoW without revealing nonce |
| `BridgeProof` | Mock | Bridge merkle proof |
| `CarbonCred` | Stub | Prove CO₂ offset validity |

### qanto-relayer

Cross-chain relayer daemon:

- Bridges Ethereum Sepolia → Qanto
- Generates ZK proofs of lock events
- Mints wrapped assets on destination chain

### qanto-desktop-wallet

Tauri + React desktop wallet:

- `keystore.rs` — Encrypted wallet storage (SQLite + AES)
- `tx.rs` — Transaction building/signing
- `wallet.ts` — Frontend wallet state

---

## Wallet Integration

### Key Derivation

| Path | Algorithm |
|------|-----------|
| Seed → Root | BIP-39 (24 words) + PBKDF2 |
| Root → Account | ML-DSA-65 keypair per account |
| Account → Address | `hash_v2(pubkey, Domain::Account, chain_id)` |

### Creating a Wallet

```bash
cargo run -p qanto-node -- wallet generate
```

### Sending a Transaction

```bash
cargo run -p qanto-node -- wallet send \
  --to "recipient-address" \
  --amount 1000000000 \
  --fee 100
```

---

## Cross-Chain Bridge

### Architecture

```
Qanto (Source)                    Ethereum/BSC (Target)
┌─────────────────┐              ┌─────────────────┐
│ BridgeLock tx   │── Event ──►  │ Bridge Contract │
│ (amount, dest)  │   (indexed)  │ lock()          │
└─────────────────┘              └────────┬────────┘
                                          │
                    ZK Proof (NOT YET)    │
                    ┌─────────────────────┘
                    ▼
         ┌─────────────────────┐
         │ BridgeClaim tx      │
         │ (merkle proof,      │
         │  nullifier, amount) │
         └─────────────────────┘
```

### Bridge Status

| Component | Status |
|-----------|--------|
| `BridgeLock` tx | ✅ Implemented |
| Event emission | ✅ Implemented |
| ZK Proof Verifier | ❌ Not implemented |
| Nullifier Set | ❌ Mock only |
| Atomic Claim | ❌ Fail-open |

> **⚠️ Warning:** The bridge is **not launchable**. The ZK proof verifier is missing (`BRIDGE_PROOF_VERIFIER_AVAILABLE = false`).

---

## Testing

### Unit Tests

```bash
cargo test -p qanto-node
cargo test -p qanto-core
cargo test -p qanto-rpc
```

### Integration Tests

```bash
# Run all integration tests
cargo test --all

# Run specific test
cargo test -p qanto-node -- dag_mining_test
```

### Test Files

| File | Purpose |
|------|---------|
| `blockchain_mining_tests.rs` | Mining loop tests |
| `dag_mining_test.rs` | DAG mining tests |
| `adaptive_difficulty_tests.rs` | Difficulty adjustment |
| `ultra_performance_benchmark.rs` | Throughput benchmarks |
| `saga_assistant.rs` | SAGA decision logic |

### Performance Test Feature

```bash
cargo build --features performance-test
```

Enables:
- Sub-second block intervals
- Reduced difficulty
- Fast mining loops

---

## Configuration Reference

```toml
[network]
network_id = "qanto-testnet"
chain_id = 1234
genesis_validator = "64-char-hex-address"

[p2p]
address = "/ip4/0.0.0.0/tcp/4001"
peers = ["/ip4/bootnode/tcp/4001/p2p/..."]

[api]
address = "0.0.0.0:8080"

[rpc]
address = "0.0.0.0:50051"

[mining]
enabled = true
adaptive_mining_enabled = false
target_block_time = 600000  # ms
mining_threads = 0          # 0 = auto
use_gpu = false
zk_enabled = false

[mempool]
capacity = 100000
max_size_bytes = 1073741824  # 1GB
max_age_secs = 3600

[storage]
data_dir = "./data"
block_cache_size_mb = 128
write_buffer_size_mb = 64

[logging]
level = "info"
format = "json"
```

---

## Feature Flags

| Feature | Enables | Default |
|---------|---------|---------|
| `infinite-strata` | `InfiniteStrataNode`, ISNM service | ❌ |
| `zk` | Full arkworks ZK circuits | ❌ |
| `performance-test` | Low difficulty, fast intervals | ❌ |
| `default` | Core node, no exotic features | ✅ |

---

## See Also

- [Architecture Reference](../../ARCHITECTURE.md)
- [System Overview](../../OVERVIEW.md)
- [Validator Guide](VALIDATOR_GUIDE.md)
- [Slashing Conditions](../security/SLASHING_CONDITIONS.md)
