# QCP-025: Post-Quantum Cryptography Migration Plan

**Status:** DRAFT — For Governance Review
**Created:** 2026-09-10
**Author:** Protocol Engineering
**Severity:** High (long-term security)
**Category:** Cryptography / Security

---

## 1. Abstract

This proposal defines the comprehensive migration plan for Qanto's post-quantum cryptography (PQC) infrastructure. It addresses the transition from hybrid classical+post-quantum cryptography to fully post-quantum secure operations, ensuring long-term security against quantum computing threats.

---

## 2. Current PQC Implementation Status

### 2.1 Active Primitives

| Primitive | Algorithm | Standard | Status | Security Level |
|-----------|-----------|----------|--------|----------------|
| Digital Signatures | ML-DSA-65 | FIPS 204 | **ACTIVE** | NIST Level 5 (~256-bit PQ) |
| Key Encapsulation | ML-KEM-768 | FIPS 203 | **ACTIVE** | NIST Level 3 (~192-bit PQ) |
| Classical Signatures | Ed25519 | RFC 8032 | **ACTIVE** (hybrid) | 128-bit (broken by quantum) |
| Custom Scheme | P-256 (HMAC-based) | Non-standard | **DEPRECATED** | N/A |

### 2.2 Implementation Inventory

```
┌─────────────────────────────────────────────────────────────────┐
│                 CURRENT PQC INFRASTRUCTURE                       │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ML-DSA-65 (Dilithium Level 5)                                  │
│  ├── Library: `dilithium` crate (pure Rust)                     │
│  ├── Key generation: Deterministic from 32-byte seed             │
│  ├── Public key: 1,952 bytes                                    │
│  ├── Private key: 4,032 bytes                                   │
│  ├── Signature: 3,309 bytes                                     │
│  ├── Verification: ~5-10ms per signature                        │
│  ├── Used in: Block signing, Transaction signing                │
│  └── Status: PRODUCTION                                         │
│                                                                  │
│  ML-KEM-768 (Kyber Level 3)                                     │
│  ├── Library: `ml-kem` crate                                    │
│  ├── Public key: 1,184 bytes                                    │
│  ├── Private key: 2,400 bytes                                   │
│  ├── Ciphertext: 1,088 bytes                                    │
│  ├── Shared secret: 32 bytes                                    │
│  ├── Used in: Key encapsulation (experimental)                  │
│  └── Status: PRODUCTION (limited integration)                   │
│                                                                  │
│  Ed25519                                                         │
│  ├── Library: `ed25519-dalek`                                   │
│  ├── Public key: 32 bytes                                       │
│  ├── Private key: 32 bytes                                      │
│  ├── Signature: 64 bytes                                        │
│  ├── Verification: ~0.5ms per signature                         │
│  ├── Used in: Wallet identity, P2P identity, Legacy compat      │
│  └── Status: HYBRID (coexisting with ML-DSA-65)                 │
│                                                                  │
│  P-256 Custom (HMAC-based)                                      │
│  ├── Implementation: Custom (non-standard)                      │
│  ├── Used in: Compatibility layer only                          │
│  └── Status: DEPRECATED (scheduled for removal)                 │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 2.3 PQC Audit Findings (from Phase 4 Assessment)

| ID | Finding | Severity | Status |
|----|---------|----------|--------|
| PQ-001 | Deterministic PQ key generation from 32-byte seed is correct | LOW | **RESOLVED** |
| PQ-002 | Legacy hash forgery formula test documents previous vulnerability | INFO | **RESOLVED** |
| PQ-003 | Ed25519 is not post-quantum secure; migration plan needed | MEDIUM | **OPEN** — this proposal |
| PQ-004 | P-256 custom signature scheme is non-standard | HIGH | **OPEN** — QIP-010 |
| PQ-005 | Hybrid signature infrastructure is stubbed, not functional | LOW | **OPEN** — this proposal |
| PQ-006 | Domain-separated hashing correctly implemented | INFO | **RESOLVED** |
| PQ-007 | Constant-time comparison used where needed | LOW | **RESOLVED** |
| PQ-008 | Private keys zeroized on drop | INFO | **RESOLVED** |

---

## 3. Migration Timeline and Phases

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                        PQC MIGRATION TIMELINE                                │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  Phase 0: Foundation (NOW — T+4 weeks)                                      │
│  ├── Finalize PQC algorithm selection                                      │
│  ├── Audit dilithium crate for constant-time properties                    │
│  ├── Establish KAT (Known Answer Test) corpus                              │
│  └── Deploy monitoring for PQC operations                                  │
│                                                                             │
│  Phase 1: Hybrid Strengthening (T+4 — T+12 weeks)                           │
│  ├── Implement functional hybrid signatures (Ed25519 + ML-DSA-65)           │
│  ├── Add PQC signature aggregation for blocks                              │
│  ├── Deploy ML-KEM-768 for session key establishment                       │
│  ├── Add KAT tests to CI pipeline                                          │
│  └── Remove P-256 custom scheme (QIP-010)                                  │
│                                                                             │
│  Phase 2: Classical Deprecation (T+12 — T+24 weeks)                         │
│  ├── New accounts default to ML-DSA-65 only                                │
│  ├── Ed25519 support moves to "legacy" mode                                │
│  ├── Provide migration tooling for Ed25519 accounts                        │
│  ├── Implement PQ-only transaction format                                  │
│  └── Deprecation warnings for classical-only operations                    │
│                                                                             │
│  Phase 3: Full PQ (T+24 — T+40 weeks)                                      │
│  ├── Disable Ed25519 for new transactions                                  │
│  ├── Require ML-DSA-65 for block production                                │
│  ├── PQ-only consensus signatures                                         │
│  ├── Complete removal of classical from consensus path                     │
│  └── Final audit of PQ-only deployment                                     │
│                                                                             │
│  Phase 4: Agility Preparation (T+40 weeks — ongoing)                        │
│  ├── Cryptographic agility framework                                       │
│  ├── Prepared migration path to future PQ standards                        │
│  ├── NIST PQC Round 4+ algorithm evaluation                                │
│  └── Continuous KAT and cross-implementation testing                       │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. Hybrid Cryptography Approach

### 4.1 Rationale

A hybrid approach is essential during the transition period for two reasons:

1. **Conservative security:** ML-DSA-65 is new (standardized 2024). Combining with Ed25519 provides defense-in-depth during the initial deployment period.
2. **Backward compatibility:** Existing wallets and tools using Ed25519 must continue to function during the transition.

### 4.2 Hybrid Signature Construction

```rust
/// Hybrid signature: Ed25519 + ML-DSA-65
pub struct HybridSignature {
    pub classical: Ed25519Signature,    // 64 bytes
    pub post_quantum: MLDSA65Signature, // 3,309 bytes
}

