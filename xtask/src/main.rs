//! Workspace automation tasks (`cargo xtask <command>`).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::thread;
use std::time::{Duration, SystemTime};

mod sync;

fn main() -> ExitCode {
    let task = env::args().nth(1).unwrap_or_else(|| "ci".to_string());
    let result = match task.as_str() {
        "fmt" => run_cargo(&["fmt", "--all"]),
        "fmt-check" => run_cargo(&["fmt", "--all", "--", "--check"]),
        "clippy" => run_clippy(),
        "test" => run_tests(),
        "ci" | "check" => run_ci(),
        "check-removed" => sync::check_removed(),
        "sync-upstream" => sync::sync_upstream(&env::args().skip(2).collect::<Vec<_>>()),
        "dev" => run_dev(env::args().skip(2).collect()),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            eprintln!("Unknown xtask command: {other}");
            print_help();
            Err(())
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(()) => ExitCode::FAILURE,
    }
}

fn run_ci() -> Result<(), ()> {
    sync::check_removed()?;
    run_cargo(&["fmt", "--all", "--", "--check"])?;
    run_clippy()?;
    run_tests()
}

fn run_clippy() -> Result<(), ()> {
    let mut args = vec!["clippy"];
    append_package_selection(&mut args);
    args.extend(["--all-targets", "--", "-D", "warnings"]);
    run_cargo(&args)
}

fn run_tests() -> Result<(), ()> {
    let mut args = vec!["test"];
    append_package_selection(&mut args);
    run_cargo(&args)
}

fn append_package_selection(args: &mut Vec<&str>) {
    if cfg!(target_os = "linux") {
        args.push("--locked");
        // Every crate with a Linux build.
        for package in [
            "frame-pkg",
            "frame-scene",
            "frame-script",
            "frame-render",
            "frame-audio",
            "frame-video",
            "frame-desktop-host",
            "frame-tools",
            "frame-web",
            "frame-ui",
            "xtask",
        ] {
            args.extend(["-p", package]);
        }
    } else if cfg!(target_os = "macos") {
        args.extend(["--locked", "--workspace"]);
    } else {
        args.push("--workspace");
    }
}

fn run_cargo(args: &[&str]) -> Result<(), ()> {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    eprintln!("> {cargo} {}", args.join(" "));
    let status = Command::new(cargo).args(args).status().map_err(|err| {
        eprintln!("Failed to run cargo: {err}");
    })?;
    if status.success() { Ok(()) } else { Err(()) }
}

/// How often `dev` polls the sources.
const DEV_POLL: Duration = Duration::from_millis(500);

/// Rebuilds and restarts `frame-ui` whenever a Rust source under `crates/` changes. The app runs
/// with `FRAME_UI_DEV=1`, so web UI asset edits are picked up live without a rebuild.
fn run_dev(app_args: Vec<String>) -> Result<(), ()> {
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

/// Rust sources, manifests and anything else a build embeds, except the live UI stylesheet.
fn watched_file(rel: &Path) -> bool {
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    !name.starts_with('.') && rel != Path::new("ui/src/macos/platform.css")
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn target_dir(root: &Path) -> PathBuf {
    env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}

fn print_help() {
    let (clippy_help, test_help) = if cfg!(target_os = "linux") {
        (
            "Run strict Clippy on Linux-supported packages (--locked)",
            "Run tests for Linux-supported packages (--locked)",
        )
    } else if cfg!(target_os = "macos") {
        (
            "Run strict Clippy on the workspace (--locked)",
            "Run tests for the workspace (--locked)",
        )
    } else {
        (
            "Run `cargo clippy --workspace --all-targets -- -D warnings`",
            "Run `cargo test --workspace`",
        )
    };
    eprintln!(
        "Usage: cargo xtask <command>\n\n\
         Commands:\n  \
           fmt        Run `cargo fmt --all`\n  \
           fmt-check  Verify formatting without modifying files\n  \
           clippy     {clippy_help}\n  \
           test       {test_help}\n  \
           ci         Run check-removed, fmt-check, clippy, and test (default)\n  \
           check-removed  Fail while a path from xtask/removed-paths.txt is tracked\n  \
           sync-upstream [<ref>]  Merge <ref> (default upstream/main) for a sync PR (ADR 0009)\n  \
           check      Alias for ci\n  \
           dev        macOS: rebuild and restart frame-ui on Rust changes, UI assets live"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_ui_assets_do_not_trigger_a_rebuild() {
        assert!(!watched_dir(Path::new("ui/assets")));
        assert!(!watched_file(Path::new("ui/src/macos/platform.css")));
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
