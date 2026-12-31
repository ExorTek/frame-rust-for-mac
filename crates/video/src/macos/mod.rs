//! macOS video backend: libmpv render API drawing through `NSOpenGL` into a wallpaper window.

mod blit;
mod fit;
mod gl;
mod render;
mod timer_query;

use std::sync::Arc;

use objc2::MainThreadMarker;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(crate) use fit::{Fit, point_size};
pub(crate) use render::RenderThread;

use crate::error::{Result, VideoError};
use crate::mpv_ffi::{MpvHandle, MpvLibrary};
use crate::player::{MpvRenderBackend, VideoPlayerConfig};
use crate::render_api::{create_core, require_render_api};

/// `VideoToolbox` decoding (mpv falls back to software for codecs the hardware lacks), or `no` for
/// the `software` backend.
const fn hwdec_for(backend: MpvRenderBackend) -> &'static str {
    match backend {
        MpvRenderBackend::VideoToolbox => "videotoolbox",
        MpvRenderBackend::Software => "no",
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
    let gl = gl::GlContext::new(mtm, ns_view(window)?, None)?;
    let core = create_core(lib, hwdec_for(config.backend), config)?;
    let flip_y = crate::player::render_flip(config.flip_x, config.flip_y).render_flip_y;
    let target = render::Target::Window {
        size: (width, height),
    };
    // SAFETY: `core` is initialized; on error the thread is joined before `core` drops, and in
    // `VideoPlayer` the field order does the same. The view outlives both by this function's
    // contract.
    let render = unsafe { RenderThread::start(lib, core.as_raw(), vec![gl], target, flip_y) }?;
    Ok((core, render))
}

/// Creates one mpv core whose picture every window shows (#85): mpv renders at `size`, and each
/// window, of the pixel size given with it, shows the centred part of its own shape. With
/// `slices` (span mode), window `i` shows `slices[i]` instead: `[x, y, width, height]` in `0..1`
/// of the picture, top-left origin.
///
/// # Safety
///
/// Every window must outlive the returned thread handle and mpv handle.
pub(crate) unsafe fn attach_shared<W>(
    lib: &Arc<MpvLibrary>,
    windows: &[(&W, (u32, u32))],
    size: (u32, u32),
    slices: Option<&[[f32; 4]]>,
    config: &VideoPlayerConfig,
) -> Result<(MpvHandle, RenderThread)>
where
    W: HasWindowHandle + ?Sized,
{
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| VideoError::Render("video must be attached on the main thread".into()))?;
    require_render_api(lib)?;
    let mut contexts: Vec<gl::GlContext> = Vec::with_capacity(windows.len());
    for (window, _) in windows {
        let context = gl::GlContext::new(mtm, ns_view(*window)?, contexts.first())?;
        contexts.push(context);
    }
    let core = create_core(lib, hwdec_for(config.backend), config)?;
    let flip_y = crate::player::render_flip(config.flip_x, config.flip_y).render_flip_y;
    let target = render::Target::Shared {
        size,
        sizes: windows.iter().map(|(_, size)| *size).collect(),
        slices: slices.map(<[_]>::to_vec),
    };
    // SAFETY: as in `attach`; the views outlive both by this function's contract.
    let render = unsafe { RenderThread::start(lib, core.as_raw(), contexts, target, flip_y) }?;
    Ok((core, render))
}

/// The `NSView` behind an AppKit window handle, borrowed for as long as `window`.
fn ns_view<W>(window: &W) -> Result<&NSView>
where
    W: HasWindowHandle + ?Sized,
{
    let raw = window
        .window_handle()
        .map_err(|e| VideoError::Render(format!("no window handle: {e}")))?
        .as_raw();
    let RawWindowHandle::AppKit(handle) = raw else {
        return Err(VideoError::Unsupported("non-AppKit window handle"));
    };
    // SAFETY: an AppKit handle carries a valid `NSView*`, borrowed for as long as `window`.
    Ok(unsafe { handle.ns_view.cast::<NSView>().as_ref() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_decoding_is_videotoolbox_unless_software_is_asked() {
        assert_eq!(hwdec_for(MpvRenderBackend::default()), "videotoolbox");
        assert_eq!(hwdec_for(MpvRenderBackend::Software), "no");
    }
}
