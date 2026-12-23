//! Feeds system audio and the current track to the macOS wallpaper runners.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use frame_audio::{
    MediaMetadataSnapshot, MediaPlaybackState as PlaybackState, OtherAudioMonitor,
    SmtcMediaMonitor, WasapiLoopbackCapture,
};
use frame_render::{SceneRenderer, artwork_colors};
use frame_scene::{AppRuleAction, AppSettings};
use frame_web::{
    MediaPlaybackState, MediaPropertiesEvent, MediaThumbnailEvent, MediaTimelineEvent,
    WebWallpaperView,
};

/// Line telling the manager that the audio recording permission looks missing.
pub(crate) const SILENT_LINE: &str = "frame-audio-silent";

/// The audio capture and track monitor of one runner. Each starts only once something asks for it,
/// so that macOS asks for permissions only when a wallpaper uses them.
#[derive(Default)]
pub(crate) struct Feeds {
    capture: Option<WasapiLoopbackCapture>,
    media: Option<SmtcMediaMonitor>,
    media_revision: u64,
    timeline_revision: u64,
    reported_silent: bool,
    artwork_revision: u64,
    /// The last cover sent to pages; `None` until a track had one.
    artwork: Option<MediaThumbnailEvent>,
    /// Views that already have the silent spectrum.
    settled: HashSet<String>,
    /// The runner's frame interval, which the capture analyzes at.
    frame: Duration,
}

impl Feeds {
    /// Feeds for a runner that reads the spectrum once per `frame`.
    pub(crate) fn with_frame_interval(frame: Duration) -> Self {
        Self {
            frame,
            ..Self::default()
        }
    }

    fn want(&mut self, audio: bool, media: bool) {
        if audio && self.capture.is_none() {
            let capture = WasapiLoopbackCapture::start();
            capture.set_frame_interval(self.frame);
            self.capture = Some(capture);
        }
        if media && self.media.is_none() {
            self.media = Some(SmtcMediaMonitor::start());
        }
    }

    /// Stops capturing and polling while every display is paused.
    pub(crate) fn set_paused(&self, paused: bool) {
        if let Some(capture) = &self.capture {
            capture.set_paused(paused);
        }
        if let Some(media) = &self.media {
            media.set_paused(paused);
        }
    }

    fn report_silent_input(&mut self) {
        if !self.reported_silent
            && self
                .capture
                .as_ref()
                .is_some_and(WasapiLoopbackCapture::input_looks_blocked)
        {
            println!("{SILENT_LINE}");
            self.reported_silent = true;
        }
    }

    /// Sends the current track and cover again, for example to a rebuilt renderer.
    pub(crate) fn resend(&mut self) {
        self.media_revision = 0;
        self.artwork_revision = 0;
    }

    pub(crate) fn feed_scene(&mut self, renderer: &SceneRenderer) {
        let thumbnail = renderer.uses_media_thumbnail();
        self.want(renderer.uses_audio(), renderer.uses_media() || thumbnail);
        self.report_silent_input();
        if let Some(capture) = &self.capture {
            renderer.set_audio_spectrum(capture.snapshot());
        }
        if let Some(media) = &self.media
            && let Some(snapshot) = media.snapshot_if_changed(&mut self.media_revision)
        {
            renderer.dispatch_media(&snapshot);
            // Sent only when the cover changes, like `mediaThumbnailChanged` in Wallpaper Engine.
            if thumbnail && snapshot.thumbnail_rev != self.artwork_revision {
                self.artwork_revision = snapshot.thumbnail_rev;
                renderer.dispatch_thumbnail(scene_thumbnail_colors(
                    snapshot.thumbnail_bytes.as_deref(),
                ));
            }
        }
    }

