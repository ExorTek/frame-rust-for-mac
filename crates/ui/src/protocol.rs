//! Custom `https://frameui.localhost/` (Linux: `frameui://localhost/`) protocol serving embedded UI assets and
//! allow-listed local wallpaper preview images (`preview.gif`, `preview.jpg`, `preview.png`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageReader, Rgb, RgbImage};
use wry::http::{Request, Response, StatusCode, header};

/// Custom scheme registered with `wry` (`https://frameui.localhost/`).
pub const UI_PROTOCOL_SCHEME: &str = "frameui";

/// Origin of every UI asset and preview URL. WKWebView serves custom schemes directly.
pub const UI_ORIGIN: &str = "frameui://localhost";

/// Root URL loaded by the desktop UI WebKitGTK or WKWebView instance.
pub const UI_ENTRY_URL: &str = "frameui://localhost/index.html";

/// The Widgets tab's pictures (macOS).
#[path = "macos/widget_previews.rs"]
pub(crate) mod widget_previews;

const INDEX_HTML: &str = include_str!("../assets/index.html");
const PICKER_JS: &str = include_str!("../assets/picker.js");
const PICKER_CSS: &str = include_str!("../assets/picker.css");
const STYLES_CSS: &str = include_str!("../assets/styles.css");
const APP_JS: &str = include_str!("../assets/app.js");
const PREVIEWS_JS: &str = include_str!("../assets/previews.js");
const YOUTUBE_JS: &str = include_str!("../assets/youtube.js");
const MUSIC_JS: &str = include_str!("../assets/music.js");
const WIDGETS_JS: &str = include_str!("../assets/widgets.js");
const WIDGETS_CSS: &str = include_str!("../assets/widgets.css");

/// Embedded Simplified Chinese translation catalog (served only when `zh-CN` is selected).
pub const ZH_CN_JSON: &str = include_str!("../assets/i18n/zh-CN.json");

/// Embedded Taiwan Traditional Chinese catalog (served only when zh-TW is selected).
pub const ZH_TW_JSON: &str = include_str!("../assets/i18n/zh-TW.json");

/// Embedded Turkish translation catalog (served only when `tr` is selected).
pub const TR_JSON: &str = include_str!("../assets/i18n/tr.json");

/// Embedded Spanish translation catalog (served only when `es` is selected).
pub const ES_JSON: &str = include_str!("../assets/i18n/es.json");

/// Embedded Brazilian Portuguese translation catalog (served only for `pt-BR`).
pub const PT_BR_JSON: &str = include_str!("../assets/i18n/pt-BR.json");

/// Embedded Vietnamese translation catalog (served only for `vi`).
pub const VI_JSON: &str = include_str!("../assets/i18n/vi.json");

/// Embedded Arabic translation catalog (served only when `ar` is selected).
pub const AR_JSON: &str = include_str!("../assets/i18n/ar.json");

/// Embedded Persian translation catalog (served only when `fa` is selected).
pub const FA_JSON: &str = include_str!("../assets/i18n/fa.json");

/// Embedded French translation catalog (served only when `fr` is selected).
pub const FR_JSON: &str = include_str!("../assets/i18n/fr.json");

/// Embedded Russian translation catalog (served only when `ru` is selected).
pub const RU_JSON: &str = include_str!("../assets/i18n/ru.json");

/// Embedded `frame-rust` application logo PNG (used in the UI header and taskbar).
pub const APP_LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

/// Embedded cropped bold copper-`F` icon PNG for the 16x16 Windows system tray notification area.
pub const TRAY_LOGO_PNG: &[u8] = include_bytes!("../assets/tray.png");

/// Thread-safe allow-list mapping wallpaper preview IDs to validated on-disk image paths.
///
/// Serving previews strictly through this ID lookup table eliminates arbitrary filesystem read
/// or path traversal risks from WebView requests.
#[derive(Debug, Clone, Default)]
pub struct PreviewRegistry {
    map: Arc<RwLock<HashMap<String, PathBuf>>>,
    /// Files of the open Browse Folder picker, served under `browse/`.
    pub browse: crate::browse::BrowseRegistry,
    /// Where the widgets' files are, for their previews (macOS).
    pub widgets_data: Arc<RwLock<Option<PathBuf>>>,
}

