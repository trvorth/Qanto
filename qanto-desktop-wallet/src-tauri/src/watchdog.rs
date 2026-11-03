use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use sysinfo::System;
use tauri::Emitter;

use crate::nodectl;

pub const SAMPLE_SECS: u64 = 10;

#[derive(Clone, Debug)]
pub struct WatchdogPolicy {
    pub enabled: bool,
    pub auto_pause: bool,
    pub threshold_pct: f32,
    pub window_secs: u64,
}

impl Default for WatchdogPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_pause: true,
            threshold_pct: 90.0,
            window_secs: 300,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Inner {
    cpu_usage_pct: f32,
    high_cpu_secs: u64,
    active_workers: usize,
    paused_worker: Option<String>,
    message: String,
    last_event_unix: u64,
}

#[derive(Clone)]
pub struct WatchdogState {
    inner: Arc<Mutex<Inner>>,
    policy: Arc<Mutex<WatchdogPolicy>>,
}

impl Default for WatchdogState {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            policy: Arc::new(Mutex::new(WatchdogPolicy::default())),
        }
    }
}

impl WatchdogState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn policy(&self) -> WatchdogPolicy {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_policy(&self, next: WatchdogPolicy) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = next;
        self.lock().high_cpu_secs = 0;
    }

    pub fn status(&self) -> WatchdogStatus {
        let policy = self.policy();
        let inner = self.lock();
        WatchdogStatus {
            enabled: policy.enabled,
            auto_pause: policy.auto_pause,
            threshold_pct: policy.threshold_pct,
            window_secs: policy.window_secs,
            sample_secs: SAMPLE_SECS,
            cpu_usage_pct: inner.cpu_usage_pct,
            high_cpu_secs: inner.high_cpu_secs,
            active_workers: inner.active_workers,
            paused_worker: inner.paused_worker.clone(),
            message: inner.message.clone(),
            last_event_unix: inner.last_event_unix,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct WatchdogStatus {
    pub enabled: bool,
    pub auto_pause: bool,
    pub threshold_pct: f32,
    pub window_secs: u64,
    pub sample_secs: u64,
    pub cpu_usage_pct: f32,
    pub high_cpu_secs: u64,
    pub active_workers: usize,
    pub paused_worker: Option<String>,
    pub message: String,
    pub last_event_unix: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct WatchdogEvent {
    pub paused_worker: String,
    pub cpu_usage_pct: f32,
    pub message: String,
    pub at_unix: u64,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn next_high_seconds(previous: u64, cpu_usage_pct: f32, threshold_pct: f32) -> u64 {
    if cpu_usage_pct >= threshold_pct {
        previous.saturating_add(SAMPLE_SECS)
    } else {
        0
    }
}

fn should_pause(
    policy: &WatchdogPolicy,
    high_cpu_secs: u64,
    active_workers: usize,
    already_paused: bool,
) -> bool {
    policy.enabled
        && policy.auto_pause
        && !already_paused
        && active_workers >= 3
        && high_cpu_secs >= policy.window_secs
}

/// The third local testnet node — the "Worker 3" the watchdog may pause to
/// relieve sustained CPU pressure. Kept in sync with `nodectl`'s node table
/// (bootnode = API 18081).
const WORKER3_API: &str = "127.0.0.1:18081";
const WORKER3_PORT: u16 = 18081;

pub fn start<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: WatchdogState) {
    tauri::async_runtime::spawn(async move {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        let mut ticker = tokio::time::interval(Duration::from_secs(SAMPLE_SECS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            sys.refresh_cpu_usage();
            let policy = state.policy();
            let cpu = if policy.enabled {
                sys.global_cpu_info().cpu_usage()
            } else {
                0.0
            };
            let workers = nodectl::local_worker_ports().len();
            let worker3_up = nodectl::port_listening(WORKER3_PORT);

            let (pause_now, high_secs, was_paused) = {
                let mut inner = state.lock();
                inner.cpu_usage_pct = cpu;
                inner.active_workers = workers;
                inner.high_cpu_secs =
                    next_high_seconds(inner.high_cpu_secs, cpu, policy.threshold_pct);
                if inner.paused_worker.is_some() && worker3_up {
                    inner.paused_worker = None;
                    inner.message.clear();
                }
                let was_paused = inner.paused_worker.is_some();
                let pause_now = should_pause(&policy, inner.high_cpu_secs, workers, was_paused);
                (pause_now, inner.high_cpu_secs, was_paused)
            };

            if pause_now {
                let result = nodectl::stop_local_node_impl(WORKER3_API).await;
                let at = now_unix();
                let message = match result {
                    Ok(action) => format!(
                        "Pausing Worker 3 to preserve system performance. {}",
                        action.message
                    ),
                    Err(err) => format!(
                        "CPU stayed above {:.0}% for {}s, but Worker 3 could not be paused: {err}",
                        policy.threshold_pct, high_secs
                    ),
                };
                {
                    let mut inner = state.lock();
                    inner.paused_worker = Some("Worker 3".to_string());
                    inner.message = message.clone();
                    inner.last_event_unix = at;
                    inner.high_cpu_secs = 0;
                }
                let event = WatchdogEvent {
                    paused_worker: "Worker 3".to_string(),
                    cpu_usage_pct: cpu,
                    message,
                    at_unix: at,
                };
                let _ = app.emit("watchdog-paused", event);
            } else if was_paused && !worker3_up {
                let mut inner = state.lock();
                if !inner.message.is_empty() && inner.last_event_unix + 600 < now_unix() {
                    inner.message.clear();
                }
            }
        }
    });
}

#[tauri::command]
pub fn get_watchdog_status(
    window: tauri::Window,
    state: tauri::State<'_, WatchdogState>,
) -> Result<WatchdogStatus, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    Ok(state.status())
}

#[tauri::command]
pub fn set_watchdog_policy(
    window: tauri::Window,
    state: tauri::State<'_, WatchdogState>,
    enabled: bool,
    auto_pause: bool,
    threshold_pct: f32,
    window_secs: u64,
) -> Result<WatchdogStatus, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let threshold_pct = threshold_pct.clamp(50.0, 99.0);
    let window_secs = window_secs.clamp(60, 3600);
    state.set_policy(WatchdogPolicy {
        enabled,
        auto_pause,
        threshold_pct,
        window_secs,
    });
    Ok(state.status())
}

#[tauri::command]
pub fn reset_watchdog_pause(
    window: tauri::Window,
    state: tauri::State<'_, WatchdogState>,
) -> Result<WatchdogStatus, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    {
        let mut inner = state.lock();
        inner.paused_worker = None;
        inner.high_cpu_secs = 0;
        inner.message.clear();
    }
    Ok(state.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_cpu_accumulates_and_resets() {
        assert_eq!(next_high_seconds(0, 95.0, 90.0), 10);
        assert_eq!(next_high_seconds(10, 92.0, 90.0), 20);
        assert_eq!(next_high_seconds(20, 80.0, 90.0), 0);
    }

    #[test]
    fn pause_needs_three_workers_and_five_minutes() {
        let policy = WatchdogPolicy::default();
        assert!(!should_pause(&policy, 300, 2, false));
        assert!(!should_pause(&policy, 290, 3, false));
        assert!(should_pause(&policy, 300, 3, false));
        assert!(!should_pause(&policy, 600, 3, true));
    }

    #[test]
    fn policy_can_disable_auto_pause() {
        let policy = WatchdogPolicy {
            auto_pause: false,
            ..Default::default()
        };
        assert!(!should_pause(&policy, 600, 3, false));
    }
}
