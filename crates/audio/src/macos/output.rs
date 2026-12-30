//! Scene sound output on macOS that lets go of the device while every player is paused.
//!
//! An open Core Audio output stream keeps the device running even when it only carries silence,
//! and `coreaudiod` then holds a `PreventUserIdleSystemSleep` assertion, so a paused scene kept
//! the Mac from going to sleep on its own. As upstream does on Linux (`linux/output.rs`), the
//! players are connected to a [`Mixer`] that is not tied to any device, so their position, volume
//! and pause state outlive a stream. A thread owns the device stream, which only pulls from that
//! mixer: it opens the stream when the players play and closes it after [`IDLE`] paused.

use std::io;
use std::num::NonZero;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rodio::mixer::{Mixer, MixerSource};
use rodio::{ChannelCount, SampleRate, Source};

const CHANNELS: ChannelCount = NonZero::new(2).unwrap();
const SAMPLE_RATE: SampleRate = NonZero::new(48_000).unwrap();
/// Samples taken from the mixer per lock (256 stereo frames, about 5 ms).
const CHUNK: usize = 512;
/// How often the thread looks at the pause state while it has nothing to do.
const TICK: Duration = Duration::from_millis(250);
/// Sound that stays paused for this long gives up the stream, so that the Mac can sleep.
const IDLE: Duration = Duration::from_secs(5);
/// How long the thread waits before it tries a device that did not open again.
const RETRY: Duration = Duration::from_secs(2);

/// Stand-in for `rodio::DeviceSinkBuilder` in [`crate::sound`].
pub(crate) struct DeviceSinkBuilder;

impl DeviceSinkBuilder {
    /// Starts the output thread; the device is opened once a player plays.
    pub(crate) fn open_default_sink() -> io::Result<MixerDeviceSink> {
        let (mixer, source) = rodio::mixer::mixer(CHANNELS, SAMPLE_RATE);
        let source = Arc::new(Mutex::new(source));
        let shared = Arc::new(Shared::default());
        let thread = {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("frame-sound-output".into())
                .spawn(move || supervise(&shared, &source, &open))?
        };
        Ok(MixerDeviceSink {
            mixer,
            shared,
            thread: Some(thread),
        })
    }
}

/// Stand-in for `rodio::MixerDeviceSink`: a mixer played on the default output while it plays.
pub(crate) struct MixerDeviceSink {
    mixer: Mixer,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl MixerDeviceSink {
    /// The mixer that players connect to.
    pub(crate) const fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    /// Says that all players are paused, or no longer.
    pub(crate) fn set_paused(&self, paused: bool) {
        self.shared.set(|state| state.paused = paused);
    }

    /// Nothing to do: the device streams never log on drop.
    pub(crate) const fn log_on_drop(&mut self, _enabled: bool) {}
}

impl Drop for MixerDeviceSink {
    fn drop(&mut self) {
        self.shared.set(|state| state.stopped = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug, Default)]
struct State {
    paused: bool,
    stopped: bool,
}

/// The pause and stop requests, and the condition variable that wakes the thread for them.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }

    /// The state after a change or after `timeout`, whichever comes first.
    fn wait(&self, timeout: Duration) -> (bool, bool) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (state, _) = self
            .changed
            .wait_timeout(state, timeout)
            .unwrap_or_else(PoisonError::into_inner);
        (state.paused, state.stopped)
    }

    fn now(&self) -> (bool, bool) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (state.paused, state.stopped)
    }
}

/// The endless source one device stream plays: whatever the scene mixer produces, else silence.
struct Feed {
    source: Arc<Mutex<MixerSource>>,
    chunk: [f32; CHUNK],
    next: usize,
}

impl Feed {
    fn new(source: Arc<Mutex<MixerSource>>) -> Self {
        Self {
            source,
            chunk: [0.0; CHUNK],
            next: CHUNK,
        }
    }
}

/// Fills `chunk` from the scene mixer.
fn fill(source: &Mutex<MixerSource>, chunk: &mut [f32]) {
    let mut source = source.lock().unwrap_or_else(PoisonError::into_inner);
    // An empty mixer yields `None` until a player appends again.
    chunk.fill_with(|| source.next().unwrap_or(0.0));
}

impl Iterator for Feed {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.next == CHUNK {
            fill(&self.source, &mut self.chunk);
            self.next = 0;
        }
        let sample = self.chunk[self.next];
        self.next += 1;
        Some(sample)
    }
}

