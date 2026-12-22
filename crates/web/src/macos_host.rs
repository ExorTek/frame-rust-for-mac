//! Per-monitor `WKWebView` wallpaper host, the macOS counterpart of `host.rs`.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use frame_scene::WallpaperProject;
use raw_window_handle::HasWindowHandle;
use serde_json::Value;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::{Request, Response, StatusCode, header};
use wry::{Rect, WebView, WebViewBuilder};

use crate::error::{Result, WebError};
use crate::protocol::{
    WALLPAPER_PROTOCOL_SCHEME, guess_mime_type, percent_decode, resolve_safe_path,
};
use crate::shim::{
    MediaPlaybackState, MediaPropertiesEvent, MediaThumbnailEvent, MediaTimelineEvent,
    build_audio_dispatch_js, build_media_properties_js, build_media_thumbnail_js,
    build_preload_shim_js_with_options, build_resolve_random_file_js, build_set_paused_js,
    project_properties_to_js_map,
};

/// Configuration for creating a [`WebWallpaperView`].
#[derive(Debug, Clone)]
pub struct WebWallpaperConfig {
    /// Root folder of the web wallpaper on disk; nothing outside it is served.
    pub root_dir: PathBuf,
    /// Entry HTML path relative to `root_dir`, with `/` separators.
    pub entry_file: String,
    /// Physical viewport width.
    pub width: u32,
    /// Physical viewport height.
    pub height: u32,
    /// Target FPS reported to the page; also paces `requestAnimationFrame`.
    pub target_fps: u32,
    /// Parsed `project.json` for the initial `applyUserProperties`.
    pub project: Option<WallpaperProject>,
    /// Silence all audio of the page.
    pub muted: bool,
    /// Render resolution scale percentage (`50..=100`).
    pub render_scale_percent: u8,
    /// Ask WebGL for the high-performance GPU.
    pub high_perf_gpu: bool,
}

/// A `WKWebView` filling one wallpaper window. Drop it before the window.
pub struct WebWallpaperView {
    webview: WebView,
    paused: bool,
    muted: bool,
    loaded: bool,
    wants_audio: bool,
    wants_media: bool,
    needs_media_resync: bool,
    ipc_inbox: Arc<Mutex<Vec<String>>>,
}

/// `frame://localhost/<entry>`: how `WKWebView` addresses a custom protocol.
fn entry_url(entry_file: &str) -> String {
    let mut url = format!("{WALLPAPER_PROTOCOL_SCHEME}://localhost/");
    for byte in entry_file
        .trim_start_matches("./")
        .trim_start_matches('/')
        .bytes()
    {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

fn status(code: StatusCode) -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&[][..]));
    *response.status_mut() = code;
    response
}

/// First and last byte asked for by a `Range` header of the forms `a-b`, `a-` and `-n`.
fn parse_range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = length.checked_sub(1)?;
    let (start, end) = match (start.parse::<u64>(), end.parse::<u64>()) {
        (Ok(start), Ok(end)) => (start, end.min(last)),
        (Ok(start), Err(_)) if end.is_empty() => (start, last),
        (Err(_), Ok(suffix)) if start.is_empty() => (length.saturating_sub(suffix), last),
        _ => return None,
    };
    (start <= end).then_some((start, end))
}

/// Largest body of one partial response. The handler runs on the main thread, and media loaders
/// ask for `bytes=0-` of files that can be gigabytes long; they request the rest afterwards.
const MAX_RANGE_BYTES: u64 = 8 * 1024 * 1024;

/// Reads the file, or the requested byte range of it (media seeking needs ranges).
fn read(path: &Path, range: Option<&str>) -> std::io::Result<Response<Cow<'static, [u8]>>> {
    // Checked before opening: opening a named pipe blocks until something writes to it.
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, guess_mime_type(path))
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCEPT_RANGES, "bytes");
    let mut body = Vec::new();
    if let Some((start, end)) = range.and_then(|r| parse_range(r, length)) {
        let end = end.min(start.saturating_add(MAX_RANGE_BYTES - 1));
        file.seek(SeekFrom::Start(start))?;
        file.take(end - start + 1).read_to_end(&mut body)?;
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{length}"),
        );
    } else {
        file.read_to_end(&mut body)?;
    }
    response
        .header(header::CONTENT_LENGTH, body.len())
        .body(Cow::Owned(body))
        .map_err(std::io::Error::other)
}

/// Serves `request` from `root`, which must be canonical. Unlike the plain path check in
/// `serve_local_asset`, this also refuses symlinks that lead outside the folder, and it reads
/// the very path it checked.
fn serve(root: &Path, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let decoded = percent_decode(request.uri().path());
    let relative = match decoded.trim_start_matches('/') {
        "" => "index.html",
        other => other,
    };
    let Some(path) = resolve_safe_path(root, relative) else {
        return status(StatusCode::FORBIDDEN);
    };
    match path.canonicalize() {
        Ok(real) if real.starts_with(root) => {
            let range = request.headers().get(header::RANGE);
            read(&real, range.and_then(|v| v.to_str().ok()))
                .unwrap_or_else(|_| status(StatusCode::NOT_FOUND))
        }
        Ok(_) => status(StatusCode::FORBIDDEN),
        Err(_) => status(StatusCode::NOT_FOUND),
    }
}

