# Qanto Bridge User Guide

> **Version:** 1.0.0
> **Last Updated:** 2026-09-10
> **Status:** Research codebase — not safe for testnet
> **Related:** [QCP-018 Bridge Verifier Activation](../protocol_changes/QCP-018_Bridge_Verifier_Activation.md) | [QCP-024 Mainnet Readiness](../protocol_changes/QCP-024_Mainnet_Readiness.md) | [Security Best Practices](./SECURITY_BEST_PRACTICES.md)

---

## Table of Contents

1. [Overview](#overview)
2. [Supported Chains and Assets](#supported-chains-and-assets)
3. [Deposit Process](#deposit-process)
4. [Withdrawal Process](#withdrawal-process)
5. [Security Model](#security-model)
6. [Fee Structure](#fee-structure)
7. [Troubleshooting](#troubleshooting)
8. [Glossary](#glossary)

---

## Overview

The Qanto Bridge enables trust-minimized cross-chain asset transfers between Qanto and supported Layer-0/Layer-1 networks. The bridge uses a **BFT-verified light client architecture** with fail-closed behavior — transactions that cannot be cryptographically verified are rejected by default.

### Bridge Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    Bridge Architecture                           │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Source Chain                Bridge Layer              Qanto      │
│  ┌──────────┐         ┌──────────────────┐      ┌──────────┐   │
│  │  Asset   │ ──────▶ │  Lock Contract   │ ─── ▶│  Mint    │   │
│  │  Lock    │         │  (L0/L1)        │      │  wqNTO   │   │
│  └──────────┘         └──────────────────┘      └──────────┘   │
│                              │                                   │
│                    ┌─────────▼──────────┐                       │
│                    │  Verifier Committee │                       │
│                    │  (21 Validators)    │                       │
│                    │  Threshold: 14/21   │                       │
│                    └────────────────────┘                       │
│                              │                                   │
│                    ┌─────────▼──────────┐                       │
│                    │  Light Clients      │                       │
│                    │  (per source chain) │                       │
│                    └────────────────────┘                       │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Key Properties

| Property | Value |
|----------|-------|
| **Verification Type** | Cryptographic (BFT + Merkle proofs) |
| **Failure Mode** | Fail-closed (rejects unverified claims) |
| **Validator Committee** | 21 validators, refreshed every 1000 blocks |
| **Threshold** | 14/21 (2/3+1 BFT supermajority) |
| **Trust Model** | Trust cryptography, not relayers |

---

## Supported Chains and Assets

### Currently Supported

| Chain | Asset | Bridge Status | Notes |
|-------|-------|---------------|-------|
| **Qanto** | QNTO | Native | No bridge required |
| **Ethereum** | wqNTO | Planned (QCP-018) | ERC-4626 vault standard |
| **Cosmos** | wqNTO | Planned | IBC integration |
| **Polkadot** | wqNTO | Planned | XCMP integration |

### Wrapped Token Standard

**wqNTO** (Wrapped QNTO) is the bridged representation of QNTO on external chains. Key specifications:

| Property | Value |
|----------|-------|
| **Standard** | ERC-4626 (Ethereum) / IBC-v2 (Cosmos) |
| **Peg** | 1:1 backed by locked QNTO in bridge vault |
| **Mint Authority** | Bridge verifier committee (multi-sig) |
| **Burn Authority** | User-initiated via bridge contract |
| **Rebasing** | Non-rebasing (wrapped, not staked) |

### Asset Limits

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Per-Transaction Cap** | 10,000,000 QNTO | Maximum single bridge transaction |
| **Daily Chain Cap** | 50,000,000 QNTO | Daily limit per source chain |
| **Verification Timeout** | 10,000 blocks | Max wait for verification |
| **Emergency Pause** | 5/7 Security Council | Circuit breaker capability |

---

## Deposit Process

Depositing assets into Qanto from an external chain involves locking the asset on the source chain and minting wqNTO (or receiving native QNTO) on Qanto.

### Prerequisites

1. **Source Chain Wallet**: A compatible wallet on the source chain (e.g., MetaMask for Ethereum)
2. **Qanto Address**: A Qanto native address (64-char hex derived from ML-DSA-65 pubkey)
3. **Sufficient Balance**: Asset balance on source chain + gas fees for both chains
4. **Bridge Contract**: Interaction with the bridge lock contract on the source chain

### Step-by-Step Deposit

#### Step 1: Connect Wallet to Source Chain

```
1. Open bridge interface at bridge.qanto.org
2. Connect your source chain wallet (e.g., MetaMask)
3. Select source chain and asset type
```

#### Step 2: Specify Deposit Details

```
1. Enter the amount to bridge
2. Provide your Qanto destination address
3. Review estimated fees and arrival time
4. Confirm deposit parameters
```

#### Step 3: Execute Source Chain Transaction

```
1. Submit lock transaction on source chain
2. Wait for source chain confirmation (typically 6-12 blocks)
3. Transaction hash is recorded as proof of lock
```

**Example (Ethereum):**
```javascript
// Lock QNTO on Ethereum
const tx = await bridgeContract.lock(
    amount,                          // Amount in wei
    qantoDestinationAddress,         // 64-char hex Qanto address
    { value: amount }
);
await tx.wait(6); // 6 confirmations required
```

#### Step 4: Wait for Verification

```
1. Verifier committee observes source chain lock event
2. Light clients verify the lock transaction inclusion
3. Verifier committee reaches consensus (14/21 signatures)
4. Cryptographic proof is generated and submitted to Qanto
```

**Verification Timeline:**

| Phase | Duration | Description |
|-------|----------|-------------|
| Source Chain Finality | 6-12 blocks | Wait for source chain confirmation |
| Observation | 1-2 blocks | Verifiers detect lock event |
| Consensus | 2-4 blocks | BFT agreement on claim validity |
| Qanto Minting | 1 block | wqNTO minted to destination address |
| **Total** | **10-19 blocks** | **~3-6 minutes at 20s block time** |

#### Step 5: Confirm Receipt

```
1. Check balance on Qanto using block explorer
2. Verify wqNTO or native QNTO received
3. Transaction appears in Qanto bridge contract
```

**CLI Verification:**
```bash
# Check balance on Qanto
cargo run --bin qantowallet -- balance <QANTO_ADDRESS>

# Verify bridge claim
curl https://api.qanto.org/bridge/claims/<SOURCE_TX_HASH>
```

---

## Withdrawal Process

Withdrawing assets from Qanto to an external chain involves burning wqNTO on Qanto and unlocking the original asset on the destination chain.

### Prerequisites

1. **Qanto Wallet**: A wallet with QNTO or wqNTO balance on Qanto
2. **Destination Chain Address**: A valid address on the destination chain
3. **Sufficient Balance**: Amount to withdraw + Qanto transaction fees
4. **Bridge Contract**: Interaction with the Qanto bridge burn contract

### Step-by-Step Withdrawal

#### Step 1: Initiate Withdrawal on Qanto

```
1. Open bridge interface at bridge.qanto.org
2. Connect your Qanto wallet (qantowallet CLI or Desktop Wallet)
3. Select destination chain and asset type
4. Enter withdrawal amount and destination address
```

#### Step 2: Submit Burn Transaction

```
1. Submit burn transaction on Qanto
2. wqNTO is burned from your Qanto address
3. Burn event is recorded with unique withdrawal ID
```

**CLI Example:**
```bash
# Initiate withdrawal from Qanto
cargo run --bin qantowallet -- bridge-burn \
    --amount 1000000000 \
    --destination-chain ethereum \
    --destination-address "0x1234..." \
    --wallet my_wallet.key
```

#### Step 3: Wait for Qanto Finality

```
1. Burn transaction is included in a Qanto block
2. BFT finality gadget confirms the block (6-9 seconds)
3. Verifier committee observes the burn event
4. Committee signs the unlock authorization
```

**Finality Timeline:**

| Phase | Duration | Description |
|-------|----------|-------------|
| Block Inclusion | 1-2s | Transaction included in block |
| BFT Finality | 6-9s | Block finalized by validators |
| Verifier Signing | 2-4s | Committee signs unlock proof |
| **Total** | **9-15s** | **Qanto-side confirmation** |

#### Step 4: Claim on Destination Chain

```
1. Submit unlock proof to destination chain bridge contract
2. Include BFT signatures from verifier committee
3. Destination contract verifies the proof
4. Original asset is released to destination address
```

**Example (Ethereum):**
```javascript
// Claim unlocked QNTO on Ethereum
const tx = await bridgeContract.claim(
    qantoBurnProof,      // Merkle proof of burn on Qanto
    bftSignatures,       // 14/21 verifier signatures
    destinationAddress   // Your Ethereum address
);
await tx.wait();
```

#### Step 5: Confirm Receipt

```
1. Check balance on destination chain
2. Verify asset received
3. Transaction appears in destination chain explorer
```

---

## Security Model

The Qanto bridge employs **defense-in-depth** with multiple independent security layers. No single compromise can result in fund loss.

### Multi-Signature Scheme

| Parameter | Value | Description |
|-----------|-------|-------------|
| **Scheme** | BFT Multi-Sig | Byzantine fault-tolerant threshold signatures |
| **Committee Size** | 21 validators | Top 21 by stake, refreshed every 1000 blocks |
| **Threshold** | 14/21 (2/3+1) | Requires supermajority agreement |
| **Key Management** | Individual ML-DSA-65 keys | Each verifier has independent PQ keypair |
| **Slashing** | 100% for invalid signatures | Economic deterrent against misbehavior |

**Security Properties:**
- **Safety:** Invalid claims cannot be accepted (BFT threshold)
- **Liveness:** System continues if ≤7 validators are Byzantine
- **Accountability:** All signatures are traceable and slashable

### Timelock Mechanism

All bridge operations include a mandatory timelock period for additional security review.

| Operation | Timelock | Purpose |
|-----------|----------|---------|
| Standard Deposit | 0 blocks | Immediate after verification |
| Standard Withdrawal | 48 hours | Community review period |
| Large Deposit (>1M QNTO) | 24 hours | Manual review trigger |
| Large Withdrawal (>1M QNTO) | 72 hours | Enhanced security |
| Parameter Change | 7 days | Governance review |
| Emergency Action | 15 minutes | Security Council only |

### Emergency Pause

The bridge includes a circuit breaker mechanism for critical security incidents.

| Trigger | Authority | Action |
|---------|-----------|--------|
| **SEV-1 Exploit** | Security Council (5/7) | Full bridge pause |
| **Consensus Failure** | Automatic (smart contract) | Pause if >1/3 verifiers offline |
| **Rate Limit Exceeded** | Automatic (smart contract) | Pause for 1 hour |
| **Governance Vote** | Token holders (2/3) | Parameter change or unpause |

**Pause Recovery:**
```
1. Security Council identifies threat
2. 5/7 signatures submit pause transaction
3. Bridge enters withdrawal-only mode
4. Root cause analysis performed
5. Fix deployed and tested
6. Governance vote to resume operations
```

### Light Client Verification

Each supported chain has a dedicated light client running on Qanto:

| Chain | Light Client | Verification Method |
|-------|-------------|---------------------|
| **Ethereum** | ETH Light Client | Sync committee + Merkle proofs |
| **Cosmos** | Tendermint Light Client | Validator set + BFT consensus |
| **Polkadot** | GRANDLA Light Client | Finality gadget + Merkle proofs |

**Light Client Security:**
- Trustless: Does not rely on third-party oracles
- Finality-aware: Only accepts finalized chain states
- Fraud-proof: Challenges possible during dispute window
- Multi-client: Consensus among multiple independent clients

### Slashing Conditions

| Offense | Penalty | Detection Method |
|---------|---------|------------------|
| **Invalid Signature** | 100% stake | Cryptographic verification |
| **Double Signing** | 100% stake | Signature aggregation |
| **Unavailability** | 1% per hour missed | Heartbeat monitoring |
| **Invalid Merkle Proof** | 50% stake | Proof verification |
| **Replay Attack** | 100% stake | Nonce tracking |

---

## Fee Structure

### Bridge Fee Components

```
Total Bridge Fee = Source Chain Fee + Verification Fee + Destination Chain Fee
```

| Fee Component | Amount | Recipient |
|---------------|--------|-----------|
| **Source Chain Gas** | Variable (network-dependent) | Source chain validators |
| **Verification Fee** | 0.1% of amount (min 1 QANTO) | Verifier committee |
| **Qanto Tx Fee** | 0.0001 QANTO base | Qanto validators |
| **Destination Chain Gas** | Variable (network-dependent) | Destination chain validators |

### Fee Tiers

| Amount Bridged | Verification Fee | Estimated Total |
|----------------|------------------|-----------------|
| < 1,000 QANTO | 1 QANTO minimum | ~1.5 QANTO |
| 1,000 – 10,000 QANTO | 0.1% | 0.1% + gas |
| 10,000 – 100,000 QANTO | 0.1% | 0.1% + gas |
| > 100,000 QANTO | 0.05% (reduced) | 0.05% + gas |

### Fee Distribution

| Recipient | Share | Purpose |
|-----------|-------|---------|
| **Verifier Committee** | 60% | Operational costs + rewards |
| **Bridge Treasury** | 25% | Development + insurance fund |
| **Burn** | 15% | Deflationary pressure |

### Fee Estimation

```bash
# Estimate bridge fee
curl https://api.qanto.org/bridge/estimate \
    -d '{"source":"ethereum","amount":10000000000,"destination":"qanto"}'

# Response:
# {
#   "verification_fee": 10000000,
#   "source_gas_estimate": 5000000000000000,
#   "destination_gas_estimate": 1000000,
#   "total_estimate": 15000000
# }
```

---

## Troubleshooting

### Common Issues

#### Transaction Stuck at Source Chain

**Symptoms:** Lock transaction confirmed on source chain, but no verification on Qanto.

**Causes:**
- Verifier committee temporarily offline
- Network congestion on source chain
- Insufficient confirmations on source chain

**Resolution:**
```
1. Verify source chain transaction has ≥6 confirmations
2. Check bridge status: https://status.qanto.org/bridge
3. Wait up to 30 minutes for verification
4. If still stuck, contact support with source tx hash
```

#### Verification Timeout

**Symptoms:** Verification has not completed after expected timeframe.

**Resolution:**
```
1. Check verifier committee status
2. Verify light client is synced
3. Resubmit verification request if needed
4. Contact bridge operators if persistent
```

#### Incorrect Destination Address

**Symptoms:** Tokens bridged to wrong address or wrong chain.

**Resolution:**
```
1. If not yet verified: Submit cancellation request
2. If already verified: Contact bridge governance
3. Provide both source and destination tx hashes
4. Governance may process manual recovery
```

#### Insufficient Fees

**Symptoms:** Bridge transaction rejected due to insufficient fees.

**Resolution:**
```
1. Check current fee estimates via API
2. Increase fee allocation for transaction
3. Resubmit with higher gas/fee settings
4. Consider batching multiple transfers
```

### Status Codes

| Code | Meaning | Action |
|------|---------|--------|
| `PENDING` | Awaiting source chain confirmation | Wait |
| `OBSERVED` | Detected by verifiers | Wait for consensus |
| `VERIFYING` | Undergoing BFT verification | Wait |
| `VERIFIED` | Successfully verified | Claim on destination |
| `CLAIMED` | Completed on destination chain | Check balance |
| `REJECTED` | Verification failed | Contact support |
| `PAUSED` | Bridge temporarily paused | Wait for resume |

### Support Channels

| Channel | Purpose | Response Time |
|---------|---------|---------------|
| **Discord #bridge-support** | General inquiries | < 4 hours |
| **GitHub Issues** | Bug reports | < 24 hours |
| **Security Council** | Critical issues | < 1 hour |
| **Email** | Enterprise support | < 12 hours |

---

## Glossary

| Term | Definition |
|------|------------|
| **wqNTO** | Wrapped QNTO — ERC-20 representation on external chains |
| **BFT** | Byzantine Fault Tolerance — consensus with <1/3 malicious tolerance |
| **Light Client** | Minimal chain client that verifies headers without full sync |
| **Merkle Proof** | Cryptographic proof of transaction inclusion in a block |
| **Verifier Committee** | Set of validators authorized to sign bridge claims |
| **Fail-closed** | Default to rejecting unverified transactions |
| **Fail-open** | Default to accepting unverified transactions (current pre-QCP-018 state) |
| **Timelock** | Mandatory delay before execution |
| **Circuit Breaker** | Emergency pause mechanism |
| **Peg** | 1:1 backing ratio between wrapped and native assets |

---

*Related: [QCP-018 Bridge Verifier Activation](../protocol_changes/QCP-018_Bridge_Verifier_Activation.md) | [QCP-024 Mainnet Readiness](../protocol_changes/QCP-024_Mainnet_Readiness.md) | [Security Best Practices](./SECURITY_BEST_PRACTICES.md) | [Tokenomics](./TOKENOMICS.md)*
