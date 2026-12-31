//! Per-monitor `WKWebView` wallpaper host, the macOS counterpart of `host.rs`.

use std::borrow::Cow;
use std::cell::Cell;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use frame_scene::WallpaperProject;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{NSPoint, NSProcessInfo};
use raw_window_handle::HasWindowHandle;
use serde_json::Value;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::{Request, Response, StatusCode, header};
use wry::{Rect, WebView, WebViewBuilder, WebViewExtMacOS};

use crate::error::{Result, WebError};
use crate::protocol::{
    WALLPAPER_PROTOCOL_SCHEME, guess_mime_type, percent_decode, resolve_safe_path,
};
use crate::shim::{
    MediaPlaybackState, MediaPropertiesEvent, MediaThumbnailEvent, MediaTimelineEvent,
    build_audio_dispatch_js, build_lively_js, build_media_properties_js, build_media_thumbnail_js,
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
    /// Mirror the page horizontally.
    pub flip_x: bool,
    /// Mirror the page vertically.
    pub flip_y: bool,
    /// CSS `filter` for the colour and tone controls; `None` when neutral.
    pub css_filter: Option<String>,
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
    flip: (bool, bool),
    /// Physical size of the view, for mirroring cursor points.
    size: Cell<(u32, u32)>,
    /// Physical position of the view in its window; negative in span mode, where the page is as
    /// large as every display together and each window shows its part.
    origin: Cell<(i32, i32)>,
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

/// CSS `transform` for the flip, the same values as
/// `WallpaperDisplayOverride::to_css_transform`.
fn flip_transform(flip_x: bool, flip_y: bool) -> Option<&'static str> {
    match (flip_x, flip_y) {
        (true, true) => Some("scale(-1, -1)"),
        (true, false) => Some("scaleX(-1)"),
        (false, true) => Some("scaleY(-1)"),
        (false, false) => None,
    }
}

/// Init script that mirrors the root element, as the Windows host does; `None` when unflipped.
/// The origin is the viewport center in pixels, so the page mirrors around the view's center
/// (where [`mirror_point`] mirrors the cursor) even when the root is shorter than the view.
fn flip_script(flip_x: bool, flip_y: bool) -> Option<String> {
    let transform = serde_json::to_string(flip_transform(flip_x, flip_y)?).ok()?;
    Some(format!(
        "\n;(function(){{var t={transform};function applyFlip(){{var r=document.documentElement;if(r){{r.style.transform=t;r.style.transformOrigin=(window.innerWidth/2)+'px '+(window.innerHeight/2)+'px';}}}}applyFlip();document.addEventListener('DOMContentLoaded',applyFlip,{{once:true}});window.addEventListener('resize',applyFlip);}})();\n"
    ))
}

/// Init script that applies the colour and tone `filter` to the root element, as the Windows
/// host does; `None` when the filter is empty.
fn filter_script(filter: Option<&str>) -> Option<String> {
    let filter = filter.map(str::trim).filter(|f| !f.is_empty())?;
    let filter = serde_json::to_string(filter).ok()?;
    Some(format!(
        "\n;(function(){{var f={filter};function applyFilter(){{if(document.documentElement)document.documentElement.style.filter=f;}}applyFilter();document.addEventListener('DOMContentLoaded',applyFilter,{{once:true}});}})();\n"
    ))
}

