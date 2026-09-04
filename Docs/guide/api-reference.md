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
