#!/usr/bin/env bash
# Canonical lifecycle driver for the LOCAL testnet (state under .testnet/).
#
# Used by the desktop app's Fleet → Simulation tab and by operators. It wraps
# Scripts/run_local_testnet.sh, which owns node launch, so both paths share ONE
# implementation (no duplicated launch logic).
#
# Actions:
#   start    resume the testnet from existing state (chain PRESERVED); falls
#            back to a fresh boot when no complete state exists
#   stop     stop all three nodes
#   status   per-node state + the health check
#   verify   prove the running chain is real (validators, lockstep, rotation,
#            balances, mined transfer, timestamps); `verify --transfer` sends one
#   rebuild  rebuild the node binary and install the verified copy that a
#            wallet build cannot clobber (.testnet/bin/qanto-node)
#   wipe     DESTRUCTIVE reset -> fresh boot (regenerates wallet + V2 genesis,
#            wipes chain state). Requires the literal --wipe argument.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
RUNNER="$REPO/Scripts/run_local_testnet.sh"
TESTNET="${QANTO_TESTNET_DIR:-$REPO/.testnet}"

ACTION="${1:-start}"
shift || true

case "$ACTION" in
  start|resume)
    exec "$RUNNER" resume
    ;;
  stop)
    exec "$RUNNER" stop
    ;;
  status)
    exec "$RUNNER" status
    ;;
  verify)
    # End-to-end "is this chain real?" proof against the running network.
    # Extra args pass through, e.g. `verify --transfer`.
    exec "$REPO/Scripts/verify_local_testnet.sh" "$@"
    ;;
  rebuild)
    echo "== rebuilding node binary (verified copy at ${TESTNET}/bin/qanto-node)"
    FLEET_DIR="$TESTNET" bash "$REPO/Scripts/testnet/fleet-build.sh"
    ;;
  wipe)
    if [[ "${1:-}" != "--wipe" ]]; then
      echo "refusing: 'wipe' destroys all chain state; pass --wipe to confirm" >&2
      exit 2
    fi
    echo "== fresh boot (run_local_testnet.sh regenerates wallet + genesis and wipes chain state)"
    exec "$RUNNER" start
    ;;
  *)
    echo "unknown action: ${ACTION} (expected start|stop|status|rebuild|wipe)" >&2
    exit 1
    ;;
esac
