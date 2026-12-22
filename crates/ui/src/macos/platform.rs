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
const WORDING: [(&str, &str, &str, &str); 15] = [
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
    (
        "music.subtitle",
        "mac.music.subtitle",
        "Native low-power wallpaper reacting to Spotify, Apple Music, or any active Windows media session using local album art — zero network, zero WebView overhead.",
        "Native low-power wallpaper reacting to Music, Spotify or YouTube Music using local album art — zero network, zero WebView overhead.",
    ),
    (
        "music.excludeBrowsersHint",
        "mac.music.excludeBrowsersHint",
        "Skips Brave, Chrome, Edge, and Firefox when set to Any App (prevents YouTube tabs from hijacking the wallpaper).",
        "Skips YouTube Music tabs in Safari, Chrome, Brave and Edge when set to Any App.",
    ),
    (
        "music.vizToggleHint",
        "mac.music.vizToggleHint",
        "When disabled, WASAPI loopback capture and FFT analysis are completely stopped for lowest CPU usage.",
        "When disabled, system audio capture and FFT analysis are completely stopped for lowest CPU usage.",
    ),
    (
        "music.showArtHint",
        "mac.music.showArtHint",
        "Displays SMTC cover art directly from the player (no external cover lookup).",
        "Displays the cover handed out by the Music app. Spotify and browser tabs show a placeholder.",
    ),
    (
        "music.showControlsHint",
        "mac.music.showControlsHint",
        "Shows minimal Prev / Play-Pause / Next buttons directly on your desktop background (clickable when uncovered).",
        "Shows minimal Prev / Play-Pause / Next buttons on your desktop for Music and Spotify (clickable when uncovered).",
    ),
    (
        "music.disclaimer",
        "mac.music.disclaimer",
        "Runs 100% locally via Windows System Media Transport Controls (SMTC) and optional WASAPI loopback. No account sign-in, API keys, or external cover/lyrics lookups are used.",
        "Runs 100% locally through AppleScript and an optional system audio tap. No account sign-in, API keys, or external cover/lyrics lookups are used.",
    ),
    (
        "settings.minimizeTray",
        "mac.settings.closeToMenuBar",
        "Minimize to system tray on close",
        "Keep running in the menu bar on close",
    ),
    (
        "settings.minimizeTrayDesc",
        "mac.settings.closeToMenuBarDesc",
        "Keep your wallpaper running in the background",
        "The wallpaper keeps playing; reopen the window from the menu bar icon. When off, closing the window quits frame-rust.",
    ),
    (
        "ob.closeToTray",
        "mac.settings.closeToMenuBar",
        "Close to system tray",
        "Keep running in the menu bar on close",
    ),
    (
        "workshop.emptyHint",
        "mac.workshop.emptyHint",
        "Select any wallpaper to inspect details and subscribe via your Steam client.",
        "Select any wallpaper to see its details and download it from Steam.",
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
        assert!(out.contains("data-i18n=\"mac.music.disclaimer\""));
        for windows_only in ["WASAPI", "SMTC", "Windows media session"] {
            assert!(!out.contains(windows_only), "{windows_only}");
        }
    }
}
