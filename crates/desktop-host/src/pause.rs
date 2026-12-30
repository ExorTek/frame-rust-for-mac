//! Power-efficiency pause/throttle detection: per-monitor fullscreen apps,
//! Windows Battery Saver, and locked desktop sessions.

use crate::monitor::{MonitorInfo, PixelRect};

/// Controls whether a fullscreen window pauses only its own monitor or all monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenPauseScope {
    /// Pause only the monitor covered by the fullscreen app (optimal for multi-monitor).
    PerMonitor,
    /// Pause every monitor whenever any display has a fullscreen app.
    AllMonitors,
}

/// Per-application foreground override behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRuleBehavior {
    /// Pause rendering while this `.exe` is in the foreground.
    Pause,
    /// Keep rendering active even when this `.exe` is maximized or fullscreen.
    KeepRunning,
    /// Keep rendering active but mute wallpaper audio while this `.exe` is focused.
    Mute,
}

/// Per-application foreground rule matched case-insensitively against the `.exe` basename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPauseRule {
    /// Lowercase `.exe` basename (e.g. `"chrome.exe"`, `"obs64.exe"`).
    pub exe_name: String,
    /// Behavior applied when this application is in the foreground.
    pub behavior: AppRuleBehavior,
}

/// Configuration for automatic rendering pause to minimize idle/gaming resource usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PausePolicy {
    /// Pause when a fullscreen app covers the monitor(s).
    pub pause_on_fullscreen: bool,
    /// Pause when any normal application window is maximized on the monitor(s)
    /// (matches Wallpaper Engine's default "Other application maximized: Pause").
    pub pause_on_maximized: bool,
    /// Fullscreen / maximized pause scope.
    pub fullscreen_scope: FullscreenPauseScope,
    /// Pause rendering when Windows Battery Saver is active.
    pub pause_on_battery_saver: bool,
    /// Pause rendering while Windows 11's Energy Saver is on. Off unless asked for: Windows turns
    /// it on by itself on a low battery, and many people leave it on (#244).
    pub pause_on_energy_saver: bool,
    /// Pause rendering whenever running on laptop battery (`ACLineStatus == 0`).
    pub pause_on_battery: bool,
    /// Pause rendering when the user session is locked (`Win+L`).
    pub pause_on_session_lock: bool,
    /// Pause every monitor while an application has the focus, however small its window is.
    pub pause_on_focus: bool,
    /// Silence the wallpaper while any monitor shows a fullscreen window, also when the wallpaper
    /// itself is on another monitor and keeps moving.
    pub mute_on_fullscreen: bool,
    /// The same for a maximized window.
    pub mute_on_maximized: bool,
    /// Pixel tolerance when checking if a borderless window covers a monitor.
    pub fullscreen_tolerance_px: i32,
    /// Optional per-application foreground overrides (`Pause` / `KeepRunning` / `Mute`).
    pub app_rules: Vec<AppPauseRule>,
}

impl Default for PausePolicy {
    fn default() -> Self {
        Self {
            pause_on_fullscreen: true,
            pause_on_maximized: true,
            fullscreen_scope: FullscreenPauseScope::PerMonitor,
            pause_on_battery_saver: true,
            pause_on_energy_saver: false,
            pause_on_battery: false,
            pause_on_session_lock: true,
            pause_on_focus: false,
            mute_on_fullscreen: false,
            mute_on_maximized: false,
            fullscreen_tolerance_px: 2,
            app_rules: Vec::new(),
        }
    }
}

impl PausePolicy {
    /// Disables all automatic pause triggers (useful for diagnostics and benchmarks).
    #[must_use]
    pub const fn disabled() -> Self {
        Self {
            pause_on_fullscreen: false,
            pause_on_maximized: false,
            fullscreen_scope: FullscreenPauseScope::PerMonitor,
            pause_on_battery_saver: false,
            pause_on_energy_saver: false,
            pause_on_battery: false,
            pause_on_session_lock: false,
            pause_on_focus: false,
            mute_on_fullscreen: false,
            mute_on_maximized: false,
            fullscreen_tolerance_px: 2,
            app_rules: Vec::new(),
        }
    }
}

