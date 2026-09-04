# D+O Attack Surface Audit: P2P/RPC/GraphQL/External Interfaces

**Date:** 2026-09-04  
**Scope:** Every network-facing component treated as hostile  
**Branch:** hermes-subagent/subagent-sa-3-c16acbe9  

---

## Executive Summary

| Component | Rate Limiting | Auth | Message Bounds | CORS | Verdict |
|-----------|---------------|------|-----------------|------|---------|
| P2P (p2p.rs) | **Yes** — per-peer, 4 lanes | HMAC + Dilithium sig | 2MB max | N/A (libp2p) | ✅ Strong |
| P2P Mesh (p2p_mesh.rs) | ❌ Declarative only, never enforced | ❌ None | ❌ None | N/A | 🔴 Hollow |
| RPC Backend (rpc_backend.rs) | ❌ None on submit/get | ❌ None | ✅ Input validation | N/A (gRPC) | 🟡 Unauthenticated |
| GraphQL Server (graphql_server.rs) | ❌ None (depth/complexity only) | ❌ None | ✅ Depth 10, complexity 1000 | ❌ Not configured | 🟡 Unauthenticated + no CORS |
| GraphQL API (graphql_api.rs) | ❌ None | ❌ None | ✅ Clamp limits, sig checks | ❌ Not configured | 🟡 Unauthenticated |
| WebSocket (websocket_server.rs) | ❌ None | ❌ None | 64KB, 1000 conns, 100 subs | ❌ Not configured | 🟡 Unauthenticated |
| IPC Server (ipc_server.rs) | ❌ None | ❌ None | 8KB headers, 64KB body | N/A (Unix socket) | 🟡 Local-only bind |
| Config (config.rs) | ❌ No rate-limiter config knob | ✅ Warns on public bind (CONFIG-002) | N/A | ❌ No CORS config | 🟡 Partial |

---

## Findings by Severity

### 🔴 CRITICAL

#### C-1: P2P Mesh Rate Limiter Is Decorative (p2p_mesh.rs:67-90)
The `initialize_p2p_mesh()` function creates a `RateLimiter` with 50 TPS per peer (line 67-69) but:
- Calls `check_key` exactly once as a "type inference hint" (line 70) then never uses it again
- The rate limiter variable is never referenced in the event loop
- Comment on line 89-90 admits: "Rate limiting check can be applied in message handling events" — but it isn't
- **Impact:** A single peer can flood the mesh with unlimited gossipsub messages. The rate limiter exists in code but provides zero protection.

#### C-2: GraphQL Endpoint Has No Authentication (graphql_api.rs:444-543)
`submit_transaction` accepts signed transactions from any unauthenticated client. While transactions require a valid quantum signature (F-5 fix, lines 458-469), the endpoint itself has no access control:
- Any internet-reachable client can submit transactions
- No API key, JWT, IP allowlist, or any auth mechanism
- Combined with missing CORS, a malicious website could submit txs cross-origin
- **Impact:** Unauthenticated transaction submission. The signature check prevents *forgery* but not *spam/DoS* via valid signed txs from any origin.

#### C-3: WebSocket Server Has No Authentication (websocket_server.rs:367-416)
Any client can connect to `/ws`, subscribe to any topic (blocks, transactions, balances, analytics, alerts), and receive real-time data:
- No token, API key, origin check, or handshake auth
- Balance subscriptions can filter by any address (line 677-696) — anyone can subscribe to anyone's balance updates
- **Impact:** Unauthenticated real-time data stream. Balance filtering by arbitrary address is a privacy leak vector.

### 🟠 HIGH

#### H-1: Missing CORS Configuration on GraphQL + WebSocket (graphql_server.rs:399-405, websocket_server.rs:754-758)
Neither the GraphQL router nor the WebSocket router configures CORS:
- `create_graphql_router()` (graphql_server.rs:399-405) — no `.layer(CORS)` or equivalent
- `create_websocket_router()` (websocket_server.rs:754-758) — no CORS handshake validation
- `graphql_playground()` exposes GraphiQL at `/graphql/playground` (line 383-388) — CORS issues compound here
- **Impact:** If either service is bound to a non-loopback address (via config override or operator choice), cross-origin requests from malicious websites work unimpeded. The shipped defaults bind to loopback, but this is not enforced at the HTTP layer — only as a config warning (CONFIG-002).

