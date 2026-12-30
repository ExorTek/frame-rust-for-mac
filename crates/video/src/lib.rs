//! Hardware-accelerated video wallpaper playback backed by dynamically loaded
//! LGPL-2.1 `libmpv`: `VideoToolbox` decoding and the OpenGL render API.

pub mod error;
mod macos;
pub mod mpv_ffi;
pub mod player;
mod render_api;
pub mod scaling;

pub use error::{Result, VideoError};
pub use mpv_ffi::MpvLibrary;
pub use mpv_ffi::{
    MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR, MPV_END_FILE_REASON_QUIT,
    MPV_END_FILE_REASON_REDIRECT, MPV_END_FILE_REASON_STOP, MpvEventEndFile, MpvEventKind,
    MpvHandle, candidate_mpv_dll_paths,
};
pub use player::{
    MpvRenderBackend, StreamLoadOptions, VideoPlaybackStats, VideoPlayer, VideoPlayerConfig,
    VideoScalingQuality,
};
pub use scaling::{MpvScalingOptions, VideoScaleMode};

/// Says whether the user asked for the discrete GPU, for players created afterwards.
///
/// No-op on macOS: `VideoToolbox` picks the decoder itself.
pub fn set_high_performance(enabled: bool) {
    let _ = enabled;
}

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
