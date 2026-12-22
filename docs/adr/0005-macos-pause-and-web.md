# ADR 0005: macOS pause signals and web wallpapers

Status: accepted (2026-12-22)

## Context

Phase 4 needs pausing for fullscreen apps, battery and a locked session, plus web wallpapers.
The manager UI must not depend on Screen Recording or Accessibility permission for either.

## Decision

- Covering windows come from `CGWindowListCopyWindowInfo` (layer 0, bounds only). Each monitor is
  evaluated on its own with the shared `evaluate_pause_states`, in global points.
- Lock state reads `CGSSessionScreenIsLocked` from `CGSessionCopyCurrentDictionary`. Apple does not
  document the key.
- "Battery Saver" maps to Low Power Mode. Battery power comes from
  the IOKit providing-power-source type.
- Web wallpapers use a `wry` `WKWebView` in its own module (`frame-web/src/macos_host.rs`), served
  over `frame://localhost/`. Requests that resolve outside the wallpaper folder are refused.
- The cursor is polled and forwarded to the page as DOM events.
- Flip (Phase 10) mirrors the page root with a CSS `transform` in an init script, as on Windows.
  Cursor points are mirrored with it on macOS only, so effects drawn from cursor coordinates
  appear under the pointer.

## Consequences

- If macOS drops the lock key, the wallpaper keeps running while locked. The manual checklist
  covers it.
- Two apps in Split View do not pause the wallpaper: neither covers the display alone.
- A web wallpaper is a folder. A lone `.html` file is refused, because serving it would expose
  its parent folder to the page.
- Page navigation is not restricted, as on Windows: a page can already load remote content. New
  windows are denied.
- With a flipped page, DOM hit testing uses the mirrored point: a hover or click lands on the
  element at the mirrored position, not the one under the pointer.
- Per-application rules, the all-monitors pause scope, audio and media listeners, and directory
  properties are not available on macOS yet.
