//! Feeds system audio and the current track to the macOS wallpaper runners.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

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

use super::play::LiveSound;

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

/// The sound rules: "mute when another app plays audio", the apps it never counts, and the wait
/// after which the window rules let the sound play again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OtherAudioSettings {
    pub(crate) enabled: bool,
    /// Bundle IDs of the apps with a Keep Running rule.
    pub(crate) exempt: Vec<String>,
    /// Play again behind a fullscreen or maximized window once no other app has played for this
    /// long; `None` without a window rule or with the timer off.
    pub(crate) resume_after: Option<Duration>,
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
            resume_after: (settings.mute_on_fullscreen || settings.mute_on_maximized)
                .then_some(settings.resume_audio_minutes)
                .filter(|&minutes| minutes > 0)
                .map(|minutes| Duration::from_secs(u64::from(minutes) * 60)),
        }
    }
}

/// Applies the sound rules to one wallpaper. Listens to other apps only when a rule needs it.
pub(crate) struct OtherAudioMute {
    /// Listen to other apps: the wallpaper is audible and a rule needs it.
    listens: bool,
    exempt: Vec<String>,
    monitor: Option<OtherAudioMonitor>,
    silence: Silence,
}

impl OtherAudioMute {
    /// Listens only when the wallpaper is `audible` and a setting needs it.
    pub(crate) fn new(settings: &OtherAudioSettings, audible: bool) -> Self {
        let listens = audible && (settings.enabled || settings.resume_after.is_some());
        let exempt = settings.exempt.clone();
        Self {
            listens,
            monitor: listens.then(|| OtherAudioMonitor::start_ignoring(exempt.clone())),
            exempt,
            silence: Silence::new(
                audible && settings.enabled,
                settings.resume_after,
                Instant::now(),
            ),
        }
    }

    /// Stops listening to other apps while every display is paused.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if paused {
            self.monitor = None;
        } else if self.listens && self.monitor.is_none() {
            self.monitor = Some(OtherAudioMonitor::start_ignoring(self.exempt.clone()));
        }
    }

    /// Whether the wallpaper must be silent now. `window_mute` comes from the desktop host.
    pub(crate) fn silenced(&mut self, window_mute: bool) -> bool {
        let playing = self
            .monitor
            .as_ref()
            .is_some_and(OtherAudioMonitor::is_other_app_playing);
        self.silence.update(Instant::now(), window_mute, playing)
    }
}

/// A runner asks at least twice a second while its wallpaper runs. After a longer gap (a pause)
/// nobody listened, so the wait for silence starts again.
const LONGEST_GAP: Duration = Duration::from_secs(3);

/// The decision of [`OtherAudioMute`], without clocks or devices (as upstream's `sound_rules.rs`).
struct Silence {
    mute_on_other_audio: bool,
    /// Play again behind a window once no other app has played for this long.
    resume_after: Option<Duration>,
    /// Since when a window covers a display and no other app has played.
    quiet_since: Instant,
    last_update: Instant,
    covered: bool,
}

impl Silence {
    const fn new(mute_on_other_audio: bool, resume_after: Option<Duration>, now: Instant) -> Self {
        Self {
            mute_on_other_audio,
            resume_after,
            quiet_since: now,
            last_update: now,
            covered: false,
        }
    }

