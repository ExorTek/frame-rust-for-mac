//! Phase 4b CLI subcommands:
//! - `render-scene`: deterministic off-screen PNG rendering of Wallpaper Engine scenes.
//! - `compare`: quantitative visual parity diff (PSNR, SSIM, p99 error, amplified diff PNG).
//! - `run-scene`: live multi-monitor behind-icons scene wallpaper runner.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use frame_audio::{
    AudioSpectrumSnapshot, MediaCover, MediaMetadataSnapshot,
    MediaPlaybackState as AudioMediaPlaybackState,
};
use frame_render::{
    GpuContext, GpuContextConfig, GpuPowerProfile, SceneAlignment, SceneAssetSource,
    SceneQualityConfig, SceneRenderer,
};

use crate::{has_flag, parse_str_flag};

/// Plays a scene from the start while the cursor follows `steps`, such as `1 0.5 0.5; 2 0.9 0.3 click`:
/// seconds, position on the screen and, optionally, `down`, `up` or `click`. Prints what the scene does.
fn play_pointer(
    renderer: &mut SceneRenderer,
    gpu: &GpuContext,
    size: (u32, u32),
    steps: &str,
    until_sec: f32,
) -> Result<Option<(f32, f32)>, String> {
    let mut pending = Vec::new();
    for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let mut words = step.split_whitespace();
        let mut number = || words.next().and_then(|word| word.parse::<f32>().ok());
        let (Some(time), Some(x), Some(y)) = (number(), number(), number()) else {
            return Err(format!(
                "`{step}` is not `<seconds> <x> <y> [down|up|click]`"
            ));
        };
        pending.push((time, (x, y), words.next().unwrap_or("").to_string()));
    }
    let mut pending = pending.into_iter().peekable();
    let mut cursor = None;
    let mut places = renderer.layer_places();
    let mut shared = renderer.shared_values();
    let mut playing: HashMap<String, String> = HashMap::new();
    for sound in renderer.take_sound_ops() {
        println!("  load {sound:?}");
    }
    let mut frame = 0u32;
    loop {
        let time = frame as f32 / 30.0;
        while let Some((_, (x, y), action)) = pending.next_if(|(at, ..)| *at <= time) {
            cursor = Some((x, y));
            renderer.dispatch_cursor_move(x, y);
            println!(
                "{time:6.2} {action} ({x}, {y}) {:?}",
                renderer.layers_under(x, y)
            );
            if matches!(action.as_str(), "down" | "click") {
                renderer.dispatch_cursor_down(x, y);
            }
            if matches!(action.as_str(), "up" | "click") {
                renderer.dispatch_cursor_up(x, y);
            }
        }
        renderer.follow_cursor(cursor);
        renderer
            .render_to_rgba(gpu, size.0, size.1, time, cursor)
            .map_err(|e| e.to_string())?;
        for sound in renderer.take_sound_ops() {
            println!("{time:6.2} {sound:?}");
        }
        let now = renderer.shared_values();
        for (name, value) in &now {
            // Numbers can change in every frame.
            let as_number = |value: Option<&serde_json::Value>| value.and_then(|v| v.as_f64());
            let changed = match (as_number(Some(value)), as_number(shared.get(name))) {
                (Some(a), Some(b)) => a.trunc() != b.trunc(),
                _ => shared.get(name) != Some(value),
            };
            if changed {
                println!("{time:6.2} shared.{name} = {value}");
                shared.insert(name.clone(), value.clone());
            }
        }
        for (layer, clips) in renderer.active_clips(time) {
            let before = playing.entry(layer.to_string()).or_default();
            if frame.is_multiple_of(6) && *before != clips {
                println!("{time:6.2} {layer} plays [{clips}]");
                *before = clips;
            }
        }
        let now = renderer.layer_places();
        for ((layer, is_shown, [x, y, _]), before) in now.iter().zip(&mut places) {
            if *is_shown != before.1 {
                println!(
                    "{time:6.2} {} {layer}",
                    if *is_shown { "shows" } else { "hides" }
                );
                before.1 = *is_shown;
            }
            let moved = (x - before.2[0]).abs().max((y - before.2[1]).abs());
            if frame.is_multiple_of(15) && moved > 100.0 {
                println!("{time:6.2} moves {layer} to {x:.0}, {y:.0}");
                before.2 = [*x, *y, 0.0];
            }
        }
        if time >= until_sec {
            return Ok(cursor);
        }
        frame += 1;
    }
}

