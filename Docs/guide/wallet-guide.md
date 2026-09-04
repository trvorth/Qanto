# Wallet and Key Management

## Key Types

| Key Type | Purpose | Storage | Required For |
|----------|---------|---------|-------------|
| **Node P2P Identity** | libp2p Noise handshake | `data/node-identity.key` | Node startup |
| **Miner Signer** | Block signing | Protected file / OS keyring | Mining |
| **User Wallet** | Funds control | Encrypted wallet file | Wallet operations |
| **Post-Quantum Keypair** | ML-DSA-65 operations | Generated per-session | PQ transaction signing |

## Separation Principle

1. **Node identity key ≠ Wallet key** — P2P identity never controls funds
2. **Miner signer ≠ Wallet key** — Miner signer loaded only when mining enabled
3. **No automatic wallet creation** — Wallet commands are explicit

## Creating a Wallet

### CLI Wallet (`qantowallet`)

```bash
# Generate new wallet
cargo run --release --bin qantowallet -- gen

# View public address and mnemonic
cargo run --release --bin qantowallet -- show-keys

# Import from mnemonic
cargo run --release --bin qantowallet -- import --mnemonic "your mnemonic phrase"
```

### Desktop Wallet

The Tauri-based desktop wallet provides a GUI for wallet management. See [Qanto Desktop Wallet Guide](qds-wallet-guide.md).

## Wallet Security

- **Encryption**: Argon2id + AES-256-GCM keystore
- **Storage**: OS standard app-data directory
- **File permissions**: 0600 on wallet files
- **No default password** — must be set by user
- **No secrets in logs**

## Key Derivation

- **BIP-39** mnemonic standard for backup/recovery
- **BIP-44** derivation path for hierarchical deterministic wallets
- **Ed25519** for classical signatures
- **ML-DSA-65** for post-quantum signatures (hybrid dual-sig)

## Key Import Formats

- Raw private key (Ed25519)
- BIP-39 mnemonic phrase
- Encrypted wallet file (`.key`)

## Node Identity Key

Generated automatically on first run if not present:
```
data/node-identity.key
```

This key identifies your node on the P2P network and has no relation to wallet funds.
