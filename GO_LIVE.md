# Qanto — Go-Live Readiness & Runbook

Last updated: 2026-12-10

This document states honestly what is ready to go live, what is not, and the
exact steps. It replaces the optimistic assumptions in `BNB_LAUNCH_PLAN.md`
where they conflict with the evidence below.

---

## 1. Readiness summary

The BSC/EVM **contract suite and frontend wiring are tested and ready to
deploy**. The **cross-chain bridge that would make Qanto live on BSC is not
operational** and has four concrete blockers. Those are separate problems with
separate fixes; do not treat "contracts compile" as "bridge works."

### Green (verified on 2026-12-10)

| Check | Result |
|---|---|
| Foundry (`forge test`) | **75 passed, 0 failed** |
| Hardhat (`npx hardhat test`) | **136 passing (75 solidity, 61 mocha)** |
| Rust workspace check | clean (`cargo check --workspace --locked`) |
| Deploy script chain guards | refuses wrong chain id / missing committee |
| Dapp address handling | zero-address fallback, no hardcoded/fake addresses |

### Progress as of 2026-12-10 (Tier B, digest parity)

The cross-chain bridge is **not live**, but the first blocker is characterized
and half-resolved: the Rust canonical release digest is now implemented and
proven byte-for-byte equal to `QantoBridge.releaseDigest`
(`qanto-relayer/src/release_digest.rs`, pinned to a contract-derived vector;
commit `75aba00`, plus a Foundry conformance test). Still required before a
claim can be authorized on-chain: **threshold committee multi-sig** (the
relayer signs with one key; the contract needs a threshold), **capacity
accounting** (QCP-031), **EVM submission** (nothing broadcasts today), and
**verifier alignment** (the ML-DSA stub path must not be the authorization
path). Also found: the zk-sdk helper named `keccak_bytes` actually uses the
custom qanhash32x, not keccak256 — it cannot reproduce the on-chain digest,
which is why the parity module uses sha3 Keccak256 directly.

See `Docs/protocol_changes/QCP-034_Bridge_Claim_Signature_Alignment.md`.

Deployment script: `SmartContracts/scripts/deploy_bsc.js`
Verification: `SmartContracts/scripts/verify_bsc_deployment.js`
Deploys: `QANTO` (BEP-20), `QantoBridge`, `WQNTO`, `QUSD`, `QantoFaucet`
(testnet-only), swap factory/pair/router, `QantoTGE`, `QantoDrop`.
It transfers the `BRIDGE_ROLE` minter right to the bridge and revokes the
deployer's, so only the bridge can mint.

### The four blockers to a live cross-chain bridge

1. **Signature scheme mismatch (security-critical).**
   Rust bridge verification (`Protocol_Core/qanto-node/src/bridge_verifier.rs`)
   verifies **ML-DSA-65 (Dilithium3)** post-quantum committee signatures over a
   `qanto.bridge.v1` message id. The BSC contract
   (`SmartContracts/contracts/QantoBridge.sol`) verifies **secp256k1 ECDSA** over
   a keccak256 domain-separated digest, and explicitly says "NOT EIP-712."
   These cannot verify the same signatures. Either the Rust side must sign with
   secp256k1/keccak to match BSC, or BSC must gain a PQ verifier — a design
   decision, not a patch. (The digest parity itself is now implemented and
   proven — see Progress above; the signing/wiring, threshold, capacity, and
   submission steps remain.)

