#!/bin/bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TESTNET_ROOT="${REPO_ROOT}/.testnet"
CONFIG_ROOT="${TESTNET_ROOT}/config"
DATA_ROOT="${TESTNET_ROOT}/data"
LOG_ROOT="${REPO_ROOT}/logs/testnet"
PID_ROOT="${TESTNET_ROOT}/pids"
SHARED_ROOT="${TESTNET_ROOT}/shared"
# Generated per-run under .testnet so the tracked config/genesis.json is never
# mutated by a local testnet run.
GENESIS_FILE="${TESTNET_ROOT}/genesis.json"
# Launch the VERIFIED install-time copy of the node binary, never
# target/release/qanto directly: the desktop wallet's Tauri build writes its own
# GUI executable to that shared path (mainBinaryName), clobbering the node.
# The copy is installed by Scripts/testnet/fleet-build.sh (see ensure_binary).
NODE_BIN_DEST="${TESTNET_ROOT}/bin/qanto-node"
QANTO_BIN="${QANTO_NODE_BIN:-${NODE_BIN_DEST}}"
WALLET_BIN="${REPO_ROOT}/target/release/qantowallet"
GENESIS_MANIFEST_BIN="${REPO_ROOT}/target/release/genesis_manifest"
GENESIS_MANIFEST_HASH=""
HMAC_SECRET_FILE="${TESTNET_ROOT}/hmac.secret"
HEALTH_SCRIPT="${REPO_ROOT}/Scripts/check_local_testnet_health.sh"
GENESIS_VALIDATOR_FILE="${SHARED_ROOT}/genesis_validator.txt"

ACTION="${1:-start}"
PREFUND_ADDRESS="${QANTO_TESTNET_PREFUND_ADDRESS:-}"

BOOTNODE_NAME="bootnode"
VALIDATOR_NAME="validator1"
RPC_NAME="rpcnode"

BOOTNODE_P2P_PORT=30303
BOOTNODE_API_PORT=18081
BOOTNODE_RPC_PORT=15051

VALIDATOR_P2P_PORT=30304
VALIDATOR_API_PORT=18082
VALIDATOR_RPC_PORT=15052

RPCNODE_P2P_PORT=30305
RPCNODE_API_PORT=8081
RPCNODE_RPC_PORT=50051

DEFAULT_PREFUND_ADDRESS="ae527b01ffcb3baae0106fbb954acd184e02cb379a3319ff66d3cdfb4a63f9d3"
MAX_SUPPLY_QNTO="21000000000"
SMALLEST_UNITS_PER_QANTO="1000000000"
MAX_SUPPLY_BASE_UNITS="21000000000000000000"
# Must match Scripts/testnet/build_genesis.py (which hardcodes the canonical
# local network id) and every node config.
NETWORK_ID="qanto-local-testnet"
CHAIN_ID="1234"

mkdir -p "${CONFIG_ROOT}" "${DATA_ROOT}" "${LOG_ROOT}" "${PID_ROOT}" "${SHARED_ROOT}"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Missing required command: $1" >&2
    exit 1
  fi
}

