# 0016: Video decoder threads and frame skipping stay as they are

Status: accepted, 2026-12-31. Follow-up to the video CPU work of PR #81.

## Context
After PR #81, a 1080p60 H.264 video under a 30 fps cap costs the worker about 15% of one core.
Most of what is left, outside the render thread's `flushBuffer`, is the `VideoToolbox` remote
decoder IPC (`ff_videotoolbox_common_end_frame`, `RemoteVideoDecoder_DecodeFrameWithOptions`) and
mpv's `CVPixelBuffer::copyAttachments` on the core thread, which reads IOSurface values through
`IOSurfaceClientCopyAllValues`. Every picture is still decoded, because H.264 references need it.
Two knobs were measured: the decoder's thread count and `vd-lavc-skipframe`.

Measurement, 2026-12-31: M4 Pro (10 P and 4 E cores), release build with symbols,
`hwdec=videotoolbox`, a synthetic 1920x1080 60 fps H.264 clip (`BBBP`, B-pyramid) and a real
1080p60 H.264 Workshop video (irregular B runs). xctrace Time Profiler, attached for 15 s; on-CPU
ms per thread and per core type, three interleaved runs per setting. Most samples landed on E
cores; a run with many P samples reads about half the ms, so only runs with a similar P share are
compared. The options were set through a temporary environment hook that was not committed.

- **`vd-lavc-threads` is ignored with `hwdec`.** 1 and 6 both run four frame threads
  (`av:h264:df0` to `df3`). `vd-lavc-o=threads=N` does change the count.
- **Thread count, 30 fps cap** (on-CPU ms per 15 s, mean): 4 threads (default) 2287, 1 thread
  2176, 2 threads 2232. The spread is within run-to-run noise. With 1 thread the decoding moves to
  mpv's core thread (387 to 534 ms). No picture was dropped in any setting.
- **Thread count, no cap:** 1 and 2 threads read 14 to 16% less than 4, but the render thread,
  which does not depend on decoder threads, fell by the same share. That is ordering drift, not a
  decoder effect.
- **`thread_type=slice`** moves the decoding to the core thread (about 610 ms) and saves nothing.
- **`vd-lavc-skipframe=nonref`, 30 fps cap:** 15 to 19% less worker CPU. The VT decoding and
  `copyAttachments` time fall by about 40%; the render thread is unchanged. No picture is
  corrupted, since skipped pictures are never referenced. But the pictures that are left do not
  fall evenly on the 30 fps grid: 4.5% of the output pictures are off cadence in the synthetic
  clip and 30.8% (56 repeated pictures in 20 s) in the Workshop video. That is visible judder.
  mpv's drop counters stay at 0, so they do not show it. The cadence was found by matching the
  MD5 of each `fps=30` output picture to the source pictures with FFmpeg (`-skip_frame noref`).
- **`vd-lavc-skipframe=bidir`** also skips the B pictures that P pictures refer to in B-pyramid
  H.264: "Missing reference picture", PSNR down to 13.8 dB. It is unusable.

## Decision
1. The decoder thread count stays as it is: mpv's choice under `hwdec`, and `decoder_threads` in
   `crates/video/src/render_api.rs` for software decoding.
2. `vd-lavc-skipframe` stays at its default. Whether `nonref` judders depends on how each file
   was encoded, and that is only known after decoding it.

## Consequences
- The remaining cost lies in `VideoToolbox` IPC, IOSurface attachment reads and the render
  thread's `flushBuffer`, not in decoder options. Further work should look at those.
- `nonref` could come back as an opt-in power-saving choice, or after a check of the first GOPs'
  cadence. Either needs a new decision.
