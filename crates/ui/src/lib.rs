//! Desktop GUI application (`frame-ui`) built on a native Win32 window + on-demand
//! WebView2 (`wry`), Wallpaper Engine–inspired library browser, dynamic `project.json`
//! property inspector, multi-monitor display map, system tray integration, and an
//! isolated background wallpaper worker supervisor.

#![cfg(any(windows, target_os = "macos"))]

pub mod app;
pub mod archive;
#[cfg_attr(target_os = "macos", path = "macos/autostart.rs")]
pub mod autostart;
pub mod catalog;
#[cfg_attr(target_os = "macos", path = "macos/hotkeys.rs")]
pub mod hotkeys;
pub mod i18n;
#[cfg_attr(target_os = "macos", path = "macos/instance.rs")]
pub mod instance;
pub mod ipc;
pub mod protocol;
pub mod sources;
#[cfg_attr(target_os = "macos", path = "macos/static_wallpaper.rs")]
pub mod static_wallpaper;
pub mod supervisor;
pub mod updater;
#[cfg_attr(target_os = "macos", path = "macos/window.rs")]
pub mod window;
pub mod workshop;
pub mod youtube;

/// `creation_flags` hides console windows on Windows; there is nothing to hide elsewhere.
#[cfg(not(windows))]
pub(crate) mod process {
    pub(crate) trait CommandExt {
        fn creation_flags(&mut self, flags: u32) -> &mut Self;
    }

    impl CommandExt for std::process::Command {
        fn creation_flags(&mut self, _flags: u32) -> &mut Self {
            self
        }
    }
}

#[cfg(target_os = "macos")]
#[path = "macos/platform.rs"]
mod platform;

/// UI dev mode: assets from the source tree and live reload (`FRAME_UI_DEV=1`).
#[cfg(all(target_os = "macos", debug_assertions))]
#[path = "macos/dev_assets.rs"]
mod dev_assets;

#[cfg(target_os = "macos")]
#[path = "macos/worker.rs"]
mod macos_worker;

/// Running apps for the per-app rule picker.
#[cfg(target_os = "macos")]
#[path = "macos/running_apps.rs"]
pub mod running_apps;

#[cfg(target_os = "macos")]
#[path = "macos/curl.rs"]
pub(crate) mod curl;

/// Steam sign-in and Workshop downloads through DepotDownloader (ADR 0008).
#[cfg(target_os = "macos")]
#[path = "macos/steam.rs"]
pub mod steam;

/// Root of per-user app data: `%LOCALAPPDATA%` on Windows.
#[cfg(windows)]
pub(crate) fn local_app_data() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
}

/// Root of per-user app data: `~/Library/Application Support` on macOS.
#[cfg(target_os = "macos")]
pub(crate) fn local_app_data() -> Option<std::path::PathBuf> {
    frame_scene::macos_paths::app_support()
}

/// Returns the per-user diagnostics log directory (`%LOCALAPPDATA%\frame-rust\logs`, or
/// `~/Library/Logs/frame-rust` on macOS).
#[must_use]
pub fn logs_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    let logs = local_app_data().map(|p| p.join("frame-rust").join("logs"));
    #[cfg(target_os = "macos")]
    let logs = frame_scene::macos_paths::logs().map(|p| p.join("frame-rust"));
    logs.unwrap_or_else(|| std::env::temp_dir().join("frame-rust").join("logs"))
}

pub use app::{UiApp, UiAppConfig};
pub use supervisor::{SupervisorStatus, WallpaperSupervisor};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-ui"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-ui");
    }
}
