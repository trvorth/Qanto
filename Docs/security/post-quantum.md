# Post-Quantum Security

**Qanto Layer-0 Blockchain**

## ML-DSA-65 and Ed25519 Hybrid Approach

Qanto implements a **hybrid classical + post-quantum** signature scheme to protect against both current classical attacks and future quantum computing threats.

### Why Hybrid?

A pure post-quantum-only approach risks:
- New, undiscovered vulnerabilities in freshly standardized algorithms
- Performance overhead for all operations

A hybrid approach provides:
- **Defense in depth**: Compromise of either scheme alone cannot forge transactions
- **Graceful migration**: Classical signatures can be deprecated once PQ schemes mature
- **Compliance**: Meets NIST SP 800-208 recommendations for composite signatures

### Implementation

- **ML-DSA-65** (FIPS 204): NIST-selected lattice-based signature algorithm using Module Learning With Errors (MLWE) and Module Short Integer Solution (MSIS) hardness assumptions
- **Ed25519**: Curve25519-based EdDSA for classical security and fast verification
- **Composite signature**: Both signatures are produced for each transaction; verification requires both to be valid

### Key Sizes

| Scheme | Public Key | Signature | Security Level |
|--------|-----------|-----------|----------------|
| ML-DSA-65 | 1,952 bytes | 3,293 bytes | NIST Level 3 |
| Ed25519 | 32 bytes | 64 bytes | ~128-bit classical |

### Transaction Signing Flow

1. Signer produces Ed25519 signature over transaction hash
2. Signer produces ML-DSA-65 signature over same hash
3. Both signatures included in transaction
4. Validators verify both before accepting

### Post-Quantum Key Encapsulation

ML-KEM (Kyber, FIPS 203) key material is present in the codebase for future session establishment but is not yet used in production P2P transport. Noise XX remains the canonical P2P handshake.

### Roadmap

- [x] ML-DSA signing primitive implemented
- [x] Hybrid dual-signature transactions
- [ ] PQ transport layer integration
- [ ] Identity key migration path
- [ ] Side-channel review of PQ operations
