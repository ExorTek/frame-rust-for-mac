//! Feeds system audio and the current track to the macOS wallpaper runners.

use std::collections::{HashMap, HashSet};

use frame_audio::{
    MediaMetadataSnapshot, MediaPlaybackState as PlaybackState, OtherAudioMonitor,
    SmtcMediaMonitor, WasapiLoopbackCapture,
};
use frame_render::SceneRenderer;
use frame_web::{MediaPlaybackState, MediaPropertiesEvent, MediaTimelineEvent, WebWallpaperView};

/// Line telling the manager that the audio recording permission looks missing.
const SILENT_LINE: &str = "frame-audio-silent";

/// The audio capture and track monitor of one runner. Each starts only once something asks for it,
/// so that macOS asks for permissions only when a wallpaper uses them.
#[derive(Default)]
pub(crate) struct Feeds {
    capture: Option<WasapiLoopbackCapture>,
    media: Option<SmtcMediaMonitor>,
    media_revision: u64,
    timeline_revision: u64,
    reported_silent: bool,
    /// Views that already have the silent spectrum.
    settled: HashSet<String>,
}

impl Feeds {
    fn want(&mut self, audio: bool, media: bool) {
        if audio && self.capture.is_none() {
            self.capture = Some(WasapiLoopbackCapture::start());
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

    pub(crate) fn feed_scene(&mut self, renderer: &SceneRenderer) {
        self.want(renderer.uses_audio(), renderer.uses_media());
        self.report_silent_input();
        if let Some(capture) = &self.capture {
            renderer.set_audio_spectrum(capture.snapshot());
        }
        if let Some(media) = &self.media
            && let Some(snapshot) = media.snapshot_if_changed(&mut self.media_revision)
        {
            renderer.dispatch_media(&snapshot);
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
        for view in views.values_mut() {
            if view.is_paused() || !view.wants_media() {
                continue;
            }
            let resync = view.take_media_resync_needed();
            if let Some(snapshot) = &changed {
                push_track(view, snapshot);
            } else if resync {
                push_track(view, &media.latest());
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

fn log_error(result: frame_web::Result<()>) {
    if let Err(e) = result {
        eprintln!("web wallpaper warning: {e}");
    }
}

/// "Mute when another app plays audio", for a wallpaper that has sound.
pub(crate) struct OtherAudioMute {
    enabled: bool,
    monitor: Option<OtherAudioMonitor>,
}

impl OtherAudioMute {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            monitor: enabled.then(OtherAudioMonitor::start),
        }
    }

    /// Stops listening to other apps while every display is paused.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if paused {
            self.monitor = None;
        } else if self.enabled && self.monitor.is_none() {
            self.monitor = Some(OtherAudioMonitor::start());
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(OtherAudioMonitor::is_other_app_playing)
    }
}
