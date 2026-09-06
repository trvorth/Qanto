# QCP-018: Bridge Verifier Activation — Resolve F-006 (Bridge Verifier Disabled)

**Status:** REQUIRES PROTOCOL APPROVAL
**Priority:** P1 — Blocks cross-chain functionality
**Author:** Hermes Agent (Principal Protocol Architect)
**Date:** 2026-09-06
**Addresses:** F-006 — Bridge verifier disabled, Layer-0 claims unverifiable

---

## 1. Current Behavior

The bridge verifier is currently disabled in the Qanto protocol:
- `BRIDGE_PROOF_VERIFIER_AVAILABLE = false`
- `pub mod zkp_stub; // No-op verifier`
- Bridge claim transactions are rejected at the consensus layer
- Layer-0 cross-chain claims cannot be verified
- Bridge functionality is entirely non-operational

The bridge fail-closed behavior is correct (deny-by-default), but the protocol currently has no path to enable bridge functionality without a verifier implementation.

## 2. Proven Defect

**Security impact:**
- Cross-chain bridge claims cannot be processed
- No cryptographic verification of external chain state
- Bridge minting is impossible, limiting interoperability
- The `zkp_stub` module returns success for all inputs, which is dangerous if accidentally enabled

**Functional impact:**
- Bridge observe/claim flow is incomplete
- No ZK proof verification for cross-chain state proofs
- No trust-minimized bridge to Ethereum or other L1s

## 3. Security Analysis

### 3.1 Current Threat Model

| Threat | Current Mitigation | Residual Risk |
|--------|-------------------|---------------|
| Forged bridge claims | Fail-closed (reject all) | None (bridge unusable) |
| Invalid ZK proofs | No verifier active | None (no proofs processed) |
| Validator collusion on fake claims | N/A (bridge disabled) | N/A |
| Replay attacks on bridge claims | N/A (bridge disabled) | N/A |

### 3.2 Proposed Threat Model (Post-Activation)

| Threat | Mitigation | Residual Risk |
|--------|-----------|---------------|
| Forged bridge claims | ZK proof verification + merkle proof validation | Low (requires breaking ZK circuit) |
| Invalid ZK proofs | Circuit-specific verification key | Low (requires VK compromise) |
| Validator collusion on fake claims | BFT finality + slashing (see QCP-019) | Low (requires 1/3+ stake) |
| Replay attacks on bridge claims | Nonce + chain-id binding | Negligible |
| Verification key compromise | Governance-controlled key rotation | Low (requires governance attack) |

## 4. Trust Model

### 4.1 Bridge Security Assumptions

The bridge verifier operates under the following trust assumptions:

1. **ZK Circuit Correctness**: The ZK circuit correctly encodes the bridge state transition logic
2. **Verification Key Integrity**: The verification key used for proof verification corresponds to the deployed circuit
3. **Source Chain Finality**: Bridge claims reference finalized blocks on the source chain
4. **Validator Honesty**: At least 2/3+ of staked validators are honest (for BFT finality)

### 4.2 Trust Minimization

- **No trusted setup**: Uses transparent/Universal setup (e.g., PLONK, STARKs)
- **No multisig**: Verification is purely cryptographic, no human signers required
- **Upgradeable**: Verification keys can be rotated via governance
- **Fail-closed**: Any verification failure results in claim rejection

## 5. Proposed Fix: Enable Bridge Verifier

### 5.1 Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                     BRIDGE VERIFIER ARCHITECTURE                            │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   Source Chain (Ethereum/Others)                                           │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────┐                                                      │
│   │  Bridge Contract │  ← Emits Lock event with merkle proof               │
│   └─────────────────┘                                                      │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────────────────────────────────────────────────────┐      │
│   │                     qanto-relayer                                │      │
│   │  1. Observe Lock event on source chain                          │      │
│   │  2. Generate ZK proof of inclusion in finalized block           │      │
│   │  3. Submit bridge claim transaction with proof                  │      │
│   └─────────────────────────────────────────────────────────────────┘      │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────────────────────────────────────────────────────┐      │
│   │                     qanto-node (consensus)                       │      │
│   │  1. Receive BridgeClaim transaction                             │      │
│   │  2. Verify ZK proof against verification key                    │      │
│   │  3. Verify merkle proof of event inclusion                      │      │
│   │  4. Verify source chain block finality                          │      │
│   │  5. Check nonce/chain-id for replay protection                  │      │
│   │  6. Execute mint/transfer if all checks pass                    │      │
│   └─────────────────────────────────────────────────────────────────┘      │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────────┐                                                      │
│   │  qanto-zk-sdk   │  ← ZK proof verification library                   │
│   └─────────────────┘                                                      │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 Components to Implement

#### A. ZK Proof Verifier (`qanto-zk-sdk`)
- Use PLONK or STARKs for transparent setup
- Verify merkle inclusion proofs
- Verify block header finality proofs
- Domain-separated verification keys per chain

