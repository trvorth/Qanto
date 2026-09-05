# Interoperability Trust Model

## 1. Overview

This document describes the security model for Qanto's cross-chain interoperability
system. It covers bridge trust assumptions, light client security, validator
attestation, relayer security, replay protection, domain separation, and finality
requirements.

## 2. Bridge Trust Assumptions

### 2.1 What Must Be Compromised to Forge a Message

The bridge system uses a **stake-weighted quorum** of relayer validators. To forge
a cross-chain message, an attacker must control at least **2/3 of the total
validator stake** that participates in bridge attestation.

Specifically:

- **Signature forgery**: An attacker would need to forge ECDSA (k256) signatures
  from validators whose combined stake meets the 2/3 threshold.
- **Validator compromise**: Compromise of validator keys representing ≥ 2/3 of
  total stake is sufficient to authorize fraudulent bridge claims.
- **Light client manipulation**: A corrupted light client could be tricked into
  accepting an invalid header, but this alone is insufficient — the attacker
  must still produce valid validator signatures.
- **Replay attacks**: Even with a valid signature set, the replay protection
  mechanism (composite claim key) prevents re-execution of already-processed
  claims.

### 2.2 Fail-Closed Design

The bridge proof verifier is **currently disabled** (`BRIDGE_PROOF_VERIFIER_AVAILABLE = false`).
All bridge claim operations fail closed until a production-grade cryptographic
verifier is implemented with stable verification keys.

```
const BRIDGE_PROOF_VERIFIER_AVAILABLE: bool = false;
```

This is a deliberate security containment — the system will not authorize
cross-chain mints without a properly audited verifier.

## 3. Light Client Security Model

### 3.1 Trust Assumptions

- Light clients verify block headers using post-quantum signatures (ML-DSA).
- The light client must be initialized with a **trusted consensus state** at a
  known height.
- Trust is established through a **trust level** (numerator/denominator ratio)
  and a **trusting period** (default: 14 days).

### 3.2 Security Properties

| Property | Mechanism |
|----------|-----------|
| Height progression | Each new header must have strictly greater height |
| Timestamp progression | Each new header must have strictly greater timestamp |
| Signature verification | Post-quantum signature over canonical header bytes |
| Validator set binding | Signer must be in the trusted validator set |
| Frozen client detection | Client frozen at a specific height rejects updates beyond it |

### 3.3 Client State Parameters

```rust
ClientState {
    chain_id: String,
    trust_level: TrustLevel { numerator: 1, denominator: 3 },
    trusting_period: 1209600,   // 14 days
    unbonding_period: 1814400,  // 21 days
    max_clock_drift: 10,        // 10 seconds
    frozen_height: Option<Height>,
    latest_height: Height,
    proof_specs: Vec<ProofSpec>,
}
```

## 4. Validator Attestation Verification

### 4.1 Bridge Claim Verification Flow

1. **Replay check**: Composite key `"{source_chain}:{eth_tx_hash}"` must not
   exist in `processed_bridge_claims`.
2. **Capacity check**: `total_claimed + amount <= total_locked` (invariant).
3. **Proof presence**: Merkle proof, receipt proof, and block header must be
   non-empty.
4. **Quorum validation**: Relayer signatures must represent ≥ 2/3 of total
   validator stake.
5. **Persistence**: Claim is recorded in persistent DB and in-memory map.
6. **Mint execution**: Funds are released to the recipient.

### 4.2 Quorum Calculation

```rust
let quorum_met = total_stake > 0 && (valid_signers_voting_power * 3 >= total_stake * 2);
```

### 4.3 Signature Verification

Each relayer signature is verified by:
1. Recovering the Ethereum address from the ECDSA signature.
2. Looking up the recovered address in the validator stake map.
3. Accumulating voting power from unique, staked signers.

## 5. Relayer Security

### 5.1 Relayer Properties

```rust
pub struct Relayer {
    pub relayer_id: String,
    pub operator: String,
    pub chains: Vec<ChainType>,
    pub channels: Vec<String>,
    pub stake: u128,
    pub reputation_score: u128,
    pub total_relayed: u64,
    pub commission_rate: u128,
    pub status: RelayerStatus,
}
```

### 5.2 Relayer Status Lifecycle

- **Active**: Relayer is operational and can submit attestations.
- **Inactive**: Relayer is temporarily offline.
- **Suspended**: Relayer has been penalized for misbehavior.
- **Slashed**: Relayer has been slashed for provable fraud.

### 5.3 Relayer Coordinator Security

The relayer coordinator enforces:
- **Fail-closed on gateway unavailability**: If the source-chain gateway is
  unreachable, no claim is produced.
- **Replay protection**: Events already delivered are skipped.
- **Retry limits**: Events exceeding max attempts are excluded from the retry queue.
- **Timeout enforcement**: Stale events are marked invalid after the delivery window.
- **Reorg handling**: Logs marked `removed: true` are skipped.

## 6. Replay Protection Mechanisms

### 6.1 Bridge Claim Deduplication

