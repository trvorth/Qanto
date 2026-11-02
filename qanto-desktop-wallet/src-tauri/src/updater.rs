//! Git-driven wallet updates: reports build provenance, checks `origin` for new
//! commits (fetch only — never touching the working tree), and applies updates
//! by running the allowlisted `Scripts/wallet-update.sh`. The script rebuilds
//! the node + wallet, reinstalls the app bundle, and the frontend offers a
//! relaunch. Local uncommitted work is never stashed or discarded.

use std::{path::Path, process::Stdio, time::Duration};

use serde::Serialize;
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

#[derive(Serialize)]
pub struct BuildInfo {
    pub version: String,
    pub commit: String,
    pub branch: String,
    pub dirty: bool,
    pub commit_date: String,
}

#[derive(Serialize)]
pub struct UpdateCommit {
    pub hash: String,
    pub subject: String,
}

#[derive(Serialize)]
pub struct UpdateCheck {
    pub branch: String,
    pub upstream: String,
    pub behind: u64,
    pub ahead: u64,
    pub dirty: u64,
    pub incoming: Vec<UpdateCommit>,
    pub fetch_error: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct UpdateRunLine {
    pub line: String,
}

#[derive(Serialize)]
pub struct UpdateRunResult {
    pub mode: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub line_count: u64,
    pub timed_out: bool,
}

const UPDATE_SCRIPT: &str = "Scripts/wallet-update.sh";

fn repo_root() -> Result<std::path::PathBuf, String> {
    if let Ok(path) = std::env::var("QANTO_REPO") {
        return Ok(std::path::PathBuf::from(path));
    }
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("cannot resolve repo root from {}", manifest_dir.display()))
}

fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("git {args:?} failed to spawn: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git {args:?} exited with {}", output.status)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[tauri::command]
pub fn get_build_info(window: tauri::Window) -> Result<BuildInfo, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    Ok(BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        commit: env!("QANTO_GIT_COMMIT").to_string(),
        branch: env!("QANTO_GIT_BRANCH").to_string(),
        dirty: env!("QANTO_GIT_DIRTY") == "1",
        commit_date: env!("QANTO_GIT_DATE").to_string(),
    })
}

/// Fetches `origin` (read-only) and reports how far the checkout is behind or
/// ahead, plus the incoming commit subjects. Never modifies the working tree.
#[tauri::command]
pub async fn check_for_updates(window: tauri::Window) -> Result<UpdateCheck, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    let root = repo_root()?;

    let branch = git_output(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let upstream = git_output(
        &root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .unwrap_or_else(|_| format!("origin/{branch}"));

    let mut fetch_error = None;
    let remote = upstream.split('/').next().unwrap_or("origin");
    let fetched = tokio::time::timeout(
        Duration::from_secs(45),
        tokio::process::Command::new("git")
            .args(["fetch", "--quiet", remote])
            .current_dir(&root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await;

    match fetched {
        Ok(Ok(out)) if out.status.success() => {}
        Ok(Ok(out)) => {
            fetch_error = Some(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(Err(e)) => fetch_error = Some(format!("git fetch failed to spawn: {e}")),
        Err(_) => fetch_error = Some("git fetch timed out after 45s".to_string()),
    }

    let count = |range: &str| -> u64 {
        git_output(&root, &["rev-list", "--count", range])
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    };
    let behind = count(&format!("HEAD..{upstream}"));
    let ahead = count(&format!("{upstream}..HEAD"));

    let dirty = git_output(&root, &["status", "--porcelain"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u64)
        .unwrap_or(0);

    let mut incoming = Vec::new();
    if behind > 0 {
        if let Ok(log) = git_output(
            &root,
            &[
                "log",
                "--oneline",
                "--no-decorate",
                "-8",
                &format!("HEAD..{upstream}"),
            ],
        ) {
            for line in log.lines() {
                if let Some((hash, subject)) = line.split_once(' ') {
                    incoming.push(UpdateCommit {
                        hash: hash.to_string(),
                        subject: subject.to_string(),
                    });
                }
            }
        }
    }

    Ok(UpdateCheck {
        branch,
        upstream,
        behind,
        ahead,
        dirty,
        incoming,
        fetch_error,
    })
}

async fn stream_lines<R: AsyncRead + Unpin>(reader: R, window: tauri::Window) -> u64 {
    let mut lines = BufReader::new(reader).lines();
    let mut count = 0u64;
    while let Ok(Some(line)) = lines.next_line().await {
        count += 1;
        let _ = window.emit("update-run-line", UpdateRunLine { line });
    }
    count
}

/// Runs `Scripts/wallet-update.sh <mode>` (`pull` | `rebuild`), streaming
/// output as `update-run-line` events. On success the new bundle is installed
/// but not yet running — the frontend offers a relaunch.
#[tauri::command]
pub async fn apply_update(window: tauri::Window, mode: String) -> Result<UpdateRunResult, String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    if mode != "pull" && mode != "rebuild" {
        return Err(format!(
            "unknown update mode {mode:?}: expected pull or rebuild"
        ));
    }

    let root = repo_root()?;
    let path = root.join(UPDATE_SCRIPT);
    if !path.is_file() {
        return Err(format!("script not found: {}", path.display()));
    }

    let started = std::time::Instant::now();
    let mut child = tokio::process::Command::new("bash")
        .arg(&path)
        .arg(&mode)
        .current_dir(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", path.display()))?;
    let stdout = child.stdout.take().ok_or("failed to capture stdout")?;
    let stderr = child.stderr.take().ok_or("failed to capture stderr")?;

    let out_task = tokio::spawn(stream_lines(stdout, window.clone()));
    let err_task = tokio::spawn(stream_lines(stderr, window.clone()));

    let waited = tokio::time::timeout(Duration::from_secs(3600), child.wait()).await;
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

    Ok(UpdateRunResult {
        mode,
        exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        line_count,
        timed_out,
    })
}

/// Relaunch the installed app bundle: spawn a detached helper that reopens
/// `/Applications/qanto.app` after this process exits, then exit.
#[tauri::command]
pub fn relaunch_wallet(app: tauri::AppHandle, window: tauri::Window) -> Result<(), String> {
    if window.label() != "main" {
        return Err("unauthorized caller".to_string());
    }
    std::process::Command::new("bash")
        .arg("-c")
        .arg("sleep 1; open -a /Applications/qanto.app")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn relaunch helper: {e}"))?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_info_constants_are_embedded() {
        assert!(!env!("QANTO_GIT_COMMIT").is_empty());
        assert!(!env!("QANTO_GIT_BRANCH").is_empty());
    }

    #[test]
    fn repo_root_resolves_update_script() {
        let root = repo_root().unwrap();
        assert!(
            root.join(UPDATE_SCRIPT).is_file(),
            "update script missing under {}",
            root.display()
        );
    }

    #[test]
    fn git_output_reports_errors_without_panicking() {
        let root = repo_root().unwrap();
        assert!(git_output(&root, &["rev-parse", "HEAD"]).is_ok());
        assert!(git_output(&root, &["rev-parse", "definitely-not-a-ref"]).is_err());
    }
}
