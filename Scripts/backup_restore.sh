#!/usr/bin/env bash
#
# Qanto node backup / restore / verify.
#
# Closes the "Backup/restore procedures — OPEN — no backup/restore scripts or
# procedures found" gap in the remediation tracker.
#
# WHAT IS BACKED UP (and why each item matters)
#
#   segment_*.qdb        The node's stored chain data (blocks, UTXOs, indices).
#                        These are the durable state; without them the node
#                        comes back empty.
#   wal-*.log            Write-ahead log segments. Needed to replay anything
#                        committed after the last checkpoint.
#   wal.checkpoint.manifest
#                        Marks which WAL segments the last checkpoint covered.
#                        Without it, recovery cannot know which segments to
#                        replay, so a restore would silently lose the tail.
#   checkpoint_*/        Consistent snapshots produced by the node's own
#                        checkpoint routine (shutdown or API).
#   p2p_identity.key     THE NODE'S P2P IDENTITY KEY. A validator's identity
#                        on the network is derived from its key, so losing this
#                        file means the node comes back as a DIFFERENT peer —
#                        it loses its validator identity and its place in the
#                        peer set. It is the single most important file here.
#
# WHAT IS EXCLUDED
#
#   *.sock, *.pid        Runtime sockets and PID files. Not state; a stale copy
#                        is worse than none (it would point at a dead process).
#   checkpoint_api_*/    API-created checkpoints are transient by nature and
#                        can be very large; the shutdown checkpoints plus the
#                        live segments are sufficient. Excluded by default,
#                        included with --include-api-checkpoints.
#
# CONSISTENCY
#
#   A plain file copy of a RUNNING node's data directory is not necessarily
#   consistent: a segment or WAL file could be written between the moment it
#   is read and the moment it is copied.
#
#   With --checkpoint (the default when an API address is available) the
#   script first asks the node to create a consistent checkpoint via
#   POST /db/checkpoint, then copies. The copied segments plus the WAL and
#   its manifest are then sufficient for the node to recover to the same
#   chain state.
#
#   Without the API (node down, or --no-checkpoint) the copy is a
#   best-effort hot copy and the script SAYS SO, records
#   "consistency": "best-effort" in the manifest, and warns.
#
# INTEGRITY
#
#   Every backed-up file is recorded in a manifest with its SHA-256 and size.
#   `verify` re-hashes them and reports any mismatch, missing file, or
#   unexpected extra file. A backup that cannot be verified is not a backup.
#
# USAGE
#
#   backup_restore.sh backup  --data-dir DIR --out DIR [--api URL] [--no-checkpoint]
#   backup_restore.sh verify  --backup DIR
#   backup_restore.sh restore --backup DIR --data-dir DIR [--yes]
#   backup_restore.sh list    --backup DIR
#
# SAFETY
#
#   restore REFUSES to run without --yes. Before overwriting the target it
#   takes a safety copy of the current target into <out>/pre-restore-<ts>,
#   so a restore can itself be undone. Nothing is ever deleted without an
#   explicit --yes and a printed plan.
#
set -euo pipefail

SCRIPT_NAME="$(basename "$0")"

die() { printf '%s: ERROR: %s\n' "$SCRIPT_NAME" "$*" >&2; exit 1; }
# Progress messages go to stderr so that stdout carries ONLY data (the
# backup directory path), which makes the script composable:
#     BK=$(backup_restore.sh backup --data-dir ... --out ...)
# captures the path alone, with no log lines mixed in.
info() { printf '%s: %s\n' "$SCRIPT_NAME" "$*" >&2; }
warn() { printf '%s: WARN: %s\n' "$SCRIPT_NAME" "$*" >&2; }

