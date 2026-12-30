//! macOS desktop wallpaper window hosting (desktop-level windows, multi-monitor lifecycle,
//! fullscreen/battery pause, and input forwarding).

pub mod error;
pub mod input;
pub mod monitor;
pub mod pause;

mod macos;

pub use error::{DesktopHostError, Result};
pub use input::{CursorSnapshot, project_cursor_to_monitors};
pub use monitor::{DEFAULT_DPI, MonitorInfo, MonitorTopologyDiff, PixelRect};
pub use pause::{
    AppPauseRule, AppRuleBehavior, FullscreenPauseScope, PausePolicy, PauseReason, PauseSignals,
    evaluate_app_rule_mute, evaluate_pause_states, evaluate_window_mute,
};

pub use macos::{
    DesktopHost, FrameLink, MAX_RECENTS, MacMenuState, MacTrayCommand, MacTrayLabels,
    PLAYBACK_SPEEDS, REVEAL_FADE_SECONDS, ShortClicks, SystemTrayIcon, TrayLabels, WallpaperWindow,
    enable_per_monitor_dpi_awareness, enumerate_monitors, set_reveal_fade,
    trim_process_working_set, trim_webview_children_working_sets, wake_main_loop,
};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// High-level events produced by [`DesktopHost::poll_events`].
#[derive(Debug, Default)]
pub struct HostFrameEvents {
    /// Monitor topology diff (if displays were added, resized, DPI-changed, or removed).
    pub topology_diff: MonitorTopologyDiff,
    /// `true` if `explorer.exe` restarted and all wallpaper windows were re-embedded.
    pub explorer_reattached: bool,
    /// Latest cursor snapshot if the cursor moved or changed monitor.
    pub cursor: Option<CursorSnapshot>,
    /// Current per-monitor pause reasons keyed by monitor device name.
    pub pause_states: Arc<HashMap<String, PauseReason>>,
    /// `true` if a user-defined per-app rule requests muting audio while the current foreground
    /// application is active.
    pub app_rule_mute: bool,
    /// `true` while a fullscreen or maximized window on any monitor silences the wallpaper.
    pub window_mute: bool,
    /// `true` if `WM_QUIT` was received.
    pub quit_requested: bool,
}

impl HostFrameEvents {
    /// Returns `true` if every monitor in `pause_states` is currently paused.
    #[must_use]
    pub fn all_monitors_paused(&self) -> bool {
        !self.pause_states.is_empty() && self.pause_states.values().all(|r| r.is_paused())
    }
}

/// Configuration for [`DesktopHost`].
#[derive(Debug, Clone)]
pub struct DesktopHostConfig {
    /// Composition style applied to child wallpaper windows on Windows 11 24H2.
    pub composition_hint: SurfaceCompositionHint,
    /// Fullscreen / battery saver / lock-screen pause policy.
    pub pause_policy: PausePolicy,
    /// Enable primary-button input (background Raw Input on Windows, exposed layer-shell surfaces on Linux).
    /// On macOS it also gates cursor sampling: off, `HostFrameEvents::cursor` is always `None`.
    pub enable_raw_mouse_input: bool,
    /// Use a synthetic 24H2 host window instead of live Explorer `Progman` (for tests/sandboxes).
    pub synthetic_host: bool,
    /// Optional Windows display device name (e.g. `\\.\DISPLAY1`) to bind only one monitor
    /// when running independent per-monitor wallpaper workers.
    pub target_monitor: Option<String>,
    /// Keep newly created embedded windows hidden until [`DesktopHost::reveal_windows`] is called
    /// after frame 1 presents, eliminating empty desktop flashes during wallpaper transitions.
    pub start_hidden: bool,
    /// Stretch a single virtual-desktop-spanning wallpaper window across all connected displays.
    pub span_all_monitors: bool,
}

impl Default for DesktopHostConfig {
    fn default() -> Self {
        Self {
            composition_hint: SurfaceCompositionHint::DirectCompositionChild,
            pause_policy: PausePolicy::default(),
            enable_raw_mouse_input: false,
            synthetic_host: false,
            target_monitor: None,
            start_hidden: false,
            span_all_monitors: false,
        }
    }
}

/// Presentation surface hint controlling extended styles when embedding a child HWND.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceCompositionHint {
    /// Classic GDI or `DxgiFromHwnd` swapchain; adds `WS_EX_LAYERED` + opaque alpha on 24H2.
    LayeredChild,
    /// DirectComposition (`wgpu` `DxgiFromVisual` / `CreateSwapChainForComposition`);
    /// uses `WS_EX_NOREDIRECTIONBITMAP` (or `WS_EX_LAYERED` fallback if requested).
    DirectCompositionChild,
}

/// User action triggered from the Windows system tray icon menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// User clicked "Open frame-rust" or double-clicked the tray icon in UI mode.
    OpenUi,
    /// User clicked "Next Wallpaper" in UI mode.
    NextWallpaper,
    /// User clicked "Next Playlist" (offered once a playlist has wallpapers).
    NextPlaylist,
    /// User clicked "Pause Wallpaper" / "Resume Wallpaper".
    TogglePause,
    /// User clicked "Mute Audio" / "Unmute Audio".
    ToggleMute,
    /// User clicked "Reload Wallpaper".
    Reload,
    /// User clicked "Exit frame-rust".
    Exit,
    /// A menu action that exists only in the macOS menu bar menu.
    Mac(MacTrayCommand),
}

/// Live Win32 verification state of an embedded `WallpaperWindow`.
#[derive(Debug, Clone)]
pub struct EmbeddedWindowInspection {
    /// Window handle.
    pub hwnd: isize,
    /// Reported parent HWND (`Progman` or `WorkerW`).
    pub parent: Option<isize>,
    /// Sibling window immediately in front in Z-order (expected: `SHELLDLL_DefView` on 24H2).
    pub prev_in_z_order: Option<isize>,
    /// Actual screen bounds reported by `GetWindowRect`.
    pub screen_rect: Option<PixelRect>,
}

/// Configuration for launching and embedding an Application wallpaper executable.
#[derive(Debug, Clone)]
pub struct AppWallpaperConfig {
    /// Path to the executable (`.exe`).
    pub executable: PathBuf,
    /// Optional working directory (defaults to executable's parent directory).
    pub working_dir: Option<PathBuf>,
    /// Optional command-line arguments passed to the application.
    pub args: Vec<String>,
    /// Maximum time to wait for the child process to create a visible top-level window.
    pub window_discover_timeout: Duration,
}

impl AppWallpaperConfig {
    /// Creates a config targeting `executable` with a 5-second window discovery timeout.
    #[must_use]
    pub fn new(executable: PathBuf) -> Self {
        Self {
            working_dir: executable.parent().map(Path::to_path_buf),
            executable,
            args: Vec::new(),
            window_discover_timeout: Duration::from_secs(5),
        }
    }
}

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-desktop-host"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-desktop-host");
    }
}
