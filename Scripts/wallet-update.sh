#!/usr/bin/env bash
# Qanto wallet updater — driven by the in-app Settings ▸ Updates panel.
#
# Modes:
#   pull    git fetch + fast-forward pull ONLY when the working tree is clean,
#           then rebuild + reinstall. Refuses to touch a dirty tree.
#   rebuild rebuild + reinstall from the current checkout (no network).
#
# Never stashes, resets, or discards local work. On success the app bundle in
# /Applications is replaced; the running instance keeps running until the user
# clicks Relaunch in the app (or quits it manually).
set -uo pipefail

MODE="${1:-rebuild}"
REPO="${QANTO_REPO:-$(cd "$(dirname "$0")/.." && pwd)}"
WALLET="$REPO/qanto-desktop-wallet"
BUNDLE="$WALLET/target/release/bundle/macos/qanto.app"
APP="/Applications/qanto.app"

cd "$REPO" || { echo "FAIL: cannot cd to $REPO"; exit 1; }

step() { echo; echo "== $1"; }
fail() { echo "FAIL: $1"; exit 1; }

echo "qanto wallet update — mode=$MODE repo=$REPO"
echo "started $(date '+%Y-%m-%d %H:%M:%S')"

case "$MODE" in
  pull)
    step "git preflight"
    DIRTY=$(git status --porcelain | wc -l | tr -d ' ')
    if [ "$DIRTY" != "0" ]; then
      echo "working tree has $DIRTY uncommitted change(s) — refusing to pull."
      echo "Commit or stash them first; local work is never discarded automatically."
      exit 2
    fi
    git fetch --quiet origin || fail "git fetch failed (network or credentials)"
    git pull --ff-only || fail "pull is not a fast-forward — manual merge required"
    echo "now at $(git rev-parse --short HEAD) ($(git log -1 --format=%s))"
    ;;
  rebuild)
    step "rebuild from current checkout (no network)"
    ;;
  *)
    fail "unknown mode $MODE (expected pull or rebuild)"
    ;;
esac

step "node binary (fleet copy)"
bash "$REPO/Scripts/testnet/fleet-build.sh" || fail "node build failed"

step "wallet app bundle"
(
  cd "$WALLET" || exit 1
  npm run tauri build -- --bundles app
) || fail "tauri build failed"

[ -d "$BUNDLE" ] || fail "bundle not produced at $BUNDLE"

step "install to /Applications"
rm -rf "$APP.old"
if [ -d "$APP" ]; then mv "$APP" "$APP.old"; fi
ditto "$BUNDLE" "$APP" || {
  rm -rf "$APP"
  [ -d "$APP.old" ] && mv "$APP.old" "$APP"
  fail "ditto install failed (previous bundle restored)"
}
rm -rf "$APP.old"

echo
echo "DONE: update installed. Use Relaunch in the app, or quit and reopen it."
echo "finished $(date '+%Y-%m-%d %H:%M:%S')"
