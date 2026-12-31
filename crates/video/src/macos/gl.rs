//! RAII `NSOpenGLContext` bound to a wallpaper window's view.
//!
//! OpenGL is deprecated on macOS but is the only GPU path the libmpv render API offers there.
#![allow(deprecated)]

use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;

use libloading::Library;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, msg_send};
use objc2_app_kit::{
    NSOpenGLContext, NSOpenGLPFAAccelerated, NSOpenGLPFAAllowOfflineRenderers,
    NSOpenGLPFAColorSize, NSOpenGLPFADoubleBuffer, NSOpenGLPFAOpenGLProfile, NSOpenGLPixelFormat,
    NSOpenGLProfileVersion3_2Core, NSView,
};

use crate::error::{Result, VideoError};

const OPENGL_FRAMEWORK: &str = "/System/Library/Frameworks/OpenGL.framework/OpenGL";

/// An OpenGL 3.2 core context drawing into one `NSView`.
///
/// The render thread makes it current, renders and flushes; the main thread creates, updates and
/// detaches it. Callers serialize those through a mutex.
pub(super) struct GlContext {
    context: Retained<NSOpenGLContext>,
    /// The system OpenGL framework, for symbol lookup.
    library: Library,
}

// SAFETY: `NSOpenGLContext` may be used from any thread as long as only one uses it at a time;
// `GlContext` is only shared behind a `Mutex`, and the main-thread-only calls take a
// `MainThreadMarker`.
unsafe impl Send for GlContext {}

impl GlContext {
    /// Creates a context and binds it to `view`, which must outlive the returned value: the
    /// context does not retain it. Without a view the context is offscreen (it renders into
    /// framebuffer objects, `present.rs`). With `share`, textures are shared with that context.
    pub(super) fn new(
        mtm: MainThreadMarker,
        view: Option<&NSView>,
        share: Option<&GlContext>,
    ) -> Result<Self> {
        let mut attributes = [
            NSOpenGLPFAOpenGLProfile,
            NSOpenGLProfileVersion3_2Core,
            NSOpenGLPFAAccelerated,
            NSOpenGLPFADoubleBuffer,
            // Lets an integrated or secondary GPU drive the context on multi-GPU Macs.
            NSOpenGLPFAAllowOfflineRenderers,
            NSOpenGLPFAColorSize,
            24,
            0,
        ];
        // SAFETY: `attributes` is a zero-terminated list that outlives the initializer.
        let format = unsafe {
            NSOpenGLPixelFormat::initWithAttributes(
                NSOpenGLPixelFormat::alloc(),
                NonNull::from(&mut attributes).cast(),
            )
        }
        .ok_or_else(|| VideoError::Render("no suitable OpenGL pixel format".into()))?;
        let context = NSOpenGLContext::initWithFormat_shareContext(
            NSOpenGLContext::alloc(),
            &format,
            share.map(|s| &*s.context),
        )
        .ok_or_else(|| VideoError::Render("cannot create an OpenGL context".into()))?;
        // SAFETY: path of a system framework whose initializers are safe to run.
        let library = unsafe { Library::new(OPENGL_FRAMEWORK) }
            .map_err(|err| VideoError::Render(format!("cannot open OpenGL: {err}")))?;
        let this = Self { context, library };
        if let Some(view) = view {
            this.attach_view(mtm, view);
        }
        Ok(this)
    }

    /// Binds the context to `view`, which must outlive the context.
    pub(super) fn attach_view(&self, mtm: MainThreadMarker, view: &NSView) {
        // SAFETY: both selectors exist with these signatures on every supported macOS; `mtm`
        // proves this is the main thread. `setView:` is sent directly because its binding needs
        // the `objc2-open-gl` crate.
        unsafe {
            // Full resolution on Retina displays.
            let _: () = msg_send![view, setWantsBestResolutionOpenGLSurface: true];
            let _: () = msg_send![&*self.context, setView: view];
        }
        self.context.update(mtm);
    }

    /// The context's `CGLContextObj`.
    pub(super) fn cgl_context(&self) -> *mut c_void {
        // SAFETY: `-[NSOpenGLContext CGLContextObj]` takes no arguments and returns the context's
        // CGL object, valid for as long as the context.
        unsafe { msg_send![&*self.context, CGLContextObj] }
    }

    pub(super) fn make_current(&self) {
        self.context.makeCurrentContext();
    }

    /// Releases the context from the calling thread.
    pub(super) fn clear_current() {
        NSOpenGLContext::clearCurrentContext();
    }

    pub(super) fn flush(&self) {
        self.context.flushBuffer();
    }

    /// Draws at the view's Retina pixels (`true`) or at its points, and picks up the new size.
    pub(super) fn set_best_resolution(&self, mtm: MainThreadMarker, best: bool) {
        // SAFETY: `view` and `setWantsBestResolutionOpenGLSurface:` exist with these signatures on
        // every supported macOS; `mtm` proves this is the main thread. The view outlives the
        // context (`GlContext::new`'s caller keeps it alive).
        unsafe {
            let view: *mut AnyObject = msg_send![&*self.context, view];
            if let Some(view) = view.as_ref() {
                let _: () = msg_send![view, setWantsBestResolutionOpenGLSurface: best];
            }
        }
        self.context.update(mtm);
    }

    /// Picks up a new view size.
    pub(super) fn update(&self, mtm: MainThreadMarker) {
        self.context.update(mtm);
    }

    pub(super) fn proc_address(&self, name: &CStr) -> *mut c_void {
        // mpv's pass timers would end a Metal command buffer at every draw (`timer_query`).
        if let Some(stub) = super::timer_query::stub(name) {
            return stub;
        }
        // SAFETY: the symbol is only used as an opaque address and handed to mpv.
        unsafe {
            self.library
                .get::<*mut c_void>(name.to_bytes_with_nul())
                .map_or(std::ptr::null_mut(), |symbol| *symbol)
        }
    }
}

impl Drop for GlContext {
    fn drop(&mut self) {
        // The context does not retain its view: detach before the window can go away.
        // SAFETY: `clearDrawable` takes no arguments and returns nothing. The last owner is the
        // `RenderThread`, which drops on the main thread after joining the render thread.
        unsafe {
            let _: () = msg_send![&*self.context, clearDrawable];
        }
    }
}

/// `mpv_opengl_init_params::get_proc_address`; `ctx` is the [`GlContext`].
pub(super) unsafe extern "C" fn get_proc_address(
    ctx: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    // SAFETY: `ctx` is the `GlContext` the render context was created with, which outlives it, and
    // `name` is a NUL-terminated string from mpv. mpv calls this only while the render context is
    // being created or used, on the thread holding the context's lock.
    let (gl, name) = unsafe { (&*(ctx as *const GlContext), CStr::from_ptr(name)) };
    gl.proc_address(name)
}
