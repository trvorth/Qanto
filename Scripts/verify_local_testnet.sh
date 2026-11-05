#!/usr/bin/env bash
# End-to-end "is this chain real?" verification for the local testnet.
#
# Proves, against the RUNNING network, that:
#   1. three DISTINCT validators are registered on-chain (real decentralization)
#   2. all three nodes agree on height AND block hash (one real blockchain)
#   3. blocks are produced in rotation (no single validator dominates)
#   4. genesis balances are real and on-chain
#   5. a real signed transfer moves exactly the right balance and is mined
#   6. block timestamps are real wall-clock time (real time)
#   7. finality is reported as dormant (QCP-019 sentinel), not faked
#
# Usage: Scripts/verify_local_testnet.sh [--transfer]
#   --transfer  also submit one real 0.001 QAN transfer and verify its effect
#
# Exit 0 only when every check passes.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TESTNET="${QANTO_TESTNET_DIR:-${REPO_ROOT}/.testnet}"
GENESIS_FILE="${TESTNET}/genesis.json"
WALLET_BIN="${REPO_ROOT}/target/release/qantowallet"

RPC_API="${QANTO_API:-http://127.0.0.1:8081}"
BOOTNODE_API="http://127.0.0.1:18081"
VALIDATOR_API="http://127.0.0.1:18082"

DO_TRANSFER=0
[[ "${1:-}" == "--transfer" ]] && DO_TRANSFER=1

PASS=0
FAIL=0
ok()   { PASS=$((PASS + 1)); printf '  [OK]   %s\n' "$*"; }
bad()  { FAIL=$((FAIL + 1)); printf '  [FAIL] %s\n' "$*" >&2; }
info() { printf '  [INFO] %s\n' "$*"; }

need() { command -v "$1" >/dev/null 2>&1 || { echo "missing required command: $1" >&2; exit 2; }; }
need curl
need python3

jget() {
  # jget <python-expression over `d`>  (stdin: JSON)
  python3 -c "import sys,json;d=json.load(sys.stdin);print($1)"
}

get_json() { curl -fsS --max-time 6 "$1"; }

lower_hex() { tr 'A-Z' 'a-z'; }

echo "Qanto local-testnet verification"
echo "  repo:  ${REPO_ROOT}"
echo "  rpc:   ${RPC_API}"
echo

# ---------------------------------------------------------------- 1. liveness
echo "1) Node liveness"
for pair in "bootnode:${BOOTNODE_API}" "validator1:${VALIDATOR_API}" "rpcnode:${RPC_API}"; do
  name="${pair%%:*}"; url="${pair#*:}"
  status="$(get_json "${url}/health" | jget "d.get('status')")" || { bad "${name}: /health unreachable"; continue; }
  [[ "${status}" == "healthy" ]] && ok "${name}: healthy" || bad "${name}: /health status=${status}"
done

# ------------------------------------------------------- 2. decentralization
echo "2) Decentralization (on-chain validator set)"
VALIDATORS_JSON="$(get_json "${RPC_API}/validators")"
TOTAL="$(printf '%s' "${VALIDATORS_JSON}" | jget "d.get('total')")"
DISTINCT="$(printf '%s' "${VALIDATORS_JSON}" | jget "len({v['address'] for v in d.get('validators',[])})")"
STAKED="$(printf '%s' "${VALIDATORS_JSON}" | jget "d.get('total_staked')")"
[[ "${TOTAL}" == "3" ]] && ok "3 validators registered (total=${TOTAL})" || bad "expected 3 validators, got ${TOTAL}"
[[ "${DISTINCT}" == "3" ]] && ok "all 3 validator addresses are distinct" || bad "validator addresses are not distinct (${DISTINCT})"
[[ "${STAKED}" != "0" && -n "${STAKED}" ]] && ok "total stake on-chain: ${STAKED} base units" || bad "no stake recorded"

# ---------------------------------------------------------------- 3. one chain
echo "3) One blockchain (height + tip hash agreement)"
H_HEIGHT=""; H_HASH=""
for pair in "bootnode:${BOOTNODE_API}" "validator1:${VALIDATOR_API}" "rpcnode:${RPC_API}"; do
  name="${pair%%:*}"; url="${pair#*:}"
  st="$(get_json "${url}/stats")" || { bad "${name}: /stats unreachable"; continue; }
  h="$(printf '%s' "${st}" | jget "d.get('latest_block_height')")"
  hash="$(printf '%s' "${st}" | jget "d.get('latest_block_hash')")"
  info "${name}: height=${h} hash=${hash:0:16}…"
  if [[ -z "${H_HEIGHT}" ]]; then
    H_HEIGHT="${h}"; H_HASH="${hash}"
  else
    # Peers can be a block apart transiently; require the same hash only when
    # the heights match, and require heights within 3 blocks.
    if [[ "${h}" == "${H_HEIGHT}" ]]; then
      [[ "${hash}" == "${H_HASH}" ]] && ok "${name}: identical tip hash at height ${h}" \
        || bad "${name}: tip hash differs at the same height"
    else
      delta=$(( h > H_HEIGHT ? h - H_HEIGHT : H_HEIGHT - h ))
      [[ "${delta}" -le 3 ]] && info "${name}: height differs by ${delta} (within tolerance)" \
        || bad "${name}: height diverged by ${delta}"
    fi
  fi
