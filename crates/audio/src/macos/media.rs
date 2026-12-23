//! Now playing from Music, Spotify and `YouTube Music` browser tabs, through fixed `AppleScript`s.
//!
//! No external data ever becomes part of a script. An app is only asked while its process runs, so
//! nothing gets launched, and macOS asks for the Automation permission per app.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use crate::media_types::{
    MediaMetadataSnapshot, MediaPlaybackState, MediaSourceFilter, MediaTransportCommand,
};
use crate::subprocess;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Empty answers in a row that keep the last track: players report nothing while changing tracks.
const MAX_HELD_POLLS: u8 = 2;
/// Long enough for the user to answer the permission prompt.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TEXT_BYTES: u64 = 16 * 1024;
/// Artwork arrives as hex, two characters per byte.
const MAX_ARTWORK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TITLE_CHARS: usize = 512;
/// Field separator the scripts emit (ASCII unit separator).
const SEPARATOR: char = '\u{1f}';

const MUSIC_SCRIPT: &str = r#"tell application "Music"
    set d to character id 31
    set s to player state as text
    if s is "stopped" then return s
    set t to current track
    -- Read the numbers first: inside `tell`, `round (duration of t)` sends `round` to the app,
    -- which fails. Streams can also report `missing value`.
    set du to duration of t
    set p to player position
    if du is missing value then set du to 0
    if p is missing value then set p to 0
    return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & (album artist of t) & d & (round du) & d & (round p)
end tell"#;

const SPOTIFY_SCRIPT: &str = r#"tell application "Spotify"
    set d to character id 31
    set s to player state as text
    if s is "stopped" then return s
    set t to current track
    -- Read the numbers first: inside `tell`, `round (duration of t)` sends `round` to the app,
    -- which fails. Streams can also report `missing value`.
    set du to duration of t
    set p to player position
    if du is missing value then set du to 0
    if p is missing value then set p to 0
    return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & (album artist of t) & d & (round (du / 1000)) & d & (round p)
end tell"#;

/// The fixed script for `command` on `source`, and the process that must be running. Browser tabs
/// cannot be controlled.
fn transport_script(
    source: &str,
    command: MediaTransportCommand,
) -> Option<(&'static str, &'static str)> {
    macro_rules! scripts {
        ($app:literal) => {
            (
                $app,
                match command {
                    MediaTransportCommand::Previous => {
                        concat!("tell application \"", $app, "\" to previous track")
                    }
                    MediaTransportCommand::PlayPause => {
                        concat!("tell application \"", $app, "\" to playpause")
                    }
                    MediaTransportCommand::Next => {
                        concat!("tell application \"", $app, "\" to next track")
                    }
                },
            )
        };
    }
    match source {
        "AppleMusic" => Some(scripts!("Music")),
        "Spotify" => Some(scripts!("Spotify")),
        _ => None,
    }
}

/// Whether [`SmtcMediaMonitor::send_transport`] can control the source of a snapshot.
#[must_use]
pub fn can_control(source_app_id: &str) -> bool {
    transport_script(source_app_id, MediaTransportCommand::PlayPause).is_some()
}

const MUSIC_ARTWORK_SCRIPT: &str =
    r#"tell application "Music" to get raw data of artwork 1 of current track"#;

macro_rules! tab_script {
    ($app:literal, $title:literal) => {
        concat!(
            "tell application \"",
            $app,
            "\"\n",
            "    repeat with w in windows\n",
            "        repeat with t in tabs of w\n",
            "            if URL of t starts with \"https://music.youtube.com/\" then return ",
            $title,
            " of t\n",
            "        end repeat\n",
            "    end repeat\n",
            "end tell\n",
            "return \"\""
        )
    };
}

/// Process name, source id and script of each supported browser. Firefox has no tab scripting.
const BROWSERS: [(&str, &str, &str); 4] = [
    ("Safari", "safari", tab_script!("Safari", "name")),
    (
        "Google Chrome",
        "chrome",
        tab_script!("Google Chrome", "title"),
    ),
    (
        "Brave Browser",
        "brave",
        tab_script!("Brave Browser", "title"),
    ),
    (
        "Microsoft Edge",
        "msedge",
        tab_script!("Microsoft Edge", "title"),
    ),
];

type Commands = VecDeque<MediaTransportCommand>;

#[derive(Debug)]
struct SharedState {
    snapshot: MediaMetadataSnapshot,
    sampled_at: Instant,
}

