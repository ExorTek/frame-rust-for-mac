//! `cargo xtask dev` (macOS): rebuilds and restarts `frame-ui` on Rust changes, UI assets live.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, SystemTime};

use crate::run_cargo;

/// How often `dev` polls the sources.
const DEV_POLL: Duration = Duration::from_millis(500);

/// Rebuilds and restarts `frame-ui` whenever a Rust source under `crates/` changes. The app runs
/// with `FRAME_UI_DEV=1`, so web UI asset edits are picked up live without a rebuild.
pub(crate) fn run_dev(app_args: Vec<String>) -> Result<(), ()> {
    if !cfg!(target_os = "macos") {
        eprintln!("`cargo xtask dev` runs on macOS only.");
        return Err(());
    }
    let root = workspace_root();
    let crates = root.join("crates");
    let app = target_dir(&root).join("debug").join("frame-ui");
    let mut sources = snapshot(&crates);
    let mut child = None;
    loop {
        if build_dev().is_ok() {
            stop(&mut child);
            child = start(&app, &app_args);
        } else if child.is_some() {
            eprintln!("dev: build failed; the old app keeps running.");
        }
        eprintln!("dev: watching {} (Ctrl+C to stop)", crates.display());
        sources = wait_for_change(&crates, sources, &mut child);
    }
}

fn build_dev() -> Result<(), ()> {
    run_cargo(&["build", "-p", "frame-ui", "-p", "frame-tools"])
}

fn start(app: &Path, args: &[String]) -> Option<Child> {
    eprintln!("dev: starting {}", app.display());
    match Command::new(app)
        .args(args)
        .env("FRAME_UI_DEV", "1")
        .spawn()
    {
        Ok(child) => Some(child),
        Err(err) => {
            eprintln!("dev: cannot start {}: {err}", app.display());
            None
        }
    }
}

/// Stops the running app. Its workers exit when their stdin pipe closes.
fn stop(child: &mut Option<Child>) {
    if let Some(mut old) = child.take() {
        let _ = old.kill();
        let _ = old.wait();
    }
}

/// Waits until the watched sources change and then stay unchanged for one poll.
fn wait_for_change(
    crates: &Path,
    old: BTreeMap<PathBuf, SystemTime>,
    child: &mut Option<Child>,
) -> BTreeMap<PathBuf, SystemTime> {
    loop {
        thread::sleep(DEV_POLL);
        if let Some(running) = child
            && let Ok(Some(status)) = running.try_wait()
        {
            eprintln!("dev: the app exited ({status}); waiting for a change.");
            *child = None;
        }
        let mut now = snapshot(crates);
        if now == old {
            continue;
        }
        // Editors and formatters write in bursts: wait for the tree to settle.
        loop {
            thread::sleep(DEV_POLL);
            let next = snapshot(crates);
            if next == now {
                return now;
            }
            now = next;
        }
    }
}

/// Modification times of every watched file under `crates/`.
fn snapshot(crates: &Path) -> BTreeMap<PathBuf, SystemTime> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![crates.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(rel) = path.strip_prefix(crates) else {
                continue;
            };
            if meta.is_dir() {
                if watched_dir(rel) {
                    dirs.push(path);
                }
            } else if watched_file(rel)
                && let Ok(mtime) = meta.modified()
            {
                out.insert(rel.to_path_buf(), mtime);
            }
        }
    }
    out
}

/// Skips hidden and build folders, and the UI assets that dev mode reads live.
fn watched_dir(rel: &Path) -> bool {
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    !name.starts_with('.') && name != "target" && rel != Path::new("ui/assets")
}

/// Rust sources, manifests and anything else a build embeds, except the live macOS UI assets.
fn watched_file(rel: &Path) -> bool {
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    !name.starts_with('.')
        && rel != Path::new("ui/src/macos/platform.css")
        && rel != Path::new("ui/src/macos/platform.js")
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn target_dir(root: &Path) -> PathBuf {
    env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_ui_assets_do_not_trigger_a_rebuild() {
        assert!(!watched_dir(Path::new("ui/assets")));
        assert!(!watched_file(Path::new("ui/src/macos/platform.css")));
        assert!(!watched_file(Path::new("ui/src/macos/platform.js")));
        assert!(!watched_dir(Path::new("ui/target")));
        assert!(!watched_file(Path::new("ui/src/.app.rs.swp")));
    }

    #[test]
    fn rust_sources_and_manifests_trigger_a_rebuild() {
        assert!(watched_dir(Path::new("ui/src")));
        assert!(watched_file(Path::new("ui/src/app.rs")));
        assert!(watched_file(Path::new("ui/Cargo.toml")));
        assert!(watched_file(Path::new("render/src/shaders/blit.wgsl")));
    }

    #[test]
    fn snapshot_sees_the_workspace_sources() {
        let crates = workspace_root().join("crates");
        let files = snapshot(&crates);
        assert!(files.contains_key(Path::new("ui/src/app.rs")));
        assert!(!files.keys().any(|p| p.starts_with("ui/assets")));
    }
}
