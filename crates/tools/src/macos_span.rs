//! Span mode on macOS: one wallpaper across every display.
//!
//! macOS keeps one window per display (a window cannot cover several displays while "Displays
//! have separate Spaces" is on), so the wallpaper is drawn once into a canvas as large as the
//! union of the displays and each window shows its slice of it. The union follows the arrangement
//! in System Settings, in points: displays with different scale factors line up as they do on the
//! desk, and gaps between offset displays are simply not shown. Bezels are not compensated.

use frame_desktop_host::{DesktopHost, MonitorInfo};
use frame_render::macos_span::{Slice, SpanCanvas};
use frame_render::{GpuContext, RenderError, SceneMonitorSurface, wgpu};

use crate::macos_clone;

/// The longest canvas side; the largest texture every Apple GPU accepts is 16384.
pub(crate) const MAX_CANVAS_SIDE: u32 = 8192;

/// A rectangle in points (top-left origin, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointRect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// A rectangle in canvas texture coordinates, `0..1` on both axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct UvRect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl UvRect {
    /// The whole canvas.
    pub(crate) const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
}

/// Where each display sits in the union and how large the canvas is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpanLayout {
    union: PointRect,
    canvas: (u32, u32),
    displays: Vec<(String, PointRect)>,
}

/// A display's frame in points. `MonitorInfo::bounds` keeps the corner in points and scales only
/// the size to pixels (see the macOS host's `monitor.rs`).
fn point_rect(monitor: &MonitorInfo) -> PointRect {
    let scale = f64::from(monitor.scale_factor()).max(0.01);
    PointRect {
        x: f64::from(monitor.bounds.left),
        y: f64::from(monitor.bounds.top),
        width: f64::from(monitor.bounds.width()) / scale,
        height: f64::from(monitor.bounds.height()) / scale,
    }
}

impl SpanLayout {
    /// Lays out `monitors`; `None` without a display. The canvas has the pixel density of the
    /// sharpest display, shrunk so that its longer side is at most `max_side`.
    pub(crate) fn new(monitors: &[MonitorInfo], max_side: u32) -> Option<Self> {
        let displays: Vec<(String, PointRect)> = monitors
            .iter()
            .map(|m| (m.device_name.clone(), point_rect(m)))
            .collect();
        let (left, top, right, bottom) = displays.iter().fold(
            (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |(l, t, r, b), (_, p)| {
                (
                    l.min(p.x),
                    t.min(p.y),
                    r.max(p.x + p.width),
                    b.max(p.y + p.height),
                )
            },
        );
        if displays.is_empty() || right <= left || bottom <= top {
            return None;
        }
        let union = PointRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        let density = monitors
            .iter()
            .map(|m| f64::from(m.scale_factor()))
            .fold(1.0, f64::max);
        let mut width = union.width * density;
        let mut height = union.height * density;
        let longest = width.max(height);
        let max_side = f64::from(max_side.max(1));
        if longest > max_side {
            width *= max_side / longest;
            height *= max_side / longest;
        }
        let canvas = (
            (width.round() as u32).max(1),
            (height.round() as u32).max(1),
        );
        Some(Self {
            union,
            canvas,
            displays,
        })
    }

    /// The canvas size in pixels.
    pub(crate) const fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    /// The part of the canvas that `name` shows.
    pub(crate) fn slice(&self, name: &str) -> Option<UvRect> {
        let rect = self.display(name)?;
        Some(UvRect {
            x: ((rect.x - self.union.x) / self.union.width) as f32,
            y: ((rect.y - self.union.y) / self.union.height) as f32,
            width: (rect.width / self.union.width) as f32,
            height: (rect.height / self.union.height) as f32,
        })
    }

    /// Maps a position on display `name` (`0..1` of the display) to `0..1` of the union.
    pub(crate) fn to_union(&self, name: &str, local: (f32, f32)) -> Option<(f32, f32)> {
        let uv = self.slice(name)?;
        Some((uv.x + local.0 * uv.width, uv.y + local.1 * uv.height))
    }

    /// The union frame in points.
    pub(crate) const fn union(&self) -> PointRect {
        self.union
    }

    /// The frame of display `name` in points.
    pub(crate) fn display(&self, name: &str) -> Option<PointRect> {
        self.displays
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, rect)| *rect)
    }
}

