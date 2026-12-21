# 0002: libmpv for video on macOS

Status: accepted, 2026-12-22. The build source is chosen by the Phase 2 spike.

## Decision
Use a dynamically loaded LGPL build of `libmpv`, bundled in the app.

## Alternative
AVFoundation: no bundled library, but no webm or mkv and a separate code path.

## Consequences
The app bundle carries `libmpv` and its dependencies, with their license notices.
