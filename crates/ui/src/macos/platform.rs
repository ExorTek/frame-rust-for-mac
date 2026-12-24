//! macOS adaptations: the embedded web UI (written for Windows) and the main-loop pool.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

/// Hides controls whose feature does not work on macOS yet.
pub(crate) const CSS: &str = include_str!("platform.css");

/// The macOS parts of the manager page, served as `macos.js` after `app.js` (ADR 0009).
pub(crate) const JS: &str = include_str!("platform.js");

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
const WORDING: [(&str, &str, &str, &str); 20] = [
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
    (
        "settings.pauseBatterySaver",
        "mac.settings.pauseLowPower",
        "Pause on Battery Saver",
        "Pause in Low Power Mode",
    ),
    (
        "ob.pauseBatterySaver",
        "mac.settings.pauseLowPower",
        "Pause on Battery Saver",
        "Pause in Low Power Mode",
    ),
    // The shortcut legend: macOS registers Control-Option.
    ("", "", ">Ctrl + Alt + P<", ">⌃⌥P<"),
    ("", "", ">Ctrl + Alt + M<", ">⌃⌥M<"),
    ("", "", ">Ctrl + Alt + N<", ">⌃⌥N<"),
];

/// The app's name in user-visible text on macOS (`CFBundleDisplayName`).
pub(crate) const DISPLAY_NAME: &str = "Frame Rust";
const PRODUCT_ID: &str = "frame-rust";