/// Background monitor with the same surface as the Windows one.
#[derive(Debug)]
pub struct SmtcMediaMonitor {
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Commands wait here; the mutex also guards the condition variable.
    wake: Arc<(Mutex<Commands>, Condvar)>,
    revision: Arc<AtomicU64>,
    timeline_revision: Arc<AtomicU64>,
    shared: Arc<Mutex<SharedState>>,
    thread: Option<JoinHandle<()>>,
}

impl SmtcMediaMonitor {
    #[must_use]
    pub fn start() -> Self {
        Self::start_with_options(MediaSourceFilter::All, true, false)
    }

    #[must_use]
    pub fn start_with_options(
        source_filter: MediaSourceFilter,
        fetch_artwork: bool,
        exclude_browsers: bool,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(Commands::new()), Condvar::new()));
        let paused = Arc::new(AtomicBool::new(false));
        let revision = Arc::new(AtomicU64::new(0));
        let timeline_revision = Arc::new(AtomicU64::new(0));
        let shared = Arc::new(Mutex::new(SharedState {
            snapshot: MediaMetadataSnapshot::default(),
            sampled_at: Instant::now(),
        }));
        let worker = Worker {
            paused: Arc::clone(&paused),
            stop: Arc::clone(&stop),
            wake: Arc::clone(&wake),
            revision: Arc::clone(&revision),
            timeline_revision: Arc::clone(&timeline_revision),
            shared: Arc::clone(&shared),
            source_filter,
            fetch_artwork,
            exclude_browsers,
        };
        let thread = thread::Builder::new()
            .name("frame-audio-now-playing".to_string())
            .spawn(move || worker.run())
            .ok();
        Self {
            paused,
            stop,
            wake,
            revision,
            timeline_revision,
            shared,
            thread,
        }
    }

    /// Controls the current track of Music or Spotify, on the monitor thread.
    pub fn send_transport(&self, command: MediaTransportCommand) {
        if let Ok(mut commands) = self.wake.0.lock() {
            commands.push_back(command);
            self.wake.1.notify_all();
        }
    }

    /// Stops asking the players while the wallpaper is paused.
    pub fn set_paused(&self, paused: bool) {
        if self.paused.swap(paused, Ordering::AcqRel) != paused
            && let Ok(_guard) = self.wake.0.lock()
        {
            self.wake.1.notify_all();
        }
    }

    /// The snapshot, if the track or state changed since `last_rev`.
    #[must_use]
    pub fn snapshot_if_changed(&self, last_rev: &mut u64) -> Option<MediaMetadataSnapshot> {
        let current = self.revision.load(Ordering::Acquire);
        (current != *last_rev).then(|| {
            *last_rev = current;
            self.latest()
        })
    }

    /// `(position, duration)` in seconds, if the timeline was sampled since `last_rev`.
    #[must_use]
    pub fn timeline_if_changed(&self, last_rev: &mut u64) -> Option<(f64, f64)> {
        let current = self.timeline_revision.load(Ordering::Acquire);
        (current != *last_rev).then(|| {
            *last_rev = current;
            let snapshot = self.latest();
            (snapshot.position_sec, snapshot.duration_sec)
        })
    }

    /// The latest snapshot, with the position moved forward while playing.
    #[must_use]
    pub fn latest(&self) -> MediaMetadataSnapshot {
        let Ok(shared) = self.shared.lock() else {
            return MediaMetadataSnapshot::default();
        };
        let mut snapshot = shared.snapshot.clone();
        if snapshot.state == MediaPlaybackState::Playing && snapshot.duration_sec > 0.0 {
            snapshot.position_sec = (snapshot.position_sec
                + shared.sampled_at.elapsed().as_secs_f64())
            .min(snapshot.duration_sec);
        }
        snapshot
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(_guard) = self.wake.0.lock() {
            self.wake.1.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SmtcMediaMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<Commands>, Condvar)>,
    revision: Arc<AtomicU64>,
    timeline_revision: Arc<AtomicU64>,
    shared: Arc<Mutex<SharedState>>,
    source_filter: MediaSourceFilter,
    fetch_artwork: bool,
    exclude_browsers: bool,
}

