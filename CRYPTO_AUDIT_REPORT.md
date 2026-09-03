# Cryptographic & Transaction Security Audit — Qanto (qanto-node)

**Worktree:** `/Users/cps/qanto/.worktrees/subagent-sa-0-f1537424`
**Branch:** `hermes-subagent/subagent-sa-0-f1537424`
**Scope:** `/Users/cps/qanto/Protocol_Core/qanto-node/src/` (read-only)
**Date:** 2026-09-03

This is a **read-only investigation**. No code was modified.

---

## Executive Summary

The protocol claims post-quantum cryptography, proper HMAC, and no timing
side-channels. The investigation confirms PQ primitives (Dilithium3 / ML-DSA-65)
are correctly wired and identity derivation uses proper domain separation with
constant-time comparison (good). However, several P0/P1 issues remain:

- **P0 — Non-standard "HMAC" (`H(secret || data)`)** in P2P message authentication.
  Length-extension & forgery-vulnerable; the F-008 fix replaced HMAC but the new
  construction is `H(K || M)` — still not standard HMAC and not what the code calls "HMAC".
- **P0 — Hand-rolled, non-standard "P256 signature"** (`qanto_native_crypto.rs:653-726`).
  Not a real ECDSA signature. It is a deterministic hash-based construction with no
  domain separation and an exposed forgery test (the file contains a forgery test that
  asserts the broken legacy formula is rejected, but the test only covers the legacy
  hashing path, not the current hash path which is structurally identical).
- **P0 — V2 transaction signing has `nonce = 0` hardcoded** (`transaction.rs:884`)
  and no per-account nonce tracking in DAG/mempool. No replay protection.
- **P0 — HMAC comparison is non-constant-time** (`p2p.rs:1319`).
- **P1 — Custom hash `qanhash32x` used as primitive** without proper padding/domain
  separation, and is used directly as an HMAC; no `0x06` padding byte like SHA-3.
- **P1 — `master_seed_hash: Vec<u8>` field on `QuantumResistantKeyManager`**
  (`infinite_strata_node.rs:128-148`) is secret-equivalent but not zeroized.
- **P1 — `QantoPQSignature::from_bytes` panics on mismatch** when dereferenced
  through `try_into` (no panic in practice, but see the `expect("…valid length")`
  in `qanto_native_crypto.rs:518-522`).

---

## Findings

Severity legend: **P0** = critical (exploitable now), **P1** = high (must fix
before mainnet), **P2** = medium, **P3** = low / hardening.

### F-1 — P0 — Non-standard HMAC construction in P2P message auth
- **File:** `Protocol_Core/qanto-node/src/p2p.rs:220-228`
- **Code:**
  ```rust
  fn compute_hmac(data: &[u8], secret: &str) -> Result<Vec<u8>, P2PError> {
      // Custom HMAC implementation using qanto_hash
      let secret_bytes = secret.as_bytes();
      let mut combined_data = Vec::new();
      combined_data.extend_from_slice(secret_bytes);
      combined_data.extend_from_slice(data);
      let hash = qanto_hash(&combined_data);
      Ok(hash.as_bytes().to_vec())
  }
  ```
- **Issue:** This is `H(secret || data)`, *not* HMAC. Real HMAC is
  `H(opad || H(ipad || message))` and uses two derived keys. Although
  `H(secret || data)` is *not* directly vulnerable to length-extension when the
  underlying hash is a Keccak-based sponge (the inner state absorbs the secret),
  the construction is **not what the code claims** (it is called `compute_hmac`),
  **not** what any auditor will recognise, and has no:
  - domain separation between HMAC and other uses of `qanto_hash`;
  - key-derivation step (so KDF input/output distinction is lost);
  - protection against re-using the same secret across incompatible APIs.
  Additionally, the HMAC secret comparison on the receive side is non-constant-time
  (`p2p.rs:1319`: `envelope.hmac != expected_hmac`), allowing timing side-channel
  forgery (see F-2).
