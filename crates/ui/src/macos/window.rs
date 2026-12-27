//! The manager window: a titled `NSWindow` hosting the `wry` web view, with the same API as the
//! Win32 window module.

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSAutoresizingMaskOptions, NSBackingStoreType,
    NSEventMask, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSModalResponseOK,
    NSOpenPanel, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
};
use serde::Serialize;

const MIN_WINDOW_WIDTH: f64 = 960.0;
const MIN_WINDOW_HEIGHT: f64 = 600.0;

/// Set once the loop has waited for events, so `NSApp` exists before another thread posts to it.
static LOOP_STARTED: AtomicBool = AtomicBool::new(false);
/// A wake event is queued and not yet picked up by a wait; later wakes need no second event.
static WAKE_POSTED: AtomicBool = AtomicBool::new(false);
/// The window opened since the last [`take_window_opened`].
static WINDOW_OPENED: AtomicBool = AtomicBool::new(false);

/// Whether the window opened since the last call.
pub(crate) fn take_window_opened() -> bool {
    WINDOW_OPENED.swap(false, Ordering::AcqRel)
}

/// Accent palette applied to the web UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsAccentPalette {
    /// Primary dark-mode accent hex.
    pub base: String,
    /// Hover / pressed accent hex.
    pub hover: String,
    /// Subtle translucent background tint (`rgba(...)`).
    pub subtle: String,
    /// High-contrast foreground text color on filled accent buttons.
    pub text_on_accent: String,
}

/// Lifecycle sync event emitted by [`UiWindow`] for the hosted web view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSyncEvent {
    /// The window is in the Dock or hidden.
    Minimized,
    /// The window is visible and `(width, height)` physical pixels large.
    VisibleSized(u32, u32),
}

/// Set by a second launch of the app (see `instance.rs`).
pub type WakeHandle = Arc<AtomicBool>;

/// Ends the loop's current wait. Callable from any thread.
///
/// Web view messages and background results arrive without an `NSEvent`, so the wait would not
/// end on its own (REPORT PERF-13). This posts an application-defined event, which ends it.
pub(crate) fn wake_main_loop() {
    if !LOOP_STARTED.load(Ordering::Acquire) || WAKE_POSTED.swap(true, Ordering::AcqRel) {
        return;
    }
    autoreleasepool(|_| {
        // SAFETY: `otherEventWithType:...` takes these argument types and returns an
        // autoreleased `NSEvent` (or nil), kept alive by the pool. `NSApp` exists because the
        // loop has started, and `postEvent:atStart:` may be called from any thread (AppKit docs).
        unsafe {
            let event: *mut AnyObject = msg_send![
                class!(NSEvent),
                otherEventWithType: NSEventType::ApplicationDefined,
                location: NSPoint::new(0.0, 0.0),
                modifierFlags: NSEventModifierFlags::empty(),
                timestamp: 0.0_f64,
                windowNumber: 0_isize,
                context: std::ptr::null_mut::<AnyObject>(),
                subtype: 0_i16,
                data1: 0_isize,
                data2: 0_isize
            ];
            if event.is_null() {
                WAKE_POSTED.store(false, Ordering::Release);
                return;
            }
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, postEvent: event, atStart: false];
        }
    });
}

/// The dialog owner; `NSOpenPanel` runs app-modal and needs none.
#[derive(Debug, Clone, Copy)]
pub struct DialogOwner;

fn main_thread() -> Result<MainThreadMarker, String> {
    MainThreadMarker::new().ok_or_else(|| "the UI must run on the main thread".to_string())
}

/// The manager window. Main thread only.
pub struct UiWindow {
    mtm: MainThreadMarker,
    window: Retained<NSWindow>,
    view: Retained<NSView>,
}

impl UiWindow {
    /// Creates, shows and focuses the window, and puts the app in the Dock.
    pub fn new(title: &str, width: i32, height: i32) -> Result<Self, String> {
        let mtm = main_thread()?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.setMainMenu(Some(&main_menu(mtm)));
        let size = NSSize::new(
            f64::from(width).max(MIN_WINDOW_WIDTH),
            f64::from(height).max(MIN_WINDOW_HEIGHT),
        );
        // SAFETY: a plain designated initializer on a freshly allocated window.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), size),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: `Retained` owns the window, so AppKit must not release it again on close.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(&crate::platform::display_name(title)));
        window.setContentMinSize(NSSize::new(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));
        window.center();
        let view = window.contentView().ok_or("window has no content view")?;
        let this = Self { mtm, window, view };
        WINDOW_OPENED.store(true, Ordering::Release);
        this.focus();
        Ok(this)
    }

    /// Makes the web view follow the window, also while AppKit tracks a live resize. The callback
    /// used on Windows is not needed.
    pub fn set_live_resize_handler(&self, _cb: Box<dyn Fn(u32, u32)>) {
        for child in self.view.subviews().iter() {
            child.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
        }
    }

