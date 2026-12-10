# QCP-030: EVM Compatibility Layer

> **Renumbered.** This 2026-09-10 draft collided with
> `QCP-022_Containment_Fork_Remediation.md`, which is LIVE. It is a pending
> proposal, so it is renumbered to 030 rather than filed as superseded. It was
> never implemented and is unaffected by QCP-022.
>
> **Status:** Proposed  
**Created:** 2026-09-10  
**Author:** Protocol Engineering & Security Team  
**Category:** Protocol / EVM Compatibility  
**Supersedes:** N/A (new proposal)

---

## 1. Abstract

This document defines the **EVM Compatibility Layer** for Qanto, enabling execution of Ethereum Virtual Machine (EVM) smart contracts alongside Qanto's native transaction types. The compatibility layer introduces precompile contracts for post-quantum cryptographic operations, an extended gas schedule, and a migration path for existing EVM contracts while maintaining Qanto's native security guarantees.

---

## 2. Motivation

### 2.1 Ecosystem Accessibility

The Ethereum ecosystem represents the largest pool of smart contract developers and deployed dApps. By providing EVM compatibility, Qanto enables:

- **Developer Onboarding**: Solidity developers can deploy contracts without learning new languages
- **Code Reuse**: Existing Solidity libraries and contracts can be deployed with minimal changes
- **Tooling Compatibility**: MetaMask, Hardhat, Foundry, and other tools work out-of-the-box
- **DeFi Composability**: Existing DeFi protocols can bridge and interact with Qanto

### 2.2 Post-Quantum Differentiation

Unlike other EVM chains, Qanto's compatibility layer natively integrates post-quantum cryptography (PQC) through precompile contracts, allowing smart contracts to leverage:

- ML-DSA-65 signature verification
- ML-KEM key encapsulation
- SHA3-256 hashing
- SPHINCS+ one-time signatures

This creates a unique value proposition: **quantum-resistant EVM execution**.

### 2.3 Current Limitations

The current Qanto implementation has:
- No EVM execution environment
- No Solidity compiler target
- Limited smart contract capabilities (only native Rust contracts)
- No support for Ethereum RPC methods (eth_call, eth_sendRawTransaction, etc.)

---

## 3. Specification

### 3.1 Architecture Overview

```
┌─────────────────────────────────────────────────────────────────┐
│                        Qanto Node                                │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │              Qanto Native Execution Layer                  │  │
│  │  - Native transaction types (Transfer, Stake, Delegate)   │  │
│  │  - QantoDAG consensus                                     │  │
│  │  - Post-quantum native signatures                         │  │
│  └───────────────────────────────────────────────────────────┘  │
│                              │                                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │              EVM Compatibility Layer (QEVM)                │  │
│  │  - EVM interpreter (SputnikVM / REVM)                     │  │
│  │  - Precompile contracts (PQC, native bridge)              │  │
│  │  - Gas metering (Qanto gas schedule)                      │  │
│  │  - State management (EVM ↔ Native state mapping)          │  │
│  └───────────────────────────────────────────────────────────┘  │
│                              │                                   │
│  ┌───────────────────────────────────────────────────────────┐  │
│  │              RPC / API Layer                               │  │
│  │  - Ethereum-compatible JSON-RPC                            │  │
│  │  - Qanto-native RPC                                        │  │
│  │  - WebSocket subscriptions                                 │  │
│  └───────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────┘
```

### 3.2 EVM Interpreter Selection

| Candidate | Pros | Cons | Recommendation |
|-----------|------|------|----------------|
| **REVM** (Rust EVM) | Pure Rust, high performance, active development | Newer, smaller ecosystem | **Preferred** |
| **SputnikVM** | Mature, well-tested | C maintenance mode, slower | Alternative |
| **Go-Ethereum (geth)** | Full EVM compliance | Go-based, harder to integrate | Not recommended |

**Decision**: Use REVM for its pure-Rust implementation, easier integration with Qanto's Rust codebase, and active development.

### 3.3 Precompile Contracts

Precompile contracts are native (Rust) implementations of cryptographic operations exposed to EVM contracts at fixed addresses with discounted gas costs.

#### 3.3.1 Post-Quantum Precompiles

