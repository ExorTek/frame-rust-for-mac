//! The Music wallpaper (`run-music`) on macOS: the shared `MusicRenderer`, fed by the Core Audio
//! tap and the player queries, behind the desktop icons. With a Wallpaper Engine scene as its
//! background (`--music-background-wallpaper`), the scene is drawn first and Music over it.

use std::mem;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use frame_audio::media::can_control;
use frame_audio::{
    MediaSourceFilter, MediaTransportCommand, SmtcMediaMonitor, WasapiLoopbackCapture,
};
use frame_desktop_host::DesktopHost;
use frame_render::SceneRenderer;
use frame_render::{
    MusicBackdropStyle, MusicControlButton, MusicRenderConfig, MusicRenderer, MusicVisualizerStyle,
};
use frame_scene::MusicWallpaperConfig;
use frame_scene::{AppSettings, WallpaperProject, WallpaperType};

use crate::parse_str_flag;

use super::audio::SILENT_LINE;
use super::frame_clock::FrameClock;
use super::gpu::{
    GpuBundle, RebuildBudget, SceneSetup, SceneTarget, ShareMode, StaleLayers, current, find,
    recover, scene_targets, target_format,
};
use super::pointer::{Pointer, PointerKind};
use super::repeat::{RepeatAction, RepeatController};
use super::run::{POLL, Reveal, RunOptions, open_host, print_monitors, run_until_stopped};
use super::scene::build_scene;
use super::span::{DrawInto, Shared};
use super::video::is_paused;
use super::web::WEB_POLL;

/// Poll interval while nothing moves and there are no buttons to click.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// How often the progress bar moves while nothing else does.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

fn render_config(saved: &MusicWallpaperConfig) -> MusicRenderConfig {
    MusicRenderConfig {
        backdrop: MusicBackdropStyle::parse(&saved.backdrop_style),
        visualizer_enabled: saved.visualizer_enabled,
        visualizer_style: MusicVisualizerStyle::parse(&saved.visualizer_style),
        show_album_art: saved.show_album_art,
        show_track_info: saved.show_track_info,
        show_progress: saved.show_progress,
        show_controls: saved.show_controls,
    }
}

/// Sends a click on `button`; Previous and Next turn Repeat off first.
fn press(
    button: MusicControlButton,
    media: &SmtcMediaMonitor,
    repeat: &mut RepeatController,
    music: &mut MusicRenderer,
) {
    let (action, command) = match button {
        MusicControlButton::Previous => (
            repeat.cancel_on_manual_skip(),
            Some(MediaTransportCommand::Previous),
        ),
        MusicControlButton::Next => (
            repeat.cancel_on_manual_skip(),
            Some(MediaTransportCommand::Next),
        ),
        MusicControlButton::PlayPause => {
            (RepeatAction::None, Some(MediaTransportCommand::PlayPause))
        }
        MusicControlButton::Repeat => (repeat.toggle(&media.latest(), Instant::now()), None),
        // Hidden on macOS: the snapshot's `shuffle` stays `None`.
        MusicControlButton::Shuffle => (RepeatAction::None, None),
    };
    send_repeat(action, media);
    music.set_repeat_enabled(repeat.is_enabled());
    if let Some(command) = command {
        media.send_transport(command);
    }
}

/// Sends what the Repeat controller asked for.
fn send_repeat(action: RepeatAction, media: &SmtcMediaMonitor) {
    match action {
        RepeatAction::None => {}
        RepeatAction::Send(command) => media.send_transport(command),
        RepeatAction::Rescue => {
            media.send_transport(MediaTransportCommand::Previous);
            media.send_transport(MediaTransportCommand::SeekToStart);
        }
    }
}

/// The Music layer and, when the background is a scene, the scene under it.
struct MusicStage {
    music: MusicRenderer,
    scene: Option<SceneRenderer>,
}

