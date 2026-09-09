# Frequently Asked Questions (FAQ)

## General

### What is Qanto?

Qanto is an experimental **Layer-0 blockchain research prototype** built in Rust. It combines a **multi-parent Directed Acyclic Graph (DAG)** structure with **Proof-of-Work (PoW)** consensus, aiming for parallel block production and higher throughput than traditional linear blockchains.

Unlike conventional blockchains where each block references exactly one parent, Qanto blocks reference multiple parent blocks, enabling concurrent block production without orphans. The protocol also implements a **hybrid classical + post-quantum cryptographic approach**, combining Ed25519 signatures with the NIST-standardized **ML-DSA-65** (FIPS 204) for quantum-resistant signing.

**Current status**: Qanto is a research prototype. It is **NOT SAFE FOR PRIVATE TESTNET** and is not ready for production use or assets of value. Active finality, DPoS committee certificates, and automatic finality are disabled.

---

### What consensus mechanism does Qanto use?

Qanto currently enforces **fixed-difficulty Proof-of-Work (PoW)** via the **Qanhash** algorithm (memory-hard, GPU-optimized). The canonical block path validates:

- Recomputed block IDs
- Exact fixed-difficulty PoW
- Future-time bounds
- Parent existence and height checks
- Merkle verification
- Coinbase position, signature, and distribution checks
- Transaction signature and UTXO checks
- Intra-block duplicate-input rejection

**Disabled/experimental**: DPoS committee certificates, Proof-of-Storage/Execution, automatic BFT finality, and dynamic sharding. SAGA/ΩMEGA adaptive-control modules remain experimental and must not control consensus.

---

### What is the native token?

| Property | Value |
|----------|-------|
| Symbol | QNTO |
| Native Decimals | 9 |
| Max Supply | 21,000,000,000 QNTO |
| Chain ID | `1234` (`0x4D2`) |
| Target Block Time | 1.0 second |
| Halving Period | ~97.2 days (8,400,000 seconds) |
| Halving Factor | 0.999 (0.1% reduction per period) |

**Important**: The emission schedule is currently incoherent. The genesis allocates the full 21B QANTO, while the live emission path uses mutable floating SAGA state and does not correctly enforce the cap. No live emission guarantee should be inferred.

---

## Staking & Validation

### How do I stake QANTO?

Qanto does not currently have a live staking mechanism. DPoS committee certificates and Proof-of-Storage/Execution are disabled. The validator set, staking economics, and slashing conditions are under research and require protocol changes (see QIP-001 through QIP-006 in the audit remediation roadmap).

During the testnet phase, you can run a node and mine blocks by:

1. Generating a wallet: `cargo run --release --bin qantowallet -- gen`
2. Setting your wallet address as `genesis_validator` in `config.toml`
3. Starting the node with mining enabled: `mining_enabled = true`

**Note**: Current mining rewards are not economically meaningful and the network is a valueless research environment.

---

### How do I become a validator?

Active validator registration is not implemented. The current codebase supports block production via PoW mining only. A complete validator system requires:

- Identity binding (QIP-001): Binding versioned PQ keys to validator identities
- BFT finality activation (QCP-019): Enabling deterministic finality with validator voting
- Staking economics: Defined reward distribution, slashing conditions, and eligibility proofs

---

## Rewards

### What are the mining rewards?

The configured initial block reward in code is 50 QNTO per block, with a 0.999 halving factor per ~97.2-day period. However:

- The live consensus path does **not** use the standalone integer emission engine
- The reward amount is currently derived from local floating SAGA state
- No credible security budget or sustainable reward model exists
- The genesis allocation already distributes the full 21B supply

**Bottom line**: Mining rewards on the current testnet have no economic value and are subject to change without notice.

---

### Can I earn rewards by running a node?

Running a non-mining node does not earn rewards. Only block producers (miners) receive block rewards. Future validator staking rewards require protocol changes that are not yet implemented.

---

## Performance

### How fast is Qanto?

**The responsible answer: unknown.**

The codebase contains configuration values suggesting high theoretical throughput, but:

- No reproducible sustained simple-transfer TPS has been measured
- The benchmark harness currently fails before useful measurement
- Claimed "10M+ TPS" figures are arithmetic extrapolations, not measurements
- No accepted/persisted/finalized throughput profile exists
- No WAN throughput data exists
- No state-changing TPS has been measured

A valid performance result must separately report offered, parsed, signature-valid, state-valid, accepted, persisted, propagated, and finalized rates, plus latency distributions, hardware specs, and failure rates. None of this evidence exists yet.

---

### What is the target block time?

The target block time is **1.0 second** (1000 ms). However, actual block times depend on network conditions, mining difficulty, and peer connectivity.

---

### What is the expected finality time?

**Automatic finality is disabled.** The protocol currently provides only probabilistic finality. Under normal conditions, 6 confirmations (~6 seconds) provide approximately 99.9% settlement assurance, but this is never absolute.

The proposed BFT Finality Gadget (QCP-019) would provide deterministic finality in 6-9 seconds, but it is not yet implemented.

---

## Security

### Is Qanto secure?

Qanto is a **research prototype with known security limitations**:

**Real security primitives exist:**
- ML-DSA-65 post-quantum signing (FIPS 204)
- Ed25519 classical signatures (hybrid)
- Argon2id + AES-256-GCM encrypted wallet storage
- libp2p Noise-encrypted transport
- Memory-safe Rust implementation

**Critical security gaps remain:**
- Transaction signer keys are not bound to claimed sender identities
- Block signer keys are not bound to registered validators
- The canonical hash has a trailing-zero collision vulnerability
- CPU/GPU/CUDA/Metal mining backends compute different functions
- No active finality means no cryptographic settlement guarantee
- Bridge claims are disabled; no real cross-chain verification exists
- Smart contract coverage is below production quality (42.45%)

