#!/usr/bin/env bash
# Stop the 3-validator fleet. Mirrors fleet-launch.sh's stop_fleet() exactly:
# kill the verified fleet binary and the legacy target/release/qanto path the
# wallet build overwrites.
set -o pipefail

pkill -f "testnet-fleet/bin/qanto-node" 2>/dev/null
LEGACY=0
pkill -f "target/release/qanto" 2>/dev/null && LEGACY=1
sleep 3

REMAINING=$(pgrep -f "testnet-fleet/bin/qanto-node" | wc -l | tr -d ' ')
echo "fleet stop complete (legacy-pattern processes also targeted: $LEGACY); remaining node processes: $REMAINING"
if [ "$REMAINING" != "0" ]; then
  echo "WARNING: $REMAINING node process(es) still running" >&2
  exit 1
fi
