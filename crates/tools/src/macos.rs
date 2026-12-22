//! macOS desktop commands.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{
    CursorSnapshot, DesktopHost, DesktopHostConfig, FullscreenPauseScope, HostFrameEvents,
    PausePolicy, WallpaperWindow,
};
use frame_render::{
    GpuContext, GpuContextConfig, ImageFit, ImageSurface, ImageWallpaper, RenderError, wgpu,
};

use frame_scene::{AppSettings, WallpaperProject, WallpaperType};
use frame_video::{
    MPV_END_FILE_REASON_ERROR, MpvEventKind, MpvLibrary, VideoPlayer, VideoPlayerConfig,
    VideoScaleMode,
};
use frame_web::{WebWallpaperConfig, WebWallpaperView};

use crate::{build_pause_policy, parse_opt_u64_flag, parse_str_flag};

const USAGE: &str =
    "usage: frame-tools run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]";
const VIDEO_USAGE: &str = "usage: frame-tools run-video <file> [--scale fill|fit|stretch|center] \
     [--seconds N] [--monitor ID] [--unmute] [--volume 0..100]";
const WALLPAPER_USAGE: &str = "usage: frame-tools run-wallpaper [<file-or-folder>] \
     [--monitor ID] [--volume 0..100] [--mute|--unmute] [--config FILE] [--ready-event NAME] \
     [--exit-on-stdin-eof] [--seconds N]";
/// Line printed on stdout once the first frame is up (the supervisor waits for it).
const READY_LINE: &str = "frame-ready";
/// A hidden wallpaper is revealed after this long even without a first frame.
const REVEAL_TIMEOUT: Duration = Duration::from_secs(5);
/// Event poll interval; nothing is drawn between changes.
const POLL: Duration = Duration::from_millis(100);
/// Faster interval for a running web wallpaper, which follows the cursor.
const WEB_POLL: Duration = Duration::from_millis(33);

/// Shows a still image behind the desktop icons on every display until Ctrl-C.
pub(crate) fn cmd_run_image(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or(USAGE)?;
    if !path.is_file() {
        return Err(format!("image not found: {}", path.display()));
    }
    let fit = match parse_str_flag(args, "--scale") {
        None | Some("fill") => ImageFit::Fill,
        Some("fit") => ImageFit::Fit,
        Some("stretch") => ImageFit::Stretch,
        Some(other) => return Err(format!("unknown --scale `{other}`\n{USAGE}")),
    };

    run_image(&path, fit, &RunOptions::from_args(args))
}

fn run_image(path: &Path, fit: ImageFit, options: &RunOptions) -> Result<(), String> {
    let stop = options.stop_flag()?;
    // `surfaces` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options)?;

    let config = GpuContextConfig::default();
    let instance = GpuContext::create_instance(config);
    let mut raw = Vec::new();
    for window in host.windows() {
        raw.push((
            window.monitor().device_name.clone(),
            create_surface(&instance, window)?,
        ));
    }
    let first = raw.first().map(|(_, s)| s);
    let gpu = GpuContext::new(instance, first, config).map_err(|e| e.to_string())?;

    // One entry per monitor: the surface and whether it still needs a frame.
    let mut surfaces: HashMap<String, (ImageSurface, bool)> = HashMap::new();
    for (name, surface) in raw {
        let window = find(&host, &name).ok_or("window disappeared during setup")?;
        surfaces.insert(name, (configure(&gpu, surface, window)?, true));
    }
    let format = surfaces
        .values()
        .next()
        .map(|(s, _)| s.format())
        .ok_or("no monitor surface")?;
    let wallpaper = ImageWallpaper::load(&gpu, path, format).map_err(|e| e.to_string())?;

    println!(
        "Image wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        surfaces.len()
    );
    print_monitors(&host);

    let mut reveal = Reveal::new(options);
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        for name in &events.topology_diff.removed {
            surfaces.remove(name);
        }
        for monitor in &events.topology_diff.updated {
            if let Some((surface, dirty)) = surfaces.get_mut(&monitor.device_name) {
                surface.resize(&gpu, monitor.bounds.width(), monitor.bounds.height());
                *dirty = true;
            }
        }
        for monitor in &events.topology_diff.added {
            if let Some(window) = find(host, &monitor.device_name) {
                let surface = create_surface(gpu.instance(), window)?;
                let surface = configure(&gpu, surface, window)?;
                surfaces.insert(monitor.device_name.clone(), (surface, true));
            }
        }
        for (surface, dirty) in surfaces.values_mut() {
            if *dirty {
                *dirty = !surface
                    .present(&gpu, &wallpaper, fit)
                    .map_err(|e: RenderError| e.to_string())?;
            }
        }
        reveal.update(host, surfaces.values().all(|(_, dirty)| !*dirty));
        Ok(POLL)
    })
}

