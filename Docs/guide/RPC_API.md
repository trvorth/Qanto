# QANTO RPC API Reference

Complete reference for interacting with the Qanto network via JSON-RPC, gRPC, and GraphQL.

---

## 1. Transport Protocols

### 1.1 JSON-RPC (Ethereum Compatible)

**Endpoint:** `http://127.0.0.1:8081/rpc`

Standard Ethereum JSON-RPC methods for wallet and explorer compatibility.

### 1.2 gRPC

**Endpoint:** `127.0.0.1:50051`

High-performance binary protocol using Protocol Buffers. Primary API for production applications.

### 1.3 GraphQL

**Endpoint:** `http://127.0.0.1:9090/graphql`

Flexible query language for fetching exactly the data you need.

### 1.4 WebSocket

**Endpoint:** `ws://127.0.0.1:8081/ws`

Real-time subscriptions for blocks, transactions, and events.

---

## 2. JSON-RPC Methods

### 2.1 `eth_blockNumber`

Returns the current block height.

**Request:**
```bash
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'
```

**Response:**
```json
{"jsonrpc":"2.0","id":1,"result":"0x1c9c52"}
```

### 2.2 `eth_getBalance`

Get the balance for an address.

**Parameters:**

| Name | Type | Description |
|------|------|-------------|
| address | string | 64-character hex address (no 0x prefix) |
| block | string | Block height or "latest" (default: "latest") |

**Request:**
```bash
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_getBalance","params":["ae527b...bd18","latest"],"id":1}'
```

**Response:**
```json
{"jsonrpc":"2.0","id":1,"result":"0x21827bcf7ac6da00000"}
```

> Note: Balance is returned in base units (1 QNTO = 10^9 base units).

### 2.3 `eth_sendRawTransaction`

Submit a signed transaction.

**Parameters:**

| Name | Type | Description |
|------|------|-------------|
| signed_tx | string | Hex-encoded signed transaction bytes |

**Request:**
```bash
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_sendRawTransaction","params":["0xf86c...8080"],"id":1}'
```

**Response:**
```json
{"jsonrpc":"2.0","id":1,"result":"0xdef456..."}
```

### 2.4 `eth_getTransactionReceipt`

Get the receipt for a transaction.

**Parameters:**

| Name | Type | Description |
|------|------|-------------|
| tx_hash | string | 64-character hex transaction hash |

### 2.5 `eth_getTransactionByHash`

Get transaction details by hash.

### 2.6 `eth_call`

Execute a contract call without state changes.

### 2.7 `eth_estimateGas`

Estimate gas required for a transaction.

### 2.8 `eth_getLogs`

Query contract event logs.

---

## 3. gRPC Services

### 3.1 QantoRpc Service

| Method | Request | Response | Description |
|--------|---------|----------|-------------|
| `SubmitTransaction` | `SubmitTransactionRequest` | `SubmitTransactionResponse` | Broadcast a signed transaction |
| `GetBalance` | `GetBalanceRequest` | `GetBalanceResponse` | Query address balance |
| `GetBlock` | `GetBlockRequest` | `GetBlockResponse` | Fetch block by ID |
| `GetNetworkStats` | `GetNetworkStatsRequest` | `GetNetworkStatsResponse` | Get network health metrics |
| `GetTransactionsByAddress` | `GetTransactionsByAddressRequest` | `GetTransactionsByAddressResponse` | Paginated address history |
| `SubscribeBalance` | `SubscribeBalanceRequest` | stream `BalanceUpdate` | Real-time balance updates |
| `SubscribeTransactionsByAddress` | `SubscribeTransactionsRequest` | stream `AddressTransactionEntry` | Real-time transaction stream |

### 3.2 WalletService

| Method | Request | Response | Description |
|--------|---------|----------|-------------|
| `GetBalance` | `WalletGetBalanceRequest` | `BalanceResponse` | Get confirmed + unconfirmed balance |

---

## 4. gRPC Method Details

### 4.1 SubmitTransaction

Broadcast a signed transaction to the network.

**Request:**
```protobuf
message SubmitTransactionRequest {
  Transaction transaction = 1;
}
```

**Response:**
```protobuf
message SubmitTransactionResponse {
  bool accepted = 1;
  string message = 2;
}
```

**Example:**
```bash
grpcurl -plaintext \
  -d '{"transaction": {"id": "tx1", "sender": "abc...", "receiver": "def...", "amount": "100000000000"}}' \
  127.0.0.1:50051 \
  qanto.QantoRpc/SubmitTransaction
```

### 4.2 GetBalance

Query the balance for an address.

**Request:**
```protobuf
message GetBalanceRequest {
  string address = 1;  // 64-character hex address
}
```

**Response:**
```protobuf
message GetBalanceResponse {
  string base_units = 1;  // Balance in base units (u128 precision)
  string balance = 2;     // Alias for base_units
}
```

