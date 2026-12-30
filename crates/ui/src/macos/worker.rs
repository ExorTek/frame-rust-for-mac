//! macOS stand-ins for the Win32 objects the supervisor uses.
//!
//! The "named event" is an in-process flag set when the worker prints `frame-ready`. There is no
//! Job Object: each worker holds a pipe on stdin and exits when the UI's end closes.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The worker of the packaged app: `Contents/Helpers/frame-tools`, given the manager's folder
/// (`Contents/MacOS`). Outside `Contents/MacOS` the worker does not take on the app's bundle
/// identity (ADR 0007).
pub(crate) fn bundled_worker(exe_dir: &Path) -> Option<PathBuf> {
    let path = exe_dir.parent()?.join("Helpers").join("frame-tools");
    path.is_file().then_some(path)
}

/// Line a worker prints once its first frame is up.
pub(crate) const READY_LINE: &str = "frame-ready";

/// Worker flag: fade the windows in over the wallpaper they replace (#181). The worker side is
/// `FADE_IN_ARG` in `crates/tools/src/macos.rs`.
pub(crate) const FADE_IN_ARG: &str = "--fade-in";

/// How long a replaced worker stays after its successor painted: the 700 ms fade of
/// `frame_desktop_host::reveal_fade` plus a margin for the window server.
const FADE_HOLD: Duration = Duration::from_millis(800);

/// Whether a worker painted over at `since` may stop at `now`.
pub(crate) fn fade_finished(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= FADE_HOLD
}

/// Line written to a worker's stdin when the replay shortcut is pressed (#94). The worker side is
/// `REPLAY_LINE` in `crates/tools/src/macos_play.rs`.
pub(crate) const REPLAY_LINE: &str = "frame-replay";

/// Line a worker prints when its audio capture only hears silence.
pub(crate) const SILENT_AUDIO_LINE: &str = "frame-audio-silent";

static SILENT_AUDIO: AtomicBool = AtomicBool::new(false);
static SILENT_AUDIO_SHOWN: AtomicBool = AtomicBool::new(false);

pub(crate) fn report_silent_audio() {
    SILENT_AUDIO.store(true, Ordering::Release);
    // Show the hint now, not at the manager loop's next timed wake-up (REPORT PERF-13).
    crate::window::wake_main_loop();
}

/// `true` the first time a worker has reported silent audio; the hint is shown once per run.
pub(crate) fn take_silent_audio() -> bool {
    SILENT_AUDIO.swap(false, Ordering::AcqRel) && !SILENT_AUDIO_SHOWN.swap(true, Ordering::AcqRel)
}

/// Workers (by PID) started with [`frame_scene::LIVE_CHANGES_FLAG`]. On macOS every worker has a
/// stdin pipe (it exits when the pipe closes), so an open pipe does not say that the worker takes
/// volume and mute changes, as it does on Windows and Linux.
static LIVE_WORKERS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// Notes whether the worker `pid` was started to take volume and mute changes. A PID used again
/// by a later worker gets that worker's answer.
pub(crate) fn set_hears_changes(pid: u32, hears: bool) {
    let mut live = LIVE_WORKERS.lock().unwrap_or_else(PoisonError::into_inner);
    if hears {
        live.insert(pid);
    } else {
        live.remove(&pid);
    }
}

/// Whether the worker `pid` takes volume and mute changes on stdin.
pub(crate) fn hears_changes(pid: u32) -> bool {
    LIVE_WORKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&pid)
}

type Events = HashMap<String, Arc<AtomicBool>>;

static EVENTS: Mutex<Option<Events>> = Mutex::new(None);

fn with_events<R>(f: impl FnOnce(&mut Events) -> R) -> R {
    let mut guard = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_default())
}

/// Marks the event `name` as signaled, if it still exists.
pub(crate) fn signal(name: &str) {
    with_events(|events| {
        if let Some(flag) = events.get(name) {
            flag.store(true, Ordering::Release);
        }
    });
    // The manager retires the old worker as soon as it sees the flag (REPORT PERF-13).
    crate::window::wake_main_loop();
}

/// A flag registered under a name until dropped.
pub(crate) struct OwnedNamedEvent {
    name: String,
    flag: Arc<AtomicBool>,
}