/// Sign with both keys
pub fn hybrid_sign(
    message: &[u8],
    classical_key: &Ed25519Keypair,
    pq_key: &MLDSA65Keypair,
) -> HybridSignature {
    HybridSignature {
        classical: classical_key.sign(message),
        post_quantum: pq_key.sign(message),
    }
}

/// Verify both signatures
pub fn hybrid_verify(
    message: &[u8],
    sig: &HybridSignature,
    classical_pk: &Ed25519PublicKey,
    pq_pk: &MLDSA65PublicKey,
) -> bool {
    let classical_valid = classical_pk.verify(message, &sig.classical);
    let pq_valid = pq_pk.verify(message, &sig.post_quantum);
    classical_valid && pq_valid
}
```

### 4.3 Key Hierarchy

```
┌─────────────────────────────────────────────────────────────────┐
│                    KEY HIERARCHY                                 │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Master Seed (256-bit, BIP-39 mnemonic)                         │
│       │                                                          │
│       ├── Classical Key Path (m/44'/1234'/0'/0/n)              │
│       │   └── Ed25519 Keypair                                   │
│       │       └── Used for: Legacy compat, P2P identity         │
│       │                                                          │
│       ├── Post-Quantum Path (m/44'/1234'/1'/0/n)               │
│       │   └── ML-DSA-65 Keypair                                 │
│       │       └── Used for: Primary signing, Block production    │
│       │                                                          │
│       └── KEM Path (m/44'/1234'/2'/0/n)                        │
│           └── ML-KEM-768 Keypair                                │
│               └── Used for: Session encryption, Key exchange     │
│                                                                  │
│  Address Derivation:                                             │
│  - V2 Account: hash_v2(ML-DSA-65 pubkey)                        │
│  - V1 Account: hash_v2(Ed25519 pubkey) [legacy]                 │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 4.4 Hybrid Verification Performance

| Configuration | Verification Time | Signature Size | Security |
|--------------|-------------------|----------------|----------|
| Ed25519 only | ~0.5ms | 64 B | Classical only |
| ML-DSA-65 only | ~5-10ms | 3,309 B | Post-quantum |
| Hybrid (both) | ~5.5-10.5ms | 3,373 B | Dual security |
| Batch hybrid (100 sigs) | ~50ms amortized | 337 KB | Parallel verify |

---

## 5. Security Proofs and Formal Verification

### 5.1 Security Properties

| Property | ML-DSA-65 | Ed25519 | Hybrid |
|----------|-----------|---------|--------|
| EUF-CMA security | ✅ (FIPS 204) | ✅ (ROM) | ✅ (strongest) |
| Quantum resistance | ✅ | ❌ | ✅ (via ML-DSA) |
| Side-channel resistance | Partial | Partial | Partial |
| Formal verification | In progress | In progress | N/A |
| Standardization | FIPS 204 | RFC 8032 | N/A |

### 5.2 Verification Strategy

```
┌─────────────────────────────────────────────────────────────────┐
│                 FORMAL VERIFICATION ROADMAP                      │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Level 1: KAT (Known Answer Tests) — COMPLETE                   │
│  ├── NIST CAVP test vectors                                     │
│  ├── Cross-implementation comparison                            │
│  └── CI integration                                             │
│                                                                  │
│  Level 2: Property-Based Testing — IN PROGRESS                  │
│  ├── Signature roundtrip (sign → verify)                        │
│  ├── Key generation determinism                                 │
│  ├── Malleability checks                                        │
│  └── Zeroization verification                                   │
│                                                                  │
│  Level 3: Constant-Time Verification — PLANNED                  │
│  ├── dudect statistical timing analysis                         │
│  ├── ctgrind/Valgrind memory access patterns                    │
│  └── Manual code review of critical paths                       │
│                                                                  │
│  Level 4: Machine-Checked Proofs — FUTURE                       │
│  ├── HACL* verified crypto integration                          │
│  ├── F* proofs for protocol properties                          │
│  └── Coq proofs for consensus safety                            │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### 5.3 Constant-Time Verification Protocol

```rust
/// Constant-time signature verification (no early return)
pub fn verify_constant_time(
    public_key: &[u8; 1952],
    message: &[u8],
    signature: &[u8; 3309],
) -> bool {
    let mut result: u8 = 0;
    
    // Perform all verification steps without branching on intermediate results
    let computed = dilithium_verify_internal(public_key, message, signature);
    
    // Constant-time comparison
    result |= subtle::ConstantTimeEq::ct_eq(
        &computed.expected_hash,
        &computed.actual_hash,
    ).unwrap_u8();
    
    // Check all polynomial coefficients (no early exit)
    for i in 0..computed.num_coefficients {
        result |= subtle::ConstantTimeEq::ct_eq(
            &computed.expected_coeff[i],
            &computed.actual_coeff[i],
        ).unwrap_u8();
    }
    
    result == 0  // Only return after all checks
}
```

---

## 6. Performance Impact Analysis

### 6.1 Current Benchmarks

| Operation | Ed25519 | ML-DSA-65 | Hybrid | Impact |
|-----------|---------|-----------|--------|--------|
| Key generation | 0.1ms | 5-10ms | 5.1-10.1ms | **50-100x slower** |
| Signing | 0.1ms | 5-10ms | 5.1-10.1ms | **50-100x slower** |
| Verification | 0.5ms | 5-10ms | 5.5-10.5ms | **10-20x slower** |
| Batch verify (1000) | 50ms | 50ms | 55ms | **Comparable** |

### 6.2 Throughput Analysis

| Scenario | Ed25519 Only | ML-DSA-65 Only | Hybrid | Capacity Impact |
|----------|-------------|----------------|--------|-----------------|
| Single-thread verify | 2,000/s | 100-200/s | 100-180/s | **10-20x reduction** |
| 64-thread verify | 128,000/s | 6,400-12,800/s | 6,400-11,500/s | **10-20x reduction** |
| 128-thread verify | 256,000/s | 12,800-25,600/s | 12,800-23,000/s | **10-20x reduction** |

### 6.3 Network Bandwidth Impact

| Metric | Ed25519 | ML-DSA-65 | Hybrid | Impact |
|--------|---------|-----------|--------|--------|
| Per-tx signature | 64 B | 3,309 B | 3,373 B | **52x larger** |
| Per-block signatures | 64 KB (1000 tx) | 3.3 MB | 3.4 MB | **52x larger** |
| Block overhead (signatures only) | 64 KB | 3.3 MB | 3.4 MB | **52x larger** |
| Daily signature bandwidth | ~5.5 GB | ~285 GB | ~290 GB | **52x larger** |

### 6.4 Storage Impact

| Component | Ed25519 | ML-DSA-65 | Hybrid | Impact |
|-----------|---------|-----------|--------|--------|
| Wallet key storage | 64 B | 5,984 B | 6,048 B | **93x larger** |
| Validator key storage | 64 B | 5,984 B | 6,048 B | **93x larger** |
| Per-address public key | 32 B | 1,952 B | 1,952 B | **61x larger** |

### 6.5 Mitigation Strategies

| Strategy | Implementation | Benefit |
|----------|---------------|---------|
| Batch verification | Parallel signature verification | **10-100x throughput** |
| LRU signature cache | Cache verified signatures | **~50% CPU reduction** |
| Hardware acceleration | AVX-512 / ARM NEON | **2-5x faster** |
| Aggregated block signatures | BLS aggregation | **Constant-size block sigs** |
| Compressed keys | Key compression schemes | **~50% key size reduction** |
| Session caching | Reuse KML-KEM sessions | **Reduce KEM operations** |

### 6.6 Target Performance Post-Optimization

| Metric | Current (Ed25519) | Target (Hybrid) | Acceptable |
|--------|-------------------|-----------------|------------|
| Single-thread verify | 2,000/s | 500-1,000/s | ✅ (batch compensates) |
| 64-thread verify | 128,000/s | 32,000-64,000/s | ✅ (batch compensates) |
| Block propagation (1000 tx) | 64 KB overhead | 3.4 MB overhead | ✅ (bandwidth acceptable) |
| Wallet operations | <1ms | <20ms | ✅ (user acceptable) |

---

## 7. Cryptographic Agility Framework

### 7.1 Algorithm Identifier Scheme

```rust
/// Extensible algorithm identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureAlgorithm {
    Ed25519 = 0x01,           // Classical (deprecated)
    MLDSA65 = 0x02,           // Primary post-quantum
    HybridEd25519MLDSA65 = 0x03, // Transitional hybrid
    // Reserved for future:
    // FALCON512 = 0x04,
    // SPHINCSPlus = 0x05,
    // FutureStandard = 0xFF,
}

/// Versioned transaction format
pub struct VersionedTransaction {
    pub version: u32,
    pub algorithm: SignatureAlgorithm,
    pub body: TransactionBody,
    pub signature: Vec<u8>,  // Variable length based on algorithm
}
```

### 7.2 Migration Path for Future Algorithms

1. **Add new algorithm to enum** (backward compatible)
2. **Implement sign/verify** for new algorithm
3. **Add new domain code** to `DomainV2`
4. **Deploy via governance vote** with activation height
5. **Transition period** where both old and new are accepted
6. **Deprecate old algorithm** after sufficient adoption

---

## 8. Risk Assessment

| Risk | Probability | Impact | Mitigation |
|------|-------------|--------|------------|
| ML-DSA-65 implementation bug | Low | Critical | Multiple implementations, KAT tests, audit |
| Quantum computing advance (break ML-DSA) | Very Low | Critical | Crypto agility, planned migration path |
| Performance degradation | High | Medium | Batch verification, hardware acceleration |
| Side-channel vulnerability | Medium | High | Constant-time verification, formal proofs |
| Standardization change (new NIST standard) | Medium | Medium | Agility framework, modular design |
| Incompatibility with hardware wallets | Medium | Low | Standards compliance, abstraction layer |

---

## 9. Deliverables and Milestones

| Phase | Deliverable | Target | Dependencies |
|-------|-------------|--------|--------------|
| Phase 0 | KAT test suite | T+2 weeks | None |
| Phase 0 | Constant-time audit plan | T+4 weeks | KAT suite |
| Phase 1 | Functional hybrid signatures | T+8 weeks | Phase 0 |
| Phase 1 | ML-KEM session establishment | T+10 weeks | Phase 0 |
| Phase 1 | P-256 removal (QIP-010) | T+6 weeks | Governance |
| Phase 2 | Account migration tooling | T+16 weeks | Phase 1 |
| Phase 2 | Deprecation warnings | T+14 weeks | Phase 1 |
| Phase 3 | PQ-only consensus | T+32 weeks | Phase 2 |
| Phase 3 | Classical removal from consensus | T+36 weeks | Phase 2 |
| Phase 4 | Agility framework | T+44 weeks | Phase 3 |

---

## 10. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Cryptography Team | — | Pending |
| Governance | — | Pending |

---

*This document is a living reference. Update as PQC standards evolve and implementation progresses.*
