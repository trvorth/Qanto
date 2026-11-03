export type NodePreset = {
  key: string;
  label: string;
  rpcAddr: string;
  apiAddr: string;
};

/**
 * The local testnet topology, as booted by `Scripts/run_local_testnet.sh`
 * (state under `.testnet/`):
 *
 *   bootnode    API 18081 · gRPC 15051   (P2P bootstrap)
 *   validator1  API 18082 · gRPC 15052   (the node that mines)
 *   rpcnode     API 8081  · gRPC 50051   (public RPC — the wallet's node)
 *
 * The rpcnode is listed first so a fresh install (and the backend defaults,
 * QANTO_RPC_ADDR=127.0.0.1:50051 / QANTO_API_ADDR=127.0.0.1:8081) point at the
 * node that serves the wallet's balance/transfer RPC.
 */
export const NODE_PRESETS: NodePreset[] = [
  { key: "rpcnode", label: "Local · rpc", rpcAddr: "127.0.0.1:50051", apiAddr: "127.0.0.1:8081" },
  {
    key: "validator1",
    label: "Local · validator",
    rpcAddr: "127.0.0.1:15052",
    apiAddr: "127.0.0.1:18082",
  },
  {
    key: "bootnode",
    label: "Local · bootnode",
    rpcAddr: "127.0.0.1:15051",
    apiAddr: "127.0.0.1:18081",
  },
];

const LS_KEY = "qanto.selected-node";

export function loadSelectedNode(presets: NodePreset[] = NODE_PRESETS): NodePreset {
  try {
    const raw = window.localStorage.getItem(LS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<NodePreset>;
      const match = presets.find((p) => p.key === parsed.key);
      if (match) return match;
    }
  } catch {
    // fall through to default
  }
  return presets[0] ?? NODE_PRESETS[0];
}

export function saveSelectedNode(node: NodePreset): void {
  try {
    window.localStorage.setItem(LS_KEY, JSON.stringify({ key: node.key }));
  } catch {
    // persistence is best-effort
  }
}

/**
 * Ordered endpoints surfaced in the Miner view. ONE reachable node is enough;
 * extra rows are optional failover. The wallet prefers the first reachable
 * entry and follows it, but never overrides a healthy manual selection.
 */
export type MiningEndpoint = {
  region: string;
  apiAddr: string;
  rpcAddr: string;
};

/** The three local testnet nodes, in the same order as {@link NODE_PRESETS}. */
export const DEFAULT_MINING_ENDPOINTS: MiningEndpoint[] = [
  { region: "RPC", apiAddr: "127.0.0.1:8081", rpcAddr: "127.0.0.1:50051" },
  { region: "VALIDATOR", apiAddr: "127.0.0.1:18082", rpcAddr: "127.0.0.1:15052" },
  { region: "BOOTNODE", apiAddr: "127.0.0.1:18081", rpcAddr: "127.0.0.1:15051" },
];

const MINING_ENDPOINTS_KEY = "qanto.mining-endpoints";

function sanitizeEndpoint(entry: Partial<MiningEndpoint>, fallbackRegion: string): MiningEndpoint {
  return {
    region: (entry.region ?? fallbackRegion).trim().toUpperCase().slice(0, 12) || fallbackRegion,
    apiAddr: (entry.apiAddr ?? "").trim().replace(/^https?:\/\//i, ""),
    rpcAddr: (entry.rpcAddr ?? "").trim().replace(/^https?:\/\//i, ""),
  };
}

export function loadMiningEndpoints(): MiningEndpoint[] {
  try {
    const raw = window.localStorage.getItem(MINING_ENDPOINTS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<MiningEndpoint>[];
      if (Array.isArray(parsed) && parsed.length >= 1 && parsed.length <= 3) {
        const cleaned = parsed
          .map((entry, index) =>
            sanitizeEndpoint(entry, DEFAULT_MINING_ENDPOINTS[index]?.region ?? `NODE ${index + 1}`),
          )
          .filter((entry) => entry.apiAddr.length > 0);
        if (cleaned.length > 0) return cleaned;
      }
    }
  } catch {
    // fall through to defaults
  }
  return DEFAULT_MINING_ENDPOINTS.map((entry) => ({ ...entry }));
}

export function saveMiningEndpoints(endpoints: MiningEndpoint[]): void {
  try {
    window.localStorage.setItem(MINING_ENDPOINTS_KEY, JSON.stringify(endpoints));
  } catch {
    // persistence is best-effort
  }
}
