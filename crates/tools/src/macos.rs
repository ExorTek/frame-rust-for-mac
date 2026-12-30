//! macOS desktop commands.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{
    CursorSnapshot, DesktopHost, DesktopHostConfig, FullscreenPauseScope, HostFrameEvents,
    PausePolicy, ShortClicks, WallpaperWindow, wake_main_loop,
};
use frame_render::{
    GpuContext, GpuContextConfig, ImageFit, ImageFlip, ImagePlacement, ImageSurface,
    ImageWallpaper, Live2DRenderer, RenderError, SceneAlignment, SceneAssetSource,
    SceneMonitorSurface, SceneQualityConfig, SceneRenderer, wgpu,
};

use frame_scene::{AppSettings, WallpaperDisplayOverride, WallpaperProject, WallpaperType};
use frame_video::{
    MPV_END_FILE_REASON_ERROR, MpvEventKind, MpvLibrary, VideoPlayer, VideoPlayerConfig,
    VideoScaleMode,
};
use frame_web::{WebWallpaperConfig, WebWallpaperView};

use crate::live2d::{resolve_bg_image, resolve_clear_color, resolve_model3_path};
use crate::macos_audio::{
    Feeds, OtherAudioMute, OtherAudioSettings, SceneSound, plays_scene_sound,
};
use crate::macos_clone;
use crate::macos_frame_clock::FrameClock;
use crate::macos_free_memory::{FreeMemoryPause, Step};
use crate::macos_play::PlayStops;
use crate::macos_span::{DrawInto, Shared, draw_due};
use crate::own_music::OwnMusic;
use crate::{build_pause_policy, parse_opt_u64_flag, parse_str_flag};

#[path = "macos_music.rs"]
mod music_wallpaper;

const USAGE: &str =
    "usage: frame-tools run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]";
const VIDEO_USAGE: &str = "usage: frame-tools run-video <file> [--scale fill|fit|stretch|center] \
     [--seconds N] [--monitor ID] [--unmute] [--volume 0..100]";
const WALLPAPER_USAGE: &str = "usage: frame-tools run-wallpaper [<file-or-folder>] \
     [--monitor ID] [--volume 0..100] [--mute|--unmute] [--config FILE] [--ready-event NAME] \
     [--exit-on-stdin-eof] [--fade-in] [--fps N] [--we-assets DIR] [--seconds N]";
const SCENE_USAGE: &str = "usage: frame-tools run-scene <scene-dir-or-pkg> [--fps N] \
     [--seconds N] [--monitor ID] [--we-assets DIR]";
const LIVE2D_USAGE: &str = "usage: frame-tools run-live2d <model3-or-dir> [--fps N] \
     [--seconds N] [--monitor ID]";
/// Line printed on stdout once the first frame is up (the supervisor waits for it).
const READY_LINE: &str = "frame-ready";
/// A hidden wallpaper is revealed after this long even without a first frame.
const REVEAL_TIMEOUT: Duration = Duration::from_secs(5);
/// Event poll interval; nothing is drawn between changes.
const POLL: Duration = Duration::from_millis(100);
/// Faster interval for a running web wallpaper, which follows the cursor.
const WEB_POLL: Duration = Duration::from_millis(33);
/// Wait of a still image once every display has drawn. A display change or a stop ends it early.
const IMAGE_IDLE_WAIT: Duration = Duration::from_secs(5);
/// Wait of a still image with added music, so that the music follows pause and mute rules soon.
const IMAGE_MUSIC_WAIT: Duration = Duration::from_millis(500);

/// Paces frames against a deadline that moves by one frame per tick, so the time spent polling
/// and rendering, and an overshoot of the previous wait, do not stretch the frame period.
#[derive(Debug, Default)]
pub(crate) struct FramePacer {
    deadline: Option<Instant>,
}

impl FramePacer {
    /// How long to wait after a frame that ended at `now`. A deadline that is already past moves
    /// to `now`, so a stall is not caught up with a burst of frames.
    pub(crate) fn wait(&mut self, frame: Duration, now: Instant) -> Duration {
        let next = self.deadline.map_or(now + frame, |d| d + frame).max(now);
        self.deadline = Some(next);
        next - now
    }

    /// Whether the next frame may start at `at`.
    pub(crate) fn is_due(&self, at: Instant) -> bool {
        self.deadline.is_none_or(|deadline| at >= deadline)
    }

    /// The time from `now` until the next frame may start.
    pub(crate) fn until_due(&self, now: Instant) -> Duration {
        self.deadline.map_or(Duration::ZERO, |deadline| {
            deadline.saturating_duration_since(now)
        })
    }

    /// Forgets the deadline while no frame is due (paused or static).
    pub(crate) fn reset(&mut self) {
        self.deadline = None;
    }
}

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

fn run_image(path: &Path, placement: ImagePlacement, options: &RunOptions) -> Result<(), String> {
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
                    frame_render::macos_span::present_image(gpu, surface, image, placement)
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

/// Options shared by the image and video runners.
struct RunOptions {
    monitor: Option<String>,
    max_seconds: Option<u64>,
    /// Start transparent, then reveal and print [`READY_LINE`].
    announce_ready: bool,
    /// Stop when stdin closes, so a worker never outlives the UI that started it.
    exit_on_stdin_eof: bool,
    pause_policy: PausePolicy,
    /// Idle time after which the wallpaper covers the desktop icons (#113); `None` when off.
    icon_cover_after: Option<Duration>,
    /// The worker's flags when they name added music (`--music`, #118), else empty.
    music_flags: Vec<String>,
    /// Whether the wallpaper may make sound; muted for good, added music does not start.
    audible: bool,
    /// The wallpaper's volume, `0..=100`; read by the scene runner for its sound layers.
    volume: u8,
    /// Mute while another app plays sound; read by runners without a sound of their own.
    other_audio: OtherAudioSettings,
    /// Clone mode on every display with one decode for a video (#85, experimental).
    single_decode: bool,
    /// Span mode: one wallpaper across every display (`--span`, Phase 16).
    span: bool,
    /// A video's play limit (#94): `None` loops, `0` plays once, else seconds.
    stop_after: Option<u32>,
}

impl RunOptions {
    fn from_args(args: &[String]) -> Self {
        Self {
            monitor: parse_str_flag(args, "--monitor").map(str::to_string),
            max_seconds: parse_opt_u64_flag(args, "--seconds"),
            announce_ready: parse_str_flag(args, "--ready-event").is_some(),
            exit_on_stdin_eof: args.iter().any(|a| a == "--exit-on-stdin-eof"),
            pause_policy: PausePolicy::default(),
            icon_cover_after: None,
            music_flags: Vec::new(),
            audible: false,
            volume: 100,
            other_audio: OtherAudioSettings::default(),
            single_decode: false,
            span: args.iter().any(|a| a == "--span"),
            stop_after: None,
        }
    }

    /// The music added to the wallpaper, if any and the wallpaper is not muted for good.
    fn start_music(&self) -> Option<OwnMusic> {
        if self.music_flags.is_empty() {
            return None;
        }
        OwnMusic::start(&self.music_flags, !self.audible)
    }

    fn stop_flag(&self) -> Result<Arc<AtomicBool>, String> {
        let stop = stop_on_ctrl_c()?;
        if self.exit_on_stdin_eof {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                // Blocked in `read` until the parent goes; no one waits on it (REPORT PERF-14).
                frame_audio::qos::set_current_thread_utility();
                // Returns on EOF or on a read error; both mean the parent is gone. The parent's
                // lines in between ask for a replay (#94).
                crate::macos_play::watch_stdin(wake_main_loop);
                stop.store(true, Ordering::Release);
                wake_main_loop();
            });
        }
        Ok(stop)
    }
}