impl Worker {
    fn run(&self) {
        let mut previous = MediaMetadataSnapshot::default();
        let mut held = 0;
        while !self.stop.load(Ordering::Acquire) {
            self.run_commands(&previous.source_app_id);
            if self.paused.load(Ordering::Acquire) {
                self.sleep();
                continue;
            }
            let mut next = self.query();
            if holds_previous(&previous, &next, &mut held) {
                self.sleep();
                continue;
            }
            if previous.has_same_track_key(&next) {
                next.thumbnail_bytes.clone_from(&previous.thumbnail_bytes);
                next.thumbnail_rev = previous.thumbnail_rev;
            } else {
                next.thumbnail_bytes = self.artwork(&next);
                next.thumbnail_rev = previous.thumbnail_rev.wrapping_add(u64::from(
                    previous.thumbnail_bytes.is_some() || next.thumbnail_bytes.is_some(),
                ));
            }
            let changed = next.metadata_or_state_differs(&previous);
            let moved = next.position_sec != previous.position_sec
                || next.duration_sec != previous.duration_sec;
            previous = next.clone();
            if let Ok(mut shared) = self.shared.lock() {
                shared.snapshot = next;
                shared.sampled_at = Instant::now();
            }
            if changed {
                self.revision.fetch_add(1, Ordering::AcqRel);
            }
            if moved {
                self.timeline_revision.fetch_add(1, Ordering::AcqRel);
            }
            self.sleep();
        }
    }

    fn sleep(&self) {
        // `stop` and the commands are checked under the lock, so that no notification is missed.
        if let Ok(guard) = self.wake.0.lock()
            && !self.stop.load(Ordering::Acquire)
            && guard.is_empty()
        {
            let _ = self.wake.1.wait_timeout(guard, POLL_INTERVAL);
        }
    }

    fn run_commands(&self, source: &str) {
        let commands = self
            .wake
            .0
            .lock()
            .map(|mut commands| std::mem::take(&mut *commands))
            .unwrap_or_default();
        for command in commands {
            if let Some((process, script)) = transport_script(source, command)
                && self.is_running(process)
            {
                self.script(script, MAX_TEXT_BYTES);
            }
        }
    }

    fn command(&self, program: &str, args: &[&str], max_bytes: u64) -> Option<String> {
        let output = subprocess::run(program, args, SCRIPT_TIMEOUT, max_bytes, &self.stop)?;
        Some(String::from_utf8_lossy(&output).into_owned())
    }

    fn script(&self, script: &str, max_bytes: u64) -> Option<String> {
        self.command("/usr/bin/osascript", &["-e", script], max_bytes)
    }

    fn is_running(&self, process: &str) -> bool {
        self.command("/usr/bin/pgrep", &["-x", process], MAX_TEXT_BYTES)
            .is_some()
    }

    /// The first playing source, else the first paused one, else nothing.
    fn query(&self) -> MediaMetadataSnapshot {
        let mut paused = None;
        for (process, source, script) in [
            ("Music", "AppleMusic", MUSIC_SCRIPT),
            ("Spotify", "Spotify", SPOTIFY_SCRIPT),
        ] {
            if !self.source_filter.matches(source) || !self.is_running(process) {
                continue;
            }
            let found = self
                .script(script, MAX_TEXT_BYTES)
                .and_then(|out| parse_player(&out, source));
            match found {
                Some(s) if s.state == MediaPlaybackState::Playing => return s,
                Some(s) => paused = paused.or(Some(s)),
                None => {}
            }
        }
        if !self.exclude_browsers {
            for (process, source, script) in BROWSERS {
                if !self.source_filter.matches(source) || !self.is_running(process) {
                    continue;
                }
                let found = self
                    .script(script, MAX_TEXT_BYTES)
                    .and_then(|out| parse_tab_title(&out, source));
                if let Some(snapshot) = found {
                    return snapshot;
                }
            }
        }
        paused.unwrap_or_default()
    }

    /// Only Music hands out image bytes; Spotify gives a URL, and nothing is fetched from the net.
    fn artwork(&self, snapshot: &MediaMetadataSnapshot) -> Option<Arc<[u8]>> {
        if !self.fetch_artwork
            || snapshot.source_app_id != "AppleMusic"
            || !snapshot.has_track_info()
        {
            return None;
        }
        let output = self.script(MUSIC_ARTWORK_SCRIPT, MAX_ARTWORK_BYTES * 2 + 64)?;
        parse_raw_data(&output).map(Arc::from)
    }
}

/// Whether an empty answer should be ignored for now; `held` counts the ignored ones.
fn holds_previous(
    previous: &MediaMetadataSnapshot,
    next: &MediaMetadataSnapshot,
    held: &mut u8,
) -> bool {
    let hold = previous.has_track_info() && !next.has_track_info() && *held < MAX_HELD_POLLS;
    *held = if hold { *held + 1 } else { 0 };
    hold
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_TITLE_CHARS).collect()
}

