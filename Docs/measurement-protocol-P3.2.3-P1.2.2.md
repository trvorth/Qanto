# P3.2.3 (mempool propagation) and P1.2.2 (block reward vs mining cost): measurement protocol

**Status:** design + measured evidence. **Date:** 2026-11-05.
**Method:** read-only inspection of the live 3-validator local testnet (`127.0.0.1:18081/18082/8081`), its logs (`logs/testnet/*.log`), and the source at worktree HEAD `aa86fe2c2`.
**Evidence classes:** `[MEASURED]` = observed live output; `[CODE]` = source fact with file:line; `[DESIGN]` = recommendation, not measured.

---

## 1. P3.2.3 — "Mempool propagation <500ms / transactions reach 90% of nodes within 500ms"

### 1.1 What the live API surface actually exposes `[MEASURED]`

| Endpoint | Returns | Useful for propagation? |
|---|---|---|
| `GET /mempool` | `{}` (JSON object) | Presence only. See 1.2. |
| `GET /stats` | `server_timestamp` (epoch s), `mempool_size`, `peak_mempool_size`, `transactions_submitted/accepted/rejected`, `block_count`, `avg_block_interval`, … | Clock alignment, volume. No per-tx data. |
| `GET /dag` | `block_count`, `current_difficulty`, `target_block_time`, `latest_block_timestamp` | Chain state. `current_difficulty` is **not** the PoW difficulty (see 2.2). |
| `GET /transactions?limit=N` | Confirmed txs only: `id`, `block_id`, `block_height`, `timestamp` | Mining/confirmation, not mempool propagation. |
| `GET /tx/{hash}` | DAG-indexed tx or `404` | `404` for a mempool tx (verified: `/tx/abc` → 404). Not a presence check. |
| `GET /peers`, `/health`, `/metrics`, `/metrics/prometheus`, `/analytics/dashboard` | peer IDs, counters | No per-tx mempool timestamps. |
| gRPC `:50051` `SubscribeTransactionsByAddress` | stream of `AddressTransactionEntry` (`in_mempool`, `event_kind`, `block_timestamp`) | Push-based presence. `block_timestamp` is the tx **creation** time, not insertion. |

Raw `[MEASURED]`:

```
$ curl -s http://127.0.0.1:18081/mempool   # also 18082, 8081
{}
$ curl -s http://127.0.0.1:8081/dag
{"block_count":10578,"tip_count":1,"current_difficulty":10,"target_block_time":1000,"validator_count":3,"num_chains":1,"latest_block_timestamp":1793889509}
$ curl -s http://127.0.0.1:8081/tx/abc -w '\nHTTP %{http_code}\n'
HTTP 404
```

`/mempool` call latency `[MEASURED]`, 10 samples/node: 0.33–1.06 ms (median ≈0.47 ms). The endpoint is cheap while the pool is empty; it is a full `HashMap` dump, so cost grows with pool size (cap 64 MB, `config.toml`).

### 1.2 The decisive gap: the per-node insertion time is not exposed `[CODE]`

* `GET /mempool` → `mempool_handler` returns `Json<HashMap<String, Transaction>>` (`qanto-node/src/node.rs:2727`, `3403-3413`).
* `Mempool::get_transactions` builds that map from `PrioritizedTransaction.tx` only (`qanto-node/src/mempool.rs:1745-1751`).
* `PrioritizedTransaction { tx, fee_per_byte, timestamp }` (`mempool.rs:49-53`) — `timestamp` is the **local insertion time**, set with `SystemTime::now()` inside `add_transaction` (`mempool.rs:1635-1650`). It is never serialised.
* `Transaction.timestamp` (`qanto-node/src/transaction.rs:319`) is the **sender's creation time**. It is carried across gossip unchanged (`p2p.rs:366` in `convert_internal_tx_to_proto`, and `convert_proto_tx` rebuilds it), so every node reports the same value. It cannot be used to date insertion.

**Transaction ID format:** 64 lower-case hex characters = hex-encoded 32-byte hash (`transaction.rs:560`, `1041`, `1088`; `id: hex::encode(body.tx_id.as_bytes())`). The `/mempool` JSON key is this string.

**Consequence:** the API can tell you *that* a tx is present, but not *when* the node inserted it. Any API-only measurement is therefore a polling measurement with quantisation equal to the poll interval.

### 1.3 Log-based per-tx markers (what works today) `[CODE]`

