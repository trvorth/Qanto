# MEV and Proposer Compensation — Analysis

**Status:** analysis, 2026-11-05. Closes the "no MEV analysis was found"
gap behind checklist row **P1.2.3** and states plainly what is and is not
implemented.

## 1. The criterion

> "No MEV extraction without proposer compensation"
> Pass/fail: "MEV-aware ordering **or** proposer fee sharing implemented"

Both halves matter, and the row is PARTIAL: **proposer compensation exists;
MEV-aware ordering does not, and there is no mechanism that prevents the
designated leader from reordering transactions within its own block.**

## 2. What the code actually does

| Property | Fact | Anchor |
|---|---|---|
| **Mempool ordering** | A max-heap keyed on `fee_per_byte` (`PrioritizedTransaction::cmp` reverses the comparison so the heap pops the highest fee-per-byte first). | `mempool.rs:51,61-63,84` |
| **Block selection** | `select_transactions(max_txs)` pops the highest fee-per-byte transactions until the batch is full. The producer chooses **which** transactions to include and **in what order**. | `mempool.rs:1753-1800` |
| **Ordering is consensus-committed** | The block commits to the ordered transaction list via `compute_merkle_root(&self.transactions)`, and `is_valid_block` re-derives and compares it — a reordered block has a different merkle root and a different block ID. | `qantodag.rs:777, 1064-1067` |
| **Proposer compensation** | The producer keeps **90%** of the reward (subsidy + fees); **10%** goes to the canonical treasury account. The split is a deterministic integer computation. | `treasury.rs:20,117-118`; `qantodag.rs:1172-1184` |
| **Leadership** | Exactly one designated leader per height, from the registered validator set, with stake-weighted slot allocation. A non-leader block is rejected. | `qantodag.rs:3147-3159`; SCORECARD row 16 |

## 3. MEV exposure

**The leader can reorder.** Because the leader selects transactions from
the mempool heap and assembles the block itself, it can place transactions
in any order it likes — including an order that extracts value from other
participants (for example, placing its own trade ahead of a pending one).
Nothing in the accept path constrains the order to fee-per-byte, and no
commit-reveal or ordering fairness rule exists.

**What limits the damage:**

1. **The order is committed and visible.** The merkle root covers the
   ordered list, so a reordering is not silent — it is permanently part of
   the block and visible to every node and explorer. This is detection,
   not prevention.
2. **The leader rotates.** Leadership is a deterministic function of height
   over the registered, stake-weighted validator set, so the ability to
   reorder is time-limited and shared across validators rather than held by
   one party forever.
3. **Fee-per-byte ordering is the default and is self-interested.** Since
   the leader keeps 90% of fees, ordering by fee-per-byte already maximises
   its fee revenue without reordering — reordering is only worth it when an
   extractable opportunity exceeds the fees given up.
4. **The extractable surface is currently small.** There is no on-chain
   order book or AMM in production: the transaction kinds admitted are
   Transfer and (gated, dormant) Delegate. Sandwiching requires a
   price-setting market, which does not exist on this chain today. The
   bridge (`QCP-018`) is the most MEV-adjacent surface — a claim ordering
   could matter — but claims are validated against a committed merkle proof
   and replay-protected.

**Residual risk, stated honestly:** the risk is structural, not current.
When a price-setting market (an AMM, a order-book, or auction mechanics) is
added, the leader's ability to reorder becomes directly exploitable unless
an ordering rule or commit-reveal scheme is added first. The bridge is the
nearest-term surface to watch.

**Also unmitigated:** the leader can **censor** (exclude a transaction
entirely). That is a liveness concern rather than MEV, and it is bounded by
rotation — a censored transaction can be retried at the next height under a
different leader.

## 4. Proposer compensation — what exists and what does not

- **Exists:** the producer keeps 90% of subsidy + fees. This is standard
  proposer compensation, and it means the leader is paid for the work of
  ordering.
- **Does not exist:** any **sharing** of that revenue with stakers,
  delegators, or a fee pool beyond the 10% treasury share. Delegation
  affects *leader selection weight* (`get_effective_stake`) but the rewards
  of a block go entirely to its producer.

## 5. Verdict and recommended actions

**P1.2.3 status: PARTIAL.** Proposer compensation is real and on-chain;
MEV-aware ordering is absent; the reordering risk is identified but not
mitigated.

Recommended, in priority order:

1. **Before any price-setting market ships**, add an explicit transaction
   ordering rule — either enforce fee-per-byte ordering in the accept path
   (so the leader cannot reorder without a consensus rule change), or
   implement a commit-reveal / threshold-encrypted mempool for market
   transactions. This is the load-bearing item.
2. **Review the bridge claim path** specifically, since it is the most
   MEV-adjacent surface live today.
3. **Consider explicit proposer fee-sharing** with stakers if the intent is
   to widen the criterion's "proposer fee sharing" beyond the treasury
   share — that is a tokenomics change and needs governance.
4. **Do not treat "the merkle root commits the order" as a mitigation.**
   It makes reordering visible after the fact; it does not prevent it.
