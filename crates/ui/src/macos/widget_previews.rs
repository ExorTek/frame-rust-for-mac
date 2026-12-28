//! The Widgets tab's pictures on macOS: widgets drawn with sample readings, the app's typefaces,
//! and each display's desktop picture. Upstream's are in `protocol.rs` behind `cfg(windows)`.

use std::borrow::Cow;
use std::path::PathBuf;

use frame_widgets::config::{Config, Instance, Paths};
use frame_widgets::macos::preview::{self, Sitting};
use frame_widgets::macos::render::Renderer;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_foundation::{NSNumber, NSString};
use wry::RequestAsyncResponder;
use wry::http::{Request, Response, StatusCode, header};

use super::{PreviewRegistry, not_found, percent_decode};

/// A display's desktop picture as sent, by the file and its time: the file it comes from is up to
/// 5K, and reading and shrinking it each time held the window for seconds.
type DeskPicture = (PathBuf, Option<std::time::SystemTime>, Vec<u8>);

thread_local! {
    /// Kept between previews, as the typefaces it has read are most of the work.
    static RENDERER: std::cell::RefCell<Option<Renderer>> = const { std::cell::RefCell::new(None) };
    static DESKS: std::cell::RefCell<std::collections::HashMap<String, DeskPicture>> =
        std::cell::RefCell::default();
    /// Pictures already drawn, by everything that makes them: the library asks for all 119 each
    /// time it opens, and drawing them again held the window.
    static DRAWN: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>> =
        std::cell::RefCell::default();
}

/// Most pictures kept in `DRAWN`; a few MB of PNGs.
const MAX_DRAWN: usize = 400;

type Job = Box<dyn FnOnce() + Send>;

/// The one thread that draws the tab's pictures, so that the window never waits for them. Its
/// renderer and kept pictures are its own (`thread_local`).
static WORKER: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Job>>> =
    std::sync::OnceLock::new();

/// Runs `job` on the drawing thread, started at the first job.
fn on_worker(job: Job) {
    let sender = WORKER.get_or_init(|| {
        let (sender, jobs) = std::sync::mpsc::channel::<Job>();
        let started = std::thread::Builder::new()
            .name("frame-widget-previews".into())
            .spawn(move || {
                for job in jobs {
                    job();
                }
            });
        if let Err(err) = started {
            tracing::warn!("widget previews thread: {err}");
        }
        std::sync::Mutex::new(sender)
    });
    if let Ok(sender) = sender.lock() {
        let _ = sender.send(job);
    }
}

/// Gives the previews' memory back; called while no window is open.
pub(crate) fn forget_renderer() {
    // Only once the thread is there: asking it to forget must not start it.
    if WORKER.get().is_some() {
        on_worker(Box::new(|| {
            RENDERER.with_borrow_mut(|renderer| *renderer = None);
            DESKS.with_borrow_mut(std::collections::HashMap::clear);
            DRAWN.with_borrow_mut(std::collections::HashMap::clear);
        }));
    }
}

/// Takes the tab's widget pictures and the desktop picture off the main thread: drawing 119
/// widgets for the library held the window for seconds. Gives back what it does not serve.
pub(crate) fn serve_async(
    previews: &PreviewRegistry,
    language: &str,
    request: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
) -> Option<(Request<Vec<u8>>, RequestAsyncResponder)> {
    let path = request.uri().path().trim_start_matches('/');
    let query = request.uri().query().map(str::to_string);
    if let Some((id, instance)) = path
        .strip_prefix("widget/")
        .map(|id| (id, false))
        .or_else(|| path.strip_prefix("widget-instance/").map(|id| (id, true)))
    {
        let (id, previews, language) = (percent_decode(id), previews.clone(), language.to_string());
        on_worker(Box::new(move || {
            let response = serve_widget(&previews, &id, instance, query.as_deref(), &language);
            responder.respond(response);
        }));
        return None;
    }
    if path == "widget-desk" {
        let monitor = monitor_of(query.as_deref());
        // `NSScreen` is read here, on the main thread; the file is read on the drawing thread.
        let picture = desktop_picture(&monitor);
        on_worker(Box::new(move || {
            responder.respond(desk_response(&monitor, picture));
        }));
        return None;
    }
    Some((request, responder))
}

/// Answers the widget paths of the tab, or `None` for any other path.
pub(super) fn serve(
    previews: &PreviewRegistry,
    path: &str,
    query: Option<&str>,
    language: &str,
) -> Option<Response<Cow<'static, [u8]>>> {
    if let Some(id) = path.strip_prefix("widget/") {
        return Some(serve_widget(
            previews,
            &percent_decode(id),
            false,
            query,
            language,
        ));
    }
    if let Some(id) = path.strip_prefix("widget-instance/") {
        return Some(serve_widget(
            previews,
            &percent_decode(id),
            true,
            query,
            language,
        ));
    }
    if let Some(family) = path.strip_prefix("widget-font/") {
        return Some(serve_font(&percent_decode(family)));
    }
    (path == "widget-desk").then(|| serve_desk(query))
}

fn file(bytes: Vec<u8>, kind: &str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, kind)
        // The address changes with the contents.
        .header(header::CACHE_CONTROL, "private, max-age=600")
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