    /// Nothing to clear; see [`Self::set_live_resize_handler`].
    pub fn clear_live_resize_handler(&self) {}

    /// Returns the dialog owner.
    #[must_use]
    pub fn raw_hwnd(&self) -> DialogOwner {
        DialogOwner
    }

    /// Returns the content size in physical pixels.
    #[must_use]
    pub fn client_size(&self) -> (u32, u32) {
        let size = self.view.bounds().size;
        let scale = self.window.backingScaleFactor();
        (
            (size.width * scale).round().max(1.0) as u32,
            (size.height * scale).round().max(1.0) as u32,
        )
    }

    /// Returns `true` while the window is in the Dock.
    #[must_use]
    pub fn is_minimized(&self) -> bool {
        self.window.isMiniaturized()
    }

    /// Restores and brings the window to the front.
    pub fn focus(&self) {
        let app = NSApplication::sharedApplication(self.mtm);
        if self.window.isMiniaturized() {
            self.window.deminiaturize(None);
        }
        #[allow(deprecated, reason = "`activate` does not take focus from another app")]
        app.activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
    }

    /// Dispatches all pending events.
    pub fn pump_messages(&self) {
        pump_thread_messages();
    }

    /// Returns `true` once the window has been closed.
    #[must_use]
    pub fn take_close_requested(&self) -> bool {
        // A closed window is neither visible, nor in the Dock, nor hidden with the whole app.
        !self.window.isVisible()
            && !self.window.isMiniaturized()
            && !NSApplication::sharedApplication(self.mtm).isHidden()
    }

    /// Returns the current visibility and size.
    #[must_use]
    pub fn current_sync_state(&self) -> WindowSyncEvent {
        if self.window.isVisible() {
            let (w, h) = self.client_size();
            WindowSyncEvent::VisibleSized(w, h)
        } else {
            WindowSyncEvent::Minimized
        }
    }
}

impl Drop for UiWindow {
    fn drop(&mut self) {
        self.window.close();
        // Back to a menu-bar-only app.
        NSApplication::sharedApplication(self.mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }
}

impl HasWindowHandle for UiWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = NonNull::from(&*self.view).cast();
        let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(view));
        // SAFETY: `self.view` is retained for as long as the returned handle borrows `self`.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

/// Without a main menu, Cmd+C/V/X/A/Z do nothing in the web view.
fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let item = |menu: &NSMenu, title: &str, action: Sel, key: &str| {
        // SAFETY: every action is a standard responder-chain selector.
        let entry = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        menu.addItem(&entry);
        entry
    };
    let bar = NSMenu::new(mtm);
    let submenu = |title: &str| {
        let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
        menu
    };
    let app = submenu(crate::platform::DISPLAY_NAME);
    item(
        &app,
        &format!("Hide {}", crate::platform::DISPLAY_NAME),
        sel!(hide:),
        "h",
    );
    // Cmd+Q closes the window like the red button; the menu bar icon has Exit.
    item(&app, "Close Window", sel!(performClose:), "q");
    let edit = submenu("Edit");
    item(&edit, "Undo", sel!(undo:), "z");
    item(&edit, "Redo", sel!(redo:), "z")
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    item(&edit, "Cut", sel!(cut:), "x");
    item(&edit, "Copy", sel!(copy:), "c");
    item(&edit, "Paste", sel!(paste:), "v");
    item(&edit, "Select All", sel!(selectAll:), "a");
    let window = submenu("Window");
    item(&window, "Minimize", sel!(performMiniaturize:), "m");
    item(&window, "Close", sel!(performClose:), "w");
    bar
}

/// Waits up to `timeout` for one event, then dispatches everything queued.
fn pump(timeout: Duration) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    LOOP_STARTED.store(true, Ordering::Release);
    // A wake from now on must post a new event to end this wait.
    WAKE_POSTED.store(false, Ordering::Release);
    autoreleasepool(|_| {
        // SAFETY: `NSDefaultRunLoopMode` is an immutable constant exported by Foundation.
        let mode = unsafe { NSDefaultRunLoopMode };
        let mut until = (!timeout.is_zero())
            .then(|| NSDate::dateWithTimeIntervalSinceNow(timeout.as_secs_f64()));
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            until.as_deref(),
            mode,
            true,
        ) {
            app.sendEvent(&event);
            // Only the first wait blocks.
            until = None;
        }
    });
}

/// Dispatches all pending events, with or without a window.
pub fn pump_thread_messages() {
    pump(Duration::ZERO);
}