/// The one picture a worker draws for all of its displays: their union in span mode, or in clone
/// mode a picture as large as the largest display when every display has its shape.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Picture {
    size: (u32, u32),
    /// `Some` in span mode.
    layout: Option<SpanLayout>,
    names: Vec<String>,
}

impl Picture {
    /// `None` when the displays of `host` are drawn one by one: a single display, or clone mode
    /// with displays of different shapes (or sizes, when `unscaled`).
    pub(crate) fn for_host(
        host: &DesktopHost,
        span: bool,
        unscaled: bool,
        max_side: u32,
    ) -> Option<Self> {
        let monitors: Vec<MonitorInfo> =
            host.windows().iter().map(|w| w.monitor().clone()).collect();
        Self::for_monitors(&monitors, span, unscaled, max_side)
    }

    fn for_monitors(
        monitors: &[MonitorInfo],
        span: bool,
        unscaled: bool,
        max_side: u32,
    ) -> Option<Self> {
        if monitors.len() < 2 {
            return None;
        }
        let names = monitors.iter().map(|m| m.device_name.clone()).collect();
        if span {
            let layout = SpanLayout::new(monitors, max_side.min(MAX_CANVAS_SIDE))?;
            return Some(Self {
                size: layout.canvas_size(),
                layout: Some(layout),
                names,
            });
        }
        let sizes: Vec<(u32, u32)> = monitors
            .iter()
            .map(|m| (m.bounds.width(), m.bounds.height()))
            .collect();
        macos_clone::can_share(&sizes, unscaled).then(|| Self {
            size: macos_clone::picture_size(&sizes),
            layout: None,
            names,
        })
    }

    pub(crate) const fn size(&self) -> (u32, u32) {
        self.size
    }

    pub(crate) const fn layout(&self) -> Option<&SpanLayout> {
        self.layout.as_ref()
    }

    /// Maps `0..1` of display `name` to `0..1` of the picture.
    pub(crate) fn to_picture(&self, name: &str, local: (f32, f32)) -> (f32, f32) {
        self.layout
            .as_ref()
            .and_then(|l| l.to_union(name, local))
            .unwrap_or(local)
    }

    /// The slice of every display, in the order of the host's windows.
    pub(crate) fn slice_list(&self) -> Vec<Slice> {
        self.slices().into_iter().map(|(_, slice)| slice).collect()
    }

    fn slices(&self) -> Vec<(String, Slice)> {
        self.names
            .iter()
            .map(|name| {
                let uv = self
                    .layout
                    .as_ref()
                    .and_then(|l| l.slice(name))
                    .unwrap_or(UvRect::FULL);
                (name.clone(), [uv.x, uv.y, uv.width, uv.height])
            })
            .collect()
    }
}

/// A [`Picture`] and the canvas it is drawn into.
pub(crate) struct Shared {
    pub(crate) picture: Picture,
    pub(crate) canvas: SpanCanvas,
}

impl Shared {
    /// Builds, resizes or drops the shared canvas of `slot` for `host`'s displays now. Returns
    /// whether the picture changed, after which every display must be drawn again.
    pub(crate) fn sync(
        slot: &mut Option<Self>,
        gpu: &GpuContext,
        format: wgpu::TextureFormat,
        host: &DesktopHost,
        span: bool,
        unscaled: bool,
    ) -> bool {
        let max_side = gpu.device().limits().max_texture_dimension_2d;
        let Some(picture) = Picture::for_host(host, span, unscaled, max_side) else {
            return slot.take().is_some();
        };
        if slot.as_ref().is_some_and(|s| s.picture == picture) {
            return false;
        }
        let canvas = match slot.take() {
            Some(mut shared) => {
                shared.canvas.resize(gpu, picture.size);
                shared.canvas
            }
            None => SpanCanvas::new(gpu, format, picture.size),
        };
        let mut shared = Self { picture, canvas };
        shared.canvas.set_slices(gpu, &shared.picture.slices());
        *slot = Some(shared);
        true
    }