2. **The Rust bridge verifier is a stub, not production-real.**
   `bridge_verifier.rs:361` ("In production, this would verify actual
   cryptographic signatures…") and a synthetic signature at `:1207`
   ("Synthetic signature (QANTO_PQ_SIGNATURE_LENGTH)"). `verify_message` does
   not check real signatures in the current build.

3. **Bridge capacity accounting is disabled (QCP-031).**
   `total_bridge_locked` is never incremented by `process_bridge_lock` (zero
   production call sites; only tests set it to 1000/10000). The capacity gate
   therefore rejects every real claim (`locked: 0`).

4. **No real EVM submission path.**
   The node RPC returns a fake hash for `eth_sendTransaction`
   (`Protocol_Core/qanto-node/src/node.rs:6802`, `0xmock_tx_…`). The relayer
   (`qanto-relayer`) decodes `AssetLocked` logs and builds claims but contains
   **no `sendTransaction`/raw-tx submission** — it does not broadcast to BSC.
   So nothing on the Rust side actually calls `QantoBridge.release`.

Consequence: even with contracts deployed, **no Qanto→BSC or BSC→Qanto
transfer can be trusted or executed** until 1–4 are resolved (and 1–2 need a
QCP + security review). This is the gate on "Qanto live on BSC."

---

## 2. Three tiers of "go live"

### Tier A — BSC testnet demo (doable now, $0)

Deploy the token/DEX/dapp to BSC Testnet (chain 97, tBNB) and point the dapp
at it. This is a **live demo of the BSC surface, with no working bridge and no
real value**. Requires your deployer key and free tBNB from a faucet (you run
this; I do not handle keys).

Runbook (from `SmartContracts/`):

```bash
# 0. Fund a deployer with free tBNB from the BSC testnet faucet (docs.bscscan.com/bsc-testnet faucet).
#    Set your key in an untracked .env (never commit it):
#      BSC_DEPLOYER_PRIVATE_KEY=0x...
#      QANTO_COMMITTEE=<comma-separated committee addresses>
#      EXPECTED_CHAIN_ID=97
#      BSC_TESTNET_RPC_URL=https://bsc-dataseed.binance.org/... (or a public testnet RPC)

# 1. Deploy (script refuses to run unless chain id == 97 and committee is set).
cd SmartContracts
npx hardhat run scripts/deploy_bsc.js --network bscTestnet
# -> writes a deployment manifest with every address.

# 2. Verify on testnet BscScan (dry-run first, then real).
npx hardhat run scripts/verify_bsc_deployment.js --network bscTestnet

# 3. Point the dapp at the manifest (addresses via VITE_* env, see
#    Frontend/qanto-dapp/src/lib/deployments.ts), then build/deploy free
#    (Vercel / GitHub Pages / Netlify). The dapp disables actions whose
#    address is unset — it will not broadcast to a zero address.
```

Tests to re-run before/after: `forge test` (75) and `npx hardhat test` (136).
Note: `forge` is not on PATH by default; use `~/.foundry/bin` or
`foundryup`.

**This tier proves deployment and frontend wiring. It does not prove the
bridge works.** Say so in any demo.

### Tier B — Real Qanto↔BSC bridge (blocked, needs design + audit)

Requires, in order:

1. **A QCP for bridge signature alignment.** Choose one:
   - (a) Rust signs bridge releases with secp256k1 over the keccak digest that
     `QantoBridge.sol` verifies (drop PQ *for the bridge committee keys only*;
     keep ML-DSA-65 for Qanto internal/validator crypto), or
   - (b) add a PQ (ML-DSA-65) verifier to the BSC side (expensive; BSC
     ecrecover is ECDSA-only, so this needs a precompile/contract and is a
     much larger change).
   Option (a) is far cheaper and matches the existing contract.
2. **Replace the stub verifier** (`bridge_verifier.rs:361,1207`) with real
   signature verification and real message binding.
3. **Implement capacity accounting** (QCP-031): wire `process_bridge_lock` to
   increment `total_bridge_locked` and enforce the cap on claims.
4. **Implement EVM submission** in the relayer (sign + `sendTransaction`/raw
   tx to `QantoBridge.release`), with nonce management and replay protection.
5. **Security review / audit** of the aligned scheme before any mainnet use.

Only after 1–5 can a Qanto↔BSC transfer be considered live.

### Tier C — BSC mainnet

Needs Tier B complete + an audit + gas (~$1–5 deploy + optional liquidity) and
ideally grant/gas sponsorship (the BNB Chain Grants / MVB / hackathon route in
`BNB_LAUNCH_PLAN.md`). Not $0-risk and not before Tier B.

---

## 3. What I need from you (minimal)

- For **Tier A**: your BSC testnet deployer key (enter it in your own `.env`,
  not chat) and free tBNB. I can prepare/verify everything else.
- For the **branch**: the BSC contract suite (new files with no tracked
  baseline) is held from commit pending your provenance sign-off, per the
  change-control rule — see §4.
- **Decision**: proceed to **Tier A (testnet demo)** now, or prioritize
  **Tier B (bridge interop)** first? They are different workstreams; A is
  demo-ready, B is what makes the bridge real.

---

## 4. Commit / provenance note

The BSC contracts (`QANTO.sol`, `QantoBridge.sol`, `QantoSwapPair.sol`), the
deploy/verify scripts, `foundry.toml`, and the amm tests are **new files with
no tracked baseline in history**. Per the change-control rule they are held
from commit pending a provenance sign-off (or a dedicated provenance review)
rather than being committed as a silent delta. Modifications to already-tracked
files (frontend wiring, Rust fixes, BSC contract tweaks) have baselines and can
be committed separately.

## 5. Honest limits

- Deploying contracts does **not** make Qanto "live" in the sense of a working
  bridge or a valuable token. The bridge is not interoperable (§1.1) and the
  verifier is a stub (§1.2).
- Do not market Tier A as a live bridge or a real token.
- This doc is a status artifact, not a guarantee; re-run the test suites and
  re-read the blockers before any mainnet action.