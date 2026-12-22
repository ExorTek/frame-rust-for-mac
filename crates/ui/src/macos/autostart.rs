//! Start at login through a per-user `LaunchAgent`, with the same API as the registry module.

use std::path::{Path, PathBuf};

const LABEL: &str = "io.github.exortek.frame-rust";

fn agent_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    home.is_absolute()
        .then(|| home.join(format!("Library/LaunchAgents/{LABEL}.plist")))
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn agent_plist(exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#,
        escape_xml(exe)
    )
}

/// The executable named by a plist written by [`agent_plist`].
fn agent_exe(plist: &str) -> Option<PathBuf> {
    let arguments = plist.split("<key>ProgramArguments</key>").nth(1)?;
    let first = arguments.split("<string>").nth(1)?;
    let exe = first.split("</string>").next()?;
    Some(PathBuf::from(unescape_xml(exe)))
}

fn write_agent(agent: &Path, exe: &Path) -> Result<(), String> {
    let exe = exe
        .to_str()
        .ok_or("the executable path is not valid UTF-8")?;
    if let Some(dir) = agent.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create LaunchAgents: {e}"))?;
    }
    std::fs::write(agent, agent_plist(exe))
        .map_err(|e| format!("cannot write {}: {e}", agent.display()))
}

fn points_to_existing_exe(agent: &Path) -> bool {
    std::fs::read_to_string(agent)
        .ok()
        .and_then(|plist| agent_exe(&plist))
        .is_some_and(|exe| exe.is_file())
}

/// Returns `true` if the agent exists and its executable does too.
#[must_use]
pub fn is_autostart_enabled() -> bool {
    agent_path().is_some_and(|agent| points_to_existing_exe(&agent))
}

/// Executable inside a bundle: `<name>.app/Contents/MacOS/<exe>`.
fn is_bundled_exe(exe: &Path) -> bool {
    let mut parts = exe.components().rev().skip(1).map(|c| c.as_os_str());
    parts.next().is_some_and(|c| c == "MacOS")
        && parts.next().is_some_and(|c| c == "Contents")
        && parts
            .next()
            .and_then(|c| c.to_str())
            .is_some_and(|c| c.ends_with(".app"))
}

/// The agent should move to `current`: its executable is gone, or it starts the bundle of an
/// older release (`frame-rust.app`, renamed `Frame Rust.app`) while `current` is a bundle too.
/// A development build never takes over the agent of an installed bundle.
fn should_repoint(target: Option<&Path>, current: &Path) -> bool {
    let Some(target) = target.filter(|t| t.is_file()) else {
        return true;
    };
    let legacy = target.ends_with("frame-rust.app/Contents/MacOS/frame-rust");
    legacy && target != current && is_bundled_exe(current)
}

/// Never creates the agent on its own; only repoints one whose executable is gone or that starts
/// the bundle of an older release.
pub fn reconcile_autostart_on_launch() -> bool {
    let Some(agent) = agent_path().filter(|a| a.is_file()) else {
        return false;
    };
    let target = std::fs::read_to_string(&agent)
        .ok()
        .and_then(|plist| agent_exe(&plist));
    if let Ok(exe) = std::env::current_exe()
        && should_repoint(target.as_deref(), &exe)
    {
        let _ = write_agent(&agent, &exe);
    }
    points_to_existing_exe(&agent)
}

/// Writes or removes the agent; takes effect at the next login.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let agent = agent_path().ok_or("HOME is not set")?;
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate frame-rust executable path: {e}"))?;
        return write_agent(&agent, &exe);
    }
    match std::fs::remove_file(&agent) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot remove {}: {e}", agent.display()))
        }
        _ => Ok(()),
    }
}

/// Windows Task Manager has no counterpart here.
#[must_use]
pub fn is_task_manager_startup_disabled() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_round_trips_a_path_with_xml_characters() {
        let exe = "/Applications/a <b> & c/frame-ui";
        let plist = agent_plist(exe);
        assert!(plist.contains("a &lt;b&gt; &amp; c"));
        assert!(plist.contains("<string>--minimized</string>"));
        assert_eq!(agent_exe(&plist), Some(PathBuf::from(exe)));
    }

    #[test]
    fn bundled_exe_is_recognized() {
        assert!(is_bundled_exe(Path::new(
            "/Applications/Frame Rust.app/Contents/MacOS/frame-rust"
        )));
        assert!(!is_bundled_exe(Path::new("/repo/target/debug/frame-ui")));
        assert!(!is_bundled_exe(Path::new("/x/Contents/MacOS/frame-rust")));
    }

    #[test]
    fn missing_target_is_repointed() {
        let current = Path::new("/repo/target/debug/frame-ui");
        assert!(should_repoint(None, current));
        assert!(should_repoint(
            Some(Path::new(
                "/nonexistent/frame-rust.app/Contents/MacOS/frame-rust"
            )),
            current
        ));
    }

    #[test]
    fn legacy_bundle_moves_only_to_a_bundle() {
        let dir = std::env::temp_dir().join(format!("frame-autostart-{}", std::process::id()));
        let old = dir.join("frame-rust.app/Contents/MacOS/frame-rust");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"").unwrap();
        let new = Path::new("/Applications/Frame Rust.app/Contents/MacOS/frame-rust");
        let dev = Path::new("/repo/target/debug/frame-ui");
        assert!(should_repoint(Some(&old), new));
        assert!(!should_repoint(Some(&old), dev));
        assert!(!should_repoint(Some(&old), &old));
        let other = dir.join("frame-ui");
        std::fs::write(&other, b"").unwrap();
        assert!(!should_repoint(Some(&other), new));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
