export type NodePreset = {
  key: string;
  label: string;
  rpcAddr: string;
  apiAddr: string;
};

export const NODE_PRESETS: NodePreset[] = [
  { key: "fleet-a", label: "Fleet · node A", rpcAddr: "127.0.0.1:51051", apiAddr: "127.0.0.1:8181" },
  { key: "fleet-b", label: "Fleet · node B", rpcAddr: "127.0.0.1:51052", apiAddr: "127.0.0.1:8183" },
  { key: "fleet-c", label: "Fleet · node C", rpcAddr: "127.0.0.1:51053", apiAddr: "127.0.0.1:8185" },
  { key: "local", label: "Local devnet", rpcAddr: "127.0.0.1:50051", apiAddr: "127.0.0.1:8081" },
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

export const DEFAULT_MINING_ENDPOINTS: MiningEndpoint[] = [
  { region: "US", apiAddr: "127.0.0.1:8181", rpcAddr: "127.0.0.1:51051" },
  { region: "EU", apiAddr: "127.0.0.1:8183", rpcAddr: "127.0.0.1:51052" },
  { region: "ASIA", apiAddr: "127.0.0.1:8185", rpcAddr: "127.0.0.1:51053" },
];

const MINING_ENDPOINTS_KEY = "qanto.mining-endpoints";

function sanitizeEndpoint(entry: Partial<MiningEndpoint>, fallbackRegion: string): MiningEndpoint {
  return {
    region: (entry.region ?? fallbackRegion).trim().toUpperCase().slice(0, 8) || fallbackRegion,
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
