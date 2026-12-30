//! "Free GPU memory when paused" for scene wallpapers on macOS (upstream #27): once every display
//! has been paused for [`UNLOAD_AFTER`], the scene's GPU bundle is dropped, and it is built again
//! when a display shows the wallpaper again. Upstream does the same in its own scene loop.

use std::time::{Duration, Instant};

/// How long every display must stay paused before the scene's GPU memory is freed.
pub(crate) const UNLOAD_AFTER: Duration = Duration::from_secs(2);

/// What the scene runner does on one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Keep the scene loaded and run as usual.
    Run,
    /// Drop the scene's GPU bundle now.
    Unload,
    /// The bundle is gone and every display is still paused: draw nothing.
    StayUnloaded,
    /// A display shows the wallpaper again: build the bundle again before drawing.
    Reload,
}

/// Decides when a paused scene frees its GPU memory and when it loads again.
#[derive(Debug)]
pub(crate) struct FreeMemoryPause {
    enabled: bool,
    paused_since: Option<Instant>,
    unloaded: bool,
}

impl FreeMemoryPause {
    pub(crate) const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            paused_since: None,
            unloaded: false,
        }
    }

    /// The step for a tick at `now`, given whether every display is paused.
    pub(crate) fn update(&mut self, all_paused: bool, now: Instant) -> Step {
        if !all_paused {
            self.paused_since = None;
            return if std::mem::take(&mut self.unloaded) {
                Step::Reload
            } else {
                Step::Run
            };
        }
        if !self.enabled {
            return Step::Run;
        }
        if self.unloaded {
            return Step::StayUnloaded;
        }
        let since = *self.paused_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= UNLOAD_AFTER {
            self.unloaded = true;
            Step::Unload
        } else {
            Step::Run
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn disabled_never_unloads() {
        let start = Instant::now();
        let mut rule = FreeMemoryPause::new(false);
        for ms in [0, 2_000, 60_000] {
            assert_eq!(rule.update(true, at(start, ms)), Step::Run);
        }
        assert_eq!(rule.update(false, at(start, 61_000)), Step::Run);
    }

    #[test]
    fn unloads_once_after_two_seconds_of_pause() {
        let start = Instant::now();
        let mut rule = FreeMemoryPause::new(true);
        assert_eq!(rule.update(true, at(start, 0)), Step::Run);
        assert_eq!(rule.update(true, at(start, 1_999)), Step::Run);
        assert_eq!(rule.update(true, at(start, 2_000)), Step::Unload);
        assert_eq!(rule.update(true, at(start, 2_500)), Step::StayUnloaded);
        assert_eq!(rule.update(true, at(start, 90_000)), Step::StayUnloaded);
    }

    #[test]
    fn a_short_resume_restarts_the_wait() {
        let start = Instant::now();
        let mut rule = FreeMemoryPause::new(true);
        assert_eq!(rule.update(true, at(start, 0)), Step::Run);
        assert_eq!(rule.update(false, at(start, 1_500)), Step::Run);
        assert_eq!(rule.update(true, at(start, 1_600)), Step::Run);
        assert_eq!(rule.update(true, at(start, 3_000)), Step::Run);
        assert_eq!(rule.update(true, at(start, 3_600)), Step::Unload);
    }

    #[test]
    fn reloads_once_after_an_unload() {
        let start = Instant::now();
        let mut rule = FreeMemoryPause::new(true);
        rule.update(true, at(start, 0));
        assert_eq!(rule.update(true, at(start, 2_000)), Step::Unload);
        assert_eq!(rule.update(false, at(start, 5_000)), Step::Reload);
        assert_eq!(rule.update(false, at(start, 5_016)), Step::Run);
        // A new pause waits the full time again.
        assert_eq!(rule.update(true, at(start, 6_000)), Step::Run);
        assert_eq!(rule.update(true, at(start, 8_000)), Step::Unload);
    }
}