Log format: `2026-11-05T13:30:51.094226Z  INFO qanto::p2p: …` — UTC RFC3339, **microsecond** precision, host clock. Log level is `info` (`.testnet/config/*.toml`).

| Marker | Level | Per-tx? | Meaning |
|---|---|---|---|
| `qanto::p2p: Received gossipsub message from <peer> on topic …/transactions/1` (`p2p.rs:1777`) | INFO | yes | peer received the gossip message |
| `qanto::p2p: Processing transaction message: <txid>` (`p2p.rs:2020`) | INFO | yes | peer decoded it (before mempool insert) |
| `qanto::p2p: Successfully forwarded message to command processor` (`p2p.rs:2172`) | INFO | yes | handed to the node task |
| `qanto::p2p: Broadcasting <txid> to topic … with N mesh peers` (`p2p.rs:2430`) | INFO | yes | origin published (after local insert, `rpc_backend.rs:400-431`) |
| `qanto::mempool: Mempool summary: …` (`mempool.rs:1724`) | INFO | **no** — throttled | fired at most every 60 s (`mempool.rs:1337`) or every 1000th tx (`mempool.rs:1701`) |
| `qanto::mempool: Added transaction <txid> to mempool` (`mempool.rs:1736`) | DEBUG | yes | true insertion marker, **suppressed at info** |

The `Mempool summary` line does **not** contain the tx id; it is correlated by adjacency (it is logged at the end of `add_transaction`). It fired in the event below only because each node's **first-ever** mempool add after startup satisfies the 60 s throttle. It is not a reliable per-tx marker.

### 1.4 Measurement procedure

**Procedure A — log-based (no code change, recommended).**

1. Pick the origin node (the one whose wallet sends). Submit a signed tx to it, e.g.
   `curl -s -X POST http://127.0.0.1:8081/transfer -H 'content-type: application/json' -d '{"to":"<64-hex>","amount":<base_units>}'`
   or `Scripts/verify_local_testnet.sh --transfer`. Record the returned tx id.
2. On each node, extract the markers:
   ```bash
   TX=<64-hex txid>
   for n in bootnode validator1 rpcnode; do
     grep -n -E "Broadcasting transaction $TX|Processing transaction message: $TX|Mempool summary|Received gossipsub message.*transactions/1" \
       logs/testnet/$n.log
   done
   ```
3. Derive, per node:
   * origin insertion ≤ `Broadcasting transaction` timestamp (publish is after insert);
   * peer receipt = `Processing transaction message` timestamp (before insert);
   * peer insertion ∈ (`Processing transaction message`, `Mempool summary`] when the summary fires.
4. Report both:
   * **lower bound** = peer receipt − origin publish (unconditional markers);
   * **insertion-to-insertion** = peer summary − origin summary (only when both summaries fire).

**Procedure B — API polling (no code change).**

* Poll `GET /mempool` on all three nodes at a fixed interval Δ (≥20 ms) and record the first poll in which the tx id appears. Resolution ±Δ; disclose Δ. Because the payload's `timestamp` is the creation time, the poll time is the only insertion proxy. At the 64 MB cap this is a heavy dump — keep Δ ≥ 20 ms and report the polling load.

**Procedure C — code change (rigorous, recommended for a real benchmark) `[DESIGN]`.**

* Add `inserted_at: u64` to `PrioritizedTransaction` and to the `/mempool` payload, or add `GET /mempool/{txid}` → `{"present":true,"inserted_at":<epoch_ms>}`. One poll after the fact then yields exact per-node insertion times with no quantisation. This is the only way to make the criterion measurable at the <500 ms level without log parsing.

### 1.4b The run at scale (2026-12-05, n=30) `[MEASURED]`

Procedure A was executed with **30 real signed transfers** from the rpcnode
(origin) to the bootnode's wallet address, 0.001 QAN each. Each transfer was
held until it was mined before the next was sent: otherwise the wallet
re-selects the SAME UTXO while the previous transfer is still pending and the
mempool rejects it with "UTXO conflict with pending transaction" (an initial
30-tx run without that wait produced only 5 usable samples). Only log bytes
produced after the run started were parsed, so earlier events cannot pollute
the sample.