/// The scene directory shown behind Music: the flag, else the saved setting; blank is none.
fn background_dir(args: &[String], saved: &MusicWallpaperConfig) -> Option<PathBuf> {
    parse_str_flag(args, "--music-background-wallpaper")
        .or(saved.background_wallpaper_path.as_deref())
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

/// `dir` if it holds a Wallpaper Engine scene project.
fn resolve_background(dir: &Path) -> Result<&Path, String> {
    let project = WallpaperProject::load_from_dir(dir).map_err(|e| e.to_string())?;
    if project.wallpaper_type() != WallpaperType::Scene {
        return Err("expected a Wallpaper Engine scene project".into());
    }
    // The entry itself may be packed inside scene.pkg, so only its path is checked.
    project.resolve_entry_path(dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// The button under `at`, in physical pixels of `monitor`. With a shared picture the buttons
/// are laid out on the picture, so `at` is moved there first.
fn button_at(
    renderer: &MusicRenderer,
    host: &DesktopHost,
    shared: Option<&Shared>,
    monitor: &str,
    at: (i32, i32),
) -> Option<MusicControlButton> {
    let bounds = find(host, monitor)?.monitor().bounds;
    let (w, h) = shared.map_or((bounds.width(), bounds.height()), |s| s.picture.size());
    let local = (
        at.0 as f32 / bounds.width().max(1) as f32,
        at.1 as f32 / bounds.height().max(1) as f32,
    );
    let (x, y) = Shared::map(shared, monitor, local);
    renderer.hit_test_control(w, h, x * w as f32, y * h as f32)
}

/// The longer side of the largest picture drawn: one display, or all of them when spanned.
fn screen_side(host: &DesktopHost, options: &RunOptions) -> u32 {
    let bounds = host.windows().iter().map(|w| w.monitor().bounds);
    let side = if options.span {
        let (mut left, mut top, mut right, mut bottom) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for b in bounds {
            left = left.min(b.left);
            top = top.min(b.top);
            right = right.max(b.right);
            bottom = bottom.max(b.bottom);
        }
        u32::try_from((right - left).max(bottom - top)).unwrap_or(0)
    } else {
        bounds.map(|b| b.width().max(b.height())).max().unwrap_or(0)
    };
    if side == 0 { 1920 } else { side }
}

pub(super) fn run(
    settings: &AppSettings,
    fps: u32,
    options: &RunOptions,
    args: &[String],
) -> Result<(), String> {
    let config = render_config(&settings.music);
    let stop = options.stop_flag()?;
    let background = background_dir(args, &settings.music);
    let we_assets = parse_str_flag(args, "--we-assets")
        .map(PathBuf::from)
        .or_else(|| settings.we_assets_override.clone());
    let build = |host: &DesktopHost| -> Result<GpuBundle<MusicStage>, String> {
        if let Some(dir) = background.as_deref() {
            let setup = SceneSetup {
                path: dir,
                settings_path: dir,
                we_assets: we_assets.clone(),
                settings,
                fps,
            };
            match resolve_background(dir).and_then(|_| build_scene(&setup, host, options.span)) {
                Ok(bundle) => {
                    println!("Music background: Wallpaper Engine scene {}", dir.display());
                    return Ok(bundle.with_renderer(|gpu, mut scene| {
                        // Music never plays the background's own sounds.
                        drop(scene.take_sound_specs());
                        drop(scene.take_sound_ops());
                        MusicStage {
                            music: MusicRenderer::new(gpu, scene.target_format(), config),
                            scene: Some(scene),
                        }
                    }));
                }
                Err(err) => tracing::warn!(
                    "Could not load the Music background scene `{}`: {err}; using the built-in \
                     background",
                    dir.display()
                ),
            }
        }
        let (gpu, targets) = scene_targets(host)?;
        let mut music = MusicRenderer::new(&gpu, target_format(&targets)?, config);
        if let Err(err) = music.load_background(&gpu, &settings.music, screen_side(host, options)) {
            tracing::warn!("Falling back to the built-in Music background: {err}");
        }
        let share = ShareMode {
            span: options.span,
            unscaled: false,
        };
        GpuBundle::new(gpu, targets, MusicStage { music, scene: None }, host, share)
    };
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, true)?;
    let mut bundle = Some(build(&host)?);

    let scene = current(&mut bundle)?.renderer.scene.as_ref();
    let scene_media = scene.is_some_and(SceneRenderer::uses_media);
    // "Wallpapers react to sound" off: the scene gets no spectrum, so nothing is recorded for it.
    let scene_audio = !settings.sound_reaction_off && scene.is_some_and(SceneRenderer::uses_audio);
    let mut scene_static = scene.is_none_or(SceneRenderer::is_strictly_static);
    let scene_cursor = scene.is_some_and(SceneRenderer::needs_cursor_tracking);
    host.set_track_cursor(config.show_controls || scene_cursor);
    let media = SmtcMediaMonitor::start_with_options(
        MediaSourceFilter::parse(&settings.music.source_filter),
        config.show_album_art || config.backdrop != MusicBackdropStyle::Minimal || scene_media,
        settings.music.exclude_browsers,
    );
    // Without the visualizer or a sound-reactive scene nothing is captured, so macOS does not ask
    // for the permission.
    let capture = (config.visualizer_enabled || scene_audio).then(WasapiLoopbackCapture::start);

    println!(
        "Music wallpaper on {} monitor(s). Press Ctrl-C to stop.",
        current(&mut bundle)?.targets.len()
    );
    print_monitors(&host);

    let frame = Duration::from_secs(1) / fps.clamp(1, 120);
    if let Some(capture) = &capture {
        capture.set_frame_interval(frame);
    }
    let scene_speed = background.as_deref().map_or(1.0, |dir| {
        settings
            .display_override_for_path(dir)
            .playback_speed
            .clamp(0.25, 2.0)
    });
    let start = Instant::now();
    let mut last_draw = start;
    let mut scene_time = 0.0f32;
    let mut last_scene_frame: Option<Instant> = None;
    let mut was_paused = false;
    // A press that went to a Music button: its release is not the scene's either.
    let mut music_press = false;
    let mut media_revision = 0;
    let mut timeline_revision = 0;
    let mut reported_silent = false;
    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut stale_layers = StaleLayers::default();
    let mut clock = FrameClock::new(&host, fps.clamp(1, 120));
    let mut repeat = RepeatController::default();
    let result = run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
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
            // The new renderers have no track yet.
            media_revision = 0;
            stale_layers.mark(b.targets.keys().cloned());
            scene_static = b
                .renderer
                .scene
                .as_ref()
                .is_none_or(SceneRenderer::is_strictly_static);
            last_scene_frame = None;
            music_press = false;
            b.renderer.music.set_repeat_enabled(repeat.is_enabled());
        }
        b.sync(host, events)?;
        let GpuBundle {
            shared,
            targets,
            renderer: MusicStage { music, scene },
            gpu,
            ..
        } = b;
        let shared = shared.as_ref();

        // Nothing of it on screen counts as paused: no frames, no polling (REPORT PERF-05).
        let all_paused =
            events.all_monitors_paused() || targets.keys().all(|name| host.is_occluded(name));
        media.set_paused(all_paused);
        if all_paused
            && !was_paused
            && let Some(scene) = scene.as_ref()
        {
            scene.run_script_gc();
            scene.set_pointer_buttons(false, false);
            scene.release_cursor();
        }
        was_paused = all_paused;
        if let Some(capture) = &capture {
            capture.set_paused(all_paused);
            if !reported_silent && capture.input_looks_blocked() {
                println!("{SILENT_LINE}");
                reported_silent = true;
            }
            if !all_paused {
                let spectrum = capture.snapshot();
                if scene_audio && let Some(scene) = scene.as_ref() {
                    scene.set_audio_spectrum(spectrum);
                }
                if config.visualizer_enabled {
                    music.update_spectrum(spectrum);
                }
            }
        }

        let changed = media.snapshot_if_changed(&mut media_revision);
        let moved = media.timeline_if_changed(&mut timeline_revision).is_some();
        if let Some(snapshot) = changed.or_else(|| moved.then(|| media.latest())) {
            let source = &snapshot.source_app_id;
            music.set_show_controls(
                config.show_controls && (source.is_empty() || can_control(source)),
            );
            if let Some(scene) = scene.as_mut() {
                scene.dispatch_media(gpu, &snapshot);
            }
            music.update_media(gpu, snapshot);
        }

        // Always fed, so that a click made while paused is not replayed later.
        let clicks = pointer.update(
            events.cursor.as_ref(),
            host.left_button_down(),
            host.take_short_clicks(),
        );
        if config.show_controls {
            let hovered = events
                .cursor
                .as_ref()
                .filter(|c| c.over_desktop)
                .and_then(|c| button_at(music, host, shared, &c.monitor_device, c.local_px));
            music.set_hovered_control(hovered);
        }
        for event in clicks {
            let paused = is_paused(events, &event.monitor);
            // A click on a transport control belongs to Music, not to the scene beneath it.
            let button = match event.kind {
                PointerKind::Button(true) if config.show_controls && !paused => {
                    button_at(music, host, shared, &event.monitor, event.at)
                }
                _ => None,
            };
            if let Some(button) = button {
                music_press = true;
                press(button, &media, &mut repeat, music);
                continue;
            }
            if event.kind == PointerKind::Button(false) && mem::take(&mut music_press) {
                continue;
            }
            let Some(scene) = scene.as_ref().filter(|_| scene_cursor) else {
                continue;
            };
            if !event.reaches(paused) {
                continue;
            }
            let Some(window) = find(host, &event.monitor) else {
                continue;
            };
            let bounds = window.monitor().bounds;
            let (x, y) = Shared::map(
                shared,
                &event.monitor,
                (
                    event.at.0 as f32 / bounds.width().max(1) as f32,
                    event.at.1 as f32 / bounds.height().max(1) as f32,
                ),
            );
            match event.kind {
                // The scene keeps the last point the cursor was seen at.
                PointerKind::Move(_) | PointerKind::Leave => scene.dispatch_cursor_move(x, y),
                PointerKind::Button(true) => {
                    scene.set_pointer_buttons(true, true);
                    scene.dispatch_cursor_down(x, y);
                }
                PointerKind::Button(false) => {
                    scene.set_pointer_buttons(false, false);
                    scene.dispatch_cursor_up(x, y);
                }
            }
        }

        if repeat.is_enabled() {
            send_repeat(repeat.tick(&media.latest(), Instant::now()), &media);
            music.set_repeat_enabled(repeat.is_enabled());
        }

        let changed = music.take_needs_redraw();
        let continuous = music.needs_continuous_redraw() || !scene_static;
        let progress =
            config.show_progress && music.is_playing() && last_draw.elapsed() >= PROGRESS_INTERVAL;
        let redraw = changed || continuous || progress;
        // A paused display still gets its first frame, so it is not left blank.
        let due = |name: &str, t: &SceneTarget| {
            !host.is_occluded(name) && (!t.drawn || (redraw && !is_paused(events, name)))
        };
        let wanted = targets.iter().any(|(name, t)| due(name, t));
        // Animation frames start on the display's refresh while the link fires (REPORT PERF-04).
        if continuous && wanted && !gpu.is_device_lost() && !clock.ready(frame, Instant::now()) {
            return Ok(clock.until_ready(frame, Instant::now()));
        }
        if wanted {
            music.step_simulation();
            last_draw = started;
            if let Some(last) = last_scene_frame {
                scene_time += (started - last).as_secs_f32().min(0.25) * scene_speed;
            }
            last_scene_frame = Some(started);
        } else {
            last_scene_frame = None;
        }
        let time = start.elapsed().as_secs_f32();
        // The cursor wherever it is: a shared picture is one canvas, and in clone mode every
        // display shows the same scene, so one cursor serves all.
        let cursor = events
            .cursor
            .as_ref()
            .filter(|c| scene_cursor && b.targets.contains_key(&c.monitor_device))
            .map(|c| b.map(&c.monitor_device, c.normalized_xy));
        // Displays after the first only draw the scene frame again.
        let mut stepped = false;
        b.draw(due, |stage, gpu, into| {
            let MusicStage { music, scene } = stage;
            match (into, scene.as_ref()) {
                (DrawInto::Canvas(canvas), Some(scene)) => {
                    canvas.render_scene_music(gpu, scene, music, scene_time, time, cursor);
                    Ok(())
                }
                (DrawInto::Canvas(canvas), None) => {
                    canvas.render_music(gpu, music, time);
                    Ok(())
                }
                (DrawInto::Display(surface), Some(scene)) => {
                    scene.set_draw_only(mem::replace(&mut stepped, true));
                    surface.render_scene_music_frame(gpu, scene, music, scene_time, time, cursor)
                }
                (DrawInto::Display(surface), None) => surface.render_music_frame(gpu, music, time),
            }
        })?;
        if let Some(scene) = b.renderer.scene.as_ref() {
            scene.set_draw_only(false);
            // Nothing plays them, and the renderer queues them until they are taken.
            drop(scene.take_sound_ops());
        }
        let (gpu, targets) = (&b.gpu, &b.targets);
        reveal.update(host, targets.values().all(|t| t.drawn));
        stale_layers.sweep(host, |name| targets.get(name).map(|t| t.drawn));
        if !continuous || all_paused || gpu.is_device_lost() {
            clock.idle();
        }
        Ok(if gpu.is_device_lost() {
            frame
        } else if all_paused {
            POLL
        } else if continuous {
            clock.after_frame(frame, Instant::now())
        } else if config.show_controls && events.cursor.as_ref().is_some_and(|c| c.over_desktop) {
            // Fast enough for the hover highlight. Clicks are not missed at `IDLE_POLL`: the host
            // keeps short clicks between polls (REPORT PERF-15).
            WEB_POLL
        } else {
            IDLE_POLL
        })
    });
    // Music's own repeat is not left on after the wallpaper.
    send_repeat(repeat.finish(), &media);
    media.wait_for_commands(Duration::from_secs(2));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_become_the_render_configuration() {
        let saved = MusicWallpaperConfig {
            visualizer_enabled: false,
            backdrop_style: "minimal".into(),
            ..MusicWallpaperConfig::default()
        };
        let config = render_config(&saved);
        assert!(!config.visualizer_enabled);
        assert_eq!(config.backdrop, MusicBackdropStyle::Minimal);
    }

    #[test]
    fn the_background_scene_flag_wins_over_the_saved_one() {
        let saved = MusicWallpaperConfig {
            background_wallpaper_path: Some("/saved/scene".into()),
            ..MusicWallpaperConfig::default()
        };
        let flag = [
            "--music-background-wallpaper".to_string(),
            "/flag/scene".to_string(),
        ];
        assert_eq!(
            background_dir(&flag, &saved),
            Some(PathBuf::from("/flag/scene"))
        );
        assert_eq!(
            background_dir(&[], &saved),
            Some(PathBuf::from("/saved/scene"))
        );
        let blank = MusicWallpaperConfig {
            background_wallpaper_path: Some("  ".into()),
            ..MusicWallpaperConfig::default()
        };
        assert_eq!(background_dir(&[], &blank), None);
    }

    #[test]
    fn only_a_scene_project_is_a_music_background() {
        let root =
            std::env::temp_dir().join(format!("frame-music-background-{}", std::process::id()));
        let project = |name: &str, json: &str| {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("project.json"), json).unwrap();
            dir
        };
        let scene = project("scene", r#"{"type":"scene","file":"scene.json"}"#);
        let video = project("video", r#"{"type":"video","file":"clip.mp4"}"#);
        assert_eq!(resolve_background(&scene), Ok(scene.as_path()));
        assert!(resolve_background(&video).is_err());
        assert!(resolve_background(&root.join("missing")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