/// Reason a monitor is currently paused (or active).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    /// Not paused; actively rendering.
    Active,
    /// Windows session is locked.
    SessionLocked,
    /// Windows Battery Saver is enabled.
    BatterySaver,
    /// Windows 11 Energy Saver is enabled (#297).
    EnergySaver,
    /// Laptop is running on battery power (`ACLineStatus == 0`).
    OnBattery,
    /// User-defined per-application rule requested pause for the foreground executable.
    AppRulePause,
    /// Exclusive D3D/presentation fullscreen app detected via `SHQueryUserNotificationState`.
    ExclusiveFullscreen,
    /// Foreground window covers this monitor's bounds (borderless fullscreen).
    BorderlessFullscreen,
    /// A visible non-shell window is maximized (`IsZoomed` or covers work area) on this monitor.
    MaximizedWindow,
    /// An application has the focus and the policy pauses for any.
    AppFocused,
}

impl PauseReason {
    /// Returns `true` if rendering should be paused.
    #[must_use]
    pub const fn is_paused(self) -> bool {
        !matches!(self, Self::Active)
    }
}

/// Pure-logic evaluator of pause state given snapshots of system signals.
#[derive(Debug, Clone)]
pub struct PauseSignals {
    /// Whether the Windows session is locked.
    pub session_locked: bool,
    /// Whether Windows Battery Saver is active.
    pub battery_saver_active: bool,
    /// Windows 11's Energy Saver is on (Windows only).
    pub energy_saver_active: bool,
    /// Whether the system is running on laptop battery power (`ACLineStatus == 0`).
    pub on_battery_power: bool,
    /// Whether the system reports having a battery (`BatteryFlag` neither `NoSystemBattery` nor `Unknown`).
    pub has_battery: bool,
    /// Whether Windows reports global exclusive fullscreen (`QUNS_RUNNING_D3D_FULL_SCREEN` etc.).
    pub exclusive_fullscreen: bool,
    /// Optional foreground window `(HMONITOR as isize, window_rect)` if non-shell & uncloaked.
    pub foreground_window: Option<(isize, PixelRect)>,
    /// Lowercase `.exe` basename of the current foreground application window, if known.
    pub foreground_exe: Option<String>,
    /// Monitor handles (`HMONITOR as isize`) that currently host a visible maximized window.
    pub maximized_monitors: Vec<isize>,
    /// Monitors with a visible fullscreen window, whether or not it has the focus. They are in
    /// `maximized_monitors` as well.
    pub fullscreen_monitors: Vec<isize>,
    /// The user works in an application, not on the desktop. Only looked up for
    /// [`PausePolicy::pause_on_focus`].
    pub app_focused: bool,
}

fn match_foreground_rule(signals: &PauseSignals, policy: &PausePolicy) -> Option<AppRuleBehavior> {
    let fg_exe = signals.foreground_exe.as_deref()?;
    policy
        .app_rules
        .iter()
        .find(|r| r.exe_name.eq_ignore_ascii_case(fg_exe))
        .map(|r| r.behavior)
}

/// Returns `true` if a user-defined per-application rule requests muting audio for the current
/// foreground application.
#[must_use]
pub fn evaluate_app_rule_mute(signals: &PauseSignals, policy: &PausePolicy) -> bool {
    matches!(
        match_foreground_rule(signals, policy),
        Some(AppRuleBehavior::Mute)
    )
}

/// Returns `true` if a fullscreen or maximized window on any monitor asks for silence. The one of
/// an application with a `KeepRunning` rule does not count while it has the focus.
#[must_use]
pub fn evaluate_window_mute(signals: &PauseSignals, policy: &PausePolicy) -> bool {
    let keeps_running = matches!(
        match_foreground_rule(signals, policy),
        Some(AppRuleBehavior::KeepRunning)
    );
    let exempt = signals
        .foreground_window
        .filter(|_| keeps_running)
        .map(|(monitor, _)| monitor);
    let any = |monitors: &[isize]| monitors.iter().any(|m| Some(*m) != exempt);
    policy.mute_on_fullscreen
        && (signals.exclusive_fullscreen && !keeps_running || any(&signals.fullscreen_monitors))
        || policy.mute_on_maximized && any(&signals.maximized_monitors)
}

/// Evaluates per-monitor `PauseReason` from collected `PauseSignals` and `PausePolicy`.
#[must_use]
pub fn evaluate_pause_states(
    monitors: &[MonitorInfo],
    signals: &PauseSignals,
    policy: &PausePolicy,
) -> Vec<(String, PauseReason)> {
    evaluate_pause_states_with_fullscreen(monitors, signals, policy, &[])
}

