//! Cursor position and primary button, read without any permission.

use std::cell::Cell;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType, CGMouseButton};

use super::pause::{application_windows, in_points};

/// The bounds of the application windows, front to back.
fn window_bounds() -> Vec<PixelRect> {
    application_windows()
        .into_iter()
        .map(|w| w.bounds)
        .collect()
}
use crate::{CursorSnapshot, MonitorInfo, PixelRect};

/// How long a window list read for hover is used while the cursor moves.
const WINDOWS_MAX_AGE: Duration = Duration::from_millis(250);

/// Projects a point (global points, top-left origin) onto `monitors`; `over_desktop` is unset.
fn project(x: f64, y: f64, monitors: &[MonitorInfo]) -> Option<CursorSnapshot> {
    let (px, py) = (x.floor() as i32, y.floor() as i32);
    let monitor = monitors
        .iter()
        .find(|m| in_points(m).bounds.contains_point(px, py))?;
    let scale = f64::from(monitor.dpi_x) / f64::from(crate::DEFAULT_DPI);
    let local_x = (x - f64::from(monitor.bounds.left)) * scale;
    let local_y = (y - f64::from(monitor.bounds.top)) * scale;
    Some(CursorSnapshot {
        monitor_device: monitor.device_name.clone(),
        screen_xy: (px, py),
        local_px: (local_x.floor() as i32, local_y.floor() as i32),
        normalized_xy: (
            (local_x / f64::from(monitor.bounds.width().max(1))) as f32,
            (local_y / f64::from(monitor.bounds.height().max(1))) as f32,
        ),
        over_desktop: false,
    })
}

/// Button changes that happened between two polls and were never seen by a poll.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortClicks {
    /// Presses that went down and up again between the last two polls.
    pub count: u32,
    /// Whether those presses were on the empty desktop. Decided once per poll.
    pub on_desktop: bool,
    /// While the button is held: it was released and pressed again between the last two polls.
    /// The short clicks, if any, fell between that release and the new press.
    pub repress: bool,
}

/// The primary button as seen by the polls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PressState {
    /// `None` while the button is up, else whether the press started on the empty desktop. That
    /// is decided once per press.
    pub(crate) press: Option<bool>,
    /// The system's left-mouse-down counter at the last poll.
    count: Option<u32>,
    /// What the last poll found between itself and the poll before.
    pub(crate) short: ShortClicks,
}

/// The next [`PressState`] from the button state and the mouse-down counter at this poll.
/// `over_desktop` is asked at most once.
fn press_update(
    state: PressState,
    count: u32,
    down: bool,
    over_desktop: impl FnOnce() -> bool,
) -> PressState {
    let new_presses = state.count.map_or(0, |last| count.wrapping_sub(last));
    let mut over = Some(over_desktop);
    let mut decide = || over.take().is_some_and(|f| f());
    // The press that is down now is not a short click.
    let (press, repress, short) = match (down, state.press) {
        (false, _) => (None, false, new_presses),
        (true, Some(held)) if new_presses == 0 => (Some(held), false, 0),
        // Every press steps the counter, so this one was counted by an earlier poll that did
        // not see it down yet and sent it as a short click. It is not sent again.
        (true, None) if new_presses == 0 && state.count.is_some() => (None, false, 0),
        (true, held) => (
            Some(decide()),
            held.is_some(),
            new_presses.saturating_sub(1),
        ),
    };
    // The short clicks are taken to be where the press that is down now was decided.
    let on_desktop = short > 0 && if down { press == Some(true) } else { decide() };
    PressState {
        press,
        count: Some(count),
        short: ShortClicks {
            count: short,
            on_desktop,
            repress,
        },
    }
}

/// The application windows, read again for hover only when the cursor moved and the last read
/// is [`WINDOWS_MAX_AGE`] old. Reading the list costs a window server round trip.
#[derive(Debug, Default)]
pub(crate) struct WindowCache {
    windows: Vec<PixelRect>,
    /// When the list was read and where the cursor was then.
    read: Option<(Instant, (i32, i32))>,
}

impl WindowCache {
    /// The cached list, read again by `read` when it is stale for a cursor at `cursor`.
    fn for_hover(
        &mut self,
        cursor: (i32, i32),
        now: Instant,
        read: impl FnOnce() -> Vec<PixelRect>,
    ) -> &[PixelRect] {
        let stale = self.read.is_none_or(|(at, seen)| {
            seen != cursor && now.saturating_duration_since(at) >= WINDOWS_MAX_AGE
        });
        if stale {
            self.store(cursor, now, read());
        }
        &self.windows
    }

