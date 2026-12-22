//! macOS desktop commands.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, DesktopHostConfig, HostFrameEvents, WallpaperWindow};
use frame_render::{
    GpuContext, GpuContextConfig, ImageFit, ImageSurface, ImageWallpaper, RenderError, wgpu,
};

use frame_video::{
    MPV_END_FILE_REASON_ERROR, MpvEventKind, MpvLibrary, VideoPlayer, VideoPlayerConfig,
    VideoScaleMode,
};

use crate::{parse_opt_u64_flag, parse_str_flag};

const USAGE: &str =
    "usage: frame-tools run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]";
const VIDEO_USAGE: &str = "usage: frame-tools run-video <file> [--scale fill|fit|stretch|center] \
     [--seconds N] [--monitor ID] [--unmute] [--volume 0..100]";
/// Event poll interval; nothing is drawn between changes.
const POLL: Duration = Duration::from_millis(100);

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
    let max_seconds = parse_opt_u64_flag(args, "--seconds");

    let stop = stop_on_ctrl_c()?;
    // `surfaces` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(args)?;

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
    let wallpaper = ImageWallpaper::load(&gpu, &path, format).map_err(|e| e.to_string())?;

    println!(
        "Image wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        surfaces.len()
    );
    print_monitors(&host);

    run_until_stopped(&mut host, &stop, max_seconds, |host, events| {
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
        Ok(())
    })
}

/// Sets the returned flag on Ctrl-C.
fn stop_on_ctrl_c() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);
    ctrlc::set_handler(move || stop_handler.store(true, Ordering::Release))
        .map_err(|e| format!("failed to install Ctrl-C handler: {e}"))?;
    Ok(stop)
}

fn open_host(args: &[String]) -> Result<DesktopHost, String> {
    DesktopHost::new(DesktopHostConfig {
        target_monitor: parse_str_flag(args, "--monitor").map(str::to_string),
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
fn run_until_stopped(
    host: &mut DesktopHost,
    stop: &AtomicBool,
    max_seconds: Option<u64>,
    mut tick: impl FnMut(&DesktopHost, &HostFrameEvents) -> Result<(), String>,
) -> Result<(), String> {
    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if max_seconds.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
        let events = host.poll_events(false).map_err(|e| e.to_string())?;
        tick(host, &events)?;
        thread::sleep(POLL);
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
    let max_seconds = parse_opt_u64_flag(args, "--seconds");
    let lib = MpvLibrary::load(None).map_err(|e| e.to_string())?;
    let config = VideoPlayerConfig {
        scale_mode,
        volume,
        ..VideoPlayerConfig::default()
    };

    let stop = stop_on_ctrl_c()?;
    // `players` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(args)?;
    let mut players: HashMap<String, VideoPlayer> = HashMap::new();
    for window in host.windows() {
        let player = start_player(&lib, window, &path, &config)?;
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
    run_until_stopped(&mut host, &stop, max_seconds, |host, events| {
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
                let player = start_player(&lib, window, &path, &config)?;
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
        Ok(())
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
    let owner = host
        .windows()
        .iter()
        .map(WallpaperWindow::monitor)
        .filter(|m| players.contains_key(&m.device_name))
        .max_by_key(|m| m.is_primary)
        .map(|m| m.device_name.clone());
    for (name, player) in players {
        player
            .set_muted(owner.as_ref() != Some(name))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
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
