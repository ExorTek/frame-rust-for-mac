//! Menu bar status item: a preview of the wallpaper, a row of playback buttons, playback speed,
//! recent wallpapers, playlists and the app's resource use while the menu is open. Commands
//! reach the app through the same [`TrayCommand`] queue as on Windows.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSAutoresizingMaskOptions, NSButton, NSColor,
    NSControlStateValueOn, NSEventModifierFlags, NSEventTrackingRunLoopMode, NSFont, NSImage,
    NSImageScaling, NSImageView, NSLineBreakMode, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem, NSTextAlignment, NSTextField, NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{NSData, NSObject, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSTimer};

use crate::{DesktopHostError, Result, TrayCommand};

/// Menu bar icon size in points.
const ICON_POINTS: f64 = 18.0;
/// Width of the preview and the button row in points.
const MENU_WIDTH: f64 = 260.0;
/// Inner margin of the custom menu views in points.
const MARGIN: f64 = 14.0;
/// How often the resource line refreshes while the menu is open, in seconds.
const USAGE_INTERVAL: f64 = 1.0;

/// Playback speeds offered in the menu; [`MacTrayCommand::SetSpeed`] indexes this table.
pub const PLAYBACK_SPEEDS: [f32; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// Most recent wallpapers the menu lists; [`MacTrayCommand::OpenRecent`] indexes them.
pub const MAX_RECENTS: usize = 10;

/// User-visible tray menu labels. English defaults match the Windows menu, with the app named
/// by its macOS display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLabels {
    /// Primary menu item reopening the UI window.
    pub open_ui: String,
    /// Pause toggle label when playback is running.
    pub pause: String,
    /// Pause toggle label when playback is paused.
    pub resume: String,
    /// Mute toggle label when audio is unmuted.
    pub mute: String,
    /// Mute toggle label when audio is muted.
    pub unmute: String,
    /// Advance to the next playlist/library wallpaper.
    pub next_wallpaper: String,
    /// Switch to the next playlist; shown only while playlists exist.
    pub next_playlist: String,
    /// Reload the active wallpaper.
    pub reload: String,
    /// Exit the application.
    pub exit: String,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            open_ui: "Open Frame Rust".to_string(),
            pause: "Pause".to_string(),
            resume: "Resume".to_string(),
            mute: "Mute".to_string(),
            unmute: "Unmute".to_string(),
            next_wallpaper: "Next Wallpaper".to_string(),
            next_playlist: "Next Playlist".to_string(),
            reload: "Reload".to_string(),
            exit: "Exit".to_string(),
        }
    }
}

/// Labels only the macOS menu has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacTrayLabels {
    /// Go back to the wallpaper shown before.
    pub previous: String,
    /// Shuffle toggle of the playlists.
    pub shuffle: String,
    /// Playback speed submenu.
    pub speed: String,
    /// Recent wallpapers submenu.
    pub recents: String,
    /// Shown in the recents submenu while it is empty.
    pub no_recents: String,
    /// Playlists submenu.
    pub playlists: String,
    /// The playlist entry that rotates through every wallpaper.
    pub all_wallpapers: String,
    /// Opens the settings page.
    pub settings: String,
    /// Quits the app.
    pub quit: String,
}

impl Default for MacTrayLabels {
    fn default() -> Self {
        Self {
            previous: "Previous Wallpaper".to_string(),
            shuffle: "Shuffle".to_string(),
            speed: "Playback Speed".to_string(),
            recents: "Recent Wallpapers".to_string(),
            no_recents: "No Recent Wallpapers".to_string(),
            playlists: "Playlists".to_string(),
            all_wallpapers: "All Wallpapers".to_string(),
            settings: "Settings…".to_string(),
            quit: "Quit Frame Rust".to_string(),
        }
    }
}

/// What the menu shows besides the playback state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MacMenuState {
    /// Title of the wallpaper on the main display.
    pub title: Option<String>,
    /// Still preview picture of that wallpaper.
    pub preview: Option<PathBuf>,
    /// Its playback speed; `None` when its type has no speed (web pages, apps).
    pub speed: Option<f32>,
    /// Titles of the recent wallpapers, newest first, at most [`MAX_RECENTS`].
    pub recents: Vec<String>,
    /// Names of the playlists that have wallpapers.
    pub playlists: Vec<String>,
    /// The checked playlist entry: 0 for all wallpapers, `i` for `playlists[i - 1]`.
    pub active_playlist: usize,
    /// Whether the playlists shuffle.
    pub shuffle: bool,
}

