# Qanto User-Journey Sweep — 2026-10-18

**Method**: real binaries only (qantowallet CLI + HTTP API + WebSocket + gRPC
via the CLI fallbacks), exact base-unit arithmetic on both sides of every
transfer, authoritative source = the chain itself (never console output —
see the truncated-output lesson in `user-journey-verification`).
**Chain**: release fleet at HEAD `4ebc86843`, ~46,000 blocks, 3 validators.

## Verdicts

| Journey | Verdict | Evidence |
|---|---|---|
| Wallet generate + identity | ✅ VERIFIED | address derived (ML-DSA-65, chain 1234); `show --validator` prints pk + chain-scoped validator id |
| Fund via `/transfer` | ✅ VERIFIED | tx `244f979f` mined h=42,177; `/balance` exactly 250,000,000; single UTXO via `/utxos` |
| WebSocket snapshot-on-subscribe | ✅ VERIFIED | subscribe → immediate `balance_update` frame with the current balance |
| WebSocket live push | ✅ VERIFIED | trigger transfer → `balance_update` frame: 250,001,000 + 2,000 = **250,003,000** exact (first-run miss was an observation-window race vs a ~3-min mining delay, not a defect) |
| `qantowallet send` (CLI signing, storage-fee model) | ✅ VERIFIED | mined h=44,886; 250,003,000 − 50,000,000 − 1,500,001 = **198,502,999** exact |
| `qantowallet balance` (gRPC Instant-MeshSync, WS→gRPC fallback) | ✅ VERIFIED | 0.198503 QANTO = 198,502,999 (6-decimal display rounding; 3 base units of display precision lost — cosmetic) |
| Delegation `/delegate` (QCP-021, gate active) | ✅ VERIFIED | mined h=45,801; total_staked +100,000,000; validator 8392fad3 +100,000,000; escrow = 100,000,000 |
| Undelegate (escrow spend-back) | ✅ VERIFIED | mined h=45,883; escrow 100,000,000 − 40,000,000 − 3,000,000(fee) = **57,000,000**; validator stake → 57,000,000 — the **weight==coins invariant holds** |
| Negative: bad recipient address | ✅ VERIFIED | 400 "Invalid recipient address format" |
| Negative: negative amount | ✅ VERIFIED | rejected at JSON parse (u128 range) |
| Negative: nonexistent tx/block queries | ✅ VERIFIED (after correction) | both return proper 404s — the sweep's first note claimed "empty 200" but the status codes were never checked, only piped bodies; re-verified with `-w %{http_code}`: 404/404 fail-closed |
| Informational endpoints (info/config/genesis/validators/staking/governance/stats/airdrop/bridge/health/peers/metrics/dag/accounts/blocks/tx) | ✅ VERIFIED | all respond with live data (46k blocks, epoch 8045, live stake incl. the delegation) |
| gRPC (SubmitTransaction via `--node-url`) | ✅ VERIFIED | exercised via `balance` (fallback) + `send` (submission) |
| Above-floor fee tx | ✅ VERIFIED | accepted, mined, exact |
| Hollow stubs on exercised paths | ✅ NONE FOUND | every success produced an on-chain state change |

## Defects found: none on exercised paths. (The sweep's single "polish item"
was a false observation of the sweep itself — corrected above; the API was
already correct.)
## Prior-session issues re-verified clean: WS snapshot+push (the 2.5h-halt fix
and the snapshot/push fixes are live and correct on the cured binary).