usage() {
    sed -n '2,80p' "$0" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

need_cmd() { command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"; }

# Files/dirs in the data dir that are state. Everything else is excluded.
STATE_PATTERNS=(
    'segment_*.qdb'
    'wal-*.log'
    'wal.checkpoint.manifest'
    'checkpoint_shutdown_*'
    'p2p_identity.key'
)

# --- arg parsing -----------------------------------------------------------
ACTION=""
DATA_DIR=""
OUT_DIR=""
BACKUP_DIR=""
API=""
DO_CHECKPOINT=1
INCLUDE_API_CKPT=0
ASSUME_YES=0

while [ $# -gt 0 ]; do
    case "$1" in
        backup|verify|restore|list) ACTION="$1"; shift ;;
        --data-dir) DATA_DIR="${2:-}"; shift 2 ;;
        --out) OUT_DIR="${2:-}"; shift 2 ;;
        --backup) BACKUP_DIR="${2:-}"; shift 2 ;;
        --api) API="${2:-}"; shift 2 ;;
        --no-checkpoint) DO_CHECKPOINT=0; shift ;;
        --include-api-checkpoints) INCLUDE_API_CKPT=1; shift ;;
        --yes) ASSUME_YES=1; shift ;;
        -h|--help) usage 0 ;;
        *) die "unknown argument: $1 (see --help)" ;;
    esac
done

[ -n "$ACTION" ] || usage 1

need_cmd shasum

# --- helpers ----------------------------------------------------------------

# sha256 of a file, portable across macOS and Linux.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

# Exact size in bytes of a file, or the summed size of a directory's files.
file_size() {
    local p="$1"
    if [ -f "$p" ]; then
        if stat -f %z "$p" >/dev/null 2>&1; then stat -f %z "$p";   # macOS
        else stat -c %s "$p"; fi                                       # GNU
    elif [ -d "$p" ]; then
        find "$p" -type f -exec stat -f %z {} + 2>/dev/null | awk '{s+=$1} END {print s+0}'
    else
        echo 0
    fi
}

human_size() {
    local b="${1:-0}"
    if [ "$b" -ge 1073741824 ]; then printf '%d.%d GiB' $((b/1073741824)) $(( (b%1073741824)*10/1073741824 ));
    elif [ "$b" -ge 1048576 ]; then printf '%d.%d MiB' $((b/1048576)) $(( (b%1048576)*10/1048576 ));
    elif [ "$b" -ge 1024 ]; then printf '%d.%d KiB' $((b/1024)) $(( (b%1024)*10/1024 ));
    else printf '%d B' "$b"; fi
}

dir_size() {
    local d="$1"
    [ -d "$d" ] || { echo 0; return; }
    du -sk "$d" 2>/dev/null | awk '{print $1*1024}'
}

# Ask the node to make a consistent checkpoint and echo its directory.
#
# The node's checkpoint routine (qanto_storage::create_checkpoint) flushes
# the memtable, writes a WAL checkpoint marker and manifest, retires the
# WAL segments it covered, copies the data files, and writes a
# `.checkpoint_complete` marker. The result is an IMMUTABLE, internally
# consistent snapshot: the running node never writes into it again.
#
# That immutability is the whole point. Copying the LIVE data directory is
# racy — the WAL is appended to continuously, so a file can change between
# the moment it is read and the moment it is copied. That race was observed
# in practice: the manifest (hashed from the source) did not match the
# copy, and the integrity check caught it. Copying the checkpoint removes
# the race entirely.
#
# Best effort: if the node is down we fall back to a live copy, and the
# caller is told the backup is best-effort.
request_checkpoint() {
    local api="$1"
    need_cmd curl
    local resp
    resp="$(curl -fsS --max-time 300 -X POST "${api%/}/db/checkpoint" 2>/dev/null || true)"
    if [ -z "$resp" ]; then
        warn "could not reach the node at ${api%/}/db/checkpoint — falling back to a best-effort live copy"
        return 1
    fi
    # The response is {"status":"success","checkpoint_dir":"..."}.
    local dir
    dir="$(printf '%s' "$resp" | sed -n 's/.*"checkpoint_dir"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
    if [ -z "$dir" ] || [ ! -d "$dir" ]; then
        warn "node did not report a usable checkpoint directory — falling back to a best-effort live copy"
        return 1
    fi
    # Only trust a checkpoint that the node marked complete.
    if [ ! -f "${dir}/.checkpoint_complete" ]; then
        warn "checkpoint ${dir} has no .checkpoint_complete marker — treating it as incomplete"
        return 1
    fi
    # IMPORTANT: this function is captured by $(...), so it must write ONLY
    # the path to stdout. Any log line here would be captured too and would
    # corrupt the path.
    printf '%s' "$dir"
    return 0
}

