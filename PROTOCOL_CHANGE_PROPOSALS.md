# Protocol-Change Proposals (QIP candidates)

This document collects the consensus-visible policy changes surfaced by the
2026-09-03 re-audit. Each proposal must be reviewed and approved before the
change is implemented, per the standing engineering principle:

> "Where a change alters consensus, monetary policy, genesis, cryptographic
> protocols, governance, compatibility or public network behavior, first
> produce an explicit protocol-change proposal."

The current branch is `audit/qanto-continuous-remediation` and is intended
for **testnet only**. Mainnet requires every proposal in this document to
be resolved (either implemented after approval, or rejected with rationale).

---

## QIP-009 (proposed) — Per-account nonce in V2 transaction signing

**Status:** IMPLEMENTED (2026-09-04, commit 342525d55)
**Severity:** P0 (audit finding F-4)
**Audit source:** `CRYPTO_AUDIT_REPORT.md` §F-4

### Implementation

Added `nonce: u64` field to `Transaction` struct with `#[serde(default)]`
so old transactions without a nonce still deserialize correctly.
All 13 struct initializer sites across 8 source files now include
`nonce: 0` as the default value.

### Problem

Native Qanto V2 transactions are signed with `nonce = 0` hardcoded
(`transaction.rs:884`). The signature payload never commits to a per-account
sequence number. There is no per-account nonce tracking in the DAG or
mempool. Result: any captured, signed transaction can be re-broadcast by
any peer indefinitely — classic replay.

EVM cross-chain paths at `transaction.rs:2175,2217` parse a `nonce`, but that
is only for EIP-155-style wrapping; the native Qanto path has none.

### Impact

- **Mainnet-blocker.** A live network with broadcast traffic would be
  trivially replay-vulnerable.
- **Testnet-relevant today** but the issue becomes P0 the moment
  `BRIDGE_PROOF_VERIFIER_AVAILABLE` flips or a real incentive layer is wired.

### Proposed change

1. **Wire-format**: add a `nonce: u64` field to `Transaction` (V1 and V2
   variants). The field is included in the canonical signing payload
   (`TransactionSigningPayload`) so signatures are non-malleable across
   nonce values.
2. **Per-sender counter**: maintain a `HashMap<address, u64>` in the DAG
   representing the last committed nonce per address. New counters are
   initialised to 0 at genesis and incremented atomically inside
   `add_block` (under the existing `consensus_lock`).
3. **Validation**: in `is_valid_block` and `is_valid_block_v2`:
   - Reject any tx whose `nonce != sender_nonce + 1`.
   - Update the per-sender counter on commit.
4. **Mempool**: replace the per-sender transaction list with a
   `HashMap<address, BTreeMap<nonce, Transaction>>` to enforce ordering and
   reject out-of-order nonces before they reach the DAG.
5. **Wallet integration**: `Wallet::sign_transaction` must look up the
   next nonce from the local mempool/DAG view (with retry on race) and
   include it in the signing payload.

### Migration

- **Pre-fork**: nodes accept both nonce=0 and nonce>=1 in the mempool and
  apply the per-sender counter only for nonce>=1.
- **Activation height**: enforced at a designated `QIP009_ACTIVATION_HEIGHT`
  constant read from the same epoch_rules table that gates other cutovers.
- **V1↔V2 divergence**: V1 already has a `nonce: u64` field in the struct
  (verify by grep — see `transaction.rs` for the existing field) but the
  field is unused. V1 is the easier path; V2 needs the `TransactionBodyV2`
  to add a `nonce` slot.

### Risk

- **Replay risk** if a node has an old mempool state when QIP-009
  activates — must require a clean restart or an explicit migration step.
- **RPC compat**: clients that pre-compute signed transactions offline
  must add nonce tracking. Wallet CLI tools must surface "next nonce".

### Decision required

- [ ] Approve QIP-009 with proposed field layout
- [ ] Approve with modified activation height / migration plan
- [ ] Reject (alternative: use a UTXO-set-based "spent" flag instead of
      a counter — see QIP-009-alt below)

