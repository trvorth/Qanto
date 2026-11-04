import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useDispatch, useSelector } from "react-redux";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  loadWalletStatus,
  lockWallet,
  refreshBalance,
  type AppDispatch,
  type RootState,
} from "./store";
import Onboarding from "./Onboarding";
import WorkersView from "./WorkersView";
import MinerTerminal from "./MinerTerminal";
import { QantoLogo } from "./Logo";
import {
  NODE_PRESETS,
  loadSelectedNode,
  saveSelectedNode,
  loadMiningEndpoints,
  saveMiningEndpoints,
  type NodePreset,
  type MiningEndpoint,
} from "./nodes";
import { formatCountdown, hasClaimedAirdrop, markAirdropClaimed, plural, shortAddress } from "./format";
import {
  clampWorkers,
  type DiscoveryResult,
  type HardwareProfile,
  type WatchdogEvent,
  type WatchdogStatus,
} from "./workers";
import * as QRCode from "qrcode";
import "./App.css";

type NavKey =
  | "workers"
  | "overview"
  | "send"
  | "receive"
  | "transactions"
  | "mining"
  | "terminal"
  | "network"
  | "pipeline"
  | "simulation"
  | "debug"
  | "explorer"
  | "settings";

type NodeSnapshot = {
  reachable: boolean;
  latest_block_height: number;
  peer_count: number;
  uptime_secs: number;
  version: string;
  blocks_last_minute: number;
  error?: string | null;
};

type NavItem = {
  key: NavKey;
  label: string;
  icon: (active: boolean) => ReactNode;
  section: "Mining" | "Wallet" | "Monitor" | "Fleet" | "Debug" | "System";
};

type LogTail = {
  name: string;
  path: string;
  exists: boolean;
  size_bytes: number;
  mtime_ms: number | null;
  lines: string[];
  truncated: boolean;
};

type ApiGetResult = {
  status: number;
  body: string;
  truncated: boolean;
};

type BuildInfo = {
  version: string;
  commit: string;
  branch: string;
  dirty: boolean;
  commit_date: string;
};

type UpdateCommit = {
  hash: string;
  subject: string;
};

type UpdateCheck = {
  branch: string;
  upstream: string;
  behind: number;
  ahead: number;
  dirty: number;
  incoming: UpdateCommit[];
  fetch_error: string | null;
};

type UpdateRunResult = {
  mode: string;
  exit_code: number | null;
  duration_ms: number;
  line_count: number;
  timed_out: boolean;
};

type CustomNode = {
  label: string;
  rpc_addr: string;
  api_addr: string;
};

type LinkedAccount = {
  provider: string;
  account_id: string;
  email?: string;
  name?: string;
  linked_at?: number;
};

type WalletSettings = {
  custom_nodes: CustomNode[];
  linked_accounts?: LinkedAccount[];
};