impl PreviewRegistry {
    /// Replaces the registry with the latest scanned `(id -> preview_path)` mapping.
    pub fn replace_all(&self, entries: HashMap<String, PathBuf>) {
        if let Ok(mut guard) = self.map.write() {
            *guard = entries;
        }
    }

    /// Resolves a registered preview path by wallpaper key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<PathBuf> {
        self.map.read().ok()?.get(key).cloned()
    }
}

/// Handles a WebView2 custom-protocol request for `https://frameui.localhost/...`.
pub fn serve_ui_request(
    previews: &PreviewRegistry,
    language: &str,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let raw_path = request.uri().path();
    let trimmed = raw_path.trim_start_matches('/');

    if let Some(response) = crate::platform::serve_asset(trimmed, language) {
        return response;
    }
    match trimmed {
        "" | "index.html" => text_response(StatusCode::OK, "text/html; charset=utf-8", INDEX_HTML),
        "styles.css" => text_response(StatusCode::OK, "text/css; charset=utf-8", STYLES_CSS),
        "app.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            APP_JS,
        ),
        "previews.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            PREVIEWS_JS,
        ),
        "picker.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            PICKER_JS,
        ),
        "picker.css" => text_response(StatusCode::OK, "text/css; charset=utf-8", PICKER_CSS),
        "widgets.css" => text_response(StatusCode::OK, "text/css; charset=utf-8", WIDGETS_CSS),
        "widgets.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            WIDGETS_JS,
        ),
        "youtube.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            YOUTUBE_JS,
        ),
        "music.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            MUSIC_JS,
        ),
        "i18n/zh-CN.json" if language == "zh-CN" => text_response(
            StatusCode::OK,
            "application/json; charset=utf-8",
            ZH_CN_JSON,
        ),
        "i18n/zh-TW.json" if language == "zh-TW" => text_response(
            StatusCode::OK,
            "application/json; charset=utf-8",
            ZH_TW_JSON,
        ),
        "i18n/tr.json" if language == "tr" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", TR_JSON)
        }
        "i18n/es.json" if language == "es" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", ES_JSON)
        }
        "i18n/pt-BR.json" if language == "pt-BR" => text_response(
            StatusCode::OK,
            "application/json; charset=utf-8",
            PT_BR_JSON,
        ),
        "i18n/ar.json" if language == "ar" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", AR_JSON)
        }
        "i18n/vi.json" if language == "vi" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", VI_JSON)
        }
        "i18n/fa.json" if language == "fa" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", FA_JSON)
        }
        "i18n/fr.json" if language == "fr" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", FR_JSON)
        }
        "i18n/ru.json" if language == "ru" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", RU_JSON)
        }
        "logo.png" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/png")
            .header(header::CACHE_CONTROL, "public, max-age=86400")
            .body(Cow::Borrowed(APP_LOGO_PNG))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice()))),
        other => {
            if let Some(rest) = other.strip_prefix("browse/") {
                return crate::browse::serve(&previews.browse, rest);
            }
            if let Some(response) =
                widget_previews::serve(previews, other, request.uri().query(), language)
            {
                return response;
            }
            if let Some(encoded_key) = other.strip_prefix("preview/") {
                serve_preview(previews, encoded_key, request.uri().query())
            } else {
                not_found("Resource not found")
            }
        }
    }
}

use crate::platform::thumbnail_cache_dir;

/// Computes a compact `<len>_<mtime_secs>` fingerprint for an on-disk preview image.
fn file_stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(format!("{}_{}", meta.len(), mtime))
}

/// Returns `true` when `path` is a local video file whose cover thumbnail should be extracted
/// as a static JPEG frame rather than decoded with an image reader.
#[must_use]
pub fn is_video_preview_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv"
            )
        })
}

