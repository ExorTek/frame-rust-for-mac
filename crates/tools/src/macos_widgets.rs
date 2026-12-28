//! macOS port of upstream's `widgets.rs`. `widgets`: the widgets on the desktop.
//! `render-widget`: a widget drawn to a PNG with sample data, for authoring and checking.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use frame_scene::config::AppSettings;
use frame_widgets::backdrop::{Backdrop, Scene};
use frame_widgets::config::{Instance, Paths};
use frame_widgets::library::Library;
use frame_widgets::macos::render::Renderer;
use frame_widgets::macos::{host, preview, sources};

/// `widgets [--data <dir>] [--language <code>] [--seconds N]`: shows the widgets listed in
/// `widgets.json` until there are none, or the process is ended.
pub(crate) fn cmd_widgets(args: &[String]) -> Result<(), String> {
    let (mut data, mut language, mut max_seconds) = (None, None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--data" => data = Some(PathBuf::from(value()?)),
            "--language" => language = Some(value()?.clone()),
            "--seconds" => {
                max_seconds = Some(value()?.parse().map_err(|_| "--seconds needs a number")?);
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    let data = data.unwrap_or_else(|| {
        let settings = AppSettings::default_path();
        settings.parent().map(Path::to_path_buf).unwrap_or_default()
    });
    host::run(host::Options {
        paths: Paths::in_data_folder(&data),
        language: language.unwrap_or_else(sources::user_language),
        max_seconds,
    })
}

/// `render-widget <id>... --out <png> [--scale N] [--folder <dir>] [--idle]
/// [--language tr] [--set key=value]... [--on <picture>] [--at MM-DD-HH-MM] [--weather <WMO code>,<degrees>]
/// [--song "title|artist|cover.png"]
/// [--bare] [--desktop]`: draws one widget, or several
/// side by side on a wallpaper-like background. With `--desktop` each `<id>@x,y,size` stands where it
/// says on the picture, one pixel to a unit.
pub(crate) fn cmd_render_widget(args: &[String]) -> Result<(), String> {
    let mut ids = Vec::new();
    let (mut out, mut scale, mut folder, mut idle) = (None, 2.0f32, None, false);
    let (mut language, mut backdrop) = (sources::user_language(), None);
    let mut instance = Instance::default();
    let mut bare = false;
    let (mut at, mut weather, mut song) = (None, None, None);
    let mut desktop = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--out" => out = Some(PathBuf::from(value()?)),
            "--scale" => scale = value()?.parse().map_err(|_| "--scale needs a number")?,
            "--folder" => folder = Some(PathBuf::from(value()?)),
            "--desktop" => desktop = true,
            "--idle" => idle = true,
            "--at" => {
                let numbers: Vec<u8> = value()?
                    .split(|c: char| !c.is_ascii_digit())
                    .map(|n| n.parse().map_err(|_| "--at needs MM-DD-HH-MM".to_string()))
                    .collect::<Result<_, _>>()?;
                at = Some(
                    <[u8; 4]>::try_from(numbers.as_slice())
                        .map_err(|_| "--at needs MM-DD-HH-MM")?,
                );
            }
            "--song" => {
                let mut parts = value()?.splitn(3, '|').map(str::to_string);
                let title = parts.next().unwrap_or_default();
                let artist = parts.next().unwrap_or_default();
                let cover = match parts.next() {
                    Some(file) => {
                        let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
                        Some(Arc::new(frame_widgets::library::decode_picture(&bytes)?))
                    }
                    None => None,
                };
                song = Some((title, artist, cover));
            }
            "--weather" => {
                let (code, degrees) = value()?
                    .split_once(',')
                    .ok_or("--weather needs code,degrees")?;
                let bad = "--weather needs two numbers";
                weather = Some((
                    code.parse().map_err(|_| bad)?,
                    degrees.parse().map_err(|_| bad)?,
                ));
            }
            "--bare" => bare = true,
            "--language" => language = value()?.clone(),
            "--on" => backdrop = Some(PathBuf::from(value()?)),
            "--set" => {
                let (key, chosen) = value()?.split_once('=').ok_or("--set needs key=value")?;
                let chosen = serde_json::from_str(chosen).unwrap_or_else(|_| chosen.into());
                instance.settings.insert(key.to_string(), chosen);
            }
            _ => ids.push(arg.clone()),
        }
    }
    let out = out.ok_or("render-widget needs --out <png>")?;
    let library = Library::load(folder.as_deref().unwrap_or_else(|| Path::new("")));
    for broken in &library.broken {
        eprintln!("{}: {}", broken.id, broken.error);
    }
    if ids.is_empty() {
        ids = library.entries.keys().cloned().collect();
    }
    let scale = scale.clamp(0.25, 4.0);
    // `id@x,y` or `id@x,y,size` on a desktop.
    let spots: Vec<(&str, [f32; 3])> = ids
        .iter()
        .map(|id| {
            let (id, spot) = id.split_once('@').unwrap_or((id, "0,0"));
            let mut numbers = spot.split(',').map(|n| n.parse::<f32>().unwrap_or(0.0));
            let mut next = |or: f32| numbers.next().unwrap_or(or);
            (id, [next(0.0), next(0.0), next(1.0).clamp(0.1, 6.0)])
        })
        .collect();
    let entries = spots
        .iter()
        .map(|(id, _)| {
            let entry = library.entries.get(*id);
            entry.ok_or_else(|| format!("there is no widget `{id}`"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let scales: Vec<f32> = spots
        .iter()
        .map(|(_, [_, _, size])| if desktop { *size } else { scale })
        .collect();
    let (mut sheet, places) = if desktop {
        let path = backdrop.as_deref().ok_or("--desktop needs --on")?;
        let places = spots.iter().map(|(_, [x, y, _])| (*x as u32, *y as u32));
        (photo(path)?, places.collect())
    } else {
        let sizes: Vec<(u32, u32)> = entries
            .iter()
            .map(|entry| {
                let [w, h] = entry.widget.size;
                ((w * scale).ceil() as u32, (h * scale).ceil() as u32)
            })
            .collect();
        sheet(&sizes, backdrop.as_deref())?
    };
    let (width, height) = sheet.dimensions();
    let scene = backdrop
        .and_then(|_| Scene::shrunk(width, height, sheet.as_raw(), [0, 1, 2]))
        .map(Arc::new);
    let mut renderer = Renderer::new().map_err(|e| e.to_string())?;
    for ((entry, scale), (x, y)) in entries.iter().zip(scales).zip(places) {
        let behind = scene.as_ref().map(|scene| {
            let share = scene.width as f32 / width as f32;
            Backdrop {
                scene: Arc::clone(scene),
                at: [x as f32 * share, y as f32 * share],
                scale: scale * share,
            }
        });
        let sitting = preview::Sitting {
            idle,
            language: language.clone(),
            backdrop: behind,
            at,
            weather,
            song: song.clone(),
        };
        let picture = preview::draw(&mut renderer, entry, &instance, scale, &sitting)?;
        if bare && entries.len() == 1 {
            picture.save(&out).map_err(|e| e.to_string())?;
            return Ok(());
        }
        image::imageops::overlay(&mut sheet, &picture, i64::from(x), i64::from(y));
    }
    sheet.save(&out).map_err(|e| e.to_string())?;
    println!("{} widget(s) drawn to {}", entries.len(), out.display());
    Ok(())
}

fn photo(path: &Path) -> Result<image::RgbaImage, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let photo = frame_widgets::library::decode_picture(&bytes)?;
    image::RgbaImage::from_raw(photo.width, photo.height, photo.rgba)
        .ok_or_else(|| "the backdrop is damaged".to_string())
}

/// A picture for widgets of `sizes` in rows, `backdrop` or a plain mid grey that flatters nothing,
/// and the corner of each.
fn sheet(
    sizes: &[(u32, u32)],
    backdrop: Option<&Path>,
) -> Result<(image::RgbaImage, Vec<(u32, u32)>), String> {
    const MARGIN: u32 = 40;
    let widest = sizes.iter().map(|size| size.0).max().unwrap_or(1);
    let limit = (widest + 2 * MARGIN).max(1900);
    let mut positions = Vec::new();
    let (mut x, mut y, mut row_height, mut used) = (MARGIN, MARGIN, 0, 0);
    for &(width, height) in sizes {
        if x > MARGIN && x + width + MARGIN > limit {
            x = MARGIN;
            y += row_height + MARGIN;
            row_height = 0;
        }
        positions.push((x, y));
        x += width + MARGIN;
        used = used.max(x);
        row_height = row_height.max(height);
    }
    let (width, height) = (used, y + row_height + MARGIN);
    let sheet = match backdrop {
        Some(path) => {
            let photo = photo(path)?;
            let scale =
                (width as f32 / photo.width() as f32).max(height as f32 / photo.height() as f32);
            let (w, h) = (
                (photo.width() as f32 * scale).ceil() as u32,
                (photo.height() as f32 * scale).ceil() as u32,
            );
            let photo =
                image::imageops::resize(&photo, w, h, image::imageops::FilterType::Triangle);
            image::imageops::crop_imm(&photo, (w - width) / 2, (h - height) / 2, width, height)
                .to_image()
        }
        None => image::RgbaImage::from_pixel(width, height, image::Rgba([92, 96, 102, 255])),
    };
    Ok((sheet, positions))
}
