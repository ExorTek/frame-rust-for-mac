//! Stereo system audio spectrum from a private global process tap.
//!
//! The tap is read through a private aggregate device. When the user has not allowed audio
//! recording, Core Audio reports no error and delivers zeros.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice,
    AudioObjectID, kAudioHardwarePropertyDefaultOutputDevice, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp,
};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID, ns_string};

use super::{hal, other_audio};
use crate::fft::{AudioSpectrumSnapshot, FFT_SIZE, SpectrumAnalyzer};

/// Interleaved stereo samples kept between two worker ticks.
const MAX_PENDING: usize = FFT_SIZE * 8;
const BLOCKED_AFTER: Duration = Duration::from_secs(10);
/// How often the tap checks whether any process has output running, and the default output.
const OUTPUT_CHECK: Duration = Duration::from_secs(1);
/// While the input looks blocked, the tap is opened this often to check again ...
const BLOCKED_RETRY: Duration = Duration::from_secs(30);
/// ... for this long.
const BLOCKED_PROBE: Duration = Duration::from_secs(2);
/// Analysis interval bounds; see [`WasapiLoopbackCapture::set_frame_interval`].
const MIN_ANALYSIS: Duration = Duration::from_millis(16);
const MAX_ANALYSIS: Duration = Duration::from_millis(100);
/// Analysis interval while the input is silent, unless the frame interval is longer.
const SILENT_ANALYSIS: Duration = Duration::from_millis(50);

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    // macOS 14.2+. `objc2-core-audio` does not bind the tap API.
    fn AudioHardwareCreateProcessTap(description: &AnyObject, tap: &mut AudioObjectID) -> i32;
    fn AudioHardwareDestroyProcessTap(tap: AudioObjectID) -> i32;
}

/// Background capture of everything the Mac plays, analyzed like the Windows loopback capture.
pub struct WasapiLoopbackCapture {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    snapshot: Arc<Mutex<AudioSpectrumSnapshot>>,
    blocked: Arc<AtomicBool>,
    /// Analysis interval in milliseconds.
    interval_ms: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

/// What the capture thread shares with its owner.
struct Shared<'a> {
    stop: &'a AtomicBool,
    paused: &'a AtomicBool,
    wake: &'a (Mutex<()>, Condvar),
    snapshot: &'a Mutex<AudioSpectrumSnapshot>,
    blocked: &'a AtomicBool,
    interval_ms: &'a AtomicU64,
}

impl Shared<'_> {
    fn running(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.paused.load(Ordering::Acquire)
    }

    fn wait(&self, duration: Duration) {
        wait(self.stop, self.wake, duration);
    }
}

/// The analysis interval for a frame interval: one analysis per frame, within bounds.
fn analysis_interval(frame: Duration) -> Duration {
    frame.clamp(MIN_ANALYSIS, MAX_ANALYSIS)
}

/// How long the analysis loop waits after a pass.
fn analysis_wait(interval: Duration, silent: bool) -> Duration {
    if silent {
        interval.max(SILENT_ANALYSIS)
    } else {
        interval
    }
}

/// Whether a tap is opened now: some process must have output running, and while the input
/// looks blocked only every [`BLOCKED_RETRY`].
fn tap_wanted(output_running: bool, blocked_since: Option<Instant>, now: Instant) -> bool {
    output_running && blocked_since.is_none_or(|at| now.duration_since(at) >= BLOCKED_RETRY)
}

impl WasapiLoopbackCapture {
    /// Starts capturing. Failures report silence and are retried.
    #[must_use]
    pub fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));
        let snapshot = Arc::new(Mutex::new(AudioSpectrumSnapshot::SILENT));
        let blocked = Arc::new(AtomicBool::new(false));
        let interval_ms = Arc::new(AtomicU64::new(MIN_ANALYSIS.as_millis() as u64));
        let thread = {
            let (blocked, interval_ms) = (Arc::clone(&blocked), Arc::clone(&interval_ms));
            let (stop, paused) = (Arc::clone(&stop), Arc::clone(&paused));
            let (wake, snapshot) = (Arc::clone(&wake), Arc::clone(&snapshot));
            thread::Builder::new()
                .name("frame-audio-tap".to_string())
                .spawn(move || {
                    crate::qos::set_current_thread_utility();
                    capture_thread(&Shared {
                        stop: &stop,
                        paused: &paused,
                        wake: &wake,
                        snapshot: &snapshot,
                        blocked: &blocked,
                        interval_ms: &interval_ms,
                    });
                })
                .ok()
        };
        Self {
            stop,
            paused,
            wake,
            snapshot,
            blocked,
            interval_ms,
            thread,
        }
    }

    /// Analyzes once per `frame`, the interval at which the renderer reads the spectrum, within
    /// 16 to 100 ms. The default is 16 ms.
    pub fn set_frame_interval(&self, frame: Duration) {
        let ms = analysis_interval(frame).as_millis() as u64;
        self.interval_ms.store(ms, Ordering::Release);
    }

    /// Releases the tap while paused.
    pub fn set_paused(&self, paused: bool) {
        if self.paused.swap(paused, Ordering::AcqRel) != paused {
            notify(&self.wake);
        }
    }

    /// Latest spectrum.
    #[must_use]
    pub fn snapshot(&self) -> AudioSpectrumSnapshot {
        self.snapshot
            .lock()
            .map_or(AudioSpectrumSnapshot::SILENT, |g| *g)
    }

    /// Whether nothing but zeros has arrived although another app has had output running for a
    /// while: the sign of a missing audio recording permission, which macOS does not report.
    #[must_use]
    pub fn input_looks_blocked(&self) -> bool {
        self.blocked.load(Ordering::Acquire)
    }

    /// Stops the capture thread.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        notify(&self.wake);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WasapiLoopbackCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn notify(wake: &(Mutex<()>, Condvar)) {
    if let Ok(_guard) = wake.0.lock() {
        wake.1.notify_all();
    }
}

