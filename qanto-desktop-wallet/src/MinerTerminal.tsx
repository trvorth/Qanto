import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { MiningEndpoint } from "./nodes";
import { formatQnto, type MiningStatus } from "./workers";

/**
 * Miner terminal — a peakminer-style live monitor for Qanto miners.
 *
 * Every number below is real: it is polled from each node's `/mining` and
 * `/stats` endpoints (blocks, candidates, height, peers, uptime, rewards)
 * and from the chain's `/explorer/stats` (difficulty, block interval, luck
 * windows). Qanto's decoupled producer is block-production based rather than
 * a GPU hash-loop, so the table reports production metrics instead of
 * fabricated GPU temperatures/power — the layout, banding, event log and
 * totals mirror the reference monitor.
 */

type RawStats = Record<string, unknown>;

type MinerRow = {
  index: number;
  name: string;
  apiAddr: string;
  ok: boolean;
  status: MiningStatus | null;
  stats: RawStats | null;
  latencyMs: number | null;
};

type LogLine = {
  at: number;
  tone: "ok" | "info" | "warn";
  text: string;
};

type Trace = {
  blocksMined: number;
  height: number;
};

const POLL_MS = 1200;
const MAX_LOG = 60;

function numeric(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function stamp(at: number): string {
  const d = new Date(at * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(
    d.getMinutes(),
  )}:${p(d.getSeconds())}`;
}

function duration(totalSeconds: number | null): string {
  if (totalSeconds == null || totalSeconds <= 0) return "—";
  const s = Math.floor(totalSeconds % 60);
  const m = Math.floor((totalSeconds / 60) % 60);
  const h = Math.floor(totalSeconds / 3600);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(h)}h ${p(m)}m ${p(s)}s`;
}

function count(n: number | null): string {
  if (n == null) return "—";
  return n.toLocaleString("en-US");
}

function percent(n: number | null, digits = 1): string {
  if (n == null || !Number.isFinite(n)) return "—";
  return `${n.toFixed(digits)}%`;
}

/** Compact magnitude for large chain constants (difficulty, etc.). */
function magnitude(n: number | null): string {
  if (n == null || !Number.isFinite(n)) return "—";
  const abs = Math.abs(n);
  if (abs >= 1e12) return `${(n / 1e12).toFixed(2)}T`;
  if (abs >= 1e9) return `${(n / 1e9).toFixed(2)}G`;
  if (abs >= 1e6) return `${(n / 1e6).toFixed(2)}M`;
  if (abs >= 1e3) return `${(n / 1e3).toFixed(2)}K`;
  return n.toFixed(0);
}

export type MinerTerminalProps = {
  endpoints: MiningEndpoint[];
  online: boolean;
};

export default function MinerTerminal({ endpoints, online }: MinerTerminalProps) {
  const [rows, setRows] = useState<MinerRow[]>([]);
  const [chain, setChain] = useState<RawStats | null>(null);
  const [log, setLog] = useState<LogLine[]>([]);
  const [tick, setTick] = useState(0);
  const [stale, setStale] = useState(false);
  const trace = useRef<Map<string, Trace>>(new Map());
  const logRef = useRef<HTMLDivElement | null>(null);

  const poll = useCallback(async () => {
    const results = await Promise.all(
      endpoints.map(async (endpoint, index) => {
        const started = performance.now();
        try {
          const [status, stats] = await Promise.all([
            invoke<MiningStatus>("get_mining_status_at", { apiAddr: endpoint.apiAddr }),
            invoke<RawStats>("get_node_stats", { apiAddr: endpoint.apiAddr }),
          ]);
          return {
            index,
            name: endpoint.region,
            apiAddr: endpoint.apiAddr,
            ok: true,
            status,
            stats,
            latencyMs: Math.round(performance.now() - started),
          } satisfies MinerRow;
        } catch {
          return {
            index,
            name: endpoint.region,
            apiAddr: endpoint.apiAddr,
            ok: false,
            status: null,
            stats: null,
            latencyMs: null,
          } satisfies MinerRow;
        }
      }),
    );

    let nextChain: RawStats | null = null;
    try {
      nextChain = await invoke<RawStats>("get_explorer_stats", { apiAddr: null });
    } catch {
      nextChain = null;
    }

    setRows(results);
    setChain(nextChain);
    setStale(results.every((row) => !row.ok));
    setTick((n) => n + 1);

    // Derive the event log from real transitions only: a node's block counter
    // increasing (a block was produced) and the chain tip advancing (new job).
    const now = Math.floor(Date.now() / 1000);
    const additions: LogLine[] = [];
    const newJobs = new Set<number>();
    for (const row of results) {
      if (!row.ok || !row.status) continue;
      const previous = trace.current.get(row.apiAddr);
      const mined = row.status.blocks_mined;
      const height = numeric(row.stats?.latest_block_height) ?? 0;
      if (previous && mined > previous.blocksMined) {
        const produced = mined - previous.blocksMined;
        additions.push({
          at: now,
          tone: "ok",
          text: `accepted   ${row.name.padEnd(10)} +${produced} block${produced === 1 ? "" : "s"}  height ${height.toLocaleString(
            "en-US",
          )}  lat ${row.latencyMs ?? "—"}ms  effort ${percent(
            row.status.candidates_created > 0
              ? (row.status.blocks_mined / row.status.candidates_created) * 100
              : null,
          )}`,
        });
      }
      if (previous && height > previous.height) {
        // One "new job" line per poll, even when several nodes advanced in the
        // same tick (the tip is shared).
        newJobs.add(height);
      }
      trace.current.set(row.apiAddr, { blocksMined: mined, height });
    }
    if (newJobs.size > 0) {
      additions.unshift({
        at: now,
        tone: "info",
        text: `INFO new job ${Math.max(...newJobs).toLocaleString("en-US")}`,
      });
    }
    if (additions.length > 0) {
      setLog((current) => [...current, ...additions].slice(-MAX_LOG));
    }
  }, [endpoints]);

  useEffect(() => {
    void poll();
    const timer = window.setInterval(() => void poll(), POLL_MS);
    return () => window.clearInterval(timer);
  }, [poll]);

  useEffect(() => {
    const node = logRef.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [log]);

  const aggregate = useMemo(() => {
    const live = rows.filter((row) => row.ok && row.status);
    const totalBlocks = live.reduce((sum, row) => sum + (row.status?.blocks_mined ?? 0), 0);
    const totalCandidates = live.reduce((sum, row) => sum + (row.status?.candidates_created ?? 0), 0);
    const totalRewards = live.reduce((sum, row) => {
      const value = row.status?.rewards_mined_base_units;
      if (!value) return sum;
      try {
        return sum + Number(BigInt(value));
      } catch {
        return sum;
      }
    }, 0);
    // `/explorer/stats` carries chain aggregates; `/stats` carries the
    // per-node rate + identity. Prefer the node's live document.
    const nodeStats = live.find((row) => row.stats)?.stats ?? null;
    const blocksPerMinute =
      numeric(nodeStats?.blocks_last_minute) ?? numeric(chain?.blocks_last_minute);
    const intervalMs =
      numeric(nodeStats?.avg_block_interval) != null
        ? (numeric(nodeStats?.avg_block_interval) as number) * 1000
        : numeric(chain?.avg_block_interval_ms);
    const ageSecs = numeric(chain?.latest_block_age_secs);
    const difficulty = numeric(chain?.difficulty);
    const chainId = numeric(nodeStats?.chain_id) ?? numeric(chain?.chain_id);
    return {
      live: live.length,
      totalBlocks,
      totalCandidates,
      skipped: Math.max(0, totalCandidates - totalBlocks),
      efficiency: totalCandidates > 0 ? (totalBlocks / totalCandidates) * 100 : null,
      totalRewards,
      blocksPerMinute,
      intervalMs,
      ageSecs,
      difficulty,
      chainId,
    };
  }, [rows, chain]);

  const uptime = useMemo(() => {
    const live = rows.filter((row) => row.ok && row.status);
    if (live.length === 0) return null;
    return Math.max(...live.map((row) => row.status?.uptime_secs ?? 0));
  }, [rows]);

  const pingMs = useMemo(() => {
    const live = rows.filter((row) => row.ok && row.latencyMs != null);
    if (live.length === 0) return null;
    return Math.round(live.reduce((sum, row) => sum + (row.latencyMs ?? 0), 0) / live.length);
  }, [rows]);

  const luck = (windowKey: "1h" | "24h"): number | null => {
    const windows = chain?.windows as Record<string, unknown> | undefined;
    const window = windows?.[windowKey] as Record<string, unknown> | undefined;
    const producers = window?.top_producers;
    if (!Array.isArray(producers) || producers.length === 0 || aggregate.live <= 0) return null;
    const shares = producers.map((entry) => numeric((entry as Record<string, unknown>).share) ?? 0);
    const best = Math.max(...shares);
    // Luck = actual share / expected share, as a percentage. Equal producers
    // sit at exactly 100%.
    return best * aggregate.live * 100;
  };

  const expectedPerMinute =
    aggregate.intervalMs && aggregate.intervalMs > 0 ? 60_000 / aggregate.intervalMs : null;

  return (
    <section className="miner-term" aria-label="Miner terminal">
      <header className="miner-term-band">
        <span className="miner-term-total">Total</span>
        <span className="miner-term-stat">
          {aggregate.blocksPerMinute != null ? `${aggregate.blocksPerMinute.toFixed(0)} blk/min` : "—"}
        </span>
        <span className="miner-term-stat">
          {count(aggregate.totalBlocks)} / {count(aggregate.skipped)}
        </span>
        <span className="miner-term-stat">eff {percent(aggregate.efficiency)}</span>
        <span className="miner-term-stat">{aggregate.live}/{endpoints.length} miners</span>
        <span className="miner-term-spacer" />
        <span className="miner-term-version">qanto-miner:v0.3.0</span>
      </header>

      <div className="miner-term-log" ref={logRef}>
        {log.length === 0 ? (
          <div className="miner-term-log-line miner-term-dim">
            waiting for block events…
          </div>
        ) : (
          log.map((line, index) => (
            <div
              key={`${line.at}-${index}`}
              className={`miner-term-log-line ${
                line.tone === "ok" ? "miner-term-ok" : line.tone === "warn" ? "miner-term-warn" : "miner-term-info"
              }`}
            >
              <span className="miner-term-dim">{stamp(line.at)}</span>
              <span> </span>
              <span>{line.text}</span>
            </div>
          ))
        )}
      </div>

      <div className="miner-term-pool">
        <div className="miner-term-pool-row">
          <span className="miner-term-pair">
            <span className="miner-term-dim">pool</span>
            <span className="miner-term-value">
              {aggregate.chainId != null ? `chain ${aggregate.chainId}` : "chain —"}
            </span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">uptime</span>
            <span className="miner-term-value">{duration(uptime)}</span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">ping</span>
            <span className="miner-term-value">{pingMs != null ? `${pingMs}ms` : "—"}</span>
          </span>
        </div>
        <div className="miner-term-pool-row">
          <span className="miner-term-pair">
            <span className="miner-term-dim">diff</span>
            <span className="miner-term-value">{magnitude(aggregate.difficulty)}</span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">last block</span>
            <span className="miner-term-value">
              {aggregate.ageSecs != null ? `${aggregate.ageSecs}s ago` : "—"}
            </span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">eta</span>
            <span className="miner-term-value">
              {aggregate.intervalMs != null ? `${(aggregate.intervalMs / 1000).toFixed(1)}s` : "—"}
            </span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">effort</span>
            <span className="miner-term-value">
              {expectedPerMinute && aggregate.blocksPerMinute != null
                ? percent((aggregate.blocksPerMinute / expectedPerMinute) * 100, 0)
                : "—"}
            </span>
          </span>
          <span className="miner-term-pair">
            <span className="miner-term-dim">luck(1h/24h)</span>
            <span className="miner-term-value">
              {percent(luck("1h"), 0)}/{percent(luck("24h"), 0)}
            </span>
          </span>
        </div>
      </div>

      <div className="miner-term-tablewrap">
        <table className="miner-term-table" aria-label="Miners">
          <thead>
            <tr>
              <th className="col-idx" scope="col">#</th>
              <th className="col-name" scope="col">Node</th>
              <th className="col-num" scope="col">Blocks</th>
              <th className="col-num col-skip" scope="col">Skip</th>
              <th className="col-num" scope="col">Share</th>
              <th className="col-num" scope="col">Height</th>
              <th className="col-num" scope="col">Peers</th>
              <th className="col-num col-upright" scope="col">Uptime</th>
              <th className="col-phase" scope="col">Phase</th>
              <th className="col-num col-reward" scope="col">Reward</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const mined = row.status?.blocks_mined ?? 0;
              const candidates = row.status?.candidates_created ?? 0;
              const skipped = Math.max(0, candidates - mined);
              const share =
                aggregate.totalBlocks > 0 ? (mined / aggregate.totalBlocks) * 100 : null;
              const height = numeric(row.stats?.latest_block_height);
              const peers = numeric(row.stats?.peer_count);
              const phase = row.status?.phase ?? (row.ok ? "unknown" : "offline");
              const phaseClass =
                phase === "producing" || phase === "adaptive"
                  ? "miner-term-ok"
                  : phase === "disabled" || phase === "stalled"
                    ? "miner-term-warn"
                    : "miner-term-dim";
              return (
                <tr className={row.ok ? undefined : "miner-term-row-down"} key={row.apiAddr}>
                  <td className="col-idx">{row.index}</td>
                  <td className="col-name">{row.name}</td>
                  <td className="col-num">{count(row.ok ? mined : null)}</td>
                  <td className="col-num col-skip">{count(row.ok ? skipped : null)}</td>
                  <td className="col-num">{row.ok ? percent(share) : "—"}</td>
                  <td className="col-num">{count(height)}</td>
                  <td className="col-num">{count(peers)}</td>
                  <td className="col-num col-upright">{row.ok ? duration(row.status?.uptime_secs ?? null) : "—"}</td>
                  <td className={`col-phase ${phaseClass}`}>{row.ok ? phase : "offline"}</td>
                  <td className="col-num col-reward">
                    {row.ok ? formatQnto(row.status?.rewards_mined_base_units) : "—"}
                  </td>
                </tr>
              );
            })}
          </tbody>
          <tfoot>
            <tr className="miner-term-row-total">
              <td className="col-idx" />
              <td className="col-name">Total</td>
              <td className="col-num">{count(aggregate.totalBlocks)}</td>
              <td className="col-num col-skip">{count(aggregate.skipped)}</td>
              <td className="col-num">{percent(aggregate.live > 0 ? 100 : null, 0)}</td>
              <td className="col-num">—</td>
              <td className="col-num">—</td>
              <td className="col-num col-upright">—</td>
              <td className="col-phase">—</td>
              <td className="col-num col-reward">{formatQnto(String(aggregate.totalRewards))}</td>
            </tr>
          </tfoot>
        </table>
      </div>

      <footer className="miner-term-foot">
        <span className={stale || !online ? "miner-term-warn" : "miner-term-ok"}>
          {stale || !online ? "disconnected" : "connected"}
        </span>
        <span className="miner-term-dim">
          {" "}
          {aggregate.live}/{endpoints.length} miners · poll {POLL_MS / 1000}s · tick {tick} · reward {formatQnto(String(aggregate.totalRewards))}
        </span>
      </footer>
    </section>
  );
}
