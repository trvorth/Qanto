# QCP-034 — Bridge Claim Signature Alignment (Option A: secp256k1/keccak to match BSC)

- **Status:** Proposed — design recorded; digest-parity implementation started.
- **Related:** QCP-031 (capacity), QCP-032 (claim signature alignment), QCP-033 (emission).
- **Affects:** cross-chain bridge (Qanto ↔ BSC). Security-critical. **Requires audit before any mainnet use.**

## 1. Problem

The BSC custody contract `SmartContracts/contracts/QantoBridge.sol` authorizes a
release when it recovers a **secp256k1** signature over a specific
**domain-separated digest** and counts a **threshold** of distinct committee
signatures. The Rust relayer (`qanto-relayer`) builds and signs claims with a
**different hash** and a **single key**. As written, a Rust-signed claim cannot
be verified on-chain.

### 1.1 What the contract verifies (`QantoBridge.sol`)

```solidity
bytes32 constant RELEASE_TYPEHASH = keccak256(
  "Release(address token,address recipient,uint256 amount,uint256 sourceChainId,bytes32 sourceTxHash,uint256 nonce)");
bytes32 constant DOMAIN_SEPARATOR_TYPEHASH = keccak256(
  "QantoBridge.Release.v1(address bridge,uint256 chainId)");

function releaseDigest(address token, address recipient, uint256 amount,
                       bytes32 sourceTxHash, uint256 nonce) public view returns (bytes32) {
  bytes32 domainSeparator = keccak256(abi.encode(DOMAIN_SEPARATOR_TYPEHASH, address(this), block.chainid));
  bytes32 structHash = keccak256(abi.encode(RELEASE_TYPEHASH, token, recipient, amount, sourceChainId, sourceTxHash, nonce));
  return keccak256(abi.encodePacked(domainSeparator, structHash));
}
```

Verification (`_requireCommitteeSignatures`) requires `RELEASE_THRESHOLD`
distinct valid secp256k1 recoveries over that digest, and marks
`(sourceTxHash, nonce)` consumed via `replayKey = keccak256(abi.encode(sourceTxHash, nonce))`.

### 1.2 What the relayer actually signs (`qanto-zk-sdk/src/lib.rs`)

```rust
pub fn bridge_claim_signing_hash(source_chain, source_tx_hash, amount, recipient) -> [u8;32] {
    keccak_bytes(&[source_chain, source_tx_hash, amount, recipient])  // plain ASCII concat
}
```

This is **not** the contract digest. Differences:

1. **No domain separator** — the contract folds in the bridge contract address
   and chain id; the relayer hash has neither.
2. **Missing fields** — the contract covers `token`, `sourceChainId`, and
   `nonce`; the relayer hash covers only chain, tx hash, amount (as an ASCII
   string), and recipient.
3. **Different amount encoding** — the contract uses `uint256` in
   `abi.encode`; the relayer uses the decimal string concatenated raw.
4. **Different assembly** — contract uses `abi.encode` (32-byte words) then
   `abi.encodePacked` of two 32-byte words; relayer is a flat concat of four
   ASCII strings.
5. **Single signer** — the relayer signs with one `K256Signer`; the contract
   needs a threshold of distinct committee keys.

Additionally, `bridge_verifier.rs` verifies **ML-DSA-65** signatures over a
`qanto.bridge.v1` message id and its `verify_message` is a **stub**
(synthetic signature, `:1207`, "in production this would verify…"), which is a
third, inconsistent model. The on-chain verifier is secp256k1; the in-process
verifier is ML-DSA-65; the relayer signs a different hash with k256. Three
models, none matching.

### 1.3 Other open links (from QCP-031 and the relayer)

- **Capacity accounting:** `total_bridge_locked` is never incremented in
  production (QCP-031), so every claim is rejected for capacity.
- **EVM submission:** the relayer decodes logs/builds claims but has no
  `sendTransaction`/raw-tx submission; the node returns a mock hash
  (`node.rs:6802`). Nothing calls `QantoBridge.release`.

