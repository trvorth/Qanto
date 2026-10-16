#!/usr/bin/env bash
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
BIN="$REPO/target/release/qanto"
WALLET_BIN="$REPO/target/release/qantowallet"
GENESIS_BIN="$REPO/target/release/genesis_manifest"

if [ ! -x "$BIN" ]; then echo "release binary missing: $BIN (cargo build --release --bins)" >&2; exit 1; fi
if [ -z "${WALLET_PASSWORD:-}" ]; then echo "WALLET_PASSWORD env required" >&2; exit 1; fi

WIPE=0
[ "${1:-}" = "--wipe" ] && WIPE=1

mkdir -p "$FLEET"/{nodeA,nodeB,nodeC,logs}

if [ "$WIPE" = "1" ]; then
  for n in nodeA nodeB nodeC; do
    rm -rf "$FLEET/$n/data" "$FLEET/$n/db" "$FLEET/$n/wallet" "$FLEET/$n/config" "$FLEET/$n"/*.key "$FLEET/$n"/wallet_info* 2>/dev/null || true
  done
  rm -f "$FLEET/genesis.json" 2>/dev/null || true
  echo "wiped node state"
fi

declare -A API_PORT=( [nodeA]=8181 [nodeB]=8183 [nodeC]=8185 )
declare -A P2P_PORT=( [nodeA]=31303 [nodeB]=31304 [nodeC]=31305 )
declare -A GRPC_PORT=( [nodeA]=51051 [nodeB]=51052 [nodeC]=51053 )

# ---- Step 1: wallets (idempotent) -------------------------------------------
for n in nodeA nodeB nodeC; do
  d="$FLEET/$n"
  if [ ! -f "$d/wallet.key" ]; then
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$BIN" generate-wallet -o wallet.key) \
      && echo "$n: wallet generated"
  fi
  if [ ! -f "$d/wallet_info.txt" ]; then
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$WALLET_BIN" show -o wallet_info.txt \
      -w wallet.key --keys) 2>/dev/null || \
    (cd "$d" && WALLET_PASSWORD="$WALLET_PASSWORD" "$WALLET_BIN" show -w wallet.key --keys > wallet_info.txt) \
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
if [ ! -f "$FLEET/manifest.hash" ]; then
  "$GENESIS_BIN" "$FLEET/genesis.json" > "$FLEET/manifest.hash" 2>/dev/null \
    || "$GENESIS_BIN" "$FLEET/genesis.json" | grep -oE '[0-9a-f]{64}' | head -1 > "$FLEET/manifest.hash"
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
      --genesis "$FLEET/genesis.json" \
      --manifest "$(cat "$FLEET/manifest.hash" | head -1)" \
      --api "${API_PORT[$n]}" --p2p "${P2P_PORT[$n]}" --grpc "${GRPC_PORT[$n]}" \
      --peers "nodeB=${P2P_PORT[nodeB]},nodeC=${P2P_PORT[nodeC]}" \
      --out "$d/config.toml"
    echo "$n: config written"
  fi
done

echo "bootstrap complete: $FLEET"
echo "launch with: scripts/testnet/fleet-launch.sh"