/// The same policy evaluator with extra visible fullscreen monitors reported by Hyprland.
pub(crate) fn evaluate_pause_states_with_fullscreen(
    monitors: &[MonitorInfo],
    signals: &PauseSignals,
    policy: &PausePolicy,
    fullscreen_monitors: &[isize],
) -> Vec<(String, PauseReason)> {
    if policy.pause_on_session_lock && signals.session_locked {
        return monitors
            .iter()
            .map(|m| (m.device_name.clone(), PauseReason::SessionLocked))
            .collect();
    }

    if policy.pause_on_battery_saver && signals.battery_saver_active {
        return monitors
            .iter()
            .map(|m| (m.device_name.clone(), PauseReason::BatterySaver))
            .collect();
    }

    // Windows 11 26xxx can report `ENERGY_SAVER_STATUS != 0` even on a laptop plugged into AC
    // power (`ACLineStatus == 1`), silently freezing wallpapers (#297). Only pause for Energy
    // Saver while running on battery, or on battery-less desktop PCs where the user explicitly
    // opted into `pause_on_energy_saver`.
    if policy.pause_on_energy_saver
        && signals.energy_saver_active
        && (signals.on_battery_power || !signals.has_battery)
    {
        return monitors
            .iter()
            .map(|m| (m.device_name.clone(), PauseReason::EnergySaver))
            .collect();
    }

    if policy.pause_on_battery && signals.on_battery_power {
        return monitors
            .iter()
            .map(|m| (m.device_name.clone(), PauseReason::OnBattery))
            .collect();
    }

    let fg_rule = match_foreground_rule(signals, policy);
    if matches!(fg_rule, Some(AppRuleBehavior::Pause)) {
        return monitors
            .iter()
            .map(|m| (m.device_name.clone(), PauseReason::AppRulePause))
            .collect();
    }
    let keep_running_fg_mon = if matches!(fg_rule, Some(AppRuleBehavior::KeepRunning)) {
        signals.foreground_window.map(|(hmon, _)| hmon)
    } else {
        None
    };

    let paused_by_focus = policy.pause_on_focus
        && signals.app_focused
        && !matches!(fg_rule, Some(AppRuleBehavior::KeepRunning));

    let covers_monitor = |m: &MonitorInfo| {
        fullscreen_monitors.contains(&m.handle)
            || signals.foreground_window.is_some_and(|(fg_mon, fg_rect)| {
                fg_mon == m.handle
                    && m.bounds
                        .is_covered_by(fg_rect, policy.fullscreen_tolerance_px)
            })
    };
    let any_borderless = policy.pause_on_fullscreen
        && (fullscreen_monitors
            .iter()
            .any(|h| Some(*h) != keep_running_fg_mon)
            || (keep_running_fg_mon.is_none() && monitors.iter().any(covers_monitor))
            // A worker knows only its own monitors, but these are of all.
            || (policy.fullscreen_scope == FullscreenPauseScope::AllMonitors
                && signals
                    .fullscreen_monitors
                    .iter()
                    .any(|h| Some(*h) != keep_running_fg_mon)));
    let any_maximized = policy.pause_on_maximized
        && signals
            .maximized_monitors
            .iter()
            .any(|h| Some(*h) != keep_running_fg_mon);

    monitors
        .iter()
        .map(|m| {
            let fg_keep_here = keep_running_fg_mon == Some(m.handle);
            let reason = if fg_keep_here {
                PauseReason::Active
            } else if policy.pause_on_fullscreen
                && signals.exclusive_fullscreen
                && keep_running_fg_mon.is_none()
            {
                match policy.fullscreen_scope {
                    FullscreenPauseScope::AllMonitors => PauseReason::ExclusiveFullscreen,
                    FullscreenPauseScope::PerMonitor => {
                        if let Some((fg_mon, _)) = signals.foreground_window {
                            if fg_mon == m.handle {
                                PauseReason::ExclusiveFullscreen
                            } else {
                                PauseReason::Active
                            }
                        } else {
                            PauseReason::ExclusiveFullscreen
                        }
                    }
                }
            } else if any_borderless {
                match policy.fullscreen_scope {
                    FullscreenPauseScope::AllMonitors => PauseReason::BorderlessFullscreen,
                    FullscreenPauseScope::PerMonitor => {
                        if covers_monitor(m) {
                            PauseReason::BorderlessFullscreen
                        } else if policy.pause_on_maximized
                            && signals.maximized_monitors.contains(&m.handle)
                        {
                            PauseReason::MaximizedWindow
                        } else {
                            PauseReason::Active
                        }
                    }
                }
            } else if any_maximized {
                match policy.fullscreen_scope {
                    FullscreenPauseScope::AllMonitors => PauseReason::MaximizedWindow,
                    FullscreenPauseScope::PerMonitor => {
                        if signals.maximized_monitors.contains(&m.handle) {
                            PauseReason::MaximizedWindow
                        } else {
                            PauseReason::Active
                        }
                    }
                }
            } else {
                PauseReason::Active
            };
            let reason = if reason == PauseReason::Active && paused_by_focus {
                PauseReason::AppFocused
            } else {
                reason
            };
            (m.device_name.clone(), reason)
        })
        .collect()
}

