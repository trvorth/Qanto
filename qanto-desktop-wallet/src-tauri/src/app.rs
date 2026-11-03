use std::time::Duration;

use serde::Serialize;
use tauri::Manager;
use tokio::time::timeout;

use crate::{
    keystore::{
        change_password_impl, create_wallet_impl, disable_pin_impl, export_mnemonic_impl,
        factory_reset_impl, has_wallet_impl, lock_wallet_impl, pin_status_impl,
        purge_corrupt_keystore_impl, record_failed_unlock, restore_wallet_impl, set_pin_impl,
        unlock_wallet_impl, unlock_wallet_with_pin_impl, wallet_status_impl, WalletSessionState,
        WalletStatus,
    },
    mining::{
        get_explorer_stats_impl, get_mining_status_impl, get_recent_blocks_impl, MinedBlockEntry,
        MiningStatusResponse,
    },
    tx::{
        get_transaction_history_impl, max_send_amount_impl, node_max_withdrawal_impl,
        node_transfer_impl, send_transaction_impl, subscribe_transactions_impl, MaxSendResponse,
        NodeTransferResponse, NodeWithdrawalMax, SendTransactionResponse, TxHistoryResponse,
        TxSubscriptionState,
    },
};

#[derive(Serialize)]
pub struct WalletBalanceResponse {
    pub balance: String,
    pub unconfirmed_balance: String,
}

fn validate_address(address: &str) -> Result<(), String> {
    let addr = address.trim();
    if addr.len() != 64 {
        return Err("invalid address: expected 64 hex characters".to_string());
    }
    if !addr
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid address: must be lowercase hexadecimal".to_string());
    }
    Ok(())
}

fn ensure_main_window(window: &tauri::Window) -> Result<(), String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn has_wallet(window: tauri::Window, app: tauri::AppHandle) -> Result<bool, String> {
    ensure_main_window(&window)?;
    has_wallet_impl(&app).await
}

#[tauri::command]
pub async fn wallet_status(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, WalletSessionState>,
) -> Result<WalletStatus, String> {
    ensure_main_window(&window)?;
    wallet_status_impl(&app, &state).await
}

#[tauri::command]
pub async fn lock_wallet(
    window: tauri::Window,
    state: tauri::State<'_, WalletSessionState>,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    lock_wallet_impl(&state).await;
    Ok(())
}

/// Destructive: re-verifies the password, then removes the keystore and local
/// settings so the app returns to onboarding. The caller must send `RESET`.
#[tauri::command]
pub async fn factory_reset(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, WalletSessionState>,
    password: String,
    confirmation: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    factory_reset_impl(&app, &state, &password, &confirmation).await
}

#[tauri::command]
pub async fn purge_corrupt_keystore(
    window: tauri::Window,
    app: tauri::AppHandle,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    purge_corrupt_keystore_impl(&app).await
}

#[tauri::command]
pub async fn create_wallet(
    window: tauri::Window,
    app: tauri::AppHandle,
    password: String,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    create_wallet_impl(&app, &password).await
}

#[tauri::command]
pub async fn unlock_wallet(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, WalletSessionState>,
    password: String,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    match unlock_wallet_impl(&app, &state, &password).await {
        Ok(addr) => Ok(addr),
        Err(e) => {
            record_failed_unlock(&state).await;
            Err(e)
        }
    }
}

