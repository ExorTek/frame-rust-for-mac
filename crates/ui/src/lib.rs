//! Desktop GUI application (`frame-ui`) built on an `NSWindow` + on-demand
//! `WKWebView` (`wry`), Wallpaper Engine–inspired library browser, dynamic `project.json`
//! property inspector, multi-monitor display map, system tray integration, and an
//! isolated background wallpaper worker supervisor.

pub mod app;
pub mod archive;
#[path = "macos/autostart.rs"]
pub mod autostart;
pub mod browse;
pub mod catalog;
#[path = "macos/hotkeys.rs"]
pub mod hotkeys;
pub mod i18n;
#[path = "macos/instance.rs"]
pub mod instance;
pub mod ipc;
mod paste;
pub mod protocol;
/// Recent wallpapers of the menu bar menu.
mod recents;
mod settings_diff;
pub mod sources;
#[path = "macos/static_wallpaper.rs"]
pub mod static_wallpaper;
/// Which wallpapers are favorites on Steam.
pub mod steam_favorites;
pub mod supervisor;
pub mod trial;
pub mod updater;
/// Folders and playlists out of Wallpaper Engine.
pub mod we_import;
#[path = "macos/window.rs"]
pub mod window;
pub mod workshop;
pub mod youtube;

/// `creation_flags` hides console windows on Windows; there is nothing to hide on macOS.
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

#[path = "macos/platform.rs"]
mod platform;

/// UI dev mode: assets from the source tree and live reload (`FRAME_UI_DEV=1`).
#[cfg(debug_assertions)]
#[path = "macos/dev_assets.rs"]
mod dev_assets;

#[path = "macos/worker.rs"]
mod macos_worker;

/// CPU, memory and GPU use for the menu bar menu.
#[path = "macos/usage.rs"]
mod macos_usage;

/// Recently shown wallpapers for the menu bar menu.
#[path = "macos/recents.rs"]
mod macos_recents;

/// Running apps for the per-app rule picker.
#[path = "macos/running_apps.rs"]
pub mod running_apps;

#[path = "macos/curl.rs"]
pub(crate) mod curl;

/// Steam sign-in and Workshop downloads through DepotDownloader (ADR 0008).
#[path = "macos/steam.rs"]
pub mod steam;

/// Root of per-user app data: `~/Library/Application Support` on macOS.
pub(crate) fn local_app_data() -> Option<std::path::PathBuf> {
    frame_scene::macos::paths::app_support()
}

/// Returns the per-user diagnostics log directory (`%LOCALAPPDATA%\frame-rust\logs`, or
/// `~/Library/Logs/frame-rust` on macOS).
#[must_use]
pub fn logs_dir() -> std::path::PathBuf {
    let logs = frame_scene::macos::paths::logs().map(|p| p.join("frame-rust"));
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