| Address | Name | Function | Input | Output | Gas Cost |
|---------|------|----------|-------|--------|----------|
| `0x0000000000000000000000000000000000000100` | PQC_MLDSA65_VERIFY | Verify ML-DSA-65 signature | pubkey (1952B) + message (var) + sig (3293B) | 1 (valid) or 0 (invalid) | 50,000 |
| `0x0000000000000000000000000000000000000101` | PQC_MLDSA65_BATCH | Batch verify ML-DSA-65 signatures | Array of (pubkey, message, sig) | Number of valid sigs | 50,000 + 15,000×N |
| `0x0000000000000000000000000000000000000102` | PQC_MLKEM_ENCAP | ML-KEM-768 encapsulation | pubkey (1184B) | (ciphertext (1088B), shared_secret (32B)) | 35,000 |
| `0x0000000000000000000000000000000000000103` | PQC_MLKEM_DECAP | ML-KEM-768 decapsulation | ciphertext (1088B) + seckey (2400B) | shared_secret (32B) | 40,000 |
| `0x0000000000000000000000000000000000000104` | PQC_SHA3_256 | SHA3-256 hash | Arbitrary data | 32-byte hash | 30 + 6×word_count |
| `0x0000000000000000000000000000000000000105` | PQC_SPHINCS_VERIFY | Verify SPHINCS+ signature | pubkey (32B) + message (var) + sig (7856B) | 1 or 0 | 100,000 |

#### 3.3.2 Native Bridge Precompiles

| Address | Name | Function | Input | Output | Gas Cost |
|---------|------|----------|-------|--------|----------|
| `0x0000000000000000000000000000000000000200` | NATIVE_BALANCE | Get native QNTO balance | 20-byte address | Balance (u128) | 2,500 |
| `0x0000000000000000000000000000000000000201` | NATIVE_TRANSFER | Transfer native QNTO | 20-byte address + u128 amount | 1 (success) or revert | 21,000 |
| `0x0000000000000000000000000000000000000202` | NATIVE_STAKE_INFO | Get stake information | 20-byte address | (amount, validator, unbond_height) | 3,000 |

#### 3.3.3 Extended EVM Precompiles (Optional)

Standard Ethereum precompiles at `0x01`–`0x09` will be included for compatibility:

| Address | Name | Gas Cost |
|---------|------|----------|
| `0x01` | ECRECOVER | 3,000 |
| `0x02` | SHA2-256 | 60 + 12×word_count |
| `0x03` | RIPEMD-160 | 600 + 120×word_count |
| `0x04` | IDENTITY | 15 + 3×word_count |
| `0x05` | MODEXP | Complex (EIP-198) |
| `0x06` | BN256_ADD | 150 (EIP-1108) |
| `0x07` | BN256_SCALAR_MUL | 6,000 (EIP-1108) |
| `0x08` | BN256_PAIRING | 45,000 + 34,000×k (EIP-1108) |
| `0x09` | BLAKE2F | Complex (EIP-152) |

### 3.4 Gas Schedule

#### 3.4.1 Base Gas Costs

| Operation | Gas Cost | Notes |
|-----------|----------|-------|
| G_transaction | 21,000 | Standard EVM transaction |
| G_transaction_create | 53,000 | Contract creation |
| G_tx_zero_data | 4 | Zero byte in calldata |
| G_tx_non_zero_data | 16 | Non-zero byte in calldata |
| G_new_account | 25,000 | Creating new account |
| G_call_value_transfer | 9,000 | Sending value in call |

#### 3.4.2 Post-Quantum Crypto Gas Premium

Post-quantum operations are computationally more expensive. Gas costs are calibrated to reflect actual resource consumption:

| Operation | Classical Equivalent | PQ Gas Cost | Ratio |
|-----------|---------------------|-------------|-------|
| Signature Verify (Ed25519) | ECRECOVER (3,000) | MLDSA65_VERIFY (50,000) | ~17× |
| Signature Size | 64 bytes | 3,293 bytes | ~51× |
| Hash | SHA2-256 (60) | SHA3-256 (30) | 0.5× |
| Key Exchange | ECDH (varies) | MLKEM (35,000) | ~10× |

#### 3.4.3 Dynamic Gas Adjustment