#### H-2: QIP-013 Rate Limiter Not Wired for Direct API (runtime_context.rs:65,102)
`DirectApiRateLimiter` is defined (runtime_context.rs:79-81) and exposed as `rate_limiter: Option<Arc<DirectApiRateLimiter>>` (line 65), but:
- Default construction sets `rate_limiter: None` (line 102)
- No code path in the searched scope wires it to the GraphQL or RPC dispatch
- The P2P layer has its own independent per-peer rate limiters (p2p.rs:824-829) which ARE enforced — but these only cover gossipsub messages, not HTTP/GraphQL/RPC
- **Impact:** QIP-013's stated goal of per-IP rate limiting for the direct API surface is not functional. The type exists but is `None` at runtime. An attacker can fire unlimited GraphQL/RPC requests.

#### H-3: WebSocket Silent Drop on Oversize Messages (websocket_server.rs:637-648)
Messages exceeding `MAX_WS_MESSAGE_SIZE` (64KB) are dropped with a warning but **no error is sent to the client**:
- The `sender` is not available in `handle_client_message` — only the text string
- Client gets no feedback; appears as a dropped connection or silent failure
- **Impact:** Hinders debugging and monitoring. An attacker sending large messages gets no rate-limit signal. Could mask a DoS attempt.

#### H-4: GraphQL Complexity Limit May Be Insufficient (graphql_server.rs:196-197)
`limit_complexity(1000)` with `limit_depth(10)`:
- 1000 complexity points is low for deep queries but a determined attacker can craft wide-flat queries that stay under the depth limit while still costing significant CPU
- `blocks` query clamps to 500 (graphql_api.rs:146) — good mitigation for that specific field
- No per-client or per-IP complexity budget tracking
- **Impact:** Medium — the limits provide some protection but are not adaptive or per-client.

### 🟡 MEDIUM

#### M-1: RPC Backend Unauthenticated (rpc_backend.rs:428-451)
`NodeRpcBackend` implements `qanto_rpc::RpcBackend` with `submit_transaction` and `get_wallet_balance` — no authentication middleware visible:
- Transaction submission goes through verification (line 432-435) so forgery is prevented
- Balance queries by arbitrary address are unauthenticated (line 453-524)
- **Impact:** Information disclosure via balance queries; spam via transaction submission.

#### M-2: GraphQL `balance` Query — No Access Control (graphql_api.rs:172-186)
Anyone can query the balance of any address:
- No check that the requester owns the address
- No rate limiting on repeated queries
- **Impact:** Anchor address balances can be enumerated. Combined with the unauthenticated mempool visibility (when `mempool_public` is true), this enables front-running analysis.

#### M-3: IPC Server No Authentication (ipc_server.rs:246-314)
The IPC endpoint (`/balance`) accepts any POST with a JSON address and returns the balance:
- Unix socket mode is filesystem-permission protected (reasonable)
- TCP fallback binds to localhost only (line 62) — good
- No auth token or capability check
- **Impact:** Any process on the same machine can query balances via IPC. Acceptable for local IPC but worth noting.

#### M-4: Config Validation Doesn't Enforce Security Headers (config_validation.rs)
`ConfigValidator` checks timing, memory, performance — but:
- No validation that CORS headers are configured
- No validation that rate limiter is enabled
- No validation that auth middleware is present
- **Impact:** An operator can deploy with a valid config that has no security controls, and validation passes.

#### M-5: P2P MAX_MESSAGE_SIZE = 2MB (p2p.rs:64)
`MAX_MESSAGE_SIZE` is 2,000,000 bytes. For comparison, Ethereum's max block is ~500KB. 2MB per message is generous:
- Combined with the per-peer rate limit (10 blocks/sec), a single peer could theoretically push 20MB/sec of block data
- Not a critical flaw given the rate limiter, but worth noting the bound is high

