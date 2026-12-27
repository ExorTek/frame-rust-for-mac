//! A borderless `NSWindow` behind the desktop icons.

use std::fmt;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSColor, NSView,
    NSWindow, NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use raw_window_handle::{
    AppKitWindowHandle, DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle,
    RawWindowHandle, WindowHandle,
};

use super::monitor::Screen;
use crate::{DesktopHostError, MonitorInfo, PixelRect, Result};

/// Per-monitor wallpaper window. Any `wgpu::Surface` made from it must be dropped first.
///
/// `NSWindow` is main-thread only, so this type is neither `Send` nor `Sync`.
pub struct WallpaperWindow {
    window: Retained<NSWindow>,
    view: Retained<NSView>,
    monitor: MonitorInfo,
}

impl fmt::Debug for WallpaperWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WallpaperWindow")
            .field("monitor", &self.monitor)
            .finish_non_exhaustive()
    }
}

impl WallpaperWindow {
    pub(crate) fn new(mtm: MainThreadMarker, screen: &Screen, visible: bool) -> Result<Self> {
        // SAFETY: a plain designated initializer on a freshly allocated window.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                screen.frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: `Retained` owns the window, so AppKit must not release it again on close.
        unsafe { window.setReleasedWhenClosed(false) };
        // The desktop level is above the system wallpaper and below the desktop icons.
        window.setLevel(CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setIgnoresMouseEvents(true);
        window.setHasShadow(false);
        window.setBackgroundColor(Some(&NSColor::blackColor()));
        window.setFrame_display(screen.frame, false);
        let view = window
            .contentView()
            .ok_or(DesktopHostError::InvalidWindowHandle("content view"))?;
        let this = Self {
            window,
            view,
            monitor: screen.info.clone(),
        };
        // A hidden window stays ordered in but transparent, so a renderer can draw its first
        // frame before `show` makes it opaque.
        if !visible {
            this.window.setAlphaValue(0.0);
        }
        this.window.orderFrontRegardless();
        Ok(this)
    }

    /// Moves the window above the desktop icons (`true`) or back below them.
    pub(crate) fn set_above_icons(&self, above: bool) {
        let level = if above {
            CGWindowLevelForKey(CGWindowLevelKey::DesktopIconWindowLevelKey) as isize + 1
        } else {
            CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize
        };
        self.window.setLevel(level);
    }

    /// A display link on this window's display (see [`super::FrameLink`]).
    pub(crate) fn frame_link(&self, fps: u32) -> Option<super::FrameLink> {
        super::FrameLink::new(&self.view, fps)
    }

    /// Whether no pixel of the window is on screen: a fullscreen Space, the screen saver, the
    /// lock screen or a sleeping display. A property read, no window server round trip.
    pub(crate) fn is_occluded(&self) -> bool {
        !self
            .window
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible)
    }

    pub(crate) fn show(&self) {
        self.window.setAlphaValue(1.0);
        self.window.orderFrontRegardless();
    }
}

/// Fades `windows` from transparent to opaque over `seconds`, in one animation group. AppKit runs
/// it on the main run loop, which the host's event wait keeps turning.
pub(crate) fn fade_in(windows: &[WallpaperWindow], seconds: f64) {
    NSAnimationContext::beginGrouping();
    NSAnimationContext::currentContext().setDuration(seconds);
    for window in windows {
        window.window.orderFrontRegardless();
        window.window.animator().setAlphaValue(1.0);
    }
    NSAnimationContext::endGrouping();
}

impl WallpaperWindow {
    /// Moves the window to the display's new frame and stores the new metadata.
    pub(crate) fn update(&mut self, screen: &Screen) {
        self.window.setFrame_display(screen.frame, true);
        self.monitor = screen.info.clone();
    }

    /// Returns the monitor metadata associated with this window.
    #[must_use]
    pub const fn monitor(&self) -> &MonitorInfo {
        &self.monitor
    }

    /// Returns the window's bounds in its own physical pixel space (origin at 0,0).
    #[must_use]
    pub fn local_rect(&self) -> PixelRect {
        let bounds = self.monitor.bounds;
        PixelRect::new(0, 0, bounds.width() as i32, bounds.height() as i32)
    }
}

impl Drop for WallpaperWindow {
    fn drop(&mut self) {
        self.window.close();
    }
}

impl HasWindowHandle for WallpaperWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let view = NonNull::from(&*self.view).cast();
        let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(view));
        // SAFETY: `self.view` is retained for as long as the returned handle borrows `self`.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for WallpaperWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::appkit())
    }
}