Gas costs for PQC operations will be adjusted over time based on:

1. **Hardware Acceleration**: As AVX-512 and dedicated PQC hardware become available, gas costs decrease
2. **Batch Verification**: Batch operations reduce per-unit cost (amortized verification)
3. **Algorithm Maturity**: As PQ algorithms are optimized, gas costs track real-world performance

### 3.5 Account Model

#### 3.5.1 Address Mapping

Qanto's native addresses (64-char hex derived from ML-DSA-65 pubkey) map to EVM addresses (20-byte) via:

```
evm_address = last_20_bytes(keccak256(native_pubkey))
```

This ensures:
- Deterministic mapping from native to EVM address
- No collisions (Qanto address space >> EVM address space)
- Reversible with lookup table

#### 3.5.2 Account Types

| Type | Description | EVM Compatible? |
|------|-------------|-----------------|
| Native Account | Qanto address with PQ identity | Yes (mapped) |
| EVM Account | Standard EVM address | Yes |
| Contract Account | EVM-deployed contract | Yes |
| Precompile Account | Native PQC/bridge contracts | Yes |

### 3.6 Transaction Types

#### 3.6.1 EVM Transaction (Type 0x02)

```rust
struct EvmTransaction {
    chain_id: u64,
    nonce: u64,
    gas_price: u128,
    gas_limit: u64,
    to: Option<Address>, // None for contract creation
    value: u128,
    data: Vec<u8>,
    access_list: Vec<(Address, Vec<Hash>)>,
    // Signature (Ed25519 for compatibility)
    v: u8,
    r: H256,
    s: H256,
}
```

#### 3.6.2 Native-to-EVM Bridge Transaction

```rust
struct BridgeToEvm {
    native_tx_hash: H256,
    evm_call_data: Vec<8>,
    gas_limit: u64,
    // Signed with ML-DSA-65 (native)
    pq_signature: MlDsa65Signature,
}
```

### 3.7 State Mapping

#### 3.7.1 Dual State Tree

```
┌─────────────────────────────────────────────────────────────────┐
│                     Qanto World State                            │
│  ┌─────────────────────────┐  ┌─────────────────────────────┐  │
│  │   Native State Trie     │  │    EVM State Trie            │  │
│  │  (Merkle-Patricia)      │  │  (Merkle-Patricia)           │  │
│  │                         │  │                              │  │
│  │  - Native balances      │  │  - Contract code             │  │
│  │  - Validator stakes     │  │  - Contract storage          │  │
│  │  - UTXO set             │  │  - EVM account nonces        │  │
│  │  - PQ identity records  │  │  - Mapped native balances    │  │
│  └─────────────────────────┘  └─────────────────────────────┘  │
│                              │                                   │
│                    ┌─────────▼──────────┐                       │
│                    │   Bridge Mapping   │                       │
│                    │  (address ↔ addr)  │                       │
│                    └────────────────────┘                       │
└─────────────────────────────────────────────────────────────────┘
```

#### 3.7.2 State Synchronization

- Native balance changes reflect in EVM state via bridge mapping
- EVM contract state is accessible to native contracts via precompiles
- Atomicity guaranteed by single state root commitment

---

## 4. Migration Path for Existing Contracts

### 4.1 Direct Deployment

Existing Solidity contracts can be deployed directly to Qanto's EVM layer with:

1. **No code changes required** for standard ERC-20, ERC-721, DeFi contracts
2. **MetaMask configuration** — Add Qanto as custom network
3. **Tooling compatibility** — Hardhat, Foundry, Truffle all work

### 4.2 Post-Quantum Enhancement Path

Contracts requiring quantum resistance can progressively adopt PQC:

#### Phase 1: Hybrid Signatures (Recommended)
```solidity
// Use ML-DSA-65 + Ed25519 hybrid for signature verification
contract HybridWallet {
    function verify(
        bytes calldata mlDsaPubkey,
        bytes calldata message,
        bytes calldata mlDsaSig
    ) external returns (bool) {
        // Call precompile at 0x0000...0100
        bool pqValid = callPqcVerify(mlDsaPubkey, message, mlDsaSig);
        // Keep Ed25519 for backward compatibility
        bool classicalValid = ecrecover(...) == owner;
        return pqValid && classicalValid;
    }
}
```