/// Added music (#118) for a wallpaper without sound of its own: a still image or a scene.
struct AddedMusic {
    music: OwnMusic,
    other: OtherAudioMute,
}

impl AddedMusic {
    fn start(options: &RunOptions) -> Option<Self> {
        let music = options.start_music()?;
        Some(Self {
            music,
            other: OtherAudioMute::new(&options.other_audio, true),
        })
    }

    /// Silent while every display is paused, the sound rules ask for it or a Mute rule applies.
    fn update(&mut self, events: &HostFrameEvents) {
        let paused = events.all_monitors_paused();
        self.other.set_paused(paused);
        let silenced = self.other.silenced(events.window_mute);
        self.music.update(paused, silenced || events.app_rule_mute);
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
    ctrlc::set_handler(move || {
        stop_handler.store(true, Ordering::Release);
        wake_main_loop();
    })
    .map_err(|e| format!("failed to install Ctrl-C handler: {e}"))?;
    Ok(stop)
}

/// `track_cursor`: whether the wallpaper follows the cursor or takes clicks; image and video do
/// not, and then the host reads neither the cursor nor the window list for it.
fn open_host(options: &RunOptions, track_cursor: bool) -> Result<DesktopHost, String> {
    let mut host = DesktopHost::new(DesktopHostConfig {
        enable_raw_mouse_input: track_cursor,
        target_monitor: options.monitor.clone(),
        start_hidden: options.announce_ready,
        pause_policy: options.pause_policy.clone(),
        ..DesktopHostConfig::default()
    })
    .map_err(|e| e.to_string())?;
    host.set_icon_cover_after(options.icon_cover_after);
    Ok(host)
}

/// The idle time after which the desktop icons are covered; `0` minutes is off.
fn icon_cover_after(minutes: u32) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(u64::from(minutes.min(1440)) * 60))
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
    let end = max_seconds.map(|s| start + Duration::from_secs(s));
    while !stop.load(Ordering::Acquire) {
        if end.is_some_and(|end| Instant::now() >= end) {
            break;
        }
        let events = host.poll_events(false).map_err(|e| e.to_string())?;
        let wait = tick(host, &events)?;
        // A long wait does not run past `max_seconds`.
        let wait = end.map_or(wait, |end| {
            wait.min(end.saturating_duration_since(Instant::now()))
        });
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
    let other_audio = OtherAudioSettings::default();
    run_video(
        &path,
        &config,
        unmute,
        &other_audio,
        &RunOptions::from_args(args),
    )
}

fn run_video(
    path: &Path,
    config: &VideoPlayerConfig,
    unmute: bool,
    other_audio: &OtherAudioSettings,
    options: &RunOptions,
) -> Result<(), String> {
    let lib = MpvLibrary::load(None).map_err(|e| e.to_string())?;

    let stop = options.stop_flag()?;
    // `players` is declared after `host`, so it is dropped before the windows it draws into.
    let mut host = open_host(options, false)?;
    let span = options.span && host.windows().len() > 1;
    if span
        || options.single_decode
            && macos_clone::can_share(
                &display_sizes(&host),
                config.scale_mode == VideoScaleMode::Center,
            )
    {
        return run_video_clone(
            &lib,
            host,
            &stop,
            path,
            config,
            unmute,
            other_audio,
            options,
        );
    }
    let mut players: HashMap<String, VideoPlayer> = HashMap::new();
    for window in host.windows() {
        let player = start_player(&lib, window, path, config)?;
        players.insert(window.monitor().device_name.clone(), player);
    }
    // Added music plays in place of the video's sound.
    let mut music = options.start_music();
    let video_sound = unmute && music.is_none();
    route_audio(&host, &mut players, video_sound)?;
    let mut other = OtherAudioMute::new(other_audio, unmute);
    let mut silenced = false;

    println!(
        "Video wallpaper `{}` on {} monitor(s). Press Ctrl-C to stop.",
        path.display(),
        players.len()
    );
    print_monitors(&host);

    let mut reported = HashSet::new();
    let mut reveal = Reveal::new(options);
    let mut stops = PlayStops::new(options.stop_after);
    run_until_stopped(&mut host, &stop, options.max_seconds, |host, events| {
        for name in &events.topology_diff.removed {
            players.remove(name);
            stops.forget(name);
        }
        for monitor in &events.topology_diff.updated {
            if let Some(player) = players.get(&monitor.device_name) {
                player.resize(monitor.bounds.width(), monitor.bounds.height());
            }
        }
        // Every poll, as upstream does (#126); a new player is fitted in `start_player`.
        fit_players(host, &players);
        for monitor in &events.topology_diff.added {
            if let Some(window) = find(host, &monitor.device_name) {
                let player = start_player(&lib, window, path, config)?;
                players.insert(monitor.device_name.clone(), player);
                stops.forget(&monitor.device_name);
            }
        }
        // The manager's replay shortcut rewinds the players; a new worker would blink.
        if crate::macos_play::take_replay() {
            stops.replay(players.iter_mut().map(|(name, p)| (name.as_str(), p)));
        }
        other.set_paused(events.all_monitors_paused());
        // The sound rules (another app's sound, a covering window) or a Mute rule for the front app.
        let silence = other.silenced(events.window_mute) || events.app_rule_mute;
        if let Some(music) = music.as_mut() {
            music.update(events.all_monitors_paused(), silence);
        }
        if video_sound && (!events.topology_diff.is_empty() || silence != silenced) {
            silenced = silence;
            route_audio(host, &mut players, !silence)?;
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
                let pause = stops.step(name, player, is_paused(events, name));
                player.set_paused(pause).map_err(|e| e.to_string())?;
            }
        } else {
            // Two property reads, not the eleven of `query_stats` (REPORT PERF-15).
            let drawn = players.values().all(VideoPlayer::is_video_ready);
            reveal.update(host, drawn);
        }
        Ok(POLL)
    })
}

/// The pixel size of every display of the host.
fn display_sizes(host: &DesktopHost) -> Vec<(u32, u32)> {
    host.windows()
        .iter()
        .map(|w| (w.monitor().bounds.width(), w.monitor().bounds.height()))
        .collect()
}

/// Clone mode with one decoder (#85): one player whose picture every display shows. It follows
/// the pause state of all displays together, and is started again when the displays change.
/// In span mode (`options.span`) the picture covers the union of the displays and each display
/// shows its part of it.
#[allow(clippy::too_many_arguments)]
fn run_video_clone(
    lib: &Arc<MpvLibrary>,
    mut host: DesktopHost,
    stop: &AtomicBool,
    path: &Path,
    config: &VideoPlayerConfig,
    unmute: bool,
    other_audio: &OtherAudioSettings,
    options: &RunOptions,
) -> Result<(), String> {
    // Declared after `host`, so it is dropped before the windows it draws into.
    let span = options.span;
    let mut player = Some(start_clone_player(lib, &host, path, config, span)?);
    let mut music = options.start_music();
    let video_sound = unmute && music.is_none();
    let mut other = OtherAudioMute::new(other_audio, unmute);
    let mut silenced = None;
    println!(
        "Video wallpaper `{}` in {} mode: one decoder for {} displays. Press Ctrl-C to stop.",
        path.display(),
        if span { "Span" } else { "Clone" },
        host.windows().len()
    );
    print_monitors(&host);

    let mut reveal = Reveal::new(options);
    let mut stops = PlayStops::new(options.stop_after);
    run_until_stopped(&mut host, stop, options.max_seconds, |host, events| {
        if !events.topology_diff.is_empty() {
            // Removed windows stay alive until the next poll, after the old player is gone.
            player = None;
            player = Some(start_clone_player(lib, host, path, config, span)?);
            silenced = None;
            stops.forget(SHARED_PLAYER);
        }
        let player = player.as_mut().ok_or("no video player")?;
        if crate::macos_play::take_replay() {
            stops.replay([(SHARED_PLAYER, &mut *player)]);
        }
        let ((width, height), _) = shared_video_picture(host, span);
        player.fit_to_display(width, height);
        let paused = events.all_monitors_paused();
        other.set_paused(paused);
        let silence = other.silenced(events.window_mute) || events.app_rule_mute;
        if let Some(music) = music.as_mut() {
            music.update(paused, silence);
        }
        if silenced != Some(silence) {
            silenced = Some(silence);
            player
                .set_muted(!video_sound || silence)
                .map_err(|e| e.to_string())?;
        }
        for event in player.drain_events_detailed() {
            if let MpvEventKind::EndFile { reason, error } = event
                && reason == MPV_END_FILE_REASON_ERROR
            {
                return Err(format!("mpv could not play the file (error {error})"));
            }
        }
        if reveal.pending() {
            reveal.update(host, player.is_video_ready());
        } else {
            let pause = stops.step(SHARED_PLAYER, player, paused);
            player.set_paused(pause).map_err(|e| e.to_string())?;
        }
        Ok(POLL)
    })
}