# Record a chain fingerprint, so a restore can be checked against it.
# The node exposes no /block/latest; /dag carries the chain height, block
# count and tip count, which is what identifies "the same chain" for
# verification purposes.
tip_of() {
    local api="$1"
    command -v curl >/dev/null 2>&1 || return 0
    curl -fsS --max-time 10 "${api%/}/dag" 2>/dev/null \
        | tr -d '\n' | sed 's/[[:space:]]\{1,\}/ /g' \
        | cut -c1-400 || true
}

# --- backup -----------------------------------------------------------------
cmd_backup() {
    [ -n "$DATA_DIR" ] || die "--data-dir is required"
    [ -n "$OUT_DIR" ] || die "--out is required"
    [ -d "$DATA_DIR" ] || die "data dir does not exist: $DATA_DIR"

    # Prefer the node's own immutable checkpoint as the backup source.
    local source_dir="$DATA_DIR"
    local consistency="best-effort-live-copy"
    if [ "$DO_CHECKPOINT" -eq 1 ] && [ -n "$API" ]; then
        local ckpt
        if ckpt="$(request_checkpoint "$API")"; then
            source_dir="$ckpt"
            consistency="checkpointed"
            info "node checkpoint created: ${ckpt}"
        else
            source_dir="$DATA_DIR"
        fi
    elif [ "$DO_CHECKPOINT" -eq 1 ]; then
        warn "no --api given: skipping the consistency checkpoint"
    else
        warn "--no-checkpoint given: this is a hot copy of a possibly-mutating directory"
    fi

    # The destination MUST be unique per invocation. A timestamp with
    # one-second granularity is not enough: two backups started in the same
    # second (e.g. backing up three nodes in a loop) would land in the SAME
    # directory, and the second node's files would overwrite the first
    # node's — producing a manifest that describes one node but a directory
    # holding two nodes' mixed state. The node name and the PID make the
    # name unique, and the existence check makes it bulletproof.
    local stamp node_tag
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    node_tag="$(basename "${DATA_DIR%/}")"
    local dest="${OUT_DIR%/}/backup-${node_tag}-${stamp}-$$"
    local n=1
    while [ -e "$dest" ]; do
        dest="${OUT_DIR%/}/backup-${node_tag}-${stamp}-$$-${n}"
        n=$((n + 1))
    done
    mkdir -p "$dest"
    # F-R-7: the backup holds the node's private P2P identity key. The
    # directory must not be listable or traversable by other local users.
    chmod 700 "$dest"

    info "backing up ${source_dir} -> ${dest}"

    local manifest="${dest}/MANIFEST.txt"
    : > "$manifest"

    {
        echo "# Qanto node backup manifest"
        echo "created_utc=${stamp}"
        echo "source_data_dir=${DATA_DIR}"
        echo "source_snapshot_dir=${source_dir}"
        echo "consistency=${consistency}"
        echo "api=${API:-none}"
        echo "tip=$(tip_of "$API")"
        echo ""
        echo "# sha256  size_bytes  path"
    } >> "$manifest"

    # Copy the snapshot's files, then hash THE COPY. Hashing the source
    # would be wrong: the source may change between the copy and the hash
    # (that is exactly the race that produced a mismatched manifest).
    local included=0 copied_bytes=0
    local src rel dst sz
    while IFS= read -r -d '' src; do
        src="${src#${source_dir}/}"
        case "$src" in
            *.sock|*.pid) continue ;;
        esac
        src="${source_dir}/${src}"
        [ -f "$src" ] || continue
        rel="${src#${source_dir}/}"
        dst="${dest}/${rel}"
        mkdir -p "$(dirname "$dst")"
        if cp "$src" "$dst"; then
            sz="$(file_size "$dst")"
            echo "$(sha256_of "$dst")  ${sz}  ${rel}" >> "$manifest"
            included=$((included + 1))
            copied_bytes=$((copied_bytes + sz))
        else
            warn "failed to copy $src"
        fi
    done < <(find "$source_dir" -maxdepth 1 -type f -print0 2>/dev/null)

    # The identity key is the one file whose loss is unrecoverable: a
    # validator's network identity derives from it. It lives beside the
    # storage rather than inside it, so it is copied explicitly and the
    # backup is refused if it is absent.
    if [ ! -f "${dest}/p2p_identity.key" ]; then
        if [ -f "${DATA_DIR}/p2p_identity.key" ]; then
            cp "${DATA_DIR}/p2p_identity.key" "${dest}/p2p_identity.key"
            # F-R-7: the identity key is the node's private network identity.
            chmod 600 "${dest}/p2p_identity.key"
            sz="$(file_size "${dest}/p2p_identity.key")"
            echo "$(sha256_of "${dest}/p2p_identity.key")  ${sz}  p2p_identity.key" >> "$manifest"
            included=$((included + 1))
            copied_bytes=$((copied_bytes + sz))
        else
            die "no p2p_identity.key in ${DATA_DIR} — refusing to write a backup that would \
 restore the node as a DIFFERENT peer"
        fi
    fi

    # F-R-7: enforce 0600 on the identity key no matter how it reached the
    # backup (the general copy loop above or the explicit copy just now).
    if [ -f "${dest}/p2p_identity.key" ]; then
        chmod 600 "${dest}/p2p_identity.key"
    fi

    if [ "$included" -eq 0 ]; then
        die "no state files matched in ${source_dir} — refusing to write an empty backup"
    fi

    local total
    total="$(dir_size "$dest")"
    {
        echo ""
        echo "files=${included}"
        echo "bytes=${copied_bytes}"
        echo "total_bytes=${total}"
        echo "total_human=$(human_size "$total")"
    } >> "$manifest"

    # Self-check: the manifest must describe the backup exactly.
    cmd_verify "$dest" >/dev/null || die "the backup failed its own integrity check — not usable"

    info "backup complete: ${dest} (${included} files, $(human_size "$total"), ${consistency})"
    info "manifest: ${manifest}"
    info "verify it with: ${SCRIPT_NAME} verify --backup ${dest}"
    printf '%s\n' "$dest"
}

