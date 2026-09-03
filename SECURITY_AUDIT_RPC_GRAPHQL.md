# Security Audit — RPC, GraphQL, WebSocket Surface

**Audit date:** 2026-09-03
**Auditor:** Hermes subagent (subagent-sa-0)
**Branch:** hermes-subagent/subagent-sa-0-c0ad0f8e
**Scope:** `Protocol_Core/qanto-node/src/` — RPC handlers, GraphQL server, WebSocket server, JSON-RPC bridge
**Mode:** Read-only (no source modifications)

---

## Summary

| ID  | Severity | Title                                                       | Confidence  |
|-----|----------|-------------------------------------------------------------|-------------|
| F-1 | **P0**   | CORS `allow_origin(Any)` on combined REST/GraphQL/WS router | CONFIRMED   |
| F-2 | **P0**   | GraphQL `blocks` query has unbounded `limit` (i32)           | CONFIRMED   |
| F-3 | **P0**   | GraphQL `mempool` / `pendingTransactions` leaks every pending tx (no auth) | CONFIRMED   |
| F-4 | **P1**   | `/submit-transactions` (REST) has no batch-size cap          | CONFIRMED   |
| F-5 | **P1**   | GraphQL `submit_transaction` skips signature & UTXO verify  | CONFIRMED   |
| F-6 | **P1**   | GraphQL `submit_proposal` is unauthenticated DAO injection   | CONFIRMED   |
| F-7 | **P1**   | `eth_sendRawTransaction` (JSON-RPC) skips signature verify  | CONFIRMED   |
| F-8 | **P1**   | `qanto_mintFaucet` / `qanto_claimAirdrop` are unauthenticated treasury drains | CONFIRMED |
| F-9 | **P2**   | Metrics server binds `0.0.0.0:9090` with `CorsLayer::permissive()` | CONFIRMED |
| F-10| **P2**   | gRPC RPC server has no TLS / no auth interceptor             | CONFIRMED   |
| F-11| **P2**   | API rate limiter is global, not per-IP                       | CONFIRMED   |
| F-12| **P2**   | `pad_ethereum_address` truncates oversized addresses (>64)  | SUPPORTED   |
| F-13| **P2**   | GraphQL `submit_proposal` compiles regex per-call (ReDoS + waste) | SUPPORTED |
| F-14| **P3**   | GraphQL playground publicly exposed (`/graphql/playground`) | CONFIRMED   |
| F-15| **P3**   | Verbose JSON-RPC error messages leak internal details       | CONFIRMED   |
| F-16| **P3**   | No HTTP body-size limit (`DefaultBodyLimit`) configured      | CONFIRMED   |
| F-17| **P3**   | `qanto_getTelemetry` / `getNetworkStats` expose node fingerprint | CONFIRMED |

---

## Findings

### F-1 — P0 — CORS `allow_origin(Any)` on the entire API + GraphQL + WebSocket router

**Location:** `Protocol_Core/qanto-node/src/node.rs:1666-1671`

```rust
let cors = CorsLayer::new()
    .allow_origin(Any)
    .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
    .allow_headers([CONTENT_TYPE, AUTHORIZATION, ACCEPT])
    .max_age(std::time::Duration::from_secs(3600));
let app = api_routes.merge(websocket_routes).merge(graphql_routes).layer(cors);
```

**Impact:** Any web origin (including a malicious site) can issue cross-origin POST requests against `/transfer`, `/transaction`, `/submit-transactions`, `/rpc`, `/graphql`, and `/db/checkpoint`. With `allow_credentials` not explicitly set this prevents cookie auth, but `AUTHORIZATION` is in the allowed headers, so any token the user pastes into the attacker page is forwarded. Browser-side CSRF is trivial.

**Suggested fix:** Replace `Any` with an `AllowOrigin::list([...])` allowlist of trusted explorer/dashboard origins, or remove CORS from the state-changing routes (REST only) and apply a narrower policy to the read-only GraphQL endpoint.