/// Arguments for `frame-tools video-thumb`: grab the first frame of `video` into `out` (a JPEG,
/// 480 px wide at most).
fn video_thumb_worker_args<'a>(video: &'a Path, out: &'a Path) -> [&'a std::ffi::OsStr; 3] {
    ["video-thumb".as_ref(), video.as_os_str(), out.as_os_str()]
}

/// Final fallback video cover extractor via short-lived `frame-tools video-thumb` (`libmpv`).
/// On macOS it is the only extractor.
///
/// Handles containers and codecs that Windows Shell and Media Foundation reject — notably open-GOP
/// MP4 files with an empty `stss` sync-sample table (`stss count=0`), `.webm` (VP8/VP9/AV1),
/// `.mkv`, and HEVC without Microsoft's paid codec extension — without mapping `libmpv-2.dll` into
/// the long-lived `frame-ui` process.
fn extract_video_frame_worker(path: &Path) -> Option<RgbImage> {
    static WORKER_THUMB_LOCK: Mutex<()> = Mutex::new(());
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let worker = crate::supervisor::resolve_worker_executable();
    if !worker.is_file() {
        return None;
    }

    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    let _guard = WORKER_THUMB_LOCK.lock().ok()?;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    // macOS: the per-user `$TMPDIR`, not the shared `/tmp`.
    let tmp_dir = std::env::temp_dir();
    let tmp =
        TempFileGuard(tmp_dir.join(format!("frame_ui_vthumb_{}_{seq}.jpg", std::process::id())));

    let mut command = Command::new(&worker);
    command
        .args(video_thumb_worker_args(path, &tmp.0))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;

    let deadline = Instant::now() + Duration::from_secs(6);
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if !succeeded {
        return None;
    }

    let bytes = fs::read(&tmp.0).ok()?;
    ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()
        .map(DynamicImage::into_rgb8)
}

fn build_video_thumbnail_jpeg(path: &Path) -> Option<Vec<u8>> {
    let rgb = extract_video_frame_worker(path)?;
    let dyn_img = DynamicImage::ImageRgb8(rgb);
    let resized = if dyn_img.width() > 480 || dyn_img.height() > 270 {
        dyn_img.thumbnail(480, 270).to_rgb8()
    } else {
        dyn_img.to_rgb8()
    };
    let mut out = Vec::with_capacity(16 * 1024);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), 84);
    enc.encode_image(&resized).ok()?;
    Some(out)
}

/// Encodes the first frame of `path` (image or local video) into a compact static JPEG thumbnail
/// composited over the dark card background (`#171a20`).
pub fn build_static_thumbnail_jpeg(path: &Path) -> Option<Vec<u8>> {
    if is_video_preview_path(path) {
        return build_video_thumbnail_jpeg(path);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "svg" {
        return None;
    }
    let decoded: DynamicImage = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let thumb = if decoded.width() > 384 || decoded.height() > 216 {
        decoded.thumbnail(384, 216)
    } else {
        decoded
    };
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    const BG: [u16; 3] = [0x17, 0x1a, 0x20];
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px[3]);
        if a == 255 {
            rgb.put_pixel(x, y, Rgb([px[0], px[1], px[2]]));
        } else if a == 0 {
            rgb.put_pixel(x, y, Rgb([BG[0] as u8, BG[1] as u8, BG[2] as u8]));
        } else {
            let inv = 255 - a;
            let r = ((u16::from(px[0]) * a + BG[0] * inv + 127) / 255) as u8;
            let g = ((u16::from(px[1]) * a + BG[1] * inv + 127) / 255) as u8;
            let b = ((u16::from(px[2]) * a + BG[2] * inv + 127) / 255) as u8;
            rgb.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut out = Vec::with_capacity(12 * 1024);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), 82);
    enc.encode_image(&rgb).ok()?;
    Some(out)
}