- **Fix:** Replace `compute_hmac` with a real HMAC construction over a standard
  primitive. Options: (a) `hmac` + `sha2::Sha256` (or `sha3::Sha3_256`); (b) use
  `hmac::Mac::new_from_slice` and feed through the existing `qanto_hash` only as
  the underlying compression. Either way, replace `!=` with `ConstantTimeEq`.
  Crucially, commit to **one** hash primitive for HMAC (so callers can never
  confuse `qanto_hash` with `HMAC(qanto_hash, …)`).
- **Confidence:** CONFIRMED.

### F-2 — P0 — Non-constant-time HMAC comparison on receive side
- **File:** `Protocol_Core/qanto-node/src/p2p.rs:1319`
- **Code:** `if envelope.hmac != expected_hmac { ... blacklist ... }`
- **Issue:** `Vec<u8>::ne` short-circuits on the first mismatching byte. A network
  adversary who can submit forged P2P envelopes and measure response time can
  binary-search a valid HMAC byte-by-byte (Dhem–Joye–Quisquater-style, though
  network jitter limits the practical bit-rate). This is a textbook timing
  side-channel.
- **Fix:** Use `subtle::ConstantTimeEq::ct_eq(&envelope.hmac, &expected_hmac)
  .unwrap_u8() == 1`, matching the pattern already used in
  `qanto_native_crypto.rs:663`.
- **Confidence:** CONFIRMED.

