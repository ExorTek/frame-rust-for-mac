# 0002: libmpv for video on macOS

Status: accepted, 2026-12-22.

## Decision
Use a dynamically loaded LGPL build of `libmpv`, bundled in the app.

- **Build from source** with `scripts/build-libmpv-macos.sh`: pinned commits, all dependencies
  static inside one `libmpv.2.dylib`, minimum macOS 14, no network protocols.
- **Render through the libmpv render API on OpenGL** (`NSOpenGLContext`, one render thread per
  display). mpv cannot embed into a foreign `NSView` by window id.
- Hardware decoding: `videotoolbox`, with mpv's software fallback (GIF is always software).

## Alternatives
- AVFoundation: no bundled library, but no webm or mkv and a separate code path.
- `media-kit/libmpv-darwin-build` prebuilt: mpv 0.36.0, FFmpeg 6.0, no GIF decoder.
- MPVKit prebuilt: static libraries only, so we would link the dylib ourselves anyway.

## Consequences
- The app bundle carries `libmpv` and the license texts of everything linked into it.
- Updating mpv, FFmpeg or a dependency is our job: bump the pinned commits.
- Remote stream URLs do not play on macOS while FFmpeg is built with `--disable-network`.
- OpenGL is deprecated by Apple; if it is removed, this path has to move to another API.
