# QCP-029: BSC Testnet Source Chain Support

**Status:** Proposed
**Created:** 2026-12-08
**Author:** Protocol Engineering
**Severity:** High (P1 — blocks the BSC testnet launch)
**Category:** Bridge / Cross-Chain Security

---

## 1. Abstract

The Qanto bridge verifier's set of accepted source chains is `{1, 56, 137}` —
Ethereum Mainnet, BNB Smart Chain Mainnet and Polygon Mainnet. **BSC Testnet
(chain id 97) is not in the set.** A cross-chain claim that originates from
BSC Testnet is therefore rejected by the node with
`BridgeRejectionReason::SourceChainNotTracked`, which makes a BSC **testnet**
launch impossible even though a BSC **mainnet** launch would pass the chain
check.

This proposal adds chain id 97 to the accepted source-chain set, and makes
the set explicit and test-covered rather than an inline literal.

This is a consensus-visible change: it alters which cross-chain messages the
network will accept, so it requires review and approval before implementation,
per the standing principle in `PROTOCOL_CHANGE_PROPOSALS.md`.

---

## 2. Current Behavior

`Protocol_Core/qanto-node/src/bridge_verifier.rs`, in
`BridgeVerifierEngine::new_default_testnet()`:

```rust
let mut supported_chains = HashSet::new();
supported_chains.insert(1);   // Ethereum mainnet
supported_chains.insert(56);  // BSC
supported_chains.insert(137); // Polygon
Self::new(committee, state, u128::MAX, supported_chains)
```

The check that consumes this set lives in
`BridgeVerifierEngine::verify_message()`:

```rust
if !self.supported_chains.contains(&message.source_chain_id) {
    return BridgeVerificationResult::Rejected {
        reason: BridgeRejectionReason::SourceChainNotTracked,
    };
}
```

### Why this blocks the BSC testnet launch

The Qanto relayer is configured per source chain. For a BSC testnet
deployment the operator sets:

```
QANTO_RELAYER_SOURCE_CHAIN=97
```

The relayer then submits claims whose `source_chain_id` is 97, and the node
rejects every one of them as `SourceChainNotTracked`. The failure is
fail-closed and silent from the operator's perspective — the relayer reports a
successful submission attempt while the node refuses the claim.

### Why BSC mainnet (56) is already present but BSC testnet (97) is not

56 was added when BSC mainnet was the intended source. Testnet deployments
were not considered. The omission is an oversight, not a deliberate policy
decision: there is no security rationale for accepting BSC mainnet locks while
rejecting BSC testnet locks from the same protocol version.

---

## 3. Proposed Change

1. **Add chain id 97** to the accepted source-chain set in
   `BridgeVerifierEngine::new_default_testnet()`.

2. **Make the set explicit and self-documenting** by introducing a named
   constant for each supported chain rather than bare integer literals, so the
   set is reviewable in one place.

3. **Add a regression test** that asserts every chain id in the supported set
   is accepted and that an unlisted chain id is still rejected with
   `SourceChainNotTracked`. The test must prove it BITES: temporarily removing
   97 from the set must make the test fail, and the file must be restored
   byte-identical afterwards.

4. **Document the chain-id ↔ `source_chain` string mapping** used by the
   relayer. The node parses `source_chain` as a decimal integer string
   (`"bridge_source_chain must be a numeric chain id (e.g. 1/56/137)"`), so
   the relayer's `QANTO_RELAYER_SOURCE_CHAIN` must be `97`, not `bsc` or
   `bsc-testnet`. This is already the node's behavior; the proposal records it
   so the deployment runbook and the code cannot drift apart.

### Explicitly out of scope

This proposal does **not** change:

- the committee size (21), the signature threshold (14/21), or the signature
  scheme (ML-DSA-65);
- the replay-protection nonce logic;
- the maximum transfer amount;
- the set of chains accepted for any other purpose (e.g. token id handling);
- the BSC bridge contract on the EVM side.

---

## 4. Security Analysis

### 4.1 Does accepting chain 97 weaken the bridge?

No. The chain id identifies the **source** of a cross-chain message. Accepting
another source chain does not change the strength of any verification step:

| Property | Effect of adding 97 |
|---|---|
| Inclusion-proof verification | Unchanged — the proof must still replay to the header-committed root. |
| Committee attestation | Unchanged — 14/21 ML-DSA-65 signatures still required. |
| Replay protection | Unchanged — nonces are tracked **per source chain**, so a chain-97 nonce space is separate from chain-56's. |
| Amount ceiling | Unchanged — `max_transfer` applies regardless of source chain. |
| Expiry window | Unchanged — 43,200-block expiry on the source height. |

The only new capability is that a claim may now declare `source_chain_id = 97`.
That claim must still satisfy every one of the checks above.

### 4.2 Chain-id replay across the 56/97 boundary

Because nonces are tracked per source chain, a claim is bound to its source
chain id: the `BridgeMessage` includes `source_chain_id`, that field is
committed by `compute_message_id()`, and the committee signs over that
message id. A claim authored for chain 56 therefore cannot be replayed as a
chain-97 claim without a fresh committee signature over a different message
id. This is already how chain 1 and chain 137 are separated from chain 56.