type MiningStatus = {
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

type MinedBlock = {
  id: string;
  height: number;
  timestamp: number;
  validator: string;
  miner: string;
  difficulty: number;
  tx_count: number;
  reward: string;
};

type ExplorerWindowKey = "1h" | "4h" | "24h" | "1W" | "1M" | "1Y";

type ExplorerProducer = {
  validator: string;
  blocks: number;
  share: number;
};

type ExplorerWindow = {
  seconds: number;
  since_unix: number;
  covered_secs: number;
  blocks: number;
  transfers: number;
  coinbase_transactions: number;
  total_transactions: number;
  volume_base_units: string;
  unique_senders: number;
  avg_transfer_tps: number;
  avg_total_tps: number;
  avg_difficulty: number;
  peak_difficulty: number;
  avg_inclusion_ms: number | null;
  median_inclusion_ms: number | null;
  top_producers: ExplorerProducer[];
};

type ExplorerTx = {
  id: string;
  sender: string;
  receiver: string;
  amount: string;
  fee: string;
  kind: string;
  status: "pending" | "confirmed" | "finalized";
  block_id: string | null;
  block_height: number;
  submitted_unix: number;
  included_unix: number | null;
  age_secs: number;
  latency_ms: number | null;
  confirmations: number;
  finalized: boolean;
};

type ExplorerStats = {
  now_unix: number;
  height: number;
  latest_block_unix: number;
  latest_block_age_secs: number;
  chain_start_unix: number;
  chain_age_secs: number;
  difficulty: number;
  target_block_ms: number;
  avg_block_interval_ms: number;
  tps_current: number;
  tps_average_1h: number;
  finality_ms: number;
  hash_rate_hps: number;
  mempool_size: number;
  peer_count: number;
  validator_count: number;
  difficulty_series: { height: number; difficulty: number }[];
  pending_transactions: ExplorerTx[];
  recent_transactions: ExplorerTx[];
  windows: Record<ExplorerWindowKey, ExplorerWindow>;
};

type NodeTransferResult = {
  tx_id: string;
  sender: string;
  receiver: string;
  amount: string;
  fee: string;
};

type NodeWithdrawalMax = {
  address: string;
  amount: string;
  fee: string;
  utxos: number;
};

type MaxSendResponse = {
  amount: string;
  fee: string;
};

type LocalNodeAction = {
  node: string;
  api_port: number;
  pids: number[];
  stopped: boolean;
  message: string;
};

type WalletBalance = {
  balance: string;
  unconfirmed_balance: string;
};

type TxItem = {
  tx_hash: string;
  sender: string;
  receiver: string;
  amount_base_units: string;
  block_timestamp: number;
  confirmations: number;
  is_finalized: boolean;
  in_mempool: boolean;
  status: string;
};

function sortTransactions(items: TxItem[]): TxItem[] {
  return [...items].sort((a, b) => {
    if (a.in_mempool !== b.in_mempool) {
      return a.in_mempool ? -1 : 1;
    }
    if (a.block_timestamp !== b.block_timestamp) {
      return b.block_timestamp - a.block_timestamp;
    }
    return b.confirmations - a.confirmations;
  });
}

function mergeTransaction(items: TxItem[], incoming: TxItem): TxItem[] {
  const next = new Map(items.map((item) => [item.tx_hash, item]));
  const current = next.get(incoming.tx_hash);
  next.set(incoming.tx_hash, current ? { ...current, ...incoming } : incoming);
  return sortTransactions([...next.values()]);
}

function IconOverview(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M4 13.5V20h6.5v-6.5H4Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path
        d="M13.5 4H20v6.5h-6.5V4Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path
        d="M4 4h6.5v6.5H4V4Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path
        d="M13.5 13.5H20V20h-6.5v-6.5Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconWorkers(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.6" stroke="currentColor" strokeWidth="1.8" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.6" stroke="currentColor" strokeWidth="1.8" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.6" stroke="currentColor" strokeWidth="1.8" />
      <path d="M17 13.5v7M13.5 17h7" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

function IconSend(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M4 12h14"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M13 7l5 5-5 5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconReceive(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M20 12H6"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M11 7l-5 5 5 5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconTx(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M7 7h11"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M7 12h7"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M7 17h11"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M18 12l-2-2m2 2l-2 2"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconMiner(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M12 2.8 20 7v10l-8 4.2L4 17V7l8-4.2Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path
        d="M7.4 12h2.3l1.3-2.6 1.7 5.2 1.3-2.6h2.6"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconTerminal(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <rect
        x="3"
        y="4.5"
        width="18"
        height="15"
        rx="2.4"
        stroke="currentColor"
        strokeWidth="1.8"
      />
      <path
        d="M7 9.4 9.9 12 7 14.6"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M12.2 15h4.6" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

function IconNetwork(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <circle cx="12" cy="5.5" r="2.4" stroke="currentColor" strokeWidth="1.8" />
      <circle cx="5.5" cy="18" r="2.4" stroke="currentColor" strokeWidth="1.8" />
      <circle cx="18.5" cy="18" r="2.4" stroke="currentColor" strokeWidth="1.8" />
      <path
        d="M10.6 7.6 6.9 15.9M13.4 7.6l3.7 8.3M8 18h8"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

function IconPipeline(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M4 6h16M4 12h16M4 18h16"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <circle cx="8" cy="6" r="2" fill="currentColor" />
      <circle cx="14" cy="12" r="2" fill="currentColor" />
      <circle cx="10" cy="18" r="2" fill="currentColor" />
    </svg>
  );
}

function IconDebug(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <rect
        x="4"
        y="4"
        width="16"
        height="16"
        rx="2.5"
        stroke="currentColor"
        strokeWidth="1.8"
      />
      <path
        d="m8.5 9.5 3 2.5-3 2.5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M13.5 14.5h3" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

function IconExplorer(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M12 3.5 20 8v8l-8 4.5L4 16V8l8-4.5Z"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path d="M4 8l8 4.5L20 8" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
      <path d="M12 12.5V20.5" stroke="currentColor" strokeWidth="1.8" />
    </svg>
  );
}

function IconSettings(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <circle cx="12" cy="12" r="3" stroke="currentColor" strokeWidth="1.8" />
      <path
        d="M12 3.5v2.2M12 18.3v2.2M20.5 12h-2.2M5.7 12H3.5M18 6l-1.6 1.6M7.6 16.4 6 18M18 18l-1.6-1.6M7.6 7.6 6 6"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

function IconSim(active: boolean) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className={active ? "nav-icon nav-icon-active" : "nav-icon"}
    >
      <path
        d="M10 3.5h4M11 3.5v5.2L6.2 17a2.6 2.6 0 0 0 2.3 3.9h7a2.6 2.6 0 0 0 2.3-3.9L13 8.7V3.5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M8.6 14.5h6.8" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

type OverviewProps = {
  recentTransactions: TxItem[];
  onNavigate: (key: NavKey) => void;
};

function formatQntoCompact(baseUnits: string): string {
  const full = formatBaseUnitsToQNTO(baseUnits);
  const numeric = Number(full.replace(/\s*QNTO$/, ""));
  if (!Number.isFinite(numeric)) return full;
  return `${numeric.toLocaleString(undefined, { maximumFractionDigits: 2 })} QNTO`;
}

function formatAgo(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  if (total < 60) return `${total}s ago`;
  const minutes = Math.floor(total / 60);
  if (minutes < 60) return `${minutes}m ${total % 60}s ago`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${minutes % 60}m ago`;
}

function Overview({ recentTransactions, onNavigate }: OverviewProps) {
  const dispatch = useDispatch<AppDispatch>();
  const balance = useSelector((state: RootState) => state.wallet.balance);
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const balanceStatus = useSelector((state: RootState) => state.wallet.balanceStatus);
  const balanceError = useSelector((state: RootState) => state.wallet.balanceError);
  const balanceCache = useSelector((state: RootState) => state.wallet.balanceCache);
  const cacheForAddress =
    balanceCache && balanceCache.address === currentAddress ? balanceCache : null;
  const showCached = balanceStatus === "failed" && Boolean(cacheForAddress);
  const effectiveBalance = showCached && cacheForAddress ? cacheForAddress.display : balance;
  const sessionStatus = useSelector((state: RootState) => state.session.status);
  const [mining, setMining] = useState<MiningStatus | null>(null);
  const [blocks, setBlocks] = useState<MinedBlock[]>([]);
  const [updatedAt, setUpdatedAt] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!currentAddress) return;
    void dispatch(refreshBalance({ address: currentAddress }));
    const timer = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      void dispatch(refreshBalance({ address: currentAddress }));
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [currentAddress, dispatch]);

  useEffect(() => {
    if (balanceStatus === "succeeded") setUpdatedAt(Date.now());
  }, [balanceStatus, balance.total]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const [nextMining, nextBlocks] = await Promise.all([
          invoke<MiningStatus>("get_mining_status"),
          invoke<MinedBlock[]>("get_recent_blocks", { limit: 30 }),
        ]);
        if (!alive) return;
        setMining(nextMining);
        setBlocks(nextBlocks);
      } catch {
        /* telemetry is best-effort; the balance card stays authoritative */
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 6_000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  const totalNumber = effectiveBalance.total.replace(/\s*QNTO$/, "");
  const availableNumber = effectiveBalance.available.replace(/\s*QNTO$/, "");
  const pendingNumber = effectiveBalance.pending.replace(/\s*QNTO$/, "");
  // Split the hero amount so the integer stays large and the 9-decimal tail
  // renders smaller — otherwise a 10-billion-QNTO balance clips in the card.
  const [balanceInt, balanceFrac] = totalNumber.split(".");

  const spark = useMemo(() => {
    if (blocks.length < 2) return null;
    const ordered = [...blocks].reverse();
    const values = ordered
      .slice(1)
      .map((block, index) => Math.max(0.05, block.timestamp - ordered[index].timestamp));
    const min = Math.min(...values);
    const max = Math.max(...values);
    const span = Math.max(0.05, max - min);
    const points = values.map((value, index) => {
      const x = (index / (values.length - 1)) * 100;
      const y = 30 - ((value - min) / span) * 24 - 3;
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    });
    return {
      line: points.join(" "),
      area: `0,32 ${points.join(" ")} 100,32`,
    };
  }, [blocks]);

  const blockRate = useMemo(() => {
    if (blocks.length < 2) return null;
    const newest = blocks[0];
    const oldest = blocks[blocks.length - 1];
    const seconds = newest.timestamp - oldest.timestamp;
    if (!seconds || seconds <= 0) return null;
    return ((blocks.length - 1) / seconds) * 60;
  }, [blocks]);

  const latestHeight = blocks.length ? Math.max(...blocks.map((block) => block.height)) : null;

  const rewardAddress = mining?.reward_address ?? "";
  const rewardsMined = mining?.rewards_mined_base_units ?? "0";
  const rewardIsWallet = Boolean(
    rewardAddress && currentAddress && rewardAddress === currentAddress,
  );

  const sentCount = recentTransactions.filter((tx) => tx.sender === currentAddress).length;
  const receivedCount = recentTransactions.filter((tx) => tx.receiver === currentAddress).length;
  const lastActivity = recentTransactions[0];
  const updatedAge = updatedAt ? Math.max(0, Math.round((now - updatedAt) / 1000)) : null;

  const copyAddress = async () => {
    if (!currentAddress) return;
    try {
      await navigator.clipboard.writeText(currentAddress);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      /* clipboard unavailable */
    }
  };

  return (
    <div className="view overview-view">
      <div className="view-header">
        <div>
          <div className="view-title">Overview</div>
          <div className="view-caption">
            {currentAddress ? `Address: ${currentAddress}` : "No address selected. Generate one in Receive."}
          </div>
        </div>
        <div style={{ display: "flex", gap: 10, alignItems: "center" }}>
          <span className="live-pill">
            <span className={`live-dot${balanceError ? " live-dot-error" : ""}`} />
            {balanceError ? "RPC error" : updatedAge == null ? "Syncing" : `Live · ${updatedAge}s ago`}
          </span>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={!currentAddress || balanceStatus === "loading"}
            onClick={() => {
              if (!currentAddress) return;
              void dispatch(refreshBalance({ address: currentAddress }));
            }}
          >
            {balanceStatus === "loading" ? <span className="spinner" /> : null}
            {balanceStatus === "loading" ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </div>

      {showCached ? (
        <div className="alert alert-warning" style={{ marginBottom: 14 }}>
          <div className="alert-title">Node is offline — showing your last known balance</div>
          <div className="alert-body">
            Updated {formatAgo(cacheForAddress ? Math.max(0, (now / 1000) - cacheForAddress.ts / 1000) : 0)} ago.
            Power up the crew to refresh this live.
          </div>
        </div>
      ) : balanceError ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Balance refresh failed</div>
          <div className="alert-body">{balanceError}</div>
        </div>
      ) : null}

      <div className="overview-hero">
        <section className="card hero-balance">
          <div className="hero-balance-head">
            <span className="eyebrow">Total balance</span>
            {showCached ? (
              <span className="badge badge-warn">
                Last known · {formatAgo(cacheForAddress ? Math.max(0, (now / 1000) - cacheForAddress.ts / 1000) : 0)} ago
              </span>
            ) : (
              <span className="badge badge-info">QNTO</span>
            )}
          </div>
          <div className="hero-amount">
            <span className="hero-amount-int">{balanceInt}</span>
            {balanceFrac !== undefined ? (
              <span className="hero-amount-frac">.{balanceFrac}</span>
            ) : null}
          </div>
          <div className="hero-split">
            <div>
              <span>Available</span>
              <strong>{availableNumber}</strong>
            </div>
            <div>
              <span>Pending</span>
              <strong>{pendingNumber}</strong>
            </div>
          </div>
          <div className="hero-actions">
            <button type="button" className="btn btn-primary" onClick={() => onNavigate("send")}>
              Send
            </button>
            <button type="button" className="btn btn-secondary" onClick={() => onNavigate("receive")}>
              Receive
            </button>
            <button type="button" className="btn btn-ghost" onClick={() => onNavigate("mining")}>
              Mining
            </button>
            <button type="button" className="btn btn-ghost" onClick={() => onNavigate("explorer")}>
              Explorer
            </button>
          </div>
        </section>

        <section className="card overview-network">
          <div className="overview-card-head">
            <span className="eyebrow">Network</span>
            <span className={mining ? "badge badge-ok" : "badge badge-warn"}>
              {mining ? "Online" : "No telemetry"}
            </span>
          </div>
          {spark ? (
            <svg className="sparkline" viewBox="0 0 100 32" preserveAspectRatio="none" aria-label="Inter-block interval trend">
              <defs>
                <linearGradient id="sparkFill" x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0%" stopColor="rgba(56,189,248,0.35)" />
                  <stop offset="100%" stopColor="rgba(56,189,248,0)" />
                </linearGradient>
                <linearGradient id="sparkStroke" x1="0" y1="0" x2="1" y2="0">
                  <stop offset="0%" stopColor="#38bdf8" />
                  <stop offset="100%" stopColor="#8b5cf6" />
                </linearGradient>
              </defs>
              <polygon points={spark.area} fill="url(#sparkFill)" />
              <polyline
                points={spark.line}
                fill="none"
                stroke="url(#sparkStroke)"
                strokeWidth="1.4"
                vectorEffect="non-scaling-stroke"
                strokeLinejoin="round"
                strokeLinecap="round"
              />
            </svg>
          ) : (
            <div className="sparkline sparkline-empty">Waiting for blocks…</div>
          )}
          <div className="spark-caption">Inter-block interval · last {blocks.length} blocks</div>
          <div className="overview-net-grid">
            <div>
              <span>Height</span>
              <strong>{latestHeight ?? "—"}</strong>
            </div>
            <div>
              <span>Block rate</span>
              <strong>{blockRate ? `${blockRate.toFixed(0)}/min` : "—"}</strong>
            </div>
            <div>
              <span>Last block</span>
              <strong>
                {blocks.length ? formatAgo(now / 1000 - blocks[0].timestamp) : "—"}
              </strong>
            </div>
          </div>
        </section>
      </div>

      <div className="grid-3 overview-secondary">
        <section className="card overview-mini">
          <div className="overview-card-head">
            <span className="eyebrow">{rewardIsWallet ? "Your node" : "Network node"}</span>
            <span className="badge badge-muted">{mining?.phase ?? "unknown"}</span>
          </div>
          <div className="overview-mini-value">{mining?.blocks_mined ?? 0}</div>
          <div className="overview-mini-label">blocks produced this run</div>
          <div className="kv" style={{ marginTop: 12 }}>
            <div className="kv-row">
              <span className="kv-key">{rewardIsWallet ? "Rewards earned" : "Validator rewards"}</span>
              <span className="kv-val" title={formatBaseUnitsToQNTO(rewardsMined)}>
                {formatQntoCompact(rewardsMined)}
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Paid to</span>
              <span className="kv-val kv-mono">
                {rewardAddress ? (rewardIsWallet ? "This wallet" : shortAddress(rewardAddress)) : "—"}
              </span>
            </div>
          </div>
          <div className="hint" style={{ marginTop: 10 }}>
            {rewardIsWallet
              ? "Coinbase pays this wallet directly."
              : "These are the validator's rewards, not this wallet's balance. Coinbase pays the node's validator account."}
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            style={{ marginTop: 12 }}
            onClick={() => onNavigate("mining")}
          >
            Open Miner
          </button>
        </section>

        <section className="card overview-mini">
          <div className="overview-card-head">
            <span className="eyebrow">Wallet</span>
            <span className="badge badge-muted">{sessionStatus?.network_chain_id ?? "—"}</span>
          </div>
          <div className="overview-mini-value">{recentTransactions.length}</div>
          <div className="overview-mini-label">transactions observed</div>
          <div className="kv" style={{ marginTop: 12 }}>
            <div className="kv-row">
              <span className="kv-key">Sent</span>
              <span className="kv-val">{sentCount}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Received</span>
              <span className="kv-val">{receivedCount}</span>
            </div>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            style={{ marginTop: 12 }}
            onClick={() => void copyAddress()}
            disabled={!currentAddress}
          >
            {copied ? "Copied" : `Copy ${currentAddress ? shortAddress(currentAddress) : "address"}`}
          </button>
        </section>

        <section className="card overview-mini">
          <div className="overview-card-head">
            <span className="eyebrow">Activity</span>
            <span className="badge badge-muted">live</span>
          </div>
          <div className="overview-mini-value">
            {lastActivity ? formatAgo(now / 1000 - lastActivity.block_timestamp) : "—"}
          </div>
          <div className="overview-mini-label">since last transaction</div>
          <div className="kv" style={{ marginTop: 12 }}>
            <div className="kv-row">
              <span className="kv-key">Latest</span>
              <span className="kv-val kv-mono">
                {lastActivity ? `${lastActivity.tx_hash.slice(0, 14)}…` : "no activity"}
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Status</span>
              <span className="kv-val">
                {lastActivity
                  ? lastActivity.in_mempool
                    ? "Pending"
                    : lastActivity.is_finalized
                      ? "Finalized"
                      : "Confirmed"
                  : "—"}
              </span>
            </div>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            style={{ marginTop: 12 }}
            onClick={() => onNavigate("transactions")}
          >
            View history
          </button>
        </section>
      </div>

      <section className="panel panel-table">
        <div className="panel-head">
          <div className="panel-title">Recent Transactions</div>
          <div className="panel-meta">
            {recentTransactions.length
              ? `${recentTransactions.length} live ${plural(recentTransactions.length, "entry", "entries")}`
              : "No live transactions yet"}
          </div>
        </div>
        <div className="tx-table" role="table" aria-label="Recent transactions">
          {recentTransactions.length === 0 ? (
            <div className="tx-row" role="row">
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">No transactions yet</div>
                <div className="tx-id">Live mempool and on-chain updates will appear here once activity starts.</div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                -
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">Empty</span>
              </div>
            </div>
          ) : recentTransactions.map((tx) => (
            <div className="tx-row" role="row" key={tx.tx_hash}>
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">{tx.sender === currentAddress ? "Sent" : "Received"}</div>
                <div className="tx-id">{new Date(tx.block_timestamp * 1000).toLocaleString()} • {tx.tx_hash}</div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                {formatBaseUnitsToQNTO(tx.amount_base_units)}
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">
                  {tx.in_mempool ? "Pending" : tx.is_finalized ? "Finalized" : "Confirmed"}
                </span>
              </div>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}

type AirdropClaimResponse = {
  status: "claimed" | "already_claimed";
  tx_hash: string | null;
};

function ReceiveView() {
  const dispatch = useDispatch<AppDispatch>();
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const [isBusy, setIsBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const [claimState, setClaimState] = useState<"idle" | "busy" | "claimed" | "already">("idle");
  const [claimNote, setClaimNote] = useState<string | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [qrError, setQrError] = useState<string | null>(null);

  useEffect(() => {
    setQrDataUrl(null);
    setQrError(null);
    if (!currentAddress) return;
    let cancelled = false;
    void QRCode.toDataURL(currentAddress, {
      errorCorrectionLevel: "M",
      margin: 1,
      width: 240,
      color: { dark: "#0b1220ff", light: "#ffffffff" },
    })
      .then((url) => {
        if (!cancelled) setQrDataUrl(url);
      })
      .catch((err) => {
        if (!cancelled) setQrError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [currentAddress]);

  useEffect(() => {
    if (currentAddress && hasClaimedAirdrop(currentAddress)) {
      setClaimState("already");
      setClaimNote("This address already received the testnet airdrop.");
    }
  }, [currentAddress]);

  const copy = async () => {
    if (!currentAddress) return;
    try {
      await navigator.clipboard.writeText(currentAddress);
      setCopyState("copied");
      window.setTimeout(() => setCopyState("idle"), 1600);
    } catch {
      setCopyState("failed");
    }
  };

  const claimAirdrop = async () => {
    if (!currentAddress) return;
    setIsBusy(true);
    setActionError(null);
    setClaimState("busy");
    setClaimNote(null);
    try {
      const resp = await invoke<AirdropClaimResponse>("claim_airdrop", { address: currentAddress });
      if (resp.status === "already_claimed") {
        markAirdropClaimed(currentAddress);
        setClaimState("already");
        setClaimNote("This address already received the testnet airdrop.");
      } else {
        markAirdropClaimed(currentAddress);
        setClaimState("claimed");
        setClaimNote(
          resp.tx_hash
            ? `Transfer submitted — ${resp.tx_hash.slice(0, 18)}…`
            : "Transfer submitted — balance refreshes in a few seconds.",
        );
        void dispatch(refreshBalance({ address: currentAddress }));
      }
    } catch (err) {
      setClaimState("idle");
      setActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsBusy(false);
    }
  };

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Receive</div>
          <div className="view-caption">Share your address or claim testnet funds for this wallet.</div>
        </div>
        <div className="pill">PQC: Enabled</div>
      </div>

      <section className="card receive-address-card" style={{ marginBottom: 14 }}>
        <div className="receive-top">
          <div className="receive-address">
            <span className="stat-label">Wallet Address</span>
            <span className="stat-value stat-value-sm" style={{ wordBreak: "break-all" }}>
              {currentAddress ?? "—"}
            </span>
            <span className="stat-hint">
              Scan the code or share the address to receive QNTO. Address format: 64 hex chars.
            </span>
            <div className="row" style={{ marginTop: 12 }}>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={copy}
                disabled={!currentAddress}
              >
                {copyState === "copied"
                  ? "Copied"
                  : copyState === "failed"
                    ? "Copy failed"
                    : "Copy address"}
              </button>
            </div>
          </div>
          <div className="receive-qr">
            {qrDataUrl ? (
              <img src={qrDataUrl} width={180} height={180} alt="Wallet address QR code" />
            ) : (
              <div className="receive-qr-placeholder">
                {qrError ? "QR unavailable" : "Generating QR…"}
              </div>
            )}
            <span>Scan to receive</span>
          </div>
        </div>
      </section>

      <section className="card">
        <div className="card-head" style={{ marginBottom: 8 }}>
          <div>
            <div className="card-title">Testnet Airdrop</div>
            <div className="card-hint">One-time faucet claim: 100 QNTO per wallet.</div>
          </div>
          <span className="badge badge-info">testnet only</span>
        </div>
        <div className="row" style={{ marginTop: 12 }}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void claimAirdrop()}
            disabled={isBusy || !currentAddress || claimState === "claimed" || claimState === "already"}
          >
            {claimState === "busy" ? <span className="spinner" /> : null}
            {claimState === "claimed"
              ? "Claimed"
              : claimState === "already"
                ? "Already claimed"
                : "Claim 100 QNTO"}
          </button>
          <div className="hint">
            Recovery phrase export lives in Settings → Recovery phrase.
          </div>
        </div>
        {claimNote ? <div className="hint" style={{ marginTop: 10 }}>{claimNote}</div> : null}
      </section>

      {actionError ? (
        <div className="alert alert-error">
          <div className="alert-title">Action failed</div>
          <div className="alert-body">{actionError}</div>
        </div>
      ) : null}
    </div>
  );
}

function parseQntoToBaseUnits(amount: string): bigint | null {
  const s = amount.trim();
  if (!s) return null;
  if (s.startsWith("-")) return null;
  const parts = s.split(".");
  if (parts.length > 2) return null;
  const intPart = parts[0];
  const fracPart = parts.length === 2 ? parts[1] : "";
  if (!/^\d+$/.test(intPart)) return null;
  if (fracPart && !/^\d+$/.test(fracPart)) return null;
  if (fracPart.length > 9) return null;
  const fracPadded = (fracPart + "0".repeat(9)).slice(0, 9);
  const combined = (intPart + fracPadded).replace(/^0+/, "") || "0";
  try {
    return BigInt(combined);
  } catch {
    return null;
  }
}

function formatBaseUnitsToQNTO(baseUnits: string): string {
  const smallestUnits = 1_000_000_000n;
  const raw = BigInt(baseUnits);
  const intPart = (raw / smallestUnits).toString();
  const frac9 = (raw % smallestUnits).toString().padStart(9, "0");
  const grouped = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return `${grouped}.${frac9} QNTO`;
}

function baseUnitsToQntoAmount(baseUnits: string): string {
  const smallestUnits = 1_000_000_000n;
  const raw = BigInt(baseUnits);
  const intPart = raw / smallestUnits;
  const frac9 = (raw % smallestUnits).toString().padStart(9, "0").replace(/0+$/, "");
  return frac9 ? `${intPart.toString()}.${frac9}` : intPart.toString();
}

type SendDraft = { recipient: string; amount: string };

function sendDraftKey(address: string | null): string | null {
  return address ? `qanto.send-draft:${address}` : null;
}

function readSendDraft(address: string | null): SendDraft | null {
  const key = sendDraftKey(address);
  if (!key) return null;
  try {
    const raw = window.sessionStorage.getItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SendDraft>;
    if (typeof parsed.recipient === "string" && typeof parsed.amount === "string") {
      return { recipient: parsed.recipient, amount: parsed.amount };
    }
  } catch {
    /* ignore a corrupt draft */
  }
  return null;
}

function SendView({ onSent }: { onSent?: () => void }) {
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const availableBaseUnits = useSelector((state: RootState) => state.wallet.balanceBaseUnits.available);
  const dispatch = useDispatch<AppDispatch>();
  const draftKey = sendDraftKey(currentAddress);
  const [recipient, setRecipient] = useState(() => readSendDraft(currentAddress)?.recipient ?? "");
  const [amount, setAmount] = useState(() => readSendDraft(currentAddress)?.amount ?? "");
  const [password, setPassword] = useState("");
  const [isSending, setIsSending] = useState(false);
  const [attempted, setAttempted] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [txHash, setTxHash] = useState<string | null>(null);
  const [sentAt, setSentAt] = useState<number | null>(null);
  const [sentTo, setSentTo] = useState("");
  const [sentAmount, setSentAmount] = useState("");
  const [sentFee, setSentFee] = useState<string | null>(null);
  const [trackedTx, setTrackedTx] = useState<TxItem | null>(null);
  const [receiptNow, setReceiptNow] = useState(() => Date.now());
  const [hashCopied, setHashCopied] = useState(false);
  const [maxBusy, setMaxBusy] = useState(false);
  const [maxError, setMaxError] = useState<string | null>(null);
  const [receiptBalance, setReceiptBalance] = useState<string | null>(null);
  const [receiptBalanceBusy, setReceiptBalanceBusy] = useState(false);
  const [receiptBalanceError, setReceiptBalanceError] = useState<string | null>(null);

  useEffect(() => {
    if (!draftKey) return;
    try {
      if (!recipient && !amount) {
        window.sessionStorage.removeItem(draftKey);
      } else {
        window.sessionStorage.setItem(draftKey, JSON.stringify({ recipient, amount }));
      }
    } catch {
      /* draft persistence is best-effort */
    }
  }, [draftKey, recipient, amount]);

  useEffect(() => {
    if (!txHash || !currentAddress) {
      setTrackedTx(null);
      return;
    }
    let alive = true;
    let timer: number | null = null;
    const poll = async () => {
      try {
        const resp = await invoke<{ items: TxItem[] }>("get_transaction_history", {
          address: currentAddress,
          page: 1,
          pageSize: 50,
        });
        if (!alive) return;
        const found = resp.items.find((item) => item.tx_hash === txHash) ?? null;
        setTrackedTx(found);
        if (found && !found.in_mempool && timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
      } catch {
        // keep the broadcast receipt visible; a later poll may find it
      }
    };
    void poll();
    timer = window.setInterval(() => void poll(), 2000);
    return () => {
      alive = false;
      if (timer !== null) window.clearInterval(timer);
    };
  }, [txHash, currentAddress]);

  useEffect(() => {
    if (!txHash) return;
    const timer = window.setInterval(() => setReceiptNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [txHash]);

  const copyHash = async () => {
    if (!txHash) return;
    try {
      await navigator.clipboard.writeText(txHash);
      setHashCopied(true);
      window.setTimeout(() => setHashCopied(false), 1400);
    } catch {
      // clipboard unavailable; the full hash is shown below
    }
  };

  const fillMax = async () => {
    setMaxBusy(true);
    setMaxError(null);
    try {
      const resp = await invoke<MaxSendResponse>("max_send_amount");
      setAmount(baseUnitsToQntoAmount(resp.amount));
      setSendError(null);
    } catch (err) {
      setMaxError(err instanceof Error ? err.message : String(err));
    } finally {
      setMaxBusy(false);
    }
  };

  const checkRecipientBalance = async () => {
    if (!sentTo) return;
    setReceiptBalanceBusy(true);
    setReceiptBalanceError(null);
    try {
      const resp = await invoke<WalletBalance>("get_wallet_balance", { address: sentTo });
      setReceiptBalance(resp.balance);
    } catch (err) {
      setReceiptBalanceError(err instanceof Error ? err.message : String(err));
    } finally {
      setReceiptBalanceBusy(false);
    }
  };

  const recipientError = useMemo(() => {
    const v = recipient.trim();
    if (!v) return "Recipient address is required";
    if (v.length !== 64) return "Recipient address must be 64 hex characters";
    if (!/^[0-9a-fA-F]+$/.test(v)) return "Recipient address must be hex";
    return null;
  }, [recipient]);

  const amountBase = useMemo(() => parseQntoToBaseUnits(amount), [amount]);

  const amountError = useMemo(() => {
    if (!amount.trim()) return "Amount is required";
    if (amountBase === null) return "Invalid amount (up to 9 decimals)";
    if (amountBase <= 0n) return "Amount must be greater than zero";
    try {
      const available = BigInt(availableBaseUnits);
      if (amountBase > available) return "Insufficient available balance";
    } catch {
      return "Balance unavailable";
    }
    return null;
  }, [amount, amountBase, availableBaseUnits]);

  const passwordError = useMemo(() => {
    if (!password) return "Password is required";
    return null;
  }, [password]);

  const canSend = Boolean(currentAddress && !recipientError && !amountError && !passwordError && !isSending);

  const send = async () => {
    setAttempted(true);
    if (!canSend) return;
    setIsSending(true);
    setSendError(null);
    setTxHash(null);
    try {
      const resp = await invoke<{ tx_hash: string; fee: string }>("send_transaction", {
        recipient: recipient.trim(),
        amountString: amount.trim(),
        password,
      });
      setTxHash(resp.tx_hash);
      setSentAt(Date.now());
      setSentTo(recipient.trim());
      setSentAmount(amount.trim());
      setSentFee(resp.fee ?? null);
      setTrackedTx(null);
      setReceiptNow(Date.now());
      setReceiptBalance(null);
      setReceiptBalanceError(null);
      setPassword("");
      setRecipient("");
      setAmount("");
      setAttempted(false);
      if (currentAddress) {
        void dispatch(refreshBalance({ address: currentAddress }));
      }
      onSent?.();
    } catch (err) {
      setSendError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSending(false);
    }
  };

  const inclusionMs =
    trackedTx && !trackedTx.in_mempool && sentAt !== null
      ? Math.max(0, trackedTx.block_timestamp * 1000 - sentAt)
      : null;
  const elapsedMs = sentAt !== null ? Math.max(0, receiptNow - sentAt) : null;
  const receiptClass =
    !trackedTx || trackedTx.in_mempool
      ? "status status-pending"
      : trackedTx.is_finalized
        ? "status status-finalized"
        : "status status-confirmed";
  const receiptLabel = !trackedTx
    ? "Broadcast · waiting for mempool"
    : trackedTx.in_mempool
      ? "Pending · in mempool"
      : trackedTx.is_finalized
        ? `Finalized · ${trackedTx.confirmations} ${plural(trackedTx.confirmations, "confirmation")}`
        : `Confirmed · ${trackedTx.confirmations} ${plural(trackedTx.confirmations, "confirmation")}`;

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Send</div>
          <div className="view-caption">
            {currentAddress ? `From: ${currentAddress}` : "No wallet address selected."}
          </div>
        </div>
        <div className="badge badge-info">ML-DSA-65 signing</div>
      </div>

      <section className="card">
        <div className="form">
          <label className="field">
            <div className="field-label">Recipient Address</div>
            <input className="input" value={recipient} onChange={(e) => setRecipient(e.currentTarget.value)} placeholder="64-hex address" spellCheck={false} />
            {attempted && recipientError ? <div className="field-error">{recipientError}</div> : null}
          </label>
          <div className="field">
            <div className="field-label">Amount (QNTO)</div>
            <div className="row">
              <input
                className="input"
                style={{ flex: "1 1 220px" }}
                value={amount}
                onChange={(e) => {
                  setAmount(e.currentTarget.value);
                  setMaxError(null);
                }}
                placeholder="0.000000000"
              />
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void fillMax()}
                disabled={maxBusy || isSending}
              >
                {maxBusy ? <span className="spinner" /> : null}
                Max
              </button>
            </div>
            {attempted && amountError ? <div className="field-error">{amountError}</div> : null}
            {maxError ? <div className="field-error">{maxError}</div> : null}
            <div className="hint">
              The network fee is added on top and shown on the receipt. Max reserves it
              automatically.
            </div>
          </div>
          <label className="field">
            <div className="field-label">Payment Password</div>
            <input
              className="input"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.currentTarget.value)}
              placeholder="Required for signing"
              autoComplete="current-password"
            />
            {attempted && passwordError ? <div className="field-error">{passwordError}</div> : null}
          </label>

          <div className="actions">
            <button type="button" className="btn btn-primary" onClick={send} disabled={isSending}>
              {isSending ? <span className="spinner" /> : null}
              {isSending ? "Sending…" : "Send QNTO"}
            </button>
            <div className="hint">Available: {formatBaseUnitsToQNTO(availableBaseUnits)}</div>
          </div>

          {sendError ? (
            <div className="alert alert-error">
              <div className="alert-title">Send failed</div>
              <div className="alert-body">{sendError}</div>
            </div>
          ) : null}

          {txHash ? (
            <div style={{ marginTop: 14, borderTop: "1px solid var(--hairline)", paddingTop: 14 }}>
              <div className="card-head" style={{ marginBottom: 8 }}>
                <div>
                  <div className="card-title">
                    {trackedTx && !trackedTx.in_mempool ? "Transfer included" : "Transfer broadcast"}
                  </div>
                  <div className="hint mono" title={txHash}>
                    {shortId(txHash)}
                  </div>
                </div>
                <span className={receiptClass}>{receiptLabel}</span>
              </div>
              <div className="kv">
                <div className="kv-row">
                  <span className="kv-key">To</span>
                  <span className="kv-val mono" style={{ wordBreak: "break-all" }}>
                    {sentTo}
                  </span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">Amount</span>
                  <span className="kv-val">{sentAmount} QNTO</span>
                </div>
                {sentFee ? (
                  <div className="kv-row">
                    <span className="kv-key">Network fee</span>
                    <span className="kv-val">{formatBaseUnitsToQNTO(sentFee)}</span>
                  </div>
                ) : null}
                <div className="kv-row">
                  <span className="kv-key">Inclusion</span>
                  <span className="kv-val">
                    {trackedTx && !trackedTx.in_mempool
                      ? formatLatency(inclusionMs)
                      : elapsedMs !== null
                        ? `waiting · ${(elapsedMs / 1000).toFixed(1)} s`
                        : "waiting"}
                  </span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">Confirmations</span>
                  <span className="kv-val">
                    {trackedTx ? trackedTx.confirmations.toLocaleString() : "0"}
                  </span>
                </div>
                {receiptBalance ? (
                  <div className="kv-row">
                    <span className="kv-key">Recipient balance now</span>
                    <span className="kv-val">{formatBaseUnitsToQNTO(receiptBalance)}</span>
                  </div>
                ) : null}
                <div className="kv-row">
                  <span className="kv-key">Transaction</span>
                  <span className="kv-val mono" style={{ wordBreak: "break-all" }}>
                    {txHash}
                  </span>
                </div>
              </div>
              <div className="actions" style={{ marginTop: 10 }}>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => void copyHash()}>
                  {hashCopied ? "Copied" : "Copy tx hash"}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => void checkRecipientBalance()}
                  disabled={receiptBalanceBusy}
                >
                  {receiptBalanceBusy ? <span className="spinner" /> : null}
                  Check recipient balance
                </button>
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  onClick={() => {
                    setTxHash(null);
                    setSentAt(null);
                    setTrackedTx(null);
                    setSentFee(null);
                    setReceiptBalance(null);
                    setReceiptBalanceError(null);
                  }}
                >
                  Dismiss
                </button>
              </div>
              {receiptBalanceError ? (
                <div className="field-error" style={{ marginTop: 8 }}>
                  {receiptBalanceError}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      </section>
    </div>
  );
}

type TransactionsViewProps = {
  currentAddress: string | null;
  items: TxItem[];
  hasMore: boolean;
  isLoading: boolean;
  error: string | null;
  onRefresh: () => void;
  onLoadMore: () => void;
};

function TransactionsView({
  currentAddress,
  items,
  hasMore,
  isLoading,
  error,
  onRefresh,
  onLoadMore,
}: TransactionsViewProps) {
  const getBadge = (tx: TxItem) => {
    if (tx.in_mempool) {
      return { label: "Pending", className: "status status-pending" };
    }
    if (tx.is_finalized) {
      return { label: `Finalized · ${tx.confirmations} conf`, className: "status status-finalized" };
    }
    if (tx.confirmations > 0) {
      return { label: `Confirmed · ${tx.confirmations} conf`, className: "status status-confirmed" };
    }
    return { label: "Pending", className: "status status-pending" };
  };

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Transactions</div>
          <div className="view-caption">
            {currentAddress ? `Address: ${currentAddress}` : "No wallet address selected."}
          </div>
        </div>
        <div style={{ display: "flex", gap: 10, alignItems: "center" }}>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onRefresh} disabled={!currentAddress || isLoading}>
            {isLoading ? <span className="spinner" /> : null}
            {isLoading ? "Loading…" : "Refresh"}
          </button>
          <div className="badge badge-info">Live gRPC stream + mempool</div>
        </div>
      </div>

      {error ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Load failed</div>
          <div className="alert-body">{error}</div>
        </div>
      ) : null}

      <section className="card" style={{ padding: 0, overflow: "hidden" }}>
        <div className="card-head" style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--hairline)" }}>
          <div className="card-title">History</div>
          <div className="hint">{items.length ? `${items.length} loaded` : "No transactions"}</div>
        </div>
        <div className="tx-table" role="table" aria-label="Transaction history">
          {items.length === 0 && !isLoading ? (
            <div className="tx-row" role="row">
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">No transactions yet</div>
                <div className="tx-id">No on-chain or mempool transactions found for this address.</div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                —
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">Empty</span>
              </div>
            </div>
          ) : null}
          {items.map((tx) => {
            const badge = getBadge(tx);
            const localTime = new Date(tx.block_timestamp * 1000).toLocaleString();
            return (
              <div className="tx-row" role="row" key={tx.tx_hash}>
                <div className="tx-cell tx-primary" role="cell">
                  <div className="tx-label">{tx.sender === currentAddress ? "Sent" : "Received"}</div>
                  <div className="tx-id">
                    {localTime} • {tx.tx_hash}
                  </div>
                  <div className="tx-meta">
                    {tx.in_mempool
                      ? `Mempool Seen: ${localTime} · Awaiting block inclusion`
                      : `Block Time: ${localTime} · ${tx.is_finalized ? "DAG Finality Reached" : `${tx.confirmations} ${plural(tx.confirmations, "confirmation")}`}`}
                  </div>
                </div>
                <div className="tx-cell tx-amount" role="cell">
                  {formatBaseUnitsToQNTO(tx.amount_base_units)}
                </div>
                <div className="tx-cell tx-status" role="cell">
                  <span className={badge.className}>{badge.label}</span>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {hasMore ? (
        <div style={{ marginTop: 12, display: "flex" }}>
          <button type="button" className="btn btn-secondary" onClick={onLoadMore} disabled={isLoading}>
            {isLoading ? <span className="spinner" /> : null}
            Load more
          </button>
        </div>
      ) : null}
    </div>
  );
}

const PHASE_LABEL: Record<string, string> = {
  producing: "Producing blocks",
  "sync-gated": "Sync-gated",
  pending: "Warming up",
  stalled: "Stalled",
  disabled: "Mining disabled",
  adaptive: "Adaptive mining",
};

function phaseBadgeClass(phase: string | undefined): string {
  switch (phase) {
    case "producing":
      return "badge badge-ok";
    case "sync-gated":
      return "badge badge-warn";
    case "stalled":
      return "badge badge-danger";
    default:
      return "badge";
  }
}

function formatAge(seconds: number | null): string {
  if (seconds === null) return "never";
  if (seconds < 60) return `${seconds}s ago`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ago`;
  return `${Math.floor(seconds / 3600)}h ago`;
}

function formatUptime(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
  const days = Math.floor(seconds / 86_400);
  if (days >= 1) {
    const hours = Math.floor((seconds % 86_400) / 3600);
    return `${days}d ${hours}h`;
  }
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${hours}h ${minutes}m`;
}

function shortId(id: string): string {
  if (!id) return "—";
  if (id.length <= 14) return id;
  return `${id.slice(0, 8)}…${id.slice(-4)}`;
}

function formatLatency(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

type EndpointHealth = "ok" | "down" | "empty";

type MinerViewProps = {
  endpoints: MiningEndpoint[];
  endpointHealth: EndpointHealth[];
  activeEndpointIndex: number | null;
  onSaveEndpoints: (next: MiningEndpoint[]) => void;
};

function MinerView({ endpoints, endpointHealth, activeEndpointIndex, onSaveEndpoints }: MinerViewProps) {
  const [status, setStatus] = useState<MiningStatus | null>(null);
  const [blocks, setBlocks] = useState<MinedBlock[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [endpointDraft, setEndpointDraft] = useState<MiningEndpoint[]>(endpoints);
  const [endpointsDirty, setEndpointsDirty] = useState(false);
  const [rewardCopied, setRewardCopied] = useState(false);
  const [explorer, setExplorer] = useState<ExplorerStats | null>(null);
  const [rewardBalance, setRewardBalance] = useState<string | null>(null);
  const [rewardBalanceError, setRewardBalanceError] = useState<string | null>(null);
  const [sendTo, setSendTo] = useState("");
  const [sendAmount, setSendAmount] = useState("");
  const [sendStage, setSendStage] = useState<"idle" | "review">("idle");
  const [sendBusy, setSendBusy] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sendReceipt, setSendReceipt] = useState<NodeTransferResult | null>(null);
  const [sendTracked, setSendTracked] = useState<ExplorerTx | null>(null);
  const [sendCopied, setSendCopied] = useState(false);
  const [nodeMaxBusy, setNodeMaxBusy] = useState(false);
  const [nodeMaxError, setNodeMaxError] = useState<string | null>(null);
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);

  useEffect(() => {
    if (!endpointsDirty) setEndpointDraft(endpoints);
  }, [endpoints, endpointsDirty]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const [nextStatus, nextBlocks] = await Promise.all([
        invoke<MiningStatus>("get_mining_status"),
        invoke<MinedBlock[]>("get_recent_blocks", { limit: 24 }),
      ]);
      setStatus(nextStatus);
      setBlocks(nextBlocks);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 2000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const rewardAddress = status?.reward_address ?? "";
  const rewardsMined = status?.rewards_mined_base_units ?? "0";
  const lastReward = status?.last_reward_base_units ?? "0";
  const rewardIsThisWallet = Boolean(rewardAddress && currentAddress && rewardAddress === currentAddress);
  const rewardHint = status?.treasury_active
    ? `Producer keeps ${100 - (status.treasury_percent ?? 10)}% · treasury takes ${status.treasury_percent ?? 10}% from block ${status.treasury_activation_height ?? 0}`
    : `Producer keeps 100% until treasury activation at block ${status?.treasury_activation_height ?? "—"}`;

  useEffect(() => {
    let alive = true;
    const poll = async () => {
      try {
        const next = await invoke<ExplorerStats>("get_explorer_stats", { apiAddr: null });
        if (alive) setExplorer(next);
      } catch {
        if (alive) setExplorer(null);
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 5000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (!rewardAddress) {
      setRewardBalance(null);
      setRewardBalanceError(null);
      return;
    }
    let alive = true;
    const poll = async () => {
      try {
        const next = await invoke<WalletBalance>("get_wallet_balance", { address: rewardAddress });
        if (!alive) return;
        setRewardBalance(next.balance);
        setRewardBalanceError(null);
      } catch (err) {
        if (!alive) return;
        setRewardBalance(null);
        setRewardBalanceError(err instanceof Error ? err.message : String(err));
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 5000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [rewardAddress]);

  useEffect(() => {
    if (!sendReceipt) {
      setSendTracked(null);
      return;
    }
    let alive = true;
    let timer: number | null = null;
    const find = (next: ExplorerStats) =>
      [...next.pending_transactions, ...next.recent_transactions].find(
        (tx) => tx.id === sendReceipt.tx_id,
      ) ?? null;
    const poll = async () => {
      try {
        const next = await invoke<ExplorerStats>("get_explorer_stats", { apiAddr: null });
        if (!alive) return;
        const found = find(next);
        setSendTracked(found);
        if (found?.finalized && timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
      } catch {
        // keep the broadcast receipt visible; a later poll may find it
      }
    };
    void poll();
    timer = window.setInterval(() => void poll(), 2000);
    return () => {
      alive = false;
      if (timer !== null) window.clearInterval(timer);
    };
  }, [sendReceipt]);

  const copyRewardAddress = async () => {
    if (!rewardAddress) return;
    try {
      await navigator.clipboard.writeText(rewardAddress);
      setRewardCopied(true);
      window.setTimeout(() => setRewardCopied(false), 1400);
    } catch {
      // clipboard unavailable; the full address is still visible on hover
    }
  };

  const sendToValid = /^[0-9a-fA-F]{64}$/.test(sendTo.trim());
  const sendAmountValid =
    /^\d+(\.\d{1,9})?$/.test(sendAmount.trim()) && Number(sendAmount) > 0;
  const canReviewSend = sendToValid && sendAmountValid && !sendBusy;

  const submitSend = async () => {
    if (!canReviewSend) return;
    setSendBusy(true);
    setSendError(null);
    try {
      const result = await invoke<NodeTransferResult>("node_transfer", {
        recipient: sendTo.trim().toLowerCase(),
        amountString: sendAmount.trim(),
      });
      setSendReceipt(result);
      setSendStage("idle");
      setSendTo("");
      setSendAmount("");
      void refresh();
    } catch (err) {
      setSendError(err instanceof Error ? err.message : String(err));
    } finally {
      setSendBusy(false);
    }
  };

  const copySendTx = async () => {
    if (!sendReceipt) return;
    try {
      await navigator.clipboard.writeText(sendReceipt.tx_id);
      setSendCopied(true);
      window.setTimeout(() => setSendCopied(false), 1400);
    } catch {
      // clipboard unavailable; the full id is visible below
    }
  };

  const useMyWallet = () => {
    if (!currentAddress) return;
    setSendTo(currentAddress);
    setSendError(null);
    setNodeMaxError(null);
  };

  const fillNodeMax = async () => {
    setNodeMaxBusy(true);
    setNodeMaxError(null);
    try {
      const resp = await invoke<NodeWithdrawalMax>("node_max_withdrawal");
      setSendAmount(baseUnitsToQntoAmount(resp.amount));
      setSendError(null);
    } catch (err) {
      setNodeMaxError(err instanceof Error ? err.message : String(err));
    } finally {
      setNodeMaxBusy(false);
    }
  };

  const addEndpoint = () => {
    if (endpointDraft.length >= 3) return;
    const index = endpointDraft.length;
    const region = ["US", "EU", "ASIA"][index] ?? `NODE ${index + 1}`;
    setEndpointDraft((prev) => [...prev, { region, apiAddr: "", rpcAddr: "" }]);
    setEndpointsDirty(true);
  };

  const removeEndpoint = (index: number) => {
    if (endpointDraft.length <= 1) return;
    setEndpointDraft((prev) => prev.filter((_, i) => i !== index));
    setEndpointsDirty(true);
  };

  const nodeShare = (key: "1h" | "24h"): number | null => {
    const validator = status?.validator_id.toLowerCase();
    if (!validator || !explorer) return null;
    const producer = explorer.windows[key].top_producers.find(
      (entry) => entry.validator.toLowerCase() === validator,
    );
    return producer ? Math.round(producer.share * 100) : 0;
  };
  const share1h = nodeShare("1h");
  const share24h = nodeShare("24h");

  const updateEndpointDraft = (index: number, patch: Partial<MiningEndpoint>) => {
    setEndpointDraft((prev) => prev.map((entry, i) => (i === index ? { ...entry, ...patch } : entry)));
    setEndpointsDirty(true);
  };

  const saveEndpoints = () => {
    const next = endpointDraft.map((entry, index) => ({
      region: entry.region.trim().toUpperCase() || ["US", "EU", "ASIA"][index],
      apiAddr: entry.apiAddr.trim().replace(/^https?:\/\//i, ""),
      rpcAddr: entry.rpcAddr.trim().replace(/^https?:\/\//i, ""),
    }));
    setEndpointDraft(next);
    setEndpointsDirty(false);
    onSaveEndpoints(next);
  };

  const resetEndpoints = () => {
    setEndpointDraft(endpoints);
    setEndpointsDirty(false);
  };

  const distribution = useMemo(() => {
    const counts = new Map<string, number>();
    for (const block of blocks) {
      const key = block.validator || block.miner || "unknown";
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1]);
  }, [blocks]);

  const thisNodeBlocks = useMemo(
    () => (status ? blocks.filter((b) => b.validator === status.validator_id).length : 0),
    [blocks, status],
  );

  const phaseLabel = status ? PHASE_LABEL[status.phase] ?? status.phase : "Connecting";
  const nextBlockIn =
    status && status.phase === "producing" && status.last_block_age_secs !== null
      ? Math.max(0, status.block_interval_ms / 1000 - status.last_block_age_secs)
      : null;
  const receiptBadgeClass = !sendTracked
    ? "badge badge-info"
    : sendTracked.finalized
      ? "badge badge-ok"
      : sendTracked.status === "pending"
        ? "badge badge-warn"
        : "badge badge-info";
  const receiptStatus = !sendTracked
    ? "Broadcast · waiting for mempool"
    : sendTracked.status === "finalized"
      ? `Finalized · ${sendTracked.confirmations} confirmations`
      : sendTracked.status === "confirmed"
        ? `Included in block #${sendTracked.block_height.toLocaleString()} · ${sendTracked.confirmations} confirmations`
        : "Pending in mempool";

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Miner</div>
          <div className="view-caption">
            Live block-production pipeline of the node this wallet is connected to.
          </div>
        </div>
        <div style={{ display: "flex", gap: 10, alignItems: "center" }}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void refresh()}
            disabled={loading}
          >
            {loading ? <span className="spinner" /> : null}
            {loading ? "Refreshing…" : "Refresh"}
          </button>
          <div className={phaseBadgeClass(status?.phase)}>
            <span className={`phase-dot phase-${status?.phase ?? "disabled"}`} />
            {phaseLabel}
          </div>
        </div>
      </div>

      {error ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Node API unreachable</div>
          <div className="alert-body">{error}</div>
        </div>
      ) : null}

      <div className="grid-4">
        <section className="card">
          <div className="stat">
            <span className="stat-label">Phase</span>
            <span className="stat-value stat-value-sm">{phaseLabel}</span>
            <span className="stat-hint">
              {status && status.sync_backlog > 0
                ? `${status.sync_backlog} sync block(s) parked — mining pauses until the backlog drains`
                : status && status.last_block_age_secs !== null
                  ? `Last block mined ${formatAge(status.last_block_age_secs)}`
                  : "Waiting for the first mined block"}
            </span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Blocks mined · this run</span>
            <span className="stat-value">{status ? status.blocks_mined.toLocaleString() : "—"}</span>
            <span className="stat-hint">
              {status
                ? `${status.candidates_created.toLocaleString()} candidates created`
                : "Connecting to node"}
            </span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Next block</span>
            <span className="stat-value stat-value-sm">
              {nextBlockIn === null ? "—" : nextBlockIn <= 0 ? "due now" : `${Math.ceil(nextBlockIn)} s`}
            </span>
            <span className="stat-hint">
              {status
                ? `${(status.block_interval_ms / 1000).toFixed(1)} s target · ${status.workers} workers`
                : "Connecting to node"}
            </span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Difficulty</span>
            <span className="stat-value stat-value-sm">
              {explorer ? explorer.difficulty.toLocaleString() : "—"}
            </span>
            <span className="stat-hint">
              {explorer
                ? `1h avg ${Math.round(explorer.windows["1h"].avg_difficulty).toLocaleString()} · peak ${explorer.windows["1h"].peak_difficulty.toLocaleString()}`
                : "Waiting for explorer data"}
            </span>
          </div>
        </section>
      </div>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-title">This node</div>
        <div className="kv" style={{ marginTop: 8 }}>
          <div className="kv-row">
            <span className="kv-key">Validator</span>
            <span className="kv-val" title={status?.validator_id ?? ""}>
              {status ? shortId(status.validator_id) : "—"}
            </span>
          </div>
          <div className="kv-row">
            <span className="kv-key">Producer</span>
            <span className="kv-val">{status?.producer_type ?? "—"}</span>
          </div>
          <div className="kv-row">
            <span className="kv-key">Mining</span>
            <span className="kv-val">{status?.mining_enabled ? "enabled" : "disabled"}</span>
          </div>
          <div className="kv-row">
            <span className="kv-key">Uptime</span>
            <span className="kv-val">
              {status ? `${formatUptime(status.uptime_secs)} · ${status.workers} workers` : "—"}
            </span>
          </div>
          <div className="kv-row">
            <span className="kv-key">Network share · 1h / 24h</span>
            <span className="kv-val">
              {share1h === null || share24h === null ? "—" : `${share1h}% / ${share24h}%`}
            </span>
          </div>
          <div className="kv-row">
            <span className="kv-key">Share of last {blocks.length} blocks</span>
            <span className="kv-val">
              {thisNodeBlocks} · {blocks.length ? Math.round((thisNodeBlocks / blocks.length) * 100) : 0}%
            </span>
          </div>
        </div>
      </section>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-head" style={{ marginBottom: 8 }}>
          <div className="card-title">Rewards</div>
          <div className="hint">coinbase · this run</div>
        </div>
        <div className="grid-3">
          <div className="stat">
            <span className="stat-label">Earned by this node</span>
            <span className="stat-value stat-value-sm">{formatBaseUnitsToQNTO(rewardsMined)}</span>
            <span className="stat-hint">Cumulative since node start</span>
          </div>
          <div className="stat">
            <span className="stat-label">Last block reward</span>
            <span className="stat-value stat-value-sm">{formatBaseUnitsToQNTO(lastReward)}</span>
            <span className="stat-hint">Subsidy + transaction fees</span>
          </div>
          <div className="stat">
            <span className="stat-label">Pool split</span>
            <span className="stat-value stat-value-sm">{status?.treasury_active ? "90 / 10" : "100 / 0"}</span>
            <span className="stat-hint">{status?.treasury_active ? "Producer / treasury" : "Producer / treasury (pre-activation)"}</span>
          </div>
        </div>
        <div className="kv" style={{ marginTop: 10 }}>
          <div className="kv-row">
            <span className="kv-key">Rewards paid to</span>
            <span className="kv-val mono" style={{ display: "flex", gap: 8, alignItems: "center", minWidth: 0 }}>
              <span title={rewardAddress} style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {rewardAddress ? shortId(rewardAddress) : "—"}
              </span>
              {rewardAddress ? (
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => void copyRewardAddress()}>
                  {rewardCopied ? "Copied" : "Copy"}
                </button>
              ) : null}
              {rewardAddress ? (
                <span className={rewardIsThisWallet ? "badge badge-ok" : "badge badge-info"}>
                  {rewardIsThisWallet ? "This wallet" : "Node validator account"}
                </span>
              ) : null}
            </span>
          </div>
        </div>
        <div className="hint" style={{ marginTop: 8 }}>
          {rewardIsThisWallet
            ? "Rewards are coinbase-paid straight into this wallet."
            : "Coinbase pays the node's validator account above. That address is derived from the node key by the protocol, so it cannot be pointed at a desktop wallet — use the withdrawal form below to move rewards to this wallet."}{" "}
          {rewardHint}.
        </div>
      </section>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-head" style={{ marginBottom: 8 }}>
          <div>
            <div className="card-title">Withdraw mining rewards</div>
            <div className="hint">
              move funds from the node's validator account into any wallet · signed locally
            </div>
          </div>
          <span className={rewardBalanceError ? "badge badge-danger" : "badge badge-info"}>
            {rewardBalanceError
              ? "RPC unavailable"
              : rewardBalance
                ? `${formatBaseUnitsToQNTO(rewardBalance)} available`
                : "loading balance"}
          </span>
        </div>
        <div className="grid-3" style={{ marginBottom: 12 }}>
          <div className="stat">
            <span className="stat-label">Node account balance</span>
            <span className="stat-value stat-value-sm">
              {rewardBalance ? formatBaseUnitsToQNTO(rewardBalance) : "—"}
            </span>
            <span className="stat-hint">
              {rewardBalanceError ? rewardBalanceError : "includes coinbase rewards · live RPC"}
            </span>
          </div>
          <div className="stat">
            <span className="stat-label">Reward address</span>
            <span className="stat-value stat-value-sm" title={rewardAddress}>
              {rewardAddress ? shortId(rewardAddress) : "—"}
            </span>
            <span className="stat-hint">protocol-bound to the validator key</span>
          </div>
          <div className="stat">
            <span className="stat-label">Signing</span>
            <span className="stat-value stat-value-sm">Node wallet</span>
            <span className="stat-hint">loopback only · no desktop password</span>
          </div>
        </div>
        <div className="grid-2">
          <label className="field">
            <span className="field-label">Recipient</span>
            <input
              className="input"
              value={sendTo}
              spellCheck={false}
              disabled={sendStage === "review" || sendBusy}
              placeholder="64-char recipient address"
              onChange={(e) => {
                setSendTo(e.currentTarget.value);
                setSendError(null);
              }}
            />
          </label>
          <label className="field">
            <span className="field-label">Amount (QNTO)</span>
            <input
              className="input"
              value={sendAmount}
              inputMode="decimal"
              disabled={sendStage === "review" || sendBusy}
              placeholder="0.1"
              onChange={(e) => {
                setSendAmount(e.currentTarget.value);
                setSendError(null);
                setNodeMaxError(null);
              }}
            />
          </label>
        </div>
        <div className="chip-row" style={{ marginTop: 10 }}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={useMyWallet}
            disabled={!currentAddress || sendStage === "review" || sendBusy}
          >
            Use my wallet
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void fillNodeMax()}
            disabled={sendStage === "review" || sendBusy || nodeMaxBusy}
          >
            {nodeMaxBusy ? <span className="spinner" /> : null}
            Largest single withdrawal
          </button>
        </div>
        <div className="hint" style={{ marginTop: 8 }}>
          The node spends one reward output per transfer. “Largest single withdrawal” fills the
          biggest output minus the node's fixed fee; repeat it to move more.
        </div>
        {nodeMaxError ? (
          <div className="field-error" style={{ marginTop: 6 }}>
            {nodeMaxError}
          </div>
        ) : null}
        {sendTo.length > 0 && !sendToValid ? (
          <div className="hint" style={{ color: "var(--warning)", marginTop: 6 }}>
            Recipient must be 64 hex characters.
          </div>
        ) : null}
        {sendAmount.length > 0 && !sendAmountValid ? (
          <div className="hint" style={{ color: "var(--warning)", marginTop: 6 }}>
            Amount must be greater than zero with at most 9 decimals.
          </div>
        ) : null}
        {sendStage === "review" ? (
          <div className="alert alert-info" style={{ marginTop: 12 }}>
            <div className="alert-title">Confirm node-wallet send</div>
            <div className="alert-body">
              Send {sendAmount.trim()} QNTO to {shortId(sendTo.trim())} from{" "}
              {shortId(rewardAddress)}. The node's validator key signs immediately; this cannot be
              reversed.
            </div>
          </div>
        ) : null}
        {sendError ? (
          <div className="alert alert-error" style={{ marginTop: 12 }}>
            <div className="alert-title">Send failed</div>
            <div className="alert-body">{sendError}</div>
          </div>
        ) : null}
        <div className="actions" style={{ marginTop: 12 }}>
          {sendStage === "review" ? (
            <>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                onClick={() => void submitSend()}
                disabled={sendBusy}
              >
                {sendBusy ? <span className="spinner" /> : null}
                {sendBusy ? "Sending…" : "Confirm send"}
              </button>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => {
                  setSendStage("idle");
                  setSendError(null);
                }}
                disabled={sendBusy}
              >
                Cancel
              </button>
            </>
          ) : (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => {
                setSendError(null);
                setSendStage("review");
              }}
              disabled={!canReviewSend}
            >
              Review send
            </button>
          )}
          <div className="hint">
            Uses the node's own wallet, not this desktop wallet. The node API must be on loopback.
          </div>
        </div>
        {sendReceipt ? (
          <div style={{ marginTop: 14, borderTop: "1px solid var(--hairline)", paddingTop: 12 }}>
            <div className="card-head" style={{ marginBottom: 8 }}>
              <div>
                <div className="card-title">Last node send</div>
                <div className="hint">{shortId(sendReceipt.tx_id)}</div>
              </div>
              <span className={receiptBadgeClass}>{receiptStatus}</span>
            </div>
            <div className="kv">
              <div className="kv-row">
                <span className="kv-key">To</span>
                <span className="kv-val mono" style={{ wordBreak: "break-all" }}>
                  {sendReceipt.receiver}
                </span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Amount</span>
                <span className="kv-val">{formatBaseUnitsToQNTO(sendReceipt.amount)}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Fee</span>
                <span className="kv-val">{formatBaseUnitsToQNTO(sendReceipt.fee)}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Inclusion</span>
                <span className="kv-val">
                  {sendTracked?.latency_ms != null
                    ? formatLatency(sendTracked.latency_ms)
                    : sendTracked
                      ? "waiting for block"
                      : "waiting for mempool"}
                </span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Confirmations</span>
                <span className="kv-val">
                  {sendTracked ? sendTracked.confirmations.toLocaleString() : "0"}
                </span>
              </div>
            </div>
            <div className="actions" style={{ marginTop: 10 }}>
              <button type="button" className="btn btn-ghost btn-sm" onClick={() => void copySendTx()}>
                {sendCopied ? "Copied" : "Copy tx id"}
              </button>
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                onClick={() => {
                  setSendReceipt(null);
                  setSendTracked(null);
                }}
              >
                Dismiss
              </button>
            </div>
          </div>
        ) : null}
      </section>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-head" style={{ marginBottom: 8 }}>
          <div className="card-title">Node endpoints</div>
          <div className="hint">one reachable node is enough · extra rows are failover</div>
        </div>
        <div className="endpoint-list">
          {endpointDraft.map((entry, index) => {
            const health = endpointHealth[index] ?? "empty";
            const isActive = activeEndpointIndex === index && health === "ok";
            return (
              <div className={isActive ? "endpoint-row endpoint-row-active" : "endpoint-row"} key={index}>
                <span className="endpoint-region">{entry.region}</span>
                <div className="endpoint-inputs">
                  <label className="endpoint-field">
                    <span>API</span>
                    <input
                      className="input"
                      value={entry.apiAddr}
                      onChange={(e) => updateEndpointDraft(index, { apiAddr: e.currentTarget.value })}
                      placeholder="host:port"
                      spellCheck={false}
                    />
                  </label>
                  <label className="endpoint-field">
                    <span>RPC</span>
                    <input
                      className="input"
                      value={entry.rpcAddr}
                      onChange={(e) => updateEndpointDraft(index, { rpcAddr: e.currentTarget.value })}
                      placeholder="host:port (optional)"
                      spellCheck={false}
                    />
                  </label>
                </div>
                <div className="endpoint-actions">
                  <span className={`endpoint-status endpoint-status-${health}`}>
                    {isActive ? "Active" : health === "ok" ? "Standby" : health === "down" ? "Offline" : "Empty"}
                  </span>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => removeEndpoint(index)}
                    disabled={endpointDraft.length <= 1 || sendStage === "review"}
                    title={endpointDraft.length <= 1 ? "Keep at least one endpoint" : "Remove this endpoint"}
                  >
                    Remove
                  </button>
                </div>
              </div>
            );
          })}
        </div>
        <div className="actions" style={{ marginTop: 10 }}>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={saveEndpoints}
            disabled={!endpointsDirty || endpointDraft.some((entry) => !entry.apiAddr.trim())}
          >
            Save endpoints
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={addEndpoint}
            disabled={endpointDraft.length >= 3 || sendStage === "review"}
          >
            Add failover endpoint
          </button>
          <button type="button" className="btn btn-secondary btn-sm" onClick={resetEndpoints} disabled={!endpointsDirty}>
            Discard
          </button>
          <div className="hint">Checked every 8s · mining, balance and history follow the active node.</div>
        </div>
      </section>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-title">Producer distribution · last {blocks.length} blocks</div>
        {distribution.length === 0 ? (
          <div className="card-hint">No blocks observed yet.</div>
        ) : (
          <div className="stack" style={{ marginTop: 8 }}>
            {distribution.map(([id, count]) => {
              const pct = Math.round((count / blocks.length) * 100);
              const isThis = status?.validator_id === id;
              return (
                <div className="dist-row" key={id}>
                  <span className="dist-id" title={id}>
                    {isThis ? "This node · " : ""}
                    {shortId(id)}
                  </span>
                  <span className="dist-bar">
                    <span
                      className={isThis ? "dist-bar-fill dist-bar-fill-this" : "dist-bar-fill"}
                      style={{ width: `${Math.max(pct, 2)}%` }}
                    />
                  </span>
                  <span className="dist-count">
                    {count} · {pct}%
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </section>

      <section className="card" style={{ padding: 0, overflow: "hidden" }}>
        <div className="card-head" style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--hairline)" }}>
          <div className="card-title">Recent blocks</div>
          <div className="hint">newest first</div>
        </div>
        <div className="tx-table" role="table">
          <div className="tx-row tx-row-head" role="row">
            <div className="tx-cell tx-primary" role="cell">
              Block
            </div>
            <div className="tx-cell tx-amount" role="cell">
              Transactions
            </div>
            <div className="tx-cell tx-status" role="cell">
              Producer
            </div>
          </div>
          {blocks.length === 0 ? (
            <div className="tx-row" role="row">
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">No blocks yet</div>
                <div className="tx-id">Blocks will stream in as the node produces them.</div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                -
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">Empty</span>
              </div>
            </div>
          ) : (
            blocks.map((block) => {
              const isThis = status?.validator_id === block.validator;
              return (
                <div className="tx-row" role="row" key={block.id}>
                  <div className="tx-cell tx-primary" role="cell">
                    <div className="tx-label">
                      #{block.height.toLocaleString()} · {formatAge(Math.max(0, (status?.now_unix ?? Math.floor(Date.now() / 1000)) - block.timestamp))}
                    </div>
                    <div className="tx-id">{block.id}</div>
                  </div>
                  <div className="tx-cell tx-amount" role="cell">
                    {block.tx_count}
                  </div>
                  <div className="tx-cell tx-status" role="cell">
                    <span className={isThis ? "badge badge-info" : "badge"} title={block.validator}>
                      {isThis ? "This node" : shortId(block.validator || block.miner)}
                    </span>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </section>
    </div>
  );
}

function ExplorerView() {
  const [stats, setStats] = useState<ExplorerStats | null>(null);
  const [statsError, setStatsError] = useState<string | null>(null);
  const [blocks, setBlocks] = useState<MinedBlock[]>([]);
  const [blocksError, setBlocksError] = useState<string | null>(null);
  const [freshHeights, setFreshHeights] = useState<number[]>([]);
  const [freshTxIds, setFreshTxIds] = useState<string[]>([]);
  const [windowKey, setWindowKey] = useState<ExplorerWindowKey>("1h");
  const [producerWindow, setProducerWindow] = useState<"1h" | "24h">("1h");
  const [expanded, setExpanded] = useState<string | null>(null);
  const [detail, setDetail] = useState<string | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [query, setQuery] = useState("");
  const [lookupBusy, setLookupBusy] = useState(false);
  const [lookupLabel, setLookupLabel] = useState<string | null>(null);
  const [lookupBody, setLookupBody] = useState<string | null>(null);
  const [lookupError, setLookupError] = useState<string | null>(null);
  const prevTopRef = useRef<number | null>(null);
  const prevTxIdsRef = useRef<Set<string> | null>(null);
  const freshTxTimerRef = useRef<number | null>(null);

  useEffect(() => {
    let alive = true;
    const poll = async () => {
      try {
        const next = await invoke<ExplorerStats>("get_explorer_stats", { apiAddr: null });
        if (!alive) return;
        const ids = new Set(
          [...next.pending_transactions, ...next.recent_transactions].map((tx) => tx.id),
        );
        const prev = prevTxIdsRef.current;
        if (prev && prev.size > 0) {
          const fresh = [...ids].filter((id) => !prev.has(id));
          if (fresh.length > 0) {
            setFreshTxIds(fresh);
            if (freshTxTimerRef.current !== null) {
              window.clearTimeout(freshTxTimerRef.current);
            }
            freshTxTimerRef.current = window.setTimeout(() => setFreshTxIds([]), 2200);
          }
        }
        prevTxIdsRef.current = ids;
        setStats(next);
        setStatsError(null);
      } catch (err) {
        if (!alive) return;
        setStatsError(err instanceof Error ? err.message : String(err));
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 3000);
    return () => {
      alive = false;
      window.clearInterval(timer);
      if (freshTxTimerRef.current !== null) {
        window.clearTimeout(freshTxTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    let alive = true;
    const poll = async () => {
      try {
        const next = await invoke<MinedBlock[]>("get_recent_blocks", { limit: 24 });
        if (!alive) return;
        setBlocksError(null);
        next.sort((a, b) => b.height - a.height);
        const top = next[0]?.height ?? null;
        const prevTop = prevTopRef.current;
        if (prevTop != null && top != null && top > prevTop) {
          setFreshHeights(next.filter((block) => block.height > prevTop).map((block) => block.height));
        } else if (prevTop != null) {
          setFreshHeights([]);
        }
        prevTopRef.current = top;
        setBlocks(next);
      } catch (err) {
        if (!alive) return;
        setBlocksError(err instanceof Error ? err.message : String(err));
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 5000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  const pretty = (raw: string): string => {
    try {
      return JSON.stringify(JSON.parse(raw), null, 2);
    } catch {
      return raw;
    }
  };

  const toggleBlock = useCallback(
    async (id: string) => {
      if (expanded === id) {
        setExpanded(null);
        setDetail(null);
        setDetailError(null);
        return;
      }
      setExpanded(id);
      setDetail(null);
      setDetailError(null);
      setDetailLoading(true);
      try {
        const res = await invoke<ApiGetResult>("api_get", { path: `/block/${id}`, apiAddr: null });
        if (res.status === 200) {
          setDetail(pretty(res.body));
        } else {
          setDetailError(`node returned HTTP ${res.status}`);
        }
      } catch (err) {
        setDetailError(err instanceof Error ? err.message : String(err));
      } finally {
        setDetailLoading(false);
      }
    },
    [expanded],
  );

  const lookupFor = useCallback(async (q: string) => {
    setLookupBody(null);
    setLookupLabel(null);
    setLookupError(null);
    if (!/^[0-9a-fA-F]{64}$/.test(q)) {
      setLookupError("Enter a 64-char hex block id, transaction hash, or address.");
      return;
    }
    setLookupBusy(true);
    try {
      const candidates = [`/tx/${q}`, `/block/${q}`, `/address/${q}`];
      for (const path of candidates) {
        const res = await invoke<ApiGetResult>("api_get", { path, apiAddr: null });
        if (res.status === 200 && res.body.trim() !== "" && res.body.trim() !== "{}") {
          setLookupLabel(`${path} · HTTP ${res.status}`);
          setLookupBody(pretty(res.body));
          return;
        }
      }
      setLookupError("Not found — no tx, block, or account matches this id on the selected node.");
    } catch (err) {
      setLookupError(err instanceof Error ? err.message : String(err));
    } finally {
      setLookupBusy(false);
    }
  }, []);

  const lookup = useCallback(() => {
    void lookupFor(query.trim());
  }, [lookupFor, query]);

  const inspectTx = (id: string) => {
    setQuery(id);
    void lookupFor(id);
    window.setTimeout(() => {
      document.getElementById("explorer-lookup")?.scrollIntoView({ behavior: "smooth", block: "center" });
    }, 60);
  };

  const nowSecs = Math.floor(Date.now() / 1000);
  const windowStats = stats?.windows[windowKey];
  const producerStats =
    stats?.windows[producerWindow] ?? stats?.windows["1h"] ?? null;
  const pendingTx = stats?.pending_transactions ?? [];
  const recentTx = stats?.recent_transactions ?? [];
  const series = stats?.difficulty_series ?? [];
  const maxDifficulty = series.reduce((max, point) => Math.max(max, point.difficulty), 1);
  const error = statsError ?? blocksError;
  const windowKeys: ExplorerWindowKey[] = ["1h", "4h", "24h", "1W", "1M", "1Y"];

  const renderExplorerTx = (tx: ExplorerTx) => {
    const isFresh = freshTxIds.includes(tx.id);
    const statusClass =
      tx.status === "pending"
        ? "status status-pending"
        : tx.status === "finalized"
          ? "status status-finalized"
          : "status status-confirmed";
    const statusLabel =
      tx.status === "pending"
        ? "Pending"
        : tx.status === "finalized"
          ? `Finalized · ${tx.confirmations} conf`
          : `Confirmed · ${tx.confirmations} conf`;
    return (
      <div
        className={isFresh ? "tx-row explorer-row explorer-row-new" : "tx-row explorer-row"}
        role="row"
        key={tx.id}
        onClick={() => inspectTx(tx.id)}
        title={`Inspect ${tx.id}`}
      >
        <div className="tx-cell tx-primary" role="cell">
          <div className="tx-label">
            {formatAge(tx.age_secs)}
            {isFresh ? <span className="badge badge-ok explorer-new-badge">new</span> : null}
          </div>
          <div className="tx-id">{tx.id}</div>
          <div className="tx-meta" title={`${tx.sender} → ${tx.receiver}`}>
            {shortId(tx.sender)} → {shortId(tx.receiver)} · {tx.kind}
          </div>
        </div>
        <div className="tx-cell tx-amount" role="cell">
          {formatBaseUnitsToQNTO(tx.amount)}
        </div>
        <div className="tx-cell tx-status" role="cell">
          <span className={statusClass}>{statusLabel}</span>
          {tx.latency_ms !== null ? (
            <div className="tx-meta">included in {formatLatency(tx.latency_ms)}</div>
          ) : null}
        </div>
      </div>
    );
  };

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Explorer</div>
          <div className="view-caption">
            Real DAG data from the selected node — difficulty, transfer throughput, inclusion
            speed, live transactions, and producers.
          </div>
        </div>
        <div className={statsError ? "badge badge-danger" : "badge badge-ok"}>
          {statsError
            ? "explorer unavailable"
            : stats
              ? `tip #${stats.height.toLocaleString()}`
              : "connecting"}
        </div>
      </div>

      {error ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">
            {statsError ? "Explorer feed unavailable" : "Blocks feed unavailable"}
          </div>
          <div className="alert-body">{error}</div>
        </div>
      ) : null}

      <div className="grid-4">
        <div className="card">
          <div className="stat">
            <span className="stat-label">Height</span>
            <span className="stat-value">{stats ? stats.height.toLocaleString() : "—"}</span>
            <span className="stat-hint">
              latest block {formatAge(stats?.latest_block_age_secs ?? null)}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Current difficulty</span>
            <span className="stat-value">{stats ? stats.difficulty.toLocaleString() : "—"}</span>
            <span className="stat-hint">
              {windowStats
                ? `${windowKey} avg ${Math.round(windowStats.avg_difficulty).toLocaleString()} · peak ${windowStats.peak_difficulty.toLocaleString()}`
                : "waiting for node data"}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Transfer speed</span>
            <span className="stat-value stat-value-sm">
              {formatLatency(windowStats?.avg_inclusion_ms ?? null)}
            </span>
            <span className="stat-hint">
              {windowStats?.median_inclusion_ms != null
                ? `${windowKey} median ${formatLatency(windowStats.median_inclusion_ms)} · submit → block`
                : "no transfers in this window"}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Finality</span>
            <span className="stat-value stat-value-sm">
              {stats && stats.finality_ms > 0 ? formatLatency(stats.finality_ms) : "—"}
            </span>
            <span className="stat-hint">
              {stats && stats.finality_ms > 0 ? "node consensus metric" : "no finality sample yet"}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Transfer TPS</span>
            <span className="stat-value stat-value-sm">
              {windowStats ? windowStats.avg_transfer_tps.toFixed(2) : "—"}
            </span>
            <span className="stat-hint">
              now {stats ? stats.tps_current.toFixed(2) : "—"} · node 1h avg{" "}
              {stats ? stats.tps_average_1h.toFixed(2) : "—"}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Mempool</span>
            <span className="stat-value">{stats ? stats.mempool_size.toLocaleString() : "—"}</span>
            <span className="stat-hint">pending transfers</span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Peers</span>
            <span className="stat-value">{stats ? stats.peer_count.toLocaleString() : "—"}</span>
            <span className="stat-hint">
              {stats ? `${stats.validator_count.toLocaleString()} validators` : "connecting"}
            </span>
          </div>
        </div>
        <div className="card">
          <div className="stat">
            <span className="stat-label">Block interval</span>
            <span className="stat-value stat-value-sm">
              {stats ? `${(stats.avg_block_interval_ms / 1000).toFixed(2)} s` : "—"}
            </span>
            <span className="stat-hint">
              target {stats ? `${(stats.target_block_ms / 1000).toFixed(2)} s` : "—"} · measured
            </span>
          </div>
        </div>
      </div>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-head">
          <div>
            <div className="card-title">Transfer activity</div>
            <div className="hint">confirmed transfers · coinbase excluded · real DAG data</div>
          </div>
          <div className="chip-row">
            {windowKeys.map((key) => (
              <button
                type="button"
                key={key}
                className={key === windowKey ? "chip chip-active" : "chip"}
                onClick={() => setWindowKey(key)}
              >
                {key}
              </button>
            ))}
          </div>
        </div>
        {windowStats ? (
          <>
            <div className="grid-4" style={{ marginTop: 12, marginBottom: 0 }}>
              <div className="stat">
                <span className="stat-label">Transfers</span>
                <span className="stat-value stat-value-sm">
                  {windowStats.transfers.toLocaleString()}
                </span>
                <span className="stat-hint">{windowStats.blocks.toLocaleString()} blocks</span>
              </div>
              <div className="stat">
                <span className="stat-label">Volume</span>
                <span className="stat-value stat-value-sm">
                  {formatQntoCompact(windowStats.volume_base_units)}
                </span>
                <span className="stat-hint">sum of transfer amounts</span>
              </div>
              <div className="stat">
                <span className="stat-label">Unique senders</span>
                <span className="stat-value stat-value-sm">
                  {windowStats.unique_senders.toLocaleString()}
                </span>
                <span className="stat-hint">distinct sending addresses</span>
              </div>
              <div className="stat">
                <span className="stat-label">Coinbase excluded</span>
                <span className="stat-value stat-value-sm">
                  {windowStats.coinbase_transactions.toLocaleString()}
                </span>
                <span className="stat-hint">block rewards in window</span>
              </div>
              <div className="stat">
                <span className="stat-label">Avg inclusion</span>
                <span className="stat-value stat-value-sm">
                  {formatLatency(windowStats.avg_inclusion_ms)}
                </span>
                <span className="stat-hint">submission → block</span>
              </div>
              <div className="stat">
                <span className="stat-label">Median inclusion</span>
                <span className="stat-value stat-value-sm">
                  {formatLatency(windowStats.median_inclusion_ms)}
                </span>
                <span className="stat-hint">half of transfers faster</span>
              </div>
              <div className="stat">
                <span className="stat-label">Avg transfer TPS</span>
                <span className="stat-value stat-value-sm">
                  {windowStats.avg_transfer_tps.toFixed(3)}
                </span>
                <span className="stat-hint">transfers / covered seconds</span>
              </div>
              <div className="stat">
                <span className="stat-label">Total TPS</span>
                <span className="stat-value stat-value-sm">
                  {windowStats.avg_total_tps.toFixed(3)}
                </span>
                <span className="stat-hint">includes coinbase</span>
              </div>
            </div>
            <div className="hint" style={{ marginTop: 10 }}>
              Window covers {formatUptime(windowStats.covered_secs)} ·{" "}
              {windowStats.blocks.toLocaleString()} blocks ·{" "}
              {windowStats.coinbase_transactions.toLocaleString()} coinbase txs excluded ·
              difficulty avg {Math.round(windowStats.avg_difficulty).toLocaleString()} · peak{" "}
              {windowStats.peak_difficulty.toLocaleString()}.
            </div>
          </>
        ) : (
          <div className="card-hint" style={{ marginTop: 10 }}>
            Waiting for the node's live explorer data…
          </div>
        )}
      </section>

      <section className="card" style={{ padding: 0, overflow: "hidden", marginBottom: 14 }}>
        <div
          className="card-head"
          style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--hairline)" }}
        >
          <div>
            <div className="card-title">Live transfers</div>
            <div className="hint">mempool first, then latest confirmed · auto-refresh 3s</div>
          </div>
          <div className="badge badge-info">
            {pendingTx.length} pending · {recentTx.length} recent
          </div>
        </div>
        <div className="tx-table" role="table">
          <div className="tx-row tx-row-head" role="row">
            <div className="tx-cell tx-primary" role="cell">
              Transaction
            </div>
            <div className="tx-cell tx-amount" role="cell">
              Amount
            </div>
            <div className="tx-cell tx-status" role="cell">
              Status
            </div>
          </div>
          {pendingTx.length + recentTx.length === 0 ? (
            <div className="tx-row" role="row">
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">No user transfers yet</div>
                <div className="tx-id">
                  Blocks and coinbase rewards are streaming; the first transfer will appear here.
                </div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                -
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">Idle</span>
              </div>
            </div>
          ) : (
            <>
              {pendingTx.map(renderExplorerTx)}
              {recentTx.map(renderExplorerTx)}
            </>
          )}
        </div>
      </section>

      <div className="grid-2">
        <section className="card">
          <div className="card-head">
            <div>
              <div className="card-title">Producers</div>
              <div className="hint">real block producers · {producerWindow}</div>
            </div>
            <div className="chip-row">
              {(["1h", "24h"] as const).map((key) => (
                <button
                  type="button"
                  key={key}
                  className={key === producerWindow ? "chip chip-active" : "chip"}
                  onClick={() => setProducerWindow(key)}
                >
                  {key}
                </button>
              ))}
            </div>
          </div>
          {producerStats && producerStats.top_producers.length > 0 ? (
            <div className="stack" style={{ marginTop: 8 }}>
              {producerStats.top_producers.map((producer) => {
                const pct = Math.round(producer.share * 100);
                return (
                  <div className="dist-row" key={producer.validator}>
                    <span className="dist-id" title={producer.validator}>
                      {shortId(producer.validator)}
                    </span>
                    <span className="dist-bar">
                      <span
                        className="dist-bar-fill"
                        style={{ width: `${Math.max(pct, 2)}%` }}
                      />
                    </span>
                    <span className="dist-count">
                      {producer.blocks} · {pct}%
                    </span>
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="card-hint" style={{ marginTop: 8 }}>
              No blocks observed in this window.
            </div>
          )}
        </section>

        <section className="card">
          <div className="card-head">
            <div>
              <div className="card-title">Difficulty</div>
              <div className="hint">
                last {series.length} blocks · {windowKey} avg{" "}
                {windowStats ? Math.round(windowStats.avg_difficulty).toLocaleString() : "—"}
              </div>
            </div>
            <span className="badge badge-muted">
              now {stats ? stats.difficulty.toLocaleString() : "—"}
            </span>
          </div>
          {series.length > 0 ? (
            <div className="explorer-spark" aria-label="Recent block difficulty">
              {series.map((point) => (
                <span
                  key={point.height}
                  className="explorer-spark-bar"
                  style={{ height: `${Math.max(6, (point.difficulty / maxDifficulty) * 100)}%` }}
                  title={`#${point.height.toLocaleString()} · difficulty ${point.difficulty.toLocaleString()}`}
                />
              ))}
            </div>
          ) : (
            <div className="card-hint" style={{ marginTop: 8 }}>
              Waiting for block difficulty data…
            </div>
          )}
          <div className="hint" style={{ marginTop: 8 }}>
            Peak in {windowKey}:{" "}
            {windowStats ? windowStats.peak_difficulty.toLocaleString() : "—"} · measured from
            live blocks.
          </div>
        </section>
      </div>

      <section className="card" style={{ padding: 0, overflow: "hidden", marginBottom: 14 }}>
        <div
          className="card-head"
          style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--hairline)" }}
        >
          <div className="card-title">Live blocks</div>
          <div className="hint">auto-refresh 5s · click a block for detail</div>
        </div>
        <div className="tx-table" role="table">
          <div className="tx-row tx-row-head" role="row">
            <div className="tx-cell tx-primary" role="cell">
              Block
            </div>
            <div className="tx-cell tx-amount" role="cell">
              Txs · difficulty
            </div>
            <div className="tx-cell tx-status" role="cell">
              Producer
            </div>
          </div>
          {blocks.length === 0 ? (
            <div className="tx-row" role="row">
              <div className="tx-cell tx-primary" role="cell">
                <div className="tx-label">No blocks yet</div>
                <div className="tx-id">Waiting for the node to report blocks…</div>
              </div>
              <div className="tx-cell tx-amount" role="cell">
                -
              </div>
              <div className="tx-cell tx-status" role="cell">
                <span className="status">Empty</span>
              </div>
            </div>
          ) : (
            blocks.map((block) => {
              const isFresh = freshHeights.includes(block.height);
              const isOpen = expanded === block.id;
              return (
                <Fragment key={block.id}>
                  <div
                    className={isFresh ? "tx-row explorer-row explorer-row-new" : "tx-row explorer-row"}
                    role="row"
                    onClick={() => void toggleBlock(block.id)}
                  >
                    <div className="tx-cell tx-primary" role="cell">
                      <div className="tx-label">
                        #{block.height.toLocaleString()} · {formatAge(Math.max(0, (stats?.now_unix ?? nowSecs) - block.timestamp))}
                        {isFresh ? <span className="badge badge-ok explorer-new-badge">new</span> : null}
                      </div>
                      <div className="tx-id">{block.id}</div>
                    </div>
                    <div className="tx-cell tx-amount" role="cell">
                      <div>{block.tx_count}</div>
                      <div className="tx-meta">diff {block.difficulty.toLocaleString()}</div>
                    </div>
                    <div className="tx-cell tx-status" role="cell">
                      <span className="badge" title={block.validator || block.miner}>
                        {shortId(block.validator || block.miner)}
                      </span>
                      <span className="explorer-chevron">{isOpen ? "▾" : "▸"}</span>
                    </div>
                  </div>
                  {isOpen ? (
                    <div className="explorer-detail">
                      {detailLoading ? (
                        <div className="card-hint">
                          <span className="spinner" /> loading block…
                        </div>
                      ) : detailError ? (
                        <div className="card-hint">{detailError}</div>
                      ) : (
                        <pre className="raw-json" style={{ maxHeight: 320, overflow: "auto" }}>
                          {detail}
                        </pre>
                      )}
                    </div>
                  ) : null}
                </Fragment>
              );
            })
          )}
        </div>
      </section>

      <section className="card" id="explorer-lookup">
        <div className="card-title">Lookup</div>
        <div className="card-hint" style={{ marginTop: 6 }}>
          Paste a block id, transaction hash, or address — tried against the selected node in that
          order.
        </div>
        <div className="explorer-lookup-row">
          <input
            className="input"
            placeholder="64-char hex id"
            value={query}
            spellCheck={false}
            onChange={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") lookup();
            }}
          />
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={lookupBusy || query.trim().length === 0}
            onClick={lookup}
          >
            {lookupBusy ? <span className="spinner" /> : null}
            Look up
          </button>
        </div>
        {lookupError ? (
          <div className="alert alert-error" style={{ marginTop: 10 }}>
            <div className="alert-body">{lookupError}</div>
          </div>
        ) : null}
        {lookupBody ? (
          <>
            <div className="hint" style={{ marginTop: 10 }}>
              {lookupLabel}
            </div>
            <pre className="raw-json" style={{ marginTop: 6, maxHeight: 360, overflow: "auto" }}>
              {lookupBody}
            </pre>
          </>
        ) : null}
      </section>
    </div>
  );
}

type NodeProbe = {
  preset: NodePreset;
  snapshot: NodeSnapshot | null;
  status: MiningStatus | null;
  error: string | null;
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function NetworkView({
  selectedKey,
  selectedApi,
  onUseNode,
  presets,
}: {
  selectedKey: string;
  selectedApi: string;
  onUseNode: (preset: NodePreset) => void;
  presets: NodePreset[];
}) {
  // Built-in local-testnet presets form the primary grid; anything else
  // (custom endpoints, other nodes) renders under "Other endpoints". This is a
  // membership test rather than the historical `fleet-` key prefix, which no
  // longer exists now that the presets are keyed rpcnode/validator1/bootnode.
  const builtinKeys = useMemo(() => new Set(NODE_PRESETS.map((preset) => preset.key)), []);
  const fleetPresets = useMemo(
    () => presets.filter((p) => builtinKeys.has(p.key)),
    [presets, builtinKeys],
  );
  const otherPresets = useMemo(
    () => presets.filter((p) => !builtinKeys.has(p.key)),
    [presets, builtinKeys],
  );
  const [probes, setProbes] = useState<NodeProbe[]>([]);
  const [otherProbes, setOtherProbes] = useState<NodeProbe[]>([]);
  const [armedStop, setArmedStop] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<{ key: string; message: string } | null>(null);
  const [actionNotice, setActionNotice] = useState<{ key: string; message: string } | null>(null);

  useEffect(() => {
    let cancelled = false;

    const probeOne = async (preset: NodePreset): Promise<NodeProbe> => {
      try {
        const [snapshot, status] = await Promise.all([
          invoke<NodeSnapshot>("get_node_snapshot", { apiAddr: preset.apiAddr }),
          invoke<MiningStatus>("get_mining_status_at", { apiAddr: preset.apiAddr }),
        ]);
        return { preset, snapshot, status, error: null };
      } catch (err) {
        return {
          preset,
          snapshot: null,
          status: null,
          error: err instanceof Error ? err.message : String(err),
        };
      }
    };

    const poll = async () => {
      const [fleetResults, otherResults] = await Promise.all([
        Promise.all(fleetPresets.map(probeOne)),
        Promise.all(otherPresets.map(probeOne)),
      ]);
      if (!cancelled) {
        setProbes(fleetResults);
        setOtherProbes(otherResults);
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 4000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [fleetPresets, otherPresets]);

  const reachable = probes.filter((probe) => probe.snapshot?.reachable === true);
  const unreachable = probes.filter((probe) => probe.snapshot?.reachable !== true);
  const heights = reachable.map((probe) => probe.snapshot?.latest_block_height ?? 0);
  const spread = heights.length >= 2 ? Math.max(...heights) - Math.min(...heights) : 0;
  // Only nodes that actually MINE are expected to report `producing`. The
  // local testnet deliberately contains non-mining nodes (the rpc and boot
  // nodes report `disabled`), so treating those as "not producing" would flag
  // a healthy network as unhealthy.
  const producers = reachable.filter((probe) => probe.status?.mining_enabled);
  const allProducing =
    producers.length > 0 && producers.every((probe) => probe.status?.phase === "producing");
  const lockstep = unreachable.length === 0 && spread <= 2;
  const pipelineLoading = probes.length === 0;
  const fleetNodeFor = (key: string): string | null =>
    key === "rpcnode"
      ? "rpcnode"
      : key === "validator1"
        ? "validator1"
        : key === "bootnode"
          ? "bootnode"
          : null;

  const startNode = async (probe: NodeProbe) => {
    const node = fleetNodeFor(probe.preset.key);
    if (!node) return;
    setActionBusy(probe.preset.key);
    setActionError(null);
    setActionNotice(null);
    try {
      const result = await invoke<LocalNodeAction>("start_local_node", { node });
      setActionNotice({ key: probe.preset.key, message: result.message });
    } catch (err) {
      setActionError({
        key: probe.preset.key,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setActionBusy(null);
    }
  };

  const stopNode = async (probe: NodeProbe) => {
    setActionBusy(probe.preset.key);
    setActionError(null);
    setActionNotice(null);
    try {
      const result = await invoke<LocalNodeAction>("stop_local_node", {
        apiAddr: probe.preset.apiAddr,
      });
      setActionNotice({ key: probe.preset.key, message: result.message });
      setArmedStop(null);
    } catch (err) {
      setActionError({
        key: probe.preset.key,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setActionBusy(null);
    }
  };

  const renderCard = (probe: NodeProbe) => {
    const snap = probe.snapshot;
    const ok = snap?.reachable === true;
    const phase = probe.status?.phase;
    const fleetNode = fleetNodeFor(probe.preset.key);
    const isSelected =
      selectedKey === probe.preset.key || probe.preset.apiAddr === selectedApi;
    const busy = actionBusy === probe.preset.key;
    return (
      <section className={ok ? "card" : "card card-dim"} key={probe.preset.key}>
        <div className="node-card-head">
          <div className="node-card-title">
            <span className={ok ? "conn-dot conn-dot-ok" : "conn-dot conn-dot-bad"} />
            {probe.preset.label}
            {isSelected ? <span className="badge badge-info">selected</span> : null}
          </div>
          <div className="chip-row">
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={isSelected || !ok}
              onClick={() => onUseNode(probe.preset)}
            >
              Use
            </button>
            {fleetNode ? (
              ok ? (
                <button
                  type="button"
                  className={armedStop === probe.preset.key ? "btn btn-danger btn-sm" : "btn btn-ghost btn-sm"}
                  disabled={busy}
                  onClick={() => {
                    if (armedStop === probe.preset.key) void stopNode(probe);
                    else {
                      setArmedStop(probe.preset.key);
                      setActionError(null);
                      setActionNotice(null);
                    }
                  }}
                >
                  {busy ? <span className="spinner" /> : null}
                  {armedStop === probe.preset.key ? "Confirm stop" : "Stop node"}
                </button>
              ) : (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy}
                  onClick={() => void startNode(probe)}
                >
                  {busy ? <span className="spinner" /> : null}
                  Start node
                </button>
              )
            ) : null}
          </div>
        </div>
        {ok ? (
          <>
            <div className="stat" style={{ marginTop: 10 }}>
              <span className="stat-label">Height</span>
              <span className="stat-value">{(snap?.latest_block_height ?? 0).toLocaleString()}</span>
            </div>
            <div className="kv" style={{ marginTop: 10 }}>
              <div className="kv-row">
                <span className="kv-key">Phase</span>
                <span className="kv-val">
                  <span className={phaseBadgeClass(phase)}>
                    <span className={`phase-dot phase-${phase ?? "disabled"}`} />
                    {phase ? (PHASE_LABEL[phase] ?? phase) : "—"}
                  </span>
                </span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Peers</span>
                <span className="kv-val">{snap?.peer_count ?? "—"}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Blocks / min</span>
                <span className="kv-val">{snap?.blocks_last_minute ?? "—"}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Uptime</span>
                <span className="kv-val">{snap ? formatUptime(snap.uptime_secs) : "—"}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">Version</span>
                <span className="kv-val">{snap?.version || "—"}</span>
              </div>
            </div>
          </>
        ) : (
          <div className="card-hint" style={{ marginTop: 10 }}>
            {probe.error ?? snap?.error ?? "No response from node API."}
          </div>
        )}
        {actionNotice?.key === probe.preset.key ? (
          <div className="hint" style={{ marginTop: 10, color: "var(--success)" }}>
            {actionNotice.message}
          </div>
        ) : null}
        {actionError?.key === probe.preset.key ? (
          <div className="field-error" style={{ marginTop: 10 }}>
            {actionError.message}
          </div>
        ) : null}
      </section>
    );
  };

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Network</div>
          <div className="view-caption">
            Heights, mining phase and peer health for every preset node. One healthy node is
            enough to use the wallet; extra nodes add redundancy.
          </div>
        </div>
        <div className={pipelineLoading ? "badge" : lockstep ? "badge badge-ok" : "badge badge-danger"}>
          {pipelineLoading
            ? "Probing fleet…"
            : lockstep
              ? `Fleet in lockstep · spread ${spread} block${spread === 1 ? "" : "s"}`
              : unreachable.length > 0
                ? `${unreachable.length} node${unreachable.length === 1 ? "" : "s"} unreachable`
                : `Height divergence · spread ${spread} blocks`}
        </div>
      </div>

      {!pipelineLoading && unreachable.length > 0 ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Node(s) unreachable</div>
          <div className="alert-body">
            {unreachable
              .map((probe) => `${probe.preset.label}: ${probe.error ?? probe.snapshot?.error ?? "no response"}`)
              .join(" · ")}
          </div>
        </div>
      ) : null}

      {!pipelineLoading && unreachable.length === 0 && !lockstep ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Height divergence detected</div>
          <div className="alert-body">
            Spread of {spread} blocks between highest and lowest node — consensus normally keeps this at
            the DAG-tip skew (≤ 2). Watch for a stalled producer.
          </div>
        </div>
      ) : null}

      {!pipelineLoading && unreachable.length === 0 && lockstep && !allProducing ? (
        <div className="alert" style={{ marginBottom: 14 }}>
          <div className="alert-title">Fleet in sync but not all producing</div>
          <div className="alert-body">
            Nodes are in lockstep but at least one is not in the producing phase — check the phase badges
            below.
          </div>
        </div>
      ) : null}

      <div className="node-grid">
        {probes.map(renderCard)}
      </div>

      {otherProbes.length > 0 ? (
        <>
          <div className="section-title" style={{ marginTop: 18 }}>
            Other endpoints
          </div>
          <div className="node-grid">{otherProbes.map(renderCard)}</div>
        </>
      ) : null}
    </div>
  );
}

function PipelineView({ node }: { node: NodePreset }) {
  const [status, setStatus] = useState<MiningStatus | null>(null);
  const [stats, setStats] = useState<Record<string, unknown> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showRaw, setShowRaw] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const [nextStatus, nextStats] = await Promise.all([
          invoke<MiningStatus>("get_mining_status_at", { apiAddr: node.apiAddr }),
          invoke<Record<string, unknown>>("get_node_stats", { apiAddr: node.apiAddr }),
        ]);
        if (cancelled) return;
        setStatus(nextStatus);
        setStats(nextStats);
        setError(null);
      } catch (err) {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 3000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [node.apiAddr]);

  const num = (key: string): number | null => {
    const value = stats?.[key];
    return typeof value === "number" ? value : null;
  };
  const phase = status?.phase;
  const fieldCount = stats ? Object.keys(stats).length : 0;

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Pipeline</div>
          <div className="view-caption">
            Block-production pipeline of {node.label} ({node.apiAddr}).
          </div>
        </div>
        <div className="hint">{node.apiAddr}</div>
      </div>

      {error ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">Node API unreachable</div>
          <div className="alert-body">{error}</div>
        </div>
      ) : null}

      {phase === "sync-gated" ? (
        <div className="alert" style={{ marginBottom: 14 }}>
          <div className="alert-title">Sync-gated</div>
          <div className="alert-body">
            The decoupled producer holds blocks until the anchor self-release window expires (up to 135s
            after a restart). Production resumes automatically.
          </div>
        </div>
      ) : null}

      <div className="grid-3">
        <section className="card">
          <div className="stat">
            <span className="stat-label">Phase</span>
            <span className="stat-value stat-value-sm">
              <span className={phaseBadgeClass(phase)}>
                <span className={`phase-dot phase-${phase ?? "disabled"}`} />
                {phase ? (PHASE_LABEL[phase] ?? phase) : "—"}
              </span>
            </span>
            <span className="stat-hint">
              producer: {status?.producer_type ?? "—"} · mining {status?.mining_enabled ? "enabled" : "disabled"}
            </span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Chain height</span>
            <span className="stat-value">{(num("latest_block_height") ?? 0).toLocaleString()}</span>
            <span className="stat-hint">blocks / min: {num("blocks_last_minute") ?? "—"}</span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Block interval</span>
            <span className="stat-value">
              {num("avg_block_interval") !== null ? `${num("avg_block_interval")!.toFixed(2)} s` : "—"}
            </span>
            <span className="stat-hint">target: {(status?.block_interval_ms ?? 0) / 1000} s</span>
          </div>
        </section>
      </div>

      <div className="grid-3" style={{ marginTop: 14 }}>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Blocks mined · this run</span>
            <span className="stat-value">{(status?.blocks_mined ?? 0).toLocaleString()}</span>
            <span className="stat-hint">{(status?.candidates_created ?? 0).toLocaleString()} candidates</span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Sync backlog</span>
            <span className="stat-value">{status?.sync_backlog ?? "—"}</span>
            <span className="stat-hint">
              {status && status.sync_backlog > 0
                ? "parked sync blocks — the producer pauses while draining"
                : `${status?.workers ?? "—"} workers`}
            </span>
          </div>
        </section>
        <section className="card">
          <div className="stat">
            <span className="stat-label">Node uptime</span>
            <span className="stat-value">{status ? formatUptime(status.uptime_secs) : "—"}</span>
            <span className="stat-hint">{num("peer_count") ?? "—"} peers · v{(stats?.version as string) || "—"}</span>
          </div>
        </section>
      </div>

      <section className="card" style={{ marginTop: 14 }}>
        <div className="card-head">
          <div className="card-title">Raw /stats document</div>
          <button type="button" className="btn btn-ghost btn-sm" onClick={() => setShowRaw((v) => !v)}>
            {showRaw ? "Hide" : `Show ${fieldCount} fields`}
          </button>
        </div>
        {showRaw ? (
          <pre className="raw-json">{stats ? JSON.stringify(stats, null, 2) : "loading…"}</pre>
        ) : (
          <div className="card-hint">
            {fieldCount} fields exposed by the node API — toggle to inspect the full document.
          </div>
        )}
      </section>
    </div>
  );
}

const DEBUG_LOGS = ["rpcnode", "validator1", "bootnode", "watchdog"] as const;
const CONSOLE_PATHS = ["/stats", "/health", "/mining", "/blocks?limit=5&full=true", "/publish-readiness"];

function logLineClass(line: string): string {
  if (/\bERROR\b/.test(line)) return "log-line-err";
  if (/\bWARN\b/.test(line)) return "log-line-warn";
  return "log-line-info";
}

function DebugView({ node }: { node: NodePreset }) {
  const [logName, setLogName] = useState<(typeof DEBUG_LOGS)[number]>("rpcnode");
  const [tail, setTail] = useState<LogTail | null>(null);
  const [logError, setLogError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);

  const [path, setPath] = useState("/stats");
  const [apiResult, setApiResult] = useState<ApiGetResult | null>(null);
  const [apiError, setApiError] = useState<string | null>(null);
  const [apiLoading, setApiLoading] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const fetchTail = async () => {
      try {
        const next = await invoke<LogTail>("read_log_tail", { log: logName, lines: 200 });
        if (!cancelled) {
          setTail(next);
          setLogError(null);
        }
      } catch (err) {
        if (!cancelled) setLogError(err instanceof Error ? err.message : String(err));
      }
    };
    void fetchTail();
    if (!autoRefresh) return () => { cancelled = true; };
    const timer = window.setInterval(() => void fetchTail(), 3000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [logName, autoRefresh]);

  const runApiGet = async (nextPath?: string) => {
    const target = (nextPath ?? path).trim();
    if (!target) return;
    setPath(target);
    setApiLoading(true);
    try {
      const result = await invoke<ApiGetResult>("api_get", { path: target, apiAddr: node.apiAddr });
      setApiResult(result);
      setApiError(null);
    } catch (err) {
      setApiResult(null);
      setApiError(err instanceof Error ? err.message : String(err));
    } finally {
      setApiLoading(false);
    }
  };

  const prettyApiBody = useMemo(() => {
    if (!apiResult) return "";
    try {
      return JSON.stringify(JSON.parse(apiResult.body), null, 2);
    } catch {
      return apiResult.body;
    }
  }, [apiResult]);

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Logs & API</div>
          <div className="view-caption">
            Fleet node logs and a raw HTTP console for {node.label}.
          </div>
        </div>
        <label className="hint" style={{ display: "flex", gap: 8, alignItems: "center" }}>
          <input
            type="checkbox"
            checked={autoRefresh}
            onChange={(e) => setAutoRefresh(e.currentTarget.checked)}
          />
          live tail
        </label>
      </div>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-head">
          <div className="chip-row">
            {DEBUG_LOGS.map((name) => (
              <button
                key={name}
                type="button"
                className={name === logName ? "chip chip-active" : "chip"}
                onClick={() => setLogName(name)}
              >
                {name}
              </button>
            ))}
          </div>
          <div className="hint">
            {tail
              ? `${formatBytes(tail.size_bytes)} · ${tail.lines.length} lines${tail.truncated ? " (tail)" : ""}`
              : "…"}
          </div>
        </div>
        {logError ? (
          <div className="alert alert-error">
            <div className="alert-title">Log read failed</div>
            <div className="alert-body">{logError}</div>
          </div>
        ) : !tail ? (
          <div className="card-hint">Loading…</div>
        ) : !tail.exists ? (
          <div className="card-hint">No log file at {tail.path} yet.</div>
        ) : (
          <div className="log-viewer" aria-label={`${logName} log tail`}>
            {tail.lines.map((line, index) => (
              <div className={logLineClass(line)} key={index}>
                {line}
              </div>
            ))}
          </div>
        )}
      </section>

      <section className="card">
        <div className="card-title">API console · {node.apiAddr}</div>
        <div className="console-row">
          <input
            className="input"
            value={path}
            spellCheck={false}
            onChange={(e) => setPath(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void runApiGet();
            }}
            placeholder="/stats"
            aria-label="Request path"
          />
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void runApiGet()}
            disabled={apiLoading}
          >
            {apiLoading ? <span className="spinner" /> : null}
            GET
          </button>
        </div>
        <div className="chip-row" style={{ marginTop: 8 }}>
          {CONSOLE_PATHS.map((preset) => (
            <button key={preset} type="button" className="chip" onClick={() => void runApiGet(preset)}>
              {preset}
            </button>
          ))}
        </div>
        {apiError ? (
          <div className="alert alert-error" style={{ marginTop: 10 }}>
            <div className="alert-title">Request failed</div>
            <div className="alert-body">{apiError}</div>
          </div>
        ) : apiResult ? (
          <>
            <div style={{ marginTop: 10, display: "flex", gap: 8, alignItems: "center" }}>
              <span
                className={
                  apiResult.status >= 200 && apiResult.status < 300
                    ? "badge badge-ok"
                    : "badge badge-danger"
                }
              >
                HTTP {apiResult.status}
              </span>
              {apiResult.truncated ? <span className="hint">body truncated to 200 KB</span> : null}
            </div>
            <pre className="raw-json">{prettyApiBody}</pre>
          </>
        ) : null}
      </section>
    </div>
  );
}

type FleetRunResult = {
  script: string;
  args: string[];
  exit_code: number | null;
  duration_ms: number;
  line_count: number;
  timed_out: boolean;
};

const ACCOUNT_PROVIDERS: Record<string, string> = {
  google: "Google",
  facebook: "Facebook",
  apple: "Apple",
};

const ACCENT_OPTIONS = [
  { key: "cyan", label: "Cyan" },
  { key: "violet", label: "Violet" },
  { key: "emerald", label: "Emerald" },
];

function MiningPreferences({
  hardware,
  hardwareError,
  lightMode,
  onLightMode,
  developerMode,
  onDeveloperMode,
  watchdog,
  onWatchdogUpdate,
  discoveryEnabled,
  onDiscoveryEnabled,
  discoveryUrl,
  onDiscoveryUrl,
  onRescan,
}: {
  hardware: HardwareProfile | null;
  hardwareError: string | null;
  lightMode: boolean;
  onLightMode: (value: boolean) => void;
  developerMode: boolean;
  onDeveloperMode: (value: boolean) => void;
  watchdog: WatchdogStatus | null;
  onWatchdogUpdate: (status: WatchdogStatus) => void;
  discoveryEnabled: boolean;
  onDiscoveryEnabled: (value: boolean) => void;
  discoveryUrl: string;
  onDiscoveryUrl: (value: string) => void;
  onRescan: () => void;
}) {
  const [guardBusy, setGuardBusy] = useState(false);
  const [guardError, setGuardError] = useState<string | null>(null);
  const [discoveryBusy, setDiscoveryBusy] = useState(false);
  const [discoveryError, setDiscoveryError] = useState<string | null>(null);
  const [discoveryResult, setDiscoveryResult] = useState<DiscoveryResult | null>(null);

  const guardEnabled = watchdog?.auto_pause ?? true;

  const setGuard = async (enabled: boolean) => {
    setGuardBusy(true);
    setGuardError(null);
    try {
      const status = await invoke<WatchdogStatus>("set_watchdog_policy", {
        enabled,
        autoPause: enabled,
        thresholdPct: watchdog?.threshold_pct ?? 90,
        windowSecs: watchdog?.window_secs ?? 300,
      });
      onWatchdogUpdate(status);
    } catch (err) {
      setGuardError(err instanceof Error ? err.message : String(err));
    } finally {
      setGuardBusy(false);
    }
  };

  const testDiscovery = async () => {
    setDiscoveryBusy(true);
    setDiscoveryError(null);
    try {
      const result = await invoke<DiscoveryResult>("discover_peers", {
        forceRemote: true,
        remoteUrl: discoveryUrl.trim() || null,
      });
      setDiscoveryResult(result);
    } catch (err) {
      setDiscoveryError(err instanceof Error ? err.message : String(err));
    } finally {
      setDiscoveryBusy(false);
    }
  };

  return (
    <section className="card settings-wide">
      <div className="card-head">
        <div>
          <div className="card-title">Mining &amp; resources</div>
          <div className="hint">
            Adaptive defaults for this machine. Nothing here exposes ports or requires a server.
          </div>
        </div>
        <span className="badge badge-info">
          {lightMode ? "~2 GB profile" : `${hardware?.recommended_workers ?? "—"} worker target`}
        </span>
      </div>

      <div className="mining-settings-grid">
        <div className="mining-setting">
          <div className="mining-setting-title">Hardware handshake</div>
          <div className="hint">
            {hardware
              ? `${Math.round(hardware.total_ram_bytes / (1024 * 1024 * 1024))} GB RAM · ${
                  hardware.cpu_cores
                } cores · ${hardware.ram_tier} tier`
              : hardwareError
                ? hardwareError
                : "Scanning RAM and CPU…"}
          </div>
          <div className="kv" style={{ marginTop: 10 }}>
            <div className="kv-row">
              <span className="kv-key">Recommended workers</span>
              <span className="kv-val">
                {hardware
                  ? `${clampWorkers(hardware.recommended_workers, lightMode)} of ${hardware.recommended_workers}`
                  : "—"}
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Current CPU</span>
              <span className="kv-val">{watchdog ? `${Math.round(watchdog.cpu_usage_pct)}%` : "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Guard state</span>
              <span className="kv-val">
                {watchdog?.paused_worker
                  ? `${watchdog.paused_worker} paused`
                  : guardEnabled
                    ? "watching"
                    : "off"}
              </span>
            </div>
          </div>
          <button type="button" className="btn btn-ghost btn-sm" onClick={onRescan}>
            Rescan hardware
          </button>
        </div>

        <div className="mining-setting">
          <div className="mining-setting-title">Power profile</div>
          <label className="mining-check">
            <input
              type="checkbox"
              checked={lightMode}
              onChange={(e) => onLightMode(e.currentTarget.checked)}
            />
            <span>
              <strong>Run in Low-Resource Mode (~2 GB profile)</strong>
              <small>
                Tunes each worker for 2 GB-class machines: limits mining to 1–2 threads and trims
                peers, caches, and mempool. Applies to workers started after you change it.
              </small>
            </span>
          </label>
          <label className="mining-check">
            <input
              type="checkbox"
              checked={guardEnabled}
              disabled={guardBusy}
              onChange={(e) => void setGuard(e.currentTarget.checked)}
            />
            <span>
              <strong>Resource protection service</strong>
              <small>
                Pause Worker 3 after CPU stays above 90% for 5 minutes, then tell you why.
              </small>
            </span>
          </label>
          <label className="mining-check">
            <input
              type="checkbox"
              checked={developerMode}
              onChange={(e) => onDeveloperMode(e.currentTarget.checked)}
            />
            <span>
              <strong>Show advanced tools</strong>
              <small>Reveals Monitor, Network, Explorer, Pipeline, fleet and telemetry tabs.</small>
            </span>
          </label>
          {guardError ? <div className="field-error">{guardError}</div> : null}
        </div>
      </div>

      <div className="mining-discovery">
        <div className="card-head">
          <div>
            <div className="card-title">Peer discovery fallback</div>
            <div className="hint">
              No central bootnode required. New workers try cached peers, a community list,
              built-in seeds, then the legacy bootnode.
            </div>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void testDiscovery()}
            disabled={discoveryBusy}
          >
            {discoveryBusy ? <span className="spinner" /> : null}
            Find peers now
          </button>
        </div>
        <label className="mining-check">
          <input
            type="checkbox"
            checked={discoveryEnabled}
            onChange={(e) => onDiscoveryEnabled(e.currentTarget.checked)}
          />
          <span>
            <strong>Add discovered peers when starting workers</strong>
            <small>Off by default for the local testnet fleet.</small>
          </span>
        </label>
        <input
          className="input"
          placeholder="Community peer list URL (HTTPS or IPFS gateway JSON)"
          value={discoveryUrl}
          onChange={(e) => onDiscoveryUrl(e.currentTarget.value)}
        />
        <div className="discovery-order">
          <span>1. known_peers.json</span>
          <span>2. community list</span>
          <span>3. built-in seeds</span>
          <span>4. main bootnode</span>
        </div>
        {discoveryError ? <div className="field-error">{discoveryError}</div> : null}
        {discoveryResult ? (
          <div className="discovery-result">
            <strong>
              {discoveryResult.peers.length} peer
              {discoveryResult.peers.length === 1 ? "" : "s"} via {discoveryResult.source}
            </strong>
            <span>{discoveryResult.message}</span>
            {developerMode
              ? discoveryResult.peers.slice(0, 3).map((peer) => (
                  <code key={peer}>{peer}</code>
                ))
              : null}
            {developerMode
              ? discoveryResult.sources.map((source) => (
                  <span key={source.source} className="discovery-source">
                    {source.source}: {source.ok ? `${source.count} found` : source.detail}
                  </span>
                ))
              : null}
          </div>
        ) : null}
      </div>
    </section>
  );
}

function SettingsView({
  customNodes,
  onSaveCustomNodes,
  linkedAccounts,
  onSaveLinkedAccounts,
  transactions,
  hardware,
  hardwareError,
  lightMode,
  onLightMode,
  developerMode,
  onDeveloperMode,
  watchdog,
  onWatchdogUpdate,
  discoveryEnabled,
  onDiscoveryEnabled,
  discoveryUrl,
  onDiscoveryUrl,
  onRescanHardware,
}: {
  customNodes: CustomNode[];
  onSaveCustomNodes: (nodes: CustomNode[]) => Promise<string | null>;
  linkedAccounts: LinkedAccount[];
  onSaveLinkedAccounts: (accounts: LinkedAccount[]) => Promise<string | null>;
  transactions: TxItem[];
  hardware: HardwareProfile | null;
  hardwareError: string | null;
  lightMode: boolean;
  onLightMode: (value: boolean) => void;
  developerMode: boolean;
  onDeveloperMode: (value: boolean) => void;
  watchdog: WatchdogStatus | null;
  onWatchdogUpdate: (status: WatchdogStatus) => void;
  discoveryEnabled: boolean;
  onDiscoveryEnabled: (value: boolean) => void;
  discoveryUrl: string;
  onDiscoveryUrl: (value: string) => void;
  onRescanHardware: () => void;
}) {
  const dispatch = useDispatch<AppDispatch>();
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const sessionStatus = useSelector((state: RootState) => state.session.status);
  const [buildInfo, setBuildInfo] = useState<BuildInfo | null>(null);
  const [check, setCheck] = useState<UpdateCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [runMode, setRunMode] = useState<string | null>(null);
  const [armed, setArmed] = useState<string | null>(null);
  const [log, setLog] = useState<string[]>([]);
  const [runDone, setRunDone] = useState<UpdateRunResult | null>(null);
  const logRef = useRef<HTMLDivElement | null>(null);

  const [form, setForm] = useState({ label: "", rpc: "", api: "" });
  const [saveError, setSaveError] = useState<string | null>(null);

  const [pwCurrent, setPwCurrent] = useState("");
  const [pwNext, setPwNext] = useState("");
  const [pwConfirm, setPwConfirm] = useState("");
  const [pwBusy, setPwBusy] = useState(false);
  const [pwError, setPwError] = useState<string | null>(null);
  const [pwDone, setPwDone] = useState(false);

  const [pinSet, setPinSet] = useState(false);
  const [pinCurrent, setPinCurrent] = useState("");
  const [pinNext, setPinNext] = useState("");
  const [pinConfirm, setPinConfirm] = useState("");
  const [pinBusy, setPinBusy] = useState(false);
  const [pinError, setPinError] = useState<string | null>(null);
  const [pinNotice, setPinNotice] = useState<string | null>(null);

  useEffect(() => {
    void invoke<boolean>("pin_status")
      .then(setPinSet)
      .catch(() => setPinSet(false));
  }, []);

  const [mnPass, setMnPass] = useState("");
  const [mnemonic, setMnemonic] = useState<string | null>(null);
  const [mnBusy, setMnBusy] = useState(false);
  const [mnError, setMnError] = useState<string | null>(null);
  const [mnCopied, setMnCopied] = useState(false);

  const [provider, setProvider] = useState("google");
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [linkBusy, setLinkBusy] = useState(false);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [linkNotice, setLinkNotice] = useState<string | null>(null);

  const [accent, setAccent] = useState<string>(
    () => window.localStorage.getItem("qanto.accent") ?? "cyan",
  );
  const [dataNotice, setDataNotice] = useState<string | null>(null);
  const [prefsArmed, setPrefsArmed] = useState(false);
  const [resetBusy, setResetBusy] = useState(false);
  const [resetError, setResetError] = useState<string | null>(null);
  const [resetNotice, setResetNotice] = useState<string | null>(null);
  const [factoryPass, setFactoryPass] = useState("");
  const [factoryConfirm, setFactoryConfirm] = useState("");
  const [factoryAck, setFactoryAck] = useState(false);

  useEffect(() => {
    document.documentElement.dataset.accent = accent;
  }, [accent]);

  useEffect(() => {
    if (!mnemonic) return;
    const timer = window.setTimeout(() => setMnemonic(null), 30_000);
    return () => window.clearTimeout(timer);
  }, [mnemonic]);

  useEffect(() => {
    void (async () => {
      try {
        setBuildInfo(await invoke<BuildInfo>("get_build_info"));
      } catch (err) {
        setCheckError(err instanceof Error ? err.message : String(err));
      }
    })();
  }, []);

  const doCheck = useCallback(async () => {
    setChecking(true);
    setCheckError(null);
    try {
      setCheck(await invoke<UpdateCheck>("check_for_updates"));
    } catch (err) {
      setCheckError(err instanceof Error ? err.message : String(err));
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    void doCheck();
  }, [doCheck]);

  useEffect(() => {
    const unlistenPromise = listen<{ line: string }>("update-run-line", (event) => {
      setLog((prev) => [...prev.slice(-1499), event.payload.line]);
    });
    return () => {
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => {
    if (logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
  }, [log]);

  const runUpdate = useCallback(
    async (mode: "pull" | "rebuild") => {
      setRunMode(mode);
      setRunDone(null);
      setArmed(null);
      setLog((prev) => [...prev.slice(-1499), `── update (${mode}) started ──`]);
      try {
        const result = await invoke<UpdateRunResult>("apply_update", { mode });
        setRunDone(result);
        setLog((prev) => [
          ...prev.slice(-1499),
          `── update finished: exit ${result.exit_code ?? "?"} in ${(result.duration_ms / 1000).toFixed(1)}s${
            result.timed_out ? " (TIMED OUT)" : ""
          } ──`,
        ]);
      } catch (err) {
        setLog((prev) => [
          ...prev.slice(-1499),
          `── update error: ${err instanceof Error ? err.message : String(err)} ──`,
        ]);
      } finally {
        setRunMode(null);
      }
    },
    [],
  );

  const busy = runMode !== null;

  const addNode = useCallback(async () => {
    setSaveError(null);
    const next = [
      ...customNodes,
      { label: form.label.trim(), rpc_addr: form.rpc.trim(), api_addr: form.api.trim() },
    ];
    const error = await onSaveCustomNodes(next);
    if (error) {
      setSaveError(error);
      return;
    }
    setForm({ label: "", rpc: "", api: "" });
  }, [customNodes, form, onSaveCustomNodes]);

  const removeNode = useCallback(
    async (index: number) => {
      setSaveError(null);
      const next = customNodes.filter((_, i) => i !== index);
      const error = await onSaveCustomNodes(next);
      if (error) setSaveError(error);
    },
    [customNodes, onSaveCustomNodes],
  );

  const lockNow = async () => {
    try {
      await invoke("lock_wallet");
    } catch {
      /* the 3s status sync also closes the gate */
    }
    void dispatch(loadWalletStatus());
  };

  const submitPassword = async () => {
    setPwError(null);
    setPwDone(false);
    if (pwNext !== pwConfirm) {
      setPwError("New passwords do not match.");
      return;
    }
    if (pwNext.length < 8) {
      setPwError("Use at least 8 characters.");
      return;
    }
    setPwBusy(true);
    try {
      await invoke("change_password", {
        currentPassword: pwCurrent,
        newPassword: pwNext,
      });
      setPwCurrent("");
      setPwNext("");
      setPwConfirm("");
      setPwDone(true);
    } catch (err) {
      setPwError(err instanceof Error ? err.message : String(err));
    } finally {
      setPwBusy(false);
    }
  };

  const savePin = async () => {
    setPinError(null);
    setPinNotice(null);
    if (!/^\d{6}$/.test(pinNext)) {
      setPinError("PIN must be exactly 6 digits.");
      return;
    }
    if (pinNext !== pinConfirm) {
      setPinError("PINs do not match.");
      return;
    }
    setPinBusy(true);
    try {
      await invoke("set_pin", { currentPassword: pinCurrent, pin: pinNext });
      setPinCurrent("");
      setPinNext("");
      setPinConfirm("");
      setPinSet(true);
      setPinNotice(
        "PIN saved. The lock screen can now use it; your password is still required for exports and password changes.",
      );
      void dispatch(loadWalletStatus());
    } catch (err) {
      setPinError(err instanceof Error ? err.message : String(err));
    } finally {
      setPinBusy(false);
    }
  };

  const removePin = async () => {
    setPinError(null);
    setPinNotice(null);
    setPinBusy(true);
    try {
      await invoke("remove_pin", { currentPassword: pinCurrent });
      setPinCurrent("");
      setPinNext("");
      setPinConfirm("");
      setPinSet(false);
      setPinNotice("PIN removed. The lock screen will ask for your password again.");
      void dispatch(loadWalletStatus());
    } catch (err) {
      setPinError(err instanceof Error ? err.message : String(err));
    } finally {
      setPinBusy(false);
    }
  };

  const revealMnemonic = async () => {
    setMnError(null);
    setMnBusy(true);
    try {
      const words = await invoke<string>("export_mnemonic", { password: mnPass });
      setMnemonic(words);
      setMnPass("");
    } catch (err) {
      setMnError(err instanceof Error ? err.message : String(err));
    } finally {
      setMnBusy(false);
    }
  };

  const copyMnemonic = async () => {
    if (!mnemonic) return;
    try {
      await navigator.clipboard.writeText(mnemonic);
      setMnCopied(true);
      window.setTimeout(() => setMnCopied(false), 1400);
    } catch {
      setMnError("Clipboard unavailable — select the phrase and copy it manually.");
    }
  };

  const linkProvider = async () => {
    setLinkError(null);
    setLinkNotice(null);
    setLinkBusy(true);
    try {
      const account = await invoke<LinkedAccount>("link_provider", {
        provider,
        clientId: clientId.trim(),
        clientSecret: clientSecret.trim() || null,
      });
      const next = [
        ...linkedAccounts.filter(
          (entry) =>
            !(entry.provider === account.provider && entry.account_id === account.account_id),
        ),
        account,
      ];
      const error = await onSaveLinkedAccounts(next);
      if (error) throw new Error(error);
      setLinkNotice(
        `${ACCOUNT_PROVIDERS[provider] ?? provider} linked as ${account.email || account.name || account.account_id}.`,
      );
      setClientId("");
      setClientSecret("");
    } catch (err) {
      setLinkError(err instanceof Error ? err.message : String(err));
    } finally {
      setLinkBusy(false);
    }
  };

  const unlink = async (account: LinkedAccount) => {
    setLinkError(null);
    setLinkNotice(null);
    const error = await onSaveLinkedAccounts(
      linkedAccounts.filter(
        (entry) =>
          !(entry.provider === account.provider && entry.account_id === account.account_id),
      ),
    );
    if (error) setLinkError(error);
    else setLinkNotice("Account unlinked.");
  };

  const pickAccent = (key: string) => {
    setAccent(key);
    window.localStorage.setItem("qanto.accent", key);
  };

  const clearQantoStorage = () => {
    const keys: string[] = [];
    for (let index = 0; index < window.localStorage.length; index += 1) {
      const key = window.localStorage.key(index);
      if (key?.startsWith("qanto.")) keys.push(key);
    }
    for (const key of keys) window.localStorage.removeItem(key);
  };

  const resetPreferences = async () => {
    setResetBusy(true);
    setResetError(null);
    setResetNotice(null);
    try {
      await invoke("reset_settings");
      clearQantoStorage();
      setResetNotice("Preferences cleared. Reloading…");
      window.setTimeout(() => window.location.reload(), 600);
    } catch (err) {
      setResetError(err instanceof Error ? err.message : String(err));
      setResetBusy(false);
    }
  };

  const factoryReset = async () => {
    setResetBusy(true);
    setResetError(null);
    setResetNotice(null);
    try {
      await invoke("factory_reset", {
        password: factoryPass,
        confirmation: factoryConfirm,
      });
      clearQantoStorage();
      window.location.reload();
    } catch (err) {
      setResetError(err instanceof Error ? err.message : String(err));
      setResetBusy(false);
    }
  };

  const exportCsv = async () => {
    setDataNotice(null);
    const header = "tx_hash,direction,amount_base_units,timestamp,status";
    const rows = transactions.map((tx) =>
      [
        tx.tx_hash,
        tx.sender === currentAddress ? "sent" : "received",
        tx.amount_base_units,
        new Date(tx.block_timestamp * 1000).toISOString(),
        tx.in_mempool ? "pending" : tx.is_finalized ? "finalized" : "confirmed",
      ].join(","),
    );
    try {
      const path = await invoke<string>("export_transactions_csv", {
        contents: [header, ...rows].join("\n"),
      });
      setDataNotice(`Saved to ${path}`);
    } catch (err) {
      setDataNotice(err instanceof Error ? err.message : String(err));
    }
  };

  const behind = check?.behind ?? 0;
  const treeDirty = (check?.dirty ?? 0) > 0;

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Settings</div>
          <div className="view-caption">
            Security, recovery, linked identities, appearance and network endpoints.
          </div>
        </div>
        <div className={buildInfo?.dirty ? "badge" : "badge badge-ok"}>
          {buildInfo
            ? `v${buildInfo.version} · ${buildInfo.commit}${buildInfo.dirty ? " (dirty tree)" : ""}`
            : "loading build info…"}
        </div>
      </div>

      <div className="settings-grid">
        <MiningPreferences
          hardware={hardware}
          hardwareError={hardwareError}
          lightMode={lightMode}
          onLightMode={onLightMode}
          developerMode={developerMode}
          onDeveloperMode={onDeveloperMode}
          watchdog={watchdog}
          onWatchdogUpdate={onWatchdogUpdate}
          discoveryEnabled={discoveryEnabled}
          onDiscoveryEnabled={onDiscoveryEnabled}
          discoveryUrl={discoveryUrl}
          onDiscoveryUrl={onDiscoveryUrl}
          onRescan={onRescanHardware}
        />
        <section className="card">
          <div className="card-title">Build</div>
          <div className="kv" style={{ marginTop: 10 }}>
            <div className="kv-row">
              <span className="kv-key">Version</span>
              <span className="kv-val">{buildInfo ? `v${buildInfo.version}` : "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Commit</span>
              <span className="kv-val mono">{buildInfo?.commit ?? "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Branch</span>
              <span className="kv-val mono">{buildInfo?.branch ?? "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Commit date</span>
              <span className="kv-val">{buildInfo?.commit_date ?? "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Working tree</span>
              <span className="kv-val">
                {buildInfo ? (buildInfo.dirty ? "uncommitted changes" : "clean") : "—"}
              </span>
            </div>
          </div>
        </section>

        <section className="card">
          <div className="card-title">Updates</div>
          {checkError ? (
            <div className="card-hint" style={{ marginTop: 10 }}>
              {checkError}
            </div>
          ) : null}
          <div className="kv" style={{ marginTop: 10 }}>
            <div className="kv-row">
              <span className="kv-key">Upstream</span>
              <span className="kv-val mono">{check ? `${check.upstream} (${check.branch})` : "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Incoming</span>
              <span className="kv-val">
                {check
                  ? behind === 0
                    ? "up to date"
                    : `${behind} commit${behind === 1 ? "" : "s"} behind`
                  : "—"}
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Local ahead</span>
              <span className="kv-val">{check ? `${check.ahead} commit${check.ahead === 1 ? "" : "s"}` : "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Working tree</span>
              <span className="kv-val">
                {check ? (treeDirty ? `${check.dirty} uncommitted change${check.dirty === 1 ? "" : "s"}` : "clean") : "—"}
              </span>
            </div>
          </div>
          {check?.fetch_error ? (
            <div className="card-hint" style={{ marginTop: 8 }}>
              fetch: {check.fetch_error}
            </div>
          ) : null}
          {behind > 0 && check ? (
            <div className="update-commits">
              {check.incoming.map((commit) => (
                <div className="update-commit" key={commit.hash}>
                  <span className="mono">{commit.hash}</span> {commit.subject}
                </div>
              ))}
            </div>
          ) : null}
          <div className="chip-row" style={{ marginTop: 12 }}>
            <button type="button" className="btn btn-secondary btn-sm" disabled={checking || busy} onClick={() => void doCheck()}>
              {checking ? <span className="spinner" /> : null}
              Check for updates
            </button>
            {behind > 0 ? (
              <button
                type="button"
                className={armed === "pull" ? "btn btn-danger btn-sm" : "btn btn-primary btn-sm"}
                disabled={busy || treeDirty}
                title={treeDirty ? "commit or stash local changes first — the updater never discards work" : undefined}
                onClick={() => {
                  if (armed === "pull") void runUpdate("pull");
                  else setArmed("pull");
                }}
              >
                {runMode === "pull" ? <span className="spinner" /> : null}
                {armed === "pull" ? "Confirm pull & rebuild" : "Pull & rebuild"}
              </button>
            ) : null}
            <button
              type="button"
              className={armed === "rebuild" ? "btn btn-danger btn-sm" : "btn btn-secondary btn-sm"}
              disabled={busy}
              onClick={() => {
                if (armed === "rebuild") void runUpdate("rebuild");
                else setArmed("rebuild");
              }}
            >
              {runMode === "rebuild" ? <span className="spinner" /> : null}
              {armed === "rebuild" ? "Confirm rebuild & reinstall" : "Rebuild & reinstall"}
            </button>
            {runDone?.exit_code === 0 ? (
              <button type="button" className="btn btn-primary btn-sm" onClick={() => void invoke("relaunch_wallet")}>
                Relaunch wallet
              </button>
            ) : null}
          </div>
          <div className="log-viewer" ref={logRef} style={{ marginTop: 12, maxHeight: 260 }}>
            {log.length === 0 ? (
              <div className="card-hint">Update output will stream here.</div>
            ) : (
              log.map((line, index) => <div key={index}>{line}</div>)
            )}
          </div>
        </section>
      </div>

      <div className="settings-grid" style={{ marginTop: 14 }}>
        <section className="card">
          <div className="card-title">Security</div>
          <div className="kv" style={{ marginTop: 10 }}>
            <div className="kv-row">
              <span className="kv-key">Auto-lock</span>
              <span className="kv-val">15 minutes after unlock</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Failed unlocks</span>
              <span className="kv-val">{sessionStatus?.failed_unlocks ?? 0} of 3</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Keystore</span>
              <span className="kv-val">Argon2id + AES-256-GCM</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Signatures</span>
              <span className="kv-val">ML-DSA-65 · FIPS 204</span>
            </div>
          </div>
          <div className="chip-row" style={{ marginTop: 12 }}>
            <button type="button" className="btn btn-secondary btn-sm" onClick={() => void lockNow()}>
              Lock now
            </button>
          </div>
          <form
            className="form"
            style={{ marginTop: 16 }}
            onSubmit={(e) => {
              e.preventDefault();
              void submitPassword();
            }}
          >
            <div className="field-label">Change password</div>
            <input
              className="input"
              type="password"
              placeholder="Current password"
              value={pwCurrent}
              onChange={(e) => {
                setPwDone(false);
                setPwCurrent(e.currentTarget.value);
              }}
              autoComplete="current-password"
            />
            <input
              className="input"
              type="password"
              placeholder="New password (8+ characters)"
              value={pwNext}
              onChange={(e) => setPwNext(e.currentTarget.value)}
              autoComplete="new-password"
            />
            <input
              className="input"
              type="password"
              placeholder="Confirm new password"
              value={pwConfirm}
              onChange={(e) => setPwConfirm(e.currentTarget.value)}
              autoComplete="new-password"
            />
            {pwError ? (
              <div className="notice notice-danger">
                <span aria-hidden="true">!</span>
                <div>{pwError}</div>
              </div>
            ) : null}
            {pwDone ? (
              <div className="notice notice-info">
                <span aria-hidden="true">✓</span>
                <div>Password updated — it takes effect on the next unlock.</div>
              </div>
            ) : null}
            <button
              type="submit"
              className="btn btn-primary btn-sm"
              disabled={pwBusy || !pwCurrent || !pwNext || !pwConfirm}
            >
              {pwBusy ? <span className="spinner" /> : null}
              Update password
            </button>
          </form>
          <form
            className="form"
            style={{ marginTop: 16 }}
            onSubmit={(e) => {
              e.preventDefault();
              void savePin();
            }}
          >
            <div className="field-label">
              Quick-unlock PIN{" "}
              <span className={`badge ${pinSet ? "badge-ok" : "badge-muted"}`}>
                {pinSet ? "Enabled" : "Not set"}
              </span>
            </div>
            <div className="card-hint">
              A 6-digit PIN unlocks the lock screen without retyping your password. The PIN is
              easier to guess than your password, so use it only on a device you trust. Exports
              and password changes still require the password; wrong PINs share the same
              three-attempt lockout.
            </div>
            <input
              className="input"
              type="password"
              placeholder="Current password"
              value={pinCurrent}
              onChange={(e) => {
                setPinError(null);
                setPinCurrent(e.currentTarget.value);
              }}
              autoComplete="current-password"
            />
            <input
              className="input pin-input"
              type="password"
              inputMode="numeric"
              maxLength={6}
              placeholder="New 6-digit PIN"
              value={pinNext}
              onChange={(e) => {
                setPinError(null);
                setPinNext(e.currentTarget.value.replace(/\D/g, "").slice(0, 6));
              }}
              autoComplete="off"
            />
            <input
              className="input pin-input"
              type="password"
              inputMode="numeric"
              maxLength={6}
              placeholder="Confirm PIN"
              value={pinConfirm}
              onChange={(e) => {
                setPinError(null);
                setPinConfirm(e.currentTarget.value.replace(/\D/g, "").slice(0, 6));
              }}
              autoComplete="off"
            />
            {pinError ? (
              <div className="notice notice-danger">
                <span aria-hidden="true">!</span>
                <div>{pinError}</div>
              </div>
            ) : null}
            {pinNotice ? (
              <div className="notice notice-info">
                <span aria-hidden="true">✓</span>
                <div>{pinNotice}</div>
              </div>
            ) : null}
            <div className="row">
              <button
                type="submit"
                className="btn btn-primary btn-sm"
                disabled={
                  pinBusy || !pinCurrent || pinNext.length !== 6 || pinConfirm.length !== 6
                }
              >
                {pinBusy ? <span className="spinner" /> : null}
                {pinSet ? "Update PIN" : "Enable PIN"}
              </button>
              {pinSet ? (
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  disabled={pinBusy || !pinCurrent}
                  onClick={() => void removePin()}
                >
                  Remove PIN
                </button>
              ) : null}
            </div>
          </form>
        </section>

        <section className="card">
          <div className="card-title">Recovery phrase</div>
          <div className="card-hint" style={{ marginTop: 6 }}>
            The 12–24 words are the only way to restore this wallet if the password is lost.
            Never share them and never store them digitally.
          </div>
          {mnemonic ? (
            <>
              <div className="mnemonic-grid" style={{ marginTop: 12 }}>
                {mnemonic.split(/\s+/).map((word, index) => (
                  <span className="word-chip" key={`${word}-${index}`}>
                    <span className="word-chip-num">{index + 1}</span>
                    {word}
                  </span>
                ))}
              </div>
              <div className="chip-row" style={{ marginTop: 10 }}>
                <button type="button" className="btn btn-secondary btn-sm" onClick={() => void copyMnemonic()}>
                  {mnCopied ? "Copied" : "Copy phrase"}
                </button>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setMnemonic(null)}>
                  Hide
                </button>
              </div>
              <div className="hint" style={{ marginTop: 8 }}>
                Auto-hides after 30 seconds.
              </div>
            </>
          ) : (
            <form
              className="form"
              style={{ marginTop: 12 }}
              onSubmit={(e) => {
                e.preventDefault();
                void revealMnemonic();
              }}
            >
              <input
                className="input"
                type="password"
                placeholder="Wallet password"
                value={mnPass}
                onChange={(e) => setMnPass(e.currentTarget.value)}
                autoComplete="current-password"
              />
              <button
                type="submit"
                className="btn btn-secondary btn-sm"
                disabled={mnBusy || !mnPass}
              >
                {mnBusy ? <span className="spinner" /> : null}
                Reveal phrase
              </button>
            </form>
          )}
          {mnError ? (
            <div className="alert alert-error" style={{ marginTop: 10 }}>
              <div className="alert-body">{mnError}</div>
            </div>
          ) : null}
        </section>
      </div>

      <section className="card" style={{ marginTop: 14 }}>
        <div className="card-title">Linked accounts</div>
        <div className="card-hint" style={{ marginTop: 6 }}>
          Verified social identities for recovery and support. Linking never grants access: the
          keystore is encrypted with your password, and only the password or recovery phrase can
          open it.
        </div>
        {linkedAccounts.length === 0 ? (
          <div className="card-hint" style={{ marginTop: 10 }}>
            No linked accounts yet.
          </div>
        ) : (
          <div className="kv" style={{ marginTop: 10 }}>
            {linkedAccounts.map((account) => (
              <div className="kv-row" key={`${account.provider}-${account.account_id}`}>
                <span className="kv-key">{ACCOUNT_PROVIDERS[account.provider] ?? account.provider}</span>
                <span className="kv-val">
                  {account.email || account.name || account.account_id}{" "}
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => void unlink(account)}
                  >
                    Unlink
                  </button>
                </span>
              </div>
            ))}
          </div>
        )}
        <div className="chip-row" style={{ marginTop: 12 }}>
          <select
            className="input"
            value={provider}
            onChange={(e) => setProvider(e.currentTarget.value)}
            aria-label="Identity provider"
          >
            <option value="google">Google</option>
            <option value="facebook">Facebook</option>
            <option value="apple">Apple</option>
          </select>
          <input
            className="input"
            placeholder="OAuth client ID"
            value={clientId}
            onChange={(e) => setClientId(e.currentTarget.value)}
          />
          <input
            className="input"
            type="password"
            placeholder="Client secret (optional)"
            value={clientSecret}
            onChange={(e) => setClientSecret(e.currentTarget.value)}
          />
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={linkBusy || !clientId.trim()}
            onClick={() => void linkProvider()}
          >
            {linkBusy ? <span className="spinner" /> : null}
            Link {ACCOUNT_PROVIDERS[provider] ?? provider}
          </button>
        </div>
        <div className="card-hint" style={{ marginTop: 8 }}>
          Google and Facebook use a loopback PKCE flow — create a desktop OAuth client with
          <code> http://127.0.0.1 </code>as an allowed redirect. Apple additionally requires a
          Services ID and a server-signed client secret.
        </div>
        {linkError ? (
          <div className="alert alert-error" style={{ marginTop: 10 }}>
            <div className="alert-title">Link failed</div>
            <div className="alert-body">{linkError}</div>
          </div>
        ) : null}
        {linkNotice ? (
          <div className="notice notice-info" style={{ marginTop: 10 }}>
            <span aria-hidden="true">i</span>
            <div>{linkNotice}</div>
          </div>
        ) : null}
      </section>

      <div className="settings-grid" style={{ marginTop: 14 }}>
        <section className="card">
          <div className="card-title">Appearance</div>
          <div className="accent-row">
            {ACCENT_OPTIONS.map((option) => (
              <button
                key={option.key}
                type="button"
                className={`accent-option accent-${option.key}${accent === option.key ? " is-active" : ""}`}
                onClick={() => pickAccent(option.key)}
              >
                <span className="accent-dot" />
                {option.label}
              </button>
            ))}
          </div>
          <div className="card-hint" style={{ marginTop: 10 }}>
            Accent applies to navigation, charts and primary actions.
          </div>
        </section>

        <section className="card">
          <div className="card-title">Wallet data</div>
          <div className="kv" style={{ marginTop: 10 }}>
            <div className="kv-row">
              <span className="kv-key">Address</span>
              <span className="kv-val mono">
                {currentAddress ? shortAddress(currentAddress) : "—"}
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Network</span>
              <span className="kv-val">chain {sessionStatus?.network_chain_id ?? "—"}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Cached transactions</span>
              <span className="kv-val">{transactions.length}</span>
            </div>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            style={{ marginTop: 12 }}
            onClick={() => void exportCsv()}
            disabled={transactions.length === 0}
          >
            Export transactions (CSV)
          </button>
          {dataNotice ? (
            <div className="card-hint" style={{ marginTop: 8 }}>
              {dataNotice}
            </div>
          ) : null}
        </section>
      </div>

      <section className="card" style={{ marginTop: 14 }}>
        <div className="card-title">Custom nodes</div>
        <div className="card-hint" style={{ marginTop: 6 }}>
          Extra endpoints appear in the node selector and the Network view's “Other endpoints”.
          Built-in presets (rpcnode · validator1 · bootnode) are always available.
        </div>
        {customNodes.length === 0 ? (
          <div className="card-hint" style={{ marginTop: 10 }}>
            No custom nodes yet.
          </div>
        ) : (
          <div className="kv" style={{ marginTop: 10 }}>
            {customNodes.map((node, index) => (
              <div className="kv-row" key={`${node.label}-${index}`}>
                <span className="kv-key">{node.label}</span>
                <span className="kv-val mono">
                  {node.rpc_addr} · {node.api_addr}{" "}
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => void removeNode(index)}
                  >
                    Remove
                  </button>
                </span>
              </div>
            ))}
          </div>
        )}
        <div className="chip-row" style={{ marginTop: 12 }}>
          <input
            className="input"
            placeholder="Label"
            value={form.label}
            onChange={(e) => setForm((prev) => ({ ...prev, label: e.currentTarget.value }))}
          />
          <input
            className="input"
            placeholder="RPC host:port (e.g. 127.0.0.1:50051)"
            value={form.rpc}
            onChange={(e) => setForm((prev) => ({ ...prev, rpc: e.currentTarget.value }))}
          />
          <input
            className="input"
            placeholder="API host:port (e.g. 127.0.0.1:8081)"
            value={form.api}
            onChange={(e) => setForm((prev) => ({ ...prev, api: e.currentTarget.value }))}
          />
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={!form.label.trim() || !form.rpc.trim() || !form.api.trim() || busy}
            onClick={() => void addNode()}
          >
            Add node
          </button>
        </div>
        {saveError ? (
          <div className="alert alert-error" style={{ marginTop: 10 }}>
            <div className="alert-body">{saveError}</div>
          </div>
        ) : null}
      </section>

      <section
        className="card"
        style={{ marginTop: 14, borderColor: "var(--danger-border)" }}
      >
        <div className="card-title">Reset &amp; danger zone</div>
        <div className="card-hint" style={{ marginTop: 6 }}>
          Preferences cover custom nodes, linked accounts, node endpoints, accent and local
          airdrop markers. Resetting them keeps the wallet and its funds.
        </div>
        <div className="chip-row" style={{ marginTop: 12 }}>
          {prefsArmed ? (
            <>
              <button
                type="button"
                className="btn btn-danger btn-sm"
                onClick={() => void resetPreferences()}
                disabled={resetBusy}
              >
                {resetBusy ? <span className="spinner" /> : null}
                Confirm reset preferences
              </button>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => setPrefsArmed(false)}
                disabled={resetBusy}
              >
                Cancel
              </button>
            </>
          ) : (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => {
                setResetError(null);
                setResetNotice(null);
                setPrefsArmed(true);
              }}
              disabled={resetBusy}
            >
              Reset preferences
            </button>
          )}
        </div>

        <div style={{ borderTop: "1px solid var(--hairline)", margin: "18px 0" }} />

        <div className="field-label">Factory reset</div>
        <div className="card-hint" style={{ marginTop: 6 }}>
          Removes the encrypted wallet from this device and returns the app to onboarding. Your
          recovery phrase is the only way back. This cannot be undone.
        </div>
        <div className="form" style={{ marginTop: 12 }}>
          <input
            className="input"
            type="password"
            placeholder="Wallet password"
            value={factoryPass}
            onChange={(e) => {
              setResetError(null);
              setFactoryPass(e.currentTarget.value);
            }}
            autoComplete="current-password"
          />
          <input
            className="input"
            placeholder="Type RESET to confirm"
            value={factoryConfirm}
            onChange={(e) => {
              setResetError(null);
              setFactoryConfirm(e.currentTarget.value);
            }}
            spellCheck={false}
          />
          <label className="auth-check">
            <input
              type="checkbox"
              checked={factoryAck}
              onChange={(e) => setFactoryAck(e.currentTarget.checked)}
            />
            <span>I have written down my recovery phrase and understand this removes the wallet.</span>
          </label>
          <button
            type="button"
            className="btn btn-danger btn-sm"
            onClick={() => void factoryReset()}
            disabled={
              resetBusy ||
              !factoryPass ||
              factoryConfirm.trim() !== "RESET" ||
              !factoryAck
            }
          >
            {resetBusy ? <span className="spinner" /> : null}
            Remove wallet &amp; reset
          </button>
        </div>
        {resetNotice ? (
          <div className="notice notice-info" style={{ marginTop: 10 }}>
            <span aria-hidden="true">i</span>
            <div>{resetNotice}</div>
          </div>
        ) : null}
        {resetError ? (
          <div className="alert alert-error" style={{ marginTop: 10 }}>
            <div className="alert-body">{resetError}</div>
          </div>
        ) : null}
      </section>
    </div>
  );
}

function SimulationView() {
  const [running, setRunning] = useState<string | null>(null);
  const [log, setLog] = useState<string[]>([]);
  const [lastRun, setLastRun] = useState<FleetRunResult | null>(null);
  const [pids, setPids] = useState<number | null>(null);
  const [armedStop, setArmedStop] = useState(false);
  const [wipeConfirm, setWipeConfirm] = useState("");
  const logRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const res = await invoke<{ running: number; pids: number[] }>("fleet_processes");
        if (!cancelled) setPids(res.running);
      } catch {
        if (!cancelled) setPids(null);
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    const unlistenPromise = listen<{ script: string; line: string }>("fleet-run-line", (event) => {
      setLog((prev) => [
        ...prev.slice(-1499),
        `[${event.payload.script}] ${event.payload.line}`,
      ]);
    });
    return () => {
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => {
    if (logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
  }, [log]);

  const appendLocal = useCallback((line: string) => {
    setLog((prev) => [...prev.slice(-1499), line]);
  }, []);

  const runScript = useCallback(
    async (script: string, args?: string[]): Promise<FleetRunResult | null> => {
      setRunning(script);
      setArmedStop(false);
      appendLocal(`── running ${script}${args?.length ? ` ${args.join(" ")}` : ""} ──`);
      try {
        const result = await invoke<FleetRunResult>("run_fleet_script", {
          script,
          args: args ?? null,
        });
        setLastRun(result);
        appendLocal(
          `── ${script} finished: exit ${result.exit_code ?? "?"} in ${(
            result.duration_ms / 1000
          ).toFixed(1)}s${result.timed_out ? " (TIMED OUT)" : ""} ──`,
        );
        return result;
      } catch (err) {
        appendLocal(`── ${script} error: ${err instanceof Error ? err.message : String(err)} ──`);
        return null;
      } finally {
        setRunning(null);
      }
    },
    [appendLocal],
  );

  const busy = running !== null;

  const runWipeSequence = useCallback(async () => {
    if (wipeConfirm !== "WIPE" || busy) return;
    setWipeConfirm("");
    await runScript("stop");
    // bootstrap --wipe is a full fresh boot (stop -> regenerate wallet + genesis
    // -> wipe chain state -> launch), so there is no separate launch step.
    const boot = await runScript("bootstrap", ["--wipe"]);
    if (!boot || boot.exit_code !== 0) {
      appendLocal("── wipe sequence aborted: the fresh boot did not complete cleanly ──");
    }
  }, [appendLocal, busy, runScript, wipeConfirm]);

  return (
    <div className="view">
      <div className="view-header">
        <div>
          <div className="view-title">Simulation</div>
          <div className="view-caption">
            Control the local testnet (bootnode · validator1 · rpcnode) — the driver in
            Scripts/testnet streams its output here. Start/resume preserves the chain; WIPE resets
            it. Stop or start individual nodes in Network.
          </div>
        </div>
        <div className={pids === null ? "badge" : pids > 0 ? "badge badge-ok" : "badge badge-danger"}>
          {pids === null ? "process check failed" : `fleet: ${pids} node process${pids === 1 ? "" : "es"}`}
        </div>
      </div>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-title">Fleet lifecycle</div>
        <div className="chip-row" style={{ marginTop: 10 }}>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy}
            onClick={() => void runScript("launch")}
          >
            {running === "launch" ? <span className="spinner" /> : null}
            Start / resume fleet
          </button>
          <button
            type="button"
            className={armedStop ? "btn btn-danger" : "btn btn-secondary"}
            disabled={busy}
            onClick={() => {
              if (armedStop) {
                void runScript("stop");
              } else {
                setArmedStop(true);
              }
            }}
          >
            {running === "stop" ? <span className="spinner" /> : null}
            {armedStop ? "Confirm stop" : "Stop fleet"}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={busy}
            onClick={() => void runScript("build")}
          >
            {running === "build" ? <span className="spinner" /> : null}
            Rebuild node binary
          </button>
        </div>
        <div className="hint" style={{ marginTop: 8 }}>
          Start / resume relaunches all three nodes against their existing chain state (a first
          run falls back to a fresh boot). To run just one, stop the others in Network — the
          wallet only needs one reachable node. A restart waits ~2 min while the mine gate's
          anchor floor passes and peers re-graft; rebuilt binaries only take effect after a
          restart.
        </div>
      </section>

      <section className="card" style={{ marginBottom: 14 }}>
        <div className="card-title">Wipe + re-bootstrap</div>
        <div className="hint" style={{ marginTop: 6 }}>
          Destroys all chain state and regenerates the validator wallet + V2 genesis. Typed
          confirmation required.
        </div>
        <div className="console-row">
          <input
            className="input"
            value={wipeConfirm}
            placeholder='type "WIPE" to enable'
            spellCheck={false}
            onChange={(e) => setWipeConfirm(e.currentTarget.value)}
            aria-label="Wipe confirmation"
          />
          <button
            type="button"
            className="btn btn-danger"
            disabled={busy || wipeConfirm !== "WIPE"}
            onClick={() => void runWipeSequence()}
          >
            {busy ? <span className="spinner" /> : null}
            Wipe + fresh boot
          </button>
        </div>
      </section>

      <section className="card" style={{ padding: 0, overflow: "hidden" }}>
        <div
          className="card-head"
          style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--hairline)" }}
        >
          <div className="card-title">Output</div>
          <div className="hint">
            {lastRun
              ? `last: ${lastRun.script} · exit ${lastRun.exit_code ?? "?"} · ${(
                  lastRun.duration_ms / 1000
                ).toFixed(1)}s`
              : "idle"}
          </div>
        </div>
        <div className="log-viewer" ref={logRef} style={{ borderRadius: 0, border: "none", maxHeight: 420 }}>
          {log.length === 0 ? (
            <div className="log-line-info">Run a fleet action to see live output here.</div>
          ) : (
            log.map((line, index) => <div className={logLineClass(line)} key={index}>{line}</div>)
          )}
        </div>
      </section>
    </div>
  );
}

function App() {
  const dispatch = useDispatch<AppDispatch>();
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const sessionPhase = useSelector((state: RootState) => state.session.phase);
  const sessionMnemonic = useSelector((state: RootState) => state.session.mnemonic);
  const [active, setActive] = useState<NavKey>("workers");
  const [txItems, setTxItems] = useState<TxItem[]>([]);
  const [txPage, setTxPage] = useState(1);
  const [txHasMore, setTxHasMore] = useState(false);
  const [txLoading, setTxLoading] = useState(false);
  const [txError, setTxError] = useState<string | null>(null);
  const [node, setNode] = useState<NodePreset>(() => loadSelectedNode());
  const [minerEndpoints, setMinerEndpoints] = useState<MiningEndpoint[]>(() => loadMiningEndpoints());
  const [developerMode, setDeveloperMode] = useState(() => {
    try {
      return window.localStorage.getItem("qanto.developer-mode") === "1";
    } catch {
      return false;
    }
  });
  const [lightMode, setLightMode] = useState(() => {
    try {
      return window.localStorage.getItem("qanto.light-mode") === "1";
    } catch {
      return false;
    }
  });
  const [autoResume, setAutoResume] = useState(() => {
    try {
      return window.localStorage.getItem("qanto.auto-resume") === "1";
    } catch {
      return false;
    }
  });
  const [discoveryEnabled, setDiscoveryEnabled] = useState(() => {
    try {
      return window.localStorage.getItem("qanto.discovery-enabled") === "1";
    } catch {
      return false;
    }
  });
  const [discoveryUrl, setDiscoveryUrl] = useState(() => {
    try {
      return window.localStorage.getItem("qanto.discovery-url") ?? "";
    } catch {
      return "";
    }
  });
  const [hardware, setHardware] = useState<HardwareProfile | null>(null);
  const [hardwareError, setHardwareError] = useState<string | null>(null);
  const [watchdog, setWatchdog] = useState<WatchdogStatus | null>(null);
  const [notice, setNotice] = useState<{ message: string; tone: "info" | "warn" | "error" } | null>(
    null,
  );
  const [endpointHealth, setEndpointHealth] = useState<EndpointHealth[]>(() =>
    minerEndpoints.map((entry) => (entry.apiAddr.trim() ? "down" : "empty")),
  );
  const [activeEndpointIndex, setActiveEndpointIndex] = useState<number | null>(null);
  const activeApiRef = useRef<string | null>(null);
  const nodeRef = useRef(node);
  const [customNodes, setCustomNodes] = useState<CustomNode[]>([]);
  const [linkedAccounts, setLinkedAccounts] = useState<LinkedAccount[]>([]);
  const [snapshot, setSnapshot] = useState<NodeSnapshot | null>(null);
  const nodePickedRef = useRef(false);
  const [snapshotError, setSnapshotError] = useState<string | null>(null);
  const unlockedUntilMs = useSelector((state: RootState) => state.session.unlockedUntilMs);
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    const stored = window.localStorage.getItem("qanto.accent");
    document.documentElement.dataset.accent = stored ?? "cyan";
  }, []);

  useEffect(() => {
    try {
      window.localStorage.setItem("qanto.developer-mode", developerMode ? "1" : "0");
    } catch {
      /* storage is best-effort */
    }
  }, [developerMode]);

  useEffect(() => {
    try {
      window.localStorage.setItem("qanto.light-mode", lightMode ? "1" : "0");
    } catch {
      /* storage is best-effort */
    }
  }, [lightMode]);

  useEffect(() => {
    try {
      window.localStorage.setItem("qanto.auto-resume", autoResume ? "1" : "0");
    } catch {
      /* storage is best-effort */
    }
  }, [autoResume]);

  useEffect(() => {
    try {
      window.localStorage.setItem("qanto.discovery-enabled", discoveryEnabled ? "1" : "0");
    } catch {
      /* storage is best-effort */
    }
  }, [discoveryEnabled]);

  useEffect(() => {
    try {
      window.localStorage.setItem("qanto.discovery-url", discoveryUrl);
    } catch {
      /* storage is best-effort */
    }
  }, [discoveryUrl]);

  const refreshHardware = useCallback(async () => {
    try {
      setHardware(await invoke<HardwareProfile>("get_hardware_profile"));
      setHardwareError(null);
    } catch (err) {
      setHardwareError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const refreshWatchdog = useCallback(async () => {
    try {
      setWatchdog(await invoke<WatchdogStatus>("get_watchdog_status"));
    } catch {
      /* watchdog is best-effort */
    }
  }, []);

  const announce = useCallback((message: string, tone: "info" | "warn" | "error" = "info") => {
    setNotice({ message, tone });
  }, []);

  useEffect(() => {
    void refreshHardware();
  }, [refreshHardware]);

  useEffect(() => {
    void refreshWatchdog();
    const timer = window.setInterval(() => void refreshWatchdog(), 10_000);
    return () => window.clearInterval(timer);
  }, [refreshWatchdog]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 9_000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    let mounted = true;
    const unlistenPromise = listen<WatchdogEvent>("watchdog-paused", (event) => {
      if (!mounted) return;
      announce(event.payload.message || "Worker 3 paused to protect your PC.", "warn");
      void refreshWatchdog();
    });
    return () => {
      mounted = false;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [announce, refreshWatchdog]);

  // 1s heartbeat for the auto-lock countdown.
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  // Single source of truth for the wallet gate: sync session state with the
  // backend on boot and then periodically — the backend enforces the 15-minute
  // unlock TTL and the strike lockout; when it reports locked we fall back to
  // the onboarding gate automatically.
  useEffect(() => {
    void dispatch(loadWalletStatus());
    const interval = sessionPhase === "unlocked" ? 30_000 : 3_000;
    const timer = window.setInterval(() => {
      void dispatch(loadWalletStatus());
    }, interval);
    return () => window.clearInterval(timer);
  }, [dispatch, sessionPhase]);

  // Keep the balance live: poll the active endpoint every 5 seconds while the
  // session is unlocked so incoming transfers and mining credits appear
  // without a manual refresh.
  useEffect(() => {
    if (sessionPhase !== "unlocked" || !currentAddress) return;
    const timer = window.setInterval(() => {
      void dispatch(refreshBalance({ address: currentAddress }));
    }, 5_000);
    return () => window.clearInterval(timer);
  }, [dispatch, sessionPhase, currentAddress]);

  // User-defined node endpoints from settings.json, merged with the built-in
  // presets for the topbar selector and the Network view.
  const customPresets = useMemo<NodePreset[]>(
    () =>
      customNodes.map((entry, index) => ({
        key: `custom:${index}`,
        label: entry.label,
        rpcAddr: entry.rpc_addr,
        apiAddr: entry.api_addr,
      })),
    [customNodes],
  );
  const presets = useMemo(() => {
    const base = [...NODE_PRESETS, ...customPresets];
    return base.some((preset) => preset.key === node.key) ? base : [node, ...base];
  }, [customPresets, node]);

  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const settings = await invoke<WalletSettings>("get_settings");
        if (!alive) return;
        const loaded = settings.custom_nodes ?? [];
        setCustomNodes(loaded);
        setLinkedAccounts(settings.linked_accounts ?? []);
        const merged: NodePreset[] = [
          ...NODE_PRESETS,
          ...loaded.map((entry, index) => ({
            key: `custom:${index}`,
            label: entry.label,
            rpcAddr: entry.rpc_addr,
            apiAddr: entry.api_addr,
          })),
        ];
        const restored = loadSelectedNode(merged);
        setNode((prev) => (!nodePickedRef.current && restored.key !== prev.key ? restored : prev));
      } catch {
        // settings are best-effort; built-in presets still apply
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  const saveCustomNodes = useCallback(
    async (next: CustomNode[]): Promise<string | null> => {
      try {
        const saved = await invoke<WalletSettings>("save_settings", {
          settings: { custom_nodes: next, linked_accounts: linkedAccounts },
        });
        setCustomNodes(saved.custom_nodes ?? []);
        return null;
      } catch (err) {
        return err instanceof Error ? err.message : String(err);
      }
    },
    [linkedAccounts],
  );

  const saveLinkedAccounts = useCallback(
    async (next: LinkedAccount[]): Promise<string | null> => {
      try {
        const saved = await invoke<WalletSettings>("save_settings", {
          settings: { custom_nodes: customNodes, linked_accounts: next },
        });
        setLinkedAccounts(saved.linked_accounts ?? []);
        return null;
      } catch (err) {
        return err instanceof Error ? err.message : String(err);
      }
    },
    [customNodes],
  );

  useEffect(() => {
    nodeRef.current = node;
  }, [node]);

  // Node selection: persist it, point the Rust command layer at the chosen
  // endpoints, then poll /stats through it for the topbar telemetry. Switching
  // nodes also refreshes balance + history for the current address.
  useEffect(() => {
    saveSelectedNode(node);
    let alive = true;
    let timer = 0;

    const tick = async () => {
      try {
        const snap = await invoke<NodeSnapshot>("get_node_snapshot", { apiAddr: null });
        if (!alive) return;
        setSnapshot(snap);
        setSnapshotError(null);
      } catch (err) {
        if (!alive) return;
        setSnapshotError(err instanceof Error ? err.message : String(err));
      }
    };

    const start = async () => {
      try {
        await invoke("set_node_endpoints", { rpcAddr: node.rpcAddr || null, apiAddr: node.apiAddr });
      } catch (err) {
        if (alive) setSnapshotError(err instanceof Error ? err.message : String(err));
      }
      if (!alive) return;
      void tick();
      timer = window.setInterval(() => void tick(), 5_000);
      if (currentAddress) {
        void dispatch(refreshBalance({ address: currentAddress }));
        void loadTransactions(1, true);
      }
    };

    void start();
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [node, dispatch]);

  // Ordered node failover (US → EU → ASIA): probe every configured endpoint
  // and connect to the first one that answers. When the preferred region
  // recovers, the wallet fails back to it automatically.
  const probeMiningEndpoints = useCallback(async (list: MiningEndpoint[]) => {
    const results = await Promise.all(
      list.map(async (entry) => {
        if (!entry.apiAddr.trim()) return "empty" as EndpointHealth;
        try {
          await invoke("get_mining_status_at", { apiAddr: entry.apiAddr.trim() });
          return "ok" as EndpointHealth;
        } catch {
          return "down" as EndpointHealth;
        }
      }),
    );
    setEndpointHealth(results);
    const firstOk = results.findIndex((result) => result === "ok");
    setActiveEndpointIndex(firstOk >= 0 ? firstOk : null);
    if (firstOk < 0) return;

    // Never override a healthy manual selection. Failover only kicks in when
    // the node the user is actually on stops answering. Custom endpoints that
    // are not in this list are left alone entirely.
    const currentApi = nodeRef.current.apiAddr.trim();
    const currentIndex = list.findIndex((entry) => entry.apiAddr.trim() === currentApi);
    if (currentIndex < 0) return;
    if (results[currentIndex] === "ok") return;
    if (firstOk === currentIndex) return;

    const chosen = list[firstOk];
    if (activeApiRef.current !== chosen.apiAddr) {
      activeApiRef.current = chosen.apiAddr;
      setNode({
        key: `auto:${chosen.region}`,
        label: `Auto · ${chosen.region}`,
        rpcAddr: chosen.rpcAddr,
        apiAddr: chosen.apiAddr,
      });
    }
  }, []);

  useEffect(() => {
    void probeMiningEndpoints(minerEndpoints);
    const timer = window.setInterval(() => void probeMiningEndpoints(minerEndpoints), 8_000);
    return () => window.clearInterval(timer);
  }, [minerEndpoints, probeMiningEndpoints]);

  const handleSaveMiningEndpoints = useCallback(
    (next: MiningEndpoint[]) => {
      saveMiningEndpoints(next);
      setMinerEndpoints(next);
      activeApiRef.current = null;
      void probeMiningEndpoints(next);
    },
    [probeMiningEndpoints],
  );

  const loadTransactions = useCallback(
    async (nextPage: number, replace: boolean) => {
      if (!currentAddress) return;
      setTxLoading(true);
      setTxError(null);
      try {
        const resp = await invoke<{ items: TxItem[]; page: number; page_size: number; has_more: boolean }>(
          "get_transaction_history",
          { address: currentAddress, page: nextPage, pageSize: 20 },
        );
        setTxItems((prev) => {
          const merged = replace ? resp.items : [...prev, ...resp.items];
          return sortTransactions(merged);
        });
        setTxPage(resp.page);
        setTxHasMore(resp.has_more);
      } catch (err) {
        setTxError(err instanceof Error ? err.message : String(err));
      } finally {
        setTxLoading(false);
      }
    },
    [currentAddress],
  );

  useEffect(() => {
    setTxItems([]);
    setTxPage(1);
    setTxHasMore(false);
    setTxError(null);
    if (!currentAddress) return;
    void loadTransactions(1, true);
    void invoke("subscribe_transactions", { address: currentAddress }).catch((err) => {
      setTxError(err instanceof Error ? err.message : String(err));
    });
  }, [currentAddress, loadTransactions]);

  useEffect(() => {
    let mounted = true;
    const unlistenPromise = listen<TxItem>("tx-update", (event) => {
      if (!mounted || !currentAddress) return;
      const nextTx = event.payload;
      const isRelevant = nextTx.sender === currentAddress || nextTx.receiver === currentAddress;
      if (!isRelevant) return;
      setTxItems((prev) => mergeTransaction(prev, nextTx));
      setTxError(null);
      void dispatch(refreshBalance({ address: currentAddress }));
    });

    return () => {
      mounted = false;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [currentAddress, dispatch]);

  const navItems: NavItem[] = useMemo(
    () => [
      { key: "workers", label: "Workers", icon: IconWorkers, section: "Mining" },
      { key: "overview", label: "Overview", icon: IconOverview, section: "Wallet" },
      { key: "send", label: "Send", icon: IconSend, section: "Wallet" },
      { key: "receive", label: "Receive", icon: IconReceive, section: "Wallet" },
      { key: "transactions", label: "Transactions", icon: IconTx, section: "Wallet" },
      { key: "mining", label: "Miner", icon: IconMiner, section: "Monitor" },
      { key: "terminal", label: "Terminal", icon: IconTerminal, section: "Monitor" },
      { key: "network", label: "Network", icon: IconNetwork, section: "Monitor" },
      { key: "explorer", label: "Explorer", icon: IconExplorer, section: "Monitor" },
      { key: "pipeline", label: "Pipeline", icon: IconPipeline, section: "Monitor" },
      { key: "simulation", label: "Simulation", icon: IconSim, section: "Fleet" },
      { key: "debug", label: "Logs & API", icon: IconDebug, section: "Debug" },
      { key: "settings", label: "Settings", icon: IconSettings, section: "System" },
    ],
    [],
  );

  const applyPreset = useCallback((preset: NodePreset) => {
    nodePickedRef.current = true;
    setNode(preset);
  }, []);

  const overviewTransactions = useMemo(() => txItems.slice(0, 3), [txItems]);
  const refreshHistory = useCallback(() => {
    void loadTransactions(1, true);
  }, [loadTransactions]);

  useEffect(() => {
    if (active === "transactions") refreshHistory();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, currentAddress]);

  const advancedNavKeys = useMemo(
    () => new Set<NavKey>(["mining", "network", "explorer", "pipeline", "simulation", "debug"]),
    [],
  );
  const visibleNavItems = useMemo(
    () => navItems.filter((item) => developerMode || !advancedNavKeys.has(item.key)),
    [advancedNavKeys, developerMode, navItems],
  );
  const visibleNavSections = useMemo(
    () =>
      (["Mining", "Wallet", "Monitor", "Fleet", "Debug", "System"] as const).filter((section) =>
        visibleNavItems.some((item) => item.section === section),
      ),
    [visibleNavItems],
  );

  const content = useMemo(() => {
    switch (active) {
      case "workers":
        return (
          <WorkersView
            endpoints={minerEndpoints}
            hardware={hardware}
            hardwareError={hardwareError}
            lightMode={lightMode}
            autoResume={autoResume}
            onAutoResume={setAutoResume}
            developerMode={developerMode}
            watchdog={watchdog}
            online={snapshot?.reachable === true && !snapshotError}
            discoveryEnabled={discoveryEnabled}
            remoteUrl={discoveryUrl}
            onSaveEndpoints={handleSaveMiningEndpoints}
            onRefreshHardware={() => void refreshHardware()}
            onRefreshWatchdog={() => void refreshWatchdog()}
            onNavigate={setActive}
            onNotice={announce}
          />
        );
      case "overview":
        return <Overview recentTransactions={overviewTransactions} onNavigate={setActive} />;
      case "send":
        return <SendView onSent={refreshHistory} />;
      case "receive":
        return <ReceiveView />;
      case "transactions":
        return (
          <TransactionsView
            currentAddress={currentAddress}
            items={txItems}
            hasMore={txHasMore}
            isLoading={txLoading}
            error={txError}
            onRefresh={() => void loadTransactions(1, true)}
            onLoadMore={() => void loadTransactions(txPage + 1, false)}
          />
        );
      case "mining":
        return (
          <MinerView
            endpoints={minerEndpoints}
            endpointHealth={endpointHealth}
            activeEndpointIndex={activeEndpointIndex}
            onSaveEndpoints={handleSaveMiningEndpoints}
          />
        );
      case "terminal":
        return (
          <MinerTerminal
            endpoints={minerEndpoints}
            online={snapshot?.reachable === true && !snapshotError}
          />
        );
      case "network":
        return (
          <NetworkView
            selectedKey={node.key}
            selectedApi={node.apiAddr}
            onUseNode={applyPreset}
            presets={presets}
          />
        );
      case "explorer":
        return <ExplorerView />;
      case "pipeline":
        return <PipelineView node={node} />;
      case "simulation":
        return <SimulationView />;
      case "debug":
        return <DebugView node={node} />;
      case "settings":
        return <SettingsView
          customNodes={customNodes}
          onSaveCustomNodes={saveCustomNodes}
          linkedAccounts={linkedAccounts}
          onSaveLinkedAccounts={saveLinkedAccounts}
          transactions={txItems}
          hardware={hardware}
          hardwareError={hardwareError}
          lightMode={lightMode}
          onLightMode={setLightMode}
          developerMode={developerMode}
          onDeveloperMode={setDeveloperMode}
          watchdog={watchdog}
          onWatchdogUpdate={setWatchdog}
          discoveryEnabled={discoveryEnabled}
          onDiscoveryEnabled={setDiscoveryEnabled}
          discoveryUrl={discoveryUrl}
          onDiscoveryUrl={setDiscoveryUrl}
          onRescanHardware={() => void refreshHardware()}
        />;
      default:
        return null;
    }
  }, [
    active,
    announce,
    applyPreset,
    currentAddress,
    customNodes,
    developerMode,
    discoveryEnabled,
    discoveryUrl,
    handleSaveMiningEndpoints,
    hardware,
    hardwareError,
    lightMode,
    loadTransactions,
    minerEndpoints,
    node,
    overviewTransactions,
    presets,
    refreshHardware,
    refreshHistory,
    refreshWatchdog,
    saveCustomNodes,
    snapshot,
    snapshotError,
    txError,
    txHasMore,
    txItems,
    txLoading,
    txPage,
    watchdog,
  ]);

  if (sessionPhase !== "unlocked" || sessionMnemonic) {
    return <Onboarding />;
  }

  const connected = snapshot?.reachable === true && !snapshotError;
  const lockRemainingSecs = unlockedUntilMs
    ? Math.max(0, Math.ceil((unlockedUntilMs - nowMs) / 1000))
    : null;

  return (
    <div className="app-shell">
      <div className="app-noise" aria-hidden="true" />
      <aside className="sidebar">
        <div className="sidebar-brand" data-tauri-drag-region>
          <QantoLogo />
        </div>
        <nav className="nav" aria-label="Primary navigation">
          {visibleNavSections.map((section) => (
            <div className="nav-section" key={section}>
              <div className="nav-section-title">{section}</div>
              {visibleNavItems
                .filter((item) => item.section === section)
                .map((item) => {
                  const isActive = item.key === active;
                  return (
                    <button
                      key={item.key}
                      type="button"
                      className={isActive ? "nav-item nav-item-active" : "nav-item"}
                      onClick={() => setActive(item.key)}
                    >
                      {item.icon(isActive)}
                      <span className="nav-label">{item.label}</span>
                    </button>
                  );
                })}
            </div>
          ))}
        </nav>
        <div className="sidebar-footer">
          <div className="footer-chip" title={currentAddress ?? undefined}>
            {currentAddress ? shortAddress(currentAddress, 10, 8) : "no address"}
          </div>
          <div className="footer-chip footer-chip-muted">PQC · ML-DSA-65</div>
        </div>
      </aside>
      <div className="main-col">
        <header className="topbar" data-tauri-drag-region>
          <span
            className={connected ? "conn-dot conn-dot-ok" : "conn-dot conn-dot-bad"}
            title={
              connected
                ? "node reachable"
                : snapshotError ?? snapshot?.error ?? "node unreachable"
            }
          />
          {developerMode ? (
            <select
              className="node-select"
              aria-label="Node"
              value={node.key}
              onChange={(e) => {
                const next = presets.find((p) => p.key === e.currentTarget.value);
                if (next) applyPreset(next);
              }}
            >
              {presets.map((preset) => (
                <option key={preset.key} value={preset.key}>
                  {preset.label}
                </option>
              ))}
            </select>
          ) : (
            <span className="topbar-network">
              Network <strong>{snapshot?.reachable ? "Online" : "Offline"}</strong>
            </span>
          )}
          <span className="height-ticker" title="latest block height">
            #<strong>{(snapshot?.latest_block_height ?? 0).toLocaleString()}</strong>
          </span>
          <span className="hint">
            {developerMode
              ? snapshot?.reachable
                ? `${snapshot.peer_count} peers · ${snapshot.blocks_last_minute} blk/min · v${
                    snapshot.version || "?"
                  }`
                : "node unreachable"
              : `${minerEndpoints.length} worker${minerEndpoints.length === 1 ? "" : "s"}${
                  lightMode ? " · low-resource" : ""
                }`}
          </span>
          <span className="topbar-spacer" />
          {lockRemainingSecs != null ? (
            <span className="hint" title="session auto-locks (15 min TTL)">
              auto-lock in {formatCountdown(lockRemainingSecs)}
            </span>
          ) : null}
          <div className="mode-toggle" role="group" aria-label="Interface mode">
            <button
              type="button"
              className={developerMode ? "" : "is-active"}
              aria-pressed={!developerMode}
              onClick={() => setDeveloperMode(false)}
            >
              Simple
            </button>
            <button
              type="button"
              className={developerMode ? "is-active" : ""}
              aria-pressed={developerMode}
              onClick={() => setDeveloperMode(true)}
            >
              Advanced
            </button>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void dispatch(lockWallet())}
          >
            Lock
          </button>
        </header>
        <main className="content">{content}</main>
      </div>
      {notice ? (
        <div className="toast-stack" role="status" aria-live="polite">
          <div
            className={`toast ${
              notice.tone === "error" ? "toast-error" : notice.tone === "warn" ? "toast-warn" : "toast-ok"
            }`}
          >
            <div>
              <div className="toast-title">
                {notice.tone === "error"
                  ? "Action failed"
                  : notice.tone === "warn"
                    ? "Resource guard"
                    : "Worker update"}
              </div>
              <div className="toast-body">{notice.message}</div>
            </div>
            <button
              type="button"
              className="toast-close"
              aria-label="Dismiss"
              onClick={() => setNotice(null)}
            >
              ×
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}

export default App;
