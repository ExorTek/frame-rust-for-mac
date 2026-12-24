//! One decoded picture shown on several displays (#85).
//!
//! mpv renders into a texture of the primary OpenGL context. Every window has its own context,
//! created to share objects with the primary one, and copies that texture into its default
//! framebuffer with `glBlitFramebuffer`. Framebuffer objects are not shared between contexts, so
//! each context gets its own one around the shared texture.

use std::ffi::{CStr, c_void};

use super::gl::GlContext;
use crate::error::{Result, VideoError};

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_LINEAR: i32 = 0x2601;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: i32 = 0x8058;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_READ_FRAMEBUFFER: u32 = 0x8CA8;
const GL_DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_LINEAR_FILTER: u32 = 0x2601;

type GenFn = unsafe extern "C" fn(i32, *mut u32);
type DeleteFn = unsafe extern "C" fn(i32, *const u32);
type BindFn = unsafe extern "C" fn(u32, u32);
type TexImage2DFn = unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
type TexParameteriFn = unsafe extern "C" fn(u32, u32, i32);
type FramebufferTexture2DFn = unsafe extern "C" fn(u32, u32, u32, u32, i32);
type CheckFramebufferStatusFn = unsafe extern "C" fn(u32) -> u32;
type BlitFramebufferFn = unsafe extern "C" fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32);
type FlushFn = unsafe extern "C" fn();

/// The OpenGL 3.2 core functions the copy needs, from the system framework.
#[derive(Clone, Copy)]
struct GlFns {
    gen_textures: GenFn,
    delete_textures: DeleteFn,
    bind_texture: BindFn,
    tex_image_2d: TexImage2DFn,
    tex_parameteri: TexParameteriFn,
    gen_framebuffers: GenFn,
    delete_framebuffers: DeleteFn,
    bind_framebuffer: BindFn,
    framebuffer_texture_2d: FramebufferTexture2DFn,
    check_framebuffer_status: CheckFramebufferStatusFn,
    blit_framebuffer: BlitFramebufferFn,
    flush: FlushFn,
}

impl GlFns {
    fn load(gl: &GlContext) -> Result<Self> {
        fn get<T: Copy>(gl: &GlContext, name: &CStr) -> Result<T> {
            let address = gl.proc_address(name);
            if address.is_null() {
                return Err(VideoError::Render(format!("OpenGL lacks {name:?}")));
            }
            debug_assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
            // SAFETY: `T` is the function pointer type of the named OpenGL 3.2 entry point, and
            // the system framework exports it with that C signature.
            Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&address) })
        }
        Ok(Self {
            gen_textures: get(gl, c"glGenTextures")?,
            delete_textures: get(gl, c"glDeleteTextures")?,
            bind_texture: get(gl, c"glBindTexture")?,
            tex_image_2d: get(gl, c"glTexImage2D")?,
            tex_parameteri: get(gl, c"glTexParameteri")?,
            gen_framebuffers: get(gl, c"glGenFramebuffers")?,
            delete_framebuffers: get(gl, c"glDeleteFramebuffers")?,
            bind_framebuffer: get(gl, c"glBindFramebuffer")?,
            framebuffer_texture_2d: get(gl, c"glFramebufferTexture2D")?,
            check_framebuffer_status: get(gl, c"glCheckFramebufferStatus")?,
            blit_framebuffer: get(gl, c"glBlitFramebuffer")?,
            flush: get(gl, c"glFlush")?,
        })
    }
}

/// The part of a `texture`-sized picture that fills a `target`-sized display without stretching:
/// the centred crop of the target's shape, as `(x0, y0, x1, y1)`.
pub(super) fn cover_source(texture: (u32, u32), target: (u32, u32)) -> (i32, i32, i32, i32) {
    let (tw, th) = (u64::from(texture.0.max(1)), u64::from(texture.1.max(1)));
    let (dw, dh) = (u64::from(target.0.max(1)), u64::from(target.1.max(1)));
    // Compare tw/th with dw/dh without floats.
    let (w, h) = if tw * dh > dw * th {
        // The picture is wider: crop the sides.
        ((th * dw / dh).max(1), th)
    } else {
        (tw, (tw * dh / dw).max(1))
    };
    let x0 = (tw - w) / 2;
    let y0 = (th - h) / 2;
    (x0 as i32, y0 as i32, (x0 + w) as i32, (y0 + h) as i32)
}

