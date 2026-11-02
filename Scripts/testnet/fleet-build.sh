#!/usr/bin/env bash
# Build the qanto NODE binary and install it at $FLEET/bin/qanto-node.
#
# WHY THIS EXISTS: the desktop wallet's Tauri build writes its own `qanto`
# executable into the shared workspace target dir (tauri.conf.json
# mainBinaryName), clobbering the node binary at target/release/qanto. The
# fleet scripts therefore must never launch from that path directly — they
# launch the verified copy installed here. Re-run this after every node build.
set -euo pipefail

FLEET="${FLEET_DIR:-$HOME/.hermes/testnet-fleet}"
REPO="${QANTO_REPO:-$(cd "$(dirname "$0")/../.." && pwd)}"
DEST_DIR="$FLEET/bin"
DEST="$DEST_DIR/qanto-node"
SRC="$REPO/target/release/qanto"

cd "$REPO"

# Force a relink: cargo judges the artifact fresh by fingerprint even when a
# foreign build (the wallet) replaced the file at this path.
rm -f "$SRC"
cargo build --release -p qanto

if [ ! -x "$SRC" ]; then
  echo "ERROR: node build did not produce $SRC" >&2
  exit 1
fi

# Guard: refuse to install something that is not the node binary. Use grep -c
# (reads all input; grep -q would SIGPIPE strings and, under pipefail, report
# a false failure).
MARKER_COUNT=$(strings -a "$SRC" | grep -c "Qanto node" || true)
if [ "$MARKER_COUNT" -lt 1 ]; then
  echo "ERROR: $SRC does not look like the qanto node binary." >&2
  echo "If a wallet build raced this script, rebuild: cargo build --release -p qanto" >&2
  exit 1
fi

mkdir -p "$DEST_DIR"
cp "$SRC" "$DEST.tmp"
chmod +x "$DEST.tmp"
mv "$DEST.tmp" "$DEST"
echo "installed node binary: $DEST"
