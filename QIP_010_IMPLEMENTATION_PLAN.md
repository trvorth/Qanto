# QIP-010 Implementation Plan — Remove `QantoP256` from qanto-core

**Status:** APPROVED (per user direction, 2026-09-03)
**Severity:** P0
**Audit source:** `CRYPTO_AUDIT_REPORT.md` §F-3, QIP-010 in PROTOCOL_CHANGE_PROPOSALS.md

## Background

`QantoP256PublicKey`, `QantoP256PrivateKey`, `QantoP256Signature` in
`Protocol_Core/qanto-core/src/qanto_native_crypto.rs:209-272` and the
`P256(QantoP256Signature)` variant of the `QantoSignatureScheme` enum
(line 272) are **not** ECDSA-P256 — they are a hand-rolled hash-based
MAC masquerading as a signature. The name and type position is a
forgery-and-confusion hazard.

The native Qanto transaction signing path uses `QantoPQSignature`
(Dilithium3/ML-DSA-65), so this is not exploitable in the live network
today. The type lives in `qanto-core` and is consumed by
`qanto_compat::ecdsa`, which is a "drop-in p256-crate replacement" used
by cross-chain bridge code.

## Plan

### Step 1: Delete the `QantoP256*` types from `qanto_native_crypto.rs`

Remove (approximately):
- `struct QantoP256PublicKey` (line 209)
- `struct QantoP256PrivateKey` (line 213)
- `impl Zeroize for QantoP256PrivateKey` (line 215)
- `struct QantoP256Signature` (line 223)
- `P256(QantoP256Signature)` variant in `QantoSignatureScheme` (line 272)
- The Serialize/Deserialize impls for these types
- The `sign`/`verify`/`keygen` helpers
- The legacy forgery test (line 1069-1092)

### Step 2: Update `qanto_compat::ecdsa`

The `ecdsa` module in `qanto_compat.rs` (line 720-820+) currently wraps
`QantoP256*`. Two options:

- **Option A (preferred)**: delete the `ecdsa` module entirely. Any
  caller that needs ECDSA-P256 should depend on the real `p256` crate
  directly. This is the cleanest end state.
- **Option B (transitional)**: re-implement `ecdsa::SigningKey`,
  `VerifyingKey`, `Signature` using the `p256` crate as the backend
  instead of the hand-rolled `QantoP256*`. Preserves the
  `qanto_compat::ecdsa` API but routes through a real ECDSA implementation.

### Step 3: Update FFI / C API

`qanto_native_crypto.rs` likely has `extern "C"` exports for
`qanto_p256_*`. Remove these or replace with the real `p256` crate.

### Step 4: Update tests

`qanto_native_crypto.rs` has unit tests for `QantoP256*` (line 1069-1092
plus more). Remove the tests for the deleted type. Add a test that
verifies the `QantoSignatureScheme` enum no longer has a `P256` variant
if that was a public API.

### Step 5: Build, test, commit

- `cargo build --bin qanto` → 0 errors
- `cargo test --workspace` → no regressions
- Commit with the standard QIP-010 implementation message.

## Risk

- **External API breakage**: any code outside the workspace that imports
  `QantoP256*` will fail to compile. The only known consumer is
  `qanto_compat::ecdsa` which we are also updating in this PR.
- **FFI breakage**: the C API consumers (if any) will need to be
  updated. The desktop wallet (`qanto-desktop-wallet`) is Rust so the
  removal propagates at compile time.

## Estimated effort

- ~150 lines of removal in `qanto_native_crypto.rs`
- ~150 lines of update/removal in `qanto_compat.rs`
- ~50 lines of test updates
- Total: ~1-2 hours of careful refactoring

## Status

⏳ NOT YET STARTED. Awaiting the next planning iteration. The QIP is
approved; the implementation is the only remaining step.