/// A menu action that exists only on macOS; carried by [`TrayCommand::Mac`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacTrayCommand {
    /// Show the wallpaper shown before the current one.
    Previous,
    /// Turn playlist shuffle on or off.
    ToggleShuffle,
    /// Set the speed of the current wallpaper to `PLAYBACK_SPEEDS[i]`.
    SetSpeed(u8),
    /// Show the recent wallpaper at index `i` of [`MacMenuState::recents`].
    OpenRecent(u8),
    /// Choose a playlist: 0 for all wallpapers, `i` for `playlists[i - 1]`.
    SelectPlaylist(u16),
    /// Open the window on its settings page.
    OpenSettings,
}

/// Base menu item tags are indices into this table.
const COMMANDS: [TrayCommand; 7] = [
    TrayCommand::OpenUi,
    TrayCommand::NextWallpaper,
    TrayCommand::TogglePause,
    TrayCommand::ToggleMute,
    TrayCommand::Reload,
    TrayCommand::Exit,
    TrayCommand::NextPlaylist,
];
const TAG_PREVIOUS: isize = 100;
const TAG_SHUFFLE: isize = 101;
const TAG_SETTINGS: isize = 102;
const TAG_SPEED: isize = 200;
const TAG_RECENT: isize = 300;
const TAG_PLAYLIST: isize = 1000;

/// The menu item tag of `command`.
fn tag_for_command(command: TrayCommand) -> isize {
    match command {
        TrayCommand::Mac(mac) => match mac {
            MacTrayCommand::Previous => TAG_PREVIOUS,
            MacTrayCommand::ToggleShuffle => TAG_SHUFFLE,
            MacTrayCommand::OpenSettings => TAG_SETTINGS,
            MacTrayCommand::SetSpeed(i) => TAG_SPEED + isize::from(i),
            MacTrayCommand::OpenRecent(i) => TAG_RECENT + isize::from(i),
            MacTrayCommand::SelectPlaylist(i) => {
                TAG_PLAYLIST + isize::try_from(i).unwrap_or(isize::MAX - TAG_PLAYLIST)
            }
        },
        base => COMMANDS
            .iter()
            .position(|c| *c == base)
            .and_then(|i| isize::try_from(i).ok())
            .unwrap_or(-1),
    }
}

/// The command of a menu item tag; `None` for a tag no item has.
fn command_for_tag(tag: isize) -> Option<TrayCommand> {
    /// `tag - base` when it is below `count`.
    fn index(tag: isize, base: isize, count: usize) -> Option<usize> {
        usize::try_from(tag - base).ok().filter(|i| *i < count)
    }
    let mac = match tag {
        TAG_PREVIOUS => MacTrayCommand::Previous,
        TAG_SHUFFLE => MacTrayCommand::ToggleShuffle,
        TAG_SETTINGS => MacTrayCommand::OpenSettings,
        TAG_SPEED..TAG_RECENT => MacTrayCommand::SetSpeed(
            u8::try_from(index(tag, TAG_SPEED, PLAYBACK_SPEEDS.len())?).ok()?,
        ),
        TAG_RECENT..TAG_PLAYLIST => {
            MacTrayCommand::OpenRecent(u8::try_from(index(tag, TAG_RECENT, MAX_RECENTS)?).ok()?)
        }
        TAG_PLAYLIST.. => MacTrayCommand::SelectPlaylist(u16::try_from(tag - TAG_PLAYLIST).ok()?),
        _ => {
            return usize::try_from(tag)
                .ok()
                .and_then(|i| COMMANDS.get(i).copied());
        }
    };
    Some(TrayCommand::Mac(mac))
}

/// The resource values source (one per row label); called on the main thread while the menu is
/// open.
type UsageSource = Box<dyn FnMut() -> Vec<String>>;
/// Height of one resource row in points.
const USAGE_ROW: f64 = 18.0;

/// State of [`TrayTarget`].
#[derive(Default)]
struct TargetIvars {
    commands: RefCell<Vec<TrayCommand>>,
    usage_source: RefCell<Option<UsageSource>>,
    /// Row names of the resource rows, such as `CPU`.
    usage_labels: RefCell<Vec<String>>,
    /// The value fields of the resource rows in the open menu.
    usage_values: RefCell<Vec<Retained<NSTextField>>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `TrayTarget` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FrameRustTrayTarget"]
    #[ivars = TargetIvars]
    struct TrayTarget;