/// Maps a cursor point on the mirrored page, in physical pixels of a view of `size`, to the
/// point the page would see unmirrored, so cursor effects appear under the pointer.
fn mirror_point(at: (i32, i32), size: (u32, u32), flip_x: bool, flip_y: bool) -> (i32, i32) {
    let mirror = |v: i32, len: u32, on: bool| {
        if on {
            i32::try_from(len.max(1) - 1)
                .unwrap_or(i32::MAX)
                .saturating_sub(v)
        } else {
            v
        }
    };
    (mirror(at.0, size.0, flip_x), mirror(at.1, size.1, flip_y))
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

/// Largest body of one partial response. Media loaders ask for `bytes=0-` of files that can be
/// gigabytes long; they request the rest afterwards.
const MAX_RANGE_BYTES: u64 = 8 * 1024 * 1024;
/// Largest file sent whole to a request without `Range`; a longer one gets its first
/// [`MAX_RANGE_BYTES`] as a partial response, so one `fetch()` cannot load gigabytes (REPORT BUG-05).
const MAX_WHOLE_BYTES: u64 = 64 * 1024 * 1024;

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
    let whole_too_long = (range.is_none() && length > MAX_WHOLE_BYTES).then(|| (0, length - 1));
    if let Some((start, end)) = range
        .and_then(|r| parse_range(r, length))
        .or(whole_too_long)
    {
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
            .map(Arc::new)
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
        let mut preload = build_preload_shim_js_with_options(
            &Value::Object(user).to_string(),
            &general.to_string(),
            f32::from(config.render_scale_percent.clamp(50, 100)) / 100.0,
            !config.high_perf_gpu,
        );
        // A page made for Lively gets its settings, sound and pauses the way it expects them.
        if let Some(page) = config.project.as_ref().and_then(|p| p.lively.as_ref()) {
            preload.push_str(&build_lively_js(page));
        }

        let ipc_inbox: Arc<Mutex<Vec<String>>> = Arc::default();
        let ipc_sink = Arc::clone(&ipc_inbox);
        let mut builder = WebViewBuilder::new()
            .with_bounds(bounds(config.width, config.height))
            .with_autoplay(true)
            .with_initialization_script(&preload);
        // A separate script, so an error in it cannot stop the shim.
        if let Some(script) = flip_script(config.flip_x, config.flip_y) {
            builder = builder.with_initialization_script(script);
        }
        if let Some(script) = filter_script(config.css_filter.as_deref()) {
            builder = builder.with_initialization_script(script);
        }
        let webview = builder
            .with_asynchronous_custom_protocol(
                WALLPAPER_PROTOCOL_SCHEME.to_string(),
                move |_id, request, responder| {
                    // Files are read off the main thread, which also runs the render loop
                    // (REPORT BUG-05).
                    let root = Arc::clone(&root);
                    std::thread::spawn(move || responder.respond(serve(&root, &request)));
                },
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
            flip: (config.flip_x, config.flip_y),
            size: Cell::new((config.width, config.height)),
            origin: Cell::new((0, 0)),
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
        self.place((0, 0), (width, height))
    }

    /// Puts the view at `origin` in its window, `size` large, both in physical pixels (span
    /// mode: the origin is negative, and the window shows only its part of the page).
    ///
    /// # Errors
    ///
    /// `WKWebView` rejects the bounds.
    pub fn place(&self, origin: (i32, i32), size: (u32, u32)) -> Result<()> {
        let mut rect = bounds(size.0, size.1);
        rect.position = PhysicalPosition::new(origin.0, origin.1).into();
        self.webview
            .set_bounds(rect)
            .map_err(|e| WebError::WebView(e.to_string()))?;
        self.size.set(size);
        self.origin.set(origin);
        Ok(())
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

    /// The point the page sees for a cursor point on the (possibly mirrored) view.
    fn page_point(&self, x: i32, y: i32) -> (i32, i32) {
        let (ox, oy) = self.origin.get();
        mirror_point((x - ox, y - oy), self.size.get(), self.flip.0, self.flip.1)
    }

    /// Sends the cursor, in physical pixels of this monitor, to the page; mirrored with a
    /// flipped page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn forward_mouse_move(&self, x: i32, y: i32, buttons: u8) -> Result<()> {
        // Through WebKit's own input, so that what is under the pointer hears of it coming and
        // going, and `:hover` applies (#248). A drag goes on as the press began, below.
        if buttons == 0 && self.send_native(x, y) {
            return Ok(());
        }
        let (x, y) = self.page_point(x, y);
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseMove({x}, {y}, {buttons});"
        ))
    }

    /// Tells the page that the pointer has left it: over a window of another app, or onto
    /// another display. `:hover` ends and the hovered elements get `mouseleave`.
    pub fn forward_mouse_leave(&self) {
        // A point outside the view: WebKit hit-tests nothing there.
        self.send_native(OUTSIDE, OUTSIDE);
    }

    /// Hands the pointer to the `WKWebView` as `AppKit` would, so that WebKit does its own hover
    /// (#248). `x` and `y` are physical pixels of the window, not mirrored: a flipped page is a
    /// CSS transform, and WebKit's hit test follows it. `false` if the view has no window.
    ///
    /// The event is a drag of the primary button, not a plain move: WebKit gives a plain move
    /// only to the scrollbars of a page whose window is not key (`WebFrame::handleMouseEvent`),
    /// and a wallpaper window never is. The page still sees `buttons` 0 and no press, because
    /// WebKit reads the buttons that are really down; nothing was pressed, so nothing is
    /// selected or dragged either. A move while a button is held goes through the shim.
    fn send_native(&self, x: i32, y: i32) -> bool {
        let view = self.webview.webview();
        let Some(window) = view.window() else {
            return false;
        };
        let height = window.contentLayoutRect().size.height;
        let (wx, wy) = window_point(x, y, window.backingScaleFactor(), height);
        let Some(event) =
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                NSEventType::LeftMouseDragged,
                NSPoint::new(wx, wy),
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                0,
                0,
                0.0,
            )
        else {
            return false;
        };
        view.mouseDragged(&event);
        true
    }

    /// Sends a primary button press or release to the page.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn forward_mouse_button(&self, x: i32, y: i32, is_down: bool) -> Result<()> {
        let (x, y) = self.page_point(x, y);
        self.run(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseButton({x}, {y}, {is_down});"
        ))
    }

    /// Sends the scroll wheel to the page at the cursor, in physical pixels of this monitor
    /// (#111). `delta_y` is in CSS pixels, positive towards the end of the page. A flipped page
    /// scrolls the other way, so it follows the wheel on screen.
    ///
    /// # Errors
    ///
    /// The script cannot be queued.
    pub fn forward_mouse_wheel(&self, x: i32, y: i32, delta_y: f64) -> Result<()> {
        let (x, y) = self.page_point(x, y);
        let delta_y = if self.flip.1 { -delta_y } else { delta_y };
        self.run(&wheel_js(x, y, delta_y))
    }
}