    pub(crate) fn feed_web(&mut self, views: &mut HashMap<String, WebWallpaperView>) {
        self.want(
            views.values().any(WebWallpaperView::wants_audio),
            views.values().any(WebWallpaperView::wants_media),
        );
        self.report_silent_input();
        if let Some(capture) = &self.capture {
            let snapshot = capture.snapshot();
            let bands = snapshot.to_we_web_128();
            for (name, view) in views.iter() {
                if view.is_paused() {
                    self.settled.remove(name);
                    continue;
                }
                // One silent spectrum settles a page's bars; repeating it would be wasted work.
                if !view.wants_audio() || (snapshot.is_silent() && self.settled.contains(name)) {
                    continue;
                }
                log_error(view.push_audio_spectrum(&bands));
                if snapshot.is_silent() {
                    self.settled.insert(name.clone());
                } else {
                    self.settled.remove(name);
                }
            }
        }
        let Some(media) = &self.media else {
            return;
        };
        let changed = media.snapshot_if_changed(&mut self.media_revision);
        let moved = media.timeline_if_changed(&mut self.timeline_revision);
        let mut new_artwork = false;
        if let Some(track) = &changed
            && track.thumbnail_rev != self.artwork_revision
        {
            self.artwork_revision = track.thumbnail_rev;
            // Also sent without a cover, which clears the previous one.
            self.artwork = Some(thumbnail_event(track.thumbnail_bytes.as_deref()));
            new_artwork = true;
        }
        for view in views.values_mut() {
            if view.is_paused() || !view.wants_media() {
                continue;
            }
            let resync = view.take_media_resync_needed();
            if let Some(snapshot) = &changed {
                push_track(view, snapshot);
                if new_artwork || resync {
                    push_artwork(view, self.artwork.as_ref());
                }
            } else if resync {
                push_track(view, &media.latest());
                push_artwork(view, self.artwork.as_ref());
            } else if let Some((position, duration)) = moved {
                log_error(view.push_media_timeline(MediaTimelineEvent { position, duration }));
            }
        }
    }
}

fn push_track(view: &WebWallpaperView, track: &MediaMetadataSnapshot) {
    let state = match track.state {
        PlaybackState::Stopped => MediaPlaybackState::Stopped,
        PlaybackState::Playing => MediaPlaybackState::Playing,
        PlaybackState::Paused => MediaPlaybackState::Paused,
    };
    let properties = MediaPropertiesEvent {
        title: track.title.clone(),
        artist: track.artist.clone(),
        sub_title: track.sub_title.clone(),
        album_title: track.album_title.clone(),
        album_artist: track.album_artist.clone(),
        genres: String::new(),
        content_type: "music".to_string(),
    };
    let timeline = MediaTimelineEvent {
        position: track.position_sec,
        duration: track.duration_sec,
    };
    log_error(view.push_media(&properties, state, timeline));
}

fn push_artwork(view: &WebWallpaperView, artwork: Option<&MediaThumbnailEvent>) {
    if let Some(artwork) = artwork {
        log_error(view.push_media_thumbnail(artwork));
    }
}

/// The cover colors for SceneScript (RGB, 0 to 1), in [`artwork_colors`] order; `None` without a
/// readable cover.
fn scene_thumbnail_colors(cover: Option<&[u8]>) -> Option<[[f32; 3]; 5]> {
    let colors = artwork_colors(cover?)?;
    let mut out = [[0.0; 3]; 5];
    for (slot, hex) in out.iter_mut().zip(&colors) {
        *slot = hex_to_rgb(hex)?;
    }
    Some(out)
}

/// `#RRGGBB` as RGB from 0 to 1.
fn hex_to_rgb(hex: &str) -> Option<[f32; 3]> {
    let digits = hex.strip_prefix('#').filter(|d| d.len() == 6)?;
    let mut rgb = [0.0; 3];
    for (i, channel) in rgb.iter_mut().enumerate() {
        let byte = u8::from_str_radix(digits.get(i * 2..i * 2 + 2)?, 16).ok()?;
        *channel = f32::from(byte) / 255.0;
    }
    Some(rgb)
}

