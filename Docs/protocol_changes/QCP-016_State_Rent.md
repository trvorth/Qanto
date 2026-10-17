# QCP-016 — State Rent and Storage Bonds (Enhanced)

**Date**: 2026-09-05
**Status**: IMPLEMENTED-DORMANT, USER-RATIFIED (2026-10-16), ACTIVATION HOLD CONFIRMED (2026-10-17 — the owner confirmed keeping the sentinel until the governance vote) — the mechanism, sweep and
bond recording are live in the codebase behind the `RENT_ACTIVATION_HEIGHT`
sentinel (`u64::MAX`, the FSCP pattern): zero live behavior until a
governance vote sets a real height.

**Governance decision record — RATIFIED**: the four design decisions were
put to the project owner via clarify twice (2026-10-16; the second time at
the owner's explicit request). The first round timed out and the
recommendations were implemented conservatively; the re-issued round was
ANSWERED and the owner ratified all four — matching the implemented design
with ZERO deltas:
(1) scope DORMANT at the sentinel; (2) address-level bond escrows
(delegation/treasury derivation family, posted via Transfer metadata — no
wire change); (3) WALL-CLOCK 7-day epochs via block timestamps (the draft's
10,080-block epoch assumed 1 block/min — the live chain mines ~1/s);
(4) grandfather transition (bonds apply only to state created after
activation; existing UTXOs stay rent-free forever — fair-launch-compatible). Implementation notes: bonds post via `Transfer` +
`metadata["bond"]="true"` into a hash-derived per-owner escrow; the sweep is
epoch-watermarked in the DB (one prefix scan per epoch, not per block) and
routes collected rent to the treasury in the same atomic WAL batch; rent is
deducted from the POSTED BOND only — never from spendable balance (no
confiscation; a lapsed bond forfeits storage capacity, not coins).
ACTIVATION CHECKLIST (binding at the governance vote): (1) set
RENT_ACTIVATION_HEIGHT; (2) wire the servability enforcement into the verify
paths (inputs from past-grace addresses refused — currently a documented
no-op at the sentinel); (3) finalize the state-bytes accounting rule for
post-activation occupancy.
**Priority**: P1 (blocks sustainable unbounded state growth)
**Component**: `gas_fee_model.rs`, `qanto_storage.rs`, new `state_rent.rs`
**Supersedes**: QCP-014 (original storage bond proposal)

---

## 1. Summary

Qanto currently lacks a mechanism to price permanent state storage. Without state
rent, validators must store all historical state forever, leading to unsustainable
state bloat that centralizes the network. This proposal enhances QCP-014 with a
comprehensive storage bond mechanism that:

1. **Binds state growth to economic incentives** — users pay rent proportional to
   state they consume.
2. **Resists spam** — creating state requires locking capital, making mass-state
   attacks economically infeasible.
3. **Funds sustainable infrastructure** — rent revenue compensates validators and
   archival nodes for storage costs.
4. **Preserves decentralization** — bounded state ensures full nodes remain viable
   on commodity hardware.

---

## 2. Problem Statement

### 2.1 Unbounded State Growth

At 1000 TPS with ~1,200 bytes/tx average state delta:
- **Daily growth**: ~100 GB
- **Annual growth**: ~36.5 TB
- **5-year growth**: ~182 TB (per full node)

At 10K TPS:
- **Daily growth**: ~1 TB
- **Annual growth**: ~365 TB
- **5-year growth**: ~1.8 PB

Without intervention, state grows linearly with TPS × time, making full-node
operation prohibitively expensive within years at high throughput.

### 2.2 Spam Attack Vector

An attacker can create millions of dust UTXOs at negligible cost (only the one-time
storage fee). This "state bloat attack" forces honest validators to store junk state
indefently, driving up operational costs and centralizing the network.

### 2.3 Current State (from QCP-014)

- `gas_fee_model.rs` has `StorageDuration::Permanent` with a one-time fee
  (10,000 base units/byte).
- No ongoing rent for permanent storage.
- No mechanism to reclaim storage deposits when state is pruned.
- `production_state_pruning.rs` exists but has no economic incentive layer.

---

## 3. Proposed Design

### 3.1 Storage Bond Model

Users lock a **storage bond** when creating state (UTXO creation, contract storage,
account creation). The bond earns no yield and is subject to ongoing rent deductions.

```rust
/// One-time bond locked per byte of state created.
/// At 0.0001 QAN/byte, a 1 KB UTXO costs 0.1 QAN to create.
pub const STORAGE_BOND_PER_BYTE: u128 = 10_000; // 0.00001 QAN/byte one-time

/// Ongoing rent deducted from the bond per epoch.
/// At 0.0000001 QAN/byte/epoch, 1 KB costs 0.0001 QAN/week.
pub const STORAGE_RENT_PER_BYTE_PER_EPOCH: u128 = 100; // 0.0000001 QAN/byte/epoch

/// Epoch duration in blocks (~1 week at 1 block/min).
pub const EPOCH_DURATION_BLOCKS: u64 = 10_080;

/// Grace period (in epochs) before a zero-bond slot is pruned.
pub const PRUNING_GRACE_PERIODS: u64 = 100; // ~2 years

/// Minimum bond duration (epochs). Bonds locked for less than this are rejected.
pub const MIN_BOND_DURATION_EPOCHS: u64 = 1;
```

### 3.2 Bond Lifecycle

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                        STORAGE BOND LIFECYCLE                               │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   User creates state (UTXO, storage slot, account)                         │
│        │                                                                    │
│        ▼                                                                    │
│   ┌─────────────┐     ┌──────────────────────────────────────────────┐     │
│   │ BOND LOCKED │────▶│ Bond = state_size × STORAGE_BOND_PER_BYTE    │     │
│   └─────────────┘     │ User's balance decreases by Bond amount      │     │
│        │              └──────────────────────────────────────────────┘     │
│        ▼                                                                    │
│   ┌─────────────┐     ┌──────────────────────────────────────────────┐     │
│   │ RENT ACTIVE │────▶│ Each epoch: Bond -= rent_per_epoch          │     │
│   └─────────────┘     │ rent = state_size × STORAGE_RENT_PER_BYTE   │     │
│        │              └──────────────────────────────────────────────┘     │
│        │                                                                    │
│        ├──────────────────────────────────────────────┐                    │
│        │                                              │                    │
│        ▼                                              ▼                    │
│   ┌─────────────┐                          ┌─────────────────────┐        │
│   │ BOND EXHAUSTED│                        │ USER RENEWS BOND    │        │
│   │ (Bond == 0) │                         │ (adds more QAN)     │        │
│   └─────────────┘                          └─────────────────────┘        │
│        │                                              │                    │
│        │                                              │                    │
│        ▼                                              │                    │
│   ┌─────────────────────┐                            │                    │
│   │ GRACE PERIOD STARTS │◄───────────────────────────┘                   │
│   │ (100 epochs)        │                                                 │
│   └─────────────────────┘                                                 │
│        │                                                                   │
│        ├──────────────────────────────┐                                    │
│        │                              │                                    │
│        ▼                              ▼                                    │
│   ┌─────────────┐          ┌─────────────────────┐                       │
│   │ STATE PRUNED│          │ BOND RENEWED        │                       │
│   └─────────────┘          │ (grace period reset)│                       │
│        │                   └─────────────────────┘                       │
│        │                                                                  │
│        ▼                                                                  │
│   ┌─────────────────────────────────────────────────────────────────┐    │
│   │ PRUNING: State removed from hot/warm tiers.                     │    │
│   │ Remaining bond (if any) returned to owner.                      │    │
│   │ Merkle proof retained for historical verification.              │    │
│   │ Archived by archival nodes (compensated via treasury/rent).    │    │
│   └─────────────────────────────────────────────────────────────────┘    │
│                                                                           │
└───────────────────────────────────────────────────────────────────────────┘
```

### 3.3 Rent Collection Mechanism

Rent is collected at the **end of each epoch** (every 10,080 blocks). The process
runs as a background task in `state_rent.rs`:

```rust
pub async fn collect_rent(
    storage: &QantoStorage,
    block_height: u64,
) -> Result<RentCollectionResult, RentError> {
    let epoch = block_height / EPOCH_DURATION_BLOCKS;
    let mut total_rent_collected: u128 = 0;
    let mut slots_pruned: u64 = 0;
    let mut slots_renewed: u64 = 0;

    // Iterate all state slots with active bonds
    let slots = storage.iter_slots_with_bonds()?;
    
    for slot in slots {
        let rent = slot.state_size * STORAGE_RENT_PER_BYTE_PER_EPOCH;
        
        if slot.bond >= rent {
            // Deduct rent from bond
            slot.bond -= rent;
            total_rent_collected += rent;
            storage.update_slot_bond(&slot.id, slot.bond)?;
        } else {
            // Bond insufficient — start or continue grace period
            slot.grace_periods_remaining -= 1;
            
            if slot.grace_periods_remaining == 0 {
                // Prune the slot
                prune_slot(storage, &slot.id).await?;
                slots_pruned += 1;
            } else {
                storage.update_slot_grace(&slot.id, slot.grace_periods_remaining)?;
            }
        }
    }

    Ok(RentCollectionResult {
        total_rent_collected,
        slots_pruned,
        slots_renewed,
        epoch,
    })
}
```

### 3.4 Rent Distribution

Rent collected each epoch is distributed as follows:

| Recipient | Percentage | Rationale |
|-----------|-----------|-----------|
| Validators (proportional to stake) | 50% | Compensate for storage costs |
| Archival nodes | 20% | Incentivize historical state retention |
| Treasury (QCP-015) | 20% | Fund protocol development |
| Burn | 10% | Deflationary pressure on QANTO supply |

### 3.5 Spam Resistance Analysis

#### 3.5.1 Attack Cost

To create 1 GB of persistent state for 1 year (52 epochs):

```
One-time bond:  1 GB × 10,000 base units/byte = 10,000,000,000 base units = 10,000 QAN
Annual rent:    1 GB × 100 base units/byte/epoch × 52 epochs = 5,200,000,000 base units = 5,200 QAN
Total 1-year cost: 15,200 QAN
```

To create 1 TB of persistent state for 1 year:

```
One-time bond: 1 TB × 10,000 = 10,000,000,000,000 base units = 10,000,000 QAN
Annual rent:   1 TB × 100 × 52 = 5,200,000,000,000 base units = 5,200,000 QAN
Total 1-year cost: 15,200,000 QAN
```

At a hypothetical QAN price of $1, a 1 TB state bloat attack costs **$15.2M/year**,
making it economically infeasible for most attackers.

#### 3.5.2 Comparison: Without State Rent

Under the current one-time fee model (10,000 base units/byte, no rent):

```
Cost to create 1 TB: 10,000,000,000,000 base units = 10,000,000 QAN (one-time)
Annual cost: $0 after creation
```

The attacker pays once and forces validators to store the data forever.

---

## 4. State Slot Data Structure

```rust
/// Represents a single state slot (UTXO, storage slot, account).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StateSlot {
    /// Unique identifier (hash of slot content)
    pub id: Hash,
    
    /// Type of state slot
    pub slot_type: SlotType,
    
    /// Size of state in bytes
    pub state_size: u64,
    
    /// Current storage bond balance (base units)
    pub bond: u128,
    
    /// Epoch when bond was last updated
    pub last_rent_epoch: u64,
    
    /// Grace periods remaining before pruning (0 = ready to prune)
    pub grace_periods_remaining: u64,
    
    /// Owner address (receives remaining bond after pruning)
    pub owner: Address,
    
    /// Block height when this slot was created
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SlotType {
    Utxo,
    ContractStorage {
        contract_address: Address,
        storage_key: Hash,
    },
    Account {
        account_type: AccountType,
    },
}
```

---

## 5. Pruning Architecture Integration

### 5.1 Pruning Triggers

A state slot is pruned when:

1. **Bond exhaustion + grace period**: Bond reaches 0, grace period expires.
2. **Dust cleanup**: UTXO value < dust threshold (1,000 base units) and age > 10,000 blocks.
3. **Contract tombstone**: Contract is tombstoned (self-destructed) and all storage is cleared.

### 5.2 Pruning Process

```
1. Mark slot as PRUNING_CANDIDATE in state trie
2. Emit PruningEvent to notify archival nodes
3. Wait for archival ack (configurable timeout, default: 100 blocks)
4. Remove slot data from hot state (RAM) and warm state (NVMe)
5. Retain Merkle proof in block header's pruned_state_root
6. Return remaining bond to owner
7. Update state trie root
```

### 5.3 Archival Integration

Archival nodes subscribe to `PruningEvent` notifications. When a slot is pruned:

- Archival nodes ensure the slot data is persisted in cold storage.
- Archival nodes emit `ArchivalAck` to confirm retention.
- If no ack is received within timeout, pruning is delayed (configurable).

---

## 6. Light Client Support

### 6.1 Rent Verification

Light clients can verify rent payments without storing full state:

1. Fetch block header at epoch boundary.
2. Verify `rent_collection_proof` (Merkle proof of total rent collected).
3. Verify `pruned_slots_root` (root of Merkle tree of pruned slot IDs).

### 6.2 State Proofs

For historical state queries (e.g., "what was my balance at block N?"):

1. Light client requests proof from archival node.
2. Archival node returns Merkle proof + slot data.
3. Light client verifies proof against `pruned_state_root` in block header.

---

## 7. Backward Compatibility

### 7.1 Legacy Transactions

- Transactions without a `storage_bond` field use the **minimum rent bond**
  (calculated from state delta).
- Legacy UTXOs created before activation are **grandfathered** — no retroactive rent.
- A **one-time migration** at activation height assigns a default bond to all
  existing state (funded by treasury, amortized over 520 epochs / 5 years).

### 7.2 Wire Format

```rust
pub struct Transaction {
    // ... existing fields ...
    
    /// Optional storage bond override (default: calculated from state delta)
    #[serde(default)]
    pub storage_bond: Option<u128>,
    
    /// Rent payment for existing state (used in renewal transactions)
    #[serde(default)]
    pub rent_payment: Option<u128>,
}
```

### 7.3 Migration Path

1. **Phase 1 (Activation)**: New state requires storage bond. Existing state is
   grandfathered with treasury-funded bond.
2. **Phase 2 (Epoch 1+)**: Rent collection begins. Grandfathered bond depletes over
   520 epochs, after which owners must renew or state is pruned.
3. **Phase 3 (Stabilization)**: After ~5 years, all state is under the rent model.

---

## 8. Economic Impact

### 8.1 For Users

- **Small users**: Minimal impact. A typical UTXO (~400 bytes) costs 4 QAN to create
  and 0.004 QAN/week in rent. Negligible for normal usage.
- **Dust creators**: Strongly disincentivized. Creating 1M dust UTXOs costs 4M QAN
  upfront + 40,000 QAN/week in rent.
- **Smart contract developers**: Must budget for storage rent in contract design.
  Contracts should expose `cleanup()` functions to prune unused storage.

### 8.2 For Validators

- **Revenue**: 50% of rent collected, distributed proportional to stake.
- **Cost**: Storage costs decrease over time as inactive state is pruned.
- **Net effect**: Positive revenue stream, bounded storage costs.

### 8.3 For Archival Nodes

- **Revenue**: 20% of rent collected + treasury grants.
- **Cost**: Cold storage costs grow linearly with total state.
- **Net effect**: Sustainable if rent revenue exceeds storage cost growth.

### 8.4 For the Protocol

- **State growth bounded**: State grows only as fast as users are willing to pay rent.
- **Spam resistance**: Economic cost to state creation prevents bloat attacks.
- **Deflationary pressure**: 10% of rent is burned, reducing QANTO supply over time.

---

## 9. Alternative Designs Considered

### 9.1 Option A: Fixed State Rent (QCP-014 Original)

- **Description**: Fixed rent rate, no bond. Users pay rent per epoch or state is pruned.
- **Pros**: Simpler implementation.
- **Cons**: Users must actively pay rent each epoch (UX friction). No upfront capital
  at risk means spam is still cheap.

### 9.2 Option B: Bond-Only Model (No Rent)

- **Description**: Large one-time bond, no ongoing rent. Bond returned when state is destroyed.
- **Pros**: No ongoing payments. Simple mental model.
- **Cons**: Large upfront cost discourages legitimate use. No ongoing incentive to
  prune unused state. State still grows unbounded.

### 9.3 Option C: Bond + Rent (This Proposal)

- **Description**: Moderate one-time bond + ongoing rent deducted from bond.
- **Pros**: Upfront cost deters spam. Ongoing rent incentivizes cleanup. Bond
  depletion provides natural pruning trigger. No active payment required.
- **Cons**: More complex implementation. Requires epoch-based rent collection.

### 9.4 Option D: State Expiry (No Rent)

- **Description**: All state expires after fixed duration (e.g., 1 year). Users must
  "refresh" transactions to keep state alive.
- **Pros**: Predictable state size. No rent calculation needed.
- **Cons**: Loss of state if user forgets to refresh. Poor UX for long-term holders.
  Incompatible with smart contracts that require persistent state.

---

## 10. Implementation Plan

### 10.1 Files to Create

| File | Purpose |
|------|---------|
| `state_rent.rs` | Core rent collection and bond management |
| `rent_config.rs` | Configuration constants and governance parameters |
| `rent_distribution.rs` | Rent distribution to validators, archival nodes, treasury, burn |
| `slot_lifecycle.rs` | State slot creation, renewal, pruning |

### 10.2 Files to Modify

| File | Change |
|------|--------|
| `gas_fee_model.rs` | Add `StorageDuration::Rent(BondConfig)` variant |
| `qanto_storage.rs` | Add `iter_slots_with_bonds()`, `update_slot_bond()`, `prune_slot()` |
| `transaction.rs` | Add `storage_bond` and `rent_payment` fields |
| `emission.rs` | Route rent revenue to distribution module |
| `saga.rs` | Add governance proposals for rent parameter changes |

### 10.3 Testing

1. **Unit tests**: Bond calculation, rent deduction, grace period, pruning trigger.
2. **Integration tests**: End-to-end state lifecycle (create → rent → prune → archive).
3. **Economic simulation**: 5-year state growth projection with rent model.
4. **Spam resistance test**: Simulate state bloat attack, verify economic deterrence.

---

## 11. Decision Required

Protocol governance must approve:

1. **Storage bond amount**: 10,000 base units/byte proposed (0.00001 QAN/byte).
2. **Rent rate**: 100 base units/byte/epoch proposed (0.0000001 QAN/byte/epoch).
3. **Grace period**: 100 epochs proposed (~2 years).
4. **Rent distribution**: 50% validators / 20% archival / 20% treasury / 10% burn.
5. **Activation height**: TBD (recommend V2 activation or dedicated governance vote).
6. **Grandfathering**: Treasury-funded bond for existing state (520-epoch amortization).

---

## 12. Glossary

| Term | Definition |
|------|-----------|
| Storage bond | One-time collateral locked per byte of state created |
| Rent | Ongoing fee deducted from bond per epoch |
| Epoch | Fixed block interval (10,080 blocks ≈ 1 week) |
| Grace period | Number of epochs before a zero-bond slot is pruned |
| Pruning | Removing state from hot/warm tiers while retaining Merkle proofs |
| Archival node | Node that retains full historical state |
| Dust UTXO | UTXO with value below the economic threshold for spending |

---

*Related: [QCP-014 State Rent and Storage Bonds](./QCP-014_State_Rent_Storage_Bonds.md) (original proposal), [State Sustainability Model](../guide/state-sustainability.md), [Decentralization Framework](../guide/decentralization.md)*