#### Phase 2: Pure Post-Quantum
```solidity
// Future: ML-DSA-65 only (once battle-tested)
contract PqWallet {
    function verify(
        bytes calldata pubkey,
        bytes calldata message,
        bytes calldata signature
    ) external pure returns (bool) {
        // Direct precompile call
        (bool success, bytes memory result) = address(0x100).call(
            abi.encode(pubkey, message, signature)
        );
        return success && abi.decode(result, (bool));
    }
}
```

### 4.3 Bridge Contracts

For contracts that need to interact with Qanto's native features:

```solidity
contract NativeStakingBridge {
    address constant NATIVE_STAKE_INFO = address(0x202);
    
    function getStakeInfo(address user) external view returns (uint256, address, uint256) {
        (bool success, bytes memory data) = NATIVE_STAKE_INFO.staticcall(
            abi.encode(user)
        );
        require(success, "Native call failed");
        return abi.decode(data, (uint256, address, uint256));
    }
}
```

### 4.4 Contract Migration Checklist

| Step | Action | Tooling |
|------|--------|---------|
| 1 | Compile Solidity with solc 0.8.x | solc, hardhat |
| 2 | Deploy via Ethereum RPC endpoint | MetaMask, ethers.js |
| 3 | Verify contract on Qanto Explorer | Sourcify |
| 4 | Test with PQC precompiles | Testnet deployment |
| 5 | Audit PQC integration | Security review |
| 6 | Mainnet deployment | Production |

---

## 5. Security Considerations

### 5.1 Attack Vectors

| Vector | Description | Mitigation |
|--------|-------------|------------|
| **Precompile Bugs** | Native code vulnerabilities | Extensive testing, formal verification |
| **Gas Miscalibration** | PQC ops underpriced | Conservative initial pricing, governance adjustment |
| **Address Collision** | EVM↔Native mapping collision | Use Qanto address as source of truth |
| **Reentrancy** | Standard EVM reentrancy | Checks-effects-interactions, reentrancy guards |
| **Signature Malleability** | EIP-2 protection | Enforce s-value lower bound |
| **Flash Loan Attacks** | Price oracle manipulation | Time-weighted averages, multiple oracles |

### 5.2 Precompile Security

Precompile contracts require the highest security standard:

1. **Formal Verification**: Mathematical proof of correctness for cryptographic operations
2. **Multiple Implementations**: Independent implementations for cross-verification
3. **Extensive Fuzzing**: Property-based testing with arbitrary inputs
4. **Side-Channel Resistance**: Constant-time implementations, no secret-dependent branches
5. **Audit Requirements**: Two independent audits before mainnet activation

### 5.3 EVM-Specific Risks

| Risk | Mitigation |
|------|------------|
| Integer overflow | Solidity 0.8+ built-in checks |
| Reentrancy | ReentrancyGuard, checks-effects-interactions |
| Front-running | Commit-reveal schemes, private mempool |
| Denial of service | Gas limits on external calls |
| Unchecked return values | SafeERC20, return value checks |

### 5.4 Bridge Security

The native-EVM bridge introduces additional risk:

1. **Atomicity**: Bridge operations must be atomic (all-or-nothing)
2. **Replay Protection**: Unique identifiers for cross-layer calls
3. **Rate Limiting**: Prevent bridge flooding attacks
4. **Emergency Pause**: Circuit breaker for bridge contract

### 5.5 Post-Quantum Security Considerations

| Consideration | Impact | Mitigation |
|---------------|--------|------------|
| Larger signatures | Higher storage/bandwidth | Gas pricing reflects cost |
| New attack surfaces | PQ algorithms less battle-tested | Hybrid schemes during transition |
| Algorithm deprecation | Future PQ vulnerabilities | Crypto-agility, upgradeable precompiles |
| Side-channel attacks | Timing/power analysis | Constant-time implementations |

---

## 6. Implementation Plan

### 6.1 Phase 1: Core EVM (Q1 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| Integrate REVM into qanto-node | 4 weeks | REVM finalization |
| Implement Ethereum JSON-RPC | 2 weeks | REVM integration |
| Native-EVM address mapping | 1 week | Account model design |
| Basic transaction relay | 2 weeks | RPC + REVM |
| Testnet deployment | 2 weeks | All above |

