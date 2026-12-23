//! `NSScreen` enumeration and AppKit coordinate conversion.

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, NSRect, NSString};

use crate::{DEFAULT_DPI, DesktopHostError, MonitorInfo, PixelRect, Result};

/// One display: the shared monitor description plus its AppKit frame (points, bottom-left origin),
/// which is what `NSWindow` placement needs.
pub(crate) struct Screen {
    pub(crate) info: MonitorInfo,
    pub(crate) frame: NSRect,
    /// Height of the camera housing strip in points; fullscreen apps do not draw over it.
    pub(crate) safe_top: i32,
}

/// Converts an AppKit rectangle (points, origin at the bottom-left of the primary display, y up)
/// into a `PixelRect` with a top-left origin.
///
/// The corner stays in points and only the size is scaled to physical pixels: displays with
/// different scale factors have no common physical pixel space.
fn pixel_rect(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    primary_height: f64,
    scale: f64,
) -> PixelRect {
    let left = x.round() as i32;
    let top = (primary_height - (y + height)).round() as i32;
    PixelRect::new(
        left,
        top,
        left + (width * scale).round() as i32,
        top + (height * scale).round() as i32,
    )
}

fn main_thread() -> Result<MainThreadMarker> {
    MainThreadMarker::new().ok_or(DesktopHostError::NotMainThread)
}

/// The height of the primary (menu bar) display in points; AppKit measures from its bottom.
pub(crate) fn primary_height(mtm: MainThreadMarker) -> Option<f64> {
    NSScreen::screens(mtm)
        .firstObject()
        .map(|s| s.frame().size.height)
}

/// Lists the active displays, primary (menu bar) display first.
pub(crate) fn screens(mtm: MainThreadMarker) -> Vec<Screen> {
    let all = NSScreen::screens(mtm);
    let Some(primary_height) = all.firstObject().map(|s| s.frame().size.height) else {
        return Vec::new();
    };
    let key = NSString::from_str("NSScreenNumber");
    let mut out = Vec::new();
    for (index, screen) in all.iter().enumerate() {
        let description = screen.deviceDescription();
        let Some(display_id) = description
            .objectForKey(&key)
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .map(|number| number.as_u32())
        else {
            tracing::warn!("skipping a screen without a display id");
            continue;
        };
        let scale = screen.backingScaleFactor();
        let to_pixels = |r: NSRect| {
            pixel_rect(
                r.origin.x,
                r.origin.y,
                r.size.width,
                r.size.height,
                primary_height,
                scale,
            )
        };
        let frame = screen.frame();
        let dpi = (f64::from(DEFAULT_DPI) * scale).round() as u32;
        out.push(Screen {
            info: MonitorInfo {
                device_name: display_id.to_string(),
                handle: display_id as isize,
                bounds: to_pixels(frame),
                work_area: to_pixels(screen.visibleFrame()),
                dpi_x: dpi,
                dpi_y: dpi,
                is_primary: index == 0,
            },
            frame,
            safe_top: screen.safeAreaInsets().top.round() as i32,
        });
    }
    out
}

/// Enumerates all active displays, primary first.
///
/// # Errors
///
/// `NotMainThread` off the main thread and `NoMonitorsFound` when no display is attached.
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>> {
    let monitors: Vec<MonitorInfo> = screens(main_thread()?)
        .into_iter()
        .map(|s| s.info)
        .collect();
    if monitors.is_empty() {
        return Err(DesktopHostError::NoMonitorsFound);
    }
    Ok(monitors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_display_starts_at_the_origin() {
        let rect = pixel_rect(0.0, 0.0, 1512.0, 982.0, 982.0, 2.0);
        assert_eq!(rect, PixelRect::new(0, 0, 3024, 1964));
    }

    #[test]
    fn display_left_of_primary_keeps_a_negative_origin() {
        // Bottom edges aligned: the taller external display reaches above the primary.
        let rect = pixel_rect(-1920.0, 0.0, 1920.0, 1080.0, 982.0, 1.0);
        assert_eq!(rect, PixelRect::new(-1920, -98, 0, 982));
    }

    #[test]
    fn display_above_primary_has_a_negative_top() {
        let rect = pixel_rect(0.0, 982.0, 2560.0, 1440.0, 982.0, 1.0);
        assert_eq!(rect, PixelRect::new(0, -1440, 2560, 0));
    }

    #[test]
    fn mixed_scale_scales_the_size_but_not_the_corner() {
        let rect = pixel_rect(1512.0, -98.0, 1280.0, 720.0, 982.0, 2.0);
        assert_eq!(rect, PixelRect::new(1512, 360, 4072, 1800));
    }
}
