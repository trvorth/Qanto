#!/usr/bin/env bash
# LEGACY (superseded): watches the old 3-validator fleet at
# ~/.hermes/testnet-fleet, which is no longer used. Kept for reference only.
# Fleet wedge watchdog (stability-run instrumentation).
#
# WHY: the 2026-10-17 halt ran 2.5 HOURS unnoticed — all three nodes reported
# /health healthy while production was zero. The stability run needs an
# independent liveness signal: chain HEIGHT must advance.
#
# Behavior: sample the three nodes' /blocks totals every 60s. If ALL three
# are unchanged for STALL_MINUTES consecutive samples, print WEDGE_ALERT plus
# a diagnostic snapshot (fork-choice tail, parked/parked-TTL lines) to the
# watchdog log. It NEVER restarts anything: restarts are operator actions
# and belong in the stability ledger, not in a script.
#
# Usage: fleet-watchdog.sh [stall_minutes]   (default 5)
set -uo pipefail

FLEET="${FLEET_DIR:-$HOME/.hermes/testnet-fleet}"
STALL_MINUTES="${1:-5}"
LOG="$FLEET/logs/watchdog.log"

height() {
  curl -sS -m 5 "http://127.0.0.1:$1/blocks?limit=1&offset=0" 2>/dev/null \
    | python3 -c "import json,sys; print(json.load(sys.stdin).get('total',0))" 2>/dev/null \
    || echo 0
}

last_A=$(height 8181); last_B=$(height 8183); last_C=$(height 8185)
stalled=0
echo "$(date -u +%FT%TZ) watchdog started (stall threshold: ${STALL_MINUTES}m, first sample A=$last_A B=$last_B C=$last_C)" >> "$LOG"

while true; do
  sleep 60
  A=$(height 8181); B=$(height 8183); C=$(height 8185)
  if [ "$A" = "$last_A" ] && [ "$B" = "$last_B" ] && [ "$C" = "$last_C" ]; then
    stalled=$((stalled + 1))
  else
    stalled=0
  fi
  echo "$(date -u +%FT%TZ) sample A=$A B=$B C=$C (stalled=${stalled}m)" >> "$LOG"
  if [ "$stalled" -ge "$STALL_MINUTES" ]; then
    echo "WEDGE_ALERT: chain height frozen ${stalled}m (A=$A B=$B C=$C) at $(date -u +%FT%TZ)"
    {
      echo "=== WEDGE_ALERT $(date -u +%FT%TZ): frozen ${stalled}m at A=$A B=$B C=$C"
      for n in nodeA nodeB nodeC; do
        echo "--- $n fork-choice tail:"
        grep -E "FORK_CHOICE|REORG|PARKED_TTL|Pending-parents" "$FLEET/logs/$n.out" 2>/dev/null | tail -5
      done
    } >> "$LOG"
    # Reset the tracker so the alert fires once per wedge, not every minute.
    last_A="$A"; last_B="$B"; last_C="$C"; stalled=0
  else
    last_A="$A"; last_B="$B"; last_C="$C"
  fi
done