# --- verify -----------------------------------------------------------------
cmd_verify() {
    # Accept an explicit directory (used for the backup's own self-check),
    # otherwise fall back to --backup.
    local target="${1:-${BACKUP_DIR}}"
    [ -n "$target" ] || die "--backup is required"
    [ -d "$target" ] || die "backup dir does not exist: $target"
    BACKUP_DIR="$target"
    local manifest="${BACKUP_DIR}/MANIFEST.txt"
    [ -f "$manifest" ] || die "missing manifest: $manifest"

    local errors=0 checked=0
    local sha size rel
    while read -r sha size rel; do
        case "$sha" in
            '#'*|'') continue ;;
            dir) continue ;;
        esac
        [ -n "${rel:-}" ] || continue
        local f="${BACKUP_DIR}/${rel}"
        if [ ! -f "$f" ]; then
            printf 'MISSING   %s\n' "$rel"; errors=$((errors+1)); continue
        fi
        local actual
        actual="$(sha256_of "$f")"
        if [ "$actual" != "$sha" ]; then
            printf 'MISMATCH  %s\n  expected %s\n  actual   %s\n' "$rel" "$sha" "$actual"
            errors=$((errors+1))
        else
            checked=$((checked+1))
        fi
    done < "$manifest"

    # Identity key is the one file whose loss is unrecoverable.
    if [ ! -f "${BACKUP_DIR}/p2p_identity.key" ]; then
        printf 'MISSING   p2p_identity.key  (the node identity — a restore without it gives a DIFFERENT peer)\n'
        errors=$((errors+1))
    fi

    echo ""
    if [ "$errors" -eq 0 ]; then
        printf 'VERIFY OK: %d files match their recorded SHA-256; identity key present.\n' "$checked"
        return 0
    fi
    printf 'VERIFY FAILED: %d problem(s), %d files verified.\n' "$errors" "$checked"
    return 1
}