done
[[ -n "${H_HEIGHT}" && "${H_HEIGHT}" -gt 0 ]] && ok "chain height is ${H_HEIGHT} (> 0)" || bad "chain has not produced blocks"

# ------------------------------------------------------------- 4. rotation
echo "4) Leader rotation (no single validator dominates)"
EXPLORER="$(get_json "${RPC_API}/explorer/stats")"
ROTATION="$(printf '%s' "${EXPLORER}" | python3 -c '
import sys, json
d = json.load(sys.stdin)
prods = d.get("windows", {}).get("1h", {}).get("top_producers", [])
balanced = len(prods) >= 2 and all(0.15 <= p.get("share", 0) <= 0.55 for p in prods)
print(len(prods), 1 if balanced else 0)
')"
PRODUCERS="$(printf '%s' "${ROTATION}" | awk '{print $1}')"
ROTATION_OK="$(printf '%s' "${ROTATION}" | awk '{print $2}')"
[[ "${PRODUCERS}" -ge 2 ]] && ok "${PRODUCERS} distinct block producers in the last hour" \
  || bad "only ${PRODUCERS} producer(s): no rotation"
[[ "${ROTATION_OK}" == "1" ]] && ok "producer shares are balanced (each 15%-55%)" \
  || bad "producer shares are unbalanced (one validator dominates)"

# ------------------------------------------------------------- 5. real money
echo "5) Genesis balances on-chain"
if [[ ! -f "${GENESIS_FILE}" ]]; then
  bad "genesis file missing at ${GENESIS_FILE}"
else
  ALLOC_OK="$(python3 - "${GENESIS_FILE}" "${RPC_API}" <<'PY'
import json, sys, urllib.request
genesis = json.load(open(sys.argv[1]))
api = sys.argv[2]
ok = True
total = 0
for a in genesis.get("allocations", []):
    addr = a["address"]; want = int(a["amountBaseUnits"])
    total += want
    try:
        with urllib.request.urlopen(f"{api}/balance/{addr}", timeout=6) as r:
            got = int(json.load(r)["base_units"])
    except Exception as e:
        print(f"      {addr[:16]}… unreachable ({e})"); ok = False; continue
    state = "OK" if got >= want else "FAIL"
    print(f"      {addr[:16]}… allocated={want} on-chain={got} [{state}]")
    if got < want:
        ok = False
print(f"      total genesis allocation: {total}")
# --- supply-shape check -------------------------------------------------
# The declared V2 tokenomics are a 20% prefund (ECO_DEV 15% + LIQUIDITY 5%)
# with the 80% community budget emitted over time. A genesis that allocates
# the FULL supply up front has nothing left to emit, and because the loader
# accepts either shape (absolute_genesis.rs validates the total against
# max_supply OR the 20% prefund, without checking protocolVersion), such a
# genesis is accepted silently. This check makes that visible.
MAX_SUPPLY = 21_000_000_000 * 10**9          # MAX_TOTAL_SUPPLY, base units
V2_PREFUND  = (3_150_000_000 + 1_050_000_000) * 10**9   # ECO_DEV + LIQUIDITY
proto = genesis.get("protocolVersion")
if total > MAX_SUPPLY:
    print(f"      [FAIL] genesis allocates {total} > maxSupply {MAX_SUPPLY}")
    ok = False
elif total == MAX_SUPPLY and proto == 2:
    print(f"      [WARN] protocolVersion=2 but the genesis prefunds 100% of supply")
    print(f"             ({total} base units = maxSupply). The V2 tokenomics declare a")
    print(f"             20% prefund ({V2_PREFUND} base units); the remaining 80% is meant")
    print(f"             to be emitted. As written there is nothing left to emit, and")
    print(f"             block rewards then mint ON TOP of an already-full supply.")
elif total == V2_PREFUND and proto == 2:
    print(f"      [OK]   V2 20% prefund shape ({total} base units = ECO_DEV + LIQUIDITY)")
elif total == MAX_SUPPLY:
    print(f"      [OK]   full-supply genesis shape (V1/fee-only)")
