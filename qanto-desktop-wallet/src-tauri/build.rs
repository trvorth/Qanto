use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn main() {
    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let branch =
        git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty = match git(&["status", "--porcelain"]) {
        Some(_) => "1",
        None => "0",
    };
    let date = git(&["log", "-1", "--format=%cI"]).unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=QANTO_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=QANTO_GIT_BRANCH={branch}");
    println!("cargo:rustc-env=QANTO_GIT_DIRTY={dirty}");
    println!("cargo:rustc-env=QANTO_GIT_DATE={date}");

    tauri_build::build()
}
