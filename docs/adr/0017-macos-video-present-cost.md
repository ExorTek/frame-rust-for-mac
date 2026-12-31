# 0017: Video frames go to Core Animation as IOSurfaces

Status: accepted, 2026-12-31. Follow-up to ADR 0016.

Implemented 2026-12-31 (`crates/video/src/macos/present.rs`, FFmpeg patch in
`scripts/build-libmpv-macos.sh`), for single windows and for Clone and Span. When the layers or
surfaces cannot be set up, the player draws with OpenGL into the views as before (`blit.rs` for
several displays). A check on the implementation (20 s windows, 3 interleaved pairs, synthetic
1080p60 at `--fps 30`): GPU time 520/577/871 -> 470/532/619 ms, drawable memory 53-84 -> 32 MB;
worker CPU moved within its noise (940/870/2060 -> 700/970/1790 ms).

## Context
ADR 0016 left two costs to look at: the render thread's `flushBuffer`
(`GLDContextRec::flushContext` -> `IOGPUCommandQueueSubmitCommandBuffers`) and mpv's core thread
in `CVPixelBuffer::copyAttachments` -> `IOSurfaceClientCopyAllValues`. The libmpv render API only
offers OpenGL on macOS, so every option keeps mpv drawing with OpenGL and changes only where the
picture goes and what happens around the decoder.

Measurement, 2026-12-31, on `main` with #83 (no-op timer queries, frame-rate cap): M4 Pro (10 P
and 4 E cores), built-in display scaled to 2056x1329 points (4112x2658 pixels), so the 1080p
videos are drawn at points, 2056x1329. ADR 0016's display was scaled differently; its absolute
numbers do not compare with these. `hwdec=videotoolbox`, the same two clips as ADR 0016 (synthetic
1920x1080 60 fps H.264 and the Workshop 1080p60 H.264 video), `--fps 30`. Release build with
symbols; for the core-thread work a libmpv built at `debugoptimized` with symbols from the same
pinned sources. xctrace Time Profiler attached for 15 s, on-CPU ms per thread and per core type,
three interleaved runs per setting. Per-run GPU time from `ioreg` (`AGXDeviceUserClient`, every
API entry), drawable memory from `footprint`, WindowServer CPU from `ps`. Prototypes ran behind
temporary environment hooks that were not committed. The owner checked by eye that each
presentation path shows the video upright and without stutter.

The P share of the samples varied from 2% to 100% between runs. P samples cost about half the ms
of E samples, so the figures are `E + 2 x P` ms per 15 s for the whole worker ("E-equivalent"),
and only runs whose P share is within about ten points are compared. Even so the P-heavy runs
read lower, so the means are not used. Runs in which the video was still drawn at Retina pixels
during the trace (the switch to points came 10 to 25 s after the start) are left out.

- **`copyAttachments` comes from FFmpeg, once per decoded picture.** The stack is mpv
  `lavc_process` -> FFmpeg `videotoolbox_postproc_frame` -> `av_vt_pixbuf_set_attachments` ->
  `vt_pixbuf_set_colorspace` -> `CVBufferCopyAttachments`. A breakpoint count gave exactly one
  call per `videotoolbox_postproc_frame`. The frame-rate cap drops pictures after they are
  decoded, so a 60 fps clip at 30 fps pays it twice per shown picture. FFmpeg copies every
  attachment of the pixel buffer (an IPC round trip into the IOSurface) only to build a
  `CGColorSpace` from the colour matrix, primaries and transfer function, which it has just set
  itself. mpv's OpenGL mapper does not read that colour space; it uses the `AVFrame` fields.
- **Building the dictionary locally** (a 20-line FFmpeg change: the three keys and the gamma in a
  new `CFDictionary`, no copy) removes `copyAttachments` and most of the IOSurface IPC. The core
  thread falls by about a third (Workshop 309 and 374 -> 146 to 256; synthetic 329 and 333 -> 176
  and 218). Skipping all of `av_vt_pixbuf_set_attachments` gains little more. For the whole worker
  this is about 6%, inside the run-to-run noise of the totals. The colour space can differ from
  FFmpeg's if the buffer carries other colour attachments, such as an ICC profile; that was not
  checked.
