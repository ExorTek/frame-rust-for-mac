//! Parts of the libmpv render-API path shared by the Linux (EGL) and macOS (NSOpenGL) backends:
//! the pre-init option set, render thread signalling and the `mpv_render_context` wrapper.

use std::ffi::{c_int, c_void};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::{Result, VideoError};
use crate::mpv_ffi::{
    GetProcAddressFn, MpvHandle, MpvLibrary, MpvOpenglFbo, MpvOpenglInitParams, MpvRenderParam,
    RENDER_API_TYPE_OPENGL, RawMpvHandle, RawRenderContext, RenderApi, render_param,
};
use crate::player::VideoPlayerConfig;

/// After this long without the render thread stopping, a warning is logged (the wait continues).
const SHUTDOWN_WARN_AFTER: Duration = Duration::from_secs(3);

/// How long a backend waits for GL and the render context to come up.
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(10);

/// Pending work for the render thread, protected by [`RenderShared`]'s mutex.
#[derive(Debug, Default)]
pub(crate) struct RenderSignal {
    /// mpv reported that `mpv_render_context_update` should be called.
    pub(crate) dirty: bool,
    /// The player is shutting down.
    pub(crate) stop: bool,
    /// A new `(width, height)` for the native window.
    pub(crate) resize: Option<(u32, u32)>,
}

/// What the render thread should do after waking up.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Wake {
    pub(crate) stop: bool,
    pub(crate) resize: Option<(u32, u32)>,
    pub(crate) update: bool,
}

impl RenderSignal {
    /// Takes the pending work (clearing `dirty` and `resize`; `stop` stays set), or `None`.
    pub(crate) fn take(&mut self) -> Option<Wake> {
        if !(self.dirty || self.stop || self.resize.is_some()) {
            return None;
        }
        Some(Wake {
            stop: self.stop,
            resize: self.resize.take(),
            update: std::mem::take(&mut self.dirty),
        })
    }
}

/// Signalling state shared by the player, the render thread and mpv's update callback.
pub(crate) struct RenderShared {
    pub(crate) signal: Mutex<RenderSignal>,
    pub(crate) wake: Condvar,
}

impl RenderShared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, RenderSignal> {
        self.signal.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn post(&self, edit: impl FnOnce(&mut RenderSignal)) {
        edit(&mut self.lock());
        self.wake.notify_one();
    }