/// Options shared by the image and video runners.
struct RunOptions {
    monitor: Option<String>,
    max_seconds: Option<u64>,
    /// Start transparent, then reveal and print [`READY_LINE`].
    announce_ready: bool,
    /// Stop when stdin closes, so a worker never outlives the UI that started it.
    exit_on_stdin_eof: bool,
    pause_policy: PausePolicy,
}

impl RunOptions {
    fn from_args(args: &[String]) -> Self {
        Self {
            monitor: parse_str_flag(args, "--monitor").map(str::to_string),
            max_seconds: parse_opt_u64_flag(args, "--seconds"),
            announce_ready: parse_str_flag(args, "--ready-event").is_some(),
            exit_on_stdin_eof: args.iter().any(|a| a == "--exit-on-stdin-eof"),
            pause_policy: PausePolicy::default(),
        }
    }

    fn stop_flag(&self) -> Result<Arc<AtomicBool>, String> {
        let stop = stop_on_ctrl_c()?;
        if self.exit_on_stdin_eof {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                // Returns on EOF or on a read error; both mean the parent is gone.
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                stop.store(true, Ordering::Release);
            });
        }
        Ok(stop)
    }
}

/// Reveals transparent windows once every display has drawn, then tells the parent.
struct Reveal {
    since: Option<Instant>,
}

impl Reveal {
    fn new(options: &RunOptions) -> Self {
        Self {
            since: options.announce_ready.then(Instant::now),
        }
    }

    fn pending(&self) -> bool {
        self.since.is_some()
    }

    fn update(&mut self, host: &DesktopHost, drawn: bool) {
        if self
            .since
            .is_some_and(|since| drawn || since.elapsed() >= REVEAL_TIMEOUT)
        {
            host.reveal_windows();
            println!("{READY_LINE}");
            self.since = None;
        }
    }
}

/// Sets the returned flag on Ctrl-C.
fn stop_on_ctrl_c() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);
    ctrlc::set_handler(move || stop_handler.store(true, Ordering::Release))
        .map_err(|e| format!("failed to install Ctrl-C handler: {e}"))?;
    Ok(stop)
}

fn open_host(options: &RunOptions) -> Result<DesktopHost, String> {
    DesktopHost::new(DesktopHostConfig {
        target_monitor: options.monitor.clone(),
        start_hidden: options.announce_ready,
        pause_policy: options.pause_policy.clone(),
        ..DesktopHostConfig::default()
    })
    .map_err(|e| e.to_string())
}

fn print_monitors(host: &DesktopHost) {
    for window in host.windows() {
        let m = window.monitor();
        println!(
            "  [{}] {}x{} at ({}, {}), primary: {}",
            m.device_name,
            m.bounds.width(),
            m.bounds.height(),
            m.bounds.left,
            m.bounds.top,
            m.is_primary
        );
    }
}