fn wait(stop: &AtomicBool, wake: &(Mutex<()>, Condvar), duration: Duration) {
    // `stop` is checked under the lock, so that its notification cannot be missed.
    if let Ok(guard) = wake.0.lock()
        && !stop.load(Ordering::Acquire)
    {
        let _ = wake.1.wait_timeout(guard, duration);
    }
}

fn publish(shared: &Mutex<AudioSpectrumSnapshot>, snapshot: AudioSpectrumSnapshot) {
    if let Ok(mut guard) = shared.lock() {
        *guard = snapshot;
    }
}

fn default_output() -> Option<AudioObjectID> {
    // SAFETY: the property is an `AudioObjectID`.
    unsafe {
        hal::get(
            hal::SYSTEM_OBJECT,
            kAudioHardwarePropertyDefaultOutputDevice,
        )
    }
}

/// Opens the tap while someone may hear something, and analyzes it.
///
/// With no process running audio output there is nothing to hear, so no tap runs and the thread
/// checks again every second. While the input looks blocked, the tap is opened for a short probe
/// every 30 s instead of running on zeros.
fn capture_thread(shared: &Shared<'_>) {
    let mut silence = Silence::default();
    let mut blocked_since: Option<Instant> = None;
    while !shared.stop.load(Ordering::Acquire) {
        if shared.paused.load(Ordering::Acquire) {
            shared.wait(Duration::from_millis(500));
            continue;
        }
        let now = Instant::now();
        if !tap_wanted(
            other_audio::any_output_running_except_self(),
            blocked_since,
            now,
        ) {
            // `Silence` measures zeros while others play; an idle spell starts it over.
            silence.since = None;
            shared.wait(OUTPUT_CHECK);
            continue;
        }
        let probe = blocked_since.map(|_| now + BLOCKED_PROBE);
        match Session::open(Taps::Everything) {
            Ok(session) => {
                if session.run(shared, &mut silence, probe) == End::Blocked {
                    blocked_since = Some(Instant::now());
                } else if !shared.blocked.load(Ordering::Acquire) {
                    blocked_since = None;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "system audio capture failed; retrying");
                shared.wait(Duration::from_secs(5));
            }
        }
        publish(shared.snapshot, AudioSpectrumSnapshot::SILENT);
    }
}

/// Why [`Session::run`] returned.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// The input started to look blocked, or a probe heard nothing.
    Blocked,
    /// Stopped, paused, no output running any more, or the default output changed.
    Other,
}

/// Tracks how long the input has been nothing but zeros.
#[derive(Default)]
struct Silence {
    heard: bool,
    since: Option<Instant>,
}

impl Silence {
    /// Called about every second until real sound arrives once. Returns whether the input now
    /// looks blocked.
    fn check(&mut self, blocked: &AtomicBool) -> bool {
        if self.heard {
            return false;
        }
        if !other_audio::any_other_output_running() {
            self.since = None;
        } else if self.since.get_or_insert_with(Instant::now).elapsed() >= BLOCKED_AFTER {
            blocked.store(true, Ordering::Release);
            return true;
        }
        false
    }
}

/// What a tap listens to.
#[derive(Clone, Copy)]
pub(super) enum Taps<'a> {
    Everything,
    /// Only these process objects.
    Only(&'a [AudioObjectID]),
}

/// Samples handed from the realtime IO thread to the analysis thread.
type Pending = Mutex<Vec<f32>>;

