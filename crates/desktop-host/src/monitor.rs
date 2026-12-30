//! Multi-monitor enumeration, Per-Monitor V2 DPI helpers, and virtual-to-parent
//! coordinate space mapping.

use std::collections::HashMap;

/// Standard 100% Windows DPI baseline.
pub const DEFAULT_DPI: u32 = 96;

/// Axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelRect {
    /// Left X coordinate (may be negative on multi-monitor layouts).
    pub left: i32,
    /// Top Y coordinate (may be negative on multi-monitor layouts).
    pub top: i32,
    /// Right X coordinate (exclusive).
    pub right: i32,
    /// Bottom Y coordinate (exclusive).
    pub bottom: i32,
}

impl PixelRect {
    /// Creates a new pixel rectangle.
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Width in physical pixels (clamped to `>= 0`).
    #[must_use]
    pub const fn width(&self) -> u32 {
        let w = self.right - self.left;
        if w > 0 { w as u32 } else { 0 }
    }

    /// Height in physical pixels (clamped to `>= 0`).
    #[must_use]
    pub const fn height(&self) -> u32 {
        let h = self.bottom - self.top;
        if h > 0 { h as u32 } else { 0 }
    }

    /// Returns `true` if `(x, y)` lies within `[left, right) x [top, bottom)`.
    #[must_use]
    pub const fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// Translates this rectangle from virtual desktop screen coordinates into a
    /// parent window's client coordinate space given the parent's top-left origin
    /// in virtual screen coordinates.
    #[must_use]
    pub const fn relative_to_origin(&self, origin_x: i32, origin_y: i32) -> Self {
        Self {
            left: self.left - origin_x,
            top: self.top - origin_y,
            right: self.right - origin_x,
            bottom: self.bottom - origin_y,
        }
    }

    /// Computes whether `other` covers at least `coverage_ratio` (e.g. `0.99`)
    /// of this rectangle (useful for fullscreen borderless window detection).
    #[must_use]
    pub fn is_covered_by(&self, other: Self, tolerance_px: i32) -> bool {
        other.left <= self.left + tolerance_px
            && other.top <= self.top + tolerance_px
            && other.right >= self.right - tolerance_px
            && other.bottom >= self.bottom - tolerance_px
    }
}

/// Snapshot of one active physical display monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Stable Windows display device name (e.g. `\\.\DISPLAY1`).
    pub device_name: String,
    /// Raw `HMONITOR` value stored as `isize` for fast lookup.
    pub handle: isize,
    /// Full monitor bounds in virtual screen physical pixels.
    pub bounds: PixelRect,
    /// Work area (excluding taskbar) in virtual screen physical pixels.
    pub work_area: PixelRect,
    /// Effective horizontal DPI (96 = 100%, 120 = 125%, 144 = 150%, ...).
    pub dpi_x: u32,
    /// Effective vertical DPI.
    pub dpi_y: u32,
    /// Whether this is the primary Windows monitor.
    pub is_primary: bool,
}

impl MonitorInfo {
    /// DPI scale factor relative to 96 DPI (e.g. `1.5` for 150%).
    #[must_use]
    pub fn scale_factor(&self) -> f32 {
        self.dpi_x as f32 / DEFAULT_DPI as f32
    }
}

/// Difference between two monitor snapshots (used for hotplug/DPI/resolution updates).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonitorTopologyDiff {
    /// Newly connected monitors.
    pub added: Vec<MonitorInfo>,
    /// Monitors whose bounds or DPI changed.
    pub updated: Vec<MonitorInfo>,
    /// Device names of disconnected monitors.
    pub removed: Vec<String>,
}

impl MonitorTopologyDiff {
    /// Computes the minimal set of changes needed to transition from `previous` to `current`.
    #[must_use]
    pub fn compute(previous: &[MonitorInfo], current: &[MonitorInfo]) -> Self {
        let prev_map: HashMap<&str, &MonitorInfo> = previous
            .iter()
            .map(|m| (m.device_name.as_str(), m))
            .collect();
        let curr_map: HashMap<&str, &MonitorInfo> = current
            .iter()
            .map(|m| (m.device_name.as_str(), m))
            .collect();

        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut removed = Vec::new();

        for monitor in current {
            match prev_map.get(monitor.device_name.as_str()) {
                None => added.push(monitor.clone()),
                Some(old) => {
                    if old.bounds != monitor.bounds
                        || old.dpi_x != monitor.dpi_x
                        || old.dpi_y != monitor.dpi_y
                        || old.is_primary != monitor.is_primary
                    {
                        updated.push(monitor.clone());
                    }
                }
            }
        }

        for old in previous {
            if !curr_map.contains_key(old.device_name.as_str()) {
                removed.push(old.device_name.clone());
            }
        }

        Self {
            added,
            updated,
            removed,
        }
    }

    /// Returns `true` if there are no topology changes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitor(name: &str, rect: PixelRect, dpi: u32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            device_name: name.to_string(),
            handle: 1,
            bounds: rect,
            work_area: rect,
            dpi_x: dpi,
            dpi_y: dpi,
            is_primary: primary,
        }
    }

    #[test]
    fn negative_virtual_monitor_maps_to_non_negative_parent_client_coords() {
        // Left monitor sits at x = -1920..0; virtual desktop origin is (-1920, 0).
        let left_mon = PixelRect::new(-1920, 0, 0, 1080);
        let primary_mon = PixelRect::new(0, 0, 2560, 1440);

        let left_in_parent = left_mon.relative_to_origin(-1920, 0);
        let primary_in_parent = primary_mon.relative_to_origin(-1920, 0);

        assert_eq!(left_in_parent, PixelRect::new(0, 0, 1920, 1080));
        assert_eq!(primary_in_parent, PixelRect::new(1920, 0, 4480, 1440));
        assert_eq!(left_in_parent.width(), 1920);
        assert_eq!(left_in_parent.height(), 1080);
        assert_eq!(primary_in_parent.width(), 2560);
        assert_eq!(primary_in_parent.height(), 1440);
    }

    #[test]
    fn topology_diff_detects_add_update_and_remove() {
        let prev = vec![
            sample_monitor("DISPLAY1", PixelRect::new(0, 0, 1920, 1080), 96, true),
            sample_monitor("DISPLAY2", PixelRect::new(1920, 0, 3840, 1080), 120, false),
        ];
        let curr = vec![
            sample_monitor("DISPLAY1", PixelRect::new(0, 0, 1920, 1080), 144, true),
            sample_monitor("DISPLAY3", PixelRect::new(-2560, 0, 0, 1440), 96, false),
        ];

        let diff = MonitorTopologyDiff::compute(&prev, &curr);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].device_name, "DISPLAY3");
        assert_eq!(diff.updated.len(), 1);
        assert_eq!(diff.updated[0].device_name, "DISPLAY1");
        assert_eq!(diff.updated[0].dpi_x, 144);
        assert_eq!(diff.removed, vec!["DISPLAY2"]);
    }

    #[test]
    fn fullscreen_coverage_check_handles_tolerance() {
        let monitor = PixelRect::new(0, 0, 1920, 1080);
        assert!(monitor.is_covered_by(PixelRect::new(0, 0, 1920, 1080), 2));
        assert!(monitor.is_covered_by(PixelRect::new(-1, -1, 1921, 1081), 2));
        assert!(!monitor.is_covered_by(PixelRect::new(0, 0, 1920, 1040), 2));
    }
}
