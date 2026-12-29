//! Feeds system audio and the current track to the macOS wallpaper runners.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use frame_audio::{
    MediaMetadataSnapshot, MediaPlaybackState as PlaybackState, OtherAudioMonitor,
    SceneSoundPlayer, SmtcMediaMonitor, SoundLayerSpec, WasapiLoopbackCapture,
};
use frame_render::{GpuContext, SceneRenderer, ScriptSoundOp, artwork_colors};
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
    /// `false` when the user turned off "Wallpapers react to sound": nothing is recorded.
    hears_sound: bool,
}

impl Feeds {
    /// Feeds for a runner that reads the spectrum once per `frame`. Without `hears_sound`
    /// (`AppSettings::sound_reaction_off`) the system audio is never recorded.
    pub(crate) fn with_frame_interval(frame: Duration, hears_sound: bool) -> Self {
        Self {
            frame,
            hears_sound,
            ..Self::default()
        }
    }

    fn want(&mut self, audio: bool, media: bool) {
        if audio && self.hears_sound && self.capture.is_none() {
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

    pub(crate) fn feed_scene(&mut self, renderer: &mut SceneRenderer, gpu: &GpuContext) {
        self.want(renderer.uses_audio(), renderer.uses_media());
        self.report_silent_input();
        if let Some(capture) = &self.capture {
            renderer.set_audio_spectrum(capture.snapshot());
        }
        if let Some(media) = &self.media
            && let Some(snapshot) = media.snapshot_if_changed(&mut self.media_revision)
        {
            renderer.dispatch_media(gpu, &snapshot);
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

/// Whether a scene plays its own sound layers: not while muted for good, and not with added
/// music, which plays in their place.
pub(crate) const fn plays_scene_sound(audible: bool, has_music: bool) -> bool {
    audible && !has_music
}

/// The sound layers of a scene (`kind=Sound` objects), driven by its scripts.
pub(crate) struct SceneSound {
    player: SceneSoundPlayer,
    other: OtherAudioMute,
}

impl SceneSound {
    /// Takes the scene's sound layers from `renderer` and starts them, paused until the first
    /// [`Self::update`]. `None` if the scene has none.
    pub(crate) fn start(
        renderer: &mut SceneRenderer,
        volume: u8,
        other: &OtherAudioSettings,
    ) -> Option<Self> {
        let mut sound = Self::from_specs(renderer.take_sound_specs(), volume, other)?;
        // What the scripts asked for while the scene loaded.
        sound.apply(renderer.take_sound_ops());
        println!(
            "Scene sound: {} layer(s) at volume {volume}.",
            sound.player.active_layer_count()
        );
        Some(sound)
    }

    fn from_specs(
        specs: Vec<SoundLayerSpec>,
        volume: u8,
        other: &OtherAudioSettings,
    ) -> Option<Self> {
        if specs.is_empty() {
            return None;
        }
        let master = f32::from(volume.min(100)) / 100.0;
        Some(Self {
            player: SceneSoundPlayer::start(specs, master, true),
            other: OtherAudioMute::new(other, true),
        })
    }

    /// Hands the playing state to a rebuilt renderer; the layers play on without a restart.
    pub(crate) fn adopt(&self, renderer: &mut SceneRenderer) {
        drop(renderer.take_sound_specs());
        renderer.adopt_sound_states(&self.player.layer_states());
    }

    /// Call once per loop: plays what the scripts asked for and tells them which layers play.
    /// Silent while `paused` (every display), another app plays sound or `rule_mute` applies.
    pub(crate) fn update(&mut self, renderer: &SceneRenderer, paused: bool, rule_mute: bool) {
        self.apply(renderer.take_sound_ops());
        for (name, playing) in self.player.playing_changes() {
            renderer.set_sound_playing(&name, playing);
        }
        self.other.set_paused(paused);
        self.player
            .set_paused(paused || rule_mute || self.other.active());
        self.player.tick();
    }

    /// Silent while the scene is unloaded by the free-memory pause.
    pub(crate) fn pause(&mut self) {
        self.other.set_paused(true);
        self.player.set_paused(true);
    }

    fn apply(&mut self, ops: Vec<ScriptSoundOp>) {
        for op in ops {
            match op {
                ScriptSoundOp::Play(name) => self.player.play(&name),
                ScriptSoundOp::Stop(name) => self.player.stop_layer(&name),
                ScriptSoundOp::Pause(name) => self.player.pause_layer(&name),
                ScriptSoundOp::Volume(name, volume) => self.player.set_layer_volume(&name, volume),
            }
        }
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
    fn added_music_or_mute_keeps_the_scene_silent() {
        assert!(plays_scene_sound(true, false));
        assert!(!plays_scene_sound(true, true));
        assert!(!plays_scene_sound(false, false));
        assert!(!plays_scene_sound(false, true));
    }

    #[test]
    fn a_scene_without_sound_layers_starts_no_player() {
        let other = OtherAudioSettings {
            enabled: true,
            exempt: Vec::new(),
        };
        assert!(SceneSound::from_specs(Vec::new(), 80, &other).is_none());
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
