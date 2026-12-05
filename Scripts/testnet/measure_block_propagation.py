#!/usr/bin/env python3
"""
P2.2.2 — block propagation measurement ("mine -> add").

For every block the chain produced, this derives the delay from the PRODUCER
adding it to its own DAG to each PEER adding it after receipt over P2P.

Markers (both INFO, host clock, microsecond precision):
  origin : "SOLO MINER: Block <id> successfully added to DAG"   (qantodag.rs, the producer's own add)
  peer   : "Block <id> successfully added to DAG via P2P"        (node.rs, the receiver's add)
  peer   : "Processing block message: <id>"                     (p2p.rs, the receiver's decode, BEFORE add)

Only log bytes produced after the run starts are parsed, so earlier blocks
cannot pollute the sample. The chain is left alone; this is read-only.
"""
import datetime
import os
import re
import sys
import time

def _find_repo_root(start):
    d = os.path.abspath(start)
    while True:
        if os.path.exists(os.path.join(d, "Cargo.toml")):
            return d
        parent = os.path.dirname(d)
        if parent == d:
            raise SystemExit("FATAL: repository root not found")
        d = parent

REPO = _find_repo_root(os.path.dirname(os.path.abspath(__file__)))
LOGS = {
    "bootnode": f"{REPO}/logs/testnet/bootnode.log",
    "validator1": f"{REPO}/logs/testnet/validator1.log",
    "rpcnode": f"{REPO}/logs/testnet/rpcnode.log",
}
WINDOW_SECS = int(sys.argv[1]) if len(sys.argv) > 1 else 120

ANSI = re.compile(r"\x1b\[[0-9;]*m")
TS = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?)Z")
SOLO = re.compile(r"SOLO MINER: Block ([0-9a-f]{64}) successfully added to DAG")
VIAP2P = re.compile(r"Block ([0-9a-f]{64}) successfully added to DAG via P2P")
RECV = re.compile(r"Processing block message: ([0-9a-f]{64})")


def parse_ts(line):
    m = TS.match(ANSI.sub("", line))
    if not m:
        return None
    s = m.group(1)
    if "." in s:
        head, frac = s.split(".")
        s = f"{head}.{(frac + '000000')[:6]}"
    return datetime.datetime.fromisoformat(s).timestamp()


def offsets():
    out = {}
    for name, path in LOGS.items():
        try:
            out[name] = os.path.getsize(path)
        except OSError:
            out[name] = 0
    return out


def main():
    start = offsets()
    print(f"observing the fleet for {WINDOW_SECS}s (read-only)…")
    time.sleep(WINDOW_SECS)

    # commit[txid][node] = ts the node's DAG accepted the block
    # recv[txid][node]   = ts the node decoded the block off the wire
    #
    # NOTE: the "SOLO MINER: Block ... successfully added to DAG" marker is
    # logged inside the SHARED add_block success path, so EVERY node that
    # commits a block logs it -- not only the producer. The origin of a block
    # is therefore the node with the EARLIEST commit, not a fixed node.
    commit = {}
    recv = {}
    for name, path in LOGS.items():
        try:
            with open(path, "rb") as f:
                f.seek(start[name])
                text = f.read().decode("utf-8", "replace")
        except OSError:
            continue
        for line in text.split("\n"):
            ts = parse_ts(line)
            if ts is None:
                continue
            clean = ANSI.sub("", line)
            m = SOLO.search(clean)
            if m:
                commit.setdefault(m.group(1), {}).setdefault(name, ts)
                continue
            m = RECV.search(clean)
            if m:
                recv.setdefault(m.group(1), {})[name] = ts

    rows = []
    for txid, per_node in commit.items():
        if len(per_node) < 2:
            continue
        onode = min(per_node, key=lambda n: per_node[n])
        ots = per_node[onode]
        for pnode, pts in per_node.items():
            if pnode == onode:
                continue
            rows.append({
                "txid": txid, "origin": onode, "peer": pnode,
                "add_ms": (pts - ots) * 1000.0,
                "recv_ms": (recv.get(txid, {}).get(pnode, ots) - ots) * 1000.0,
            })

    print(f"\n=== {len(commit)} blocks committed on >=2 nodes, {len(rows)} first-commit -> other-commit events ===")
    if not rows:
        print("NO DATA")
        return 1

    rows.sort(key=lambda r: r["add_ms"])
    def dist(key, label):
        vals = sorted(r[key] for r in rows)
        n = len(vals)
        p95 = vals[min(n - 1, int(n * 0.95))]
        print(f"  {label}: n={n} min={vals[0]:.0f}ms p50={vals[n//2]:.0f}ms "
              f"p95={p95:.0f}ms p99={vals[min(n-1,int(n*0.99))]:.0f}ms max={vals[-1]:.0f}ms "
              f"| >1000ms: {sum(1 for v in vals if v > 1000)}")
        return vals

    dist("recv_ms", "producer add -> peer DECODE ")
    vals = dist("add_ms", "producer add -> peer ADD    ")
    print()
    worst = sorted(rows, key=lambda r: -r["add_ms"])[:8]
    print("  slowest producer->peer adds:")
    for r in worst:
        print(f"    {r['txid'][:16]} {r['origin']:11} -> {r['peer']:11} "
              f"decode {r['recv_ms']:7.0f}ms  add {r['add_ms']:7.0f}ms")
    print()
    within = sum(1 for v in vals if v <= 1000)
    print(f"  criterion: p95 < 1s at 100 peers. At 3 nodes: p95 = {vals[min(len(vals)-1,int(len(vals)*0.95))]:.0f} ms, "
          f"{within}/{len(vals)} = {100*within/len(vals):.1f}% within 1 s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