validate_hex_address() {
  local address="$1"
  if [[ ! "${address}" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "Invalid 64-byte hex address: ${address}" >&2
    exit 1
  fi
}

config_path_for() {
  echo "${CONFIG_ROOT}/$1.toml"
}

pid_path_for() {
  echo "${PID_ROOT}/$1.pid"
}

log_path_for() {
  echo "${LOG_ROOT}/$1.log"
}

# One wallet per NODE: real decentralization means three distinct validator
# identities (leader rotation across them), not three processes sharing a key.
wallet_path_for() {
  echo "${SHARED_ROOT}/$1.wallet.key"
}

wallet_info_path_for() {
  echo "${SHARED_ROOT}/$1.wallet_info.txt"
}

peer_cache_path_for() {
  echo "${DATA_ROOT}/$1/peer_cache.json"
}

identity_path_for() {
  echo "${DATA_ROOT}/$1/p2p_identity.key"
}

data_dir_for() {
  echo "${DATA_ROOT}/$1"
}

db_path_for() {
  echo "$(data_dir_for "$1")/qanto.db"
}

runtime_env_path() {
  echo "${TESTNET_ROOT}/runtime.env"
}

write_runtime_env() {
  local bootnode_multiaddr="$1"
  local validator_multiaddr="$2"
  local genesis_validator="$3"

  cat > "$(runtime_env_path)" <<EOF
BOOTNODE_URL=http://127.0.0.1:${BOOTNODE_API_PORT}
VALIDATOR_URL=http://127.0.0.1:${VALIDATOR_API_PORT}
RPC_URL=http://127.0.0.1:${RPCNODE_API_PORT}
BOOTNODE_MULTIADDR=${bootnode_multiaddr}
VALIDATOR_MULTIADDR=${validator_multiaddr}
GENESIS_VALIDATOR=${genesis_validator}
PREFUND_ADDRESS=${PREFUND_ADDRESS}
GENESIS_FILE=${GENESIS_FILE}
EOF
}

seed_genesis_validator() {
  if [[ -f "${GENESIS_VALIDATOR_FILE}" ]]; then
    cat "${GENESIS_VALIDATOR_FILE}"
  else
    echo "${DEFAULT_PREFUND_ADDRESS}"
  fi
}

stop_existing_node() {
  local node_name="$1"
  local pid_file
  pid_file="$(pid_path_for "${node_name}")"
  if [[ -f "${pid_file}" ]]; then
    local pid
    pid="$(cat "${pid_file}")"
    if kill -0 "${pid}" >/dev/null 2>&1; then
      echo "Stopping ${node_name} (pid ${pid})"
      kill "${pid}" >/dev/null 2>&1 || true
      local waited=0
      while kill -0 "${pid}" >/dev/null 2>&1; do
        sleep 1
        waited=$((waited + 1))
        if (( waited >= 20 )); then
          echo "Force stopping ${node_name} (pid ${pid})"
          kill -9 "${pid}" >/dev/null 2>&1 || true
          break
        fi
      done
    fi
    rm -f "${pid_file}"
  fi
}

stop_cluster() {
  stop_existing_node "${RPC_NAME}"
  stop_existing_node "${VALIDATOR_NAME}"
  stop_existing_node "${BOOTNODE_NAME}"
}

extract_toml_string() {
  local key="$1"
  local file="$2"
  grep "^${key} = " "${file}" | tail -1 | sed -E 's/^[^"]*"([^"]+)".*$/\1/'
}

write_genesis_file() {
  # Multi-validator V2 genesis from the three distinct wallets. The shared
  # generator splits the sealed 21B supply evenly, sorts allocations by
  # address (loader requirement), and pins every validator through
  # `additionalValidators`, so leader rotation spans all three identities.
  python3 "${REPO_ROOT}/Scripts/testnet/build_genesis.py" \
    --infos "$(wallet_info_path_for "${BOOTNODE_NAME}")" \
            "$(wallet_info_path_for "${VALIDATOR_NAME}")" \
            "$(wallet_info_path_for "${RPC_NAME}")" \
    --out "${GENESIS_FILE}" \
    --chain-id "${CHAIN_ID}"
}

# The P2P layer is fail-closed without a non-default HMAC secret. Generate one
# per testnet (0600) and share it across the nodes, or reuse HMAC_SECRET from
# the environment.
load_or_create_hmac_secret() {
  require_cmd python3
  if [[ -n "${HMAC_SECRET:-}" ]]; then
    export HMAC_SECRET
    return
  fi
  if [[ -s "${HMAC_SECRET_FILE}" ]]; then
    HMAC_SECRET="$(cat "${HMAC_SECRET_FILE}")"
  else
    HMAC_SECRET="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
    (umask 077 && printf '%s' "${HMAC_SECRET}" > "${HMAC_SECRET_FILE}")
  fi
  export HMAC_SECRET
}

# Create the shared validator wallet before any node starts, so the node's
# first-run genesis bootstrap never fires (a per-node bootstrap would write a
# node-specific genesis instead of the shared testnet document).
generate_wallet() {
  local wallet_file="$1"
  mkdir -p "$(dirname "${wallet_file}")"
  env \
    WALLET_PASSWORD="${WALLET_PASSWORD:-}" \
    QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 \
    "${WALLET_BIN}" generate \
      --output "${wallet_file}" \
      --p2p-discovery false \
      --p2p-port 38081 >/dev/null
  if [[ ! -f "${wallet_file}" ]]; then
    echo "Failed to generate wallet at ${wallet_file}" >&2
    exit 1
  fi
}

# Capture each node's full validator identity (public address, 1952-byte
# ML-DSA public key, chain-scoped validator id) into a wallet_info file — the
# exact format `build_genesis.py` consumes.
capture_wallet_info() {
  local node_name="$1"
  local wallet_file="$2"
  local info_file
  info_file="$(wallet_info_path_for "${node_name}")"
  env \
    WALLET_PASSWORD="${WALLET_PASSWORD:-}" \
    QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 \
    "${WALLET_BIN}" show \
      --wallet "${wallet_file}" \
      --validator \
      --validator-chain-id "${CHAIN_ID}" \
      --p2p-discovery false \
      --p2p-port 38082 > "${info_file}" 2>/dev/null
  if ! grep -qE 'Validator Id \(chain [0-9]+\): [0-9a-f]{64}' "${info_file}"; then
    echo "Failed to capture the validator identity for ${node_name}" >&2
    exit 1
  fi
}

validator_id_from_info() {
  local node_name="$1"
  grep -oE 'Validator Id \(chain [0-9]+\): [0-9a-f]+' "$(wallet_info_path_for "${node_name}")" \
    | tail -1 | sed -E 's/.*: //'
}

# Node startup rejects an unpinned genesis manifest; compute the canonical
# commitment with the offline tool and pin it into every node config.
compute_manifest_hash() {
  local out
  out="$("${GENESIS_MANIFEST_BIN}" "${GENESIS_FILE}")" || {
    echo "Genesis manifest computation failed for ${GENESIS_FILE}" >&2
    exit 1
  }
  GENESIS_MANIFEST_HASH="$(printf '%s\n' "${out}" | sed -n 's/^genesis_manifest_hash=//p' | tail -1)"
  if [[ -z "${GENESIS_MANIFEST_HASH}" ]]; then
    echo "Genesis manifest tool did not print a hash" >&2
    exit 1
  fi
}

write_node_config() {
  local node_name="$1"
  local api_port="$2"
  local rpc_port="$3"
  local p2p_port="$4"
  local mining_enabled="$5"
  local genesis_validator="$6"
  local peers_csv="$7"

  local config_file
  config_file="$(config_path_for "${node_name}")"
  local data_dir
  data_dir="$(data_dir_for "${node_name}")"
  local db_path
  db_path="$(db_path_for "${node_name}")"
  local wallet_file
  wallet_file="$(wallet_path_for "${node_name}")"
  local identity_file
  identity_file="$(identity_path_for "${node_name}")"

  mkdir -p "${data_dir}"

  cat > "${config_file}" <<EOF
p2p_address = "/ip4/127.0.0.1/tcp/${p2p_port}/ws"
api_address = "127.0.0.1:${api_port}"
chain_id = ${CHAIN_ID}
peers = [${peers_csv}]
network_id = "${NETWORK_ID}"
genesis_validator = "${genesis_validator}"
contract_address = "${PREFUND_ADDRESS}"
target_block_time = 1000
difficulty = 1
max_amount = 21000000000
use_gpu = false
zk_enabled = false
mining_threads = 1
mining_enabled = ${mining_enabled}
adaptive_mining_enabled = false
producer_type = "decoupled"
hash_rate_interval_secs = 5
enable_detailed_telemetry = false
block_target_ms = 1000
solve_timeout_ms = 30000
difficulty_min = 1
db_cache_bytes = 67108864
mempool_max_bytes = 134217728
block_cache_size_mb = 64
write_buffer_size_mb = 32
enable_dummy_tx = false
max_dummy_per_block = 10
num_chains = 1
mining_chain_id = 0
mining_interval_ms = 1000
dummy_tx_interval_ms = 1000
dummy_tx_per_cycle = 10
mempool_max_age_secs = 3600
mempool_max_size_bytes = 67108864
mempool_max_size = 100000
mempool_batch_size = 100
mempool_backpressure_threshold = 800000000
tx_batch_size = 100
adaptive_batch_threshold = 700000000
memory_soft_limit = 8388608
memory_hard_limit = 10485760
dev_fee_rate = 100000000
data_dir = "${data_dir}"
db_path = "${db_path}"
wallet_path = "${wallet_file}"
p2p_identity_path = "${identity_file}"

[logging]
level = "info"
enable_block_celebrations = true
celebration_log_level = "info"

[p2p]
heartbeat_interval = 2000
mesh_n_low = 1
mesh_n = 2
mesh_n_high = 4
mesh_outbound_min = 1

[rpc]
address = "127.0.0.1:${rpc_port}"

[mempool]
capacity = 100000
parallel_verification_threads = 4
EOF

  # Node startup rejects an unpinned genesis manifest: pin the computed
  # commitment into every node config once the genesis document is final.
  if [[ -n "${GENESIS_MANIFEST_HASH}" ]]; then
    awk -v hash="${GENESIS_MANIFEST_HASH}" '
      { print }
      /^genesis_validator = / && !injected {
        print "genesis_manifest_hash = \"" hash "\""
        injected = 1
      }
    ' "${config_file}" > "${config_file}.tmp"
    mv "${config_file}.tmp" "${config_file}"
  fi
}

wait_for_file_key() {
  local key="$1"
  local file="$2"
  local timeout_secs="$3"
  local elapsed=0
  while (( elapsed < timeout_secs )); do
    if grep -q "^${key} = " "${file}" 2>/dev/null; then
      return 0
    fi
    sleep 1
    elapsed=$((elapsed + 1))
  done
  return 1
}

wait_for_http() {
  local url="$1"
  local timeout_secs="$2"
  local elapsed=0
  while (( elapsed < timeout_secs )); do
    if curl -fsS --max-time 3 "${url}" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
    elapsed=$((elapsed + 1))
  done
  return 1
}

wait_for_peer_count() {
  local url="$1"
  local min_peers="$2"
  local timeout_secs="$3"
  local elapsed=0
  while (( elapsed < timeout_secs )); do
    local peers_json
    peers_json="$(curl -fsS --max-time 3 "${url}" 2>/dev/null || true)"
    if [[ -n "${peers_json}" ]]; then
      local peer_count
      peer_count="$(python3 -c 'import json,sys; print(len(json.loads(sys.argv[1])))' "${peers_json}" 2>/dev/null || echo 0)"
      if [[ "${peer_count}" =~ ^[0-9]+$ ]] && (( peer_count >= min_peers )); then
        return 0
      fi
    fi
    sleep 1
    elapsed=$((elapsed + 1))
  done
  return 1
}

start_node_process() {
  local node_name="$1"
  local config_file
  config_file="$(config_path_for "${node_name}")"
  local log_file
  log_file="$(log_path_for "${node_name}")"

  mkdir -p "$(dirname "${log_file}")"
  : > "${log_file}"

  # Post-mortem debugging: a crashed node must leave a core (lldb --core)
  # so runtime aborts (e.g. the 2026-12-17 stack overflow) are diagnosable.
  ulimit -c unlimited 2>/dev/null || true

  nohup env \
    WALLET_PASSWORD="" \
    QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 \
    HMAC_SECRET="${HMAC_SECRET}" \
    RUST_LOG=info \
    QANTO_OMEGA_DISABLE=true \
    QANTO_GENESIS_FILE="${GENESIS_FILE}" \
    "${QANTO_BIN}" \
    --config "${config_file}" \
    --wallet "$(wallet_path_for "${node_name}")" \
    --p2p-identity "$(identity_path_for "${node_name}")" \
    --peer-cache "$(peer_cache_path_for "${node_name}")" \
    --data-dir "$(data_dir_for "${node_name}")" \
    --db-path "$(db_path_for "${node_name}")" \
    > "${log_file}" 2>&1 &

  local pid=$!
  echo "${pid}" > "$(pid_path_for "${node_name}")"
  echo "Started ${node_name} with pid ${pid}, log=${log_file}"
}

ensure_binary() {
  require_cmd cargo
  if [[ ! -x "${WALLET_BIN}" || ! -x "${GENESIS_MANIFEST_BIN}" ]]; then
    echo "Release wallet/genesis binaries missing; building..."
    cargo build --release -p qanto --bin qanto --bin qantowallet --bin genesis_manifest
  fi
  if [[ ! -x "${QANTO_BIN}" ]]; then
    # Install a verified node copy at QANTO_BIN (default .testnet/bin/qanto-node)
    # so a later wallet build cannot clobber the binary the testnet launches.
    echo "Installing verified node binary at ${QANTO_BIN}..."
    FLEET_DIR="${TESTNET_ROOT}" bash "${REPO_ROOT}/Scripts/testnet/fleet-build.sh"
  fi
}

show_usage() {
  cat <<EOF
Usage:
  QANTO_TESTNET_PREFUND_ADDRESS=<64-hex-address> ./Scripts/run_local_testnet.sh
  ./Scripts/run_local_testnet.sh resume
  ./Scripts/run_local_testnet.sh stop
  ./Scripts/run_local_testnet.sh status

Behavior:
  - start (default): fresh boot — regenerates the wallet + V2 genesis and WIPES
    chain state, then starts bootnode, validator1 and rpcnode
  - resume: launches the three nodes against their EXISTING configs and chain
    state (no wipe). If no complete state exists it REFUSES and exits 1 rather
    than silently wiping the chain; set QANTO_TESTNET_ALLOW_FRESH_BOOT=1 to
    opt in to the fresh-boot fallback.
  - stop: stop all three nodes
  - status: report per-node state + run the health check
  - Writes runtime metadata to .testnet/runtime.env
  - Runs Scripts/check_local_testnet_health.sh at the end of startup
EOF
}

status_cluster() {
  for node_name in "${BOOTNODE_NAME}" "${VALIDATOR_NAME}" "${RPC_NAME}"; do
    local pid_file
    pid_file="$(pid_path_for "${node_name}")"
    if [[ -f "${pid_file}" ]] && kill -0 "$(cat "${pid_file}")" >/dev/null 2>&1; then
      echo "${node_name}: running (pid $(cat "${pid_file}"))"
    else
      echo "${node_name}: stopped"
    fi
  done

  if [[ -x "${HEALTH_SCRIPT}" ]]; then
    "${HEALTH_SCRIPT}" || true
  fi
}

start_cluster() {
  require_cmd curl
  require_cmd python3

  if [[ -z "${PREFUND_ADDRESS}" ]]; then
    PREFUND_ADDRESS="${DEFAULT_PREFUND_ADDRESS}"
    echo "QANTO_TESTNET_PREFUND_ADDRESS not set; defaulting prefund address to ${PREFUND_ADDRESS}"
  fi
  validate_hex_address "${PREFUND_ADDRESS}"

  stop_cluster
  ensure_binary

  echo "FRESH BOOT: ${TESTNET_ROOT} will be reset (wallet + V2 genesis regenerated,"
  echo "chain state WIPED). Use 'resume' to restart against the existing chain."
  rm -rf "${CONFIG_ROOT}" "${DATA_ROOT}" "${PID_ROOT}" "${LOG_ROOT}"
  mkdir -p "${CONFIG_ROOT}" "${DATA_ROOT}" "${PID_ROOT}" "${LOG_ROOT}" "${SHARED_ROOT}"

  # Fresh identities + genesis per run so the network is self-consistent:
  # three DISTINCT validator wallets (real leader rotation) plus one shared
  # multi-validator V2 genesis.
  rm -f "${GENESIS_FILE}" "${GENESIS_VALIDATOR_FILE}" \
    "${SHARED_ROOT}"/*.wallet.key "${SHARED_ROOT}"/*.wallet_info.txt

  mkdir -p "$(data_dir_for "${BOOTNODE_NAME}")" "$(data_dir_for "${VALIDATOR_NAME}")" "$(data_dir_for "${RPC_NAME}")"

  # P2P is fail-closed without a non-default HMAC secret; one shared secret
  # for the whole local testnet.
  load_or_create_hmac_secret

  # 1) one wallet + validator identity per node
  local n
  for n in "${BOOTNODE_NAME}" "${VALIDATOR_NAME}" "${RPC_NAME}"; do
    generate_wallet "$(wallet_path_for "${n}")"
    capture_wallet_info "${n}" "$(wallet_path_for "${n}")"
    echo "  ${n}: validator $(validator_id_from_info "${n}")"
  done

  # 2) shared multi-validator genesis -> 3) manifest hash
  write_genesis_file
  compute_manifest_hash
  local genesis_validator
  genesis_validator="$(python3 -c "import json;print(json.load(open('${GENESIS_FILE}'))['genesisValidator'])")"
  echo "${genesis_validator}" > "${GENESIS_VALIDATOR_FILE}"
  echo "Genesis written: ${GENESIS_FILE} (3 validators, manifest ${GENESIS_MANIFEST_HASH})"

  # 4) Every config carries that node's OWN validator identity, wallet and the
  #    pinned manifest, so no first-run bootstrap is needed.
  write_node_config "${BOOTNODE_NAME}" "${BOOTNODE_API_PORT}" "${BOOTNODE_RPC_PORT}" "${BOOTNODE_P2P_PORT}" "true" "$(validator_id_from_info "${BOOTNODE_NAME}")" ""
  start_node_process "${BOOTNODE_NAME}"

  if ! wait_for_http "http://127.0.0.1:${BOOTNODE_API_PORT}/health" 90; then
    echo "Bootnode failed to expose /health; inspect $(log_path_for "${BOOTNODE_NAME}")" >&2
    exit 1
  fi

  if ! wait_for_file_key "local_full_p2p_address" "$(config_path_for "${BOOTNODE_NAME}")" 60; then
    echo "Bootnode did not publish local_full_p2p_address" >&2
    exit 1
  fi

  local bootnode_multiaddr
  bootnode_multiaddr="$(extract_toml_string "local_full_p2p_address" "$(config_path_for "${BOOTNODE_NAME}")")"

  write_node_config "${RPC_NAME}" "${RPCNODE_API_PORT}" "${RPCNODE_RPC_PORT}" "${RPCNODE_P2P_PORT}" "true" "$(validator_id_from_info "${RPC_NAME}")" "\"${bootnode_multiaddr}\""
  start_node_process "${RPC_NAME}"

  if ! wait_for_http "http://127.0.0.1:${RPCNODE_API_PORT}/health" 90; then
    echo "RPC node failed to expose /health; inspect $(log_path_for "${RPC_NAME}")" >&2
    exit 1
  fi

  if ! wait_for_peer_count "http://127.0.0.1:${BOOTNODE_API_PORT}/peers" 1 90; then
    echo "Bootnode did not establish initial peer connectivity before mining start" >&2
    exit 1
  fi

  if ! wait_for_peer_count "http://127.0.0.1:${RPCNODE_API_PORT}/peers" 1 90; then
    echo "RPC node did not establish initial peer connectivity before mining start" >&2
    exit 1
  fi

  write_node_config "${VALIDATOR_NAME}" "${VALIDATOR_API_PORT}" "${VALIDATOR_RPC_PORT}" "${VALIDATOR_P2P_PORT}" "true" "$(validator_id_from_info "${VALIDATOR_NAME}")" "\"${bootnode_multiaddr}\""
  start_node_process "${VALIDATOR_NAME}"

  if ! wait_for_http "http://127.0.0.1:${VALIDATOR_API_PORT}/health" 90; then
    echo "Validator failed to expose /health; inspect $(log_path_for "${VALIDATOR_NAME}")" >&2
    exit 1
  fi

  if ! wait_for_file_key "local_full_p2p_address" "$(config_path_for "${VALIDATOR_NAME}")" 60; then
    echo "Validator did not publish local_full_p2p_address" >&2
    exit 1
  fi

  local validator_multiaddr
  validator_multiaddr="$(extract_toml_string "local_full_p2p_address" "$(config_path_for "${VALIDATOR_NAME}")")"

  write_runtime_env "${bootnode_multiaddr}" "${validator_multiaddr}" "${genesis_validator}"

  chmod +x "${HEALTH_SCRIPT}"
  "${HEALTH_SCRIPT}"

  echo
  echo "Local QANTO testnet started successfully."
  echo "  Genesis file: ${GENESIS_FILE}"
  echo "  Prefunded address: ${PREFUND_ADDRESS}"
  echo "  Bootnode API: http://127.0.0.1:${BOOTNODE_API_PORT}"
  echo "  Validator API: http://127.0.0.1:${VALIDATOR_API_PORT}"
  echo "  RPC API: http://127.0.0.1:${RPCNODE_API_PORT}"
  echo "  RPC gRPC: 127.0.0.1:${RPCNODE_RPC_PORT}"
  echo "  Logs: ${LOG_ROOT}"
}

# Start the cluster from EXISTING state (chain preserved). Unlike `start`,
# which regenerates the wallet/genesis and wipes chain state, this only
# launches the three nodes against their pinned configs; it falls back to a
# fresh boot when no complete state exists.
resume_cluster() {
  local missing=0
  local n
  for n in "${BOOTNODE_NAME}" "${VALIDATOR_NAME}" "${RPC_NAME}"; do
    [[ -f "$(config_path_for "${n}")" ]] || missing=1
  done
  local missing_wallet=0
  for n in "${BOOTNODE_NAME}" "${VALIDATOR_NAME}" "${RPC_NAME}"; do
    [[ -f "$(wallet_path_for "${n}")" ]] || missing_wallet=1
  done
  if [[ "${missing}" -ne 0 || "${missing_wallet}" -ne 0 || ! -f "${GENESIS_FILE}" ]]; then
    # A fresh boot DELETES the chain: start_cluster removes DATA_ROOT,
    # CONFIG_ROOT, PID_ROOT and LOG_ROOT. Doing that implicitly, from a
    # command whose entire contract is "resume the existing chain", is how a
    # 43,000-block chain was silently destroyed on 2026-12-05 -- the operator
    # asked to resume, and the script reported only one line ("No complete
    # local testnet state found; performing a fresh boot") before wiping the
    # data and the logs. Losing a chain silently is strictly worse than
    # failing loudly, so the fallback is now opt-in.
    if [[ "${QANTO_TESTNET_ALLOW_FRESH_BOOT:-0}" != "1" ]]; then
      echo "No complete local testnet state found." >&2
      echo "REFUSING to fall back to a fresh boot: a fresh boot DELETES the chain" >&2
      echo "(data, config and logs are removed). 'resume' must never destroy the" >&2
      echo "state it was asked to preserve." >&2
      echo >&2
      echo "To discard the chain deliberately, run either of:" >&2
      echo "  QANTO_TESTNET_ALLOW_FRESH_BOOT=1 $0 resume" >&2
      echo "  $0 start" >&2
      exit 1
    fi
    echo "QANTO_TESTNET_ALLOW_FRESH_BOOT=1 set; performing a fresh boot (chain state WILL be wiped)."
    start_cluster
    return
  fi

  stop_cluster
  ensure_binary
  load_or_create_hmac_secret
  mkdir -p "${LOG_ROOT}" "${PID_ROOT}" "${DATA_ROOT}"

  echo "Resuming the local testnet from existing state (chain preserved)."
  start_node_process "${BOOTNODE_NAME}"
  if ! wait_for_http "http://127.0.0.1:${BOOTNODE_API_PORT}/health" 90; then
    echo "Bootnode failed to expose /health; inspect $(log_path_for "${BOOTNODE_NAME}")" >&2
    exit 1
  fi

  start_node_process "${RPC_NAME}"
  if ! wait_for_http "http://127.0.0.1:${RPCNODE_API_PORT}/health" 90; then
    echo "RPC node failed to expose /health; inspect $(log_path_for "${RPC_NAME}")" >&2
    exit 1
  fi

  start_node_process "${VALIDATOR_NAME}"
  if ! wait_for_http "http://127.0.0.1:${VALIDATOR_API_PORT}/health" 90; then
    echo "Validator failed to expose /health; inspect $(log_path_for "${VALIDATOR_NAME}")" >&2
    exit 1
  fi

  # The gossipsub mesh re-grafts a few seconds after a restart; give it a
  # bounded wait so the health check is not racing the reconnect.
  wait_for_peer_count "http://127.0.0.1:${BOOTNODE_API_PORT}/peers" 1 90 || true
  wait_for_peer_count "http://127.0.0.1:${RPCNODE_API_PORT}/peers" 1 90 || true
  # The last node to start (validator1) grafts its mesh a few seconds after the
  # others; without this bounded wait the health check raced it and failed.
  wait_for_peer_count "http://127.0.0.1:${VALIDATOR_API_PORT}/peers" 1 90 || true

  local genesis_validator
  genesis_validator="$(cat "${GENESIS_VALIDATOR_FILE}" 2>/dev/null || echo "")"
  write_runtime_env "" "" "${genesis_validator}"

  chmod +x "${HEALTH_SCRIPT}"
  # A resumed node holds production behind the mine gate's anchor self-release
  # floor (~135s) before it starts extending the chain, so the growth check
  # needs a window wider than that floor (the 12s default is for a chain that is
  # already producing).
  BLOCK_GROWTH_WAIT_SECS="${BLOCK_GROWTH_WAIT_SECS:-200}" \
    MIN_NEW_BLOCKS="${MIN_NEW_BLOCKS:-3}" \
    "${HEALTH_SCRIPT}"

  echo
  echo "Local QANTO testnet resumed (existing chain preserved)."
  echo "  RPC API: http://127.0.0.1:${RPCNODE_API_PORT}"
  echo "  Logs: ${LOG_ROOT}"
}

case "${ACTION}" in
  start)
    start_cluster
    ;;
  resume)
    resume_cluster
    ;;
  stop)
    stop_cluster
    echo "Local QANTO testnet stopped."
    ;;
  status)
    status_cluster
    ;;
  help|-h|--help)
    show_usage
    ;;
  *)
    echo "Unknown action: ${ACTION}" >&2
    show_usage
    exit 1
    ;;
esac
