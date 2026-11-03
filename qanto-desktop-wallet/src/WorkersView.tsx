import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useDispatch, useSelector } from "react-redux";
import type { AppDispatch, RootState } from "./store";
import { DEFAULT_MINING_ENDPOINTS, type MiningEndpoint } from "./nodes";
import {
  MAX_WORKERS,
  clampWorkers,
  formatQnto,
  formatRam,
  formatUptime,
  localNodeName,
  phaseLabel,
  sumBaseUnits,
  workerPhase,
  type DiscoveryResult,
  type HardwareProfile,
  type MiningStatus,
  type WatchdogStatus,
} from "./workers";
import { refreshBalance } from "./store";
import { shortAddress } from "./format";

type WorkersViewProps = {
  endpoints: MiningEndpoint[];
  hardware: HardwareProfile | null;
  hardwareError: string | null;
  lightMode: boolean;
  developerMode: boolean;
  watchdog: WatchdogStatus | null;
  online: boolean;
  discoveryEnabled: boolean;
  remoteUrl: string;
  autoResume: boolean;
  onAutoResume: (value: boolean) => void;
  onSaveEndpoints: (endpoints: MiningEndpoint[]) => void;
  onRefreshHardware: () => void;
  onRefreshWatchdog: () => void;
  onNavigate: (key: "send" | "receive" | "mining" | "settings") => void;
  onNotice: (message: string, tone?: "info" | "warn" | "error") => void;
};

type WorkerSnapshot = {
  status: MiningStatus | null;
  failed: boolean;
};

type LocalNodeAction = {
  node: string;
  api_port: number;
  pids: number[];
  stopped: boolean;
  message: string;
};

const EMPTY_SNAPSHOT: WorkerSnapshot = { status: null, failed: true };

// Track once-per-app-run so lock/unlock cycles do not restart manually stopped workers.
let autoResumeRan = false;

function PowerGlyph() {
  return (
    <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true">
      <path
        d="M12 3v8"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <path
        d="M6.4 6.9a8 8 0 1 0 11.2 0"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </svg>
  );
}

function workerTone(phase: ReturnType<typeof workerPhase>): string {
  return phase === "earning"
    ? "worker-tone-live"
    : phase === "syncing"
      ? "worker-tone-sync"
      : phase === "paused"
        ? "worker-tone-paused"
        : "worker-tone-offline";
}

