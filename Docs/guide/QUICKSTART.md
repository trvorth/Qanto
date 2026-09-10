# QANTO Quick Start Guide

This guide walks you through installing Qanto, running a node, creating a wallet, sending your first transaction, and troubleshooting common issues.

---

## 1. Installation

### Prerequisites

| Dependency | Minimum Version | Purpose |
|-----------|----------------|---------|
| Rust | 1.78+ (nightly-2026-06-28) | Compiler & toolchain |
| Git | 2.x | Source control |
| pkg-config | — | Library detection |
| libssl-dev | — | TLS/cryptography |
| librocksdb-dev | 7.x | Persistent storage |
| clang | — | C/C++ FFI |

### Install Rust Toolchain

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default nightly-2026-06-28
rustup component add clippy rustfmt
```

### Platform-Specific Dependencies

**macOS (Homebrew):**
```bash
brew install rocksdb pkg-config openssl
```

**Linux (Ubuntu/Debian):**
```bash
sudo apt-get update
sudo apt-get install build-essential clang librocksdb-dev pkg-config libssl-dev
```

**Windows (vcpkg):**
```powershell
git clone https://github.com/Microsoft/vcpkg.git
cd vcpkg
./bootstrap-vcpkg.bat
./vcpkg integrate install
./vcpkg.exe install rocksdb:x64-windows
[System.Environment]::SetEnvironmentVariable('ROCKSDB_LIB_DIR', 'C:\path\to\vcpkg\installed\x64-windows\lib', [System.EnvironmentVariableTarget]::Machine)
```

### Build from Source

```bash
git clone https://github.com/trvorth/Qanto.git
cd Qanto
cargo build --release --features infinite-strata
```

The compiled binaries appear in `target/release/`:
- `qanto` — Full node daemon
- `qantowallet` — CLI wallet utility

### Verify Installation

```bash
cargo test --workspace --lib
# Expected: 793+ tests passing
```

---

## 2. Running a Node

### Generate a Configuration

```bash
cp config.toml.example config.toml
```

Edit `config.toml` to set your parameters:

```toml
p2p_address = "/ip4/0.0.0.0/tcp/30303/ws"
api_address = "127.0.0.1:8081"
peers = ["/ip4/<BOOTNODE_IP>/tcp/30303/ws/p2p/<PEER_ID>"]
network_id = "qanto-testnet"
genesis_validator = "<YOUR_WALLET_PUBLIC_ADDRESS>"
mining_enabled = false
data_dir = "./data"
```

### First Sync

```bash
# First run: use --clean to initialize a fresh database
cargo run --release --features infinite-strata --bin qanto -- start \
  --config config.toml \
  --wallet wallet.key \
  --clean
```

### Verify Sync Progress

```bash
# Check node stats
curl -s http://127.0.0.1:8081/stats | jq '{peer_count, block_count, tps_current}'

# Watch live sync
watch -n 3 'curl -s http://127.0.0.1:8081/stats | jq "{peer_count, block_count}"'
```

### Run as a Background Service

```bash
# Using systemd (Linux)
sudo cp DevOps/systemd/qanto.service /etc/systemd/system/
sudo systemctl enable qanto
sudo systemctl start qanto
```

---

## 3. Creating a Wallet

### CLI Wallet

```bash
# Generate a new wallet
cargo run --release --bin qantowallet -- gen

# View your public address and mnemonic
cargo run --release --bin qantowallet -- show-keys

# Import from existing mnemonic
cargo run --release --bin qantowallet -- import --mnemonic "your 24-word mnemonic phrase"
```

### Wallet Security

| Feature | Implementation |
|---------|---------------|
| Encryption | Argon2id + AES-256-GCM |
| Key Derivation | BIP-39 mnemonic, BIP-44 HD path |
| Classical Signatures | Ed25519 |
| Post-Quantum Signatures | ML-DSA-65 (hybrid dual-sig) |
| File Permissions | 0600 (owner read/write only) |
| Storage | OS standard app-data directory |

### Backup Best Practices

1. **Write down your mnemonic phrase** on paper — never store digitally
2. **Store in multiple physical locations** (e.g., safe, safety deposit box)
3. **Never share your mnemonic** — it controls all derived keys
4. **Test recovery** before funding the wallet
5. **Node identity key** (`p2p_identity.key`) is separate from wallet — back up both

---

## 4. Sending a Transaction

### Via CLI

```bash
cargo run --release --bin qantowallet -- send \
  --to "<RECIPIENT_ADDRESS>" \
  --amount 100.0 \
  --fee 0.001