/// Save a transaction export into the user's Downloads folder. The frontend
/// supplies already-serialized CSV; the path is fixed so the command cannot be
/// abused as an arbitrary file writer.
#[tauri::command]
pub async fn export_transactions_csv(
    window: tauri::Window,
    contents: String,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    if contents.len() > 4 * 1024 * 1024 {
        return Err("export is too large (max 4 MiB)".to_string());
    }
    let home = std::env::var_os("HOME").ok_or_else(|| "HOME is not set".to_string())?;
    let dir = std::path::PathBuf::from(home).join("Downloads");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let path = dir.join(format!("qanto-transactions-{stamp}.csv"));
    std::fs::write(&path, contents).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Replace the local wallet from a BIP-39 recovery phrase (forgotten
/// password recovery). Requires explicit `overwrite` when a keystore exists.
#[tauri::command]
pub async fn restore_wallet(
    window: tauri::Window,
    app: tauri::AppHandle,
    mnemonic: String,
    password: String,
    overwrite: bool,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    restore_wallet_impl(&app, &mnemonic, &password, overwrite).await
}

#[tauri::command]
pub async fn change_password(
    window: tauri::Window,
    app: tauri::AppHandle,
    current_password: String,
    new_password: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    change_password_impl(&app, &current_password, &new_password).await
}

#[tauri::command]
pub async fn pin_status(window: tauri::Window, app: tauri::AppHandle) -> Result<bool, String> {
    ensure_main_window(&window)?;
    pin_status_impl(&app).await
}

#[tauri::command]
pub async fn set_pin(
    window: tauri::Window,
    app: tauri::AppHandle,
    current_password: String,
    pin: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    set_pin_impl(&app, &current_password, &pin).await
}

#[tauri::command]
pub async fn remove_pin(
    window: tauri::Window,
    app: tauri::AppHandle,
    current_password: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    disable_pin_impl(&app, &current_password).await
}

#[tauri::command]
pub async fn unlock_wallet_with_pin(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, WalletSessionState>,
    pin: String,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    match unlock_wallet_with_pin_impl(&app, &state, &pin).await {
        Ok(address) => Ok(address),
        Err(error) => {
            record_failed_unlock(&state).await;
            Err(error)
        }
    }
}

/// Link a Google/Facebook identity (recovery contact only — never unlocks).
#[tauri::command]
pub async fn link_provider(
    window: tauri::Window,
    provider: String,
    client_id: String,
    client_secret: Option<String>,
) -> Result<crate::settings::LinkedAccount, String> {
    ensure_main_window(&window)?;
    crate::oauth::link_provider_impl(&provider, &client_id, client_secret.as_deref()).await
}

#[tauri::command]
pub async fn export_mnemonic(
    window: tauri::Window,
    app: tauri::AppHandle,
    password: String,
) -> Result<String, String> {
    ensure_main_window(&window)?;
    export_mnemonic_impl(&app, &password).await
}

#[tauri::command]
pub async fn send_transaction(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, WalletSessionState>,
    recipient: String,
    amount_string: String,
    password: String,
) -> Result<SendTransactionResponse, String> {
    ensure_main_window(&window)?;
    send_transaction_impl(&app, &state, recipient, amount_string, password).await
}

#[tauri::command]
pub async fn get_transaction_history(
    window: tauri::Window,
    app: tauri::AppHandle,
    address: String,
    page: Option<u32>,
    page_size: Option<u32>,
) -> Result<TxHistoryResponse, String> {
    ensure_main_window(&window)?;
    get_transaction_history_impl(&app, address, page, page_size).await
}

#[tauri::command]
pub async fn subscribe_transactions(
    window: tauri::Window,
    subscriptions: tauri::State<'_, TxSubscriptionState>,
    address: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    subscribe_transactions_impl(window, &subscriptions, address).await
}

#[tauri::command]
pub async fn get_wallet_balance(address: String) -> Result<WalletBalanceResponse, String> {
    validate_address(&address)?;

    let rpc_addr =
        std::env::var("QANTO_RPC_ADDR").unwrap_or_else(|_| "127.0.0.1:50051".to_string());
    let endpoint = format!("http://{rpc_addr}");

    let mut client = timeout(
        Duration::from_secs(3),
        qanto_rpc::server::generated::wallet_service_client::WalletServiceClient::connect(
            endpoint.clone(),
        ),
    )
    .await
    .map_err(|_| format!("RPC connect timeout ({rpc_addr})"))?
    .map_err(|e| format!("RPC connect error ({rpc_addr}): {e}"))?;

    let req = qanto_rpc::server::generated::WalletGetBalanceRequest {
        address: address.to_string(),
    };

    let resp = timeout(Duration::from_secs(4), client.get_balance(req))
        .await
        .map_err(|_| format!("RPC request timeout ({rpc_addr})"))?
        .map_err(|status| format!("RPC error: {}", status.message()))?;

    let payload = resp.into_inner();

    Ok(WalletBalanceResponse {
        balance: payload.balance,
        unconfirmed_balance: payload.unconfirmed_balance,
    })
}

#[tauri::command]
pub async fn get_mining_status(window: tauri::Window) -> Result<MiningStatusResponse, String> {
    ensure_main_window(&window)?;
    get_mining_status_impl()
}

#[tauri::command]
pub async fn get_recent_blocks(
    window: tauri::Window,
    limit: Option<u32>,
) -> Result<Vec<MinedBlockEntry>, String> {
    ensure_main_window(&window)?;
    get_recent_blocks_impl(limit.unwrap_or(20))
}

#[tauri::command]
pub async fn claim_airdrop(
    window: tauri::Window,
    address: String,
) -> Result<crate::tx::ClaimAirdropResponse, String> {
    ensure_main_window(&window)?;
    crate::tx::claim_airdrop_impl(address).await
}

#[tauri::command]
pub async fn get_node_snapshot(
    window: tauri::Window,
    api_addr: Option<String>,
) -> Result<crate::mining::NodeSnapshot, String> {
    ensure_main_window(&window)?;
    if let Some(addr) = api_addr.as_deref() {
        validate_endpoint_host_port(addr)?;
    }
    Ok(crate::mining::get_node_snapshot_impl(api_addr))
}

/// Point the wallet at another node. The Rust command layer reads these env
/// vars per call, so this takes effect immediately without a restart.
#[tauri::command]
pub async fn set_node_endpoints(
    window: tauri::Window,
    rpc_addr: Option<String>,
    api_addr: String,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    if let Some(rpc) = rpc_addr.as_deref() {
        validate_endpoint_host_port(rpc)?;
        std::env::set_var("QANTO_RPC_ADDR", rpc);
    }
    validate_endpoint_host_port(&api_addr)?;
    std::env::set_var("QANTO_API_ADDR", api_addr);
    Ok(())
}

/// Mining phase for an arbitrary fleet node (`host:port`) — lets the Network
/// view poll all preset nodes without switching the wallet's endpoint.
#[tauri::command]
pub async fn get_mining_status_at(
    window: tauri::Window,
    api_addr: String,
) -> Result<MiningStatusResponse, String> {
    ensure_main_window(&window)?;
    validate_endpoint_host_port(&api_addr)?;
    crate::mining::get_mining_status_at(&api_addr)
}

/// Raw `GET /stats` document for the Pipeline view's raw inspector.
#[tauri::command]
pub async fn get_node_stats(
    window: tauri::Window,
    api_addr: Option<String>,
) -> Result<serde_json::Value, String> {
    ensure_main_window(&window)?;
    if let Some(addr) = api_addr.as_deref() {
        validate_endpoint_host_port(addr)?;
    }
    crate::mining::get_raw_stats_impl(api_addr)
}

/// Real DAG-derived explorer telemetry from `GET /explorer/stats`.
#[tauri::command]
pub async fn get_explorer_stats(
    window: tauri::Window,
    api_addr: Option<String>,
) -> Result<serde_json::Value, String> {
    ensure_main_window(&window)?;
    if let Some(addr) = api_addr.as_deref() {
        validate_endpoint_host_port(addr)?;
    }
    get_explorer_stats_impl(api_addr)
}

/// Spend from the node's validator wallet through the local `/transfer`
/// endpoint. The loopback guard lives in `tx::node_transfer_impl`.
#[tauri::command]
pub async fn node_transfer(
    window: tauri::Window,
    recipient: String,
    amount_string: String,
) -> Result<NodeTransferResponse, String> {
    ensure_main_window(&window)?;
    node_transfer_impl(recipient, amount_string)
}

/// Exact "send max" amount for the unlocked wallet: all spendable UTXOs minus
/// the one-output network fee. No password is re-entered for a dry run; the
/// actual send still verifies the password.
#[tauri::command]
pub async fn max_send_amount(
    window: tauri::Window,
    state: tauri::State<'_, WalletSessionState>,
) -> Result<MaxSendResponse, String> {
    ensure_main_window(&window)?;
    max_send_amount_impl(&state).await
}

/// Largest single withdrawal from the node's validator wallet (one UTXO).
#[tauri::command]
pub async fn node_max_withdrawal(window: tauri::Window) -> Result<NodeWithdrawalMax, String> {
    ensure_main_window(&window)?;
    node_max_withdrawal_impl()
}

#[tauri::command]
pub async fn stop_local_node(
    window: tauri::Window,
    api_addr: String,
) -> Result<crate::nodectl::LocalNodeAction, String> {
    ensure_main_window(&window)?;
    crate::nodectl::stop_local_node_impl(&api_addr).await
}

#[tauri::command]
pub async fn start_local_node(
    window: tauri::Window,
    node: String,
) -> Result<crate::nodectl::LocalNodeAction, String> {
    ensure_main_window(&window)?;
    crate::nodectl::start_local_node_impl(&node)
}

#[tauri::command]
pub async fn start_local_node_profiled(
    window: tauri::Window,
    node: String,
    light_mode: Option<bool>,
    extra_peers: Option<Vec<String>>,
) -> Result<crate::nodectl::LocalNodeAction, String> {
    ensure_main_window(&window)?;
    let profile = crate::nodectl::StartProfile {
        light_mode: light_mode.unwrap_or(false),
        extra_peers: extra_peers.unwrap_or_default(),
    };
    crate::nodectl::start_local_node_profile_impl(&node, &profile)
}

#[derive(Serialize)]
pub struct LogTailResponse {
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub size_bytes: u64,
    pub mtime_ms: Option<u64>,
    pub lines: Vec<String>,
    pub truncated: bool,
}

/// Repo root: `QANTO_REPO` override wins, else the compile-time location of
/// this crate (`src-tauri/../..`).
fn repo_root_for_logs() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("QANTO_REPO") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// The local testnet's log directory (`logs/testnet/`), written by
/// `Scripts/run_local_testnet.sh`. Override with `QANTO_FLEET_LOGS_DIR`.
fn fleet_logs_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("QANTO_FLEET_LOGS_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    repo_root_for_logs().join("logs").join("testnet")
}

/// Allowlisted log names → file names. Each local testnet node (bootnode,
/// validator1, rpcnode) writes `<name>.log`; `watchdog` maps to the fleet
/// watchdog log when one exists.
fn resolve_log_file(name: &str) -> Result<String, String> {
    match name {
        "bootnode" | "validator1" | "rpcnode" => Ok(format!("{name}.log")),
        "watchdog" => Ok("watchdog.log".to_string()),
        _ => Err(format!(
            "unknown log {name:?}: expected bootnode, validator1, rpcnode, or watchdog"
        )),
    }
}

/// Reads at most `max_lines` lines from the end of `path` without loading the
/// whole file (node logs reach 100+ MB between restarts). Returns the lines
/// plus whether anything was dropped (file window or line cap).
fn read_tail_lines(
    path: &std::path::Path,
    max_lines: usize,
) -> std::io::Result<(Vec<String>, bool)> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let window: u64 = 512 * 1024;
    let start = len.saturating_sub(window);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buf)?;

    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut truncated = start > 0;
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    if lines.len() > max_lines {
        lines.drain(0..lines.len() - max_lines);
        truncated = true;
    }
    Ok((lines, truncated))
}

