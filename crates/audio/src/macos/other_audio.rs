//! Detects whether another application is audibly playing.
//!
//! Core Audio only says which processes have output running, and some keep it running while silent.
//! So the others are tapped on their own, and only real sound counts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use objc2_core_audio::{
    AudioObjectID, kAudioHardwarePropertyProcessObjectList, kAudioProcessPropertyIsRunningOutput,
    kAudioProcessPropertyPID,
};

use super::capture::{Session, Taps};
use super::hal;
use crate::subprocess;

/// `WKWebView` plays page audio in this XPC service, whichever app hosts it.
const WEBKIT_GPU: &str = "com.apple.WebKit.GPU";
/// Host names the service puts in its cache directory when the host is one of ours.
const OUR_WEBKIT_HOSTS: [&str; 3] = ["frame_tools", "frame_ui", "com.github.exortek.frame-rust"];
const SCAN_INTERVAL: Duration = Duration::from_millis(750);
/// Sound keeps counting this long, so that pauses between tracks do not unmute the wallpaper.
const HOLD: Duration = Duration::from_secs(2);
const AUDIBLE: f32 = 0.001;

unsafe extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut u8, size: u32) -> i32;
}

/// Watches other applications' audio on a background thread.
pub struct OtherAudioMonitor {
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    other_playing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl OtherAudioMonitor {
    #[must_use]
    pub fn start() -> Self {
        Self::start_ignoring(Vec::new())
    }

    /// Like [`Self::start`], but sound from the `ignored` executable names never counts.
    #[must_use]
    pub fn start_ignoring(mut ignored: Vec<String>) -> Self {
        // Workers on other monitors are this same executable.
        ignored.extend(executable_name(std::process::id() as i32));
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));
        let other_playing = Arc::new(AtomicBool::new(false));
        let thread = {
            let (stop, wake) = (Arc::clone(&stop), Arc::clone(&wake));
            let playing = Arc::clone(&other_playing);
            thread::Builder::new()
                .name("frame-audio-processes".to_string())
                .spawn(move || watch(&stop, &wake, &playing, &ignored))
                .ok()
        };
        Self {
            stop,
            wake,
            other_playing,
            thread,
        }
    }

    #[must_use]
    pub fn is_other_app_playing(&self) -> bool {
        self.other_playing.load(Ordering::Acquire)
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

impl Drop for OtherAudioMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch(stop: &AtomicBool, wake: &(Mutex<()>, Condvar), playing: &AtomicBool, ignored: &[String]) {
    let mut hosts = WebKitHosts::default();
    let mut tapped: Vec<AudioObjectID> = Vec::new();
    let mut session: Option<Session> = None;
    let mut samples = Vec::new();
    let mut scanned: Option<Instant> = None;
    let mut heard: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        if scanned.is_none_or(|at| at.elapsed() >= SCAN_INTERVAL) {
            scanned = Some(Instant::now());
            let others = other_processes(ignored, &mut hosts, stop);
            if others != tapped {
                // Release the old tap before creating the next one.
                drop(session.take());
                if !others.is_empty() {
                    session = Session::open(Taps::Only(&others))
                        .inspect_err(|error| tracing::warn!(%error, "cannot listen to other apps"))
                        .ok();
                }
                tapped = others;
            }
        }
        if let Some(session) = &session {
            session.drain(&mut samples);
            if samples.iter().any(|s| s.abs() > AUDIBLE) {
                heard = Some(Instant::now());
            }
        }
        playing.store(
            heard.is_some_and(|at| at.elapsed() < HOLD),
            Ordering::Release,
        );
        let tick = if session.is_some() {
            Duration::from_millis(100)
        } else {
            SCAN_INTERVAL
        };
        // `stop` is checked under the lock, so that its notification cannot be missed.
        if let Ok(guard) = wake.0.lock()
            && !stop.load(Ordering::Acquire)
        {
            let _ = wake.1.wait_timeout(guard, tick);
        }
    }
}