/// The play-limit key of the one player of [`run_video_clone`].
const SHARED_PLAYER: &str = "shared";

/// The size of the one video picture and, in span mode, the part each window shows. Without
/// span, the size of the largest display.
fn shared_video_picture(host: &DesktopHost, span: bool) -> ((u32, u32), Option<Vec<[f32; 4]>>) {
    let picture = span
        .then(|| {
            crate::macos_span::Picture::for_host(
                host,
                true,
                false,
                crate::macos_span::MAX_CANVAS_SIDE,
            )
        })
        .flatten();
    match picture {
        Some(picture) => (picture.size(), Some(picture.slice_list())),
        None => (macos_clone::picture_size(&display_sizes(host)), None),
    }
}

/// One player for every window of `host`, rendering at the size of the largest display, or of
/// the union of the displays in span mode.
fn start_clone_player(
    lib: &Arc<MpvLibrary>,
    host: &DesktopHost,
    path: &Path,
    config: &VideoPlayerConfig,
    span: bool,
) -> Result<VideoPlayer, String> {
    let windows: Vec<(&WallpaperWindow, (u32, u32))> = host
        .windows()
        .iter()
        .map(|w| (w, (w.monitor().bounds.width(), w.monitor().bounds.height())))
        .collect();
    let (size, slices) = shared_video_picture(host, span);
    let player = VideoPlayer::attach_shared(lib, &windows, size, slices.as_deref(), config.clone())
        .map_err(|e| e.to_string())?;
    // The one picture all displays show (#126).
    player.fit_to_display(size.0, size.1);
    player.load_file(path).map_err(|e| e.to_string())?;
    Ok(player)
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
    // Before loading, so that a scaler is in place before the decoder exists (#126).
    player.fit_to_display(bounds.width(), bounds.height());
    player.load_file(path).map_err(|e| e.to_string())?;
    Ok(player)
}

/// Shrinks videos far larger than their display (#126): upstream's `fit_players`. Called every
/// poll; a player whose decoded picture does not suit the scaler loses it again.
fn fit_players(host: &DesktopHost, players: &HashMap<String, VideoPlayer>) {
    for window in host.windows() {
        let monitor = window.monitor();
        if let Some(player) = players.get(&monitor.device_name) {
            player.fit_to_display(monitor.bounds.width(), monitor.bounds.height());
        }
    }
}

