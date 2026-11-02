//! Fleet simulation controls: runs the allowlisted testnet scripts and streams
//! their output to the Simulation view. Every script is resolved under the repo
//! root's `Scripts/testnet/` directory — the frontend can pick a script, never
//! an arbitrary path, and bootstrap args are restricted to `--wipe`.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Serialize;
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

const LAUNCH_SCRIPT: &str = "Scripts/testnet/fleet-launch.sh";
const BOOTSTRAP_SCRIPT: &str = "Scripts/testnet/fleet-bootstrap.sh";
const STOP_SCRIPT: &str = "Scripts/testnet/fleet-stop.sh";
const BUILD_SCRIPT: &str = "Scripts/testnet/fleet-build.sh";

#[derive(Clone, Serialize)]
pub struct FleetRunLine {
    pub script: String,
    pub line: String,
}

#[derive(Serialize)]
pub struct FleetRunResult {
    pub script: String,
    pub args: Vec<String>,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub line_count: u64,
    pub timed_out: bool,
}

#[derive(Serialize)]
pub struct FleetProcesses {
    pub running: u32,
    pub pids: Vec<u32>,
}

/// Resolve the repo root: runtime override (`QANTO_REPO`) wins, else the
/// compile-time location of this crate (`src-tauri/../..`).
fn repo_root() -> Result<PathBuf, String> {
    if let Ok(path) = std::env::var("QANTO_REPO") {
        return Ok(PathBuf::from(path));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("cannot resolve repo root from {}", manifest_dir.display()))
}

fn fleet_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FLEET_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".hermes").join("testnet-fleet")
}

/// Script allowlist with per-script timeout budgets (seconds).
fn script_spec(script: &str) -> Result<(&'static str, u64), String> {
    match script {
        "launch" => Ok((LAUNCH_SCRIPT, 240)),
        "bootstrap" => Ok((BOOTSTRAP_SCRIPT, 420)),
        "stop" => Ok((STOP_SCRIPT, 45)),
        "build" => Ok((BUILD_SCRIPT, 1800)),
        other => Err(format!(
            "unknown script {other:?}: expected launch, bootstrap, stop, or build"
        )),
    }
}

fn validate_args(script: &str, args: &[String]) -> Result<(), String> {
    match script {
        "launch" | "stop" | "build" => {
            if args.is_empty() {
                Ok(())
            } else {
                Err(format!("{script} takes no arguments"))
            }
        }
        "bootstrap" => {
            if args.is_empty() || args == ["--wipe"] {
                Ok(())
            } else {
                Err("bootstrap only accepts --wipe".to_string())
            }
        }
        other => Err(format!("unknown script {other:?}")),
    }
}

/// The fleet wallet password (600-perm file next to the fleet dir), so launch /
/// bootstrap can inject `WALLET_PASSWORD` without it living in the app binary.
fn read_password_file(path: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return Err(format!("{} is empty", path.display()));
    }
    Ok(trimmed)
}

async fn stream_lines<R: AsyncRead + Unpin>(
    reader: R,
    window: tauri::Window,
    script: String,
) -> u64 {
    let mut lines = BufReader::new(reader).lines();
    let mut count = 0u64;
    while let Ok(Some(line)) = lines.next_line().await {
        count += 1;
        let _ = window.emit(
            "fleet-run-line",
            FleetRunLine {
                script: script.clone(),
                line,
            },
        );
    }
    count
}

/// Runs one allowlisted fleet script, streaming output line-by-line as
/// `fleet-run-line` events; resolves with the exit summary.
#[tauri::command]
pub async fn run_fleet_script(
    window: tauri::Window,
    script: String,
    args: Option<Vec<String>>,
) -> Result<FleetRunResult, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let args = args.unwrap_or_default();
    let (rel_path, timeout_secs) = script_spec(&script)?;
    validate_args(&script, &args)?;

    let root = repo_root()?;
    let path = root.join(rel_path);
    if !path.is_file() {
        return Err(format!("script not found: {}", path.display()));
    }

    let fleet = fleet_dir();
    let password = read_password_file(&fleet.join(".wallet-password")).ok();

    let mut command = tokio::process::Command::new("bash");
    command
        .arg(&path)
        .args(&args)
        .current_dir(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("FLEET_DIR", &fleet);
    if let Some(password) = password {
        command.env("WALLET_PASSWORD", password);
    }

    let started = std::time::Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", path.display()))?;
    let stdout = child.stdout.take().ok_or("failed to capture stdout")?;
    let stderr = child.stderr.take().ok_or("failed to capture stderr")?;

    let out_task = tokio::spawn(stream_lines(stdout, window.clone(), script.clone()));
    let err_task = tokio::spawn(stream_lines(stderr, window.clone(), script.clone()));

    let waited = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
    let (exit_code, timed_out) = match waited {
        Ok(status) => (
            status.map_err(|e| format!("wait failed: {e}"))?.code(),
            false,
        ),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            (None, true)
        }
    };

    let line_count = out_task.await.unwrap_or(0) + err_task.await.unwrap_or(0);

    Ok(FleetRunResult {
        script,
        args,
        exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        line_count,
        timed_out,
    })
}

/// Count running fleet node processes (`testnet-fleet/bin/qanto-node`).
#[tauri::command]
pub async fn fleet_processes(window: tauri::Window) -> Result<FleetProcesses, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let output = std::process::Command::new("pgrep")
        .arg("-f")
        .arg("testnet-fleet/bin/qanto-node")
        .output()
        .map_err(|e| format!("pgrep failed: {e}"))?;
    let pids: Vec<u32> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect();
    Ok(FleetProcesses {
        running: pids.len() as u32,
        pids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_allowlist_accepts_known_names_only() {
        assert!(script_spec("launch").is_ok());
        assert!(script_spec("bootstrap").is_ok());
        assert!(script_spec("stop").is_ok());
        assert!(script_spec("build").is_ok());
        assert!(script_spec("../../evil.sh").is_err());
        assert!(script_spec("rm").is_err());
    }

    #[test]
    fn script_args_are_restricted() {
        assert!(validate_args("launch", &[]).is_ok());
        assert!(validate_args("launch", &["--wipe".to_string()]).is_err());
        assert!(validate_args("stop", &[]).is_ok());
        assert!(validate_args("build", &[]).is_ok());
        assert!(validate_args("bootstrap", &[]).is_ok());
        assert!(validate_args("bootstrap", &["--wipe".to_string()]).is_ok());
        assert!(validate_args("bootstrap", &["--wipe".to_string(), "--x".to_string()]).is_err());
    }

    #[test]
    fn repo_root_resolves_scripts_dir() {
        let root = repo_root().unwrap();
        assert!(
            root.join(LAUNCH_SCRIPT).is_file(),
            "launch script missing under {}",
            root.display()
        );
        assert!(root.join(BOOTSTRAP_SCRIPT).is_file());
        assert!(root.join(STOP_SCRIPT).is_file());
        assert!(root.join(BUILD_SCRIPT).is_file());
    }

    #[test]
    fn password_file_handling() {
        let dir = std::env::temp_dir().join(format!("qanto-fleet-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".wallet-password");

        assert!(read_password_file(&path).is_err());
        std::fs::write(&path, "secret\n").unwrap();
        assert_eq!(read_password_file(&path).unwrap(), "secret");
        std::fs::write(&path, "   \n").unwrap();
        assert!(read_password_file(&path).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
