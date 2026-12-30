//! Draws a widget with Core Graphics and Core Text, in software: no GPU device is created.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::ptr;
use std::sync::Arc;

use objc2_core_foundation::{
    CFData, CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGAffineTransformConcat, CGAffineTransformIdentity, CGAffineTransformInvert,
    CGAffineTransformMakeRotation, CGAffineTransformMakeTranslation, CGBitmapInfo,
    CGColorRenderingIntent, CGColorSpace, CGContext, CGDataProvider, CGGradient,
    CGGradientDrawingOptions, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGInterpolationQuality, CGLineCap, CGLineJoin, CGMutablePath, CGPath,
};

use super::glass::{self, GlassRegion};
use super::glyphs;
use super::surface::{self, Surface};
use super::text::{self, Style, TextLayout, Typesetter, without_marks};
use crate::backdrop::{Light, Look};
use crate::bind;
use crate::format::{
    Align, Element, Fit, GraphStyle, Icon, Kind, Mark, Paint, SpectrumStyle, Weight, Widget,
};
use crate::path::{self, Step};
use crate::symbols;
use crate::value::{Picture, Values, days_in_month, weekday_of};

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<text::Error> for Error {
    fn from(err: text::Error) -> Self {
        Self(err.to_string())
    }
}

/// What is drawn that is not part of the widget or its data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewState {
    /// Months the calendar is turned away from today's.
    pub month_offset: i32,
    /// Element under the pointer, drawn highlighted when it is a button.
    pub hovered: Option<usize>,
}

/// Pictures a widget's `image` elements name, ready to draw.
pub type Pictures = HashMap<String, Arc<Picture>>;

pub struct Renderer {
    pub type_: Typesetter,
    color_space: CFRetained<CGColorSpace>,
    bitmaps: HashMap<usize, (Arc<Picture>, CFRetained<CGImage>)>,
    /// Covers in two colours, by the cover and the colours, with the cover they were made of: its
    /// address stands for it only as long as it is there.
    duotones: HashMap<(usize, String), (Arc<Picture>, Arc<Picture>)>,
    /// The wallpaper behind glass, by the scene and the look.
    glass: RefCell<HashMap<(u64, String), CFRetained<CGImage>>>,
    /// Specks by their strength.
    grain: RefCell<HashMap<u32, CFRetained<CGImage>>>,
    /// Glass left for the system to draw, while the host asks for that.
    native: RefCell<Option<NativeGlass>>,
    /// The element being drawn.
    current: Cell<usize>,
    /// Joined letter edges for glow and outline, by the text, its look and its box, with the pass
    /// they were last used in: joining them is the dearest part of a widget that moves with sound.
    edges: HashMap<u64, (CFRetained<CGPath>, u64)>,
    /// Counts the drawing passes.
    pass: u64,
}

/// How many passes letter edges are kept without being used.
const EDGES_KEPT_FOR: u64 = 64;

/// Glass the system draws under the picture, and what it leaves out of the picture.
#[derive(Default)]
struct NativeGlass {
    regions: Vec<GlassRegion>,
    plan: GlassPlan,
}

/// Which elements of a widget the system draws as glass, and which are left out because that glass
/// draws them itself: the design's shadow, sheen and rim around it.
#[derive(Debug, Default, PartialEq)]
pub struct GlassPlan {
    pub native: HashSet<usize>,
    pub decor: HashSet<usize>,
}

/// How an element is moved and turned, about its pivot.
fn transform_of(element: &Element, values: &Values) -> CGAffineTransform {
    // SAFETY: `CGAffineTransformIdentity` is a Core Graphics static constant.
    let mut transform = unsafe { CGAffineTransformIdentity };
    if let Some(angle) = &element.rotate {
        let [px, py] = element
            .pivot
            .unwrap_or([element.x + element.w / 2.0, element.y + element.h / 2.0]);
        let rad = bind::value(angle, values).to_radians();
        // Rotate around pivot: T(px, py) * R(rad) * T(-px, -py).
        // `CGAffineTransformConcat(a, b)` computes `a * b` in row-vector convention (`p * a * b`).
        let to_origin = CGAffineTransformMakeTranslation(-f64::from(px), -f64::from(py));
        let rot = CGAffineTransformMakeRotation(rad);
        let back = CGAffineTransformMakeTranslation(f64::from(px), f64::from(py));
        transform = CGAffineTransformConcat(CGAffineTransformConcat(to_origin, rot), back);
    }
    if let Some([right, down]) = &element.shift {
        let shift =
            CGAffineTransformMakeTranslation(bind::value(right, values), bind::value(down, values));
        transform = CGAffineTransformConcat(transform, shift);
    }
    transform
}

/// The box and corner of glass the system can draw for `element`: a box or circle filled with glass
/// that is not turned.
fn glass_shape(element: &Element, values: &Values) -> Option<([f32; 4], f32)> {
    let t = transform_of(element, values);
    if !only_moves(t) {
        return None;
    }
    let Element { x, y, w, h, .. } = *element;
    let (area, radius) = match &element.kind {
        Kind::Rect {
            fill: Some(Paint::Glass { .. }),
            radius,
            ..
        } => ([x, y, w, h], *radius),
        Kind::Circle {
            fill: Some(Paint::Glass { .. }),
            ..
        } => {
            let r = w.min(h) / 2.0;
            ([x + w / 2.0 - r, y + h / 2.0 - r, r * 2.0, r * 2.0], r)
        }
        _ => return None,
    };
    let area = moved_box(t, area);
    Some((area, glass::corner(radius, area[2], area[3])))
}

/// Whether a colour is light enough to be a sheen or rim of glass, or faint enough not to matter.
fn light(paint: &str, values: &Values) -> bool {
    let [r, g, b, a] = bind::color(paint, values);
    a < 0.15 || (r > 0.8 && g > 0.8 && b > 0.8)
}

/// Whether a paint is only light: the sheen or rim a glass design draws.
fn only_light(paint: &Paint, values: &Values) -> bool {
    match paint {
        Paint::Solid(c) => light(c, values),
        Paint::Gradient { from, to, .. } => light(from, values) && light(to, values),
        Paint::Stops { stops, .. } => stops.iter().all(|(_, c)| light(c, values)),
        _ => false,
    }
}

/// The glass `element` decorates: a box at its left, top and width with its corners, holding only a
/// shadow, light or a light rim.
fn decorates(
    element: &Element,
    values: &Values,
    glass: &[(usize, [f32; 4], f32)],
) -> Option<usize> {
    let Kind::Rect {
        fill,
        radius,
        stroke,
        ..
    } = &element.kind
    else {
        return None;
    };
    if fill.as_ref().is_some_and(|f| !only_light(f, values))
        || stroke.as_ref().is_some_and(|s| !only_light(s, values))
    {
        return None;
    }
    let t = transform_of(element, values);
    if !only_moves(t) {
        return None;
    }
    let [x, y, w, h] = moved_box(t, [element.x, element.y, element.w, element.h]);
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    glass
        .iter()
        .find(|(_, [gx, gy, gw, gh], gr)| {
            near(x, *gx)
                && near(y, *gy)
                && near(w, *gw)
                && h <= gh + 0.5
                && near(glass::corner(*radius, w, *gh), *gr)
        })
        .map(|(i, ..)| *i)
}

/// Which glass of `widget` the system draws. Glass under something drawn into the picture before it
/// stays in the picture, so that what lies over it still does.
#[must_use]
pub fn plan_glass(widget: &Widget, values: &Values) -> GlassPlan {
    let shown = |e: &Element| e.visible.as_ref().is_none_or(|c| bind::holds(c, values));
    let candidates: Vec<(usize, [f32; 4], f32)> = widget
        .elements
        .iter()
        .enumerate()
        .filter(|(_, e)| shown(e))
        .filter_map(|(i, e)| glass_shape(e, values).map(|(area, r)| (i, area, r)))
        .collect();
    let decor_of: Vec<Option<usize>> = widget
        .elements
        .iter()
        .enumerate()
        .map(|(i, e)| {
            if candidates.iter().any(|(g, ..)| *g == i) {
                return None;
            }
            decorates(e, values, &candidates)
        })
        .collect();
    // Glass first counts as the system's; glass that is not leaves its decoration in the picture,
    // which may cover other glass, so the count is made again until it holds.
    let mut native: HashSet<usize> = candidates.iter().map(|(i, ..)| *i).collect();
    loop {
        let mut boxes: Vec<[f32; 4]> = Vec::new();
        let mut next = HashSet::new();
        for (i, element) in widget.elements.iter().enumerate() {
            if !shown(element) {
                continue;
            }
            if let Some((_, area, _)) = candidates.iter().find(|(g, ..)| *g == i)
                && native.contains(&i)
                && !boxes.iter().any(|b| glass::overlap(*b, *area))
            {
                next.insert(i);
                continue;
            }
            if decor_of[i].is_some_and(|g| native.contains(&g)) {
                continue;
            }
            let t = transform_of(element, values);
            boxes.push(moved_box(t, [element.x, element.y, element.w, element.h]));
        }
        if next == native {
            break;
        }
        native = next;
    }
    let decor = decor_of
        .iter()
        .enumerate()
        .filter_map(|(i, g)| g.filter(|g| native.contains(g)).map(|_| i))
        .collect();
    GlassPlan { native, decor }
}

/// The box `[x, y, w, h]` takes once `t` moves and turns it.
fn moved_box(t: CGAffineTransform, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
    let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(px, py)| {
        let (px, py) = (f64::from(px), f64::from(py));
        (
            (t.a * px + t.c * py + t.tx) as f32,
            (t.b * px + t.d * py + t.ty) as f32,
        )
    });
    let left = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
    let right = corners
        .iter()
        .map(|c| c.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let top = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let bottom = corners
        .iter()
        .map(|c| c.1)
        .fold(f32::NEG_INFINITY, f32::max);
    [left, top, right - left, bottom - top]
}

/// Whether `t` only moves, without turning or scaling.
fn only_moves(t: CGAffineTransform) -> bool {
    const E: f64 = 1e-6;
    t.b.abs() < E && t.c.abs() < E && (t.a - 1.0).abs() < E && (t.d - 1.0).abs() < E
}

#[derive(Clone, Copy)]
struct StrokeOptions {
    width: f32,
    round: bool,
    dash: Option<[f32; 2]>,
}

