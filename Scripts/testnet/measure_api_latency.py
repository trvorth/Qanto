#!/usr/bin/env python3
"""
Measures the node API's hot-path latency.

The desktop wallet's watchdog polls /stats on a timer, so /stats latency is
an operational hot path, not just a benchmark curiosity. This measures every
endpoint the wallet touches, at whatever block rate the chain is running.

Usage:
    measure_api_latency.py [samples] [interval_secs] [api_base]

Prints p50/p95/p99/max per endpoint and flags any endpoint whose p95 exceeds
the 100 ms bar.
"""
import json
import os
import statistics
import sys
import time
import urllib.error
import urllib.request

SAMPLES = int(sys.argv[1]) if len(sys.argv) > 1 else 100
INTERVAL = float(sys.argv[2]) if len(sys.argv) > 2 else 0.2
BASE = sys.argv[3] if len(sys.argv) > 3 else "http://127.0.0.1:8081"

ENDPOINTS = ["/stats", "/dag", "/health", "/mempool", "/peers", "/metrics"]
BAR_MS = 100.0


def fetch(path):
    t0 = time.perf_counter()
    try:
        with urllib.request.urlopen(f"{BASE}{path}", timeout=30) as r:
            body = r.read()
            code = r.status
    except urllib.error.HTTPError as e:
        body = e.read()
        code = e.code
    except Exception as e:  # noqa: BLE001
        return None, f"{type(e).__name__}: {e}", 0
    dt = (time.perf_counter() - t0) * 1000.0
    return dt, None, code


def pct(vals, p):
    if not vals:
        return float("nan")
    s = sorted(vals)
    k = min(len(s) - 1, max(0, int(round(p * len(s))) - 1))
    return s[k]


def main():
    print(f"API base: {BASE}")
    print(f"{SAMPLES} samples x {len(ENDPOINTS)} endpoints, {INTERVAL}s apart "
          f"(~{SAMPLES*INTERVAL:.0f}s per endpoint round)")
    results = {e: [] for e in ENDPOINTS}
    errors = {e: [] for e in ENDPOINTS}
    codes = {e: set() for e in ENDPOINTS}

    for i in range(SAMPLES):
        for e in ENDPOINTS:
            dt, err, code = fetch(e)
            codes[e].add(code)
            if err:
                errors[e].append(err)
            else:
                results[e].append(dt)
        if i < SAMPLES - 1:
            time.sleep(INTERVAL)

    print()
    worst = 0.0
    for e in ENDPOINTS:
        v = results[e]
        if not v:
            print(f"  {e:12} NO SUCCESSFUL SAMPLES  errors={len(errors[e])} "
                  f"codes={sorted(codes[e])}")
            if errors[e]:
                print(f"       first error: {errors[e][0]}")
            continue
        p50, p95, p99 = pct(v, 0.50), pct(v, 0.95), pct(v, 0.99)
        mx = max(v)
        over = sum(1 for x in v if x > BAR_MS)
        flag = "FAIL" if p95 > BAR_MS else "ok"
        worst = max(worst, p95)
        print(f"  {e:12} n={len(v):4d} p50={p50:7.2f}ms p95={p95:7.2f}ms "
              f"p99={p99:7.2f}ms max={mx:8.2f}ms  >{BAR_MS:.0f}ms: {over}  [{flag}]"
              + (f"  errors={len(errors[e])}" if errors[e] else ""))

    print()
    print(f"worst p95 across endpoints: {worst:.2f}ms  (bar: <{BAR_MS:.0f}ms)")
    return 0 if worst <= BAR_MS else 1


if __name__ == "__main__":
    sys.exit(main())
