//! What is behind a widget, for glass: a small picture of the wallpaper, blurred when it is drawn.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Longest side of a `Scene`. Glass blurs it further, so that more would not be seen.
pub const SIDE: u32 = 256;

/// The wallpaper of one monitor, shrunk.
#[derive(Debug)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    /// Red, green and blue, row after row.
    rgb: Vec<u8>,
    /// Another one for every scene, to know pictures made of it by.
    pub id: u64,
}

/// Where a widget is in front of a scene.
#[derive(Debug, Clone)]
pub struct Backdrop {
    pub scene: Arc<Scene>,
    /// The widget's corner, in pixels of the scene.
    pub at: [f32; 2],
    /// Pixels of the scene per design unit of the widget.
    pub scale: f32,
}

/// How a piece of glass changes what is behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Radius of the blur in pixels of the scene.
    pub blur: f32,
    /// 1 keeps the colours, more makes them stronger.
    pub saturation: f32,
    /// Laid over them; the last one is how much of it.
    pub tint: [f32; 4],
    /// For letters on it to be read: at most this bright for light ones, or at least for dark ones.
    pub light: Light,
}

/// How bright glass may be, 0 to 1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Light {
    #[default]
    Any,
    AtMost(f32),
    AtLeast(f32),
}

impl Light {
    /// What letters of a colour need behind them.
    #[must_use]
    pub fn for_letters([r, g, b, _]: [f32; 4]) -> Self {
        if grey(r, g, b) > 0.5 {
            Self::AtMost(0.62)
        } else {
            Self::AtLeast(0.62)
        }
    }

    /// The brightness to have instead of `is`; a little of what is too much is kept, so that light
    /// and shade behind the glass still show.
    fn instead(self, is: f32) -> f32 {
        const KEPT: f32 = 0.2;
        match self {
            Self::AtMost(most) if is > most => most + (is - most) * KEPT,
            Self::AtLeast(least) if is < least => least + (is - least) * KEPT,
            _ => is,
        }
    }
}