    /// A list read now, for a press, which is decided once.
    fn fresh(
        &mut self,
        cursor: (i32, i32),
        now: Instant,
        read: impl FnOnce() -> Vec<PixelRect>,
    ) -> &[PixelRect] {
        self.store(cursor, now, read());
        &self.windows
    }

    fn store(&mut self, cursor: (i32, i32), now: Instant, windows: Vec<PixelRect>) {
        self.windows = windows;
        self.read = Some((now, cursor));
    }
}

/// The cursor on `monitors`; `state` follows the primary button (see [`PressState`]).
/// `over_desktop` is where the press started while the button is held, else whether the cursor
/// is on the empty desktop.
pub(crate) fn cursor_snapshot(
    mtm: MainThreadMarker,
    monitors: &[MonitorInfo],
    state: &Cell<PressState>,
    windows: &mut WindowCache,
) -> Option<CursorSnapshot> {
    // AppKit measures from the bottom of the primary display.
    let primary_height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    let location = NSEvent::mouseLocation();
    let cursor = project(location.x, primary_height - location.y, monitors);
    // The button and the counter are read from the same source, so they agree on a press.
    // Reading them needs no permission; the counter counts presses since login.
    let source = CGEventSourceStateID::CombinedSessionState;
    let down = CGEventSource::button_state(source, CGMouseButton::Left);
    let count = CGEventSource::counter_for_event_type(source, CGEventType::LeftMouseDown);
    let now = Instant::now();
    let next = press_update(state.get(), count, down, || {
        cursor.as_ref().is_some_and(|c| {
            let windows = windows.fresh(c.screen_xy, now, window_bounds);
            hover_over_desktop(c.screen_xy, monitors, windows)
        })
    });
    state.set(next);
    let cursor = cursor?;
    let over_desktop = next.press.unwrap_or_else(|| {
        let windows = windows.for_hover(cursor.screen_xy, now, window_bounds);
        hover_over_desktop(cursor.screen_xy, monitors, windows)
    });
    Some(CursorSnapshot {
        over_desktop,
        ..cursor
    })
}

