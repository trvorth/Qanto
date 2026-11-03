//! Safe per-node lifecycle controls.
//!
//! The desktop wallet can stop or start the local testnet one node at a time.
//! Both operations are deliberately narrow:
//!
//! * stop only accepts a loopback `host:port`, resolves the listening PID with
//!   `lsof`, and refuses to signal a process whose command line does not look
//!   like a Qanto *node*;
//! * start only accepts the three canonical local testnet node names and
//!   launches the fixed node binary with the fixed `.testnet` layout.
//!
//! Stop uses SIGINT, which is the node's graceful-shutdown path. SIGTERM is
//! not handled by the node and can leave state half-written, so it is never
//! used here.
//!
//! ## Topology
//!
//! The nodes are the ones booted by `Scripts/run_local_testnet.sh` (state under
//! `<repo>/.testnet`): `bootnode` (API 18081), `validator1` (API 18082, the
//! mining node) and `rpcnode` (API 8081). Per-node state lives at
//! `config/<name>.toml`, `data/<name>/`, with the shared `genesis.json`,
//! `hmac.secret` and `shared/validator.wallet.key`. Logs are written to
//! `<repo>/logs/testnet/<name>.log`.

use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::Serialize;

const HMAC_DEFAULT: &str = "0000000000000000000000000000000000000000000000000000000000000001";

/// Canonical node name → API port. Kept fixed so the UI cannot pass an
/// arbitrary directory to the launcher.
const NODES: &[(&str, u16)] = &[
    ("rpcnode", 8081),
    ("validator1", 18082),
    ("bootnode", 18081),
];

#[derive(Debug, Clone, Serialize)]
pub struct LocalNodeAction {
    pub node: String,
    pub api_port: u16,
    pub pids: Vec<u32>,
    pub stopped: bool,
    pub message: String,
}

/// Repo root: `QANTO_REPO` override wins, else the compile-time location of
/// this crate (`src-tauri/../..`).
fn repo_root() -> PathBuf {
    if let Ok(path) = std::env::var("QANTO_REPO") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The local testnet state directory (`<repo>/.testnet`), overridable with
/// `QANTO_TESTNET_DIR`.
fn testnet_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("QANTO_TESTNET_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    repo_root().join(".testnet")
}

/// The node binary to launch. Prefers the verified install-time copy
/// (`.testnet/bin/qanto-node`) because the wallet's Tauri build writes its own
/// GUI executable to the shared workspace path `target/release/qanto`.
fn node_binary(testnet: &Path) -> PathBuf {
    let installed = testnet.join("bin").join("qanto-node");
    if installed.is_file() {
        return installed;
    }
    repo_root().join("target").join("release").join("qanto")
}

fn normalize_node(node: &str) -> Result<&'static str, String> {
    match node.trim().to_ascii_lowercase().as_str() {
        "rpcnode" | "rpc" | "node-rpc" => Ok("rpcnode"),
        "validator1" | "validator" | "val" | "v1" | "v" => Ok("validator1"),
        "bootnode" | "boot" => Ok("bootnode"),
        other => Err(format!(
            "unknown local node {other:?}: expected rpcnode, validator1, or bootnode"
        )),
    }
}

fn node_port(node: &str) -> u16 {
    NODES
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
    NODES
        .iter()
        .map(|(_, port)| *port)
        .filter(|port| port_listening(*port))
        .collect()
}