/// Pumps the desktop host until Ctrl-C or `max_seconds`, calling `tick` after every poll.
/// `tick` returns how long to wait until the next one.
fn run_until_stopped(
    host: &mut DesktopHost,
    stop: &AtomicBool,
    max_seconds: Option<u64>,
    mut tick: impl FnMut(&DesktopHost, &HostFrameEvents) -> Result<Duration, String>,
) -> Result<(), String> {
    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if max_seconds.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
        let events = host.poll_events(false).map_err(|e| e.to_string())?;
        let wait = tick(host, &events)?;
        host.wait_for_events(wait);
    }
    Ok(())
}

/// Plays a video or GIF in a loop behind the desktop icons on every display until Ctrl-C.
pub(crate) fn cmd_run_video(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or(VIDEO_USAGE)?;
    if !path.is_file() {
        return Err(format!("video not found: {}", path.display()));
    }
    // Absolute, so that mpv cannot read a file name as a protocol.
    let path = path
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let scale_mode = match parse_str_flag(args, "--scale") {
        None => VideoScaleMode::Fill,
        Some(raw) => VideoScaleMode::parse(raw)
            .ok_or_else(|| format!("unknown --scale `{raw}`\n{VIDEO_USAGE}"))?,
    };
    let volume = match parse_str_flag(args, "--volume") {
        None => 50.0,
        Some(raw) => raw
            .parse::<f64>()
            .ok()
            .filter(|v| (0.0..=100.0).contains(v))
            .ok_or_else(|| format!("--volume must be 0..100, got `{raw}`"))?,
    };
    let unmute = args.iter().any(|a| a == "--unmute");
    let config = VideoPlayerConfig {
        scale_mode,
        volume,
        ..VideoPlayerConfig::default()
    };
    run_video(&path, &config, unmute, &RunOptions::from_args(args))
}

fn run_video(
    path: &Path,
    config: &VideoPlayerConfig,
    unmute: bool,
    options: &RunOptions,
) -> Result<(), String> {
    let lib = MpvLibrary::load(None).map_err(|e| e.to_string())?;

    let stop = options.stop_flag()?;
    // `players` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options)?;
    let mut players: HashMap<String, VideoPlayer> = HashMap::new();
    for window in host.windows() {
        let player = start_player(&lib, window, path, config)?;
        players.insert(window.monitor().device_name.clone(), player);
    }
    route_audio(&host, &mut players, unmute)?;

    println!(
        "Video wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        players.len()
    );
    print_monitors(&host);

    let mut reported = HashSet::new();
    let mut reveal = Reveal::new(options);
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        for name in &events.topology_diff.removed {
            players.remove(name);
        }
        for monitor in &events.topology_diff.updated {
            if let Some(player) = players.get(&monitor.device_name) {
                player.resize(monitor.bounds.width(), monitor.bounds.height());
            }
        }
        for monitor in &events.topology_diff.added {
            if let Some(window) = find(host, &monitor.device_name) {
                let player = start_player(&lib, window, path, config)?;
                players.insert(monitor.device_name.clone(), player);
            }
        }
        if !events.topology_diff.is_empty() {
            route_audio(host, &mut players, unmute)?;
        }
        for (name, player) in &players {
            for event in player.drain_events_detailed() {
                if let MpvEventKind::EndFile { reason, error } = event
                    && reason == MPV_END_FILE_REASON_ERROR
                {
                    return Err(format!("mpv could not play the file (error {error})"));
                }
            }
            // Report the decoder once playback has started.
            if !reported.contains(name) {
                let stats = player.query_stats();
                if stats.estimated_fps.is_some() {
                    println!(
                        "  [{name}] codec: {}, hwdec: {}",
                        stats.video_codec.as_deref().unwrap_or("?"),
                        stats.active_hwdec.as_deref().unwrap_or("?")
                    );
                    reported.insert(name.clone());
                }
            }
        }
        // A player is paused only after its first frame has been revealed.
        if !reveal.pending() {
            for (name, player) in &mut players {
                player
                    .set_paused(is_paused(events, name))
                    .map_err(|e| e.to_string())?;
            }
        } else {
            let drawn = players
                .values()
                .all(|p| p.query_stats().video_width.is_some());
            reveal.update(host, drawn);
        }
        Ok(POLL)
    })
}

