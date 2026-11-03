#!/usr/bin/env bash
# LEGACY (superseded): bootstraps the old 3-validator fleet at
# ~/.hermes/testnet-fleet, which is no longer used. The local testnet now lives
# under .testnet/ and is driven by Scripts/testnet/local-testnet.sh. Kept for
# reference only.
# Qanto 3-validator release testnet fleet bootstrap (durable home).
#
# WHY DURABLE: the previous fleet lived under ~/.hermes/cache/scratch and a
# cleanup pass deleted it mid-session (scripts, configs, logs, chain data —
# everything). This script rebuilds the whole fleet from the binaries via the
# product's own first-run path, so any future loss is one command away.
#
# Usage: scripts/testnet/fleet-bootstrap.sh [--wipe]
#   default: keep existing wallets/genesis if present (idempotent)
#   --wipe:  remove all node state first (fresh chain)
#
# Topology (matches the historical release fleet):
#   node A: API 8181  P2P 31303  gRPC 51051
#   node B: API 8183  P2P 31304  gRPC 51052
#   node C: API 8185  P2P 31305  gRPC 51053
#
# Env: WALLET_PASSWORD (required by wallet ops), HMAC_SECRET (generated per
# node if absent, stored beside the config).
set -euo pipefail

FLEET="${FLEET_DIR:-$HOME/.hermes/testnet-fleet}"
REPO="${QANTO_REPO:-$(cd "$(dirname "$0")/../.." && pwd)}"
# Verified node copy — see fleet-build.sh for why target/release/qanto is not
# safe to launch directly (the wallet build rewrites it).
BIN="${QANTO_NODE_BIN:-$FLEET/bin/qanto-node}"
WALLET_BIN="$REPO/target/release/qantowallet"
GENESIS_BIN="$REPO/target/release/genesis_manifest"

if [ ! -x "$BIN" ]; then echo "node binary missing: $BIN (run Scripts/testnet/fleet-build.sh)" >&2; exit 1; fi
if [ -z "${WALLET_PASSWORD:-}" ]; then echo "WALLET_PASSWORD env required" >&2; exit 1; fi

WIPE=0
[ "${1:-}" = "--wipe" ] && WIPE=1

mkdir -p "$FLEET"/{nodeA,nodeB,nodeC,logs}

if [ "$WIPE" = "1" ]; then
  for n in nodeA nodeB nodeC; do
    rm -rf "$FLEET/$n/data" "$FLEET/$n/db" "$FLEET/$n/wallet" "$FLEET/$n/config" "$FLEET/$n"/*.key "$FLEET/$n"/wallet_info* 2>/dev/null || true
  done
  rm -f "$FLEET/genesis.json" "$FLEET/manifest.hash" 2>/dev/null || true
  echo "wiped node state"
fi

# Plain parallel arrays only — macOS ships bash 3.2 (no declare -A), same
# discipline fleet-launch.sh documents for the launch script.
API_PORTS="nodeA:8181 nodeB:8183 nodeC:8185"
P2P_PORTS="nodeA:31303 nodeB:31304 nodeC:31305"
GRPC_PORTS="nodeA:51051 nodeB:51052 nodeC:51053"

api_port_of() { echo "$API_PORTS" | tr ' ' '\n' | grep "^$1:" | cut -d: -f2; }
p2p_port_of() { echo "$P2P_PORTS" | tr ' ' '\n' | grep "^$1:" | cut -d: -f2; }
grpc_port_of() { echo "$GRPC_PORTS" | tr ' ' '\n' | grep "^$1:" | cut -d: -f2; }

# ---- Step 1: wallets (idempotent) -------------------------------------------
for n in nodeA nodeB nodeC; do
  d="$FLEET/$n"
  if [ ! -f "$d/wallet.key" ]; then
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$BIN" generate-wallet -o wallet.key) \
      && echo "$n: wallet generated"
  fi
  if [ ! -f "$d/wallet_info.txt" ]; then
    # --validator: build_genesis.py needs the ML-DSA-65 "Validator Public Key"
    # and chain-scoped "Validator Id" alongside the public address.
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$WALLET_BIN" show -o wallet_info.txt \
      -w wallet.key --keys --validator) 2>/dev/null || \
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$WALLET_BIN" show -w wallet.key --keys --validator > wallet_info.txt) \
      && echo "$n: wallet info captured"
  fi
done

# ---- Step 2: shared multi-validator genesis (once, from all three wallets) --
if [ ! -f "$FLEET/genesis.json" ]; then
  python3 "$REPO/scripts/testnet/build_genesis.py" \
    --infos "$FLEET/nodeA/wallet_info.txt" "$FLEET/nodeB/wallet_info.txt" "$FLEET/nodeC/wallet_info.txt" \
    --out "$FLEET/genesis.json"
  echo "genesis.json built"
fi

# Manifest hash pinned into every config.
EXPECTED_MANIFEST=$("$GENESIS_BIN" "$FLEET/genesis.json" 2>/dev/null | grep -oE '[0-9a-f]{64}' | head -1)
if [ -f "$FLEET/manifest.hash" ] && [ "$(head -1 "$FLEET/manifest.hash")" != "$EXPECTED_MANIFEST" ]; then
  # Stale manifest pinned to a different (e.g. wiped) genesis — rebuild.
  echo "manifest.hash mismatch: rebuilding stale manifest"
  rm -f "$FLEET/manifest.hash"
fi
if [ ! -f "$FLEET/manifest.hash" ]; then
  # genesis_manifest prints a labeled line; config wants the bare hex hash.
  "$GENESIS_BIN" "$FLEET/genesis.json" 2>/dev/null | grep -oE '[0-9a-f]{64}' | head -1 > "$FLEET/manifest.hash"
  echo "manifest hash: $(cat "$FLEET/manifest.hash" | head -1)"
fi

# ---- Step 3: per-node configs -----------------------------------------------
for n in nodeA nodeB nodeC; do
  d="$FLEET/$n"
  if [ ! -f "$d/config.toml" ]; then
    if [ -z "${HMAC_SECRET:-}" ]; then
      HMAC_SECRET="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
    fi
    python3 "$REPO/scripts/testnet/make_config.py" \
    --template "$FLEET/default-config.toml" \
    --manifest "$(cat "$FLEET/manifest.hash" | head -1)" \
    --validator-id "$(grep 'Validator Id (chain 1234):' "$d/wallet_info.txt" | awk -F': ' '{print $NF}')" \
    --api "$(api_port_of "$n")" --p2p "$(p2p_port_of "$n")" --grpc "$(grpc_port_of "$n")" \
      --peers "nodeB=$(p2p_port_of nodeB),nodeC=$(p2p_port_of nodeC)" \
      --out "$d/config.toml"
    echo "$n: config written"
  fi
done

echo "bootstrap complete: $FLEET"
echo "launch with: scripts/testnet/fleet-launch.sh"