### 4.3 GetBlock

Fetch a block by its ID or hash.

**Request:**
```protobuf
message GetBlockRequest {
  string block_id = 1;
}
```

**Response:**
```protobuf
message GetBlockResponse {
  QantoBlock block = 1;
}
```

### 4.4 GetNetworkStats

Get current network health and performance metrics.

**Response:**
```protobuf
message GetNetworkStatsResponse {
  double tps = 1;                     // Transactions per second
  double bps = 2;                     // Blocks per second
  uint64 mempool_tx_count = 3;        // Pending transactions
  uint64 mempool_size_bytes = 4;      // Mempool size in bytes
  uint64 connected_peers = 5;         // Number of connected peers
  uint64 block_count = 6;             // Total blocks
  uint64 finality_ms = 7;             // Finality time in milliseconds
  double network_throughput_mbps = 8; // Network throughput in Mbps
}
```

### 4.5 GetTransactionsByAddress

Get paginated transaction history for an address.

**Request:**
```protobuf
message GetTransactionsByAddressRequest {
  string address = 1;    // 64-character hex address
  uint32 page = 2;       // 1-based page number
  uint32 page_size = 3;  // Results per page (max 200)
}
```

**Response:**
```protobuf
message GetTransactionsByAddressResponse {
  repeated AddressTransactionEntry transactions = 1;
  uint64 total = 2;
  uint32 current_page = 3;
  uint32 page_size = 4;
}
```

### 4.6 SubscribeBalance

Stream real-time balance updates.

**Request:**
```protobuf
message SubscribeBalanceRequest {
  string address_filter = 1;  // Empty for all addresses
}
```

**Stream Response:**
```protobuf
message BalanceUpdate {
  string address = 1;
  string base_units = 2;
  uint64 timestamp = 3;
}
```

### 4.7 SubscribeTransactionsByAddress

Stream real-time transactions for an address.

**Request:**
```protobuf
message SubscribeTransactionsRequest {
  string address = 1;
  bool include_mempool = 2;
  bool include_confirmed = 3;
  bool include_finalized = 4;
}
```

**Stream Response:**
```protobuf
message AddressTransactionEntry {
  Transaction transaction = 1;
  string block_id = 2;
  uint64 block_height = 3;
  uint64 block_timestamp = 4;
  uint64 confirmations = 5;
  bool is_finalized = 6;
  bool in_mempool = 7;
  TransactionStatus status = 8;
  TransactionEventKind event_kind = 9;
}
```

---

## 5. GraphQL API

### 5.1 Queries

```graphql
# Get blockchain info
query {
  blockchainInfo {
    blockCount
    totalTransactions
    networkHashRate
    difficulty
    latestBlockHash
  }
}

# Get account balance
query {
  balance(address: "ae527b...") {
    address
    amount
    currency
  }
}

# Get block by ID
query {
  block(id: "block_hash_here") {
    id
    height
    hash
    timestamp
    transactionCount
  }
}

# Get blocks with pagination
query {
  blocks(limit: 10, offset: 0) {
    id
    height
    hash
  }
}

# Get transaction by ID
query {
  transaction(id: "tx_hash_here") {
    id
    from
    to
    amount
    fee
  }
}

# Get mempool status
query {
  mempool {
    size
    totalFees
  }
}

# Get network stats
query {
  networkStats {
    connectedPeers
    totalNodes
    networkVersion
    syncStatus
  }
}
```

### 5.2 Mutations

```graphql
# Submit a transaction
mutation {
  submitTransaction(input: {
    from: "sender_address"
    to: "receiver_address"
    amount: 100.0
    signature: "hex_signature_here"
  }) {
    success
    transactionId
    message
  }
}

# Submit an IPFS proposal
mutation {
  submitProposal(cid: "Qm...")
}
```

### 5.3 Subscriptions

```graphql
# Subscribe to new blocks
subscription {
  newBlocks {
    id
    height
    hash
  }
}

# Subscribe to new transactions
subscription {
  newTransactions {
    id
    from
    to
    amount
  }
}
```

---

## 6. Data Types

### 6.1 Transaction

```protobuf
message Transaction {
  string id = 1;
  string sender = 2;
  string receiver = 3;
  string amount = 4;         // Base-unit string (u128 precision)
  string fee = 5;            // Base-unit string
  uint64 gas_limit = 6;
  uint64 gas_used = 7;
  string gas_price = 8;      // Base-unit string
  string priority_fee = 9;   // Base-unit string
  repeated Input inputs = 10;
  repeated Output outputs = 11;
  uint64 timestamp = 12;
  map<string, string> metadata = 13;
  QuantumResistantSignature signature = 14;
  FeeBreakdown fee_breakdown = 15;
  uint32 chain_id = 16;
}
```

### 6.2 QantoBlock