```

### Via REST API

```bash
curl -X POST http://127.0.0.1:8081/api/v1/transactions \
  -H "Content-Type: application/json" \
  -d '{
    "from": "<SENDER_ADDRESS>",
    "to": "<RECIPIENT_ADDRESS>",
    "amount": "100000000000",
    "fee": "1000000",
    "signature": "<HEX_SIGNATURE>"
  }'
```

### Via gRPC

```bash
grpcurl -plaintext \
  -d '{"transaction": {"id": "tx1", "sender": "...", "receiver": "...", "amount": "100000000000"}}' \
  127.0.0.1:50051 \
  qanto.QantoRpc/SubmitTransaction
```

### Via GraphQL

```graphql
mutation {
  submitTransaction(input: {
    from: "<SENDER_ADDRESS>"
    to: "<RECIPIENT_ADDRESS>"
    amount: 100.0
    signature: "<HEX_SIGNATURE>"
  }) {
    success
    transactionId
    message
  }
}
```

### Check Transaction Status

```bash
curl -s http://127.0.0.1:8081/api/v1/transactions/<TX_HASH> | jq '{status, confirmations, block_height}'
```

---

## 5. Staking

### Current Status

**Staking is not yet available on the public testnet.**

The Qanto protocol implements a hybrid PoW/DPoS/PoS consensus mechanism. Staking functionality is planned for activation after:

1. QIP-001 through QIP-006 protocol changes are ratified
2. V2 genesis fair launch is complete
3. BFT finality gadget is activated (QCP-019)

### How Staking Will Work

- **Minimum stake:** TBD (governance-configurable)
- **Unbonding period:** 14 days
- **Reward source:** Block reward issuance (2.5 QNTO per block initially)
- **Slashing conditions:** Double-signing, extended downtime (see `Docs/security/SLASHING_CONDITIONS.md`)

### Prepare for Staking

1. Run a fully synced node
2. Ensure your wallet has a balance
3. Monitor the [Qanto Discord](https://discord.gg/curfp5FKWV) for staking announcements

---

## 6. Troubleshooting

### Build Issues

| Symptom | Solution |
|---------|----------|
| `cannot find -lrocksdb` | Install `librocksdb-dev` (Linux) or `brew install rocksdb` (macOS) |
| `failed to parse manifest` | Run `rustup show` to verify toolchain matches `rust-toolchain.toml` |
| OOM during build | Use `cargo build --release --jobs 2` |

### Node Issues

| Symptom | Solution |
|---------|----------|
| `No peers connected` | Verify bootnode addresses in `config.toml`; check firewall for port 30303 |
| `Wallet decryption failed` | Set `WALLET_PASSWORD` env var to match wallet creation password |
| Sync stuck | Restart with `--clean` flag to reset local state |
| `Block height not advancing` | Check peer connections; verify network ID matches |

### Mining Issues

| Symptom | Solution |
|---------|----------|
| No blocks produced | Verify `genesis_validator` matches your wallet address |
| GPU mining not working | Verify OpenCL drivers; check `kernel.cl` is accessible |

### Getting Help

- **Discord:** [Qanto Community](https://discord.gg/curfp5FKWV) — #support channel
- **GitHub Issues:** [github.com/trvorth/Qanto/issues](https://github.com/trvorth/Qanto/issues)
- **Security:** See `SECURITY.md` for responsible disclosure

---

## 7. Next Steps

- [Architecture Overview](../ARCHITECTURE.md)
- [RPC API Reference](RPC_API.md)
- [Validator Guide](VALIDATOR_GUIDE.md)
- [Protocol Change Proposals](../PROTOCOL_CHANGE_PROPOSALS.md)

---

*Last updated: 2026-09-10 — QANTO v1.0.0-testnet*
