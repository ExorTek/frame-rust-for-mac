//! Video pictures shown through Core Animation (ADR 0017).
//!
//! mpv renders with an offscreen OpenGL context into one of three IOSurface-backed textures, and
//! the render thread sets that surface as the `contents` of the `CALayer` each window's view
//! hosts. Compared with `NSOpenGLContext.flushBuffer` this costs less worker CPU and GPU time and
//! keeps a smaller drawable. A picture shown on several displays (#85) is one surface on every
//! layer, each with its own `contentsRect` (cover crop or span slice).

use std::ffi::{CStr, c_void};

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, Message, msg_send};
use objc2_app_kit::NSView;

use super::blit::cover_source;
use super::gl::GlContext;
use crate::error::{Result, VideoError};

/// Surfaces in the ring: one being drawn, one shown, one that Core Animation may still read.
const RING: usize = 3;

const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
const GL_RGBA: u32 = 0x1908;
const GL_BGRA: u32 = 0x80E1;
const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
/// `kCFNumberSInt32Type`.
const CF_NUMBER_SINT32: isize = 3;

type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryCreateMutable(
        allocator: CFTypeRef,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *mut c_void;
    fn CFDictionarySetValue(dict: *mut c_void, key: CFTypeRef, value: CFTypeRef);
    fn CFNumberCreate(allocator: CFTypeRef, kind: isize, value: *const c_void) -> CFTypeRef;
    fn CFRelease(value: CFTypeRef);
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
    static kIOSurfaceWidth: CFTypeRef;
    static kIOSurfaceHeight: CFTypeRef;
    static kIOSurfaceBytesPerElement: CFTypeRef;
    static kIOSurfacePixelFormat: CFTypeRef;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

// SAFETY: the layouts match CoreGraphics' `CGPoint`, `CGSize` and `CGRect` on 64-bit targets, the
// only ones macOS 14 runs on.
unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}
// SAFETY: as above.
unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}
// SAFETY: as above.
unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

/// The part of a `texture`-sized picture a `target`-sized layer shows without stretching, as a
/// `contentsRect` (`[x, y, width, height]` in `0..1`).
pub(super) fn cover_rect(texture: (u32, u32), target: (u32, u32)) -> [f64; 4] {
    let (x0, y0, x1, y1) = cover_source(texture, target);
    let (tw, th) = (f64::from(texture.0.max(1)), f64::from(texture.1.max(1)));
    [
        f64::from(x0) / tw,
        f64::from(y0) / th,
        f64::from(x1 - x0) / tw,
        f64::from(y1 - y0) / th,
    ]
}

/// A span `slice` (`[x, y, width, height]` in `0..1`, top-left origin) as a `contentsRect`,
/// whose unit square starts at the bottom of the picture on macOS.
pub(super) fn slice_rect(slice: [f32; 4]) -> [f64; 4] {
    let [x, y, w, h] = slice.map(|v| f64::from(v.clamp(0.0, 1.0)));
    let w = w.min(1.0 - x);
    let h = h.min(1.0 - y);
    [x, 1.0 - y - h, w, h]
}

/// What each layer shows of a picture of `size`: the whole picture on a single window, else the
/// cover crop for `sizes[i]` or `slices[i]`.
pub(super) fn contents_rects(
    size: (u32, u32),
    sizes: &[(u32, u32)],
    slices: Option<&[[f32; 4]]>,
) -> Vec<[f64; 4]> {
    if sizes.len() <= 1 && slices.is_none() {
        return vec![[0.0, 0.0, 1.0, 1.0]];
    }
    sizes
        .iter()
        .enumerate()
        .map(|(index, &target)| {
            slices
                .and_then(|s| s.get(index).copied())
                .map_or_else(|| cover_rect(size, target), slice_rect)
        })
        .collect()
}

/// A `CALayer` that a render thread may change.
struct Layer(Retained<AnyObject>);

// SAFETY: Core Animation allows changing layer properties from any thread inside an explicit
// `CATransaction`, which is the only way the render thread touches the layer (`Presenter::present`).
// Retain and release are thread-safe.
unsafe impl Send for Layer {}

/// The `CALayer`s that the views host, one per window.
pub(super) struct HostLayers {
    layers: Vec<Layer>,
    /// The views and the layer and `wantsLayer` each had before, for [`Self::restore`].
    before: Vec<(Retained<NSView>, Option<Retained<AnyObject>>, bool)>,
}

