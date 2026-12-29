//! The wallpaper behind the widgets, for glass the system does not draw: before macOS 26, glass
//! that is turned or not a box, and the app's previews.
//!
//! The app writes a still of each display's running wallpaper to `widget-scenery/<display>.<ext>`
//! when the wallpaper changes (`crates/ui/src/macos/static_wallpaper.rs`); a display without one
//! shows macOS's own desktop picture. Nothing is captured from the screen, so no Screen Recording
//! permission is needed; a moving wallpaper shows the still it started with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSNumber, NSString};

use super::picture;
use super::surface::Surface;
use crate::backdrop::{SIDE, Scene};

/// The folder of stills, in the app's data folder.
pub const DIR: &str = "widget-scenery";
/// Endings a still may have, in the order they are looked for.
const ENDINGS: [&str; 9] = [
    "png", "jpg", "jpeg", "heic", "tiff", "bmp", "gif", "webp", "avif",
];
/// How often the stills are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// A display: its id (the key of its still), its size in pixels and macOS's desktop picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub key: String,
    pub pixels: (u32, u32),
    pub desktop: Option<PathBuf>,
}

/// Every display, as `NSScreen` and `NSWorkspace` give them.
#[must_use]
pub fn displays(mtm: MainThreadMarker) -> Vec<Display> {
    let number = NSString::from_str("NSScreenNumber");
    let workspace = NSWorkspace::sharedWorkspace();
    NSScreen::screens(mtm)
        .iter()
        .filter_map(|screen| {
            let id = screen
                .deviceDescription()
                .objectForKey(&number)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map(|n| n.as_u32())?;
            let size = screen.frame().size;
            let scale = screen.backingScaleFactor();
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let pixels = (
                (size.width * scale).round().max(1.0) as u32,
                (size.height * scale).round().max(1.0) as u32,
            );
            let desktop = workspace
                .desktopImageURLForScreen(&screen)
                .filter(|url| url.isFileURL())
                .and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()));
            Some(Display {
                key: id.to_string(),
                pixels,
                desktop,
            })
        })
        .collect()
}

/// What a display shows under the widgets: the still of its running wallpaper in `dir`, else
/// macOS's desktop picture.
#[must_use]
pub fn picture_of(dir: &Path, display: &Display) -> Option<PathBuf> {
    file_of(dir, &display.key).or_else(|| display.desktop.clone())
}

/// The still of display `key` in `dir`, when the app wrote one.
#[must_use]
pub fn file_of(dir: &Path, key: &str) -> Option<PathBuf> {
    ENDINGS
        .iter()
        .map(|ending| dir.join(format!("{key}.{ending}")))
        .find(|path| path.is_file())
}

/// The picture at `path`, small, cut to fill a display of `width` by `height`.
#[must_use]
pub fn load(path: &Path, width: u32, height: u32) -> Option<Scene> {
    let image = picture::thumbnail(path, SIDE * 2)?;
    let (w, h) = (
        u32::try_from(objc2_core_graphics::CGImage::width(Some(&image))).ok()?,
        u32::try_from(objc2_core_graphics::CGImage::height(Some(&image))).ok()?,
    );
    let surface = Surface::new(w, h).ok()?;
    let ctx = surface.context();
    CGContext::save_g_state(Some(ctx));
    // The surface counts from the top; an image is drawn from the bottom.
    CGContext::translate_ctm(Some(ctx), 0.0, f64::from(h));
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
    let all = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(f64::from(w), f64::from(h)),
    );
    CGContext::draw_image(Some(ctx), all, Some(&image));
    CGContext::restore_g_state(Some(ctx));
    CGContext::flush(Some(ctx));
    let scene = Scene::shrunk(w, h, surface.pixels(), [2, 1, 0])?;
    Some(scene.covering(width, height))
}

/// One display's picture, with the file and time it was read from.
struct Shown {
    file: PathBuf,
    written: Option<SystemTime>,
    size: (u32, u32),
    scene: Arc<Scene>,
}

