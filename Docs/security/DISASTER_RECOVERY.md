# Disaster Recovery Runbook — Qanto Node

**Status:** procedure implemented and exercised end-to-end (2026-11-05).
**Scope:** restoring a single Qanto node's chain state from a backup taken
with `Scripts/backup_restore.sh`.

This closes the "Backup/restore procedures — OPEN — no backup/restore
scripts or procedures found" and "Disaster recovery plan — OPEN — no DR
plan document found" gaps in the remediation tracker.

> **A backup that has not been restored is not a backup.** Every step in
> this runbook was executed against a live 3-node testnet, including the
> destructive one. The evidence is recorded in
> `Docs/SCORECARD.md` (row 13, "Performance" / operational evidence) and
> the commit history.

---

## 1. What is state, and what is not

| Item | Backed up | Why |
|---|---|---|
| `segment_*.qdb` | ✅ | The durable chain data — blocks, UTXOs, indices. Without it the node comes back empty. |
| `wal-*.log` | ✅ | The write-ahead log. Replayed on startup to recover anything committed after the last checkpoint. |
| `wal.checkpoint.manifest` | ✅ | Records which WAL segments the last checkpoint covered. Without it recovery cannot know what to replay, so a restore would silently lose the chain tail. |
| `.checkpoint_complete` | ✅ | The node's own marker that the snapshot finished writing. The backup refuses to trust a checkpoint without it. |
| `p2p_identity.key` | ✅ | **The node's P2P identity key.** A validator's identity on the network derives from it. Losing it means the node comes back as a *different* peer — it loses its validator identity and its place in the peer set. This is the one file whose loss is unrecoverable, and the backup refuses to be written without it. |
| `peer_cache.json` | ✅ | Peer cache; harmless if stale, useful to avoid a re-dial storm on restart. |
| `*.sock`, `*.pid` | ❌ | Runtime artefacts. A stale copy is worse than none: it points at a dead process. |
| `checkpoint_api_*/` | ❌ by default | Transient API snapshots. Excluded because they can be very large; the shutdown checkpoints plus the live segments are sufficient. `--include-api-checkpoints` includes them. |

---

## 2. Backup

```bash
Scripts/backup_restore.sh backup \
    --data-dir /path/to/node/data \
    --out /path/to/backups \
    --api http://127.0.0.1:8081
```

**How consistency is achieved.** With `--api`, the script asks the node to
create a checkpoint first (`POST /db/checkpoint`). The node's checkpoint
routine flushes the memtable, writes a WAL checkpoint marker and manifest,
retires the WAL segments it covered, copies the data files, and writes a
`.checkpoint_complete` marker. The result is an **immutable** snapshot —
the running node never writes into it again.

This matters. A direct copy of a *running* node's data directory is racy:
the WAL is appended to continuously, so a file can change between the
moment it is read and the moment it is copied. That race was observed in
practice during development — the manifest (hashed from the source) did
not match the copy, and the integrity check caught it. Copying the
checkpoint removes the race entirely, and the manifest records the
snapshot directory it came from.

**Without `--api`** (node down, or `--no-checkpoint`) the script falls
back to a best-effort live copy, says so, and records
`consistency=best-effort-live-copy` in the manifest.

**What you get.** A directory containing the state files plus a
`MANIFEST.txt` with, for each file, its SHA-256 and exact byte size,
plus the chain fingerprint (`/dag`: block count, tip count, difficulty,
validator count) at the moment of the backup.

---

## 3. Verify

```bash
Scripts/backup_restore.sh verify --backup /path/to/backups/backup-<node>-<stamp>-<pid>
```

Re-hashes every recorded file and compares it to the manifest. Reports
`MISMATCH` for a changed file, `MISSING` for an absent one, and
specifically checks that `p2p_identity.key` is present. Exit code is
non-zero on any problem.

This is what makes the backup trustworthy. It was proven to bite: during
development a single byte was flipped in a backed-up WAL file and the
verify reported the exact expected-vs-actual hash difference and exited
non-zero.

---

## 4. Restore

```bash
Scripts/backup_restore.sh restore \
    --backup /path/to/backups/backup-<node>-<stamp>-<pid> \
    --data-dir /path/to/node/data \
    --yes
```

1. **Verifies the backup first.** If the backup does not verify, the
   restore does not proceed — there is no point copying known-bad state.
2. **Refuses to run without `--yes`.** It prints the plan first.
3. **Takes a safety copy** of the target's current state to
   `<data-dir>.pre-restore-<stamp>` before touching anything, so a
   restore can itself be undone.
4. Copies the state files back and **re-verifies every file against the
   manifest's SHA-256 after copying**.

> **Stop the node before restoring.** The restore replaces the data
> directory under the node's feet. The script cannot enforce this, so the
> operator must.

---