fn grey(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

impl Scene {
    fn new(width: u32, height: u32, rgb: Vec<u8>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            width,
            height,
            rgb,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Shrinks a picture of 4-byte pixels to `SIDE`. `order` is where red, green and blue are.
    #[must_use]
    pub fn shrunk(width: u32, height: u32, pixels: &[u8], order: [usize; 3]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || pixels.len() < w * h * 4 {
            return None;
        }
        let share = f64::from(SIDE) / f64::from(width.max(height));
        let share = share.min(1.0);
        let small = |side: u32| ((f64::from(side) * share).round() as usize).max(1);
        let (sw, sh) = (small(width), small(height));
        let mut rgb = Vec::with_capacity(sw * sh * 3);
        for y in 0..sh {
            let rows = y * h / sh..((y + 1) * h / sh).max(y * h / sh + 1);
            for x in 0..sw {
                let columns = x * w / sw..((x + 1) * w / sw).max(x * w / sw + 1);
                let (mut sum, mut count) = ([0u32; 3], 0u32);
                // Every pixel of a large picture would take long for no difference.
                for row in rows.clone().step_by((rows.len() / 4).max(1)) {
                    for column in columns.clone().step_by((columns.len() / 4).max(1)) {
                        let at = (row * w + column) * 4;
                        for (sum, from) in sum.iter_mut().zip(order) {
                            *sum += u32::from(pixels[at + from]);
                        }
                        count += 1;
                    }
                }
                rgb.extend(sum.map(|v| (v / count.max(1)) as u8));
            }
        }
        Some(Self::new(sw as u32, sh as u32, rgb))
    }

    /// The part of this picture that fills a monitor of `width` to `height` when it covers it.
    #[must_use]
    pub fn covering(&self, width: u32, height: u32) -> Self {
        let (w, h) = (self.width as f32, self.height as f32);
        let wanted = width.max(1) as f32 / height.max(1) as f32;
        let (cw, ch) = if w / h > wanted {
            ((h * wanted).round().max(1.0), h)
        } else {
            (w, (w / wanted).round().max(1.0))
        };
        let (left, top) = (((w - cw) / 2.0) as usize, ((h - ch) / 2.0) as usize);
        let (cw, ch) = (
            (cw as usize).min(self.width as usize - left),
            (ch as usize).min(self.height as usize - top),
        );
        let mut rgb = Vec::with_capacity(cw * ch * 3);
        for y in top..top + ch {
            let at = (y * self.width as usize + left) * 3;
            rgb.extend_from_slice(&self.rgb[at..at + cw * 3]);
        }
        Self::new(cw as u32, ch as u32, rgb)
    }

    /// Whether nothing is on it, as before a wallpaper's first frame.
    #[must_use]
    pub fn is_black(&self) -> bool {
        self.rgb.iter().all(|v| *v < 7)
    }

    /// How much the two differ, 0 to 255; all of it when their sizes do.
    #[must_use]
    pub fn difference(&self, other: &Self) -> f32 {
        if (self.width, self.height) != (other.width, other.height) {
            return 255.0;
        }
        let sum: u64 = self
            .rgb
            .iter()
            .zip(&other.rgb)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f32 / self.rgb.len().max(1) as f32
    }

    /// This picture with `share` of `other` over it.
    #[must_use]
    pub fn towards(&self, other: &Self, share: f32) -> Self {
        if (self.width, self.height) != (other.width, other.height) {
            return Self::new(other.width, other.height, other.rgb.clone());
        }
        let mix = |(a, b): (&u8, &u8)| {
            (f32::from(*a) + (f32::from(*b) - f32::from(*a)) * share).round() as u8
        };
        let rgb = self.rgb.iter().zip(&other.rgb).map(mix).collect();
        Self::new(self.width, self.height, rgb)
    }

    /// The picture behind glass that looks like `look`: opaque blue, green, red and alpha.
    #[must_use]
    pub fn behind(&self, look: Look) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        // Squared, light spreads as it does in a lens: bright spots stay bright.
        let mut light: Vec<f32> = self
            .rgb
            .iter()
            .map(|v| (f32::from(*v) / 255.0).powi(2))
            .collect();
        // Three boxes are close to a bell curve of this width.
        let radius = (look.blur * 0.6).round().max(0.0) as usize;
        if radius > 0 {
            let mut other = vec![0.0; light.len()];
            for _ in 0..3 {
                boxed(&light, &mut other, h, w, 3, w * 3, radius);
                boxed(&other, &mut light, w, h, w * 3, 3, radius);
            }
        }
        let [tr, tg, tb, ta] = look.tint;
        let mut out = Vec::with_capacity(w * h * 4);
        for (i, pixel) in light.as_chunks::<3>().0.iter().enumerate() {
            let [r, g, b] = pixel.map(|v| v.max(0.0).sqrt());
            let plain = grey(r, g, b);
            let [mut r, mut g, mut b] = [(r, tr), (g, tg), (b, tb)].map(|(v, tint)| {
                let v = (plain + (v - plain) * look.saturation).clamp(0.0, 1.0);
                v + (tint - v) * ta
            });
            let is = grey(r, g, b);
            let wanted = look.light.instead(is);
            if wanted < is {
                [r, g, b] = [r, g, b].map(|v| v * wanted / is);
            } else if wanted > is {
                // Towards white, which darker colours reach at the same time.
                let share = (wanted - is) / (1.0 - is).max(1e-3);
                [r, g, b] = [r, g, b].map(|v| v + (1.0 - v) * share);
            }
            // Half a step up or down by a fixed pattern, against bands in smooth skies.
            let (x, y) = (i % w, i / w);
            let noise = ((x * 7 + y * 13 + (x ^ y) * 5) % 16) as f32 / 16.0 - 0.5;
            for v in [b, g, r] {
                out.push((v * 255.0 + 0.5 + noise).clamp(0.0, 255.0) as u8);
            }
            out.push(255);
        }
        out
    }
}

/// Averages along lines: `lines` of them, each `length` long, `next` apart; `step` from one pixel
/// of a line to the next. The ends are carried on outwards.
fn boxed(
    from: &[f32],
    to: &mut [f32],
    lines: usize,
    length: usize,
    step: usize,
    next: usize,
    radius: usize,
) {
    let share = 1.0 / (2 * radius + 1) as f32;
    for line in 0..lines {
        for channel in 0..3 {
            let at = |i: isize| {
                let i = i.clamp(0, length as isize - 1) as usize;
                line * next + i * step + channel
            };
            let r = radius as isize;
            let mut sum: f32 = (-r..=r).map(|i| from[at(i)]).sum();
            for i in 0..length as isize {
                to[at(i)] = sum * share;
                sum += from[at(i + r + 1)] - from[at(i - r)];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn halves(width: u32, height: u32) -> Vec<u8> {
        (0..height)
            .flat_map(|_| 0..width)
            .flat_map(|x| {
                if x < width / 2 {
                    [255, 0, 0, 0]
                } else {
                    [0, 0, 255, 0]
                }
            })
            .collect()
    }

    #[test]
    fn a_large_picture_is_shrunk_and_keeps_its_places() {
        let scene = Scene::shrunk(1024, 512, &halves(1024, 512), [0, 1, 2]).unwrap();
        assert_eq!((scene.width, scene.height), (256, 128));
        assert_eq!(scene.rgb[..3], [255, 0, 0]);
        assert_eq!(scene.rgb[255 * 3..256 * 3], [0, 0, 255]);
        assert!(Scene::shrunk(4, 4, &[0; 10], [0, 1, 2]).is_none());
        let tall = scene.covering(100, 100);
        assert_eq!((tall.width, tall.height), (128, 128));
    }

    #[test]
    fn glass_mixes_neighbours_and_keeps_an_even_picture() {
        let look = Look {
            blur: 10.0,
            saturation: 1.0,
            tint: [0.0; 4],
            light: Light::Any,
        };
        let even = Scene::shrunk(64, 64, &[100; 64 * 64 * 4], [0, 1, 2]).unwrap();
        assert!(
            even.behind(look)
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0].abs_diff(100) <= 1)
        );
        let scene = Scene::shrunk(256, 64, &halves(256, 64), [0, 1, 2]).unwrap();
        let seen = scene.behind(look);
        let pixel = |x: usize| &seen[(32 * 256 + x) * 4..][..4];
        assert!(
            pixel(128)[0] > 100 && pixel(128)[2] > 100,
            "{:?}",
            pixel(128)
        );
        assert!(pixel(4)[2] > 250 && pixel(4)[0] < 5);
        let white = Look {
            tint: [1.0, 1.0, 1.0, 1.0],
            ..look
        };
        assert!(scene.behind(white).iter().all(|v| *v >= 254));
    }

    #[test]
    fn letters_can_be_read_on_bright_and_dark_wallpapers() {
        let look = |letters: f32| Look {
            blur: 4.0,
            saturation: 1.0,
            tint: [1.0, 1.0, 1.0, 0.15],
            light: Light::for_letters([letters, letters, letters, 1.0]),
        };
        let even = |v: u8| Scene::shrunk(8, 8, &[v; 256], [0, 1, 2]).unwrap();
        let brightness = |v: u8, letters: f32| even(v).behind(look(letters))[0];
        assert!(brightness(250, 1.0) < 180, "white letters on snow");
        assert!(brightness(5, 0.0) > 125, "black letters at night");
        assert!(brightness(60, 1.0).abs_diff(60) < 40, "left alone");
    }

    #[test]
    fn one_scene_turns_into_another() {
        let scene = |v: u8| Scene::shrunk(8, 8, &[v; 256], [0, 1, 2]).unwrap();
        let (dark, bright) = (scene(0), scene(200));
        assert!(dark.is_black() && !bright.is_black());
        assert_eq!(dark.difference(&bright), 200.0);
        assert_eq!(dark.towards(&bright, 0.5).difference(&bright), 100.0);
        assert_ne!(dark.id, bright.id);
    }
}
