# Security Best Practices

> **Version:** 1.0.0  
> **Last Updated:** 2026-09-10  
> **Status:** Research codebase — not safe for testnet  
> **Related:** [Post-Quantum Cryptography](../security/post-quantum.md) | [Key Management](../security/KEY_MANAGEMENT.md) | [P2P Security](../security/P2P_SECURITY.md) | [Incident Response](../security/INCIDENT_RESPONSE.md)

---

## Table of Contents

1. [Overview](#overview)
2. [Key Management](#key-management)
3. [Validator Security](#validator-security)
4. [Smart Contract Security](#smart-contract-security)
5. [Operational Security](#operational-security)
6. [Post-Quantum Cryptography Migration](#post-quantum-cryptography-migration)
7. [Supply Chain Security](#supply-chain-security)
8. [Security Audit History](#security-audit-history)
9. [Glossary](#glossary)

---

## Overview

Security is the foundation of the Qanto protocol. This document provides comprehensive security guidelines for all participants in the Qanto ecosystem — from individual token holders to validator operators and smart contract developers.

### Security Principles

| Principle | Description |
|-----------|-------------|
| **Defense in Depth** | Multiple layers of security controls |
| **Least Privilege** | Minimum access necessary for each component |
| **Zero Trust** | Verify explicitly, trust no component by default |
| **Fail Secure** | Systems fail into a secure state |
| **Transparency** | Security through openness, not obscurity |
| **Continuous Improvement** | Regular review and enhancement of security posture |

---

## Key Management

### Key Types and Usage

| Key Type | Purpose | Storage | Required For |
|----------|---------|---------|-------------|
| Node P2P Identity | libp2p Noise handshake | `data/node-identity.key` | Node startup |
| Validator Signer | Block signing | HSM / OS keyring | Block production |
| User Wallet | Funds control | Encrypted wallet file | Transactions |
| Post-Quantum Keypair | ML-DSA-65 / ML-KEM | Secure enclave | PQ operations |
| Governance Key | Voting | Hardware wallet | Proposal voting |

### Key Generation

#### Best Practices

1. **Use Cryptographically Secure RNG**
   ```rust
   // Use OsRng (backed by /dev/urandom or CryptGenRandom)
   use rand::rngs::OsRng;
   let mut rng = OsRng;
   ```

2. **Generate Keys in Secure Environments**
   - Air-gapped machines for high-value keys
   - Hardware Security Modules (HSMs) for validator keys
   - Trusted Platform Modules (TPMs) for node identity

3. **Use BIP-39 Mnemonic Seeds**
   - 24-word mnemonic for wallet recovery
   - Generate entropy with minimum 256 bits
   - Validate checksum before use

4. **Post-Quantum Key Generation**
   - ML-DSA-65 keys generated per-session for ephemeral use
   - Long-term identity keys generated in hardware-backed environments
   - Key derivation uses HKDF-SHA3-256 with domain separation

### Key Storage

#### Storage Hierarchy

```
┌─────────────────────────────────────────────────────────────┐
│  TIER 1: Hardware Security Module (HSM)                     │
│  - Validator signing keys                                   │
│  - Governance keys for high-value operations                │
│  - FIPS 140-2 Level 3 certified devices                     │
├─────────────────────────────────────────────────────────────┤
│  TIER 2: OS Keyring / Secure Enclave                        │
│  - User wallet keys                                         │
│  - Node identity keys                                       │
│  - Encrypted at rest with user-controlled passphrase        │
├─────────────────────────────────────────────────────────────┤
│  TIER 3: Encrypted File System                              │
│  - Backup keys                                              │
│  - Development/test keys                                    │
│  - File permissions: 0600                                   │
└─────────────────────────────────────────────────────────────┘
```

#### File Permissions

| File | Permissions | Owner |
|------|-------------|-------|
| `node-identity.key` | 0600 | node service account |
| `wallet.key` | 0600 | user account |
| `validator.key` | 0400 (read-only during operation) | validator service |
| `*.backup` | 0600 | user account |

### Key Backup

#### Backup Strategy

1. **3-2-1 Rule**
   - 3 copies of critical keys
   - 2 different storage media
   - 1 offsite backup

2. **Encrypted Backups**
   ```bash
   # Encrypt backup with age (modern alternative to GPG)
   age -r age1qyqsz... -o wallet.key.age wallet.key
   ```

3. **Shamir Secret Sharing**
   - Split master seed into N shares
   - Require K-of-N to reconstruct (e.g., 3-of-5)
   - Distribute shares geographically

4. **Paper Backup**
   - BIP-39 mnemonic stamped on metal plates
   - Stored in fireproof, waterproof safe
   - Tested for readability annually

### Key Rotation

| Key Type | Rotation Frequency | Trigger |
|----------|-------------------|---------|
| Validator Signer | Every 90 days | Scheduled rotation |
| Node Identity | Every 180 days | Scheduled rotation |
| User Wallet | Every 12 months | Scheduled rotation |
| Session Keys | Every session | Automatic |
| Post-Quantum Keys | Every session | Automatic |

#### Rotation Procedure

1. Generate new keypair in secure environment
2. Register new key via on-chain transaction
3. Wait for registration confirmation (N blocks)
4. Migrate signing to new key
5. Verify new key operational for 24 hours
6. Securely destroy old key material
   ```rust
   // Use zeroize for secure memory clearing
   use zeroize::Zeroize;
   let mut secret = [0u8; 32];
   // ... use secret ...
   secret.zeroize(); // Compiler cannot optimize away
   ```

---

## Validator Security

### Hardware Requirements

| Component | Minimum | Recommended |
|-----------|---------|-------------|
| CPU | 4 cores, 2.5 GHz | 8+ cores, 3.5 GHz |
| RAM | 16 GB DDR4 | 32 GB DDR4 ECC |
| Storage | 500 GB NVMe SSD | 1 TB NVMe SSD |
| HSM | Optional | YubiHSM 2 / NitroKey |
| Network | 100 Mbps symmetric | 1 Gbps symmetric |

### Sentry Node Architecture

```
                    ┌─────────────────────────────────────┐
                    │         INTERNET / PUBLIC            │
                    └─────────────────────────────────────┘
                                      │
                    ┌─────────────────────────────────────┐
                    │         SENTRY NODES (4+)            │
                    │  - Public IP, handles peer traffic   │
                    │  - Rate limiting, DDoS protection    │
                    │  - No signing capability             │
                    └─────────────────────────────────────┘
                                      │
                              Private Network
                              (VPN / WireGuard)
                                      │
                    ┌─────────────────────────────────────┐
                    │         VALIDATOR NODE (Private)      │
                    │  - No public IP address              │
                    │  - Signing keys in HSM               │
                    │  - Only connects to sentry nodes     │
                    └─────────────────────────────────────┘
```

#### Sentry Node Configuration

| Parameter | Value |
|-----------|-------|
| Minimum Sentries | 4 |
| Maximum Sentries | 12 |
| Connection Limit | 100 peers per sentry |
| Rate Limit | 50 requests/second per IP |
| Firewall | Allow only P2P port (4001) |

#### Validator Node Configuration

| Parameter | Value |
|-----------|-------|
| Public IP | None (NAT or firewall) |
| Allowed Inbound | Only from sentry nodes |
| Signing | HSM or secure enclave |
| Key Access | No direct key access |

### DDoS Protection

| Layer | Protection | Implementation |
|-------|------------|----------------|
| **Network** | Rate limiting | per-peer and per-IP limits |
| **Transport** | Connection limits | Max 100 peers per node |
| **Application** | Request validation | Reject malformed messages early |
| **Infrastructure** | Anycast / CDN | Distribute public endpoints |

#### Rate Limiting Configuration

```rust
// Keyed rate limiter (not global — fixes audit finding F-11)
use governor::{RateLimiter, Quota, clock::DefaultClock};
use std::num::NonZeroU32;

let quota = Quota::per_second(NonZeroU32::new(50).unwrap());
let limiter = RateLimiter::keyed(quota);
```

### Monitoring and Alerting

| Metric | Alert Threshold | Severity |
|--------|-----------------|----------|
| Block production rate | <90% expected | SEV-2 |
| Peer count | <10 | SEV-3 |
| Memory usage | >90% | SEV-2 |
| Disk usage | >85% | SEV-2 |
| Failed signatures | >0 | SEV-1 |
| Double-signing attempt | Any | SEV-1 |

---

## Smart Contract Security

### Audit Process

| Stage | Description | Timeline |
|-------|-------------|----------|
| **Self-Audit** | Internal review using automated tools | Before submission |
| **Peer Review** | Team review of contract logic | 1 week |
| **External Audit** | Third-party security firm | 2–4 weeks |
| **Formal Verification** | Mathematical proof of correctness | 2–6 weeks |
| **Bug Bounty** | Public vulnerability disclosure | Ongoing |

### Audit Firms

| Firm | Specialization | Status |
|------|---------------|--------|
| Trail of Bits | General smart contract | Engined for V2 |
| Spearbit | EVM-specific | Onboarded |
| Halborn | Blockchain infrastructure | Onboarded |

### Bug Bounty Program

| Severity | Reward | Description |
|----------|--------|-------------|
| **Critical** | Up to 100,000 QNTO | Direct fund theft, consensus break |
| **High** | Up to 50,000 QNTO | Significant fund risk, denial of service |
| **Medium** | Up to 10,000 QNTO | Limited fund risk, logic errors |
| **Low** | Up to 1,000 QNTO | Best practice violations, gas optimization |

#### Bug Bounty Scope

- Core protocol contracts (QantoGovernor, QantoTimelock)
- Bridge contracts (wqNTO, bridge verifier)
- Staking and delegation contracts
- Treasury and grant contracts

#### Out of Scope

- Frontend applications (separate program)
- Third-party integrations
- Social engineering attacks
- Physical security of infrastructure

### Smart Contract Best Practices

1. **Checks-Effects-Interactions Pattern**
   ```solidity
   function withdraw(uint256 amount) external {
       // Checks
       require(balances[msg.sender] >= amount, "Insufficient balance");
       
       // Effects
       balances[msg.sender] -= amount;
       
       // Interactions
       payable(msg.sender).transfer(amount);
   }
   ```

2. **Reentrancy Protection**
   ```solidity
   bool private locked;
   
   modifier nonReentrant() {
       require(!locked, "Reentrant call");
       locked = true;
       _;
       locked = false;
   }
   ```

3. **Integer Overflow Protection**
   - Use Solidity 0.8+ (built-in overflow checks)
   - Or OpenZeppelin SafeContract for older versions

4. **Access Control**
   ```solidity
   using Roles for Roles.Role;
   
   modifier onlyRole(Roles.Role storage role, address account) {
       require(role.has(account), "Unauthorized");
       _;
   }
   ```

---

## Operational Security

### Monitoring Stack

| Component | Tool | Purpose |
|-----------|------|---------|
| Metrics | Prometheus | Time-series data collection |
| Visualization | Grafana | Dashboards and alerting |
| Logging | Loki / ELK | Centralized log management |
| Alerting | Alertmanager | Incident notification |
| Tracing | Jaeger | Distributed tracing |

### Log Security

| Rule | Implementation |
|------|----------------|
| No secrets in logs | Redact keys, passwords, tokens |
| Structured logging | JSON format for machine parsing |
| Log retention | 90 days hot, 1 year cold |
| Access control | Role-based access to logs |
| Integrity | Signed log entries |

### Incident Response

#### Response Phases

```
┌─────────────────────────────────────────────────────────────┐
│  1. DETECTION                                               │
│  - Automated alerts trigger                                 │
│  - On-call engineer acknowledges                            │
│  - Initial severity assessment                              │
├─────────────────────────────────────────────────────────────┤
│  2. CONTAINMENT                                             │
│  - Isolate affected systems                                 │
│  - Activate emergency pause (if SEV-1)                      │
│  - Preserve evidence                                        │
├─────────────────────────────────────────────────────────────┤
│  3. ERADICATION                                             │
│  - Identify root cause                                      │
│  - Deploy fix or workaround                                 │
│  - Verify fix in staging                                    │
├─────────────────────────────────────────────────────────────┤
│  4. RECOVERY                                                │
│  - Restore normal operations                                │
│  - Monitor for recurrence                                   │
│  - Communicate with community                               │
├─────────────────────────────────────────────────────────────┤
│  5. LESSONS LEARNED                                         │
│  - Post-incident review                                     │
│  - Update runbooks                                          │
│  - Implement preventive measures                            │
└─────────────────────────────────────────────────────────────┘
```

#### Communication Templates

| Audience | Channel | Timing |
|----------|---------|--------|
| Internal Team | Slack #security | Immediate |
| Security Council | Encrypted chat | Within 1 hour |
| Community | Discord #announcements | Within 4 hours |
| Exchanges/Partners | Email | Within 24 hours |
| Public | Blog post | Within 48 hours |

### Backup and Recovery

| Data | Frequency | Retention | Storage |
|------|-----------|-----------|---------|
| Validator keys | On change | Permanent | HSM + encrypted backup |
| Node identity | On change | Permanent | Encrypted backup |
| Blockchain state | Daily | 30 days | Distributed storage |
| Configuration | On change | 1 year | Git + encrypted backup |
| Logs | Continuous | 90 days | Centralized logging |

---

## Post-Quantum Cryptography Migration

### Current State

| Component | Algorithm | Status |
|-----------|-----------|--------|
| Transaction Signing | ML-DSA-65 + Ed25519 (hybrid) | Implemented |
| Block Signing | ML-DSA-65 | Implemented |
| P2P Handshake | Noise XX (classical) | Implemented |
| Key Encapsulation | ML-KEM (present, not active) | Future activation |
| Hash Functions | qanto_hash (custom) | Under review |

### Migration Roadmap

#### Phase 1: Hybrid Signatures (Current)
- ML-DSA-65 + Ed25519 dual signatures
- Backward compatible with classical-only verifiers
- Provides security if either scheme is broken

#### Phase 2: PQ Transport (Q2 2027)
- Replace Noise XX with ML-KEM + X25519 hybrid
- Session keys derived via HKDF-SHA3-256
- Maintains forward secrecy

#### Phase 3: Pure PQ (Q4 2027)
- Deprecate Ed25519 once ML-DSA is battle-tested
- Single-signature scheme reduces overhead
- Requires network-wide upgrade

#### Phase 4: Hash Migration (2028)
- Replace qanto_hash with SHA3-256 in new code
- Domain-separated wrappers for existing usage
- Full migration over 2-year period

### Migration Challenges

| Challenge | Impact | Mitigation |
|-----------|--------|------------|
| Larger signatures (3,293 vs 64 bytes) | 50x bandwidth increase | Signature aggregation, batch verification |
| Slower verification | Higher CPU usage | AVX-512 acceleration, batch verification |
| Larger keys (1,952 vs 32 bytes) | 60x storage increase | Key caching, compression |
| Backward compatibility | Old nodes can't verify | Hybrid scheme, version negotiation |

### Crypto-Agility

The protocol is designed for cryptographic agility:

```rust
// Versioned signature scheme
enum SignatureScheme {
    Ed25519 = 0x01,
    MlDsa65 = 0x02,
    HybridEd25519MlDsa65 = 0x03,
    // Future schemes can be added
}

// Verification dispatches based on scheme
fn verify_signature(
    scheme: SignatureScheme,
    pubkey: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<(), SignatureError> {
    match scheme {
        SignatureScheme::Ed25519 => verify_ed25519(pubkey, message, signature),
        SignatureScheme::MlDsa65 => verify_mldsa65(pubkey, message, signature),
        SignatureScheme::HybridEd25519MlDsa65 => {
            verify_ed25519(pubkey, message, signature)?;
            verify_mldsa65(pubkey, message, signature)
        }
    }
}
```

---

## Supply Chain Security

### Dependency Auditing

| Tool | Purpose | Frequency |
|------|---------|-----------|
| `cargo audit` | Known vulnerability scanning | Every build |
| `cargo deny` | License and policy enforcement | Every build |
| `cargo vet` | Supply chain verification | Weekly |
| Dependabot | Automated dependency updates | Continuous |

#### Audit Configuration

```toml
# deny.toml
[advisories]
vulnerability = "deny"
unmaintained = "warn"
yanked = "deny"

[licenses]
allow = ["MIT", "Apache-2.0", "BSD-3-Clause", "ISC"]
deny = ["GPL-3.0"]

[bans]
multiple-versions = "deny"
wildcards = "deny"
```

### Reproducible Builds

#### Build Determinism

| Requirement | Implementation |
|-------------|----------------|
| Locked dependencies | `Cargo.lock` committed to git |
| Fixed toolchain | `rust-toolchain.toml` specifies exact version |
| Deterministic compilation | `cargo build --release` with fixed flags |
| Container builds | Docker with pinned base image hashes |

#### Verification

```bash
# Build and compute hash
cargo build --release
sha256sum target/release/qanto-node

# Compare with published hash
echo "<published_hash>  target/release/qanto-node" | sha256sum --check
```

### Code Signing

| Artifact | Signing Method | Verification |
|----------|---------------|--------------|
| Release binaries | GPG + Minisign | Signature file in release |
| Docker images | Cosign (keyless) | Verify with `cosign verify` |
| Git commits | SSH commit signing | `git verify-commit` |
| Packages (crates.io) | API token + 2FA | Automated in CI |

### CI/CD Security

| Control | Implementation |
|---------|----------------|
| Branch protection | Require PR reviews, status checks |
| Secret scanning | GitHub secret scanning enabled |
| SAST | `cargo clippy`, `cargo audit` in pipeline |
| DAST | Fuzzing with `cargo fuzz` |
| Container scanning | Trivy in CI pipeline |
| Deployment approval | Manual approval for production |

---

## Security Audit History

| Date | Auditor | Scope | Report |
|------|---------|-------|--------|
| 2026-07-31 | External Firm | Core protocol | [External Audit Report](../audits/EXTERNAL_AUDIT_REPORT_2026-07-31.md) |
| 2026-08-15 | Internal Team | Cryptography | [Crypto Audit Report](../../CRYPTO_AUDIT_REPORT.md) |
| 2026-09-03 | Re-audit | Full codebase | [Final Audit Report](../../FINAL_AUDIT_REPORT.md) |
| 2026-09-05 | Security Team | RPC/GraphQL | [RPC Security Audit](../../SECURITY_AUDIT_RPC_GRAPHQL.md) |
| 2026-09-05 | Security Team | qantodag | [qantodag Audit](../../SECURITY_AUDIT_qantodag.md) |

### Open Audit Findings

| Finding | Severity | Status | QIP |
|---------|----------|--------|-----|
| F-4: No per-account nonce | P0 | Implemented | QIP-009 |
| F-3: QantoP256 forgery hazard | P0 | Implemented | QIP-010 |
| F-1/F-2: Fake HMAC + timing | P0 | Implemented | QIP-012 |
| F-5: No domain separation | P1 | Proposed | QIP-011 |
| F-11: Global rate limiter | P2 | Proposed | QIP-013 |

---

## Glossary

| Term | Definition |
|------|------------|
| HSM | Hardware Security Module |
| TPM | Trusted Platform Module |
| DDoS | Distributed Denial of Service |
| SAST | Static Application Security Testing |
| DAST | Dynamic Application Security Testing |
| ML-DSA-65 | NIST-standardized post-quantum signature scheme |
| ML-KEM | NIST-standardized post-quantum key encapsulation |
| Shamir SS | Shamir Secret Sharing |
| HKDF | HMAC-based Key Derivation Function |
| Noise XX | P2P handshake protocol pattern |
| Crypto-agility | Ability to switch cryptographic algorithms |

---

*Related: [Post-Quantum Cryptography](../security/post-quantum.md) | [Key Management](../security/KEY_MANAGEMENT.md) | [P2P Security](../security/P2P_SECURITY.md) | [Incident Response](../security/INCIDENT_RESPONSE.md) | [Slashing Conditions](../security/SLASHING_CONDITIONS.md)*