    /// `0..1` of display `name` as `0..1` of the picture; without a shared picture, unchanged.
    pub(crate) fn map(slot: Option<&Self>, name: &str, local: (f32, f32)) -> (f32, f32) {
        slot.map_or(local, |s| s.picture.to_picture(name, local))
    }
}

/// What a runner draws one frame into.
pub(crate) enum DrawInto<'a> {
    /// The shared canvas: drawn once, then copied to every due display.
    Canvas(&'a SpanCanvas),
    /// One display's swapchain.
    Display(&'a SceneMonitorSurface),
}

/// Draws the `due` displays: the shared canvas once and a copy per display, or else each display
/// by itself. `drawn` is set on every display that presented.
///
/// # Errors
///
/// Render errors other than a missing drawable or a device loss (which the next frame rebuilds).
pub(crate) fn draw_due<'a>(
    gpu: &GpuContext,
    shared: Option<&Shared>,
    due: impl IntoIterator<Item = (&'a String, &'a mut SceneMonitorSurface, &'a mut bool)>,
    mut draw: impl FnMut(DrawInto<'_>) -> Result<(), RenderError>,
) -> Result<(), String> {
    let mut due = due.into_iter().peekable();
    if due.peek().is_none() {
        return Ok(());
    }
    if let Some(shared) = shared {
        draw(DrawInto::Canvas(&shared.canvas)).map_err(|e| e.to_string())?;
    }
    for (name, surface, drawn) in due {
        let result = match shared {
            Some(shared) => shared.canvas.present(gpu, name, surface),
            None => draw(DrawInto::Display(surface)),
        };
        match result {
            Ok(()) => *drawn = true,
            // No drawable right now, for example while the window is covered.
            Err(RenderError::SurfaceAcquire(_)) => {}
            // The next frame rebuilds after a device loss.
            Err(_) if gpu.is_device_lost() => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use frame_desktop_host::{DEFAULT_DPI, PixelRect};

    use super::*;

    /// A display at `(x, y)` points with `w x h` points at `scale`.
    fn monitor(name: &str, x: i32, y: i32, w: i32, h: i32, scale: u32) -> MonitorInfo {
        let bounds = PixelRect::new(x, y, x + w * scale as i32, y + h * scale as i32);
        MonitorInfo {
            device_name: name.into(),
            handle: 0,
            bounds,
            work_area: bounds,
            dpi_x: DEFAULT_DPI * scale,
            dpi_y: DEFAULT_DPI * scale,
            is_primary: x == 0 && y == 0,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn side_by_side_displays_split_the_canvas() {
        let layout = SpanLayout::new(
            &[
                monitor("a", 0, 0, 1920, 1080, 1),
                monitor("b", 1920, 0, 1920, 1080, 1),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        assert_eq!(layout.canvas_size(), (3840, 1080));
        let a = layout.slice("a").unwrap();
        let b = layout.slice("b").unwrap();
        assert!(close(a.x, 0.0) && close(a.width, 0.5) && close(a.height, 1.0));
        assert!(close(b.x, 0.5) && close(b.width, 0.5));
        assert!(layout.slice("c").is_none());
    }

    #[test]
    fn a_vertical_offset_grows_the_union_and_hides_the_gap() {
        // A 1080 point high display beside a 1440 high one, 200 points lower.
        let layout = SpanLayout::new(
            &[
                monitor("a", 0, 0, 2560, 1440, 1),
                monitor("b", 2560, 200, 1920, 1080, 1),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        assert_eq!(
            layout.union(),
            PointRect {
                x: 0.0,
                y: 0.0,
                width: 4480.0,
                height: 1440.0
            }
        );
        let b = layout.slice("b").unwrap();
        assert!(close(b.y, 200.0 / 1440.0));
        assert!(close(b.height, 1080.0 / 1440.0));
    }

    #[test]
    fn mixed_scales_use_points_and_the_sharpest_density() {
        // A 2x built-in display of 1728x1117 points left of a 1x 1920x1080 display.
        let layout = SpanLayout::new(
            &[
                monitor("retina", 0, 0, 1728, 1117, 2),
                monitor("plain", 1728, 0, 1920, 1080, 1),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        assert_eq!(layout.union().width, 3648.0);
        assert_eq!(layout.canvas_size(), (7296, 2234));
        let plain = layout.slice("plain").unwrap();
        assert!(close(plain.x, 1728.0 / 3648.0));
    }

    #[test]
    fn displays_left_of_or_above_the_primary_have_negative_corners() {
        let layout = SpanLayout::new(
            &[
                monitor("main", 0, 0, 1920, 1080, 1),
                monitor("above", 0, -1080, 1920, 1080, 1),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        assert_eq!(layout.canvas_size(), (1920, 2160));
        assert!(close(layout.slice("above").unwrap().y, 0.0));
        assert!(close(layout.slice("main").unwrap().y, 0.5));
    }

    #[test]
    fn the_canvas_is_capped_on_its_longer_side() {
        let layout = SpanLayout::new(
            &[
                monitor("a", 0, 0, 2560, 1440, 2),
                monitor("b", 2560, 0, 2560, 1440, 2),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        assert_eq!(layout.canvas_size(), (8192, 2304));
    }

    #[test]
    fn one_display_covers_the_whole_canvas() {
        let layout = SpanLayout::new(&[monitor("a", 0, 0, 1512, 982, 2)], MAX_CANVAS_SIDE).unwrap();
        assert_eq!(layout.canvas_size(), (3024, 1964));
        assert_eq!(layout.slice("a").unwrap(), UvRect::FULL);
        assert!(SpanLayout::new(&[], MAX_CANVAS_SIDE).is_none());
    }

    #[test]
    fn clone_mode_shares_a_picture_only_between_displays_of_one_shape() {
        let same = [
            monitor("a", 0, 0, 1920, 1080, 1),
            monitor("b", 1920, 0, 1280, 720, 2),
        ];
        let picture = Picture::for_monitors(&same, false, false, MAX_CANVAS_SIDE).unwrap();
        assert_eq!(picture.size(), (2560, 1440));
        assert!(picture.layout().is_none());
        assert_eq!(picture.to_picture("b", (0.3, 0.4)), (0.3, 0.4));
        assert!(
            picture
                .slices()
                .iter()
                .all(|(_, s)| *s == [0.0, 0.0, 1.0, 1.0])
        );
        // Unscaled content needs one size as well.
        assert!(Picture::for_monitors(&same, false, true, MAX_CANVAS_SIDE).is_none());
        let mixed = [
            monitor("a", 0, 0, 1920, 1080, 1),
            monitor("b", 1920, 0, 1080, 1920, 1),
        ];
        assert!(Picture::for_monitors(&mixed, false, false, MAX_CANVAS_SIDE).is_none());
        assert!(Picture::for_monitors(&mixed[..1], true, false, MAX_CANVAS_SIDE).is_none());
    }

    #[test]
    fn span_mode_slices_the_union_and_respects_the_device_limit() {
        let displays = [
            monitor("a", 0, 0, 1920, 1080, 1),
            monitor("b", 1920, 0, 1080, 1920, 1),
        ];
        let picture = Picture::for_monitors(&displays, true, false, 2000).unwrap();
        assert_eq!(picture.size(), (2000, 1280));
        let (x, _) = picture.to_picture("b", (0.0, 0.0));
        assert!(close(x, 0.64));
        assert_eq!(picture.slices().len(), 2);
    }

    #[test]
    fn positions_map_from_a_display_to_the_union() {
        let layout = SpanLayout::new(
            &[
                monitor("a", 0, 0, 1000, 1000, 1),
                monitor("b", 1000, 0, 1000, 1000, 1),
            ],
            MAX_CANVAS_SIDE,
        )
        .unwrap();
        let (x, y) = layout.to_union("b", (0.5, 0.25)).unwrap();
        assert!(close(x, 0.75) && close(y, 0.25));
        let (x, _) = layout.to_union("a", (1.0, 0.0)).unwrap();
        assert!(close(x, 0.5));
    }
}