#[derive(Clone, Copy)]
struct DrawContext {
    scale: f32,
    element_transform: CGAffineTransform,
}

fn pt(x: f32, y: f32) -> CGPoint {
    CGPoint::new(f64::from(x), f64::from(y))
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> CGRect {
    CGRect::new(pt(x, y), CGSize::new(f64::from(w), f64::from(h)))
}

fn rgba(paint: &str, values: &Values, opacity: f32) -> [f32; 4] {
    let [r, g, b, a] = bind::color(paint, values);
    [r, g, b, a * opacity.clamp(0.0, 1.0)]
}

/// Upper case by the rules of the user's language, so that Turkish/Azeri `i` becomes `İ`.
fn uppercase(text: &str, language: &str) -> String {
    let lang = language.trim();
    let turkic = lang
        .get(..2)
        .is_some_and(|p| p.eq_ignore_ascii_case("tr") || p.eq_ignore_ascii_case("az"));
    if !turkic {
        return text.to_uppercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == 'i' {
            out.push('İ');
        } else {
            for u in c.to_uppercase() {
                out.push(u);
            }
        }
    }
    out
}

/// A rectangle path with corners clamped to half its shorter side; `None` when empty.
fn rounded_rect_path(area: CGRect, radius: f32) -> Option<CFRetained<CGPath>> {
    let (w, h) = (area.size.width, area.size.height);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = f64::from(radius).min(w / 2.0).min(h / 2.0).max(0.0);
    if r <= 0.01 {
        // SAFETY: `ptr::null()` asks for an untransformed rectangle path.
        Some(unsafe { CGPath::with_rect(area, ptr::null()) })
    } else {
        // SAFETY: `r` is clamped to `0..=min(w/2, h/2)` as Core Graphics requires.
        Some(unsafe { CGPath::with_rounded_rect(area, r, r, ptr::null()) })
    }
}

/// An ellipse inscribed in `area`; `None` when empty.
fn ellipse_path(area: CGRect) -> Option<CFRetained<CGPath>> {
    if area.size.width <= 0.0 || area.size.height <= 0.0 {
        return None;
    }
    // SAFETY: `ptr::null()` asks for an untransformed ellipse path.
    Some(unsafe { CGPath::with_ellipse_in_rect(area, ptr::null()) })
}

/// A path through `points`, closed or open.
fn poly_path(points: &[CGPoint], closed: bool) -> Option<CFRetained<CGPath>> {
    let (first, rest) = points.split_first()?;
    let path = CGMutablePath::new();
    // SAFETY: `path` is a valid mutable path and `ptr::null()` passes no transform.
    unsafe {
        CGMutablePath::move_to_point(Some(&path), ptr::null(), first.x, first.y);
        for p in rest {
            CGMutablePath::add_line_to_point(Some(&path), ptr::null(), p.x, p.y);
        }
    }
    if closed {
        CGMutablePath::close_subpath(Some(&path));
    }
    Some((&path).into())
}

/// An arc from `start` over `sweep` degrees clockwise from twelve o'clock.
fn arc_path(center: CGPoint, radius: f32, start: f32, sweep: f32) -> CFRetained<CGPath> {
    let path = CGMutablePath::new();
    // In our top-down context, angle 0 is 3 o'clock and increasing angles sweep clockwise.
    let start_rad = f64::from(start - 90.0).to_radians();
    let delta_rad = f64::from(sweep).to_radians();
    // SAFETY: `path` is a valid mutable path and `ptr::null()` passes no transform.
    unsafe {
        CGMutablePath::add_relative_arc(
            Some(&path),
            ptr::null(),
            center.x,
            center.y,
            f64::from(radius),
            start_rad,
            delta_rad,
        );
    }
    (&path).into()
}

/// The geometry of SVG path data, scaled and moved.
fn drawing_path(data: &str, scale: [f32; 2], at: [f32; 2]) -> CFRetained<CGPath> {
    let to = |[x, y]: [f32; 2]| {
        CGPoint::new(
            f64::from(at[0] + x * scale[0]),
            f64::from(at[1] + y * scale[1]),
        )
    };
    let path = CGMutablePath::new();
    let (mut open, mut start) = (false, [0.0f32; 2]);
    for step in path::parse(data) {
        if let Step::Move(p) = step {
            open = false;
            start = p;
            continue;
        }
        if step == Step::Close {
            if open {
                CGMutablePath::close_subpath(Some(&path));
            }
            open = false;
            continue;
        }
        if !open {
            let p = to(start);
            // SAFETY: `path` is a valid mutable path and `ptr::null()` passes no transform.
            unsafe { CGMutablePath::move_to_point(Some(&path), ptr::null(), p.x, p.y) };
            open = true;
        }
        match step {
            Step::Line(p) => {
                let p = to(p);
                // SAFETY: `path` is valid and `ptr::null()` passes no transform.
                unsafe { CGMutablePath::add_line_to_point(Some(&path), ptr::null(), p.x, p.y) };
            }
            Step::Curve(a, b, p) => {
                let (a, b, p) = (to(a), to(b), to(p));
                // SAFETY: `path` is valid and `ptr::null()` passes no transform.
                unsafe {
                    CGMutablePath::add_curve_to_point(
                        Some(&path),
                        ptr::null(),
                        a.x,
                        a.y,
                        b.x,
                        b.y,
                        p.x,
                        p.y,
                    );
                }
            }
            Step::Move(_) | Step::Close => {}
        }
    }
    (&path).into()
}

/// Draws a `CGImage` upright inside our top-down flipped context.
fn draw_image_top_down(ctx: &CGContext, dst: CGRect, image: &CGImage) {
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), dst.origin.x, dst.origin.y + dst.size.height);
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
    CGContext::draw_image(
        Some(ctx),
        CGRect::new(CGPoint::new(0.0, 0.0), dst.size),
        Some(image),
    );
    CGContext::restore_g_state(Some(ctx));
}

/// Applies stroke width, caps, joins and optional dash pattern to `ctx`.
fn apply_stroke(ctx: &CGContext, opts: StrokeOptions) {
    CGContext::set_line_width(Some(ctx), f64::from(opts.width));
    if opts.round || opts.dash.is_some() {
        CGContext::set_line_cap(Some(ctx), CGLineCap::Round);
        CGContext::set_line_join(Some(ctx), CGLineJoin::Round);
        CGContext::set_miter_limit(Some(ctx), 1.0);
    } else {
        CGContext::set_line_cap(Some(ctx), CGLineCap::Butt);
        CGContext::set_line_join(Some(ctx), CGLineJoin::Miter);
    }
    if let Some([on, off]) = opts.dash {
        let lengths: [CGFloat; 2] = [f64::from(on.max(0.0)), f64::from(off.max(0.1))];
        // SAFETY: `lengths` has 2 valid `CGFloat` elements for the duration of the call.
        unsafe { CGContext::set_line_dash(Some(ctx), 0.0, lengths.as_ptr(), lengths.len()) };
    } else {
        // SAFETY: passing null with count 0 clears any active dash pattern.
        unsafe { CGContext::set_line_dash(Some(ctx), 0.0, ptr::null(), 0) };
    }
}

/// Computes the element's local transform in widget design units (rotation around pivot, then shift)
/// and applies it to `ctx`.
fn place(ctx: &CGContext, element: &Element, values: &Values) -> CGAffineTransform {
    let transform = transform_of(element, values);
    CGContext::concat_ctm(Some(ctx), transform);
    transform
}

impl Renderer {
    /// # Errors
    /// When Core Graphics cannot create its RGB colour space or Core Text fails to start.
    pub fn new() -> Result<Self, Error> {
        let color_space = surface::color_space().ok_or_else(|| Error("no colour space".into()))?;
        Ok(Self {
            type_: Typesetter::new()?,
            color_space,
            bitmaps: HashMap::new(),
            duotones: HashMap::new(),
            glass: RefCell::default(),
            grain: RefCell::default(),
            native: RefCell::default(),
            current: Cell::new(0),
            edges: HashMap::new(),
            pass: 0,
        })
    }

    /// Whether glass that the system can draw is left out and reported by `take_glass`.
    pub fn collect_glass(&self, on: bool) {
        let mut native = self.native.borrow_mut();
        match (on, native.is_some()) {
            (true, false) => *native = Some(NativeGlass::default()),
            (false, true) => *native = None,
            _ => {}
        }
    }

    /// The glass left out since this was last asked.
    pub fn take_glass(&self) -> Vec<GlassRegion> {
        self.native
            .borrow_mut()
            .as_mut()
            .map(|n| std::mem::take(&mut n.regions))
            .unwrap_or_default()
    }

    /// Leaves the glass of the element being drawn for the system, when the plan says so.
    fn leave_glass(
        &self,
        element: &Element,
        tint: Option<&String>,
        values: &Values,
        opacity: f32,
    ) -> bool {
        let mut native = self.native.borrow_mut();
        let Some(native) = native.as_mut() else {
            return false;
        };
        let index = self.current.get();
        if !native.plan.native.contains(&index) {
            return false;
        }
        let Some((rect, radius)) = glass_shape(element, values) else {
            return false;
        };
        native.regions.push(GlassRegion {
            element: index,
            rect,
            radius,
            tint: tint.map(|t| bind::color(t, values)),
            opacity: opacity.clamp(0.0, 1.0),
        });
        true
    }

    /// Whether the element being drawn is decoration of glass the system draws.
    fn left_as_decor(&self) -> bool {
        self.native
            .borrow()
            .as_ref()
            .is_some_and(|n| n.plan.decor.contains(&self.current.get()))
    }

    /// Draws `widget` into `surface`, which is `scale` pixels per design unit.
    ///
    /// # Errors
    /// When drawing cannot be started.
    pub fn draw(
        &mut self,
        surface: &Surface,
        widget: &Widget,
        values: &Values,
        pictures: &Pictures,
        scale: f32,
        state: ViewState,
    ) -> Result<(), Error> {
        let all = 0..widget.elements.len();
        self.draw_part(surface, widget, all, values, pictures, scale, state)
    }