    fn update(&mut self, now: Instant, covered: bool, playing: bool) -> bool {
        let just_covered = covered && !self.covered;
        if playing || just_covered || now.duration_since(self.last_update) > LONGEST_GAP {
            self.quiet_since = now;
        }
        self.covered = covered;
        self.last_update = now;
        let waited = self
            .resume_after
            .is_some_and(|wait| now.duration_since(self.quiet_since) >= wait);
        self.mute_on_other_audio && playing || covered && !waited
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
    live: LiveSound,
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
            live: LiveSound::default(),
        })
    }

    /// Hands the playing state to a rebuilt renderer; the layers play on without a restart.
    pub(crate) fn adopt(&self, renderer: &mut SceneRenderer) {
        drop(renderer.take_sound_specs());
        renderer.adopt_sound_states(&self.player.layer_states());
    }

    /// Call once per loop: plays what the scripts asked for and tells them which layers play.
    /// Silent while `paused` (every display), the sound rules ask for it (`window_mute` from the
    /// host), `rule_mute` applies or the manager muted it. Takes the manager's volume changes.
    pub(crate) fn update(
        &mut self,
        renderer: &SceneRenderer,
        paused: bool,
        rule_mute: bool,
        window_mute: bool,
    ) {
        self.apply(renderer.take_sound_ops());
        for (name, playing) in self.player.playing_changes() {
            renderer.set_sound_playing(&name, playing);
        }
        if let Some(volume) = self.live.poll() {
            self.player.set_master_volume(volume);
        }
        self.other.set_paused(paused);
        let silenced = self.other.silenced(window_mute);
        self.player
            .set_paused(paused || rule_mute || silenced || self.live.muted());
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
                resume_after: None,
            }
        );
    }

    #[test]
    fn the_timer_needs_a_window_rule() {
        let settings = |window_rule: bool, minutes| AppSettings {
            mute_on_maximized: window_rule,
            resume_audio_minutes: minutes,
            ..AppSettings::default()
        };
        let wait = |s: &AppSettings| OtherAudioSettings::from_settings(s).resume_after;
        assert_eq!(wait(&settings(true, 5)), Some(Duration::from_secs(300)));
        assert_eq!(wait(&settings(true, 0)), None);
        assert_eq!(wait(&settings(false, 5)), None);
    }

    const WAIT: Duration = Duration::from_secs(300);

    /// Updates twice a second for `secs` and returns the last answer.
    fn run(
        rules: &mut Silence,
        now: &mut Instant,
        secs: u64,
        covered: bool,
        playing: bool,
    ) -> bool {
        let mut silenced = false;
        for _ in 0..secs * 2 {
            *now += Duration::from_millis(500);
            silenced = rules.update(*now, covered, playing);
        }
        silenced
    }

    #[test]
    fn a_quiet_moment_in_a_film_stays_silent() {
        let mut now = Instant::now();
        let mut rules = Silence::new(true, None, now);
        assert!(!run(&mut rules, &mut now, 600, false, false));
        assert!(run(&mut rules, &mut now, 60, true, true));
        assert!(run(&mut rules, &mut now, 3600, true, false));
        assert!(!run(&mut rules, &mut now, 1, false, false));
    }

    #[test]
    fn sound_returns_after_the_wait_and_leaves_when_another_app_plays() {
        let mut now = Instant::now();
        let mut rules = Silence::new(false, Some(WAIT), now);
        // The silence before the window opened does not count.
        assert!(!run(&mut rules, &mut now, 900, false, false));
        assert!(run(&mut rules, &mut now, 299, true, false));
        assert!(!run(&mut rules, &mut now, 2, true, false));
        assert!(run(&mut rules, &mut now, 1, true, true));
        assert!(run(&mut rules, &mut now, 299, true, false));
        assert!(!run(&mut rules, &mut now, 2, true, false));
    }

    #[test]
    fn a_pause_starts_the_wait_again() {
        let mut now = Instant::now();
        let mut rules = Silence::new(false, Some(WAIT), now);
        assert!(run(&mut rules, &mut now, 200, true, false));
        now += Duration::from_secs(600);
        assert!(rules.update(now, true, false));
        assert!(run(&mut rules, &mut now, 299, true, false));
        assert!(!run(&mut rules, &mut now, 2, true, false));
    }

    #[test]
    fn without_windows_only_the_other_app_rule_applies() {
        let mut now = Instant::now();
        let mut on = Silence::new(true, Some(WAIT), now);
        assert!(run(&mut on, &mut now, 5, false, true));
        assert!(!run(&mut on, &mut now, 1, false, false));
        let mut off = Silence::new(false, Some(WAIT), now);
        assert!(!run(&mut off, &mut now, 5, false, true));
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
            resume_after: None,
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
