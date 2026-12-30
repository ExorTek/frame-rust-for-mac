//! The Repeat button of the Music wallpaper on macOS: the current track only, as upstream.
//!
//! Music repeats the track itself (`song repeat` one, off again after). Spotify has no such
//! setting, so it is sent back to `0:00` near the end of the track; when it moved on anyway, it is
//! sent back once (Previous, then `0:00`). Other sources cannot be asked: the button does nothing.
//! Repeat turns off on Previous or Next and when another track starts.

use std::time::{Duration, Instant};

use frame_audio::media::can_repeat;
use frame_audio::{MediaMetadataSnapshot, MediaPlaybackState, MediaTransportCommand};

/// Spotify is sent back when this little of a track is left.
const SEEK_REMAINING: f64 = 1.0;
/// A track change this soon after so little was left is Spotify moving on by itself.
const ENDED_REMAINING: f64 = 1.5;
const ENDED_SEEN: Duration = Duration::from_millis(2500);
/// Shorter tracks are left alone: the end comes before the check.
const MIN_DURATION: f64 = 8.0;
/// Between two loops, so that one end is not looped twice.
const LOOP_GAP: Duration = Duration::from_secs(3);
/// After sending Spotify back, wait this long for the old track before giving up.
const RESCUE_WAIT: Duration = Duration::from_secs(2);

/// What the wallpaper sends to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepeatAction {
    None,
    Send(MediaTransportCommand),
    /// Spotify moved on: back to the previous track, from its start.
    Rescue,
}

/// Repeat for the current track.
#[derive(Debug, Default)]
pub(crate) struct RepeatController {
    enabled: bool,
    /// The source and track it was turned on for.
    source: String,
    track_key: Option<String>,
    last_remaining: f64,
    last_seen_at: Option<Instant>,
    last_loop_at: Option<Instant>,
    rescue_deadline: Option<Instant>,
}

impl RepeatController {
    pub(crate) const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Whether Music's own repeat is on through this controller.
    fn holds_music_repeat(&self) -> bool {
        self.enabled && self.source == "AppleMusic"
    }

    /// Turns Repeat off. Returns what undoes it in the player.
    fn reset(&mut self) -> RepeatAction {
        let undo = if self.holds_music_repeat() {
            RepeatAction::Send(MediaTransportCommand::SetRepeat(false))
        } else {
            RepeatAction::None
        };
        *self = Self {
            last_remaining: f64::INFINITY,
            ..Self::default()
        };
        undo
    }

    fn track_key(snap: &MediaMetadataSnapshot) -> String {
        format!(
            "{}|{}",
            snap.title.trim().to_lowercase(),
            snap.artist.trim().to_lowercase()
        )
    }

    fn remaining(snap: &MediaMetadataSnapshot) -> f64 {
        if snap.duration_sec >= MIN_DURATION {
            (snap.duration_sec - snap.position_sec).max(0.0)
        } else {
            f64::INFINITY
        }
    }

    /// A click on Repeat. Does nothing for a source that cannot repeat.
    pub(crate) fn toggle(&mut self, snap: &MediaMetadataSnapshot, now: Instant) -> RepeatAction {
        if self.enabled {
            return self.reset();
        }
        if !can_repeat(&snap.source_app_id)
            || !snap.has_track_info()
            || snap.title.trim().is_empty()
        {
            return RepeatAction::None;
        }
        self.enabled = true;
        self.source.clone_from(&snap.source_app_id);
        self.track_key = Some(Self::track_key(snap));
        self.last_remaining = Self::remaining(snap);
        self.last_seen_at = Some(now);
        if self.source == "AppleMusic" {
            RepeatAction::Send(MediaTransportCommand::SetRepeat(true))
        } else {
            RepeatAction::None
        }
    }

    /// A click on Previous or Next: Repeat off.
    pub(crate) fn cancel_on_manual_skip(&mut self) -> RepeatAction {
        if self.enabled {
            self.reset()
        } else {
            RepeatAction::None
        }
    }

    /// When the wallpaper stops: Music's repeat off again.
    pub(crate) fn finish(&mut self) -> RepeatAction {
        self.cancel_on_manual_skip()
    }