impl OwnedNamedEvent {
    pub(crate) fn create(name: &str) -> Option<Self> {
        let flag = Arc::new(AtomicBool::new(false));
        with_events(|events| events.insert(name.to_string(), Arc::clone(&flag)));
        Some(Self {
            name: name.to_string(),
            flag,
        })
    }

    pub(crate) fn is_signaled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

impl Drop for OwnedNamedEvent {
    fn drop(&mut self) {
        with_events(|events| events.remove(&self.name));
    }
}

/// Child cleanup is the pipe's job; this only keeps the call sites identical.
pub(crate) struct OwnedJobObject;

impl OwnedJobObject {
    pub(crate) fn new_kill_on_close() -> Result<Self, String> {
        Ok(Self)
    }

    pub(crate) fn assign(&self, _child: &Child) {}
}

impl Drop for OwnedJobObject {
    // Present so that explicit `drop` calls mean the same on every platform.
    fn drop(&mut self) {}
}

/// `RUSAGE_INFO_V0` of `<libproc.h>`.
const RUSAGE_INFO_V0: i32 = 0;
/// Index of `ri_phys_footprint` in `rusage_info_v0` read as `u64` words (the 16-byte UUID is
/// words 0 and 1).
const RI_PHYS_FOOTPRINT: usize = 9;

// Same signature as in `steam.rs`, so the two declarations do not clash.
unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
}

/// Physical footprint of process `pid` in bytes (the Activity Monitor "Memory" column).
pub(crate) fn phys_footprint_bytes(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    // Larger than `rusage_info_v0` (12 words), so later fields never write past it.
    let mut info = [0_u64; 16];
    // SAFETY: `info` is a writable, 8-byte aligned buffer larger than `rusage_info_v0`, the
    // struct written for `RUSAGE_INFO_V0`.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V0, info.as_mut_ptr()) };
    (rc == 0).then_some(info[RI_PHYS_FOOTPRINT])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packaged_worker_is_in_helpers() {
        let root =
            std::env::temp_dir().join(format!("frame-bundled-worker-{}", std::process::id()));
        let macos = root.join("Contents/MacOS");
        let helpers = root.join("Contents/Helpers");
        std::fs::create_dir_all(&macos).expect("MacOS");
        std::fs::create_dir_all(&helpers).expect("Helpers");
        assert_eq!(bundled_worker(&macos), None);
        std::fs::write(helpers.join("frame-tools"), b"").expect("worker");
        assert_eq!(bundled_worker(&macos), Some(helpers.join("frame-tools")));
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[test]
    fn the_own_process_has_a_footprint() {
        let bytes = phys_footprint_bytes(std::process::id()).expect("own footprint");
        // Any running Rust test binary uses more than 1 MiB; a wrong word index would not.
        assert!(bytes > 1 << 20, "footprint {bytes}");
    }

    #[test]
    fn an_unused_pid_has_no_footprint() {
        assert_eq!(phys_footprint_bytes(i32::MAX as u32), None);
        assert_eq!(phys_footprint_bytes(u32::MAX), None);
    }

    #[test]
    fn a_signal_reaches_only_its_own_live_event() {
        let first = OwnedNamedEvent::create("test-ready-1").expect("first");
        let second = OwnedNamedEvent::create("test-ready-2").expect("second");
        signal("test-ready-1");
        assert!(first.is_signaled());
        assert!(!second.is_signaled());
        drop(second);
        // A late line from a worker whose event is gone is ignored.
        signal("test-ready-2");
    }

    #[test]
    fn only_workers_started_to_listen_hear_changes() {
        // PIDs above `pid_max` are never handed out, so no other test meets them.
        let (heard, muted) = (u32::MAX - 1, u32::MAX - 2);
        set_hears_changes(heard, true);
        set_hears_changes(muted, false);
        assert!(hears_changes(heard) && !hears_changes(muted));
        // The PID came back for a worker started muted.
        set_hears_changes(heard, false);
        assert!(!hears_changes(heard));
    }

    #[test]
    fn a_painted_over_worker_stays_for_the_fade() {
        let since = Instant::now();
        assert!(!fade_finished(since, since));
        assert!(!fade_finished(since, since + Duration::from_millis(700)));
        assert!(fade_finished(since, since + FADE_HOLD));
        // A clock read before `since` is no reason to stop.
        assert!(!fade_finished(since + FADE_HOLD, since));
    }
}