    impl TrayTarget {
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            if let Some(command) = command_for_tag(sender.tag()) {
                self.ivars().commands.borrow_mut().push(command);
            }
        }

        /// A button of the playback row: the app loop waits while the menu is open, so the
        /// menu closes to let the command run at once.
        #[unsafe(method(buttonAction:))]
        fn button_action(&self, sender: &NSButton) {
            if let Some(command) = command_for_tag(sender.tag()) {
                self.ivars().commands.borrow_mut().push(command);
            }
            // SAFETY: `menu` returns the item's menu or nil; it is only used on the main thread.
            let menu = sender.enclosingMenuItem().and_then(|item| unsafe { item.menu() });
            if let Some(menu) = menu {
                menu.cancelTracking();
            }
        }
    }

    unsafe impl NSObjectProtocol for TrayTarget {}

    unsafe impl NSMenuDelegate for TrayTarget {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.refresh_usage();
            self.start_usage_timer();
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            if let Some(timer) = self.ivars().timer.take() {
                timer.invalidate();
            }
        }
    }
);

impl TrayTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars::default());
        // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    /// Asks the usage source for the resource values; nothing without a source.
    fn refresh_usage(&self) {
        let values = match self.ivars().usage_source.borrow_mut().as_mut() {
            Some(source) => source(),
            None => return,
        };
        for (field, value) in self.ivars().usage_values.borrow().iter().zip(values) {
            field.setStringValue(&NSString::from_str(&value));
        }
    }

    /// Refreshes the resource line every second while the menu tracks the mouse; the app loop
    /// does not run then.
    fn start_usage_timer(&self) {
        if self.ivars().usage_source.borrow().is_none() {
            return;
        }
        let weak = Weak::from_retained(&self.retain());
        let block: RcBlock<dyn Fn(NonNull<NSTimer>)> = RcBlock::new(move |_timer| {
            if let Some(target) = weak.load() {
                target.refresh_usage();
            }
        });
        // SAFETY: the block takes the timer and outlives it (the timer retains it).
        let timer =
            unsafe { NSTimer::timerWithTimeInterval_repeats_block(USAGE_INTERVAL, true, &block) };
        // SAFETY: `NSEventTrackingRunLoopMode` is an AppKit constant; the main run loop retains
        // the timer until it is invalidated in `menuDidClose:`.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSEventTrackingRunLoopMode) };
        if let Some(old) = self.ivars().timer.replace(Some(timer)) {
            old.invalidate();
        }
    }
}

/// The status item; dropping it removes the icon from the menu bar. Main thread only.
pub struct SystemTrayIcon {
    mtm: MainThreadMarker,
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
    labels: TrayLabels,
    mac_labels: RefCell<MacTrayLabels>,
    state: RefCell<MacMenuState>,
    /// The decoded preview picture and the file it came from.
    preview: RefCell<Option<(PathBuf, Option<Retained<NSImage>>)>>,
    paused: bool,
    muted: bool,
    has_playlists: Cell<bool>,
}

impl SystemTrayIcon {
    /// Adds a status item with the menu used by the manager UI.
    ///
    /// # Errors
    ///
    /// `NotMainThread` off the main thread.
    pub fn new_with_ui_and_icon_and_labels(
        tooltip: &str,
        custom_icon_png: Option<&[u8]>,
        labels: TrayLabels,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().ok_or(DesktopHostError::NotMainThread)?;
        // The status bar needs a launched application, also when no window is ever opened
        // (`--minimized`).
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let this = Self {
            mtm,
            item,
            target: TrayTarget::new(mtm),
            labels,
            mac_labels: RefCell::new(MacTrayLabels::default()),
            state: RefCell::new(MacMenuState::default()),
            preview: RefCell::new(None),
            paused: false,
            muted: false,
            has_playlists: Cell::new(false),
        };
        if let Some(button) = this.item.button(mtm) {
            let image = custom_icon_png
                .and_then(|png| NSImage::initWithData(mtm.alloc(), &NSData::with_bytes(png)));
            match image {
                Some(image) => {
                    image.setSize(NSSize::new(ICON_POINTS, ICON_POINTS));
                    button.setImage(Some(&image));
                }
                None => button.setTitle(&NSString::from_str("F")),
            }
            button.setToolTip(Some(&NSString::from_str(tooltip)));
        }
        this.rebuild_menu();
        Ok(this)
    }

