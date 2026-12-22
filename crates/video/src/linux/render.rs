//! The libmpv render-API thread of a Linux video player.
//!
//! One thread per player owns the EGL context (design V2): it waits on a condvar that mpv's update
//! callback signals, calls `mpv_render_context_update` / `mpv_render_context_render` into the
//! default framebuffer, then `eglSwapBuffers`. All EGL and render-context calls happen on that
//! thread; the update callback only sets a flag and notifies. Shutdown order: stop flag, wake,
//! join, then the caller destroys the mpv core (after the render context was freed here).

use std::ffi::{CStr, c_char, c_void};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use super::egl::EglWindow;
use crate::error::{Result, VideoError};
use crate::mpv_ffi::{
    MPV_RENDER_UPDATE_FRAME, MpvLibrary, MpvRenderParam, RawMpvHandle, render_param,
};
use crate::render_api::{RenderContext, RenderShared, RenderSignal, START_TIMEOUT, stop_and_join};

/// `mpv_opengl_init_params::get_proc_address`: resolves GL symbols through EGL.
unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `ctx` is the `EglWindow` the render context was created with; it outlives the
    // render context. `name` is a NUL-terminated string from mpv.
    let (egl, name) = unsafe { (&*(ctx as *const EglWindow), CStr::from_ptr(name)) };
    name.to_str()
        .map_or(std::ptr::null_mut(), |name| egl.proc_address(name))
}

/// Raw pointers handed to the render thread; all of them outlive it (see [`RenderThread::start`]).
struct ThreadInput {
    lib: Arc<MpvLibrary>,
    mpv: usize,
    wl_display: usize,
    wl_surface: usize,
    width: u32,
    height: u32,
}

/// Handle to a running render thread.
pub(crate) struct RenderThread {
    shared: Arc<RenderShared>,
    worker: Option<JoinHandle<()>>,
}

impl RenderThread {
    /// Starts the thread and waits until EGL and the mpv render context are up.
    ///
    /// # Safety
    ///
    /// `mpv` must be an initialized `mpv_handle*` that stays alive until the returned value has
    /// been dropped (dropping joins the thread, so it never outlives that drop); `wl_display` /
    /// `wl_surface` must be valid pointers of one Wayland connection that stay valid until then.
    pub(crate) unsafe fn start(
        lib: &Arc<MpvLibrary>,
        mpv: *mut RawMpvHandle,
        wl_display: *mut c_void,
        wl_surface: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let shared = Arc::new(RenderShared {
            signal: Mutex::new(RenderSignal::default()),
            wake: Condvar::new(),
        });
        let input = ThreadInput {
            lib: Arc::clone(lib),
            mpv: mpv as usize,
            wl_display: wl_display as usize,
            wl_surface: wl_surface as usize,
            width,
            height,
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("frame-video-render".to_owned())
            .spawn(move || render_main(input, thread_shared, ready_tx))
            .map_err(|err| VideoError::Render(format!("cannot spawn the render thread: {err}")))?;
        // From here on, dropping `this` (also on the error paths below) stops and joins the thread
        // before the caller can destroy the mpv core or the window.
        let this = Self {
            shared,
            worker: Some(worker),
        };
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(this),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(VideoError::Render(
                "the render thread did not start in time".into(),
            )),
        }
    }

    /// Asks the thread to resize the native window to `width` x `height` pixels.
    pub(crate) fn resize(&self, width: u32, height: u32) {
        self.shared
            .post(|signal| signal.resize = Some((width, height)));
    }

    /// Stops the thread and waits for it to finish (render context freed, EGL torn down).
    /// Idempotent.
    fn stop_and_join(&mut self) {
        if let Some(worker) = self.worker.take() {
            stop_and_join(&self.shared, worker);
        }
    }
}

impl Drop for RenderThread {
    /// Stops and joins the render thread (see [`Self::stop_and_join`]).
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// Body of the render thread.
fn render_main(input: ThreadInput, shared: Arc<RenderShared>, ready: mpsc::Sender<Result<()>>) {
    let wl_display = input.wl_display as *mut c_void;
    // SAFETY: `RenderThread::start` documents that the display and surface pointers stay valid
    // until the thread has finished.
    let egl = match unsafe {
        EglWindow::create(
            wl_display,
            input.wl_surface as *mut c_void,
            input.width,
            input.height,
        )
    } {
        Ok(egl) => Box::new(egl),
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if let Err(err) = egl.make_current() {
        let _ = ready.send(Err(err));
        return;
    }
    // SAFETY: `mpv` is initialized and outlives the thread (start's contract); `egl` is current
    // and boxed (stable address), and is declared before `context`, so it drops after it.
    let context = match unsafe {
        RenderContext::create(
            &input.lib,
            input.mpv as *mut RawMpvHandle,
            get_proc_address,
            std::ptr::from_ref::<EglWindow>(&egl).cast_mut().cast(),
            Some(MpvRenderParam {
                kind: render_param::WL_DISPLAY,
                data: wl_display,
            }),
        )
    } {
        Ok(context) => context,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    context.set_update_callback(&shared);
    let _ = ready.send(Ok(()));

    let mut size = (input.width.max(1), input.height.max(1));
    loop {
        let wake = shared.wait();
        if wake.stop {
            break;
        }
        let resized = wake.resize.is_some();
        if let Some(new_size) = wake.resize {
            size = (new_size.0.max(1), new_size.1.max(1));
            egl.resize(size.0, size.1);
        }
        let flags = context.update();
        if (resized || flags & MPV_RENDER_UPDATE_FRAME != 0)
            && let Err(err) = context.render(size.0, size.1).and_then(|()| egl.swap())
        {
            tracing::error!(error = %err, "video rendering failed; stopping the render thread");
            break;
        }
    }
    // `context` drops first (callback cleared, render context freed with GL current), then `egl`.
    drop(context);
    drop(egl);
}
