# Qanto Security Policy

**Version**: 1.0
**Last Updated**: 2026-09-10
**Status**: Pre-Release (Phase 1 — Foundation)

---

## Table of Contents

1. [Supported Versions](#supported-versions)
2. [Reporting Vulnerabilities](#reporting-vulnerabilities)
3. [Security Audit History](#security-audit-history)
4. [Known Limitations & Risks](#known-limitations--risks)
5. [Security Best Practices for Node Operators](#security-best-practices-for-node-operators)
6. [Security Architecture Overview](#security-architecture-overview)
7. [Cryptographic Primitives](#cryptographic-primitives)
8. [Incident Response](#incident-response)
9. [Legal & Ethical Considerations](#legal--ethical-considerations)

---

## Supported Versions

Qanto is currently in **Phase 1 — Foundation** (pre-release). No official versions have been published, and thus no versions are currently supported with security updates.

Once the initial testnet launches, we will:

- Publish a [Semantic Versioning](https://semver.org/) scheme
- Designate supported versions with security update eligibility
- Provide a deprecation process prior to end-of-life for any version
- Maintain a changelog documenting security-relevant changes

### Version Support Matrix

| Version | Status | Security Updates |
|---------|--------|------------------|
| Pre-release (main branch) | Active development | Best-effort |
| Testnet v0.1 (planned) | Not yet released | Upon launch |
| Mainnet v1.0 (planned) | Not yet released | Upon launch |

---

## Reporting Vulnerabilities

Qanto welcomes responsible disclosure of security vulnerabilities. We are committed to addressing valid reports promptly and coordinating with reporters for public disclosure.

### Reporting Process

1. **Submit privately** via [GitHub Security Advisories](https://github.com/trvorth/qanto/security/advisories/new). Do not open a public issue.
2. If GitHub private reporting is unavailable, contact repository owners through project channels **without** including exploit details, and request a private channel.
3. **Provide sufficient technical detail** including:
   - Affected component(s) and version(s)
   - Steps to reproduce
   - Proof-of-concept code if available
   - Potential impact assessment
   - Suggested fix (if any)

### Response Timeline

| Stage | Target |
|-------|--------|
| Acknowledgment | 48 hours |
| Initial severity assessment | 7 calendar days |
| Progress updates | Every 7 calendar days |
| Resolution | Next development milestone |

### Severity Classification

| Level | Name | Description | Response Time |
|-------|------|-------------|---------------|
| **P0** | Critical | Active exploit, fund loss, or chain halt | Immediate (< 15 min) |
| **P1** | High | Potential exploit, significant degradation | < 1 hour |
| **P2** | Medium | Minor vulnerability, performance degradation | < 4 hours |
| **P3** | Low | Informational, no immediate risk | < 24 hours |

### Outcome Expectations

- **Accepted**: Prioritized fix integrated into codebase; reporter acknowledged (with consent)
- **Declined**: Detailed explanation provided within 14 days of assessment
- **Coordinated**: For critical issues (e.g., post-quantum cryptographic integrity), collaboration with reporters and third-party auditors

### Rewards Program

No formal bug bounty or guaranteed monetary reward is active during Phase 1. A bug bounty program will be established prior to mainnet launch.

### Scope

In scope:
- Protocol consensus mechanisms (`qanto-node`, `qanto-consensus-primitives`)
- Cryptographic implementations (`qanto-core` native crypto)
- Bridge and interoperability (`qanto-relayer`)
- P2P networking layer (`p2p.rs`, `libp2p`)
- RPC/gRPC/API endpoints
- Smart contracts (Solidity)

Out of scope:
- Social engineering attacks against team members
- Attacks requiring physical access to infrastructure
- Third-party services not under Qanto control
- Denial-of-service on testnet (unless exploitable for amplification)

---

## Security Audit History

### Completed Audits

| Audit | Scope | Date | Status | Report |
|-------|-------|------|--------|--------|
| Internal Security Review | Full codebase | 2026-08 | Complete | `FINAL_AUDIT_REPORT.md` |
| Crypto Audit | Cryptographic primitives | 2026-08 | Complete | `CRYPTO_AUDIT_REPORT.md` |
| RPC/GraphQL Security | API surface | 2026-08 | Complete | `SECURITY_AUDIT_RPC_GRAPHQL.md` |
| QantoDAG Audit | DAG consensus engine | 2026-08 | Complete | `SECURITY_AUDIT_qantodag.md` |
| Ledger Audit | State management | 2026-08 | Complete | `AUDIT_LEDGER.md` |
| Threat Modeling | Full system | 2026-09 | Complete | `Docs/security/THREAT_MODEL.md` |
| Slashing Conditions | Validator enforcement | 2026-09 | Complete | `Docs/security/SLASHING_CONDITIONS.md` |
| Consensus Invariants | Protocol correctness | 2026-09 | Complete | `Docs/security/CONSENSUS_INVARIANTS.md` |
| P2P Security | Networking layer | 2026-09 | Complete | `Docs/security/P2P_SECURITY.md` |
| Cryptographic Review | Native crypto stack | 2026-09 | Complete | `Docs/security/CRYPTOGRAPHY.md` |

### Planned Audits

- **Independent Third-Party Audit**: Required before mainnet. Engaging a reputable security firm.
- **Formal Verification**: Selected consensus-critical components.
- **Penetration Testing**: Pre-mainnet red team engagement.
- **Bridge Security Audit**: Specialized cross-chain security review.

### Audit Findings Summary

All identified P0 and P1 findings from internal audits have been remediated. Known limitations and ongoing work items are tracked in [Known Limitations & Risks](#known-limitations--risks).

---

## Known Limitations & Risks

### Critical (Pre-Testnet Hardening)

1. **Finality Mechanism**: Checkpointing is not fully enabled. Deep reorganizations (up to 100 blocks) remain possible during early testnet phases.
   - *Mitigation*: Finality gadget implementation is on the testnet roadmap.
   - *Risk*: Temporary chain forks could affect transaction confirmation guarantees.

2. **Bridge Verifier**: `BRIDGE_PROOF_VERIFIER_AVAILABLE = false`. Cross-chain bridge claims lack full cryptographic verification.
   - *Mitigation*: ZK bridge verifier (arkworks circuits) planned for post-testnet.
   - *Risk*: Bridge relayers are the sole trust anchor for cross-chain transfers.

3. **P2P Authentication**: Default HMAC secret is not production-hardened.
   - *Mitigation*: Rotate secrets via environment variable; use network-level isolation.
   - *Risk*: Man-in-the-middle attacks possible without proper configuration.

4. **Custom P-256 Signature**: V1 signature scheme is a hash construction, not a true signature — universally forgeable.
   - *Mitigation*: V2 primitives fix this; V1 is deprecated for new development.
   - *Risk*: Legacy V1 code paths remain reachable.

5. **SAGA Non-Determinism**: Consensus-adjacent telemetry uses `f64` floating-point.
   - *Mitigation*: Governance arithmetic migrated to `i128` fixed-point.
   - *Risk*: SAGA scoring differences across platforms could cause divergence.

### High (Testnet Acceptable)

6. **Mempool Growth**: `blocks_map` in `qantodag` has unbounded growth — potential OOM under sustained load.
7. **State Sync**: No authenticated state sync (peer-supplied UTXOs are discarded without replacement).
8. **API Authentication**: RPC/WebSocket endpoints are unauthenticated by default.
9. **Difficulty Retarget**: Not fully wired to consensus (miner-local backoff remains as fallback).

### Medium (Post-Testnet)

10. **GPU Mining**: GPU/Metal backends require comprehensive known-answer tests.
11. **ZK Bridge**: Zero-knowledge bridge verifier not yet implemented.
12. **SAGA Neural**: Neural components excised; deterministic reimplementation needed if required.

---

## Security Best Practices for Node Operators

### Key Management

1. **Use hardware security modules (HSM)** or OS keychains for validator key storage.
2. **Generate keys offline** using the provided `generate_wallet` tool.
3. **Never share private keys** or mnemonic phrases.
4. **Rotate keys** periodically and after any suspected compromise.
5. **Back up mnemonic phrases** in physically secure, geographically separated locations.
6. See [`KEY_MANAGEMENT.md`](./KEY_MANAGEMENT.md) for detailed procedures.

### Network Security

1. **Run nodes behind firewalls** — only expose necessary ports (P2P, RPC if needed).
2. **Use VPN or private networking** for validator-to-validator communication.
3. **Enable P2P HMAC authentication** via environment variable (never use defaults in production).
4. **Limit peer connections** to known, trusted validators where possible.
5. **Monitor peer behavior** for eclipse attack indicators.
6. See [`P2P_SECURITY.md`](./P2P_SECURITY.md) for P2P hardening.

### Operational Security

1. **Run the latest stable release** — subscribe to security announcements.
2. **Monitor logs** for anomalous behavior (unexpected blocks, failed validations).
3. **Set up alerts** for: high reorg depth, unusual peer disconnections, resource exhaustion.
4. **Use dedicated hardware** — avoid shared infrastructure for validators.
5. **Implement graceful shutdown procedures** — use the built-in `ResourceCleanup` mechanism.

### RPC/API Security

1. **Never expose RPC endpoints to the public internet** without authentication.
2. **Use reverse proxies** (nginx, traefik) with TLS and rate limiting.
3. **Restrict GraphQL introspection** in production environments.
4. **Validate all input** — the API accepts arbitrary JSON; sanitize before forwarding.

### Slashing Protection

1. **Ensure clock synchronization** (NTP) — temporal slashing conditions depend on accurate time.
2. **Avoid double-signing** — use the built-in block production pipeline exclusively.
3. **Monitor SAGA classification** — respond promptly to "Malicious" classification warnings.
4. See [`SLASHING_CONDITIONS.md`](./SLASHING_CONDITIONS.md) for all enforcement rules.

### Deployment

1. **Use Docker** with the provided `Dockerfile` and follow `DevOps/` guidelines.
2. **Run as non-root user** inside containers.
3. **Enable resource limits** (CPU, memory, disk I/O) to prevent DoS.
4. **Use read-only filesystem** where possible; mount persistent storage for chain data.
5. See [`AUDIT_BUILD_GUIDE.md`](./AUDIT_BUILD_GUIDE.md) for build reproducibility.

---

## Security Architecture Overview

### Trust Boundaries

```
┌──────────────────────────────────────────────────────────────────┐
│                     UNTRUSTED ZONE                                │
│  External Peers │ API Clients │ Bridge Relayers │ Other Chains   │
└────────┬────────────────┬───────────────┬───────────────────────┘
         │                │               │
    ┌────▼────┐     ┌─────▼─────┐   ┌────▼────┐
    │   P2P   │     │  RPC/WS/  │   │ Bridge  │
    │  Layer  │     │  GraphQL  │   │ Relayer │
    └────┬────┘     └─────┬─────┘   └────┬────┘
         │                │               │
┌────────▼────────────────▼───────────────▼──────────────────────┐
│                     TRUSTED ZONE (Node)                          │
│  ┌───────────┐  ┌───────────┐  ┌───────────┐  ┌─────────────┐ │
│  │ Mempool   │  │ Consensus │  │ Storage   │  │ Wallet      │ │
│  │ Validation│  │ Engine    │  │ (RocksDB) │  │ Keystore    │ │
│  └───────────┘  └───────────┘  └───────────┘  └─────────────┘ │
└────────────────────────────────────────────────────────────────┘
```

### Defense in Depth

1. **Input Validation**: All inbound blocks, transactions, and API requests are syntactically and semantically validated.
2. **Cryptographic Verification**: Every block and transaction is cryptographically verified before acceptance.
3. **Stake-Weighted Consensus**: 67% quorum required for finality; proportional influence limits Sybil impact.
4. **Resource Limits**: Connection limits, memory bounds, and rate limiting prevent exhaustion attacks.
5. **Deterministic Execution**: Fixed-point arithmetic and canonical encoding prevent consensus divergence.

---

## Cryptographic Primitives

### Implemented

| Primitive | Use Case | Implementation | Status |
|-----------|----------|----------------|--------|
| Ed25519 | Transaction signing | `qanto_native_crypto.rs` | Active |
| ML-DSA (Dilithium) | Post-quantum signatures | `post_quantum_crypto.rs` | Active |
| ML-KEM (Kyber) | Key encapsulation | `post_quantum_crypto.rs` | Active |
| QanHash | Proof-of-Work | `myblockchain/qanhash.rs` | Active |
| SHA3-256 | Block hashing | Native implementation | Active |
| BIP-39/44 | Wallet derivation | `wallet.rs` | Active |
| Noise XX | P2P handshake | `libp2p` | Active |

### Deprecated

| Primitive | Reason | Replacement |
|-----------|--------|-------------|
| P-256 "signature" | Hash construction, forgeable | Ed25519 or ML-DSA |
| secp256k1 (direct) | EVM compatibility via bridge | Native primitives |

---

## Incident Response

For full incident response procedures, see [`INCIDENT_RESPONSE.md`](./INCIDENT_RESPONSE.md).

### Quick Reference

1. **P0 (Critical)**: Stop the node, preserve logs, contact security team immediately.
2. **P1 (High)**: Document, isolate if possible, report within 1 hour.
3. **P2 (Medium)**: Document, report within 4 hours, fix in next milestone.
4. **P3 (Low)**: Document, fix in regular development cycle.

### Emergency Contacts

- **GitHub Security Advisories**: [Report Vulnerability](https://github.com/trvorth/qanto/security/advisories/new)
- **GitHub Discussions**: [Non-Sensitive Questions](https://github.com/trvorth/qanto/discussions)

---

## Legal & Ethical Considerations

We ask researchers to:

1. **Act in good faith** — avoid privacy violations and service disruption.
2. **Allow reasonable time** for coordinated remediation before public disclosure.
3. **Comply with all applicable laws** in your jurisdiction.
4. **Do not access, modify, or delete data** belonging to other users or node operators.

The repository license does not itself define a vulnerability-disclosure safe harbor. We commit to not pursuing legal action against researchers who comply with this policy.

---

*This security policy is a living document. It will be updated as Qanto progresses through testnet toward mainnet.*