    /// Replaces the menu labels (e.g. after switching UI language).
    pub fn set_labels(&mut self, labels: TrayLabels) {
        self.labels = labels;
        self.rebuild_menu();
    }

    /// Replaces the labels only the macOS menu has.
    pub fn set_mac_labels(&self, labels: MacTrayLabels) {
        if *self.mac_labels.borrow() != labels {
            self.mac_labels.replace(labels);
            self.rebuild_menu();
        }
    }

    /// Replaces the preview, speed, recents and playlists the menu shows.
    pub fn set_mac_state(&self, state: MacMenuState) {
        if *self.state.borrow() != state {
            self.state.replace(state);
            self.rebuild_menu();
        }
    }

    /// Adds one resource row per label (such as `CPU`); `source` gives their values in the same
    /// order. It is called once a second while the menu is open, and never while it is closed.
    pub fn set_usage_source(
        &self,
        labels: Vec<String>,
        source: impl FnMut() -> Vec<String> + 'static,
    ) {
        let ivars = self.target.ivars();
        ivars.usage_labels.replace(labels);
        ivars.usage_source.replace(Some(Box::new(source)));
        self.rebuild_menu();
    }

    /// Whether the menu offers "Next Playlist".
    pub fn set_has_playlists(&self, has_playlists: bool) {
        if self.has_playlists.replace(has_playlists) != has_playlists {
            self.rebuild_menu();
        }
    }

    /// Updates the pause and mute labels and the tooltip.
    pub fn update_status(&mut self, paused: bool, muted: bool, tooltip: &str) {
        if let Some(button) = self.item.button(self.mtm) {
            button.setToolTip(Some(&NSString::from_str(tooltip)));
        }
        if (self.paused, self.muted) != (paused, muted) {
            (self.paused, self.muted) = (paused, muted);
            self.rebuild_menu();
        }
    }

    /// Drains the commands chosen from the menu, or by a click on a banner, since the last call.
    pub fn poll_commands(&mut self) -> Vec<TrayCommand> {
        let mut commands = std::mem::take(&mut *self.target.ivars().commands.borrow_mut());
        if super::notify::take_open_ui_click() {
            commands.push(TrayCommand::OpenUi);
        }
        commands
    }

    /// Shows a Notification Center banner; a click on it opens the manager like
    /// [`TrayCommand::OpenUi`].
    pub fn notify(&self, title: &str, message: &str) {
        super::notify::post(self.mtm, title, message);
    }

