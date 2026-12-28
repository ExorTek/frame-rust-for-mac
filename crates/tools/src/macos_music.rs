//! The Music wallpaper (`run-music`) on macOS: the shared `MusicRenderer`, fed by the Core Audio
//! tap and the player queries, behind the desktop icons.

use frame_audio::media::can_control;
use frame_audio::{
    MediaSourceFilter, MediaTransportCommand, SmtcMediaMonitor, WasapiLoopbackCapture,
};
use frame_render::{
    MusicBackdropStyle, MusicControlButton, MusicRenderConfig, MusicRenderer, MusicVisualizerStyle,
};
use frame_scene::MusicWallpaperConfig;

use super::*;
use crate::macos_audio::SILENT_LINE;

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

/// The command for `button`. Repeat is not sent to the macOS players yet.
fn transport(button: MusicControlButton) -> Option<MediaTransportCommand> {
    match button {
        MusicControlButton::Previous => Some(MediaTransportCommand::Previous),
        MusicControlButton::PlayPause => Some(MediaTransportCommand::PlayPause),
        MusicControlButton::Next => Some(MediaTransportCommand::Next),
        MusicControlButton::Repeat => None,
    }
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

pub(super) fn run(settings: &AppSettings, fps: u32, options: &RunOptions) -> Result<(), String> {
    let config = render_config(&settings.music);
    let stop = options.stop_flag()?;
    let build = |host: &DesktopHost| -> Result<GpuBundle<MusicRenderer>, String> {
        let (gpu, targets) = scene_targets(host)?;
        let mut renderer = MusicRenderer::new(&gpu, target_format(&targets)?, config);
        if let Err(err) =
            renderer.load_background(&gpu, &settings.music, screen_side(host, options))
        {
            tracing::warn!("Falling back to the built-in Music background: {err}");
        }
        let share = ShareMode {
            span: options.span,
            unscaled: false,
        };
        GpuBundle::new(gpu, targets, renderer, host, share)
    };
    // `bundle` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, true)?;
    let mut bundle = Some(build(&host)?);

    let media = SmtcMediaMonitor::start_with_options(
        MediaSourceFilter::parse(&settings.music.source_filter),
        config.show_album_art || config.backdrop != MusicBackdropStyle::Minimal,
        settings.music.exclude_browsers,
    );
    // Without the visualizer nothing is captured, so macOS does not ask for the permission.
    let capture = config.visualizer_enabled.then(WasapiLoopbackCapture::start);

    println!(
        "Music wallpaper on {} monitor(s). Press Ctrl-C to stop.",
        current(&mut bundle)?.targets.len()
    );
    print_monitors(&host);

    let frame = Duration::from_secs(1) / fps.clamp(1, 120);
    if let Some(capture) = &capture {
        capture.set_frame_interval(frame);
    }
    let start = Instant::now();
    let mut last_draw = start;
    let mut media_revision = 0;
    let mut timeline_revision = 0;
    let mut reported_silent = false;
    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    let mut budget = RebuildBudget::default();
    let mut stale_layers = StaleLayers::default();
    let mut clock = FrameClock::new(&host, fps.clamp(1, 120));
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
            // The new renderer has no track yet.
            media_revision = 0;
            stale_layers.mark(b.targets.keys().cloned());
        }
        b.sync(host, events)?;
        let GpuBundle {
            shared,
            targets,
            renderer,
            gpu,
            ..
        } = b;
        let shared = shared.as_ref();

        // Nothing of it on screen counts as paused: no frames, no polling (REPORT PERF-05).
        let all_paused =
            events.all_monitors_paused() || targets.keys().all(|name| host.is_occluded(name));
        media.set_paused(all_paused);
        if let Some(capture) = &capture {
            capture.set_paused(all_paused);
            if !reported_silent && capture.input_looks_blocked() {
                println!("{SILENT_LINE}");
                reported_silent = true;
            }
            if !all_paused {
                renderer.update_spectrum(capture.snapshot());
            }
        }

        let changed = media.snapshot_if_changed(&mut media_revision);
        let moved = media.timeline_if_changed(&mut timeline_revision).is_some();
        if let Some(snapshot) = changed.or_else(|| moved.then(|| media.latest())) {
            let source = &snapshot.source_app_id;
            renderer.set_show_controls(
                config.show_controls && (source.is_empty() || can_control(source)),
            );
            renderer.update_media(gpu, snapshot);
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
                .and_then(|c| button_at(renderer, host, shared, &c.monitor_device, c.local_px));
            renderer.set_hovered_control(hovered);
            for event in clicks {
                if event.kind == PointerKind::Button(true)
                    && !is_paused(events, &event.monitor)
                    && let Some(button) =
                        button_at(renderer, host, shared, &event.monitor, event.at)
                    && let Some(command) = transport(button)
                {
                    media.send_transport(command);
                }
            }
        }

        let changed = renderer.take_needs_redraw();
        let continuous = renderer.needs_continuous_redraw();
        let progress = config.show_progress
            && renderer.is_playing()
            && last_draw.elapsed() >= PROGRESS_INTERVAL;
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
            renderer.step_simulation();
            last_draw = started;
        }
        let time = start.elapsed().as_secs_f32();
        b.draw(due, |renderer, gpu, into| match into {
            DrawInto::Canvas(canvas) => {
                canvas.render_music(gpu, renderer, time);
                Ok(())
            }
            DrawInto::Display(surface) => surface.render_music_frame(gpu, renderer, time),
        })?;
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
    })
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
}
