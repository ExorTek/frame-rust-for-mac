//! `run-wallpaper` and `run-music`: picks the runner for a file or folder.

use std::path::{Path, PathBuf};

use frame_desktop_host::FullscreenPauseScope;
use frame_render::{ImageFit, ImageFlip, ImagePlacement};
use frame_scene::{AppSettings, WallpaperDisplayOverride, WallpaperProject, WallpaperType};
use frame_video::{VideoPlayerConfig, VideoScaleMode};

use crate::{build_pause_policy, has_flag, parse_opt_u64_flag, parse_str_flag};

use super::audio::OtherAudioSettings;
use super::gpu::SceneSetup;
use super::image::run_image;
use super::live2d::run_live2d;
use super::run::{RunOptions, icon_cover_after};
use super::scene::{run_scene, target_fps};
use super::video::run_video;
use super::web::{run_web, web_config};

const WALLPAPER_USAGE: &str = "usage: frame-tools run-wallpaper [<file-or-folder>] \
     [--monitor ID] [--volume 0..100] [--mute|--unmute] [--config FILE] [--ready-event NAME] \
     [--exit-on-stdin-eof] [--fade-in] [--fps N] [--we-assets DIR] [--seconds N]";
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
    super::music::run(&settings, target_fps(args, &settings), &options, args)
}

/// Player settings of a video wallpaper from its display override.
fn video_config(display: &WallpaperDisplayOverride, volume: u8, fps: u32) -> VideoPlayerConfig {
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
        // The frame-rate setting caps a faster video too.
        max_fps: Some(fps),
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
    if wants_all_displays(args, settings, restoring) || args.iter().any(|a| a == "--span") {
        return None;
    }
    let default = settings.resolved_default_monitor();
    (default != "default").then(|| default.to_string())
}

/// Whether the user chose all displays, so the default display must not narrow the wallpaper: the
/// manager says so with `--all-displays`, and a run from the settings alone (`restoring`) brings
/// back an all-displays wallpaper as it was.
fn wants_all_displays(flag_args: &[String], settings: &AppSettings, restoring: bool) -> bool {
    has_flag(flag_args, "--all-displays")
        || (restoring
            && settings.monitors.contains_key("default")
            && !settings
                .monitors
                .contains_key(settings.resolved_default_monitor()))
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
            let config = video_config(&display, volume, target_fps(args, &settings));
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
        Media::Music => super::music::run(&settings, target_fps(args, &settings), &options, args),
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
            let config = video_config(&display, 40, 30);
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
            assert_eq!(config.max_fps, Some(30));
        }
    }

    #[test]
    fn video_config_carries_the_colour_controls() {
        let neutral = video_config(&frame_scene::WallpaperDisplayOverride::default(), 40, 30);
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
        let config = video_config(&display, 40, 30);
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

    #[test]
    fn a_lively_web_folder_plays_as_a_web_page() {
        let dir = std::env::temp_dir().join(format!("frame-lively-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("LivelyInfo.json"),
            r#"{"Title":"Waves","Type":1,"FileName":"index.html","Arguments":"--audio"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
        let media = resolve_media(&dir);
        let expected = dir.canonicalize().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            media,
            Ok(Media::Web {
                root: expected,
                entry: "index.html".to_string(),
            })
        );
    }
}
