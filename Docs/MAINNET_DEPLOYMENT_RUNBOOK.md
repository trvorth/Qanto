# Qanto On-Chain Governance — Deployment Runbook (§14 decision manifest)

**Status:** Ready-for-decision — every code prerequisite is landed and tested; the
items marked **[DECISION]** below are the §14 approvals this runbook materializes.
**Code base:** `origin/main @ 9d1605a` (hybrid PQ transport, QCP-031 receipts,
QCP-023 Phase-1 live governance, Governor/Timelock tested, votes-capable QNTO).

---

## 1. What exists (verified)

| Piece | State | Evidence |
|---|---|---|
| `QantoGovernor.sol` | Tested, 17 Foundry tests; §11 parameters enforced by constructor | `test/foundry/QantoGovernor.t.sol` |
| `QantoTimelock.sol` | Thin OZ `TimelockController` wrapper | same suite |
| `QANTO.sol` | **ERC20Votes-capable** (checkpoints + delegation, 9 decimals, supply-cap intact) | `test/foundry/QantoVotes.t.sol` (11 tests incl. real-token→real-Governor integration) |
| Native governance (Phase-1) | Live-enacted on testnet at h≈31,672; restart-replay 9/9 | `logs/testnet/validator1.log` 2026-12-13 |
| Full estates | Rust 818/0 (31 binaries); SmartContracts 105/0 | CI gates |

**Layout warning (binding):** `QANTO` is NOT upgradeable. The votes-capable
bytecode ships as a **fresh deployment** with fresh supply and roles — it cannot
be added to an already-deployed QANTO in place.

## 2. Deployment order and parameters

| # | Step | Parameters | Notes |
|---|---|---|---|
| 1 | Deploy votes-capable `QANTO` | constructor `(admin, initialMinter)`; 9 decimals | Admin = deployer until handover; `BRIDGE_ROLE` → bridge contract |
| 2 | Deploy `QantoTimelock` | **[DECISION] `minDelay` = 172,800 s** (spec's 2,880 blocks ≈ 48 h at 60 s blocks) | OZ delay is SECONDS, not blocks — the §6.2 unit divergence |
| 3 | Deploy `QantoGovernor` | `voting_delay=1_000`, `voting_period=2_000`, `proposal_threshold=10_000 * 10^9`, quorum fraction 10 (§11 table; constructor-tested) | token = step-1 address, timelock = step-2 address |
| 4 | Role grants | Timelock: `PROPOSER_ROLE` → Governor; `EXECUTOR_ROLE` → address(0) (permissionless execution, §6.3); **[DECISION] `CANCELLER_ROLE` → security council addresses** (§7); admin hands `DEFAULT_ADMIN_ROLE` to the Timelock itself, then renounces | HSM-held keys recommended for council signers (TODO long-horizon) |
| 5 | Supply handover | **[DECISION]** initial QNTO allocation & minter policy on the NEW token; bridge re-wiring to the new token address | Old deployments keep current behavior |
| 6 | Smoke verification | propose → vote past quorum (10% of supply at snapshot) → queue → wait `minDelay` → execute against a throwaway target | Script mirrors `QantoGovernor.t.sol` happy path |

## 3. Post-deployment verification (gate to "live")

1. `GET /stats` `transport` object shows `hybrid_pq_peers` > 0 and
   `consensus_pq_wrapped_peers` > 0 on every node (PQ transport coverage).
2. Governor proposal lifecycle executes end-to-end on the real addresses.
3. Native Phase-1 governance unaffected: `GET /governance` still lists SAGA
   proposals; `GOVTX:` replay stays 0-failed across a fleet restart.
4. TODO long-horizon rows updated (ML-KEM row, governance row).

## 4. Known divergences carried into deployment (documented, not blocking)

- OZ `TimelockController` has no `grace_period`/`max_delay` (§6.2): a Ready
  operation stays executable until cancelled — mitigate via CANCELLER discipline
  or a wrapper extension later.
- Cancel is proposer-only and Pending-only (OZ 5.6, §3.3 divergence): emergency
  path is the timelock CANCELLER role.
- `with_tcp` transport was removed with the PQ consensus wrap (verified dead —
  dropped by `with_other_transport`).