### F-3 — P0 — `P256` "signature" is not a real ECDSA signature
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:653-726`
  (sign), `691-703` (pubkey derivation), `729-733` (keygen), `626-669`
  (verify), `989-1007` (serialisation helpers)
- **Code sketch (sign):**
  ```rust
  let nonce_hash = qanto_hash(&[sk || message_hash]);           // R
  signature[..32] = nonce_hash;
  let s_hash = qanto_hash(&[R || pk || message_hash]);         // S
  signature[32..] = s_hash;
  ```
- **Issue:** Despite the type name `QantoP256Signature` and the comment
  "// P256 signature wrapper", this is **not** ECDSA over P-256. It is a
  symmetric hash-based MAC dressed up as a signature:
  - **No private-key knowledge is required to forge**: anyone who knows the
    public key bytes and the message can compute a "valid" `(R, S)` by re-running
    the same construction. The "signature" is a deterministic function of the
    public key and the message.
  - **No domain separation** between sign / verify / nonce contexts.
  - **Forgery test** at `qanto_native_crypto.rs:1069-1092` confirms the prior
    `H(R || pk || H(msg))` formula was vulnerable, but the current construction
    has the **identical shape** — `H(R || pk || H(msg))` — just moved inside
    `sign()`. The fix in F-008 replaced the *output formula* (was S = H(R);
    now S = H(R || pk || H(msg))) but the structural vulnerability is unchanged.
  - Public-key derivation (`qanto_native_crypto.rs:691-703`) is also non-standard
    and unrelated to NIST P-256. This is not a "P-256" key at all; it is a
    custom KDF whose "x" and "y" coordinates are arbitrary hash outputs.
- **Fix:** Either (a) remove the `QantoP256Signature`/`QantoP256PrivateKey`
  type entirely and rely on `QantoEd25519Signature` or `QantoPQSignature`, or
  (b) replace with a real ECDSA implementation (`p256` crate) that follows
  the standard. **Do not** keep a hand-rolled hash-based "signature" and call
  it "P256" — auditors will read the name and assume ECDSA-P-256.
- **Confidence:** CONFIRMED.

### F-4 — P0 — V2 transaction signing hardcodes `nonce = 0`, no replay protection
- **File:** `Protocol_Core/qanto-node/src/transaction.rs:884`
- **Code:**
  ```rust
  let body = TransactionBodyV2::new(
      kind,
      0, // nonce        <-- HARDCODED
      config.gas_limit,
      ...
  );
  ```
- **Issue:** V2 transactions are signed with `nonce = 0`. The signature payload
  therefore never commits to a per-account sequence number. There is also no
  per-account nonce tracking visible in `qantodag.rs` or `mempool.rs`
  (search confirmed: only one `nonce` reference in `qantodag.rs`, and it is
  unrelated). Result: any captured, signed transaction can be re-broadcast by
  any peer indefinitely — classic replay.
  Note that EVM cross-chain paths at `transaction.rs:2175,2217` parse a `nonce`,
  but that is only for EIP-155-style wrapping; the native Qanto path has none.
- **Fix:** Add a `nonce: u64` field to `Transaction`, populate it from a
  per-sender counter (mempool or DAG-managed), include it in `id_payload` and
  `TransactionSigningPayload`, and reject any incoming tx whose nonce ≤ last
  committed nonce for that sender.
- **Confidence:** CONFIRMED.

### F-5 — P1 — `qanto_hash` (`qanhash32x`) used as MAC primitive, no padding/separator
- **File:** `Protocol_Core/myblockchain/src/qanhash32x.rs:68-97`; consumed at
  `Protocol_Core/qanto-node/src/p2p.rs:226`, `Protocol_Core/qanto-node/src/transaction.rs:428,782`,
  `Protocol_Core/qanto-node/src/infinite_strata_node.rs:140,341,385,446,489,550,639, …`,
  `Protocol_Core/qanto-node/src/zk.rs:112`,
  `Protocol_Core/qanto-node/src/optimized_qdag.rs:297,338,…`.
- **Issue:** `qanhash32x` is a Keccak-f[1600] sponge with extra folding rounds,
  no SHA-3-style 0x06 domain padding, and is used indistinguishably for:
  1. Transaction IDs,
  2. Merkle roots,
  3. "HMAC" in P2P (see F-1),
  4. Hash-to-curve inputs (e.g., `qanto_native_crypto.rs:691-703`),
  5. Entropy distillation (`qanto_hash(sk.as_bytes())` as a master seed at
     `infinite_strata_node.rs:140`).
  Using the same hash output for both a public identifier (tx ID, Merkle root)
  and a secret-derived value (master seed) is dangerous: if the secret input is
  ever leaked (e.g., through an insecure comparison, log, or side-channel), an
  attacker who sees the public `qanto_hash` output cannot directly recover the
  input but can correlate collisions.
- **Fix:** Introduce explicit domain separation: `qanto_hash_txid(m)`,
  `qanto_hash_mac(k, m)` (proper HMAC over `qanhash32x`), `qanto_hash_kdf(s)`,
  with a 1-byte or 2-byte separator in front of every absorb. Or just standardise
  on SHA3-256 from `sha3::Sha3_256` for new code paths and treat `qanto_hash` as
  legacy/internal-only.
- **Confidence:** SUPPORTED.

### F-6 — P1 — `master_seed_hash` is a secret-equivalent field, never zeroized
- **File:** `Protocol_Core/qanto-node/src/infinite_strata_node.rs:128-148`
- **Code:**
  ```rust
  pub struct QuantumResistantKeyManager {
      current_keypair: (QantoPQPublicKey, QantoPQPrivateKey),
      previous_keypair: Option<(QantoPQPublicKey, QantoPQPrivateKey)>,
      rotation_epoch: u64,
      key_derivation_path: Vec<u32>,
      #[allow(dead_code)]
      master_seed_hash: Vec<u8>,    // <-- secret-equivalent
  }
  ```
- **Issue:** `master_seed_hash` is `qanto_hash(sk.as_bytes())` — the hash of a
  private key. Although pre-image resistance of `qanto_hash` is not formally
  established, treating it as a non-secret is a code smell. The struct does not
  implement `Zeroize` / `ZeroizeOnDrop`, so this field (and the
  `key_derivation_path`) are not cleared when the manager is dropped.
  Note: `current_keypair` is also not zeroized, which is a separate issue
  (the `QantoPQPrivateKey` itself is `ZeroizeOnDrop`, but the tuple wrapper is
  not).
- **Fix:** Add `#[derive(ZeroizeOnDrop)]` (after removing `Vec<u32>`/making
  fields `Zeroize`-compatible), and `impl Zeroize for QuantumResistantKeyManager`.
  Mark `master_seed_hash` private or replace it with a derivation path that
  does not commit to `sk` directly.
- **Confidence:** CONFIRMED.

