# qanto

The official Qanto desktop wallet (v0.3.0) — Tauri 2 (Rust IPC backend) + React 19 frontend.

- Identity: **ML-DSA-65 (Qanto-native)** account + validator id, chain 1234, keystore v2
  (Argon2id + AES-256-GCM, 15-min unlock TTL, 3-strike lockout).
- **Mandatory onboarding gate**: the app cannot reach the main shell without a wallet.
  First run = create wallet → password (strength meter, letters+digits+special) →
  recovery-phrase backup with 3-word verification → one-time testnet airdrop claim.
  Existing wallet = unlock screen (lockout countdown, failed-attempt counter). The
  sidebar's *Lock wallet* button ends the session immediately, and the backend TTL
  auto-locks the UI at 15 minutes.
- Transfers: canonical QanHash32x id, native PQ signing, gRPC submission with the exact
  node-consistent fee (spam floor + storage component — `tx.rs::transfer_required_fee`).
- Live surfaces: balance (WalletService), history + live mempool/confirmed/finalized
  subscription streams.
- **Miner** tab: live block-production pipeline of the connected node — phase
  (`producing` / `sync-gated` / `pending` / `stalled` / `disabled`), per-run mined-block
  and candidate counters, sync backlog, workers, and producer distribution over the last
  blocks (via the node's `GET /mining` + `GET /blocks?full=true` API).
- **Monitor** section:
  - **Network** — all preset nodes probed in parallel (snapshot + mining phase),
    per-node cards with height/phase/peers/blk-min/uptime/version, a lockstep badge
    (`spread ≤ 2` blocks = healthy) and an unreachable/divergence banner. "Use" switches
    the wallet's node. Fleet nodes and custom/other endpoints render in separate grids.
  - **Explorer** — live chain view of the selected node: recent blocks auto-refresh (5 s)
    with fresh-block highlighting and age, click-through block detail (`GET /block/{id}`),
    and a 64-char id lookup that tries transaction → block → address.
  - **Pipeline** — per-node deep dive: phase, chain height, blocks/min, avg block
    interval, sync backlog, candidates, uptime, plus a toggleable raw `GET /stats`
    document (every field the node exposes).
  - **Logs & API** — live tail of the fleet node logs (`~/.hermes/testnet-fleet/logs`,
    allowlisted names only, seek-to-tail so 100+ MB files are fine) and a raw HTTP GET
    console against the selected node's API.
- **Fleet → Simulation** tab: controlled fleet lifecycle via the allowlisted scripts in
  `Scripts/testnet/` — start/restart (`fleet-launch.sh`), two-step-confirm stop
  (`fleet-stop.sh`), rebuild node binary (`fleet-build.sh`), and a typed-`WIPE` sequence
  (stop → `fleet-bootstrap.sh --wipe` → launch) that regenerates validators + genesis.
  Script output streams line-by-line into an in-app console. The fleet wallet password
  is read from `~/.hermes/testnet-fleet/.wallet-password` (chmod 600), never baked into
  the binary.
- **System → Settings** tab: build provenance (version/commit/branch/dirty, embedded at
  compile time), a git-driven updater (`Scripts/wallet-update.sh`: fetch + fast-forward
  pull only on a clean tree → node rebuild → wallet bundle rebuild → install to
  /Applications, with streamed output and an in-app Relaunch), and custom node endpoints
  persisted in `qanto/settings.json` (merged into the topbar selector + Network view).
- **Receive** tab: address copy, one-time airdrop claim (`claim_airdrop` IPC →
  `qanto_claimAirdrop` JSON-RPC), re-auth mnemonic export (30 s display).

## Run against the testnet fleet

Point the app at any running node (`Scripts/testnet/fleet-launch.sh`):

- node A: API 8181, gRPC 51051
- node B: API 8183, gRPC 51052
- node C: API 8185, gRPC 51053

**Fleet binary note**: the wallet's Tauri build writes its GUI executable to
`target/release/qanto` (shared workspace target dir, `mainBinaryName`), clobbering the
node binary at that path. The fleet scripts therefore launch `~/.hermes/testnet-fleet/bin/qanto-node`,
installed by `Scripts/testnet/fleet-build.sh` (builds + verifies + copies). Re-run
fleet-build.sh after every node source change — and after any wallet build, if you then
rebuild the node.

```sh
# dev
npm install && npm run tauri dev

# bundle (.app + .dmg)
npm run tauri build

# launch the bundled app against fleet node A
QANTO_RPC_ADDR=127.0.0.1:51051 QANTO_API_ADDR=127.0.0.1:8181 \
  target/release/bundle/macos/qanto.app/Contents/MacOS/qanto
```

Endpoints default to the single-node local testnet (`127.0.0.1:50051` gRPC,
`127.0.0.1:8081` API) and are overridable with `QANTO_RPC_ADDR` / `QANTO_API_ADDR`.

## First run as a user

1. App opens on the onboarding gate: set a password (8+ chars; letters, digits, special)
   → *Create wallet* → write down the 24-word phrase → verify 3 words → optionally claim
   the 100 QNTO testnet airdrop.
2. **Overview** shows Available/Pending/Total for the current address.
3. **Send** tab → recipient 64-hex address, amount in QNTO (9 decimals), password → live
   pending → confirmed → finalized through the gRPC stream.
4. **Miner** tab → watch the connected node produce blocks in real time.

## Tests

```sh
cargo test                      # keystore/identity/lifecycle/mining-payload/fleet-runner suite
QANTO_TEST_RPC_ADDR=127.0.0.1:51051 QANTO_TEST_API_ADDR=127.0.0.1:8181 \
  cargo test wallet_live_airdrop_send_history_e2e -- --ignored
QANTO_TEST_RPC_ADDR=127.0.0.1:51051 QANTO_TEST_API_ADDR=127.0.0.1:8181 \
  cargo test wallet_live_claim_airdrop_status -- --ignored
```