fn seconds(text: &str) -> f64 {
    // AppleScript writes numbers with the user's decimal separator.
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0)
}

/// Parses `state␟title␟artist␟album␟album artist␟duration␟position`.
fn parse_player(output: &str, source: &str) -> Option<MediaMetadataSnapshot> {
    let output = output.strip_suffix('\n').unwrap_or(output);
    let fields: Vec<&str> = output.split(SEPARATOR).collect();
    let [
        state,
        title,
        artist,
        album,
        album_artist,
        duration,
        position,
    ] = fields[..]
    else {
        return None;
    };
    let state = match state {
        "playing" | "fast forwarding" | "rewinding" => MediaPlaybackState::Playing,
        "paused" => MediaPlaybackState::Paused,
        _ => return None,
    };
    Some(MediaMetadataSnapshot {
        title: clip(title),
        artist: clip(artist),
        album_title: clip(album),
        album_artist: clip(album_artist),
        source_app_id: source.to_string(),
        state,
        position_sec: seconds(position),
        duration_sec: seconds(duration),
        ..Default::default()
    })
}

/// A `YouTube Music` tab only tells the title; a titled tab is taken to be playing.
fn parse_tab_title(output: &str, source: &str) -> Option<MediaMetadataSnapshot> {
    let title = output.trim();
    let title = title
        .strip_suffix("| YouTube Music")
        .or_else(|| title.strip_suffix("- YouTube Music"))
        .unwrap_or(title)
        .trim();
    if title.is_empty() || title == "YouTube Music" {
        return None;
    }
    Some(MediaMetadataSnapshot {
        title: clip(title),
        source_app_id: source.to_string(),
        state: MediaPlaybackState::Playing,
        ..Default::default()
    })
}

/// Decodes `osascript`'s `«data tdtaFFD8…»`.
fn parse_raw_data(output: &str) -> Option<Vec<u8>> {
    let body = output.trim().strip_prefix("«data ")?.strip_suffix('»')?;
    let hex = body.get(4..)?.as_bytes();
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |c: u8| char::from(c).to_digit(16);
            Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_output_keeps_quotes_and_newlines_in_titles() {
        let out = "playing\u{1f}A \"b\"\nc\u{1f}Artist\u{1f}Album\u{1f}\u{1f}200\u{1f}12,5\n";
        let s = parse_player(out, "Spotify").unwrap();
        assert_eq!(s.title, "A \"b\"\nc");
        assert_eq!(s.state, MediaPlaybackState::Playing);
        assert_eq!((s.duration_sec, s.position_sec), (200.0, 12.5));
    }

    #[test]
    fn stopped_or_malformed_player_output_is_nothing() {
        assert!(parse_player("stopped\n", "Spotify").is_none());
        assert!(parse_player("playing\u{1f}only title", "Spotify").is_none());
    }

    #[test]
    fn tab_titles_lose_the_site_suffix() {
        let s = parse_tab_title("Song | YouTube Music\n", "chrome").unwrap();
        assert_eq!(s.title, "Song");
        assert!(parse_tab_title("YouTube Music\n", "chrome").is_none());
        assert!(parse_tab_title("\n", "chrome").is_none());
    }

    #[test]
    fn a_short_gap_between_tracks_keeps_the_last_one() {
        let track = parse_tab_title("Song | YouTube Music\n", "chrome").unwrap();
        let empty = MediaMetadataSnapshot::default();
        let mut held = 0;
        assert!(holds_previous(&track, &empty, &mut held));
        assert!(holds_previous(&track, &empty, &mut held));
        assert!(!holds_previous(&track, &empty, &mut held));
        assert!(!holds_previous(&empty, &empty, &mut held));
    }

    #[test]
    fn only_music_and_spotify_take_transport_commands() {
        assert_eq!(
            transport_script("AppleMusic", MediaTransportCommand::Next),
            Some(("Music", "tell application \"Music\" to next track"))
        );
        assert_eq!(
            transport_script("Spotify", MediaTransportCommand::PlayPause),
            Some(("Spotify", "tell application \"Spotify\" to playpause"))
        );
        assert!(!can_control("chrome"));
        assert!(!can_control(""));
    }

    #[test]
    fn raw_data_is_decoded_from_hex() {
        assert_eq!(parse_raw_data("«data tdtaFFD8»\n"), Some(vec![0xff, 0xd8]));
        assert_eq!(parse_raw_data("«data tdtaF»"), None);
        assert_eq!(parse_raw_data("missing value"), None);
    }
}
