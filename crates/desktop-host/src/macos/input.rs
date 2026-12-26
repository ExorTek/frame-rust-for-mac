//! Cursor position and primary button, read without any permission.

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType, CGMouseButton};

use super::pause::{AppWindow, application_windows};
use crate::{CursorSnapshot, MonitorInfo};

/// How long a window list read for hover is used while the cursor moves.
const WINDOWS_MAX_AGE: Duration = Duration::from_millis(250);

/// Projects a point (global points, top-left origin) onto `monitors`, whose rectangles in points
/// are `points` (same order); `over_desktop` is unset.
fn project(
    x: f64,
    y: f64,
    monitors: &[MonitorInfo],
    points: &[MonitorInfo],
) -> Option<CursorSnapshot> {
    let (px, py) = (x.floor() as i32, y.floor() as i32);
    let (monitor, _) = monitors
        .iter()
        .zip(points)
        .find(|(_, p)| p.bounds.contains_point(px, py))?;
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

/// How long a press seen down waits for its counter step. The counter steps about 0.35-0.45 s
/// after the button state shows the press (measured 2026-12-23, hardware and posted clicks).
const UNCOUNTED_MAX_AGE: Duration = Duration::from_millis(1500);
/// How long a short click waits for its press to show in the button state, for when the counter
/// steps first.
const UNSEEN_MAX_AGE: Duration = Duration::from_millis(200);

/// Presses counted on one side only, waiting for the other side to catch up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Unmatched {
    count: u32,
    /// When the oldest one was added.
    since: Option<Instant>,
}

impl Unmatched {
    fn add(&mut self, count: u32, now: Instant) {
        if count > 0 {
            self.count += count;
            self.since.get_or_insert(now);
        }
    }

    /// Takes up to `count`; returns how many were taken.
    fn take(&mut self, count: u32) -> u32 {
        let taken = count.min(self.count);
        self.count -= taken;
        if self.count == 0 {
            self.since = None;
        }
        taken
    }

    fn expire(&mut self, now: Instant, max_age: Duration) {
        if self
            .since
            .is_some_and(|since| now.saturating_duration_since(since) >= max_age)
        {
            *self = Self::default();
        }
    }
}

/// The primary button as seen by the polls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PressState {
    /// `None` while the button is up, else whether the press started on the empty desktop. That
    /// is decided once per press.
    pub(crate) press: Option<bool>,
    /// The system's left-mouse-down counter at the last poll.
    count: Option<u32>,
    /// Presses sent when the button showed them, whose counter step has not come yet.
    uncounted: Unmatched,
    /// Short clicks sent from a counter step, whose press the button state has not shown yet.
    unseen: Unmatched,
    /// The button holds a press that was already sent as a short click.
    held_short: bool,
    /// What the last poll found between itself and the poll before.
    pub(crate) short: ShortClicks,
}

/// The next [`PressState`] from the button state and the mouse-down counter at this poll, made at
/// `now`. `over_desktop` is asked at most once. The two sources do not move together: the button
/// state usually shows a press first, so a press is sent as soon as either side shows it, and
/// the other side's late report of the same press is ignored.
fn press_update(
    state: PressState,
    count: u32,
    down: bool,
    now: Instant,
    over_desktop: impl FnOnce() -> bool,
) -> PressState {
    let mut uncounted = state.uncounted;
    let mut unseen = state.unseen;
    uncounted.expire(now, UNCOUNTED_MAX_AGE);
    unseen.expire(now, UNSEEN_MAX_AGE);
    let stepped = state.count.map_or(0, |last| count.wrapping_sub(last));
    // Steps for presses already sent are not new.
    let new_presses = stepped - uncounted.take(stepped);
    let mut over = Some(over_desktop);
    let mut decide = || over.take().is_some_and(|f| f());
    let held_short = down
        && state.press.is_none()
        && new_presses == 0
        && (state.held_short || unseen.take(1) == 1);
    // The press that is down now is not a short click.
    let (press, repress, short) = match (down, state.press) {
        (false, _) => (None, false, new_presses),
        (true, Some(held)) if new_presses == 0 => (Some(held), false, 0),
        // The counter showed this press first, and it was sent as a short click.
        (true, None) if held_short => (None, false, 0),
        (true, None) if new_presses == 0 => {
            // The counter has not stepped for it yet; at the first poll it may have already.
            if state.count.is_some() {
                uncounted.add(1, now);
            }
            (Some(decide()), false, 0)
        }
        (true, held) => (
            Some(decide()),
            held.is_some(),
            new_presses.saturating_sub(1),
        ),
    };
    unseen.add(short, now);
    // The short clicks are taken to be where the press that is down now was decided.
    let on_desktop = short > 0 && if down { press == Some(true) } else { decide() };
    PressState {
        press,
        count: Some(count),
        uncounted,
        unseen,
        held_short,
        short: ShortClicks {
            count: short,
            on_desktop,
            repress,
        },
    }
}

