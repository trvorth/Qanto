//! Wallet settings persisted next to the keystore (`qanto/settings.json`):
//! user-defined node endpoints merged into the preset list in the UI.

use serde::{Deserialize, Serialize};

use crate::app::validate_endpoint_host_port;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomNode {
    pub label: String,
    pub rpc_addr: String,
    pub api_addr: String,
}

/// A provider identity linked for recovery/support. Linking never grants
/// access to the wallet: the local password or recovery phrase is always
/// required to decrypt the keystore.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LinkedAccount {
    pub provider: String,
    pub account_id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub linked_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WalletSettings {
    pub custom_nodes: Vec<CustomNode>,
    pub linked_accounts: Vec<LinkedAccount>,
}

fn settings_path<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<std::path::PathBuf, String> {
    let keystore = crate::keystore::keystore_path(app)?;
    let dir = keystore
        .parent()
        .ok_or_else(|| "keystore path has no parent".to_string())?;
    Ok(dir.join("settings.json"))
}

fn validate_settings(settings: &WalletSettings) -> Result<(), String> {
    if settings.custom_nodes.len() > 16 {
        return Err("too many custom nodes (max 16)".to_string());
    }
    if settings.linked_accounts.len() > 8 {
        return Err("too many linked accounts (max 8)".to_string());
    }
    for node in &settings.custom_nodes {
        let label = node.label.trim();
        if label.is_empty() {
            return Err("custom node label must not be empty".to_string());
        }
        if label.chars().count() > 48 {
            return Err("custom node label is too long (max 48 chars)".to_string());
        }
        validate_endpoint_host_port(&node.rpc_addr)
            .map_err(|e| format!("custom node {label:?} rpc: {e}"))?;
        validate_endpoint_host_port(&node.api_addr)
            .map_err(|e| format!("custom node {label:?} api: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn get_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: tauri::Window<R>,
) -> Result<WalletSettings, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let path = settings_path(&app)?;
    if !path.is_file() {
        return Ok(WalletSettings::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid settings JSON: {e}"))
}

/// Delete `settings.json` (custom nodes + linked accounts). Kept separate
/// from the factory reset so users can return to defaults without destroying
/// the wallet. The frontend also clears its localStorage keys and reloads.
#[tauri::command]
pub fn reset_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: tauri::Window<R>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let path = settings_path(&app)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", path.display())),
    }
}

#[tauri::command]
pub fn save_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: tauri::Window<R>,
    settings: WalletSettings,
) -> Result<WalletSettings, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    validate_settings(&settings)?;
    let mut normalized = settings;
    for node in &mut normalized.custom_nodes {
        node.label = node.label.trim().to_string();
        node.rpc_addr = node.rpc_addr.trim().to_string();
        node.api_addr = node.api_addr.trim().to_string();
    }
    let path = settings_path(&app)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("cannot serialize settings: {e}"))?;
    std::fs::write(&path, json)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(label: &str, rpc: &str, api: &str) -> CustomNode {
        CustomNode {
            label: label.to_string(),
            rpc_addr: rpc.to_string(),
            api_addr: api.to_string(),
        }
    }

    #[test]
    fn validates_custom_nodes() {
        let ok = WalletSettings {
            custom_nodes: vec![node("Test", "127.0.0.1:51051", "127.0.0.1:8181")],
            ..Default::default()
        };
        assert!(validate_settings(&ok).is_ok());

        let empty_label = WalletSettings {
            custom_nodes: vec![node("  ", "127.0.0.1:51051", "127.0.0.1:8181")],
            ..Default::default()
        };
        assert!(validate_settings(&empty_label).is_err());

        let bad_port = WalletSettings {
            custom_nodes: vec![node("Test", "127.0.0.1:notaport", "127.0.0.1:8181")],
            ..Default::default()
        };
        assert!(validate_settings(&bad_port).is_err());

        let scheme = WalletSettings {
            custom_nodes: vec![node("Test", "http://127.0.0.1:51051", "127.0.0.1:8181")],
            ..Default::default()
        };
        assert!(validate_settings(&scheme).is_err());
    }

    #[test]
    fn default_settings_are_empty() {
        let settings = WalletSettings::default();
        assert!(settings.custom_nodes.is_empty());
        assert!(serde_json::from_str::<WalletSettings>("{}").is_ok());
    }
}
