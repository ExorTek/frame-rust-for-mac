//! Cursor position and primary button, read without any permission.

use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};

use super::pause::{application_windows, in_points};
use crate::{CursorSnapshot, MonitorInfo};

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

/// The primary button as seen by the polls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PressState {
    /// `None` while the button is up, else whether the press started on the empty desktop. That
    /// is decided once per press.
    pub(crate) press: Option<bool>,
    /// The system's left-mouse-down counter at the last poll.
    count: Option<u32>,
    /// A press and release that both fell between the last two polls: whether it was on the
    /// empty desktop.
    pub(crate) short_click: Option<bool>,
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
    let (press, short_click) = if down {
        (Some(state.press.unwrap_or_else(&mut decide)), None)
    } else {
        // A press that is already up again was never seen down.
        (None, (new_presses > 0).then(&mut decide))
    };
    PressState {
        press,
        count: Some(count),
        short_click,
    }
}

/// The cursor on `monitors`; `state` follows the primary button (see [`PressState`]).
pub(crate) fn cursor_snapshot(
    mtm: MainThreadMarker,
    monitors: &[MonitorInfo],
    state: &Cell<PressState>,
) -> Option<CursorSnapshot> {
    // AppKit measures from the bottom of the primary display.
    let primary_height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    let location = NSEvent::mouseLocation();
    let cursor = project(location.x, primary_height - location.y, monitors);
    let down = NSEvent::pressedMouseButtons() & 1 != 0;
    // Counts presses since login; reading it needs no permission.
    let count = CGEventSource::counter_for_event_type(
        CGEventSourceStateID::CombinedSessionState,
        CGEventType::LeftMouseDown,
    );
    let next = press_update(state.get(), count, down, || {
        cursor
            .as_ref()
            .is_some_and(|c| is_over_desktop(c.screen_xy, monitors))
    });
    state.set(next);
    cursor.map(|c| CursorSnapshot {
        over_desktop: next.press == Some(true),
        ..c
    })
}

fn is_over_desktop((x, y): (i32, i32), monitors: &[MonitorInfo]) -> bool {
    // Inside the work area excludes the menu bar and the Dock.
    monitors
        .iter()
        .any(|m| in_points(m).work_area.contains_point(x, y))
        && !application_windows().iter().any(|w| w.contains_point(x, y))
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

    #[test]
    fn the_first_poll_only_records_the_counter() {
        let state = press_update(PressState::default(), 40, false, || panic!("not asked"));
        assert_eq!(state.short_click, None);
        assert_eq!(state.press, None);
    }

    #[test]
    fn a_counter_step_while_up_is_a_short_click() {
        let state = press_update(PressState::default(), 7, false, || true);
        let state = press_update(state, 8, false, || true);
        assert_eq!(state.short_click, Some(true));
        assert_eq!(state.press, None);
        let state = press_update(state, 8, false, || panic!("not asked"));
        assert_eq!(state.short_click, None);
        let state = press_update(state, 9, false, || false);
        assert_eq!(state.short_click, Some(false));
    }

    #[test]
    fn the_counter_may_wrap() {
        let state = press_update(PressState::default(), u32::MAX, false, || true);
        assert_eq!(
            press_update(state, 0, false, || true).short_click,
            Some(true)
        );
    }

    #[test]
    fn a_held_press_is_decided_once_and_is_not_a_short_click() {
        let state = press_update(PressState::default(), 1, false, || true);
        let state = press_update(state, 2, true, || true);
        assert_eq!((state.press, state.short_click), (Some(true), None));
        let state = press_update(state, 2, true, || panic!("decided once"));
        assert_eq!(state.press, Some(true));
        // The release of a press that was seen down is not a short click.
        let state = press_update(state, 2, false, || panic!("not asked"));
        assert_eq!((state.press, state.short_click), (None, None));
    }
}