fn start_player(
    lib: &Arc<MpvLibrary>,
    window: &WallpaperWindow,
    path: &Path,
    config: &VideoPlayerConfig,
) -> Result<VideoPlayer, String> {
    let bounds = window.monitor().bounds;
    // The host owns the window and outlives the player (see `cmd_run_video`); removed windows stay
    // alive until the next `poll_events`, after their player has been dropped.
    let player =
        VideoPlayer::attach_to_window(lib, window, bounds.width(), bounds.height(), config.clone())
            .map_err(|e| e.to_string())?;
    player.load_file(path).map_err(|e| e.to_string())?;
    Ok(player)
}

/// With `--unmute`, exactly one player has sound: the primary display's, else any.
fn route_audio(
    host: &DesktopHost,
    players: &mut HashMap<String, VideoPlayer>,
    unmute: bool,
) -> Result<(), String> {
    if !unmute {
        return Ok(());
    }
    let owner = audio_owner(host, |name| players.contains_key(name));
    for (name, player) in players {
        player
            .set_muted(owner.as_ref() != Some(name))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The primary display among those with a player or view, else any of them.
fn audio_owner(host: &DesktopHost, has: impl Fn(&str) -> bool) -> Option<String> {
    host.windows()
        .iter()
        .map(WallpaperWindow::monitor)
        .filter(|m| has(&m.device_name))
        .max_by_key(|m| m.is_primary)
        .map(|m| m.device_name.clone())
}

fn is_paused(events: &HostFrameEvents, monitor: &str) -> bool {
    events
        .pause_states
        .get(monitor)
        .is_some_and(|reason| reason.is_paused())
}

/// Turns cursor samples into the mouse events of the web views.
#[derive(Default)]
struct Pointer {
    was_down: bool,
    /// The monitor and position of a press that started on the empty desktop.
    drag: Option<(String, i32, i32)>,
    last_sent: Option<(String, i32, i32, u8)>,
}

/// One mouse event for the view of `monitor`.
#[derive(Debug, PartialEq, Eq)]
struct PointerEvent {
    monitor: String,
    at: (i32, i32),
    kind: PointerKind,
}

#[derive(Debug, PartialEq, Eq)]
enum PointerKind {
    Move(u8),
    Button(bool),
}

impl Pointer {
    fn update(&mut self, cursor: Option<&CursorSnapshot>, down: bool) -> Vec<PointerEvent> {
        let mut events = Vec::new();
        let event = |monitor: &str, at, kind| PointerEvent {
            monitor: monitor.to_string(),
            at,
            kind,
        };
        let pressed = down && !self.was_down;
        self.was_down = down;
        if let Some(c) = cursor {
            let (x, y) = c.local_px;
            if pressed && c.over_desktop {
                // The page's hover target must be current before the button goes down.
                events.push(event(&c.monitor_device, (x, y), PointerKind::Move(0)));
                events.push(event(&c.monitor_device, (x, y), PointerKind::Button(true)));
                self.drag = Some((c.monitor_device.clone(), x, y));
            }
            if let Some(drag) = &mut self.drag
                && drag.0 == c.monitor_device
            {
                (drag.1, drag.2) = (x, y);
            }
            // Only the monitor that saw the press sees the button held.
            let buttons =
                u8::from(down && self.drag.as_ref().is_some_and(|d| d.0 == c.monitor_device));
            let sample = (c.monitor_device.clone(), x, y, buttons);
            if self.last_sent.as_ref() != Some(&sample) {
                events.push(event(&c.monitor_device, (x, y), PointerKind::Move(buttons)));
                self.last_sent = Some(sample);
            }
        }
        if !down && let Some((monitor, x, y)) = self.drag.take() {
            events.push(event(&monitor, (x, y), PointerKind::Button(false)));
        }
        events
    }
}

/// Where a web wallpaper lives and what every view of it is built from.
fn web_config(
    root: &Path,
    entry: &str,
    settings: &AppSettings,
    wallpaper_path: &Path,
    target_fps: u32,
    muted: bool,
) -> WebWallpaperConfig {
    let mut project = WallpaperProject::load_from_dir(root).ok();
    if let Some(project) = &mut project {
        for (key, value) in settings.property_overrides_for_path(wallpaper_path) {
            if let Some(property) = project.general.properties.get_mut(&key) {
                property.value = value;
            }
        }
    }
    WebWallpaperConfig {
        root_dir: root.to_path_buf(),
        entry_file: entry.to_string(),
        width: 0,
        height: 0,
        target_fps,
        project,
        muted,
        render_scale_percent: settings.render_scale_percent,
        high_perf_gpu: settings.high_perf_gpu,
    }
}

fn start_view(
    window: &WallpaperWindow,
    config: &WebWallpaperConfig,
    muted: bool,
) -> Result<WebWallpaperView, String> {
    let bounds = window.monitor().bounds;
    let config = WebWallpaperConfig {
        width: bounds.width(),
        height: bounds.height(),
        muted,
        ..config.clone()
    };
    WebWallpaperView::build_for_window(window, config).map_err(|e| e.to_string())
}

fn log_view_error(result: frame_web::Result<()>) {
    if let Err(e) = result {
        eprintln!("web wallpaper warning: {e}");
    }
}

/// Shows a web wallpaper behind the desktop icons; `config.muted` silences every display.
fn run_web(config: &WebWallpaperConfig, options: &RunOptions) -> Result<(), String> {
    let stop = options.stop_flag()?;
    // `views` is declared after `host`, so it is dropped before the windows it lives in.
    let mut host = open_host(options)?;
    let mut views: HashMap<String, WebWallpaperView> = HashMap::new();
    let owner = audio_owner(&host, |_| true);
    for window in host.windows() {
        let name = window.monitor().device_name.clone();
        let muted = config.muted || owner.as_ref() != Some(&name);
        views.insert(name, start_view(window, config, muted)?);
    }

    println!(
        "Web wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        config.root_dir.display(),
        views.len()
    );
    print_monitors(&host);

    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        for name in &events.topology_diff.removed {
            views.remove(name);
        }
        for monitor in &events.topology_diff.updated {
            if let Some(view) = views.get(&monitor.device_name) {
                log_view_error(view.resize(monitor.bounds.width(), monitor.bounds.height()));
            }
        }
        for monitor in &events.topology_diff.added {
            if let Some(window) = find(host, &monitor.device_name) {
                let view = start_view(window, config, true)?;
                views.insert(monitor.device_name.clone(), view);
            }
        }
        let owner = audio_owner(host, |name| views.contains_key(name));
        let revealed = !reveal.pending();
        for (name, view) in &mut views {
            // One view's failed script must not stop the other displays.
            log_view_error(view.pump_ipc());
            log_view_error(view.set_muted(config.muted || owner.as_ref() != Some(name)));
            log_view_error(view.set_paused(revealed && is_paused(events, name)));
        }
        for event in pointer.update(events.cursor.as_ref(), host.left_button_down()) {
            // A release always goes through, so no page is left with the button held.
            let release = event.kind == PointerKind::Button(false);
            let Some(view) = views
                .get(&event.monitor)
                .filter(|v| release || !v.is_paused())
            else {
                continue;
            };
            let (x, y) = event.at;
            log_view_error(match event.kind {
                PointerKind::Move(buttons) => view.forward_mouse_move(x, y, buttons),
                PointerKind::Button(down) => view.forward_mouse_button(x, y, down),
            });
        }
        reveal.update(host, views.values().all(WebWallpaperView::is_loaded));
        Ok(if events.all_monitors_paused() {
            POLL
        } else {
            WEB_POLL
        })
    })
}

