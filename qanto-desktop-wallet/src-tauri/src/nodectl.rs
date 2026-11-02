//! Safe per-node lifecycle controls.
//!
//! The desktop wallet can stop or start the local testnet fleet one node at a
//! time. Both operations are deliberately narrow:
//!
//! * stop only accepts a loopback `host:port`, resolves the listening PID with
//!   `lsof`, and refuses to signal a process whose command line does not
//!   contain `qanto-node`;
//! * start only accepts the three fleet node names and launches the fixed
//!   fleet binary from its fixed working directory.
//!
//! Stop uses SIGINT, which is the node's graceful-shutdown path. SIGTERM is
//! not handled by the node and can leave state half-written, so it is never
//! used here.

use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Serialize;

const HMAC_DEFAULT: &str = "0000000000000000000000000000000000000000000000000000000000000001";

/// Canonical node name → API port. Kept fixed so the UI cannot pass an
/// arbitrary directory to the launcher.
const FLEET_NODES: &[(&str, u16)] = &[("nodeA", 8181), ("nodeB", 8183), ("nodeC", 8185)];

#[derive(Debug, Clone, Serialize)]
pub struct LocalNodeAction {
    pub node: String,
    pub api_port: u16,
    pub pids: Vec<u32>,
    pub stopped: bool,
    pub message: String,
}

fn fleet_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FLEET_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".hermes").join("testnet-fleet")
}

fn normalize_node(node: &str) -> Result<&'static str, String> {
    match node.trim().to_ascii_lowercase().as_str() {
        "nodea" | "fleet-a" | "a" => Ok("nodeA"),
        "nodeb" | "fleet-b" | "b" => Ok("nodeB"),
        "nodec" | "fleet-c" | "c" => Ok("nodeC"),
        other => Err(format!(
            "unknown local node {other:?}: expected nodeA, nodeB, or nodeC"
        )),
    }
}

fn node_port(node: &str) -> u16 {
    FLEET_NODES
        .iter()
        .find(|(name, _)| *name == node)
        .map(|(_, port)| *port)
        .unwrap_or(0)
}

fn loopback_port(api_addr: &str) -> Result<u16, String> {
    let addr = api_addr.trim();
    let (host, port) = addr
        .rsplit_once(':')
        .ok_or_else(|| format!("endpoint must be host:port, got {addr:?}"))?;
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(format!(
            "refusing to control a non-loopback node ({host}); local controls only"
        ));
    }
    let port: u16 = port
        .parse()
        .map_err(|_| format!("endpoint port is not a number: {addr:?}"))?;
    if port == 0 {
        return Err("endpoint port must not be zero".to_string());
    }
    Ok(port)
}

pub(crate) fn port_listening(port: u16) -> bool {
    listening_pids(port)
        .map(|pids| !pids.is_empty())
        .unwrap_or(false)
}

pub(crate) fn local_worker_ports() -> Vec<u16> {
    [8181u16, 8183, 8185]
        .into_iter()
        .filter(|port| port_listening(*port))
        .collect()
}

fn listening_pids(port: u16) -> Result<Vec<u32>, String> {
    let output = Command::new("lsof")
        .args([
            "-nP",
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
            "-t",
        ])
        .output()
        .map_err(|e| format!("cannot inspect port {port} (lsof): {e}"))?;
    if !output.status.success() && output.stdout.is_empty() {
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect())
}

fn process_command(pid: u32) -> Option<String> {
    let output = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let command = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if command.is_empty() {
        None
    } else {
        Some(command)
    }
}

fn is_qanto_node(pid: u32) -> bool {
    process_command(pid)
        .map(|command| command.contains("qanto-node"))
        .unwrap_or(false)
}

fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn signal_interrupt(pid: u32) -> Result<(), String> {
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .map_err(|e| format!("cannot signal PID {pid}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("kill -INT {pid} failed"))
    }
}

/// Stop the qanto-node listening on `api_addr` (loopback only).
pub async fn stop_local_node_impl(api_addr: &str) -> Result<LocalNodeAction, String> {
    let port = loopback_port(api_addr)?;
    let pids = listening_pids(port)?;
    if pids.is_empty() {
        return Err(format!(
            "no process is listening on port {port}; the node may already be stopped"
        ));
    }
    let node_pids: Vec<u32> = pids.into_iter().filter(|pid| is_qanto_node(*pid)).collect();
    if node_pids.is_empty() {
        return Err(format!(
            "port {port} is held by a process that is not qanto-node; refusing to stop it"
        ));
    }
    for pid in &node_pids {
        signal_interrupt(*pid)?;
    }

    for _ in 0..50 {
        if node_pids.iter().all(|pid| !process_alive(*pid)) {
            return Ok(LocalNodeAction {
                node: String::new(),
                api_port: port,
                pids: node_pids,
                stopped: true,
                message: format!("Node stopped (port {port} released)."),
            });
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    Ok(LocalNodeAction {
        node: String::new(),
        api_port: port,
        pids: node_pids,
        stopped: false,
        message: format!(
            "Stop signal sent, but port {port} is still open. Give the node a few more seconds; check Logs & API if it remains up."
        ),
    })
}

#[derive(Clone, Debug, Default)]
pub struct StartProfile {
    pub light_mode: bool,
    pub extra_peers: Vec<String>,
}

fn apply_light_profile(value: &mut toml::Value) -> Result<(), String> {
    let table = value
        .as_table_mut()
        .ok_or_else(|| "node config is not a TOML table".to_string())?;
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 4).clamp(1, 2) as i64)
        .unwrap_or(1);
    for (key, number) in [
        ("mining_threads", threads),
        ("db_cache_bytes", 33_554_432),
        ("mempool_max_bytes", 67_108_864),
        ("block_cache_size_mb", 32),
        ("write_buffer_size_mb", 16),
    ] {
        table.insert(key.to_string(), toml::Value::Integer(number));
    }
    if let Some(p2p) = table.get_mut("p2p").and_then(|v| v.as_table_mut()) {
        p2p.insert("mesh_n_low".to_string(), toml::Value::Integer(1));
        p2p.insert("mesh_n".to_string(), toml::Value::Integer(2));
        p2p.insert("mesh_n_high".to_string(), toml::Value::Integer(4));
        p2p.insert("mesh_outbound_min".to_string(), toml::Value::Integer(1));
    }
    if let Some(mempool) = table.get_mut("mempool").and_then(|v| v.as_table_mut()) {
        mempool.insert("capacity".to_string(), toml::Value::Integer(100_000));
        mempool.insert(
            "parallel_verification_threads".to_string(),
            toml::Value::Integer(threads),
        );
    }
    Ok(())
}

fn merge_extra_peers(value: &mut toml::Value, extra: &[String]) -> Result<(), String> {
    if extra.is_empty() {
        return Ok(());
    }
    let table = value
        .as_table_mut()
        .ok_or_else(|| "node config is not a TOML table".to_string())?;
    let mut peers: Vec<String> = table
        .get("peers")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    for peer in extra {
        if peer.starts_with('/') && peer.contains("/p2p/") && !peers.contains(peer) {
            peers.push(peer.clone());
        }
    }
    table.insert(
        "peers".to_string(),
        toml::Value::Array(peers.into_iter().map(toml::Value::String).collect()),
    );
    Ok(())
}

fn runtime_config(node_dir: &std::path::Path, profile: &StartProfile) -> Result<String, String> {
    if !profile.light_mode && profile.extra_peers.is_empty() {
        return Ok("config.toml".to_string());
    }
    let source = node_dir.join("config.toml");
    let raw = std::fs::read_to_string(&source)
        .map_err(|e| format!("cannot read {}: {e}", source.display()))?;
    let mut value: toml::Value = raw
        .parse()
        .map_err(|e| format!("cannot parse {}: {e}", source.display()))?;
    if profile.light_mode {
        apply_light_profile(&mut value)?;
    }
    merge_extra_peers(&mut value, &profile.extra_peers)?;
    let target = node_dir.join("config.runtime.toml");
    let serialized = toml::to_string(&value)
        .map_err(|e| format!("cannot serialize runtime config: {e}"))?;
    std::fs::write(&target, serialized)
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok("config.runtime.toml".to_string())
}

/// Start one canonical fleet node, detached from the wallet process.
pub fn start_local_node_impl(node: &str) -> Result<LocalNodeAction, String> {
    start_local_node_profile_impl(node, &StartProfile::default())
}

pub fn start_local_node_profile_impl(
    node: &str,
    profile: &StartProfile,
) -> Result<LocalNodeAction, String> {
    let name = normalize_node(node)?;
    let port = node_port(name);
    let running = listening_pids(port)?;
    if !running.is_empty() {
        return Err(format!(
            "{name} is already listening on port {port} (PID {}); stop it first",
            running
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let fleet = fleet_dir();
    let bin = fleet.join("bin").join("qanto-node");
    if !bin.is_file() {
        return Err(format!(
            "node binary missing at {}; build the fleet first",
            bin.display()
        ));
    }
    let node_dir = fleet.join(name);
    let config = node_dir.join("config.toml");
    if !config.is_file() {
        return Err(format!(
            "config missing at {}; bootstrap the fleet first",
            config.display()
        ));
    }
    let genesis = node_dir.join("config").join("genesis.json");
    if !genesis.is_file() {
        return Err(format!("genesis missing at {}", genesis.display()));
    }
    let password = std::fs::read_to_string(fleet.join(".wallet-password"))
        .map_err(|e| format!("cannot read the fleet wallet password: {e}"))?;
    let password = password.trim();
    if password.is_empty() {
        return Err("the fleet wallet password file is empty".to_string());
    }

    let config_name = runtime_config(&node_dir, profile)?;
    let logs = fleet.join("logs");
    std::fs::create_dir_all(&logs)
        .map_err(|e| format!("cannot create {}: {e}", logs.display()))?;
    let log_path = logs.join(format!("{name}.out"));
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("cannot open {}: {e}", log_path.display()))?;
    let stderr = stdout
        .try_clone()
        .map_err(|e| format!("cannot duplicate log handle: {e}"))?;

    let child = Command::new(&bin)
        .arg("-c")
        .arg(&config_name)
        .arg("start")
        .current_dir(&node_dir)
        .env("WALLET_PASSWORD", password)
        .env("QANTO_GENESIS_FILE", &genesis)
        .env(
            "HMAC_SECRET",
            std::env::var("HMAC_SECRET").unwrap_or_else(|_| HMAC_DEFAULT.to_string()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))?;

    let pid = child.id();
    Ok(LocalNodeAction {
        node: name.to_string(),
        api_port: port,
        pids: vec![pid],
        stopped: false,
        message: format!(
            "{name} started (PID {pid}). Startup and sync can take up to two minutes."
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_names_are_allowlisted() {
        assert_eq!(normalize_node("nodeA").unwrap(), "nodeA");
        assert_eq!(normalize_node("fleet-b").unwrap(), "nodeB");
        assert_eq!(normalize_node("C").unwrap(), "nodeC");
        assert!(normalize_node("../../etc").is_err());
        assert!(normalize_node("nodeD").is_err());
    }

    #[test]
    fn runtime_config_is_a_valid_toml_document() {
        let dir = std::env::temp_dir().join(format!("qanto-nodectl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[p2p]\nmesh_n = 8\n[mempool]\ncapacity = 1000\n",
        )
        .unwrap();
        let profile = StartProfile {
            light_mode: true,
            extra_peers: vec![],
        };
        let name = runtime_config(&dir, &profile).unwrap();
        assert_eq!(name, "config.runtime.toml");
        let raw = std::fs::read_to_string(dir.join("config.runtime.toml")).unwrap();
        let parsed: toml::Value = raw.parse().expect("runtime config must parse as TOML");
        assert_eq!(parsed["db_cache_bytes"].as_integer(), Some(33_554_432));
        assert_eq!(parsed["p2p"]["mesh_n"].as_integer(), Some(2));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn loopback_guard_accepts_local_hosts_only() {
        assert_eq!(loopback_port("127.0.0.1:8181").unwrap(), 8181);
        assert_eq!(loopback_port("localhost:8183").unwrap(), 8183);
        assert_eq!(loopback_port("[::1]:8185").unwrap(), 8185);
        assert!(loopback_port("10.0.0.5:8181").is_err());
        assert!(loopback_port("api.example.com:8181").is_err());
        assert!(loopback_port("127.0.0.1:0").is_err());
        assert!(loopback_port("127.0.0.1").is_err());
    }
}