/// Replaces the product name `frame-rust` with [`DISPLAY_NAME`] where it stands as a word.
/// Paths, file names and identifiers (`/frame-rust/`, `frame-rust.exe`, `frame-rust-v2`,
/// `io.github.exortek.frame-rust`) are kept.
pub(crate) fn display_name(text: &str) -> String {
    let ident = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '_' | '-' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(PRODUCT_ID) {
        let (head, tail) = rest.split_at(at);
        let after = &tail[PRODUCT_ID.len()..];
        // The character before this match: the end of `head`, or of the text already written.
        let before_ok = head
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back())
            .is_none_or(|c| !ident(c));
        let mut next = after.chars();
        let after_ok = match next.next() {
            None => true,
            // A sentence may end with the name; an extension may not follow it.
            Some('.') => next.next().is_none_or(|c| !c.is_ascii_alphanumeric()),
            Some(c) => !ident(c),
        };
        out.push_str(head);
        out.push_str(if before_ok && after_ok {
            DISPLAY_NAME
        } else {
            PRODUCT_ID
        });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Rewrites one HTML, CSS, JS or JSON asset for macOS.
pub(crate) fn adapt_asset(body: &str, origin: &str) -> String {
    display_name(&adapt_page(
        body.replace("https://frameui.localhost/", origin),
        origin,
    ))
}

/// [`adapt_asset`] of an embedded asset, rewritten once per process and then shared: `app.js`
/// alone is about 5,900 lines (REPORT PERF-15). The cache is keyed by the asset's address, so
/// `origin` must be the same on every call.
pub(crate) fn adapt_embedded_asset(body: &'static str, origin: &str) -> &'static [u8] {
    type Adapted = HashMap<(usize, usize), &'static [u8]>;
    static CACHE: Mutex<Option<Adapted>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (body.as_ptr() as usize, body.len());
    cache
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_insert_with(|| {
            // Leaked once per embedded asset; the set of assets is fixed at build time.
            Box::leak(adapt_asset(body, origin).into_bytes().into_boxed_slice())
        })
}

fn adapt_page(mut out: String, origin: &str) -> String {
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
        .replacen(
            "</body>",
            &format!("  <script src=\"{origin}macos.js\"></script>\n</body>"),
            1,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_embedded_asset_is_adapted_once() {
        static PAGE: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<head></head>https://frameui.localhost/a.js</html>";
        let first = adapt_embedded_asset(PAGE, "frameui://localhost/");
        let second = adapt_embedded_asset(PAGE, "frameui://localhost/");
        assert_eq!(first.as_ptr(), second.as_ptr());
        assert_eq!(first, adapt_asset(PAGE, "frameui://localhost/").as_bytes());
    }

    #[test]
    fn the_page_is_rewritten_for_macos() {
        let page = include_str!("../../assets/index.html");
        let out = adapt_asset(page, "frameui://localhost/");
        assert!(!out.contains("https://frameui.localhost/"));
        assert!(out.contains("data-platform=\"macos\""));
        assert!(out.contains("frameui://localhost/macos.css"));
        // After `app.js`, so its hooks and `window.__frameApp` exist.
        let app_js = out.find("<script src=\"app.js\"></script>").unwrap();
        let mac_js = out.find("<script src=\"frameui://localhost/macos.js\"></script>");
        assert!(mac_js.is_some_and(|at| at > app_js));
        assert!(out.contains("data-i18n=\"mac.settings.startAtLogin\""));
        assert!(!out.contains("Start with Windows"));
        assert!(out.contains("data-i18n=\"mac.music.disclaimer\""));
        for windows_only in ["WASAPI", "SMTC", "Windows media session"] {
            assert!(!out.contains(windows_only), "{windows_only}");
        }
        assert!(out.contains("<title>Frame Rust</title>"));
        assert!(out.contains("closing the window quits Frame Rust."));
        assert!(!out.contains("frame-rust"));
        assert!(out.contains("data-i18n=\"mac.settings.pauseLowPower\">Pause in Low Power Mode<"));
        assert!(!out.contains("Battery Saver"));
        for key in ["⌃⌥P", "⌃⌥M", "⌃⌥N"] {
            assert!(
                out.contains(&format!("<kbd class=\"kbd-badge\">{key}</kbd>")),
                "{key}"
            );
        }
        assert!(!out.contains("Ctrl + Alt"));
    }

    #[test]
    fn display_name_replaces_only_the_word() {
        for (text, want) in [
            ("frame-rust", "Frame Rust"),
            ("Open frame-rust", "Open Frame Rust"),
            ("frame-rust'ı Aç", "Frame Rust'ı Aç"),
            ("quits frame-rust.", "quits Frame Rust."),
            ("frame-rust — {title}", "Frame Rust — {title}"),
            ("frame-rust, yt-dlp içermez.", "Frame Rust, yt-dlp içermez."),
            ("<code>frame-rust</code>", "<code>Frame Rust</code>"),
            ("打开 frame-rust", "打开 Frame Rust"),
            ("frame-rust v{version}", "Frame Rust v{version}"),
            ("`frame-rust v${v}`", "`Frame Rust v${v}`"),
            ("a frame-rust b frame-rust", "a Frame Rust b Frame Rust"),
            (
                "norm.endsWith(\"/frame-rust/music\")",
                "norm.endsWith(\"/frame-rust/music\")",
            ),
            ("frame-rust.exe", "frame-rust.exe"),
            (
                "frame-rust-v2.5.1-win64-setup.msi",
                "frame-rust-v2.5.1-win64-setup.msi",
            ),
            (
                "io.github.exortek.frame-rust",
                "io.github.exortek.frame-rust",
            ),
            ("myframe-rust", "myframe-rust"),
            ("Support\\frame-rust\\logs", "Support\\frame-rust\\logs"),
        ] {
            assert_eq!(display_name(text), want, "{text}");
        }
    }

    #[test]
    fn every_hook_app_js_calls_is_defined() {
        let app = include_str!("../../assets/app.js");
        let hooks = JS
            .split("window.__frameMac = {")
            .nth(1)
            .expect("hook table");
        let mut calls = 0;
        for call in app.split("mac(\"").skip(1) {
            let name = &call[..call.find('"').expect("closing quote")];
            let defined = [format!("\n    {name}("), format!("\n    {name}:")]
                .iter()
                .any(|def| hooks.contains(def.as_str()));
            assert!(defined, "macos.js has no hook `{name}`");
            calls += 1;
        }
        assert!(calls > 0);
    }

    #[test]
    fn scripts_keep_paths() {
        let out = adapt_asset(
            include_str!("../../assets/music.js"),
            "frameui://localhost/",
        );
        assert!(out.contains("\"/frame-rust/music\""));
        let out = adapt_asset(include_str!("../../assets/app.js"), "frameui://localhost/");
        assert!(out.contains("\"Frame Rust v{version} · Up to date\""));
    }
}