export default function WorkersView({
  endpoints,
  hardware,
  hardwareError,
  lightMode,
  developerMode,
  watchdog,
  online,
  discoveryEnabled,
  remoteUrl,
  autoResume,
  onAutoResume,
  onSaveEndpoints,
  onRefreshHardware,
  onRefreshWatchdog,
  onNavigate,
  onNotice,
}: WorkersViewProps) {
  const dispatch = useDispatch<AppDispatch>();
  const balance = useSelector((state: RootState) => state.wallet.balance);
  const balanceStatus = useSelector((state: RootState) => state.wallet.balanceStatus);
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);
  const balanceCache = useSelector((state: RootState) => state.wallet.balanceCache);
  const cacheForAddress =
    balanceCache && balanceCache.address === currentAddress ? balanceCache : null;
  const [snapshots, setSnapshots] = useState<Record<string, WorkerSnapshot>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [armed, setArmed] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lastPausedNotice, setLastPausedNotice] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    const entries = await Promise.all(
      endpoints.map(async (endpoint) => {
        const apiAddr = endpoint.apiAddr.trim();
        if (!apiAddr) {
          return [endpoint.apiAddr, { ...EMPTY_SNAPSHOT }] as const;
        }
        try {
          const status = await invoke<MiningStatus>("get_mining_status_at", { apiAddr });
          return [endpoint.apiAddr, { status, failed: false }] as const;
        } catch {
          return [endpoint.apiAddr, { ...EMPTY_SNAPSHOT }] as const;
        }
      }),
    );
    setSnapshots(Object.fromEntries(entries));
  }, [endpoints]);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 4_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  useEffect(() => {
    if (watchdog?.paused_worker && watchdog.message !== lastPausedNotice) {
      setLastPausedNotice(watchdog.message);
      onNotice(watchdog.message, "warn");
    }
  }, [watchdog, lastPausedNotice, onNotice]);

  const rows = useMemo(
    () =>
      endpoints.map((endpoint, index) => {
        const snapshot = snapshots[endpoint.apiAddr] ?? EMPTY_SNAPSHOT;
        const phase = workerPhase(snapshot.status, snapshot.failed);
        return {
          endpoint,
          index,
          snapshot,
          phase,
          local: localNodeName(endpoint.apiAddr),
        };
      }),
    [endpoints, snapshots],
  );

  const earningRows = rows.filter((row) => row.phase === "earning");
  const activeCount = rows.filter((row) => row.phase !== "offline").length;
  const sessionRewards = sumBaseUnits(
    rows.map((row) => row.snapshot.status?.rewards_mined_base_units),
  );
  const recommended = clampWorkers(hardware?.recommended_workers ?? endpoints.length, lightMode);
  const activeLocal = rows.filter((row) => row.local && row.phase !== "offline").length;
  const openSlots = Math.max(
    0,
    Math.min(MAX_WORKERS, recommended, endpoints.length) - activeLocal,
  );
  const availableSlots = Math.max(0, Math.min(MAX_WORKERS, recommended) - endpoints.length);
  const resolvePeers = useCallback(async (): Promise<string[]> => {
    if (!discoveryEnabled) return [];
    try {
      const result = await invoke<DiscoveryResult>("discover_peers", {
        forceRemote: false,
        remoteUrl: remoteUrl.trim() || null,
      });
      return result.peers;
    } catch {
      return [];
    }
  }, [discoveryEnabled, remoteUrl]);

  useEffect(() => {
    if (!currentAddress) return;
    void dispatch(refreshBalance({ address: currentAddress }));
    if (activeCount === 0) return;
    const timer = window.setInterval(() => {
      void dispatch(refreshBalance({ address: currentAddress }));
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [currentAddress, activeCount, dispatch]);

  const startWorker = useCallback(
    async (endpoint: MiningEndpoint) => {
      const node = localNodeName(endpoint.apiAddr);
      if (!node) {
        setError("This worker is a remote endpoint. Start it on its own host.");
        return;
      }
      setBusy(endpoint.apiAddr);
      setError(null);
      try {
        const peers = await resolvePeers();
        const action = await invoke<LocalNodeAction>("start_local_node_profiled", {
          node,
          lightMode,
          extraPeers: peers,
        });
        onNotice(action.message, "info");
        window.setTimeout(() => void refresh(), 1_500);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(null);
      }
    },
    [lightMode, onNotice, refresh, resolvePeers],
  );

  const stopWorker = useCallback(
    async (endpoint: MiningEndpoint) => {
      setBusy(endpoint.apiAddr);
      setError(null);
      try {
        const action = await invoke<LocalNodeAction>("stop_local_node", {
          apiAddr: endpoint.apiAddr,
        });
        onNotice(action.message, "info");
        window.setTimeout(() => void refresh(), 1_000);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(null);
        setArmed(null);
      }
    },
    [onNotice, refresh],
  );

  const powerUp = useCallback(async () => {
    const stopped = rows
      .filter((row) => row.phase === "offline" && row.local)
      .slice(0, openSlots);
    if (stopped.length === 0) {
      onNotice(
        openSlots === 0
          ? "The crew is already at the recommended size."
          : "Every worker is already powered up.",
        "info",
      );
      return;
    }
    setBusy("crew");
    setError(null);
    try {
      const peers = await resolvePeers();
      const results = await Promise.all(
        stopped.map((row) =>
          invoke<LocalNodeAction>("start_local_node_profiled", {
            node: row.local,
            lightMode,
            extraPeers: peers,
          }),
        ),
      );
      onNotice(`Powered up ${results.length} worker${results.length === 1 ? "" : "s"}.`, "info");
      window.setTimeout(() => void refresh(), 2_000);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  }, [lightMode, onNotice, openSlots, refresh, resolvePeers, rows]);

  useEffect(() => {
    if (!autoResume || autoResumeRan || !hardware) return;
    if (endpoints.length === 0) return;
    if (!endpoints.every((endpoint) => snapshots[endpoint.apiAddr.trim()])) return;
    autoResumeRan = true;
    const stopped = rows
      .filter((row) => row.phase === "offline" && row.local)
      .slice(0, openSlots);
    if (stopped.length === 0) return;
    void (async () => {
      try {
        const peers = await resolvePeers();
        const results = await Promise.all(
          stopped.map((row) =>
            invoke<LocalNodeAction>("start_local_node_profiled", {
              node: row.local,
              lightMode,
              extraPeers: peers,
            }),
          ),
        );
        onNotice(
          `Resumed ${results.length} worker${results.length === 1 ? "" : "s"} from your last session.`,
          "info",
        );
        window.setTimeout(() => void refresh(), 2_000);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      }
    })();
  }, [
    autoResume,
    hardware,
    endpoints,
    snapshots,
    rows,
    openSlots,
    lightMode,
    onNotice,
    refresh,
    resolvePeers,
  ]);

  const resumeWorker3 = useCallback(async () => {
    // Worker slot 3 = the third local node (bootnode); fall back to the default
    // third endpoint when the user has a custom endpoint list.
    const target = endpoints[2] ?? DEFAULT_MINING_ENDPOINTS[2];
    await startWorker(target);
    try {
      await invoke("reset_watchdog_pause");
      onRefreshWatchdog();
    } catch {
      /* the watchdog clears itself when the port comes back */
    }
    onNotice("Worker 3 is coming back online.", "info");
  }, [endpoints, onNotice, onRefreshWatchdog, startWorker]);

  const addWorker = useCallback(() => {
    if (endpoints.length >= MAX_WORKERS) return;
    const next = DEFAULT_MINING_ENDPOINTS[endpoints.length];
    if (!next) return;
    onSaveEndpoints([...endpoints, { ...next }]);
    onNotice(`Worker ${endpoints.length + 1} added. Powering it up.`, "info");
    window.setTimeout(() => void startWorker(next), 50);
  }, [endpoints, onNotice, onSaveEndpoints, startWorker]);

  const guardActive = Boolean(watchdog?.enabled && watchdog?.auto_pause);
  const guardPercent = Math.round(watchdog?.cpu_usage_pct ?? hardware?.cpu_usage_pct ?? 0);

  const crewStatus = useMemo(() => {
    if (!endpoints.length) {
      return { tone: "off", text: "No workers configured" } as const;
    }
    if (earningRows.length > 0) {
      return {
        tone: "live",
        text:
          earningRows.length === endpoints.length
            ? "Crew is earning"
            : `Earning with ${earningRows.length} of ${endpoints.length} workers`,
      } as const;
    }
    if (rows.some((row) => row.phase === "syncing")) {
      return { tone: "sync", text: "Crew is warming up" } as const;
    }
    if (rows.some((row) => row.phase === "paused")) {
      return { tone: "paused", text: "Crew is paused" } as const;
    }
    return { tone: "off", text: "Crew is off" } as const;
  }, [endpoints.length, earningRows, rows]);

  const walletNotice =
    balanceStatus === "succeeded"
      ? `wallet ${balance.total}`
      : cacheForAddress
        ? `wallet ${cacheForAddress.display.total} (last known)`
        : balanceStatus === "loading"
          ? "wallet syncing…"
          : "no balance yet";

  return (
    <div className="view workers-view">
      <div className="view-header">
        <div>
          <div className="view-title">Your mining crew</div>
          <div className="view-caption">
            {online ? "Network online" : "Network offline"} · {activeCount} of {endpoints.length}{" "}
            worker{endpoints.length === 1 ? "" : "s"} powered up
            {lightMode ? " · low-resource mode" : ""}
          </div>
        </div>
        <div className="chip-row">
          <span className={online ? "badge badge-ok" : "badge badge-danger"}>
            <span className={online ? "live-dot" : "live-dot live-dot-error"} />
            {online ? "Online" : "Offline"}
          </span>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onRefreshHardware}>
            Scan hardware
          </button>
        </div>
      </div>

      <section className={`workers-hero workers-hero-${crewStatus.tone}`}>
        <div className="workers-hero-copy">
          <div className="crew-status">
            <span className="crew-status-dot" aria-hidden="true" />
            <span>{crewStatus.text}</span>
          </div>
          <div className={`workers-hero-amount${crewStatus.tone === "live" ? "" : " is-quiet"}`}>
            {crewStatus.tone === "live"
              ? formatQnto(sessionRewards)
              : crewStatus.tone === "sync"
                ? "Warming up…"
                : "Crew is off"}
          </div>
          <div className="workers-hero-sub">
            {crewStatus.tone === "live"
              ? `${earningRows.length} worker${earningRows.length === 1 ? "" : "s"} earning right now · ${walletNotice}`
              : crewStatus.tone === "sync"
                ? `Syncing blocks — earning resumes automatically · ${walletNotice}`
                : crewStatus.tone === "paused"
                  ? `The resource guard paused a worker · ${walletNotice}`
                  : `Power up the crew to start earning · ${walletNotice}`}
          </div>
        </div>
        <div className="workers-hero-side">
          <div className="workers-hero-meter" aria-hidden="true">
            {rows.map((row) => (
              <span
                key={`${row.endpoint.region}-${row.index}`}
                className={`meter-cell meter-${row.phase}`}
              />
            ))}
          </div>
          <div className="chip-row chip-row-end">
            <button type="button" className="btn btn-primary" onClick={() => void powerUp()} disabled={busy !== null}>
              {busy === "crew" ? <span className="spinner" /> : <PowerGlyph />}
              {openSlots === 0 ? "Crew is at full power" : `Power up ${openSlots}`}
            </button>
            <button type="button" className="btn btn-secondary" onClick={() => onNavigate("receive")}>
              Receive
            </button>
            <button type="button" className="btn btn-ghost" onClick={() => onNavigate("mining")}>
              Withdraw rewards
            </button>
          </div>
        </div>
      </section>

      {watchdog?.paused_worker ? (
        <div className="alert alert-warning worker-alert" role="status">
          <div>
            <div className="alert-title">{watchdog.message || "Worker 3 paused to protect your PC."}</div>
            <div className="alert-body">
              The resource guard paused {watchdog.paused_worker} after sustained CPU load. Your
              other workers keep earning.
            </div>
          </div>
          <button type="button" className="btn btn-secondary btn-sm" onClick={() => void resumeWorker3()}>
            Bring Worker 3 back
          </button>
        </div>
      ) : null}

      {error ? (
        <div className="alert alert-error worker-alert" role="alert">
          <div>
            <div className="alert-title">Worker action failed</div>
            <div className="alert-body">{error}</div>
          </div>
          <button type="button" className="btn btn-ghost btn-sm" onClick={() => setError(null)}>
            Dismiss
          </button>
        </div>
      ) : null}

      {hardwareError ? (
        <div className="alert alert-error worker-alert" role="alert">
          <div>
            <div className="alert-title">Hardware scan failed</div>
            <div className="alert-body">{hardwareError}</div>
          </div>
        </div>
      ) : null}

      <section className="card hardware-card">
        <div className="hardware-line">
          <div>
            <strong className="hardware-line-title">
              {hardware
                ? `This machine fits ${recommended} worker${recommended === 1 ? "" : "s"}${lightMode ? " · ~2 GB profile" : ""}`
                : "Scanning your hardware…"}
            </strong>
            <span className="hardware-line-text">
              {hardware
                ? `${formatRam(hardware.total_ram_bytes)} RAM · ${hardware.cpu_cores} cores · ${guardActive ? `${guardPercent}% guard` : "guard off"}${hardware.cpu_limited ? " · CPU safety cap" : ""} — the guard pauses Worker 3 if the CPU stays hot.`
                : "We check RAM and CPU once, then tune the crew automatically. No ports, no flags."}
            </span>
          </div>
          <div className="hardware-actions">
            <label className="mining-check auto-resume-check">
              <input
                type="checkbox"
                checked={autoResume}
                onChange={(e) => onAutoResume(e.currentTarget.checked)}
              />
              <span>
                <strong>Resume crew on launch</strong>
                <small>Powers up workers left running when the wallet last closed.</small>
              </span>
            </label>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={() => onNavigate("settings")}
            >
              Resource settings
            </button>
          </div>
        </div>
      </section>

      <div className="worker-grid">
        {rows.map(({ endpoint, index, snapshot, phase, local }) => {
          const status = snapshot.status;
          const isBusy = busy === endpoint.apiAddr;
          const isArmed = armed === endpoint.apiAddr;
          const canControl = Boolean(local);
          return (
            <article
              key={`${endpoint.region}-${endpoint.apiAddr}-${index}`}
              className={`worker-card ${workerTone(phase)}`}
            >
              <header className="worker-card-head">
                <div className="worker-card-title">
                  <div className="worker-orb">
                    <PowerGlyph />
                  </div>
                  <div>
                    <div className="worker-name">Worker {index + 1}</div>
                    <div className="worker-region">
                      {endpoint.region || `NODE ${index + 1}`}
                      {local ? " · local" : " · remote"}
                    </div>
                  </div>
                </div>
                <span className={`worker-dot worker-dot-${phase}`} aria-label={phaseLabel(phase)} />
              </header>

              <div className="worker-state-row">
                <span className={`worker-state worker-state-${phase}`}>{phaseLabel(phase)}</span>
                <span className="worker-state-detail">
                  {phase === "offline"
                    ? "Power up to start earning"
                    : phase === "paused"
                      ? "Mining is disabled"
                      : status?.last_block_age_secs != null
                        ? `Block ${status.blocks_mined.toLocaleString()} · ${status.last_block_age_secs}s ago`
                        : "Warming up the pipeline"}
                </span>
              </div>

              <div className="worker-main">
                <span className="worker-earnings-label">Earned this session</span>
                <strong className="worker-earnings-amount">
                  {status ? formatQnto(status.rewards_mined_base_units) : "—"}
                </strong>
                <div className="worker-meta">
                  {status?.last_block_age_secs != null
                    ? `last block ${status.last_block_age_secs}s ago · uptime ${formatUptime(status.uptime_secs)}`
                    : status
                      ? `uptime ${formatUptime(status.uptime_secs)}`
                      : "awaiting the first block"}
                </div>
              </div>

              {developerMode ? (
                <div className="worker-dev">
                  <div>
                    <span>API</span>
                    <code>{endpoint.apiAddr || "unset"}</code>
                  </div>
                  <div>
                    <span>RPC</span>
                    <code>{endpoint.rpcAddr || "unset"}</code>
                  </div>
                  <div>
                    <span>Threads</span>
                    <code>{status ? status.workers : "—"}</code>
                  </div>
                  <div>
                    <span>Validator</span>
                    <code>{status ? shortAddress(status.validator_id, 8, 6) : "—"}</code>
                  </div>
                </div>
              ) : null}

              <div className="worker-actions">
                {canControl ? (
                  phase === "offline" ? (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      onClick={() => void startWorker(endpoint)}
                      disabled={isBusy}
                    >
                      {isBusy ? <span className="spinner" /> : <PowerGlyph />}
                      {isBusy ? "Starting…" : "Power up"}
                    </button>
                  ) : (
                    <button
                      type="button"
                      className={`btn btn-sm ${isArmed ? "btn-danger" : "btn-secondary"}`}
                      onClick={() => {
                        if (!isArmed) {
                          setArmed(endpoint.apiAddr);
                          window.setTimeout(
                            () => setArmed((prev) => (prev === endpoint.apiAddr ? null : prev)),
                            4_000,
                          );
                          return;
                        }
                        void stopWorker(endpoint);
                      }}
                      disabled={isBusy}
                    >
                      {isBusy ? <span className="spinner" /> : null}
                      {isBusy ? "Pausing…" : isArmed ? "Confirm pause" : "Pause"}
                    </button>
                  )
                ) : (
                  <span className="hint">Remote worker</span>
                )}
                {developerMode ? (
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => onNavigate("mining")}
                  >
                    Details
                  </button>
                ) : null}
              </div>
            </article>
          );
        })}

        {availableSlots > 0 ? (
          <button type="button" className="worker-card worker-card-add" onClick={addWorker}>
            <span className="worker-add-orb">+</span>
            <span className="worker-add-title">Add Worker {endpoints.length + 1}</span>
            <span className="worker-add-copy">
              Your hardware has headroom. We will tune it for you.
            </span>
          </button>
        ) : null}
      </div>

      <section className="card worker-guard-card">
        <div>
          <div className="card-title">Resource guard</div>
          <div className="hint">
            {watchdog?.enabled
              ? `Watching CPU every ${watchdog.sample_secs}s. ${
                  watchdog.auto_pause
                    ? `If CPU stays above ${Math.round(watchdog.threshold_pct)}% for ${Math.round(
                        watchdog.window_secs / 60,
                      )} minutes, Worker 3 pauses automatically.`
                    : "Auto-pause is off. You will still see a warning."
                }`
              : "The resource guard is off. Workers may compete with your other apps."}
          </div>
        </div>
        <div className="worker-guard-meter">
          <span
            className={guardActive ? "worker-guard-bar" : "worker-guard-bar is-off"}
            style={{
              width: `${Math.max(4, Math.min(100, (watchdog?.cpu_usage_pct ?? 0) / 1.2))}%`,
            }}
          />
          <span className="worker-guard-value">{guardPercent}% CPU</span>
        </div>
        <div className="chip-row">
          <button type="button" className="btn btn-ghost btn-sm" onClick={onRefreshWatchdog}>
            Refresh guard
          </button>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={() => onNavigate("settings")}
          >
            Tune guard
          </button>
        </div>
      </section>
    </div>
  );
}
