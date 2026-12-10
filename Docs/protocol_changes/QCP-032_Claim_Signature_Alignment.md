# QCP-032: Align the Relayer Claim Signature with the Node Verifier

**Status:** Proposed — blocks the BSC launch end to end
**Created:** 2026-12-08
**Author:** Protocol Engineering
**Severity:** High (P1 — the bridge cannot carry a valid claim)
**Category:** Bridge / Cryptography / Interop

---

## 1. Abstract

The Qanto relayer and the Qanto node disagree on the format of a bridge claim
signature, and no single input satisfies both parsers:

| Layer | Expectation | Source |
|---|---|---|
| Relayer produces | one 65-byte ECDSA (k256) signature, hex | `qanto-claim-factory.rs:48-53` |
| Node RPC layer validates | each entry must decode to exactly **65 bytes** | `rpc_backend.rs:130-148` |
| Node DAG layer parses | each entry must be `<verifier_id_hex>:<sig_hex>` with a **3309-byte** ML-DSA-65 signature | `qantodag.rs:6869-6896` |
| Node verifier requires | ≥ **14 of 21** distinct active ML-DSA-65 committee signatures over `b"qanto.bridge.v1" || message_id` | `bridge_verifier.rs:28-29, 429-469` |

A 65-byte ECDSA signature is rejected by the DAG parser (wrong shape). A
correct committee entry (`0:<3309-byte sig>`) is rejected by the RPC layer
(6622 hex chars vs the required 130). **No input satisfies both.** The relayer's
signature is also never checked against an allowlist — the node verifies length
only.

Separately, the claim signing hash is **not Keccak-256**:

- `bridge_claim_signing_hash` (`qanto-zk-sdk/src/lib.rs:131-143`) calls
  `keccak_bytes`, which uses `QantoHasher` → `qanhash32x`, a Qanto-native
  post-quantum hash.
- The relayer uses true Keccak-256 for the event topic and address derivation,
  so only the claim signature uses the custom hash.

Consequence: even with a committee signature, a future on-chain verifier cannot
reproduce `qanhash32x` in Solidity. The BSC bridge in this repository already
takes the Keccak/EIP-712 route (a domain-separated digest bound to the contract
address and chain id), so **the Rust side must change to match**, not the
Solidity.

---

## 2. Additional blocker: the relayer cannot build a claim at all

`generate_bridge_proof_bundle` calls `verify_bridge_transaction`, which
unconditionally returns `Err("bridge ZK verifier is not implemented")`
(`qanto-zk-sdk/src/lib.rs:241-249`). The failure is deliberate and fail-closed
(it is waiting on an audited ZK circuit), but it means `build_claim_request`
always errors and **nothing is ever transmitted**.

The synthetic proof bundle is also structurally incompatible with the node's
verifier even if the ZK check were bypassed: the relayer emits a 32-byte
`merkle_proof` while the node requires a bincode `BridgeMerkleProof` of at
least 48 bytes (`bridge_verifier.rs:614-626`), and the two compute the Merkle
leaf differently (the node uses a 64-character zero-padded recipient form,
`rpc_backend.rs:119` → `transaction.rs:2043-2053`).

---

## 3. Design

**3.1 Single canonical claim envelope.** Define one wire format used by the
relayer, the node RPC layer and the DAG parser. It must be a sequence of
committee entries that is simultaneously:

- decodable by the RPC layer's per-entry length check, and
- parseable by the DAG layer as `<verifier_id_hex>:<sig_hex>`.

The likely resolution is to move the length check to the RPC layer only for
*legacy* pre-parse input and have the DAG layer own the canonical parse, or to
standardize the entry as exactly `<32-byte id hex>:<6618 hex sig>` and make the
RPC layer count entries rather than bytes.

**3.2 Switch the claim hash to a verifiable one.** Replace the `qanhash32x`
preimage with a Keccak-256 (or EIP-712-style) digest that an EVM verifier can
recompute. This is the change that makes the BSC bridge and the Rust node
mutually verifiable. It is a cryptographic change and needs its own review.

**3.3 Deliverable gating.** The ZK verifier must be either implemented or
explicitly replaced by a committee-signature path before any claim is produced.
The fail-closed `Err` must remain the default until then.

**3.4 Allowlist.** The relayer's signature must be checked against the active
committee, not merely length-checked. Currently there is no allowlist at all.

---

## 4. Scope note

This proposal is independent of QCP-031 (accounting) and QCP-029 (source-chain
set). All three must land before a BSC → Qanto claim can succeed; the launch
plan records them as milestones M1 and M3.

---

*References: `qanto-zk-sdk/src/lib.rs`, `qanto-relayer/src/adapters/qanto_claim_factory.rs`,
`qanto-node/src/rpc_backend.rs`, `qanto-node/src/qantodag.rs`,
`qanto-node/src/bridge_verifier.rs`.*
