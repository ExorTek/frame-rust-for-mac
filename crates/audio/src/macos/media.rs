//! Now playing from `MediaRemote` through a helper, else from Music, Spotify and `YouTube Music`
//! browser tabs, through fixed `AppleScript`s.
//!
//! No external data ever becomes part of a script. An app is only asked while its process runs, so
//! nothing gets launched, and macOS asks for the Automation permission per app. Covers come from
//! each app at its own size (`covers`, ADR 0015).

mod covers;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use self::covers::Upgrade;
use crate::cover::MediaCover;
pub use crate::media_types::{
    MediaMetadataSnapshot, MediaPlaybackState, MediaSourceFilter, MediaTransportCommand,
};
use crate::mediaremote::{self, Helper, RemoteCommand, RemoteState, Source};
use crate::notify::{PlayerNotifications, Wake};
use crate::{process, subprocess};

/// How often the players are asked while nothing wakes the query thread. Music and Spotify post a
/// notification on every track or state change, and the position is moved forward in between.
const POLL_INTERVAL: Duration = Duration::from_secs(10);
/// How often the browsers are asked for a `YouTube Music` tab; the last answer is kept between.
const BROWSER_INTERVAL: Duration = Duration::from_secs(15);
/// The longest wait before a source that keeps failing is asked again.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Empty answers in a row that keep the last track: players report nothing while changing tracks.
const MAX_HELD_POLLS: u8 = 2;
/// The first wait before a `MediaRemote` helper that failed is started again; it doubles per
/// failure up to [`MAX_BACKOFF`].
const REMOTE_RETRY: Duration = Duration::from_secs(5);
/// The name an installed `YouTube Music` web app has.
const YOUTUBE_MUSIC: &str = "YouTube Music";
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
    return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & (album artist of t) & d & (round du) & d & p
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
    return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & (album artist of t) & d & (round (du / 1000)) & d & p
end tell"#;

/// What the monitor thread sends. Play/pause goes out as the target state, so a command that is
/// sent twice or crosses a slow player does not undo itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Previous,
    Next,
    Play,
    Pause,
    /// `playpause`, for a player whose state is not known.
    Toggle,
    /// Music's own "repeat one" on (the Repeat button); Spotify has no such setting.
    RepeatOne,
    /// Music's repeat off again.
    RepeatOff,
    /// Back to `0:00`, the Repeat button on Spotify near the end of a track.
    SeekToStart,
}

/// The fixed script for `command` on `source`, and the process that must be running. Browser tabs
/// cannot be controlled.
fn transport_script(source: &str, command: Command) -> Option<(&'static str, &'static str)> {
    macro_rules! scripts {
        ($app:literal) => {
            match command {
                Command::Previous => concat!("tell application \"", $app, "\" to previous track"),
                Command::Next => concat!("tell application \"", $app, "\" to next track"),
                Command::Play => concat!("tell application \"", $app, "\" to play"),
                Command::Pause => concat!("tell application \"", $app, "\" to pause"),
                Command::Toggle => concat!("tell application \"", $app, "\" to playpause"),
                Command::SeekToStart => {
                    concat!(
                        "tell application \"",
                        $app,
                        "\" to set player position to 0"
                    )
                }
                Command::RepeatOne | Command::RepeatOff => return None,
            }
        };
    }
    match (source, command) {
        ("AppleMusic", Command::RepeatOne) => Some((
            "Music",
            "tell application \"Music\" to set song repeat to one",
        )),
        ("AppleMusic", Command::RepeatOff) => Some((
            "Music",
            "tell application \"Music\" to set song repeat to off",
        )),
        ("AppleMusic", _) => Some(("Music", scripts!("Music"))),
        ("Spotify", _) => Some(("Spotify", scripts!("Spotify"))),
        _ => None,
    }
}

/// Whether the Repeat button works for the source of a snapshot: Music repeats the track itself,
/// Spotify is sent back to `0:00` near the end. Other apps and browser tabs cannot be asked.
#[must_use]
pub fn can_repeat(source_app_id: &str) -> bool {
    matches!(source_app_id, "AppleMusic" | "Spotify")
}

/// Whether [`SmtcMediaMonitor::send_transport`] can control the source of a snapshot: Music and
/// Spotify always, any app while the `MediaRemote` helper answers.
#[must_use]
pub fn can_control(source_app_id: &str) -> bool {
    transport_script(source_app_id, Command::Toggle).is_some()
        || (!source_app_id.is_empty() && mediaremote::answering())
}

/// The helper's word for `command`; repeat and seek have none and always go by script.
fn remote_command(command: Command) -> Option<RemoteCommand> {
    Some(match command {
        Command::Previous => RemoteCommand::Previous,
        Command::Next => RemoteCommand::Next,
        Command::Play => RemoteCommand::Play,
        Command::Pause => RemoteCommand::Pause,
        Command::Toggle => RemoteCommand::Toggle,
        Command::RepeatOne | Command::RepeatOff | Command::SeekToStart => return None,
    })
}

/// One Apple Event per window: the browser filters the tabs itself.
macro_rules! tab_script {
    ($app:literal, $title:literal) => {
        concat!(
            "tell application \"",
            $app,
            "\"\n",
            "    repeat with w in windows\n",
            "        set hits to ",
            $title,
            " of every tab of w whose URL starts with \"https://music.youtube.com/\"\n",
            "        if hits is not {} then return item 1 of hits\n",
            "    end repeat\n",
            "end tell\n",
            "return \"\""
        )
    };
}

