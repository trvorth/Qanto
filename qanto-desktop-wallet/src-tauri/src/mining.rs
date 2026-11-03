use serde::{Deserialize, Serialize};

use crate::tx::{api_addr, http_get};

/// `GET /mining` — this node's live producer-pipeline phase. Counters are
/// per-process on the node (reset on restart); `phase` is derived node-side
/// (disabled | adaptive | sync-gated | producing | pending | stalled).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningStatusResponse {
    pub validator_id: String,
    #[serde(default)]
    pub producer_type: String,
    pub mining_enabled: bool,
    #[serde(default)]
    pub adaptive: bool,
    pub phase: String,
    pub workers: u64,
    pub candidates_created: u64,
    pub blocks_mined: u64,
    #[serde(default)]
    pub last_block_unix: Option<u64>,
    #[serde(default)]
    pub last_block_age_secs: Option<u64>,
    pub sync_backlog: u64,
    pub process_start_unix: u64,
    pub uptime_secs: u64,
    pub block_interval_ms: u64,
    #[serde(default)]
    pub now_unix: u64,
    /// Coinbase reward destination: the node's validator account (derived
    /// from its ML-DSA public key). May differ from this desktop wallet.
    #[serde(default)]
    pub reward_address: String,
    /// Reward of the last mined block and cumulative rewards of this node
    /// process, both in base units (decimal strings).
    #[serde(default)]
    pub last_reward_base_units: String,
    #[serde(default)]
    pub rewards_mined_base_units: String,
    /// QCP-015 treasury split state at the node's current height.
    #[serde(default)]
    pub treasury_active: bool,
    #[serde(default)]
    pub treasury_activation_height: u64,
    #[serde(default)]
    pub treasury_percent: u64,
}

/// One recent block as returned by `GET /blocks?full=true`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MinedBlockEntry {
    pub id: String,
    pub height: u64,
    pub timestamp: u64,
    pub validator: String,
    pub miner: String,
    #[serde(default)]
    pub difficulty: u64,
    pub tx_count: u64,
    pub reward: String,
}

#[derive(Debug, Deserialize)]
struct BlocksResponse {
    blocks: Vec<MinedBlockEntry>,
}

/// Shell-level view of a node's `GET /stats`: reachability plus the handful of
/// fields the topbar and Network view need. Never fails — an unreachable node
/// is reported as `reachable: false` with the transport error attached.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeSnapshot {
    pub reachable: bool,
    pub latest_block_height: u64,
    pub peer_count: u64,
    pub uptime_secs: u64,
    pub version: String,
    pub blocks_last_minute: u64,
    #[serde(default)]
    pub error: Option<String>,
}

fn stats_u64(stats: &serde_json::Value, key: &str) -> u64 {
    stats.get(key).and_then(|v| v.as_u64()).unwrap_or(0)
}

fn snapshot_from_stats(stats: &serde_json::Value) -> NodeSnapshot {
    NodeSnapshot {
        reachable: true,
        latest_block_height: stats_u64(stats, "latest_block_height"),
        peer_count: stats_u64(stats, "peer_count"),
        uptime_secs: stats_u64(stats, "uptime"),
        version: stats
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        blocks_last_minute: stats_u64(stats, "blocks_last_minute"),
        error: None,
    }
}

pub fn get_node_snapshot_impl(api_addr_override: Option<String>) -> NodeSnapshot {
    let addr = api_addr_override.unwrap_or_else(api_addr);
    match http_get("/stats", &addr).and_then(|body| {
        serde_json::from_str::<serde_json::Value>(&body)
            .map_err(|e| format!("failed to parse /stats response: {e}"))
    }) {
        Ok(stats) => snapshot_from_stats(&stats),
        Err(err) => NodeSnapshot {
            reachable: false,
            latest_block_height: 0,
            peer_count: 0,
            uptime_secs: 0,
            version: String::new(),
            blocks_last_minute: 0,
            error: Some(err),
        },
    }
}

pub fn get_mining_status_impl() -> Result<MiningStatusResponse, String> {
    get_mining_status_at(&api_addr())
}

/// Same as `get_mining_status_impl` but against an explicit `host:port` —
/// used by the Monitor views to poll every fleet node, not just the selected
/// one.
pub fn get_mining_status_at(addr: &str) -> Result<MiningStatusResponse, String> {
    let body = http_get("/mining", addr)?;
    serde_json::from_str(&body).map_err(|e| format!("failed to parse /mining response: {e}"))
}

/// Raw `GET /stats` document (72 fields on the node) for the Pipeline view's
/// "raw" inspector. Returned as-is so the UI stays honest about what the node
/// actually exposes.
pub fn get_raw_stats_impl(api_addr_override: Option<String>) -> Result<serde_json::Value, String> {
    let addr = api_addr_override.unwrap_or_else(api_addr);
    let body = http_get("/stats", &addr)?;
    serde_json::from_str(&body).map_err(|e| format!("failed to parse /stats response: {e}"))
}

/// `GET /explorer/stats` — real DAG-derived explorer telemetry (difficulty,
/// transfer windows, inclusion latency, live feed, producers). Kept as JSON so
/// the UI renders exactly what the node computes instead of duplicating
/// aggregation rules client-side.
pub fn get_explorer_stats_impl(
    api_addr_override: Option<String>,
) -> Result<serde_json::Value, String> {
    let addr = api_addr_override.unwrap_or_else(api_addr);
    let body = http_get("/explorer/stats", &addr)?;
    serde_json::from_str(&body)
        .map_err(|e| format!("failed to parse /explorer/stats response: {e}"))
}