#### B. Bridge Claim Transaction
```rust
pub struct BridgeClaim {
    /// Source chain identifier
    pub source_chain_id: ChainId,
    /// Source block number containing the lock event
    pub source_block_number: u64,
    /// Merkle proof of event inclusion
    pub merkle_proof: MerkleProof,
    /// ZK proof of valid state transition
    pub zk_proof: ZkProof,
    /// Public inputs for ZK verification
    pub public_inputs: BridgePublicInputs,
    /// Nonce for replay protection
    pub nonce: u64,
    /// Recipient address on Qanto
    pub recipient: Address,
    /// Amount to mint
    pub amount: u128,
}
```

#### C. Verification Key Governance
- Verification keys stored on-chain
- Key rotation via governance proposal
- Emergency key revocation via multisig (temporary)

### 5.3 Verification Key Management

```rust
/// Verification keys for bridge proofs, keyed by (chain_id, key_version)
pub struct VerificationKeyRegistry {
    /// Active verification keys per chain
    pub keys: HashMap<ChainId, VerificationKeyEntry>,
    /// Governance-controlled pending updates
    pub pending_updates: HashMap<ChainId, VerificationKeyEntry>,
}

pub struct VerificationKeyEntry {
    pub key_data: Vec<u8>,
    pub key_version: u32,
    pub activated_at_block: u64,
    pub expires_at_block: Option<u64>,
}
```

## 6. Fail-Closed Behavior

The bridge verifier MUST fail-closed under all error conditions:

| Condition | Behavior |
|-----------|----------|
| ZK proof verification fails | Reject claim |
| Merkle proof invalid | Reject claim |
| Source block not finalized | Reject claim |
| Nonce already used | Reject claim |
| Verification key expired | Reject claim (no key rotation active) |
| Chain ID not supported | Reject claim |
| Public inputs mismatch | Reject claim |
| Any internal error | Reject claim (deny-by-default) |

The `zkp_stub` module MUST be removed or made unreachable when the real verifier is active.

## 7. Migration Path

### Phase 1: ZK Circuit Design (Weeks 1-4)
1. Design ZK circuit for bridge state proofs
2. Generate verification key via trusted setup ceremony (or use transparent scheme)
3. Implement `qanto-zk-sdk` with verifier
4. Unit tests for proof generation and verification

### Phase 2: Bridge Claim Implementation (Weeks 5-8)
1. Define `BridgeClaim` transaction format
2. Implement verification logic in consensus layer
3. Implement `qanto-relayer` with proof generation
4. Integration tests with local Ethereum node

### Phase 3: Testnet Deployment (Weeks 9-12)
1. Deploy bridge contracts on Ethereum testnet (Sepolia)
2. Launch relayer on testnet
3. Submit test bridge claims
4. Verify fail-closed behavior under adversarial conditions

### Phase 4: Governance Activation (Week 13+)
1. Submit governance proposal for verifier activation
2. Publish verification key on-chain
3. Enable bridge verifier flag
4. Monitor and audit

## 8. Rollback Strategy

If bridge verifier activation fails:
1. **Immediate**: Disable verifier flag via governance
2. **Short-term**: Revert to fail-closed state (reject all claims)
3. **Long-term**: Fix vulnerability, re-audit, re-propose
4. **Funds safety**: No QNTO can be minted without valid proof, so rollback cannot cause supply inflation

## 9. Test Plan

### Unit Tests
- `zk_proof_verification_valid` — verify valid proof passes
- `zk_proof_verification_invalid` — verify invalid proof fails
- `merkle_proof_inclusion_valid` — verify merkle proof for included event
- `merkle_proof_inclusion_invalid` — verify merkle proof for non-included event fails
- `bridge_claim_replay_protection` — verify same nonce cannot be reused
- `bridge_claim_unsupported_chain` — verify unknown chain ID is rejected
- `bridge_claim_expired_key` — verify expired verification key is rejected
- `fail_closed_on_error` — verify any error results in rejection

### Integration Tests
- `end_to_end_bridge_claim` — full flow from lock event to mint on Qanto
- `bridge_relayer_generates_valid_proofs` — relayer proof generation
- `governance_key_rotation` — verify key rotation flow
- `concurrent_bridge_claims` — multiple claims in single block

### Adversarial Tests
- `forge_bridge_claim_invalid_proof` — attacker submits invalid ZK proof
- `forge_bridge_claim_fake_merkle` — attacker submits fake merkle proof
- `replay_bridge_claim_same_nonce` — attacker replays same claim
- `claim_with_expired_key` — attacker uses expired verification key
- `submit_claim_unsupported_chain` — attacker uses unknown chain ID

### Security Tests
- `zk_soundness` — verify no false positives in ZK verification
- `merkle_soundness` — verify no false positives in merkle verification
- `fail_closed_comprehensive` — verify all error paths fail closed

---

## Decision Required

**This proposal requires explicit user approval before implementation.**

The change affects:
- Bridge transaction processing
- ZK proof verification
- Verification key management
- Cross-chain minting capability

Do not implement silently.