/// The application windows, shared by hover and the pause check. Hover reads the list again
/// only when the cursor moved and the last read, by either, is [`WINDOWS_MAX_AGE`] old. Reading
/// the list costs a window server round trip.
#[derive(Debug, Default)]
pub(crate) struct WindowCache {
    windows: Vec<AppWindow>,
    /// When the list was last read.
    read_at: Option<Instant>,
    /// Where the cursor was at the last read for hover or a press.
    cursor: Option<(i32, i32)>,
}

impl WindowCache {
    /// The cached list, read again by `read` when it is stale for a cursor at `cursor`.
    fn for_hover(
        &mut self,
        cursor: (i32, i32),
        now: Instant,
        read: impl FnOnce() -> Vec<AppWindow>,
    ) -> &[AppWindow] {
        let stale = self.read_at.is_none_or(|at| {
            self.cursor != Some(cursor) && now.saturating_duration_since(at) >= WINDOWS_MAX_AGE
        });
        if stale {
            self.cursor = Some(cursor);
            self.refresh(now, read);
        }
        &self.windows
    }

    /// A list read now, for a press, which is decided once.
    fn fresh(
        &mut self,
        cursor: (i32, i32),
        now: Instant,
        read: impl FnOnce() -> Vec<AppWindow>,
    ) -> &[AppWindow] {
        self.cursor = Some(cursor);
        self.refresh(now, read)
    }

    /// A list read now, for the pause check; hover reuses it.
    pub(crate) fn refresh(
        &mut self,
        now: Instant,
        read: impl FnOnce() -> Vec<AppWindow>,
    ) -> &[AppWindow] {
        self.windows = read();
        self.read_at = Some(now);
        &self.windows
    }
}

/// The cursor on `monitors` (with their rectangles in points, same order); `state` follows the
/// primary button (see [`PressState`]). `over_desktop` is where the press started while the
/// button is held, else whether the cursor is on the empty desktop. `primary_height` is the
/// height of the primary display in points: AppKit measures from its bottom.
pub(crate) fn cursor_snapshot(
    primary_height: f64,
    monitors: &[MonitorInfo],
    points: &[MonitorInfo],
    state: &Cell<PressState>,
    windows: &mut WindowCache,
) -> Option<CursorSnapshot> {
    let location = NSEvent::mouseLocation();
    let cursor = project(location.x, primary_height - location.y, monitors, points);
    // The button and the counter are read from the same source, so they agree on a press.
    // Reading them needs no permission; the counter counts presses since login.
    let source = CGEventSourceStateID::CombinedSessionState;
    let down = CGEventSource::button_state(source, CGMouseButton::Left);
    let count = CGEventSource::counter_for_event_type(source, CGEventType::LeftMouseDown);
    let now = Instant::now();
    let next = press_update(state.get(), count, down, now, || {
        cursor.as_ref().is_some_and(|c| {
            let windows = windows.fresh(c.screen_xy, now, application_windows);
            hover_over_desktop(c.screen_xy, points, windows)
        })
    });
    state.set(next);
    let cursor = cursor?;
    let over_desktop = next.press.unwrap_or_else(|| {
        let windows = windows.for_hover(cursor.screen_xy, now, application_windows);
        hover_over_desktop(cursor.screen_xy, points, windows)
    });
    Some(CursorSnapshot {
        over_desktop,
        ..cursor
    })
}

