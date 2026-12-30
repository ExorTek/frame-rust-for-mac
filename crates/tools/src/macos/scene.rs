//! Wallpaper Engine scene wallpapers (`run-scene`).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, FullscreenPauseScope};
use frame_render::{SceneAlignment, SceneAssetSource, SceneQualityConfig, SceneRenderer};
use frame_scene::AppSettings;

use crate::{build_pause_policy, parse_opt_u64_flag, parse_str_flag};

use super::audio::{Feeds, SceneSound, plays_scene_sound};
use super::frame_clock::FrameClock;
use super::free_memory::{FreeMemoryPause, Step};
use super::gpu::{
    GpuBundle, RebuildBudget, SceneSetup, SceneTarget, ShareMode, StaleLayers, current, find,
    recover, scene_targets, target_format,
};
use super::pointer::{Pointer, PointerKind};
use super::run::{
    AddedMusic, POLL, Reveal, RunOptions, icon_cover_after, open_host, print_monitors,
    run_until_stopped,
};
use super::span::{DrawInto, Shared};
use super::video::is_paused;

const SCENE_USAGE: &str = "usage: frame-tools run-scene <scene-dir-or-pkg> [--fps N] \
     [--seconds N] [--monitor ID] [--we-assets DIR]";
/// Loads the scene for the displays of `host`; `span` draws one scene across all of them.
pub(super) fn build_scene(
    setup: &SceneSetup<'_>,
    host: &DesktopHost,
    span: bool,
) -> Result<GpuBundle<SceneRenderer>, String> {
    let (gpu, targets) = scene_targets(host)?;
    let format = target_format(&targets)?;
    let (mut max_w, mut max_h) = (1, 1);
    let mut backing_scale = f32::INFINITY;
    for window in host.windows() {
        let monitor = window.monitor();
        let bounds = monitor.bounds;
        (max_w, max_h) = (max_w.max(bounds.width()), max_h.max(bounds.height()));
        backing_scale = backing_scale.min(monitor.scale_factor());
    }

    let display = setup
        .settings
        .display_override_for_path(setup.settings_path);
    let share = ShareMode {
        span,
        unscaled: SceneAlignment::parse(&display.alignment) == SceneAlignment::Center,
    };
    let max_side = gpu.device().limits().max_texture_dimension_2d;
    if let Some(picture) =
        super::span::Picture::for_host(host, share.span, share.unscaled, max_side)
    {
        // The scene is laid out once for the whole picture.
        (max_w, max_h) = picture.size();
    }
    let mut quality = SceneQualityConfig::from_settings(setup.settings);
    quality.alignment = SceneAlignment::parse(&display.alignment);
    quality.color = frame_render::ColorAdjustments::from_display_override(&display);
    quality.zoom = display.zoom;
    quality.position = [display.position_x, display.position_y];
    let mut assets = SceneAssetSource::open(setup.path, setup.we_assets.as_deref())
        .map_err(|e| e.to_string())?;
    let overrides = setup
        .settings
        .property_overrides_for_path(setup.settings_path);
    if !overrides.is_empty() {
        assets = assets.with_user_property_overrides(overrides);
    }
    quality.scene_target_scale =
        authored_scale((max_w, max_h), backing_scale, authored_size(&assets));
    let renderer = SceneRenderer::load_for_viewport_with_quality(
        &gpu,
        &assets,
        format,
        Some((max_w, max_h)),
        quality,
    )
    .map_err(|e| e.to_string())?;
    drop(assets);
    renderer.run_script_gc();
    GpuBundle::new(gpu, targets, renderer, host, share)
}

/// The scene's own canvas size (`general.orthogonalprojection`), if the scene file gives one.
fn authored_size(assets: &SceneAssetSource) -> Option<(u32, u32)> {
    let doc = frame_scene::SceneDocument::parse_str(&assets.read_scene_json()?).ok()?;
    let projection = doc.general.orthogonalprojection?;
    (projection.width > 0 && projection.height > 0).then_some((projection.width, projection.height))
}

/// The size factor for a scene's full-frame target on a display of `physical` pixels. A scene
/// authored smaller than the display renders its effects at its own size instead of the full
/// Retina pixel count, but never below the display's size in points. The swapchain stays at
/// `physical`, so the final blit upsamples once.
fn authored_scale(physical: (u32, u32), backing_scale: f32, authored: Option<(u32, u32)>) -> f32 {
    let Some((aw, ah)) = authored else {
        return 1.0;
    };
    let (pw, ph) = (physical.0.max(1) as f32, physical.1.max(1) as f32);
    let floor = if backing_scale.is_finite() && backing_scale > 1.0 {
        1.0 / backing_scale
    } else {
        1.0
    };
    // The smallest size at which the authored canvas still covers the display pixel for pixel.
    (aw as f32 / pw).max(ah as f32 / ph).clamp(floor, 1.0)
}