/// A pixel coordinate outside every view, for a leave.
const OUTSIDE: i32 = -20;

/// A point in physical pixels from the top left of a window, in the window's own coordinates:
/// points from the bottom left. `height` is the window's content height in points.
fn window_point(x: i32, y: i32, scale: f64, height: f64) -> (f64, f64) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (f64::from(x) / scale, height - f64::from(y) / scale)
}

/// A wheel event for the page, then the scroll a real wheel would do unless the page cancelled
/// it: a synthetic `WheelEvent` does not scroll by itself. The nearest scrollable ancestor of
/// the element under the cursor scrolls, else the document. `x` and `y` are physical pixels.
fn wheel_js(x: i32, y: i32, delta_y: f64) -> String {
    let delta_y = if delta_y.is_finite() {
        delta_y.clamp(-10_000.0, 10_000.0)
    } else {
        0.0
    };
    format!(
        "(function(){{\
const r=Number(window.devicePixelRatio)||1,cx={x}/r,cy={y}/r,dy={delta_y:.2};\
const t=document.elementFromPoint(cx,cy)||document.scrollingElement||document.body;\
if(!t)return;\
const ev=new WheelEvent('wheel',{{bubbles:true,cancelable:true,clientX:cx,clientY:cy,deltaX:0,deltaY:dy,deltaMode:0}});\
if(!t.dispatchEvent(ev))return;\
for(let e=t;e&&e!==document.documentElement;e=e.parentElement){{\
const o=getComputedStyle(e).overflowY;\
if((o==='auto'||o==='scroll'||o==='overlay')&&e.scrollHeight>e.clientHeight){{e.scrollBy(0,dy);return;}}}}\
const d=document.scrollingElement;if(d)d.scrollBy(0,dy);}})();"
    )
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
    fn window_points_count_from_the_bottom_left_in_points() {
        // A Retina display 1512 x 982 points: the top left pixel is the top of the window.
        assert_eq!(window_point(0, 0, 2.0, 982.0), (0.0, 982.0));
        assert_eq!(window_point(3024, 1964, 2.0, 982.0), (1512.0, 0.0));
        assert_eq!(window_point(301, 101, 2.0, 982.0), (150.5, 931.5));
        assert_eq!(window_point(100, 50, 1.0, 600.0), (100.0, 550.0));
        // A broken scale counts as 1.
        assert_eq!(window_point(100, 50, 0.0, 600.0), (100.0, 550.0));
        assert_eq!(window_point(100, 50, f64::NAN, 600.0), (100.0, 550.0));
        // The leave point is outside the window.
        let (x, y) = window_point(OUTSIDE, OUTSIDE, 2.0, 982.0);
        assert!(x < 0.0 && y > 982.0);
    }

    #[test]
    fn wheel_script_scrolls_unless_the_page_cancels() {
        let js = wheel_js(200, 100, 40.0);
        assert!(js.contains("cx=200/r,cy=100/r,dy=40.00"));
        assert!(js.contains("new WheelEvent('wheel'"));
        assert!(js.contains("if(!t.dispatchEvent(ev))return;"));
        assert!(js.contains("e.scrollBy(0,dy)"));
        assert!(wheel_js(0, 0, f64::NAN).contains("dy=0.00"));
        assert!(wheel_js(0, 0, 1e9).contains("dy=10000.00"));
    }

    #[test]
    fn entry_url_uses_the_custom_scheme_and_escapes() {
        assert_eq!(
            entry_url("./sub/my page#1.html"),
            "frame://localhost/sub/my%20page%231.html"
        );
    }

    #[test]
    fn filter_script_applies_the_filter_only_when_set() {
        assert_eq!(filter_script(None), None);
        assert_eq!(filter_script(Some("  ")), None);
        let script = filter_script(Some("saturate(1.500)")).unwrap();
        assert!(script.contains(r#"var f="saturate(1.500)";"#));
        assert!(script.contains("style.filter=f"));
    }

    #[test]
    fn flip_transform_matches_the_display_override() {
        for (x, y) in [(false, false), (true, false), (false, true), (true, true)] {
            let display = frame_scene::WallpaperDisplayOverride {
                flip_x: x,
                flip_y: y,
                ..Default::default()
            };
            assert_eq!(
                flip_transform(x, y).map(str::to_string),
                display.to_css_transform()
            );
        }
    }

    #[test]
    fn flip_script_mirrors_the_root_only_when_flipped() {
        assert_eq!(flip_script(false, false), None);
        let script = flip_script(true, false).unwrap();
        assert!(script.contains(r#"var t="scaleX(-1)";"#));
        assert!(script.contains("r=document.documentElement;if(r){r.style.transform=t;"));
        assert!(script.contains("r.style.transformOrigin=(window.innerWidth/2)+'px '"));
        assert!(script.contains("addEventListener('resize',applyFlip)"));
        assert!(script.contains("DOMContentLoaded"));
        assert!(
            flip_script(true, true)
                .unwrap()
                .contains(r#""scale(-1, -1)""#)
        );
    }

    #[test]
    fn cursor_points_are_mirrored_with_the_page() {
        let size = (1920, 1080);
        assert_eq!(mirror_point((10, 20), size, false, false), (10, 20));
        assert_eq!(mirror_point((10, 20), size, true, false), (1909, 20));
        assert_eq!(mirror_point((10, 20), size, false, true), (10, 1059));
        assert_eq!(mirror_point((10, 20), size, true, true), (1909, 1059));
        // The edges swap.
        assert_eq!(mirror_point((0, 0), size, true, true), (1919, 1079));
        assert_eq!(mirror_point((1919, 1079), size, true, true), (0, 0));
        // A zero size keeps the point on the page.
        assert_eq!(mirror_point((0, 0), (0, 0), true, true), (0, 0));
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

    #[test]
    fn a_whole_file_request_is_capped_above_the_limit() {
        let root = std::env::temp_dir().join(format!("frame-web-whole-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // Sparse files: nothing is written to disk.
        File::create(root.join("small.bin"))
            .unwrap()
            .set_len(MAX_RANGE_BYTES + 1)
            .unwrap();
        File::create(root.join("huge.bin"))
            .unwrap()
            .set_len(MAX_WHOLE_BYTES + 1)
            .unwrap();
        let root = root.canonicalize().unwrap();
        let whole = |name: &str| {
            let request = Request::builder()
                .uri(format!("frame://localhost/{name}"))
                .body(Vec::new())
                .unwrap();
            serve(&root, &request)
        };

        let small = whole("small.bin");
        assert_eq!(small.status(), StatusCode::OK);
        assert_eq!(small.body().len() as u64, MAX_RANGE_BYTES + 1);
        let huge = whole("huge.bin");
        assert_eq!(huge.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(huge.body().len() as u64, MAX_RANGE_BYTES);
        assert_eq!(
            huge.headers()[header::CONTENT_RANGE],
            format!("bytes 0-{}/{}", MAX_RANGE_BYTES - 1, MAX_WHOLE_BYTES + 1)
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
