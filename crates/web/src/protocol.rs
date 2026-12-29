//! Secure local custom-protocol asset server for WebView2 (`https://frame.localhost/...`),
//! avoiding `file://` CORS restrictions while blocking path traversal outside the wallpaper root.

#[cfg(any(windows, target_os = "macos"))]
use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

#[cfg(any(windows, target_os = "macos"))]
use wry::http::{Request, Response, StatusCode, header};

#[cfg(any(windows, target_os = "macos"))]
/// Custom URI scheme registered with WebView2 (`https://frame.localhost/...`).
pub const WALLPAPER_PROTOCOL_SCHEME: &str = "frame";

#[cfg(any(windows, target_os = "macos"))]
/// Builds the full entry URL for `relative_entry` (e.g. `"index.html"` -> `"https://frame.localhost/index.html"`).
#[must_use]
pub fn build_entry_url(relative_entry: &str) -> String {
    let clean = relative_entry
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_string();
    format!("https://{WALLPAPER_PROTOCOL_SCHEME}.localhost/{clean}")
}

#[cfg(any(windows, target_os = "macos"))]
/// Resolves an incoming HTTP request path safely under `root_dir` and returns an HTTP response.
#[must_use]
pub fn serve_local_asset(
    root_dir: &Path,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let raw_path = request.uri().path();
    let decoded = percent_decode(raw_path);
    let trimmed = decoded.trim_start_matches('/');
    let rel = if trimmed.is_empty() {
        "index.html"
    } else {
        trimmed
    };

    let Some(safe_path) = resolve_safe_path(root_dir, rel) else {
        return text_response(StatusCode::FORBIDDEN, "Forbidden path");
    };

    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    match read_asset(&safe_path, range) {
        Ok(asset) => {
            let mut response = Response::builder()
                .header(header::CONTENT_TYPE, guess_mime_type(&safe_path))
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CACHE_CONTROL, "public, max-age=3600")
                .header(header::ACCEPT_RANGES, "bytes");
            let body = match asset {
                Asset::Whole(bytes) => bytes,
                Asset::Part { bytes, start, size } => {
                    let last = start + bytes.len() as u64 - 1;
                    response = response.status(StatusCode::PARTIAL_CONTENT).header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{last}/{size}"),
                    );
                    bytes
                }
                Asset::OutOfRange { size } => {
                    response = response
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{size}"));
                    Vec::new()
                }
            };
            response.body(Cow::Owned(body)).unwrap_or_else(|_| {
                text_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error")
            })
        }
        Err(_) => text_response(StatusCode::NOT_FOUND, "Not found"),
    }
}

/// How much of a file a request without an end gets at once. A player asks for the rest as it goes,
/// so a long video is never in memory as a whole.
#[cfg(any(windows, target_os = "macos", test))]
const OPEN_RANGE_BYTES: u64 = 4 * 1024 * 1024;

/// What to send for a file of the wallpaper.
#[cfg(any(windows, target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum Asset {
    Whole(Vec<u8>),
    /// Never empty.
    Part {
        bytes: Vec<u8>,
        start: u64,
        size: u64,
    },
    OutOfRange {
        size: u64,
    },
}

#[cfg(any(windows, target_os = "macos", test))]
fn read_asset(path: &Path, range: Option<&str>) -> std::io::Result<Asset> {
    use std::io::{Read, Seek, SeekFrom};
    let Some((from, to)) = range.and_then(parse_range) else {
        return std::fs::read(path).map(Asset::Whole);
    };
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let (start, end) = match (from, to) {
        (Some(start), Some(last)) => (start, last.saturating_add(1).min(size)),
        (Some(start), None) => (start, start.saturating_add(OPEN_RANGE_BYTES).min(size)),
        (None, last_bytes) => (size.saturating_sub(last_bytes.unwrap_or(0)), size),
    };
    if start >= end {
        return Ok(Asset::OutOfRange { size });
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    file.take(end - start).read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Ok(Asset::OutOfRange { size });
    }
    Ok(Asset::Part { bytes, start, size })
}