#[cfg(test)]
const fn power_flags_from_status(
    system_status_flag: u8,
    ac_line_status: u8,
    battery_flag: u8,
) -> (bool, bool, bool) {
    // `SystemStatusFlag == 1` = legacy Battery Saver ON;
    // `ACLineStatus == 0` = Offline (on battery);
    // `BatteryFlag`: bit 128 (`0x80`) = no system battery, `255` = unknown.
    let battery_saver = system_status_flag == 1;
    let on_battery = ac_line_status == 0;
    let has_battery = battery_flag != 255 && (battery_flag & 128) == 0;
    (battery_saver, on_battery, has_battery)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, handle: isize, rect: PixelRect) -> MonitorInfo {
        MonitorInfo {
            device_name: name.to_string(),
            handle,
            bounds: rect,
            work_area: rect,
            dpi_x: 96,
            dpi_y: 96,
            is_primary: handle == 1,
        }
    }

    #[test]
    fn per_monitor_borderless_pauses_only_covered_display() {
        let monitors = vec![
            mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080)),
            mon("DISPLAY2", 2, PixelRect::new(1920, 0, 3840, 1080)),
        ];
        let signals = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(0, 0, 1920, 1080))),
            foreground_exe: None,
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        let states = evaluate_pause_states(&monitors, &signals, &PausePolicy::default());
        assert_eq!(states[0].1, PauseReason::BorderlessFullscreen);
        assert_eq!(states[1].1, PauseReason::Active);
    }

    #[test]
    fn per_monitor_maximized_window_pauses_only_that_monitor() {
        let monitors = vec![
            mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080)),
            mon("DISPLAY2", 2, PixelRect::new(1920, 0, 3840, 1080)),
        ];
        let signals = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: None,
            foreground_exe: None,
            maximized_monitors: vec![1],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        let states = evaluate_pause_states(&monitors, &signals, &PausePolicy::default());
        assert_eq!(states[0].1, PauseReason::MaximizedWindow);
        assert_eq!(states[1].1, PauseReason::Active);

        let all_policy = PausePolicy {
            fullscreen_scope: FullscreenPauseScope::AllMonitors,
            ..PausePolicy::default()
        };
        let all_states = evaluate_pause_states(&monitors, &signals, &all_policy);
        assert!(
            all_states
                .iter()
                .all(|(_, r)| *r == PauseReason::MaximizedWindow)
        );
    }

    #[test]
    fn a_focused_app_or_another_monitor_pauses_when_asked_for() {
        let monitors = [mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080))];
        let mut signals = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(100, 100, 800, 600))),
            foreground_exe: Some("notepad.exe".to_string()),
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: true,
        };
        let reason =
            |s: &PauseSignals, p: &PausePolicy| evaluate_pause_states(&monitors, s, p)[0].1;
        let on_focus = PausePolicy {
            pause_on_focus: true,
            ..PausePolicy::default()
        };
        assert_eq!(
            reason(&signals, &PausePolicy::default()),
            PauseReason::Active
        );
        assert_eq!(reason(&signals, &on_focus), PauseReason::AppFocused);
        let exempt = PausePolicy {
            app_rules: vec![AppPauseRule {
                exe_name: "notepad.exe".to_string(),
                behavior: AppRuleBehavior::KeepRunning,
            }],
            ..on_focus.clone()
        };
        assert_eq!(reason(&signals, &exempt), PauseReason::Active);
        signals.app_focused = false;
        assert_eq!(reason(&signals, &on_focus), PauseReason::Active);

        // The worker of monitor 1 hears of windows on monitor 2 as well.
        let together = PausePolicy {
            fullscreen_scope: FullscreenPauseScope::AllMonitors,
            ..PausePolicy::default()
        };
        signals.foreground_window = Some((2, PixelRect::new(1920, 0, 3840, 1080)));
        signals.fullscreen_monitors = vec![2];
        signals.maximized_monitors = vec![2];
        assert_eq!(
            reason(&signals, &PausePolicy::default()),
            PauseReason::Active
        );
        assert_eq!(
            reason(&signals, &together),
            PauseReason::BorderlessFullscreen
        );
        signals.fullscreen_monitors.clear();
        assert_eq!(reason(&signals, &together), PauseReason::MaximizedWindow);
    }

    #[test]
    fn a_window_on_any_monitor_silences_the_wallpaper_when_asked_for() {
        let signals = |maximized: &[isize], fullscreen: &[isize]| PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            has_battery: false,
            on_battery_power: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(0, 0, 1920, 1080))),
            foreground_exe: Some("rgb.exe".to_string()),
            maximized_monitors: maximized.to_vec(),
            fullscreen_monitors: fullscreen.to_vec(),
            app_focused: false,
        };
        let film = signals(&[2], &[2]);
        let maximized = signals(&[2], &[]);
        assert!(!evaluate_window_mute(&film, &PausePolicy::default()));

        let on_fullscreen = PausePolicy {
            mute_on_fullscreen: true,
            ..PausePolicy::default()
        };
        assert!(evaluate_window_mute(&film, &on_fullscreen));
        assert!(!evaluate_window_mute(&maximized, &on_fullscreen));
        assert!(!evaluate_window_mute(&signals(&[], &[]), &on_fullscreen));
        let mut game = signals(&[], &[]);
        game.exclusive_fullscreen = true;
        assert!(evaluate_window_mute(&game, &on_fullscreen));

        let on_maximized = PausePolicy {
            mute_on_maximized: true,
            app_rules: vec![AppPauseRule {
                exe_name: "rgb.exe".to_string(),
                behavior: AppRuleBehavior::KeepRunning,
            }],
            ..PausePolicy::default()
        };
        assert!(evaluate_window_mute(&maximized, &on_maximized));
        // The focused `KeepRunning` application is on monitor 1.
        assert!(!evaluate_window_mute(&signals(&[1], &[]), &on_maximized));
        assert!(evaluate_window_mute(&signals(&[1, 2], &[]), &on_maximized));
    }

    #[test]
    fn energy_saver_pauses_only_when_asked_for_and_not_on_plugged_in_laptop() {
        let monitors = [mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080))];
        let asked = PausePolicy {
            pause_on_energy_saver: true,
            ..PausePolicy::default()
        };

        // Desktop PC without a battery (`has_battery = false`): pauses with `EnergySaver` only
        // when the user explicitly opted into `pause_on_energy_saver`.
        let desktop = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: true,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: None,
            foreground_exe: None,
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        assert!(
            evaluate_pause_states(&monitors, &desktop, &PausePolicy::default())
                .iter()
                .all(|(_, r)| *r == PauseReason::Active)
        );
        assert!(
            evaluate_pause_states(&monitors, &desktop, &asked)
                .iter()
                .all(|(_, r)| *r == PauseReason::EnergySaver)
        );

        // Laptop plugged into AC power (`has_battery = true`, `on_battery_power = false`):
        // Windows 11 26xxx can leave `ENERGY_SAVER_STATUS != 0` set while plugged in, so never
        // freeze playback on AC power (#297).
        let laptop_plugged_in = PauseSignals {
            has_battery: true,
            on_battery_power: false,
            ..desktop.clone()
        };
        assert!(
            evaluate_pause_states(&monitors, &laptop_plugged_in, &asked)
                .iter()
                .all(|(_, r)| *r == PauseReason::Active)
        );

        // Laptop running on battery (`has_battery = true`, `on_battery_power = true`): pauses
        // with distinct `PauseReason::EnergySaver`.
        let laptop_on_battery = PauseSignals {
            has_battery: true,
            on_battery_power: true,
            ..desktop
        };
        assert!(
            evaluate_pause_states(&monitors, &laptop_on_battery, &asked)
                .iter()
                .all(|(_, r)| *r == PauseReason::EnergySaver)
        );
    }

    #[test]
    fn power_flags_decode_battery_presence_and_ac_status() {
        // Laptop plugged in (ACLineStatus=1, BatteryFlag=1 high, SystemStatusFlag=0).
        assert_eq!(power_flags_from_status(0, 1, 1), (false, false, true));
        // Laptop on battery with Battery Saver ON.
        assert_eq!(power_flags_from_status(1, 0, 2), (true, true, true));
        // Desktop PC with no system battery (BatteryFlag=128).
        assert_eq!(power_flags_from_status(0, 1, 128), (false, false, false));
        // Unknown battery status (BatteryFlag=255) falls back to no-battery.
        assert_eq!(power_flags_from_status(0, 1, 255), (false, false, false));
    }

    #[test]
    fn battery_saver_on_battery_and_session_lock_pause_all_monitors() {
        let monitors = vec![
            mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080)),
            mon("DISPLAY2", 2, PixelRect::new(1920, 0, 3840, 1080)),
        ];
        let battery = PauseSignals {
            session_locked: false,
            battery_saver_active: true,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: None,
            foreground_exe: None,
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        let states = evaluate_pause_states(&monitors, &battery, &PausePolicy::default());
        assert!(states.iter().all(|(_, r)| *r == PauseReason::BatterySaver));

        let on_batt_signals = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: true,
            has_battery: true,
            exclusive_fullscreen: false,
            foreground_window: None,
            foreground_exe: None,
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        let batt_policy = PausePolicy {
            pause_on_battery: true,
            ..PausePolicy::default()
        };
        let batt_states = evaluate_pause_states(&monitors, &on_batt_signals, &batt_policy);
        assert!(
            batt_states
                .iter()
                .all(|(_, r)| *r == PauseReason::OnBattery)
        );

        let locked = PauseSignals {
            session_locked: true,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: None,
            foreground_exe: None,
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        let states = evaluate_pause_states(&monitors, &locked, &PausePolicy::default());
        assert!(states.iter().all(|(_, r)| *r == PauseReason::SessionLocked));
    }

    #[test]
    fn app_rules_support_pause_keep_running_and_mute() {
        let monitors = vec![mon("DISPLAY1", 1, PixelRect::new(0, 0, 1920, 1080))];
        let policy = PausePolicy {
            app_rules: vec![
                AppPauseRule {
                    exe_name: "obs64.exe".to_string(),
                    behavior: AppRuleBehavior::Pause,
                },
                AppPauseRule {
                    exe_name: "chrome.exe".to_string(),
                    behavior: AppRuleBehavior::KeepRunning,
                },
                AppPauseRule {
                    exe_name: "vlc.exe".to_string(),
                    behavior: AppRuleBehavior::Mute,
                },
            ],
            ..PausePolicy::default()
        };

        let obs = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(100, 100, 800, 600))),
            foreground_exe: Some("obs64.exe".to_string()),
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        assert_eq!(
            evaluate_pause_states(&monitors, &obs, &policy)[0].1,
            PauseReason::AppRulePause
        );
        assert!(!evaluate_app_rule_mute(&obs, &policy));

        let chrome_max = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(0, 0, 1920, 1080))),
            foreground_exe: Some("chrome.exe".to_string()),
            maximized_monitors: vec![1],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        assert_eq!(
            evaluate_pause_states(&monitors, &chrome_max, &policy)[0].1,
            PauseReason::Active
        );

        let vlc = PauseSignals {
            session_locked: false,
            battery_saver_active: false,
            energy_saver_active: false,
            on_battery_power: false,
            has_battery: false,
            exclusive_fullscreen: false,
            foreground_window: Some((1, PixelRect::new(100, 100, 900, 600))),
            foreground_exe: Some("vlc.exe".to_string()),
            maximized_monitors: vec![],
            fullscreen_monitors: vec![],
            app_focused: false,
        };
        assert_eq!(
            evaluate_pause_states(&monitors, &vlc, &policy)[0].1,
            PauseReason::Active
        );
        assert!(evaluate_app_rule_mute(&vlc, &policy));
    }
}
