//! Options, host setup and the run loop helpers shared by every wallpaper type.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{
    DesktopHost, DesktopHostConfig, HostFrameEvents, PausePolicy, wake_main_loop,
};

use crate::own_music::OwnMusic;
use crate::{parse_opt_u64_flag, parse_str_flag};

use super::audio::{OtherAudioMute, OtherAudioSettings};
use super::play::LiveSound;

/// Line printed on stdout once the first frame is up (the supervisor waits for it).
const READY_LINE: &str = "frame-ready";
/// A hidden wallpaper is revealed after this long even without a first frame.
const REVEAL_TIMEOUT: Duration = Duration::from_secs(5);
/// Event poll interval; nothing is drawn between changes.
pub(super) const POLL: Duration = Duration::from_millis(100);
/// Paces frames against a deadline that moves by one frame per tick, so the time spent polling
/// and rendering, and an overshoot of the previous wait, do not stretch the frame period.
#[derive(Debug, Default)]
pub(crate) struct FramePacer {
    deadline: Option<Instant>,
}

impl FramePacer {
    /// How long to wait after a frame that ended at `now`. A deadline that is already past moves
    /// to `now`, so a stall is not caught up with a burst of frames.
    pub(crate) fn wait(&mut self, frame: Duration, now: Instant) -> Duration {
        let next = self.deadline.map_or(now + frame, |d| d + frame).max(now);
        self.deadline = Some(next);
        next - now
    }

    /// Whether the next frame may start at `at`.
    pub(crate) fn is_due(&self, at: Instant) -> bool {
        self.deadline.is_none_or(|deadline| at >= deadline)
    }

    /// The time from `now` until the next frame may start.
    pub(crate) fn until_due(&self, now: Instant) -> Duration {
        self.deadline.map_or(Duration::ZERO, |deadline| {
            deadline.saturating_duration_since(now)
        })
    }

    /// Forgets the deadline while no frame is due (paused or static).
    pub(crate) fn reset(&mut self) {
        self.deadline = None;
    }
}

/// Options shared by the image and video runners.
pub(super) struct RunOptions {
    pub(super) monitor: Option<String>,
    pub(super) max_seconds: Option<u64>,
    /// Start transparent, then reveal and print [`READY_LINE`].
    announce_ready: bool,
    /// Stop when stdin closes, so a worker never outlives the UI that started it.
    exit_on_stdin_eof: bool,
    pub(super) pause_policy: PausePolicy,
    /// Idle time after which the wallpaper covers the desktop icons (#113); `None` when off.
    pub(super) icon_cover_after: Option<Duration>,
    /// The worker's flags when they name added music (`--music`, #118), else empty.
    pub(super) music_flags: Vec<String>,
    /// Whether the wallpaper may make sound; muted for good, added music does not start.
    pub(super) audible: bool,
    /// The wallpaper's volume, `0..=100`; read by the scene runner for its sound layers.
    pub(super) volume: u8,
    /// Mute while another app plays sound; read by runners without a sound of their own.
    pub(super) other_audio: OtherAudioSettings,
    /// Clone mode on every display with one decode for a video (#85, experimental).
    pub(super) single_decode: bool,
    /// Span mode: one wallpaper across every display (`--span`, Phase 16).
    pub(super) span: bool,
    /// A video's play limit (#94): `None` loops, `0` plays once, else seconds.
    pub(super) stop_after: Option<u32>,
}

impl RunOptions {
    pub(super) fn from_args(args: &[String]) -> Self {
        Self {
            monitor: parse_str_flag(args, "--monitor").map(str::to_string),
            max_seconds: parse_opt_u64_flag(args, "--seconds"),
            announce_ready: parse_str_flag(args, "--ready-event").is_some(),
            exit_on_stdin_eof: args.iter().any(|a| a == "--exit-on-stdin-eof"),
            pause_policy: PausePolicy::default(),
            icon_cover_after: None,
            music_flags: Vec::new(),
            audible: false,
            volume: 100,
            other_audio: OtherAudioSettings::default(),
            single_decode: false,
            span: args.iter().any(|a| a == "--span"),
            stop_after: None,
        }
    }

    /// The music added to the wallpaper, if any and the wallpaper is not muted for good.
    pub(super) fn start_music(&self) -> Option<OwnMusic> {
        if self.music_flags.is_empty() {
            return None;
        }
        OwnMusic::start(&self.music_flags, !self.audible)
    }

    pub(super) fn stop_flag(&self) -> Result<Arc<AtomicBool>, String> {
        let stop = stop_on_ctrl_c()?;
        if self.exit_on_stdin_eof {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                // Blocked in `read` until the parent goes; no one waits on it (REPORT PERF-14).
                frame_audio::qos::set_current_thread_utility();
                // Returns on EOF or on a read error; both mean the parent is gone. The parent's
                // lines in between ask for a replay (#94).
                super::play::watch_stdin(wake_main_loop);
                stop.store(true, Ordering::Release);
                wake_main_loop();
            });
        }
        Ok(stop)
    }
}

/// Added music (#118) for a wallpaper without sound of its own: a still image or a scene.
pub(super) struct AddedMusic {
    music: OwnMusic,
    other: OtherAudioMute,
    live: LiveSound,
}

impl AddedMusic {
    pub(super) fn start(options: &RunOptions) -> Option<Self> {
        let music = options.start_music()?;
        Some(Self {
            music,
            other: OtherAudioMute::new(&options.other_audio, true),
            live: LiveSound::default(),
        })
    }