fn find<'a>(host: &'a DesktopHost, name: &str) -> Option<&'a WallpaperWindow> {
    host.windows()
        .iter()
        .find(|w| w.monitor().device_name == name)
}

fn create_surface(
    instance: &wgpu::Instance,
    window: &WallpaperWindow,
) -> Result<wgpu::Surface<'static>, String> {
    // SAFETY: the host owns the window and outlives every surface (see `cmd_run_image`); removed
    // windows stay alive until the next `poll_events`, after their surface has been dropped.
    unsafe { GpuContext::create_surface_for_window(instance, window) }.map_err(|e| e.to_string())
}

fn configure(
    gpu: &GpuContext,
    surface: wgpu::Surface<'static>,
    window: &WallpaperWindow,
) -> Result<ImageSurface, String> {
    let bounds = window.monitor().bounds;
    ImageSurface::new(gpu, surface, bounds.width(), bounds.height()).map_err(|e| e.to_string())
}

/// What the macOS worker can show so far.
#[derive(Debug, PartialEq, Eq)]
enum Media {
    Image(PathBuf),
    Video(PathBuf),
    /// A web wallpaper: its folder and the entry page inside it.
    Web {
        root: PathBuf,
        entry: String,
    },
}

fn media_for_file(path: &Path) -> Option<Media> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => Some(Media::Image(path.to_path_buf())),
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "gif" => {
            Some(Media::Video(path.to_path_buf()))
        }
        _ => None,
    }
}