### 🟢 LOW / INFO

#### L-1: P2P Rate Limiter Is Per-Peer, Not Per-IP (p2p.rs:824-829)
The gossipsub rate limiter keys on `PeerId` (libp2p identity), not IP address:
- A peer behind NAT with many clients shares one PeerId — one rate limit pool
- An attacker with multiple libp2p identities gets multiple rate limit pools
- **Impact:** Limited — PeerId rotation is non-trivial but possible. The rate limiter is still meaningful as a per-identity throttle.

#### L-2: Shipped Defaults Bind to Loopback (config.rs:259,342,501,588,607,694)
All profiles (`default`, `free_tier_optimized`, `high_performance`) bind API and RPC to loopback:
- CONFIG-002 regression tests enforce this (config.rs:1258-1343)
- However: operator can override via CLI (`--listen`, `--rpc-port`, etc.) and the warning is just a log message, not a failure
- **Impact:** Defaults are safe; operator error is possible but warned.

#### L-3: Block/Transaction Broadcast Channels Have Capacity Limits (graphql_server.rs:39-45, websocket_server.rs:186-190)
Broadcast channels are capped at 1000 (blocks, transactions, balances) and 100 (network health, mempool):
- Prevents unbounded channel growth
- **Impact:** Positive — mitigates a class of DoS via subscriber disconnect storms.

#### L-4: Mempool Privacy Gate (graphql_api.rs:203-212, 227-228)
Full mempool transaction listing is gated behind `mempool_public` config flag:
- Default is count-only (no transaction details)
- **Impact:** Positive — reduces front-running surface by default.

---

## QIP-013 Rate Limiter Assessment

**QIP-013** proposes a per-IP rate limiter for the direct API surface. Based on the codebase:

| Aspect | Status |
|--------|--------|
| Type defined (`DirectApiRateLimiter`) | ✅ Exists (runtime_context.rs:79-81) |
| Field in runtime context | ✅ `rate_limiter: Option<...>` (runtime_context.rs:65) |
| Default initialization | ❌ `None` (runtime_context.rs:102) |
| Wired to GraphQL dispatch | ❌ Not found in graphql_server.rs or graphql_api.rs |
| Wired to RPC dispatch | ❌ Not found in rpc_backend.rs |
| Wired to WebSocket dispatch | ❌ Not found in websocket_server.rs |
| Per-IP (not per-session) | ❓ Unknown — depends on wiring that doesn't exist |
| Config knob to tune limits | ❌ No config field in config.rs |

**Conclusion:** QIP-013 is **not meaningful in its current state**. The rate limiter type exists and the P2P layer has functional per-peer rate limiters, but the direct API (GraphQL, RPC, WebSocket) has no enforceable rate limiting. An attacker can fire unlimited requests against any of these endpoints.

---

## Recommendations

1. **Wire QIP-013 rate limiter** into the GraphQL/RPC/WS dispatch pipeline. Start with `graphql_handler` and `websocket_handler` in their respective server files.
2. **Add CORS middleware** to `create_graphql_router()` and `create_websocket_router()` — at minimum, restrict to expected origins when bound non-loopback.
3. **Add authentication** to GraphQL `submit_transaction` and WebSocket connections. Even a simple API key or JWT would raise the bar significantly.
4. **Fix p2p_mesh.rs** — either remove the decorative rate limiter or actually enforce it in the event loop.
5. **Send error on oversize WS messages** — pass the sender into `handle_client_message` or handle the size check in the caller.
6. **Add security-focused config validation** — check that rate limiter is enabled, CORS is configured, auth is present when listeners are public.
7. **Per-IP tracking for P2P** — consider augmenting PeerId-based rate limiting with IP-based tracking for the gossipsub transport.

---

*Audit performed by reading: p2p.rs (2516 lines), p2p_mesh.rs (97 lines), rpc_backend.rs (835 lines), graphql_server.rs (424 lines), graphql_api.rs (606 lines), websocket_server.rs (849 lines), config.rs (1344 lines), config_validation.rs (593 lines), ipc_server.rs (442 lines), runtime_context.rs (via search).*
