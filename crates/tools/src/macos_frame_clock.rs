//! When the next scene, Live2D or Music frame starts (REPORT PERF-04).
//!
//! While the display link fires, a frame starts on a link tick, so it lands on a refresh
//! boundary; the deadline of [`FramePacer`] still decides which ticks get a frame, so a link
//! that fires faster than the wallpaper's rate does not raise it. Without ticks (before macOS
//! 14, or while the link's display sleeps) frames are paced by the deadline alone.

use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, FrameLink};

use crate::macos::FramePacer;

/// Frames without a tick after which the link counts as stopped and the deadline paces alone.
const STALL_FRAMES: u32 = 3;
/// Ticks in a row slower than the frame after which the link is asked for twice the rate.
const SLOW_TICKS: u32 = 10;
/// A wait can end this much before the deadline and the frame still starts.
const EARLY: Duration = Duration::from_millis(1);

/// The display link and the deadline pacer of one wallpaper loop.
#[derive(Debug)]
pub(crate) struct FrameClock {
    link: Option<FrameLink>,
    fps: u32,
    /// The rate the link is asked for: `fps`, or twice that once its ticks came too slowly.
    link_fps: u32,
    ticks: TickPacer,
}

impl FrameClock {
    pub(crate) fn new(host: &DesktopHost, fps: u32) -> Self {
        Self {
            link: host.frame_link(fps),
            fps,
            link_fps: fps,
            ticks: TickPacer::default(),
        }
    }

    /// Follows the first display again after a display change.
    pub(crate) fn relink(&mut self, host: &DesktopHost) {
        // The old link is invalidated before the new one exists: they share the tick flag.
        self.link = None;
        self.link = host.frame_link(self.link_fps);
        self.ticks.forget_ticks();
    }

    /// Whether a wanted frame starts now.
    pub(crate) fn ready(&mut self, frame: Duration, now: Instant) -> bool {
        let ticked = self.link.as_ref().is_some_and(FrameLink::take_tick);
        let ready = self.ticks.ready(ticked, frame, now);
        // The display rounded the rate down (45 on 120 Hz fires at 40): twice as many ticks, and
        // the deadline picks those nearest each frame.
        if self.ticks.slow_ticks >= SLOW_TICKS
            && self.link_fps == self.fps
            && let Some(link) = &self.link
        {
            self.link_fps = self.fps.saturating_mul(2);
            link.set_rate(self.link_fps);
        }
        ready
    }

    /// The wait while a frame is wanted but not [`Self::ready`].
    pub(crate) fn until_ready(&self, frame: Duration, now: Instant) -> Duration {
        self.ticks.until_ready(frame, now)
    }

    /// The wait after a frame that ended at `now`.
    pub(crate) fn after_frame(&mut self, frame: Duration, now: Instant) -> Duration {
        if let Some(link) = &mut self.link {
            link.set_paused(false);
        }
        self.ticks.after_frame(frame, now)
    }

    /// No frame is wanted (paused, static or hidden): the link stops waking the loop.
    pub(crate) fn idle(&mut self) {
        if let Some(link) = &mut self.link {
            link.set_paused(true);
        }
        self.ticks.reset();
    }
}

/// The decisions of [`FrameClock`], without the link.
#[derive(Debug, Default)]
struct TickPacer {
    pacer: FramePacer,
    last_tick: Option<Instant>,
    /// The time between the last two ticks.
    tick_interval: Option<Duration>,
    /// Ticks in a row that came more than 2% later than one frame after the previous one.
    slow_ticks: u32,
}

impl TickPacer {
    /// Whether ticks arrived lately, so the next one is waited for.
    fn linked(&self, frame: Duration, now: Instant) -> bool {
        self.last_tick
            .is_some_and(|t| now.saturating_duration_since(t) < frame * STALL_FRAMES)
    }

    fn ready(&mut self, ticked: bool, frame: Duration, now: Instant) -> bool {
        if ticked {
            if self.linked(frame, now) {
                self.tick_interval = self.last_tick.map(|t| now.saturating_duration_since(t));
                let slow = self.tick_interval.is_some_and(|i| i > frame + frame / 50);
                self.slow_ticks = if slow { self.slow_ticks + 1 } else { 0 };
            }
            self.last_tick = Some(now);
            // A tick up to half a refresh before the deadline is the closest one to it.
            let slack = self.tick_interval.unwrap_or(frame).min(frame) / 2;
            return self.pacer.is_due(now + slack.max(EARLY));
        }
        !self.linked(frame, now) && self.pacer.is_due(now + EARLY)
    }