    /// A menu item that queues `command`.
    fn action_item(&self, title: &str, command: TrayCommand) -> Retained<NSMenuItem> {
        // SAFETY: `menuAction:` is implemented by `TrayTarget` and takes the menu item.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                self.mtm.alloc(),
                &NSString::from_str(title),
                Some(sel!(menuAction:)),
                &NSString::from_str(""),
            )
        };
        item.setTag(tag_for_command(command));
        let target: &AnyObject = &self.target;
        // SAFETY: the target is weak; `self.target` outlives the menu owned by `self.item`.
        unsafe { item.setTarget(Some(target)) };
        item
    }

    /// A menu item without an action, such as a submenu or a disabled line.
    fn plain_item(&self, title: &str) -> Retained<NSMenuItem> {
        // SAFETY: no action, so no target is needed.
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                self.mtm.alloc(),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        }
    }

    /// A submenu item holding `items`.
    fn submenu_item(&self, title: &str, items: &[Retained<NSMenuItem>]) -> Retained<NSMenuItem> {
        let submenu = NSMenu::new(self.mtm);
        submenu.setAutoenablesItems(false);
        for item in items {
            submenu.addItem(item);
        }
        let item = self.plain_item(title);
        item.setSubmenu(Some(&submenu));
        item
    }

    /// The decoded preview picture, kept while the file stays the same.
    fn preview_image(&self, path: &Path) -> Option<Retained<NSImage>> {
        let mut cache = self.preview.borrow_mut();
        if let Some((cached, image)) = cache.as_ref()
            && cached == path
        {
            return image.clone();
        }
        let image = path.to_str().and_then(|p| {
            NSImage::initWithContentsOfFile(self.mtm.alloc(), &NSString::from_str(p))
        });
        *cache = Some((path.to_path_buf(), image.clone()));
        image
    }

    /// The preview picture above the title of the current wallpaper.
    fn preview_view(&self, title: &str, preview: Option<&Path>) -> Retained<NSView> {
        let mtm = self.mtm;
        let inner = MENU_WIDTH - 2.0 * MARGIN;
        let image = preview.and_then(|p| self.preview_image(p));
        // The picture at its own aspect: as wide as the menu, at most 180 points high.
        let (image_width, image_height) = image.as_ref().map_or((0.0, 0.0), |image| {
            let size = image.size();
            if size.width > 0.0 && size.height > 0.0 {
                let height = (inner * size.height / size.width).min(180.0);
                (height * size.width / size.height, height)
            } else {
                (0.0, 0.0)
            }
        });
        let label_height = 18.0;
        let gap = if image_height > 0.0 { 8.0 } else { 0.0 };
        let height = 6.0 + label_height + gap + image_height + 8.0;
        let view = NSView::initWithFrame(
            mtm.alloc(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(MENU_WIDTH, height)),
        );
        // The menu makes the view as wide as its widest item.
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        label.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        label.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setFrame(NSRect::new(
            NSPoint::new(MARGIN, 6.0),
            NSSize::new(inner, label_height),
        ));
        view.addSubview(&label);
        if let Some(image) = image.filter(|_| image_height > 0.0) {
            let image_view = NSImageView::imageViewWithImage(&image, mtm);
            image_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            image_view.setFrame(NSRect::new(
                NSPoint::new((MENU_WIDTH - image_width) / 2.0, 6.0 + label_height + gap),
                NSSize::new(image_width, image_height),
            ));
            image_view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            );
            image_view.setWantsLayer(true);
            // SAFETY: `layer` returns the view's `CALayer` (set up by `setWantsLayer:`) or nil.
            let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*image_view, layer] };
            if let Some(layer) = layer {
                // SAFETY: `CALayer` has `setCornerRadius:` (CGFloat) and `setMasksToBounds:`.
                unsafe {
                    let _: () = msg_send![&*layer, setCornerRadius: 6.0_f64];
                    let _: () = msg_send![&*layer, setMasksToBounds: true];
                }
            }
            view.addSubview(&image_view);
        }
        view
    }

    /// One row per resource: its name on the left, its value on the right in fixed-width digits,
    /// so a changing value never changes the menu's width.
    fn usage_view(&self) -> Retained<NSView> {
        let mtm = self.mtm;
        let labels = self.target.ivars().usage_labels.borrow();
        let height = USAGE_ROW * labels.len() as f64 + 8.0;
        let view = NSView::initWithFrame(
            mtm.alloc(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(MENU_WIDTH, height)),
        );
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let color = NSColor::secondaryLabelColor();
        let value_width = 120.0;
        let mut values = Vec::with_capacity(labels.len());
        for (row, name) in labels.iter().enumerate() {
            // Rows from the top; the view's origin is its bottom left.
            let y = height - 4.0 - USAGE_ROW * (row as f64 + 1.0);
            let name_field = NSTextField::labelWithString(&NSString::from_str(name), mtm);
            name_field.setFont(Some(&NSFont::menuFontOfSize(0.0)));
            name_field.setTextColor(Some(&color));
            name_field.setFrame(NSRect::new(
                NSPoint::new(MARGIN, y),
                NSSize::new(80.0, USAGE_ROW),
            ));
            view.addSubview(&name_field);

            let value = NSTextField::labelWithString(&NSString::from_str("–"), mtm);
            value.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
                13.0, 0.0,
            )));
            value.setTextColor(Some(&color));
            value.setAlignment(NSTextAlignment::Right);
            value.setFrame(NSRect::new(
                NSPoint::new(MENU_WIDTH - MARGIN - value_width, y),
                NSSize::new(value_width, USAGE_ROW),
            ));
            value.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            view.addSubview(&value);
            values.push(value);
        }
        self.target.ivars().usage_values.replace(values);
        view
    }

    /// The row of playback buttons.
    fn button_row(&self, m: &MacTrayLabels, shuffle: bool) -> Retained<NSView> {
        let mtm = self.mtm;
        let l = &self.labels;
        let buttons: [(&str, &str, TrayCommand, bool); 6] = [
            ("arrow.clockwise", &l.reload, TrayCommand::Reload, false),
            (
                "backward.fill",
                &m.previous,
                TrayCommand::Mac(MacTrayCommand::Previous),
                false,
            ),
            if self.paused {
                ("play.fill", &l.resume, TrayCommand::TogglePause, false)
            } else {
                ("pause.fill", &l.pause, TrayCommand::TogglePause, false)
            },
            (
                "forward.fill",
                &l.next_wallpaper,
                TrayCommand::NextWallpaper,
                false,
            ),
            (
                "shuffle",
                &m.shuffle,
                TrayCommand::Mac(MacTrayCommand::ToggleShuffle),
                shuffle,
            ),
            if self.muted {
                (
                    "speaker.slash.fill",
                    &l.unmute,
                    TrayCommand::ToggleMute,
                    true,
                )
            } else {
                (
                    "speaker.wave.2.fill",
                    &l.mute,
                    TrayCommand::ToggleMute,
                    false,
                )
            },
        ];
        let height = 34.0;
        let view = NSView::initWithFrame(
            mtm.alloc(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(MENU_WIDTH, height)),
        );
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let slot = (MENU_WIDTH - 2.0 * MARGIN) / buttons.len() as f64;
        let target: &AnyObject = &self.target;
        for (i, (symbol, label, command, on)) in buttons.into_iter().enumerate() {
            let label = NSString::from_str(label);
            let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&label),
            ) else {
                continue;
            };
            // SAFETY: `buttonAction:` is implemented by `TrayTarget` and takes the button; the
            // target is weak and outlives the menu.
            let button = unsafe {
                NSButton::buttonWithImage_target_action(
                    &image,
                    Some(target),
                    Some(sel!(buttonAction:)),
                    mtm,
                )
            };
            button.setBordered(false);
            button.setTag(tag_for_command(command));
            button.setToolTip(Some(&label));
            if on {
                button.setContentTintColor(Some(&NSColor::controlAccentColor()));
            }
            button.setFrame(NSRect::new(
                NSPoint::new(MARGIN + slot * i as f64, 3.0),
                NSSize::new(slot, 28.0),
            ));
            // Spread over a wider menu.
            button.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            );
            view.addSubview(&button);
        }
        view
    }

    fn rebuild_menu(&self) {
        let mtm = self.mtm;
        let (m, s) = (self.mac_labels.borrow(), self.state.borrow());
        let (l, m, s) = (&self.labels, &*m, &*s);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setMinimumWidth(MENU_WIDTH);
        let delegate: &ProtocolObject<dyn NSMenuDelegate> = ProtocolObject::from_ref(&*self.target);
        menu.setDelegate(Some(delegate));

        if let Some(title) = &s.title {
            let item = self.plain_item(title);
            item.setView(Some(&self.preview_view(title, s.preview.as_deref())));
            menu.addItem(&item);
        }
        let row = self.plain_item("");
        row.setView(Some(&self.button_row(m, s.shuffle)));
        menu.addItem(&row);
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        menu.addItem(&self.action_item(&l.open_ui, TrayCommand::OpenUi));

        let speeds: Vec<_> = PLAYBACK_SPEEDS
            .iter()
            .enumerate()
            .filter_map(|(i, &speed)| {
                let command = TrayCommand::Mac(MacTrayCommand::SetSpeed(u8::try_from(i).ok()?));
                let item = self.action_item(&format!("{speed}×"), command);
                if s.speed
                    .is_some_and(|current| (current - speed).abs() < 0.01)
                {
                    item.setState(NSControlStateValueOn);
                }
                Some(item)
            })
            .collect();
        let speed = self.submenu_item(&m.speed, &speeds);
        speed.setEnabled(s.speed.is_some());
        menu.addItem(&speed);

        let mut recents: Vec<_> = s
            .recents
            .iter()
            .take(MAX_RECENTS)
            .enumerate()
            .filter_map(|(i, title)| {
                let command = TrayCommand::Mac(MacTrayCommand::OpenRecent(u8::try_from(i).ok()?));
                Some(self.action_item(title, command))
            })
            .collect();
        if recents.is_empty() {
            let empty = self.plain_item(&m.no_recents);
            empty.setEnabled(false);
            recents.push(empty);
        }
        menu.addItem(&self.submenu_item(&m.recents, &recents));

        let names = std::iter::once(m.all_wallpapers.as_str())
            .chain(s.playlists.iter().map(String::as_str));
        let playlists: Vec<_> = names
            .enumerate()
            .filter_map(|(i, name)| {
                let command =
                    TrayCommand::Mac(MacTrayCommand::SelectPlaylist(u16::try_from(i).ok()?));
                let item = self.action_item(name, command);
                if s.active_playlist == i {
                    item.setState(NSControlStateValueOn);
                }
                Some(item)
            })
            .collect();
        let playlist_menu = self.submenu_item(&m.playlists, &playlists);
        if self.has_playlists.get() {
            // Below the list, like the Windows menu's item.
            if let Some(submenu) = playlist_menu.submenu() {
                submenu.addItem(&NSMenuItem::separatorItem(mtm));
                submenu.addItem(&self.action_item(&l.next_playlist, TrayCommand::NextPlaylist));
            }
        }
        menu.addItem(&playlist_menu);

        if self.target.ivars().usage_source.borrow().is_some() {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let usage = self.plain_item("");
            usage.setView(Some(&self.usage_view()));
            menu.addItem(&usage);
        }

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let settings =
            self.action_item(&m.settings, TrayCommand::Mac(MacTrayCommand::OpenSettings));
        settings.setKeyEquivalent(&NSString::from_str(","));
        settings.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        // Always ⌘, (the comma character), not the key at the US comma's place (⌘Ö on Turkish Q).
        settings.setAllowsAutomaticKeyEquivalentLocalization(false);
        menu.addItem(&settings);
        let quit = self.action_item(&m.quit, TrayCommand::Exit);
        quit.setKeyEquivalent(&NSString::from_str("q"));
        quit.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        menu.addItem(&quit);
        self.item.setMenu(Some(&menu));
    }
}