Bridge claims are deduplicated using a composite key:

```rust
let claim_key = format!("{}:{source_chain}", eth_tx_hash);
if self.processed_bridge_claims.contains_key(&claim_key) {
    return Err(/* already processed */);
}
```

The claim key is persisted to the database with prefix `bridge_claim_done:`.

### 6.2 Cross-Chain Message Nonce Tracking

Cross-chain messages use a per-sender nonce:

```rust
async fn get_message_nonce(&self, sender: &str) -> InteroperabilityResult<u64> {
    let mut nonces = self.message_nonces.write().await;
    let current_nonce = nonces.get(sender).copied().unwrap_or(0);
    let new_nonce = current_nonce + 1;
    nonces.insert(sender.to_string(), new_nonce);
    Ok(new_nonce)
}
```

Message validation enforces that the message nonce matches the expected nonce,
preventing replay of old messages.

### 6.3 Transaction-Level Chain ID Binding

Transactions are bound to a specific chain via `chain_id`. The verification
path rejects transactions whose `chain_id` does not match `GLOBAL_CHAIN_ID`:

```rust
if self.chain_id != expected_chain_id {
    return Err(TransactionError::InvalidStructure(
        format!("Chain ID mismatch: expected {}, got {}", expected_chain_id, self.chain_id)
    ));
}
```

## 7. Domain Separation

### 7.1 Chain ID Validation

The `GLOBAL_CHAIN_ID` atomic variable provides runtime chain identification.
All transaction verification paths check this value to prevent cross-chain
replay of signed transactions.

### 7.2 Chain Type Enumeration

```rust
pub enum ChainType {
    Qanto,
    Ethereum,
    Bitcoin,
    BinanceSmartChain,
    Polygon,
    Avalanche,
    Solana,
    Cosmos,
    Polkadot,
}
```

### 7.3 Supported Chain Combinations

The `is_chain_combination_supported` function defines which chain pairs can
bridge to each other. Qanto can bridge to all supported chains. Unsupported
combinations are rejected at the message validation layer.

### 7.4 Bridge Transaction Kinds

Bridge operations use distinct transaction kinds to prevent confusion:

| Kind | Purpose |
|------|---------|
| `BridgeLock` | Lock assets on source chain |
| `BridgeObserve` | Observe a lock event |
| `BridgeClaim` | Claim minted assets on target chain |

These kinds are distinct and non-interchangeable.

## 8. Source/Destination Finality Requirements

### 8.1 Source Chain Finality

Before a bridge claim is authorized, the source chain transaction must have
achieved finality appropriate to the source chain's consensus:

- **Ethereum**: 12+ blocks (~3 minutes) for probabilistic finality.
- **Bitcoin**: 6+ blocks (~1 hour) for strong probabilistic finality.
- **Qanto**: PoW-based finality with confirmation depth per QCP-013.

### 8.2 Destination Chain Finality

On Qanto, bridge mints are subject to:
- The bridge claim must pass quorum verification.
- The mint UTXO is created and indexed.
- The `total_claimed` counter is atomically updated.

### 8.3 Finality Proof Validation

Blocks may include an optional `finality_proof` field. When present, it must
match the canonical PoW hash:

```rust
fn validate_finality_proof_optional(&self, block: &QantoBlock) -> Result<(), ConsensusError> {
    if let Some(ref proof) = block.finality_proof {
        let expected = format!("{}", block.hash_for_pow());
        if &expected != proof {
            return Err(ConsensusError::InvalidBlockStructure(...));
        }
    }
    Ok(())
}
```

### 8.4 IBC Packet Finality

IBC packets include timeout mechanisms:
- `timeout_height`: Packet expires after this height is reached.
- `timeout_timestamp`: Packet expires after this timestamp is reached.

Packets that have timed out are rejected during processing.

## 9. Security Invariants

| Invariant | Enforcement |
|-----------|-------------|
| `total_claimed <= total_locked` | Checked atomically in `process_bridge_claim` |
| Unique claim keys | `processed_bridge_claims` DashMap |
| 2/3 stake quorum | Signature verification loop |
| Chain ID binding | `GLOBAL_CHAIN_ID` check in `verify_signature` |
| Nonce monotonicity | `message_nonces` HashMap |
| Fail-closed bridge | `BRIDGE_PROOF_VERIFIER_AVAILABLE = false` |
| Light client height progression | `verify_client_header` checks |
| Relayer signature uniqueness | `seen_signers` HashSet |

## 10. Known Limitations

1. **Bridge verifier disabled**: The cryptographic source-chain proof verifier
   is not implemented. Bridge claims fail closed.
2. **GLOBAL_CHAIN_ID mutability**: The global chain ID can be reconfigured at
   runtime, which could enable cross-chain replay if not carefully managed.
3. **No real Merkle verification**: Merkle proof verification is stubbed and
   returns an error until a real implementation is wired in.
4. **ZK-SNARK verifier**: The ZK-SNARK proof type is fail-closed until a real
   verifier circuit is implemented.
