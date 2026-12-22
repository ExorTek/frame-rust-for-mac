//! Pause signals on macOS: covering windows, locked session, Low Power Mode and battery.
//!
//! Every monitor is evaluated on its own, so `FullscreenPauseScope` is treated as `PerMonitor`
//! and per-application rules are not supported yet.

use std::ptr::NonNull;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGSessionCopyCurrentDictionary, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_foundation::NSProcessInfo;

use crate::{MonitorInfo, PauseReason};
use crate::{PausePolicy, PauseSignals, PixelRect, evaluate_pause_states};

/// Windows fainter than this are click-through overlays, not something covering the desktop.
const MIN_ALPHA: f64 = 0.06;
// SAFETY: the signatures match `IOKit/ps/IOPowerSources.h`.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    /// A snapshot of the power sources, owned by the caller.
    safe fn IOPSCopyPowerSourcesInfo() -> Option<NonNull<CFType>>;
    /// The source in use (for example `"Battery Power"`), borrowed from the call.
    fn IOPSGetProvidingPowerSourceType(snapshot: &CFType) -> Option<NonNull<CFString>>;
}

/// Signals that apply to every monitor alike.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SystemState {
    pub(crate) session_locked: bool,
    pub(crate) low_power: bool,
    pub(crate) on_battery: bool,
}

/// Converts a monitor into global points with a top-left origin, the space window bounds use.
///
/// `monitor.rs` keeps each corner in points and scales only the size, so only sizes are divided.
pub(crate) fn in_points(monitor: &MonitorInfo) -> MonitorInfo {
    let scale = f64::from(monitor.dpi_x.max(1)) / f64::from(crate::DEFAULT_DPI);
    let shrink = |r: PixelRect| {
        let width = (f64::from(r.right - r.left) / scale).round() as i32;
        let height = (f64::from(r.bottom - r.top) / scale).round() as i32;
        PixelRect::new(r.left, r.top, r.left + width, r.top + height)
    };
    MonitorInfo {
        bounds: shrink(monitor.bounds),
        work_area: shrink(monitor.work_area),
        ..monitor.clone()
    }
}

/// Decides one monitor's state. `windows` are application window bounds in global points.
pub(crate) fn monitor_state(
    monitor: &MonitorInfo,
    safe_top: i32,
    windows: &[PixelRect],
    system: SystemState,
    policy: &PausePolicy,
) -> PauseReason {
    let mut area = in_points(monitor);
    area.bounds.top += safe_top;
    let tolerance = policy.fullscreen_tolerance_px;
    let maximized = windows
        .iter()
        .any(|w| area.work_area.is_covered_by(*w, tolerance));
    let signals = PauseSignals {
        session_locked: system.session_locked,
        battery_saver_active: system.low_power,
        on_battery_power: system.on_battery,
        exclusive_fullscreen: false,
        foreground_window: windows
            .iter()
            .find(|w| area.bounds.is_covered_by(**w, tolerance))
            .map(|w| (area.handle, *w)),
        foreground_exe: None,
        maximized_monitors: if maximized { vec![area.handle] } else { vec![] },
    };
    evaluate_pause_states(std::slice::from_ref(&area), &signals, policy)
        .first()
        .map_or(PauseReason::Active, |(_, reason)| *reason)
}