impl HostLayers {
    /// Makes every view host a new opaque `CALayer` showing `rects[i]` of its contents.
    pub(super) fn new(
        _mtm: MainThreadMarker,
        views: &[&NSView],
        rects: &[[f64; 4]],
    ) -> Result<Self> {
        let class = AnyClass::get(c"CALayer")
            .ok_or_else(|| VideoError::Render("Core Animation has no CALayer".into()))?;
        let mut this = Self {
            layers: Vec::with_capacity(views.len()),
            before: Vec::with_capacity(views.len()),
        };
        for (index, view) in views.iter().enumerate() {
            let [x, y, width, height] = rects.get(index).copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
            let rect = CGRect {
                origin: CGPoint { x, y },
                size: CGSize { width, height },
            };
            // SAFETY: `+[CALayer new]`, `-[CALayer setOpaque:]`, `-[CALayer setContentsRect:]`,
            // `-[NSView layer]`, `-[NSView wantsLayer]`, `-[NSView setLayer:]` and
            // `-[NSView setWantsLayer:]` exist with these signatures; `_mtm` proves this is the
            // main thread, where views are changed. Setting the layer before `wantsLayer` makes the
            // view layer-hosting: AppKit keeps the layer's frame and draws nothing into it.
            unsafe {
                let layer: Retained<AnyObject> = msg_send![class, new];
                let _: () = msg_send![&*layer, setOpaque: true];
                let _: () = msg_send![&*layer, setContentsRect: rect];
                let old: Option<Retained<AnyObject>> = msg_send![*view, layer];
                let wanted: bool = msg_send![*view, wantsLayer];
                this.before.push(((*view).retain(), old, wanted));
                let _: () = msg_send![*view, setLayer: &*layer];
                let _: () = msg_send![*view, setWantsLayer: true];
                this.layers.push(Layer(layer));
            }
        }
        Ok(this)
    }

    /// Gives the views back the layers they had, for the OpenGL fallback.
    pub(super) fn restore(self, _mtm: MainThreadMarker) {
        for (view, old, wanted) in self.before {
            // SAFETY: as in `new`; `_mtm` proves this is the main thread.
            unsafe {
                let _: () = msg_send![&*view, setWantsLayer: wanted];
                let _: () = msg_send![&*view, setLayer: old.as_deref()];
            }
        }
    }
}

type GenFn = unsafe extern "C" fn(i32, *mut u32);
type DeleteFn = unsafe extern "C" fn(i32, *const u32);
type BindFn = unsafe extern "C" fn(u32, u32);
type FramebufferTexture2DFn = unsafe extern "C" fn(u32, u32, u32, u32, i32);
type CheckFramebufferStatusFn = unsafe extern "C" fn(u32) -> u32;
type FlushFn = unsafe extern "C" fn();
type TexImageIoSurfaceFn =
    unsafe extern "C" fn(*mut c_void, u32, u32, i32, i32, u32, u32, *mut c_void, u32) -> i32;

/// The OpenGL and CGL functions the ring needs, from the system framework.
#[derive(Clone, Copy)]
struct Fns {
    gen_textures: GenFn,
    delete_textures: DeleteFn,
    bind_texture: BindFn,
    gen_framebuffers: GenFn,
    delete_framebuffers: DeleteFn,
    bind_framebuffer: BindFn,
    framebuffer_texture_2d: FramebufferTexture2DFn,
    check_framebuffer_status: CheckFramebufferStatusFn,
    flush: FlushFn,
    tex_image_io_surface_2d: TexImageIoSurfaceFn,
}

impl Fns {
    fn load(gl: &GlContext) -> Result<Self> {
        fn get<T: Copy>(gl: &GlContext, name: &CStr) -> Result<T> {
            let address = gl.proc_address(name);
            if address.is_null() {
                return Err(VideoError::Render(format!("OpenGL lacks {name:?}")));
            }
            debug_assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
            // SAFETY: `T` is the function pointer type of the named entry point, and the system
            // OpenGL framework exports it with that C signature.
            Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&address) })
        }
        Ok(Self {
            gen_textures: get(gl, c"glGenTextures")?,
            delete_textures: get(gl, c"glDeleteTextures")?,
            bind_texture: get(gl, c"glBindTexture")?,
            gen_framebuffers: get(gl, c"glGenFramebuffers")?,
            delete_framebuffers: get(gl, c"glDeleteFramebuffers")?,
            bind_framebuffer: get(gl, c"glBindFramebuffer")?,
            framebuffer_texture_2d: get(gl, c"glFramebufferTexture2D")?,
            check_framebuffer_status: get(gl, c"glCheckFramebufferStatus")?,
            flush: get(gl, c"glFlush")?,
            tex_image_io_surface_2d: get(gl, c"CGLTexImageIOSurface2D")?,
        })
    }
}