/// A widget drawn with sample readings: one of the library, or one on the desktop with its
/// settings. `s` in the query is its size, `v` changes when it does.
fn serve_widget(
    previews: &PreviewRegistry,
    id: &str,
    instance: bool,
    query: Option<&str>,
    language: &str,
) -> Response<Cow<'static, [u8]>> {
    let Some(data) = previews.widgets_data.read().ok().and_then(|d| d.clone()) else {
        return not_found("No widgets folder");
    };
    let paths = Paths::in_data_folder(&data);
    // The query holds the size and, for one on the desktop, `v` that changes with its settings.
    let key = format!("{instance}|{id}|{language}|{}", query.unwrap_or_default());
    if let Some(png) = DRAWN.with_borrow(|drawn| drawn.get(&key).cloned()) {
        return file(png, "image/png");
    }
    let shown = if instance {
        let config: Config = frame_widgets::config::load(&paths.config);
        match config.instances.into_iter().find(|i| i.id == id) {
            Some(found) => found,
            None => return not_found("No such widget"),
        }
    } else {
        Instance {
            widget: id.to_string(),
            ..Instance::default()
        }
    };
    let ids = std::iter::once(shown.widget.clone()).collect();
    let library = frame_widgets::library::Library::only(&paths.folder, &ids);
    let Some(entry) = library.entries.get(&shown.widget) else {
        return not_found("No such widget");
    };
    let scale = query
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("s=")))
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.1, 3.0);
    let drawn = RENDERER.with_borrow_mut(|kept| {
        if kept.is_none() {
            *kept = Renderer::new().ok();
        }
        let renderer = kept.as_mut().ok_or("Core Graphics is not available")?;
        // The wallpaper behind glass comes with the desktop's glass (Phase W2).
        let sitting = Sitting {
            language: language.to_string(),
            ..Default::default()
        };
        let picture = preview::draw(renderer, entry, &shown, scale, &sitting)?;
        // ImageIO writes the PNG; the PNG crate held the window for long in a debug build.
        if let Some(png) = frame_widgets::macos::picture::png_rgba(
            picture.width(),
            picture.height(),
            picture.as_raw(),
        ) {
            return Ok(png);
        }
        let mut png = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(png.into_inner())
    });
    match drawn {
        Ok(png) => {
            DRAWN.with_borrow_mut(|drawn| {
                if drawn.len() >= MAX_DRAWN {
                    drawn.clear();
                }
                drawn.insert(key, png.clone());
            });
            file(png, "image/png")
        }
        Err(err) => {
            tracing::warn!("widget preview {id}: {err}");
            not_found("Could not draw")
        }
    }
}

/// One of the app's typefaces, for the list to choose from.
fn serve_font(family: &str) -> Response<Cow<'static, [u8]>> {
    match frame_widgets::fonts::files(family).and_then(|files| files.first()) {
        Some(bytes) => file(bytes.to_vec(), "font/ttf"),
        None => not_found("No such font"),
    }
}

/// The desktop picture macOS shows on the display `m` of the query (its display id).
fn desktop_picture(monitor: &str) -> Option<PathBuf> {
    let mtm = MainThreadMarker::new()?;
    let key = NSString::from_str("NSScreenNumber");
    let screen = NSScreen::screens(mtm).iter().find(|screen| {
        screen
            .deviceDescription()
            .objectForKey(&key)
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|number| number.as_u32().to_string() == monitor)
    })?;
    let url = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen)?;
    url.isFileURL()
        .then(|| url.path().map(|p| PathBuf::from(p.to_string())))
        .flatten()
}

/// The picture at `path`, at most 2560 pixels wide or high, as a JPEG. ImageIO first: it decodes a
/// JPEG at the size wanted, in tens of milliseconds where decoding it whole took seconds.
fn desk_jpeg(path: &std::path::Path) -> Option<Vec<u8>> {
    use frame_widgets::macos::picture;
    if let Some(jpeg) = picture::thumbnail(path, 2560).and_then(|small| picture::jpeg(&small, 0.9))
    {
        return Some(jpeg);
    }
    let reader = image::ImageReader::open(path).ok()?;
    let picture = reader.with_guessed_format().ok()?.decode().ok()?;
    let large = picture.width() > 2560 || picture.height() > 2560;
    // `thumbnail` averages boxes of pixels: far quicker than a filter, and as good when shrinking.
    let picture = if large {
        picture.thumbnail(2560, 2560)
    } else {
        picture
    };
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&picture.into_rgb8())
        .ok()?;
    Some(jpeg.into_inner())
}

/// The display id (`m`) of a desktop picture's query.
fn monitor_of(query: Option<&str>) -> String {
    query
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("m=")))
        .map(percent_decode)
        .unwrap_or_default()
}

/// What a display shows under the widgets, for the tab's picture of the desktop.
fn serve_desk(query: Option<&str>) -> Response<Cow<'static, [u8]>> {
    let monitor = monitor_of(query);
    let picture = desktop_picture(&monitor);
    desk_response(&monitor, picture)
}

/// The desktop picture `picture` of `monitor` as a JPEG, kept while the file stays the same.
fn desk_response(monitor: &str, picture: Option<PathBuf>) -> Response<Cow<'static, [u8]>> {
    let made = picture.and_then(|path| {
        let time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let kept = DESKS.with_borrow(|desks| {
            desks
                .get(monitor)
                .filter(|(p, t, _)| *p == path && *t == time)
                .map(|(_, _, jpeg)| jpeg.clone())
        });
        if kept.is_some() {
            return kept;
        }
        let jpeg = desk_jpeg(&path)?;
        DESKS
            .with_borrow_mut(|desks| desks.insert(monitor.to_string(), (path, time, jpeg.clone())));
        Some(jpeg)
    });
    match made {
        Some(jpeg) => file(jpeg, "image/jpeg"),
        None => not_found("No desktop picture"),
    }
}
