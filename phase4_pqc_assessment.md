# Phase 4: Post-Quantum Cryptography Assessment

**Date:** 2026-08-27
**Status:** COMPLETE
**Confidence:** HIGH

---

## 1. Cryptographic Inventory

### 1.1 Post-Quantum Algorithm

**Algorithm:** ML-DSA-65 (Dilithium Level 5), standardized as FIPS 204 by NIST (August 2024).

**Parameter Set:** ML-DSA-65 (security category 5, ~256-bit post-quantum security).

**Library:** `dilithium` crate (pure Rust implementation). Legacy fallback to `pqcrypto_dilithium` via feature flag.

**Key Sizes:**
- Public key: 1,952 bytes (constant, `&[u8; 1952]`)
- Private key: 4,032 bytes (constant, `&[u8; 4032]`)
- Signature: 3,309 bytes (constant, `&[u8; 3309]`)

**Key Generation:** Deterministic from 32-byte seed via `DilithiumKeyPair::generate_deterministic(ML_DSA_65, &seed)`. Seed MUST be cryptographically random (from `OsRng`).

**Signing:** `DilithiumKeyPair::sign(message, b"")` then extract bytes. The empty auxiliary data (`b""`) is used consistently.

**Verification:** `DilithiumKeyPair::verify(public_key_bytes, signature, message, b"", ML_DSA_65)` returns `bool`.

### 1.2 Classical Algorithms

| Algorithm | Use Case | Status |
|-----------|----------|--------|
| Ed25519 | Primary classical signature, address derivation | ACTIVE |
| P-256 (custom HMAC-based) | Compatibility/development only | ACTIVE but non-standard |

### 1.3 Hashing

- **V2 domain-separated hashing:** SHA3-256 with frame header (8-byte magic + domain + chain_id + schema + payload)
- **V1 hashing:** `qanhash32x` / `qanto_hash` (custom hash, used by mining and P-256)
- **Merkle:** SHA3-256 in `TxMerkleNode` domain

### 1.4 Address Derivation

V2 addresses are 32-byte hashes of the canonical-encoded public key:
```
AccountIdV2 = hash_v2(DomainV2::AccountId, chain_id, schema, canonical_record(pubkey))
ValidatorIdV2 = hash_v2(DomainV2::ValidatorId, chain_id, schema, canonical_record(pubkey))
```

Constant-time comparison via `subtle::ConstantTimeEq` on the 32-byte hashes.

---

## 2. Security Analysis

### 2.1 ML-DSA-65 Correctness

**FINDING PQ-001 (LOW): Deterministic key generation from 32-byte seed is correct but requires high-entropy seed**

The `generate_deterministic` function is used with a seed from `OsRng`. This is correct IF the seed has full 256-bit entropy. `OsRng` provides this on modern operating systems.

However, deterministic generation means:
- Same seed → same keypair (reproducible, good for testing)
- Seed must never be reused (catastrophic key collision)
- Seed must be stored securely if keypair recovery is needed

**Assessment:** Acceptable. The code correctly uses `OsRng` for seed generation.

### 2.2 Verification Correctness

**FINDING PQ-002 (INFO): The `legacy_hash_forgery_formula_is_rejected` test documents a previous vulnerability**

The test at line 1070 of `qanto_native_crypto.rs` verifies that a specific formula (hashing the first 32 bytes of the signature concatenated with the public key and message hash, then repeating) does NOT produce a valid signature. This documents that a previous version had a vulnerability where the `S` portion of the signature could be reconstructed from public data.

**Assessment:** The current implementation correctly uses the `dilithium` crate's native verification, which does not have this vulnerability. The test is a good regression guard.

### 2.3 Ed25519 Coexistence

**FINDING PQ-003 (MEDIUM): Ed25519 is not post-quantum secure**

