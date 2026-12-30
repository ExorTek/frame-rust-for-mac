//! Web wallpapers in `WKWebView`.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use frame_desktop_host::{CursorSnapshot, DesktopHost, WallpaperWindow};
use frame_scene::{AppSettings, WallpaperProject};
use frame_web::{WebWallpaperConfig, WebWallpaperView};

use super::audio::{Feeds, OtherAudioMute, OtherAudioSettings};
use super::gpu::find;
use super::play::LiveSound;
use super::pointer::{Pointer, PointerKind};
use super::run::{POLL, Reveal, RunOptions, open_host, print_monitors, run_until_stopped};
use super::video::{audio_owner, is_paused};

/// Faster interval for a running web wallpaper, which follows the cursor.
pub(super) const WEB_POLL: Duration = Duration::from_millis(33);
/// Where a web wallpaper lives and what every view of it is built from.
pub(super) fn web_config(
    root: &Path,
    entry: &str,
    settings: &AppSettings,
    wallpaper_path: &Path,
    target_fps: u32,
    muted: bool,
) -> WebWallpaperConfig {
    let display = settings.display_override_for_path(wallpaper_path);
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
        flip_x: display.flip_x,
        flip_y: display.flip_y,
        css_filter: display.to_css_filter(),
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

/// Span mode: every view is as large as the union of the displays and moved so that its window
/// shows its part of the page. Without span (or with one display), each view fills its window.
fn place_views(host: &DesktopHost, views: &HashMap<String, WebWallpaperView>, span: bool) {
    let picture = span
        .then(|| super::span::Picture::for_host(host, true, false, super::span::MAX_CANVAS_SIDE))
        .flatten();
    let Some(layout) = picture.as_ref().and_then(|p| p.layout()) else {
        if span {
            for window in host.windows() {
                let bounds = window.monitor().bounds;
                if let Some(view) = views.get(&window.monitor().device_name) {
                    log_view_error(view.resize(bounds.width(), bounds.height()));
                }
            }
        }
        return;
    };
    let union = layout.union();
    for window in host.windows() {
        let monitor = window.monitor();
        let (Some(view), Some(rect)) = (
            views.get(&monitor.device_name),
            layout.display(&monitor.device_name),
        ) else {
            continue;
        };
        let scale = f64::from(monitor.scale_factor());
        let origin = (
            (-(rect.x - union.x) * scale).round() as i32,
            (-(rect.y - union.y) * scale).round() as i32,
        );
        let size = (
            (union.width * scale).round() as u32,
            (union.height * scale).round() as u32,
        );
        log_view_error(view.place(origin, size));
    }
}

fn log_view_error(result: frame_web::Result<()>) {
    if let Err(e) = result {
        eprintln!("web wallpaper warning: {e}");
    }
}

/// Shows a web wallpaper behind the desktop icons; `config.muted` silences every display.
pub(super) fn run_web(
    config: &WebWallpaperConfig,
    other_audio: &OtherAudioSettings,
    hears_sound: bool,
    options: &RunOptions,
) -> Result<(), String> {
    let stop = options.stop_flag()?;
    // `views` is declared after `host`, so it is dropped before the windows it lives in.
    let mut host = open_host(options, true)?;
    let mut views: HashMap<String, WebWallpaperView> = HashMap::new();
    let owner = audio_owner(&host, |_| true);
    // Added music plays in place of the page's sound.
    let mut music = options.start_music();
    let pages_muted = config.muted || music.is_some();
    for window in host.windows() {
        let name = window.monitor().device_name.clone();
        let muted = pages_muted || owner.as_ref() != Some(&name);
        views.insert(name, start_view(window, config, muted)?);
    }
    place_views(&host, &views, options.span);

    println!(
        "Web wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        config.root_dir.display(),
        views.len()
    );
    print_monitors(&host);

    let mut other = OtherAudioMute::new(other_audio, !config.muted);
    // WKWebView has no page volume: a volume change reaches only the added music.
    let mut live = LiveSound::default();
    let mut feeds = Feeds::with_frame_interval(WEB_POLL, hears_sound);
    let mut pointer = Pointer::default();
    let mut reveal = Reveal::new(options);
    let mut wheel_at: Option<CursorSnapshot> = None;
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
        if !events.topology_diff.is_empty() {
            place_views(host, &views, options.span);
        }
        let owner = audio_owner(host, |name| views.contains_key(name));
        let revealed = !reveal.pending();
        other.set_paused(events.all_monitors_paused());
        if let (Some(volume), Some(music)) = (live.poll(), music.as_mut()) {
            music.set_volume(volume);
        }
        let silence = other.silenced(events.window_mute) || events.app_rule_mute || live.muted();
        if let Some(music) = music.as_mut() {
            music.update(events.all_monitors_paused(), silence);
        }
        let muted = pages_muted || silence;
        for (name, view) in &mut views {
            // One view's failed script must not stop the other displays.
            log_view_error(view.pump_ipc());
            log_view_error(view.set_muted(muted || owner.as_ref() != Some(name)));
            log_view_error(view.set_paused(revealed && is_paused(events, name)));
        }
        feeds.set_paused(events.all_monitors_paused());
        if !events.all_monitors_paused() {
            feeds.feed_web(&mut views);
        }
        for event in pointer.update(
            events.cursor.as_ref(),
            host.left_button_down(),
            host.take_short_clicks(),
        ) {
            let Some(view) = views
                .get(&event.monitor)
                .filter(|v| event.reaches(v.is_paused()))
            else {
                continue;
            };
            let (x, y) = event.at;
            log_view_error(match event.kind {
                PointerKind::Move(buttons) => view.forward_mouse_move(x, y, buttons),
                PointerKind::Button(down) => view.forward_mouse_button(x, y, down),
                PointerKind::Leave => {
                    view.forward_mouse_leave();
                    Ok(())
                }
            });
        }
        forward_wheel(host, events.cursor.as_ref(), &mut wheel_at, &views);
        reveal.update(host, views.values().all(WebWallpaperView::is_loaded));
        Ok(if events.all_monitors_paused() {
            POLL
        } else {
            WEB_POLL
        })
    })
}

/// Gives the scroll wheel to the page under the cursor while it is over the empty desktop
/// (#111). `last` keeps the cursor between polls that do not report it. The wheel is listened
/// for only while the cursor is over the desktop.
fn forward_wheel(
    host: &DesktopHost,
    cursor: Option<&CursorSnapshot>,
    last: &mut Option<CursorSnapshot>,
    views: &HashMap<String, WebWallpaperView>,
) {
    if let Some(cursor) = cursor {
        *last = Some(cursor.clone());
    }
    let delta = host.take_wheel();
    let target = last.as_ref().filter(|c| c.over_desktop);
    if delta != 0.0
        && let Some(c) = target
        && let Some(view) = views.get(&c.monitor_device).filter(|v| !v.is_paused())
    {
        log_view_error(view.forward_mouse_wheel(c.local_px.0, c.local_px.1, delta));
    }
    host.capture_wheel(target.is_some());
}