/// Renders a scene behind the desktop icons on every display, with its sound layers unless added
/// music plays in their place.
pub(super) fn run_scene(setup: &SceneSetup<'_>, options: &RunOptions) -> Result<(), String> {
    let stop = options.stop_flag()?;
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, true)?;
    let mut bundle = Some(build_scene(setup, &host, options.span)?);
    let mut music = AddedMusic::start(options);
    let b = current(&mut bundle)?;
    let mut sound = if plays_scene_sound(options.audible, music.is_some()) {
        SceneSound::start(&mut b.renderer, options.volume, &options.other_audio)
    } else {
        None
    };
    // Without a player the encoded tracks are not kept.
    drop(b.renderer.take_sound_specs());

    let report = b.renderer.report();
    println!(
        "Scene wallpaper `{}` on {} monitor(s): layers={} (skipped={}), effects={}, \
         particles={}, puppets={}. Press Ctrl-C to stop.",
        setup.path.display(),
        b.targets.len(),
        report.rendered_layers,
        report.skipped_layers.len(),
        report.effects_loaded,
        report.particles_loaded,
        report.puppets_loaded,
    );
    print_monitors(&host);
    let mut is_static = b.renderer.is_strictly_static();
    // A scene without scripts, pointer input or cursor parallax never reads the cursor.
    host.set_track_cursor(b.renderer.needs_cursor_tracking());

    let display = setup
        .settings
        .display_override_for_path(setup.settings_path);
    let frame = Duration::from_secs(1) / setup.fps.max(1);
    let speed = display.playback_speed.clamp(0.25, 2.0);
    let mut time = 0.0f32;
    let mut last_frame: Option<Instant> = None;
    let mut clock = FrameClock::new(&host, setup.fps.max(1));
    let mut feeds = Feeds::with_frame_interval(frame, !setup.settings.sound_reaction_off);
    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut free_memory = FreeMemoryPause::new(setup.settings.pause_free_memory);
    let mut stale_layers = StaleLayers::default();
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        let started = Instant::now();
        if !events.topology_diff.is_empty() {
            clock.relink(host);
        }
        let reloaded = match free_memory.update(events.all_monitors_paused(), started) {
            Step::Run => false,
            Step::Unload => {
                if let Some(b) = bundle.as_ref() {
                    b.renderer.run_script_gc();
                    b.gpu.wait_idle();
                }
                bundle = None;
                feeds.set_paused(true);
                if let Some(sound) = sound.as_mut() {
                    sound.pause();
                }
                println!("Free-memory pause: scene GPU resources unloaded.");
                return Ok(POLL);
            }
            Step::StayUnloaded => {
                if let Some(music) = music.as_mut() {
                    music.update(events);
                }
                return Ok(POLL);
            }
            Step::Reload => {
                println!("Resuming from free-memory pause: rebuilding the scene.");
                let fresh = build_scene(setup, host, options.span)?;
                time = fresh.renderer.resume_time(time);
                bundle = Some(fresh);
                // Clicks made while the scene was unloaded or being built.
                let _ = host.take_short_clicks();
                true
            }
        };
        let rebuilt = recover(
            &mut bundle,
            |b| b.gpu.is_device_lost(),
            || build_scene(setup, host, options.span),
            &mut budget,
            started,
        )? || reloaded;
        let b = current(&mut bundle)?;
        // A fresh bundle already has a surface for every display the host shows.
        if !reloaded {
            b.sync(host, events)?;
        }
        if rebuilt {
            match sound.as_ref() {
                Some(sound) => sound.adopt(&mut b.renderer),
                None => drop(b.renderer.take_sound_specs()),
            }
            stale_layers.mark(b.targets.keys().cloned());
            last_frame = None;
            is_static = b.renderer.is_strictly_static();
            host.set_track_cursor(b.renderer.needs_cursor_tracking());
            feeds.resend();
        }
        let (gpu, renderer) = (&b.gpu, &mut b.renderer);

        for event in pointer.update(
            events.cursor.as_ref(),
            host.left_button_down(),
            host.take_short_clicks(),
        ) {
            if !event.reaches(is_paused(events, &event.monitor)) {
                continue;
            }
            let Some(window) = find(host, &event.monitor) else {
                continue;
            };
            let bounds = window.monitor().bounds;
            let (x, y) = Shared::map(
                b.shared.as_ref(),
                &event.monitor,
                (
                    event.at.0 as f32 / bounds.width().max(1) as f32,
                    event.at.1 as f32 / bounds.height().max(1) as f32,
                ),
            );
            match event.kind {
                // A scene keeps the last point the cursor was seen at.
                PointerKind::Move(_) | PointerKind::Leave => renderer.dispatch_cursor_move(x, y),
                PointerKind::Button(true) => {
                    renderer.set_pointer_buttons(true, true);
                    renderer.dispatch_cursor_down(x, y);
                }
                PointerKind::Button(false) => {
                    renderer.set_pointer_buttons(false, false);
                    renderer.dispatch_cursor_up(x, y);
                }
            }
        }

        // Nothing of the scene is on screen: no frames, no audio analysis (REPORT PERF-05).
        let unseen = b.targets.keys().all(|name| host.is_occluded(name));
        let quiet = events.all_monitors_paused() || unseen;
        feeds.set_paused(quiet);
        if !quiet {
            feeds.feed_scene(renderer, gpu);
        }
        if let Some(music) = music.as_mut() {
            music.update(events);
        }

        // A paused display still gets its first frame, so it is not left blank. A display that
        // shows none of it gets nothing: Metal hands out no drawable there (REPORT PERF-05).
        let due = |name: &str, t: &SceneTarget| {
            !host.is_occluded(name) && (!t.drawn || (!is_static && !is_paused(events, name)))
        };
        let wanted = b.targets.iter().any(|(name, t)| due(name, t));
        // Frames start on the display's refresh while the link fires (REPORT PERF-04).
        if wanted && !b.gpu.is_device_lost() && !clock.ready(frame, Instant::now()) {
            return Ok(clock.until_ready(frame, Instant::now()));
        }
        if wanted {
            if let Some(last) = last_frame {
                time += (started - last).as_secs_f32().min(0.25) * speed;
            }
            last_frame = Some(started);
        } else {
            last_frame = None;
        }
        // The cursor wherever it is: a shared picture is one canvas, and in clone mode every
        // display shows the same scene, so one cursor serves all (BUG-04).
        let cursor = events
            .cursor
            .as_ref()
            .filter(|c| b.targets.contains_key(&c.monitor_device))
            .map(|c| b.map(&c.monitor_device, c.normalized_xy));
        // Displays after the first only draw the frame again (BUG-04).
        let mut stepped = false;
        let any_due = b.draw(due, |renderer, gpu, into| match into {
            DrawInto::Canvas(canvas) => {
                canvas.render_scene(gpu, renderer, time, cursor);
                Ok(())
            }
            DrawInto::Display(surface) => {
                renderer.set_draw_only(std::mem::replace(&mut stepped, true));
                surface.render_scene_frame(gpu, renderer, time, cursor)
            }
        })?;
        b.renderer.set_draw_only(false);
        match sound.as_mut() {
            Some(sound) => {
                sound.update(
                    &b.renderer,
                    events.all_monitors_paused(),
                    events.app_rule_mute,
                    events.window_mute,
                );
            }
            // Nothing plays them, and the renderer queues them until they are taken.
            None => drop(b.renderer.take_sound_ops()),
        }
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