/// The part of a `texture`-sized picture that `slice` names (`[x, y, width, height]` in `0..1`,
/// top-left origin), as `(x0, y0, x1, y1)` in OpenGL's bottom-up texture rows.
pub(super) fn slice_source(texture: (u32, u32), slice: [f32; 4]) -> (i32, i32, i32, i32) {
    let (tw, th) = (texture.0.max(1) as f32, texture.1.max(1) as f32);
    let [x, y, w, h] = slice.map(|v| v.clamp(0.0, 1.0));
    let x0 = (x * tw).round() as i32;
    let x1 = ((x + w).min(1.0) * tw).round() as i32;
    let y0 = ((1.0 - (y + h).min(1.0)) * th).round() as i32;
    let y1 = ((1.0 - y) * th).round() as i32;
    (x0, y0, x1, y1)
}

/// A framebuffer object of one context around the shared texture.
struct Output {
    fbo: u32,
    size: (u32, u32),
    /// Span mode: the part of the picture this output shows.
    slice: Option<[f32; 4]>,
}

/// The shared picture and one framebuffer per output context. Created and dropped on the render
/// thread; `contexts[0]` is the primary context mpv renders with.
pub(super) struct SharedFrame {
    fns: GlFns,
    texture: u32,
    size: (u32, u32),
    outputs: Vec<Output>,
}

