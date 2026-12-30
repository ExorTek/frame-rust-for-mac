//! Multi-monitor macOS desktop host.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPort, NSRunLoop};

use super::events::{SystemEvents, take_pause_event, take_screens_changed, take_wake};
use super::idle::{COVERED_POLL, cover_wanted, idle_check_needed, input_idle_time};
use super::input::{PressState, ShortClicks, WheelMonitor, WindowCache, cursor_snapshot};
use super::monitor::{Screen, primary_height, screens};
use super::pause::{
    AppWindow, Cover, FrontApp, MonitorSignals, SystemState, app_focused, app_rule_mute,
    application_windows, bundle_id_of, covering_pid, describe_pause, display_asleep, display_cover,
    frontmost_app, in_points, monitor_state, pause_together, system_state, window_mute,
};
use super::window::WallpaperWindow;
use crate::{
    DesktopHostConfig, DesktopHostError, HostFrameEvents, MonitorInfo, MonitorTopologyDiff,
    PauseReason, PixelRect, Result,
};

/// How often the pause signals are read. Covering windows have no notification, so they are
/// polled at this rate; everything else is also read at once on a system event.
const PAUSE_INTERVAL: Duration = Duration::from_millis(500);
/// How often the lock state, the power state and the front app are read without an event, as a
/// safety net for a missed notification.
const SYSTEM_INTERVAL: Duration = Duration::from_secs(5);
/// How often the displays are listed again without a change notification. AppKit does not
/// announce every work area change (for example the Dock), so this stays as a safety net.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(3);

/// Whether the displays are listed again at this poll.
fn reconcile_due(screens_changed: bool, check_now: bool, since_last: Duration) -> bool {
    screens_changed || check_now || since_last >= RECONCILE_INTERVAL
}

/// Whether a signal is read again: at once when `forced`, else after `interval`.
fn sample_due(forced: bool, since_last: Duration, interval: Duration) -> bool {
    forced || since_last >= interval
}

/// Whether the covering windows matter: the covering-window settings, the window sound rules, and
/// "Pause while an app is in use" (a Finder window).
fn needs_windows(policy: &crate::PausePolicy) -> bool {
    policy.pause_on_fullscreen
        || policy.pause_on_maximized
        || policy.mute_on_fullscreen
        || policy.mute_on_maximized
        || policy.pause_on_focus
}

/// Whether the windows over every display matter, not only over this worker's.
fn needs_all_displays(policy: &crate::PausePolicy) -> bool {
    policy.fullscreen_scope == crate::FullscreenPauseScope::AllMonitors
        || policy.mute_on_fullscreen
        || policy.mute_on_maximized
}

/// Whether the front app matters: the app rules and "Pause while an app is in use".
fn needs_front(policy: &crate::PausePolicy) -> bool {
    !policy.app_rules.is_empty() || policy.pause_on_focus
}

/// Every display in points with its camera housing height, also those of other workers.
fn all_displays(mtm: MainThreadMarker) -> Vec<(MonitorInfo, i32)> {
    target_screens(mtm, None)
        .into_iter()
        .map(|s| (in_points(&s.info), s.safe_top))
        .collect()
}