## 2. Decision (Option A)

Make the Rust side produce **exactly** the contract digest and sign it with
secp256k1, and require the **threshold** of committee signatures — keeping
ML-DSA-65 for Qanto's internal/validator cryptography (not for bridge
release authorization). Option B (add an ML-DSA verifier to BSC) was rejected:
BSC `ecrecover` is ECDSA-only and a PQ precompile/verifier is a far larger
change.

Canonical digest (must be reproduced byte-for-byte in Rust):

```
DOMAIN_SEPARATOR_TYPEHASH   = keccak256("QantoBridge.Release.v1(address bridge,uint256 chainId)")
RELEASE_TYPEHASH            = keccak256("Release(address token,address recipient,uint256 amount,uint256 sourceChainId,bytes32 sourceTxHash,uint256 nonce)")
domainSeparator = keccak256( abi.encode(DOMAIN_SEPARATOR_TYPEHASH, bridgeAddress, chainId) )        // 3 words
structHash      = keccak256( abi.encode(RELEASE_TYPEHASH, token, recipient, amount, sourceChainId, sourceTxHash, nonce) ) // 7 words
digest          = keccak256( domainSeparator ‖ structHash )                                        // abi.encodePacked of two 32-byte words
```

`abi.encode` word rules: each argument is 32 bytes, big-endian; `address` and
integers left-padded with zeros (value in the low-order bytes); `bytes32` as-is.

## 3. Implementation plan

1. **Digest parity (Rust).** Add `release_digest(token, recipient, amount,
   source_chain_id, source_tx_hash, nonce, bridge_address, chain_id)` to the
   zk-sdk/relayer that reproduces the Solidity formula. Add a Foundry
   cross-check that deploys `QantoBridge` and asserts the Rust digest equals
   `releaseDigest(...)` for fixed inputs. **This is the crux and is tested.**
2. **Claim signing.** Replace use of `bridge_claim_signing_hash` for the release
   path with the parity digest; sign with k256 `sign_prehash`. Carry `token`,
   `sourceChainId`, `nonce`, and the destination bridge address/chain id in the
   claim (currently absent from the witness/signing input).
3. **Threshold.** Collect `RELEASE_THRESHOLD` distinct committee signatures over
   the digest and aggregate (e.g. ABI-encoded `[s1, s2, …]`), instead of the
   single relayer key. Define the committee key set source (validators/committee).
4. **Verifier alignment.** Route BSC release authorization through the k256
   threshold path; either remove or clearly isolate the ML-DSA stub path so it
   is not the authorization path. Replace the stub `verify_message` with real
   verification or deprecate it for the BSC flow.
5. **Capacity (QCP-031).** Wire `process_bridge_lock` to increment
   `total_bridge_locked` and enforce the cap on claims (replace the QCP-031
   defect-pin test with a behavioural test when the fix lands).
6. **EVM submission.** Implement relayer submission: build the unsigned
   `release` tx, sign with the appropriate key(s), `sendTransaction`/raw-tx to
   the bridge, manage nonces, and handle receipts/reorgs. Remove/avoid the mock
   `eth_sendTransaction` for any real path.
7. **Tests.** Parity cross-check (1), threshold rejection/acceptance, replay
   rejection via `replayKey`, capacity rejection, and an end-to-end
   lock→claim→release test on a local fork/anvil.

## 4. Security notes

- The digest binds the bridge deployment and chain id, so a signature cannot be
  replayed on another bridge instance or chain; keep that binding.
- Threshold must be ≥ 2 and the key set must be independent of the relayer, or
  a single compromised key can drain funds.
- Amount is bounded by `MAX_BRIDGE_AMOUNT = u128::MAX`; the relayer must not
  silently drop larger locks (they would strand funds) — reject loudly.
- This changes cross-chain trust; a mainnet deployment requires an audit.

## 5. Out of scope here

Changing the Qanto consensus/ML-DSA validator crypto, the BSC DEX, or token
supply. This QCP is only about making the existing bridge claim path verifiable
and executable on BSC.