/// Exactly one player has sound if `audible`: the primary display's, else any. Without it, and at
/// the start without `--unmute`, players keep their muted default.
fn route_audio(
    host: &DesktopHost,
    players: &mut HashMap<String, VideoPlayer>,
    audible: bool,
) -> Result<(), String> {
    let owner = audible
        .then(|| audio_owner(host, |name| players.contains_key(name)))
        .flatten();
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

/// At most this many short clicks are sent per poll, so a stalled poll cannot flood a page.
const MAX_SHORT_CLICKS: u32 = 3;

/// Turns cursor samples into the mouse events of the web views.
#[derive(Default)]
struct Pointer {
    was_down: bool,
    /// The monitor and position of a press that started on the empty desktop.
    drag: Option<(String, i32, i32)>,
    last_sent: Option<(String, i32, i32, u8)>,
    /// The monitor whose page was shown the pointer last (on the desktop or held there), and
    /// where; it hears of it when the pointer leaves.
    shown_on: Option<(String, i32, i32)>,
}

/// One mouse event for the view of `monitor`.
#[derive(Debug, PartialEq, Eq)]
struct PointerEvent {
    monitor: String,
    at: (i32, i32),
    kind: PointerKind,
    /// Part of a short click, whose press and release are sent together.
    short: bool,
}

impl PointerEvent {
    /// Whether the event reaches a display that is `paused`. A release and a leave always go
    /// through, so nothing is left with the button held or hovered; a short click is sent whole
    /// or not at all.
    fn reaches(&self, paused: bool) -> bool {
        !paused
            || self.kind == PointerKind::Leave
            || (self.kind == PointerKind::Button(false) && !self.short)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointerKind {
    Move(u8),
    Button(bool),
    /// The pointer left the page: over a window of another app, or onto another display. `at`
    /// is where it was last seen on that display.
    Leave,
}

impl Pointer {
    /// `clicks` are the presses and releases no poll saw (see [`ShortClicks`]). Moves are sent
    /// only on the empty desktop or while a press from there is held, then one leave when the
    /// cursor goes over a window or onto another display, so the page's hover state ends. A
    /// display that holds a press hears of the leave after the release.
    fn update(
        &mut self,
        cursor: Option<&CursorSnapshot>,
        down: bool,
        clicks: ShortClicks,
    ) -> Vec<PointerEvent> {
        let mut events = Vec::new();
        let event = |monitor: &str, at, kind| PointerEvent {
            monitor: monitor.to_string(),
            at,
            kind,
            short: false,
        };
        let repress = down && self.was_down && clicks.repress;
        let pressed = down && (!self.was_down || repress);
        self.was_down = down;
        // The held press ended before the new one started.
        if repress && let Some((monitor, x, y)) = self.drag.take() {
            events.push(event(&monitor, (x, y), PointerKind::Button(false)));
        }
        // Short clicks came before a press that is down now.
        if pressed {
            self.short_clicks(&mut events, cursor, clicks);
        }
        if let Some(c) = cursor {
            let (x, y) = c.local_px;
            if pressed && c.over_desktop {
                // The page's hover target must be current before the button goes down.
                let hovered = (c.monitor_device.clone(), x, y, 0);
                if self.last_sent.as_ref() != Some(&hovered) {
                    events.push(event(&c.monitor_device, (x, y), PointerKind::Move(0)));
                    self.last_sent = Some(hovered);
                }
                events.push(event(&c.monitor_device, (x, y), PointerKind::Button(true)));
                self.drag = Some((c.monitor_device.clone(), x, y));
            }
            if let Some(drag) = &mut self.drag
                && drag.0 == c.monitor_device
            {
                (drag.1, drag.2) = (x, y);
            }
            // Only the monitor that saw the press sees the button held.
            let held_here = down && self.drag.as_ref().is_some_and(|d| d.0 == c.monitor_device);
            let shown = c.over_desktop || held_here;
            if let Some((monitor, lx, ly)) = self
                .shown_on
                .take_if(|(m, ..)| !shown || *m != c.monitor_device)
            {
                if self.drag.as_ref().is_some_and(|d| d.0 == monitor) {
                    // Told after the release, below.
                } else if monitor == c.monitor_device {
                    events.push(event(&monitor, (x, y), PointerKind::Leave));
                } else {
                    events.push(event(&monitor, (lx, ly), PointerKind::Leave));
                }
            }
            let sample = (c.monitor_device.clone(), x, y, u8::from(held_here));
            if shown && self.last_sent.as_ref() != Some(&sample) {
                events.push(event(
                    &c.monitor_device,
                    (x, y),
                    PointerKind::Move(sample.3),
                ));
                self.last_sent = Some(sample);
            }
            if shown {
                self.shown_on = Some((c.monitor_device.clone(), x, y));
            }
        }
        if !down {
            if let Some((monitor, x, y)) = self.drag.take() {
                events.push(event(&monitor, (x, y), PointerKind::Button(false)));
                // The press is over; a display the pointer is no longer shown on is left now.
                if self.shown_on.as_ref().is_none_or(|s| s.0 != monitor) {
                    events.push(event(&monitor, (x, y), PointerKind::Leave));
                }
            }
            // Short clicks came after a release.
            self.short_clicks(&mut events, cursor, clicks);
        }
        events
    }

    /// One press and release pair per short click on the desktop, at most [`MAX_SHORT_CLICKS`].
    fn short_clicks(
        &mut self,
        events: &mut Vec<PointerEvent>,
        cursor: Option<&CursorSnapshot>,
        clicks: ShortClicks,
    ) {
        let Some(c) = cursor.filter(|_| clicks.on_desktop && clicks.count > 0) else {
            return;
        };
        let at = c.local_px;
        let event = |kind, short| PointerEvent {
            monitor: c.monitor_device.clone(),
            at,
            kind,
            short,
        };
        let sample = (c.monitor_device.clone(), at.0, at.1, 0);
        if self.last_sent.as_ref() != Some(&sample) {
            events.push(event(PointerKind::Move(0), false));
            self.last_sent = Some(sample);
        }
        for _ in 0..clicks.count.min(MAX_SHORT_CLICKS) {
            events.push(event(PointerKind::Button(true), true));
            events.push(event(PointerKind::Button(false), true));
        }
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
        .then(|| {
            crate::macos_span::Picture::for_host(
                host,
                true,
                false,
                crate::macos_span::MAX_CANVAS_SIDE,
            )
        })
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
fn run_web(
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
        let silence = other.silenced(events.window_mute) || events.app_rule_mute;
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

/// Where a scene wallpaper lives and how it is drawn.
struct SceneSetup<'a> {
    path: &'a Path,
    /// The path as given, which is the key of this wallpaper's saved settings.
    settings_path: &'a Path,
    we_assets: Option<PathBuf>,
    settings: &'a AppSettings,
    fps: u32,
}

/// One monitor of a scene wallpaper.
struct SceneTarget {
    surface: SceneMonitorSurface,
    drawn: bool,
}

/// What one frame of a GPU runner draws with; rebuilt whole after a device loss.
struct GpuBundle<R> {
    // Fields drop in order: the canvas, the surfaces and the renderer go before the device.
    /// One picture for every display (span, or clone with displays of one shape).
    shared: Option<Shared>,
    share: ShareMode,
    targets: HashMap<String, SceneTarget>,
    renderer: R,
    gpu: GpuContext,
}

/// How a GPU runner may share one picture between its displays.
#[derive(Clone, Copy)]
struct ShareMode {
    span: bool,
    /// The content is drawn at its own pixel size, so clone mode needs displays of one size.
    unscaled: bool,
}

impl<R> GpuBundle<R> {
    fn new(
        gpu: GpuContext,
        targets: HashMap<String, SceneTarget>,
        renderer: R,
        host: &DesktopHost,
        share: ShareMode,
    ) -> Result<Self, String> {
        let mut shared = None;
        Shared::sync(
            &mut shared,
            &gpu,
            target_format(&targets)?,
            host,
            share.span,
            share.unscaled,
        );
        Ok(Self {
            shared,
            share,
            targets,
            renderer,
            gpu,
        })
    }

    /// The same surfaces and device with another renderer, made by `make` from the old one.
    fn with_renderer<S>(self, make: impl FnOnce(&GpuContext, R) -> S) -> GpuBundle<S> {
        let Self {
            shared,
            share,
            targets,
            renderer,
            gpu,
        } = self;
        GpuBundle {
            renderer: make(&gpu, renderer),
            shared,
            share,
            targets,
            gpu,
        }
    }

    /// Follows display changes: the surfaces, and the shared picture.
    fn sync(&mut self, host: &DesktopHost, events: &HostFrameEvents) -> Result<(), String> {
        let diff = &events.topology_diff;
        if diff.added.is_empty() && diff.updated.is_empty() && diff.removed.is_empty() {
            return Ok(());
        }
        sync_targets(&self.gpu, host, events, &mut self.targets)?;
        if let Ok(format) = target_format(&self.targets)
            && Shared::sync(
                &mut self.shared,
                &self.gpu,
                format,
                host,
                self.share.span,
                self.share.unscaled,
            )
        {
            // Every display shows another part of the picture now.
            for target in self.targets.values_mut() {
                target.drawn = false;
            }
        }
        Ok(())
    }

    /// Draws the displays that `due` accepts, through the shared picture when there is one.
    fn draw(
        &mut self,
        due: impl Fn(&str, &SceneTarget) -> bool,
        draw: impl FnMut(&mut R, &GpuContext, DrawInto<'_>) -> Result<(), RenderError>,
    ) -> Result<bool, String> {
        let Self {
            shared,
            targets,
            renderer,
            gpu,
            ..
        } = self;
        let due: Vec<_> = targets
            .iter_mut()
            .filter(|(name, t)| due(name, t))
            .map(|(name, t)| (name, &mut t.surface, &mut t.drawn))
            .collect();
        let any = !due.is_empty();
        let mut draw = draw;
        draw_due(gpu, shared.as_ref(), due, |into| draw(renderer, gpu, into))?;
        Ok(any)
    }

    /// `0..1` of display `name` as `0..1` of what the renderer draws.
    fn map(&self, name: &str, local: (f32, f32)) -> (f32, f32) {
        Shared::map(self.shared.as_ref(), name, local)
    }
}

/// Rebuilds allowed within [`REBUILD_WINDOW`] before a worker gives up after device losses.
const MAX_REBUILDS: usize = 3;
const REBUILD_WINDOW: Duration = Duration::from_secs(60);
const DEVICE_LOST: &str = "GPU device lost";

/// Counts recent rebuilds after GPU device losses.
#[derive(Default)]
struct RebuildBudget {
    times: std::collections::VecDeque<Instant>,
}

impl RebuildBudget {
    /// Records a rebuild at `now` unless [`MAX_REBUILDS`] happened within the window.
    fn allow(&mut self, now: Instant) -> bool {
        while self
            .times
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= REBUILD_WINDOW)
        {
            self.times.pop_front();
        }
        if self.times.len() >= MAX_REBUILDS {
            return false;
        }
        self.times.push_back(now);
        true
    }
}

/// Replaces the bundle in `slot` after a device loss. The old bundle is dropped before the new
/// one is built. Returns whether it was rebuilt; an error once the budget is spent or a rebuild
/// fails.
fn recover<B>(
    slot: &mut Option<B>,
    is_lost: impl Fn(&B) -> bool,
    rebuild: impl FnOnce() -> Result<B, String>,
    budget: &mut RebuildBudget,
    now: Instant,
) -> Result<bool, String> {
    let Some(bundle) = slot.as_ref() else {
        return Err(DEVICE_LOST.to_string());
    };
    if !is_lost(bundle) {
        return Ok(false);
    }
    if !budget.allow(now) {
        return Err(DEVICE_LOST.to_string());
    }
    println!("{DEVICE_LOST}; rebuilding the renderer.");
    *slot = None;
    *slot = Some(rebuild()?);
    Ok(true)
}

/// The bundle of a GPU runner after [`recover`].
fn current<B>(slot: &mut Option<B>) -> Result<&mut B, String> {
    slot.as_mut().ok_or_else(|| DEVICE_LOST.to_string())
}

/// Displays whose old Metal layer still shows the last frame of a dropped bundle. Each `wgpu`
/// surface adds a layer that is never taken away, so after a rebuild the old one is removed once
/// the new surface has drawn (see `WallpaperWindow::drop_stale_metal_layers`).
#[derive(Default)]
struct StaleLayers(HashSet<String>);

impl StaleLayers {
    /// Records the displays of a freshly built bundle.
    fn mark(&mut self, names: impl IntoIterator<Item = String>) {
        self.0.extend(names);
    }

    /// Returns and forgets the displays whose new surface has drawn (`Some(true)`); forgets the
    /// displays that are gone (`None`) and keeps those not drawn yet (`Some(false)`).
    fn take_ready(&mut self, drawn: impl Fn(&str) -> Option<bool>) -> Vec<String> {
        let mut ready = Vec::new();
        self.0.retain(|name| match drawn(name) {
            Some(true) => {
                ready.push(name.clone());
                false
            }
            Some(false) => true,
            None => false,
        });
        ready
    }

    /// Removes the old Metal layers of the displays whose new surface has drawn.
    fn sweep(&mut self, host: &DesktopHost, drawn: impl Fn(&str) -> Option<bool>) {
        if self.0.is_empty() {
            return;
        }
        for name in self.take_ready(drawn) {
            if let Some(window) = find(host, &name) {
                window.drop_stale_metal_layers();
            }
        }
    }
}

/// Loads the scene for the displays of `host`; `span` draws one scene across all of them.
fn build_scene(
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
        crate::macos_span::Picture::for_host(host, share.span, share.unscaled, max_side)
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
fn run_scene(setup: &SceneSetup<'_>, options: &RunOptions) -> Result<(), String> {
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

/// One GPU context and a surface per monitor, for the runners that redraw every frame.
fn scene_targets(host: &DesktopHost) -> Result<(GpuContext, HashMap<String, SceneTarget>), String> {
    let config = GpuContextConfig::default();
    let instance = GpuContext::create_instance(config);
    let mut raw = Vec::new();
    for window in host.windows() {
        let bounds = window.monitor().bounds;
        raw.push((
            window.monitor().device_name.clone(),
            create_surface(&instance, window)?,
            (bounds.width().max(1), bounds.height().max(1)),
        ));
    }
    let first = raw.first().map(|(_, surface, _)| surface);
    let gpu = GpuContext::new(instance, first, config).map_err(|e| e.to_string())?;

    let mut targets = HashMap::new();
    for (name, surface, (width, height)) in raw {
        targets.insert(name, scene_target(&gpu, surface, width, height)?);
    }
    Ok((gpu, targets))
}

fn target_format(targets: &HashMap<String, SceneTarget>) -> Result<wgpu::TextureFormat, String> {
    targets
        .values()
        .next()
        .map(|t| t.surface.format())
        .ok_or_else(|| "no monitor surface".to_string())
}

/// Follows display changes.
fn sync_targets(
    gpu: &GpuContext,
    host: &DesktopHost,
    events: &HostFrameEvents,
    targets: &mut HashMap<String, SceneTarget>,
) -> Result<(), String> {
    for name in &events.topology_diff.removed {
        targets.remove(name);
    }
    for monitor in &events.topology_diff.updated {
        if let Some(target) = targets.get_mut(&monitor.device_name) {
            let bounds = monitor.bounds;
            if let Err(err) = target.surface.resize(gpu, bounds.width(), bounds.height()) {
                tracing::warn!("cannot resize the scene on {}: {err}", monitor.device_name);
            }
            target.drawn = false;
        }
    }
    for monitor in &events.topology_diff.added {
        if let Some(window) = find(host, &monitor.device_name) {
            let surface = create_surface(gpu.instance(), window)?;
            let bounds = window.monitor().bounds;
            let target = scene_target(gpu, surface, bounds.width(), bounds.height())?;
            targets.insert(monitor.device_name.clone(), target);
        }
    }
    Ok(())
}

/// Renders a Live2D model behind the desktop icons on every display; it follows the cursor, and a
/// click on the empty desktop can trigger a tap motion. Motion sound is not played.
fn run_live2d(setup: &SceneSetup<'_>, options: &RunOptions) -> Result<(), String> {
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

fn scene_target(
    gpu: &GpuContext,
    surface: wgpu::Surface<'static>,
    width: u32,
    height: u32,
) -> Result<SceneTarget, String> {
    let surface = SceneMonitorSurface::new(
        gpu,
        frame_render::WallpaperTarget::Native(surface),
        width,
        height,
    )
    .map_err(|e| e.to_string())?;
    Ok(SceneTarget {
        surface,
        drawn: false,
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

fn target_fps(args: &[String], settings: &AppSettings) -> u32 {
    parse_opt_u64_flag(args, "--fps")
        .map_or(settings.target_fps, |v| v.min(240) as u32)
        .max(1)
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
    /// A scene folder or `.pkg` file.
    Scene(PathBuf),
    /// A `.model3.json` file or a Live2D project folder.
    Live2D(PathBuf),
    /// The built-in Music wallpaper.
    Music,
    /// A web wallpaper: its folder and the entry page inside it.
    Web {
        root: PathBuf,
        entry: String,
    },
}

fn media_for_file(path: &Path) -> Option<Media> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".model3.json") {
        return Some(Media::Live2D(path.to_path_buf()));
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => Some(Media::Image(path.to_path_buf())),
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "gif" => {
            Some(Media::Video(path.to_path_buf()))
        }
        "pkg" => Some(Media::Scene(path.to_path_buf())),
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
    if frame_scene::is_music_wallpaper_dir(&path) {
        return Ok(Media::Music);
    }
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
        WallpaperType::Scene => return Ok(Media::Scene(path)),
        WallpaperType::Live2D => return Ok(Media::Live2D(path)),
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

/// Shows the Music wallpaper behind the desktop icons on every display until Ctrl-C.
pub(crate) fn cmd_run_music(args: &[String]) -> Result<(), String> {
    let config_path = parse_str_flag(args, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(AppSettings::default_path);
    let settings = AppSettings::load_or_default(&config_path)?;
    let mut options = RunOptions::from_args(args);
    options.pause_policy = build_pause_policy(&settings, FullscreenPauseScope::PerMonitor);
    options.icon_cover_after = icon_cover_after(settings.hide_desktop_icons_minutes);
    music_wallpaper::run(&settings, target_fps(args, &settings), &options, args)
}

/// Player settings of a video wallpaper from its display override.
fn video_config(display: &WallpaperDisplayOverride, volume: u8) -> VideoPlayerConfig {
    VideoPlayerConfig {
        scale_mode: VideoScaleMode::parse(&display.alignment).unwrap_or(VideoScaleMode::Fill),
        volume: f64::from(volume),
        speed: f64::from(display.playback_speed),
        flip_x: display.flip_x,
        flip_y: display.flip_y,
        brightness: f64::from((display.brightness - 1.0) * 100.0),
        contrast: f64::from((display.contrast - 1.0) * 100.0),
        saturation: f64::from((display.saturation - 1.0) * 100.0),
        hue: f64::from(display.hue / 1.8),
        gamma: f64::from((display.gamma - 1.0) * 100.0),
        zoom: display.zoom,
        position: (display.position_x, display.position_y),
        // A video that is to play once must be able to reach its end.
        loop_file: display.stop_after != Some(0),
        ..VideoPlayerConfig::default()
    }
}

/// Mirroring of an image wallpaper from its display override.
const fn image_flip(display: &WallpaperDisplayOverride) -> ImageFlip {
    ImageFlip {
        x: display.flip_x,
        y: display.flip_y,
    }
}

/// The display the worker shows on: the `--monitor` flag, else the default display, unless the
/// user chose all displays (`--all-displays`, or a restored all-displays wallpaper); `None`
/// means every display.
fn target_monitor(
    args: &[String],
    settings: &AppSettings,
    explicit: Option<String>,
) -> Option<String> {
    if explicit.is_some() {
        return explicit;
    }
    let restoring = args.first().is_none_or(|a| a.starts_with("--"));
    // Span mode covers every display.
    if crate::phase5::wants_all_displays(args, settings, restoring)
        || args.iter().any(|a| a == "--span")
    {
        return None;
    }
    let default = settings.resolved_default_monitor();
    (default != "default").then(|| default.to_string())
}

/// Shows the given (or saved) wallpaper; this is the worker the manager UI starts.
/// Manager flag: fade the windows in over the wallpaper they replace (#181). The manager side is
/// `FADE_IN_ARG` in `crates/ui/src/macos/worker.rs`.
const FADE_IN_ARG: &str = "--fade-in";

pub(crate) fn cmd_run_wallpaper(args: &[String]) -> Result<(), String> {
    frame_desktop_host::set_reveal_fade(args.iter().any(|a| a == FADE_IN_ARG));
    let config_path = parse_str_flag(args, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(AppSettings::default_path);
    let settings = AppSettings::load_or_default(&config_path)?;
    let mut options = RunOptions::from_args(args);
    options.monitor = target_monitor(args, &settings, options.monitor.take());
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
    options.icon_cover_after = icon_cover_after(settings.hide_desktop_icons_minutes);

    let volume =
        parse_opt_u64_flag(args, "--volume").map_or(settings.master_volume, |v| v.min(100) as u8);
    let unmute = volume > 0
        && !args.iter().any(|a| a == "--mute")
        && (args.iter().any(|a| a == "--unmute") || !settings.muted);
    if parse_str_flag(args, "--music").is_some() {
        options.music_flags = args.to_vec();
    }
    options.audible = unmute;
    options.volume = volume;
    options.single_decode = settings.single_decode_clone
        && settings.display_mode.eq_ignore_ascii_case("clone")
        && options.monitor.is_none();
    options.other_audio = OtherAudioSettings::from_settings(&settings);
    let display = settings.display_override_for_path(&path);
    match media {
        Media::Image(file) => {
            let fit = match display.alignment.as_str() {
                "contain" | "center" => ImageFit::Fit,
                "stretch" => ImageFit::Stretch,
                _ => ImageFit::Fill,
            };
            let placement = ImagePlacement {
                fit,
                flip: image_flip(&display),
                zoom: display.zoom,
                position: [display.position_x, display.position_y],
            };
            run_image(&file, placement, &options)
        }
        Media::Video(file) => {
            let config = video_config(&display, volume);
            options.stop_after = display.stop_after;
            let other_audio = OtherAudioSettings::from_settings(&settings);
            run_video(&file, &config, unmute, &other_audio, &options)
        }
        Media::Scene(scene) => {
            let setup = SceneSetup {
                path: &scene,
                settings_path: &path,
                we_assets: parse_str_flag(args, "--we-assets").map(PathBuf::from),
                settings: &settings,
                fps: target_fps(args, &settings),
            };
            run_scene(&setup, &options)
        }
        Media::Live2D(model) => {
            let setup = SceneSetup {
                path: &model,
                settings_path: &path,
                we_assets: None,
                settings: &settings,
                fps: target_fps(args, &settings),
            };
            run_live2d(&setup, &options)
        }
        Media::Music => {
            music_wallpaper::run(&settings, target_fps(args, &settings), &options, args)
        }
        Media::Web { root, entry } => {
            let fps = target_fps(args, &settings);
            let config = web_config(&root, &entry, &settings, &path, fps, !unmute);
            let other_audio = OtherAudioSettings::from_settings(&settings);
            run_web(
                &config,
                &other_audio,
                !settings.sound_reaction_off,
                &options,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_cover_is_off_at_zero_and_capped_at_a_day() {
        assert_eq!(icon_cover_after(0), None);
        assert_eq!(icon_cover_after(5), Some(Duration::from_secs(300)));
        assert_eq!(icon_cover_after(10_000), Some(Duration::from_secs(86_400)));
    }

    #[test]
    fn frame_pacer_keeps_the_period_when_a_frame_runs_late() {
        let frame = Duration::from_millis(30);
        let t0 = Instant::now();
        let mut pacer = FramePacer::default();
        // First frame: a full frame from now.
        assert_eq!(pacer.wait(frame, t0), frame);
        // The wait overshot by 2 ms and the frame took 5 ms: the deadline still moves by 30 ms.
        let now = t0 + frame + Duration::from_millis(7);
        assert_eq!(pacer.wait(frame, now), Duration::from_millis(23));
        // Far behind: no burst, the deadline restarts at now.
        let late = t0 + Duration::from_millis(500);
        assert_eq!(pacer.wait(frame, late), Duration::ZERO);
        assert_eq!(pacer.wait(frame, late), frame);
        pacer.reset();
        let later = late + Duration::from_secs(1);
        assert_eq!(pacer.wait(frame, later), frame);
    }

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

    #[test]
    fn video_config_follows_the_display_override() {
        for (x, y, rotate_180, render_flip_y) in [
            (false, false, false, true),
            (true, false, true, false),
            (false, true, false, false),
            (true, true, true, true),
        ] {
            let display = frame_scene::WallpaperDisplayOverride {
                alignment: "contain".into(),
                playback_speed: 1.5,
                flip_x: x,
                flip_y: y,
                ..Default::default()
            };
            let config = video_config(&display, 40);
            assert_eq!((config.flip_x, config.flip_y), (x, y));
            assert_eq!(
                frame_video::player::render_flip(config.flip_x, config.flip_y),
                frame_video::player::RenderFlip {
                    rotate_180,
                    render_flip_y
                }
            );
            assert_eq!(config.scale_mode, VideoScaleMode::parse("contain").unwrap());
            assert!((config.speed - 1.5).abs() < f64::EPSILON);
            assert!((config.volume - 40.0).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn video_config_carries_the_colour_controls() {
        let neutral = video_config(&frame_scene::WallpaperDisplayOverride::default(), 40);
        for v in [
            neutral.brightness,
            neutral.contrast,
            neutral.saturation,
            neutral.hue,
            neutral.gamma,
        ] {
            assert!(v.abs() < 1e-6);
        }
        let display = frame_scene::WallpaperDisplayOverride {
            brightness: 1.5,
            contrast: 0.5,
            saturation: 2.0,
            hue: 90.0,
            gamma: 1.25,
            ..Default::default()
        };
        let config = video_config(&display, 40);
        assert!((config.brightness - 50.0).abs() < 1e-3);
        assert!((config.contrast + 50.0).abs() < 1e-3);
        assert!((config.saturation - 100.0).abs() < 1e-3);
        assert!((config.hue - 50.0).abs() < 1e-3);
        assert!((config.gamma - 25.0).abs() < 1e-3);
    }

    #[test]
    fn the_default_display_does_not_narrow_a_choice_of_all_displays() {
        let args = |list: &[&str]| list.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let mut settings = AppSettings {
            default_monitor: "Display 2".to_string(),
            ..AppSettings::default()
        };
        // The manager asked for all displays.
        assert_eq!(
            target_monitor(&args(&["/w", "--all-displays"]), &settings, None),
            None
        );
        // A named wallpaper without a display goes to the default display.
        assert_eq!(
            target_monitor(&args(&["/w"]), &settings, None).as_deref(),
            Some("Display 2")
        );
        // An explicit display wins.
        assert_eq!(
            target_monitor(
                &args(&["--all-displays"]),
                &settings,
                Some("Display 1".into())
            )
            .as_deref(),
            Some("Display 1")
        );
        // A restore brings back an all-displays wallpaper as it was.
        settings.set_monitor_wallpaper("default", PathBuf::from("a"));
        assert_eq!(target_monitor(&args(&[]), &settings, None), None);
        settings.set_monitor_wallpaper("Display 2", PathBuf::from("b"));
        assert_eq!(
            target_monitor(&args(&[]), &settings, None).as_deref(),
            Some("Display 2")
        );
    }

    #[test]
    fn image_flip_follows_the_display_override() {
        let display = frame_scene::WallpaperDisplayOverride {
            flip_y: true,
            ..Default::default()
        };
        assert_eq!(image_flip(&display), ImageFlip { x: false, y: true });
        assert_eq!(
            image_flip(&frame_scene::WallpaperDisplayOverride::default()),
            ImageFlip::default()
        );
    }

    #[test]
    fn a_music_folder_is_the_music_wallpaper() {
        let dir = std::env::temp_dir().join(format!("frame-tools-music-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(frame_scene::MUSIC_MANIFEST_FILE),
            r#"{"kind":"now_playing"}"#,
        )
        .unwrap();
        assert_eq!(resolve_media(&dir), Ok(Media::Music));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_is_chosen_by_extension() {
        let image = PathBuf::from("/w/a.PNG");
        let video = PathBuf::from("/w/a.gif");
        assert_eq!(media_for_file(&image), Some(Media::Image(image.clone())));
        assert_eq!(media_for_file(&video), Some(Media::Video(video.clone())));
        let scene = PathBuf::from("/w/scene.pkg");
        assert_eq!(media_for_file(&scene), Some(Media::Scene(scene.clone())));
        assert_eq!(media_for_file(Path::new("/w/noext")), None);
        let model = PathBuf::from("/w/Hiyori.Model3.json");
        assert_eq!(media_for_file(&model), Some(Media::Live2D(model.clone())));
        assert_eq!(media_for_file(Path::new("/w/project.json")), None);
    }

    #[test]
    fn a_live2d_folder_is_recognized() {
        let dir = std::env::temp_dir().join(format!("frame-live2d-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.model3.json"), "{}").unwrap();
        let media = resolve_media(&dir);
        let expected = dir.canonicalize().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(media, Ok(Media::Live2D(expected)));
    }

    const NO_CLICKS: ShortClicks = ShortClicks {
        count: 0,
        on_desktop: false,
        repress: false,
    };

    fn clicks(count: u32, on_desktop: bool, repress: bool) -> ShortClicks {
        ShortClicks {
            count,
            on_desktop,
            repress,
        }
    }

    fn kinds(events: Vec<PointerEvent>) -> Vec<PointerKind> {
        events.into_iter().map(|e| e.kind).collect()
    }

    fn buttons(events: &[PointerEvent]) -> Vec<(bool, bool)> {
        events
            .iter()
            .filter_map(|e| match e.kind {
                PointerKind::Button(down) => Some((down, e.short)),
                PointerKind::Move(_) | PointerKind::Leave => None,
            })
            .collect()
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
        let mut pointer = Pointer::default();
        let step = |pointer: &mut Pointer, c: CursorSnapshot, down| -> Vec<PointerKind> {
            kinds(pointer.update(Some(&c), down, NO_CLICKS))
        };
        assert_eq!(
            step(&mut pointer, cursor(1, true), false),
            [PointerKind::Move(0)]
        );
        // The hover target is already current, so the press needs no move first.
        assert_eq!(
            step(&mut pointer, cursor(1, true), true),
            [PointerKind::Button(true), PointerKind::Move(1)]
        );
        assert_eq!(
            step(&mut pointer, cursor(2, true), false),
            [PointerKind::Move(0), PointerKind::Button(false)]
        );
        // A press on another window is not forwarded; the page only hears that it was left.
        assert_eq!(
            step(&mut pointer, cursor(2, false), true),
            [PointerKind::Leave]
        );
        step(&mut pointer, cursor(2, false), false);
        step(&mut pointer, cursor(2, true), true);
        // Dragging onto another monitor does not report the button as held there.
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..cursor(5, true)
        };
        assert_eq!(step(&mut pointer, other, true), [PointerKind::Move(0)]);
    }

    #[test]
    fn hover_moves_stop_off_the_desktop_after_one_leave() {
        let cursor = |x, over_desktop| CursorSnapshot {
            over_desktop,
            ..desktop_cursor(x)
        };
        let mut pointer = Pointer::default();
        assert_eq!(
            kinds(pointer.update(Some(&cursor(1, true)), false, NO_CLICKS)),
            [PointerKind::Move(0)]
        );
        // Over another window: one leave, so the page's hover ends, then nothing.
        let left = pointer.update(Some(&cursor(2, false)), false, NO_CLICKS);
        assert_eq!(kinds_at(&left), [(PointerKind::Leave, "1", (2, 0))]);
        assert_eq!(
            pointer.update(Some(&cursor(3, false)), false, NO_CLICKS),
            []
        );
        assert_eq!(
            pointer.update(Some(&cursor(4, false)), false, NO_CLICKS),
            []
        );
        // Back on the desktop, moves resume.
        let back = pointer.update(Some(&cursor(5, true)), false, NO_CLICKS);
        assert_eq!(kinds(back), [PointerKind::Move(0)]);
    }

    #[test]
    fn the_display_the_pointer_leaves_hears_of_it_once() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(3)), false, NO_CLICKS);
        let other = |x| CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(x)
        };
        // The first display is left where the pointer was last seen on it.
        let events = pointer.update(Some(&other(9)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Leave, "1", (3, 0)),
                (PointerKind::Move(0), "2", (9, 0))
            ]
        );
        let events = pointer.update(Some(&other(10)), false, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(0), "2", (10, 0))]);
        // And back.
        let events = pointer.update(Some(&desktop_cursor(4)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Leave, "2", (10, 0)),
                (PointerKind::Move(0), "1", (4, 0))
            ]
        );
    }

    #[test]
    fn a_display_holding_a_press_is_left_after_the_release() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        // Dragged over another window: the press keeps the page, no leave yet.
        let over_window = CursorSnapshot {
            over_desktop: false,
            ..desktop_cursor(5)
        };
        let events = pointer.update(Some(&over_window), true, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(1), "1", (5, 0))]);
        // Released there: the release, then the leave.
        let events = pointer.update(Some(&over_window), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Button(false), "1", (5, 0)),
                (PointerKind::Leave, "1", (5, 0))
            ]
        );
        assert_eq!(pointer.update(Some(&over_window), false, NO_CLICKS), []);

        // Dragged onto another display and released there.
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(9)
        };
        let events = pointer.update(Some(&other), true, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(0), "2", (9, 0))]);
        let events = pointer.update(Some(&other), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Button(false), "1", (1, 0)),
                (PointerKind::Leave, "1", (1, 0))
            ]
        );
    }

    #[test]
    fn a_release_on_the_desktop_needs_no_leave() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(2)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Move(0), "1", (2, 0)),
                (PointerKind::Button(false), "1", (2, 0))
            ]
        );
    }

    fn kinds_at(events: &[PointerEvent]) -> Vec<(PointerKind, &str, (i32, i32))> {
        events
            .iter()
            .map(|e| (e.kind, e.monitor.as_str(), e.at))
            .collect()
    }

    fn desktop_cursor(x: i32) -> CursorSnapshot {
        CursorSnapshot {
            monitor_device: "1".into(),
            screen_xy: (x, 0),
            local_px: (x, 0),
            normalized_xy: (0.0, 0.0),
            over_desktop: true,
        }
    }

    #[test]
    fn a_short_click_on_the_desktop_sends_down_and_up() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(3)), false, clicks(1, true, false));
        let kinds: Vec<_> = events.iter().map(|e| &e.kind).collect();
        assert_eq!(
            kinds,
            [
                &PointerKind::Move(0),
                &PointerKind::Button(true),
                &PointerKind::Button(false)
            ]
        );
        assert!(events.iter().all(|e| e.at == (3, 0) && e.monitor == "1"));
        // The move is not sent twice on the next poll.
        assert_eq!(
            pointer.update(Some(&desktop_cursor(3)), false, NO_CLICKS),
            []
        );
    }

    #[test]
    fn each_short_click_sends_one_pair_up_to_the_cap() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let pair = [(true, true), (false, true)];
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(2, true, false));
        assert_eq!(buttons(&events), pair.repeat(2));
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(3, true, false));
        assert_eq!(buttons(&events), pair.repeat(3));
        // A stalled poll cannot flood the page.
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(40, true, false));
        assert_eq!(buttons(&events), pair.repeat(MAX_SHORT_CLICKS as usize));
    }

    #[test]
    fn short_clicks_before_a_held_press_come_first() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(1)), true, clicks(2, true, false));
        assert_eq!(
            buttons(&events),
            [
                (true, true),
                (false, true),
                (true, true),
                (false, true),
                (true, false)
            ]
        );
    }

    #[test]
    fn a_short_click_off_the_desktop_sends_nothing() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        assert_eq!(
            pointer.update(Some(&desktop_cursor(1)), false, clicks(2, false, false)),
            []
        );
        assert_eq!(pointer.update(None, false, clicks(1, true, false)), []);
    }

    #[test]
    fn a_short_click_while_the_button_is_held_is_ignored() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(1)), true, clicks(1, true, false));
        assert_eq!(buttons(&events), []);
    }

    #[test]
    fn a_short_click_after_a_release_follows_the_release() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let kinds = kinds(pointer.update(Some(&desktop_cursor(1)), false, clicks(1, true, false)));
        assert_eq!(
            kinds,
            [
                PointerKind::Move(0),
                PointerKind::Button(false),
                PointerKind::Button(true),
                PointerKind::Button(false)
            ]
        );
    }

    #[test]
    fn a_repress_while_held_sends_up_then_down() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(2)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(6)), true, clicks(0, false, true));
        assert_eq!(buttons(&events), [(false, false), (true, false)]);
        // The release is where the held press was last seen, the new press where it is now.
        let at: Vec<_> = events
            .iter()
            .filter(|e| matches!(e.kind, PointerKind::Button(_)))
            .map(|e| e.at)
            .collect();
        assert_eq!(at, [(2, 0), (6, 0)]);
        // The new press is held.
        assert_eq!(
            kinds(pointer.update(Some(&desktop_cursor(7)), true, NO_CLICKS)),
            [PointerKind::Move(1)]
        );
        // Short clicks between the release and the new press come between them.
        let events = pointer.update(Some(&desktop_cursor(7)), true, clicks(1, true, true));
        assert_eq!(
            buttons(&events),
            [(false, false), (true, true), (false, true), (true, false)]
        );
    }

    #[test]
    fn a_repress_on_another_monitor_releases_on_the_first() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(9)
        };
        let events = pointer.update(Some(&other), true, clicks(0, false, true));
        let presses: Vec<_> = events
            .iter()
            .filter_map(|e| match e.kind {
                PointerKind::Button(down) => Some((down, e.monitor.as_str(), e.at)),
                PointerKind::Move(_) | PointerKind::Leave => None,
            })
            .collect();
        assert_eq!(presses, [(false, "1", (1, 0)), (true, "2", (9, 0))]);
    }

    #[test]
    fn a_repress_off_the_desktop_only_releases() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let off = CursorSnapshot {
            over_desktop: false,
            ..desktop_cursor(4)
        };
        let events = pointer.update(Some(&off), true, clicks(0, false, true));
        assert_eq!(buttons(&events), [(false, false)]);
        assert_eq!(pointer.update(Some(&off), false, NO_CLICKS), []);
    }

    #[test]
    fn a_paused_display_gets_only_plain_releases() {
        let event = |kind, short| PointerEvent {
            monitor: "1".into(),
            at: (0, 0),
            kind,
            short,
        };
        for (kind, short) in [
            (PointerKind::Move(0), false),
            (PointerKind::Button(true), false),
            (PointerKind::Button(true), true),
            (PointerKind::Button(false), true),
        ] {
            assert!(!event(kind, short).reaches(true));
        }
        assert!(event(PointerKind::Button(false), false).reaches(true));
        // A paused page is still told that the pointer left, so its hover does not stay.
        assert!(event(PointerKind::Leave, false).reaches(true));
        assert!(event(PointerKind::Button(true), true).reaches(false));
        assert!(event(PointerKind::Move(0), false).reaches(false));
    }

    struct FakeBundle {
        lost: bool,
        generation: u32,
    }

    #[test]
    fn a_lost_device_is_rebuilt_until_the_budget_is_spent() {
        let mut budget = RebuildBudget::default();
        let mut slot = Some(FakeBundle {
            lost: false,
            generation: 0,
        });
        let start = Instant::now();
        let mut built = 0;
        let mut step = |slot: &mut Option<FakeBundle>, budget: &mut RebuildBudget, secs| {
            recover(
                slot,
                |b| b.lost,
                || {
                    built += 1;
                    Ok(FakeBundle {
                        lost: false,
                        generation: built,
                    })
                },
                budget,
                start + Duration::from_secs(secs),
            )
        };
        // Nothing happens while the device is fine.
        assert_eq!(step(&mut slot, &mut budget, 0), Ok(false));
        for (secs, generation) in [(1, 1), (2, 2), (3, 3)] {
            slot.as_mut().unwrap().lost = true;
            assert_eq!(step(&mut slot, &mut budget, secs), Ok(true));
            assert_eq!(slot.as_ref().unwrap().generation, generation);
        }
        // A fourth loss inside the window gives up.
        slot.as_mut().unwrap().lost = true;
        assert!(step(&mut slot, &mut budget, 4).is_err());
    }

    #[test]
    fn old_rebuilds_leave_the_budget() {
        let mut budget = RebuildBudget::default();
        let start = Instant::now();
        for secs in 0..3 {
            assert!(budget.allow(start + Duration::from_secs(secs)));
        }
        assert!(!budget.allow(start + Duration::from_secs(10)));
        assert!(budget.allow(start + REBUILD_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn a_failed_rebuild_is_an_error() {
        let mut slot = Some(FakeBundle {
            lost: true,
            generation: 0,
        });
        let result = recover(
            &mut slot,
            |b| b.lost,
            || Err("no adapter".to_string()),
            &mut RebuildBudget::default(),
            Instant::now(),
        );
        assert_eq!(result, Err("no adapter".to_string()));
        assert!(slot.is_none());
    }

    #[test]
    fn stale_layers_wait_for_the_new_surface_to_draw() {
        let mut stale = StaleLayers::default();
        stale.mark(["a".to_string()]);
        assert!(stale.take_ready(|_| Some(false)).is_empty());
        assert_eq!(stale.take_ready(|_| Some(true)), vec!["a".to_string()]);
        // Swept once only.
        assert!(stale.take_ready(|_| Some(true)).is_empty());
    }

    #[test]
    fn stale_layers_forget_removed_displays() {
        let mut stale = StaleLayers::default();
        stale.mark(["gone".to_string(), "kept".to_string()]);
        let ready = stale.take_ready(|name| (name == "kept").then_some(false));
        assert!(ready.is_empty());
        assert_eq!(stale.take_ready(|_| Some(true)), vec!["kept".to_string()]);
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
