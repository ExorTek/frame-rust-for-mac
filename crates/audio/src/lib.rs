//! WASAPI loopback audio capture and FFT spectrum extraction matching
//! Wallpaper Engine's 128-band stereo audio array format.

mod cover;
pub mod fft;
#[path = "macos/media.rs"]
pub mod media;
mod media_types;
#[path = "macos/mediaremote.rs"]
mod mediaremote;
#[path = "macos/notify.rs"]
mod notify;
#[path = "macos/output.rs"]
mod output;
#[path = "macos/process.rs"]
mod process;
#[path = "macos/qos.rs"]
pub mod qos;
pub mod sound;
#[path = "macos/subprocess.rs"]
mod subprocess;
#[path = "macos/mod.rs"]
pub mod wasapi;

pub use cover::{CoverColors, MediaCover, is_browser_app_icon, without_player_frame};
pub use fft::{AudioSpectrumSnapshot, BANDS_PER_CHANNEL, FFT_SIZE, SpectrumAnalyzer};
pub use media::SmtcMediaMonitor;
pub use media::{
    MediaMetadataSnapshot, MediaPlaybackState, MediaSourceFilter, MediaTransportCommand,
};
pub use sound::{SceneSoundPlayer, SoundLayerSpec, SoundPlaybackMode};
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