    /// Silent while every display is paused, the sound rules ask for it, a Mute rule applies or
    /// the manager muted it. Takes the manager's volume changes.
    pub(super) fn update(&mut self, events: &HostFrameEvents) {
        if let Some(volume) = self.live.poll() {
            self.music.set_volume(volume);
        }
        let paused = events.all_monitors_paused();
        self.other.set_paused(paused);
        let silenced = self.other.silenced(events.window_mute);
        let muted = silenced || events.app_rule_mute || self.live.muted();
        self.music.update(paused, muted);
    }
}

/// Reveals transparent windows once every display has drawn, then tells the parent.
pub(super) struct Reveal {
    since: Option<Instant>,
}

impl Reveal {
    pub(super) fn new(options: &RunOptions) -> Self {
        Self {
            since: options.announce_ready.then(Instant::now),
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.since.is_some()
    }

    pub(super) fn update(&mut self, host: &DesktopHost, drawn: bool) {
        if self
            .since
            .is_some_and(|since| drawn || since.elapsed() >= REVEAL_TIMEOUT)
        {
            host.reveal_windows();
            println!("{READY_LINE}");
            self.since = None;
        }
    }
}

/// Sets the returned flag on Ctrl-C.
fn stop_on_ctrl_c() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);
    ctrlc::set_handler(move || {
        stop_handler.store(true, Ordering::Release);
        wake_main_loop();
    })
    .map_err(|e| format!("failed to install Ctrl-C handler: {e}"))?;
    Ok(stop)
}

/// `track_cursor`: whether the wallpaper follows the cursor or takes clicks; image and video do
/// not, and then the host reads neither the cursor nor the window list for it.
pub(super) fn open_host(options: &RunOptions, track_cursor: bool) -> Result<DesktopHost, String> {
    let mut host = DesktopHost::new(DesktopHostConfig {
        enable_raw_mouse_input: track_cursor,
        target_monitor: options.monitor.clone(),
        start_hidden: options.announce_ready,
        pause_policy: options.pause_policy.clone(),
        ..DesktopHostConfig::default()
    })
    .map_err(|e| e.to_string())?;
    host.set_icon_cover_after(options.icon_cover_after);
    Ok(host)
}

/// The idle time after which the desktop icons are covered; `0` minutes is off.
pub(super) fn icon_cover_after(minutes: u32) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(u64::from(minutes.min(1440)) * 60))
}

pub(super) fn print_monitors(host: &DesktopHost) {
    for window in host.windows() {
        let m = window.monitor();
        println!(
            "  [{}] {}x{} at ({}, {}), primary: {}",
            m.device_name,
            m.bounds.width(),
            m.bounds.height(),
            m.bounds.left,
            m.bounds.top,
            m.is_primary
        );
    }
}

/// Pumps the desktop host until Ctrl-C or `max_seconds`, calling `tick` after every poll.
/// `tick` returns how long to wait until the next one.
pub(super) fn run_until_stopped(
    host: &mut DesktopHost,
    stop: &AtomicBool,
    max_seconds: Option<u64>,
    mut tick: impl FnMut(&DesktopHost, &HostFrameEvents) -> Result<Duration, String>,
) -> Result<(), String> {
    let start = Instant::now();
    let end = max_seconds.map(|s| start + Duration::from_secs(s));
    while !stop.load(Ordering::Acquire) {
        if end.is_some_and(|end| Instant::now() >= end) {
            break;
        }
        let events = host.poll_events(false).map_err(|e| e.to_string())?;
        let wait = tick(host, &events)?;
        // A long wait does not run past `max_seconds`.
        let wait = end.map_or(wait, |end| {
            wait.min(end.saturating_duration_since(Instant::now()))
        });
        host.wait_for_events(wait);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_cover_is_off_at_zero_and_capped_at_a_day() {
        assert_eq!(icon_cover_after(0), None);
        assert_eq!(icon_cover_after(5), Some(Duration::from_secs(300)));
        assert_eq!(icon_cover_after(10_000), Some(Duration::from_secs(86_400)));
    }

    #[test]
    fn frame_pacer_keeps_the_period_when_a_frame_runs_late() {
        let frame = Duration::from_millis(30);
        let t0 = Instant::now();
        let mut pacer = FramePacer::default();
        // First frame: a full frame from now.
        assert_eq!(pacer.wait(frame, t0), frame);
        // The wait overshot by 2 ms and the frame took 5 ms: the deadline still moves by 30 ms.
        let now = t0 + frame + Duration::from_millis(7);
        assert_eq!(pacer.wait(frame, now), Duration::from_millis(23));
        // Far behind: no burst, the deadline restarts at now.
        let late = t0 + Duration::from_millis(500);
        assert_eq!(pacer.wait(frame, late), Duration::ZERO);
        assert_eq!(pacer.wait(frame, late), frame);
        pacer.reset();
        let later = late + Duration::from_secs(1);
        assert_eq!(pacer.wait(frame, later), frame);
    }

    #[test]
    fn worker_flags_are_read() {
        let args: Vec<String> = [
            "x",
            "--monitor",
            "7",
            "--ready-event",
            "n",
            "--exit-on-stdin-eof",
        ]
        .map(String::from)
        .to_vec();
        let options = RunOptions::from_args(&args);
        assert_eq!(options.monitor.as_deref(), Some("7"));
        assert!(options.announce_ready && options.exit_on_stdin_eof);
    }
}