**Confidence:** CONFIRMED.

---

### F-2 — P0 — GraphQL `blocks` query has unbounded `limit` and `offset`

**Location:** `Protocol_Core/qanto-node/src/graphql_api.rs:136-150`

```rust
async fn blocks(
    &self,
    ctx: &Context<'_>,
    #[graphql(desc = "Number of blocks to fetch", default = 10)] limit: i32,
    #[graphql(desc = "Offset for pagination", default = 0)] offset: i32,
) -> GraphQLResult<Vec<Block>> {
    let context = ctx.data::<GraphQLContext>()?;
    let dag = &context.node.dag;
    let blocks = dag
        .get_blocks_paginated(limit as usize, offset as usize)
        .await;
    Ok(blocks.into_iter().map(Block::from).collect())
}
```

`limit` is `i32`, no `.min(...)` clamp, no `.max(500)`. An attacker can ask for `limit: 2147483647` and force the server to clone every block in the DAG into a single response — a single authenticated GraphQL request can OOM the node.

**Suggested fix:** Add `limit.clamp(1, 500)` (mirror REST `handle_blocks` at node.rs:2769). Also reject `offset` if very large.

**Confidence:** CONFIRMED.

---

### F-3 — P0 — GraphQL `mempool` and `pendingTransactions` leak every pending tx

**Location:** `Protocol_Core/qanto-node/src/graphql_api.rs:184-210`

```rust
async fn mempool(&self, ctx: &Context<'_>) -> GraphQLResult<MempoolInfo> {
    ...
    let pending_transactions: Vec<TransactionGQL> = mempool_guard
        .get_pending_transactions().await.iter().map(transaction_to_gql).collect();
    ...
}
async fn pending_transactions(&self, ctx: &Context<'_>) -> GraphQLResult<Vec<TransactionGQL>> { ... }
```

These resolvers are unauthenticated and return **every** pending transaction — sender, receiver, amount, fee, signature — to anyone hitting `/graphql`. This is a privacy leak and enables front-running: an attacker subscribes and rebroadcasts competing transactions with higher fees.

**Suggested fix:** Gate behind authentication (operator-only), or return only counts/hashes (no full payloads) to anonymous callers. Same fix as Ethereum `txpool_content` requires `--txpool.api` flag.

**Confidence:** CONFIRMED.

---

### F-4 — P1 — REST `/submit-transactions` has no batch-size cap

**Location:** `Protocol_Core/qanto-node/src/node.rs:2568-2577`, registered at line 1620

```rust
async fn submit_transactions(
    State(state): State<AppState>,
    Json(tx_list): Json<Vec<Transaction>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    debug!("Batch submit: {} transactions", tx_list.len());
    if tx_list.is_empty() { ... }
    state.transactions_submitted.fetch_add(tx_list.len() as u64, ...);
    // ... iterates, validates signatures, broadcasts ...
}
```

There is no upper bound on `tx_list.len()` and no request body cap. An attacker can POST a single JSON array with millions of transactions; the handler will iterate them all under the UTXO read lock, do ΩMEGA reflection per-tx, run parallel signature verification, then attempt broadcast — easily OOM/DoS the node.

**Suggested fix:** Cap batch size (e.g. `if tx_list.len() > 1000 { return Err(...) }`) and apply `DefaultBodyLimit::max(N_MB)` at the router level. Mirror the pattern used in `qanto_claimAirdrop`.

**Confidence:** CONFIRMED.

---

### F-5 — P1 — GraphQL `submit_transaction` skips signature verification, chain-id checks, and UTXO validation

**Location:** `Protocol_Core/qanto-node/src/graphql_api.rs:416-483`