/// Desktop host owning one wallpaper window per display. Main thread only.
#[derive(Debug)]
pub struct DesktopHost {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    config: DesktopHostConfig,
    windows: Vec<WallpaperWindow>,
    /// Windows of removed monitors, kept until the next [`Self::poll_events`] so the caller can
    /// drop its renderer surfaces first.
    retired: Vec<WallpaperWindow>,
    monitors_cache: Vec<MonitorInfo>,
    /// `monitors_cache` in global points with a top-left origin, the space window bounds use.
    monitors_in_points: Vec<MonitorInfo>,
    /// Height of the primary display in points, for the cursor position.
    primary_height: f64,
    /// Display change and pause signal notifications; they end a wait early.
    _system_events: SystemEvents,
    last_reconcile: Instant,
    /// Whether the cursor and the primary button are read (`enable_raw_mouse_input`).
    track_cursor: Cell<bool>,
    /// Whether the pause signals are read; see [`Self::set_pause_sampling`].
    pause_sampling: bool,
    pause_states: Arc<HashMap<String, PauseReason>>,
    /// Camera housing height per monitor, in points.
    safe_tops: HashMap<String, i32>,
    last_pause_check: Instant,
    /// Lock, Low Power and battery as of `last_system_read`.
    system: SystemState,
    /// The front app as of `last_system_read`; read only when [`needs_front`].
    front: Option<FrontApp>,
    /// Every display in points with its camera housing height, read with the topology; see
    /// [`needs_all_displays`].
    all_displays: Vec<(MonitorInfo, i32)>,
    /// Whether a window rule silenced the wallpaper at the last pause check.
    window_mute: bool,
    last_system_read: Instant,
    /// Monitors whose wallpaper window was hidden at the last pause check, for the log.
    occluded: Vec<String>,
    /// Whether a Mute rule matched the front app at the last pause check.
    app_rule_mute: bool,
    /// Primary button state, as of the last poll; see `cursor_snapshot`.
    press: Cell<PressState>,
    /// Application windows, shared by the hover and the pause checks.
    window_cache: WindowCache,
    /// Set while windows created with `start_hidden` have not been revealed.
    hidden: Cell<bool>,
    /// Idle time after which the windows cover the desktop icons; `None` when off (#113).
    icon_cover_after: Option<Duration>,
    /// Whether the windows are above the desktop icons now.
    icons_covered: bool,
    /// Scroll wheel monitor, on while the pointer is over the desktop (#111).
    wheel: RefCell<Option<WheelMonitor>>,
}

impl DesktopHost {
    /// Creates one wallpaper window per display (or only `config.target_monitor`).
    ///
    /// # Errors
    ///
    /// `NotMainThread`, and `NoMonitorsFound` when no (matching) display exists.
    ///
    /// `span_all_monitors` changes nothing here: a window cannot cover several displays while
    /// "Displays have separate Spaces" is on, so span mode keeps one window per display and the
    /// worker shows a slice of one picture in each.
    pub fn new(config: DesktopHostConfig) -> Result<Self> {
        let mtm = MainThreadMarker::new().ok_or(DesktopHostError::NotMainThread)?;
        let app = NSApplication::sharedApplication(mtm);
        // No Dock icon, no menu bar, and never the active app. An accessory worker started by the
        // active manager became the active app itself, so the manager window lost key status
        // after each Apply and the next click only brought it back. The packaged app keeps the
        // worker out of `Contents/MacOS` (ADR 0007): with the manager's bundle identity a
        // prohibited worker's windows stayed off screen.
        app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        app.finishLaunching();

        let screens = target_screens(mtm, config.target_monitor.as_deref());
        if screens.is_empty() {
            return Err(DesktopHostError::NoMonitorsFound);
        }
        let windows = screens
            .iter()
            .map(|s| WallpaperWindow::new(mtm, s, !config.start_hidden))
            .collect::<Result<Vec<_>>>()?;
        let safe_tops = safe_tops(&screens);
        let monitors_cache: Vec<MonitorInfo> = screens.into_iter().map(|s| s.info).collect();
        let hidden = Cell::new(config.start_hidden);
        // An input source that never fires: without one the run loop returns at once, and
        // `wait_for_events` could not be woken early.
        // SAFETY: `NSDefaultRunLoopMode` is an immutable constant exported by Foundation.
        unsafe {
            NSRunLoop::currentRunLoop().addPort_forMode(&NSPort::port(), NSDefaultRunLoopMode)
        };
        let mut host = Self {
            mtm,
            app,
            track_cursor: Cell::new(config.enable_raw_mouse_input),
            config,
            windows,
            monitors_in_points: monitors_cache.iter().map(in_points).collect(),
            primary_height: primary_height(mtm).unwrap_or_default(),
            _system_events: SystemEvents::start(),
            last_reconcile: Instant::now(),
            pause_sampling: true,
            retired: Vec::new(),
            pause_states: Arc::default(),
            safe_tops,
            last_pause_check: Instant::now(),
            system: SystemState::default(),
            front: None,
            all_displays: all_displays(mtm),
            window_mute: false,
            last_system_read: Instant::now(),
            occluded: Vec::new(),
            app_rule_mute: false,
            press: Cell::new(PressState::default()),
            window_cache: WindowCache::default(),
            monitors_cache,
            hidden,
            icon_cover_after: None,
            icons_covered: false,
            wheel: RefCell::new(None),
        };
        host.sample_pause_states(true);
        Ok(host)
    }