    /// Once per loop while Repeat is on.
    pub(crate) fn tick(&mut self, snap: &MediaMetadataSnapshot, now: Instant) -> RepeatAction {
        if !self.enabled {
            return RepeatAction::None;
        }
        if snap.source_app_id != self.source || !snap.has_track_info() {
            return self.reset();
        }
        let seeks = self.source == "Spotify";
        let loop_ready = self
            .last_loop_at
            .is_none_or(|at| now.duration_since(at) >= LOOP_GAP);
        if self.track_key.as_deref() != Some(Self::track_key(snap).as_str()) {
            if let Some(deadline) = self.rescue_deadline {
                return if now >= deadline {
                    self.reset()
                } else {
                    RepeatAction::None
                };
            }
            let ended = seeks
                && loop_ready
                && self.last_remaining <= ENDED_REMAINING
                && self
                    .last_seen_at
                    .is_some_and(|at| now.duration_since(at) <= ENDED_SEEN);
            if ended {
                self.last_loop_at = Some(now);
                self.rescue_deadline = Some(now + RESCUE_WAIT);
                return RepeatAction::Rescue;
            }
            // Another track was chosen.
            return self.reset();
        }
        self.rescue_deadline = None;
        if snap.state == MediaPlaybackState::Playing {
            self.last_remaining = Self::remaining(snap);
            self.last_seen_at = Some(now);
            if seeks && loop_ready && self.last_remaining <= SEEK_REMAINING {
                self.last_loop_at = Some(now);
                return RepeatAction::Send(MediaTransportCommand::SeekToStart);
            }
        }
        RepeatAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(source: &str, title: &str, position: f64) -> MediaMetadataSnapshot {
        MediaMetadataSnapshot {
            title: title.into(),
            artist: "Artist".into(),
            source_app_id: source.into(),
            duration_sec: 200.0,
            position_sec: position,
            state: MediaPlaybackState::Playing,
            ..MediaMetadataSnapshot::default()
        }
    }

    const ON: RepeatAction = RepeatAction::Send(MediaTransportCommand::SetRepeat(true));
    const OFF: RepeatAction = RepeatAction::Send(MediaTransportCommand::SetRepeat(false));
    const SEEK: RepeatAction = RepeatAction::Send(MediaTransportCommand::SeekToStart);

    #[test]
    fn music_uses_its_own_repeat_and_turns_it_off_again() {
        let now = Instant::now();
        let mut repeat = RepeatController::default();
        let song = track("AppleMusic", "Song", 10.0);
        assert_eq!(repeat.toggle(&song, now), ON);
        assert!(repeat.is_enabled());
        // Music loops by itself: no seek, even at the very end.
        assert_eq!(
            repeat.tick(&track("AppleMusic", "Song", 199.8), now),
            RepeatAction::None
        );
        assert_eq!(repeat.toggle(&song, now), OFF);
        assert!(!repeat.is_enabled());
    }

    #[test]
    fn spotify_is_sent_back_near_the_end_once_per_loop() {
        let mut now = Instant::now();
        let mut repeat = RepeatController::default();
        assert_eq!(
            repeat.toggle(&track("Spotify", "Song", 10.0), now),
            RepeatAction::None
        );
        assert!(repeat.is_enabled());
        now += Duration::from_secs(1);
        assert_eq!(
            repeat.tick(&track("Spotify", "Song", 150.0), now),
            RepeatAction::None
        );
        assert_eq!(repeat.tick(&track("Spotify", "Song", 199.5), now), SEEK);
        now += Duration::from_millis(500);
        assert_eq!(
            repeat.tick(&track("Spotify", "Song", 199.7), now),
            RepeatAction::None
        );
        now += Duration::from_secs(3);
        assert_eq!(repeat.tick(&track("Spotify", "Song", 199.6), now), SEEK);
    }

    #[test]
    fn spotify_that_moved_on_by_itself_is_brought_back_once() {
        let mut now = Instant::now();
        let mut repeat = RepeatController::default();
        repeat.toggle(&track("Spotify", "Song", 10.0), now);
        // The last look before the end missed the seek window.
        repeat.last_loop_at = Some(now);
        assert_eq!(
            repeat.tick(&track("Spotify", "Song", 198.8), now),
            RepeatAction::None
        );
        now += Duration::from_secs(3);
        let next = track("Spotify", "Next", 0.5);
        repeat.last_seen_at = Some(now - Duration::from_secs(1));
        assert_eq!(repeat.tick(&next, now), RepeatAction::Rescue);
        assert_eq!(repeat.tick(&next, now), RepeatAction::None);
        now += RESCUE_WAIT;
        assert_eq!(repeat.tick(&next, now), RepeatAction::None);
        assert!(!repeat.is_enabled());
    }

    #[test]
    fn another_track_or_a_skip_turns_repeat_off() {
        let now = Instant::now();
        let mut repeat = RepeatController::default();
        repeat.toggle(&track("AppleMusic", "Song", 10.0), now);
        assert_eq!(repeat.tick(&track("AppleMusic", "Other", 50.0), now), OFF);
        assert!(!repeat.is_enabled());

        repeat.toggle(&track("AppleMusic", "Song", 10.0), now);
        assert_eq!(repeat.cancel_on_manual_skip(), OFF);
        assert_eq!(repeat.cancel_on_manual_skip(), RepeatAction::None);

        repeat.toggle(&track("Spotify", "Song", 10.0), now);
        assert_eq!(repeat.cancel_on_manual_skip(), RepeatAction::None);
        assert!(!repeat.is_enabled());
    }

    #[test]
    fn a_new_source_turns_repeat_off() {
        let now = Instant::now();
        let mut repeat = RepeatController::default();
        repeat.toggle(&track("AppleMusic", "Song", 10.0), now);
        assert_eq!(repeat.tick(&track("Spotify", "Song", 10.0), now), OFF);
        assert_eq!(repeat.finish(), RepeatAction::None);
    }

    #[test]
    fn other_sources_and_no_track_leave_the_button_off() {
        let now = Instant::now();
        let mut repeat = RepeatController::default();
        let youtube = track("com.google.android.apps.youtube.music", "Song", 10.0);
        assert_eq!(repeat.toggle(&youtube, now), RepeatAction::None);
        assert_eq!(
            repeat.toggle(&track("chrome", "Song", 10.0), now),
            RepeatAction::None
        );
        assert_eq!(
            repeat.toggle(&track("AppleMusic", " ", 10.0), now),
            RepeatAction::None
        );
        assert!(!repeat.is_enabled());
    }

    #[test]
    fn stopping_the_wallpaper_turns_music_repeat_off() {
        let now = Instant::now();
        let mut repeat = RepeatController::default();
        repeat.toggle(&track("AppleMusic", "Song", 10.0), now);
        assert_eq!(repeat.finish(), OFF);
    }
}
