//! macOS desktop host: borderless `NSWindow`s at the desktop window level, one per display.
//!
//! The public API follows the Linux host.

mod events;
mod frame_link;
mod host;
mod idle;
mod input;
mod monitor;
mod pause;
mod tray;
mod window;

pub use events::wake_main_loop;
pub use frame_link::FrameLink;
pub use host::DesktopHost;
pub use input::ShortClicks;
pub use monitor::enumerate_monitors;
pub use tray::{SystemTrayIcon, TrayLabels};
pub use window::WallpaperWindow;

/// AppKit windows are already DPI aware; kept so callers match the Windows host.
#[must_use]
pub fn enable_per_monitor_dpi_awareness() -> bool {
    true
}

/// macOS manages working sets itself; kept so callers match the Windows host.
pub fn trim_process_working_set() {}

/// See [`trim_process_working_set`].
pub fn trim_webview_children_working_sets() {}
