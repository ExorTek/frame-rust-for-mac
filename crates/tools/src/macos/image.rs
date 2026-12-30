//! Still image wallpapers (`run-image`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use frame_desktop_host::DesktopHost;
use frame_render::{
    GpuContext, GpuContextConfig, ImageFit, ImagePlacement, ImageSurface, ImageWallpaper,
    RenderError,
};

use crate::parse_str_flag;

use super::gpu::{
    GpuBundle, RebuildBudget, ShareMode, StaleLayers, configure, create_surface, current, find,
    recover, scene_targets, target_format,
};
use super::run::{
    AddedMusic, POLL, Reveal, RunOptions, open_host, print_monitors, run_until_stopped,
};
use super::span::DrawInto;

const USAGE: &str =
    "usage: frame-tools run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]";
/// Wait of a still image once every display has drawn. A display change or a stop ends it early.
const IMAGE_IDLE_WAIT: Duration = Duration::from_secs(5);
/// Wait of a still image with added music, so that the music follows pause and mute rules soon.
const IMAGE_MUSIC_WAIT: Duration = Duration::from_millis(500);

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

    let placement = ImagePlacement {
        fit,
        ..ImagePlacement::default()
    };
    run_image(&path, placement, &RunOptions::from_args(args))
}

pub(super) fn run_image(
    path: &Path,
    placement: ImagePlacement,
    options: &RunOptions,
) -> Result<(), String> {
    if options.span {
        return run_image_span(path, placement, options);
    }
    let stop = options.stop_flag()?;
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, false)?;
    let mut music = AddedMusic::start(options);
    // A still image never pauses; only added music follows the pause rules.
    host.set_pause_sampling(music.is_some());
    let mut bundle = Some(ImageBundle::build(&host, path)?);

    println!(
        "Image wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        current(&mut bundle)?.surfaces.len()
    );
    print_monitors(&host);

    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut stale_layers = StaleLayers::default();
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        let rebuilt = recover(
            &mut bundle,
            |b| b.gpu.is_device_lost(),
            || ImageBundle::build(host, path),
            &mut budget,
            Instant::now(),
        )?;
        let ImageBundle {
            surfaces,
            wallpaper,
            gpu,
        } = current(&mut bundle)?;
        if rebuilt {
            stale_layers.mark(surfaces.keys().cloned());
        }
        for name in &events.topology_diff.removed {
            surfaces.remove(name);
        }
        for monitor in &events.topology_diff.updated {
            if let Some((surface, dirty)) = surfaces.get_mut(&monitor.device_name) {
                surface.resize(gpu, monitor.bounds.width(), monitor.bounds.height());
                *dirty = true;
            }
        }
        for monitor in &events.topology_diff.added {
            if let Some(window) = find(host, &monitor.device_name) {
                let surface = create_surface(gpu.instance(), window)?;
                let surface = configure(gpu, surface, window)?;
                surfaces.insert(monitor.device_name.clone(), (surface, true));
            }
        }
        for (surface, dirty) in surfaces.values_mut() {
            if *dirty {
                *dirty = !surface
                    .present(gpu, wallpaper, placement)
                    .map_err(|e: RenderError| e.to_string())?;
            }
        }
        let drawn = surfaces.values().all(|(_, dirty)| !*dirty);
        reveal.update(host, drawn);
        stale_layers.sweep(host, |name| surfaces.get(name).map(|(_, dirty)| !*dirty));
        let idle_wait = if let Some(music) = music.as_mut() {
            music.update(events);
            IMAGE_MUSIC_WAIT
        } else {
            IMAGE_IDLE_WAIT
        };
        Ok(if drawn { idle_wait } else { POLL })
    })
}

/// The GPU state of [`run_image`], built again after a device loss.
struct ImageBundle {
    // Fields drop in order: the surfaces and the image go before the device.
    /// One entry per monitor: the surface and whether it still needs a frame.
    surfaces: HashMap<String, (ImageSurface, bool)>,
    wallpaper: ImageWallpaper,
    gpu: GpuContext,
}

impl ImageBundle {
    /// One GPU context, a surface per display of `host` and the image at `path`.
    fn build(host: &DesktopHost, path: &Path) -> Result<Self, String> {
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

        let mut surfaces = HashMap::new();
        for (name, surface) in raw {
            let window = find(host, &name).ok_or("window disappeared during setup")?;
            surfaces.insert(name, (configure(&gpu, surface, window)?, true));
        }
        let format = surfaces
            .values()
            .next()
            .map(|(s, _)| s.format())
            .ok_or("no monitor surface")?;
        let wallpaper = ImageWallpaper::load(&gpu, path, format).map_err(|e| e.to_string())?;
        Ok(Self {
            surfaces,
            wallpaper,
            gpu,
        })
    }
}

/// A still image across every display (span mode): drawn once into the shared picture, then
/// copied to each display. Displays are redrawn only after a change.
fn run_image_span(
    path: &Path,
    placement: ImagePlacement,
    options: &RunOptions,
) -> Result<(), String> {
    let build = |host: &DesktopHost| -> Result<GpuBundle<ImageWallpaper>, String> {
        let (gpu, targets) = scene_targets(host)?;
        let wallpaper = ImageWallpaper::load(&gpu, path, target_format(&targets)?)
            .map_err(|e| e.to_string())?;
        let share = ShareMode {
            span: true,
            unscaled: false,
        };
        GpuBundle::new(gpu, targets, wallpaper, host, share)
    };
    let stop = options.stop_flag()?;
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, false)?;
    let mut music = AddedMusic::start(options);
    host.set_pause_sampling(music.is_some());
    let mut bundle = Some(build(&host)?);
    println!(
        "Image wallpaper `{}` spanning {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        current(&mut bundle)?.targets.len()
    );
    print_monitors(&host);

    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut stale_layers = StaleLayers::default();
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        let rebuilt = recover(
            &mut bundle,
            |b| b.gpu.is_device_lost(),
            || build(host),
            &mut budget,
            Instant::now(),
        )?;
        let bundle = current(&mut bundle)?;
        if rebuilt {
            stale_layers.mark(bundle.targets.keys().cloned());
        }
        bundle.sync(host, events)?;
        bundle.draw(
            |_, t| !t.drawn,
            |image, gpu, into| match into {
                DrawInto::Canvas(canvas) => {
                    canvas.draw_image(gpu, image, placement);
                    Ok(())
                }
                DrawInto::Display(surface) => {
                    frame_render::macos::span::present_image(gpu, surface, image, placement)
                }
            },
        )?;
        let drawn = bundle.targets.values().all(|t| t.drawn);
        reveal.update(host, drawn);
        stale_layers.sweep(host, |name| bundle.targets.get(name).map(|t| t.drawn));
        let idle_wait = if let Some(music) = music.as_mut() {
            music.update(events);
            IMAGE_MUSIC_WAIT
        } else {
            IMAGE_IDLE_WAIT
        };
        Ok(if drawn { idle_wait } else { POLL })
    })
}