/// `frame-tools render-scene <scene-dir-or-pkg> --out <out.png> [--size WxH] [--time 0.0] [--we-assets <path>]`
pub(crate) fn cmd_render_scene(args: &[String]) -> Result<(), String> {
    let scene_path = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            "Usage: frame-tools render-scene <scene-dir-or-pkg> --out <out.png> [--size 1920x1080] [--time 0.0] [--we-assets <path>]".to_string()
        })?;

    let out_path = parse_str_flag(args, "--out")
        .map(PathBuf::from)
        .ok_or_else(|| "missing required `--out <out.png>` argument".to_string())?;
    let (width, height) = parse_size_flag(args, "--size").unwrap_or((1920, 1080));
    let time_sec = parse_str_flag(args, "--time")
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);
    let we_assets = parse_str_flag(args, "--we-assets").map(PathBuf::from);
    let preset_dir = parse_str_flag(args, "--preset-dir").map(PathBuf::from);
    let high_perf = has_flag(args, "--high-perf");
    let demo_audio = has_flag(args, "--demo-audio");
    let demo_media = has_flag(args, "--demo-media");
    let demo_click = has_flag(args, "--demo-click");
    let demo_pointer_move = has_flag(args, "--demo-pointer-move");
    let skip_text = has_flag(args, "--skip-text");
    let use_saved_props = has_flag(args, "--use-saved-props");
    let script_storage = parse_str_flag(args, "--script-storage").map(PathBuf::from);

    let cfg = GpuContextConfig {
        power_profile: if high_perf {
            GpuPowerProfile::HighPerformance
        } else {
            GpuPowerProfile::LowPower
        },
        allow_software_fallback: true,
    };
    let instance = GpuContext::create_instance(cfg);
    let gpu = GpuContext::new(instance, None, cfg).map_err(|e| e.to_string())?;

    let mut assets =
        SceneAssetSource::open(&scene_path, we_assets.as_deref()).map_err(|e| e.to_string())?;
    if let Some(ref pdir) = preset_dir
        && let Ok(pproj) = frame_scene::WallpaperProject::load_from_dir(pdir)
    {
        let preset_ov = pproj.preset_overrides();
        if !preset_ov.is_empty() {
            assets = assets.with_user_property_overrides(preset_ov);
        }
    }
    if let Some(file) = script_storage {
        assets = assets.with_script_storage(file);
    }
    let mut quality = SceneQualityConfig {
        skip_text,
        ..SceneQualityConfig::default()
    };
    if let Some(language) = parse_str_flag(args, "--language") {
        assets = assets.with_language(language);
    }
    if use_saved_props {
        let saved_settings =
            frame_scene::AppSettings::load_or_default(&frame_scene::AppSettings::default_path())
                .unwrap_or_default();
        let mut overrides = saved_settings.property_overrides_for_path(&scene_path);
        if let Some(ref pdir) = preset_dir {
            overrides.extend(saved_settings.property_overrides_for_path(pdir));
        }
        if !overrides.is_empty() {
            assets = assets.with_user_property_overrides(overrides);
        }
        let disp =
            saved_settings.display_override_for_path(preset_dir.as_deref().unwrap_or(&scene_path));
        quality.alignment = SceneAlignment::parse(&disp.alignment);
        quality.position = [disp.position_x, disp.position_y];
        quality.zoom = disp.zoom;
        quality.color = frame_render::ColorAdjustments::from_display_override(&disp);
    }
    let t0 = Instant::now();
    let mut renderer = SceneRenderer::load_offscreen_for_viewport_with_quality(
        &gpu,
        &assets,
        Some((width, height)),
        quality,
    )
    .map_err(|e| e.to_string())?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    if demo_audio {
        let mut snap = AudioSpectrumSnapshot::SILENT;
        for i in 0..64 {
            let x = i as f32 / 63.0;
            let wave = (0.85 * (-x * 1.4).exp() + 0.25 * (x * 14.0).sin().abs()).clamp(0.05, 1.0);
            snap.left_64[i] = wave;
            snap.right_64[i] = (wave * 0.92).clamp(0.05, 1.0);
            snap.peak = snap.peak.max(wave);
        }
        renderer.set_audio_spectrum(snap);
    }
    if demo_media {
        // Four squares, to tell how the cover is placed.
        let side = 128;
        let pixels = (0..side * side).flat_map(|i| match (i % side < 64, i / side < 64) {
            (true, true) => [230, 30, 60, 255],
            (false, true) => [20, 160, 230, 255],
            (true, false) => [240, 200, 40, 255],
            (false, false) => [40, 200, 120, 255],
        });
        let media = MediaMetadataSnapshot {
            title: "Bohemian Rhapsody - Remastered 2011".to_string(),
            artist: "Queen".to_string(),
            sub_title: String::new(),
            album_title: "A Night at the Opera".to_string(),
            album_artist: "Queen".to_string(),
            state: AudioMediaPlaybackState::Playing,
            position_sec: 42.0,
            duration_sec: 354.0,
            cover: MediaCover::from_rgba(side, side, pixels.collect()).map(Arc::new),
            ..Default::default()
        };
        renderer.dispatch_media(&gpu, &media);
        // Warm up fade-in scripts (e.g. `timerIn = 2.0s` + `fadeInDur = 0.5s`) before final capture.
        let mut t = 0.0f32;
        while t < time_sec {
            let _ = renderer.render_to_rgba(&gpu, 64, 64, t, None);
            t += 1.0 / 30.0;
        }
    }
    if demo_click {
        let _ = renderer.render_to_rgba(&gpu, 64, 64, 0.0, None);
        renderer.dispatch_cursor_down(0.5, 0.5);
        renderer.dispatch_cursor_up(0.5, 0.5);
        renderer.set_pointer_buttons(true, true);
        let mut t = 1.0 / 30.0;
        while t < time_sec {
            let _ = renderer.render_to_rgba(&gpu, 64, 64, t, Some((0.5, 0.5)));
            renderer.set_pointer_buttons(false, false);
            t += 1.0 / 30.0;
        }
    }
    let mut final_cursor = None;
    if let Some(steps) = parse_str_flag(args, "--pointer") {
        final_cursor = play_pointer(&mut renderer, &gpu, (width, height), steps, time_sec)?;
    }
    if demo_pointer_move {
        let steps = 18usize;
        let dt = 1.0 / 30.0;
        let start_t = (time_sec - (steps as f32) * dt).max(0.0);
        for i in 0..steps {
            let frac = i as f32 / (steps - 1) as f32;
            let cx = 0.35 + 0.30 * frac;
            let cy = 0.55;
            if i == steps / 2 {
                renderer.set_pointer_buttons(true, true);
            } else {
                renderer.set_pointer_buttons(false, false);
            }
            let _ = renderer.render_to_rgba(
                &gpu,
                width,
                height,
                start_t + i as f32 * dt,
                Some((cx, cy)),
            );
            final_cursor = Some((cx, cy));
        }
    }
    renderer.fit_effect_targets(&gpu, time_sec);
    renderer
        .render_to_png(&gpu, width, height, time_sec, final_cursor, &out_path)
        .map_err(|e| e.to_string())?;
    let render_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let r = renderer.report();
    println!("=== Scene Render Complete ===");
    println!("Scene      : {}", scene_path.display());
    println!(
        "WE Assets  : {}",
        assets.we_assets_dir().map_or_else(
            || "(not found; using fallback shaders)".to_string(),
            |p| p.display().to_string()
        )
    );
    println!(
        "GPU        : {} ({:?}, BC={})",
        gpu.summary().name,
        gpu.summary().backend,
        gpu.supports_bc_compression()
    );
    println!("Ortho      : {}x{}", r.ortho_size.0, r.ortho_size.1);
    println!("Output     : {} ({width}x{height})", out_path.display());
    println!(
        "Layers     : rendered={}, skipped={}",
        r.rendered_layers,
        r.skipped_layers.len()
    );
    for skip in &r.skipped_layers {
        println!("  [skip] {skip}");
    }
    println!(
        "Textures   : bc_direct={}, uncompressed={}",
        r.bc_textures, r.uncompressed_textures
    );
    println!(
        "Shaders    : we_translated={}, fallback={}",
        r.we_shaders_compiled, r.fallback_shaders_used
    );
    println!(
        "Effects    : loaded={}, passes={}, skipped={}",
        r.effects_loaded,
        r.effect_passes_compiled,
        r.effects_skipped.len()
    );
    println!("Particles  : loaded={}", r.particles_loaded);
    println!(
        "Puppets    : loaded={}, models3d={}",
        r.puppets_loaded, r.models_3d_loaded
    );
    println!(
        "Text/Script: texts={}, scripts={}, uses_audio={}, uses_media={}",
        r.texts_loaded,
        r.scripts_loaded,
        renderer.uses_audio(),
        renderer.uses_media()
    );
    println!(
        "Audio/Light: sounds={}, lights={}",
        r.sounds_loaded, r.lights_loaded
    );
    for skip in &r.effects_skipped {
        println!("  [effect-skip] {skip}");
    }
    println!("Timing     : load={load_ms:.1} ms, render+save={render_ms:.1} ms");
    Ok(())
}

fn parse_size_flag(args: &[String], flag: &str) -> Option<(u32, u32)> {
    let raw = parse_str_flag(args, flag)?;
    let (w, h) = raw.split_once('x').or_else(|| raw.split_once('X'))?;
    let w = w.trim().parse::<u32>().ok()?;
    let h = h.trim().parse::<u32>().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}
