//! Liquid Glass on macOS 26 and later: the renderer reports the glass it leaves out, and the host
//! puts an `NSGlassEffectView` under the widget's picture for each.
//!
//! `NSGlassEffectView` is looked up at run time, so the app still runs on macOS 14.2; without it
//! glass is drawn as a blurred still of the wallpaper (`crate::backdrop`). The system draws Liquid
//! Glass only for a box with round corners (a circle is one with half its side as radius); a mask
//! of another shape gives a flat frost (spike 2026-12-29, ADR 0012), so such glass, glass that is
//! turned, and glass under something drawn earlier stay blurred.

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSColor, NSView, NSWindowOrderingMode};
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// Forces the blurred still where Liquid Glass would be used, to see how older macOS looks.
const BLUR_ONLY: &str = "FRAME_WIDGETS_GLASS_BLUR";

/// A piece of glass the renderer left for the host, in design units from the widget's top left.
#[derive(Debug, Clone, PartialEq)]
pub struct GlassRegion {
    /// The element it belongs to, so a redraw of some elements keeps the others' glass.
    pub element: usize,
    /// Left, top, width and height.
    pub rect: [f32; 4],
    pub radius: f32,
    /// Straight red, green, blue and alpha, 0 to 1.
    pub tint: Option<[f32; 4]>,
    pub opacity: f32,
}

/// `NSGlassEffectView`, when this macOS has it and it is not turned off.
#[must_use]
pub fn glass_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        if std::env::var_os(BLUR_ONLY).is_some_and(|v| v != "0") {
            return None;
        }
        AnyClass::get(c"NSGlassEffectView")
    })
}

/// Whether glass is drawn by the system.
#[must_use]
pub fn native() -> bool {
    glass_class().is_some()
}

/// The largest round corner a box of `w` by `h` has: half its shorter side.
#[must_use]
pub fn corner(radius: f32, w: f32, h: f32) -> f32 {
    radius.clamp(0.0, w.min(h).max(0.0) / 2.0)
}

/// Whether two boxes (left, top, width, height) share some area.
#[must_use]
pub fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// `region` in the points of a view `height` points tall that is not flipped, `scale` points per
/// design unit.
#[must_use]
pub fn frame_of(region: &GlassRegion, scale: f32, height: f64) -> NSRect {
    let s = f64::from(scale);
    let [x, y, w, h] = region.rect.map(f64::from);
    NSRect::new(
        NSPoint::new(x * s, height - (y + h) * s),
        NSSize::new(w * s, h * s),
    )
}

/// The glass views of one widget window, in the order of its regions.
#[derive(Default)]
pub struct GlassViews {
    views: Vec<Retained<NSView>>,
    /// What the views show: the regions, the scale and the view height.
    shown: Option<(Vec<GlassRegion>, f32, f64)>,
}

impl GlassViews {
    /// Makes the glass views in `container`, under `above`, match `regions`.
    pub fn sync(
        &mut self,
        _mtm: MainThreadMarker,
        container: &NSView,
        above: &NSView,
        regions: &[GlassRegion],
        scale: f32,
    ) {
        let height = container.frame().size.height;
        if self
            .shown
            .as_ref()
            .is_some_and(|(r, s, h)| r == regions && *s == scale && *h == height)
        {
            return;
        }
        let Some(class) = glass_class() else {
            self.clear();
            return;
        };
        while self.views.len() > regions.len() {
            if let Some(view) = self.views.pop() {
                view.removeFromSuperview();
            }
        }
        while self.views.len() < regions.len() {
            // SAFETY: `NSGlassEffectView` is an `NSView` subclass; `new` returns a +1 instance or nil.
            let view: Option<Retained<NSView>> = unsafe { msg_send![class, new] };
            let Some(view) = view else {
                break;
            };
            // Each new one goes right under the picture, so above the glass made before it.
            container.addSubview_positioned_relativeTo(
                &view,
                NSWindowOrderingMode::Below,
                Some(above),
            );
            self.views.push(view);
        }
        for (view, region) in self.views.iter().zip(regions) {
            let frame = frame_of(region, scale, height);
            view.setFrame(frame);
            let radius = f64::from(corner(region.radius, region.rect[2], region.rect[3]) * scale);
            // SAFETY: `cornerRadius` is a `CGFloat` property of `NSGlassEffectView`.
            unsafe {
                let _: () = msg_send![&**view, setCornerRadius: radius];
            }
            let tint = region.tint.map(|[r, g, b, a]| {
                NSColor::colorWithSRGBRed_green_blue_alpha(
                    f64::from(r),
                    f64::from(g),
                    f64::from(b),
                    f64::from(a),
                )
            });
            // SAFETY: `tintColor` is an optional `NSColor` property of `NSGlassEffectView`.
            unsafe {
                let _: () = msg_send![&**view, setTintColor: tint.as_deref()];
            }
            view.setAlphaValue(f64::from(region.opacity.clamp(0.0, 1.0)));
        }
        self.shown = Some((regions.to_vec(), scale, height));
    }

    /// Takes every glass view away.
    pub fn clear(&mut self) {
        for view in self.views.drain(..) {
            view.removeFromSuperview();
        }
        self.shown = None;
    }
}

impl Drop for GlassViews {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(rect: [f32; 4]) -> GlassRegion {
        GlassRegion {
            element: 0,
            rect,
            radius: 10.0,
            tint: None,
            opacity: 1.0,
        }
    }

    #[test]
    fn corners_stop_at_half_the_shorter_side() {
        assert_eq!(corner(28.0, 56.0, 206.0), 28.0);
        assert_eq!(corner(80.0, 56.0, 206.0), 28.0);
        assert_eq!(corner(-3.0, 10.0, 10.0), 0.0);
    }

    #[test]
    fn boxes_that_only_touch_do_not_overlap() {
        assert!(overlap([0.0, 0.0, 10.0, 10.0], [5.0, 5.0, 10.0, 10.0]));
        assert!(!overlap([0.0, 0.0, 10.0, 10.0], [10.0, 0.0, 10.0, 10.0]));
        assert!(!overlap(
            [196.0, 26.0, 124.0, 124.0],
            [214.0, 152.0, 96.0, 96.0]
        ));
    }

    #[test]
    fn frames_count_from_the_bottom_in_points() {
        let frame = frame_of(&region([10.0, 20.0, 30.0, 40.0]), 2.0, 200.0);
        assert_eq!(frame.origin.x, 20.0);
        assert_eq!(frame.origin.y, 200.0 - 120.0);
        assert_eq!(frame.size.width, 60.0);
        assert_eq!(frame.size.height, 80.0);
    }
}
