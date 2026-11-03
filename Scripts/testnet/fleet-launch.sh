#!/usr/bin/env bash
# LEGACY (superseded): drives the old 3-validator fleet at ~/.hermes/testnet-fleet,
# which is no longer used. The local testnet now lives under .testnet/ and is
# driven by Scripts/testnet/local-testnet.sh (Scripts/run_local_testnet.sh owns
# node launch). Kept for reference only.
# Launch the 3-validator fleet. Two passes on a fresh fleet:
#   pass 1: launch with empty peer lists -> each node generates its libp2p
#           identity; we extract the peer ids from the logs
#   pass 2: rewrite configs with the real peer multiaddrs and restart
# Idempotent afterwards: existing configs keep their peer wiring.
# NOTE: plain POSIX-style arrays only — macOS ships bash 3.2 (no declare -A).
set -o pipefail

FLEET="${FLEET_DIR:-$HOME/.hermes/testnet-fleet}"
REPO="${QANTO_REPO:-$(cd "$(dirname "$0")/../.." && pwd)}"
# Launch the verified node copy, never target/release/qanto directly: the
# desktop wallet build rewrites that path with its own GUI binary.
BIN="${QANTO_NODE_BIN:-$FLEET/bin/qanto-node}"
if [ ! -x "$BIN" ]; then
  echo "node binary missing: $BIN" >&2
  echo "build and install it with: $REPO/Scripts/testnet/fleet-build.sh" >&2
  exit 1
fi
GENESIS="$FLEET/genesis.json"
MANIFEST="$(head -1 "$FLEET/manifest.hash")"
HMAC_DEFAULT="0000000000000000000000000000000000000000000000000000000000000001"
mkdir -p "$FLEET/logs"

node_field() { # node dir, regex
  # The bootstrap produces per-node wallet_info.txt; legacy fleets used
  # validator.txt. Prefer wallet_info.txt when present.
  if [ -f "$FLEET/$1/wallet_info.txt" ]; then
    grep -oE "$2" "$FLEET/$1/wallet_info.txt" 2>/dev/null | tail -1 | awk -F': ' '{print $NF}'
  else
    grep -oE "$2" "$FLEET/$1/validator.txt" 2>/dev/null | tail -1 | awk -F': ' '{print $NF}'
  fi
}

make_cfg() { # node api p2p grpc peers
  python3 "$REPO/scripts/testnet/make_config.py" \
    --template "$FLEET/default-config.toml" \
    --validator-id "$(node_field "$1" 'Validator Id \(chain 1234\): [0-9a-f]+')" \
    --manifest "$MANIFEST" \
    --api "$2" --p2p "$3" --grpc "$4" \
    --peers "$5" \
    --out "$FLEET/$1/config.toml"
}

launch_node() { # node
  (cd "$FLEET/$1" && WALLET_PASSWORD="${WALLET_PASSWORD:?}" \
    QANTO_GENESIS_FILE="$FLEET/$1/config/genesis.json" \
    HMAC_SECRET="${HMAC_SECRET:-$HMAC_DEFAULT}" \
    nohup "$BIN" -c config.toml start >> "$FLEET/logs/$1.out" 2>&1 &)
}

stop_fleet() {
  pkill -f "testnet-fleet/bin/qanto-node" 2>/dev/null   # current fleet binary
  pkill -f "target/release/qanto" 2>/dev/null          # legacy path (pre fleet-build.sh)
  sleep 3
}

# ---- pass 1: ensure configs + genesis copies (empty peers) -------------------
for pair in "nodeA 8181 31303 51051" "nodeB 8183 31304 51052" "nodeC 8185 31305 51053"; do
  set -- $pair
  n="$1"; d="$FLEET/$n"
  mkdir -p "$d/config" "$d/logs"
  [ -f "$d/config/genesis.json" ] || cp "$GENESIS" "$d/config/genesis.json"
  if [ ! -f "$d/config.toml" ]; then
    make_cfg "$n" "$2" "$3" "$4" ""
  fi
done

stop_fleet
launch_node nodeA; sleep 2
launch_node nodeB; sleep 2
launch_node nodeC
echo "pass-1 launch done; waiting for identity generation..."
sleep 20

pid_of() {
  # The node logs .out via append across relaunches, so the FIRST 12D3KooW
  # in the file is stale (a prior run's peer id). The current identity is
  # the LAST "Node Local P2P Peer ID" line this run printed.
  grep -oE 'Node Local P2P Peer ID: 12D3KooW[A-Za-z0-9]+' "$FLEET/logs/$1.out" 2>/dev/null | tail -1
}
PID_A=$(pid_of nodeA); PID_B=$(pid_of nodeB); PID_C=$(pid_of nodeC)
echo "peer ids: A=${PID_A:-MISSING} B=${PID_B:-MISSING} C=${PID_C:-MISSING}"

if [ -n "$PID_A" ] && [ -n "$PID_B" ] && [ -n "$PID_C" ]; then
  echo "pass 2: wiring peers into configs and restarting"
  make_cfg nodeA 8181 31303 51051 "/ip4/127.0.0.1/tcp/31304/ws/p2p/${PID_B#*: },/ip4/127.0.0.1/tcp/31305/ws/p2p/${PID_C#*: }"
  make_cfg nodeB 8183 31304 51052 "/ip4/127.0.0.1/tcp/31303/ws/p2p/${PID_A#*: },/ip4/127.0.0.1/tcp/31305/ws/p2p/${PID_C#*: }"
  make_cfg nodeC 8185 31305 51053 "/ip4/127.0.0.1/tcp/31303/ws/p2p/${PID_A#*: },/ip4/127.0.0.1/tcp/31304/ws/p2p/${PID_B#*: }"
  stop_fleet
  launch_node nodeA; sleep 2
  launch_node nodeB; sleep 2
  launch_node nodeC
  echo "pass-2 launch done (peer-wired)"
else
  echo "WARNING: some peer ids missing; fleet left on pass-1 configs" >&2
fi
