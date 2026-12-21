//! macOS desktop commands.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, DesktopHostConfig, WallpaperWindow};
use frame_render::{
    GpuContext, GpuContextConfig, ImageFit, ImageSurface, ImageWallpaper, RenderError, wgpu,
};

use crate::{parse_opt_u64_flag, parse_str_flag};

const USAGE: &str =
    "usage: frame-tools run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]";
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

    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);
    ctrlc::set_handler(move || stop_handler.store(true, Ordering::Release))
        .map_err(|e| format!("failed to install Ctrl-C handler: {e}"))?;

    // `surfaces` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = DesktopHost::new(DesktopHostConfig {
        target_monitor: parse_str_flag(args, "--monitor").map(str::to_string),
        ..DesktopHostConfig::default()
    })
    .map_err(|e| e.to_string())?;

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

    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if max_seconds.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
        let events = host.poll_events(false).map_err(|e| e.to_string())?;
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
            if let Some(window) = find(&host, &monitor.device_name) {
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
        thread::sleep(POLL);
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