| quantity | n | min | p50 | p95 | max | >500 ms |
|---|---|---|---|---|---|---|
| origin publish → bootnode decode | 30 | 1.0 ms | 1.9 ms | 3.1 ms | 4.2 ms | 0 |
| origin publish → validator1 decode | 30 | 1.4 ms | 2.9 ms | 4.4 ms | 5.4 ms | 0 |
| origin publish → SLOWEST peer | 30 | 1.4 ms | 2.9 ms | 4.4 ms | 5.4 ms | 0 |

**30 of 30 transactions (100%) reached BOTH peers — i.e. 100% of nodes —
within 500 ms.** The criterion asks for ≥90% of nodes. Margin on the p95 is
~113x.

**Caveats, stated plainly.**
- The peer marker ("Processing transaction message") fires BEFORE the peer's
  mempool insert, so these figures are **lower bounds** on
  insertion-to-insertion.
- All three nodes are on one host over loopback. This measures the
  protocol's propagation path, not real network latency; a WAN benchmark is
  still required for a production claim.
- n=30, one direction, one fleet.

### 1.5 ACTUAL measured numbers `[MEASURED]` (n = 1)

The logs contain exactly one real propagation event (all other txs are coinbase). Raw lines, verbatim:

```
# rpcnode (8081) — origin
2026-11-05T13:30:51.093463Z  INFO qanto::mempool: Mempool summary: 1 transactions processed, 1 in pool, 0.0% capacity (6009/67108864 bytes), avg fee/byte: 249.00
2026-11-05T13:30:51.093514Z  INFO qanto::p2p: Broadcasting transaction 7285ac636043e02238c48f08c8aac57b2df93fc9cdb77f95e22eb91d1114cb4c to topic /qanto-local-testnet/transactions/1 with 1 mesh peers
2026-11-05T13:30:51.093856Z  INFO qanto::p2p: Broadcasted transaction 7285ac636043e02238c48f08c8aac57b2df93fc9cdb77f95e22eb91d1114cb4c:

# bootnode (18081) — peer 1
2026-11-05T13:30:51.094065Z  INFO qanto::p2p: Received gossipsub message from 12D3KooWSsKAuW6cQ3w7fzmUuVq8VLEQ7QD1iqewseSuwsmbV4Vt on topic /qanto-local-testnet/transactions/1
2026-11-05T13:30:51.094226Z  INFO qanto::p2p: Processing transaction message: 7285ac636043e02238c48f08c8aac57b2df93fc9cdb77f95e22eb91d1114cb4c
2026-11-05T13:30:51.094389Z  INFO qanto::mempool: Mempool summary: 1 transactions processed, 1 in pool, 0.0% capacity (6009/67108864 bytes), avg fee/byte: 249.00

# validator1 (18082) — peer 2
2026-11-05T13:30:51.094398Z  INFO qanto::p2p: Received gossipsub message from 12D3KooWDcnGXKi5rm56WZdzduUVo3m2b3qyBdz6koWk1XyQ4TCj on topic /qanto-local-testnet/transactions/1
2026-11-05T13:30:51.094727Z  INFO qanto::p2p: Processing transaction message: 7285ac636043e02238c48f08c8aac57b2df93fc9cdb77f95e22eb91d1114cb4c
2026-11-05T13:30:51.094895Z  INFO qanto::mempool: Mempool summary: 1 transactions processed, 1 in pool, 0.0% capacity (6009/67108864 bytes), avg fee/byte: 249.00
```

Derived `[MEASURED]`:

| Quantity | bootnode | validator1 |
|---|---|---|
| origin publish → peer receipt (lower bound) | **0.712 ms** | **1.213 ms** |
| origin insertion → peer insertion (summary→summary) | **0.926 ms** | **1.432 ms** |
| peer insert − peer receipt (command-channel + add) | 0.163 ms | 0.168 ms |

* All three nodes held the tx within **1.432 ms** of the origin's insertion → **100 % of nodes ≥ 90 %**, and < 500 ms.
* The mesh was a **2-hop path**, not a full mesh: rpcnode had 1 mesh peer (bootnode), and validator1 received from bootnode. The tx was mined in block #784 at `13:30:51.760` (bootnode) — ≈666 ms after origin insertion. That 666 ms is the **mine→add** metric and must not be conflated with propagation.

### 1.6 Honesty requirements (must accompany any claim)