/// An owned `IOSurfaceRef`.
struct Surface(*mut c_void);

impl Surface {
    /// A BGRA surface of `size` pixels.
    fn new(size: (u32, u32)) -> Result<Self> {
        let width = i32::try_from(size.0).unwrap_or(i32::MAX);
        let height = i32::try_from(size.1).unwrap_or(i32::MAX);
        // SAFETY: the dictionary is created with the CF type callbacks, so it retains the numbers
        // set into it and they can be released at once; it is released after `IOSurfaceCreate`,
        // which copies what it needs. The key statics are constant CFStrings of the framework.
        let surface = unsafe {
            let dict = CFDictionaryCreateMutable(
                std::ptr::null(),
                0,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            );
            if dict.is_null() {
                return Err(VideoError::Render("cannot create a dictionary".into()));
            }
            for (key, value) in [
                (kIOSurfaceWidth, width),
                (kIOSurfaceHeight, height),
                (kIOSurfaceBytesPerElement, 4),
                (kIOSurfacePixelFormat, i32::from_be_bytes(*b"BGRA")),
            ] {
                let number = CFNumberCreate(
                    std::ptr::null(),
                    CF_NUMBER_SINT32,
                    (&raw const value).cast(),
                );
                CFDictionarySetValue(dict, key, number);
                CFRelease(number);
            }
            let surface = IOSurfaceCreate(dict);
            CFRelease(dict);
            surface
        };
        if surface.is_null() {
            return Err(VideoError::Render(format!(
                "cannot create a {}x{} IOSurface",
                size.0, size.1
            )));
        }
        Ok(Self(surface))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a surface this value created and owns; a layer showing it holds its
        // own reference.
        unsafe { CFRelease(self.0) };
    }
}

/// One surface of the ring with the texture and framebuffer around it.
struct Slot {
    surface: Surface,
    texture: u32,
    fbo: u32,
}

/// Renders into the ring and shows each finished picture on the layers. Created on the main
/// thread for the start size (so a failure can fall back to OpenGL), then owned by the render
/// thread. Every GL call needs the primary context current.
pub(super) struct Presenter {
    fns: Fns,
    cgl: *mut c_void,
    layers: Vec<Layer>,
    slots: Vec<Slot>,
    size: (u32, u32),
    next: usize,
}

// SAFETY: the raw pointers are the CGL context, used only while it is current on the thread that
// holds its lock, and IOSurfaces, which may be used from any thread. The layers are `Send`.
unsafe impl Send for Presenter {}

impl Presenter {
    /// Builds the ring at `size` for `layers`; `gl` must be current.
    pub(super) fn new(gl: &GlContext, layers: &HostLayers, size: (u32, u32)) -> Result<Self> {
        let mut this = Self {
            fns: Fns::load(gl)?,
            cgl: gl.cgl_context(),
            layers: layers.layers.iter().map(|l| Layer(l.0.clone())).collect(),
            slots: Vec::new(),
            size: (0, 0),
            next: 0,
        };
        this.rebuild((size.0.max(1), size.1.max(1)))?;
        Ok(this)
    }

    fn rebuild(&mut self, size: (u32, u32)) -> Result<()> {
        self.destroy();
        let width = i32::try_from(size.0).unwrap_or(i32::MAX);
        let height = i32::try_from(size.1).unwrap_or(i32::MAX);
        let fns = self.fns;
        for _ in 0..RING {
            let surface = Surface::new(size)?;
            let mut texture = 0;
            let mut fbo = 0;
            // SAFETY: the primary context is current (the caller's contract) and `self.cgl` is
            // it; `surface` is a live BGRA surface of `size`, which the texture keeps referenced.
            let (error, status) = unsafe {
                (fns.gen_textures)(1, &raw mut texture);
                (fns.bind_texture)(GL_TEXTURE_RECTANGLE, texture);
                let error = (fns.tex_image_io_surface_2d)(
                    self.cgl,
                    GL_TEXTURE_RECTANGLE,
                    GL_RGBA,
                    width,
                    height,
                    GL_BGRA,
                    GL_UNSIGNED_INT_8_8_8_8_REV,
                    surface.0,
                    0,
                );
                (fns.bind_texture)(GL_TEXTURE_RECTANGLE, 0);
                (fns.gen_framebuffers)(1, &raw mut fbo);
                (fns.bind_framebuffer)(GL_FRAMEBUFFER, fbo);
                (fns.framebuffer_texture_2d)(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_RECTANGLE,
                    texture,
                    0,
                );
                let status = (fns.check_framebuffer_status)(GL_FRAMEBUFFER);
                (fns.bind_framebuffer)(GL_FRAMEBUFFER, 0);
                (error, status)
            };
            // Pushed first, so that `destroy` frees it on the error paths too.
            self.slots.push(Slot {
                surface,
                texture,
                fbo,
            });
            if error != 0 {
                self.destroy();
                return Err(VideoError::Render(format!(
                    "CGLTexImageIOSurface2D failed (error {error})"
                )));
            }
            if status != GL_FRAMEBUFFER_COMPLETE {
                self.destroy();
                return Err(VideoError::Render(format!(
                    "video surface framebuffer incomplete (status {status:#x})"
                )));
            }
        }
        self.size = size;
        self.next = 0;
        Ok(())
    }

