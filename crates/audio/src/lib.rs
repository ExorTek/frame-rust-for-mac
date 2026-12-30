//! WASAPI loopback audio capture and FFT spectrum extraction matching
//! Wallpaper Engine's 128-band stereo audio array format.

mod cover;
pub mod fft;
#[cfg_attr(target_os = "macos", path = "macos/media.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "media_unsupported.rs")]
pub mod media;
mod media_types;
#[cfg(target_os = "macos")]
#[path = "macos/mediaremote.rs"]
mod mediaremote;
#[cfg(target_os = "macos")]
#[path = "macos/notify.rs"]
mod notify;
#[cfg(target_os = "macos")]
#[path = "macos/output.rs"]
mod output;
#[cfg(target_os = "macos")]
#[path = "macos/process.rs"]
mod process;
#[cfg(target_os = "macos")]
#[path = "macos/qos.rs"]
pub mod qos;
pub mod sound;
#[cfg(target_os = "macos")]
#[path = "macos/subprocess.rs"]
mod subprocess;
#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "wasapi_unsupported.rs")]
pub mod wasapi;

pub use cover::{CoverColors, MediaCover, is_browser_app_icon, without_player_frame};
pub use fft::{AudioSpectrumSnapshot, BANDS_PER_CHANNEL, FFT_SIZE, SpectrumAnalyzer};
#[cfg(target_os = "linux")]
pub use linux::{OtherAudioMonitor, SmtcMediaMonitor, WasapiLoopbackCapture};
#[cfg(not(target_os = "linux"))]
pub use media::SmtcMediaMonitor;
pub use media::{
    MediaMetadataSnapshot, MediaPlaybackState, MediaSourceFilter, MediaTransportCommand,
};
pub use sound::{SceneSoundPlayer, SoundLayerSpec, SoundPlaybackMode};
#[cfg(not(target_os = "linux"))]
pub use wasapi::{OtherAudioMonitor, WasapiLoopbackCapture};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-audio"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-audio");
    }
}
