#!/usr/bin/env python3
"""
P3.2.3 — mempool propagation measurement, Procedure A (log-based) from
Docs/measurement-protocol-P3.2.3-P1.2.2.md.

Sends N real transfers from the rpcnode (origin) and, for each, derives the
delay from the origin's publish marker to each peer's decode marker, using the
per-tx INFO markers the protocol identifies as reliable:

  origin : "Broadcasting transaction <txid>"       (p2p.rs — after local insert)
  peer   : "Processing transaction message: <txid>" (p2p.rs — before insert)

The peer marker is a LOWER BOUND on propagation (it fires before the peer's
mempool insert). The criterion is "<500 ms; transactions reach 90% of nodes
within 500 ms", i.e. both peers must see the tx within 500 ms.

Only log bytes produced AFTER the run starts are parsed, so earlier events
cannot pollute the sample.
"""
import json
import os
import re
import subprocess
import sys
import time
import urllib.request

def _find_repo_root(start):
    """Walk up from this file until the directory holding Cargo.toml is found."""
    d = os.path.abspath(start)
    while True:
        if os.path.exists(os.path.join(d, "Cargo.toml")):
            return d
        parent = os.path.dirname(d)
        if parent == d:
            raise SystemExit("FATAL: could not locate the repository root (no Cargo.toml above this file)")
        d = parent


REPO = _find_repo_root(os.path.dirname(os.path.abspath(__file__)))
TESTNET = os.environ.get("QANTO_TESTNET_DIR", f"{REPO}/.testnet")
LOGS = {
    "rpcnode": f"{REPO}/logs/testnet/rpcnode.log",
    "bootnode": f"{REPO}/logs/testnet/bootnode.log",
    "validator1": f"{REPO}/logs/testnet/validator1.log",
}
WALLET_BIN = f"{REPO}/target/release/qantowallet"
RPC_API = "http://127.0.0.1:8081"
N = int(sys.argv[1]) if len(sys.argv) > 1 else 30

TS = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?)Z")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def parse_ts(line):
    m = TS.match(ANSI.sub("", line))
    if not m:
        return None
    s = m.group(1)
    if "." in s:
        head, frac = s.split(".")
        frac = (frac + "000000")[:6]
        s = f"{head}.{frac}"
    import datetime
    return datetime.datetime.fromisoformat(s).timestamp()


def offsets():
    out = {}
    for name, path in LOGS.items():
        try:
            out[name] = os.path.getsize(path)
        except OSError:
            out[name] = 0
    return out


def read_new(path, start):
    try:
        with open(path, "rb") as f:
            f.seek(start)
            return f.read().decode("utf-8", "replace")
    except OSError:
        return ""


def wallet_addr(path):
    with open(path) as f:
        m = re.search(r"Public Address:\s*([0-9a-f]{64})", f.read())
    return m.group(1)


def send(receiver, amount):
    env = dict(os.environ)
    env["WALLET_PASSWORD"] = ""
    env["QANTO_ALLOW_INSECURE_EMPTY_PASSWORD"] = "1"
    out = subprocess.run(
        [WALLET_BIN, "send", receiver, str(amount),
         "--wallet", f"{TESTNET}/shared/rpcnode.wallet.key",
         "--api-url", RPC_API.replace("http://", ""),
         "--node-url", "127.0.0.1:50051",
         "--p2p-discovery", "false", "--p2p-port", "38093"],
        capture_output=True, text=True, env=env, timeout=60)
    blob = out.stdout + out.stderr
    m = re.search(r"tx id:\s*([0-9a-f]{64})", blob)
    return m.group(1) if m else None, blob