/// The pictures behind the widgets, by display.
pub struct Scenery {
    dir: PathBuf,
    shown: BTreeMap<String, Shown>,
    looked: Option<Instant>,
}

impl Scenery {
    #[must_use]
    pub fn new(data: &Path) -> Self {
        Self {
            dir: data.join(DIR),
            shown: BTreeMap::new(),
            looked: None,
        }
    }

    /// The picture behind display `key`.
    #[must_use]
    pub fn of(&self, key: &str) -> Option<&Arc<Scene>> {
        self.shown.get(key).map(|s| &s.scene)
    }

    /// Whether it is time to look at the stills again.
    #[must_use]
    pub fn due(&self) -> bool {
        self.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY)
    }

    /// Reads a picture again when its file changed. `true` when a picture changed.
    pub fn follow(&mut self, displays: &[Display]) -> bool {
        self.looked = Some(Instant::now());
        let mut changed = false;
        self.shown
            .retain(|key, _| displays.iter().any(|d| d.key == *key));
        for display in displays {
            let (key, (width, height)) = (&display.key, display.pixels);
            let Some(file) = picture_of(&self.dir, display) else {
                continue;
            };
            let written = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            let size = (width, height);
            let same = self
                .shown
                .get(key)
                .is_some_and(|s| s.file == file && s.written == written && s.size == size);
            if same {
                continue;
            }
            match load(&file, width, height) {
                Some(scene) => {
                    self.shown.insert(
                        key.clone(),
                        Shown {
                            file,
                            written,
                            size,
                            scene: Arc::new(scene),
                        },
                    );
                    changed = true;
                }
                None => tracing::debug!("the picture `{}` was not read", file.display()),
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("frame-scenery-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A PNG half red (left) and half blue (right).
    fn halves(path: &Path, width: u32, height: u32) {
        let mut rgba = Vec::new();
        for _ in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(if x < width / 2 {
                    &[220, 20, 20, 255]
                } else {
                    &[20, 20, 220, 255]
                });
            }
        }
        std::fs::write(path, picture::png_rgba(width, height, &rgba).unwrap()).unwrap();
    }

    #[test]
    fn a_still_is_read_upright_and_cut_to_the_display() {
        let dir = scratch("read");
        let file = dir.join("1.png");
        halves(&file, 400, 100);
        let scene = load(&file, 200, 100).unwrap();
        // 4:1 cut to 2:1 keeps the middle, still red on the left and blue on the right.
        assert_eq!(scene.width, scene.height * 2);
        let rgb = scene.behind(crate::backdrop::Look {
            blur: 0.0,
            saturation: 1.0,
            tint: [0.0; 4],
            light: crate::backdrop::Light::Any,
        });
        let left = &rgb[..4];
        let right =
            &rgb[rgb.len() / (scene.height as usize) - 4..rgb.len() / (scene.height as usize)];
        // BGRA: red on the left, blue on the right.
        assert!(left[2] > left[0], "left {left:?}");
        assert!(right[0] > right[2], "right {right:?}");
    }

    #[test]
    fn a_new_still_is_read_again_and_a_missing_one_falls_back() {
        let data = scratch("follow");
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let fallback = data.join("desktop.png");
        halves(&fallback, 64, 32);
        let mut scenery = Scenery::new(&data);
        let displays = [Display {
            key: "7".to_string(),
            pixels: (64, 32),
            desktop: Some(fallback.clone()),
        }];
        assert!(scenery.due());
        assert!(scenery.follow(&displays));
        assert!(!scenery.due());
        let first = scenery.of("7").unwrap().id;
        halves(&dir.join("7.png"), 64, 32);
        assert!(scenery.follow(&displays));
        assert_ne!(scenery.of("7").unwrap().id, first);
        assert!(!scenery.follow(&displays));
        assert!(!scenery.follow(&[]));
        assert!(scenery.of("7").is_none());
    }
}