impl Drop for SystemTrayIcon {
    fn drop(&mut self) {
        if let Some(timer) = self.target.ivars().timer.take() {
            timer.invalidate();
        }
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_command() -> Vec<TrayCommand> {
        let mut all = COMMANDS.to_vec();
        all.extend([
            TrayCommand::Mac(MacTrayCommand::Previous),
            TrayCommand::Mac(MacTrayCommand::ToggleShuffle),
            TrayCommand::Mac(MacTrayCommand::OpenSettings),
            TrayCommand::Mac(MacTrayCommand::SelectPlaylist(0)),
            TrayCommand::Mac(MacTrayCommand::SelectPlaylist(u16::MAX)),
        ]);
        for i in 0..PLAYBACK_SPEEDS.len() {
            all.push(TrayCommand::Mac(MacTrayCommand::SetSpeed(i as u8)));
        }
        for i in 0..MAX_RECENTS {
            all.push(TrayCommand::Mac(MacTrayCommand::OpenRecent(i as u8)));
        }
        all
    }

    #[test]
    fn menu_tags_round_trip_to_commands() {
        for command in every_command() {
            let tag = tag_for_command(command);
            assert_eq!(command_for_tag(tag), Some(command), "tag {tag}");
        }
    }

    #[test]
    fn base_tags_keep_their_numbers() {
        assert_eq!(command_for_tag(0), Some(TrayCommand::OpenUi));
        assert_eq!(command_for_tag(5), Some(TrayCommand::Exit));
        assert_eq!(command_for_tag(6), Some(TrayCommand::NextPlaylist));
    }

    #[test]
    fn unused_tags_have_no_command() {
        let speeds = isize::try_from(PLAYBACK_SPEEDS.len()).unwrap();
        let recents = isize::try_from(MAX_RECENTS).unwrap();
        for tag in [
            -1,
            7,
            99,
            103,
            TAG_SPEED + speeds,
            TAG_RECENT + recents,
            999,
        ] {
            assert_eq!(command_for_tag(tag), None, "tag {tag}");
        }
        let past_playlists = TAG_PLAYLIST + isize::try_from(u16::MAX).unwrap() + 1;
        assert_eq!(command_for_tag(past_playlists), None);
    }

    #[test]
    fn every_tag_is_unique() {
        let mut tags: Vec<_> = every_command().into_iter().map(tag_for_command).collect();
        let count = tags.len();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), count);
    }
}
