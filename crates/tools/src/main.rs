//! Developer CLI utilities (desktop embedding probes, GPU swapchain
//! benchmarks, Phase 1 animated color runner, Phase 2 video runner, and future format tools).

mod live2d;
mod macos;
mod own_music;
mod phase4b;
mod play_limit;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use frame_desktop_host::{AppPauseRule, AppRuleBehavior, FullscreenPauseScope, PausePolicy};
use frame_video::MpvLibrary;

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("unexpected panic");
        eprintln!("Worker panic at {loc}: {msg}");
    }));

    // Lossy, so that a file name that is not Unicode is reported as missing instead of a panic.
    let args: Vec<String> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    let result = match cmd {
        "run-image" => macos::cmd_run_image(&args[1..]),
        "run-video" => macos::cmd_run_video(&args[1..]),
        "run-wallpaper" => macos::cmd_run_wallpaper(&args[1..]),
        "video-thumb" => cmd_video_thumb(&args[1..]),
        "render-scene" => phase4b::cmd_render_scene(&args[1..]),
        "run-scene" => macos::cmd_run_scene(&args[1..]),
        "render-live2d" => live2d::cmd_render_live2d(&args[1..]),
        "widgets" => macos::widgets::cmd_widgets(&args[1..]),
        "render-widget" => macos::widgets::cmd_render_widget(&args[1..]),
        "run-live2d" => macos::cmd_run_live2d(&args[1..]),
        "run-music" => macos::cmd_run_music(&args[1..]),
        "probe-audio" => cmd_probe_audio(&args[1..]),
        "probe-desktop" | "test-gdi-embed" | "bench-wgpu-24h2" | "run-color" | "bench-video"
        | "run-web" | "test-web-shim" | "run-app" => Err(format!(
            "{cmd} is unsupported on this platform; only headless commands are available"
        )),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            print_help();
            Err(format!("unknown command: {other}"))
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn parse_u64_flag(args: &[String], flag: &str, default_val: u64) -> u64 {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag
            && let Some(val) = iter.next()
            && let Ok(parsed) = val.parse::<u64>()
        {
            return parsed;
        }
    }
    default_val
}

pub(crate) fn parse_opt_u64_flag(args: &[String], flag: &str) -> Option<u64> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag
            && let Some(val) = iter.next()
            && let Ok(parsed) = val.parse::<u64>()
        {
            return Some(parsed);
        }
    }
    None
}

pub(crate) fn parse_str_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag
            && let Some(val) = iter.next()
        {
            return Some(val.as_str());
        }
    }
    None
}

pub(crate) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

pub(crate) fn build_pause_policy(
    settings: &frame_scene::AppSettings,
    fullscreen_scope: FullscreenPauseScope,
) -> PausePolicy {
    let app_rules = settings
        .app_rules
        .iter()
        .map(|r| AppPauseRule {
            exe_name: r.exe_name.clone(),
            behavior: match r.action {
                frame_scene::AppRuleAction::Pause => AppRuleBehavior::Pause,
                frame_scene::AppRuleAction::KeepRunning => AppRuleBehavior::KeepRunning,
                frame_scene::AppRuleAction::Mute => AppRuleBehavior::Mute,
            },
        })
        .collect();
    PausePolicy {
        pause_on_fullscreen: settings.pause_on_fullscreen,
        pause_on_maximized: settings.pause_on_maximized,
        pause_on_focus: true && settings.pause_on_focus,
        pause_on_battery_saver: settings.pause_on_battery_saver,
        pause_on_energy_saver: settings.pause_on_energy_saver,
        pause_on_battery: settings.pause_on_battery,
        mute_on_fullscreen: settings.mute_on_fullscreen,
        mute_on_maximized: settings.mute_on_maximized,
        fullscreen_scope: if true && settings.pause_all_displays {
            FullscreenPauseScope::AllMonitors
        } else {
            fullscreen_scope
        },
        app_rules,
        ..PausePolicy::default()
    }
}

fn cmd_probe_audio(args: &[String]) -> Result<(), String> {
    let seconds = parse_u64_flag(args, "--seconds", 2).clamp(1, 30);
    let mut cap = frame_audio::WasapiLoopbackCapture::start();
    let start = Instant::now();
    let mut max_peak = 0.0f32;
    let mut ticks = 0u32;
    println!("Probing system audio capture for {seconds}s...");
    let others = frame_audio::OtherAudioMonitor::start();
    while start.elapsed() < Duration::from_secs(seconds) {
        thread::sleep(Duration::from_millis(200));
        let snap = cap.snapshot();
        max_peak = max_peak.max(snap.peak);
        let (l16, r16) = snap.downsample_16();
        let l_avg: f32 = l16.iter().sum::<f32>() / 16.0;
        let r_avg: f32 = r16.iter().sum::<f32>() / 16.0;
        ticks += 1;
        println!(
            "  [{:2}] peak={:.4}  L_avg={:.4}  R_avg={:.4}  silent={}  other_app_playing={}",
            ticks,
            snap.peak,
            l_avg,
            r_avg,
            snap.is_silent(),
            others.is_other_app_playing()
        );
    }
    cap.stop();
    println!("Audio probe complete: ticks={ticks}, max_peak={max_peak:.4}");
    Ok(())
}