/// The cover as a `data:` URI with its accent colors; an empty URI without a readable cover.
fn thumbnail_event(cover: Option<&[u8]>) -> MediaThumbnailEvent {
    let readable = cover.and_then(|bytes| {
        let mime = match bytes {
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            _ => return None,
        };
        let colors = artwork_colors(bytes)?;
        Some((format!("data:{mime};base64,{}", base64(bytes)), colors))
    });
    let (thumbnail, colors) = readable.unwrap_or_else(|| {
        let colors = ["#000000", "#000000", "#000000", "#FFFFFF", "#FFFFFF"];
        (String::new(), colors.map(String::from))
    });
    let [
        primary_color,
        secondary_color,
        tertiary_color,
        text_color,
        high_contrast_color,
    ] = colors;
    MediaThumbnailEvent {
        thumbnail,
        primary_color,
        secondary_color,
        tertiary_color,
        text_color,
        high_contrast_color,
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(group);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(TABLE[(bits >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

fn log_error(result: frame_web::Result<()>) {
    if let Err(e) = result {
        eprintln!("web wallpaper warning: {e}");
    }
}

/// The "mute when another app plays audio" setting and the apps it never counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OtherAudioSettings {
    pub(crate) enabled: bool,
    /// Bundle IDs of the apps with a Keep Running rule.
    pub(crate) exempt: Vec<String>,
}

impl OtherAudioSettings {
    pub(crate) fn from_settings(settings: &AppSettings) -> Self {
        Self {
            enabled: settings.mute_on_other_audio,
            exempt: settings
                .app_rules
                .iter()
                .filter(|r| r.action == AppRuleAction::KeepRunning)
                .map(|r| r.exe_name.clone())
                .collect(),
        }
    }
}

/// "Mute when another app plays audio", for a wallpaper that has sound.
pub(crate) struct OtherAudioMute {
    enabled: bool,
    exempt: Vec<String>,
    monitor: Option<OtherAudioMonitor>,
}

impl OtherAudioMute {
    /// Listens only when the wallpaper is `audible` and the setting is on.
    pub(crate) fn new(settings: &OtherAudioSettings, audible: bool) -> Self {
        let enabled = audible && settings.enabled;
        let exempt = settings.exempt.clone();
        Self {
            enabled,
            monitor: enabled.then(|| OtherAudioMonitor::start_ignoring(exempt.clone())),
            exempt,
        }
    }

    /// Stops listening to other apps while every display is paused.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if paused {
            self.monitor = None;
        } else if self.enabled && self.monitor.is_none() {
            self.monitor = Some(OtherAudioMonitor::start_ignoring(self.exempt.clone()));
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(OtherAudioMonitor::is_other_app_playing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keep_running_rules_are_exempt_from_other_audio() {
        let rule = |id: &str, action| frame_scene::AppRule {
            exe_name: id.to_string(),
            action,
        };
        let settings = AppSettings {
            mute_on_other_audio: true,
            app_rules: vec![
                rule("com.apple.safari", AppRuleAction::KeepRunning),
                rule("com.apple.music", AppRuleAction::Mute),
                rule("com.apple.textedit", AppRuleAction::Pause),
            ],
            ..AppSettings::default()
        };
        assert_eq!(
            OtherAudioSettings::from_settings(&settings),
            OtherAudioSettings {
                enabled: true,
                exempt: vec!["com.apple.safari".to_string()],
            }
        );
    }

    #[test]
    fn cover_colors_become_scenescript_vectors() {
        assert_eq!(hex_to_rgb("#FF0080"), Some([1.0, 0.0, 128.0 / 255.0]));
        assert_eq!(hex_to_rgb("#000000"), Some([0.0; 3]));
        assert_eq!(hex_to_rgb("FF0080"), None);
        assert_eq!(hex_to_rgb("#FF00"), None);
        assert_eq!(hex_to_rgb("#GG0000"), None);
        assert_eq!(scene_thumbnail_colors(None), None);
        assert_eq!(scene_thumbnail_colors(Some(b"not an image")), None);
    }

    #[test]
    fn base64_pads_like_rfc_4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }

    #[test]
    fn an_unreadable_cover_clears_the_thumbnail() {
        for cover in [
            None,
            Some(&b"not an image"[..]),
            Some(&[0xff, 0xd8, 0xff][..]),
        ] {
            let event = thumbnail_event(cover);
            assert_eq!(event.thumbnail, "");
            assert_eq!(event.text_color, "#FFFFFF");
        }
    }
}