impl WebWallpaperView {
    /// Attaches a web view to `parent_window`. Main thread only.
    ///
    /// # Errors
    ///
    /// The entry file is missing or `WKWebView` cannot be created.
    pub fn build_for_window<W: HasWindowHandle>(
        parent_window: &W,
        config: WebWallpaperConfig,
    ) -> Result<Self> {
        let entry_disk = config.root_dir.join(&config.entry_file);
        let root = config
            .root_dir
            .canonicalize()
            .ok()
            .filter(|_| entry_disk.is_file())
            .ok_or(WebError::EntryNotFound(entry_disk))?;

        let user = config
            .project
            .as_ref()
            .map(project_properties_to_js_map)
            .unwrap_or_default();
        let general = serde_json::json!({
            "fps": config.target_fps,
            "language": "en-us",
            "__frameMuted": config.muted,
        });
        let preload = build_preload_shim_js_with_options(
            &Value::Object(user).to_string(),
            &general.to_string(),
            f32::from(config.render_scale_percent.clamp(50, 100)) / 100.0,
            !config.high_perf_gpu,
        );

        let ipc_inbox: Arc<Mutex<Vec<String>>> = Arc::default();
        let ipc_sink = Arc::clone(&ipc_inbox);
        let webview = WebViewBuilder::new()
            .with_bounds(bounds(config.width, config.height))
            .with_autoplay(true)
            .with_initialization_script(&preload)
            .with_custom_protocol(
                WALLPAPER_PROTOCOL_SCHEME.to_string(),
                move |_id, request| serve(&root, &request),
            )
            .with_ipc_handler(move |request| {
                if let Ok(mut inbox) = ipc_sink.lock() {
                    inbox.push(request.into_body());
                }
            })
            .with_url(entry_url(&config.entry_file))
            .build_as_child(parent_window)
            .map_err(|e| WebError::WebView(e.to_string()))?;

        Ok(Self {
            webview,
            paused: false,
            muted: config.muted,
            loaded: false,
            wants_audio: false,
            wants_media: false,
            needs_media_resync: false,
            ipc_inbox,
        })
    }

    fn run(&self, js: &str) -> Result<()> {
        self.webview
            .evaluate_script(js)
            .map_err(|e| WebError::WebView(e.to_string()))
    }

    /// Resizes the view to the monitor's physical size.
    ///
    /// # Errors
    ///
    /// `WKWebView` rejects the bounds.
    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        self.webview
            .set_bounds(bounds(width, height))
            .map_err(|e| WebError::WebView(e.to_string()))
    }

    /// Pauses or resumes the page; the last frame stays on screen.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        if self.paused != paused {
            self.run(&build_set_paused_js(paused))?;
            self.paused = paused;
            self.needs_media_resync |= !paused;
        }
        Ok(())
    }

    /// Returns whether the page is paused.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Returns `true` once the page has parsed.
    #[must_use]
    pub const fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Whether the page registered an audio listener.
    #[must_use]
    pub const fn wants_audio(&self) -> bool {
        self.wants_audio
    }

    /// Whether the page registered a media listener.
    #[must_use]
    pub const fn wants_media(&self) -> bool {
        self.wants_media
    }

    /// Returns `true` once after the page needs the current track again.
    pub const fn take_media_resync_needed(&mut self) -> bool {
        std::mem::replace(&mut self.needs_media_resync, false)
    }

    /// Sends 64 left and 64 right spectrum bands to the page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn push_audio_spectrum(&self, samples: &[f32; 128]) -> Result<()> {
        self.run(&build_audio_dispatch_js(samples))
    }

    /// Sends the current track, playback state and position.
    ///
    /// # Errors
    ///
    /// A script cannot be queued.
    pub fn push_media(
        &self,
        properties: &MediaPropertiesEvent,
        state: MediaPlaybackState,
        timeline: MediaTimelineEvent,
    ) -> Result<()> {
        self.run("window.__frameBridge && window.__frameBridge.dispatchMediaStatus(true);")?;
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMediaPlayback({});",
            state as u8
        ))?;
        self.run(&build_media_properties_js(properties)?)?;
        self.push_media_timeline(timeline)
    }

    /// Sends the playback position.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn push_media_timeline(&self, timeline: MediaTimelineEvent) -> Result<()> {
        let finite = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMediaTimeline({:.3}, {:.3});",
            finite(timeline.position),
            finite(timeline.duration)
        ))
    }

    /// Sends the cover and its accent colors.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn push_media_thumbnail(&self, thumbnail: &MediaThumbnailEvent) -> Result<()> {
        self.run(&build_media_thumbnail_js(thumbnail)?)
    }

    /// Mutes or unmutes the page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn set_muted(&mut self, muted: bool) -> Result<()> {
        if self.muted != muted {
            self.muted = muted;
            self.run(&mute_js(muted))?;
        }
        Ok(())
    }

    /// Answers the page's messages and notes which listeners it registered.
    ///
    /// # Errors
    ///
    /// A reply cannot be queued.
    pub fn pump_ipc(&mut self) -> Result<()> {
        let messages = self
            .ipc_inbox
            .lock()
            .map(|mut inbox| std::mem::take(&mut *inbox))
            .unwrap_or_default();
        for message in messages {
            let Ok(message) = serde_json::from_str::<Value>(&message) else {
                continue;
            };
            match message.get("type").and_then(Value::as_str) {
                // Scripts sent before the page existed were lost, so send the state again.
                Some("domReady") => {
                    self.loaded = true;
                    if self.paused {
                        self.run(&build_set_paused_js(true))?;
                    }
                    self.run(&mute_js(self.muted))?;
                    self.needs_media_resync = true;
                }
                Some("listenerRegistered") => match message.get("kind").and_then(Value::as_str) {
                    Some("audio") => self.wants_audio = true,
                    Some("media") => {
                        self.wants_media = true;
                        self.needs_media_resync = true;
                    }
                    _ => {}
                },
                // No directory property is bound, so the page's callback gets an empty path.
                Some("requestRandomFile") => {
                    let id = message.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let name = message.get("propertyName").and_then(Value::as_str);
                    self.run(&build_resolve_random_file_js(id, name.unwrap_or(""), "")?)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Sends the cursor, in physical pixels of this monitor, to the page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn forward_mouse_move(&self, x: i32, y: i32, buttons: u8) -> Result<()> {
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseMove({x}, {y}, {buttons});"
        ))
    }

    /// Sends a primary button press or release to the page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn forward_mouse_button(&self, x: i32, y: i32, is_down: bool) -> Result<()> {
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseButton({x}, {y}, {is_down});"
        ))
    }
}

