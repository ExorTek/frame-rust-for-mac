//! Hardware-accelerated video wallpaper playback backed by dynamically loaded
//! LGPL-2.1 `libmpv`: D3D11VA zero-copy on Windows, the OpenGL render API on Linux and macOS.

pub mod error;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos")),
    path = "mpv_unsupported.rs"
)]
pub mod mpv_ffi;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod player;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod render_api;
pub mod scaling;

pub use error::{Result, VideoError};
pub use mpv_ffi::MpvLibrary;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub use mpv_ffi::{
    MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR, MPV_END_FILE_REASON_QUIT,
    MPV_END_FILE_REASON_REDIRECT, MPV_END_FILE_REASON_STOP, MpvEventEndFile, MpvEventKind,
    MpvHandle, candidate_mpv_dll_paths,
};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub use player::{
    MpvRenderBackend, StreamLoadOptions, VideoPlaybackStats, VideoPlayer, VideoPlayerConfig,
    VideoScalingQuality,
};
pub use scaling::{MpvScalingOptions, VideoScaleMode};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-video"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-video");
    }
}