### 6.2 Phase 2: Precompile Contracts (Q2 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| ML-DSA-65 verify precompile | 2 weeks | PQC library integration |
| ML-KEM precompiles | 2 weeks | ML-KEM finalization |
| SHA3-256 precompile | 1 week | - |
| Native bridge precompiles | 2 weeks | Account mapping |
| Gas schedule calibration | 1 week | Performance testing |

### 6.3 Phase 3: Tooling & Ecosystem (Q3 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| MetaMask network config | 1 week | Testnet stability |
| Hardhat/Foundry plugins | 2 weeks | RPC compatibility |
| Contract verification service | 2 weeks | Block explorer |
| Developer documentation | 2 weeks | All features stable |
| Bug bounty program | Ongoing | Mainnet readiness |

### 6.4 Phase 4: Security & Hardening (Q4 2027)

| Task | Effort | Dependencies |
|------|--------|--------------|
| External security audit | 4 weeks | Feature freeze |
| Formal verification of precompiles | 4 weeks | Audit findings |
| Performance optimization | 2 weeks | Profiling results |
| Mainnet activation | 1 week | All audits passed |

---

## 7. Backward Compatibility

### 7.1 Non-Breaking Changes

The EVM compatibility layer is **fully backward compatible** with existing Qanto functionality:

- Native transactions continue to work unchanged
- Native contract execution unaffected
- Consensus rules unchanged
- No state migration required

### 7.2 Activation Mechanism

EVM compatibility activates at a predetermined block height:

```rust
pub const EVM_ACTIVATION_HEIGHT: u64 = TBD; // Governance-controlled
```

Before activation height:
- EVM transactions are rejected
- Precompile addresses are reserved but inactive
- State mapping is prepared but unused

After activation height:
- Full EVM execution enabled
- Precompile contracts active
- Bridge mapping operational

### 7.3 Dual Execution Environment

Post-activation, Qanto supports dual execution:

```
Block N
├── Native Transactions (processed by QantoDAG)
│   ├── Transfer
│   ├── Stake
│   └── ...
└── EVM Transactions (processed by REVM)
    ├── Contract Deployment
    ├── Contract Call
    └── ...
```

Both transaction types share:
- Same block inclusion rules
- Same fee market (base fee + priority)
- Same finality gadget
- Same state commitment (unified state root)

---

## 8. Governance and Upgrades

### 8.1 EVM Upgrades

EVM specification upgrades (e.g., EOF, EIP-xxxx) are governed through:

1. **QIP Proposal**: Technical specification and rationale
2. **Community Review**: 30-day discussion period
3. **Testnet Activation**: Deploy to testnet first
4. **Mainnet Vote**: Token-holder approval
5. **Activation Height**: Coordinated network upgrade

### 8.2 Precompile Upgrades

Precompile contract upgrades require:

- **Security audit** of new implementation
- **Backward compatibility** with existing interfaces
- **Gas schedule update** if performance changes
- **Governance approval** via standard QIP process

### 8.3 Emergency Procedures

For critical EVM vulnerabilities:

1. **Security Council** can pause EVM execution (not native execution)
2. **Patch deployment** via governance fast-track
3. **Community notification** within 4 hours
4. **Post-incident review** and permanent fix

---

## 9. References

- [QCP-021: Testnet Launch Plan](QCP-021_Testnet_Launch.md)
- [QCP-015: On-Chain Treasury](QCP-015_OnChain_Treasury.md)
- [Qanto Tokenomics](../guide/TOKENOMICS.md)
- [Security Best Practices](../guide/SECURITY_BEST_PRACTICES.md)
- [Post-Quantum Cryptography](../security/post-quantum.md)
- [Ethereum Yellow Paper](https://ethereum.github.io/yellowpaper/paper.pdf)
- [REVM Documentation](https://github.com/bluealloy/revm)
- [NIST PQC Standards](https://csrc.nist.gov/projects/post-quantum-cryptography)

---

## 10. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| EVM Specialist | — | Pending |
| Community Lead | — | Pending |

---

*Last updated: 2026-09-10 — QANTO v1.0.0-testnet*