## 5. Restart

Use the **resume** path, not a fresh boot. A fresh boot regenerates the
wallet and genesis and **wipes chain state** — the restored chain would
be discarded.

```bash
Scripts/run_local_testnet.sh resume     # local testnet
# or, for a single node, start it with the same --data-dir it had before.
```

> **`resume` refuses to destroy the chain.** If the local testnet state is
> incomplete (a missing per-node config, a missing wallet, or a missing
> genesis), `resume` prints a refusal and exits **1** instead of falling back
> to a fresh boot. It used to fall back silently, and that fallback wiped a
> 43,000-block chain on 2026-12-05: the operator asked to resume, the script
> printed one line, and `start_cluster` then deleted the data, config and log
> directories. A fresh boot is only ever taken when it is asked for
> explicitly:
>
> ```bash
> QANTO_TESTNET_ALLOW_FRESH_BOOT=1 Scripts/run_local_testnet.sh resume   # opt in
> Scripts/run_local_testnet.sh start                                      # or this
> ```
>
> If `resume` refuses, the state really is incomplete — restore it from a
> backup (section 3) rather than forcing a fresh boot, unless discarding the
> chain is the intent.

Then confirm the chain matches the backup's fingerprint:

```bash
grep '^tip=' /path/to/backups/backup-.../MANIFEST.txt
curl -s http://127.0.0.1:8081/dag
```

The `block_count` must be **at least** the backed-up value (the node
keeps producing blocks) and the `validator_count` must match.

---

## 6. Verified evidence (2026-11-05)

Executed against a live 3-validator testnet:

| Step | Result |
|---|---|
| Backup 3 nodes | 3 distinct backups (7 + 8 + 8 files), all `consistency=checkpointed` |
| Stop fleet, **wipe all 3 data dirs** | data dirs empty |
| Restore 3 nodes | `RESTORE OK: every recorded file is present and matches its SHA-256` (×3) |
| Resume fleet | all 3 nodes came back at **block_count 418**, in exact agreement |
| Full verification | **17/17 passed** — identical tip hash, real transfer mined, balances exact, leader rotation balanced |

The chain continued from the restored state (block_count 129 at backup →
418 after resume) rather than restarting from genesis, which is what
proves the restore preserved the chain.

### Defects found and fixed while building this

1. **Backups collided.** The destination was named by a one-second
   timestamp, so backing up three nodes in a loop put two nodes' state in
   ONE directory — the second node's files overwrote the first's, and the
   manifest described one node while the directory held two. The
   destination now includes the node name and the PID, with an existence
   check.
2. **The manifest could disagree with the backup.** It was hashed from the
   SOURCE file, which can change between the copy and the hash. It now
   hashes the COPY, so the manifest describes exactly what was backed up.
3. **A live copy is racy.** Fixed by sourcing the backup from the node's
   immutable checkpoint.
4. **Progress messages polluted command output.** `info` wrote to stdout,
   so `BK=$(backup_restore.sh backup ...)` captured log lines along with
   the path. Progress now goes to stderr; stdout carries only the path.

---

## 7. Operator checklist

- [ ] Backups are taken on a schedule, not only on demand.
- [ ] Backups are copied OFF the node's host. A backup on the same disk
      does not survive the disk.
- [ ] **A restore drill is performed at least quarterly**, on a copy, not
      on production.
- [ ] The backup location's retention and encryption policy is set and
      reviewed.
- [ ] `p2p_identity.key` is treated as a secret. It is a private key.

## 8. Known limitations

- **Checkpoint-rotation race (narrow, fails safe).** The backup asks the
  node for an API checkpoint (`checkpoint_api_<ts>`) and then copies it.
  The node's `rotate_checkpoints` matches **any** `checkpoint_*` directory
  — including `checkpoint_api_*` — and runs on every periodic checkpoint
  (**every 10 minutes**, `node.rs:834`) and every graceful shutdown,
  retaining only 2. So a periodic checkpoint firing *during* the copy can
  delete the API checkpoint mid-copy. The backup's self-check hashes every
  copied file and **refuses the backup** on any mismatch, so this fails
  safe rather than producing a silent bad backup — the operator simply
  retries. A retry-on-failure loop is queued; until then, a failed backup
  with `the backup failed its own integrity check` means retry.
- The backup does not include the node's CONFIGURATION (`config.toml`),
  its wallet files, or the shared HMAC secret. Those are deployment
  artefacts, not chain state, and must be managed by the deployment
  system — but a restore is only complete if they are also present.
- The chain fingerprint is taken from `/dag`, which does not expose the
  tip HASH. Comparing block counts across a restore is a strong signal,
  but an exact hash comparison would be better.
- There is no automated schedule yet. The script is designed to be
  cron-driven; wiring it to the deployment platform is an ops task.