pub(crate) fn load_or_build_thumbnail(key: &str, path: &Path) -> Option<Vec<u8>> {
    let stamp = file_stamp(path)?;
    let cache_dir = thumbnail_cache_dir();
    let cache_file = cache_dir.join(format!("{key}_{stamp}.jpg"));
    if let Ok(cached) = fs::read(&cache_file)
        && !cached.is_empty()
    {
        return Some(cached);
    }
    let jpeg = build_static_thumbnail_jpeg(path)?;
    if fs::create_dir_all(&cache_dir).is_ok() {
        let tmp = cache_dir.join(format!("{key}_{stamp}.{}.tmp", std::process::id()));
        if fs::write(&tmp, &jpeg).is_ok() {
            let _ = fs::rename(&tmp, &cache_file);
        }
    }
    Some(jpeg)
}

fn serve_preview(
    previews: &PreviewRegistry,
    encoded_key: &str,
    query: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let key = percent_decode(encoded_key);
    if key.is_empty() || key.contains('/') || key.contains('\\') || key.contains("..") {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Invalid preview key".as_slice()))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())));
    }

    let Some(path) = previews.get(&key) else {
        return not_found("Preview not registered");
    };

    let want_thumb =
        query.is_some_and(|q| q.split('&').any(|kv| kv.eq_ignore_ascii_case("mode=thumb")));
    let has_version = query.is_some_and(|q| q.split('&').any(|kv| kv.starts_with("v=")));
    let cache_control = if has_version {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };

    let is_video = is_video_preview_path(&path);
    if (want_thumb || is_video)
        && let Some(jpeg) = load_or_build_thumbnail(&key, &path)
    {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/jpeg")
            .header(header::CACHE_CONTROL, cache_control)
            .body(Cow::Owned(jpeg))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())));
    }
    if is_video {
        return not_found("Video preview unavailable");
    }

    let Ok(bytes) = fs::read(&path) else {
        return not_found("Preview file missing");
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for_image(&path))
        .header(header::CACHE_CONTROL, cache_control)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

fn text_response(
    status: StatusCode,
    content_type: &'static str,
    body: &'static str,
) -> Response<Cow<'static, [u8]>> {
    let body = crate::platform::adapt_embedded_asset(body);
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Borrowed(body.as_bytes()))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