    /// Returns the active per-monitor wallpaper windows.
    #[must_use]
    pub fn windows(&self) -> &[WallpaperWindow] {
        &self.windows
    }

    /// Shows windows created with `start_hidden`.
    /// With [`super::set_reveal_fade`] on, the first reveal fades them in.
    pub fn reveal_windows(&self) {
        let was_hidden = self.hidden.replace(false);
        if was_hidden && super::reveal_fade() {
            super::window::fade_in(&self.windows, super::REVEAL_FADE_SECONDS);
            return;
        }
        for window in &self.windows {
            window.show();
        }
    }

    /// A display link at `fps` on the first display's window, which wakes
    /// [`Self::wait_for_events`] on that display's refresh; `None` without windows or before
    /// macOS 14. Made again after a display change: the window it follows may be gone.
    #[must_use]
    pub fn frame_link(&self, fps: u32) -> Option<super::FrameLink> {
        self.windows.first()?.frame_link(fps)
    }

    /// Whether no pixel of the wallpaper on `device_name` is on screen (a sleeping display, the
    /// screen saver, the lock screen, a fullscreen Space), whatever the pause settings say. A
    /// window not yet revealed counts as shown, so its first frame is still drawn.
    #[must_use]
    pub fn is_occluded(&self, device_name: &str) -> bool {
        !self.hidden.get()
            && self
                .windows
                .iter()
                .find(|w| w.monitor().device_name == device_name)
                .is_some_and(WallpaperWindow::is_occluded)
    }

    /// Turns cursor reads on or off after the host is open, for a scene that only knows once it is
    /// loaded whether it follows the cursor (REPORT PERF-03). Off, `cursor` stays `None`.
    pub fn set_track_cursor(&self, enabled: bool) {
        self.track_cursor.set(enabled);
    }

    /// Turns the pause signals on or off; off, `pause_states` stays empty. For wallpapers that
    /// never pause, such as a still image.
    pub fn set_pause_sampling(&mut self, enabled: bool) {
        self.pause_sampling = enabled;
        if !enabled {
            self.pause_states = Arc::default();
            self.app_rule_mute = false;
            self.window_mute = false;
        }
    }

    /// Listens for the scroll wheel while `on`, which the caller sets while the pointer is over
    /// the desktop (#111). Off, what was scrolled and not taken is dropped.
    pub fn capture_wheel(&self, on: bool) {
        let mut wheel = self.wheel.borrow_mut();
        if on && wheel.is_none() {
            *wheel = WheelMonitor::start();
            if wheel.is_none() {
                tracing::debug!("scroll wheel monitor refused");
            }
        } else if !on {
            *wheel = None;
        }
    }

    /// CSS pixels scrolled since the last call, positive towards the end of a page; `0.0` while
    /// the wheel is not captured.
    #[must_use]
    pub fn take_wheel(&self) -> f64 {
        self.wheel.borrow().as_ref().map_or(0.0, WheelMonitor::take)
    }

    /// Covers the desktop icons after `after` without input, until the next input (#113);
    /// `None` turns it off and uncovers them at the next poll.
    pub fn set_icon_cover_after(&mut self, after: Option<Duration>) {
        self.icon_cover_after = after;
    }

    /// Moves the windows above or below the icons when the idle time says so.
    fn update_icon_cover(&mut self) {
        if !idle_check_needed(self.icon_cover_after, self.icons_covered) {
            return;
        }
        let cover = cover_wanted(self.icon_cover_after, input_idle_time());
        if cover != self.icons_covered {
            tracing::debug!(cover, "desktop icons");
            for window in &self.windows {
                window.set_above_icons(cover);
            }
            self.icons_covered = cover;
        }
    }