1. **Same-host clock.** All three nodes are processes on one machine (`ps` shows three `qanto-node` processes on the same host; `/stats.server_timestamp` agrees to within 1 s at second granularity; log timestamps are the same host clock). Wall-clock comparison is valid **only** because of this. It does not test WAN latency, clock skew, NTP, or geographically distributed validators. Disclose: "loopback, single host, shared clock".
2. **90 % of 3 nodes = all 3.** With n=3, 90 % = 2.7 → 3. The criterion can only be met or missed entirely; there is no partial credit. A 3-node sample cannot support a claim about a larger network.
3. **Topology.** The measured path is 2 hops over a `mesh_n_low=1 / mesh_n=2` mesh. A larger network has more hops and a different fan-out; the result does not transfer.
4. **n = 1.** The event above is an anecdote, not a sample. It demonstrates the method and the plausible magnitude; it is not evidence of a 90th-percentile guarantee.
5. **Different metric.** Propagation ≠ mine→add. The existing 1–6 s figure (`SCORECARD` row 13) is block inclusion and is not evidence for this row.
6. **Origin bound.** The origin's insertion time is not directly logged; the publish log is an upper bound (insertion ≤ publish). The true insertion-to-insertion figure lies between the lower bound (0.712/1.213 ms) and the summary-to-summary figure (0.926/1.432 ms).
7. **Binary revision.** The running node binary's mtime is 16:38, while HEAD is 21:25; the logs do not record a commit. The log messages match HEAD's source, but the exact running revision is unverified. State this if the measurement is used as evidence.
8. **Build.** The fleet is a release build (`Scripts/testnet/fleet-build.sh`, `cargo build --release -p qanto`). Debug-build numbers would be worse.

### 1.7 PASS vs NOT VERIFIED

**PASS requires all of:**
* A documented, reproducible run over **N ≥ 30 txs** (or a pre-registered N with a stated statistical rule), using Procedure A or C, with the raw log lines and the extraction script committed.
* For ≥ 90 % of txs — i.e. **all 3 nodes** in this network — the per-node insertion time is within 500 ms of the origin's insertion time, with the origin bound disclosed.
* The same-host, 3-node, loopback, and topology disclosures are present, and the claim is scoped to "3-node local testnet" (not "the network").

**NOT VERIFIED if any of:**
* Only the single n=1 event in §1.5 is offered.
* The mine→add 1–6 s figure is used as a substitute.
* No raw evidence, or the clock/sample-size assumptions are not disclosed.
* The claim is generalised beyond a 3-node loopback network.
* The measurement relies on the throttled `Mempool summary` line as if it were per-tx.

---

## 2. P1.2.2 — "Block reward covers honest mining cost"

### 2.1 Protocol constants `[CODE]`

| Constant | Value | Location |
|---|---|---|
| `QANTO_SCALE` | 1e9 (1 QAN = 1e9 base units) | `qanto-consensus-primitives/src/consensus_parameters.rs:37` |
| `BASE_BLOCK_SUBSIDY_QAN` | 100 QAN | `consensus_parameters.rs:69` |
| `BASE_BLOCK_SUBSIDY_BASE_UNITS` | 100e9 | `consensus_parameters.rs:77` |
| subsidy rule | flat constant, pure function of protocol; **no halving**, no live supply-cap gate | `qantodag.rs:117-119`, `3376-3381` |
| treasury share | 10 % of (subsidy + fees) | `treasury.rs:20-23`, `117-119` |
| treasury activation | height 51 341 | `treasury.rs:33` |
| producer share | 90 % of (subsidy + fees) = **90 QAN/block** + 90 % of fees | derived |
| `MIN_TX_FEE` = `MIN_FEE_FLOOR` | 1 base unit | `transaction.rs:78`, `164` |
| storage fee | 5 000 base units per state byte | `transaction.rs:90`, `104-122` |
| target block time | 1000 ms (`TARGET_BLOCK_TIME_SECS = 1`) | `config.toml`; `difficulty_retarget.rs:51` |
| `GENESIS_DIFFICULTY` | 1e12 (testnet, anti-premine) | `difficulty_retarget.rs:65` |
| difficulty retarget | dormant (`DIFFICULTY_RETARGET_ACTIVATION_HEIGHT = u64::MAX`) | `difficulty_retarget.rs:80` |
| V2 emission (halving/decay) | **explicitly inactive**, not connected to block acceptance | `emission.rs:22-27` |

Live reward check `[MEASSED]`: `/transactions` shows coinbase `amount = 100000000000` base units = 100 QAN; the mining celebration logs `Block Reward: 100 $QAN`. Treasury accrues 10 QAN/block (90/10 split).

