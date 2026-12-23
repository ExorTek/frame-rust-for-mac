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
- REPORT Batch B: the host reads the cursor only when the runner asks for it
  (`DesktopHostConfig::enable_raw_mouse_input`): scene, Live2D, web and Music do, image and video
  do not. Hover and the pause check share one window list; hover reads it again only after the
  cursor moved and the last read is 250 ms old. The displays are listed again on
  `NSApplicationDidChangeScreenParametersNotification`, on a forced pause check, or every 3 s as a
  safety net. A still image does not read pause signals and waits 5 s between polls; a display
  change or a stop ends the wait early.
- REPORT Batch C: the pause signals react to notifications. The front app
  (`NSWorkspaceDidActivateApplicationNotification`), the Space
  (`NSWorkspaceActiveSpaceDidChangeNotification`), lock and unlock (`com.apple.screenIsLocked`,
  `com.apple.screenIsUnlocked`), Low Power Mode (`NSProcessInfoPowerStateDidChangeNotification`),
  the power source (`IOPSNotificationCreateRunLoopSource`), display sleep and wake and a wallpaper
  window's visibility (`NSWindowDidChangeOcclusionStateNotification`) end the worker's wait and
  read the signals at once. Lock, power and the front app are otherwise read every 5 s as a safety
  net. Covering windows have no notification and are still read every 500 ms, and only when
  "pause on fullscreen" or "pause on maximized" is on.
- A sleeping display (`CGDisplayIsAsleep`) pauses like a locked session, under "pause when
  locked". A wallpaper window with no pixel on screen (`occlusionState` without `Visible`: a
  fullscreen Space, the screen saver, a sleeping display) pauses under "pause on fullscreen" or
  "pause on maximized", in addition to the covering-window check. Owner decision: both follow the
  existing settings, so a user who turns them off keeps sound and motion.
- Flip (Phase 10) mirrors the page root with a CSS `transform` in an init script, as on Windows.
  Cursor points are mirrored with it on macOS only, so effects drawn from cursor coordinates
  appear under the pointer.

## Consequences

- If macOS drops the lock key, the wallpaper keeps running while locked. The manual checklist
  covers it.
- Two apps in Split View do not pause the wallpaper: neither covers the display alone.
- The occlusion state of a desktop-level window is relied on as AppKit documents it for any
  window; it is checked on macOS 14 and 15 in the manual checklist. If it never reports hidden,
  display sleep still pauses through `CGDisplayIsAsleep`.
- A web wallpaper is a folder. A lone `.html` file is refused, because serving it would expose
  its parent folder to the page.
- Page navigation is not restricted, as on Windows: a page can already load remote content. New
  windows are denied.
- With a flipped page, DOM hit testing uses the mirrored point: a hover or click lands on the
  element at the mirrored position, not the one under the pointer.
- Per-application rules, the all-monitors pause scope, audio and media listeners, and directory
  properties are not available on macOS yet.
