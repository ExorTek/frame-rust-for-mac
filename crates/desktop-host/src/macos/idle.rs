//! Covers the desktop icons after an idle time and uncovers them at the first input (#113).
//!
//! macOS has no API to hide Finder's desktop icons, so the wallpaper windows move above the icon
//! level instead. Nothing is written to disk: when the worker ends, its windows go with it and the
//! icons show again.

use std::time::Duration;

use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};

/// How often the input idle time is read while the icons are covered, so that they come back
/// right after the first input.
pub(crate) const COVERED_POLL: Duration = Duration::from_millis(200);

/// `kCGAnyInputEventType`: the idle time since any input event.
const ANY_INPUT_EVENT: CGEventType = CGEventType(!0);

/// Time since the last keyboard, mouse or trackpad input. Needs no permission.
pub(crate) fn input_idle_time() -> Duration {
    let seconds = CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::HIDSystemState,
        ANY_INPUT_EVENT,
    );
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// Whether the icons should be covered now. `after` is the idle time that covers them, `None`
/// when the setting is off; switched off while covered, they are uncovered at once.
pub(crate) fn cover_wanted(after: Option<Duration>, idle: Duration) -> bool {
    after.is_some_and(|after| idle >= after)
}

/// Whether the idle time has to be read at this poll: only with the setting on, or to uncover.
pub(crate) fn idle_check_needed(after: Option<Duration>, covered: bool) -> bool {
    after.is_some() || covered
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn icons_are_covered_after_the_idle_time_and_uncovered_at_the_first_input() {
        assert!(!cover_wanted(Some(MINUTE), Duration::from_secs(59)));
        assert!(cover_wanted(Some(MINUTE), MINUTE));
        // Input since: the idle time starts again.
        assert!(!cover_wanted(Some(MINUTE), Duration::from_millis(10)));
    }

    #[test]
    fn switched_off_never_covers_and_uncovers_what_was_covered() {
        assert!(!cover_wanted(None, Duration::from_secs(86_400)));
        assert!(!idle_check_needed(None, false));
        assert!(idle_check_needed(None, true));
        assert!(idle_check_needed(Some(MINUTE), false));
    }

    #[test]
    fn the_idle_time_reads_without_a_permission() {
        // A real read: any finite value is fine, it only must not panic.
        let _ = input_idle_time();
    }
}