```rust
async fn submit_transaction(
    &self,
    ctx: &Context<'_>,
    #[graphql(desc = "Transaction data")] input: TransactionInput,
) -> GraphQLResult<TransactionResponse> {
    let transaction = Transaction {
        id: input.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        sender: input.from.clone(),
        receiver: input.to.clone(),
        amount: (input.amount * crate::QANTO_SCALE as f64) as u128,
        ...
        signature: crate::types::QuantumResistantSignature {
            signature: hex::decode(input.signature.unwrap_or_default()).unwrap_or_default(),
            signer_public_key: hex::decode("").unwrap_or_default(),
        },
        ...
    };
    let utxos = HashMap::new();  // <-- empty UTXO map passed to add_transaction
    match node.mempool.write().await.add_transaction(transaction.clone(), &utxos, dag).await {
        Ok(_) => {
            let _ = context.transaction_sender.send(transaction.clone());
            Ok(TransactionResponse { success: true, ... })
        }
        ...
    }
}
```

Compared to `submit_transaction` in node.rs (line 2309) which calls `tx_data.verify(...)` and `ingest_transaction_locally_and_broadcast(...)`, the GraphQL mutation:

1. **Never verifies the signature** — `input.signature` is hex-decoded but never checked against `from`.
2. **Passes an empty UTXO map** to `mempool.add_transaction`, so UTXO-existence/double-spend checks are bypassed.
3. **Allows arbitrary `sender`** — anyone can claim any `from` address.
4. **Uses f64 → u128 cast** — `(input.amount * crate::QANTO_SCALE as f64) as u128` truncates and can overflow silently (Rust `as` saturates on f64 → integer overflow → wraps to 0 or panics in debug).
5. **Sets `chain_id` from the global** rather than validating against the user's input — but more importantly, **doesn't even validate that the tx matches the current chain**, allowing replay across forks.

**Impact:** Anyone hitting `/graphql` can inject arbitrary transactions, drain arbitrary balances, and impersonate any sender. Combined with F-1 (CORS any), this is exploitable cross-origin from any website.

**Suggested fix:** Mirror the REST path: build a real `Transaction`, call `Transaction::verify_with_shared_utxos(&state.dag, &state.utxos).await`, then `ingest_transaction_locally_and_broadcast`. Reject the mutation entirely if GraphQL is exposed unauthenticated.

**Confidence:** CONFIRMED.

---

### F-6 — P1 — GraphQL `submit_proposal` is an unauthenticated DAO injection

**Location:** `Protocol_Core/qanto-node/src/graphql_api.rs:486-545`

```rust
async fn submit_proposal(
    &self,
    ctx: &Context<'_>,
    cid: String,
) -> GraphQLResult<ProposalResponse> {
    let context = ctx.data::<GraphQLContext>()?;
    let qm_regex = regex::Regex::new(r"^Qm[1-9A-HJ-NP-Za-km-z]{44}$").unwrap();
    let bafy_regex = regex::Regex::new(r"^bafy[a-z0-9]{55,59}$").unwrap();
    if !qm_regex.is_match(&cid) && !bafy_regex.is_match(&cid) { ... return Ok(... failure ...) }
    ...
    let proposal = crate::saga::GovernanceProposal {
        id: proposal_id.clone(),
        proposer: "0x0000000000000000000000000000000000000000".to_string(), // Default/mocked proposer
        proposal_type: crate::saga::ProposalType::Signal(cid.clone()),
        ...
        status: crate::saga::ProposalStatus::Voting,
        ...
    };
    proposals_guard.insert(proposal_id.clone(), proposal);
    Ok(ProposalResponse { success: true, ... })
}
```

