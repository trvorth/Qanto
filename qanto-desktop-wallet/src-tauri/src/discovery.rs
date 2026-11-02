use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::Manager;

const DEFAULT_REMOTE_LIST_URL: &str = "";
const HARDCODED_COMMUNITY_PEERS: &[&str] = &[];
const MAX_PEERS: usize = 64;
const MAX_REMOTE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct PeerSourceReport {
    pub source: String,
    pub ok: bool,
    pub count: usize,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveryResult {
    pub peers: Vec<String>,
    pub source: String,
    pub sources: Vec<PeerSourceReport>,
    pub cache_path: String,
    pub updated_at: u64,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct PeerCache {
    saved_at: u64,
    peers: Vec<String>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn data_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    if let Ok(override_dir) = std::env::var("QANTO_APP_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    app.path()
        .app_data_dir()
        .map_err(|e| format!("failed to resolve app data dir: {e}"))
}

fn cache_path<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    let mut path = data_dir(app)?;
    path.push("qanto");
    path.push("known_peers.json");
    Ok(path)
}

fn valid_multiaddr(peer: &str) -> bool {
    let peer = peer.trim();
    let lower = peer.to_ascii_lowercase();
    peer.starts_with('/')
        && peer.len() <= 512
        && peer.contains("/p2p/")
        && (lower.starts_with("/ip4/")
            || lower.starts_with("/ip6/")
            || lower.starts_with("/dns/")
            || lower.starts_with("/dns4/")
            || lower.starts_with("/dns6/"))
}

fn sanitize_peers<I, S>(peers: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for peer in peers {
        let trimmed = peer.as_ref().trim();
        if !valid_multiaddr(trimmed) {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
        if out.len() >= MAX_PEERS {
            break;
        }
    }
    out
}

fn extract_peers(body: &str) -> Vec<String> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let mut raw: Vec<String> = Vec::new();
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    if let Some(peer) = item.as_str() {
                        raw.push(peer.to_string());
                    } else if let Some(peer) = item
                        .get("multiaddr")
                        .or_else(|| item.get("peer"))
                        .or_else(|| item.get("address"))
                        .and_then(|v| v.as_str())
                    {
                        raw.push(peer.to_string());
                    }
                }
            }
            serde_json::Value::Object(map) => {
                for key in ["peers", "bootnodes", "nodes"] {
                    if let Some(items) = map.get(key).and_then(|v| v.as_array()) {
                        for item in items {
                            if let Some(peer) = item.as_str() {
                                raw.push(peer.to_string());
                            } else if let Some(peer) = item
                                .get("multiaddr")
                                .or_else(|| item.get("peer"))
                                .or_else(|| item.get("address"))
                                .and_then(|v| v.as_str())
                            {
                                raw.push(peer.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let cleaned = sanitize_peers(raw);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    sanitize_peers(body.lines().map(str::trim))
}

fn read_cache(path: &PathBuf) -> Option<PeerCache> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: PeerCache = serde_json::from_str(&raw).ok()?;
    let peers = sanitize_peers(parsed.peers);
    if peers.is_empty() {
        None
    } else {
        Some(PeerCache {
            saved_at: parsed.saved_at,
            peers,
        })
    }
}

fn write_cache(path: &PathBuf, peers: &[String]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let cache = PeerCache {
        saved_at: now_unix(),
        peers: peers.to_vec(),
    };
    let json = serde_json::to_string_pretty(&cache)
        .map_err(|e| format!("cannot serialize peer cache: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn env_peers(name: &str) -> Vec<String> {
    std::env::var(name)
        .ok()
        .map(|raw| sanitize_peers(raw.split(',')))
        .unwrap_or_default()
}

fn hardcoded_peers() -> Vec<String> {
    let mut peers = sanitize_peers(HARDCODED_COMMUNITY_PEERS.iter().copied());
    peers.extend(env_peers("QANTO_COMMUNITY_PEERS"));
    sanitize_peers(peers)
}

fn main_bootnode() -> Vec<String> {
    env_peers("QANTO_MAIN_BOOTNODE")
}

async fn fetch_remote(url: &str) -> Result<Vec<String>, String> {
    if url.trim().is_empty() {
        return Err("no remote peer-list URL configured".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("qanto-mining-client/0.1")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("remote list request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("remote list returned HTTP {}", response.status()));
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| format!("remote list body failed: {e}"))?;
    if body.len() > MAX_REMOTE_BYTES {
        return Err("remote list is larger than 256 KB; ignoring it".to_string());
    }
    let text = String::from_utf8_lossy(&body);
    let peers = extract_peers(&text);
    if peers.is_empty() {
        Err("remote list contains no valid multiaddrs".to_string())
    } else {
        Ok(peers)
    }
}

pub async fn find_peers<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    force_remote: bool,
    remote_url: Option<String>,
) -> DiscoveryResult {
    let path = cache_path(app).unwrap_or_else(|_| PathBuf::from("known_peers.json"));
    let path_label = path.display().to_string();
    let mut sources = Vec::new();

    if !force_remote {
        if let Some(cache) = read_cache(&path) {
            sources.push(PeerSourceReport {
                source: "cache".to_string(),
                ok: true,
                count: cache.peers.len(),
                detail: format!("{} peers cached at {}", cache.peers.len(), cache.saved_at),
            });
            return DiscoveryResult {
                peers: cache.peers.clone(),
                source: "cache".to_string(),
                sources,
                cache_path: path_label,
                updated_at: cache.saved_at,
                message: "Using peers discovered in a previous session.".to_string(),
            };
        }
        sources.push(PeerSourceReport {
            source: "cache".to_string(),
            ok: false,
            count: 0,
            detail: "no valid cached peers".to_string(),
        });
    }

    let url = remote_url
        .filter(|u| !u.trim().is_empty())
        .or_else(|| {
            let configured = DEFAULT_REMOTE_LIST_URL.trim();
            if configured.is_empty() {
                None
            } else {
                Some(configured.to_string())
            }
        });
    match fetch_remote(url.as_deref().unwrap_or("")).await {
        Ok(peers) => {
            let _ = write_cache(&path, &peers);
            sources.push(PeerSourceReport {
                source: "remote".to_string(),
                ok: true,
                count: peers.len(),
                detail: url.unwrap_or_default(),
            });
            return DiscoveryResult {
                peers: peers.clone(),
                source: "remote".to_string(),
                sources,
                cache_path: path_label,
                updated_at: now_unix(),
                message: "Fetched the community peer list and cached it.".to_string(),
            };
        }
        Err(err) => sources.push(PeerSourceReport {
            source: "remote".to_string(),
            ok: false,
            count: 0,
            detail: err,
        }),
    }

    let community = hardcoded_peers();
    if !community.is_empty() {
        let _ = write_cache(&path, &community);
        sources.push(PeerSourceReport {
            source: "community".to_string(),
            ok: true,
            count: community.len(),
            detail: "built-in community seeds".to_string(),
        });
        return DiscoveryResult {
            peers: community.clone(),
            source: "community".to_string(),
            sources,
            cache_path: path_label,
            updated_at: now_unix(),
            message: "Using built-in community seed nodes.".to_string(),
        };
    }
    sources.push(PeerSourceReport {
        source: "community".to_string(),
        ok: false,
        count: 0,
        detail: "no community seeds configured".to_string(),
    });

    let bootnode = main_bootnode();
    if !bootnode.is_empty() {
        let _ = write_cache(&path, &bootnode);
        sources.push(PeerSourceReport {
            source: "bootnode".to_string(),
            ok: true,
            count: bootnode.len(),
            detail: "last-resort central bootnode".to_string(),
        });
        return DiscoveryResult {
            peers: bootnode.clone(),
            source: "bootnode".to_string(),
            sources,
            cache_path: path_label,
            updated_at: now_unix(),
            message: "Falling back to the main bootnode.".to_string(),
        };
    }
    sources.push(PeerSourceReport {
        source: "bootnode".to_string(),
        ok: false,
        count: 0,
        detail: "no main bootnode configured".to_string(),
    });

    DiscoveryResult {
        peers: Vec::new(),
        source: "none".to_string(),
        sources,
        cache_path: path_label,
        updated_at: now_unix(),
        message: "No peers found. Configure a community list URL or seed nodes.".to_string(),
    }
}

#[tauri::command]
pub async fn discover_peers<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: tauri::Window<R>,
    force_remote: Option<bool>,
    remote_url: Option<String>,
) -> Result<DiscoveryResult, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    Ok(find_peers(&app, force_remote.unwrap_or(false), remote_url).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "/ip4/203.0.113.5/tcp/30303/ws/p2p/12D3KooWAbCdEfGhIjKlMnOpQrStUvWxYz1234567890";

    #[test]
    fn sanitize_keeps_only_multiaddrs() {
        let peers = sanitize_peers(vec![
            VALID.to_string(),
            "http://example.com".to_string(),
            format!("{VALID} "),
            VALID.to_string(),
        ]);
        assert_eq!(peers, vec![VALID.to_string()]);
    }

    #[test]
    fn extracts_arrays_objects_and_lines() {
        let array = format!("[\"{VALID}\"]");
        assert_eq!(extract_peers(&array), vec![VALID.to_string()]);
        let object = format!("{{\"peers\":[\"{VALID}\"],\"other\":[]}}");
        assert_eq!(extract_peers(&object), vec![VALID.to_string()]);
        let object_nodes = format!("{{\"nodes\":[{{\"multiaddr\":\"{VALID}\"}}]}}");
        assert_eq!(extract_peers(&object_nodes), vec![VALID.to_string()]);
        let lines = format!("not-a-peer\n{VALID}\n");
        assert_eq!(extract_peers(&lines), vec![VALID.to_string()]);
    }

    #[test]
    fn empty_or_invalid_list_is_empty() {
        assert!(extract_peers("[]").is_empty());
        assert!(extract_peers("hello").is_empty());
        assert!(extract_peers("{\"peers\":[]}").is_empty());
    }
}