    /// Blocks until there is work.
    pub(crate) fn wait(&self) -> Wake {
        let mut guard = self.lock();
        loop {
            if let Some(wake) = guard.take() {
                return wake;
            }
            guard = self
                .wake
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// mpv's update callback: only signals the render thread (calling mpv here is forbidden).
unsafe extern "C" fn on_mpv_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is `Arc::as_ptr` of a `RenderShared` that outlives the render context; the
    // callback is cleared before the context is freed.
    let shared = unsafe { &*(ctx as *const RenderShared) };
    shared.post(|signal| signal.dirty = true);
}

/// A created `mpv_render_context`; freed on drop (with the GL context current).
pub(crate) struct RenderContext {
    api: RenderApi,
    raw: *mut RawRenderContext,
    flip_y: bool,
}

impl RenderContext {
    /// Creates the render context for the initialized mpv core `mpv`. `extra` is appended to the
    /// parameters (Linux passes the `wl_display`).
    ///
    /// # Safety
    ///
    /// `mpv` must be a live, initialized handle. A GL context must be current on this thread;
    /// it and whatever `get_proc_address_ctx` and `extra` point to must outlive the result.
    pub(crate) unsafe fn create(
        lib: &MpvLibrary,
        mpv: *mut RawMpvHandle,
        get_proc_address: GetProcAddressFn,
        get_proc_address_ctx: *mut c_void,
        extra: Option<MpvRenderParam>,
    ) -> Result<Self> {
        let api = *lib
            .render_api()
            .ok_or(VideoError::Unsupported("libmpv render API"))?;
        let mut init = MpvOpenglInitParams {
            get_proc_address,
            get_proc_address_ctx,
        };
        let end = MpvRenderParam {
            kind: render_param::INVALID,
            data: std::ptr::null_mut(),
        };
        let mut params = [
            MpvRenderParam {
                kind: render_param::API_TYPE,
                data: RENDER_API_TYPE_OPENGL.as_ptr().cast_mut().cast(),
            },
            MpvRenderParam {
                kind: render_param::OPENGL_INIT_PARAMS,
                data: std::ptr::from_mut(&mut init).cast(),
            },
            extra.unwrap_or(end),
            end,
        ];
        let mut raw = std::ptr::null_mut();
        // SAFETY: `params` is an INVALID-terminated array whose payloads outlive the call.
        let code = unsafe { (api.create)(&mut raw, mpv, params.as_mut_ptr()) };
        if code < 0 || raw.is_null() {
            return Err(VideoError::Render(format!(
                "mpv_render_context_create failed (code {code}): {}",
                lib.error_string(code)
            )));
        }
        Ok(Self {
            api,
            raw,
            flip_y: true,
        })
    }

    /// Sets the `FLIP_Y` render parameter (`true`, the default, is upright in the default
    /// framebuffer; `false` mirrors the video vertically).
    pub(crate) const fn set_flip_y(&mut self, flip_y: bool) {
        self.flip_y = flip_y;
    }

    /// Registers [`on_mpv_update`] with `shared` as its context.
    pub(crate) fn set_update_callback(&self, shared: &Arc<RenderShared>) {
        // SAFETY: The callback only touches `RenderShared`, which the caller keeps alive until
        // the callback is cleared in `drop`.
        unsafe {
            (self.api.set_update_callback)(
                self.raw,
                Some(on_mpv_update),
                Arc::as_ptr(shared).cast_mut().cast(),
            );
        }
    }

    /// Returns the `mpv_render_update_flag` bits.
    pub(crate) fn update(&self) -> u64 {
        // SAFETY: `raw` is a live render context used from its owning thread.
        unsafe { (self.api.update)(self.raw) }
    }

    /// Renders the current frame into the default framebuffer of size `(width, height)`.
    pub(crate) fn render(&self, width: u32, height: u32) -> Result<()> {
        self.render_to(0, width, height)
    }

    /// Renders the current frame into the framebuffer object `fbo` of size `(width, height)`.
    pub(crate) fn render_to(&self, fbo: u32, width: u32, height: u32) -> Result<()> {
        let mut fbo = MpvOpenglFbo {
            fbo: fbo as c_int,
            w: width as c_int,
            h: height as c_int,
            internal_format: 0,
        };
        let mut flip_y = c_int::from(self.flip_y);
        let mut params = [
            MpvRenderParam {
                kind: render_param::OPENGL_FBO,
                data: std::ptr::from_mut(&mut fbo).cast(),
            },
            MpvRenderParam {
                kind: render_param::FLIP_Y,
                data: std::ptr::from_mut(&mut flip_y).cast(),
            },
            MpvRenderParam {
                kind: render_param::INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: `params` is an INVALID-terminated array with payloads alive for the call; the
        // GL context is current on this thread.
        let code = unsafe { (self.api.render)(self.raw, params.as_mut_ptr()) };
        if code < 0 {
            return Err(VideoError::Render(format!(
                "mpv_render_context_render failed (code {code})"
            )));
        }
        Ok(())
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        // SAFETY: Clearing the callback first guarantees no further signalling; `free` runs on the
        // owning thread with the GL context still current (the caller drops it after).
        unsafe {
            (self.api.set_update_callback)(self.raw, None, std::ptr::null_mut());
            (self.api.free)(self.raw);
        }
    }
}

/// Pre-init mpv options shared with upstream's players (minimal RAM, CPU and startup latency).
/// Each is non-fatal if an older libmpv rejects it.
const TUNING_OPTIONS: [(&str, &str); 24] = [
    ("config", "no"),
    ("load-scripts", "no"),
    ("ytdl", "no"),
    ("osc", "no"),
    ("osd-level", "0"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("input-cursor", "no"),
    ("cursor-autohide", "no"),
    ("keep-open", "yes"),
    ("image-display-duration", "inf"),
    ("idle", "yes"),
    ("interpolation", "no"),
    ("cache", "no"),
    ("demuxer-max-bytes", "8MiB"),
    ("demuxer-max-back-bytes", "2MiB"),
    ("hr-seek", "no"),
    ("sub", "no"),
    ("audio-display", "no"),
    ("deband", "no"),
    ("scale", "bilinear"),
    ("cscale", "bilinear"),
    ("dscale", "bilinear"),
    ("stop-screensaver", "no"),
];

/// mpv's built-in Lua scripts (statistics overlay, console, selection menus and the like), as
/// upstream turns them off. No wallpaper can reach them without input or an OSD, but each one
/// costs a Lua state and they start a subtitle renderer: `load-scripts=no` does not cover them.
const BUILTIN_SCRIPT_OPTIONS: [(&str, &str); 8] = [
    ("load-stats-overlay", "no"),
    ("load-console", "no"),
    ("load-osd-console", "no"),
    ("load-auto-profiles", "no"),
    ("load-select", "no"),
    ("load-positioning", "no"),
    ("load-commands", "no"),
    ("load-context-menu", "no"),
];

/// Most software decoder frame threads, as upstream. mpv's default follows the core count, and
/// FFmpeg keeps one more picture per thread; hardware decoding does not use them.
const MAX_DECODER_THREADS: usize = 6;

/// The `vd-lavc-threads` value on a machine with `cores` logical processors.
fn decoder_threads(cores: usize) -> String {
    cores.clamp(1, MAX_DECODER_THREADS).to_string()
}

/// Backend options for the render API: `vo=libmpv` and `dither-depth=no`. The hardware decoder is
/// chosen by [`hwdec_for`].
const BACKEND_OPTIONS: [(&str, &str); 2] = [("vo", "libmpv"), ("dither-depth", "no")];

/// First libmpv client API major version whose `mpv_opengl_init_params` has exactly two fields.
///
/// mpv 0.34.x (client API 1.109) still declared a third, deprecated `extra_exts` field that libmpv
/// reads; mpv 0.35.0 (client API 2.0) removed it, which is the layout declared in `mpv_ffi`. The
/// loader already rejects other majors, so this guard documents and enforces the requirement of
/// the render path itself.
const MIN_RENDER_API_MAJOR: u64 = 2;

/// Returns `true` when a libmpv with this client API version can take our render parameters.
fn render_api_version_supported(major: u64, _minor: u64) -> bool {
    major >= MIN_RENDER_API_MAJOR
}

/// Returns when `lib` can drive the render path this crate implements.
/// mpv's `video-align-*` value for a position from 0 to 1, or `None` for the centre (mpv's
/// default) and for a value that is not a number.
fn mpv_align(at: f32) -> Option<String> {
    let align = (f64::from(at.clamp(0.0, 1.0)) * 2.0 - 1.0).clamp(-1.0, 1.0);
    (at.is_finite() && align.abs() > 1e-3).then(|| format!("{align:.3}"))
}

pub(crate) fn require_render_api(lib: &MpvLibrary) -> Result<()> {
    let (api_major, api_minor) = lib.api_version();
    if !render_api_version_supported(api_major, api_minor) {
        return Err(VideoError::Unsupported("libmpv older than client API 2.0"));
    }
    if lib.render_api().is_none() {
        return Err(VideoError::Unsupported("libmpv render API"));
    }
    Ok(())
}

/// Creates and initializes an mpv core in render-API mode with the given `hwdec` option.
pub(crate) fn create_core(
    lib: &Arc<MpvLibrary>,
    hwdec: &str,
    config: &VideoPlayerConfig,
) -> Result<MpvHandle> {
    let handle = lib.create_handle()?;
    for (opt, val) in TUNING_OPTIONS.into_iter().chain(BUILTIN_SCRIPT_OPTIONS) {
        if let Err(err) = handle.set_option_string(opt, val) {
            tracing::debug!(option = opt, value = val, error = %err, "optional mpv tuning skipped");
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    if let Err(error) = handle.set_option_string("vd-lavc-threads", &decoder_threads(cores)) {
        tracing::debug!(%error, "keeping mpv's decoder thread count");
    }
    for (opt, val) in BACKEND_OPTIONS {
        handle.set_option_string(opt, val)?;
    }
    for &(opt, val) in config.scaling_quality.mpv_scaling_options() {
        if let Err(err) = handle.set_option_string(opt, val) {
            tracing::debug!(option = opt, value = val, error = %err, "optional mpv scaling option skipped");
        }
    }
    handle.set_option_string("hwdec", hwdec)?;
    // A mirror stays on the GPU: a video filter would copy every hardware frame back to the CPU
    // (REPORT PERF-07). The vertical part is the render thread's `FLIP_Y`.
    if crate::player::render_flip(config.flip_x, config.flip_y).rotate_180
        && let Err(err) = handle.set_option_string("video-rotate", "180")
    {
        tracing::warn!(error = %err, "mpv video-rotate not applied; the video is not mirrored");
    }
    if let Some(zoom) = crate::player::mpv_zoom(config.zoom)
        && let Err(err) = handle.set_option_string("video-zoom", &zoom)
    {
        tracing::debug!(error = %err, "zoom not applied");
    }
    // The part of a cropped or zoomed picture in view (#94); mpv counts from -1 (left, top) to 1.
    for (option, at) in [
        ("video-align-x", config.position.0),
        ("video-align-y", config.position.1),
    ] {
        if let Some(align) = mpv_align(at)
            && let Err(err) = handle.set_option_string(option, &align)
        {
            tracing::debug!(option, error = %err, "picture position not applied");
        }
    }
    handle.set_option_string("loop-file", if config.loop_file { "inf" } else { "no" })?;
    handle.set_option_string("mute", if config.muted { "yes" } else { "no" })?;
    // A muted player selects no audio track, so nothing is decoded and no audio output is opened
    // (REPORT PERF-06). Unmuting selects it again; sound then starts after a short delay.
    handle.set_option_string("aid", audio_track(config.muted))?;
    let scale = config.scale_mode.mpv_properties();
    handle.set_option_string("keepaspect", scale.keepaspect)?;
    handle.set_option_string("panscan", scale.panscan)?;
    handle.set_option_string("video-unscaled", scale.video_unscaled)?;
    handle.initialize()?;

    let _ = handle.set_property_f64("volume", config.volume.clamp(0.0, 100.0));
    let speed = config.speed.clamp(0.1, 4.0);
    if (speed - 1.0).abs() > f64::EPSILON {
        let _ = handle.set_property_f64("speed", speed);
    }
    for (prop, val) in [
        ("brightness", config.brightness),
        ("contrast", config.contrast),
        ("saturation", config.saturation),
        ("hue", config.hue),
        ("gamma", config.gamma),
    ] {
        let clamped = val.clamp(-100.0, 100.0);
        if clamped.abs() > 0.01 {
            let _ = handle.set_property_f64(prop, clamped);
        }
    }
    Ok(handle)
}

/// The `aid` value for a player that is `muted` or not.
pub(crate) const fn audio_track(muted: bool) -> &'static str {
    if muted { "no" } else { "auto" }
}

/// Selects the audio track only while the player has sound; see `create_core`.
pub(crate) fn set_audio_track(handle: &MpvHandle, muted: bool) -> Result<()> {
    handle.set_property_string("aid", audio_track(muted))
}

/// Asks a render thread to stop and waits for it.
///
/// The wait is unbounded on purpose: a thread that outlived this call could still touch the
/// window or the mpv core after the caller destroyed them. A warning is logged when the thread
/// takes longer than [`SHUTDOWN_WARN_AFTER`] (for example a hung driver).
pub(crate) fn stop_and_join(shared: &RenderShared, worker: JoinHandle<()>) {
    shared.post(|signal| signal.stop = true);
    let started = Instant::now();
    let mut warned = false;
    while !worker.is_finished() {
        if !warned && started.elapsed() >= SHUTDOWN_WARN_AFTER {
            warned = true;
            tracing::warn!("the video render thread is slow to stop; still waiting");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if worker.join().is_err() {
        tracing::warn!("the video render thread panicked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_maps_to_mpv_align() {
        assert_eq!(mpv_align(0.5), None);
        assert_eq!(mpv_align(f32::NAN), None);
        assert_eq!(mpv_align(0.0).as_deref(), Some("-1.000"));
        assert_eq!(mpv_align(1.0).as_deref(), Some("1.000"));
        assert_eq!(mpv_align(0.25).as_deref(), Some("-0.500"));
        assert_eq!(mpv_align(7.0).as_deref(), Some("1.000"));
    }

    #[test]
    fn decoder_threads_follow_the_cores_up_to_the_cap() {
        assert_eq!(decoder_threads(0), "1");
        assert_eq!(decoder_threads(2), "2");
        assert_eq!(decoder_threads(14), "6");
    }

    #[test]
    fn builtin_scripts_are_all_turned_off() {
        assert!(
            BUILTIN_SCRIPT_OPTIONS
                .iter()
                .all(|(opt, val)| opt.starts_with("load-") && *val == "no")
        );
    }

    #[test]
    fn a_muted_player_selects_no_audio_track() {
        assert_eq!(audio_track(true), "no");
        assert_eq!(audio_track(false), "auto");
    }

    #[test]
    fn idle_signal_has_no_work() {
        assert_eq!(RenderSignal::default().take(), None);
    }

    #[test]
    fn dirty_and_resize_are_taken_once() {
        let mut signal = RenderSignal {
            dirty: true,
            resize: Some((1280, 720)),
            ..RenderSignal::default()
        };
        assert_eq!(
            signal.take(),
            Some(Wake {
                stop: false,
                resize: Some((1280, 720)),
                update: true
            })
        );
        assert_eq!(signal.take(), None);
    }

    #[test]
    fn stop_stays_set_and_is_reported_with_pending_work() {
        let mut signal = RenderSignal {
            stop: true,
            dirty: true,
            ..RenderSignal::default()
        };
        assert_eq!(
            signal.take().map(|w| (w.stop, w.update)),
            Some((true, true))
        );
        assert_eq!(signal.take().map(|w| w.stop), Some(true));
    }

    #[test]
    fn posted_work_wakes_a_waiting_thread() {
        let shared = Arc::new(RenderShared {
            signal: Mutex::new(RenderSignal::default()),
            wake: Condvar::new(),
        });
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || shared.wait())
        };
        std::thread::sleep(Duration::from_millis(20));
        shared.post(|signal| signal.resize = Some((640, 360)));
        let wake = waiter.join().expect("waiter");
        assert_eq!(wake.resize, Some((640, 360)));
    }

    #[test]
    fn render_api_needs_client_api_two() {
        assert!(!render_api_version_supported(1, 109));
        assert!(render_api_version_supported(2, 0));
        assert!(render_api_version_supported(2, 7));
    }

    #[test]
    fn backend_options_select_the_render_api_vo() {
        assert!(BACKEND_OPTIONS.contains(&("vo", "libmpv")));
    }
}
