# Key Rotation — Runbook and Honest Status

**Status:** P2P identity rotation is IMPLEMENTED and VERIFIED. HMAC secret
rotation is an operational procedure. Validator signing-key rotation is
**not implementable in-repo** and is genesis-scoped.

This closes the documentation half of mainnet-readiness row **P1.3.3**
("Key rotation is supported") and supports **P1.3.2** / **P1.3.4**.

---

## 1. The three key classes — do not conflate them

Qanto has three distinct secrets, and only one of them is consensus-visible.
Conflating them is the single most likely way to make a wrong claim here.

| # | Key | Algorithm | What it IS | Consensus-visible? |
|---|---|---|---|---|
| 1 | **Validator signing key** | ML-DSA-65 (1952-byte pk) | The validator's **on-chain identity**: `validator_id_v2(pubkey)` (`qanto-core/src/protocol_identity.rs:87-92`). Registered in the genesis document and the validator set. | **YES** |
| 2 | **P2P identity key** | Ed25519 (libp2p) | The node's **network identity**: its PeerId. Used only by the swarm. | **NO** |
| 3 | **P2P HMAC shared secret** | symmetric | Authenticates P2P gossip messages. Shared fleet-wide. | **NO** |

**Verified fact:** no code path feeds the libp2p Ed25519 key into
`validator_id_v2`. `Wallet::validator_id_for_chain`
(`qanto-node/src/wallet.rs:320-334`) hashes the ML-DSA-65 public key. The
validator set is built from those IDs (`qantodag.rs:2114-2145`) and FSCP
finality-vote keys are registered keyed by the derived ID
(`qantodag.rs:2147-2182`). `local_keypair` / `local_peer_id` appear only in
the P2P address and log lines.

**Consequence:** rotating #2 changes only the PeerId. It does not touch the
validator set, the leader schedule, the genesis document, or any slashing
state.

---

## 2. P2P identity rotation — IMPLEMENTED

```
qanto rotate-p2p-identity --path <p2p_identity.key> --force
```

The node binary's clap CLI. It generates a fresh Ed25519 keypair, backs up
the old key to `<path>.previous`, and atomically replaces the file
(write-temp + `0600` + rename), printing the old and new PeerId.

**The node must be STOPPED first.** The swarm is built once at startup from
this key (`node.rs:327-357`), so replacing the file under a running node
has no effect until a restart. Without `--force` the command refuses.

### Verified (2026-11-05, against the live testnet's real key)

The command was run against a copy of `rpcnode`'s actual
`p2p_identity.key`:

| Check | Result |
|---|---|
| Old PeerId reported by the tool | `12D3KooWSsKAuW6cQ3w7fzmUuVq8VLEQ7QD1iqewseSuwsmbV4Vt` |
| The node's REAL PeerId from its log | `12D3KooWSsKAuW6cQ3w7fzmUuVq8VLEQ7QD1iqewseSuwsmbV4Vt` — **identical** |
| New PeerId | `12D3KooWCw4fzvywdNnFemrrmFCBXi2GxUjzWps96CpmneqPnMqE` (different) |
| File mode after rotation | `-rw-------` (**0600**, was `-rw-r--r--` 0644) |
| Backup file | holds the **original** key (sha `5a282371cc4e…` before and after) |
| Undo (restore backup, re-run) | old PeerId returns as `12D3KooWSsKAuW6…` |
| Refusal without `--force` | exit code **1**, file **unchanged** |

The PeerId match between the tool and the node's own log is the load-bearing
evidence: it proves the tool reads and writes the real libp2p key format, not
a lookalike.

### Operator procedure

```bash
# 1. Stop the node.
Scripts/run_local_testnet.sh stop          # or stop the single node

# 2. Rotate.
qanto rotate-p2p-identity --path .testnet/data/rpcnode/p2p_identity.key --force

# 3. Restart.
Scripts/run_local_testnet.sh resume

# 4. Confirm the new PeerId and that the chain is intact.
grep "Node Local P2P Peer ID" logs/testnet/rpcnode.log | tail -1
curl -s http://127.0.0.1:8081/dag
```

**To undo:** stop the node and `mv <path>.previous <path>`.

---

## 3. HMAC secret rotation — operational procedure

`HMAC_SECRET` authenticates every P2P gossip message
(`p2p.rs:1898-1941`). It is symmetric and shared, so rotation is a
**coordinated** operation:

- There is **no dual-secret grace period**. If nodes hold different secrets,
  their messages fail HMAC and peers blacklist them — a **P2P partition**,
  which stalls block and transaction propagation. It is liveness-critical,
  not consensus-visible.
- Rotate **all nodes in the same maintenance window**, or accept the
  partition.

```bash
# Every node, in sequence, with the fleet stopped or in a maintenance window:
#   set HMAC_SECRET (or HMAC_SECRET_FILE) to the new value
#   restart
```