- **`flushBuffer` is mostly mpv's own command submission.** Without `flushBuffer` (render, then
  `glFlush`; no picture shown) the worker fell only 6 to 10%: the submission moved into
  `mpv_render_context_render`. Before #83, swap interval 0 instead of the default 1 changed
  nothing beyond noise.
- **IOSurface + `CALayer.contents`** (`ioslayer`): mpv renders into a framebuffer around one of
  three IOSurface-backed textures (`CGLTexImageIOSurface2D`), the render thread calls `glFlush`
  and sets the surface as the contents of the view's layer in an explicit `CATransaction`. The
  `NSOpenGLContext` gets no view. Runs with a similar P share:

  | clip, P share (today / `ioslayer`) | today (`flushBuffer`) | `ioslayer` | change |
  |---|---|---|---|
  | synthetic, 40% / 46% | 1774 | 1400 | -21% |
  | synthetic, 40% / 50% | 1774 | 1498 | -16% |
  | Workshop, 17% / 8% | 2002 | 1811 | -10% |

  The render thread and the system threads (`other`) both fall. GPU time per 15 s: 653-663 ->
  505-539 ms (synthetic), 627-756 -> 517 ms (Workshop). Drawable memory: 42-84 MB -> 32 MB.
- **IOSurface + `CAMetalLayer`** (blit into `nextDrawable`, `glFlush` or `glFinish` before it):
  the render thread falls a little, but Metal's completion threads add about 100 to 350 ms per
  15 s, and drawable memory grows to 53-106 MB. No better than today.
- **Both changes together** (local dictionary and `ioslayer`, against today with the copy, the
  symbolized libmpv):

  | clip, P share (today / both) | today | both | change |
  |---|---|---|---|
  | Workshop, 6% / 8% | 2019 | 1724 | -15% |
  | synthetic, 26% / 30% | 1911 | 1565 | -18% |
  | synthetic, 38% / 47% | 1638 | 1393 | -15% |
  | synthetic, 38% / 30% | 1638 | 1565 | -4% |

  Before #83 (without the timer-query fix, cap set through a filter hook) the one clean pair,
  Workshop at 65% / 69%, read -24%.
- **WindowServer** CPU swung from 1 to 8 s per 15 s between runs of the same setting, with
  whatever else the desktop was doing. `ioslayer` read no higher than today, but this measurement
  cannot see a difference of less than about a second.
- **`CAOpenGLLayer`** was not built. It is a deprecated layer that draws on the main thread into an
  IOSurface Core Animation owns, so it can at best match `ioslayer`, with the drawing moved off
  the render thread.

## Decision
1. Single-window video moves to IOSurface + `CALayer.contents`: about 10 to 20% less worker CPU at
   a similar P share, less GPU time and a smaller drawable. It is implemented in its own phase;
   this ADR only records the measurement.
2. The FFmpeg colour-space change goes into `scripts/build-libmpv-macos.sh` as a patch to the
   pinned FFmpeg in the same phase. On its own it stays under the 10% bar, but it is small, it
   removes an IPC round trip per decoded picture, and FFmpeg is LGPL, so the patch ships with the
   build script.
3. `CAMetalLayer` presentation and the swap interval stay as they are.

## Consequences
- The render thread needs a ring of three IOSurfaces, rebuilt when the drawing size changes
  (`set_best_resolution`, display changes), and `FLIP_Y` inverted, since Core Animation reads
  IOSurface rows top-down.
- The view becomes layer-hosting; the `NSOpenGLContext` is offscreen. Nothing else may draw into
  the video window's view.
- Several displays (`blit.rs`) can keep one IOSurface ring and set the same surface on each
  window's layer, with `contentsRect` taking the place of the per-window `glBlitFramebuffer`
  (cover crop or span slice). That removes the extra contexts and blits; it is part of the
  implementation phase.
- Without a fence, Core Animation may read a surface before the GPU has finished it; `glFlush`
  was enough in the owner's short check by eye. The implementation keeps three surfaces so that
  a surface is not drawn while it is shown, and checks for tearing on a fast scene.
- A rebuilt libmpv is needed for the FFmpeg patch; until it ships, the old library keeps working.
  The implementation phase checks first that the colour space it builds matches FFmpeg's.