/// A running tap, its aggregate device and IO proc. Fields are released in `Drop`, in reverse
/// order of creation.
pub(super) struct Session {
    tap: AudioObjectID,
    device: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    pending: Box<Pending>,
    sample_rate: u32,
}

impl Session {
    pub(super) fn open(taps: Taps<'_>) -> Result<Self, String> {
        let class = AnyClass::get(c"CATapDescription").ok_or("CATapDescription is unavailable")?;
        let ids = match taps {
            Taps::Everything => Vec::new(),
            Taps::Only(ids) => ids.iter().map(|id| NSNumber::new_u32(*id)).collect(),
        };
        let processes = NSArray::from_retained_slice(&ids);
        // SAFETY: both initializers take an array of numbers and return a retained
        // `CATapDescription`.
        let description: Option<Retained<AnyObject>> = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class, alloc];
            match taps {
                Taps::Everything => {
                    msg_send![allocated, initStereoGlobalTapButExcludeProcesses: &*processes]
                }
                Taps::Only(_) => msg_send![allocated, initStereoMixdownOfProcesses: &*processes],
            }
        };
        let description = description.ok_or("cannot describe the tap")?;
        let uuid = NSUUID::new();
        // SAFETY: both setters exist on `CATapDescription` with these argument types.
        unsafe {
            let () = msg_send![&description, setUUID: &*uuid];
            let () = msg_send![&description, setPrivate: true];
        }

        // `session` is filled step by step so that `Drop` releases whatever was created.
        let mut session = Self {
            tap: 0,
            device: 0,
            proc_id: None,
            pending: Box::new(Mutex::new(Vec::with_capacity(MAX_PENDING))),
            sample_rate: 48_000,
        };
        // SAFETY: `description` is a live `CATapDescription` and `tap` receives the new id.
        let status = unsafe { AudioHardwareCreateProcessTap(&description, &mut session.tap) };
        if status != 0 {
            return Err(format!("AudioHardwareCreateProcessTap: {status}"));
        }
        // SAFETY: the tap format is an `AudioStreamBasicDescription`, all plain numbers.
        let format: AudioStreamBasicDescription =
            unsafe { hal::get(session.tap, kAudioTapPropertyFormat) }.ok_or("no tap format")?;
        session.sample_rate = format.mSampleRate as u32;

        let aggregate = aggregate_description(&uuid.UUIDString());
        // SAFETY: `NSDictionary` is toll-free bridged to `CFDictionary`; `device` receives the id.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(
                &*Retained::as_ptr(&aggregate).cast::<CFDictionary>(),
                NonNull::from(&mut session.device),
            )
        };
        if status != 0 {
            return Err(format!("AudioHardwareCreateAggregateDevice: {status}"));
        }
        let client = std::ptr::from_ref::<Pending>(&session.pending)
            .cast_mut()
            .cast::<c_void>();
        // SAFETY: `client` points into the box, which outlives the IO proc (see `Drop`).
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                session.device,
                Some(io_proc),
                client,
                NonNull::from(&mut session.proc_id),
            )
        };
        if status != 0 {
            return Err(format!("AudioDeviceCreateIOProcID: {status}"));
        }
        // SAFETY: the device and proc were just created.
        let status = unsafe { AudioDeviceStart(session.device, session.proc_id) };
        if status != 0 {
            return Err(format!("AudioDeviceStart: {status}"));
        }
        Ok(session)
    }

    /// Moves the samples received since the last call into `into`, replacing its contents.
    pub(super) fn drain(&self, into: &mut Vec<f32>) {
        into.clear();
        if let Ok(mut pending) = self.pending.lock() {
            std::mem::swap(&mut *pending, into);
        }
    }

    /// Analyzes until stopped, paused, the default output changes, no process has output
    /// running, the input starts to look blocked, or `probe` passes without sound. A probe that
    /// hears sound turns into a normal run.
    fn run(&self, shared: &Shared<'_>, silence: &mut Silence, probe: Option<Instant>) -> End {
        let mut probe = probe;
        let mut analyzer = SpectrumAnalyzer::new(self.sample_rate);
        let mut samples = Vec::with_capacity(MAX_PENDING);
        let mut was_silent = true;
        let output = default_output();
        let mut checked = Instant::now();
        while shared.running() {
            if probe.is_some_and(|end| Instant::now() >= end) {
                return End::Blocked;
            }
            if checked.elapsed() >= OUTPUT_CHECK {
                checked = Instant::now();
                if default_output() != output || !other_audio::any_output_running_except_self() {
                    return End::Other;
                }
                if probe.is_none() && silence.check(shared.blocked) {
                    return End::Blocked;
                }
            }
            self.drain(&mut samples);
            // Zeros are what an idle or denied tap delivers: skip the FFT for them.
            if samples.iter().any(|s| *s != 0.0) {
                silence.heard = true;
                shared.blocked.store(false, Ordering::Release);
                probe = None;
                analyzer.push_stereo(&samples);
                let snapshot = analyzer.compute_snapshot();
                was_silent = snapshot.is_silent();
                publish(shared.snapshot, snapshot);
            } else if !was_silent {
                let snapshot = analyzer.decay_silence();
                was_silent = snapshot.is_silent();
                publish(shared.snapshot, snapshot);
            }
            let interval = Duration::from_millis(shared.interval_ms.load(Ordering::Acquire));
            shared.wait(analysis_wait(interval, was_silent));
        }
        End::Other
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: each id is released only if it was created; after `AudioDeviceDestroyIOProcID`
        // returns, the IO proc no longer reads `pending`.
        unsafe {
            if self.proc_id.is_some() {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                AudioHardwareDestroyProcessTap(self.tap);
            }
        }
    }
}

