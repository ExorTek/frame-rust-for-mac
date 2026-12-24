//! Detects whether another application is audibly playing.
//!
//! Core Audio only says which processes have output running, and some keep it running while silent.
//! So the others are tapped on their own, and only real sound counts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_core_audio::{
    AudioObjectID, kAudioHardwarePropertyProcessObjectList, kAudioProcessPropertyIsRunningOutput,
    kAudioProcessPropertyPID,
};
use objc2_foundation::NSBundle;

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

    /// Like [`Self::start`], but sound from the `ignored` apps never counts.
    ///
    /// An entry is an executable name or a bundle ID, the latter matched ignoring case against
    /// the outermost `.app` around the process and against the host of a `WebKit` GPU service.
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
                .spawn(move || {
                    crate::qos::set_current_thread_utility();
                    watch(&stop, &wake, &playing, &ignored);
                })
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
    let mut bundles = BundleIds::default();
    let mut tapped: Vec<AudioObjectID> = Vec::new();
    let mut session: Option<Session> = None;
    let mut samples = Vec::new();
    let mut scanned: Option<Instant> = None;
    let mut heard: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        if scanned.is_none_or(|at| at.elapsed() >= SCAN_INTERVAL) {
            scanned = Some(Instant::now());
            let others = other_processes(ignored, &mut hosts, &mut bundles, stop);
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

fn process_path(pid: i32) -> Option<String> {
    let mut buffer = [0u8; 4096];
    // SAFETY: `buffer` is writable for the length passed.
    let length = unsafe { proc_pidpath(pid, buffer.as_mut_ptr(), buffer.len() as u32) };
    let path = buffer.get(..usize::try_from(length).ok().filter(|n| *n > 0)?)?;
    Some(String::from_utf8_lossy(path).into_owned())
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn executable_name(pid: i32) -> Option<String> {
    process_path(pid).map(|path| file_name(&path).to_string())
}

/// The outermost `.app` bundle around `path`: a helper inside an app counts as that app.
fn outermost_app(path: &str) -> Option<&str> {
    let mut end = 0;
    for part in path.split('/') {
        end += part.len();
        if part.len() > ".app".len() && part.ends_with(".app") {
            return Some(&path[..end]);
        }
        end += 1;
    }
    None
}

fn is_ignored(ignored: &[String], id: &str) -> bool {
    ignored.iter().any(|i| i.eq_ignore_ascii_case(id))
}

/// Bundle IDs of `.app` bundles, by path.
#[derive(Default)]
struct BundleIds(HashMap<String, Option<String>>);

impl BundleIds {
    fn get(&mut self, app: &str) -> Option<&str> {
        if !self.0.contains_key(app) {
            let id = autoreleasepool(|_| {
                NSBundle::bundleWithPath(&objc2_foundation::NSString::from_str(app))?
                    .bundleIdentifier()
                    .map(|id| id.to_string())
            });
            self.0.insert(app.to_string(), id);
        }
        self.0.get(app)?.as_deref()
    }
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

/// Whether any process but this one has audio output running, silent or not. Unlike
/// [`any_other_output_running`] this counts `WebKit` services, which play browser and web
/// wallpaper sound. Pids only: no process path is read.
pub(super) fn any_output_running_except_self() -> bool {
    let own = std::process::id() as i32;
    hal::get_objects(hal::SYSTEM_OBJECT, kAudioHardwarePropertyProcessObjectList)
        .into_iter()
        .filter_map(output_pid)
        .any(|pid| pid != own)
}

/// The pid of a process object that has output running.
fn output_pid(process: AudioObjectID) -> Option<i32> {
    // SAFETY: the property is a `UInt32`.
    let running: Option<u32> = unsafe { hal::get(process, kAudioProcessPropertyIsRunningOutput) };
    // SAFETY: the property is a `pid_t`.
    (running == Some(1)).then(|| unsafe { hal::get(process, kAudioProcessPropertyPID) })?
}

/// Process objects with output running that do not belong to frame-rust or an ignored app, sorted.
fn other_processes(
    ignored: &[String],
    hosts: &mut WebKitHosts,
    bundles: &mut BundleIds,
    stop: &AtomicBool,
) -> Vec<AudioObjectID> {
    let mut others: Vec<AudioObjectID> =
        hal::get_objects(hal::SYSTEM_OBJECT, kAudioHardwarePropertyProcessObjectList)
            .into_iter()
            .filter(|&process| {
                output_pid(process).is_some_and(|pid| {
                    let Some(path) = process_path(pid) else {
                        return true;
                    };
                    match file_name(&path) {
                        WEBKIT_GPU => hosts.is_foreign(pid, ignored, stop),
                        name if ignored.iter().any(|i| i == name) => false,
                        _ => !outermost_app(&path)
                            .and_then(|app| bundles.get(app))
                            .is_some_and(|id| is_ignored(ignored, id)),
                    }
                })
            })
            .collect();
    others.sort_unstable();
    others
}

/// A `WebKit` audio service's host as last read by `lsof`: foreign or not (`None`: unknown),
/// when it was read and how many reads in a row found no host.
type HostLookup = (Option<bool>, Instant, u32);

/// Which `WebKit` audio services belong to other apps, by pid.
#[derive(Default)]
struct WebKitHosts(HashMap<i32, HostLookup>);

/// How long a lookup stays valid: a known host 60 s; an unknown one 3 s, then 10 s, then 60 s,
/// so `lsof` is not run every 3 s while such a service plays (REPORT PERF-15).
fn lookup_valid_for(known: Option<bool>, misses: u32) -> Duration {
    Duration::from_secs(match (known, misses) {
        (Some(_), _) | (None, 3..) => 60,
        (None, 2) => 10,
        (None, _) => 3,
    })
}

impl WebKitHosts {
    /// `false` while the host is unknown: missing another app's sound is better than muting the
    /// wallpaper on its own.
    fn is_foreign(&mut self, pid: i32, ignored: &[String], stop: &AtomicBool) -> bool {
        let misses = match self.0.get(&pid) {
            Some(&(known, at, misses)) => {
                if at.elapsed() < lookup_valid_for(known, misses) {
                    return known.unwrap_or(false);
                }
                misses
            }
            None => 0,
        };
        let pid_text = pid.to_string();
        let foreign = subprocess::run(
            "/usr/sbin/lsof",
            &["-n", "-P", "-w", "-Fn", "-p", &pid_text],
            Duration::from_secs(3),
            1 << 20,
            stop,
        )
        .and_then(|out| {
            webkit_host(&String::from_utf8_lossy(&out)).map(|h| is_foreign_host(h, ignored))
        });
        let misses = if foreign.is_some() { 0 } else { misses + 1 };
        self.0.insert(pid, (foreign, Instant::now(), misses));
        foreign.unwrap_or(false)
    }
}

/// Whether a `WebKit` GPU service hosted by `host` plays another app's sound.
fn is_foreign_host(host: &str, ignored: &[String]) -> bool {
    !OUR_WEBKIT_HOSTS.contains(&host) && !is_ignored(ignored, host)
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
    fn an_unknown_webkit_host_is_looked_up_less_and_less_often() {
        let secs = |known, misses| lookup_valid_for(known, misses).as_secs();
        assert_eq!(
            [secs(None, 1), secs(None, 2), secs(None, 3), secs(None, 9)],
            [3, 10, 60, 60]
        );
        assert_eq!(secs(Some(true), 0), 60);
        assert_eq!(secs(Some(false), 0), 60);
    }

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

    #[test]
    fn helpers_count_as_their_outermost_app() {
        let helper = "/Applications/Browser.app/Contents/Frameworks/Browser Framework.framework/\
                      Helpers/Browser Helper (Renderer).app/Contents/MacOS/Browser Helper (Renderer)";
        assert_eq!(outermost_app(helper), Some("/Applications/Browser.app"));
        assert_eq!(
            outermost_app("/Applications/Player.app/Contents/MacOS/Player"),
            Some("/Applications/Player.app")
        );
        assert_eq!(outermost_app("/usr/libexec/coreaudiod"), None);
        assert_eq!(outermost_app("/opt/tools/.app/bin/x"), None);
    }

    #[test]
    fn a_keep_running_bundle_id_in_the_webkit_host_is_ignored() {
        let ignored = vec!["com.apple.safari".to_string()];
        assert!(!is_foreign_host("com.apple.Safari", &ignored));
        assert!(!is_foreign_host("frame_tools", &[]));
        assert!(is_foreign_host("com.apple.Safari", &[]));
        assert!(is_foreign_host("com.example.Mail", &ignored));
    }
}