```protobuf
message QantoBlock {
  uint32 chain_id = 1;
  string id = 2;
  repeated string parents = 3;
  repeated Transaction transactions = 4;
  uint64 difficulty = 5;
  string validator = 6;
  string miner = 7;
  uint64 nonce = 8;
  uint64 timestamp = 9;
  uint64 height = 10;
  string reward = 11;
  string effort = 12;
  repeated CrossChainReference cross_chain_references = 13;
  string merkle_root = 15;
  QuantumResistantSignature signature = 16;
  uint64 epoch = 20;
  optional string finality_proof = 21;
  uint32 protocol_version = 23;
}
```

### 6.3 Enums

**TransactionStatus:**
- `TRANSACTION_STATUS_PENDING` (0)
- `TRANSACTION_STATUS_CONFIRMED` (1)
- `TRANSACTION_STATUS_FINALIZED` (2)

**TransactionEventKind:**
- `TRANSACTION_EVENT_KIND_SNAPSHOT` (0)
- `TRANSACTION_EVENT_KIND_MEMPOOL` (1)
- `TRANSACTION_EVENT_KIND_CONFIRMED` (2)
- `TRANSACTION_EVENT_KIND_FINALIZED` (3)

---

## 7. Error Codes

### 7.1 JSON-RPC Errors

| Code | Message | Description |
|------|---------|-------------|
| -32600 | Invalid Request | Malformed JSON-RPC request |
| -32601 | Method Not Found | Unknown method name |
| -32602 | Invalid Params | Missing or invalid parameters |
| -32603 | Internal Error | Server-side processing failure |

### 7.2 gRPC Status Codes

| Code | Description |
|------|-------------|
| OK (0) | Success |
| INVALID_ARGUMENT (3) | Invalid request parameters |
| NOT_FOUND (5) | Resource not found |
| UNAVAILABLE (14) | Service temporarily unavailable |
| PERMISSION_DENIED (7) | Authentication/authorization failure |

### 7.3 Application Errors

| Code | Description |
|------|-------------|
| -32001 | Block Not Found |
| -32002 | Account Not Found |
| -32003 | Transaction Failed (rejected by mempool) |
| -32010 | Rate Limit Exceeded |

---

## 8. Rate Limiting

| Tier | Requests/min | Burst |
|------|-------------|-------|
| Free | 60 | 10 |
| Builder | 600 | 50 |
| Node (local) | Unlimited | — |

Rate limit headers:
- `X-RateLimit-Limit`: Request quota per minute
- `X-RateLimit-Remaining`: Remaining requests in window
- `X-RateLimit-Reset`: Unix timestamp when quota resets

---

## 9. Authentication

### 9.1 Local Node Access

Local node endpoints (`127.0.0.1`) do not require authentication by default.

### 9.2 Remote Access

For remote access, set an API key in `config.toml`:

```toml
[rpc]
address = "0.0.0.0:50051"
api_key = "your-secret-key"
```

Include the key in requests:
```bash
curl -H "Authorization: Bearer your-secret-key" http://NODE_IP:50051/...
```

### 9.3 GraphQL Authentication

```graphql
# Include API key in request headers
{
  "Authorization": "Bearer your-secret-key"
}
```

---

## 10. JavaScript SDK Example

```javascript
const GRPC_URL = 'http://127.0.0.1:50051';

async function getBalance(address) {
  const response = await fetch(`${GRPC_URL}/v1/balance`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ address })
  });
  const data = await response.json();
  return BigInt(data.balance);
}

async function submitTransaction(tx) {
  const response = await fetch(`${GRPC_URL}/v1/transaction`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ transaction: tx })
  });
  return response.json();
}
```

---

## 11. Python SDK Example

```python
import grpc
import qanto_pb2
import qanto_pb2_grpc

channel = grpc.insecure_channel('127.0.0.1:50051')
stub = qanto_pb2_grpc.QantoRpcStub(channel)

# Get balance
response = stub.GetBalance(qanto_pb2.GetBalanceRequest(address="ae527b..."))
print(f"Balance: {response.balance}")

# Get network stats
stats = stub.GetNetworkStats(qanto_pb2.GetNetworkStatsRequest())
print(f"TPS: {stats.tps}, Peers: {stats.connected_peers}")
```

---

## 12. Best Practices

1. **Use base-unit strings** — Amounts are u128 precision; floating-point loses accuracy
2. **Implement retry logic** — Use exponential backoff for rate-limited requests
3. **Cache balances locally** — Reduce load on the node for high-frequency polling
4. **Use streams** — WebSocket/gRPC streams are more efficient than polling
5. **Validate addresses** — Addresses must be 64-character hex strings
6. **Handle finality** — Wait for `status: FINALIZED` for irreversible transactions

---

*Last updated: 2026-09-10 — QANTO v1.0.0-testnet*
