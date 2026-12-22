//! Linux video backend: libmpv render API drawing through EGL into a Wayland wallpaper window.
//!
//! Wayland has no `wid` embedding, so mpv runs with `vo=libmpv` and a render context
//! ([`render`]) that draws into an EGL window surface ([`egl`]) created on the wallpaper's
//! `wl_surface`. This module applies the mpv option set and starts the render thread.

mod egl;
mod render;

use std::ffi::c_void;
use std::sync::Arc;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

pub(crate) use render::RenderThread;

use crate::error::{Result, VideoError};
use crate::mpv_ffi::{MpvHandle, MpvLibrary};
use crate::player::{MpvRenderBackend, VideoPlayerConfig};
use crate::render_api::{create_core, require_render_api};

/// Returns the `hwdec` option: VA-API/NVDEC decoding with EGL interop where the driver allows
/// (`auto-safe`, with a software fallback), or `no` for the `software` backend. The other
/// Windows-only `MpvRenderBackend` variants (D3D11 modes) are ignored on Linux.
const fn hwdec_for(backend: MpvRenderBackend) -> &'static str {
    match backend {
        MpvRenderBackend::SoftwareFallback => "no",
        _ => "auto-safe",
    }
}

/// Extracts the `wl_display*` and `wl_surface*` from raw window handles.
fn wayland_pointers<W>(window: &W) -> Result<(*mut c_void, *mut c_void)>
where
    W: HasWindowHandle + HasDisplayHandle + ?Sized,
{
    let display = window
        .display_handle()
        .map_err(|e| VideoError::Render(format!("no display handle: {e}")))?
        .as_raw();
    let surface = window
        .window_handle()
        .map_err(|e| VideoError::Render(format!("no window handle: {e}")))?
        .as_raw();
    match (display, surface) {
        (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) => {
            Ok((display.display.as_ptr(), surface.surface.as_ptr()))
        }
        _ => Err(VideoError::Unsupported("non-Wayland window handle")),
    }
}

/// Creates and initializes an mpv core in render-API mode and starts its render thread.
///
/// # Safety
///
/// The window behind `window` (its `wl_surface` and `wl_display`) must outlive the returned
/// thread handle, which is also true of the mpv handle: both must be dropped before the window.
pub(crate) unsafe fn attach<W>(
    lib: &Arc<MpvLibrary>,
    window: &W,
    width: u32,
    height: u32,
    config: &VideoPlayerConfig,
) -> Result<(MpvHandle, RenderThread)>
where
    W: HasWindowHandle + HasDisplayHandle + ?Sized,
{
    require_render_api(lib)?;
    let (wl_display, wl_surface) = wayland_pointers(window)?;
    let handle = create_core(lib, hwdec_for(config.backend), config)?;

    // SAFETY: `handle` is initialized. The render thread is joined when the `RenderThread` value
    // is dropped, including on `start`'s error paths (`Drop`), and `handle` is dropped after it:
    // here on error (locals drop in reverse order of declaration) and in `VideoPlayer` through its
    // field order (`render` before `handle`). The Wayland pointers come from the caller's window,
    // which must outlive both (see this function's contract).
    let render = unsafe {
        RenderThread::start(lib, handle.as_raw(), wl_display, wl_surface, width, height)
    }?;
    Ok((handle, render))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_backend_uses_safe_hwdec() {
        assert_eq!(hwdec_for(MpvRenderBackend::default()), "auto-safe");
        assert_eq!(hwdec_for(MpvRenderBackend::GpuD3d11), "auto-safe");
    }

    #[test]
    fn software_backend_disables_hardware_decoding() {
        assert_eq!(hwdec_for(MpvRenderBackend::SoftwareFallback), "no");
    }
}
