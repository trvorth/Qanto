[![Status](https://img.shields.io/badge/Status-Research%20Prototype-orange?style=for-the-badge)](./Docs/ROADMAP.md)
[![CI](https://img.shields.io/github/actions/workflow/status/trvorth/Qanto/rust.yml?branch=main&label=CI&style=for-the-badge)](https://github.com/trvorth/Qanto/actions/workflows/rust.yml)
[![License](https://img.shields.io/badge/License-MIT-lightgrey?style=for-the-badge)](https://github.com/trvorth/Qanto/blob/main/LICENSE)
[![Docs](https://img.shields.io/badge/Docs-Testnet%20Guide-blue?style=for-the-badge)](https://github.com/trvorth/Qanto/blob/main/Docs/guide/testnet-guide.md)
[![Website](https://img.shields.io/badge/Website-qanto.org-667eea?style=for-the-badge)](https://qanto.org)

---

<div align="center">

# QANTO — Layer-0 Protocol Research Prototype

**Pre-release research code with ML-DSA signing, a multi-parent DAG, and experimental adaptive-control modules. Not ready for a public network or assets of value.**

[Website](https://qanto.org) · [Explorer](https://qanto.org/public/explorer/index.html) · [Whitepaper](./Docs/whitepaper/Qanto-whitepaper.pdf) · [Discord](https://discord.gg/curfp5FKWV) · [X/Twitter](https://x.com/QantoLayer0)

</div>

---

## Table of Contents

- [Overview](#overview)
- [Quickstart](#quickstart)
- [Architecture Overview](#architecture-overview)
- [Fee Model](#fee-model)
- [Post-Quantum Security](#post-quantum-security)
- [P2P Network](#p2p-network)
- [Wallet and Keys](#wallet-and-keys)
- [API Reference](#api-reference)
- [Tokenomics](#tokenomics)
- [Troubleshooting](#troubleshooting)
- [Benchmarks](#benchmarks)
- [Security](#security)
- [Contributing](#contributing)
- [License](#license)

---

## Overview

Qanto is an experimental Layer-0 codebase. The current canonical block path checks fixed-difficulty Proof-of-Work, but it does not enforce a DPoS committee certificate or Proof-of-Storage/Execution, and automatic finality is disabled. SAGA/ΩMEGA remain experimental and must not control consensus until their inputs and arithmetic are deterministic and committed.

**Key Design Principles:**
- **Post-Quantum direction** — ML-DSA signing is implemented, but sender/validator identity binding, PQ transport, migration, and independent side-channel review remain launch gates.
- **DAG research** — Multi-parent storage and deterministic tie-breaking exist; branch-scoped state, reorganization, and finality are incomplete.
- **Adaptive-control research** — SAGA contains heuristic and neural components; active consensus use is not safe.
- **Sealed allocation constants** — The 21B constants and 9-decimal scale are compile-time checked; live issuance/cap enforcement is not correct.

**Author**: trvorth (trvorth@qanto.org)

---

## Quickstart

Build and run a local testnet node in 5 commands:

```bash
# 1. Clone the repository
git clone https://github.com/trvorth/Qanto.git && cd Qanto

# 2. Build the node (release mode with infinite-strata feature)
cargo build --release --features infinite-strata

# 3. Generate your wallet
cargo run --release --bin qantowallet -- gen

# 4. View your public address and mnemonic (save the mnemonic securely)
cargo run --release --bin qantowallet -- show-keys

# 5. Start the node (clean state, connects to local testnet)
cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key --clean
```

Your node will initialize its services using the **X-PHYRUS™** pre-boot sequence and connect to the Qanto testnet.

> **Prerequisites**: Rust (via rustup, nightly pinned in `rust-toolchain.toml`), 8–16 GB RAM, 50 GB+ SSD. See the full [Testnet Guide](./Docs/guide/testnet-guide.md) for OS-specific setup (Linux, macOS, Windows).

### Prove it's real (two commands)

Boot a complete **three-validator** network with **distinct** validator
identities, then prove the chain is real — balances, blocks, time, and
decentralization:

```bash
# 1) Fresh chain: 3 distinct ML-DSA-65 wallets + multi-validator V2 genesis
./Scripts/run_local_testnet.sh start

# 2) Prove it (17 checks; add --transfer to execute one real signed transfer)
./Scripts/verify_local_testnet.sh --transfer
```

The verifier exits 0 only when everything holds: three DISTINCT validators are
registered on-chain with stake, all nodes agree on the same height **and tip
block hash**, block production rotates across the three (each 15%–55%), every
genesis allocation is on-chain, a real signed transfer is **mined** and moves
the exact balance, block timestamps are wall-clock fresh, and FSCP finality is
honestly reported **dormant** while QCP-019 sits at its activation sentinel.

Lifecycle: `Scripts/run_local_testnet.sh {start|resume|stop|status}` (`resume`
preserves the chain) or the desktop wallet's **Fleet → Simulation** tab. See
[Testnet Guide §5](./Docs/guide/testnet-guide.md#5-real-decentralized-local-testnet-one-command).

### Connect via RPC

```bash
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'
```

---

## Architecture Overview

Qanto is built around a **multi-parent DAG (Directed Acyclic Graph) combined with Proof-of-Work consensus**. Unlike linear blockchains where each block references exactly one parent, Qanto blocks reference multiple parent blocks, enabling parallel block production and higher throughput.

### DAG + PoW Consensus

```
        ┌──────────┐
        │  Genesis  │
        └────┬─────┘
             │
    ┌────────┼────────┐
    ▼        ▼        ▼
┌──────┐ ┌──────┐ ┌──────┐
│Blk A │ │Blk B │ │Blk C │  ← Parallel blocks (same height, multiple parents)
└──┬───┘ └──┬───┘ └──┬───┘
   └────────┼────────┘
            ▼
        ┌──────┐
        │Blk D │  ← References A, B, and C as parents
        └──────┘
```

**How it works:**

1. **Multi-parent references** — Each new block selects multiple parent blocks from the DAG tips, confirmed by deterministic tie-breaking rules. This allows concurrent block production without orphans.

2. **Proof-of-Work leader election** — Miners compete to solve a cryptographic puzzle using the **Qanhash** algorithm (memory-hard, GPU-optimized). The successful miner earns the right to propose the next block.

3. **Deterministic ordering** — A topological sort of the DAG provides a total transaction order, preventing double-spends without requiring a single linear chain.

4. **Parallel processing** — The DAG structure enables parallel transaction validation and Merkle computation across branches.

**Current status**: Only fixed-difficulty PoW is enforced by the canonical inbound block path. DPoS committee certificates and automatic finality are disabled. See the [Detailed Architecture](./Docs/plans/architecture-detail.md) for implementation details.

### Repository Structure

```
qanto/
├── Protocol_Core/
│   ├── qanto-node/src/       # Core node implementation (Rust)
│   │   ├── node.rs           # Main orchestration
│   │   ├── consensus.rs      # Experimental consensus helpers
│   │   ├── emission.rs       # Tokenomics & halving logic
│   │   ├── qantodag.rs       # DAG ledger & sharding
│   │   ├── p2p.rs            # libp2p networking
│   │   ├── wallet.rs         # Encrypted wallet management
│   │   ├── saga.rs           # AI governance engine
│   │   ├── zkp.rs            # Experimental zero-knowledge circuits
│   │   └── post_quantum_crypto.rs  # PQC suite
│   └── qanto-rpc/            # gRPC/JSON-RPC server
├── Frontend/
│   └── website/              # Web frontend
├── SmartContracts/
│   ├── contracts/WQNTO.sol   # Wrapped QANTO (ERC-20, 9 decimals)
│   ├── deploy_wqnto.js       # Deployment script (ethers.js)
│   ├── token-info.json       # Canonical token metadata
│   └── cex-listing-payload.json  # Draft integration metadata
└── Docs/
    ├── whitepaper/           # Academic whitepaper
    └── ROADMAP.md            # Development roadmap
```

---

## Fee Model

Qanto implements a **multi-dimensional fee model** where transaction costs depend on computational complexity, storage usage, network congestion, and optional priority.

### Formula

```
Total Fee = (Base Fee + Complexity Fee + Storage Fee) × Congestion Multiplier + Priority Fee
```

### Components

| Component | Description | Default |
|-----------|-------------|---------|
| **Base Fee** | Fixed cost for any transaction | 0.0001 QANTO |
| **Complexity Fee** | Multiplier based on operation type | 1.0x–5.0x |
| **Storage Fee** | Per-byte cost for on-chain data | 0.000001–0.00001 QANTO/byte |
| **Congestion Multiplier** | Dynamic based on network load | 1.0x–3.0x |
| **Priority Fee** | Optional tip for faster inclusion | User-defined |

### Complexity Multipliers

| Operation Type | Multiplier |
|----------------|------------|
| Simple Transfer | 1.0x |
| Smart Contract Call | 1.5x–5.0x |
| Multi-Signature | 1.2x per additional sig |
| Cross-Chain | 2.0x |
| Privacy (ZK) | 3.0x |

### Congestion Pricing

- Under 70% of target TPS: 1.0x multiplier
- 70%–100%: Linear increase to 1.5x
- Over 100%: Exponential increase (quadratic)

### Fee Distribution

| Recipient | Share |
|-----------|-------|
| Validators | 70% |
| Development Fund | 20% |
| Burn | 10% |

See the [Fee Model specification](./Docs/protocol_changes/fee-model.md) for full details.

---

## Post-Quantum Security

Qanto is **post-quantum at the authorization layer**: wallet keys, transactions,
blocks, finality votes, and bridge approvals are authorized by **ML-DSA-65**
(FIPS 204) signatures only. There are no dual/hybrid transaction signatures;
Ed25519 is retained solely for libp2p peer-identity transport (Noise XX), not
for spending authority.

### ML-DSA-65 (FIPS 204)

**ML-DSA-65** (formerly CRYSTALS-Dilithium) is the NIST-standardized
post-quantum signature algorithm, based on the Module Learning With Errors
problem. Qanto uses the pure-Rust `dilithium-rs` implementation with FIPS 204
test vectors (ML-DSA-44/65/87) and NIST ACVP vectors for ML-KEM (ML-KEM-512/768/1024).

```
Transaction / Block / Finality vote / Bridge approval
└── ML-DSA-65 Signature   ← FIPS 204, quantum-resistant (~3309 bytes)
```

### Key Parameters

| Property | ML-DSA-65 |
|----------|-----------|
| Standard | FIPS 204 |
| Security Level | NIST Level 3 |
| Public Key Size | 1952 bytes |
| Private Key Size | 4032 bytes |
| Signature Size | 3309 bytes |
| Quantum Safe | Yes |

### Cryptographic Primitives

### Cryptographic Primitives

| Algorithm | Usage | NIST Status |
|-----------|-------|-------------|
| **ML-DSA-65** | Authorizes wallets, transactions, blocks, finality votes, bridge approvals | FIPS 204 |
| **ML-KEM family** | Implemented + KAT-tested; not yet wired into a live transport (libp2p Noise is classical) | FIPS 203 family |
| **SLH-DSA/SPHINCS+ family** | Optional/fallback code; not canonical authorization | FIPS 205 family |
| **Qanhash32x** | PoW mining + txid/identity hashing (custom construction; SHA3-256 migration path tracked as protocol work) | Custom |

### Security Layers

```
┌─────────────────────────────────────────────┐
│  Application Layer (Smart Contracts, DApps)  │
├─────────────────────────────────────────────┤
│  Consensus research (active PoW; other gates incomplete) │
├─────────────────────────────────────────────┤
│  Network Layer (libp2p, WSS, P2P Mesh)       │
├─────────────────────────────────────────────┤
│  Cryptographic Layer (PQC Suite)             │
│  • ML-DSA-65 Signatures (FIPS 204)          │
│  • Ed25519 Signatures (hybrid)              │
│  • Kyber Key Encapsulation                   │
│  • SPHINCS+ Hash-Based Auth                  │
│  • Qanhash32x PoW                            │
└─────────────────────────────────────────────┘
```

---

## P2P Network

Qanto uses **libp2p** for decentralized peer-to-peer networking, providing transport-agnostic communication with built-in NAT traversal and peer discovery.

### libp2p Setup

**Default configuration:**
- **Transport**: TCP with Noise encryption
- **Peer Discovery**: mDNS (local) and Kademlia DHT (global)
- **Protocols**: Custom Qanto protocol for block and transaction propagation
- **NAT Traversal**: Automatic hole punching via libp2p's relay and identify protocols

### Network Architecture

```
┌──────────────────────────────────────────────────────┐
│                    Qanto P2P Network                   │
│                                                        │
│  ┌─────────┐    ┌─────────┐    ┌─────────┐           │
│  │ Node A  │◄──►│ Node B  │◄──►│ Node C  │           │
│  └────┬────┘    └────┬────┘    └────┬────┘           │
│       │              │              │                  │
│       └──────────────┼──────────────┘                  │
│                      │                                 │
│              ┌───────▼───────┐                         │
│              │  Kademlia DHT │  ← Peer discovery       │
│              └───────────────┘                         │
│                                                        │
│  Protocols:                                            │
│  • /qanto/block/1.0  ← Block propagation (gossipsub)   │
│  • /qanto/tx/1.0     ← Transaction broadcasting        │
│  • /qanto/sync/1.0   ← Chain synchronization           │
└──────────────────────────────────────────────────────┘
```

### Configuring P2P

```toml
p2p_address = "/ip4/0.0.0.0/tcp/30303/ws"
# Add known peers:
peers = [
    "/ip4/10.0.0.1/tcp/30303/p2p/12D3KooW...",
    "/ip4/10.0.0.2/tcp/30303/p2p/12D3KooW..."
]
```

### Peer Management

- **Automatic discovery**: mDNS on local networks, Kademlia DHT on WAN
- **Reputation tracking**: Nodes monitor peer behavior and reliability
- **Blacklisting**: Automatic detection and disconnection of misbehaving peers
- **Rate limiting**: Per-message-type rate limits prevent spam

---

## Wallet and Keys

### Key Types

| Key Type | Purpose | Storage | Required For |
|----------|---------|---------|-------------|
| **Node P2P Identity** | libp2p Noise handshake | `data/node-identity.key` | Node startup |
| **Miner Signer** | Block signing | Protected file / OS keyring | Mining |
| **User Wallet** | Funds control | Encrypted wallet file | Wallet operations |
| **Post-Quantum Keypair** | ML-DSA-65 operations | Generated per-session | PQ transaction signing |

### Creating and Managing Keys

#### CLI Wallet

```bash
# Generate new wallet (creates encrypted wallet.key)
cargo run --release --bin qantowallet -- gen

# View public address and mnemonic phrase
cargo run --release --bin qantowallet -- show-keys

# Import from mnemonic
cargo run --release --bin qantowallet -- import --mnemonic "your mnemonic phrase"
```

#### Desktop Wallet

The Tauri-based desktop wallet (`qanto-desktop-wallet/`) provides a GUI for wallet management:

```bash
cd qanto-desktop-wallet
npm install
npm run tauri dev
```

### Key Derivation

- **BIP-39** mnemonic standard for backup/recovery
- **BIP-44** derivation path for hierarchical deterministic wallets
- **Ed25519** for classical signatures
- **ML-DSA-65** for post-quantum signatures (hybrid dual-sig)

### Security

- **Encryption**: Argon2id + AES-256-GCM keystore
- **Storage**: OS standard app-data directory
- **File permissions**: 0600 on wallet files
- **No default password** — must be set by user
- **No secrets in logs**

See the [Wallet Guide](./Docs/guide/wallet-guide.md) for detailed key management documentation.

---

## API Reference

Qanto exposes multiple API interfaces for node interaction.

### JSON-RPC (Ethereum Compatible)

**Endpoint**: `http://127.0.0.1:8081/rpc` (default)

| Method | Description |
|--------|-------------|
| `eth_blockNumber` | Get current block height |
| `eth_getBalance` | Get address balance |
| `eth_sendRawTransaction` | Submit signed transaction |
| `eth_getTransactionReceipt` | Get transaction receipt |
| `eth_call` | Execute contract call (no state change) |
| `eth_getLogs` | Query event logs |
| `eth_estimateGas` | Estimate gas for transaction |

### gRPC

**Endpoint**: `127.0.0.1:50051` (default)

| Service | Description |
|---------|-------------|
| `QantoRpc` | Core blockchain operations |
| `Health` | Node health status |

| Method | Description |
|--------|-------------|
| `GetTransactionsByAddress` | Paginated address history |
| `GetBlockByHeight` | Fetch block at height |
| `GetBalance` | Query address balance |
| `SubmitTransaction` | Broadcast transaction |

### WebSocket

**Endpoint**: `ws://127.0.0.1:8081/ws` (default)

| Channel | Description |
|---------|-------------|
| `newHeads` | New block notifications |
| `newPendingTransactions` | Pending tx announcements |
| `logs` | Contract event logs |
| `syncing` | Sync status updates |

### REST API

**Endpoint**: `http://127.0.0.1:8081/api/v1/`

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/fees/current` | GET | Current fee parameters |
| `/fees/estimate` | GET | Estimate fee for tx |
| `/fees/history` | GET | Historical fee data |
| `/supply/circulating` | GET | Circulating supply |
| `/supply/total` | GET | Total supply (21B) |
| `/supply/max` | GET | Max supply (21B) |

> **Note**: Amounts, fees, and gas prices are **string-encoded base units** (u128 precision).

See the [API Reference](./Docs/guide/api-reference.md) for full endpoint documentation and examples.

### GetTransactionsByAddress

```protobuf
message AddressTransactionEntry {
  Transaction transaction = 1;
  string block_id = 2;
  uint64 block_height = 3;
  uint64 block_timestamp = 4;
  uint64 confirmations = 5;
  bool is_finalized = 6;
}
```

- `confirmations` = `latest_height - block_height + 1`
- `is_finalized` reflects stored finalized set; automatic protocol finality is currently disabled

---

## Tokenomics

### Core Parameters

| Parameter | Value |
|---|---|
| **Token Symbol** | QNTO |
| **Native Decimals** | 9 |
| **Max Supply** | 21,000,000,000 QNTO |
| **Smallest Unit per QNTO** | 1,000,000,000 base units |
| **Initial Block Reward** | Unresolved: code bases use 50 QNTO, but the live SAGA path is not consensus-safe |
| **Target Block Time** | 1.0 second |
| **Halving Period** | ~97.2 days (8,400,000 seconds) |
| **Halving Factor** | 0.999 (0.1% reduction per period) |
| **Chain ID** | `1234` (`0x4D2`) |

### Emission Status

`emission.rs` contains an integer recurrence intended to calculate `50 × 0.999^period`, subject to a remaining-supply clamp. The canonical block producer and validator do not currently use that engine; they use process-local floating SAGA state instead. The shipped genesis also allocates the full 21B while the emission counter starts at zero. Therefore no live emission schedule, security budget, or cap guarantee should be inferred from this README. See the current tokenomics audit under `Docs/audits/2026-08-08-master-a-z/`.

### WQNTO (Wrapped QANTO)

The `WQNTO` ERC-20 contract is a same-chain wrapped-native-token primitive:

| Property | Value |
|---|---|
| Contract Standard | ERC-20 (Solidity ^0.8.20) |
| Decimals | 9 (matches native QNTO) |
| Functions | `deposit()`, `withdraw()`, `transfer()`, `approve()` |
| Overflow Protection | Native Solidity 0.8.x checked arithmetic |
| Source | [`SmartContracts/contracts/WQNTO.sol`](./SmartContracts/contracts/WQNTO.sol) |

---

## DEX & CEX Integration

### For DEX Integrators

**Production integration is blocked.** QantoSwap intentionally reverts, bridge claims fail closed, and no production WQNTO address is published.

```bash
cd SmartContracts
RPC_URL=https://your-authorized-rpc PRIVATE_KEY=0x... EXPECTED_CHAIN_ID=1234 node deploy_wqnto.js
```

### For CEX Integrators

`SmartContracts/cex-listing-payload.json` is a draft artifact and is **not approved for exchange integration**.

| Endpoint | Method | Response |
|---|---|---|
| `/api/v1/supply/circulating` | GET | Plain text — circulating supply |
| `/api/v1/supply/total` | GET | Plain text — `21000000000` |
| `/api/v1/supply/max` | GET | Plain text — `21000000000` |
| `/rpc` (eth_blockNumber) | POST | JSON-RPC hex block height |

---

## Troubleshooting

### Build Issues

**RocksDB Not Found**
- Linux: `sudo apt-get install librocksdb-dev pkg-config`
- macOS: `brew install rocksdb`
- Windows: Install via vcpkg and set `ROCKSDB_LIB_DIR`

**Rust Toolchain Mismatch**
```bash
rustup show  # Verify toolchain matches rust-toolchain.toml
cargo check --workspace --locked
```

**Out of Memory During Build**
```bash
cargo build --release --jobs 2
```

### Node Startup Issues

**Node Won't Connect to Peers**
1. Verify bootnode addresses in `config.toml`
2. Check firewall: ensure P2P port is open
3. Verify `network_id = "qanto-testnet"`
4. Restart with `--clean` to reset peer cache

**Wallet Password Rejected**
- Wallet created with `WALLET_PASSWORD` env var: must set same env var on startup
- Wallet created interactively: enter same password at prompt
- Password cannot be recovered — regenerate wallet if lost

**Sync Stuck / Block Height Not Advancing**
1. Check peer connections: are any peers at higher height?
2. Restart with `--clean` to reset local state
3. Check logs for validation errors

### Mining Issues

**Mining Enabled But No Blocks Produced**
- Verify wallet address is set as `genesis_validator` in config
- Check difficulty setting (higher = harder)
- Review logs for `Block mined` messages

**GPU Mining Not Working**
- Verify OpenCL drivers installed
- Check `kernel.cl` is accessible in working directory

### Performance Issues

**High Memory Usage**
- Reduce `mining_threads` in config
- Disable mining if not needed: `mining_enabled = false`

**Slow Transaction Submission**
- Increase priority_fee for faster inclusion
- Check network congestion via `/api/v1/fees/current`

See the full [Troubleshooting Guide](./Docs/guide/troubleshooting.md) for more issues and solutions.

### Getting Help

- [Discord](https://discord.gg/curfp5FKWV) — #support channel
- [GitHub Issues](https://github.com/trvorth/Qanto/issues) — for bugs
- [SECURITY.md](./SECURITY.md) — for security vulnerabilities (private disclosure)

---

## Benchmarks

### Running Benchmarks

Qanto includes a **reproducible benchmark harness** for measuring throughput, latency, and resource utilization.

```bash
# Default benchmark: 4 validators, 120 seconds, 500 TPS target
bash tools/benchmark_harness.sh

# Custom configuration
bash tools/benchmark_harness.sh \
  --validators 8 \
  --duration 300 \
  --tx-rate 1000 \
  --output-dir benchmark-results/custom-run
```

### What It Measures

| Metric | Description |
|--------|-------------|
| **TPS** | Transactions accepted and finalized per second |
| **p50/p95/p99 Latency** | Finality latency distribution |
| **Block Propagation** | Time for blocks to reach all validators |
| **CPU/Memory** | Resource utilization per node |

### Interpreting Results

Results are written to a timestamped directory with:
- Raw metrics JSON for programmatic analysis
- Environment metadata (git commit, Rust toolchain, OS, CPU, RAM)
- Configuration parameters used

**Reproducibility contract**: An independent party must be able to re-run from the same commit and reproduce results within ±20% TPS and ±30% p99 latency.

### Criterion Benchmarks

For micro-benchmarks (mining throughput, PQC operations, storage performance):

```bash
cargo bench --workspace
```

### Scoring Rubric

Qanto is assessed against the [Layer-0 Blockchain Assessment Rubric](./Docs/scoring benchmark/layer0_rubric.md):

| Category | Weight |
|----------|--------|
| Architecture & Design | 16% |
| Cross-Chain Interoperability | 16% |
| Security Infrastructure | 20% (gating min 3.0) |
| Performance & Scalability | 16% |
| Developer Experience | 12% |
| Network Resilience | 12% |
| Data & State Management | 8% |

See the [Scoring Summary](./Docs/scoring benchmark/SCORING_SUMMARY.md) for current component scores.

---

## Security

### Reporting Vulnerabilities

We welcome responsible disclosure of security vulnerabilities:

1. **Submit privately** via [GitHub private vulnerability report](https://github.com/trvorth/qanto/security/advisories/new)
2. **Do not open a public issue** containing vulnerability details
3. **Provide sufficient technical detail** for assessment
4. **Confidentiality**: Do not disclose publicly until addressed

### Response Timeline

| Phase | Target |
|-------|--------|
| Acknowledgment | 48 hours |
| Initial Assessment | 7 calendar days |
| Status Updates | Every 7 days until remediation |
| Resolution | Next development milestone |

### Outcome Expectations

- **Accepted**: Fix prioritized, integrated, deployed in next testnet release (reporters acknowledged with consent)
- **Declined**: Detailed explanation within 14 days of assessment
- **Critical Issues**: May request collaboration with reporter and third-party auditors

### Current Status

- No formal bug bounty or guaranteed monetary reward during Phase 1
- Security infrastructure actively developing; claims subject to launch gates in `Docs/audits/`
- Independent third-party audit required before mainnet

See [SECURITY.md](./SECURITY.md) for the full security policy and legal considerations.

---

## Performance Status

No reproducible current artifact establishes sustained accepted-and-durable TPS, state-changing TPS, Layer-0 routing throughput, WAN throughput, GPU/CPU QanHash parity, or bridge-proof throughput. The configured transaction and worker counts are not measurements. The available benchmark binary currently exits before useful measurement, and the claimed 10M+/25.447M TPS figures must not be repeated until a multi-node benchmark publishes raw inputs, accepted/finalized counts, bytes, latency distributions, hardware, and failure rates.

---

## Configuration

```toml
p2p_address = "/ip4/0.0.0.0/tcp/30303/ws"
api_address = "0.0.0.0:8081"
network_id = "qanto-testnet"
chain_id = 1234
target_block_time = 1000
difficulty = 1
max_amount = 21000000000
use_gpu = false
zk_enabled = true
mining_threads = 4
mining_enabled = true
num_chains = 1
mining_chain_id = 0

[rpc]
address = "127.0.0.1:50051"

[logging]
level = "info"
```

---

## Testnet

The endpoints below are legacy metadata, not evidence of an active or launch-ready public testnet. The audited zero-budget Hugging Face topology is not suitable for a public P2P blockchain.

| Parameter | Value |
|---|---|
| Network Name | QANTO Testnet |
| Chain ID | `1234` (`0x4D2`) |
| RPC | `https://trvorth-qanto-testnet.hf.space/rpc` |
| WebSocket | `wss://trvorth-qanto-testnet.hf.space/ws` |
| Explorer | [qanto.org/public/explorer](https://qanto.org/public/explorer/index.html) |

### Add to MetaMask

```json
{
  "chainId": "0x4D2",
  "chainName": "QANTO Testnet",
  "nativeCurrency": { "name": "QNTO", "symbol": "QNTO", "decimals": 9 },
  "rpcUrls": ["https://trvorth-qanto-testnet.hf.space/rpc"],
  "blockExplorerUrls": ["https://qanto.org/public/explorer/index.html"]
}
```

---

## QANTO Desktop Wallet

### Architecture

- **Tauri + React + TypeScript** for lightweight cross-platform shell
- **Rust IPC commands** for wallet creation, unlock, signing, balance queries
- **Argon2id + AES-256-GCM keystore** for local encrypted private-key storage
- **Ed25519 + Dilithium3 dual signatures** for hybrid classical + post-quantum authorization
- **gRPC integration with `qanto-rpc`** for live balance reads and transaction history

### Build And Run

```bash
cd qanto-desktop-wallet
npm install
npm run tauri dev
npm run build
```

Default RPC: `127.0.0.1:50051`. Override with: `QANTO_RPC_ADDR="127.0.0.1:50051" npm run tauri dev`

---

## Contributing

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/my-feature`)
3. Run the applicable locked checks documented in [CONTRIBUTING.md](CONTRIBUTING.md)
4. Submit a Pull Request

See [CONTRIBUTING.md](CONTRIBUTING.md) for detailed guidelines.

---

## License

MIT License — see [LICENSE](LICENSE) for details.

---

<div align="center">

**Qanto** — Layer-0 Protocol Research Prototype

[Website](https://qanto.org) · [Explorer](https://qanto.org/public/explorer/index.html) · [X/Twitter](https://x.com/QantoLayer0) · [Discord](https://discord.gg/curfp5FKWV)

</div>