    /// Draws some of the elements, over what the surface holds unless they begin with the first.
    ///
    /// # Errors
    /// As `draw`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_part(
        &mut self,
        surface: &Surface,
        widget: &Widget,
        part: Range<usize>,
        values: &Values,
        pictures: &Pictures,
        scale: f32,
        state: ViewState,
    ) -> Result<(), Error> {
        if part.start == 0 {
            surface.clear();
        }
        self.pass += 1;
        let pass = self.pass;
        self.edges
            .retain(|_, (_, used)| pass - *used <= EDGES_KEPT_FOR);
        if let Some(native) = self.native.borrow_mut().as_mut() {
            native.plan = plan_glass(widget, values);
        }
        let ctx = surface.context();
        CGContext::save_g_state(Some(ctx));
        CGContext::scale_ctm(Some(ctx), f64::from(scale), f64::from(scale));
        CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::High);
        CGContext::set_should_antialias(Some(ctx), true);
        CGContext::set_allows_antialiasing(Some(ctx), true);
        // Grayscale antialiasing matches Direct2D on transparent layered surfaces.
        CGContext::set_should_smooth_fonts(Some(ctx), false);

        for (index, element) in widget.elements.iter().enumerate() {
            if !part.contains(&index) {
                continue;
            }
            if let Some(condition) = &element.visible
                && !bind::holds(condition, values)
            {
                continue;
            }
            CGContext::save_g_state(Some(ctx));
            let element_transform = place(ctx, element, values);
            let hovered = state.hovered == Some(index);
            let dc = DrawContext {
                scale,
                element_transform,
            };
            self.current.set(index);
            if !self.left_as_decor()
                && let Err(err) = self.element(ctx, dc, element, values, pictures, state, hovered)
            {
                tracing::debug!("widget element {index} was not drawn: {err}");
            }
            CGContext::restore_g_state(Some(ctx));
        }

        CGContext::restore_g_state(Some(ctx));
        CGContext::flush(Some(ctx));
        Ok(())
    }

    /// Creates a `CGImage` from premultiplied BGRA bytes (4 bytes per pixel).
    fn bgra_image(
        &self,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Result<CFRetained<CGImage>, Error> {
        debug_assert_eq!(bgra.len(), width as usize * height as usize * 4);
        let data = CFData::from_bytes(bgra);
        let provider = CGDataProvider::with_cf_data(Some(&data))
            .ok_or_else(|| Error("no data provider".into()))?;
        let info = CGBitmapInfo(
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        );
        // SAFETY: `provider` retains `data` which holds `height` rows of `width * 4` bytes;
        // `decode` is null for default decoding.
        unsafe {
            CGImage::new(
                width as usize,
                height as usize,
                8,
                32,
                width as usize * 4,
                Some(&self.color_space),
                info,
                Some(&provider),
                ptr::null(),
                true,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
        .ok_or_else(|| Error(format!("no image of {width}x{height}")))
    }

    /// Paints `paint` across the currently clipped region of `ctx`, with gradients laid over `area`.
    #[allow(clippy::too_many_arguments)]
    fn draw_paint(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        paint: &Paint,
        area: CGRect,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let ends;
        let (stops, angle, radial, center, reach): (&[(f32, String)], _, _, _, _) = match paint {
            Paint::Solid(color) => {
                let [r, g, b, a] = rgba(color, values, opacity);
                CGContext::set_rgb_fill_color(
                    Some(ctx),
                    f64::from(r),
                    f64::from(g),
                    f64::from(b),
                    f64::from(a),
                );
                let bounds = CGContext::clip_bounding_box(Some(ctx));
                CGContext::fill_rect(Some(ctx), bounds);
                return Ok(());
            }
            Paint::Glass {
                glass,
                tint,
                saturation,
                letters,
            } => {
                let color = |paint: &String| bind::color(paint, values);
                let look = Look {
                    blur: *glass,
                    saturation: *saturation,
                    tint: tint.as_ref().map_or([0.0; 4], color),
                    light: letters
                        .as_ref()
                        .map_or(Light::Any, |l| Light::for_letters(color(l))),
                };
                return self.draw_glass(ctx, dc, look, values, opacity);
            }
            Paint::Grain { grain } => {
                return self.draw_grain(ctx, dc.scale, *grain * opacity);
            }
            Paint::Gradient {
                from,
                to,
                angle,
                radial,
                center,
                reach,
            } => {
                ends = [(0.0, from.clone()), (1.0, to.clone())];
                (&ends, *angle, *radial, center, *reach)
            }
            Paint::Stops {
                stops,
                angle,
                radial,
                center,
                reach,
            } => (stops, *angle, *radial, center, *reach),
        };

        if stops.is_empty() {
            return Ok(());
        }
        let mut components: Vec<CGFloat> = Vec::with_capacity(stops.len() * 4);
        let mut locations: Vec<CGFloat> = Vec::with_capacity(stops.len());
        for (pos, color) in stops {
            let [r, g, b, a] = rgba(color, values, opacity);
            components.extend_from_slice(&[f64::from(r), f64::from(g), f64::from(b), f64::from(a)]);
            locations.push(f64::from(pos.clamp(0.0, 1.0)));
        }
        // SAFETY: `components` holds `4 * stops.len()` floats and `locations` holds `stops.len()`.
        let gradient = unsafe {
            CGGradient::with_color_components(
                Some(&self.color_space),
                components.as_ptr(),
                locations.as_ptr(),
                stops.len(),
            )
        }
        .ok_or_else(|| Error("no gradient".into()))?;

        let (w, h) = (area.size.width, area.size.height);
        let share = |i: usize| {
            center
                .as_ref()
                .map_or(0.5, |at| bind::value(&at[i], values))
        };
        let (cx, cy) = (area.origin.x + w * share(0), area.origin.y + h * share(1));
        let options = CGGradientDrawingOptions::DrawsBeforeStartLocation
            | CGGradientDrawingOptions::DrawsAfterEndLocation;

        if radial {
            let rx = (w / 2.0 * f64::from(reach)).max(0.1);
            let ry = (h / 2.0 * f64::from(reach)).max(0.1);
            // Scale into unit-circle space so non-square boxes get an elliptical radial gradient.
            CGContext::save_g_state(Some(ctx));
            CGContext::translate_ctm(Some(ctx), cx, cy);
            CGContext::scale_ctm(Some(ctx), rx, ry);
            CGContext::draw_radial_gradient(
                Some(ctx),
                Some(&gradient),
                CGPoint::new(0.0, 0.0),
                0.0,
                CGPoint::new(0.0, 0.0),
                1.0,
                options,
            );
            CGContext::restore_g_state(Some(ctx));
            return Ok(());
        }

        // The line of the gradient runs through the middle, long enough to reach the corners.
        let (sin, cos) = f64::from(angle).to_radians().sin_cos();
        let half = (w * cos.abs() + h * sin.abs()) / 2.0;
        let start = CGPoint::new(cx - cos * half, cy - sin * half);
        let end = CGPoint::new(cx + cos * half, cy + sin * half);
        CGContext::draw_linear_gradient(Some(ctx), Some(&gradient), start, end, options);
        Ok(())
    }

    /// The wallpaper behind the widget as `look` says, its blur in design units. Stays in its place
    /// when the element is turned or moved.
    fn draw_glass(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        look: Look,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let tint = look.tint;
        let Some(behind) = &values.backdrop else {
            // Frost in front of nothing known.
            let mix = |v: f32, over: f32| v + (over - v) * tint[3];
            CGContext::set_rgb_fill_color(
                Some(ctx),
                f64::from(mix(0.42, tint[0])),
                f64::from(mix(0.46, tint[1])),
                f64::from(mix(0.52, tint[2])),
                f64::from(0.9 * opacity.clamp(0.0, 1.0)),
            );
            CGContext::fill_rect(Some(ctx), CGContext::clip_bounding_box(Some(ctx)));
            return Ok(());
        };
        let look = Look {
            blur: (look.blur * behind.scale).max(1.5),
            ..look
        };
        let scene = &behind.scene;
        let key = (scene.id, format!("{look:?}"));
        let known = self.glass.borrow().get(&key).cloned();
        let image = match known {
            Some(image) => image,
            None => {
                let image = self.bgra_image(scene.width, scene.height, &scene.behind(look))?;
                let mut kept = self.glass.borrow_mut();
                kept.retain(|(id, _), _| *id == scene.id);
                kept.insert(key, image.clone());
                image
            }
        };
        let inv = 1.0 / f64::from(behind.scale.max(1e-4));
        let dst = CGRect::new(
            CGPoint::new(
                -f64::from(behind.at[0]) * inv,
                -f64::from(behind.at[1]) * inv,
            ),
            CGSize::new(f64::from(scene.width) * inv, f64::from(scene.height) * inv),
        );
        CGContext::save_g_state(Some(ctx));
        // Undo the element's rotation/shift so the wallpaper stays fixed behind the widget.
        CGContext::concat_ctm(Some(ctx), CGAffineTransformInvert(dc.element_transform));
        CGContext::set_alpha(Some(ctx), f64::from(opacity.clamp(0.0, 1.0)));
        CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::Medium);
        draw_image_top_down(ctx, dst, &image);
        CGContext::restore_g_state(Some(ctx));
        Ok(())
    }

    /// Specks of light and dark, one physical pixel each, up to `strength`.
    fn draw_grain(&self, ctx: &CGContext, scale: f32, strength: f32) -> Result<(), Error> {
        const TILE: u32 = 128;
        let strength = (strength.clamp(0.0, 1.0) * 255.0) as u32;
        let known = self.grain.borrow().get(&strength).cloned();
        let image = match known {
            Some(image) => image,
            None => {
                let mut state = 0x9e37_79b9u32;
                let mut pixels = Vec::with_capacity((TILE * TILE * 4) as usize);
                for _ in 0..TILE * TILE {
                    // xorshift: the same specks every time.
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    let alpha = ((state >> 8) % (strength + 1)) as u8;
                    let light = if state & 1 == 0 { alpha } else { 0 };
                    pixels.extend_from_slice(&[light, light, light, alpha]);
                }
                let image = self.bgra_image(TILE, TILE, &pixels)?;
                self.grain.borrow_mut().insert(strength, image.clone());
                image
            }
        };
        let tile = f64::from(TILE) / f64::from(scale.max(0.1));
        CGContext::save_g_state(Some(ctx));
        CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::None);
        CGContext::draw_tiled_image(
            Some(ctx),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(tile, tile)),
            Some(&image),
        );
        CGContext::restore_g_state(Some(ctx));
        Ok(())
    }

    /// Fills `path` with `paint`.
    #[allow(clippy::too_many_arguments)]
    fn fill_path(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        path: &CGPath,
        even_odd: bool,
        paint: &Paint,
        area: CGRect,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        if let Paint::Solid(color) = paint {
            let [r, g, b, a] = rgba(color, values, opacity);
            CGContext::set_rgb_fill_color(
                Some(ctx),
                f64::from(r),
                f64::from(g),
                f64::from(b),
                f64::from(a),
            );
            CGContext::begin_path(Some(ctx));
            CGContext::add_path(Some(ctx), Some(path));
            if even_odd {
                CGContext::eo_fill_path(Some(ctx));
            } else {
                CGContext::fill_path(Some(ctx));
            }
            return Ok(());
        }
        CGContext::save_g_state(Some(ctx));
        CGContext::begin_path(Some(ctx));
        CGContext::add_path(Some(ctx), Some(path));
        if even_odd {
            CGContext::eo_clip(Some(ctx));
        } else {
            CGContext::clip(Some(ctx));
        }
        let res = self.draw_paint(ctx, dc, paint, area, values, opacity);
        CGContext::restore_g_state(Some(ctx));
        res
    }

    /// Strokes `path` with `paint` and `opts`.
    #[allow(clippy::too_many_arguments)]
    fn stroke_path(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        path: &CGPath,
        opts: StrokeOptions,
        paint: &Paint,
        area: CGRect,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        if opts.width <= 0.0 {
            return Ok(());
        }
        CGContext::save_g_state(Some(ctx));
        apply_stroke(ctx, opts);
        if let Paint::Solid(color) = paint {
            let [r, g, b, a] = rgba(color, values, opacity);
            CGContext::set_rgb_stroke_color(
                Some(ctx),
                f64::from(r),
                f64::from(g),
                f64::from(b),
                f64::from(a),
            );
            CGContext::begin_path(Some(ctx));
            CGContext::add_path(Some(ctx), Some(path));
            CGContext::stroke_path(Some(ctx));
            CGContext::restore_g_state(Some(ctx));
            return Ok(());
        }
        CGContext::begin_path(Some(ctx));
        CGContext::add_path(Some(ctx), Some(path));
        CGContext::replace_path_with_stroked_path(Some(ctx));
        CGContext::clip(Some(ctx));
        let res = self.draw_paint(ctx, dc, paint, area, values, opacity);
        CGContext::restore_g_state(Some(ctx));
        res
    }

    /// Draws a laid-out text at `(x, y)` with any `Paint` (solid directly via Core Text, gradients
    /// and glass via glyph outlines).
    #[allow(clippy::too_many_arguments)]
    fn draw_text_paint(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        layout: &text::TextLayout,
        x: f32,
        y: f32,
        paint: &Paint,
        area: CGRect,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        if let Paint::Solid(color) = paint {
            layout.draw_solid(ctx, x, y, rgba(color, values, opacity));
            return Ok(());
        }
        if let Some(edges) = self.type_.edges(layout, x, y, false) {
            self.fill_path(ctx, dc, &edges, false, paint, area, values, opacity)?;
        }
        Ok(())
    }

    /// Soft light or shade around a shape: many faint strokes, one inside the other.
    #[allow(clippy::too_many_arguments)]
    fn halo(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        shape: &CGPath,
        even_odd: bool,
        paint: &Paint,
        area: CGRect,
        size: f32,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let size = size.clamp(0.5, 60.0);
        let steps = (size / 1.6).ceil().clamp(3.0, 16.0);
        let step_opacity = opacity * 1.7 / steps;
        for i in 0..steps as u32 {
            // Closer together near the shape, where light falls off fastest.
            let far = (1.0 - i as f32 / steps).powf(1.5);
            let opts = StrokeOptions {
                width: size * 2.0 * far,
                round: true,
                dash: None,
            };
            self.stroke_path(ctx, dc, shape, opts, paint, area, values, step_opacity)?;
        }
        self.fill_path(ctx, dc, shape, even_odd, paint, area, values, step_opacity)
    }

    #[allow(clippy::too_many_arguments)]
    fn element(
        &mut self,
        ctx: &CGContext,
        dc: DrawContext,
        element: &Element,
        values: &Values,
        pictures: &Pictures,
        state: ViewState,
        hovered: bool,
    ) -> Result<(), Error> {
        let Element {
            x,
            y,
            w,
            h,
            opacity,
            ..
        } = *element;
        let area = rect(x, y, w, h);
        let center = pt(x + w / 2.0, y + h / 2.0);
        match &element.kind {
            Kind::Rect {
                fill,
                radius,
                stroke,
                stroke_width,
                dash,
                shadow,
                shadow_size,
            } => {
                let left = match fill {
                    Some(Paint::Glass { tint, .. }) => {
                        self.leave_glass(element, tint.as_ref(), values, opacity)
                    }
                    _ => false,
                };
                // Glass the system draws casts its own shadow.
                if let Some(shadow) = shadow.as_ref().filter(|_| !left) {
                    // Many faint boxes, one inside the other, fall off like a blur.
                    let steps = (shadow_size.clamp(1.0, 60.0) / 1.5).ceil();
                    let step_opacity = opacity * 1.6 / steps;
                    for i in 0..steps as u32 {
                        let grown = shadow_size * (1.0 - i as f32 / steps);
                        let below = shadow_size * 0.35;
                        let outer = rect(
                            x - grown,
                            y - grown + below,
                            w + grown * 2.0,
                            h + grown * 2.0,
                        );
                        if let Some(shape) = rounded_rect_path(outer, radius + grown) {
                            self.fill_path(
                                ctx,
                                dc,
                                &shape,
                                false,
                                shadow,
                                area,
                                values,
                                step_opacity,
                            )?;
                        }
                    }
                }
                if let Some(fill) = fill.as_ref().filter(|_| !left)
                    && let Some(shape) = rounded_rect_path(area, *radius)
                {
                    self.fill_path(ctx, dc, &shape, false, fill, area, values, opacity)?;
                }
                if let Some(stroke) = stroke {
                    // Inside the box, so that a border is not cut off at the widget's edge.
                    let half = stroke_width / 2.0;
                    let inner = rect(x + half, y + half, w - stroke_width, h - stroke_width);
                    if let Some(shape) = rounded_rect_path(inner, radius - half) {
                        let opts = StrokeOptions {
                            width: *stroke_width,
                            round: false,
                            dash: *dash,
                        };
                        self.stroke_path(ctx, dc, &shape, opts, stroke, area, values, opacity)?;
                    }
                }
            }
            Kind::Path {
                d,
                view,
                fill,
                stroke,
                stroke_width,
                shadow,
                shadow_size,
                shadow_drop,
            } => {
                let scale = view.map_or([1.0; 2], |[vw, vh]| [w / vw.max(0.01), h / vh.max(0.01)]);
                let shape = drawing_path(d, scale, [x, y]);
                if let Some(shadow) = shadow {
                    let cast = drawing_path(d, scale, [x, y + shadow_drop]);
                    self.halo(
                        ctx,
                        dc,
                        &cast,
                        true,
                        shadow,
                        area,
                        *shadow_size,
                        values,
                        opacity,
                    )?;
                }
                if let Some(fill) = fill {
                    self.fill_path(ctx, dc, &shape, true, fill, area, values, opacity)?;
                }
                if let Some(stroke) = stroke {
                    let opts = StrokeOptions {
                        width: *stroke_width,
                        round: true,
                        dash: None,
                    };
                    self.stroke_path(ctx, dc, &shape, opts, stroke, area, values, opacity)?;
                }
            }
            Kind::Symbol {
                name,
                color,
                width,
                filled,
            } => {
                let name = bind::text(name, values);
                let Some([body, details]) = symbols::symbol(&name) else {
                    return Ok(());
                };
                let size = w.min(h) / 24.0;
                let at = [center.x as f32 - size * 12.0, center.y as f32 - size * 12.0];
                for (data, is_body) in [(body, true), (details, false)] {
                    if data.is_empty() {
                        continue;
                    }
                    let shape = drawing_path(data, [size; 2], at);
                    if *filled && is_body {
                        self.fill_path(ctx, dc, &shape, true, color, area, values, opacity)?;
                    } else {
                        let opts = StrokeOptions {
                            width: width * size,
                            round: true,
                            dash: None,
                        };
                        self.stroke_path(ctx, dc, &shape, opts, color, area, values, opacity)?;
                    }
                }
            }
            Kind::Ticks {
                count,
                length,
                width,
                color,
                start,
                sweep,
                skip,
                value,
                max,
                track,
            } => {
                let count = (*count).clamp(1, 360);
                let radius = w.min(h) / 2.0;
                let lit = value.as_ref().map_or(count, |value| {
                    let share = bind::value(value, values) as f32 / max.max(f32::EPSILON);
                    (share.clamp(0.0, 1.0) * count as f32).round() as u32
                });
                // All the way round the last mark would fall on the first.
                let gaps = if *sweep >= 359.9 {
                    count
                } else {
                    (count - 1).max(1)
                };
                let opts = StrokeOptions {
                    width: *width,
                    round: false,
                    dash: None,
                };
                for i in 0..count {
                    if *skip > 0 && i % skip == 0 {
                        continue;
                    }
                    let paint = match (track, i < lit) {
                        (_, true) => color,
                        (Some(off), false) => off,
                        (None, false) => continue,
                    };
                    let angle = (start + sweep * i as f32 / gaps as f32).to_radians();
                    let (sin, cos) = angle.sin_cos();
                    let at = |r: f32| {
                        CGPoint::new(center.x + f64::from(r * sin), center.y - f64::from(r * cos))
                    };
                    if let Some(line) = poly_path(&[at(radius), at(radius - length)], false) {
                        self.stroke_path(ctx, dc, &line, opts, paint, area, values, opacity)?;
                    }
                }
            }
            Kind::Circle {
                fill,
                stroke,
                stroke_width,
                dash,
            } => {
                let radius = w.min(h) / 2.0;
                let cx = center.x as f32;
                let cy = center.y as f32;
                let left = match fill {
                    Some(Paint::Glass { tint, .. }) => {
                        self.leave_glass(element, tint.as_ref(), values, opacity)
                    }
                    _ => false,
                };
                if let Some(fill) = fill.as_ref().filter(|_| !left)
                    && let Some(shape) =
                        ellipse_path(rect(cx - radius, cy - radius, radius * 2.0, radius * 2.0))
                {
                    self.fill_path(ctx, dc, &shape, false, fill, area, values, opacity)?;
                }
                if let Some(stroke) = stroke {
                    let inner = radius - stroke_width / 2.0;
                    if let Some(shape) =
                        ellipse_path(rect(cx - inner, cy - inner, inner * 2.0, inner * 2.0))
                    {
                        let opts = StrokeOptions {
                            width: *stroke_width,
                            round: false,
                            dash: *dash,
                        };
                        self.stroke_path(ctx, dc, &shape, opts, stroke, area, values, opacity)?;
                    }
                }
            }
            Kind::Line {
                color,
                width,
                round,
                dash,
            } => {
                if let Some(line) = poly_path(&[pt(x, y), pt(x + w, y + h)], false) {
                    let opts = StrokeOptions {
                        width: *width,
                        round: *round,
                        dash: *dash,
                    };
                    self.stroke_path(ctx, dc, &line, opts, color, area, values, opacity)?;
                }
            }
            Kind::Text {
                text,
                size,
                weight,
                font,
                color,
                align,
                valign,
                spacing,
                uppercase: upper,
                wrap,
                shadow,
                italic,
                fit,
                line_height,
                outline,
                plain,
                glow,
                glow_size,
            } => {
                let mut content = if *upper {
                    bind::capitals(text, values, |s| uppercase(s, &values.language))
                } else {
                    bind::text(text, values)
                };
                if *plain {
                    content = without_marks(&content);
                }
                if content.is_empty() {
                    return Ok(());
                }
                let font = bind::text(font, values);
                // Its blank of a digit's width is written `!`; its space is a hair.
                if *plain && font.starts_with("DSEG") {
                    content = content.replace(' ', "!");
                }
                let style = Style {
                    font: &font,
                    size: *size,
                    weight: *weight,
                    italic: *italic,
                    align: *align,
                    valign: *valign,
                    wrap: *wrap,
                    // The sign for what is cut off has no edges to draw.
                    fit: *fit || *outline > 0.0,
                    line_height: *line_height,
                    spacing: *spacing,
                };
                let layout = self.type_.layout(&content, &style, w, h)?;
                let edges = if glow.is_some() || *outline > 0.0 {
                    let key = edges_key(&content, &style, [x, y, w, h]);
                    self.letter_edges(key, &layout, x, y)
                } else {
                    None
                };
                if let Some(glow) = glow
                    && let Some(edges) = &edges
                {
                    self.halo(
                        ctx, dc, edges, false, glow, area, *glow_size, values, opacity,
                    )?;
                }
                if *outline > 0.0 {
                    if let Some(edges) = &edges {
                        let opts = StrokeOptions {
                            width: *outline,
                            round: true,
                            dash: None,
                        };
                        self.stroke_path(ctx, dc, edges, opts, color, area, values, opacity)?;
                    }
                    return Ok(());
                }
                // Tall capitals of display faces may reach out of their box; lines may not.
                if *wrap {
                    CGContext::save_g_state(Some(ctx));
                    CGContext::clip_to_rect(Some(ctx), area);
                }
                let result = (|| {
                    if let Some(shadow) = shadow {
                        let drop = (*size / 20.0).clamp(1.0, 3.0);
                        self.draw_text_paint(
                            ctx,
                            dc,
                            &layout,
                            x + drop * 0.5,
                            y + drop,
                            shadow,
                            area,
                            values,
                            opacity,
                        )?;
                    }
                    self.draw_text_paint(ctx, dc, &layout, x, y, color, area, values, opacity)
                })();
                if *wrap {
                    CGContext::restore_g_state(Some(ctx));
                }
                result?;
            }
            Kind::Matrix {
                text,
                color,
                off,
                align,
            } => {
                let content = bind::text(text, values);
                self.matrix(
                    ctx,
                    dc,
                    &content,
                    area,
                    color,
                    off.as_ref(),
                    *align,
                    values,
                    opacity,
                )?;
            }
            Kind::Image {
                source,
                radius,
                fit,
                duotone,
            } => {
                let picture = if source.trim() == "{media.cover}" {
                    values.cover.clone()
                } else {
                    pictures.get(source).cloned()
                };
                if let Some(mut picture) = picture {
                    if let Some([dark, light]) = duotone {
                        let ends = [bind::color(dark, values), bind::color(light, values)];
                        picture = self.duotone(&picture, ends);
                    }
                    self.image(ctx, &picture, area, *radius, *fit, opacity)?;
                }
            }
            Kind::Ring {
                value,
                max,
                thickness,
                color,
                track,
                start,
                sweep,
                dash,
                flat,
            } => {
                let radius = (w.min(h) - thickness) / 2.0;
                if radius <= 0.0 {
                    return Ok(());
                }
                let share =
                    (bind::value(value, values) as f32 / max.max(f32::EPSILON)).clamp(0.0, 1.0);
                let sweep = sweep.clamp(0.0, 360.0);
                let cx = center.x as f32;
                let cy = center.y as f32;
                let part = |paint: &Paint, degrees: f32| -> Result<(), Error> {
                    if degrees <= 0.01 {
                        return Ok(());
                    }
                    if degrees >= 359.9 {
                        if let Some(shape) =
                            ellipse_path(rect(cx - radius, cy - radius, radius * 2.0, radius * 2.0))
                        {
                            let opts = StrokeOptions {
                                width: *thickness,
                                round: false,
                                dash: *dash,
                            };
                            self.stroke_path(ctx, dc, &shape, opts, paint, area, values, opacity)?;
                        }
                    } else {
                        let arc = arc_path(center, radius, *start, degrees);
                        let opts = StrokeOptions {
                            width: *thickness,
                            round: !*flat && dash.is_none(),
                            dash: (!*flat).then_some(*dash).flatten(),
                        };
                        self.stroke_path(ctx, dc, &arc, opts, paint, area, values, opacity)?;
                    }
                    Ok(())
                };
                if let Some(track) = track {
                    part(track, sweep)?;
                }
                part(color, sweep * share)?;
            }
            Kind::Bar {
                value,
                max,
                color,
                track,
                radius,
                vertical,
            } => {
                let share =
                    (bind::value(value, values) as f32 / max.max(f32::EPSILON)).clamp(0.0, 1.0);
                if let Some(track) = track
                    && let Some(shape) = rounded_rect_path(area, *radius)
                {
                    self.fill_path(ctx, dc, &shape, false, track, area, values, opacity)?;
                }
                if share > 0.0 {
                    let filled = if *vertical {
                        rect(x, y + h * (1.0 - share), w, h * share)
                    } else {
                        rect(x, y, w * share, h)
                    };
                    // The gradient spans the whole bar, not only the filled part.
                    if let Some(shape) = rounded_rect_path(filled, *radius) {
                        self.fill_path(ctx, dc, &shape, false, color, area, values, opacity)?;
                    }
                }
            }
            Kind::Graph {
                source,
                max,
                floor,
                color,
                fill,
                width,
                style,
                points: shown,
            } => {
                let Some(history) = values.history(source) else {
                    return Ok(());
                };
                if history.len() < 2 {
                    return Ok(());
                }
                let top = max
                    .unwrap_or_else(|| history.iter().copied().fold(*floor, f32::max))
                    .max(1.0);
                let shown = (*shown as usize).clamp(2, crate::value::HISTORY);
                let history: Vec<f32> = history
                    .iter()
                    .skip(history.len().saturating_sub(shown))
                    .copied()
                    .collect();
                if *style == GraphStyle::Bars {
                    let step = w / shown as f32;
                    let thick = (step - width).max(step * 0.3);
                    for (i, v) in history.iter().rev().enumerate() {
                        let tall = ((v / top).clamp(0.0, 1.0) * h).max(1.0);
                        let left = x + w - step * (i + 1) as f32 + (step - thick);
                        if let Some(bar) =
                            rounded_rect_path(rect(left, y + h - tall, thick, tall), 0.0)
                        {
                            self.fill_path(ctx, dc, &bar, false, color, area, values, opacity)?;
                        }
                    }
                    return Ok(());
                }
                // A short history starts at the right and grows leftwards.
                let step = w / (shown - 1) as f32;
                let first = x + w - step * (history.len() - 1) as f32;
                let points: Vec<CGPoint> = history
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let share = (v / top).clamp(0.0, 1.0);
                        pt(
                            first + step * i as f32,
                            y + h - share * (h - width) - width / 2.0,
                        )
                    })
                    .collect();
                if let Some(fill) = fill {
                    let mut closed = points.clone();
                    closed.push(pt(x + w, y + h));
                    closed.push(pt(first, y + h));
                    if let Some(shape) = poly_path(&closed, true) {
                        self.fill_path(ctx, dc, &shape, false, fill, area, values, opacity)?;
                    }
                }
                if let Some(line) = poly_path(&points, false) {
                    let opts = StrokeOptions {
                        width: *width,
                        round: true,
                        dash: None,
                    };
                    self.stroke_path(ctx, dc, &line, opts, color, area, values, opacity)?;
                }
            }
            Kind::Spectrum {
                bars,
                gap,
                color,
                radius,
                mirror,
                style,
                segment,
                off,
                inner,
            } => {
                let bars = (*bars).clamp(1, 128) as usize;
                let bands = &values.spectrum;
                let loud: Vec<f32> = (0..bars)
                    .map(|bar| {
                        let from = bar * bands.len() / bars;
                        let to = ((bar + 1) * bands.len() / bars)
                            .max(from + 1)
                            .min(bands.len());
                        bands.get(from..to).map_or(0.0, |part| {
                            part.iter().sum::<f32>() / part.len().max(1) as f32
                        })
                    })
                    .map(|v| v.clamp(0.0, 1.0))
                    .collect();
                if *style == SpectrumStyle::Wave {
                    return self.wave(
                        ctx,
                        dc,
                        &loud,
                        area,
                        color,
                        off.as_ref(),
                        *segment,
                        *mirror,
                        values,
                        opacity,
                    );
                }
                if *style == SpectrumStyle::Radial {
                    let (outer, inner) = (w.min(h) / 2.0, inner.max(1.0));
                    let width = (std::f32::consts::TAU * inner / bars as f32 - gap).max(0.5);
                    let opts = StrokeOptions {
                        width,
                        round: true,
                        dash: None,
                    };
                    for (i, loud) in loud.iter().enumerate() {
                        let angle = std::f32::consts::TAU * i as f32 / bars as f32;
                        let (sin, cos) = angle.sin_cos();
                        let at = |r: f32| {
                            CGPoint::new(
                                center.x + f64::from(r * sin),
                                center.y - f64::from(r * cos),
                            )
                        };
                        let long = (loud * (outer - inner)).max(0.1);
                        if let Some(ray) = poly_path(&[at(inner), at(inner + long)], false) {
                            self.stroke_path(ctx, dc, &ray, opts, color, area, values, opacity)?;
                        }
                    }
                    return Ok(());
                }
                let width = (w - gap * (bars - 1) as f32) / bars as f32;
                if width <= 0.0 {
                    return Ok(());
                }
                for (bar, loud) in loud.iter().enumerate() {
                    let left = x + bar as f32 * (width + gap);
                    if *style == SpectrumStyle::Blocks {
                        let step = segment.max(1.0) + gap;
                        let lamps = ((h + gap) / step).floor().max(1.0) as u32;
                        let lit = (loud * lamps as f32).round() as u32;
                        for lamp in 0..lamps {
                            let paint = match (off, lamp < lit) {
                                (_, true) => color,
                                (Some(off), false) => off,
                                (None, false) => break,
                            };
                            let top = y + h - lamp as f32 * step - segment;
                            if let Some(shape) =
                                rounded_rect_path(rect(left, top, width, *segment), *radius)
                            {
                                self.fill_path(
                                    ctx, dc, &shape, false, paint, area, values, opacity,
                                )?;
                            }
                        }
                        continue;
                    }
                    // A silent bar stays a dot, so that the widget does not vanish.
                    let height = (loud * h).max(width.min(3.0));
                    let top = if *mirror {
                        center.y as f32 - height / 2.0
                    } else {
                        y + h - height
                    };
                    if let Some(shape) = rounded_rect_path(rect(left, top, width, height), *radius)
                    {
                        self.fill_path(ctx, dc, &shape, false, color, area, values, opacity)?;
                    }
                }
            }
            Kind::Calendar { .. } => self.calendar(ctx, dc, element, values, state)?,
            Kind::Button { icon, color, .. } => {
                let playing = bind::holds("{media.playing}", values);
                if hovered {
                    let radius = w.min(h) / 2.0;
                    let cx = center.x as f32;
                    let cy = center.y as f32;
                    CGContext::set_rgb_fill_color(Some(ctx), 1.0, 1.0, 1.0, 0.12);
                    CGContext::fill_ellipse_in_rect(
                        Some(ctx),
                        rect(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
                    );
                }
                self.icon(
                    ctx,
                    dc,
                    *icon,
                    center,
                    w.min(h) * 0.22,
                    playing,
                    color,
                    area,
                    values,
                    opacity,
                )?;
            }
        }
        Ok(())
    }

    /// A smooth line through how loud each band is.
    #[allow(clippy::too_many_arguments)]
    fn wave(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        loud: &[f32],
        area: CGRect,
        line: &Paint,
        below: Option<&Paint>,
        width: f32,
        mirror: bool,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let (x, y) = (area.origin.x as f32, area.origin.y as f32);
        let (w, h) = (area.size.width as f32, area.size.height as f32);
        let base = if mirror {
            y + h / 2.0
        } else {
            y + h - width / 2.0
        };
        let tall = if mirror { h / 2.0 } else { h - width };
        let last = (loud.len().max(2) - 1) as f32;
        let sides: &[f32] = if mirror { &[-1.0, 1.0] } else { &[-1.0] };
        for side in sides {
            let at = |i: usize| {
                pt(
                    x + w * i as f32 / last,
                    base + side * loud.get(i).copied().unwrap_or(0.0) * tall,
                )
            };
            let shape = |closed: bool| -> CFRetained<CGPath> {
                let path = CGMutablePath::new();
                // SAFETY: `path` is a valid mutable path and `ptr::null()` passes no transform.
                unsafe {
                    if closed {
                        CGMutablePath::move_to_point(
                            Some(&path),
                            ptr::null(),
                            f64::from(x),
                            f64::from(base),
                        );
                        let p0 = at(0);
                        CGMutablePath::add_line_to_point(Some(&path), ptr::null(), p0.x, p0.y);
                    } else {
                        let p0 = at(0);
                        CGMutablePath::move_to_point(Some(&path), ptr::null(), p0.x, p0.y);
                    }
                    for i in 1..loud.len() {
                        let (a, b) = (at(i - 1), at(i));
                        let middle = (a.x + b.x) / 2.0;
                        CGMutablePath::add_curve_to_point(
                            Some(&path),
                            ptr::null(),
                            middle,
                            a.y,
                            middle,
                            b.y,
                            b.x,
                            b.y,
                        );
                    }
                    if closed {
                        CGMutablePath::add_line_to_point(
                            Some(&path),
                            ptr::null(),
                            f64::from(x + w),
                            f64::from(base),
                        );
                        CGMutablePath::close_subpath(Some(&path));
                    }
                }
                (&path).into()
            };
            if let Some(below) = below {
                let filled = shape(true);
                self.fill_path(ctx, dc, &filled, false, below, area, values, opacity)?;
            }
            if width > 0.0 {
                let edge = shape(false);
                let opts = StrokeOptions {
                    width,
                    round: true,
                    dash: None,
                };
                self.stroke_path(ctx, dc, &edge, opts, line, area, values, opacity)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn matrix(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        text: &str,
        area: CGRect,
        color: &Paint,
        off: Option<&Paint>,
        align: Align,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let (dots, columns, rows) = glyphs::dots(text);
        if columns == 0 {
            return Ok(());
        }
        let (ax, ay) = (area.origin.x as f32, area.origin.y as f32);
        let (width, height) = (area.size.width as f32, area.size.height as f32);
        let columns = columns as f32;
        let step = (width / columns).min(height / rows as f32);
        let left = match align {
            Align::Left => ax,
            Align::Center => ax + (width - step * columns) / 2.0,
            Align::Right => ax + width - step * columns,
        };
        let top = ay + (height - step * rows as f32) / 2.0;
        let r = step * 0.4;
        for (column, row, lit) in dots {
            let paint = match (off, lit) {
                (_, true) => color,
                (Some(off), false) => off,
                (None, false) => continue,
            };
            let cx = left + column as f32 * step + step / 2.0;
            let cy = top + row as f32 * step + step / 2.0;
            if let Some(dot) = ellipse_path(rect(cx - r, cy - r, r * 2.0, r * 2.0)) {
                self.fill_path(ctx, dc, &dot, false, paint, area, values, opacity)?;
            }
        }
        Ok(())
    }

    /// `picture` with its shadows in one colour and its lights in another.
    fn duotone(&mut self, picture: &Arc<Picture>, [dark, light]: [[f32; 4]; 2]) -> Arc<Picture> {
        let key = (Arc::as_ptr(picture) as usize, format!("{dark:?}{light:?}"));
        if let Some((_, made)) = self.duotones.get(&key) {
            return Arc::clone(made);
        }
        self.forget_unseen();
        let mut rgba = picture.rgba.clone();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let [r, g, b, _] = pixel.map(f32::from);
            let bright = ((r * 0.299 + g * 0.587 + b * 0.114) / 255.0).clamp(0.0, 1.0);
            // A little more contrast than the photograph has.
            let bright = bright * bright * (3.0 - 2.0 * bright);
            for i in 0..3 {
                pixel[i] = ((dark[i] + (light[i] - dark[i]) * bright) * 255.0) as u8;
            }
        }
        let made = Arc::new(Picture {
            width: picture.width,
            height: picture.height,
            rgba,
        });
        self.duotones
            .insert(key, (Arc::clone(picture), Arc::clone(&made)));
        made
    }

    /// The joined edges of laid-out letters, made once while the same text is drawn in the same box.
    fn letter_edges(
        &mut self,
        key: u64,
        layout: &TextLayout,
        x: f32,
        y: f32,
    ) -> Option<CFRetained<CGPath>> {
        let pass = self.pass;
        if let Some((path, used)) = self.edges.get_mut(&key) {
            *used = pass;
            return Some(path.clone());
        }
        let path = self.type_.edges(layout, x, y, true)?;
        self.edges.insert(key, (path.clone(), pass));
        Some(path)
    }

    /// Lets go of the pictures that nobody but this keeps, such as the covers of earlier songs.
    fn forget_unseen(&mut self) {
        let mut held: HashMap<usize, usize> = HashMap::new();
        let sources = self.duotones.values().map(|(source, _)| source);
        for picture in self.bitmaps.values().map(|(p, _)| p).chain(sources) {
            *held.entry(Arc::as_ptr(picture) as usize).or_default() += 1;
        }
        let elsewhere = |picture: &Arc<Picture>| {
            let ours = held.get(&(Arc::as_ptr(picture) as usize)).copied();
            Arc::strong_count(picture) > ours.unwrap_or(0)
        };
        let made: Vec<usize> = self
            .duotones
            .values()
            .filter(|(source, _)| elsewhere(source))
            .map(|(_, made)| Arc::as_ptr(made) as usize)
            .collect();
        self.bitmaps
            .retain(|key, (picture, _)| made.contains(key) || elsewhere(picture));
        self.duotones
            .retain(|_, (_, m)| made.contains(&(Arc::as_ptr(m) as usize)));
    }

    fn bitmap(&mut self, picture: &Arc<Picture>) -> Result<CFRetained<CGImage>, Error> {
        let key = Arc::as_ptr(picture) as usize;
        if let Some((_, image)) = self.bitmaps.get(&key) {
            return Ok(image.clone());
        }
        // Convert straight RGBA to premultiplied BGRA.
        let mut pixels = picture.rgba.clone();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            let mix = |v: u8| ((u16::from(v) * alpha + 127) / 255) as u8;
            *pixel = [mix(pixel[2]), mix(pixel[1]), mix(pixel[0]), pixel[3]];
        }
        let image = self.bgra_image(picture.width, picture.height, &pixels)?;
        self.forget_unseen();
        self.bitmaps
            .insert(key, (Arc::clone(picture), image.clone()));
        Ok(image)
    }

    fn image(
        &mut self,
        ctx: &CGContext,
        picture: &Arc<Picture>,
        area: CGRect,
        radius: f32,
        fit: Fit,
        opacity: f32,
    ) -> Result<(), Error> {
        let image = self.bitmap(picture)?;
        let (ax, ay) = (area.origin.x as f32, area.origin.y as f32);
        let (w, h) = (area.size.width as f32, area.size.height as f32);
        let (pw, ph) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
        let scale = match fit {
            Fit::Cover => (w / pw).max(h / ph),
            Fit::Contain => (w / pw).min(h / ph),
        };
        let (dw, dh) = (pw * scale, ph * scale);
        let (left, top) = (ax + (w - dw) / 2.0, ay + (h - dh) / 2.0);
        let shown = match fit {
            Fit::Cover => area,
            Fit::Contain => rect(left, top, dw, dh),
        };
        let Some(clip_path) = rounded_rect_path(shown, radius) else {
            return Ok(());
        };
        CGContext::save_g_state(Some(ctx));
        CGContext::begin_path(Some(ctx));
        CGContext::add_path(Some(ctx), Some(&clip_path));
        CGContext::clip(Some(ctx));
        CGContext::set_alpha(Some(ctx), f64::from(opacity.clamp(0.0, 1.0)));
        CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::High);
        draw_image_top_down(ctx, rect(left, top, dw, dh), &image);
        CGContext::restore_g_state(Some(ctx));
        Ok(())
    }

    fn calendar(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        element: &Element,
        values: &Values,
        state: ViewState,
    ) -> Result<(), Error> {
        let Kind::Calendar {
            color,
            muted,
            accent,
            accent_text,
            size,
            sunday_first,
            font,
            weight,
            mark,
            heads,
            others,
        } = &element.kind
        else {
            return Ok(());
        };
        let Element {
            x,
            y,
            w,
            h,
            opacity,
            ..
        } = *element;
        let area = rect(x, y, w, h);
        let months = i32::from(values.clock.year) * 12 + i32::from(values.clock.month) - 1
            + state.month_offset;
        let (year, month) = (months.div_euclid(12), months.rem_euclid(12) as u32 + 1);
        let shift = u32::from(bind::holds(sunday_first, values));
        let first = (weekday_of(year, month, 1) + shift) % 7;
        let days = days_in_month(year, month);
        let head = u32::from(*heads);
        let (column, row) = (w / 7.0, h / (6 + head) as f32);
        let font = bind::text(font, values);
        let cell = |text: &str, slot: u32, weight: Weight, paint: &Paint| -> Result<(), Error> {
            let style = Style {
                font: &font,
                size: *size,
                weight,
                ..Style::default()
            };
            let layout = self.type_.layout(text, &style, column, row)?;
            let cx = x + (slot % 7) as f32 * column;
            let cy = y + (slot / 7) as f32 * row;
            self.draw_text_paint(ctx, dc, &layout, cx, cy, paint, area, values, opacity)
        };
        if *heads {
            for c in 0..7u32 {
                let weekday = (c + 7 - shift) % 7;
                let name = &values.names.shortest_days[weekday as usize];
                cell(name, c, *weight, muted)?;
            }
        }
        let today = (state.month_offset == 0).then_some(u32::from(values.clock.day));
        for slot in 0..42u32 {
            let place = slot + head * 7;
            let day = (slot + 1)
                .checked_sub(first)
                .filter(|d| (1..=days).contains(d));
            let Some(day) = day else {
                if let Some(paint) = others {
                    let day = if slot < first {
                        let (y, m) = if month == 1 {
                            (year - 1, 12)
                        } else {
                            (year, month - 1)
                        };
                        days_in_month(y, m) + slot + 1 - first
                    } else {
                        slot + 1 - first - days
                    };
                    cell(&day.to_string(), place, *weight, paint)?;
                }
                continue;
            };
            let weekend = (slot % 7 + 7 - shift) % 7 >= 5;
            if today != Some(day) {
                let paint = if weekend { muted } else { color };
                cell(&day.to_string(), place, *weight, paint)?;
                continue;
            }
            let mx = x + ((place % 7) as f32 + 0.5) * column;
            let my = y + ((place / 7) as f32 + 0.5) * row;
            let radius = column.min(row) * 0.46;
            match mark {
                Mark::Circle => {
                    if let Some(round) =
                        ellipse_path(rect(mx - radius, my - radius, radius * 2.0, radius * 2.0))
                    {
                        self.fill_path(ctx, dc, &round, false, accent, area, values, opacity)?;
                    }
                }
                Mark::Ring => {
                    if let Some(round) =
                        ellipse_path(rect(mx - radius, my - radius, radius * 2.0, radius * 2.0))
                    {
                        let opts = StrokeOptions {
                            width: 1.6,
                            round: false,
                            dash: None,
                        };
                        self.stroke_path(ctx, dc, &round, opts, accent, area, values, opacity)?;
                    }
                }
                Mark::Square => {
                    if let Some(square) = rounded_rect_path(
                        rect(mx - radius, my - radius, radius * 2.0, radius * 2.0),
                        0.0,
                    ) {
                        self.fill_path(ctx, dc, &square, false, accent, area, values, opacity)?;
                    }
                }
                Mark::Underline => {
                    let below = my + size * 0.78;
                    if let Some(line) = poly_path(
                        &[pt(mx - size * 0.7, below), pt(mx + size * 0.7, below)],
                        false,
                    ) {
                        let opts = StrokeOptions {
                            width: 2.0,
                            round: false,
                            dash: None,
                        };
                        self.stroke_path(ctx, dc, &line, opts, accent, area, values, opacity)?;
                    }
                }
            }
            cell(&day.to_string(), place, Weight::Bold, accent_text)?;
        }
        Ok(())
    }

    /// Draws a button's sign, `r` being half its height.
    #[allow(clippy::too_many_arguments)]
    fn icon(
        &self,
        ctx: &CGContext,
        dc: DrawContext,
        icon: Icon,
        c: CGPoint,
        r: f32,
        playing: bool,
        paint: &Paint,
        area: CGRect,
        values: &Values,
        opacity: f32,
    ) -> Result<(), Error> {
        let (cx, cy) = (c.x as f32, c.y as f32);
        let fill_triangle = |left: f32, tip: f32, half: f32| -> Result<(), Error> {
            if let Some(tri) = poly_path(
                &[pt(left, cy - half), pt(tip, cy), pt(left, cy + half)],
                true,
            ) {
                self.fill_path(ctx, dc, &tri, false, paint, area, values, opacity)?;
            }
            Ok(())
        };
        let fill_bar = |left: f32, width: f32| -> Result<(), Error> {
            if let Some(shape) = rounded_rect_path(rect(left, cy - r, width, r * 2.0), width / 3.0)
            {
                self.fill_path(ctx, dc, &shape, false, paint, area, values, opacity)?;
            }
            Ok(())
        };
        let icon = match icon {
            Icon::Toggle if playing => Icon::Pause,
            Icon::Toggle => Icon::Play,
            other => other,
        };
        match icon {
            Icon::None => {}
            Icon::Play | Icon::Toggle => fill_triangle(cx - r * 0.7, cx + r, r)?,
            Icon::Pause => {
                fill_bar(cx - r * 0.75, r * 0.55)?;
                fill_bar(cx + r * 0.2, r * 0.55)?;
            }
            Icon::Next => {
                fill_triangle(cx - r, cx + r * 0.55, r * 0.85)?;
                fill_bar(cx + r * 0.55, r * 0.35)?;
            }
            Icon::Previous => {
                fill_triangle(cx + r, cx - r * 0.55, r * 0.85)?;
                fill_bar(cx - r * 0.9, r * 0.35)?;
            }
            Icon::Left | Icon::Right => {
                let toward = if icon == Icon::Left { -1.0 } else { 1.0 };
                if let Some(chevron) = poly_path(
                    &[
                        pt(cx - toward * r * 0.35, cy - r * 0.7),
                        pt(cx + toward * r * 0.35, cy),
                        pt(cx - toward * r * 0.35, cy + r * 0.7),
                    ],
                    false,
                ) {
                    let opts = StrokeOptions {
                        width: r * 0.28,
                        round: true,
                        dash: None,
                    };
                    self.stroke_path(ctx, dc, &chevron, opts, paint, area, values, opacity)?;
                }
            }
        }
        Ok(())
    }
}