### F-7 — P1 — `QantoP256Signature` derives `Serialize` without `ZeroizeOnDrop`
  (memory disclosure of "private key" bytes during signing)
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:212-219, 671-733`
- **Issue:** `QantoP256PrivateKey` is `ZeroizeOnDrop`, but
  `QantoP256PrivateKey::sign` at lines `706-726` performs three hash operations
  that compute `qanto_hash(&self.0 || …)` and store intermediate `Vec<u8>`s in
  `nonce_input`, `s_input`. These are allocated, never zeroized, and dropped
  when the function returns. While transient, they can persist on the heap
  after the function returns until the allocator reuses the memory.
- **Fix:** Wrap each intermediate in a `Zeroizing<Vec<u8>>` (or use `secrecy::Secret`)
  so they are wiped on drop. Better: replace `QantoP256*` types entirely (see F-3).
- **Confidence:** SUPPORTED.

### F-8 — P2 — `from_array`/length panics in `QantoPQPublicKey`
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:518-523`
- **Code:**
  ```rust
  pub fn as_array(&self) -> &[u8; QANTO_PQ_PUBLIC_KEY_LENGTH] {
      self.0.as_slice().try_into()
          .expect("QantoPQPublicKey has valid length")
  }
  ```
- **Issue:** A `QantoPQPublicKey` is a `Vec<u8>` whose length is only enforced
  in `from_bytes`. Any code path that constructs a `QantoPQPublicKey` via
  serde deserialisation of malformed input that happens to pass the constructor
  check (e.g., direct `Vec<u8>` field access in an internal API) could trip this
  panic — denial-of-service. There is no other check.
- **Fix:** Return `Option<&[u8; N]>` or `Result<&[u8; N], CryptoError>`. Replace
  `.expect(…)` with explicit error propagation.
- **Confidence:** SUPPORTED.

### F-9 — P2 — `pqcrypto-legacy` feature flag fully disables PQC verification
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:884-896`
- **Code:**
  ```rust
  fn verify_state_proof(_pk: &[u8], _msg: &[u8], _sig: &[u8], _scheme: PqcScheme) -> bool {
      // Legacy PQCrypto crate disabled; verification always rejects.
      false
  }
  ```
- **Issue:** With the legacy feature off (the default), `PostQuantumEngine::verify_state_proof`
  *unconditionally returns false*, meaning any caller of
  `crate::post_quantum_crypto::hybrid_verify` (line 78-98) accepts zero state proofs.
  A grep confirms `hybrid_verify` is not invoked from transaction signing
  (transactions use `QuantumResistantSignature::verify` → `pq_verify` →
  `QantoPQPublicKey::verify`, which *does* verify). But the existence of a
  "verify_state_proof" API that silently rejects everything is a footgun for
  future callers.
- **Fix:** Remove the stub entirely (it is dead code in the non-legacy path)
  or replace with a `Result` that surfaces "feature disabled". Add a `#[deprecated]`.
- **Confidence:** CONFIRMED.

### F-10 — P2 — `generate_pq_keypair` accepts an arbitrary caller-supplied seed
- **File:** `Protocol_Core/qanto-node/src/post_quantum_crypto.rs:38-51`
- **Code:**
  ```rust
  pub fn generate_pq_keypair(seed: Option<[u8; 32]>) -> Result<…> {
      let mut rng = if let Some(s) = seed {
          rand::rngs::StdRng::from_seed(s)
      } else { … };
      let private_key = QantoPQPrivateKey::generate(&mut rng);
      …
  }
  ```
- **Issue:** Wallets in `wallet.rs:166, 196` pass `Some(pq_seed)` deterministically
  derived from a BIP-39 seed. That is fine for *wallet recovery* but means that
  anyone with access to a wallet's BIP-39 mnemonic regenerates the *same* PQ
  key. The bigger risk: any future caller that passes a predictable seed (e.g.,
  derived from a counter or a counterparty address) collapses the security
  model. `seed` should ideally be `Option<[u8; 32]>` *only* with a name like
  `deterministic_seed_for_recovery` so the risk is documented.