/// Whether `(x, y)` is on the empty desktop: inside a work area, which excludes the menu bar and
/// the Dock, and under none of `windows`.
fn hover_over_desktop((x, y): (i32, i32), monitors: &[MonitorInfo], windows: &[PixelRect]) -> bool {
    monitors
        .iter()
        .any(|m| in_points(m).work_area.contains_point(x, y))
        && !windows.iter().any(|w| w.contains_point(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelRect;

    #[test]
    fn cursor_is_reported_in_physical_pixels_of_its_monitor() {
        let monitors = [MonitorInfo {
            device_name: "2".into(),
            handle: 2,
            bounds: PixelRect::new(1512, 0, 1512 + 2560, 1440),
            work_area: PixelRect::new(1512, 0, 1512 + 2560, 1440),
            dpi_x: 192,
            dpi_y: 192,
            is_primary: false,
        }];
        let cursor = project(1612.0, 50.0, &monitors).unwrap();
        assert_eq!(cursor.local_px, (200, 100));
        assert_eq!(project(10.0, 10.0, &monitors), None);
    }

    fn clicks(count: u32, on_desktop: bool) -> ShortClicks {
        ShortClicks {
            count,
            on_desktop,
            repress: false,
        }
    }

    #[test]
    fn the_first_poll_only_records_the_counter() {
        let state = press_update(PressState::default(), 40, false, || panic!("not asked"));
        assert_eq!(state.short, ShortClicks::default());
        assert_eq!(state.press, None);
    }

    #[test]
    fn a_counter_step_while_up_is_a_short_click() {
        let state = press_update(PressState::default(), 7, false, || true);
        let state = press_update(state, 8, false, || true);
        assert_eq!(state.short, clicks(1, true));
        assert_eq!(state.press, None);
        let state = press_update(state, 8, false, || panic!("not asked"));
        assert_eq!(state.short, ShortClicks::default());
        let state = press_update(state, 9, false, || false);
        assert_eq!(state.short, clicks(1, false));
    }

    #[test]
    fn several_presses_between_polls_are_each_a_short_click() {
        let state = press_update(PressState::default(), 7, false, || true);
        let state = press_update(state, 9, false, || true);
        assert_eq!(state.short, clicks(2, true));
        let state = press_update(state, 12, false, || true);
        assert_eq!(state.short, clicks(3, true));
    }

    #[test]
    fn the_counter_may_wrap() {
        let state = press_update(PressState::default(), u32::MAX, false, || true);
        assert_eq!(
            press_update(state, 0, false, || true).short,
            clicks(1, true)
        );
        let state = press_update(PressState::default(), u32::MAX - 1, false, || true);
        assert_eq!(
            press_update(state, 1, false, || true).short,
            clicks(3, true)
        );
    }

    #[test]
    fn a_held_press_is_decided_once_and_is_not_a_short_click() {
        let state = press_update(PressState::default(), 1, false, || true);
        let state = press_update(state, 2, true, || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
        let state = press_update(state, 2, true, || panic!("decided once"));
        assert_eq!(state.press, Some(true));
        // The release of a press that was seen down is not a short click.
        let state = press_update(state, 2, false, || panic!("not asked"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
    }

    #[test]
    fn short_clicks_after_a_seen_release_are_counted() {
        let state = press_update(PressState::default(), 1, false, || true);
        let state = press_update(state, 2, true, || true);
        let state = press_update(state, 4, false, || true);
        assert_eq!((state.press, state.short), (None, clicks(2, true)));
    }

    #[test]
    fn short_clicks_before_a_held_press_are_counted() {
        let state = press_update(PressState::default(), 1, false, || true);
        let state = press_update(state, 4, true, || true);
        assert_eq!((state.press, state.short), (Some(true), clicks(2, true)));
    }

    #[test]
    fn a_press_seen_after_its_short_click_is_not_a_new_press() {
        let state = press_update(PressState::default(), 7, false, || true);
        // The counter stepped before the button state showed the press.
        let state = press_update(state, 8, false, || true);
        assert_eq!(state.short, clicks(1, true));
        let state = press_update(state, 8, true, || panic!("already decided"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
        let state = press_update(state, 8, true, || panic!("already decided"));
        assert_eq!(state.press, None);
        let state = press_update(state, 8, false, || panic!("not asked"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
        // The next real press is seen again.
        let state = press_update(state, 9, true, || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
    }

    #[test]
    fn a_press_held_at_the_first_poll_is_a_press() {
        let state = press_update(PressState::default(), 7, true, || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
    }

    #[test]
    fn a_release_and_press_while_held_is_a_repress() {
        let state = press_update(PressState::default(), 1, false, || true);
        let state = press_update(state, 2, true, || true);
        // The new press is decided again: it may be somewhere else.
        let state = press_update(state, 3, true, || false);
        assert_eq!(state.press, Some(false));
        assert_eq!(
            state.short,
            ShortClicks {
                count: 0,
                on_desktop: false,
                repress: true,
            }
        );
        let state = press_update(state, 5, true, || true);
        assert_eq!(state.press, Some(true));
        assert_eq!(
            state.short,
            ShortClicks {
                count: 1,
                on_desktop: true,
                repress: true,
            }
        );
        let state = press_update(state, 5, true, || panic!("decided once"));
        assert_eq!(state.short, ShortClicks::default());
    }

    fn monitor() -> MonitorInfo {
        MonitorInfo {
            device_name: "1".into(),
            handle: 1,
            bounds: PixelRect::new(0, 0, 200, 100),
            work_area: PixelRect::new(0, 10, 200, 90),
            dpi_x: 96,
            dpi_y: 96,
            is_primary: true,
        }
    }

    #[test]
    fn hover_is_over_the_desktop_only_in_the_work_area_outside_windows() {
        let monitors = [monitor()];
        let windows = [PixelRect::new(50, 20, 100, 60)];
        assert!(hover_over_desktop((10, 50), &monitors, &windows));
        assert!(!hover_over_desktop((60, 30), &monitors, &windows));
        // The menu bar and the Dock.
        assert!(!hover_over_desktop((10, 5), &monitors, &windows));
        assert!(!hover_over_desktop((10, 95), &monitors, &windows));
        assert!(!hover_over_desktop((500, 50), &monitors, &[]));
    }

    #[test]
    fn the_window_list_is_read_again_only_after_a_move_and_the_max_age() {
        let mut cache = WindowCache::default();
        let start = Instant::now();
        let mut reads = 0;
        let mut read = || {
            reads += 1;
            vec![PixelRect::new(0, 0, reads, reads)]
        };
        cache.for_hover((1, 1), start, &mut read);
        // Moved, but too soon.
        cache.for_hover((2, 1), start + Duration::from_millis(100), &mut read);
        // Old enough, but the cursor has not moved since the read.
        cache.for_hover((1, 1), start + Duration::from_secs(5), &mut read);
        assert_eq!(cache.windows, [PixelRect::new(0, 0, 1, 1)]);
        cache.for_hover((2, 1), start + WINDOWS_MAX_AGE, &mut read);
        assert_eq!(cache.windows, [PixelRect::new(0, 0, 2, 2)]);
        // A press always reads the list.
        cache.fresh((2, 1), start + WINDOWS_MAX_AGE, &mut read);
        assert_eq!(cache.windows, [PixelRect::new(0, 0, 3, 3)]);
    }
}