/// Shows a scene wallpaper behind the desktop icons on every display until Ctrl-C.
pub(crate) fn cmd_run_scene(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or(SCENE_USAGE)?;
    let settings = AppSettings::load_or_default(&AppSettings::default_path())?;
    let mut options = RunOptions::from_args(args);
    options.pause_policy = build_pause_policy(&settings, FullscreenPauseScope::PerMonitor);
    options.icon_cover_after = icon_cover_after(settings.hide_desktop_icons_minutes);
    let setup = SceneSetup {
        path: &path,
        settings_path: &path,
        we_assets: parse_str_flag(args, "--we-assets").map(PathBuf::from),
        settings: &settings,
        fps: target_fps(args, &settings),
    };
    run_scene(&setup, &options)
}

pub(super) fn target_fps(args: &[String], settings: &AppSettings) -> u32 {
    parse_opt_u64_flag(args, "--fps")
        .map_or(settings.target_fps, |v| v.min(240) as u32)
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scene target size `authored_scale` gives on a display of `physical` pixels.
    fn target(physical: (u32, u32), backing: f32, authored: Option<(u32, u32)>) -> (u32, u32) {
        let f = authored_scale(physical, backing, authored);
        (
            (physical.0 as f32 * f).round() as u32,
            (physical.1 as f32 * f).round() as u32,
        )
    }

    #[test]
    fn authored_scale_caps_a_small_scene_on_retina() {
        // 14-inch-class panel, 1080p scene: about 1920 wide, display aspect kept.
        assert_eq!(target((3456, 2234), 2.0, Some((1920, 1080))), (1920, 1241));
        // 4K scene: full resolution.
        assert_eq!(target((3456, 2234), 2.0, Some((3840, 2160))), (3456, 2234));
        // Tiny scene: not below the size in points.
        assert_eq!(target((3456, 2234), 2.0, Some((640, 360))), (1728, 1117));
        // Portrait display, landscape 1080p scene: the width decides.
        assert_eq!(target((2160, 3840), 2.0, Some((1920, 1080))), (1920, 3413));
    }

    #[test]
    fn authored_scale_leaves_other_cases_alone() {
        // Non-Retina display.
        assert_eq!(authored_scale((1920, 1080), 1.0, Some((1280, 720))), 1.0);
        // No authored size (perspective or `auto` scene).
        assert_eq!(authored_scale((3456, 2234), 2.0, None), 1.0);
        // No display reported a scale.
        assert_eq!(
            authored_scale((3456, 2234), f32::INFINITY, Some((1920, 1080))),
            1.0
        );
    }
}