fn value(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<f64> {
    dict.get(key)?.downcast_ref::<CFNumber>()?.as_f64()
}

/// Bounds of the normal application windows on screen, front to back, in global points.
///
/// Reads only owner, layer, alpha and bounds, which need no Screen Recording permission.
pub(crate) fn application_windows() -> Vec<PixelRect> {
    let option =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(option, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: the window list is documented as an array of dictionaries with string keys.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let own_pid = f64::from(std::process::id());
    let [x, y, width, height] = ["X", "Y", "Width", "Height"].map(CFString::from_static_str);
    list.iter()
        .filter_map(|window| {
            // SAFETY: immutable constant keys exported by CoreGraphics.
            let (layer, pid, alpha, bounds) = unsafe {
                (
                    value(&window, kCGWindowLayer)?,
                    value(&window, kCGWindowOwnerPID)?,
                    value(&window, kCGWindowAlpha)?,
                    window.get(kCGWindowBounds)?,
                )
            };
            if layer != 0.0 || pid == own_pid || alpha < MIN_ALPHA {
                return None;
            }
            let bounds = bounds.downcast_ref::<CFDictionary>()?;
            // SAFETY: `kCGWindowBounds` is a dictionary of string keys and numbers.
            let bounds = unsafe { bounds.cast_unchecked::<CFString, CFType>() };
            let left = value(bounds, &x)?.round() as i32;
            let top = value(bounds, &y)?.round() as i32;
            Some(PixelRect::new(
                left,
                top,
                left + value(bounds, &width)?.round() as i32,
                top + value(bounds, &height)?.round() as i32,
            ))
        })
        .collect()
}

fn session_locked() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else {
        return false;
    };
    // SAFETY: the session dictionary has string keys and property list values.
    let session = unsafe { session.cast_unchecked::<CFString, CFType>() };
    // Apple does not document this key; it is absent while the session is unlocked.
    session
        .get(&CFString::from_static_str("CGSSessionScreenIsLocked"))
        .and_then(|v| v.downcast_ref::<CFBoolean>().map(CFBoolean::value))
        .unwrap_or(false)
}

fn on_battery() -> bool {
    let Some(snapshot) = IOPSCopyPowerSourcesInfo() else {
        return false;
    };
    // SAFETY: a "Copy" function returns a reference that the caller releases.
    let snapshot = unsafe { CFRetained::from_raw(snapshot) };
    // SAFETY: `snapshot` is the live value the function asks for.
    let source = unsafe { IOPSGetProvidingPowerSourceType(&snapshot) };
    // SAFETY: the returned string is valid at least as long as `snapshot`.
    source.is_some_and(|s| unsafe { s.as_ref() }.to_string() == "Battery Power")
}

/// Reads the live system signals.
pub(crate) fn system_state() -> SystemState {
    SystemState {
        session_locked: session_locked(),
        low_power: NSProcessInfo::processInfo().isLowPowerModeEnabled(),
        on_battery: on_battery(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x laptop panel with a 38 pt camera housing and a Dock at the bottom.
    fn laptop() -> MonitorInfo {
        MonitorInfo {
            device_name: "1".into(),
            handle: 1,
            bounds: PixelRect::new(0, 0, 3024, 1964),
            work_area: PixelRect::new(0, 38, 3024, 38 + 1736),
            dpi_x: 192,
            dpi_y: 192,
            is_primary: true,
        }
    }

    fn state(monitor: &MonitorInfo, safe_top: i32, window: PixelRect) -> PauseReason {
        let policy = PausePolicy::default();
        monitor_state(
            monitor,
            safe_top,
            &[window],
            SystemState::default(),
            &policy,
        )
    }

    #[test]
    fn points_keep_the_corner_and_divide_the_size() {
        let mut monitor = laptop();
        monitor.bounds = PixelRect::new(-1512, 100, 1512, 2064);
        assert_eq!(
            in_points(&monitor).bounds,
            PixelRect::new(-1512, 100, 0, 1082)
        );
    }

    #[test]
    fn native_fullscreen_below_the_notch_pauses() {
        let window = PixelRect::new(0, 38, 1512, 982);
        assert_eq!(
            state(&laptop(), 38, window),
            PauseReason::BorderlessFullscreen
        );
    }

    #[test]
    fn zoomed_window_above_the_dock_counts_as_maximized() {
        let window = PixelRect::new(0, 38, 1512, 906);
        assert_eq!(state(&laptop(), 38, window), PauseReason::MaximizedWindow);
    }

    #[test]
    fn partial_and_other_monitor_windows_do_not_pause() {
        let half = PixelRect::new(0, 38, 756, 982);
        assert_eq!(state(&laptop(), 38, half), PauseReason::Active);
        let elsewhere = PixelRect::new(1512, 0, 3432, 1080);
        assert_eq!(state(&laptop(), 38, elsewhere), PauseReason::Active);
    }

    #[test]
    fn external_monitor_left_of_primary_uses_its_own_origin() {
        let external = MonitorInfo {
            bounds: PixelRect::new(-1920, -98, 0, 982),
            work_area: PixelRect::new(-1920, -74, 0, 982),
            dpi_x: 96,
            ..laptop()
        };
        let window = PixelRect::new(-1920, -98, 0, 982);
        assert_eq!(
            state(&external, 0, window),
            PauseReason::BorderlessFullscreen
        );
    }

    #[test]
    fn system_signals_pause_without_any_window() {
        let locked = SystemState {
            session_locked: true,
            ..SystemState::default()
        };
        let battery = SystemState {
            on_battery: true,
            ..SystemState::default()
        };
        let policy = PausePolicy {
            pause_on_battery: true,
            ..PausePolicy::default()
        };
        let reason = |system| monitor_state(&laptop(), 38, &[], system, &policy);
        assert_eq!(reason(locked), PauseReason::SessionLocked);
        assert_eq!(reason(battery), PauseReason::OnBattery);
        assert_eq!(reason(SystemState::default()), PauseReason::Active);
    }
}
