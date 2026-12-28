//! Pause signals on macOS: covering windows, locked session, Low Power Mode, battery, a sleeping
//! display and a wallpaper window that no pixel of is on screen.
//!
//! Every monitor is evaluated on its own, so `FullscreenPauseScope` is treated as `PerMonitor`.
//! Per-application rules match the bundle ID of the front app (`NSWorkspace.frontmostApplication`).

use std::ptr::NonNull;

use objc2::ClassType;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGSessionCopyCurrentDictionary, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_foundation::NSProcessInfo;

use crate::{AppRuleBehavior, MonitorInfo, PauseReason};
use crate::{PausePolicy, PauseSignals, PixelRect, evaluate_app_rule_mute, evaluate_pause_states};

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

// SAFETY: the signature matches `CGDisplayIsAsleep` in `CoreGraphics/CGDisplayConfiguration.h`;
// `boolean_t` is a 32-bit integer.
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// Whether the display sleeps; false for an unknown display.
    safe fn CGDisplayIsAsleep(display: u32) -> i32;
}

/// Whether the display `handle` (a `CGDirectDisplayID`, see `monitor.rs`) sleeps.
pub(crate) fn display_asleep(handle: isize) -> bool {
    u32::try_from(handle).is_ok_and(|id| CGDisplayIsAsleep(id) != 0)
}

/// Signals that apply to every monitor alike.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SystemState {
    pub(crate) session_locked: bool,
    pub(crate) low_power: bool,
    pub(crate) on_battery: bool,
}

/// Signals that belong to one monitor and its wallpaper window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MonitorSignals {
    /// The display sleeps (`CGDisplayIsAsleep`).
    pub(crate) asleep: bool,
    /// No pixel of the wallpaper window is on screen: a fullscreen Space, the screen saver or a
    /// sleeping display (`NSWindow.occlusionState`).
    pub(crate) occluded: bool,
}

/// The reason a sleeping display or a hidden wallpaper pauses, if the settings allow it.
///
/// A sleeping display counts as a locked session, so it follows "pause when locked". A hidden
/// wallpaper follows the covering-window settings, so a user who keeps them off keeps the sound.
fn hidden_reason(signals: MonitorSignals, policy: &PausePolicy) -> Option<PauseReason> {
    if signals.asleep && policy.pause_on_session_lock {
        return Some(PauseReason::SessionLocked);
    }
    if signals.occluded {
        if policy.pause_on_fullscreen {
            return Some(PauseReason::BorderlessFullscreen);
        }
        if policy.pause_on_maximized {
            return Some(PauseReason::MaximizedWindow);
        }
    }
    None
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

/// A normal application window: its owner process and its bounds in global points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppWindow {
    pub(crate) pid: i32,
    pub(crate) bounds: PixelRect,
}

/// The app in front: its process ID and its lowercased bundle ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrontApp {
    pub(crate) pid: i32,
    pub(crate) bundle_id: String,
}

fn front_rule(front: Option<&FrontApp>, policy: &PausePolicy) -> Option<AppRuleBehavior> {
    let id = &front?.bundle_id;
    policy
        .app_rules
        .iter()
        .find(|r| r.exe_name.eq_ignore_ascii_case(id))
        .map(|r| r.behavior)
}

fn rule_signals(front: Option<&FrontApp>, system: SystemState) -> PauseSignals {
    PauseSignals {
        session_locked: system.session_locked,
        battery_saver_active: system.low_power,
        // Windows 11's Energy Saver; Low Power Mode is `battery_saver_active` on macOS.
        energy_saver_active: false,
        on_battery_power: system.on_battery,
        // Only read for Windows' Energy Saver, which is always off here.
        has_battery: false,
        exclusive_fullscreen: false,
        foreground_window: None,
        foreground_exe: front.map(|f| f.bundle_id.clone()),
        maximized_monitors: Vec::new(),
        // Each monitor is decided on its own (`monitor_state`); "Pause while an app is in use"
        // and "Pause all displays together" are not wired on macOS yet.
        fullscreen_monitors: Vec::new(),
        app_focused: false,
    }
}

/// Whether a Mute rule matches the app in front.
pub(crate) fn app_rule_mute(front: Option<&FrontApp>, policy: &PausePolicy) -> bool {
    evaluate_app_rule_mute(&rule_signals(front, SystemState::default()), policy)
}

