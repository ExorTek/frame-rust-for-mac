//! Live2D wallpapers (`run-live2d`).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, FullscreenPauseScope};
use frame_render::{Live2DRenderer, SceneAlignment};
use frame_scene::AppSettings;

use crate::build_pause_policy;
use crate::live2d::{resolve_bg_image, resolve_clear_color, resolve_model3_path};

use super::frame_clock::FrameClock;
use super::gpu::{
    GpuBundle, RebuildBudget, SceneSetup, SceneTarget, ShareMode, StaleLayers, current, find,
    recover, scene_targets, target_format,
};
use super::pointer::{Pointer, PointerKind};
use super::run::{
    POLL, Reveal, RunOptions, icon_cover_after, open_host, print_monitors, run_until_stopped,
};
use super::scene::target_fps;
use super::span::DrawInto;
use super::video::is_paused;

const LIVE2D_USAGE: &str = "usage: frame-tools run-live2d <model3-or-dir> [--fps N] \
     [--seconds N] [--monitor ID]";
/// Renders a Live2D model behind the desktop icons on every display; it follows the cursor, and a
/// click on the empty desktop can trigger a tap motion. Motion sound is not played.
pub(super) fn run_live2d(setup: &SceneSetup<'_>, options: &RunOptions) -> Result<(), String> {
    let (model3_path, project) = resolve_model3_path(setup.path)?;
    let clear_color = resolve_clear_color(setup.settings_path, project.as_ref(), setup.settings);
    let bg_image = resolve_bg_image(setup.settings_path, project.as_ref(), setup.settings);
    // The whole character is shown unless the user chose another alignment.
    let alignment = setup
        .settings
        .explicit_display_override_for_path(setup.settings_path)
        .map_or(SceneAlignment::Contain, |d| {
            SceneAlignment::parse(&d.alignment)
        });
    let build = |host: &DesktopHost| -> Result<GpuBundle<Live2DRenderer>, String> {
        let (gpu, targets) = scene_targets(host)?;
        let format = target_format(&targets)?;
        let mut renderer =
            Live2DRenderer::load(&gpu, &model3_path, format, clear_color, bg_image.as_deref())
                .map_err(|e| e.to_string())?;
        renderer.set_alignment(alignment);
        let share = ShareMode {
            span: options.span,
            unscaled: alignment == SceneAlignment::Center,
        };
        GpuBundle::new(gpu, targets, renderer, host, share)
    };

    let stop = options.stop_flag()?;
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, true)?;
    let mut bundle = Some(build(&host)?);
    let b = current(&mut bundle)?;

    let report = b.renderer.report();
    println!(
        "Live2D wallpaper `{}` on {} monitor(s): drawables={}, textures={}, idle={}, tap={}, \
         physics={}. Press Ctrl-C to stop.",
        model3_path.display(),
        b.targets.len(),
        report.drawable_count,
        report.texture_count,
        report.idle_motion_count,
        report.tap_motion_count,
        report.has_physics,
    );
    print_monitors(&host);

    let frame = Duration::from_secs(1) / setup.fps.max(1);
    let speed = setup
        .settings
        .display_override_for_path(setup.settings_path)
        .playback_speed
        .clamp(0.25, 2.0);
    let mut last_frame: Option<Instant> = None;
    let mut clock = FrameClock::new(&host, setup.fps.max(1));
    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut stale_layers = StaleLayers::default();
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        let started = Instant::now();
        if !events.topology_diff.is_empty() {
            clock.relink(host);
        }
        let rebuilt = recover(
            &mut bundle,
            |b| b.gpu.is_device_lost(),
            || build(host),
            &mut budget,
            started,
        )?;
        let b = current(&mut bundle)?;
        if rebuilt {
            last_frame = None;
            stale_layers.mark(b.targets.keys().cloned());
        }
        b.sync(host, events)?;

        for event in pointer.update(
            events.cursor.as_ref(),
            host.left_button_down(),
            host.take_short_clicks(),
        ) {
            let Some(window) = find(host, &event.monitor) else {
                continue;
            };
            let bounds = window.monitor().bounds;
            let (x, y) = b.map(
                &event.monitor,
                (
                    event.at.0 as f32 / bounds.width().max(1) as f32,
                    event.at.1 as f32 / bounds.height().max(1) as f32,
                ),
            );
            let renderer = &mut b.renderer;
            match event.kind {
                // The model follows the cursor only over the desktop (see `Pointer`).
                PointerKind::Move(_) | PointerKind::Leave => renderer.set_mouse_norm(x, y),
                PointerKind::Button(true) if !is_paused(events, &event.monitor) => {
                    renderer.dispatch_cursor_down(x, y);
                }
                PointerKind::Button(_) => {}
            }
        }

        // A paused display still gets its first frame, so it is not left blank.
        // A display that shows none of the model gets no frame (REPORT PERF-05).
        let due = |name: &str, t: &SceneTarget| {
            !host.is_occluded(name) && (!t.drawn || !is_paused(events, name))
        };
        let wanted = b.targets.iter().any(|(name, t)| due(name, t));
        // Frames start on the display's refresh while the link fires (REPORT PERF-04).
        if wanted && !b.gpu.is_device_lost() && !clock.ready(frame, Instant::now()) {
            return Ok(clock.until_ready(frame, Instant::now()));
        }
        if wanted {
            let dt = last_frame.map_or(0.0, |last| (started - last).as_secs_f32());
            b.renderer.step(dt * speed);
            last_frame = Some(started);
        } else {
            last_frame = None;
        }
        let any_due = b.draw(due, |renderer, gpu, into| match into {
            DrawInto::Canvas(canvas) => {
                canvas.render_live2d(gpu, renderer);
                Ok(())
            }
            DrawInto::Display(surface) => surface.render_live2d_frame(gpu, renderer),
        })?;
        reveal.update(host, b.targets.values().all(|t| t.drawn));
        stale_layers.sweep(host, |name| b.targets.get(name).map(|t| t.drawn));
        Ok(if !any_due && !b.gpu.is_device_lost() {
            clock.idle();
            POLL
        } else {
            clock.after_frame(frame, Instant::now())
        })
    })
}

/// Shows a Live2D model behind the desktop icons on every display until Ctrl-C.
pub(crate) fn cmd_run_live2d(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or(LIVE2D_USAGE)?;
    let settings = AppSettings::load_or_default(&AppSettings::default_path())?;
    let mut options = RunOptions::from_args(args);
    options.pause_policy = build_pause_policy(&settings, FullscreenPauseScope::PerMonitor);
    options.icon_cover_after = icon_cover_after(settings.hide_desktop_icons_minutes);
    let setup = SceneSetup {
        path: &path,
        settings_path: &path,
        we_assets: None,
        settings: &settings,
        fps: target_fps(args, &settings),
    };
    run_live2d(&setup, &options)
}
