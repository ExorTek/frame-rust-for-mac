//! Menu bar status item with the same API as the Windows tray icon.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSSize, NSString};

use crate::{DesktopHostError, Result, TrayCommand};

/// Menu bar icon size in points.
const ICON_POINTS: f64 = 18.0;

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

/// Menu item tags are indices into this table.
const COMMANDS: [TrayCommand; 7] = [
    TrayCommand::OpenUi,
    TrayCommand::NextWallpaper,
    TrayCommand::TogglePause,
    TrayCommand::ToggleMute,
    TrayCommand::Reload,
    TrayCommand::Exit,
    TrayCommand::NextPlaylist,
];

fn command_for_tag(tag: isize) -> Option<TrayCommand> {
    usize::try_from(tag)
        .ok()
        .and_then(|i| COMMANDS.get(i).copied())
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `TrayTarget` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FrameRustTrayTarget"]
    #[ivars = RefCell<Vec<TrayCommand>>]
    struct TrayTarget;

    impl TrayTarget {
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            if let Some(command) = command_for_tag(sender.tag()) {
                self.ivars().borrow_mut().push(command);
            }
        }
    }
);

impl TrayTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(Vec::new()));
        // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// The status item; dropping it removes the icon from the menu bar. Main thread only.
pub struct SystemTrayIcon {
    mtm: MainThreadMarker,
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
    labels: TrayLabels,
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
        let mut commands = std::mem::take(&mut *self.target.ivars().borrow_mut());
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

    fn rebuild_menu(&self) {
        let menu = NSMenu::new(self.mtm);
        let l = &self.labels;
        let entries = [
            (TrayCommand::OpenUi, &l.open_ui),
            (TrayCommand::NextWallpaper, &l.next_wallpaper),
            (TrayCommand::NextPlaylist, &l.next_playlist),
            (
                TrayCommand::TogglePause,
                if self.paused { &l.resume } else { &l.pause },
            ),
            (
                TrayCommand::ToggleMute,
                if self.muted { &l.unmute } else { &l.mute },
            ),
            (TrayCommand::Reload, &l.reload),
            (TrayCommand::Exit, &l.exit),
        ];
        for (command, title) in entries {
            if command == TrayCommand::NextPlaylist && !self.has_playlists.get() {
                continue;
            }
            if command == TrayCommand::Exit {
                menu.addItem(&NSMenuItem::separatorItem(self.mtm));
            }
            let tag = COMMANDS.iter().position(|c| *c == command).unwrap_or(0);
            // SAFETY: `menuAction:` is implemented by `TrayTarget` and takes the menu item.
            let entry = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    self.mtm.alloc(),
                    &NSString::from_str(title),
                    Some(sel!(menuAction:)),
                    &NSString::from_str(""),
                )
            };
            entry.setTag(tag as isize);
            let target: &AnyObject = &self.target;
            // SAFETY: the target is weak; `self.target` outlives the menu owned by `self.item`.
            unsafe { entry.setTarget(Some(target)) };
            menu.addItem(&entry);
        }
        self.item.setMenu(Some(&menu));
    }
}

impl Drop for SystemTrayIcon {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_tags_round_trip_to_commands() {
        assert_eq!(command_for_tag(0), Some(TrayCommand::OpenUi));
        assert_eq!(command_for_tag(5), Some(TrayCommand::Exit));
        assert_eq!(command_for_tag(6), Some(TrayCommand::NextPlaylist));
        assert_eq!(command_for_tag(7), None);
        assert_eq!(command_for_tag(-1), None);
    }
}