/// Process name, source id and script of each player.
const PLAYERS: [(&str, &str, &str); 2] = [
    ("Music", "AppleMusic", MUSIC_SCRIPT),
    ("Spotify", "Spotify", SPOTIFY_SCRIPT),
];

/// Process name, source id and script of each supported browser. Firefox has no tab scripting.
/// `mediaremote::BROWSER_BUNDLES` holds their bundle ids in the same order.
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

/// Commands waiting for the monitor thread.
#[derive(Debug, Default)]
struct Commands {
    commands: VecDeque<Command>,
    /// The player state before the queued Play or Pause: a click back to it cancels the command.
    base: Option<MediaPlaybackState>,
}

impl Commands {
    /// Queues `target`, replacing a queued Play or Pause; `before` is the state the click left.
    fn set_state(&mut self, before: MediaPlaybackState, target: MediaPlaybackState) {
        self.commands
            .retain(|c| !matches!(c, Command::Play | Command::Pause));
        let base = *self.base.get_or_insert(before);
        if target == base {
            self.base = None;
        } else if target == MediaPlaybackState::Playing {
            self.commands.push_back(Command::Play);
        } else {
            self.commands.push_back(Command::Pause);
        }
    }
}

#[derive(Debug)]
struct SharedState {
    snapshot: MediaMetadataSnapshot,
    sampled_at: Instant,
}

/// The position at `now`, moved forward from the sample while playing.
fn position_at(state: &SharedState, now: Instant) -> f64 {
    let snapshot = &state.snapshot;
    if snapshot.state == MediaPlaybackState::Playing && snapshot.duration_sec > 0.0 {
        (snapshot.position_sec
            + now
                .saturating_duration_since(state.sampled_at)
                .as_secs_f64())
        .min(snapshot.duration_sec)
    } else {
        snapshot.position_sec
    }
}

/// Shows the outcome of a play/pause click before the player confirms it: an `osascript` round
/// trip takes up to a second. Returns whether the state changed.
fn toggle_optimistically(state: &mut SharedState, now: Instant) -> bool {
    if !can_control(&state.snapshot.source_app_id) {
        return false;
    }
    match state.snapshot.state {
        MediaPlaybackState::Playing => {
            state.snapshot.position_sec = position_at(state, now);
            state.snapshot.state = MediaPlaybackState::Paused;
        }
        MediaPlaybackState::Paused => state.snapshot.state = MediaPlaybackState::Playing,
        MediaPlaybackState::Stopped => return false,
    }
    state.sampled_at = now;
    true
}

/// The middle of a query: the player answers somewhere inside it.
fn midpoint(start: Instant, end: Instant) -> Instant {
    start + end.saturating_duration_since(start) / 2
}