def main():
    if not os.path.exists(WALLET_BIN):
        print(f"FATAL: wallet binary missing: {WALLET_BIN}")
        return 2
    receiver = wallet_addr(f"{TESTNET}/shared/bootnode.wallet_info.txt")

    start = offsets()
    txids = []
    print(f"submitting {N} transfers from the rpcnode (origin) -> {receiver[:16]}…")
    for i in range(N):
        txid, blob = send(receiver, 1000000)
        if not txid:
            print(f"  tx {i}: SUBMIT FAILED: {blob.strip()[-200:]}")
            continue
        txids.append(txid)
        print(f"  tx {i}: {txid}")
        # Wait for this tx to be MINED before sending the next one. Otherwise
        # the wallet re-selects the SAME UTXO while the previous transfer is
        # still pending and the mempool rejects it ("UTXO conflict with
        # pending transaction") -- which is what limited an initial 30-tx run
        # to 5 successes.
        mined = False
        for _ in range(40):
            try:
                with urllib.request.urlopen(f"{RPC_API}/tx/{txid}", timeout=5) as r:
                    if int(json.load(r).get("block_height") or 0) > 0:
                        mined = True
                        break
            except Exception:
                pass
            time.sleep(0.5)
        if not mined:
            print(f"  tx {i}: WARNING - not mined within 20s; continuing")
        time.sleep(0.2)

    print(f"waiting 8s for propagation to settle…")
    time.sleep(8)

    chunks = {name: read_new(path, start[name]) for name, path in LOGS.items()}
    # index: txid -> {node: timestamp}
    marks = {}
    for name, text in chunks.items():
        for line in text.split("\n"):
            ts = parse_ts(line)
            if ts is None:
                continue
            clean = ANSI.sub("", line)
            m = re.search(r"Broadcasting transaction ([0-9a-f]{64})", clean)
            if m:
                marks.setdefault(m.group(1), {}).setdefault(f"{name}:publish", ts)
                continue
            m = re.search(r"Processing transaction message: ([0-9a-f]{64})", clean)
            if m:
                marks.setdefault(m.group(1), {}).setdefault(f"{name}:process", ts)

    rows = []
    missing = 0
    for txid in txids:
        mm = marks.get(txid, {})
        origin = mm.get("rpcnode:publish")
        if origin is None:
            missing += 1
            continue
        row = {"txid": txid, "origin_publish": origin}
        for peer in ("bootnode", "validator1"):
            pt = mm.get(f"{peer}:process")
            row[peer] = None if pt is None else (pt - origin) * 1000.0
        rows.append(row)

    print()
    print(f"=== results: {len(rows)} of {len(txids)} transfers had an origin publish marker"
          f" ({missing} missing) ===")
    if not rows:
        print("NO DATA — the log markers did not fire; see the protocol for fallback procedures")
        return 1

    print(f"{'tx':18} {'bootnode ms':>14} {'validator1 ms':>14} {'both<=500ms':>13}")
    both_ok = 0
    for r in rows:
        b = r["bootnode"]; v = r["validator1"]
        ok = (b is not None and v is not None and b <= 500 and v <= 500)
        both_ok += 1 if ok else 0
        print(f"  {r['txid'][:16]:16} "
              f"{('%.1f' % b) if b is not None else 'MISSING':>14} "
              f"{('%.1f' % v) if v is not None else 'MISSING':>14} "
              f"{('YES' if ok else 'no'):>13}")

    def dist(vals, label):
        vals = sorted(v for v in vals if v is not None)
        if not vals:
            print(f"  {label}: no samples")
            return None
        n = len(vals)
        p95 = vals[min(n - 1, int(n * 0.95))]
        print(f"  {label}: n={n} min={vals[0]:.1f}ms p50={vals[n//2]:.1f}ms "
              f"p95={p95:.1f}ms max={vals[-1]:.1f}ms  >500ms: {sum(1 for v in vals if v > 500)}")
        return vals

    print()
    dist([r["bootnode"] for r in rows], "origin publish -> bootnode decode ")
    dist([r["validator1"] for r in rows], "origin publish -> validator1 decode")
    per_tx_max = [max(v for v in (r["bootnode"], r["validator1"]) if v is not None)
                  for r in rows if r["bootnode"] is not None and r["validator1"] is not None]
    dist(per_tx_max, "origin publish -> SLOWEST peer   ")
    print()
    n_both = len(per_tx_max)
    within = sum(1 for v in per_tx_max if v <= 500)
    print(f"  criterion: transactions reaching BOTH peers (100% of nodes) within 500 ms")
    print(f"            {within}/{n_both} = {100*within/max(1,n_both):.1f}%")
    print(f"            (the criterion asks for >=90% of nodes)")
    verdict = "PASS" if n_both and within >= 0.9 * n_both else "FAIL"
    print(f"  VERDICT: {verdict}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