### 2.2 The PoW difficulty is not a large-hashrate security parameter `[CODE]`

* `GENESIS_DIFFICULTY = QANTO_SCALE * 1000 = 1e12` (`difficulty_retarget.rs:65`).
* Target = `(2^256 − 1) / difficulty × QANTO_SCALE` (`miner.rs:1642-1685`), used by both mining and validation (`consensus.rs:119-122`). With difficulty 1e12 the target is `2^256 / 1000`, so **expected work ≈ 1000 hashes per block**.
* Computed `[MEASURED]` from the live `/stats` block interval (0.421 s): expected network work ≈ **2375 hashes/s**.
* The code comment at `difficulty_retarget.rs:59-64` says "At 1e12 hashes/sec, produces ~1 block/second" and "For production mainnet, recalibrate to match expected launch hashrate (e.g., 6e15 for 100 MH/s targeting 60s block time)". **The comment and the target formula disagree by 9 orders of magnitude** (the formula divides by `QANTO_SCALE`). Either the constant or the comment is wrong; this must be resolved before any economic claim.
* `GET /dag`'s `current_difficulty: 10` is the SAGA governance rule `base_difficulty` (`saga.rs:3342-3349`; read at `node.rs:4298-4303`), **not** the PoW difficulty. It is node-local mutable state and must not be used in the model.
* The retarget that would make difficulty track hashrate is dormant (`u64::MAX`), so difficulty is a fixed constant for the life of the chain.

**Implication:** the chain does not run a large-hashrate PoW. At the current setting it is trivially mineable (≈1000 hashes/block), and the mainnet difficulty/hashrate target is explicitly unset. The "target hashrate" in the P1.2.2 criterion is therefore not a protocol constant at all — it is an external design decision that has not been made.

### 2.3 The mining telemetry is misleading `[CODE]`

* `effort` is **not** a hash count: it is the first 8 bytes of the PoW hash read as a `u64` (`miner.rs:722-733`). The celebration label "Effort: N hashes" (`qantodag.rs:714`) is wrong.
* `time_ms=30000` is hardcoded (`miner.rs:751`), not measured.
* `difficulty` is displayed as `difficulty / QANTO_SCALE` (`qantodag.rs:711-713`), i.e. 1000.0000 for 1e12.

Any economic analysis that reads "effort" or "time_ms" from the logs would be wrong. Hashrate/energy cannot be inferred from the current telemetry.

### 2.4 What an honest analysis requires

**Protocol side — deterministic, in-repo:** subsidy 100 QAN/block, producer 90 % = 90 QAN/block + 90 % of fees, fee floor 1 base unit + 5 000/byte, target 1 s blocks, difficulty 1e12 (testnet), no halving.

**External — not in-repo, cannot be derived from the protocol:**
* QAN/USD price (the criterion is a fiat comparison);
* electricity price ($/kWh);
* hardware capex and depreciation schedule;
* hardware efficiency (J/hash) for QanHash — a novel custom PoW with **no ASIC ecosystem**, so no market data exists;
* the mainnet target hashrate / difficulty (explicitly unset);
* utilisation, cooling, and facility overhead.

**Arithmetic needed:**
```
reward_per_block_producer = 0.9 × (100 + fees_per_block) QAN
blocks_per_day            = 86400 / block_interval
reward_per_day            = reward_per_block_producer × blocks_per_day
kWh_per_day               = (H_hashes_per_s × J_per_hash / 3.6e6) × 24
cost_per_day              = kWh_per_day × electricity_$/kWh + capex / depreciation_days
break_even                : reward_per_day ≥ cost_per_day
```
Equivalently, solve for the maximum sustainable electricity price or the maximum sustainable hardware cost at a stated hashrate. Every input except the protocol constants is external.

### 2.5 Can P1.2.2 be closed in-repo?

**No — not the criterion as written.** An in-repo model can compute the protocol side and the cost side *given* external inputs, and can produce a sensitivity table over a stated range. That is a **model, not a verdict**. The criterion "Reward ≥ electricity + hardware depreciation at target hashrate" requires:

1. a mainnet difficulty/hashrate target, which the protocol explicitly has not set (`difficulty_retarget.rs:59-64` says to recalibrate for mainnet);
2. market data (QAN price, electricity price, hardware capex/efficiency) that is not and cannot be in the repo;
3. a stated depreciation policy and utilisation assumption.

