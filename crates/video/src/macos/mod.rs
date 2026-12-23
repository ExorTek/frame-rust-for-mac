//! macOS video backend: libmpv render API drawing through `NSOpenGL` into a wallpaper window.

mod gl;
mod render;

use std::sync::Arc;

use objc2::MainThreadMarker;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(crate) use render::RenderThread;

use crate::error::{Result, VideoError};
use crate::mpv_ffi::{MpvHandle, MpvLibrary};
use crate::player::{MpvRenderBackend, VideoPlayerConfig};
use crate::render_api::{create_core, require_render_api};

/// `VideoToolbox` decoding (mpv falls back to software for codecs the hardware lacks), or `no` for
/// the `software` backend. The Windows D3D11 variants are ignored.
const fn hwdec_for(backend: MpvRenderBackend) -> &'static str {
    match backend {
        MpvRenderBackend::SoftwareFallback => "no",
        _ => "videotoolbox",
    }
}

/// Creates an mpv core in render-API mode and starts its render thread.
///
/// # Safety
///
/// The window behind `window` must outlive the returned thread handle and mpv handle.
pub(crate) unsafe fn attach<W>(
    lib: &Arc<MpvLibrary>,
    window: &W,
    width: u32,
    height: u32,
    config: &VideoPlayerConfig,
) -> Result<(MpvHandle, RenderThread)>
where
    W: HasWindowHandle + ?Sized,
{
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| VideoError::Render("video must be attached on the main thread".into()))?;
    require_render_api(lib)?;
    let raw = window
        .window_handle()
        .map_err(|e| VideoError::Render(format!("no window handle: {e}")))?
        .as_raw();
    let RawWindowHandle::AppKit(handle) = raw else {
        return Err(VideoError::Unsupported("non-AppKit window handle"));
    };
    // SAFETY: an AppKit handle carries a valid `NSView*`, borrowed for as long as `window`.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let gl = gl::GlContext::new(mtm, view)?;
    let core = create_core(lib, hwdec_for(config.backend), config)?;
    let flip_y = crate::player::render_flip(config.flip_x, config.flip_y).render_flip_y;
    // SAFETY: `core` is initialized; on error the thread is joined before `core` drops, and in
    // `VideoPlayer` the field order does the same. The view outlives both by this function's
    // contract.
    let render = unsafe { RenderThread::start(lib, core.as_raw(), gl, width, height, flip_y) }?;
    Ok((core, render))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_decoding_is_videotoolbox_unless_software_is_asked() {
        assert_eq!(hwdec_for(MpvRenderBackend::default()), "videotoolbox");
        assert_eq!(hwdec_for(MpvRenderBackend::SoftwareFallback), "no");
    }
}