impl SharedFrame {
    /// Creates the texture in `contexts[0]` and a framebuffer around it in every context.
    /// `sizes[i]` is the pixel size of the window of `contexts[i]`, and `slices[i]` the part of
    /// the picture it shows in span mode. Leaves `contexts[0]` current.
    pub(super) fn new(
        contexts: &[GlContext],
        size: (u32, u32),
        sizes: &[(u32, u32)],
        slices: Option<&[[f32; 4]]>,
    ) -> Result<Self> {
        let primary = contexts
            .first()
            .ok_or_else(|| VideoError::Render("no output context".into()))?;
        primary.make_current();
        let fns = GlFns::load(primary)?;
        let size = (size.0.max(1), size.1.max(1));
        let mut texture = 0;
        // SAFETY: the primary context is current; the calls only create and size a texture.
        unsafe {
            (fns.gen_textures)(1, &raw mut texture);
            (fns.bind_texture)(GL_TEXTURE_2D, texture);
            (fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            (fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            (fns.tex_image_2d)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                size.0 as i32,
                size.1 as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            (fns.bind_texture)(GL_TEXTURE_2D, 0);
            // Other contexts see the texture only after it reached the GPU.
            (fns.flush)();
        }
        let mut this = Self {
            fns,
            texture,
            size,
            outputs: Vec::new(),
        };
        for (index, (context, &out_size)) in contexts.iter().zip(sizes).enumerate() {
            context.make_current();
            let fbo = this.framebuffer()?;
            this.outputs.push(Output {
                fbo,
                size: out_size,
                slice: slices.and_then(|s| s.get(index).copied()),
            });
        }
        primary.make_current();
        Ok(this)
    }

    /// A framebuffer of the current context with the shared texture as its color.
    fn framebuffer(&self) -> Result<u32> {
        let fns = self.fns;
        let mut fbo = 0;
        // SAFETY: a context sharing objects with the primary one is current; `self.texture`
        // names a live texture of that share group.
        let status = unsafe {
            (fns.gen_framebuffers)(1, &raw mut fbo);
            (fns.bind_framebuffer)(GL_FRAMEBUFFER, fbo);
            (fns.framebuffer_texture_2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                self.texture,
                0,
            );
            let status = (fns.check_framebuffer_status)(GL_FRAMEBUFFER);
            (fns.bind_framebuffer)(GL_FRAMEBUFFER, 0);
            status
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            // SAFETY: `fbo` was created above in the current context.
            unsafe { (fns.delete_framebuffers)(1, &raw const fbo) };
            return Err(VideoError::Render(format!(
                "shared video framebuffer incomplete (status {status:#x})"
            )));
        }
        Ok(fbo)
    }

    /// The framebuffer mpv renders into, in the primary context, and its size.
    pub(super) fn target(&self) -> (u32, (u32, u32)) {
        (self.outputs.first().map_or(0, |o| o.fbo), self.size)
    }

    /// Makes mpv's frame visible to the other contexts. Call with the primary context current.
    pub(super) fn finish_render(&self) {
        // SAFETY: plain flush of the current context.
        unsafe { (self.fns.flush)() };
    }

    /// Copies the picture into the default framebuffer of `contexts[index]`, which must be
    /// current.
    pub(super) fn present(&self, index: usize) {
        let Some(output) = self.outputs.get(index) else {
            return;
        };
        let (x0, y0, x1, y1) = output.slice.map_or_else(
            || cover_source(self.size, output.size),
            |slice| slice_source(self.size, slice),
        );
        let fns = self.fns;
        // SAFETY: the output's context is current and `output.fbo` belongs to it.
        unsafe {
            (fns.bind_framebuffer)(GL_READ_FRAMEBUFFER, output.fbo);
            (fns.bind_framebuffer)(GL_DRAW_FRAMEBUFFER, 0);
            (fns.blit_framebuffer)(
                x0,
                y0,
                x1,
                y1,
                0,
                0,
                output.size.0 as i32,
                output.size.1 as i32,
                GL_COLOR_BUFFER_BIT,
                GL_LINEAR_FILTER,
            );
            (fns.bind_framebuffer)(GL_READ_FRAMEBUFFER, 0);
        }
    }

    /// Deletes every framebuffer in its own context and the texture; leaves `contexts[0]`
    /// current.
    pub(super) fn destroy(self, contexts: &[GlContext]) {
        let fns = self.fns;
        for (context, output) in contexts.iter().zip(&self.outputs) {
            context.make_current();
            // SAFETY: `output.fbo` was created in this context.
            unsafe { (fns.delete_framebuffers)(1, &raw const output.fbo) };
        }
        if let Some(primary) = contexts.first() {
            primary.make_current();
            // SAFETY: the texture was created in the primary context.
            unsafe { (fns.delete_textures)(1, &raw const self.texture) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cover_source, slice_source};

    #[test]
    fn a_span_slice_is_counted_from_the_bottom_rows() {
        // The right half of a 3840x1080 picture.
        assert_eq!(
            slice_source((3840, 1080), [0.5, 0.0, 0.5, 1.0]),
            (1920, 0, 3840, 1080)
        );
        // The top quarter: OpenGL rows count from the bottom.
        assert_eq!(
            slice_source((1000, 1000), [0.0, 0.0, 1.0, 0.25]),
            (0, 750, 1000, 1000)
        );
    }

    #[test]
    fn a_display_of_the_same_shape_shows_the_whole_picture() {
        assert_eq!(cover_source((3840, 2160), (1920, 1080)), (0, 0, 3840, 2160));
        assert_eq!(cover_source((1920, 1080), (1920, 1080)), (0, 0, 1920, 1080));
    }

    #[test]
    fn another_shape_is_filled_from_the_centre() {
        // A 16:10 display of a 16:9 picture loses a little of both sides.
        assert_eq!(
            cover_source((1920, 1080), (1920, 1200)),
            (96, 0, 1824, 1080)
        );
        // A wider display loses a little of the top and the bottom.
        assert_eq!(
            cover_source((1920, 1200), (1920, 1080)),
            (0, 60, 1920, 1140)
        );
        // 1366x768 is about 16:9: within a pixel or two of the whole picture.
        let (x0, y0, x1, y1) = cover_source((2560, 1440), (1366, 768));
        assert!(x0 <= 1 && y0 <= 2 && x1 >= 2559 && y1 >= 1438);
    }
}
