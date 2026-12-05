#!/usr/bin/env python3
"""
P2.1.3 — storage-growth measurement on a live node.

Samples the node's data directory over a window and derives:
  * live bytes per block (segments + WAL), and
  * the annual projection at the chain's ACTUAL block rate.

The checkpoint directories are full copies of the segment files and are
accounted separately, because they are a RETAINED ROLLBACK COPY rather than
live chain state -- but they are real disk consumption, so they are reported
too and included in the total projection.
"""
import json
import os
import subprocess
import sys
import time
import urllib.request

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
NODE = os.environ.get("QANTO_STORAGE_NODE_DIR", f"{REPO}/.testnet/data/rpcnode")
API = os.environ.get("QANTO_STORAGE_API", "http://127.0.0.1:8081")
SAMPLES = int(sys.argv[1]) if len(sys.argv) > 1 else 6
INTERVAL = float(sys.argv[2]) if len(sys.argv) > 2 else 60.0


def block_count():
    with urllib.request.urlopen(f"{API}/dag", timeout=8) as r:
        return json.load(r)["block_count"]


def sizes():
    live = wal = ckpt = 0
    live_files = {}
    for name in os.listdir(NODE):
        p = os.path.join(NODE, name)
        try:
            if os.path.isdir(p) and name.startswith("checkpoint_"):
                ckpt += sum(os.path.getsize(os.path.join(p, f)) for f in os.listdir(p)
                            if os.path.isfile(os.path.join(p, f)))
            elif os.path.isfile(p):
                if name.startswith("wal-"):
                    wal += os.path.getsize(p)
                elif name.startswith("segment_"):
                    live += os.path.getsize(p)
                    live_files[name] = os.path.getsize(p)
        except OSError:
            pass
    return live, wal, ckpt, live_files


def main():
    print(f"node dir: {NODE}")
    print(f"sampling {SAMPLES} times, {INTERVAL:.0f}s apart…")
    rows = []
    for i in range(SAMPLES):
        live, wal, ckpt, files = sizes()
        bc = block_count()
        rows.append((bc, live, wal, ckpt, files))
        print(f"  t{i}: blocks={bc:6d}  segments={live/2**20:8.1f} MiB  "
              f"wal={wal/2**20:7.1f} MiB  checkpoints={ckpt/2**20:8.1f} MiB  "
              f"total={(live+wal+ckpt)/2**20:8.1f} MiB")
        if i < SAMPLES - 1:
            time.sleep(INTERVAL)

    b0, l0, w0, c0, f0 = rows[0]
    b1, l1, w1, c1, f1 = rows[-1]
    dblocks = b1 - b0
    window_secs = INTERVAL * (SAMPLES - 1)

    print()
    print(f"=== window: {dblocks} blocks, {window_secs:.0f}s ===")
    if dblocks > 0:
        print(f"  chain rate                : {window_secs/dblocks*1000:.0f} ms/block")
        print(f"  segments delta            : {(l1-l0)/2**20:+.1f} MiB")
        print(f"  WAL delta                 : {(w1-w0)/2**20:+.1f} MiB")
        print(f"  checkpoints delta         : {(c1-c0)/2**20:+.1f} MiB")
        print("  NOTE: the segment and checkpoint deltas are DISCRETE events (a new")
        print("        segment file written and an old one retired; a checkpoint")
        print("        directory created), not continuous per-block growth. The")
        print("        per-block rate below is therefore derived from the chain's")
        print("        LIFETIME totals, which average over every rotation.")

    # ---- the sound derivation: lifetime totals -------------------------------
    bc = b1
    live_total = l1 + w1
    total_all = l1 + w1 + c1
    live_per_block = live_total / bc
    ckpt_per_block = c1 / bc
    total_per_block = total_all / bc
    blocks_per_year = 365.25 * 24 * 3600  # at the 1s target
    live_year = live_per_block * blocks_per_year
    ckpt_year = ckpt_per_block * blocks_per_year
    total_year = total_per_block * blocks_per_year

    print()
    print(f"=== lifetime totals at block {bc} ===")
    print(f"  segments                  : {l1/2**20:8.1f} MiB ({len(f1)} files)")
    print(f"  WAL                       : {w1/2**20:8.1f} MiB")
    print(f"  live (segments + WAL)     : {live_total/2**20:8.1f} MiB  => {live_per_block/1024:.1f} KiB/block")
    print(f"  retained checkpoints      : {c1/2**20:8.1f} MiB  => {ckpt_per_block/1024:.1f} KiB/block")
    print(f"  TOTAL on disk             : {total_all/2**20:8.1f} MiB  => {total_per_block/1024:.1f} KiB/block")
    print()
    print(f"  projection at the 1 s target ({blocks_per_year/1e6:.2f} M blocks/year):")
    print(f"    live (segments + WAL)   : {live_year/1e12:.3f} TB/year  = {live_year/1e9:.0f} GB/year "
          f"=> {live_year/1e9/10:.0f}x over the 10 GB criterion")
    print(f"    retained checkpoints    : {ckpt_year/1e12:.3f} TB/year")
    print(f"    TOTAL on disk           : {total_year/1e12:.3f} TB/year  = {total_year/1e9:.0f} GB/year "
          f"=> {total_year/1e9/10:.0f}x over")
    print()
    print(f"  checkpoints as a share of all storage: {100*c1/total_all:.0f}%")
    return 0


if __name__ == "__main__":
    sys.exit(main())
