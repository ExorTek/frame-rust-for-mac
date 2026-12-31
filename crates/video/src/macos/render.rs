//! The libmpv render-API thread of a macOS video player.
//!
//! One thread per player renders, normally with an offscreen context into a ring of IOSurfaces
//! that the windows' layers show (`present.rs`, ADR 0017), on one display or several (#85). When
//! that cannot be set up it renders into the context's default framebuffer, and a player shown on
//! several displays has one context per window: mpv renders once into a shared texture, which
//! each window then copies (`blit.rs`). The `NSOpenGLContext`s sit behind a mutex that the thread
//! holds while it draws and the main thread holds while it resizes or detaches the view
//! ([`TurnLock`]).

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use objc2::MainThreadMarker;

use super::blit::SharedFrame;
use super::gl::{GlContext, get_proc_address};
use super::present::Presenter;
use crate::error::{Result, VideoError};
use crate::mpv_ffi::{MPV_RENDER_UPDATE_FRAME, MpvLibrary, RawMpvHandle};
use crate::render_api::{RenderContext, RenderShared, RenderSignal, START_TIMEOUT, stop_and_join};

/// The window contexts; the first is the one mpv renders with.
type Contexts = Vec<GlContext>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A mutex that the render thread holds for nearly the whole of every frame, with a turnstile
/// that gives it to the main thread within a frame.
///
/// mpv draws a frame only when it is due (`MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME`), so the
/// render thread holds the contexts for almost all of the frame period and takes them again a
/// fraction of a millisecond after letting go. A plain [`Mutex`] is not fair: the main thread,
/// switching the video to points, waited up to 0.9 s for it on an idle machine, and ADR 0017's
/// profiled runs drew at Retina pixels for 10 to 25 s.
struct TurnLock<T> {
    value: Mutex<T>,
    /// Held by the main thread while it waits for `value`, so that the render thread stops in
    /// front of it after its frame.
    turn: Mutex<()>,
}

impl<T> TurnLock<T> {
    const fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
            turn: Mutex::new(()),
        }
    }

    /// For the main thread: waits at most for the frame being drawn.
    fn lock_first(&self) -> MutexGuard<'_, T> {
        let _turn = lock(&self.turn);
        lock(&self.value)
    }

    /// For the render thread: lets a waiting main thread go first.
    fn lock_after_others(&self) -> MutexGuard<'_, T> {
        drop(lock(&self.turn));
        lock(&self.value)
    }
}

/// Where the render thread draws.
pub(super) enum Target {
    /// Into the IOSurface ring of `presenter`, at `size`; with `follows_window` the size follows
    /// the posted window size, else it is the fixed shared picture.
    Layers {
        size: (u32, u32),
        follows_window: bool,
        presenter: Presenter,
    },
    /// Into the default framebuffer of the only context, at the posted window size.
    Window { size: (u32, u32) },
    /// Once into a texture of `size`, then into every context's window of `sizes[i]`.
    Shared {
        size: (u32, u32),
        sizes: Vec<(u32, u32)>,
        /// Span mode: the part of the texture each window shows (see `attach_shared`).
        slices: Option<Vec<[f32; 4]>>,
    },
}

/// Handle to a running render thread. Created, resized and dropped on the main thread.
pub(crate) struct RenderThread {
    shared: Arc<RenderShared>,
    gl: Arc<TurnLock<Contexts>>,
    worker: Option<JoinHandle<()>>,
}