**Evidence-based readiness score: 20/100**

---

### Is Qanto post-quantum secure?

**Partially.** ML-DSA-65 signing primitives are implemented and functional, but:
- PQ keys are not bound to sender/validator identities
- ML-KEM material exists but no production session establishment uses it
- Transport identity remains classical libp2p/Noise assumptions
- No NIST KAT/ACVP corpus or independent constant-time review completed
- No end-to-end PQ authorization certification exists

The protocol has a post-quantum direction but is not quantum-resistant end-to-end.

---

### How are vulnerabilities reported?

Submit security vulnerabilities privately:
1. Use [GitHub private vulnerability report](https://github.com/trvorth/qanto/security/advisories/new)
2. Do **not** open public issues with vulnerability details
3. Provide sufficient technical detail for assessment

**Response timeline:**
| Phase | Target |
|-------|--------|
| Acknowledgment | 48 hours |
| Initial Assessment | 7 calendar days |
| Status Updates | Every 7 days until remediation |
| Resolution | Next development milestone |

---

## Building & Development

### How do I build on Qanto?

Qanto exposes multiple API interfaces for development:

**JSON-RPC (Ethereum Compatible)**
- Endpoint: `http://127.0.0.1:8081/rpc`
- Supports: `eth_blockNumber`, `eth_getBalance`, `eth_sendRawTransaction`, `eth_getTransactionReceipt`, `eth_call`, `eth_getLogs`, `eth_estimateGas`

**gRPC**
- Endpoint: `127.0.0.1:50051`
- Services: `QantoRpc` (core blockchain operations), `Health` (node health)

**WebSocket**
- Endpoint: `ws://127.0.0.1:8081/ws`
- Channels: `newHeads`, `newPendingTransactions`, `logs`, `syncing`

**REST API**
- Endpoint: `http://127.0.0.1:8081/api/v1/`
- Endpoints: `/fees/current`, `/fees/estimate`, `/supply/circulating`, `/supply/total`, `/supply/max`

See the [API Reference](./api-reference.md) for full documentation.

---

### What smart contracts are available?

Qanto includes a Solidity contract suite:

| Contract | Status |
|----------|--------|
| WQNTO (ERC-20 wrapped token) | Deployed; same-chain wrapped native |
| QUSD (stablecoin) | Incomplete; no peg mechanism |
| QantoSwap (AMM) | Intentionally reverts; no AMM exists |
| QantoDrop (NFT airdrop) | Basic functionality; campaign controls absent |
| QantoGovernor | Incompatible parameters; no votes token wired |

**Production integration is blocked.** QantoSwap reverts, bridge claims fail closed, and no production WQNTO address is published.

---

### What SDKs are available?

- **JavaScript/TypeScript**: `sdk/javascript/` — ethers.js-compatible library
- **Python**: `sdk/python/` — REST and gRPC client

These are research-grade SDKs and should not be used for production value transfers.

---

### What are the minimum hardware requirements?

| Resource | Minimum | Recommended |
|----------|---------|-------------|
| RAM | 8 GB | 16 GB |
| Storage | 50 GB SSD | 100 GB+ SSD |
| CPU | 4 cores | 8+ cores |
| GPU | Optional (OpenCL) | For mining research |
| Network | 10 Mbps | 100+ Mbps |
| OS | Linux, macOS, Windows | Ubuntu 22.04+ |

**Prerequisites**: Rust (nightly pinned in `rust-toolchain.toml`), Node.js (v20+), pkg-config, system libraries (librocksdb, protobuf-compiler).

---

## Testnet

### How do I join the testnet?

See the [Testnet Guide](./testnet-guide.md) and [Join Testnet Guide](./join-testnet-guide.md) for step-by-step instructions.

**Quick start**:
```bash
git clone https://github.com/trvorth/Qanto.git && cd Qanto
cargo build --release --features infinite-strata
cargo run --release --bin qantowallet -- gen
cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key --clean
```

---

### Is there a testnet token faucet?

A faucet contract exists in the Solidity suite for testing purposes. It is not deployed to any public network with economic value. Testnet QNTO has no real-world value.

---

### Can I add Qanto Testnet to MetaMask?

```json
{
  "chainId": "0x4D2",
  "chainName": "QANTO Testnet",
  "nativeCurrency": { "name": "QNTO", "symbol": "QNTO", "decimals": 9 },
  "rpcUrls": ["https://trvorth-qanto-testnet.hf.space/rpc"],
  "blockExplorerUrls": ["https://qanto.org/public/explorer/index.html"]
}
```

**Note**: The testnet endpoints are legacy metadata. No active public testnet with value is confirmed running.

---

## Getting Help

### Where can I get support?

- [Discord](https://discord.gg/curfp5FKWV) — #support channel
- [GitHub Issues](https://github.com/trvorth/Qanto/issues) — for bugs
- [GitHub Discussions](https://github.com/trvorth/Qanto/discussions) — for questions

### How do I contribute?

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/my-feature`)
3. Run checks documented in [CONTRIBUTING.md](../CONTRIBUTING.md)
4. Submit a Pull Request

See [CONTRIBUTING.md](../CONTRIBUTING.md) for detailed guidelines.

---

### Where is the whitepaper?

[Qanto Whitepaper](../whitepaper/Qanto-whitepaper.pdf) — academic whitepaper describing the protocol design.

### Where is the roadmap?

[Roadmap](../ROADMAP.md) — development roadmap and milestone tracking.

### Where can I read the security audit?

The master A-to-Z engineering audit is available at `Docs/audits/2026-08-08-master-a-z/`. The final verdict is **NOT SAFE FOR PRIVATE TESTNET** with an evidence-based score of 20/100.
