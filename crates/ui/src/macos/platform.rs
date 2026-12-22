//! macOS adaptations: the embedded web UI (written for Windows) and the main-loop pool.

use std::ffi::c_void;

/// Hides controls whose feature does not work on macOS yet.
pub(crate) const CSS: &str = include_str!("platform.css");

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

/// Drains what AppKit and WebKit autorelease during one turn of the main loop, which has no
/// `NSApplication run` to do it. Keep it in a local: pools must be popped in reverse order.
pub(crate) struct LoopPool(*mut c_void);

impl LoopPool {
    pub(crate) fn new() -> Self {
        // SAFETY: paired with the pop in `Drop` on the same thread (the raw pointer is `!Send`).
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for LoopPool {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from the matching push; Rust owners hold their own retains.
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// Windows wording, its macOS i18n key and English text.
const WORDING: [(&str, &str, &str, &str); 5] = [
    (
        "settings.startWindows",
        "mac.settings.startAtLogin",
        "Start with Windows",
        "Start at login",
    ),
    (
        "settings.startWindowsDesc",
        "mac.settings.startAtLoginDesc",
        "Start minimized to tray at sign-in",
        "Start minimized in the menu bar when you sign in",
    ),
    (
        "ob.startWindows",
        "mac.settings.startAtLogin",
        "Start with Windows",
        "Start at login",
    ),
    (
        "inspector.openFolderTitle",
        "mac.inspector.showInFinder",
        "Open in File Explorer",
        "Show in Finder",
    ),
    ("", "", "(Ctrl+Alt+N)", "(Ctrl+Option+N)"),
];

/// Rewrites one HTML, CSS, JS or JSON asset for macOS.
pub(crate) fn adapt_asset(body: &str, origin: &str) -> String {
    let mut out = body.replace("https://frameui.localhost/", origin);
    if !out.starts_with("<!DOCTYPE") && !out.starts_with("<!doctype") {
        return out;
    }
    for (key, mac_key, english, mac_english) in WORDING {
        if !key.is_empty() {
            out = out.replace(&format!("=\"{key}\""), &format!("=\"{mac_key}\""));
        }
        out = out.replace(english, mac_english);
    }
    out.replacen("<html ", "<html data-platform=\"macos\" ", 1)
        .replacen(
            "</head>",
            &format!("  <link rel=\"stylesheet\" href=\"{origin}macos.css\" />\n</head>"),
            1,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_rewritten_for_macos() {
        let page = include_str!("../../assets/index.html");
        let out = adapt_asset(page, "frameui://localhost/");
        assert!(!out.contains("https://frameui.localhost/"));
        assert!(out.contains("data-platform=\"macos\""));
        assert!(out.contains("frameui://localhost/macos.css"));
        assert!(out.contains("data-i18n=\"mac.settings.startAtLogin\""));
        assert!(!out.contains("Start with Windows"));
    }
}