/// Picks the image or video behind `path`: a media file or a wallpaper project folder.
fn resolve_media(path: &Path) -> Result<Media, String> {
    let unsupported = |what: &str| format!("{what} wallpapers are not supported on macOS yet");
    // Absolute, so that mpv cannot read a file name as a protocol.
    let path = path
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    if !path.is_dir() {
        return media_for_file(&path).ok_or_else(|| unsupported("these"));
    }
    if frame_scene::is_stream_wallpaper_dir(&path) {
        return Err(unsupported("stream"));
    }
    let project = WallpaperProject::load_or_infer_from_dir(&path)
        .ok_or_else(|| format!("no wallpaper found in {}", path.display()))?;
    match project.wallpaper_type() {
        WallpaperType::Video | WallpaperType::Web => {}
        WallpaperType::Scene => return Err(unsupported("scene")),
        WallpaperType::Live2D => return Err(unsupported("Live2D")),
        _ => return Err(unsupported("these")),
    }
    let entry = project
        .resolve_entry_path(&path)
        .map_err(|e| e.to_string())?;
    if project.wallpaper_type() == WallpaperType::Web {
        return entry
            .strip_prefix(&path)
            .ok()
            .and_then(Path::to_str)
            .filter(|_| entry.is_file())
            .map(|relative| Media::Web {
                entry: relative.to_string(),
                root: path.clone(),
            })
            .ok_or_else(|| format!("no web page in {}", path.display()));
    }
    media_for_file(&entry)
        .filter(|_| entry.is_file())
        .ok_or_else(|| format!("no playable file in {}", path.display()))
}