impl Source for Feed {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        CHANNELS
    }

    fn sample_rate(&self) -> SampleRate {
        SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Opens the default output and plays `feed` on it; the stream lives as long as the value.
fn open(feed: Feed) -> Result<rodio::MixerDeviceSink, String> {
    let mut sink = rodio::DeviceSinkBuilder::open_default_sink().map_err(|e| e.to_string())?;
    sink.log_on_drop(false);
    sink.mixer().add(feed);
    Ok(sink)
}

/// Opens a stream with `open` while the players play and drops it after [`IDLE`] paused.
fn supervise<S>(
    shared: &Shared,
    source: &Arc<Mutex<MixerSource>>,
    open: &impl Fn(Feed) -> Result<S, String>,
) {
    let mut stream: Option<S> = None;
    let mut playing_at = Instant::now();
    let mut failed_at: Option<Instant> = None;
    loop {
        let (paused, stopped) = if stream.is_some() {
            shared.wait(TICK)
        } else if shared.now().0 {
            // Paused players keep their place, but those a script has stopped have to go.
            fill(source, &mut [0.0; CHUNK]);
            shared.wait(TICK)
        } else {
            shared.now()
        };
        if stopped {
            return;
        }
        let now = Instant::now();
        if !paused {
            playing_at = now;
        }
        match &stream {
            Some(_) if paused && now.duration_since(playing_at) >= IDLE => stream = None,
            Some(_) => {}
            None if paused => {}
            None => {
                if failed_at.is_some_and(|at| now.duration_since(at) < RETRY) {
                    shared.wait(TICK);
                    continue;
                }
                match open(Feed::new(Arc::clone(source))) {
                    Ok(opened) => {
                        stream = Some(opened);
                        failed_at = None;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "no audio output for scene sound; retrying");
                        failed_at = Some(now);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use rodio::buffer::SamplesBuffer;

    #[test]
    fn the_feed_is_endless_and_picks_up_later_sources() {
        let (mixer, source) = rodio::mixer::mixer(CHANNELS, SAMPLE_RATE);
        let mut feed = Feed::new(Arc::new(Mutex::new(source)));
        assert!((&mut feed).take(CHUNK * 2).all(|s| s == 0.0));
        mixer.add(SamplesBuffer::new(CHANNELS, SAMPLE_RATE, vec![0.5; CHUNK]));
        let played: Vec<f32> = (&mut feed).take(CHUNK * 2).collect();
        assert_eq!(played.iter().filter(|s| **s == 0.5).count(), CHUNK);
    }

    /// A stand-in stream that counts how many are open.
    struct Counted(Arc<AtomicUsize>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    #[test]
    fn the_stream_opens_on_play_and_closes_after_a_long_pause() {
        let (_mixer, source) = rodio::mixer::mixer(CHANNELS, SAMPLE_RATE);
        let source = Arc::new(Mutex::new(source));
        let shared = Arc::new(Shared::default());
        shared.set(|state| state.paused = true);
        let open_streams = Arc::new(AtomicUsize::new(0));
        let opened = Arc::new(AtomicBool::new(false));
        let thread = {
            let (shared, open_streams, opened) = (
                Arc::clone(&shared),
                Arc::clone(&open_streams),
                Arc::clone(&opened),
            );
            thread::spawn(move || {
                supervise(&shared, &source, &|_feed| {
                    open_streams.fetch_add(1, Ordering::AcqRel);
                    opened.store(true, Ordering::Release);
                    Ok(Counted(Arc::clone(&open_streams)))
                });
            })
        };
        let wait_for = |what: &dyn Fn() -> bool, within: Duration| {
            let end = Instant::now() + within;
            while !what() && Instant::now() < end {
                thread::sleep(Duration::from_millis(20));
            }
            what()
        };
        // Started paused: nothing is opened.
        thread::sleep(TICK * 2);
        assert_eq!(open_streams.load(Ordering::Acquire), 0);
        // Play: one stream.
        shared.set(|state| state.paused = false);
        assert!(wait_for(
            &|| opened.load(Ordering::Acquire),
            Duration::from_secs(2)
        ));
        assert_eq!(open_streams.load(Ordering::Acquire), 1);
        // A short pause keeps it.
        shared.set(|state| state.paused = true);
        thread::sleep(TICK * 2);
        assert_eq!(open_streams.load(Ordering::Acquire), 1);
        // A long one lets it go.
        assert!(wait_for(
            &|| open_streams.load(Ordering::Acquire) == 0,
            IDLE + Duration::from_secs(2)
        ));
        shared.set(|state| state.stopped = true);
        thread.join().expect("thread");
    }
}
