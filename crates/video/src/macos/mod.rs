//! macOS video backend: libmpv render API drawing with `NSOpenGL` into IOSurfaces that the
//! wallpaper windows' layers show (ADR 0017), or into the windows themselves when that cannot be
//! set up.

mod blit;
mod fit;
mod gl;
mod present;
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
    let view = ns_view(window)?;
    let gl = gl::GlContext::new(mtm, None, None)?;
    let core = create_core(lib, hwdec_for(config.backend), config)?;
    let flip_y = crate::player::render_flip(config.flip_x, config.flip_y).render_flip_y;
    let size = (width.max(1), height.max(1));
    let (target, flip_y) = match layers_target(mtm, &gl, &[view], size, &[size], None) {
        Some(target) => (target, !flip_y),
        None => {
            gl.attach_view(mtm, view);
            (render::Target::Window { size }, flip_y)
        }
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
    let views = windows
        .iter()
        .map(|(window, _)| ns_view(*window))
        .collect::<Result<Vec<_>>>()?;
    let Some((&first, others)) = views.split_first() else {
        return Err(VideoError::Render("no window to show the video in".into()));
    };
    let sizes: Vec<(u32, u32)> = windows.iter().map(|(_, size)| *size).collect();
    let primary = gl::GlContext::new(mtm, None, None)?;
    let core = create_core(lib, hwdec_for(config.backend), config)?;
    let flip_y = crate::player::render_flip(config.flip_x, config.flip_y).render_flip_y;
    let (contexts, target, flip_y) =
        if let Some(target) = layers_target(mtm, &primary, &views, size, &sizes, slices) {
            (vec![primary], target, !flip_y)
        } else {
            // Today's path: a context per window, each copying the shared texture (`blit.rs`).
            primary.attach_view(mtm, first);
            let mut contexts = vec![primary];
            for view in others {
                let context = gl::GlContext::new(mtm, Some(view), contexts.first())?;
                contexts.push(context);
            }
            let target = render::Target::Shared {
                size,
                sizes,
                slices: slices.map(<[_]>::to_vec),
            };
            (contexts, target, flip_y)
        };
    // SAFETY: as in `attach`; the views outlive both by this function's contract.
    let render = unsafe { RenderThread::start(lib, core.as_raw(), contexts, target, flip_y) }?;
    Ok((core, render))
}

/// Makes the `views` host layers and builds the IOSurface ring at `size` with `gl`, for a picture
/// that each view shows as `sizes[i]` (or `slices[i]`). `None`, with the views as they were, when
/// that cannot be set up: the caller then draws with OpenGL into the views.
fn layers_target(
    mtm: MainThreadMarker,
    gl: &gl::GlContext,
    views: &[&NSView],
    size: (u32, u32),
    sizes: &[(u32, u32)],
    slices: Option<&[[f32; 4]]>,
) -> Option<render::Target> {
    let rects = present::contents_rects(size, sizes, slices);
    let hosted = match present::HostLayers::new(mtm, views, &rects) {
        Ok(hosted) => hosted,
        Err(err) => {
            tracing::warn!(error = %err, "video layers unavailable; drawing with OpenGL");
            return None;
        }
    };
    gl.make_current();
    let presenter = present::Presenter::new(gl, &hosted, size);
    gl::GlContext::clear_current();
    match presenter {
        Ok(presenter) => Some(render::Target::Layers {
            size,
            follows_window: views.len() == 1 && slices.is_none(),
            presenter,
        }),
        Err(err) => {
            tracing::warn!(error = %err, "video surfaces unavailable; drawing with OpenGL");
            hosted.restore(mtm);
            None
        }
    }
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