pub fn get_recent_blocks_impl(limit: u32) -> Result<Vec<MinedBlockEntry>, String> {
    let limit = limit.clamp(1, 100);
    let addr = api_addr();
    let body = http_get(&format!("/blocks?limit={limit}&full=true"), &addr)?;
    let parsed: BlocksResponse = serde_json::from_str(&body)
        .map_err(|e| format!("failed to parse /blocks response: {e}"))?;
    Ok(parsed.blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mining_status_response_parses_node_payload() {
        let payload = r#"{
            "validator_id": "aabbccdd",
            "producer_type": "decoupled",
            "mining_enabled": true,
            "adaptive": false,
            "phase": "producing",
            "workers": 4,
            "candidates_created": 2148,
            "blocks_mined": 2147,
            "last_block_unix": 1770000000,
            "last_block_age_secs": 2,
            "sync_backlog": 0,
            "process_start_unix": 1769999000,
            "uptime_secs": 1002,
            "block_interval_ms": 1000,
            "now_unix": 1770000002
        }"#;
        let parsed: MiningStatusResponse = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed.phase, "producing");
        assert_eq!(parsed.blocks_mined, 2147);
        assert_eq!(parsed.last_block_age_secs, Some(2));
    }

    #[test]
    fn mining_status_tolerates_null_last_block() {
        let payload = r#"{
            "validator_id": "aabbccdd",
            "producer_type": "decoupled",
            "mining_enabled": true,
            "adaptive": false,
            "phase": "pending",
            "workers": 4,
            "candidates_created": 3,
            "blocks_mined": 0,
            "last_block_unix": null,
            "last_block_age_secs": null,
            "sync_backlog": 0,
            "process_start_unix": 1769999000,
            "uptime_secs": 3,
            "block_interval_ms": 1000,
            "now_unix": 1769999003
        }"#;
        let parsed: MiningStatusResponse = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed.blocks_mined, 0);
        assert!(parsed.last_block_unix.is_none());
    }

    #[test]
    fn blocks_response_parses_full_payload() {
        let payload = r#"{
            "blocks": [
                {
                    "id": "d34db33f",
                    "chain_id": "qanto-testnet",
                    "height": 2148,
                    "timestamp": 1770000000,
                    "validator": "aa",
                    "miner": "aa",
                    "difficulty": 1,
                    "nonce": 7,
                    "tx_count": 0,
                    "reward": "1000000",
                    "merkle_root": "ff",
                    "parents": [],
                    "epoch": 0
                }
            ],
            "total": 1,
            "limit": 20,
            "offset": 0
        }"#;
        let parsed: BlocksResponse = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed.blocks.len(), 1);
        assert_eq!(parsed.blocks[0].height, 2148);
        assert_eq!(parsed.blocks[0].tx_count, 0);
    }

    #[test]
    fn node_snapshot_extracts_topbar_fields() {
        let payload = serde_json::json!({
            "latest_block_height": 9701,
            "peer_count": 2,
            "uptime": 1234,
            "version": "0.1.0",
            "blocks_last_minute": 59,
            "unrelated": true
        });
        let snap = snapshot_from_stats(&payload);
        assert!(snap.reachable);
        assert!(snap.error.is_none());
        assert_eq!(snap.latest_block_height, 9701);
        assert_eq!(snap.peer_count, 2);
        assert_eq!(snap.uptime_secs, 1234);
        assert_eq!(snap.version, "0.1.0");
        assert_eq!(snap.blocks_last_minute, 59);
    }

    #[test]
    fn node_snapshot_tolerates_missing_and_null_fields() {
        let payload = serde_json::json!({ "latest_block_height": null });
        let snap = snapshot_from_stats(&payload);
        assert!(snap.reachable);
        assert_eq!(snap.latest_block_height, 0);
        assert_eq!(snap.version, "");
        assert_eq!(snap.peer_count, 0);
    }

    /// Live local-testnet check: the wallet's Miner-tab commands against a
    /// running node, plus the topology invariant that the VALIDATOR mines while
    /// the rpc/boot nodes do not.
    ///
    /// Run with:
    ///   QANTO_API_ADDR=127.0.0.1:8081 cargo test -p qanto-desktop-wallet \
    ///     mining_live_status_and_blocks -- --ignored --nocapture
    #[test]
    #[ignore = "requires a running local QANTO testnet"]
    fn mining_live_status_and_blocks() {
        let status = get_mining_status_impl().expect("/mining must be reachable");
        println!(
            "phase={} mined={} candidates={} backlog={} workers={}",
            status.phase,
            status.blocks_mined,
            status.candidates_created,
            status.sync_backlog,
            status.workers
        );
        assert!(!status.validator_id.is_empty(), "validator id present");
        // The connected node may legitimately be a non-mining rpc/boot node, so
        // only require a well-formed state — the mining invariant is asserted
        // against the validator below.
        assert!(
            matches!(
                status.phase.as_str(),
                "producing" | "syncing" | "sync-gated" | "pending" | "stalled" | "disabled"
            ),
            "unexpected phase: {}",
            status.phase
        );

        let blocks = get_recent_blocks_impl(5).expect("/blocks must be reachable");
        assert!(!blocks.is_empty(), "chain produces blocks");
        for pair in blocks.windows(2) {
            assert!(
                pair[0].timestamp >= pair[1].timestamp,
                "blocks must arrive newest-first"
            );
        }
        println!(
            "recent: {}",
            blocks
                .iter()
                .map(|b| format!("#{} ({} tx)", b.height, b.tx_count))
                .collect::<Vec<_>>()
                .join(", ")
        );

        // Topology invariant: validator1 (API 18082) is the node that mines.
        let validator =
            get_mining_status_at("127.0.0.1:18082").expect("validator /mining must be reachable");
        assert!(validator.mining_enabled, "validator1 mines");
        assert_eq!(validator.phase, "producing", "validator1 is producing");
    }
}