    /// Pumps AppKit events and reconciles the windows with the attached displays.
    ///
    /// A window whose monitor appears in `topology_diff.removed` stays alive until the next call.
    /// The displays are listed again after a change notification, with `check_pause_now`, or
    /// every 3 s. Pause states are re-read every 500 ms, or right away with `check_pause_now` or
    /// after a system event (see `events.rs`); the lock, power and front app states only then, or
    /// every 5 s.
    /// The cursor is read only with `enable_raw_mouse_input`.
    ///
    /// # Errors
    ///
    /// Window creation for a newly connected display can fail.
    pub fn poll_events(&mut self, check_pause_now: bool) -> Result<HostFrameEvents> {
        self.retired.clear();
        autoreleasepool(|_| {
            self.pump();
            let diff = if reconcile_due(
                take_screens_changed(),
                check_pause_now,
                self.last_reconcile.elapsed(),
            ) {
                self.reconcile()?
            } else {
                MonitorTopologyDiff::default()
            };
            if !diff.added.is_empty() && self.icons_covered {
                for window in &self.windows {
                    window.set_above_icons(true);
                }
            }
            self.update_icon_cover();
            let forced = take_pause_event() || check_pause_now || !diff.is_empty();
            if self.pause_sampling
                && sample_due(forced, self.last_pause_check.elapsed(), PAUSE_INTERVAL)
            {
                self.sample_pause_states(forced);
            }
            let cursor = if self.track_cursor.get() {
                cursor_snapshot(
                    self.primary_height,
                    &self.monitors_cache,
                    &self.monitors_in_points,
                    &self.press,
                    &mut self.window_cache,
                )
            } else {
                None
            };
            Ok(HostFrameEvents {
                topology_diff: diff,
                pause_states: Arc::clone(&self.pause_states),
                app_rule_mute: self.app_rule_mute,
                window_mute: self.window_mute,
                cursor,
                ..HostFrameEvents::default()
            })
        })
    }

    /// Whether the primary button was down at the last poll.
    #[must_use]
    pub fn left_button_down(&self) -> bool {
        self.press.get().press.is_some()
    }

    /// The presses and releases that fell between the last two polls, taken once.
    pub fn take_short_clicks(&self) -> ShortClicks {
        let mut state = self.press.get();
        let clicks = std::mem::take(&mut state.short);
        self.press.set(state);
        clicks
    }