fn print_help() {
    eprintln!(
        "Usage: frame-tools <command> [options]
        Headless commands:
          render-scene <in> --out <png> [--size WxH] [--time SEC] [--we-assets <path>]
          render-live2d <model3-or-dir> --out <png> [--width N] [--height N] [--time SEC]
          render-widget <id>... --out <png> [--scale N] [--folder <dir>] [--language <code>]
          video-thumb <video> <out.jpg-or-png> [--max-width N]
        Desktop commands (macOS):
          run-image <file> [--scale fill|fit|stretch] [--seconds N] [--monitor ID]
          run-video <video-or-gif> [--scale fill|fit|stretch|center] [--seconds N] [--monitor ID] [--unmute] [--volume 0..100]
          run-scene <scene-dir-or-pkg> [--fps N] [--seconds N] [--monitor ID] [--we-assets <path>]
          run-live2d <model3-or-dir> [--fps N] [--seconds N] [--monitor ID]
          run-wallpaper [<file-or-folder>] [--monitor ID] [--volume 0..100] [--mute|--unmute]
          run-music [--config <path>]
          widgets [--data <dir>] [--language <code>] [--seconds N]
        Diagnostics:
          probe-audio [--seconds N]
        Unsupported commands:
          probe-desktop, test-gdi-embed, bench-wgpu-24h2, run-color,
          bench-video, run-web, test-web-shim, run-app"
    );
}

fn cmd_video_thumb(args: &[String]) -> Result<(), String> {
    let input = args
        .first()
        .map(PathBuf::from)
        .ok_or_else(|| "usage: frame-tools video-thumb <video-path> <output-jpg>".to_string())?;
    let output = args.get(1).map(PathBuf::from).ok_or_else(|| {
        "usage: frame-tools video-thumb <video-path> <output-jpg> [--max-width N]".to_string()
    })?;
    let max_width = parse_u64_flag(&args[2..], "--max-width", 480) as u32;
    let is_png = output
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !input.is_file() {
        return Err(format!("video input not found: {}", input.display()));
    }

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = TempDirGuard(
        std::env::temp_dir().join(format!("frame_vthumb_{}_{nanos}", std::process::id())),
    );
    std::fs::create_dir_all(&tmp_dir.0).map_err(|e| format!("failed to create temp dir: {e}"))?;

    let lib = MpvLibrary::load(None).map_err(|e| format!("failed to load libmpv: {e}"))?;
    let handle = lib
        .create_handle()
        .map_err(|e| format!("failed to create mpv handle: {e}"))?;

    for (opt, val) in [
        ("config", "no"),
        ("terminal", "no"),
        ("msg-level", "all=no"),
        ("audio", "no"),
        ("sub", "no"),
        ("ytdl", "no"),
        ("osc", "no"),
        ("osd-level", "0"),
        ("input-default-bindings", "no"),
        ("input-vo-keyboard", "no"),
        ("hwdec", "no"),
        ("vo", "image"),
        ("vo-image-format", if is_png { "png" } else { "jpg" }),
        (
            "vo-image-jpeg-quality",
            if max_width == 0 || max_width >= 1080 {
                "95"
            } else {
                "84"
            },
        ),
        ("frames", "1"),
        ("start", "0"),
    ] {
        // The macOS libmpv is built without Lua, so it has no `ytdl` or `osc` option.
        if true && matches!(opt, "ytdl" | "osc") {
            continue;
        }
        handle
            .set_option_string(opt, val)
            .map_err(|e| format!("mpv option {opt}={val} failed: {e}"))?;
    }
    let outdir_str = tmp_dir.0.to_string_lossy().into_owned();
    handle
        .set_option_string("vo-image-outdir", &outdir_str)
        .map_err(|e| format!("mpv option vo-image-outdir failed: {e}"))?;
    // Best-effort downscale inside FFmpeg swscale so library covers write a compact JPEG,
    // while `--max-width 0` preserves native full resolution for static desktop/lockscreen stills.
    if max_width > 0 {
        let vf = format!("scale={max_width}:-2");
        let _ = handle.set_option_string("vf", &vf);
    }

    handle
        .initialize()
        .map_err(|e| format!("mpv_initialize failed: {e}"))?;
    let input_str = input.to_string_lossy().into_owned();
    handle
        .command(&["loadfile", &input_str, "replace"])
        .map_err(|e| format!("mpv loadfile failed: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut finished = false;
    while Instant::now() < deadline {
        for ev in handle.drain_events_detailed() {
            match ev {
                frame_video::MpvEventKind::EndFile { .. } | frame_video::MpvEventKind::Shutdown => {
                    finished = true;
                }
                _ => {}
            }
        }
        if finished {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    drop(handle);

    let generated = std::fs::read_dir(&tmp_dir.0)
        .map_err(|e| format!("failed to read temp dir: {e}"))?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                e.eq_ignore_ascii_case("jpg")
                    || e.eq_ignore_ascii_case("jpeg")
                    || e.eq_ignore_ascii_case("png")
            })
        })
        .ok_or_else(|| "libmpv produced no cover image frame".to_string())?;

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let bytes = std::fs::read(&generated)
        .map_err(|e| format!("failed to read generated cover frame: {e}"))?;
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Err("generated cover frame is not a valid JPEG".to_string());
    }
    std::fs::write(&output, &bytes)
        .map_err(|e| format!("failed to write output thumbnail {}: {e}", output.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_flag_parsing_works() {
        let args = vec![
            "--seconds".to_string(),
            "5".to_string(),
            "--presentation".to_string(),
            "hwnd".to_string(),
            "--synthetic".to_string(),
        ];
        assert_eq!(parse_u64_flag(&args, "--seconds", 2), 5);
        assert_eq!(parse_opt_u64_flag(&args, "--seconds"), Some(5));
        assert_eq!(parse_opt_u64_flag(&args, "--fps"), None);
        assert_eq!(parse_str_flag(&args, "--presentation"), Some("hwnd"));
        assert!(has_flag(&args, "--synthetic"));
        assert!(!has_flag(&args, "--missing"));
    }
}
