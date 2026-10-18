#!/usr/bin/env bash
# One-shot wedge check (cron-driven, survives everything).
# Compares the three chain heights against the LAST sample; if all three
# are unchanged, the chain is frozen -> WEDGE_ALERT + diagnostics.
# Never restarts anything (restarts are operator actions, ledger-recorded).
set -uo pipefail
FLEET="${FLEET_DIR:-$HOME/.hermes/testnet-fleet}"
STATE="$FLEET/logs/watchdog-state.txt"
LOG="$FLEET/logs/watchdog.log"

height() {
  curl -sS -m 5 "http://127.0.0.1:$1/blocks?limit=1&offset=0" 2>/dev/null \
    | python3 -c "import json,sys; print(json.load(sys.stdin).get('total',0))" 2>/dev/null \
    || echo 0
}

A=$(height 8181); B=$(height 8183); C=$(height 8185)
NOW=$(date -u +%FT%TZ)
if [ -f "$STATE" ]; then
  read -r la lb lc < "$STATE"
  if [ "$A" = "$la" ] && [ "$B" = "$lb" ] && [ "$C" = "$lc" ]; then
    echo "WEDGE_ALERT: heights frozen across two checks (A=$A B=$B C=$C) at $NOW"
    {
      echo "=== WEDGE_ALERT $NOW: frozen across checks at A=$A B=$B C=$C"
      for n in nodeA nodeB nodeC; do
        echo "--- $n tail:"
        grep -E "FORK_CHOICE|REORG|PARKED_TTL|Pending-parents|STATE_UPDATED" \
          "$FLEET/logs/$n.out" 2>/dev/null | tail -5
      done
    } >> "$LOG"
  fi
fi
echo "$A $B $C" > "$STATE"
echo "$NOW sample A=$A B=$B C=$C (one-shot)" >> "$LOG"
