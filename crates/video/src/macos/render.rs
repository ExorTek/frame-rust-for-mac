//! The libmpv render-API thread of a macOS video player.
//!
//! One thread per player renders into the context's default framebuffer. The `NSOpenGLContext`
//! sits behind a mutex that the thread holds while it draws and the main thread holds while it
//! resizes or detaches the view.

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use objc2::MainThreadMarker;

use super::gl::{GlContext, get_proc_address};
use crate::error::{Result, VideoError};
use crate::mpv_ffi::{MPV_RENDER_UPDATE_FRAME, MpvLibrary, RawMpvHandle};
use crate::render_api::{RenderContext, RenderShared, RenderSignal, START_TIMEOUT, stop_and_join};

fn lock(gl: &Mutex<GlContext>) -> MutexGuard<'_, GlContext> {
    gl.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handle to a running render thread. Created, resized and dropped on the main thread.
pub(crate) struct RenderThread {
    shared: Arc<RenderShared>,
    gl: Arc<Mutex<GlContext>>,
    worker: Option<JoinHandle<()>>,
}

impl RenderThread {
    /// Starts the thread and waits until the mpv render context is up.
    ///
    /// # Safety
    ///
    /// `mpv` must be an initialized `mpv_handle*` that stays alive until the returned value has
    /// been dropped, and the view `gl` draws into must stay alive until then.
    pub(super) unsafe fn start(
        lib: &Arc<MpvLibrary>,
        mpv: *mut RawMpvHandle,
        gl: GlContext,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<Self> {
        let shared = Arc::new(RenderShared {
            signal: Mutex::new(RenderSignal::default()),
            wake: Condvar::new(),
        });
        let gl = Arc::new(Mutex::new(gl));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (thread_lib, thread_shared, thread_gl) =
            (Arc::clone(lib), Arc::clone(&shared), Arc::clone(&gl));
        let mpv = mpv as usize;
        let size = (width.max(1), height.max(1));
        let worker = std::thread::Builder::new()
            .name("frame-video-render".to_owned())
            .spawn(move || {
                render_main(
                    &thread_lib,
                    mpv,
                    &thread_gl,
                    &thread_shared,
                    size,
                    flip_y,
                    &ready_tx,
                );
            })
            .map_err(|err| VideoError::Render(format!("cannot spawn the render thread: {err}")))?;
        // From here on, dropping `this` (also on the error paths below) stops and joins the thread
        // before the caller can destroy the mpv core or the window.
        let this = Self {
            shared,
            gl,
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

    /// Picks up the view's new size. Call on the main thread.
    pub(crate) fn resize(&self, width: u32, height: u32) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("ignoring a video resize off the main thread");
            return;
        };
        lock(&self.gl).update(mtm);
        self.shared
            .post(|signal| signal.resize = Some((width, height)));
    }
}

impl Drop for RenderThread {
    /// Stops and joins the render thread, which frees the mpv render context.
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            stop_and_join(&self.shared, worker);
        }
    }
}

/// Body of the render thread.
fn render_main(
    lib: &MpvLibrary,
    mpv: usize,
    gl: &Mutex<GlContext>,
    shared: &Arc<RenderShared>,
    mut size: (u32, u32),
    flip_y: bool,
    ready: &mpsc::Sender<Result<()>>,
) {
    let created = {
        let guard = lock(gl);
        guard.make_current();
        // SAFETY: `mpv` is initialized and outlives the thread (start's contract). The GL context
        // is current and lives in the `Arc`, at a stable address, until after `context` is dropped.
        unsafe {
            RenderContext::create(
                lib,
                mpv as *mut RawMpvHandle,
                get_proc_address,
                std::ptr::from_ref::<GlContext>(&guard).cast_mut().cast(),
                None,
            )
        }
    };
    let mut context = match created {
        Ok(context) => context,
        Err(err) => {
            GlContext::clear_current();
            let _ = ready.send(Err(err));
            return;
        }
    };
    context.set_flip_y(flip_y);
    context.set_update_callback(shared);
    let _ = ready.send(Ok(()));

    loop {
        let wake = shared.wait();
        if wake.stop {
            break;
        }
        let resized = wake.resize.is_some();
        if let Some(new_size) = wake.resize {
            size = (new_size.0.max(1), new_size.1.max(1));
        }
        let guard = lock(gl);
        guard.make_current();
        let flags = context.update();
        if resized || flags & MPV_RENDER_UPDATE_FRAME != 0 {
            if let Err(err) = context.render(size.0, size.1) {
                tracing::error!(error = %err, "video rendering failed; stopping the render thread");
                break;
            }
            guard.flush();
        }
    }
    // Free the render context with the GL context current.
    let guard = lock(gl);
    guard.make_current();
    drop(context);
    GlContext::clear_current();
}