    fn until_ready(&self, frame: Duration, now: Instant) -> Duration {
        match self.last_tick.filter(|_| self.linked(frame, now)) {
            // The next tick wakes the loop; this only bounds the wait if none comes.
            Some(tick) => (tick + frame * STALL_FRAMES).saturating_duration_since(now),
            None => self.pacer.until_due(now),
        }
    }

    fn after_frame(&mut self, frame: Duration, now: Instant) -> Duration {
        let paced = self.pacer.wait(frame, now);
        if self.linked(frame, now) {
            paced.max(self.until_ready(frame, now))
        } else {
            paced
        }
    }

    fn forget_ticks(&mut self) {
        self.last_tick = None;
        self.tick_interval = None;
        self.slow_ticks = 0;
    }

    fn reset(&mut self) {
        self.pacer.reset();
        self.forget_ticks();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(40);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn without_ticks_the_deadline_paces_alone() {
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        assert!(clock.ready(false, FRAME, t0));
        assert_eq!(clock.after_frame(FRAME, t0), FRAME);
        // An early wake-up (a pause signal, a click) gets no frame.
        assert!(!clock.ready(false, FRAME, t0 + ms(10)));
        assert_eq!(clock.until_ready(FRAME, t0 + ms(10)), ms(30));
        assert!(clock.ready(false, FRAME, t0 + FRAME));
    }

    #[test]
    fn a_link_faster_than_the_wallpaper_does_not_raise_its_rate() {
        // 25 FPS on a 60 Hz link: of the ticks 16.7 ms apart, only those nearest a deadline
        // start a frame, so 25 frames a second are drawn on refresh boundaries.
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        let tick = Duration::from_micros(16_667);
        let mut frames = 0;
        for i in 0..60 {
            let now = t0 + tick * i;
            if clock.ready(true, FRAME, now) {
                frames += 1;
                let _ = clock.after_frame(FRAME, now);
            }
        }
        assert_eq!(frames, 25);
    }

    #[test]
    fn a_tick_at_the_wallpaper_rate_starts_every_frame() {
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        for i in 0..10u32 {
            // Jitter of a millisecond either way.
            let now = t0 + FRAME * i + if i % 2 == 0 { ms(1) } else { Duration::ZERO };
            assert!(clock.ready(true, FRAME, now), "tick {i}");
            let wait = clock.after_frame(FRAME, now);
            // The next tick wakes the loop; the wait only bounds a stalled link.
            assert!(wait >= FRAME, "tick {i}: {wait:?}");
            // A wake-up between ticks gets no frame while the link fires.
            assert!(!clock.ready(false, FRAME, now + ms(5)));
        }
    }

    #[test]
    fn ticks_slower_than_the_frame_are_counted() {
        // 25 FPS on a link that fires at 24.
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        let tick = Duration::from_micros(41_667);
        for i in 0..=SLOW_TICKS {
            let now = t0 + tick * i;
            if clock.ready(true, FRAME, now) {
                let _ = clock.after_frame(FRAME, now);
            }
        }
        assert_eq!(clock.slow_ticks, SLOW_TICKS);
        // A tick on time ends the count.
        let on_time = t0 + tick * SLOW_TICKS + FRAME;
        let _ = clock.ready(true, FRAME, on_time);
        assert_eq!(clock.slow_ticks, 0);
    }

    #[test]
    fn a_stalled_link_hands_over_to_the_deadline() {
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        assert!(clock.ready(true, FRAME, t0));
        let _ = clock.after_frame(FRAME, t0);
        // The link's display sleeps: no tick for three frames.
        let stalled = t0 + FRAME * STALL_FRAMES;
        assert!(clock.ready(false, FRAME, stalled));
        // The missed deadline moves to now (one frame at once, no burst), then the period holds.
        assert_eq!(clock.after_frame(FRAME, stalled), Duration::ZERO);
        assert!(clock.ready(false, FRAME, stalled));
        assert_eq!(clock.after_frame(FRAME, stalled), FRAME);
        assert!(!clock.ready(false, FRAME, stalled + ms(20)));
        assert!(clock.ready(false, FRAME, stalled + FRAME));
    }

    #[test]
    fn idle_forgets_the_deadline_and_the_ticks() {
        let t0 = Instant::now();
        let mut clock = TickPacer::default();
        assert!(clock.ready(true, FRAME, t0));
        let _ = clock.after_frame(FRAME, t0);
        clock.reset();
        // Back from a pause: the first frame starts at once.
        assert!(clock.ready(false, FRAME, t0 + ms(5)));
    }
}
