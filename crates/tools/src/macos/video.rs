//! Video and GIF wallpapers through libmpv (`run-video`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use frame_desktop_host::{DEFAULT_DPI, DesktopHost, HostFrameEvents, WallpaperWindow};
use frame_video::{
    MPV_END_FILE_REASON_ERROR, MpvEventKind, MpvLibrary, VideoPlayer, VideoPlayerConfig,
    VideoScaleMode,
};

use crate::own_music::OwnMusic;
use crate::{parse_opt_u64_flag, parse_str_flag};

use super::audio::{OtherAudioMute, OtherAudioSettings};
use super::clone;
use super::gpu::find;
use super::play::{LiveSound, PlayStops};
use super::run::{POLL, Reveal, RunOptions, open_host, print_monitors, run_until_stopped};

const VIDEO_USAGE: &str = "usage: frame-tools run-video <file> [--scale fill|fit|stretch|center] \
     [--fps N] [--seconds N] [--monitor ID] [--unmute] [--volume 0..100]";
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
        max_fps: parse_opt_u64_flag(args, "--fps").map(|v| v.clamp(1, 240) as u32),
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

pub(super) fn run_video(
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
            && clone::can_share(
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
    // The manager may change the volume while it plays; new players take the latest.
    let mut config = config.clone();
    let mut live = LiveSound::default();
    let mut players: HashMap<String, VideoPlayer> = HashMap::new();
    for window in host.windows() {
        let player = start_player(&lib, window, path, &config)?;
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
                let player = start_player(&lib, window, path, &config)?;
                players.insert(monitor.device_name.clone(), player);
                stops.forget(&monitor.device_name);
            }
        }
        // The manager's replay shortcut rewinds the players; a new worker would blink.
        if super::play::take_replay() {
            stops.replay(players.iter_mut().map(|(name, p)| (name.as_str(), p)));
        }
        if let Some(volume) = live.poll() {
            config.volume = f64::from(volume) * 100.0;
            set_volume(players.values_mut(), music.as_mut(), volume);
        }
        other.set_paused(events.all_monitors_paused());
        // The sound rules (another app's sound, a covering window), a Mute rule for the front app
        // or the manager's mute.
        let silence = other.silenced(events.window_mute) || events.app_rule_mute || live.muted();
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
    let mut config = config.clone();
    let mut live = LiveSound::default();
    let mut player = Some(start_clone_player(lib, &host, path, &config, span)?);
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
            player = Some(start_clone_player(lib, host, path, &config, span)?);
            silenced = None;
            stops.forget(SHARED_PLAYER);
        }
        let player = player.as_mut().ok_or("no video player")?;
        if super::play::take_replay() {
            stops.replay([(SHARED_PLAYER, &mut *player)]);
        }
        let ((width, height), _) = shared_video_picture(host, span);
        player.fit_to_display(width, height);
        if let Some(volume) = live.poll() {
            config.volume = f64::from(volume) * 100.0;
            set_volume([&mut *player], music.as_mut(), volume);
        }
        let paused = events.all_monitors_paused();
        other.set_paused(paused);
        let silence = other.silenced(events.window_mute) || events.app_rule_mute || live.muted();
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
        .then(|| super::span::Picture::for_host(host, true, false, super::span::MAX_CANVAS_SIDE))
        .flatten();
    match picture {
        Some(picture) => (picture.size(), Some(picture.slice_list())),
        None => (clone::picture_size(&display_sizes(host)), None),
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
/// Plays the `players`, and the added `music`, at the manager's new volume (`0.0..=1.0`).
fn set_volume<'a>(
    players: impl IntoIterator<Item = &'a mut VideoPlayer>,
    music: Option<&mut OwnMusic>,
    volume: f32,
) {
    for player in players {
        if let Err(err) = player.set_volume(f64::from(volume) * 100.0) {
            eprintln!("Volume update warning: {err}");
        }
    }
    if let Some(music) = music {
        music.set_volume(volume);
    }
}

fn fit_players(host: &DesktopHost, players: &HashMap<String, VideoPlayer>) {
    for window in host.windows() {
        let monitor = window.monitor();
        if let Some(player) = players.get(&monitor.device_name) {
            let (width, height) = (monitor.bounds.width(), monitor.bounds.height());
            player.fit_to_display(width, height);
            let scale = f64::from(monitor.dpi_x) / f64::from(DEFAULT_DPI);
            player.fit_resolution(width, height, scale);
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
pub(super) fn audio_owner(host: &DesktopHost, has: impl Fn(&str) -> bool) -> Option<String> {
    host.windows()
        .iter()
        .map(WallpaperWindow::monitor)
        .filter(|m| has(&m.device_name))
        .max_by_key(|m| m.is_primary)
        .map(|m| m.device_name.clone())
}

pub(super) fn is_paused(events: &HostFrameEvents, monitor: &str) -> bool {
    events
        .pause_states
        .get(monitor)
        .is_some_and(|reason| reason.is_paused())
}
