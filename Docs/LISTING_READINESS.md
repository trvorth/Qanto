# QNTO Listing-Readiness Dossier

Status: prepared 2026-12-19. This documents what an exchange listing review
will ask for, against the current Qanto repository state. Nothing here is a
claim of a listing; no exchange has been contacted.

## 1. What the token actually is (implemented)

- Native asset of the Qanto chain; supply sealed at 21B (compile-time,
  `lib.rs:162-175` + QANTO.sol hard cap)
- Initial distribution 80/15/5, **no team allocation**
- Live subsidy: flat 100 QNTO/block (`consensus_parameters.rs:69`)
- No fee burn, no dynamic inflation, no unbonding delay in the live path
  (limitations recorded in `Docs/papers/tokenomics.md` section 9)

## 2. Security review (what exchanges will demand)

| Item | Status |
|---|---|
| Tier-1 smart-contract/protocol audit report | **NOT ENGAGED** — scope packet + submission dossier prepared for commission (cost not covered by the project) |
| PQ transport proof | Live: hybrid ML-KEM-768 + P-256 KEX, ChaCha20-Poly1305 frames, QPQ1-wrapped consensus transport, `consensus_pq_wrapped_peers` observed 2/1/1 on the 3-node fleet |
| Bridge verifier | Live fail-closed gate (`BRIDGE_PROOF_VERIFIER_AVAILABLE = true`, `qantodag.rs:190`) + conformance tests (F-006 resolved) |
| Finality | Dormant by design (`FSCP_ACTIVATION_HEIGHT = u64::MAX`); legacy engine triple-contained, MUST-FIX list in `Docs/reviews/finality-baseline-review-2026-12-16.md` |
| Known operational gaps | 12-17 stack overflow: root cause never identified, core capture armed, did not recur on the fixed build; `/stats` DoS fixed (throttled scan) |

## 3. What a listing review additionally requires (outside engineering)

1. **An accountable legal entity** and signatories for the listing agreement and token registration — none exists for this project yet
2. **An engaged auditor** (item 2) — the project has no budget/auditor
3. **A deployer key with gas** and clear control of the token's deployer/genesis allocation
4. **Liquidity arrangements** (market-making or exchange-provided liquidity) — a listed pair without liquidity is not a listing in any useful sense
5. **Insider/vesting disclosure** — the code has no team allocation; any allocations you add later need a published lockup policy

## 4. Realistic sequence

Technical launch readiness: deploy rehearsal (defaults: EXECUTOR=permissionless, admin->Timelock+renounce, CANCELLER deferred to HSM) + genesis with burned or unallocated prefund — achievable without capital. Exchange listing: after items 1-4, months per exchange, none automatic.

## 5. What will not happen

This repository will not fabricate a listing, price, or exchange integration.
A listed pair must be an exchange's own decision backed by its own review of
this dossier and its requirements.