/// Sleeps until an event arrives or `timeout_ms` elapses. Returns `true` when a second launch
/// asked for the window.
pub fn wait_for_ui_messages_or_event(timeout_ms: u32, wake_event: Option<WakeHandle>) -> bool {
    let activated = |flag: &Option<WakeHandle>| {
        flag.as_ref()
            .is_some_and(|flag| flag.swap(false, Ordering::AcqRel))
    };
    if activated(&wake_event) {
        return true;
    }
    pump(Duration::from_millis(u64::from(timeout_ms)));
    activated(&wake_event)
}

/// Music formats the worker plays (rodio: MP3, Ogg Vorbis, WAV and FLAC), as upstream's filter.
const MUSIC_EXTENSIONS: [&str; 4] = ["mp3", "ogg", "wav", "flac"];

/// `extensions`: the only file name extensions offered, or all files when empty.
fn open_panel(folders: bool, title: &str, extensions: &[&str]) -> Option<PathBuf> {
    let mtm = main_thread().ok()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(folders);
    panel.setCanChooseFiles(!folders);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str(title)));
    if !extensions.is_empty() {
        let types: Vec<_> = extensions.iter().map(|e| NSString::from_str(e)).collect();
        // `allowedContentTypes` needs UTType bindings, a new dependency; extensions still work.
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    panel.URL()?.path().map(|p| PathBuf::from(p.to_string()))
}

/// Asks for a wallpaper file.
#[must_use]
pub fn pick_wallpaper_file_dialog(_owner: Option<DialogOwner>, language: &str) -> Option<PathBuf> {
    open_panel(
        false,
        crate::i18n::tr_or(language, "dialog.pickWallpaper", "Choose a wallpaper file"),
        &[],
    )
}

/// Asks for a music file to play with a wallpaper.
#[must_use]
pub fn pick_music_file_dialog(_owner: Option<DialogOwner>, language: &str) -> Option<PathBuf> {
    open_panel(
        false,
        crate::i18n::tr_or(language, "dialog.musicTitle", "Choose Music"),
        &MUSIC_EXTENSIONS,
    )
}

/// Asks for Wallpaper Engine's `config.json`, which holds its folders and playlists.
#[must_use]
pub fn pick_we_config_dialog(language: &str) -> Option<PathBuf> {
    open_panel(
        false,
        crate::i18n::tr_or(
            language,
            "mac.weImport.pick",
            "Choose Wallpaper Engine's config.json",
        ),
        &["json"],
    )
}

/// Asks for a folder.
#[must_use]
pub fn pick_folder_dialog(_owner: Option<DialogOwner>, title: &str) -> Option<PathBuf> {
    open_panel(true, title, &[])
}

/// The default accent of the web UI.
#[must_use]
pub fn read_windows_accent_palette() -> WindowsAccentPalette {
    WindowsAccentPalette {
        base: "#60cdff".to_string(),
        hover: "#7ad6ff".to_string(),
        subtle: "rgba(96, 205, 255, 0.14)".to_string(),
        text_on_accent: "#081018".to_string(),
    }
}

/// Stand-in for the Windows OLE apartment guard: macOS needs no per-thread setup.
pub struct ComApartmentGuard;

impl ComApartmentGuard {
    /// Nothing to initialize on macOS.
    #[must_use]
    pub fn init_sta() -> Self {
        Self
    }
}

/// Takes the WebView2-only builder options, so the shared builder code compiles on macOS.
pub trait WebViewBuilderCompat: Sized {
    /// No-op: the page draws its own dark theme.
    fn with_theme(self, theme: wry::Theme) -> Self {
        let _ = theme;
        self
    }
    /// No-op: WKWebView serves the custom scheme directly.
    fn with_https_scheme(self, enabled: bool) -> Self {
        let _ = enabled;
        self
    }
    /// No-op: Chromium switches do not apply to WKWebView.
    fn with_additional_browser_args<S: Into<String>>(self, args: S) -> Self {
        drop(args.into());
        self
    }
    /// No-op: WKWebView has no browser accelerator keys to turn off.
    fn with_browser_accelerator_keys(self, enabled: bool) -> Self {
        let _ = enabled;
        self
    }
    /// No-op on macOS.
    fn with_default_context_menus(self, enabled: bool) -> Self {
        let _ = enabled;
        self
    }
}

impl WebViewBuilderCompat for wry::WebViewBuilder<'_> {}

/// The WebView2 memory hint, which WKWebView does not take.
#[derive(Debug, Clone, Copy)]
pub enum MemoryUsageLevel {
    /// Window visible.
    Normal,
    /// Window hidden.
    Low,
}

/// Takes the WebView2 memory hint on macOS.
pub trait WebViewCompat {
    /// No-op: WKWebView manages its own memory.
    fn set_memory_usage_level(&self, level: MemoryUsageLevel) -> wry::Result<()> {
        let _ = level;
        Ok(())
    }
}

impl WebViewCompat for wry::WebView {}
