//! Native Live2D Cubism wallpaper CLI runners (`run-live2d` and `render-live2d`).

use std::path::{Path, PathBuf};
use std::time::Instant;

use frame_render::{
    Dx12PresentationMode, GpuContext, GpuContextConfig, GpuPowerProfile, Live2DRenderer,
    parse_live2d_bg_color,
};
use frame_scene::{AppSettings, WallpaperProject};

use crate::{parse_str_flag, parse_u64_flag};

/// Resolves a `.model3.json` file path from either a direct file path or a wallpaper directory.
pub(crate) fn resolve_model3_path(
    input: &Path,
) -> Result<(PathBuf, Option<WallpaperProject>), String> {
    if input.is_file() {
        let project = input
            .parent()
            .and_then(|dir| WallpaperProject::load_from_dir(dir).ok());
        return Ok((input.to_path_buf(), project));
    }
    if input.is_dir() {
        if let Ok(proj) = WallpaperProject::load_from_dir(input)
            && !proj.file.trim().is_empty()
            && let Ok(entry) = proj.resolve_entry_path(input)
            && entry.is_file()
        {
            return Ok((entry, Some(proj)));
        }
        if let Ok(entries) = std::fs::read_dir(input) {
            // The first name in sort order, so the choice does not depend on `read_dir`.
            let first = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".model3.json"))
                })
                .min();
            if let Some(p) = first {
                return Ok((p, None));
            }
        }
    }
    Err(format!(
        "No `.model3.json` Live2D model found at `{}`",
        input.display()
    ))
}

pub(crate) fn resolve_clear_color(
    input: &Path,
    project: Option<&WallpaperProject>,
    settings: &AppSettings,
) -> [f32; 3] {
    let overrides = settings.property_overrides_for_path(input);
    if let Some(val) = overrides
        .get("schemecolor")
        .or_else(|| overrides.get("backgroundcolor"))
        .and_then(|v| v.as_str())
        && let Some(rgb) = parse_live2d_bg_color(val)
    {
        return rgb;
    }
    if let Some(proj) = project
        && let Some(prop) = proj
            .all_properties()
            .get("schemecolor")
            .or_else(|| proj.all_properties().get("backgroundcolor"))
        && let Some(raw) = prop.value.as_str()
        && let Some(rgb) = parse_live2d_bg_color(raw)
    {
        return rgb;
    }
    [0.09, 0.11, 0.14]
}

pub(crate) fn resolve_bg_image(
    input: &Path,
    project: Option<&WallpaperProject>,
    settings: &AppSettings,
) -> Option<PathBuf> {
    let overrides = settings.property_overrides_for_path(input);
    let chosen_by_user = overrides.get("backgroundimage").and_then(|v| v.as_str());
    let raw = chosen_by_user.or_else(|| {
        project
            .and_then(|p| p.all_properties().get("backgroundimage"))
            .and_then(|pr| pr.value.as_str())
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let dir = if input.is_dir() {
        input
    } else {
        input
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    // The user may pick any file. A path from the wallpaper itself must stay in its folder.
    if chosen_by_user.is_some() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
        return Some(dir.join(trimmed)).filter(|p| p.is_file());
    }
    let resolved = dir.join(trimmed).canonicalize().ok()?;
    (resolved.starts_with(dir.canonicalize().ok()?) && resolved.is_file()).then_some(resolved)
}

/// `frame-tools render-live2d <model3-or-dir> --out <out.png> [--width 1920] [--height 1080] [--time 0.0]`
pub(crate) fn cmd_render_live2d(args: &[String]) -> Result<(), String> {
    let input = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            "Usage: frame-tools render-live2d <model3-or-dir> --out <out.png> [--width 1920] [--height 1080] [--time 0.0]"
                .to_string()
        })?;
    let out_path = parse_str_flag(args, "--out")
        .map(PathBuf::from)
        .ok_or_else(|| "Missing required `--out <path.png>` argument".to_string())?;
    let width = parse_u64_flag(args, "--width", 1920).clamp(64, 7680) as u32;
    let height = parse_u64_flag(args, "--height", 1080).clamp(64, 4320) as u32;
    let time_sec: f32 = parse_str_flag(args, "--time")
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);

    let (model3_path, project) = resolve_model3_path(&input)?;
    let settings = AppSettings::load_or_default(&AppSettings::default_path()).unwrap_or_default();
    let clear_color = resolve_clear_color(&input, project.as_ref(), &settings);
    let bg_image = resolve_bg_image(&input, project.as_ref(), &settings);

    let gpu_cfg = GpuContextConfig {
        backend: GpuContextConfig::default().backend,
        power_profile: GpuPowerProfile::LowPower,
        dx12_presentation: Dx12PresentationMode::HwndSwapchain,
        allow_software_fallback: true,
    };
    let instance = GpuContext::create_instance(gpu_cfg);
    let gpu = GpuContext::new(instance, None, gpu_cfg).map_err(|e| e.to_string())?;

    let t0 = Instant::now();
    let mut renderer =
        Live2DRenderer::load_offscreen(&gpu, &model3_path, clear_color, bg_image.as_deref())
            .map_err(|e| e.to_string())?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if time_sec > 0.0 {
        let steps = ((time_sec / (1.0 / 60.0)).ceil() as usize).clamp(1, 600);
        let step_dt = time_sec / steps as f32;
        for _ in 0..steps {
            renderer.step(step_dt);
        }
    }

    let t1 = Instant::now();
    renderer
        .render_to_png(&gpu, width, height, &out_path)
        .map_err(|e| e.to_string())?;
    let render_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let r = renderer.report();
    println!("=== frame-rust Offscreen Live2D Render ===");
    println!("Model      : {}", r.model_path.display());
    println!("Output     : {} ({width}x{height})", out_path.display());
    println!(
        "Model Info : drawables={}, textures={}, idle_motions={}, tap_motions={}, physics={}, hit_areas={}",
        r.drawable_count,
        r.texture_count,
        r.idle_motion_count,
        r.tap_motion_count,
        r.has_physics,
        r.hit_area_count
    );
    println!("Timing     : load={load_ms:.1} ms, render+save={render_ms:.1} ms");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_choice_and_background_stay_predictable() {
        let root = std::env::temp_dir().join(format!("frame-l2d-paths-{}", std::process::id()));
        let dir = root.join("model");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["b.model3.json", "a.model3.json", "bg.png"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        std::fs::write(root.join("secret.png"), "x").unwrap();

        assert_eq!(
            resolve_model3_path(&dir).unwrap().0,
            dir.join("a.model3.json")
        );

        let background = |value: &str| {
            let json = format!(
                r#"{{"title":"t","type":"live2d","file":"a.model3.json",
                   "general":{{"properties":{{"backgroundimage":{{"value":{}}}}}}}}}"#,
                serde_json::Value::from(value)
            );
            std::fs::write(dir.join("project.json"), json).unwrap();
            let project = WallpaperProject::load_from_dir(&dir).unwrap();
            resolve_bg_image(&dir, Some(&project), &AppSettings::default())
        };
        assert!(background("bg.png").is_some());
        assert_eq!(background("../secret.png"), None);
        assert_eq!(background(&root.join("secret.png").to_string_lossy()), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