/// Whether `(x, y)` is on the empty desktop: inside a work area, which excludes the menu bar and
/// the Dock, and under none of `windows`. `points` are the monitors in points.
fn hover_over_desktop((x, y): (i32, i32), points: &[MonitorInfo], windows: &[AppWindow]) -> bool {
    points.iter().any(|m| m.work_area.contains_point(x, y))
        && !windows.iter().any(|w| w.bounds.contains_point(x, y))
}

/// CSS pixels of one line of a wheel that scrolls by lines, as `WebKit` counts it.
const WHEEL_LINE_PX: f64 = 40.0;

/// Converts the vertical scroll of one event to CSS pixels, positive towards the end of a page
/// as in a `WheelEvent`. A trackpad (`precise`) reports points, which are CSS pixels; a wheel
/// reports lines. AppKit's delta is positive when the content moves down, so the sign flips.
fn wheel_css_px(scrolling_delta_y: f64, precise: bool) -> f64 {
    let px = if precise {
        scrolling_delta_y
    } else {
        scrolling_delta_y * WHEEL_LINE_PX
    };
    -px
}

/// Scroll wheel movement over other apps, which includes the Finder desktop, added up until
/// taken. A global event monitor needs no permission for mouse events. Removed on drop.
pub(crate) struct WheelMonitor {
    token: Retained<AnyObject>,
    total: Rc<Cell<f64>>,
}

impl std::fmt::Debug for WheelMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WheelMonitor")
            .field("total", &self.total.get())
            .finish_non_exhaustive()
    }
}

impl WheelMonitor {
    /// Starts the monitor; `None` when AppKit refuses it. Main thread only: AppKit calls the
    /// handler on the main thread while the run loop runs.
    pub(crate) fn start() -> Option<Self> {
        let total = Rc::new(Cell::new(0.0));
        let sink = Rc::clone(&total);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit passes an event that stays valid for the call.
            let event = unsafe { event.as_ref() };
            let px = wheel_css_px(event.scrollingDeltaY(), event.hasPreciseScrollingDeltas());
            if px.is_finite() {
                sink.set(sink.get() + px);
            }
        });
        let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::ScrollWheel,
            &block,
        )?;
        Some(Self { token, total })
    }

    /// The CSS pixels scrolled since the last call.
    pub(crate) fn take(&self) -> f64 {
        self.total.replace(0.0)
    }
}