/// Background monitor with the same surface as the Windows one.
#[derive(Debug)]
pub struct SmtcMediaMonitor {
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Commands wait here for the transport thread; the mutex also guards the condition variable.
    wake: Arc<(Mutex<Commands>, Condvar)>,
    /// Commands sent so far, bumped under the `wake` lock. A query that sees it change was asked
    /// before the command ran, so its answer is dropped.
    commands_sent: Arc<AtomicU64>,
    /// The `commands_sent` count the transport thread has finished. A query that starts while it
    /// lags may see the player before the command, so its answer is dropped.
    commands_done: Arc<AtomicU64>,
    /// Asks the query thread for an answer now, after a command; guards its condition variable.
    query_wake: Arc<(Mutex<bool>, Condvar)>,
    /// Set by a player notification or a command: the players are asked again despite failures.
    notified: Arc<AtomicBool>,
    revision: Arc<AtomicU64>,
    timeline_revision: Arc<AtomicU64>,
    shared: Arc<Mutex<SharedState>>,
    /// Dropped in `stop`, before the threads are joined.
    notifications: Option<PlayerNotifications>,
    threads: Vec<JoinHandle<()>>,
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
        let mut monitor = Self::idle(MediaMetadataSnapshot::default());
        monitor.notifications = PlayerNotifications::start(Wake {
            query: Arc::clone(&monitor.query_wake),
            notified: Arc::clone(&monitor.notified),
        });
        let worker = monitor.worker(source_filter, fetch_artwork, exclude_browsers);
        let transport = worker.clone();
        // Commands get their own thread, so a click never waits for a query in progress.
        monitor.threads = [
            thread::Builder::new()
                .name("frame-audio-now-playing".to_string())
                .spawn(move || {
                    crate::qos::set_current_thread_utility();
                    worker.run();
                }),
            thread::Builder::new()
                .name("frame-audio-transport".to_string())
                .spawn(move || transport.run_transport()),
        ]
        .into_iter()
        .flatten()
        .collect();
        monitor
    }

    /// A monitor holding `snapshot`, with no thread yet.
    fn idle(snapshot: MediaMetadataSnapshot) -> Self {
        Self {
            paused: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(Commands::default()), Condvar::default())),
            commands_sent: Arc::new(AtomicU64::new(0)),
            commands_done: Arc::new(AtomicU64::new(0)),
            query_wake: Arc::new((Mutex::new(false), Condvar::default())),
            notified: Arc::new(AtomicBool::new(false)),
            revision: Arc::new(AtomicU64::new(0)),
            timeline_revision: Arc::new(AtomicU64::new(0)),
            shared: Arc::new(Mutex::new(SharedState {
                snapshot,
                sampled_at: Instant::now(),
            })),
            notifications: None,
            threads: Vec::new(),
        }
    }

    fn worker(
        &self,
        source_filter: MediaSourceFilter,
        fetch_artwork: bool,
        exclude_browsers: bool,
    ) -> Worker {
        Worker {
            paused: Arc::clone(&self.paused),
            stop: Arc::clone(&self.stop),
            wake: Arc::clone(&self.wake),
            commands_sent: Arc::clone(&self.commands_sent),
            commands_done: Arc::clone(&self.commands_done),
            query_wake: Arc::clone(&self.query_wake),
            notified: Arc::clone(&self.notified),
            revision: Arc::clone(&self.revision),
            timeline_revision: Arc::clone(&self.timeline_revision),
            shared: Arc::clone(&self.shared),
            remote: Arc::new(Mutex::new(None)),
            source_filter,
            fetch_artwork,
            exclude_browsers,
        }
    }

    /// Controls the current track of Music or Spotify, on the transport thread. Play/pause shows
    /// its outcome at once and sends that outcome as the target state; clicks queued before the
    /// thread runs them collapse to the last target.
    pub fn send_transport(&self, command: MediaTransportCommand) {
        // Lock order: `shared`, then `wake`. The worker never holds both.
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        let before = shared.snapshot.state;
        let flipped = command == MediaTransportCommand::PlayPause
            && toggle_optimistically(&mut shared, Instant::now());
        if let Ok(mut pending) = self.wake.0.lock() {
            self.commands_sent.fetch_add(1, Ordering::AcqRel);
            match command {
                MediaTransportCommand::Previous => pending.commands.push_back(Command::Previous),
                MediaTransportCommand::Next => pending.commands.push_back(Command::Next),
                MediaTransportCommand::PlayPause if flipped => {
                    pending.set_state(before, shared.snapshot.state);
                }
                MediaTransportCommand::PlayPause => pending.commands.push_back(Command::Toggle),
                MediaTransportCommand::SetRepeat(true) => {
                    pending.commands.push_back(Command::RepeatOne);
                }
                MediaTransportCommand::SetRepeat(false) => {
                    pending.commands.push_back(Command::RepeatOff);
                }
                MediaTransportCommand::SeekToStart => {
                    pending.commands.push_back(Command::SeekToStart);
                }
                // The snapshot's `shuffle` stays `None` on macOS, so no button sends it.
                MediaTransportCommand::ToggleShuffle => {}
            }
            self.wake.1.notify_all();
        }
        drop(shared);
        if flipped {
            self.revision.fetch_add(1, Ordering::AcqRel);
            self.timeline_revision.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Stops asking the players while the wallpaper is paused.
    pub fn set_paused(&self, paused: bool) {
        if self.paused.swap(paused, Ordering::AcqRel) != paused
            && let Ok(_guard) = self.query_wake.0.lock()
        {
            self.query_wake.1.notify_all();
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
        snapshot.position_sec = position_at(&shared, Instant::now());
        snapshot
    }

    /// Waits up to `timeout` until the commands sent so far have run. Returns whether they have.
    pub fn wait_for_commands(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let sent = self.commands_sent.load(Ordering::Acquire);
            if self.commands_done.load(Ordering::Acquire) >= sent {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn stop(&mut self) {
        self.notifications = None;
        self.stop.store(true, Ordering::Release);
        if let Ok(_guard) = self.wake.0.lock() {
            self.wake.1.notify_all();
        }
        if let Ok(_guard) = self.query_wake.0.lock() {
            self.query_wake.1.notify_all();
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for SmtcMediaMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
struct Worker {
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<Commands>, Condvar)>,
    commands_sent: Arc<AtomicU64>,
    commands_done: Arc<AtomicU64>,
    query_wake: Arc<(Mutex<bool>, Condvar)>,
    notified: Arc<AtomicBool>,
    revision: Arc<AtomicU64>,
    timeline_revision: Arc<AtomicU64>,
    shared: Arc<Mutex<SharedState>>,
    /// The `MediaRemote` helper while it answers; started and replaced by the query thread.
    remote: Arc<Mutex<Option<Helper>>>,
    source_filter: MediaSourceFilter,
    fetch_artwork: bool,
    exclude_browsers: bool,
}

/// The command counts when a query began.
#[derive(Debug, Clone, Copy)]
struct QueryStart {
    sent: u64,
    done: u64,
}

impl Worker {
    /// The query thread: asks the players every [`POLL_INTERVAL`], and soon after a command or a
    /// player notification.
    fn run(&self) {
        let mut previous = MediaMetadataSnapshot::default();
        let mut held = 0;
        let mut schedule = Schedule::default();
        let mut upgrade = Upgrade::default();
        while !self.stop.load(Ordering::Acquire) {
            if self.paused.load(Ordering::Acquire) {
                self.sleep();
                continue;
            }
            if self.notified.swap(false, Ordering::AcqRel) {
                schedule.players.iter_mut().for_each(Backoff::reset);
            }
            let start = self.query_start();
            let (mut next, sampled_at) = self.query(&mut schedule, Instant::now());
            if holds_previous(&previous, &next, &mut held) {
                self.sleep();
                continue;
            }
            // `MediaRemote` sends the cover with the report, sometimes a moment after the track.
            let fresh = next.thumbnail_bytes.take();
            let same_track = previous.has_same_track_key(&next);
            if !same_track {
                upgrade = Upgrade::default();
            }
            // The app's own cover, larger than what `MediaRemote` passes on; asked again a few
            // times while it does not come.
            let own = if self.wants_own_cover(&next) && upgrade.due(Instant::now()) {
                let own = self.own_cover(&next);
                upgrade.record(own.is_some(), Instant::now());
                own
            } else {
                None
            };
            if same_track
                && own.is_none()
                && (fresh.is_none() || previous.thumbnail_bytes.is_some())
            {
                next.thumbnail_bytes.clone_from(&previous.thumbnail_bytes);
                next.thumbnail_rev = previous.thumbnail_rev;
                next.cover.clone_from(&previous.cover);
            } else {
                next.thumbnail_bytes = own.or(fresh);
                next.thumbnail_rev = previous.thumbnail_rev.wrapping_add(u64::from(
                    previous.thumbnail_bytes.is_some() || next.thumbnail_bytes.is_some(),
                ));
                next.cover = decode_cover(&next);
            }
            if self.publish(next.clone(), sampled_at, start) {
                previous = next;
            }
            self.sleep();
        }
    }

    /// The transport thread: runs commands as they come.
    fn run_transport(&self) {
        while let Some((commands, sent)) = self.wait_for_commands() {
            let source = self
                .shared
                .lock()
                .map(|shared| shared.snapshot.source_app_id.clone())
                .unwrap_or_default();
            for command in commands {
                let sent_to_helper = remote_command(command).is_some_and(|word| {
                    self.remote
                        .lock()
                        .is_ok_and(|remote| remote.as_ref().is_some_and(|h| h.send(word)))
                });
                if sent_to_helper {
                    continue;
                }
                if let Some((process, script)) = transport_script(&source, command)
                    && process::running_names().contains(process)
                {
                    self.script(script, MAX_TEXT_BYTES);
                }
            }
            self.commands_done.store(sent, Ordering::Release);
            // The player answered a command: ask it again even if it failed before.
            self.notified.store(true, Ordering::Release);
            // The player has the command now: ask it for the outcome.
            if let Ok(mut now) = self.query_wake.0.lock() {
                *now = true;
                self.query_wake.1.notify_all();
            }
        }
    }

    /// Waits until a command was sent that is not done yet, then takes the queue. `None` on stop.
    fn wait_for_commands(&self) -> Option<(Vec<Command>, u64)> {
        let mut pending = self.wake.0.lock().ok()?;
        loop {
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            // Clicks that cancel each other leave the queue empty but still count as sent.
            if self.commands_sent.load(Ordering::Acquire)
                != self.commands_done.load(Ordering::Acquire)
            {
                return Some(Self::take(&mut pending, &self.commands_sent));
            }
            pending = self.wake.1.wait(pending).ok()?;
        }
    }

    /// The command counts now. `done` is read first: if they are equal, nothing was in flight.
    fn query_start(&self) -> QueryStart {
        let done = self.commands_done.load(Ordering::Acquire);
        QueryStart {
            sent: self.commands_sent.load(Ordering::Acquire),
            done,
        }
    }

    /// Shares `next`, unless a command was in flight when the query began or was sent after: then
    /// the answer may predate the command and would undo its optimistic state. Compares with the
    /// shared snapshot, which holds that state. Returns whether `next` was shared.
    fn publish(&self, next: MediaMetadataSnapshot, sampled_at: Instant, start: QueryStart) -> bool {
        let Ok(mut shared) = self.shared.lock() else {
            return false;
        };
        // Checked under the `shared` lock: `send_transport` counts a command before it flips.
        if start.done != start.sent || self.commands_sent.load(Ordering::Acquire) != start.sent {
            return false;
        }
        let current = &shared.snapshot;
        let changed = next.metadata_or_state_differs(current);
        let moved =
            next.position_sec != current.position_sec || next.duration_sec != current.duration_sec;
        shared.snapshot = next;
        shared.sampled_at = sampled_at;
        drop(shared);
        if changed {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        if moved {
            self.timeline_revision.fetch_add(1, Ordering::AcqRel);
        }
        true
    }

    /// Waits for the next query: [`POLL_INTERVAL`], or less after a command.
    fn sleep(&self) {
        // `stop` and the flag are checked under the lock, so that no notification is missed.
        if let Ok(mut now) = self.query_wake.0.lock() {
            if !*now && !self.stop.load(Ordering::Acquire) {
                now = match self.query_wake.1.wait_timeout(now, POLL_INTERVAL) {
                    Ok((now, _)) => now,
                    Err(_) => return,
                };
            }
            *now = false;
        }
    }

    /// Takes the queued commands, with the command count read when they were taken.
    fn take(pending: &mut Commands, sent: &AtomicU64) -> (Vec<Command>, u64) {
        pending.base = None;
        (
            pending.commands.drain(..).collect(),
            sent.load(Ordering::Acquire),
        )
    }

    #[cfg(test)]
    fn take_commands(&self) -> (Vec<Command>, u64) {
        self.wake
            .0
            .lock()
            .map(|mut pending| Self::take(&mut pending, &self.commands_sent))
            .unwrap_or_default()
    }

    fn command(&self, program: &str, args: &[&str], max_bytes: u64) -> Option<String> {
        let output = subprocess::run(program, args, SCRIPT_TIMEOUT, max_bytes, &self.stop)?;
        Some(String::from_utf8_lossy(&output).into_owned())
    }

    fn script(&self, script: &str, max_bytes: u64) -> Option<String> {
        self.command("/usr/bin/osascript", &["-e", script], max_bytes)
    }

    /// The first playing source, else the first paused one, else nothing; with the time the
    /// answer was sampled. Only running apps that are due in `schedule` are asked.
    fn query(&self, schedule: &mut Schedule, now: Instant) -> (MediaMetadataSnapshot, Instant) {
        if let Some(answer) = self.remote_query(schedule, now) {
            return answer;
        }
        let running = process::running_names();
        let mut paused = None;
        for ((process, source, script), backoff) in PLAYERS.into_iter().zip(&mut schedule.players) {
            if !self.source_filter.matches(source)
                || !running.contains(process)
                || !backoff.due(now)
            {
                continue;
            }
            let started = Instant::now();
            let output = self.script(script, MAX_TEXT_BYTES);
            let sampled_at = midpoint(started, Instant::now());
            let answer = output.and_then(|out| parse_player(&out, source));
            // A stopped player backs off like a failing one: Music and Spotify post a
            // notification when playback starts, and that resets the wait (REPORT PERF-01).
            backoff.record(
                answer.is_some(),
                Duration::ZERO,
                POLL_INTERVAL,
                Instant::now(),
            );
            match answer {
                Some(s) if s.state == MediaPlaybackState::Playing => return (s, sampled_at),
                Some(s) => paused = paused.or(Some((s, sampled_at))),
                None => {}
            }
        }
        if !self.exclude_browsers {
            for ((process, source, script), tab) in BROWSERS.into_iter().zip(&mut schedule.tabs) {
                if !self.source_filter.matches(source) || !running.contains(process) {
                    tab.last = None;
                    continue;
                }
                if let Some(snapshot) = self.scan_tab(script, source, tab, now) {
                    return (snapshot.clone(), Instant::now());
                }
            }
        }
        paused.unwrap_or_else(|| (MediaMetadataSnapshot::default(), Instant::now()))
    }

    /// The browser's `YouTube Music` tab, asked every [`BROWSER_INTERVAL`] and kept in between.
    fn scan_tab<'a>(
        &self,
        script: &str,
        source: &str,
        tab: &'a mut TabScan,
        now: Instant,
    ) -> Option<&'a MediaMetadataSnapshot> {
        if tab.backoff.due(now) {
            let output = self.script(script, MAX_TEXT_BYTES);
            tab.backoff.record(
                output.is_some(),
                BROWSER_INTERVAL,
                BROWSER_INTERVAL,
                Instant::now(),
            );
            tab.last = output.and_then(|out| parse_tab_title(&out, source));
        }
        tab.last.as_ref()
    }

    /// The `MediaRemote` helper's report, starting the helper when it is due; `None` while no
    /// helper answers, so the scripts are asked instead.
    fn remote_query(
        &self,
        schedule: &mut Schedule,
        now: Instant,
    ) -> Option<(MediaMetadataSnapshot, Instant)> {
        let mut remote = self.remote.lock().ok()?;
        if remote.as_ref().is_some_and(|helper| !helper.alive(now)) {
            *remote = None;
            schedule
                .remote
                .record(false, Duration::ZERO, REMOTE_RETRY, now);
        }
        if remote.is_none() {
            if !schedule.remote.due(now) {
                return None;
            }
            *remote = Helper::start(self.waker());
            schedule.remote.record(
                remote.is_some(),
                Duration::ZERO,
                REMOTE_RETRY,
                Instant::now(),
            );
        }
        let answer = remote.as_ref()?.answer()?;
        drop(remote);
        let report = answer.now_playing;
        let stopped = (MediaMetadataSnapshot::default(), answer.sampled_at);
        if report.state == RemoteState::None {
            return Some(stopped);
        }
        let source_app_id = match mediaremote::source(&report.bundle_id, &report.parent_bundle_id) {
            Source::Player(id) => id.to_string(),
            Source::Browser(_) if self.exclude_browsers => return Some(stopped),
            Source::Browser(index) => {
                let (process, source, script) = BROWSERS[index];
                let youtube_music = report.app_name == YOUTUBE_MUSIC
                    || (process::running_names().contains(process)
                        && self
                            .scan_tab(script, source, &mut schedule.tabs[index], now)
                            .is_some());
                if youtube_music {
                    format!("youtube-music@{source}")
                } else {
                    source.to_string()
                }
            }
            Source::Other(id) => id,
        };
        if !self.source_filter.matches(&source_app_id) {
            return Some(stopped);
        }
        let snapshot = MediaMetadataSnapshot {
            title: clip(&report.title),
            artist: clip(&report.artist),
            album_title: clip(&report.album),
            source_app_id,
            state: if report.state == RemoteState::Playing {
                MediaPlaybackState::Playing
            } else {
                MediaPlaybackState::Paused
            },
            position_sec: report.position,
            duration_sec: report.duration,
            thumbnail_bytes: answer.cover.filter(|_| self.fetch_artwork),
            ..Default::default()
        };
        Some((snapshot, answer.sampled_at))
    }

    /// Asks the query thread for an answer now; the helper calls it after each line.
    fn waker(&self) -> impl Fn() + Send + 'static {
        let query_wake = Arc::clone(&self.query_wake);
        move || {
            if let Ok(mut now) = query_wake.0.lock() {
                *now = true;
                query_wake.1.notify_all();
            }
        }
    }

    /// Whether `snapshot`'s app has a cover of its own: Music, Spotify and `YouTube Music` tabs.
    /// `MediaRemote` brings the cover of any app, at the size the app gave it.
    fn wants_own_cover(&self, snapshot: &MediaMetadataSnapshot) -> bool {
        self.fetch_artwork
            && snapshot.has_track_info()
            && (matches!(snapshot.source_app_id.as_str(), "AppleMusic" | "Spotify")
                || browser_index(&snapshot.source_app_id).is_some())
    }

    /// The cover from the app itself (ADR 0015): Music's artwork bytes, Spotify's `artwork url`
    /// from its CDN, or the picture of the video in a `YouTube Music` watch tab, cut square. Only
    /// running apps are asked.
    fn own_cover(&self, snapshot: &MediaMetadataSnapshot) -> Option<Arc<[u8]>> {
        let running = process::running_names();
        let file = match snapshot.source_app_id.as_str() {
            "AppleMusic" if running.contains("Music") => {
                let output =
                    self.script(covers::MUSIC_ARTWORK_SCRIPT, MAX_ARTWORK_BYTES * 2 + 64)?;
                parse_raw_data(&output)?
            }
            "Spotify" if running.contains("Spotify") => {
                let output = self.script(covers::SPOTIFY_ARTWORK_SCRIPT, MAX_TEXT_BYTES)?;
                covers::fetch(&covers::spotify_cover_url(&output)?, &self.stop)?
            }
            source => {
                let index = browser_index(source)?;
                if !running.contains(BROWSERS[index].0) {
                    return None;
                }
                let output = self.script(covers::WATCH_TAB_SCRIPTS[index], MAX_TEXT_BYTES)?;
                let id = covers::watch_tab_id(&output, &snapshot.title)?;
                let picture = covers::youtube_picture_urls(id)
                    .find_map(|url| covers::fetch(&url, &self.stop))?;
                covers::square_cover(&picture)?
            }
        };
        Some(Arc::from(file))
    }
}

/// When a source is asked next. A failed answer (script error, timeout, denied permission, or a
/// stopped player) doubles the wait up to [`MAX_BACKOFF`]; an answer resets it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Backoff {
    failures: u32,
    next: Option<Instant>,
}

impl Backoff {
    fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// Records an answer at `now`: next ask after `interval`, or after `retry` doubled per
    /// failure in a row.
    fn record(&mut self, ok: bool, interval: Duration, retry: Duration, now: Instant) {
        self.failures = if ok {
            0
        } else {
            self.failures.saturating_add(1)
        };
        let wait = if ok {
            interval
        } else {
            retry
                .saturating_mul(1 << self.failures.min(16))
                .min(MAX_BACKOFF)
        };
        self.next = Some(now + wait);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// A browser's last `YouTube Music` tab, kept between scans.
#[derive(Debug, Default)]
struct TabScan {
    backoff: Backoff,
    last: Option<MediaMetadataSnapshot>,
}

/// The query thread's per-source state, in the order of [`PLAYERS`] and [`BROWSERS`].
#[derive(Debug, Default)]
struct Schedule {
    players: [Backoff; PLAYERS.len()],
    tabs: [TabScan; BROWSERS.len()],
    remote: Backoff,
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

/// The browser of a `YouTube Music` source id (`youtube-music@chrome`) or of a tab found by
/// [`BROWSERS`]' scripts (`chrome`), as an index into [`BROWSERS`].
fn browser_index(source_app_id: &str) -> Option<usize> {
    let source = source_app_id
        .strip_prefix("youtube-music@")
        .unwrap_or(source_app_id);
    BROWSERS.iter().position(|(_, id, _)| *id == source)
}

/// A tab title without the site's name.
fn without_site_suffix(title: &str) -> &str {
    title
        .strip_suffix("| YouTube Music")
        .or_else(|| title.strip_suffix("- YouTube Music"))
        .unwrap_or(title)
        .trim()
}

/// A `YouTube Music` tab only tells the title; a titled tab is taken to be playing.
fn parse_tab_title(output: &str, source: &str) -> Option<MediaMetadataSnapshot> {
    let title = without_site_suffix(output.trim());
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

/// The cover in `snapshot.thumbnail_bytes`, decoded once per track so the renderer and the
/// scripts get its pixels and colors from `snapshot.cover`.
fn decode_cover(snapshot: &MediaMetadataSnapshot) -> Option<Arc<MediaCover>> {
    let file = snapshot.thumbnail_bytes.as_deref()?;
    MediaCover::decode_from(file, &snapshot.source_app_id).map(Arc::new)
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
            transport_script("AppleMusic", Command::Next),
            Some(("Music", "tell application \"Music\" to next track"))
        );
        assert_eq!(
            transport_script("Spotify", Command::Toggle),
            Some(("Spotify", "tell application \"Spotify\" to playpause"))
        );
        assert!(!can_control("chrome"));
        assert!(!can_control(""));
    }

    #[test]
    fn repeat_is_music_s_own_setting_and_a_seek_on_spotify() {
        assert_eq!(
            transport_script("AppleMusic", Command::RepeatOne),
            Some((
                "Music",
                "tell application \"Music\" to set song repeat to one"
            ))
        );
        assert_eq!(
            transport_script("AppleMusic", Command::RepeatOff),
            Some((
                "Music",
                "tell application \"Music\" to set song repeat to off"
            ))
        );
        assert_eq!(
            transport_script("Spotify", Command::SeekToStart),
            Some((
                "Spotify",
                "tell application \"Spotify\" to set player position to 0"
            ))
        );
        assert_eq!(transport_script("Spotify", Command::RepeatOne), None);
        assert_eq!(transport_script("chrome", Command::SeekToStart), None);
        assert_eq!(remote_command(Command::SeekToStart), None);
        assert!(can_repeat("AppleMusic") && can_repeat("Spotify"));
        assert!(!can_repeat("com.google.android.apps.youtube.music") && !can_repeat(""));
    }

    fn music(state: MediaPlaybackState, position_sec: f64) -> MediaMetadataSnapshot {
        MediaMetadataSnapshot {
            title: "Song".to_string(),
            source_app_id: "AppleMusic".to_string(),
            state,
            position_sec,
            duration_sec: 200.0,
            ..Default::default()
        }
    }

    fn shared(snapshot: MediaMetadataSnapshot, sampled_at: Instant) -> SharedState {
        SharedState {
            snapshot,
            sampled_at,
        }
    }

    #[test]
    fn play_pause_flips_playing_to_paused_and_freezes_the_position() {
        let sampled = Instant::now();
        let now = sampled + Duration::from_millis(1500);
        let mut state = shared(music(MediaPlaybackState::Playing, 10.0), sampled);
        assert!(toggle_optimistically(&mut state, now));
        assert_eq!(state.snapshot.state, MediaPlaybackState::Paused);
        assert!((state.snapshot.position_sec - 11.5).abs() < 1e-9);
        assert_eq!(state.sampled_at, now);
    }

    #[test]
    fn play_pause_flips_paused_to_playing_and_restamps() {
        let sampled = Instant::now();
        let now = sampled + Duration::from_secs(30);
        let mut state = shared(music(MediaPlaybackState::Paused, 10.0), sampled);
        assert!(toggle_optimistically(&mut state, now));
        assert_eq!(state.snapshot.state, MediaPlaybackState::Playing);
        assert!((state.snapshot.position_sec - 10.0).abs() < 1e-9);
        assert_eq!(state.sampled_at, now);
    }

    #[test]
    fn play_pause_on_an_uncontrollable_or_empty_source_changes_nothing() {
        let sampled = Instant::now();
        let now = sampled + Duration::from_secs(1);
        let tab = parse_tab_title("Song | YouTube Music\n", "chrome").unwrap();
        for snapshot in [
            tab,
            MediaMetadataSnapshot::default(),
            music(MediaPlaybackState::Stopped, 0.0),
        ] {
            let mut state = shared(snapshot.clone(), sampled);
            assert!(!toggle_optimistically(&mut state, now));
            assert_eq!(state.snapshot.state, snapshot.state);
            assert_eq!(state.sampled_at, sampled);
        }
    }

    #[test]
    fn send_transport_bumps_revision_so_the_ui_sees_the_flip() {
        let monitor = SmtcMediaMonitor::idle(music(MediaPlaybackState::Playing, 10.0));
        let (mut rev, mut timeline) = (0, 0);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        let snapshot = monitor.snapshot_if_changed(&mut rev).unwrap();
        assert_eq!(snapshot.state, MediaPlaybackState::Paused);
        assert!(monitor.timeline_if_changed(&mut timeline).is_some());
        monitor.send_transport(MediaTransportCommand::PlayPause);
        let snapshot = monitor.snapshot_if_changed(&mut rev).unwrap();
        assert_eq!(snapshot.state, MediaPlaybackState::Playing);
        // Previous and Next do not guess the outcome.
        monitor.send_transport(MediaTransportCommand::Next);
        assert!(monitor.snapshot_if_changed(&mut rev).is_none());
        assert_eq!(queued(&monitor), [Command::Next]);
    }

    fn spotify(state: MediaPlaybackState) -> MediaMetadataSnapshot {
        MediaMetadataSnapshot {
            source_app_id: "Spotify".to_string(),
            ..music(state, 10.0)
        }
    }

    fn queued(monitor: &SmtcMediaMonitor) -> Vec<Command> {
        monitor
            .wake
            .0
            .lock()
            .unwrap()
            .commands
            .iter()
            .copied()
            .collect()
    }

    #[test]
    fn play_pause_sends_the_target_state() {
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Playing));
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert_eq!(queued(&monitor), [Command::Pause]);
        assert_eq!(
            transport_script("Spotify", Command::Pause),
            Some(("Spotify", "tell application \"Spotify\" to pause"))
        );
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Paused));
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert_eq!(queued(&monitor), [Command::Play]);
    }

    #[test]
    fn queued_play_pause_clicks_collapse_to_the_last_target() {
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Playing));
        monitor.send_transport(MediaTransportCommand::PlayPause);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert!(
            queued(&monitor).is_empty(),
            "an even number of clicks sends nothing"
        );
        assert_eq!(monitor.latest().state, MediaPlaybackState::Playing);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert_eq!(queued(&monitor), [Command::Pause]);
    }

    #[test]
    fn next_between_two_play_pause_clicks_is_kept_alone() {
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Playing));
        monitor.send_transport(MediaTransportCommand::PlayPause);
        monitor.send_transport(MediaTransportCommand::Next);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert_eq!(queued(&monitor), [Command::Next]);
    }

    #[test]
    fn play_pause_without_a_known_state_toggles() {
        for snapshot in [
            spotify(MediaPlaybackState::Stopped),
            MediaMetadataSnapshot::default(),
        ] {
            let monitor = SmtcMediaMonitor::idle(snapshot);
            monitor.send_transport(MediaTransportCommand::PlayPause);
            assert_eq!(queued(&monitor), [Command::Toggle]);
        }
    }

    #[test]
    fn a_click_after_the_worker_took_the_queue_starts_a_new_target() {
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Playing));
        let worker = monitor.worker(MediaSourceFilter::All, false, false);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        let (taken, _) = worker.take_commands();
        assert_eq!(taken, [Command::Pause]);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        assert_eq!(queued(&monitor), [Command::Play]);
    }

    #[test]
    fn a_query_that_overlaps_a_command_is_dropped() {
        let monitor = SmtcMediaMonitor::idle(music(MediaPlaybackState::Playing, 10.0));
        let worker = monitor.worker(MediaSourceFilter::All, false, false);
        let before = worker.query_start();
        monitor.send_transport(MediaTransportCommand::PlayPause);
        let mut rev = 0;
        let _ = monitor.snapshot_if_changed(&mut rev);
        let stale = music(MediaPlaybackState::Playing, 11.0);
        assert!(!worker.publish(stale.clone(), Instant::now(), before));
        assert_eq!(monitor.latest().state, MediaPlaybackState::Paused);
        assert!(monitor.snapshot_if_changed(&mut rev).is_none());
        // A query that started while the command was still running is dropped too.
        let in_flight = worker.query_start();
        assert!(!worker.publish(stale.clone(), Instant::now(), in_flight));
        assert_eq!(monitor.latest().state, MediaPlaybackState::Paused);
        // A query that started after the command finished is published.
        let (_, sent) = worker.take_commands();
        monitor.commands_done.store(sent, Ordering::Release);
        let fresh = worker.query_start();
        assert!(worker.publish(stale, Instant::now(), fresh));
        assert_eq!(
            monitor.snapshot_if_changed(&mut rev).unwrap().state,
            MediaPlaybackState::Playing
        );
    }

    #[test]
    fn clicks_that_cancel_out_still_finish_on_the_transport_thread() {
        let monitor = SmtcMediaMonitor::idle(spotify(MediaPlaybackState::Playing));
        let worker = monitor.worker(MediaSourceFilter::All, false, false);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        monitor.send_transport(MediaTransportCommand::PlayPause);
        let (commands, sent) = worker.wait_for_commands().unwrap();
        assert!(commands.is_empty());
        assert_eq!(sent, 2);
    }

    #[test]
    fn the_transport_thread_runs_while_a_query_would_be_slow() {
        let mut monitor = SmtcMediaMonitor::idle(MediaMetadataSnapshot::default());
        let worker = monitor.worker(MediaSourceFilter::All, false, false);
        monitor
            .threads
            .push(thread::spawn(move || worker.run_transport()));
        // An empty snapshot has no controllable source, so the command runs no script.
        monitor.send_transport(MediaTransportCommand::Next);
        let deadline = Instant::now() + Duration::from_secs(5);
        while monitor.commands_done.load(Ordering::Acquire) != 1 {
            assert!(Instant::now() < deadline, "command not finished");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            *monitor.query_wake.0.lock().unwrap(),
            "the query thread is woken"
        );
        monitor.stop();
    }

    #[test]
    fn player_scripts_do_not_round_the_position() {
        for script in [MUSIC_SCRIPT, SPOTIFY_SCRIPT] {
            assert!(!script.contains("round p"), "{script}");
            assert!(script.ends_with("& d & p\nend tell"), "{script}");
        }
    }

    #[test]
    fn exponent_positions_parse() {
        assert!((seconds("1,2345E+4\n") - 12_345.0).abs() < 1e-9);
        assert!((seconds("83,417") - 83.417).abs() < 1e-9);
    }

    #[test]
    fn sample_time_is_the_middle_of_the_query() {
        let start = Instant::now();
        let end = start + Duration::from_millis(800);
        assert_eq!(midpoint(start, end), start + Duration::from_millis(400));
        assert_eq!(midpoint(end, start), end);
    }

    #[test]
    fn failures_double_the_wait_up_to_a_minute() {
        let now = Instant::now();
        let mut backoff = Backoff::default();
        assert!(backoff.due(now));
        let retry = Duration::from_secs(10);
        let waits: Vec<Duration> = (0..4)
            .map(|_| {
                backoff.record(false, Duration::ZERO, retry, now);
                backoff.next.unwrap() - now
            })
            .collect();
        assert_eq!(waits, [20, 40, 60, 60].map(Duration::from_secs));
        assert!(!backoff.due(now + Duration::from_secs(59)));
        backoff.reset();
        assert!(backoff.due(now));
    }

    #[test]
    fn an_answer_resets_the_failures_and_waits_the_interval() {
        let now = Instant::now();
        let mut backoff = Backoff::default();
        backoff.record(false, BROWSER_INTERVAL, BROWSER_INTERVAL, now);
        backoff.record(true, BROWSER_INTERVAL, BROWSER_INTERVAL, now);
        assert_eq!(backoff.failures, 0);
        assert!(!backoff.due(now + Duration::from_secs(14)));
        assert!(backoff.due(now + BROWSER_INTERVAL));
        // Players answered are asked at every query.
        backoff.record(true, Duration::ZERO, POLL_INTERVAL, now);
        assert!(backoff.due(now));
    }

    #[test]
    fn browser_scripts_filter_tabs_in_one_event_per_window() {
        for (_, _, script) in BROWSERS {
            assert!(script.contains("of every tab of w whose URL starts with"));
            assert!(!script.contains("repeat with t"));
        }
    }

    #[test]
    fn raw_data_is_decoded_from_hex() {
        assert_eq!(parse_raw_data("«data tdtaFFD8»\n"), Some(vec![0xff, 0xd8]));
        assert_eq!(parse_raw_data("«data tdtaF»"), None);
        assert_eq!(parse_raw_data("missing value"), None);
    }

    #[test]
    fn decode_cover_reads_the_artwork_and_skips_what_is_not_an_image() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 40, 40, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut snapshot = MediaMetadataSnapshot {
            thumbnail_bytes: Some(Arc::from(png.as_slice())),
            ..MediaMetadataSnapshot::default()
        };
        let cover = decode_cover(&snapshot).expect("a PNG decodes");
        assert!(cover.is_from(&png));

        snapshot.thumbnail_bytes = Some(Arc::from(&b"not an image"[..]));
        assert!(decode_cover(&snapshot).is_none());
        snapshot.thumbnail_bytes = None;
        assert!(decode_cover(&snapshot).is_none());
    }
}
