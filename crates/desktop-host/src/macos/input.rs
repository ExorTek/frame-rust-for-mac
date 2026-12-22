//! Cursor position and primary button, read without any permission.

use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen};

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

/// The cursor on `monitors`, and in `press` the state of the primary button: `None` while it is
/// up, else whether the press started on the empty desktop. That is decided once per press.
pub(crate) fn cursor_snapshot(
    mtm: MainThreadMarker,
    monitors: &[MonitorInfo],
    press: &Cell<Option<bool>>,
) -> Option<CursorSnapshot> {
    // AppKit measures from the bottom of the primary display.
    let primary_height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    let location = NSEvent::mouseLocation();
    let cursor = project(location.x, primary_height - location.y, monitors);
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        press.set(None);
    } else if press.get().is_none() {
        press.set(Some(
            cursor
                .as_ref()
                .is_some_and(|c| is_over_desktop(c.screen_xy, monitors)),
        ));
    }
    cursor.map(|c| CursorSnapshot {
        over_desktop: press.get() == Some(true),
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
}