fn bounds(width: u32, height: u32) -> Rect {
    Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(width.max(1), height.max(1)).into(),
    }
}

fn mute_js(muted: bool) -> String {
    format!("window.__frameBridge && window.__frameBridge.setMuted({muted});")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(root: &Path, uri: &str) -> StatusCode {
        let request = Request::builder().uri(uri).body(Vec::new()).unwrap();
        serve(root, &request).status()
    }

    #[test]
    fn entry_url_uses_the_custom_scheme_and_escapes() {
        assert_eq!(
            entry_url("./sub/my page#1.html"),
            "frame://localhost/sub/my%20page%231.html"
        );
    }

    #[test]
    fn byte_ranges_are_served_partially() {
        assert_eq!(parse_range("bytes=2-4", 10), Some((2, 4)));
        assert_eq!(parse_range("bytes=2-", 10), Some((2, 9)));
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_range("bytes=4-99", 10), Some((4, 9)));
        assert_eq!(parse_range("bytes=10-", 10), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
    }

    #[test]
    fn requests_cannot_leave_the_wallpaper_folder() {
        let base = std::env::temp_dir().join(format!("frame-web-{}", std::process::id()));
        let root = base.join("wallpaper");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.html"), "ok").unwrap();
        std::fs::write(base.join("secret.txt"), "no").unwrap();
        std::os::unix::fs::symlink(base.join("secret.txt"), root.join("link.txt")).unwrap();
        let root = root.canonicalize().unwrap();

        assert_eq!(get(&root, "frame://localhost/"), StatusCode::OK);
        assert_eq!(
            get(&root, "frame://localhost/link.txt"),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(&root, "frame://localhost/%2E%2E/secret.txt"),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(&root, "frame://localhost/missing.js"),
            StatusCode::NOT_FOUND
        );
        let ranged = Request::builder()
            .uri("frame://localhost/index.html")
            .header(header::RANGE, "bytes=1-")
            .body(Vec::new())
            .unwrap();
        let response = serve(&root, &ranged);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 1-1/2");
        assert_eq!(response.body().as_ref(), b"k");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn pipes_are_refused_and_large_ranges_are_capped() {
        let root = std::env::temp_dir().join(format!("frame-web-limits-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let big = File::create(root.join("big.mp4")).unwrap();
        big.set_len(MAX_RANGE_BYTES + 10).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(root.join("pipe.js"))
            .status()
            .unwrap();
        assert!(made.success());
        let root = root.canonicalize().unwrap();

        assert_eq!(
            get(&root, "frame://localhost/pipe.js"),
            StatusCode::NOT_FOUND
        );
        let ranged = Request::builder()
            .uri("frame://localhost/big.mp4")
            .header(header::RANGE, "bytes=0-")
            .body(Vec::new())
            .unwrap();
        let response = serve(&root, &ranged);
        assert_eq!(response.body().len() as u64, MAX_RANGE_BYTES);
        std::fs::remove_dir_all(root).unwrap();
    }
}