/// Tail of one of the fleet node logs (allowlisted names only).
#[tauri::command]
pub async fn read_log_tail(
    window: tauri::Window,
    log: String,
    lines: Option<u32>,
) -> Result<LogTailResponse, String> {
    ensure_main_window(&window)?;
    let file_name = resolve_log_file(&log)?;
    let path = fleet_logs_dir().join(&file_name);
    let max_lines = lines.unwrap_or(200).clamp(1, 1000) as usize;

    let (exists, size_bytes, mtime_ms) = match std::fs::metadata(&path) {
        Ok(md) => (
            true,
            md.len(),
            md.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64),
        ),
        Err(_) => (false, 0, None),
    };

    let (tail, truncated) = if exists {
        read_tail_lines(&path, max_lines)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?
    } else {
        (Vec::new(), false)
    };

    Ok(LogTailResponse {
        name: log,
        path: path.display().to_string(),
        exists,
        size_bytes,
        mtime_ms,
        lines: tail,
        truncated,
    })
}

const API_CONSOLE_BODY_LIMIT: usize = 200_000;

fn validate_api_path(path: &str) -> Result<(), String> {
    if !path.starts_with('/') {
        return Err("path must start with '/'".to_string());
    }
    if path.len() > 512 {
        return Err("path too long (max 512 chars)".to_string());
    }
    if path.contains("..") {
        return Err("path must not contain '..'".to_string());
    }
    if path
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b < 0x20 || b == 0x7f)
    {
        return Err("path must not contain whitespace or control characters".to_string());
    }
    Ok(())
}