fn not_found(msg: &'static str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Cow::Borrowed(msg.as_bytes()))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

/// Maps image file extensions to HTTP MIME types.
#[must_use]
pub fn mime_for_image(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Minimal RFC 3986 percent-decoder for preview IDs in URL paths.
#[must_use]
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_thumb_worker_gets_the_video_then_the_output() {
        let video = Path::new("/wallpapers/clip one.webm");
        let out = Path::new("/tmp/frame_ui_vthumb_1_0.jpg");
        let args = video_thumb_worker_args(video, out);
        assert_eq!(args[0], "video-thumb");
        assert_eq!(args[1], video.as_os_str());
        assert_eq!(args[2], out.as_os_str());
    }

    #[test]
    fn maps_image_mime_types_and_blocks_preview_traversal() {
        assert_eq!(mime_for_image(Path::new("preview.gif")), "image/gif");
        assert_eq!(mime_for_image(Path::new("preview.JPG")), "image/jpeg");
        assert_eq!(mime_for_image(Path::new("preview.png")), "image/png");
        assert_eq!(mime_for_image(Path::new("preview.webp")), "image/webp");

        let registry = PreviewRegistry::default();
        let bad_req = Request::builder()
            .uri("https://frameui.localhost/preview/..%2Fsecret.png")
            .body(Vec::new())
            .unwrap();
        let resp = serve_ui_request(&registry, "en", &bad_req);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let missing_req = Request::builder()
            .uri("https://frameui.localhost/preview/nonexistent")
            .body(Vec::new())
            .unwrap();
        let resp2 = serve_ui_request(&registry, "en", &missing_req);
        assert_eq!(resp2.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn serves_embedded_ui_assets_and_registered_preview() {
        let dir = std::env::temp_dir().join("frame_ui_proto_test");
        let _ = fs::create_dir_all(&dir);
        let gif = dir.join("preview.gif");
        let sample = b"GIF89a";
        fs::write(&gif, sample).unwrap();

        let registry = PreviewRegistry::default();
        let mut map = HashMap::new();
        map.insert("item_0".to_string(), gif.clone());
        registry.replace_all(map);

        let html_req = Request::builder()
            .uri("https://frameui.localhost/index.html")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &html_req).status(),
            StatusCode::OK
        );

        let i18n_req = Request::builder()
            .uri("https://frameui.localhost/i18n/zh-CN.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &i18n_req).status(),
            StatusCode::NOT_FOUND
        );
        let i18n_resp = serve_ui_request(&registry, "zh-CN", &i18n_req);
        assert_eq!(i18n_resp.status(), StatusCode::OK);
        assert_eq!(
            i18n_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let value: serde_json::Value = serde_json::from_slice(i18n_resp.body()).unwrap();
        assert_eq!(
            value.get("tray.exit").and_then(serde_json::Value::as_str),
            Some("退出")
        );

        let zh_tw_req = Request::builder()
            .uri("https://frameui.localhost/i18n/zh-TW.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "zh-CN", &zh_tw_req).status(),
            StatusCode::NOT_FOUND
        );
        let zh_tw_resp = serve_ui_request(&registry, "zh-TW", &zh_tw_req);
        assert_eq!(zh_tw_resp.status(), StatusCode::OK);
        let zh_tw_value: serde_json::Value = serde_json::from_slice(zh_tw_resp.body()).unwrap();
        assert_eq!(
            zh_tw_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("結束")
        );

        let tr_req = Request::builder()
            .uri("https://frameui.localhost/i18n/tr.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &tr_req).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            serve_ui_request(&registry, "zh-CN", &tr_req).status(),
            StatusCode::NOT_FOUND
        );
        let tr_resp = serve_ui_request(&registry, "tr", &tr_req);
        assert_eq!(tr_resp.status(), StatusCode::OK);
        assert_eq!(
            tr_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let tr_value: serde_json::Value = serde_json::from_slice(tr_resp.body()).unwrap();
        assert_eq!(
            tr_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Çıkış")
        );

        let ru_req = Request::builder()
            .uri("https://frameui.localhost/i18n/ru.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &ru_req).status(),
            StatusCode::NOT_FOUND
        );
        let ru_resp = serve_ui_request(&registry, "ru", &ru_req);
        assert_eq!(ru_resp.status(), StatusCode::OK);
        let ru_value: serde_json::Value = serde_json::from_slice(ru_resp.body()).unwrap();
        assert_eq!(
            ru_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Выход")
        );

        let fr_req = Request::builder()
            .uri("https://frameui.localhost/i18n/fr.json")
            .body(Vec::new())
            .unwrap();
        for language in ["en", "es", "tr"] {
            assert_eq!(
                serve_ui_request(&registry, language, &fr_req).status(),
                StatusCode::NOT_FOUND
            );
        }
        let fr_resp = serve_ui_request(&registry, "fr", &fr_req);
        assert_eq!(fr_resp.status(), StatusCode::OK);
        assert_eq!(
            fr_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let fr_value: serde_json::Value = serde_json::from_slice(fr_resp.body()).unwrap();
        assert_eq!(
            fr_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Quitter")
        );

        let es_req = Request::builder()
            .uri("https://frameui.localhost/i18n/es.json")
            .body(Vec::new())
            .unwrap();
        for language in ["en", "tr", "zh-CN"] {
            assert_eq!(
                serve_ui_request(&registry, language, &es_req).status(),
                StatusCode::NOT_FOUND
            );
        }
        let es_resp = serve_ui_request(&registry, "es", &es_req);
        assert_eq!(es_resp.status(), StatusCode::OK);
        assert_eq!(
            es_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let es_value: serde_json::Value = serde_json::from_slice(es_resp.body()).unwrap();
        assert_eq!(
            es_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Salir")
        );

        let pt_req = Request::builder()
            .uri("https://frameui.localhost/i18n/pt-BR.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &pt_req).status(),
            StatusCode::NOT_FOUND
        );
        let pt_resp = serve_ui_request(&registry, "pt-BR", &pt_req);
        assert_eq!(pt_resp.status(), StatusCode::OK);
        assert_eq!(
            pt_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let pt_value: serde_json::Value = serde_json::from_slice(pt_resp.body()).unwrap();
        assert_eq!(
            pt_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Sair")
        );

        let fa_req = Request::builder()
            .uri("https://frameui.localhost/i18n/fa.json")
            .body(Vec::new())
            .unwrap();
        for language in ["en", "ar", "tr", "zh-CN"] {
            assert_eq!(
                serve_ui_request(&registry, language, &fa_req).status(),
                StatusCode::NOT_FOUND
            );
        }
        let fa_resp = serve_ui_request(&registry, "fa", &fa_req);
        assert_eq!(fa_resp.status(), StatusCode::OK);
        assert_eq!(
            fa_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let fa_value: serde_json::Value = serde_json::from_slice(fa_resp.body()).unwrap();
        assert_eq!(
            fa_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("خروج")
        );

        let prev_req = Request::builder()
            .uri("https://frameui.localhost/preview/item_0")
            .body(Vec::new())
            .unwrap();
        let prev_resp = serve_ui_request(&registry, "en", &prev_req);
        assert_eq!(prev_resp.status(), StatusCode::OK);
        assert_eq!(
            prev_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/gif"
        );
        assert_eq!(&prev_resp.body()[..], sample);

        // Verify `?mode=thumb&v=...` downscales a real PNG into a compact static JPEG with immutable caching.
        let png_path = dir.join("big.png");
        let img = RgbImage::from_fn(800, 450, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        img.save(&png_path).unwrap();
        let mut map2 = HashMap::new();
        map2.insert("thumb_test".to_string(), png_path.clone());
        registry.replace_all(map2);

        let thumb_req = Request::builder()
            .uri("https://frameui.localhost/preview/thumb_test?mode=thumb&v=1_1")
            .body(Vec::new())
            .unwrap();
        let thumb_resp = serve_ui_request(&registry, "en", &thumb_req);
        assert_eq!(thumb_resp.status(), StatusCode::OK);
        assert_eq!(
            thumb_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
        assert_eq!(
            thumb_resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );
        assert!(thumb_resp.body().starts_with(&[0xFF, 0xD8, 0xFF]));

        assert!(is_video_preview_path(Path::new("clip.mp4")));
        assert!(is_video_preview_path(Path::new("LOOP.WEBM")));
        assert!(!is_video_preview_path(Path::new("preview.jpg")));

        // Verify corrupt/empty `.mp4` returns `None` + 404 without dumping raw bytes as image.
        let fake_mp4 = dir.join("corrupt.mp4");
        fs::write(&fake_mp4, b"not-a-valid-mp4").unwrap();
        assert!(build_static_thumbnail_jpeg(&fake_mp4).is_none());
        let mut map3 = HashMap::new();
        map3.insert("vid_bad".to_string(), fake_mp4);
        registry.replace_all(map3);
        let bad_vid_req = Request::builder()
            .uri("https://frameui.localhost/preview/vid_bad?mode=thumb&v=1_1")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &bad_vid_req).status(),
            StatusCode::NOT_FOUND
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_jpeg_cover_from_local_mp4_when_available() {
        let Some(sample_str) = std::env::var_os("FRAME_TEST_VIDEO") else {
            return;
        };
        let sample = PathBuf::from(sample_str);
        if !sample.is_file() {
            return;
        }
        let jpeg = build_static_thumbnail_jpeg(&sample)
            .unwrap_or_else(|| panic!("video cover extraction failed for {}", sample.display()));
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(jpeg.len() > 2048);
    }
}
