//! Multi-monitor macOS desktop host.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};

use super::input::{PressState, ShortClicks, WindowCache, cursor_snapshot};
use super::monitor::{Screen, screens};
use super::pause::{
    app_rule_mute, application_windows, frontmost_app, monitor_state, system_state,
};
use super::window::WallpaperWindow;
use crate::{
    DesktopHostConfig, DesktopHostError, HostFrameEvents, MonitorInfo, MonitorTopologyDiff,
    PauseReason, Result,
};

/// How often the pause signals are read.
const PAUSE_INTERVAL: Duration = Duration::from_millis(500);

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
    pause_states: Arc<HashMap<String, PauseReason>>,
    /// Camera housing height per monitor, in points.
    safe_tops: HashMap<String, i32>,
    last_pause_check: Instant,
    /// Whether a Mute rule matched the front app at the last pause check.
    app_rule_mute: bool,
    /// Primary button state, as of the last poll; see `cursor_snapshot`.
    press: Cell<PressState>,
    /// Application windows, cached for the hover check.
    window_cache: WindowCache,
    /// Set while windows created with `start_hidden` have not been revealed.
    hidden: Cell<bool>,
}

impl DesktopHost {
    /// Creates one wallpaper window per display (or only `config.target_monitor`).
    ///
    /// # Errors
    ///
    /// `Unsupported("span mode")`, `NotMainThread`, and `NoMonitorsFound` when no (matching)
    /// display exists.
    pub fn new(config: DesktopHostConfig) -> Result<Self> {
        if config.span_all_monitors {
            return Err(DesktopHostError::Unsupported("span mode"));
        }
        let mtm = MainThreadMarker::new().ok_or(DesktopHostError::NotMainThread)?;
        let app = NSApplication::sharedApplication(mtm);
        // No Dock icon and no menu bar.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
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
        let mut host = Self {
            mtm,
            app,
            config,
            windows,
            retired: Vec::new(),
            pause_states: Arc::default(),
            safe_tops,
            last_pause_check: Instant::now(),
            app_rule_mute: false,
            press: Cell::new(PressState::default()),
            window_cache: WindowCache::default(),
            monitors_cache,
            hidden,
        };
        host.sample_pause_states();
        Ok(host)
    }

    /// Returns the active per-monitor wallpaper windows.
    #[must_use]
    pub fn windows(&self) -> &[WallpaperWindow] {
        &self.windows
    }

    /// Shows windows created with `start_hidden`.
    pub fn reveal_windows(&self) {
        self.hidden.set(false);
        for window in &self.windows {
            window.show();
        }
    }

    /// Pumps AppKit events and reconciles the windows with the attached displays.
    ///
    /// A window whose monitor appears in `topology_diff.removed` stays alive until the next call.
    /// Pause states are re-read every 500 ms, or right away with `check_pause_now`.
    ///
    /// # Errors
    ///
    /// Window creation for a newly connected display can fail.
    pub fn poll_events(&mut self, check_pause_now: bool) -> Result<HostFrameEvents> {
        self.retired.clear();
        autoreleasepool(|_| {
            self.pump();
            let diff = self.reconcile()?;
            if check_pause_now
                || !diff.is_empty()
                || self.last_pause_check.elapsed() >= PAUSE_INTERVAL
            {
                self.sample_pause_states();
            }
            Ok(HostFrameEvents {
                topology_diff: diff,
                pause_states: Arc::clone(&self.pause_states),
                app_rule_mute: self.app_rule_mute,
                cursor: cursor_snapshot(
                    self.mtm,
                    &self.monitors_cache,
                    &self.press,
                    &mut self.window_cache,
                ),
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
    pub fn wait_for_events(&self, timeout: Duration) {
        let start = Instant::now();
        autoreleasepool(|_| {
            let until = NSDate::dateWithTimeIntervalSinceNow(timeout.as_secs_f64());
            NSRunLoop::currentRunLoop().runUntilDate(&until);
        });
        // The run loop returns early when it has no input source.
        std::thread::sleep(timeout.saturating_sub(start.elapsed()));
    }

    fn sample_pause_states(&mut self) {
        let policy = &self.config.pause_policy;
        let (states, mute) = autoreleasepool(|_| {
            let system = system_state();
            let windows = application_windows();
            // Without rules the front app changes nothing, so it is not read.
            let front = if policy.app_rules.is_empty() {
                None
            } else {
                frontmost_app()
            };
            let states = self
                .monitors_cache
                .iter()
                .map(|m| {
                    let safe_top = self.safe_tops.get(&m.device_name).copied().unwrap_or(0);
                    let reason =
                        monitor_state(m, safe_top, &windows, front.as_ref(), system, policy);
                    (m.device_name.clone(), reason)
                })
                .collect();
            (states, app_rule_mute(front.as_ref(), policy))
        });
        self.pause_states = Arc::new(states);
        self.app_rule_mute = mute;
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
        self.monitors_cache = infos;
        Ok(diff)
    }
}

fn target_screens(mtm: MainThreadMarker, target: Option<&str>) -> Vec<Screen> {
    let mut all = screens(mtm);
    if let Some(target) = target {
        all.retain(|s| s.info.device_name == target);
    }
    all
}

fn safe_tops(screens: &[Screen]) -> HashMap<String, i32> {
    screens
        .iter()
        .map(|s| (s.info.device_name.clone(), s.safe_top))
        .collect()
}