#[derive(Serialize)]
pub struct ApiGetResponse {
    pub status: u16,
    pub body: String,
    pub truncated: bool,
}

/// Raw GET against the selected node's HTTP API for the Debug console — 4xx/5xx
/// responses are returned verbatim instead of surfacing as errors.
#[tauri::command]
pub async fn api_get(
    window: tauri::Window,
    path: String,
    api_addr: Option<String>,
) -> Result<ApiGetResponse, String> {
    ensure_main_window(&window)?;
    validate_api_path(&path)?;
    let addr = api_addr.unwrap_or_else(crate::tx::api_addr);
    validate_endpoint_host_port(&addr)?;
    let (status, body) = crate::tx::http_get_raw(&path, &addr)?;
    let truncated = body.len() > API_CONSOLE_BODY_LIMIT;
    let body = if truncated {
        let mut limit = API_CONSOLE_BODY_LIMIT;
        while limit > 0 && !body.is_char_boundary(limit) {
            limit -= 1;
        }
        format!("{}…", &body[..limit])
    } else {
        body
    };
    Ok(ApiGetResponse {
        status,
        body,
        truncated,
    })
}

pub(crate) fn validate_endpoint_host_port(addr: &str) -> Result<(), String> {
    let addr = addr.trim();
    let (host, port) = addr
        .rsplit_once(':')
        .ok_or_else(|| format!("endpoint must be host:port, got {addr:?}"))?;
    if host.is_empty() {
        return Err(format!("endpoint host is empty: {addr:?}"));
    }
    if addr.contains("://") {
        return Err(format!("endpoint must not include a scheme: {addr:?}"));
    }
    port.parse::<u16>()
        .map_err(|_| format!("endpoint port is not a number: {addr:?}"))?;
    Ok(())
}

