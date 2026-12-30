//! Web wallpaper host (`wry`: WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS) and
//! Wallpaper Engine Web API compatibility layer.

pub mod error;
pub mod macos;
pub mod protocol;
pub mod shim;

pub use error::{Result, WebError};
pub use macos::host::{WebWallpaperConfig, WebWallpaperView};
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