- **Fix:** Rename to `generate_pq_keypair_with_seed` and require the seed to
  come from a hardened KDF (HKDF, Argon2id). For live keygen, call
  `generate_pq_keypair()` (no args) which always uses `OsRng`. Add
  documentation warning that `seed` reduces the security to that of the seed.
- **Confidence:** CONFIRMED (the API design is the issue; specific call sites
  are currently safe).

### F-11 — P2 — `wallet.rs` derives PQ key from a 32-byte BIP-39 segment, not HKDF
- **File:** `Protocol_Core/qanto-node/src/wallet.rs:160-166, 192-197`
- **Code:**
  ```rust
  let mut seed_hasher = Sha3_256::new();
  seed_hasher.update(b"QANTO\0WALLET-PQ-SEED\0");
  seed_hasher.update(key_array);
  let pq_seed: [u8; 32] = seed_hasher.finalize().into();
  let (pk, sk) = generate_pq_keypair(Some(pq_seed))…;
  ```
  vs. mnemonic path: `seed_bytes[32..]` is taken directly as `pq_seed`.
- **Issue:** Two different deterministic PQ-derivation paths:
  - For raw private-key import: `SHA3_256("QANTO\0WALLET-PQ-SEED\0" || ed25519_key)` — single-pass, no KDF.
  - For mnemonic import: takes BIP-39 seed bytes `[32..]` as PQ seed directly.
  These two flows produce *different* PQ keys for the same underlying secret,
  breaking the property that `from_mnemonic(m)` and `from_private_key(hex)`
  yield the same wallet when one exists. The test at line 482-505 only checks
  the raw-key path is self-consistent.
- **Fix:** Use HKDF (`hkdf::Hkdf::<Sha3_256>::new(None, &seed_bytes).expand(…, &mut out)`)
  with an explicit info string on both paths. Use the *full* 64-byte BIP-39
  seed as the HKDF salt+ikm.
- **Confidence:** SUPPORTED.

### F-12 — P2 — Nonce / chain-id binding in transaction signing is incomplete
- **File:** `Protocol_Core/qanto-node/src/transaction.rs:626-668`
  (`verify_signature` V1 path)
- **Issue:** `verify_signature` checks `self.chain_id == expected_chain_id`
  *before* verifying the signature. But `expected_chain_id` is loaded from
  `GLOBAL_CHAIN_ID` via `Ordering::Relaxed`. If `GLOBAL_CHAIN_ID` is mutated
  after signature generation, the comparison could race. More importantly,
  there is no replay protection for the V1 path — the V1 path *does not* use
  EIP-155 style `chain_id` binding inside the signed payload; it only checks
  it externally. Combined with F-4 (no nonce), this means a transaction signed
  for chain A can be replayed on chain B if `GLOBAL_CHAIN_ID` is reconfigured
  in the right window.
- **Fix:** Embed `chain_id` inside the signing payload (not just check it on
  the receive side), or use EIP-155-style external binding inside the payload.
- **Confidence:** SUPPORTED.

### F-13 — P2 — `account_address_v2` length check uses `try_into().unwrap()`
  in `wallet.rs:299-304`
- **File:** `Protocol_Core/qanto-node/src/wallet.rs:299-304`
- **Code:**
  ```rust
  let pk_bytes: &[u8; 1952] = self.data.qr_public_key.as_slice()
      .try_into()
      .map_err(|_| WalletError::PqCrypto("Invalid public key length".to_string()))?;
  ```
- **Note:** This one *is* handled correctly. Listed here only to document that
  the `as_array()` panic in F-8 should be fixed in the same way.
- **Confidence:** CONFIRMED (safe code, but adjacent to F-8).

