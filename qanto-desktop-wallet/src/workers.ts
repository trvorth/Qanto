export type HardwareProfile = {
  total_ram_bytes: number;
  available_ram_bytes: number;
  cpu_cores: number;
  cpu_usage_pct: number;
  ram_tier: string;
  ram_recommended_workers: number;
  recommended_workers: number;
  cpu_limited: boolean;
  light_mode_recommended: boolean;
  summary: string;
};

export type MiningStatus = {
  validator_id: string;
  producer_type: string;
  mining_enabled: boolean;
  adaptive: boolean;
  phase: string;
  workers: number;
  candidates_created: number;
  blocks_mined: number;
  last_block_unix: number | null;
  last_block_age_secs: number | null;
  sync_backlog: number;
  process_start_unix: number;
  uptime_secs: number;
  block_interval_ms: number;
  now_unix: number;
  reward_address?: string;
  last_reward_base_units?: string;
  rewards_mined_base_units?: string;
  treasury_active?: boolean;
  treasury_activation_height?: number;
  treasury_percent?: number;
};

export type WatchdogStatus = {
  enabled: boolean;
  auto_pause: boolean;
  threshold_pct: number;
  window_secs: number;
  sample_secs: number;
  cpu_usage_pct: number;
  high_cpu_secs: number;
  active_workers: number;
  paused_worker: string | null;
  message: string;
  last_event_unix: number;
};

export type WatchdogEvent = {
  paused_worker: string;
  cpu_usage_pct: number;
  message: string;
  at_unix: number;
};

export type PeerSourceReport = {
  source: string;
  ok: boolean;
  count: number;
  detail: string;
};

export type DiscoveryResult = {
  peers: string[];
  source: string;
  sources: PeerSourceReport[];
  cache_path: string;
  updated_at: number;
  message: string;
};

export type WorkerPhase = "earning" | "syncing" | "paused" | "offline";

export const MAX_WORKERS = 3;
export const GIB = 1024 * 1024 * 1024;

/** The three local testnet nodes, keyed by their API port (see `nodes.ts`). */
export function localNodeName(apiAddr: string): "rpcnode" | "validator1" | "bootnode" | null {
  const port = apiPort(apiAddr);
  if (port === 8081) return "rpcnode";
  if (port === 18082) return "validator1";
  if (port === 18081) return "bootnode";
  return null;
}

export function apiPort(apiAddr: string): number | null {
  const trimmed = apiAddr.trim();
  const index = trimmed.lastIndexOf(":");
  if (index < 0) return null;
  const port = Number(trimmed.slice(index + 1));
  return Number.isFinite(port) ? port : null;
}

export function workerPhase(status: MiningStatus | null, failure: boolean): WorkerPhase {
  if (failure || !status) return "offline";
  if (!status.mining_enabled || status.phase === "disabled") return "paused";
  if (status.phase === "producing" || status.phase === "adaptive") return "earning";
  return "syncing";
}

export function phaseLabel(phase: WorkerPhase): string {
  switch (phase) {
    case "earning":
      return "Earning";
    case "syncing":
      return "Catching up";
    case "paused":
      return "Paused";
    default:
      return "Offline";
  }
}

export function formatQnto(baseUnits: string | undefined | null, compact = true): string {
  if (!baseUnits) return compact ? "0 QNTO" : "0.000000000 QNTO";
  let value: bigint;
  try {
    value = BigInt(baseUnits);
  } catch {
    return compact ? "0 QNTO" : "0.000000000 QNTO";
  }
  const negative = value < 0n;
  const abs = negative ? -value : value;
  const whole = abs / 1_000_000_000n;
  const fraction = (abs % 1_000_000_000n).toString().padStart(9, "0");
  const wholeText = whole.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const fractionText = compact
    ? fraction.replace(/0+$/, "").slice(0, 2).padEnd(2, "0")
    : fraction;
  const rendered = compact ? `${wholeText}.${fractionText}` : `${wholeText}.${fractionText}`;
  return `${negative ? "-" : ""}${rendered} QNTO`;
}

export function sumBaseUnits(values: (string | undefined)[]): string {
  let total = 0n;
  for (const value of values) {
    if (!value) continue;
    try {
      total += BigInt(value);
    } catch {
      continue;
    }
  }
  return total.toString();
}

export function formatRam(bytes: number): string {
  return `${(bytes / GIB).toFixed(1)} GB`;
}

export function formatUptime(seconds: number | null | undefined): string {
  if (seconds == null || seconds <= 0) return "just started";
  if (seconds < 60) return `${Math.round(seconds)}s`;
  const mins = Math.floor(seconds / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  return `${hours}h ${mins % 60}m`;
}

export function clampWorkers(count: number, lightMode: boolean): number {
  const capped = lightMode ? 1 : count;
  return Math.max(1, Math.min(MAX_WORKERS, capped));
}
