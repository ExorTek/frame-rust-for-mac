//! macOS adaptations: the embedded web UI (written for Windows) and the main-loop pool.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use wry::http::{Response, StatusCode, header};

/// Hides controls whose feature does not work on macOS yet.
pub(crate) const CSS: &str = include_str!("platform.css");

/// The macOS parts of the manager page, served as `macos.js` after `app.js` (ADR 0009).
pub(crate) const JS: &str = include_str!("platform.js");

/// The macOS parts of the manager page markup, inserted into `index.html` (ADR 0009).
const HTML: &str = include_str!("platform.html");

/// Origin of every UI asset on macOS, with the trailing slash.
const ORIGIN: &str = "frameui://localhost/";

/// Each fragment of [`HTML`] and the `index.html` text it is inserted before. The fragment goes
/// at the start of the line where the anchor starts.
const FRAGMENTS: [(&str, &str); 5] = [
    (
        "workshop-id",
        "<button class=\"filter-toggle-btn is-open\" id=\"btn-ws-filters\"",
    ),
    (
        "steam-bar",
        "<div class=\"ws-guide-banner\" id=\"ws-guide-banner\"",
    ),
    (
        "desktophut",
        "<div class=\"ws-guide-banner\" id=\"ws-guide-banner\"",
    ),
    (
        "steam-card",
        "<div class=\"win-setting-card is-column\">\n              <div class=\"setting-row-top\">\n                <div>\n                  <div class=\"setting-title\" data-i18n=\"settings.weAssetsFolder\">",
    ),
    (
        "steam-qr",
        "<div class=\"modal-backdrop\" id=\"update-modal\"",
    ),
];

const MARKER: &str = "<!-- @insert:";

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
const WORDING: [(&str, &str, &str, &str); 24] = [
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
        "inspector.playHint",
        "mac.inspector.playHint",
        "Ctrl+Alt+R plays it again (Ctrl+Alt+Shift+R if another program uses that).",
        "Ctrl+Option+R plays it again (Ctrl+Option+Shift+R if another app uses that).",
    ),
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
    (
        "settings.syncWindowsWallpaper",
        "mac.settings.syncDesktop",
        "Match Windows desktop wallpaper",
        "Match desktop picture",
    ),
    (
        "settings.syncWindowsWallpaperDesc",
        "mac.settings.syncDesktopDesc",
        "Set the static Windows wallpaper to a still of your live wallpaper (restored when turned off)",
        "Sets the desktop picture to a still of your live wallpaper. Your own picture comes back when you turn this off or quit.",
    ),
    (
        "ob.syncWindowsWallpaper",
        "mac.settings.syncDesktop",
        "Match Windows desktop wallpaper",
        "Match desktop picture",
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
/// alone is about 5,900 lines (REPORT PERF-15). The cache is keyed by the asset's address.
pub(crate) fn adapt_embedded_asset(body: &'static str) -> &'static str {
    type Adapted = HashMap<(usize, usize), &'static str>;
    static CACHE: Mutex<Option<Adapted>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (body.as_ptr() as usize, body.len());
    cache
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_insert_with(|| {
            // Leaked once per embedded asset; the set of assets is fixed at build time.
            adapt_asset(body, ORIGIN).leak()
        })
}

/// The macOS UI assets (`macos.css`, `macos.js`) and, in UI dev mode, the source-tree copy of
/// any asset dev mode knows. `None` leaves `path` to the shared routes in `protocol.rs`, which
/// serve the embedded copies through [`adapt_embedded_asset`].
pub(crate) fn serve_asset(path: &str, language: &str) -> Option<Response<Cow<'static, [u8]>>> {
    let served = match path {
        "" => "index.html",
        // Like the shared routes: only the catalog of the current language is served.
        catalog if catalog.starts_with("i18n/") => {
            let lang = catalog.strip_prefix("i18n/")?.strip_suffix(".json")?;
            if lang != language {
                return None;
            }
            catalog
        }
        other => other,
    };
    let embedded = match served {
        "macos.css" => Some(CSS),
        "macos.js" => Some(JS),
        _ => None,
    };
    // `macos.html` is a source of `index.html`, not a page of its own.
    #[cfg(debug_assertions)]
    if served != "macos.html"
        && let Some(text) = crate::dev_assets::read(served)
    {
        let body = Cow::Owned(adapt_asset(&text, ORIGIN).into_bytes());
        return Some(asset_response(served, body));
    }
    let body = Cow::Borrowed(adapt_embedded_asset(embedded?).as_bytes());
    Some(asset_response(served, body))
}

fn asset_response(served: &str, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    let content_type = match served.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        _ => "application/javascript; charset=utf-8",
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

/// Directory storing on-disk static JPEG grid thumbnails
/// (`~/Library/Application Support/frame-rust/thumbs`).
pub(crate) fn thumbnail_cache_dir() -> PathBuf {
    let base = crate::local_app_data().unwrap_or_else(std::env::temp_dir);
    base.join("frame-rust").join("thumbs")
}

/// The markup of [`HTML`], or its source-tree copy in UI dev mode.
fn fragments_source() -> Cow<'static, str> {
    #[cfg(debug_assertions)]
    if let Some(text) = crate::dev_assets::read("macos.html") {
        return Cow::Owned(text);
    }
    Cow::Borrowed(HTML)
}

/// The fragment `name` of `source`: the lines after its marker, up to the next marker.
fn fragment<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let start = source.find(&format!("{MARKER}{name} -->\n"))?;
    let body = &source[start..];
    let body = &body[body.find('\n')? + 1..];
    Some(body.find(MARKER).map_or(body, |end| &body[..end]))
}