    /// Runs the main run loop for `timeout`, which is what delivers `WKWebView` callbacks.
    /// Returns early after a display change or [`super::wake_main_loop`].
    /// While the icons are covered, the wait is at most `COVERED_POLL`, so they come back right
    /// after the first input.
    pub fn wait_for_events(&self, timeout: Duration) {
        let timeout = if self.icons_covered {
            timeout.min(COVERED_POLL)
        } else {
            timeout
        };
        let deadline = Instant::now() + timeout;
        // SAFETY: `NSDefaultRunLoopMode` is an immutable constant exported by Foundation.
        let mode = unsafe { NSDefaultRunLoopMode };
        loop {
            if take_wake() {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            // Returns after one input source fired, on `CFRunLoopStop`, or at the date.
            let ran = autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(left.as_secs_f64());
                NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &until)
            });
            if !ran {
                // No input source: nothing can end the wait early.
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return;
            }
        }
    }

    /// Re-reads the pause signals; the system ones only when `forced` or after `SYSTEM_INTERVAL`.
    fn sample_pause_states(&mut self, forced: bool) {
        let policy = &self.config.pause_policy;
        autoreleasepool(|_| {
            if sample_due(forced, self.last_system_read.elapsed(), SYSTEM_INTERVAL) {
                self.system = system_state();
                // Without rules or the focus pause the front app changes nothing, so it is not read.
                self.front = if needs_front(policy) {
                    frontmost_app()
                } else {
                    None
                };
                self.last_system_read = Instant::now();
            }
            let windows: &[AppWindow] = if needs_windows(policy) {
                self.window_cache
                    .refresh(Instant::now(), application_windows)
            } else {
                &[]
            };
            self.system.app_focused =
                policy.pause_on_focus && app_focused(self.front.as_ref(), windows);
            let hidden = self.hidden.get();
            let mut occluded = Vec::new();
            let mut states: HashMap<String, PauseReason> = self
                .monitors_in_points
                .iter()
                .map(|m| {
                    let safe_top = self.safe_tops.get(&m.device_name).copied().unwrap_or(0);
                    // A window not yet revealed is transparent and says nothing.
                    let window = self
                        .windows
                        .iter()
                        .find(|w| w.monitor().device_name == m.device_name);
                    let own = MonitorSignals {
                        asleep: display_asleep(m.handle),
                        occluded: !hidden && window.is_some_and(WallpaperWindow::is_occluded),
                    };
                    if own.occluded {
                        occluded.push(m.device_name.clone());
                    }
                    let reason = monitor_state(
                        m,
                        safe_top,
                        windows,
                        self.front.as_ref(),
                        self.system,
                        own,
                        policy,
                    );
                    (m.device_name.clone(), reason)
                })
                .collect();
            let covers: HashMap<String, Cover> = if needs_all_displays(policy) {
                self.all_displays
                    .iter()
                    .map(|(m, safe_top)| {
                        let cover =
                            display_cover(m, *safe_top, windows, self.front.as_ref(), policy);
                        (m.device_name.clone(), cover)
                    })
                    .collect()
            } else {
                HashMap::new()
            };
            pause_together(&mut states, &covers, policy);
            self.window_mute = window_mute(covers.values(), policy);
            // The worker's stderr is its log: say what paused a display (#155).
            for (name, reason) in &states {
                if self.pause_states.get(name) == Some(reason)
                    || (self.pause_states.is_empty() && !reason.is_paused())
                {
                    continue;
                }
                let app = self
                    .monitors_in_points
                    .iter()
                    .find(|m| &m.device_name == name)
                    .and_then(|m| {
                        let safe_top = self.safe_tops.get(name).copied().unwrap_or(0);
                        let tolerance = policy.fullscreen_tolerance_px;
                        covering_pid(m, safe_top, windows, tolerance, *reason)
                    })
                    .and_then(bundle_id_of);
                eprintln!("{}", describe_pause(name, *reason, app.as_deref()));
            }
            if occluded != self.occluded {
                tracing::debug!(?occluded, "wallpaper windows hidden");
                self.occluded = occluded;
            }
            self.pause_states = Arc::new(states);
            self.app_rule_mute = app_rule_mute(self.front.as_ref(), policy);
        });
        self.last_pause_check = Instant::now();
    }

    fn pump(&self) {
        // SAFETY: `NSDefaultRunLoopMode` is an immutable constant exported by Foundation.
        let mode = unsafe { NSDefaultRunLoopMode };
        // A `None` expiration date returns immediately once the queue is empty.
        while let Some(event) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            None,
            mode,
            true,
        ) {
            self.app.sendEvent(&event);
        }
    }

    fn reconcile(&mut self) -> Result<MonitorTopologyDiff> {
        self.last_reconcile = Instant::now();
        if let Some(height) = primary_height(self.mtm) {
            self.primary_height = height;
        }
        // Read before the early return: another worker's display may come or go.
        self.all_displays = all_displays(self.mtm);
        let current = target_screens(self.mtm, self.config.target_monitor.as_deref());
        let infos: Vec<MonitorInfo> = current.iter().map(|s| s.info.clone()).collect();
        let diff = MonitorTopologyDiff::compute(&self.monitors_cache, &infos);
        if diff.is_empty() {
            return Ok(diff);
        }

        // Create every new window first: on error nothing has been retired or changed.
        let added = current
            .iter()
            .filter(|s| {
                diff.added
                    .iter()
                    .any(|m| m.device_name == s.info.device_name)
            })
            .map(|s| WallpaperWindow::new(self.mtm, s, !self.hidden.get()))
            .collect::<Result<Vec<_>>>()?;

        let (kept, removed) = std::mem::take(&mut self.windows)
            .into_iter()
            .partition(|w| !diff.removed.contains(&w.monitor().device_name));
        self.windows = kept;
        self.retired = removed;

        for window in &mut self.windows {
            if let Some(screen) = current
                .iter()
                .find(|s| s.info.device_name == window.monitor().device_name)
            {
                window.update(screen);
            }
        }
        self.windows.extend(added);
        self.safe_tops = safe_tops(&current);
        self.monitors_in_points = infos.iter().map(in_points).collect();
        self.monitors_cache = infos;
        Ok(diff)
    }
}