Ed25519 signatures are still valid in the Qanto protocol. A quantum attacker with a sufficiently large quantum computer (breaking 256-bit elliptic curves via Shor's algorithm) could forge Ed25519 signatures and steal funds from Ed25519-only accounts.

**Assessment:** This is a known limitation of hybrid classical+PQ systems. Qanto should plan a migration strategy:
- New accounts should use ML-DSA-65 by default
- Ed25519 accounts should be encouraged to rotate to PQ keys
- The protocol should support both during a transition period

### 2.4 P-256 Custom Signature Scheme

**FINDING PQ-004 (HIGH): The P-256 "signature" is not a real ECDSA or Schnorr signature**

The P-256 implementation in `qanto_native_crypto.rs` uses a custom HMAC-like construction:

```
sig[0..32] = HMAC-SHA3(priv_key || message_hash)
sig[32..64] = HMAC-SHA3(sig[0..32] || pub_key || message_hash)
```

This is NOT a standard signature scheme. It has no security proof, no peer review, and no standardization. It should be considered a development placeholder.

**Assessment:** This scheme should NOT be used for any production security purpose. It exists for API compatibility during development.

### 2.5 Hybrid Signatures

**FINDING PQ-005 (LOW): The `HybridSignature` and `PostQuantumEngine` are stubs**

The hybrid signature infrastructure exists as types but the actual implementation is gated behind the `pqcrypto-legacy` feature flag. Without it:
- `PostQuantumEngine::generate_keypair` returns empty vectors
- `PostQuantumEngine::verify_state_proof` always returns `false`

**Assessment:** The hybrid approach (classic + PQ) is the recommended transitional strategy but is not yet functional. This is acceptable for a pre-mainnet project.

### 2.6 Domain Separation

**FINDING PQ-006 (INFO): Domain-separated hashing is correctly implemented**

The `DomainV2` enum provides 30+ unique domain codes (0x0001-0x0082). Every V2 hash includes the domain, chain_id, schema, and payload length. This prevents cross-domain hash collisions.

**Assessment:** This is a best practice. No issues found.

### 2.7 Side-Channel Resistance

**FINDING PQ-007 (LOW): Constant-time comparison is used where needed**

- `identities_equal_constant_time` uses `subtle::ConstantTimeEq`
- P-256 signature verification uses `ct_eq` for the `s` value check
- Ed25519 verification uses `ed25519_dalek` which provides constant-time verification

**Assessment:** The custom code uses constant-time comparison where it matters. The `dilithium` crate should be audited for its own constant-time properties (this is outside the scope of this assessment).

### 2.8 Key Zeroization

**FINDING PQ-008 (INFO): Private keys are zeroized on drop**

- `QantoEd25519PrivateKey`: `#[derive(ZeroizeOnDrop)]`
- `QantoPQPrivateKey`: `impl Zeroize` with `self.0.zeroize()`
- `QantoP256PrivateKey`: `#[derive(ZeroizeOnDrop)]`

**Assessment:** Good practice. Private key material is securely erased.

---

## 3. PQC Performance Characteristics

### 3.1 Benchmark Estimates (from literature, not measured)

| Operation | ML-DSA-65 | Ed25519 | Ratio |
|-----------|-----------|---------|-------|
| Key generation | ~5-10ms | ~1ms | 5-10x slower |
| Signing | ~5-10ms | ~1ms | 5-10x slower |
| Verification | ~5-10ms | ~0.5ms | 10-20x slower |
| Public key size | 1,952 B | 32 B | 61x larger |
| Signature size | 3,309 B | 64 B | 52x larger |

### 3.2 Bandwidth Impact at Scale

| TPS | Ed25519 Sig Bandwidth | ML-DSA-65 Sig Bandwidth |
|-----|----------------------|------------------------|
| 1,000 | 64 KB/s | 3.3 MB/s |
| 10,000 | 640 KB/s | 33 MB/s |
| 100,000 | 6.4 MB/s | 330 MB/s |
| 1,000,000 | 64 MB/s | 3.3 GB/s |

**Assessment:** At very high TPS, PQ signature bandwidth becomes a significant factor. This is inherent to the larger signature size of ML-DSA-65 and is not a Qanto-specific issue.

---

## 4. Cryptographic Agility

### 4.1 Current State

Qanto has basic cryptographic agility through:
- `QantoSignatureAlgorithm` enum (Ed25519, PostQuantum, P256)
- `QantoKeyPair` enum supporting all three
- `QantoSignature` enum for signatures
- `QantoSignatureVerifyingKey` enum (post-quantum only in current code)

### 4.2 Migration Path

**From Classical to PQ:**
1. Generate ML-DSA-65 keypair
2. Derive new AccountIdV2/ValidatorIdV2 from PQ public key
3. Transfer funds from old address to new address (signed with Ed25519)
4. Start using PQ key for future transactions

**From PQ to Future PQ:**
1. The `QantoSignatureAlgorithm` enum can be extended with new variants
2. The `QantoKeyPair` and `QantoSignature` enums can be extended
3. The V2 hashing and address derivation support new domains via the `DomainV2` enum

**Assessment:** The architecture supports cryptographic agility. Adding a new algorithm requires:
- Adding a new variant to the enums
- Implementing `sign`/`verify`/`public_key`/`from_bytes`/`as_bytes` for the new type
- Adding a new domain code to `DomainV2` (requires a protocol upgrade)
- Updating identity derivation if needed

---

## 5. PQC Findings Summary

| ID | Finding | Severity | Status |
|----|---------|----------|--------|
| PQ-001 | Deterministic PQ key generation from 32-byte seed is correct | LOW | CONFIRMED |
| PQ-002 | Legacy hash forgery formula test documents previous vulnerability, current impl is correct | INFO | CONFIRMED |
| PQ-003 | Ed25519 is not post-quantum secure; migration plan needed | MEDIUM | OPEN |
| PQ-004 | P-256 custom signature scheme is non-standard, not for production use | HIGH | OPEN |
| PQ-005 | Hybrid signature infrastructure is stubbed, not functional | LOW | OPEN |
| PQ-006 | Domain-separated hashing correctly implemented | INFO | CONFIRMED |
| PQ-007 | Constant-time comparison used where needed | LOW | CONFIRMED |
| PQ-008 | Private keys zeroized on drop | INFO | CONFIRMED |

---

## 6. PQC Recommendations

1. **P1 — Remove or clearly mark P-256 custom signatures as non-production:** The custom HMAC-based P-256 scheme should either be replaced with a real ECDSA implementation (e.g., `ecdsa` crate) or clearly documented as a development placeholder only.

2. **P2 — Plan Ed25519 → ML-DSA-65 migration:** New accounts should default to ML-DSA-65. Provide tooling for existing Ed25519 account holders to rotate to PQ keys.

3. **P2 — Complete or remove hybrid signature support:** Either implement functional hybrid signatures or remove the incomplete `HybridSignature`/`PostQuantumEngine` scaffolding.

4. **P3 — Audit the `dilithium` crate:** The pure Rust `dilithium` crate should be reviewed for correctness, side-channel resistance, and ongoing maintenance.

5. **P3 — Benchmark PQ performance:** Measure actual key generation, signing, and verification times on target hardware. Include these in the performance model.

---

*End of Phase 4: PQC Assessment*
