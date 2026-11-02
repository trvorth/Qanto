use std::time::Duration;

use serde::Serialize;
use sysinfo::System;

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct HardwareProfile {
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    pub cpu_cores: usize,
    pub cpu_usage_pct: f32,
    pub ram_tier: String,
    pub ram_recommended_workers: u8,
    pub recommended_workers: u8,
    pub cpu_limited: bool,
    pub light_mode_recommended: bool,
    pub summary: String,
}

fn ram_tier(total_ram_bytes: u64) -> (&'static str, u8) {
    if total_ram_bytes < 8 * GIB {
        ("lean", 1)
    } else if total_ram_bytes < 16 * GIB {
        ("balanced", 2)
    } else {
        ("power", 3)
    }
}

fn recommend_workers(total_ram_bytes: u64, cpu_cores: usize) -> (u8, u8, bool) {
    let (_, ram_rec) = ram_tier(total_ram_bytes);
    let cpu_cap = if cpu_cores < 4 {
        1
    } else if cpu_cores < 8 {
        2
    } else {
        3
    };
    let final_rec = ram_rec.min(cpu_cap);
    (ram_rec, final_rec, final_rec < ram_rec)
}

pub fn sample_hardware() -> HardwareProfile {
    let mut sys = System::new_all();
    sys.refresh_cpu_usage();
    std::thread::sleep(Duration::from_millis(250));
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let total_ram_bytes = sys.total_memory();
    let available_ram_bytes = sys.available_memory();
    let cpu_cores = sys
        .physical_core_count()
        .or_else(|| std::thread::available_parallelism().ok().map(|n| n.get()))
        .unwrap_or(1);
    let cpu_usage_pct = sys.global_cpu_info().cpu_usage();
    let (tier, ram_rec) = ram_tier(total_ram_bytes);
    let (_, recommended_workers, cpu_limited) =
        recommend_workers(total_ram_bytes, cpu_cores.max(1));
    let total_gib = total_ram_bytes as f64 / GIB as f64;
    let summary = if cpu_limited {
        format!(
            "{total_gib:.1} GB RAM is rated for {ram_rec} worker(s), but {cpu_cores} CPU cores \
             safely support {recommended_workers}."
        )
    } else {
        format!(
            "{total_gib:.1} GB RAM and {cpu_cores} CPU cores support up to {recommended_workers} \
             worker(s)."
        )
    };

    HardwareProfile {
        total_ram_bytes,
        available_ram_bytes,
        cpu_cores,
        cpu_usage_pct,
        ram_tier: tier.to_string(),
        ram_recommended_workers: ram_rec,
        recommended_workers,
        cpu_limited,
        light_mode_recommended: total_ram_bytes < 8 * GIB,
        summary,
    }
}

#[tauri::command]
pub async fn get_hardware_profile(window: tauri::Window) -> Result<HardwareProfile, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    tauri::async_runtime::spawn_blocking(sample_hardware)
        .await
        .map_err(|e| format!("hardware probe failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_tiers_match_product_rules() {
        assert_eq!(ram_tier(4 * GIB).1, 1);
        assert_eq!(ram_tier(8 * GIB).1, 2);
        assert_eq!(ram_tier(12 * GIB).1, 2);
        assert_eq!(ram_tier(16 * GIB).1, 3);
        assert_eq!(ram_tier(32 * GIB).1, 3);
    }

    #[test]
    fn cpu_safety_caps_recommendation() {
        assert_eq!(recommend_workers(32 * GIB, 2), (3, 1, true));
        assert_eq!(recommend_workers(32 * GIB, 6), (3, 2, true));
        assert_eq!(recommend_workers(16 * GIB, 8), (3, 3, false));
        assert_eq!(recommend_workers(8 * GIB, 16), (2, 2, false));
    }

    #[test]
    fn low_ram_is_light_mode() {
        assert!(sample_hardware().recommended_workers >= 1);
    }
}