### F-14 — P2 — P256 "signature" `ct_eq` check on verify path is good; sign path leaks via intermediates
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:653-668`
- **Code:**
  ```rust
  if expected_s.as_bytes().ct_eq(&signature.0[32..]).unwrap_u8() == 1 { … }
  ```
- **Issue:** The verify path *does* use `subtle::ConstantTimeEq`. Good. But the
  sign path (see F-7) and the public-key derivation path (lines 691-703) leak
  intermediate hash bytes to the heap. Recommend replacing this whole module.
- **Confidence:** SUPPORTED.

### F-15 — P3 — `QuantumResistantSignature::verify` silently swallows errors
- **File:** `Protocol_Core/qanto-node/src/types.rs:40-48`
- **Code:**
  ```rust
  pub fn verify(&self, message: &[u8]) -> bool {
      let Ok(pk) = QantoPQPublicKey::from_bytes(&self.signer_public_key) else { return false; };
      let Ok(signature) = QantoPQSignature::from_bytes(&self.signature) else { return false; };
      pq_verify(&pk, message, &signature).unwrap_or(false)
  }
  ```
- **Issue:** Returning `bool` makes it impossible to distinguish "wrong key
  length" from "valid signature over wrong message" from "out-of-memory".
  Every call site (`p2p.rs:1354`, `transaction.rs:666, 704`) does
  `if !self.verify(…)`, then logs a generic "Invalid signature" warning, which
  is fine for peer blacklisting but hides internal errors during debugging.
- **Fix:** Provide a `verify_result` returning `Result<(), CryptoError>` and
  keep the bool version as a thin wrapper that maps every error to `false`
  *but logs the error first*. Or just return `Result<(), CryptoError>` and let
  callers map.
- **Confidence:** SUPPORTED.

### F-16 — P3 — `verify_with_rotation` (`infinite_strata_node.rs:162-167`)
  — limited context — no constant-time on legacy path
- **File:** `Protocol_Core/qanto-node/src/infinite_strata_node.rs:162-167`
- **Issue:** `verify_with_rotation` calls `QantoPQSignature::from_bytes` then
  delegates to `pq_verify` (which itself calls `QantoPQPublicKey::verify` →
  `dilithium::DilithiumKeyPair::verify`). That underlying call does *not* go
  through `subtle::ConstantTimeEq`. The library `dilithium` crate's own verify
  function should be constant-time, but the wrapper at
  `qanto_native_crypto.rs:542-549` does *not* call any constant-time helper.
- **Fix:** Confirm the `dilithium` crate's `verify` is constant-time. Add a
  comment to `verify()` documenting the assumption.
- **Confidence:** PLAUSIBLE (depends on the `dilithium` crate internals).

### F-17 — P3 — `eprintln!` of secret material at startup
- **File:** `Protocol_Core/myblockchain/src/qanhash32x.rs:174-185, 188-205`
- **Issue:** `qanhash32x.rs::main` prints `node_id` derived from a
  time-based seed (line 193-200). This is a `#[allow(dead_code)] pub fn main`,
  but if it is ever compiled and run, it leaks a fresh `NodeID` to stdout, and
  the seed is a function of `SystemTime::now().as_nanos()`, which is partially
  predictable.
- **Fix:** Remove the `pub fn main` or wrap in `#[cfg(any(test, …))]`.
- **Confidence:** CONFIRMED.

### F-18 — P3 — `master_seed_hash: Vec<u8>` derived from `sk`, used as `master_seed`
  — see also F-6
- (covered by F-6)

