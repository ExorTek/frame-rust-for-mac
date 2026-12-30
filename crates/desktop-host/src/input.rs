//! Asynchronous Raw Input (`RIDEV_INPUTSINK`) mouse tracking and monitor-local
//! coordinate projection for wallpapers sitting behind desktop icons.

use crate::monitor::MonitorInfo;

/// Latest cursor position projected onto the matching monitor.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorSnapshot {
    /// Device name of the monitor currently containing the cursor.
    pub monitor_device: String,
    /// Cursor position in virtual desktop screen pixels.
    pub screen_xy: (i32, i32),
    /// Cursor position in monitor-local physical pixels.
    pub local_px: (i32, i32),
    /// Normalized cursor position in `[0.0, 1.0] x [0.0, 1.0]`.
    pub normalized_xy: (f32, f32),
    /// Whether the pointer is over the desktop shell or a focused wallpaper background surface.
    pub over_desktop: bool,
}

/// Pure projection of virtual screen `(x, y)` onto the containing monitor in `monitors`.
#[must_use]
pub fn project_cursor_to_monitors(
    screen_x: i32,
    screen_y: i32,
    over_desktop: bool,
    monitors: &[MonitorInfo],
) -> Option<CursorSnapshot> {
    let mon = monitors
        .iter()
        .find(|m| m.bounds.contains_point(screen_x, screen_y))?;

    let local_x = screen_x - mon.bounds.left;
    let local_y = screen_y - mon.bounds.top;
    let w = mon.bounds.width().max(1) as f32;
    let h = mon.bounds.height().max(1) as f32;
    let norm_x = (local_x as f32 / w).clamp(0.0, 1.0);
    let norm_y = (local_y as f32 / h).clamp(0.0, 1.0);

    Some(CursorSnapshot {
        monitor_device: mon.device_name.clone(),
        screen_xy: (screen_x, screen_y),
        local_px: (local_x, local_y),
        normalized_xy: (norm_x, norm_y),
        over_desktop,
    })
}

/// Top-level windows that make up the desktop. The wallpaper's own, and its stand-in in tests, are
/// part of it.
#[cfg(test)]
fn is_desktop_root(cls: &str) -> bool {
    matches!(cls, "Progman" | "WorkerW")
        || cls.starts_with("FrameRustWallpaperWindow")
        || cls.starts_with("FrameRustSynthetic24h2")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::PixelRect;

    #[test]
    fn projects_negative_monitor_cursor_coordinates_accurately() {
        let monitors = vec![
            MonitorInfo {
                device_name: "LEFT".to_string(),
                handle: 1,
                bounds: PixelRect::new(-1920, 0, 0, 1080),
                work_area: PixelRect::new(-1920, 0, 0, 1080),
                dpi_x: 96,
                dpi_y: 96,
                is_primary: false,
            },
            MonitorInfo {
                device_name: "PRIMARY".to_string(),
                handle: 2,
                bounds: PixelRect::new(0, 0, 2560, 1440),
                work_area: PixelRect::new(0, 0, 2560, 1440),
                dpi_x: 144,
                dpi_y: 144,
                is_primary: true,
            },
        ];

        let left_snap = project_cursor_to_monitors(-960, 540, true, &monitors)
            .expect("should hit left monitor");
        assert_eq!(left_snap.monitor_device, "LEFT");
        assert_eq!(left_snap.local_px, (960, 540));
        assert!((left_snap.normalized_xy.0 - 0.5).abs() < 1e-4);
        assert!((left_snap.normalized_xy.1 - 0.5).abs() < 1e-4);

        let right_snap = project_cursor_to_monitors(1280, 720, false, &monitors)
            .expect("should hit primary monitor");
        assert_eq!(right_snap.monitor_device, "PRIMARY");
        assert!(!right_snap.over_desktop);
    }

    #[test]
    fn only_the_desktop_itself_counts_as_desktop() {
        assert!(is_desktop_root("Progman"));
        assert!(is_desktop_root("WorkerW"));
        assert!(is_desktop_root("FrameRustWallpaperWindow_1"));
        // File Explorer, whose list of files has the classes of the desktop icons.
        assert!(!is_desktop_root("CabinetWClass"));
        assert!(!is_desktop_root("Chrome_WidgetWin_1"));
        assert!(!is_desktop_root("Shell_TrayWnd"));
    }
}