fn executable_name(pid: i32) -> Option<String> {
    let mut buffer = [0u8; 4096];
    // SAFETY: `buffer` is writable for the length passed.
    let length = unsafe { proc_pidpath(pid, buffer.as_mut_ptr(), buffer.len() as u32) };
    let path = buffer.get(..usize::try_from(length).ok().filter(|n| *n > 0)?)?;
    let path = String::from_utf8_lossy(path);
    path.rsplit('/').next().map(ToString::to_string)
}

/// Whether another app has audio output running, silent or not. `WebKit` services are left out:
/// one of them plays our own web wallpapers.
pub(super) fn any_other_output_running() -> bool {
    let ours = executable_name(std::process::id() as i32);
    hal::get_objects(hal::SYSTEM_OBJECT, kAudioHardwarePropertyProcessObjectList)
        .into_iter()
        .filter_map(output_pid)
        .any(|pid| {
            executable_name(pid).is_some_and(|n| Some(&n) != ours.as_ref() && n != WEBKIT_GPU)
        })
}

/// The pid of a process object that has output running.
fn output_pid(process: AudioObjectID) -> Option<i32> {
    // SAFETY: the property is a `UInt32`.
    let running: Option<u32> = unsafe { hal::get(process, kAudioProcessPropertyIsRunningOutput) };
    // SAFETY: the property is a `pid_t`.
    (running == Some(1)).then(|| unsafe { hal::get(process, kAudioProcessPropertyPID) })?
}

/// Process objects with output running that do not belong to frame-rust, sorted.
fn other_processes(
    ignored: &[String],
    hosts: &mut WebKitHosts,
    stop: &AtomicBool,
) -> Vec<AudioObjectID> {
    let mut others: Vec<AudioObjectID> =
        hal::get_objects(hal::SYSTEM_OBJECT, kAudioHardwarePropertyProcessObjectList)
            .into_iter()
            .filter(|&process| {
                output_pid(process).is_some_and(|pid| match executable_name(pid) {
                    Some(name) if name == WEBKIT_GPU => hosts.is_foreign(pid, stop),
                    Some(name) => !ignored.contains(&name),
                    None => true,
                })
            })
            .collect();
    others.sort_unstable();
    others
}

/// Which `WebKit` audio services belong to other apps, by pid.
#[derive(Default)]
struct WebKitHosts(HashMap<i32, (Option<bool>, Instant)>);

impl WebKitHosts {
    /// `false` while the host is unknown: missing another app's sound is better than muting the
    /// wallpaper on its own.
    fn is_foreign(&mut self, pid: i32, stop: &AtomicBool) -> bool {
        if let Some((known, at)) = self.0.get(&pid)
            && (known.is_some() && at.elapsed() < Duration::from_secs(60)
                || at.elapsed() < Duration::from_secs(3))
        {
            return known.unwrap_or(false);
        }
        let pid_text = pid.to_string();
        let foreign = subprocess::run(
            "/usr/sbin/lsof",
            &["-n", "-P", "-w", "-Fn", "-p", &pid_text],
            Duration::from_secs(3),
            1 << 20,
            stop,
        )
        .and_then(|out| {
            webkit_host(&String::from_utf8_lossy(&out)).map(|h| !OUR_WEBKIT_HOSTS.contains(&h))
        });
        self.0.insert(pid, (foreign, Instant::now()));
        foreign.unwrap_or(false)
    }
}

/// The host name in `.../com.apple.WebKit.GPU+<host>/...` among a process's open files.
fn webkit_host(open_files: &str) -> Option<&str> {
    let (_, rest) = open_files.split_once("/com.apple.WebKit.GPU+")?;
    rest.split(['/', '\n']).next().filter(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webkit_host_is_read_from_the_cache_path() {
        let files = "p42\nn/System/Library/x\nn/private/var/folders/a/C/com.apple.WebKit.GPU+frame_tools/com.apple.metal/f\n";
        assert_eq!(webkit_host(files), Some("frame_tools"));
        assert_eq!(
            webkit_host("n/C/com.apple.WebKit.GPU+com.apple.Safari/x"),
            Some("com.apple.Safari")
        );
        assert_eq!(webkit_host("n/System/Library/x"), None);
    }
}
