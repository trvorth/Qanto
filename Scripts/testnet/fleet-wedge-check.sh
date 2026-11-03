#!/usr/bin/env bash
# One-shot wedge check (cron-driven, survives everything).
#
# Compares the local testnet's three node heights against the LAST sample; if
# all three are unchanged, the chain is frozen -> WEDGE_ALERT + diagnostics.
# Never restarts anything (restarts are operator actions, ledger-recorded).
#
# Topology (Scripts/run_local_testnet.sh): bootnode (18081), validator1
# (18082), rpcnode (8081). Node logs live under <repo>/logs/testnet/*.log.
set -uo pipefail

REPO="${QANTO_REPO:-/Users/cps/qanto}"
FLEET="${FLEET_DIR:-$REPO}"
LOGS="$FLEET/logs/testnet"
STATE="$LOGS/watchdog-state.txt"
LOG="$LOGS/watchdog.log"

height() {
  curl -sS -m 5 "http://127.0.0.1:$1/blocks?limit=1&offset=0" 2>/dev/null \
    | python3 -c "import json,sys; print(json.load(sys.stdin).get('total',0))" 2>/dev/null \
    || echo 0
}

A=$(height 18081); B=$(height 18082); C=$(height 8081)
NOW=$(date -u +%FT%TZ)
if [ -f "$STATE" ]; then
  read -r la lb lc < "$STATE"
  if [ "$A" = "$la" ] && [ "$B" = "$lb" ] && [ "$C" = "$lc" ]; then
    echo "WEDGE_ALERT: heights frozen across two checks (A=$A B=$B C=$C) at $NOW"
    {
      echo "=== WEDGE_ALERT $NOW: frozen across checks at A=$A B=$B C=$C"
      for n in bootnode validator1 rpcnode; do
        echo "--- $n tail:"
        grep -E "FORK_CHOICE|REORG|PARKED_TTL|Pending-parents|STATE_UPDATED" \
          "$LOGS/$n.log" 2>/dev/null | tail -5
      done
    } >> "$LOG"
  fi
fi
echo "$A $B $C" > "$STATE"
echo "$NOW sample A=$A B=$B C=$C (one-shot)" >> "$LOG"