fn listening_pids(port: u16) -> Result<Vec<u32>, String> {
    let output = Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-t"])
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

/// True when `pid`'s command line looks like a Qanto *node*. The wallet GUI
/// shares the `qanto` binary name, so this requires either the verified fleet
/// copy (`qanto-node`) or a `qanto` invocation carrying the node's `--config`
/// flag (the GUI is never launched with one).
fn is_qanto_node(pid: u32) -> bool {
    process_command(pid)
        .map(|command| {
            command.contains("qanto-node")
                || (command.contains("qanto") && command.contains("--config"))
        })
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

/// Best-effort removal of a node's pid file once it is known to have stopped.
fn clear_pid_file(testnet: &Path, pids: &[u32]) {
    let dir = testnet.join("pids");
    for name in ["rpcnode", "validator1", "bootnode"] {
        let pid_file = dir.join(format!("{name}.pid"));
        if let Ok(raw) = std::fs::read_to_string(&pid_file) {
            if let Ok(pid) = raw.trim().parse::<u32>() {
                if pids.contains(&pid) {
                    let _ = std::fs::remove_file(&pid_file);
                }
            }
        }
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
            clear_pid_file(&testnet_dir(), &node_pids);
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
            "Stop signal sent, but port {port} is still open. Give the node a few more seconds; \
             check Logs & API if it remains up."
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

/// The config file to launch with. Without a profile this is the canonical
/// `config/<name>.toml`; a light/extra-peer profile is written next to it as
/// `config/<name>.runtime.toml` (the canonical file is never mutated).
fn runtime_config(
    config_path: &Path,
    name: &str,
    profile: &StartProfile,
) -> Result<PathBuf, String> {
    if !profile.light_mode && profile.extra_peers.is_empty() {
        return Ok(config_path.to_path_buf());
    }
    let raw = std::fs::read_to_string(config_path)
        .map_err(|e| format!("cannot read {}: {e}", config_path.display()))?;
    let mut value: toml::Value = raw
        .parse()
        .map_err(|e| format!("cannot parse {}: {e}", config_path.display()))?;
    if profile.light_mode {
        apply_light_profile(&mut value)?;
    }
    merge_extra_peers(&mut value, &profile.extra_peers)?;
    let target = config_path.with_file_name(format!("{name}.runtime.toml"));
    let serialized =
        toml::to_string(&value).map_err(|e| format!("cannot serialize runtime config: {e}"))?;
    std::fs::write(&target, serialized)
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok(target)
}

/// The shared HMAC secret the local testnet was bootstrapped with.
fn read_hmac(testnet: &Path) -> String {
    std::fs::read_to_string(testnet.join("hmac.secret"))
        .map(|raw| raw.trim().to_string())
        .ok()
        .filter(|secret| !secret.is_empty())
        .or_else(|| std::env::var("HMAC_SECRET").ok())
        .unwrap_or_else(|| HMAC_DEFAULT.to_string())
}

/// The wallet password for the shared testnet wallet:
/// `<testnet>/.wallet-password` when present and non-empty, otherwise the
/// empty-password dev mode that `Scripts/run_local_testnet.sh` uses (opt-in via
/// `QANTO_ALLOW_INSECURE_EMPTY_PASSWORD`).
fn wallet_credentials(testnet: &Path) -> (String, bool) {
    match std::fs::read_to_string(testnet.join(".wallet-password")) {
        Ok(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                (String::new(), true)
            } else {
                (trimmed, false)
            }
        }
        Err(_) => (String::new(), true),
    }
}

/// Start one canonical local testnet node, detached from the wallet process.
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

    let testnet = testnet_dir();
    let bin = node_binary(&testnet);
    if !bin.is_file() {
        return Err(format!(
            "node binary missing at {}; run Scripts/testnet/local-testnet.sh rebuild",
            bin.display()
        ));
    }
    let config = testnet.join("config").join(format!("{name}.toml"));
    if !config.is_file() {
        return Err(format!(
            "config missing at {}; run Scripts/run_local_testnet.sh first",
            config.display()
        ));
    }
    let genesis = testnet.join("genesis.json");
    if !genesis.is_file() {
        return Err(format!("genesis missing at {}", genesis.display()));
    }
    let wallet = testnet.join("shared").join("validator.wallet.key");
    if !wallet.is_file() {
        return Err(format!("wallet missing at {}", wallet.display()));
    }

    let data_dir = testnet.join("data").join(name);
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("qanto.db");
    let identity = data_dir.join("p2p_identity.key");
    let peer_cache = data_dir.join("peer_cache.json");

    let config_path = runtime_config(&config, name, profile)?;
    let (password, allow_insecure_empty) = wallet_credentials(&testnet);
    let hmac = read_hmac(&testnet);

    let logs = repo_root().join("logs").join("testnet");
    std::fs::create_dir_all(&logs).map_err(|e| format!("cannot create {}: {e}", logs.display()))?;
    let log_path = logs.join(format!("{name}.log"));
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("cannot open {}: {e}", log_path.display()))?;
    let stderr = stdout
        .try_clone()
        .map_err(|e| format!("cannot duplicate log handle: {e}"))?;

    let mut command = Command::new(&bin);
    command
        .arg("--config")
        .arg(&config_path)
        .arg("--wallet")
        .arg(&wallet)
        .arg("--p2p-identity")
        .arg(&identity)
        .arg("--peer-cache")
        .arg(&peer_cache)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--db-path")
        .arg(&db_path)
        .current_dir(repo_root())
        .env("WALLET_PASSWORD", &password)
        .env("HMAC_SECRET", &hmac)
        .env("QANTO_GENESIS_FILE", &genesis)
        .env("RUST_LOG", "info")
        // Mirror Scripts/run_local_testnet.sh: the ΩMEGA admission gate's
        // entropy heuristic rejects every transaction, so a local testnet node
        // must run with the gate disabled (config.omega_disabled resolves false
        // in .testnet/config/*.toml, so the runner relies on this env var).
        .env("QANTO_OMEGA_DISABLE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    if allow_insecure_empty {
        command.env("QANTO_ALLOW_INSECURE_EMPTY_PASSWORD", "1");
    }

    let child = command
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))?;
    let pid = child.id();

    // Record the PID so `Scripts/run_local_testnet.sh status` agrees with the app.
    let pid_dir = testnet.join("pids");
    if std::fs::create_dir_all(&pid_dir).is_ok() {
        let _ = std::fs::write(pid_dir.join(format!("{name}.pid")), format!("{pid}\n"));
    }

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
        assert_eq!(normalize_node("rpcnode").unwrap(), "rpcnode");
        assert_eq!(normalize_node("RPC").unwrap(), "rpcnode");
        assert_eq!(normalize_node("validator1").unwrap(), "validator1");
        assert_eq!(normalize_node("V").unwrap(), "validator1");
        assert_eq!(normalize_node("bootnode").unwrap(), "bootnode");
        assert_eq!(normalize_node("boot").unwrap(), "bootnode");
        assert!(normalize_node("../../etc").is_err());
        assert!(normalize_node("nodeA").is_err());
        assert!(normalize_node("nodeD").is_err());
    }

    #[test]
    fn node_ports_match_the_testnet_topology() {
        assert_eq!(node_port("rpcnode"), 8081);
        assert_eq!(node_port("validator1"), 18082);
        assert_eq!(node_port("bootnode"), 18081);
    }

    #[test]
    fn runtime_config_is_a_valid_toml_document() {
        let dir = std::env::temp_dir().join(format!("qanto-nodectl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("rpcnode.toml");
        std::fs::write(&config, "[p2p]\nmesh_n = 8\n[mempool]\ncapacity = 1000\n").unwrap();
        let profile = StartProfile {
            light_mode: true,
            extra_peers: vec![],
        };
        let target = runtime_config(&config, "rpcnode", &profile).unwrap();
        assert_eq!(target.file_name().unwrap(), "rpcnode.runtime.toml");
        let raw = std::fs::read_to_string(&target).unwrap();
        let parsed: toml::Value = raw.parse().expect("runtime config must parse as TOML");
        assert_eq!(parsed["db_cache_bytes"].as_integer(), Some(33_554_432));
        assert_eq!(parsed["p2p"]["mesh_n"].as_integer(), Some(2));

        // Without a profile the canonical config is used unchanged.
        let canonical = runtime_config(&config, "rpcnode", &StartProfile::default()).unwrap();
        assert_eq!(canonical, config);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn loopback_guard_accepts_local_hosts_only() {
        assert_eq!(loopback_port("127.0.0.1:8081").unwrap(), 8081);
        assert_eq!(loopback_port("localhost:18082").unwrap(), 18082);
        assert_eq!(loopback_port("[::1]:18081").unwrap(), 18081);
        assert!(loopback_port("10.0.0.5:8081").is_err());
        assert!(loopback_port("api.example.com:8081").is_err());
        assert!(loopback_port("127.0.0.1:0").is_err());
        assert!(loopback_port("127.0.0.1").is_err());
    }
}