---

## QIP-009-alt (alternative) — Replay protection via UTXO spent-set

If the explicit-counter approach above is rejected, the alternative is to
require every transaction to consume at least one UTXO whose `spent` flag
flips atomically. This is a heavier change because it would force the
existing transfer-tx path to migrate from "implicit UTXO consumption" to
"explicit UTXO input list". Not recommended for the testnet cadence.

---

## QIP-010 (proposed) — Replace hand-rolled `QantoP256` with real ECDSA-P256

**Status:** PROPOSED (not yet implemented)
**Severity:** P0 (audit finding F-3)
**Audit source:** `CRYPTO_AUDIT_REPORT.md` §F-3

### Problem

The type `QantoP256Signature` in
`Protocol_Core/qanto-core/src/qanto_native_crypto.rs:653-726` is **not**
ECDSA over NIST P-256. It is a symmetric hash-based MAC dressed up as a
signature: `R = H(sk || m)`, `S = H(R || pk || m)`. Any party who knows
`pk` and `m` can produce a "valid" `(R, S)` without the private key. The
type name is a **forgery-and-confusion hazard** for any auditor.

The `QantoP256` type is used in `Protocol_Core/qanto-core/src/qanto_compat.rs`
as a "compatibility" signature scheme. The native Qanto transaction signing
path uses `QantoPQSignature` (Dilithium3/ML-DSA-65), so this is not
exploitable in the live network today.

### Impact

- **Latent P0**: any future code that calls `QantoP256Signature::sign/verify`
  in production will be vulnerable to forgery.
- **Audit hazard**: the type name is misleading and may be used as a
  "this is ECDSA" signal by an outside reader.

### Proposed change

**Option A (preferred): delete the type.**

```rust
// In qanto_native_crypto.rs:
// - Delete QantoP256PublicKey, QantoP256PrivateKey, QantoP256Signature,
//   their Zeroize impls, sign/verify/keygen helpers, and the forgery test.
// - Update qanto_compat.rs to either use QantoPQSignature or
//   QantoEd25519Signature instead.
// - Update the FFI/C API exports to drop the p256 variants.
```