impl RenderThread {
    /// Starts the thread and waits until the mpv render context is up.
    ///
    /// # Safety
    ///
    /// `mpv` must be an initialized `mpv_handle*` that stays alive until the returned value has
    /// been dropped, and the views `gl` draws into must stay alive until then. `gl` holds one
    /// context for [`Target::Window`] and one per window for [`Target::Shared`].
    pub(super) unsafe fn start(
        lib: &Arc<MpvLibrary>,
        mpv: *mut RawMpvHandle,
        gl: Contexts,
        target: Target,
        flip_y: bool,
    ) -> Result<Self> {
        if gl.is_empty() {
            return Err(VideoError::Render(
                "no OpenGL context to render with".into(),
            ));
        }
        let shared = Arc::new(RenderShared {
            signal: Mutex::new(RenderSignal::default()),
            wake: Condvar::new(),
        });
        let gl = Arc::new(TurnLock::new(gl));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (thread_lib, thread_shared, thread_gl) =
            (Arc::clone(lib), Arc::clone(&shared), Arc::clone(&gl));
        let mpv = mpv as usize;
        let worker = std::thread::Builder::new()
            .name("frame-video-render".to_owned())
            .spawn(move || {
                render_main(
                    &thread_lib,
                    mpv,
                    &thread_gl,
                    &thread_shared,
                    target,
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

    /// Draws at the views' Retina pixels or at their points, at `size` in that unit. Call on the
    /// main thread.
    pub(crate) fn set_best_resolution(&self, best: bool, size: (u32, u32)) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("ignoring a video resolution change off the main thread");
            return;
        };
        for context in self.gl.lock_first().iter() {
            context.set_best_resolution(mtm, best);
        }
        self.shared.post(|signal| signal.resize = Some(size));
    }

    /// Picks up the view's new size. Call on the main thread.
    pub(crate) fn resize(&self, width: u32, height: u32) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("ignoring a video resize off the main thread");
            return;
        };
        for context in self.gl.lock_first().iter() {
            context.update(mtm);
        }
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
    gl: &TurnLock<Contexts>,
    shared: &Arc<RenderShared>,
    target: Target,
    flip_y: bool,
    ready: &mpsc::Sender<Result<()>>,
) {
    let created = {
        let guard = gl.lock_after_others();
        guard[0].make_current();
        // SAFETY: `mpv` is initialized and outlives the thread (start's contract). The GL context
        // is current and lives in the `Arc`, at a stable address (the vector is never changed),
        // until after `context` is dropped.
        unsafe {
            RenderContext::create(
                lib,
                mpv as *mut RawMpvHandle,
                get_proc_address,
                std::ptr::from_ref::<GlContext>(&guard[0]).cast_mut().cast(),
                None,
            )
        }
    };
    let mut context = match created {
        Ok(context) => context,
        Err(err) => {
            if let Target::Layers { presenter, .. } = target {
                presenter.release();
            }
            GlContext::clear_current();
            let _ = ready.send(Err(err));
            return;
        }
    };
    let mut presenter = None;
    let mut follows_window = true;
    let (mut size, frame) = match target {
        Target::Layers {
            size,
            follows_window: follows,
            presenter: layers,
        } => {
            presenter = Some(layers);
            follows_window = follows;
            (size, None)
        }
        Target::Window { size } => ((size.0.max(1), size.1.max(1)), None),
        Target::Shared {
            size,
            sizes,
            slices,
        } => {
            let guard = gl.lock_after_others();
            match SharedFrame::new(&guard, size, &sizes, slices.as_deref()) {
                Ok(frame) => (size, Some(frame)),
                Err(err) => {
                    guard[0].make_current();
                    drop(context);
                    GlContext::clear_current();
                    let _ = ready.send(Err(err));
                    return;
                }
            }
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
        if let Some(new_size) = wake.resize
            && frame.is_none()
            && follows_window
        {
            size = (new_size.0.max(1), new_size.1.max(1));
        }
        let guard = gl.lock_after_others();
        guard[0].make_current();
        let flags = context.update();
        if !(resized || flags & MPV_RENDER_UPDATE_FRAME != 0) {
            continue;
        }
        let rendered = match (&frame, presenter.as_mut()) {
            (_, Some(layers)) => layers
                .target(size)
                .and_then(|fbo| context.render_to(fbo, size.0, size.1))
                .map(|()| layers.present()),
            (None, None) => context.render(size.0, size.1).map(|()| guard[0].flush()),
            (Some(frame), None) => {
                let (fbo, (width, height)) = frame.target();
                context.render_to(fbo, width, height).map(|()| {
                    frame.finish_render();
                    for (index, output) in guard.iter().enumerate() {
                        output.make_current();
                        frame.present(index);
                        output.flush();
                    }
                })
            }
        };
        if let Err(err) = rendered {
            tracing::error!(error = %err, "video rendering failed; stopping the render thread");
            break;
        }
    }
    // Free the GL objects and the render context with the primary context current.
    let guard = gl.lock_after_others();
    if let Some(frame) = frame {
        frame.destroy(&guard);
    }
    guard[0].make_current();
    if let Some(layers) = presenter {
        layers.release();
    }
    drop(context);
    GlContext::clear_current();
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn the_main_thread_gets_a_lock_the_render_thread_keeps_retaking() {
        let gl = Arc::new(TurnLock::new(0_u32));
        let done = Arc::new(AtomicBool::new(false));
        let render = {
            let (gl, done) = (Arc::clone(&gl), Arc::clone(&done));
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    // A frame drawn with the lock held, then taken again at once.
                    let mut frames = gl.lock_after_others();
                    std::thread::sleep(Duration::from_millis(10));
                    *frames += 1;
                }
            })
        };
        while *gl.lock_first() < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..20 {
            let asked = Instant::now();
            let frames = gl.lock_first();
            let waited = asked.elapsed();
            drop(frames);
            // One frame is the most to wait; a plain mutex kept it for about a second.
            assert!(waited < Duration::from_millis(200), "waited {waited:?}");
            std::thread::sleep(Duration::from_millis(15));
        }
        done.store(true, Ordering::Relaxed);
        render.join().unwrap();
    }
}