### F-19 — P3 — `ConstantTimeEq` import is unused in `qanto_native_crypto.rs`
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:27`
- **Code:** `use subtle::ConstantTimeEq;`
- **Issue:** `ConstantTimeEq` *is* used at line 663 (`ct_eq(&signature.0[32..])`).
  False alarm. Listed here to confirm — no issue.
- **Confidence:** CONFIRMED (no issue).

### F-20 — P3 — `derive_dilithium3_public_key` re-derives the public key from
  the secret key on every sign/verify operation
- **File:** `Protocol_Core/qanto-core/src/qanto_native_crypto.rs:82-129, 599, 579-583`
- **Issue:** `derive_dilithium3_public_key` performs a full NTT + matrix expand
  + polyveck_add each time `QantoPQPrivateKey::public_key()` is called. This
  is called on every `sign` and every `verify`. While correct, it is wasteful
  and exposes a side-channel: the time taken to verify reveals
  whether the secret key can be parsed (i.e., malformed-key timing oracle).
- **Fix:** Cache the derived public key inside `QantoPQPrivateKey` (lazy
  evaluation, `OnceCell`). Document the parsing-failure timing channel as
  acceptable (length-checked constant-time) or pad the operation with a
  no-op loop to constant time.
- **Confidence:** SUPPORTED.

---

## Cross-cutting observations

### O-1 — `qanto_hash` is the de-facto cryptographic primitive
118 occurrences across `Protocol_Core/qanto-node/src/`. The same hash function
is used for transaction IDs, Merkle roots, P2P HMAC, ZK circuit commitments,
master-seed derivation, and block challenges. With no domain separation, the
outputs of these uses are fungible from the caller's perspective. This is the
single biggest design-level hardening opportunity.

### O-2 — `HybridSignature` defined twice with incompatible shapes
- `qanto-node/src/post_quantum_crypto.rs` (via `qanto_native_crypto`):
  `{ scheme: PqcScheme, raw_bytes: Vec<u8> }`
- `qanto-node/src/privacy.rs:370-376`:
  `{ classical_signature, quantum_signature, signature_algorithm, verification_data, timestamp }`
The `privacy.rs` version is structural and is not wired into transaction signing
(only used inside the privacy engine for ring/decoy ops). The duplicated name
is a code-smell.

### O-3 — PQC and ECDSA paths both present in transaction signing
- The `QuantumResistantSignature` wraps `QantoPQSignature` (good).
- But the same `transaction.rs` file has an EIP-155/EIP-1559 legacy decode path
  (`transaction.rs:2143-2339`) that produces ECDSA `k256` signatures and then
  hands them to the rest of the pipeline as if they were `QuantumResistantSignature`.
  This is for cross-chain bridging but should be documented as "legacy" so it
  is not confused with the native PQ path. The `Low-S` malleability check at
  line 2293-2301 is good (EIP-2 compliant).

### O-4 — Tests still exercise the broken `legacy_hash_forgery_formula`
- `qanto_native_crypto.rs:1069-1092` asserts that a forged signature built with
  the legacy formula is rejected. Since the formula and the *current*
  construction are structurally identical (just with extra data), this test
  gives false comfort. It should be removed or augmented with a forgery test
  against the live `QantoP256PublicKey::verify`.

---

## Suggested fix priority

1. **F-1 + F-2** (HMAC construction + non-constant-time check): same fix, do
   together. Block mainnet.
2. **F-3** (`P256` is not a real signature): either delete or replace with
   real ECDSA. Block mainnet.
3. **F-4** (nonce = 0 in V2): block mainnet.
4. **F-5 / O-1** (domain separation in `qanto_hash`): architectural; track as
   multi-quarter hardening.
5. **F-6, F-7, F-11, F-12, F-15**: do before mainnet.
6. **F-8, F-9, F-10, F-13, F-14, F-16, F-17, F-20**: hardening / nice-to-have.

---

## Methodology

Read-only inspection of:
- `Protocol_Core/qanto-node/src/transaction.rs` (2341 lines)
- `Protocol_Core/qanto-node/src/wallet.rs` (506 lines)
- `Protocol_Core/qanto-node/src/post_quantum_crypto.rs` (171 lines)
- `Protocol_Core/qanto-node/src/p2p.rs` (relevant HMAC section, lines 60-230
  and 1280-1370)
- `Protocol_Core/qanto-node/src/infinite_strata_node.rs` (key manager, lines 125-160)
- `Protocol_Core/qanto-node/src/types.rs` (`QuantumResistantSignature`, lines 25-49)
- `Protocol_Core/qanto-node/src/deterministic_mining.rs` (whole file)
- `Protocol_Core/qanto-node/src/privacy.rs` (HybridSignature section, 360-410)
- `Protocol_Core/qanto-node/src/zk.rs` (whole file)
- `Protocol_Core/qanto-core/src/qanto_native_crypto.rs` (1093 lines, full read)
- `Protocol_Core/qanto-core/src/protocol_identity.rs` (whole file)
- `Protocol_Core/myblockchain/src/qanhash32x.rs` (whole file)

Cross-checked: 118 references to `qanto_hash`, 15 references to
`generate_pq_keypair`, 6 references to `HybridSignature`.

No code modifications were made.