/// Shows the given (or saved) wallpaper; this is the worker the manager UI starts.
pub(crate) fn cmd_run_wallpaper(args: &[String]) -> Result<(), String> {
    let config_path = parse_str_flag(args, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(AppSettings::default_path);
    let settings = AppSettings::load_or_default(&config_path)?;
    let mut options = RunOptions::from_args(args);
    if options.monitor.is_none() {
        let default = settings.resolved_default_monitor();
        if default != "default" {
            options.monitor = Some(default.to_string());
        }
    }
    let path = match args.first().filter(|a| !a.starts_with("--")) {
        Some(raw) => PathBuf::from(raw),
        None => settings
            .assignment_for_monitor(options.monitor.as_deref().unwrap_or("default"))
            .or_else(|| settings.monitors.values().next())
            .map(|a| a.wallpaper_path.clone())
            .ok_or(WALLPAPER_USAGE)?,
    };
    let media = resolve_media(&path)?;
    options.pause_policy = build_pause_policy(&settings, FullscreenPauseScope::PerMonitor);

    let volume =
        parse_opt_u64_flag(args, "--volume").map_or(settings.master_volume, |v| v.min(100) as u8);
    let unmute = volume > 0
        && !args.iter().any(|a| a == "--mute")
        && (args.iter().any(|a| a == "--unmute") || !settings.muted);
    let display = settings.display_override_for_path(&path);
    match media {
        Media::Image(file) => {
            let fit = match display.alignment.as_str() {
                "contain" | "center" => ImageFit::Fit,
                "stretch" => ImageFit::Stretch,
                _ => ImageFit::Fill,
            };
            run_image(&file, fit, &options)
        }
        Media::Video(file) => {
            let config = VideoPlayerConfig {
                scale_mode: VideoScaleMode::parse(&display.alignment)
                    .unwrap_or(VideoScaleMode::Fill),
                volume: f64::from(volume),
                speed: f64::from(display.playback_speed),
                ..VideoPlayerConfig::default()
            };
            run_video(&file, &config, unmute, &options)
        }
        Media::Web { root, entry } => {
            let fps = parse_opt_u64_flag(args, "--fps")
                .map_or(settings.target_fps, |v| v.min(240) as u32)
                .max(1);
            let config = web_config(&root, &entry, &settings, &path, fps, !unmute);
            run_web(&config, &options)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_is_chosen_by_extension() {
        let image = PathBuf::from("/w/a.PNG");
        let video = PathBuf::from("/w/a.gif");
        assert_eq!(media_for_file(&image), Some(Media::Image(image.clone())));
        assert_eq!(media_for_file(&video), Some(Media::Video(video.clone())));
        assert_eq!(media_for_file(Path::new("/w/scene.pkg")), None);
        assert_eq!(media_for_file(Path::new("/w/noext")), None);
    }

    #[test]
    fn a_click_on_the_desktop_reaches_the_page_and_is_released() {
        let cursor = |x, over_desktop| CursorSnapshot {
            monitor_device: "1".into(),
            screen_xy: (x, 0),
            local_px: (x, 0),
            normalized_xy: (0.0, 0.0),
            over_desktop,
        };
        let kinds = |events: Vec<PointerEvent>| events.into_iter().map(|e| e.kind).collect();
        let mut pointer = Pointer::default();
        let step = |pointer: &mut Pointer, c: CursorSnapshot, down| -> Vec<PointerKind> {
            kinds(pointer.update(Some(&c), down))
        };
        assert_eq!(
            step(&mut pointer, cursor(1, false), false),
            [PointerKind::Move(0)]
        );
        assert_eq!(
            step(&mut pointer, cursor(1, true), true),
            [
                PointerKind::Move(0),
                PointerKind::Button(true),
                PointerKind::Move(1)
            ]
        );
        assert_eq!(
            step(&mut pointer, cursor(2, false), false),
            [PointerKind::Move(0), PointerKind::Button(false)]
        );
        // A press on another window is not forwarded.
        assert_eq!(step(&mut pointer, cursor(2, false), true), []);
        step(&mut pointer, cursor(2, false), false);
        step(&mut pointer, cursor(2, true), true);
        // Dragging onto another monitor does not report the button as held there.
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..cursor(5, false)
        };
        assert_eq!(step(&mut pointer, other, true), [PointerKind::Move(0)]);
    }

    #[test]
    fn worker_flags_are_read() {
        let args: Vec<String> = [
            "x",
            "--monitor",
            "7",
            "--ready-event",
            "n",
            "--exit-on-stdin-eof",
        ]
        .map(String::from)
        .to_vec();
        let options = RunOptions::from_args(&args);
        assert_eq!(options.monitor.as_deref(), Some("7"));
        assert!(options.announce_ready && options.exit_on_stdin_eof);
    }
}