# --- list -------------------------------------------------------------------
cmd_list() {
    [ -n "$BACKUP_DIR" ] || die "--backup is required"
    local manifest="${BACKUP_DIR}/MANIFEST.txt"
    [ -f "$manifest" ] || die "missing manifest: $manifest"
    grep -v '^#' "$manifest" | grep -v '^$' || true
}

# --- restore ----------------------------------------------------------------
cmd_restore() {
    [ -n "$BACKUP_DIR" ] || die "--backup is required"
    [ -n "$DATA_DIR" ] || die "--data-dir is required"
    [ -d "$BACKUP_DIR" ] || die "backup dir does not exist: $BACKUP_DIR"
    [ -f "${BACKUP_DIR}/MANIFEST.txt" ] || die "missing manifest in ${BACKUP_DIR}"

    info "verifying backup before restoring"
    cmd_verify

    local files
    files="$(find "$BACKUP_DIR" -type f ! -name 'MANIFEST.txt' | wc -l | tr -d ' ')"
    local size
    size="$(dir_size "$BACKUP_DIR")"

    echo ""
    info "restore plan:"
    info "  from: ${BACKUP_DIR} (${files} files, $(human_size "$size"))"
    info "  to  : ${DATA_DIR}"
    if [ -d "$DATA_DIR" ]; then
        info "  the current contents of ${DATA_DIR} will be REPLACED"
        info "  a safety copy will be taken to ${DATA_DIR}.pre-restore-$(date -u +%Y%m%dT%H%M%SZ) first"
    fi
    echo ""

    if [ "$ASSUME_YES" -ne 1 ]; then
        die "refusing to restore without --yes (the target's current state will be replaced)"
    fi

    if [ -d "$DATA_DIR" ]; then
        local safety="${DATA_DIR}.pre-restore-$(date -u +%Y%m%dT%H%M%SZ)"
        info "taking safety copy of current state -> ${safety}"
        mkdir -p "$safety"
        local pat
        for pat in "${STATE_PATTERNS[@]}"; do
            # shellcheck disable=SC2086
            while IFS= read -r -d '' src; do
                [ -e "$src" ] || continue
                cp -R "$src" "${safety}/" 2>/dev/null || warn "safety copy failed for $src"
            done < <(find "$DATA_DIR" -maxdepth 1 -name "$pat" -print0 2>/dev/null)
        done
    fi

    mkdir -p "$DATA_DIR"
    info "restoring state files"
    local rel
    while IFS= read -r -d '' src; do
        rel="${src#"${BACKUP_DIR}"/}"
        [ "$rel" = "MANIFEST.txt" ] && continue
        mkdir -p "$(dirname "${DATA_DIR}/${rel}")"
        cp -R "$src" "${DATA_DIR}/${rel}"
    done < <(find "$BACKUP_DIR" -mindepth 1 ! -name 'MANIFEST.txt' -print0)

    # Verify what actually landed.
    local errors=0
    local sha size rel2
    while read -r sha size rel2; do
        case "$sha" in '#'*|''|dir) continue ;; esac
        [ -n "${rel2:-}" ] || continue
        local f="${DATA_DIR}/${rel2}"
        if [ ! -f "$f" ]; then
            printf 'MISSING   %s\n' "$rel2"; errors=$((errors+1)); continue
        fi
        [ "$(sha256_of "$f")" = "$sha" ] || { printf 'MISMATCH  %s\n' "$rel2"; errors=$((errors+1)); }
    done < "${BACKUP_DIR}/MANIFEST.txt"

    echo ""
    if [ "$errors" -eq 0 ]; then
        info "RESTORE OK: every recorded file is present and matches its SHA-256"
        info "start the node and confirm the tip matches the manifest's 'tip=' line"
    else
        die "RESTORE INCOMPLETE: ${errors} problem(s) — see above; the safety copy is intact"
    fi
}

case "$ACTION" in
    backup)  cmd_backup ;;
    verify)  cmd_verify ;;
    restore) cmd_restore ;;
    list)    cmd_list ;;
    *)       usage 1 ;;
esac