impl Drop for WheelMonitor {
    fn drop(&mut self) {
        // SAFETY: `token` is the object `addGlobalMonitorForEventsMatchingMask:handler:` returned,
        // and it is removed exactly once.
        unsafe { NSEvent::removeMonitor(&self.token) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_lines_and_trackpad_points_become_css_pixels() {
        // A wheel notch towards the user scrolls down: AppKit says -1 line.
        assert!((wheel_css_px(-1.0, false) - 40.0).abs() < f64::EPSILON);
        assert!((wheel_css_px(2.0, false) + 80.0).abs() < f64::EPSILON);
        // A trackpad reports points, taken as they are.
        assert!((wheel_css_px(-12.5, true) - 12.5).abs() < f64::EPSILON);
        assert!(wheel_css_px(0.0, true).abs() < f64::EPSILON);
    }
    use crate::PixelRect;
    use crate::macos::pause::in_points;

    fn window(bounds: PixelRect) -> AppWindow {
        AppWindow { pid: 1, bounds }
    }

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
        let points = monitors.each_ref().map(in_points);
        let cursor = project(1612.0, 50.0, &monitors, &points).unwrap();
        assert_eq!(cursor.local_px, (200, 100));
        assert_eq!(project(10.0, 10.0, &monitors, &points), None);
    }

    fn clicks(count: u32, on_desktop: bool) -> ShortClicks {
        ShortClicks {
            count,
            on_desktop,
            repress: false,
        }
    }

    fn base() -> Instant {
        static BASE: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        *BASE
    }

    fn at(ms: u64) -> Instant {
        base() + Duration::from_millis(ms)
    }

    #[test]
    fn a_press_seen_before_its_counter_step_is_sent_at_once() {
        let state = press_update(PressState::default(), 7, false, at(0), || true);
        // The button shows the press; the counter steps about 0.4 s later.
        let state = press_update(state, 7, true, at(33), || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
        let state = press_update(state, 7, false, at(100), || panic!("not asked"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
        // The late step belongs to the press already sent.
        let state = press_update(state, 8, false, at(450), || panic!("not asked"));
        assert_eq!(state.short, ShortClicks::default());
        // The next press is a new one.
        let state = press_update(state, 8, true, at(900), || true);
        assert_eq!(state.press, Some(true));
    }

    #[test]
    fn a_late_counter_step_while_held_is_not_a_repress() {
        let state = press_update(PressState::default(), 7, false, at(0), || true);
        let state = press_update(state, 7, true, at(33), || true);
        let state = press_update(state, 8, true, at(450), || panic!("decided once"));
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
    }

    #[test]
    fn a_counter_step_never_seen_for_a_press_stops_being_owed() {
        let state = press_update(PressState::default(), 7, false, at(0), || true);
        let state = press_update(state, 7, true, at(33), || true);
        let state = press_update(state, 7, false, at(100), || panic!("not asked"));
        let state = press_update(state, 8, false, at(3000), || true);
        assert_eq!(state.short, clicks(1, true));
    }

    #[test]
    fn a_press_well_after_a_short_click_is_a_new_press() {
        let state = press_update(PressState::default(), 7, false, at(0), || true);
        let state = press_update(state, 8, false, at(33), || true);
        assert_eq!(state.short, clicks(1, true));
        let state = press_update(state, 8, false, at(400), || panic!("not asked"));
        let state = press_update(state, 8, true, at(1000), || true);
        assert_eq!(state.press, Some(true));
    }

    #[test]
    fn the_first_poll_only_records_the_counter() {
        let state = press_update(PressState::default(), 40, false, base(), || {
            panic!("not asked")
        });
        assert_eq!(state.short, ShortClicks::default());
        assert_eq!(state.press, None);
    }

    #[test]
    fn a_counter_step_while_up_is_a_short_click() {
        let state = press_update(PressState::default(), 7, false, base(), || true);
        let state = press_update(state, 8, false, base(), || true);
        assert_eq!(state.short, clicks(1, true));
        assert_eq!(state.press, None);
        let state = press_update(state, 8, false, base(), || panic!("not asked"));
        assert_eq!(state.short, ShortClicks::default());
        let state = press_update(state, 9, false, base(), || false);
        assert_eq!(state.short, clicks(1, false));
    }

    #[test]
    fn several_presses_between_polls_are_each_a_short_click() {
        let state = press_update(PressState::default(), 7, false, base(), || true);
        let state = press_update(state, 9, false, base(), || true);
        assert_eq!(state.short, clicks(2, true));
        let state = press_update(state, 12, false, base(), || true);
        assert_eq!(state.short, clicks(3, true));
    }

    #[test]
    fn the_counter_may_wrap() {
        let state = press_update(PressState::default(), u32::MAX, false, base(), || true);
        assert_eq!(
            press_update(state, 0, false, base(), || true).short,
            clicks(1, true)
        );
        let state = press_update(PressState::default(), u32::MAX - 1, false, base(), || true);
        assert_eq!(
            press_update(state, 1, false, base(), || true).short,
            clicks(3, true)
        );
    }

    #[test]
    fn a_held_press_is_decided_once_and_is_not_a_short_click() {
        let state = press_update(PressState::default(), 1, false, base(), || true);
        let state = press_update(state, 2, true, base(), || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
        let state = press_update(state, 2, true, base(), || panic!("decided once"));
        assert_eq!(state.press, Some(true));
        // The release of a press that was seen down is not a short click.
        let state = press_update(state, 2, false, base(), || panic!("not asked"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
    }

    #[test]
    fn short_clicks_after_a_seen_release_are_counted() {
        let state = press_update(PressState::default(), 1, false, base(), || true);
        let state = press_update(state, 2, true, base(), || true);
        let state = press_update(state, 4, false, base(), || true);
        assert_eq!((state.press, state.short), (None, clicks(2, true)));
    }

    #[test]
    fn short_clicks_before_a_held_press_are_counted() {
        let state = press_update(PressState::default(), 1, false, base(), || true);
        let state = press_update(state, 4, true, base(), || true);
        assert_eq!((state.press, state.short), (Some(true), clicks(2, true)));
    }

    #[test]
    fn a_press_seen_after_its_short_click_is_not_a_new_press() {
        let state = press_update(PressState::default(), 7, false, base(), || true);
        // The counter stepped before the button state showed the press.
        let state = press_update(state, 8, false, base(), || true);
        assert_eq!(state.short, clicks(1, true));
        let state = press_update(state, 8, true, base(), || panic!("already decided"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
        let state = press_update(state, 8, true, base(), || panic!("already decided"));
        assert_eq!(state.press, None);
        let state = press_update(state, 8, false, base(), || panic!("not asked"));
        assert_eq!((state.press, state.short), (None, ShortClicks::default()));
        // The next real press is seen again.
        let state = press_update(state, 9, true, base(), || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
    }

    #[test]
    fn a_press_held_at_the_first_poll_is_a_press() {
        let state = press_update(PressState::default(), 7, true, base(), || true);
        assert_eq!(
            (state.press, state.short),
            (Some(true), ShortClicks::default())
        );
    }

    #[test]
    fn a_release_and_press_while_held_is_a_repress() {
        let state = press_update(PressState::default(), 1, false, base(), || true);
        let state = press_update(state, 2, true, base(), || true);
        // The new press is decided again: it may be somewhere else.
        let state = press_update(state, 3, true, base(), || false);
        assert_eq!(state.press, Some(false));
        assert_eq!(
            state.short,
            ShortClicks {
                count: 0,
                on_desktop: false,
                repress: true,
            }
        );
        let state = press_update(state, 5, true, base(), || true);
        assert_eq!(state.press, Some(true));
        assert_eq!(
            state.short,
            ShortClicks {
                count: 1,
                on_desktop: true,
                repress: true,
            }
        );
        let state = press_update(state, 5, true, base(), || panic!("decided once"));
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
        let windows = [window(PixelRect::new(50, 20, 100, 60))];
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
            vec![window(PixelRect::new(0, 0, reads, reads))]
        };
        cache.for_hover((1, 1), start, &mut read);
        // Moved, but too soon.
        cache.for_hover((2, 1), start + Duration::from_millis(100), &mut read);
        // Old enough, but the cursor has not moved since the read.
        cache.for_hover((1, 1), start + Duration::from_secs(5), &mut read);
        assert_eq!(cache.windows, [window(PixelRect::new(0, 0, 1, 1))]);
        cache.for_hover((2, 1), start + WINDOWS_MAX_AGE, &mut read);
        assert_eq!(cache.windows, [window(PixelRect::new(0, 0, 2, 2))]);
        // A press always reads the list.
        cache.fresh((2, 1), start + WINDOWS_MAX_AGE, &mut read);
        assert_eq!(cache.windows, [window(PixelRect::new(0, 0, 3, 3))]);
    }

    #[test]
    fn hover_reuses_a_list_the_pause_check_just_read() {
        let mut cache = WindowCache::default();
        let start = Instant::now();
        let mut reads = 0;
        let mut read = || {
            reads += 1;
            vec![window(PixelRect::new(0, 0, reads, reads))]
        };
        cache.for_hover((1, 1), start, &mut read);
        cache.refresh(start + Duration::from_secs(1), &mut read);
        // Moved, and the hover read is old, but the pause read is new.
        cache.for_hover((5, 5), start + Duration::from_millis(1100), &mut read);
        assert_eq!(cache.windows, [window(PixelRect::new(0, 0, 2, 2))]);
        cache.for_hover(
            (6, 6),
            start + Duration::from_secs(1) + WINDOWS_MAX_AGE,
            &mut read,
        );
        assert_eq!(cache.windows, [window(PixelRect::new(0, 0, 3, 3))]);
    }
}