/// Decides one monitor's state. `monitor` is in points (see [`in_points`]); `windows` are
/// application windows, front to back.
///
/// A Keep Running rule applies only to a monitor whose work area a window of the front app
/// covers; any other monitor is decided as if no rule matched. `own` adds the display's sleep and
/// the wallpaper window's visibility, which pause only a monitor that would otherwise run.
pub(crate) fn monitor_state(
    monitor: &MonitorInfo,
    safe_top: i32,
    windows: &[AppWindow],
    front: Option<&FrontApp>,
    system: SystemState,
    own: MonitorSignals,
    policy: &PausePolicy,
) -> PauseReason {
    let mut area = monitor.clone();
    area.bounds.top += safe_top;
    let tolerance = policy.fullscreen_tolerance_px;
    let covering = |rect: PixelRect| {
        windows
            .iter()
            .find(move |w| rect.is_covered_by(w.bounds, tolerance))
    };
    let maximized = covering(area.work_area).is_some();
    let keep_running = front_rule(front, policy) == Some(AppRuleBehavior::KeepRunning);
    let front_window = front.and_then(|f| {
        windows
            .iter()
            .find(|w| w.pid == f.pid && area.work_area.is_covered_by(w.bounds, tolerance))
    });
    let mut signals = rule_signals(front, system);
    if keep_running {
        match front_window {
            Some(w) => signals.foreground_window = Some((area.handle, w.bounds)),
            None => signals.foreground_exe = None,
        }
    }
    if signals.foreground_window.is_none() {
        signals.foreground_window = covering(area.bounds).map(|w| (area.handle, w.bounds));
    }
    if maximized {
        signals.maximized_monitors.push(area.handle);
    }
    let reason = evaluate_pause_states(std::slice::from_ref(&area), &signals, policy)
        .first()
        .map_or(PauseReason::Active, |(_, reason)| *reason);
    if reason.is_paused() {
        return reason;
    }
    hidden_reason(own, policy).unwrap_or(reason)
}

/// The app whose window made `monitor` count as covered by `reason`, for the log (#155): the
/// topmost window over its work area (maximised) or over the whole display (fullscreen).
pub(crate) fn covering_pid(
    monitor: &MonitorInfo,
    safe_top: i32,
    windows: &[AppWindow],
    tolerance: i32,
    reason: PauseReason,
) -> Option<i32> {
    let mut area = monitor.clone();
    area.bounds.top += safe_top;
    let rect = match reason {
        PauseReason::MaximizedWindow => area.work_area,
        PauseReason::BorderlessFullscreen | PauseReason::ExclusiveFullscreen => area.bounds,
        _ => return None,
    };
    windows
        .iter()
        .find(|w| rect.is_covered_by(w.bounds, tolerance))
        .map(|w| w.pid)
}

/// The bundle ID of the running app with `pid`, or `None`.
pub(crate) fn bundle_id_of(pid: i32) -> Option<String> {
    // `runningApplicationWithProcessIdentifier:` is gated behind the `libc` feature.
    // SAFETY: the class method takes a `pid_t` (`i32`) and returns a retained app or nil.
    let app: Option<Retained<NSRunningApplication>> = unsafe {
        msg_send![
            NSRunningApplication::class(),
            runningApplicationWithProcessIdentifier: pid
        ]
    };
    Some(app?.bundleIdentifier()?.to_string())
}

/// The log line for a display whose pause reason changed (#155). Names an app by its bundle ID,
/// never a window title.
pub(crate) fn describe_pause(device: &str, reason: PauseReason, app: Option<&str>) -> String {
    match app {
        Some(app) => format!("paused on {device}: {reason:?}, covered by {app}"),
        None if reason.is_paused() => format!("paused on {device}: {reason:?}"),
        None => format!("resumed on {device}"),
    }
}

/// The front app, or `None` when it is this process or has no bundle ID.
pub(crate) fn frontmost_app() -> Option<FrontApp> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    // `processIdentifier` is gated behind the `libc` feature of objc2-app-kit.
    // SAFETY: `processIdentifier` takes no arguments and returns a `pid_t`, which is `i32`.
    let pid: i32 = unsafe { msg_send![&*app, processIdentifier] };
    if u32::try_from(pid).ok() == Some(std::process::id()) {
        return None;
    }
    let bundle_id = app.bundleIdentifier()?.to_string().to_ascii_lowercase();
    Some(FrontApp { pid, bundle_id })
}

