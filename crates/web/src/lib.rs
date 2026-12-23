//! Web wallpaper host (`wry`: WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS) and
//! Wallpaper Engine Web API compatibility layer.

pub mod error;
#[cfg(any(windows, target_os = "linux"))]
pub mod host;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub mod macos_host;
#[cfg(any(windows, target_os = "linux"))]
pub mod media_host;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod protocol;
pub mod shim;

pub use error::{Result, WebError};
#[cfg(target_os = "linux")]
pub use host::LinuxMonitorTarget;
#[cfg(any(windows, target_os = "linux"))]
pub use host::{WebIpcMessage, WebWallpaperConfig, WebWallpaperView, resolve_web_wallpaper_input};
#[cfg(target_os = "linux")]
pub use linux::{isolate_audio_streams, pump_events_for};
#[cfg(target_os = "macos")]
pub use macos_host::{WebWallpaperConfig, WebWallpaperView};
#[cfg(windows)]
pub use media_host::MEDIA_PROTOCOL_SCHEME;
#[cfg(any(windows, target_os = "linux"))]
pub use media_host::{MediaWallpaperConfig, MediaWallpaperView, is_image_media_path};
#[cfg(any(windows, target_os = "macos"))]
pub use protocol::{WALLPAPER_PROTOCOL_SCHEME, build_entry_url};
pub use shim::{MediaPlaybackState, MediaPropertiesEvent, MediaThumbnailEvent, MediaTimelineEvent};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-web"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-web");
    }
}