`HMAC_SECRET_FILE` is supported so the secret can live in a mounted
filesystem secret (0600) rather than in the process environment.

---

## 4. Validator signing-key rotation — NOT IMPLEMENTABLE IN-REPO

This is the honest core of the row. The criterion says "Validator can rotate
keys without slashing". **The validator's key cannot be rotated at runtime.**

Why, with the code:

| Fact | Anchor |
|---|---|
| Identity = `hash(ML-DSA-65 public key)` | `qanto-core/src/protocol_identity.rs:87-92` |
| The validator set is fixed at genesis and derive-checked | `absolute_genesis.rs:79-92`, `qantodag.rs:2114-2145` |
| Dynamic registration is **disabled** | `qantodag.rs:3876-3881` — "Dynamic validator registration is disabled for the immutable V2 genesis set" |
| The producer **rejects** a signing key not bound to the registered validator | `qantodag.rs:4047-4057` |
| The leader-rotation gate rejects a non-designated validator | `qantodag.rs:3147-3159` |
| `validators` and `validator_schedule` are in-memory only | `qantodag.rs:1455, 1463` |
| The only `rotate_keys()` is an experimental, feature-gated ISNM key unrelated to the wallet | `infinite_strata_node.rs:163-170` (behind `infinite-strata`, not in `default`) |
| The phantom `qanto-cli validator rotate-key` in the incident doc does not exist | `Docs/security/INCIDENT_RESPONSE.md:100-109` (now superseded by this document) |

A new wallet means a new `validator_id`, which means a new genesis document,
which means a chain restart or a hard fork. There is no transaction type, no
consensus rule, and no persistence path for a validator-set mutation.

**Also note:** there is **no slashing logic at all** — equivocation is
recorded but not penalised (`qantodag.rs:3266-3289`, "automatic slashing
remains disabled pending finalized evidence rules"; FSCP is dormant at
`finality_gadget.rs:43`). So "without slashing" is trivially satisfied; the
real penalty for a naive key swap is **ejection** (the new key cannot
produce a valid block) — a liveness loss, not a slash.

### What a real implementation would require (design, not code)

1. A new transaction type or metadata convention — no governance
   transaction dispatch exists today (`process_proposal` / `process_vote`
   at `qantodag.rs:6239` / `:6319` have **no production callers**).
2. A consensus rule accepting a validator-set mutation, with **atomic
   replacement** (old ID removed, new ID added) — never additive
   registration, which would let two identities produce at the same height.
3. Persistence of the rotated set (today in-memory only).
4. A `rebuild_validator_schedule()` call after the mutation
   (`qantodag.rs:2997`).
5. `validator_pubkeys` re-registration for FSCP (`qantodag.rs:2147-2182`).
6. Genesis/document versioning, since the set is a genesis input.

**Negative control required** before any such change: a rotation transaction
signed by anyone other than the validator's current key must be rejected by
the accept path with **no set mutation**, and the old key must still produce
valid blocks afterwards.

**Until a governance vote authorises a hard fork, the honest status is:
validator signing-key rotation is genesis-scoped.**

---

## 5. Honest status of the checklist rows

| Row | Status | Why |
|---|---|---|
| **P1.3.2** P2P identity keys non-extractable | ⚠️ PARTIAL | The key is a plaintext file. 0600 closes casual/other-user exposure but **not** host compromise, memory dump, or backup theft. True non-extractability needs an HSM/KMS-backed signer. |
| **P1.3.3** Key rotation supported | ⚠️ PARTIAL | P2P rotation is implemented and verified (§2); HMAC rotation is a documented coordinated procedure (§3). Validator-key rotation is **not supported by design** (§4). |
| **P1.3.4** No keys in env vars or config | ⚠️ PARTIAL | `HMAC_SECRET_FILE` removes the secret from the environment; the P2P key is written 0600. The secret is still read into process memory, where it is reachable via `/proc/<pid>/environ` (if env), core dumps, or memory inspection. "Never in memory" requires KMS/HSM. |

### What genuinely cannot be closed in-repo

- **HSM / KMS / Vault integration** — there is no KMS client, no PKCS#11,
  and no Vault SDK anywhere in the repository. Both the validator key and
  the HMAC secret would need one for true non-extractability.
- **Validator signing-key runtime rotation** — a genesis/validator-set
  change requiring governance approval and a coordinated network upgrade.
- **The private-key / mnemonic printed to stdout** by `ExportKey` and
  `--export-key` (`qanto.rs:141-174`, `start_node.rs:288-315`). It is
  password-gated, but stdout is routinely captured into log files, and node
  logs are appended to `logs/testnet/*.log`. Any log shipment carries the
  validator key. This is a real exposure that 0600 file permissions do not
  address.