fn value(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<f64> {
    dict.get(key)?.downcast_ref::<CFNumber>()?.as_f64()
}

/// The normal application windows on screen, front to back, with bounds in global points.
///
/// Reads only owner, layer, alpha and bounds, which need no Screen Recording permission.
pub(crate) fn application_windows() -> Vec<AppWindow> {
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
            Some(AppWindow {
                pid: pid as i32,
                bounds: PixelRect::new(
                    left,
                    top,
                    left + value(bounds, &width)?.round() as i32,
                    top + value(bounds, &height)?.round() as i32,
                ),
            })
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
    use crate::AppPauseRule;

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
        let windows = [AppWindow {
            pid: 1,
            bounds: window,
        }];
        monitor_state(
            &in_points(monitor),
            safe_top,
            &windows,
            None,
            SystemState::default(),
            MonitorSignals::default(),
            &policy,
        )
    }

    /// A 1x display to the right of [`laptop`], with the menu bar at the top.
    fn external() -> MonitorInfo {
        MonitorInfo {
            device_name: "2".into(),
            handle: 2,
            bounds: PixelRect::new(1512, 0, 3432, 1080),
            work_area: PixelRect::new(1512, 25, 3432, 1080),
            dpi_x: 96,
            dpi_y: 96,
            is_primary: false,
        }
    }

    const SAFARI: i32 = 10;
    const OTHER: i32 = 20;

    fn front(pid: i32, bundle_id: &str) -> FrontApp {
        FrontApp {
            pid,
            bundle_id: bundle_id.into(),
        }
    }

    fn with_rules(rules: &[(&str, AppRuleBehavior)]) -> PausePolicy {
        PausePolicy {
            app_rules: rules
                .iter()
                .map(|(id, behavior)| AppPauseRule {
                    exe_name: (*id).into(),
                    behavior: *behavior,
                })
                .collect(),
            ..PausePolicy::default()
        }
    }

    /// Both displays' states, laptop first.
    fn both(
        windows: &[AppWindow],
        front: Option<&FrontApp>,
        policy: &PausePolicy,
    ) -> [PauseReason; 2] {
        let system = SystemState::default();
        let own = MonitorSignals::default();
        [
            monitor_state(
                &in_points(&laptop()),
                38,
                windows,
                front,
                system,
                own,
                policy,
            ),
            monitor_state(
                &in_points(&external()),
                0,
                windows,
                front,
                system,
                own,
                policy,
            ),
        ]
    }

    #[test]
    fn pause_rule_in_front_pauses_every_monitor() {
        let policy = with_rules(&[("com.apple.textedit", AppRuleBehavior::Pause)]);
        let textedit = front(OTHER, "com.apple.textedit");
        assert_eq!(
            both(&[], Some(&textedit), &policy),
            [PauseReason::AppRulePause; 2]
        );
    }

    #[test]
    fn keep_running_keeps_only_the_monitors_its_windows_cover() {
        let policy = with_rules(&[("com.apple.safari", AppRuleBehavior::KeepRunning)]);
        let safari = front(SAFARI, "com.apple.safari");
        let windows = [
            AppWindow {
                pid: SAFARI,
                bounds: PixelRect::new(0, 38, 1512, 982),
            },
            AppWindow {
                pid: OTHER,
                bounds: PixelRect::new(1512, 0, 3432, 1080),
            },
        ];
        assert_eq!(
            both(&windows, Some(&safari), &policy),
            [PauseReason::Active, PauseReason::BorderlessFullscreen]
        );

        let zoomed = [AppWindow {
            pid: SAFARI,
            bounds: PixelRect::new(0, 38, 1512, 906),
        }];
        assert_eq!(
            both(&zoomed, Some(&safari), &policy),
            [PauseReason::Active; 2]
        );
    }

    #[test]
    fn mute_rule_sets_app_rule_mute_and_keeps_rendering() {
        let policy = with_rules(&[("com.apple.music", AppRuleBehavior::Mute)]);
        let music = front(OTHER, "com.apple.music");
        assert!(app_rule_mute(Some(&music), &policy));
        assert_eq!(both(&[], Some(&music), &policy), [PauseReason::Active; 2]);
        assert!(!app_rule_mute(
            Some(&front(SAFARI, "com.apple.safari")),
            &policy
        ));
    }

    #[test]
    fn rules_match_bundle_ids_ignoring_case() {
        let policy = with_rules(&[
            ("COM.APPLE.TEXTEDIT", AppRuleBehavior::Pause),
            ("Com.Apple.Music", AppRuleBehavior::Mute),
        ]);
        let textedit = front(OTHER, "com.apple.textedit");
        assert_eq!(
            both(&[], Some(&textedit), &policy),
            [PauseReason::AppRulePause; 2]
        );
        assert!(app_rule_mute(
            Some(&front(OTHER, "com.apple.music")),
            &policy
        ));
    }

    #[test]
    fn no_front_app_changes_nothing() {
        let policy = with_rules(&[
            ("com.apple.textedit", AppRuleBehavior::Pause),
            ("com.apple.safari", AppRuleBehavior::KeepRunning),
            ("com.apple.music", AppRuleBehavior::Mute),
        ]);
        let windows = [AppWindow {
            pid: SAFARI,
            bounds: PixelRect::new(1512, 0, 3432, 1080),
        }];
        let expected = both(&windows, None, &PausePolicy::default());
        assert_eq!(
            expected,
            [PauseReason::Active, PauseReason::BorderlessFullscreen]
        );
        assert_eq!(both(&windows, None, &policy), expected);
        assert!(!app_rule_mute(None, &policy));
    }

    #[test]
    fn front_app_without_a_rule_changes_nothing() {
        let policy = with_rules(&[("com.apple.safari", AppRuleBehavior::KeepRunning)]);
        let windows = [AppWindow {
            pid: OTHER,
            bounds: PixelRect::new(1512, 0, 3432, 1080),
        }];
        let finder = front(OTHER, "com.apple.finder");
        assert_eq!(
            both(&windows, Some(&finder), &policy),
            both(&windows, None, &PausePolicy::default())
        );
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
        let reason = |system| {
            let own = MonitorSignals::default();
            monitor_state(&in_points(&laptop()), 38, &[], None, system, own, &policy)
        };
        assert_eq!(reason(locked), PauseReason::SessionLocked);
        assert_eq!(reason(battery), PauseReason::OnBattery);
        assert_eq!(reason(SystemState::default()), PauseReason::Active);
    }

    fn hidden(own: MonitorSignals, policy: &PausePolicy) -> PauseReason {
        let system = SystemState::default();
        monitor_state(&in_points(&laptop()), 38, &[], None, system, own, policy)
    }

    const ASLEEP: MonitorSignals = MonitorSignals {
        asleep: true,
        occluded: true,
    };
    const OCCLUDED: MonitorSignals = MonitorSignals {
        asleep: false,
        occluded: true,
    };

    #[test]
    fn a_sleeping_display_pauses_like_a_lock() {
        assert_eq!(
            hidden(ASLEEP, &PausePolicy::default()),
            PauseReason::SessionLocked
        );
    }

    #[test]
    fn a_hidden_wallpaper_pauses_with_the_covering_settings() {
        let policy = PausePolicy::default();
        assert_eq!(hidden(OCCLUDED, &policy), PauseReason::BorderlessFullscreen);
        let maximized_only = PausePolicy {
            pause_on_fullscreen: false,
            ..PausePolicy::default()
        };
        assert_eq!(
            hidden(OCCLUDED, &maximized_only),
            PauseReason::MaximizedWindow
        );
    }

    #[test]
    fn hidden_signals_do_not_pause_with_their_settings_off() {
        let policy = PausePolicy {
            pause_on_fullscreen: false,
            pause_on_maximized: false,
            pause_on_session_lock: false,
            ..PausePolicy::default()
        };
        assert_eq!(hidden(ASLEEP, &policy), PauseReason::Active);
        assert_eq!(hidden(OCCLUDED, &policy), PauseReason::Active);
        assert_eq!(
            hidden(MonitorSignals::default(), &PausePolicy::default()),
            PauseReason::Active
        );
    }

    #[test]
    fn a_system_reason_wins_over_a_hidden_wallpaper() {
        let policy = PausePolicy {
            pause_on_battery: true,
            ..PausePolicy::default()
        };
        let battery = SystemState {
            on_battery: true,
            ..SystemState::default()
        };
        let reason = monitor_state(
            &in_points(&laptop()),
            38,
            &[],
            None,
            battery,
            OCCLUDED,
            &policy,
        );
        assert_eq!(reason, PauseReason::OnBattery);
    }

    #[test]
    fn the_log_names_the_covering_app_by_its_window() {
        let monitor = in_points(&external());
        let windows = [
            AppWindow {
                pid: 7,
                bounds: PixelRect::new(1600, 100, 1700, 200),
            },
            AppWindow {
                pid: 9,
                bounds: monitor.work_area,
            },
        ];
        let pid = |reason| covering_pid(&monitor, 0, &windows, 0, reason);
        assert_eq!(pid(PauseReason::MaximizedWindow), Some(9));
        // The work area leaves out the menu bar, so it does not fill the display.
        assert_eq!(pid(PauseReason::BorderlessFullscreen), None);
        assert_eq!(pid(PauseReason::OnBattery), None);
    }

    #[test]
    fn pause_log_lines() {
        assert_eq!(
            describe_pause("2", PauseReason::MaximizedWindow, Some("com.apple.Safari")),
            "paused on 2: MaximizedWindow, covered by com.apple.Safari"
        );
        assert_eq!(
            describe_pause("1", PauseReason::SessionLocked, None),
            "paused on 1: SessionLocked"
        );
        assert_eq!(
            describe_pause("1", PauseReason::Active, None),
            "resumed on 1"
        );
    }
}