/// Inserts each fragment of `source` at the start of the line where its anchor starts.
fn insert_fragments(mut page: String, source: &str) -> String {
    for (name, anchor) in FRAGMENTS {
        let (Some(at), Some(text)) = (page.find(anchor), fragment(source, name)) else {
            tracing::warn!("macOS UI: cannot insert the `{name}` fragment");
            continue;
        };
        let line = page[..at].rfind('\n').map_or(0, |nl| nl + 1);
        page.insert_str(line, text);
    }
    page
}

fn adapt_page(out: String, origin: &str) -> String {
    if !out.starts_with("<!DOCTYPE") && !out.starts_with("<!doctype") {
        return out;
    }
    let mut out = insert_fragments(out, &fragments_source());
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
        let first = adapt_embedded_asset(PAGE);
        let second = adapt_embedded_asset(PAGE);
        assert_eq!(first.as_ptr(), second.as_ptr());
        assert_eq!(first, adapt_asset(PAGE, "frameui://localhost/"));
    }

    #[test]
    fn the_origin_is_the_ui_origin() {
        assert_eq!(ORIGIN, format!("{}/", crate::protocol::UI_ORIGIN));
    }

    /// The section list of `platform.js`: everything between `MAC_SETTINGS_SECTIONS` and `];`.
    fn settings_sections() -> &'static str {
        let start = JS.find("MAC_SETTINGS_SECTIONS = [").expect("section list");
        let end = JS[start..].find("\n  ];").expect("end of the section list");
        &JS[start..start + end]
    }

    #[test]
    fn the_settings_sidebar_places_every_macos_setting() {
        let page = include_str!("../../assets/index.html");
        let sections = settings_sections();
        for id in sections
            .split('"')
            .filter_map(|part| part.strip_prefix('#'))
        {
            // The page, or a macOS fragment added to it.
            let found = format!("id=\"{id}\"");
            assert_eq!(
                page.matches(&found).count() + HTML.matches(&found).count(),
                1,
                "`#{id}`"
            );
        }
        // Settings left in the hidden Windows panes cannot be reached on macOS.
        assert!(
            sections.contains("\"#set-pause-free-mem\""),
            "the free-memory card has no section"
        );
    }

    #[test]
    fn span_is_offered_on_macos() {
        assert!(!CSS.contains(r#"[data-display-mode="span"]"#));
    }

    #[test]
    fn every_fragment_has_one_anchor_in_the_page() {
        let page = include_str!("../../assets/index.html");
        for (name, anchor) in FRAGMENTS {
            assert_eq!(page.matches(anchor).count(), 1, "anchor of `{name}`");
            let text = fragment(HTML, name).expect(name);
            assert!(text.ends_with("\n\n"), "`{name}` ends with a blank line");
            assert!(
                !page.contains(text.trim()),
                "`{name}` is already in the page"
            );
        }
        assert_eq!(HTML.matches(MARKER).count(), FRAGMENTS.len());
    }

    #[test]
    fn fragments_go_before_their_anchor_line() {
        let page = "<!DOCTYPE html>\n<body>\n  <div class=\"modal-backdrop\" id=\"update-modal\">\n</body>\n";
        let source = "<!-- head -->\n<!-- @insert:steam-qr -->\n  <div id=\"qr\"></div>\n\n";
        assert_eq!(
            insert_fragments(page.to_owned(), source),
            "<!DOCTYPE html>\n<body>\n  <div id=\"qr\"></div>\n\n  <div class=\"modal-backdrop\" id=\"update-modal\">\n</body>\n"
        );
    }

    #[test]
    fn mac_assets_are_served_and_shared_ones_are_left_to_protocol() {
        let css = serve_asset("macos.css", "en").expect("macos.css");
        assert_eq!(
            css.headers()[header::CONTENT_TYPE.as_str()],
            "text/css; charset=utf-8"
        );
        let js = serve_asset("macos.js", "en").expect("macos.js");
        assert_eq!(
            js.headers()[header::CONTENT_TYPE.as_str()],
            "application/javascript; charset=utf-8"
        );
        assert!(serve_asset("macos.html", "en").is_none());
        assert!(serve_asset("i18n/tr.json", "en").is_none());
        // Without dev mode the shared routes serve these.
        if std::env::var_os(crate::dev_assets::ENV_VAR).is_none() {
            for path in ["", "index.html", "app.js", "styles.css", "i18n/tr.json"] {
                assert!(serve_asset(path, "tr").is_none(), "{path}");
            }
        }
    }

    #[test]
    fn the_page_is_rewritten_for_macos() {
        let page = include_str!("../../assets/index.html");
        let out = adapt_asset(page, "frameui://localhost/");
        assert!(!out.contains("https://frameui.localhost/"));
        assert!(out.contains("data-platform=\"macos\""));
        assert!(out.contains("frameui://localhost/macos.css"));
        for id in [
            "ws-id-wrap",
            "steam-job-bar",
            "steam-card",
            "steam-qr-modal",
        ] {
            assert_eq!(out.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
        }
        assert!(out.contains("Frame Rust never sees your password."));
        // After `app.js`, so its hooks and `window.__frameApp` exist.
        let app_js = out.find("<script src=\"app.js\"></script>").unwrap();
        let mac_js = out.find("<script src=\"frameui://localhost/macos.js\"></script>");
        assert!(mac_js.is_some_and(|at| at > app_js));
        assert!(out.contains("data-i18n=\"mac.settings.startAtLogin\""));
        assert!(!out.contains("Start with Windows"));
        assert!(out.contains("data-i18n=\"mac.settings.syncDesktop\""));
        assert!(out.contains("data-i18n=\"mac.settings.syncDesktopDesc\""));
        assert!(!out.contains("Windows desktop wallpaper"));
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
