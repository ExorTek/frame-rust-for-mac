//! System audio through Core Audio process taps (macOS 14.2+). The type names match the Windows
//! module so the wallpaper runners are shared.

mod capture;
mod hal;
mod other_audio;

pub use capture::WasapiLoopbackCapture;
pub use other_audio::OtherAudioMonitor;