    /// The framebuffer to render the next picture of `size` into; a new size rebuilds the ring.
    pub(super) fn target(&mut self, size: (u32, u32)) -> Result<u32> {
        let size = (size.0.max(1), size.1.max(1));
        if size != self.size || self.slots.is_empty() {
            self.rebuild(size)?;
        }
        Ok(self.slots[self.next].fbo)
    }

    /// Shows the picture just rendered into [`Self::target`] on every layer.
    pub(super) fn present(&mut self) {
        let Some(slot) = self.slots.get(self.next) else {
            return;
        };
        self.next = (self.next + 1) % self.slots.len();
        let Some(transaction) = AnyClass::get(c"CATransaction") else {
            return;
        };
        // SAFETY: `glFlush` with the primary context current sends the picture to the GPU before
        // Core Animation reads the surface. `+[CATransaction begin]`, `setDisableActions:` and
        // `commit` and `-[CALayer setContents:]` exist with these signatures; an `IOSurfaceRef`
        // is a valid `contents` object, retained by the layer.
        unsafe {
            (self.fns.flush)();
            let _: () = msg_send![transaction, begin];
            let _: () = msg_send![transaction, setDisableActions: true];
            for layer in &self.layers {
                let _: () = msg_send![&*layer.0, setContents: slot.surface.0.cast::<AnyObject>()];
            }
            let _: () = msg_send![transaction, commit];
        }
    }

    fn destroy(&mut self) {
        for slot in self.slots.drain(..) {
            // SAFETY: the primary context, which made them, is current (the callers' contract).
            unsafe {
                (self.fns.delete_framebuffers)(1, &raw const slot.fbo);
                (self.fns.delete_textures)(1, &raw const slot.texture);
            }
        }
    }

    /// Frees the GL objects; call with the primary context current.
    pub(super) fn release(mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_window_shows_the_whole_picture() {
        assert_eq!(
            contents_rects((1920, 1080), &[(1920, 1080)], None),
            vec![[0.0, 0.0, 1.0, 1.0]]
        );
        assert_eq!(
            contents_rects((1920, 1080), &[], None),
            vec![[0.0, 0.0, 1.0, 1.0]]
        );
    }

    #[test]
    fn clone_displays_show_their_cover_crop() {
        // A 16:10 display of a 16:9 picture loses a little of both sides.
        let [x, y, w, h] = cover_rect((1920, 1080), (1920, 1200));
        assert!((x - 96.0 / 1920.0).abs() < 1e-9 && y == 0.0);
        assert!((w - 1728.0 / 1920.0).abs() < 1e-9 && (h - 1.0).abs() < 1e-9);
        let rects = contents_rects((1920, 1080), &[(1920, 1080), (1920, 1200)], None);
        assert_eq!(rects[0], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(rects[1], [x, y, w, h]);
    }

    #[test]
    fn span_slices_count_from_the_bottom() {
        assert_eq!(slice_rect([0.5, 0.0, 0.5, 1.0]), [0.5, 0.0, 0.5, 1.0]);
        // The top quarter of the picture is the last quarter of the unit square.
        assert_eq!(slice_rect([0.0, 0.0, 1.0, 0.25]), [0.0, 0.75, 1.0, 0.25]);
        // Out of range values are clamped to the picture.
        assert_eq!(slice_rect([0.75, 0.0, 0.5, 2.0]), [0.75, 0.0, 0.25, 1.0]);
        let rects = contents_rects(
            (3840, 1080),
            &[(1920, 1080), (1920, 1080)],
            Some(&[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 1.0]]),
        );
        assert_eq!(rects, vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 1.0]]);
    }
}