/// What letter edges depend on: the text, its look and its box.
fn edges_key(content: &str, style: &Style, area: [f32; 4]) -> u64 {
    let mut hash = DefaultHasher::new();
    content.hash(&mut hash);
    style.font.hash(&mut hash);
    std::mem::discriminant(&style.weight).hash(&mut hash);
    std::mem::discriminant(&style.align).hash(&mut hash);
    std::mem::discriminant(&style.valign).hash(&mut hash);
    (style.italic, style.wrap, style.fit).hash(&mut hash);
    let numbers = [style.size, style.spacing, style.line_height.unwrap_or(-1.0)];
    for n in numbers.into_iter().chain(area) {
        n.to_bits().hash(&mut hash);
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::Instance;
    use crate::library::Library;
    use crate::macos::preview::{self, Sitting};

    #[test]
    fn covers_of_earlier_songs_are_let_go() {
        let mut renderer = Renderer::new().unwrap();
        let cover = |shade: u8| {
            Arc::new(Picture {
                width: 4,
                height: 4,
                rgba: vec![shade; 64],
            })
        };
        let ends = [[0.0; 4], [1.0; 4]];
        let still = cover(1);
        for song in 0..20 {
            let playing = cover(song);
            let two = renderer.duotone(&playing, ends);
            for picture in [&playing, &two, &still] {
                renderer.bitmap(picture).unwrap();
            }
            assert!(Arc::ptr_eq(&two, &renderer.duotone(&playing, ends)));
            // This song's and its two colours, the one that stays, and at most the last song's.
            assert!(renderer.bitmaps.len() <= 5, "{}", renderer.bitmaps.len());
            assert!(renderer.duotones.len() <= 2);
        }
    }

    #[test]
    fn letter_edges_are_joined_once_and_let_go_when_unused() {
        let outlined = |text: &str| {
            Widget::parse(&format!(
                r##"{{"name":"x","size":[120,60],"elements":[
                {{"type":"text","w":120,"h":60,"text":"{text}","size":40,"outline":2,"fit":true}}]}}"##
            ))
            .unwrap()
        };
        let mut renderer = Renderer::new().unwrap();
        let (values, pictures) = (Values::default(), Pictures::new());
        let state = ViewState::default();
        let surface = Surface::new(120, 60).unwrap();
        let first = outlined("10");
        for _ in 0..3 {
            renderer
                .draw(&surface, &first, &values, &pictures, 1.0, state)
                .unwrap();
        }
        assert_eq!(renderer.edges.len(), 1);
        assert!(surface.pixels().iter().any(|p| *p != 0));
        let second = outlined("11");
        for _ in 0..=EDGES_KEPT_FOR {
            renderer
                .draw(&surface, &second, &values, &pictures, 1.0, state)
                .unwrap();
        }
        assert_eq!(renderer.edges.len(), 1);
    }

    #[test]
    fn a_widget_drawn_in_two_parts_looks_the_same() {
        let widget = Widget::parse(
            r##"{"name":"x","size":[60,40],"elements":[
            {"type":"rect","w":60,"h":40,"radius":12,"fill":"#20406080"},
            {"type":"circle","x":10,"y":5,"w":30,"h":30,"fill":"#ff8000c0"}]}"##,
        )
        .unwrap();
        let mut renderer = Renderer::new().unwrap();
        let (values, pictures) = (Values::default(), Pictures::new());
        let state = ViewState::default();
        let whole = Surface::new(60, 40).unwrap();
        renderer
            .draw(&whole, &widget, &values, &pictures, 1.0, state)
            .unwrap();
        let parts = Surface::new(60, 40).unwrap();
        for part in [0..1, 1..2] {
            renderer
                .draw_part(&parts, &widget, part, &values, &pictures, 1.0, state)
                .unwrap();
        }
        assert!(whole.pixels() == parts.pixels());
        assert!(whole.pixels().iter().any(|p| *p != 0));
    }

    #[test]
    fn image_is_drawn_right_side_up() {
        let widget = Widget::parse(
            r#"{"name":"img","size":[4,4],"elements":[{"type":"image","w":4,"h":4,"source":"p"}]}"#,
        )
        .unwrap();
        // Top half red, bottom half blue.
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for _ in 0..4 {
                if y < 2 {
                    rgba.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        let mut pictures = Pictures::new();
        pictures.insert(
            "p".into(),
            Arc::new(Picture {
                width: 4,
                height: 4,
                rgba,
            }),
        );
        let mut renderer = Renderer::new().unwrap();
        let surface = Surface::new(4, 4).unwrap();
        renderer
            .draw(
                &surface,
                &widget,
                &Values::default(),
                &pictures,
                1.0,
                ViewState::default(),
            )
            .unwrap();
        let px = surface.pixels();
        // Top row BGRA = red (0, 0, 255, 255); bottom row BGRA = blue (255, 0, 0, 255).
        assert_eq!(&px[..4], &[0, 0, 255, 255]);
        assert_eq!(&px[3 * 16..3 * 16 + 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn glass_with_backdrop_renders_blurred_wallpaper() {
        use crate::backdrop::{Backdrop, Scene};

        // Left half bright red, right half bright blue.
        let mut pixels = Vec::with_capacity(64 * 32 * 4);
        for _ in 0..32 {
            for x in 0..64 {
                if x < 32 {
                    pixels.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    pixels.extend_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        let scene = Arc::new(Scene::shrunk(64, 32, &pixels, [0, 1, 2]).unwrap());
        let widget = Widget::parse(
            r#"{"name":"g","size":[64,32],"elements":[
            {"type":"rect","w":64,"h":32,"fill":{"glass":4,"saturation":1.0}}]}"#,
        )
        .unwrap();
        let mut values = Values::default();
        values.backdrop = Some(Backdrop {
            scene,
            at: [0.0, 0.0],
            scale: 1.0,
        });
        let mut renderer = Renderer::new().unwrap();
        let surface = Surface::new(64, 32).unwrap();
        renderer
            .draw(
                &surface,
                &widget,
                &values,
                &Pictures::new(),
                1.0,
                ViewState::default(),
            )
            .unwrap();
        let px = surface.pixels();
        // Left side (x=4, y=16) should be reddish (R > B); right side (x=60, y=16) bluish (B > R).
        let left = &px[(16 * 64 + 4) * 4..][..4];
        let right = &px[(16 * 64 + 60) * 4..][..4];
        assert!(left[2] > left[0] && left[3] == 255, "left={left:?}");
        assert!(right[0] > right[2] && right[3] == 255, "right={right:?}");
    }

    #[test]
    fn turkish_uppercase_maps_dotted_i() {
        assert_eq!(uppercase("istanbul", "tr-TR"), "İSTANBUL");
        assert_eq!(uppercase("istanbul", "az"), "İSTANBUL");
        assert_eq!(uppercase("istanbul", "en-US"), "ISTANBUL");
        assert_eq!(uppercase("ışık", "tr"), "IŞIK");
    }

    #[test]
    fn sample_builtins_draw_at_scale_1_and_2() {
        let library = Library::load(Path::new("no-such-folder"));
        let mut renderer = Renderer::new().unwrap();
        let sitting = Sitting::default();
        for id in [
            "plain-clock",
            "dial-wall",
            "frost-song",
            "poster-outline",
            "term-clock",
            "lcd-weather",
            "folio-month",
            "hifi-analyser",
        ] {
            let entry = library.entries.get(id).unwrap_or_else(|| panic!("{id}"));
            let instance = Instance::default();
            for scale in [1.0f32, 2.0f32] {
                let img = preview::draw(&mut renderer, entry, &instance, scale, &sitting)
                    .unwrap_or_else(|e| panic!("{id} @ {scale}x: {e}"));
                assert!(
                    img.pixels().any(|p| p.0[3] > 0),
                    "{id} @ {scale}x was fully transparent"
                );
            }
        }
    }

    #[test]
    fn every_builtin_draws_without_error() {
        let library = Library::load(Path::new("no-such-folder"));
        assert!(!library.entries.is_empty());
        let mut renderer = Renderer::new().unwrap();
        let sitting = Sitting::default();
        let instance = Instance::default();
        for (id, entry) in &library.entries {
            let img = preview::draw(&mut renderer, entry, &instance, 1.0, &sitting)
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            assert!(
                img.pixels().any(|p| p.0[3] > 0),
                "{id} rendered fully transparent"
            );
        }
    }

    fn plan_of(id: &str) -> GlassPlan {
        let library = Library::load(Path::new("no-such-folder"));
        let entry = &library.entries[id];
        let mut values = Values::default();
        Instance::default().apply_settings(&entry.widget, &mut values);
        plan_glass(&entry.widget, &values)
    }

    fn set(items: &[usize]) -> HashSet<usize> {
        items.iter().copied().collect()
    }

    #[test]
    fn the_system_draws_upright_glass_and_its_shadow_sheen_and_rim_are_left_out() {
        // Shadow 0, glass 1, bar 2, streak 3, rim 4, then the same at 7 and 14.
        let plan = plan_of("frost-levels");
        assert_eq!(plan.native, set(&[1, 8, 15]));
        assert_eq!(plan.decor, set(&[0, 4, 7, 11, 14, 18]));
        // Glass 0 with its own shadow, sheen 1 and rim 2; a circle 11 with no decoration.
        let plan = plan_of("frost-song");
        assert!(plan.native.contains(&0) && plan.native.contains(&11));
        assert!(plan.decor.contains(&1) && plan.decor.contains(&2));
    }

    #[test]
    fn turned_glass_and_glass_under_it_stay_in_the_picture() {
        // 0 to 2 are turned; 3 lies partly under them, so it is blurred with them.
        let plan = plan_of("frost-day");
        assert!(plan.native.is_empty(), "{plan:?}");
        assert!(plan.decor.is_empty(), "{plan:?}");
    }

    #[test]
    fn glass_letters_stay_in_the_picture() {
        assert!(plan_of("frost-numerals").native.is_empty());
    }

    #[test]
    fn native_glass_is_reported_and_its_decoration_not_drawn() {
        let library = Library::load(Path::new("no-such-folder"));
        let entry = &library.entries["frost-pill"];
        let mut values = Values::default();
        Instance::default().apply_settings(&entry.widget, &mut values);
        let (w, h) = (entry.widget.size[0] as u32, entry.widget.size[1] as u32);
        let mut renderer = Renderer::new().unwrap();
        renderer.collect_glass(true);
        let surface = Surface::new(w, h).unwrap();
        renderer
            .draw(
                &surface,
                &entry.widget,
                &values,
                &Pictures::new(),
                1.0,
                ViewState::default(),
            )
            .unwrap();
        let regions = renderer.take_glass();
        assert_eq!(regions.len(), 1);
        let glass = &regions[0];
        assert_eq!((glass.element, glass.rect), (0, [20.0, 16.0, 150.0, 336.0]));
        assert_eq!(glass.radius, 75.0);
        // The middle of the pill is left clear for the system's glass.
        let at = ((16 + 30) as usize * w as usize + 95) * 4;
        assert_eq!(surface.pixels()[at + 3], 0);
        assert!(renderer.take_glass().is_empty());
        renderer.collect_glass(false);
        renderer
            .draw(
                &surface,
                &entry.widget,
                &values,
                &Pictures::new(),
                1.0,
                ViewState::default(),
            )
            .unwrap();
        assert!(renderer.take_glass().is_empty());
        assert!(surface.pixels()[at + 3] > 0);
    }

    #[test]
    #[ignore = "writes a PNG contact sheet of every built-in widget to /private/tmp"]
    fn write_contact_sheet() {
        let out_dir = Path::new("/private/tmp/claude-501/s/280755473645/scratchpad/sheet");
        std::fs::create_dir_all(out_dir).unwrap();
        let library = Library::load(Path::new("no-such-folder"));
        let mut renderer = Renderer::new().unwrap();
        let sitting = Sitting::default();
        let instance = Instance::default();
        for (id, entry) in &library.entries {
            let img = preview::draw(&mut renderer, entry, &instance, 1.0, &sitting)
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            img.save(out_dir.join(format!("{id}.png"))).unwrap();
        }
    }
}