Therefore P1.2.2 **inherently requires third-party economic review**, consistent with `SCORECARD §5.2` ("Economic model third-party review"). The current testnet difficulty (≈1000 hashes/block) makes an analysis against the live parameterisation meaningless for mainnet, so the row cannot be closed by pointing at the current constants either.

What an in-repo artifact *can* honestly provide: the exact reward formula, the constants with file:line, a calculator that takes the external inputs as parameters, and a sensitivity table. That would make the external review reproducible — but it would not change the row's status.

### 2.6 PASS vs NOT VERIFIED

**PASS requires:**
* A third-party economic review (or an in-repo model plus cited, dated external market data) that computes reward per unit time at a **stated mainnet hashrate/difficulty** and compares it to electricity + hardware depreciation, with QAN price, electricity price, hardware capex/efficiency, utilisation, and depreciation schedule all cited; **and**
* a conclusion that reward ≥ cost at the target hashrate, with the sensitivity to the input assumptions shown.

**NOT VERIFIED if:**
* No model exists (current state);
* the model uses invented or unsourced inputs;
* the model uses the testnet difficulty (1e12 / 1000 hashes per block) as if it were a mainnet parameter;
* the protocol constants alone are claimed as proof;
* the QAN/USD price is ignored (the criterion is denominated in fiat).

---

## 3. Recommended code changes `[DESIGN]`

1. **Expose per-node mempool insertion time.** Add `inserted_at: u64` to `PrioritizedTransaction` and to the `/mempool` payload, or add `GET /mempool/{txid}` → `{"present":bool,"inserted_at":<epoch_ms>}`. This is the single change that makes P3.2.3 measurable at the <500 ms level without log parsing.
2. **Add a per-tx INFO insertion log** (or lower the summary throttle for the first N txs) so a log-based campaign does not depend on the 60 s throttle.
3. **Fix the mining telemetry.** `effort` is not a hash count and `time_ms` is hardcoded; either compute them or label them as derived/approximate. This matters because any future economic analysis would otherwise be misled.
4. **Reconcile the difficulty comment with the target formula** and decide the mainnet difficulty explicitly. Until then, P1.2.2 has no defined "target hashrate".

---

## Appendix A — raw evidence

**Live processes `[MEASURED]`:**
```
cps 24017 ... /Users/cps/qanto/.testnet/bin/qanto-node --config .../validator1.toml ...
cps 24002 ... /Users/cps/qanto/.testnet/bin/qanto-node --config .../rpcnode.toml ...
cps 23987 ... /Users/cps/qanto/.testnet/bin/qanto-node --config .../bootnode.toml ...
```

**Clock alignment `[MEASURED]` (`/stats.server_timestamp`, 3 samples):**
```
18081=1793889792 18082=1793889792 8081=1793889792
18081=1793889792 18082=1793889792 8081=1793889793
18081=1793889793 18082=1793889793 8081=1793889793
```

**`/mempool` latency `[MEASURED]` (10 samples/node, seconds):**
```
18081: 0.000333 0.000405 0.000453 0.000380 0.000451 0.000500 0.000445 0.001057 0.000492 0.000502
18082: 0.000499 0.000428 0.000453 0.000401 0.000456 0.000480 0.000568 0.000494 0.000452 0.000426
8081:  0.000479 0.000410 0.000473 0.000522 0.000554 0.000483 0.000475 0.000569 0.000456 0.000470
```

**`/stats` (8081) `[MEASURED]`:** `block_count=10578`, `avg_block_interval=0.42105263157894735`, `mempool_size=0`, `validator_count=3`, `peer_count=1`, `server_timestamp=1793889510`.

**PoW target computation `[MEASURED]` (Python, from the code formula):**
```
GENESIS_DIFFICULTY      = 1000000000000
target (hex)            = 0x4189374bc6a7ef9db22d0e5604189374bc6a7ef9db22d0e5604189374bc6a7
target bit length       = 247
expected hashes/block   = 2^256/target ~ 1000.0
expected hashes/block (exact d/scale) = 1000
live avg block interval = 0.42105263157894735 s -> 2.375 blocks/s
expected network work   = 2375.0 hashes/s
```

**Reward arithmetic `[MEASURED]` (from protocol constants):**
```
subsidy/block           = 100 QAN
treasury share (10%)    = 10 QAN
producer share (90%)    = 90 QAN
producer QAN/day @1 BPS = 7776000
producer QAN/day @live  = 18468000
```