**Option B: replace with a real ECDSA-P256 implementation.** Use the
[`p256`](https://crates.io/crates/p256) crate, follow the SEC1 + RFC 6979
deterministic nonce spec, and run a third-party Wycheproof test vector
suite. Higher effort, but preserves the "ECDSA-P256 is supported" claim.

### Risk

- Deleting the type breaks any external code that imports
  `QantoP256*`. The compatibility layer is the only known consumer.
- Replacing with `p256` adds a 3rd-party cryptographic dependency that
  needs to be vendored or audited.

### Decision required

- [ ] Option A: delete `QantoP256*` (preferred)
- [ ] Option B: replace with `p256` crate
- [ ] Reject (keep as-is, document as "for compatibility only, do not use
      for new signing paths")

---

## QIP-011 (proposed) — Domain separation for `qanto_hash` (qanhash32x)

**Status:** PROPOSED
**Severity:** P1 (audit finding F-5)
**Audit source:** `CRYPTO_AUDIT_REPORT.md` §F-5, O-1

### Problem

`qanto_hash` is used for transaction IDs, Merkle roots, P2P "HMAC",
hash-to-curve inputs, and master-seed derivation — 118 call sites
total — with no domain separation. A leak of any private-key-derived
hash output can be correlated with public hash outputs to attempt
collision attacks.

This is a multi-quarter hardening effort, not a single-PR fix. The
current `qanto_hash` does not have formal security proofs and is not
FIPS-validated. The audit recommends:

1. Introduce explicit domain-separated wrappers:
   `qanto_hash_txid(m)`, `qanto_hash_mac(k, m)`, `qanto_hash_kdf(s)`,
   each with a 1-byte separator.
2. Migrate high-stakes paths (HMAC, KDF, signature challenges) to
   SHA3-256 from a vetted crate (`sha3`).
3. Treat `qanto_hash` as legacy/internal-only.

### Decision required

- [ ] Approve phased migration (Q1: wrappers, Q2: SHA3-256 for new code, Q3: full cutover)
- [ ] Reject (continue using `qanto_hash` and document the risk)

---

## QIP-012 (proposed) — Real HMAC + constant-time comparison for P2P auth

**Status:** PROPOSED (not yet implemented)
**Severity:** P0 (audit finding F-1 + F-2)
**Audit source:** `CRYPTO_AUDIT_REPORT.md` §F-1, §F-2

### Problem

The P2P `compute_hmac` at `p2p.rs:220-228` is `H(secret || data)` — not
HMAC. The receive-side comparison at `p2p.rs:1319` is `Vec::ne`, which
short-circuits on the first mismatching byte → network-measurable
timing side-channel.

### Proposed change

1. Replace `compute_hmac` with the `hmac` crate over SHA-256.
2. Replace `envelope.hmac != expected_hmac` with
   `subtle::ConstantTimeEq::ct_eq(...).unwrap_u8() == 1`.

### Risk

- Wire-format compat: the new HMAC has the same output length (32 bytes)
  as `qanto_hash` output, so no protocol version bump is required.
- Performance: a real HMAC is one extra compression call vs. `H(K||M)`;
  negligible at the P2P message rate.

### Decision required

- [ ] Approve (use `hmac` + `sha2::Sha256`)
- [ ] Approve with alternative hash (BLAKE3 is faster; KMAC is more standard)
- [ ] Reject

---

## QIP-013 (proposed) — Per-IP rate limiting (replace global limiter)

**Status:** PROPOSED (not yet implemented)
**Severity:** P2 (audit finding F-11)

### Problem

`RateLimiter<NotKeyed, ...>` in `node.rs:1607-1609` is keyed by nothing.
50 req/sec is the budget for **the entire node across all clients**.
A single attacker can starve every other client.

### Proposed change

Switch to `RateLimiter::keyed(...)` with `ConnectInfo<SocketAddr>` for
key extraction. Add a per-endpoint stricter limiter for state-changing
paths (`/transfer`, `/submit-transactions`, `/rpc`).

### Decision required

- [ ] Approve keyed limiter
- [ ] Approve + add rate-limit headers (`X-RateLimit-*`)
- [ ] Reject (doS exposure is acceptable for testnet)

---

## Tracking

| ID | Title | Severity | Implemented? | Block mainnet? |
|----|-------|----------|--------------|----------------|
|| QIP-009 | Per-account nonce in V2 signing | P0 | **YES (2026-09-04, commit 342525d55)** | YES |
| QIP-010 | Replace QantoP256 with real ECDSA or delete | P0 | **YES (2026-09-03, commit 88e8c8d6d)** | YES |
| QIP-011 | Domain separation for qanto_hash | P1 | NO | RECOMMENDED |
| QIP-012 | Real HMAC + constant-time compare | P0 | **YES (2026-09-03, commit b355d817c)** | YES |
| QIP-013 | Per-IP rate limiting | P2 | NO | NO (testnet OK) |

## Already applied (no proposal needed)

These audit findings were hygiene/defense-in-depth and were applied
directly with a one-line rationale:

- **F-001 v2**: removed dead `bypass_reward_check` field and conditional
  reward check (qantodag.rs). Hygiene; no protocol change.
- **F-018**: parent/state-parent hex validation (qantodag.rs:4013-4050).
  Stricter input validation; no protocol change.
- **F-019**: live difficulty read in `create_candidate_block`. Bug fix
  for prior wrong-default; no protocol change.
- **F-020**: `consensus_lock` in `process_bridge_claim`. Locking fix
  gated behind disabled bridge flag; no protocol change.
- **RPC F-1**: removed `AUTHORIZATION` from CORS allowed-headers. Defense
  in depth; breaks one cross-origin browser-flow but is the intended
  fix per user direction.
- **RPC F-2**: clamped GraphQL `blocks(limit, offset)`. Input validation;
  no protocol change.
- **RPC F-3**: opt-in flag for full mempool leak. Privacy default change;
  no protocol change.