/// Splits every display into this many side-by-side fake displays, so that span and clone mode
/// can be tried with one display. For development only.
const SPLIT_ENV: &str = "FRAME_SPAN_SPLIT";

fn target_screens(mtm: MainThreadMarker, target: Option<&str>) -> Vec<Screen> {
    let parts = std::env::var(SPLIT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 8);
    let mut all = split_screens(screens(mtm), parts);
    if let Some(target) = target {
        all.retain(|s| s.info.device_name == target);
    }
    all
}

/// Cuts each screen into `parts` equal columns named `<display>#1..parts` (see [`SPLIT_ENV`]).
fn split_screens(screens: Vec<Screen>, parts: u32) -> Vec<Screen> {
    if parts <= 1 {
        return screens;
    }
    let mut out = Vec::new();
    for screen in screens {
        for k in 0..parts {
            let cut = |r: PixelRect| {
                // The corner is in points and the size in pixels (see `monitor.rs`).
                let scale = f64::from(screen.info.scale_factor()).max(0.01);
                let width = f64::from(r.width()) / f64::from(parts);
                let left = f64::from(r.left) + width / scale * f64::from(k);
                let left = left.round() as i32;
                PixelRect::new(left, r.top, left + width.round() as i32, r.bottom)
            };
            let mut frame = screen.frame;
            frame.size.width /= f64::from(parts);
            frame.origin.x += frame.size.width * f64::from(k);
            let mut info = screen.info.clone();
            info.device_name = format!("{}#{}", screen.info.device_name, k + 1);
            info.bounds = cut(screen.info.bounds);
            info.work_area = cut(screen.info.work_area);
            info.is_primary = screen.info.is_primary && k == 0;
            out.push(Screen {
                info,
                frame,
                safe_top: screen.safe_top,
            });
        }
    }
    out
}

fn safe_tops(screens: &[Screen]) -> HashMap<String, i32> {
    screens
        .iter()
        .map(|s| (s.info.device_name.clone(), s.safe_top))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_display_becomes_side_by_side_columns() {
        use objc2_foundation::{NSPoint, NSSize};
        // A 2x display of 1728x1117 points.
        let bounds = PixelRect::new(0, 0, 3456, 2234);
        let screen = Screen {
            info: MonitorInfo {
                device_name: "1".into(),
                handle: 1,
                bounds,
                work_area: bounds,
                dpi_x: 192,
                dpi_y: 192,
                is_primary: true,
            },
            frame: objc2_foundation::NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(1728.0, 1117.0),
            ),
            safe_top: 0,
        };
        let parts = split_screens(vec![screen], 2);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].info.device_name, "1#1");
        assert_eq!(
            parts[1].info.bounds,
            PixelRect::new(864, 0, 864 + 1728, 2234)
        );
        assert_eq!(parts[1].frame.origin.x, 864.0);
        assert!(parts[0].info.is_primary && !parts[1].info.is_primary);
    }

    #[test]
    fn displays_are_listed_on_a_change_a_check_or_the_safety_interval() {
        let soon = Duration::from_millis(100);
        assert!(!reconcile_due(false, false, soon));
        assert!(reconcile_due(true, false, soon));
        assert!(reconcile_due(false, true, soon));
        assert!(reconcile_due(false, false, RECONCILE_INTERVAL));
    }

    #[test]
    fn signals_are_read_on_an_event_or_after_their_interval() {
        let soon = Duration::from_millis(100);
        assert!(!sample_due(false, soon, PAUSE_INTERVAL));
        assert!(sample_due(true, soon, SYSTEM_INTERVAL));
        assert!(sample_due(false, PAUSE_INTERVAL, PAUSE_INTERVAL));
        assert!(!sample_due(false, PAUSE_INTERVAL, SYSTEM_INTERVAL));
    }

    #[test]
    fn covering_windows_are_read_only_for_their_settings() {
        let mut policy = crate::PausePolicy::default();
        assert!(needs_windows(&policy));
        policy.pause_on_fullscreen = false;
        assert!(needs_windows(&policy));
        policy.pause_on_maximized = false;
        assert!(!needs_windows(&policy));
    }
}