/// A private aggregate device whose only input is the tap. Keys are from `AudioHardware.h`.
fn aggregate_description(tap_uid: &NSString) -> Retained<NSDictionary<NSString, AnyObject>> {
    let tap: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[ns_string!("uid")], &[AsRef::<AnyObject>::as_ref(tap_uid)]);
    let taps = NSArray::from_retained_slice(&[tap]);
    let uid = NSUUID::new().UUIDString();
    let yes = NSNumber::new_bool(true);
    NSDictionary::from_slices(
        &[
            ns_string!("uid"),
            ns_string!("name"),
            ns_string!("private"),
            ns_string!("tapautostart"),
            ns_string!("taps"),
        ],
        &[
            AsRef::<AnyObject>::as_ref(&*uid),
            AsRef::<AnyObject>::as_ref(ns_string!("frame-rust audio tap")),
            AsRef::<AnyObject>::as_ref(&*yes),
            AsRef::<AnyObject>::as_ref(&*yes),
            AsRef::<AnyObject>::as_ref(&*taps),
        ],
    )
}

/// Realtime IO callback: copies the input as interleaved stereo and never blocks.
unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    _input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: `client` is the `Pending` registered in `Session::open`, alive while the proc is.
    let pending = unsafe { &*client.cast::<Pending>() };
    let Ok(mut pending) = pending.try_lock() else {
        return 0;
    };
    // SAFETY: Core Audio passes `mNumberBuffers` buffers starting at `mBuffers`.
    let buffers = unsafe {
        let list = input.as_ptr();
        std::slice::from_raw_parts(
            (&raw const (*list).mBuffers).cast::<AudioBuffer>(),
            (*list).mNumberBuffers as usize,
        )
    };
    let samples = |index: usize| -> &[f32] {
        match buffers.get(index) {
            // SAFETY: tap data is 32-bit float and `mDataByteSize` bytes long.
            Some(b) if !b.mData.is_null() => unsafe {
                std::slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4)
            },
            _ => &[],
        }
    };
    let Some(channels) = buffers.first().map(|b| b.mNumberChannels as usize) else {
        return 0;
    };
    if pending.len() >= MAX_PENDING {
        pending.clear();
    }
    let room = MAX_PENDING - pending.len();
    if channels >= 2 {
        for frame in samples(0).chunks_exact(channels).take(room / 2) {
            pending.extend_from_slice(&frame[..2]);
        }
    } else {
        // One channel per buffer; mono is duplicated.
        let left = samples(0);
        let right = if buffers.len() > 1 { samples(1) } else { left };
        for (l, r) in left.iter().zip(right).take(room / 2) {
            pending.push(*l);
            pending.push(*r);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_follows_the_frame_interval_within_bounds() {
        let ms = Duration::from_millis;
        assert_eq!(analysis_interval(ms(33)), ms(33));
        assert_eq!(analysis_interval(ms(4)), MIN_ANALYSIS);
        assert_eq!(analysis_interval(ms(1000)), MAX_ANALYSIS);
        assert_eq!(analysis_wait(ms(16), true), SILENT_ANALYSIS);
        assert_eq!(analysis_wait(ms(100), true), ms(100));
        assert_eq!(analysis_wait(ms(16), false), ms(16));
    }

    #[test]
    fn no_tap_runs_without_output() {
        let now = Instant::now();
        assert!(!tap_wanted(false, None, now));
        assert!(tap_wanted(true, None, now));
    }

    #[test]
    fn a_blocked_input_is_probed_every_retry_interval() {
        let now = Instant::now();
        assert!(!tap_wanted(true, Some(now), now));
        assert!(!tap_wanted(true, Some(now), now + BLOCKED_RETRY / 2));
        assert!(tap_wanted(true, Some(now), now + BLOCKED_RETRY));
        assert!(!tap_wanted(false, Some(now), now + BLOCKED_RETRY));
    }
}