/// The first and last byte of a `Range` header, or only the second for "the last n bytes". `None`
/// for what is not understood, several ranges among it: the answer is then the whole file, as the
/// standard has it.
#[cfg(any(windows, target_os = "macos", test))]
fn parse_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (from, to) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let number = |text: &str| match text.trim() {
        "" => Some(None),
        digits => digits.parse().ok().map(Some),
    };
    match (number(from)?, number(to)?) {
        (None, None) => None,
        (Some(from), Some(to)) if to < from => None,
        range => Some(range),
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn text_response(status: StatusCode, body: &'static str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Cow::Borrowed(body.as_bytes()))
        .expect("static HTTP response is valid")
}

/// Resolves `relative` under `root_dir`, rejecting any `..`, drive prefix, or root component.
#[must_use]
pub fn resolve_safe_path(root_dir: &Path, relative: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(relative).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(root_dir.join(clean))
}

/// Minimal percent-decoder for URL paths (handles `%20` spaces and UTF-8 sequences).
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

/// Maps common web wallpaper file extensions to accurate MIME types.
#[must_use]
pub fn guess_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("wasm") => "application/wasm",
        Some("glsl" | "vert" | "frag" | "txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_path_traversal_and_decodes_spaces() {
        let root = Path::new("C:/wallpapers/web1");
        assert_eq!(
            resolve_safe_path(root, "assets/bg image.png"),
            Some(PathBuf::from("C:/wallpapers/web1/assets/bg image.png"))
        );
        assert_eq!(resolve_safe_path(root, "../../Windows/win.ini"), None);
        assert_eq!(percent_decode("/my%20file%20name.js"), "/my file name.js");
        #[cfg(windows)]
        assert_eq!(
            build_entry_url(r".\sub\index.html"),
            "https://frame.localhost/sub/index.html"
        );
    }

    #[test]
    fn a_player_can_ask_for_any_part_of_a_file() {
        let path = std::env::temp_dir().join(format!("frame-range-{}.bin", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let part = |bytes: &[u8], start| Asset::Part {
            bytes: bytes.to_vec(),
            start,
            size: 10,
        };
        let whole = Asset::Whole(b"0123456789".to_vec());
        for (range, expected) in [
            (Some("bytes=0-"), part(b"0123456789", 0)),
            (Some("bytes=7-"), part(b"789", 7)),
            (Some("bytes=2-4"), part(b"234", 2)),
            (Some("bytes=8-99"), part(b"89", 8)),
            (Some("bytes=-3"), part(b"789", 7)),
            (Some("bytes=10-"), Asset::OutOfRange { size: 10 }),
            (Some("bytes=-0"), Asset::OutOfRange { size: 10 }),
        ] {
            assert_eq!(read_asset(&path, range).unwrap(), expected, "{range:?}");
        }
        for range in [
            None,
            Some("bytes=0-1,4-5"),
            Some("bytes=5-2"),
            Some("bytes=-"),
            Some("x"),
        ] {
            assert_eq!(read_asset(&path, range).unwrap(), whole, "{range:?}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_long_video_is_read_a_piece_at_a_time() {
        let path = std::env::temp_dir().join(format!("frame-long-{}.bin", std::process::id()));
        std::fs::File::create(&path)
            .and_then(|file| file.set_len(3 * OPEN_RANGE_BYTES))
            .unwrap();
        let Asset::Part { bytes, start, size } = read_asset(&path, Some("bytes=100-")).unwrap()
        else {
            panic!("a part")
        };
        assert_eq!((bytes.len() as u64, start), (OPEN_RANGE_BYTES, 100));
        assert_eq!(size, 3 * OPEN_RANGE_BYTES);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn maps_common_web_mime_types() {
        assert_eq!(
            guess_mime_type(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            guess_mime_type(Path::new("app.mjs")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            guess_mime_type(Path::new("shader.wasm")),
            "application/wasm"
        );
    }
}