### 4.3 Cross-chain confusion between BSC testnet and BSC mainnet

This is the one genuinely new consideration, and it is a **deployment**
concern rather than a protocol one.

BSC testnet (97) and BSC mainnet (56) are distinct EVM chains with distinct
deployments of every contract. A lock event emitted on BSC mainnet cannot be
observed on BSC testnet, because the bridge contract address differs and the
log lives on a different chain entirely. The relayer additionally pins the
chain it talks to via `QANTO_RELAYER_ETH_RPC_URL` and the node pins the
source chain via the claim's `source_chain_id`, which the relayer populates
from `QANTO_RELAYER_SOURCE_CHAIN`.

The residual risk is operator misconfiguration: pointing a chain-97 relayer at
a BSC mainnet RPC would make the relayer read mainnet logs while labelling the
claims as chain 97. The node would then verify a mainnet-sourced lock under
a testnet label. Mitigations:

- The deployment runbook states the required pairing explicitly and prints the
  `QANTO_RELAYER_SOURCE_CHAIN` value next to the RPC URL.
- The relayer's `EvmRpcGateway` re-verifies the log's emitting address, the
  receipt status, the receipt/log membership and the block header, so a log
  from a different contract on the same chain is rejected.
- Operators running both deployments should use distinct bridge contract
  addresses, which the deployment script guarantees by deploying fresh
  contracts per chain.

A stricter design — verifying the source chain id from the RPC itself rather
than trusting configuration — is worth considering as a follow-up, but it is
not required for this change and is not proposed here.

---

## 5. Compatibility

| Audience | Impact |
|---|---|
| Existing Qanto nodes | None until the change is deployed. A node running the old code rejects chain-97 claims. |
| Nodes after the change | Accept chain-97 claims in addition to 1, 56 and 137. |
| Existing BSC mainnet bridge | Unaffected. Chain 56 remains accepted. |
| Chain 1 / 137 bridges | Unaffected. |
| Unknown chain ids | Still rejected with `SourceChainNotTracked`. |

**Mixed-version risk:** during a rolling upgrade, a chain-97 claim is accepted
by upgraded nodes and rejected by un-upgraded ones. Because the rejection is
fail-closed and claims are replay-protected, a rejected claim is simply
retried against the upgraded node rather than being lost. This is the same
behaviour as every other protocol change in this repository.

---

## 6. Implementation Plan

1. Add named constants for the supported source chain ids in
   `bridge_verifier.rs`.
2. Insert `97` into the set with a comment identifying it as BSC Testnet.
3. Add `test_supported_source_chains` asserting:
   - each chain id in the set is accepted by `verify_message`;
   - an unlisted chain id (e.g. 999) is still rejected with
     `SourceChainNotTracked`;
   - the set contains exactly `{1, 56, 97, 137}` so an accidental removal is
     caught.
4. Run the full workspace test suite and the mutation check described in §3.3.

---

## 7. Verification Requirements

- [ ] `cargo test --workspace --locked` passes with no regression in the
      existing bridge verifier tests.
- [ ] The new test **BITES**: removing `97` from the set makes
      `test_supported_source_chains` fail, and restoring the file makes it
      pass again with a byte-identical `shasum -a 256`.
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings` is
      clean.
- [ ] A live BSC testnet lock event is observed by the relayer and the
      resulting claim is accepted by a node running the patched code.
- [ ] The runbook (`BNB_LAUNCH_PLAN.md`) states `QANTO_RELAYER_SOURCE_CHAIN=97`
      alongside the BSC testnet RPC URL.

---

## 8. Residual Risks

| Risk | Severity | Mitigation |
|---|---|---|
| Operator points a chain-97 relayer at a BSC mainnet RPC | Medium | Deployment runbook pairs the values explicitly; per-chain bridge addresses; a follow-up proposal to verify chain id from the RPC is worth considering. |
| Mixed-version nodes during upgrade | Low | Fail-closed rejection; claims are retryable, not lost. |
| BSC testnet is reset by the chain operator | Low | Testnet only; no real value at risk. A reset invalidates testnet claims, which is expected testnet behaviour. |

---

## 9. References

- `Protocol_Core/qanto-node/src/bridge_verifier.rs` — `new_default_testnet`,
  `verify_message`, `BridgeRejectionReason::SourceChainNotTracked`.
- `Protocol_Core/qanto-node/src/qantodag.rs` — `process_bridge_claim`, the
  live claim path that derives `source_chain_id` from the claim metadata.
- `Protocol_Core/qanto-relayer/src/adapters/evm_rpc.rs` — the EVM gateway
  whose source-chain logs are the input to this change.
- `SmartContracts/contracts/QantoBridge.sol` — the BSC-side bridge that
  emits the `AssetLocked` event the relayer consumes.
- `BNB_LAUNCH_PLAN.md` — the deployment runbook this proposal constrains.