/// macOS restores window frames across launches; when the saved frame was on a
/// display that is no longer attached, the window can open fully off-screen.
/// Pull it back onto the primary monitor when that happens.
fn clamp_window_to_primary<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let Ok(Some(primary)) = window.primary_monitor() else {
        return;
    };
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else {
        return;
    };
    let bounds = primary.position();
    let monitor = primary.size();
    let margin = 80i32;
    let on_screen = pos.x >= bounds.x - margin
        && pos.y >= bounds.y - margin
        && pos.x + size.width as i32 <= bounds.x + monitor.width as i32 - margin
        && pos.y + size.height as i32 <= bounds.y + monitor.height as i32 - margin;
    if on_screen {
        return;
    }
    let x = bounds.x + ((monitor.width as i32 - size.width as i32).max(0) / 2);
    let y = bounds.y + ((monitor.height as i32 - size.height as i32).max(0) / 2);
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

pub fn run() {
    // Tauri's `run` macro expansion internally calls std::process::exit
    // during app teardown — framework lifecycle, not our control flow, so
    // the disallowed-methods lint is relaxed for this entrypoint only.
    #[allow(clippy::disallowed_methods)]
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(WalletSessionState::default())
        .manage(TxSubscriptionState::default())
        .manage(crate::watchdog::WatchdogState::default())
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                clamp_window_to_primary(&window);
            }
            crate::keystore::e2e_boot_hook(app.handle());
            let watchdog = app.state::<crate::watchdog::WatchdogState>().inner().clone();
            crate::watchdog::start(app.handle().clone(), watchdog);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            has_wallet,
            wallet_status,
            lock_wallet,
            factory_reset,
            purge_corrupt_keystore,
            create_wallet,
            unlock_wallet,
            unlock_wallet_with_pin,
            restore_wallet,
            change_password,
            pin_status,
            set_pin,
            remove_pin,
            link_provider,
            export_transactions_csv,
            export_mnemonic,
            get_wallet_balance,
            send_transaction,
            max_send_amount,
            get_transaction_history,
            subscribe_transactions,
            get_mining_status,
            get_recent_blocks,
            claim_airdrop,
            get_node_snapshot,
            set_node_endpoints,
            get_mining_status_at,
            get_node_stats,
            get_explorer_stats,
            node_transfer,
            node_max_withdrawal,
            stop_local_node,
            start_local_node,
            start_local_node_profiled,
            crate::hardware::get_hardware_profile,
            crate::watchdog::get_watchdog_status,
            crate::watchdog::set_watchdog_policy,
            crate::watchdog::reset_watchdog_pause,
            crate::discovery::discover_peers,
            read_log_tail,
            api_get,
            crate::fleet::run_fleet_script,
            crate::fleet::fleet_processes,
            crate::updater::get_build_info,
            crate::updater::check_for_updates,
            crate::updater::apply_update,
            crate::updater::relaunch_wallet,
            crate::settings::get_settings,
            crate::settings::save_settings,
            crate::settings::reset_settings
        ])
        .run(tauri::generate_context!())
        // Tauri's `run` macro internally calls process::exit after app
        // teardown; this is the framework's own lifecycle, not our control
        // flow, so the crate-wide disallowed-methods lint is relaxed here.
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn api_path_validation_accepts_and_rejects() {
        assert!(validate_api_path("/stats").is_ok());
        assert!(validate_api_path("/blocks?limit=5&full=true").is_ok());
        assert!(validate_api_path("/rpc").is_ok());

        assert!(validate_api_path("stats").is_err());
        assert!(validate_api_path("/etc/../passwd").is_err());
        assert!(validate_api_path("/stats with space").is_err());
        assert!(validate_api_path("/stats\r\nX-Injected: 1").is_err());
        assert!(validate_api_path(&format!("/{}", "a".repeat(600))).is_err());
    }

    #[test]
    fn log_names_are_allowlisted() {
        assert_eq!(resolve_log_file("bootnode").unwrap(), "bootnode.log");
        assert_eq!(resolve_log_file("validator1").unwrap(), "validator1.log");
        assert_eq!(resolve_log_file("rpcnode").unwrap(), "rpcnode.log");
        assert_eq!(resolve_log_file("watchdog").unwrap(), "watchdog.log");
        assert!(resolve_log_file("../../etc/passwd").is_err());
        assert!(resolve_log_file("nodeA").is_err());
        assert!(resolve_log_file("keystore").is_err());
    }

    #[test]
    fn tail_reads_last_lines_from_large_file() {
        let dir = std::env::temp_dir().join(format!("qanto-logtail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rpcnode.log");

        let mut file = std::fs::File::create(&path).unwrap();
        let filler = "x".repeat(600_000);
        writeln!(file, "{filler}").unwrap();
        for i in 0..50 {
            writeln!(file, "line-{i}").unwrap();
        }
        drop(file);

        let (lines, truncated) = read_tail_lines(&path, 10).unwrap();
        assert!(truncated, "600KB filler forces window truncation");
        assert_eq!(lines.len(), 10);
        assert_eq!(lines[9], "line-49");
        assert_eq!(lines[0], "line-40");

        // Small file: everything returned, untruncated when under cap.
        let small = dir.join("watchdog.log");
        std::fs::write(&small, "a\nb\nc\n").unwrap();
        let (lines, truncated) = read_tail_lines(&small, 10).unwrap();
        assert!(!truncated);
        assert_eq!(lines, vec!["a", "b", "c"]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
