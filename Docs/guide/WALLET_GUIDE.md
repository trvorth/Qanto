# Qanto Wallet Setup and Management Guide

> **Version:** 1.0.0
> **Last Updated:** 2026-09-10
> **Status:** Research codebase — not safe for testnet
> **Related:** [Wallet and Key Management](wallet-guide.md) | [QantoWallet CLI](qantowallet-guide.md) | [Security Best Practices](./SECURITY_BEST_PRACTICES.md) | [Key Management](../security/KEY_MANAGEMENT.md)

---

## Table of Contents

1. [Overview](#overview)
2. [CLI Wallet Commands](#cli-wallet-commands)
3. [Desktop Wallet Features](#desktop-wallet-features)
4. [Hardware Wallet Integration](#hardware-wallet-integration)
5. [Key Backup and Recovery](#key-backup-and-recovery)
6. [Multi-Sig Setup](#multi-sig-setup)
7. [Delegation and Staking](#delegation-and-staking)
8. [Glossary](#glossary)

---

## Overview

Qanto provides multiple wallet options for managing QNTO assets, each optimized for different use cases and security requirements:

| Wallet Type | Use Case | Security Level | Complexity |
|-------------|----------|----------------|------------|
| **CLI Wallet (qantowallet)** | Power users, automation | High (encrypted keystore) | High |
| **Desktop Wallet (Tauri)** | Daily use | Medium-High (OS keyring) | Low |
| **Hardware Wallet** | Long-term custody | Highest (HSM/secure element) | Medium |
| **Multi-Sig Wallet** | Teams, enterprises | Highest (distributed keys) | High |

### Wallet Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    Qanto Wallet Stack                            │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │              User Interface Layer                        │    │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────┐             │    │
│  │  │   CLI    │  │ Desktop  │  │  Hardware │             │    │
│  │  │ Terminal │  │  (Tauri) │  │  Wallet   │             │    │
│  │  └────┬─────┘  └────┬─────┘  └────┬─────┘             │    │
│  └───────┼──────────────┼──────────────┼───────────────────┘    │
│          │              │              │                         │
│  ┌───────▼──────────────▼──────────────▼───────────────────┐    │
│  │              Core Wallet Logic                           │    │
│  │  - Key management (BIP-39/BIP-44)                       │    │
│  │  - Transaction signing (ML-DSA-65 + Ed25519)            │    │
│  │  - Address derivation (hash_v2)                         │    │
│  └─────────────────────────┬───────────────────────────────┘    │
│                            │                                     │
│  ┌─────────────────────────▼───────────────────────────────┐    │
│  │              Storage Layer                               │    │
│  │  - Encrypted keystore (Argon2id + AES-256-GCM)          │    │
│  │  - OS keyring integration (macOS Keychain, Windows DPAPI)│    │
│  │  - Hardware security module (HSM/TPM)                   │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Key Types in Qanto

| Key Type | Purpose | Algorithm | Size |
|----------|---------|-----------|------|
| **Node Identity** | P2P network identity | libp2p Noise | 32 bytes |
| **User Wallet** | Transaction signing | ML-DSA-65 | 1,952 / 4,032 bytes |
| **Wallet Compat** | Legacy compatibility | Ed25519 | 32 / 32 bytes |
| **Session Keys** | Ephemeral operations | ML-DSA-65 | Per-session |

---

## CLI Wallet Commands

### Installation

```bash
# Build from source
git clone https://github.com/qanto/qanto.git
cd qanto
cargo build --release --bin qantowallet

# Binary location
./target/release/qantowallet
```

### Wallet Creation

```bash
# Generate new wallet with password protection
cargo run --bin qantowallet -- generate

# Generate with custom wallet file name
cargo run --bin qantowallet -- generate --wallet my_wallet.key

# Output includes:
# - 64-char hex public address (Qanto native address)
# - 24-word BIP-39 mnemonic recovery phrase
# - Encrypted wallet file (Argon2id + AES-256-GCM)
```

**Security Notes:**
- Password is required to encrypt the wallet file
- Mnemonic phrase is the ONLY backup mechanism
- Store mnemonic offline in multiple secure locations
- Never share mnemonic or private keys

### Viewing Wallet Information

```bash
# Display wallet details
cargo run --bin qantowallet -- show-keys

# Display from custom wallet file
cargo run --bin qantowallet -- show-keys --wallet my_wallet.key

# Shows:
# - Public address
# - Wallet file path
# - Encryption status
# - Private key (requires password)
# - Mnemonic phrase (requires password)
```

### Importing Wallets

```bash
# Import from mnemonic phrase
cargo run --bin qantowallet -- import --mnemonic "your 24 word phrase here"

# Import to custom wallet file
cargo run --bin qantowallet -- import \
    --mnemonic "your 24 word phrase" \
    --wallet imported_wallet.key

# Import raw private key (advanced)
cargo run --bin qantowallet -- import --private-key <HEX_PRIVATE_KEY>
```

### Balance Queries

```bash
# Local-only balance (fastest, no network)
cargo run --bin qantowallet -- balance <ADDRESS> --local

# Live balance with WebSocket updates
cargo run --bin qantowallet -- balance <ADDRESS>

# Live balance with explicit follow mode
cargo run --bin qantowallet -- balance <ADDRESS> --follow

# QDS-specific balance query
cargo run --bin qantowallet -- balance <ADDRESS> \
    --qds-multiaddr "/ip4/127.0.0.1/tcp/30303/ws/p2p/<peer_id>"

# Custom node connection
cargo run --bin qantowallet -- balance <ADDRESS> --node-url "127.0.0.1:50051"
```

### Transaction Operations

```bash
# Send QANTO to another address
cargo run --bin qantowallet -- send \
    --to <RECIPIENT_ADDRESS> \
    --amount <AMOUNT_IN_BASE_UNITS> \
    --wallet my_wallet.key

# Send with custom fee
cargo run --bin qantowallet -- send \
    --to <RECIPIENT_ADDRESS> \
    --amount <AMOUNT> \
    --fee <FEE_IN_BASE_UNITS> \
    --wallet my_wallet.key

# Send with priority fee for faster inclusion
cargo run --bin qantowallet -- send \
    --to <RECIPIENT_ADDRESS> \
    --amount <AMOUNT> \
    --priority-fee <TIP_AMOUNT> \
    --wallet my_wallet.key
```

### Advanced CLI Operations

```bash
# Export public key
cargo run --bin qantowallet -- export-pubkey --wallet my_wallet.key

# Verify address ownership
cargo run --bin qantowallet -- verify \
    --address <ADDRESS> \
    --message "verification message" \
    --signature <SIGNATURE>

# Sign arbitrary message
cargo run --bin qantowallet -- sign \
    --message "Hello Qanto" \
    --wallet my_wallet.key

# Batch operations (scripting)
cargo run --bin qantowallet -- batch-send \
    --recipients recipients.csv \
    --wallet my_wallet.key
```

### CLI Configuration

```bash
# Environment variables
export QANTO_WALLET_PATH="$HOME/.qanto/wallets"
export QANTO_NODE_URL="https://rpc.qanto.org"
export QANTO_CHAIN_ID=1234

# Config file location
# ~/.qanto/config.toml
```

---

## Desktop Wallet Features

### Overview

The Qanto Desktop Wallet is a Tauri-based application providing a graphical interface for wallet management. It wraps the CLI wallet functionality with a modern UI.

### Key Features

| Feature | Description | Status |
|---------|-------------|--------|
| **Portfolio Overview** | Balance, transaction history, charts | Implemented |
| **Send/Receive** | QR codes, address book | Implemented |
| **Staking Dashboard** | Validator selection, rewards tracking | Planned |
| **Bridge Interface** | Cross-chain asset transfers | Planned |
| **NFT Gallery** | Visualize Qanto-based NFTs | Planned |
| **DApp Browser** | Interact with Qanto dApps | Planned |
| **Dark/Light Theme** | Customizable UI | Implemented |

### Installation

```bash
# Download latest release
# https://github.com/qanto/qanto/releases

# Or build from source
cargo build --release --bin qanto-desktop

# Run desktop wallet
./target/release/qanto-desktop
```

### Desktop Wallet Security

| Security Feature | Implementation |
|-----------------|----------------|
| **Encryption** | Argon2id + AES-256-GCM keystore |
| **Key Storage** | OS Keyring (macOS Keychain / Windows DPAPI / Linux Secret Service) |
| **Auto-Lock** | Configurable inactivity timeout |
| **Biometric Auth** | Touch ID / Windows Hello (optional) |
| **Sandboxed** | Tauri security model (Rust backend + WebView) |
| **No Telemetry** | Zero data collection by default |

### Using Desktop Wallet

#### First-Time Setup

```
1. Launch Qanto Desktop Wallet
2. Choose "Create New Wallet"
3. Set strong password
4. Write down 24-word mnemonic phrase
5. Confirm mnemonic by selecting words in order
6. Wallet ready to use
```

#### Receiving QANTO

```
1. Click "Receive" tab
2. Copy address or share QR code
3. Address is derived from ML-DSA-65 public key
4. Share address with sender
```

#### Sending QANTO

```
1. Click "Send" tab
2. Enter recipient address (paste or scan QR)
3. Enter amount in QANTO
4. Review fee estimate
5. Confirm transaction
6. Enter password / biometric auth
7. Transaction broadcast to network
```

---

## Hardware Wallet Integration

### Supported Devices

| Device | Interface | Status | Security Level |
|--------|-----------|--------|----------------|
| **Ledger Nano S/X** | USB | Planned | FIPS 140-2 Level 3 |
| **Ledger Stax** | USB + Bluetooth | Planned | FIPS 140-2 Level 3 |
| **Trezor Model T** | USB | Planned | Secure Element |
| **Trezor Safe 3** | USB | Planned | Secure Element |
| **YubiKey 5** | USB/NFC | Planned | FIPS 140-2 Level 3 |
| **YubiHSM 2** | USB | Planned | FIPS 140-2 Level 3 |

### Hardware Wallet Security Model

```
┌─────────────────────────────────────────────────────────────────┐
│              Hardware Wallet Integration                         │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Qanto Node / Wallet                                             │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │  Transaction Construction                               │    │
│  │  - Build unsigned transaction                           │    │
│  │  - Calculate tx hash for signing                        │    │
│  └─────────────────────────┬───────────────────────────────┘    │
│                            │                                     │
│                    ┌───────▼───────┐                            │
│                    │  USB / NFC     │                            │
│                    │  Interface     │                            │
│                    └───────┬───────┘                            │
│                            │                                     │
│  ┌─────────────────────────▼───────────────────────────────┐    │
│  │  Hardware Wallet (Secure Element)                       │    │
│  │  - Display transaction details on device screen         │    │
│  │  - User confirms with physical button                   │    │
│  │  - Sign with private key (never leaves device)         │    │
│  │  - Return signed transaction                            │    │
│  └─────────────────────────────────────────────────────────┘    │
│                                                                  │
│  Security Guarantee:                                             │
│  - Private keys NEVER exposed to host computer                   │
│  - All signing happens in secure element                        │
│  - Physical confirmation required for each transaction          │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Setting Up Hardware Wallet

#### Prerequisites

1. Latest firmware installed on hardware device
2. Qanto app installed on device (if required)
3. USB cable or NFC connection
4. Qanto CLI wallet or Desktop Wallet

#### Ledger Setup

```bash
# Install Qanto app on Ledger via Ledger Live
# 1. Open Ledger Live
# 2. Go to "Manager"
# 3. Search for "Qanto"
# 4. Install app

# Connect Ledger to Qanto CLI
cargo run --bin qantowallet -- hardware list

# Initialize hardware wallet
cargo run --bin qantowallet -- hardware init \
    --device ledger \
    --account-index 0

# Display hardware wallet address
cargo run --bin qantowallet -- hardware address \
    --device ledger \
    --account-index 0
```

#### Trezor Setup

```bash
# Install Qanto firmware support on Trezor
# Trezor uses standard Ed25519/ML-DSA derivation

# Connect Trezor to Qanto CLI
cargo run --bin qantowallet -- hardware list

# Initialize Trezor
cargo run --bin qantowallet -- hardware init \
    --device trezor \
    --account-index 0
```

### Derivation Paths

| Path | Purpose | Example |
|------|---------|---------|
| `m/44'/1234'/0'/0/n` | Classical (Ed25519) | Legacy compatibility |
| `m/44'/1234'/1'/0/n` | Post-Quantum (ML-DSA-65) | Primary signing |
| `m/44'/1234'/2'/0/n` | Key Encapsulation (ML-KEM) | Session encryption |

### Using Hardware Wallet

```bash
# Check hardware wallet balance
cargo run --bin qantowallet -- balance <HW_ADDRESS> --local

# Send from hardware wallet
cargo run --bin qantowallet -- send \
    --to <RECIPIENT> \
    --amount <AMOUNT> \
    --hardware ledger \
    --account-index 0

# Transaction flow:
# 1. CLI constructs unsigned transaction
# 2. Sends to hardware device via USB
# 3. Device displays amount and recipient
# 4. User confirms with physical button
# 5. Device signs with private key
# 6. Signed transaction returned to CLI
# 7. CLI broadcasts to Qanto network
```

---

## Key Backup and Recovery

### Backup Strategies

#### Strategy 1: Mnemonic Phrase (Recommended)

The 24-word BIP-39 mnemonic phrase is the primary backup mechanism for all Qanto wallets.

**Best Practices:**

| Practice | Recommendation |
|----------|----------------|
| **Storage Medium** | Paper or metal plate (fireproof/waterproof) |
| **Location** | Multiple geographically distributed locations |
| **Copies** | Minimum 3 copies |
| **Digital Storage** | NEVER store digitally (no photos, no cloud) |
| **Verification** | Test recovery annually |
| **Access** | Limited to trusted individuals only |

**Metal Backup Options:**
- Cryptosteel CAPSULE
- Billfodl
- Keystone
- DIY metal washers + letter stamps

#### Strategy 2: Shamir Secret Sharing

For high-value wallets, split the master seed into multiple shares:

```bash
# Split mnemonic into 5 shares, require 3 to reconstruct
cargo run --bin qantowallet -- split \
    --shares 5 \
    --threshold 3 \
    --wallet my_wallet.key

# Output: 5 shares, each stored in different location
# Any 3 shares can reconstruct the wallet
```

| Configuration | Shares | Threshold | Use Case |
|--------------|--------|-----------|----------|
| **Standard** | 5 | 3 | Personal (home, bank, family) |
| **Enterprise** | 7 | 4 | Corporate (multiple offices) |
| **Estate** | 3 | 2 | Inheritance planning |

#### Strategy 3: Encrypted File Backups

```bash
# Create encrypted backup
cargo run --bin qantowallet -- backup \
    --wallet my_wallet.key \
    --output my_wallet_2026-09-10.backup \
    --encrypt

# Store encrypted backup in multiple locations:
# - Encrypted USB drive in safe
# - Cloud storage (encrypted)
# - Bank safety deposit box
```

### Recovery Procedures

#### Recovery from Mnemonic

```bash
# Standard recovery
cargo run --bin qantowallet -- import --mnemonic "your 24 word phrase"

# Recovery with custom derivation path
cargo run --bin qantowallet -- import \
    --mnemonic "your 24 word phrase" \
    --derivation-path "m/44'/1234'/1'/0/0"

# Recovery to specific wallet file
cargo run --bin qantowallet -- import \
    --mnemonic "your 24 word phrase" \
    --wallet recovered_wallet.key
```

#### Recovery from Shamir Shares

```bash
# Reconstruct from Shamir shares
cargo run --bin qantowallet -- reconstruct \
    --shares share1.txt share2.txt share3.txt \
    --threshold 3 \
    --wallet recovered_wallet.key
```

#### Recovery from Encrypted Backup

```bash
# Restore from encrypted backup
cargo run --bin qantowallet -- restore \
    --backup my_wallet_2026-09-10.backup \
    --output recovered_wallet.key
```

### Emergency Recovery Kit

Prepare an emergency recovery kit containing:

| Item | Description | Location |
|------|-------------|----------|
| **Mnemonic phrase** | 24-word seed | Safe deposit box |
| **Hardware wallet** | Pre-configured device | Home safe |
| **Encrypted backup** | USB drive with encrypted wallet | Bank vault |
| **Recovery instructions** | Printed step-by-step guide | With each backup |
| **Emergency contacts** | Trusted individuals | Sealed envelope |

---

## Multi-Sig Setup

### Overview

Multi-signature wallets require multiple parties to approve transactions. This is ideal for teams, DAOs, and enterprises requiring shared custody.

### Multi-Sig Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                 Multi-Sig Wallet Architecture                    │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Configuration: 3-of-5 Multi-Sig                                │
│                                                                  │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐                     │
│  │ Signer 1 │  │ Signer 2 │  │ Signer 3 │                     │
│  │ (Alice)  │  │  (Bob)   │  │ (Carol)  │                     │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘                     │
│       │              │              │                            │
│       └──────────────┼──────────────┘                            │
│                      │                                           │
│              ┌───────▼───────┐                                  │
│              │  Transaction   │                                  │
│              │  Construction  │                                  │
│              └───────┬───────┘                                  │
│                      │                                           │
│       ┌──────────────┼──────────────┐                           │
│       │              │              │                            │
│  ┌────▼─────┐  ┌────▼─────┐  ┌────▼─────┐                     │
│  │ Signer 4 │  │ Signer 5 │  │ Threshold │                     │
│  │  (Dave)  │  │  (Eve)   │  │  Check    │                     │
│  └──────────┘  └──────────┘  └──────────┘                     │
│                                                                  │
│  Transaction executes only when ≥3 signatures collected         │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Creating Multi-Sig Wallet

```bash
# Create 3-of-5 multi-sig wallet
cargo run --bin qantowallet -- multisig create \
    --threshold 3 \
    --signers 5 \
    --public-keys \
        <ALICE_PUBKEY> \
        <BOB_PUBKEY> \
        <CAROL_PUBKEY> \
        <DAVE_PUBKEY> \
        <EVE_PUBKEY> \
    --output multisig_wallet.json

# Multi-sig wallet configuration saved to JSON
```

### Multi-Sig Configuration File

```json
{
  "version": "1.0",
  "threshold": 3,
  "signers": [
    {
      "name": "Alice",
      "public_key": "abc123...",
      "type": "ml-dsa-65"
    },
    {
      "name": "Bob",
      "public_key": "def456...",
      "type": "ml-dsa-65"
    }
  ],
  "address": "qanto1multisig...",
  "created_at": "2026-09-10T00:00:00Z"
}
```

### Signing Multi-Sig Transactions

```bash
# Step 1: Create unsigned transaction
cargo run --bin qantowallet -- multisig propose \
    --multisig multisig_wallet.json \
    --to <RECIPIENT> \
    --amount <AMOUNT> \
    --output unsigned_tx.json

# Step 2: Collect signatures
cargo run --bin qantowallet -- multisig sign \
    --unsigned unsigned_tx.json \
    --wallet alice_wallet.key \
    --output alice_signature.json

cargo run --bin qantowallet -- multisig sign \
    --unsigned unsigned_tx.json \
    --wallet bob_wallet.key \
    --output bob_signature.json

cargo run --bin qantowallet -- multisig sign \
    --unsigned unsigned_tx.json \
    --wallet carol_wallet.key \
    --output carol_signature.json

# Step 3: Aggregate and submit
cargo run --bin qantowallet -- multisig submit \
    --unsigned unsigned_tx.json \
    --signatures \
        alice_signature.json \
        bob_signature.json \
        carol_signature.json
```

### Multi-Sig Use Cases

| Use Case | Configuration | Signers |
|----------|---------------|---------|
| **Personal Security** | 2-of-3 | Laptop + Hardware + Backup |
| **Small Team** | 3-of-5 | CEO + CTO + CFO + 2 Board Members |
| **DAO Treasury** | 5-of-9 | Elected committee members |
| **Exchange Cold Storage** | 4-of-7 | Security officers + executives |
| **Estate Planning** | 2-of-3 | Owner + Lawyer + Family Member |

### Multi-Sig Security Best Practices

| Practice | Recommendation |
|----------|----------------|
| **Signer Diversity** | Use different hardware/software for each signer |
| **Geographic Distribution** | Signers in different physical locations |
| **Key Rotation** | Rotate signer keys annually |
| **Access Control** | Regular signer access audits |
| **Recovery Plan** | Documented procedure for signer loss |

---

## Delegation and Staking

### Staking Overview

Qanto uses a hybrid consensus with DPoS (Delegated Proof of Stake) as a finality layer. Token holders can delegate stake to validators to earn rewards.

### Staking Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| **STAKE_AVERAGE_BASELINE** | 50,000 QAN | Average baseline for classification |
| **STAKE_SIGNIFICANT_THRESHOLD** | 200,000 QAN | "Beneficial" classification threshold |
| **Unbonding Period** | TBD (not yet enforced) | Security lockup (audit finding PTG-05) |
| **Block Reward** | 50 QAN | Base reward per block |
| **Fee Revenue** | 70% to validators | From transaction fees |

### Delegation Process

```bash
# Step 1: List available validators
cargo run --bin qantowallet -- validators list

# Step 2: Delegate to a validator
cargo run --bin qantowallet -- delegate \
    --validator <VALIDATOR_ADDRESS> \
    --amount <AMOUNT> \
    --wallet my_wallet.key

# Step 3: Verify delegation
cargo run --bin qantowallet -- delegation status \
    --address <YOUR_ADDRESS>

# Step 4: Check rewards
cargo run --bin qantowallet -- rewards \
    --address <YOUR_ADDRESS>
```

### Undelegation Process

```bash
# Initiate undelegation
cargo run --bin qantowallet -- undelegate \
    --validator <VALIDATOR_ADDRESS> \
    --amount <AMOUNT> \
    --wallet my_wallet.key

# Note: Unbonding period not yet enforced in codebase
# After unbonding completes, funds become liquid
```

### Validator Selection Criteria

| Criterion | Weight | Description |
|-----------|--------|-------------|
| **Uptime** | 30% | Historical block production reliability |
| **Stake** | 25% | Total stake (self + delegated) |
| **Commission** | 20% | Fee charged to delegators |
| **Reputation** | 15% | Karma score, community standing |
| **Green Mining** | 10% | Carbon offset credentials |

### Reward Calculation

```rust
// SAGA reward multiplier (clamped between 0.1x and 2.0x)
cached_multiplier = avg_performance.clamp(QANTO_SCALE / 10, QANTO_SCALE * 2);

// Delegator reward = (validator_reward - commission) * (delegator_stake / total_stake)
```

### Staking FAQ

| Question | Answer |
|----------|--------|
| **Minimum delegation?** | No minimum (dust limits apply) |
| **Reward frequency?** | Per block (~60s) |
| **Compound rewards?** | Manual claim and re-delegate |
| **Slashing risk?** | Delegator stake can be slashed if validator misbehaves |
| **Multiple delegations?** | Yes, can delegate to multiple validators |
| **Reward auto-compound?** | Not yet — see QCP-026 Staking V2 |

---

## Glossary

| Term | Definition |
|------|------------|
| **BIP-39** | Bitcoin Improvement Proposal 39 — mnemonic seed standard |
| **BIP-44** | Hierarchical Deterministic wallet derivation standard |
| **ML-DSA-65** | NIST-standardized post-quantum digital signature algorithm |
| **Ed25519** | Classical elliptic curve digital signature algorithm |
| **HSM** | Hardware Security Module |
| **TPM** | Trusted Platform Module |
| **Shamir SS** | Shamir Secret Sharing — split secret into N shares |
| **Multi-Sig** | Multi-signature — requires M-of-N signatures to execute |
| **DPoS** | Delegated Proof of Stake |
| **SAGA** | Stochastic Adaptive Governance Algorithm |
| **QDS** | Quantum Data Service — P2P data query protocol |

---

*Related: [Wallet and Key Management](wallet-guide.md) | [QantoWallet CLI](qantowallet-guide.md) | [Security Best Practices](./SECURITY_BEST_PRACTICES.md) | [Key Management](../security/KEY_MANAGEMENT.md) | [Validator Guide](./VALIDATOR_GUIDE.md)*
