//! Multi-monitor macOS desktop host.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::NSDefaultRunLoopMode;

use super::monitor::{Screen, screens};
use super::window::WallpaperWindow;
use crate::{
    DesktopHostConfig, DesktopHostError, HostFrameEvents, MonitorInfo, MonitorTopologyDiff,
    PauseReason, Result,
};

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
        let monitors_cache: Vec<MonitorInfo> = screens.into_iter().map(|s| s.info).collect();
        let hidden = Cell::new(config.start_hidden);
        Ok(Self {
            mtm,
            app,
            config,
            windows,
            retired: Vec::new(),
            pause_states: Arc::new(active_pause_states(&monitors_cache)),
            monitors_cache,
            hidden,
        })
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
    /// Pause states are always `Active`, so `check_pause_now` is ignored.
    ///
    /// # Errors
    ///
    /// Window creation for a newly connected display can fail.
    pub fn poll_events(&mut self, check_pause_now: bool) -> Result<HostFrameEvents> {
        let _ = check_pause_now;
        self.retired.clear();
        autoreleasepool(|_| {
            self.pump();
            let diff = self.reconcile()?;
            Ok(HostFrameEvents {
                topology_diff: diff,
                pause_states: Arc::clone(&self.pause_states),
                ..HostFrameEvents::default()
            })
        })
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
        self.pause_states = Arc::new(active_pause_states(&infos));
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

fn active_pause_states(monitors: &[MonitorInfo]) -> HashMap<String, PauseReason> {
    monitors
        .iter()
        .map(|m| (m.device_name.clone(), PauseReason::Active))
        .collect()
}
