//! macOS desktop host: borderless `NSWindow`s at the desktop window level, one per display.
//!
//! The public API follows the Linux host.

mod events;
mod frame_link;
mod host;
mod idle;
mod input;
mod monitor;
mod notify;
mod pause;
mod tray;
mod window;

pub use events::wake_main_loop;
pub use frame_link::FrameLink;
pub use host::DesktopHost;
pub use input::ShortClicks;
pub use monitor::enumerate_monitors;
pub use tray::{
    MAX_RECENTS, MacMenuState, MacTrayCommand, MacTrayLabels, PLAYBACK_SPEEDS, SystemTrayIcon,
    TrayLabels,
};
pub use window::WallpaperWindow;

use std::sync::atomic::{AtomicBool, Ordering};

static REVEAL_FADE: AtomicBool = AtomicBool::new(false);

/// How long [`DesktopHost::reveal_windows`] fades the windows in when asked to.
pub const REVEAL_FADE_SECONDS: f64 = 0.7;

/// Makes [`DesktopHost::reveal_windows`] fade hidden windows in over [`REVEAL_FADE_SECONDS`]
/// instead of showing them at once: the wallpaper they replace stays underneath until the
/// manager stops it (#181).
pub fn set_reveal_fade(on: bool) {
    REVEAL_FADE.store(on, Ordering::Relaxed);
}

fn reveal_fade() -> bool {
    REVEAL_FADE.load(Ordering::Relaxed)
}

/// AppKit windows are already DPI aware; kept so callers match the Windows host.
#[must_use]
pub fn enable_per_monitor_dpi_awareness() -> bool {
    true
}

/// macOS manages working sets itself; kept so callers match the Windows host.
pub fn trim_process_working_set() {}

/// See [`trim_process_working_set`].
pub fn trim_webview_children_working_sets() {}
