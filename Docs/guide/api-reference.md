# API Reference

Qanto exposes multiple API interfaces for node interaction.

## JSON-RPC (Ethereum Compatible)

**Endpoint**: `http://127.0.0.1:8081/rpc` (default)

Standard Ethereum JSON-RPC methods supported:

| Method | Description |
|--------|-------------|
| `eth_blockNumber` | Get current block height |
| `eth_getBalance` | Get address balance |
| `eth_sendRawTransaction` | Submit signed transaction |
| `eth_getTransactionReceipt` | Get transaction receipt |
| `eth_call` | Execute contract call (no state change) |
| `eth_getLogs` | Query event logs |
| `eth_estimateGas` | Estimate gas for transaction |

### Example

```bash
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'
```

## gRPC

**Endpoint**: `127.0.0.1:50051` (default)

### Key Services

| Service | Description |
|---------|-------------|
| `QantoRpc` | Core blockchain operations |
| `Health` | Node health status |

### Key Methods

| Method | Description |
|--------|-------------|
| `GetTransactionsByAddress` | Paginated address history |
| `GetBlockByHeight` | Fetch block at height |
| `GetBalance` | Query address balance |
| `SubmitTransaction` | Broadcast transaction |

### Transaction History Response

```protobuf
message AddressTransactionEntry {
  Transaction transaction = 1;
  string block_id = 2;
  uint64 block_height = 3;
  uint64 block_timestamp = 4;
  uint64 confirmations = 5;
  bool is_finalized = 6;
}
```

**Note**: Amounts, fees, and gas prices are **string-encoded base units** (u128 precision).

## WebSocket

**Endpoint**: `ws://127.0.0.1:8081/ws` (default)

Real-time subscriptions:

| Channel | Description |
|---------|-------------|
| `newHeads` | New block notifications |
| `newPendingTransactions` | Pending tx announcements |
| `logs` | Contract event logs |
| `syncing` | Sync status updates |

## REST API

**Endpoint**: `http://127.0.0.1:8081/api/v1/`

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/fees/current` | GET | Current fee parameters |
| `/fees/estimate` | GET | Estimate fee for tx |
| `/fees/history` | GET | Historical fee data |
| `/supply/circulating` | GET | Circulating supply |
| `/supply/total` | GET | Total supply (21B) |
| `/supply/max` | GET | Max supply (21B) |

## Node Observability API

**Endpoint**: `http://127.0.0.1:8081` (the node's configured `api_address`)

These routes are served by the node's HTTP API at the root (no `/api/v1`
prefix). Every value is derived from persisted blocks, the live mempool, or
node metrics — the desktop wallet's Mining and Nodes views consume them.

### `GET /mining`

Live producer-pipeline status for this node.

| Field | Description |
|-------|-------------|
| `phase` | `disabled` \| `adaptive` \| `sync-gated` \| `producing` \| `pending` \| `stalled` |
| `candidates_created` | Block candidates built by this process |
| `blocks_mined` | Blocks mined by this process |
| `last_block_unix` / `last_block_age_secs` | Age of the most recent mined block |
| `sync_backlog` | Parked sync blocks gating production (`0` = clear) |
| `last_reward_base_units` / `rewards_mined_base_units` | Coinbase reward of the last block / per-process total |
| `reward_address` | Validator address that receives the coinbase |
| `treasury_active` / `treasury_activation_height` / `treasury_percent` | Treasury routing state |

### `GET /explorer/stats`

Explorer telemetry. Top-level fields include `height`, `difficulty`,
`mempool_size`, `peer_count`, `validator_count`, `tps_current`,
`finality_ms`, `difficulty_series`, `pending_transactions`,
`recent_transactions`, and `windows`.

`windows` is an object keyed by `1h`, `4h`, `24h`, `1W`, `1M`, `1Y`; each
window reports `blocks`, `transfers`, `coinbase_transactions`,
`total_transactions`, `volume_base_units` (string-encoded base units),
`unique_senders`, `avg_transfer_tps`, `avg_total_tps`, `avg_difficulty`,
`peak_difficulty`, `avg_inclusion_ms`, `median_inclusion_ms`, and
`top_producers`.

```bash
curl -s http://127.0.0.1:8081/mining | jq .phase
curl -s http://127.0.0.1:8081/explorer/stats | jq '.windows["24h"].transfers'
```
