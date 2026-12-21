//! macOS desktop host: borderless `NSWindow`s at the desktop window level, one per display.
//!
//! The public API follows the Linux host. Pause detection and cursor input are not implemented
//! yet, so every monitor is reported as active.

mod host;
mod monitor;
mod window;

pub use host::DesktopHost;
pub use monitor::enumerate_monitors;
pub use window::WallpaperWindow;