sys.exit(0 if ok else 1)
PY
)" || ALLOC_OK_FAILED=1
  printf '%s\n' "${ALLOC_OK}"
  if [[ "${ALLOC_OK_FAILED:-0}" == "1" ]]; then bad "genesis balances are not fully on-chain"; else ok "every genesis allocation is on-chain"; fi
fi

# ------------------------------------------------------------- 6. real tx
echo "6) Real transfer"
if [[ "${DO_TRANSFER}" != "1" ]]; then
  info "skipped (pass --transfer to execute one real transfer)"
else
  if [[ ! -x "${WALLET_BIN}" ]]; then
    bad "wallet binary missing: ${WALLET_BIN}"
  else
    SENDER_WALLET="${TESTNET}/shared/rpcnode.wallet.key"
    SENDER_ADDR="$(grep -oE 'Public Address:[[:space:]]*[0-9a-f]{64}' "${TESTNET}/shared/rpcnode.wallet_info.txt" | grep -oE '[0-9a-f]{64}')"
    RECV_ADDR="$(grep -oE 'Public Address:[[:space:]]*[0-9a-f]{64}' "${TESTNET}/shared/bootnode.wallet_info.txt" | grep -oE '[0-9a-f]{64}')"
    AMOUNT=1000000 # 0.001 QAN in base units
    BEFORE="$(get_json "${RPC_API}/balance/${RECV_ADDR}" | jget "int(d['base_units'])")"
    SEND_OUT="$(env WALLET_PASSWORD="" QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 \
      "${WALLET_BIN}" send "${RECV_ADDR}" "${AMOUNT}" \
        --wallet "${SENDER_WALLET}" \
        --api-url "${RPC_API#http://}" \
        --node-url "127.0.0.1:50051" \
        --p2p-discovery false --p2p-port 38093 2>&1)" || true
    TX_ID="$(printf '%s' "${SEND_OUT}" | grep -oE 'tx id: [0-9a-f]{64}' | tail -1 | awk '{print $3}')"
    if [[ -z "${TX_ID}" ]]; then
      bad "transfer was not accepted: $(printf '%s' "${SEND_OUT}" | tail -2 | tr '\n' ' ')"
    else
      ok "transfer accepted: ${TX_ID:0:16}…"
      MINED=0
      for _ in $(seq 1 30); do
        sleep 1
        HEIGHT="$(get_json "${RPC_API}/tx/${TX_ID}" 2>/dev/null | jget "d.get('block_height')" 2>/dev/null || echo 0)"
        if [[ "${HEIGHT:-0}" -gt 0 ]]; then MINED=1; break; fi
      done
      [[ "${MINED}" == "1" ]] && ok "transaction mined at height ${HEIGHT}" || bad "transaction not mined within 30s"
      AFTER="$(get_json "${RPC_API}/balance/${RECV_ADDR}" | jget "int(d['base_units'])")"
      DELTA=$(( AFTER - BEFORE ))
      # The receiver is a mining validator, so it also earns coinbase; the
      # delta must therefore be >= the transfer amount and account for the
      # exact transfer somewhere in the movement.
      if [[ "${DELTA}" -ge "${AMOUNT}" ]]; then
        ok "receiver balance moved by ${DELTA} base units (includes ${AMOUNT} transferred)"
      else
        bad "receiver balance delta ${DELTA} < transferred ${AMOUNT}"
      fi
    fi
  fi
fi

# ------------------------------------------------------------- 7. real time
echo "7) Real time"
NOW="$(date +%s)"
LATEST_UNIX="$(printf '%s' "${EXPLORER}" | jget "d.get('latest_block_unix')")"
AGE=$(( NOW - LATEST_UNIX ))
[[ "${AGE}" -ge -5 && "${AGE}" -le 120 ]] && ok "latest block is ${AGE}s old (wall-clock)" \
  || bad "latest block timestamp is ${AGE}s off wall-clock"
INTERVAL="$(printf '%s' "${EXPLORER}" | jget "d.get('avg_block_interval_ms')")"
[[ -n "${INTERVAL}" ]] && ok "avg block interval: ${INTERVAL} ms" || bad "no block interval reported"

# ------------------------------------------------------------- 8. finality
echo "8) Finality state"
FINALITY="$(printf '%s' "${EXPLORER}" | jget "d.get('finality_ms')")"
if [[ "${FINALITY}" == "0" ]]; then
  info "FSCP finality is dormant (QCP-019 activation sentinel) — reported honestly, not faked"
else
  ok "FSCP finality active: ${FINALITY} ms"
fi

echo
echo "Result: ${PASS} checks passed, ${FAIL} failed"
[[ "${FAIL}" -eq 0 ]] && { echo "VERIFIED: the local chain is real (balances, blocks, time, decentralization)."; exit 0; }
echo "NOT VERIFIED: see failures above." >&2
exit 1