**Impact:** Any unauthenticated client can flood the on-chain governance proposals map with arbitrary CIDs. The proposer is hardcoded to `0x000…0`, so identity / stake / voting rights are meaningless. There is no rate limit on this mutation (it doesn't go through the governor-based REST limiter). With F-1, this is exploitable from any browser via CSRF.

**Suggested fix:** Require authenticated session + minimum stake to submit. Add a per-IP rate limit on this resolver (the global REST limiter does not cover GraphQL mutations).

**Confidence:** CONFIRMED.

---

### F-7 — P1 — JSON-RPC `eth_sendRawTransaction` skips signature verification

**Location:** `Protocol_Core/qanto-node/src/node.rs:3784-4157`

The handler recovers `sender` via `Transaction::recover_evm_sender(...)`, builds a `Transaction`, and **directly broadcasts via P2P** without calling `tx_data.verify(...)` or any signature/UTXO sanity check. The only validation is RLP shape + chain-id + balance sufficiency (insufficient funds → reject; otherwise → broadcast).

```rust
let (sender, receiver, amount, tx_data) = match crate::transaction::Transaction::recover_evm_sender(&raw_bytes) { ... };
...
let mut selected_utxos = Vec::new();
let mut input_sum = 0u128;
{
    let utxos = state.utxos.read().await;
    for utxo in utxos.values() {
        if utxo.address == sender {
            selected_utxos.push(utxo.clone());
            input_sum += utxo.amount;
            if input_sum >= amount + fee { break; }
        }
    }
}
if input_sum < amount + fee { return (...); }
...
let tx = crate::transaction::Transaction { ..., signature: QuantumResistantSignature { signer_public_key: vec![], signature: vec![] }, ... };
if let Err(e) = state.p2p_command_sender.send(crate::p2p::P2PCommand::BroadcastTransaction(tx)).await { ... }
```

`recover_evm_sender` validates the secp256k1 signature against `raw_bytes` (so sender spoofing is *partially* prevented), but:

1. **No quantum-resistant signature check.** The chain's native `verify_with_shared_utxos` path is bypassed.
2. **`signer_public_key: vec![], signature: vec![]`** is constructed — peer nodes running `validate_for_mempool` (transaction.rs:1438) will reject this for non-coinbase non-internal_transfer txs with `QuantumResistantSignature` empty, but the broadcast already happened.
3. **No UTXO double-spend check** — the handler picks the same UTXOs the sender could spend, but does not verify they haven't been spent in the mempool, so a user can race themselves.
4. **No fee-floor / chain-id validation** beyond what `recover_evm_sender` does internally.
5. **No rate-limit / nonce tracking** — Ethereum uses per-sender nonces; this implementation has none, so an attacker can replay the same signed raw tx indefinitely until the sender's UTXO set is drained by successive deductions.

**Suggested fix:** Reuse `submit_transaction` (node.rs:2309) which calls `tx_data.verify(&state.dag, &utxos_read_guard).await`. Reject if quantum sig is empty.

**Confidence:** CONFIRMED.

---

### F-8 — P1 — `qanto_mintFaucet` / `qanto_claimAirdrop` are unauthenticated treasury drains

**Location:** `Protocol_Core/qanto-node/src/node.rs:4297-4467`

```rust
"qanto_mintFaucet" | "qanto_requestFaucetFunds" => {
    ...
    // 24-hour per-address limit (in-memory, can be cleared by restart)
    if let Some(last_claim) = state.faucet_limiter.get(address) {
        if now.duration_since(*last_claim) < limit_duration { ... reject ... }
    }
    if ip != "unknown_ip" {
        if let Some(last_claim) = state.faucet_limiter.get(&ip) {
            if now.duration_since(*last_claim) < limit_duration { ... reject ... }
        }
    }
    match crate::rpc_backend::handle_request_faucet_funds(
        &state.wallet, &state.utxos, &state.mempool, &state.p2p_command_sender, &state.dag, address.to_string(),
    ).await { ... }
}
"qanto_claimAirdrop" => {
    let padded = crate::transaction::pad_ethereum_address(address);
    if state.airdrop_claims.contains_key(&padded) { ... reject ... }
    match crate::rpc_backend::handle_request_faucet_funds(...).await { ... }
    state.airdrop_claims.insert(padded, true);
    ...
}
```

**Impact:**

1. The "faucet" uses the **node operator's own wallet keypair** to send 100 QNTO from the operator's UTXOs. No authentication on who can request it. The 24-hour limit is per-address AND per-IP, but the IP limit is bypassable behind NAT/proxies/CDNs and trivially rotated across addresses.
2. **`qanto_claimAirdrop` has no IP/per-address limit at all** — any caller can drain the node operator's wallet to any address they control. The state (`airdrop_claims`) is **only in-memory DashMap** — restarts wipe it, enabling infinite replay.
3. The faucet amount is hardcoded at `target_amount = 100_000_000_000u128` (rpc_backend.rs:723); `qanto_claimAirdrop` uses the same function but with a separate `_claim_amount = 1_000 * crate::Q_SCALE` variable that's never actually used (rpc_backend::handle_request_faucet_funds ignores its argument and uses `target_amount`).

**Suggested fix:**

- Disable `qanto_mintFaucet` / `qanto_claimAirdrop` on mainnet nodes, or gate behind operator-issued API key.
- Persist `airdrop_claims` and `faucet_limiter` to disk (or use signed receipts).
- Add per-IP AND per-address rate limits with exponential backoff.
- Use the user's actual claim amount in the airdrop function instead of falling back to the faucet constant.

**Confidence:** CONFIRMED.

---

### F-9 — P2 — Standalone `metrics_server` binds `0.0.0.0:9090` with `CorsLayer::permissive()`

**Location:** `Protocol_Core/qanto-node/src/metrics_server.rs:69-100`

```rust
pub async fn run() -> Result<(), ...> {
    ...
    let app = Router::new()
        .route("/metrics", get(metrics_endpoint))
        ...
        .layer(CorsLayer::permissive())
        .with_state(state);
    let listener = TcpListener::bind("0.0.0.0:9090").await?;
    ...
    axum::serve(listener, app).await?;
    Ok(())
}
```

**Impact:** The Prometheus metrics endpoint leaks TPS, BPS, CPU %, memory, network throughput, latency, cache-hit ratio, timestamp — sufficient to fingerprint node load and timing. Bound to **all interfaces** with **permissive CORS**, so any browser can read it cross-origin. No auth, no TLS.

**Suggested fix:** Bind to loopback by default (or `127.0.0.1:9090`), require firewall-level access, drop CORS, add basic-auth for `/metrics`.

**Confidence:** CONFIRMED.

---

### F-10 — P2 — gRPC RPC server has no TLS and no authentication interceptor

**Location:** `Protocol_Core/qanto-rpc/src/server.rs:332-343`

```rust
pub async fn start(
    addr: SocketAddr,
    backend: Arc<dyn RpcBackend>,
) -> Result<(), tonic::transport::Error> {
    let svc = RpcService::new(backend);
    Server::builder()
        .add_service(QantoRpcServer::new(svc.clone()))
        .add_service(WalletServiceServer::new(svc))
        .serve(addr)
        .await
}
```

`tonic::transport::Server::builder()` without `.tls_config(...)` and without `.add_grpc_service_interceptor(...)` means:

1. Plaintext gRPC on the wire — anyone with network access can MITM if the bind is non-loopback.
2. No auth: `submit_transaction`, `get_balance`, `get_block` etc. all accept arbitrary calls.
3. The default config binds `127.0.0.1:50051` (config.rs:342) — loopback default — but `validate()` only warns, doesn't error (config.rs:810), so an operator who sets `rpc.address = "0.0.0.0:50051"` ships a fully open, plaintext, unauthenticated transaction-submission endpoint to the internet.

**Suggested fix:**

- Require TLS (`Server::builder().tls_config(...).add_service(...)`) and present a server cert + require client certs (mTLS) for any `submit_*` RPC.
- Add a tonic interceptor that validates a bearer token / API key per call, distinct for read vs write RPCs.
- Make public bind a hard error, not a warning (mirror `validate_api_bind_address` for `production_api.rs`).

**Confidence:** CONFIRMED.

---

### F-11 — P2 — API rate limiter is global, not per-IP

**Location:** `Protocol_Core/qanto-node/src/node.rs:1607-1609, 2006-2018`

```rust
let rate_limiter: Arc<DirectApiRateLimiter> =
    Arc::new(RateLimiter::direct(Quota::per_second(nonzero!(50u32))));
```

`RateLimiter<NotKeyed, ...>` is `NotKeyed` — there is **no key extraction** in `rate_limit_layer` (line 2007). 50 req/sec is the budget for **the entire node across all clients**. A single attacker can starve every other client with 50 r/s.

**Suggested fix:** Switch to `RateLimiter::keyed(...)` and extract the client IP (with `ConnectInfo<SocketAddr>` + trust-proxy decision) as the key. Combine with a per-endpoint stricter limiter for write paths (`/transaction`, `/transfer`, `/submit-transactions`, `/rpc`).

**Confidence:** CONFIRMED.

---

### F-12 — P2 — `pad_ethereum_address` truncates oversized addresses (>64 chars)

**Location:** `Protocol_Core/qanto-node/src/transaction.rs:1717-1726`

```rust
pub fn pad_ethereum_address(eth_addr_hex: &str) -> String {
    let mut cleaned = eth_addr_hex.trim_start_matches("0x").to_string();
    if cleaned.len() < 64 {
        cleaned = format!("{:0<64}", cleaned);
    } else if cleaned.len() > 64 {
        // FIX: reject oversized addresses instead of truncating (which silently corrupts them)
        cleaned = cleaned[..64].to_string();
    }
    cleaned.to_lowercase()
}
```

The inline comment says "reject oversized" but the code still truncates. A 65-char address becomes its first 64 chars — different from the intended recipient. This is used in the JSON-RPC `eth_getBalance` (node.rs:3713), `eth_getTransactionCount` (3735), and `qanto_claimAirdrop` (4415) paths, so a malformed or adversarial address silently routes to a wrong (possibly existing) account.

**Suggested fix:** Return `Result<String, Error>` and propagate the error to the caller; reject any address that is not exactly 40 or 64 hex chars after `0x` stripping.

**Confidence:** SUPPORTED — the comment states the fix was intended; the code is unchanged.

---

### F-13 — P2 — GraphQL `submit_proposal` compiles regex on every call (ReDoS / waste)

**Location:** `Protocol_Core/qanto-node/src/graphql_api.rs:496-497`

```rust
let qm_regex = regex::Regex::new(r"^Qm[1-9A-HJ-NP-Za-km-z]{44}$").unwrap();
let bafy_regex = regex::Regex::new(r"^bafy[a-z0-9]{55,59}$").unwrap();
```

Compiled inside the mutation handler on **every invocation**. With F-6 (no auth, no rate limit) and F-1 (CORS any), this becomes a CPU-amplification vector. The patterns themselves are anchored and look non-pathological, but `bafy` allows 55-59 chars of `[a-z0-9]` so a very long input string will still scan — and `regex` compilation is O(pattern-length × automata-size), so the cost compounds.

**Suggested fix:** Move both `Regex::new` calls to `once_cell::sync::Lazy<Regex>` (the GraphQL server already uses `Lazy` for `CHANNEL_MANAGER`).

**Confidence:** SUPPORTED.

---

### F-14 — P3 — GraphQL playground publicly exposed

**Location:** `Protocol_Core/qanto-node/src/graphql_server.rs:383-388, 399-405`

```rust
pub async fn graphql_playground() -> impl IntoResponse {
    Html(async_graphql::http::playground_source(...))
}
pub fn create_graphql_router(schema: QantoSchema) -> Router {
    Router::new()
        .route("/graphql", post(graphql_handler))
        .route("/graphql/playground", get(graphql_playground))
        .route_service("/graphql/ws", GraphQLSubscription::new(schema.clone()))
        .with_state(schema)
}
```

`/graphql/playground` exposes the in-browser GraphQL IDE to anyone — a convenient attack surface for exploring mutations like `submit_proposal`, `submit_transaction`, plus introspection of all queries. Useful for an attacker.

**Suggested fix:** Remove the playground route in production builds (`#[cfg(debug_assertions)]`), or require an `Authorization` header to render.

**Confidence:** CONFIRMED.

---

### F-15 — P3 — Verbose JSON-RPC error messages leak internal details

**Location:** `Protocol_Core/qanto-node/src/node.rs:3787-3803, 3810-3822, 3944, 4149, 4340, 4375, 4498, 4528`

Examples:
```rust
"error": { "code": -32602, "message": format!("Invalid hex bytes: {}", e) }
"error": { "code": -32602, "message": format!("EVM transaction recovery failed: {}", e) }
"error": { "code": -32000, "message": format!("Insufficient balance: address has {}, needs {}", input_sum, amount + fee) }
"error": { "code": -32603, "message": error }   // faucet, bridge, claim failures
"error": { "code": -32602, "message": format!("Invalid bridge claim payload: {}", error) }
```

`error` is the raw underlying error string — including any internal library error chains — returned to any caller. Combined with F-1 (CORS any), this gives attackers a free debug oracle.

Also in graphql_api.rs:64-71 (`load_confirmed_balance_base_units`) the same pattern:
```rust
Err(err) => Err(async_graphql::Error::new(format!(
    "Failed to decode persisted balance: {err}"
))),
```

**Suggested fix:** Sanitize error messages before returning. Map to a small set of public error codes; log details server-side only.

**Confidence:** CONFIRMED.

---

### F-16 — P3 — No HTTP body-size limit configured

**Location:** All axum routers in `node.rs:1612-1650`, `graphql_server.rs:399-405`, `metrics_server.rs:79-86`

None of the routers apply `.layer(DefaultBodyLimit::max(...))`. Combined with F-4 (`/submit-transactions` no batch cap), an attacker can POST multi-GB JSON bodies. Axum's default limit is 2 MiB but only when `DefaultBodyLimit` is explicitly applied; the default for raw axum 0.7 is unlimited.

**Suggested fix:** Apply `.layer(DefaultBodyLimit::max(2 * 1024 * 1024))` (or smaller) at the `Router` level for all three services. For `submit-transactions` also cap the array length before deserialization.

**Confidence:** CONFIRMED.

---

### F-17 — P3 — `/stats` and `qanto_getTelemetry` expose a node fingerprint

**Location:** `Protocol_Core/qanto-node/src/node.rs:3301-3560` (`handle_network_stats`), `node.rs:4293-4296` (`qanto_getTelemetry`)

```rust
async fn handle_network_stats(State(state): AppState) -> Result<...> {
    ...
    Ok(Json(serde_json::json!({
        ...
        "validator_id": my_address,                         // <- operator's address
        "version": env!("CARGO_PKG_VERSION"),
        "chain_id": state.config.chain_id.unwrap_or(0).to_string(),
        "genesis_hash": consensus_health.genesis_hash,
        "latest_block_hash": consensus_health.latest_block_hash,
        "latest_block_height": consensus_health.latest_block_height,
        ...
        "uptime": crate::telemetry::START_TIME.elapsed().as_secs(),
        "cpu": cpu,
        "memory": memory,
        "fd_count": fd_count,
        "bridge_relayers_online": 3, "bridge_collateral_ratio": 1.2,  // hardcoded lies
        "saga_score": 98, "blocks_missed": 0, "slash_events": 0,       // hardcoded lies
        ...
    })))
}
"qanto_getTelemetry" => {
    let metrics = crate::telemetry::get_live_metrics();
    serde_json::to_value(metrics).unwrap_or(serde_json::Value::Null)
}
```

**Impact:**

- Leaks the operator's validator address (PII for the operator).
- Hardcoded fake metrics (`bridge_relayers_online: 3`, `bridge_collateral_ratio: 1.2`, `saga_score: 98`, `blocks_missed: 0`, `slash_events: 0`) — these are not real and could mislead a third-party auditor / explorer.
- `latest_block_hash`, `genesis_hash`, `latest_block_height`, `uptime`, `cpu`, `memory`, `fd_count` provide enough to fingerprint the node and time-correlate against the operator.

**Suggested fix:** Strip operator-identifying fields from unauthenticated responses. Remove hardcoded placeholder metrics before shipping.

**Confidence:** CONFIRMED.

---

## Notes / non-findings

- **`bridge_claim` / `qanto_bridgeMint`:** The DAG function `process_bridge_claim` returns an error when `BRIDGE_PROOF_VERIFIER_AVAILABLE` is `false` (qantodag.rs:4857). Good — the bridge is **disabled** at compile time until the cryptographic proof verifier lands. However, the *plumbing* (`qanto_bridgeMint` JSON-RPC path, `handle_bridge_claim_submission`, `BridgeMintRequest` deserializer) is fully present and would become live the moment the const flips — worth re-auditing then.
- **WebSocket DoS protection (F-017 fix):** `MAX_WS_CONNECTIONS=1000` (websocket_server.rs:36), `MAX_WS_SUBSCRIPTIONS_PER_CLIENT=100` (line 38), `MAX_WS_MESSAGE_SIZE=64KB` (line 34), capacity-rejection (lines 378-395), and per-subscription filter enforcement (lines 522-541) are all present and look correct.
- **GraphQL DoS protection:** `limit_depth(10)` and `limit_complexity(1000)` (graphql_server.rs:196-198) are correctly applied.
- **REST address regex:** `ADDRESS_REGEX = r"^[0-9a-fA-F]{64}$"` and `ADDRESS_REGEX_COMPILED` are properly anchored and applied to the address-path handlers (`get_balance`, `get_utxos`, `get_address_details`, `get_validator_details`).
- **Transaction mempool validation:** `validate_for_mempool` (transaction.rs:1438-1565) correctly enforces input non-empty, tx-kind whitelist (Transfer only), 128KB size limit, bridge-proof size limits, proposal-description limit, duplicate-input detection, zero-amount rejection, fee floor.
- **REST transfer validation:** `transfer` handler (node.rs:2406) validates address regex, rejects amount=0, applies MIN_FEE_FLOOR, properly selects UTXOs and excludes pending-input UTXOs.
- **gRPC monetary field validation:** `validate_transaction_monetary_fields` (server.rs:81-139) parses every u128 string in the proto Transaction and rejects non-numeric — good.

---

## Severity recap

| P0 (must-fix)                                                                                                                                         | P1 (should-fix)                                                  | P2 (hardening)                                  | P3 (polish)                                |
|-------------------------------------------------------------------------------------------------------------------------------------------------------|------------------------------------------------------------------|-------------------------------------------------|---------------------------------------------|
| F-1 CORS any<br>F-2 GraphQL blocks unbounded<br>F-3 GraphQL mempool leak                                                                            | F-4 batch cap<br>F-5 GraphQL submit no-sig<br>F-6 GraphQL proposal unauth<br>F-7 JSON-RPC submit no-sig<br>F-8 faucet/airdrop unauth | F-9 metrics 0.0.0.0<br>F-10 gRPC no TLS/auth<br>F-11 global limiter<br>F-12 pad truncate<br>F-13 regex per-call | F-14 playground exposed<br>F-15 verbose errors<br>F-16 no body limit<br>F-17 stats fingerprint |
