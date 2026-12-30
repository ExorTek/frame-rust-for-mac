# 0013: Web wallpaper hover through WebKit's own input on macOS

Status: accepted, 2026-12-29. Follow-up of the upstream v3.7.0 sync (`PLAN.md`, "v3.8.0";
upstream #248).

## Context
Upstream moved the Windows web hover to the browser's own input (`Input.dispatchMouseEvent`), so
that CSS `:hover`, `mouseover`/`mouseout` and `mouseenter`/`mouseleave` work. On macOS the
pointer reached a web wallpaper only through the shim: synthetic `pointermove`/`mousemove`, and
nothing at all if the page had no move listener. `:hover` and the enter/leave events never
fired, and nothing told the page when the pointer went over another app's window or onto another
display. The owner chose (2026-12-29) native `NSEvent`s into the `WKWebView`, after a spike, and
a leave when the pointer leaves the desktop or the display.

## Findings
Spike on macOS 27.3, with a synthetic page (`crates/web/fixtures/hover/`) in the desktop-level
wallpaper window (`setIgnoresMouseEvents(true)`, never key):
1. A plain `NSEventTypeMouseMoved` sent to the web view (`mouseMoved:`, also through
   `NSWindow.sendEvent`, after `mouseEntered:`, or with WebKit's `_simulateMouseMove:`) reached
   nothing: no `mouseover`, no `:hover`. Same with the desktop in view, and with the window's
   `isKeyWindow` forced to `YES` and a "did become key" notification (WebKit then reported the
   window active, still nothing).
2. The cause is in WebKit (`WebFrame::handleMouseEvent`): on macOS a mouse move with no button
   only updates the scrollbars of a page that is not active, unless a button is pressed.
3. The same point sent as `NSEventTypeLeftMouseDragged` (`mouseDragged:`) works: `:hover` (also
   inside a same-origin iframe), `mouseover`/`mouseout` and `mouseenter`/`mouseleave`, all with
   `isTrusted` true. The page sees `button` 0 and `buttons` 0 on `mousemove` and `-1`/`0` on
   `pointermove`, as for a real move: WebKit reads the buttons that are really down. No
   `mousedown`, `selectstart` or `dragstart` fires and no element becomes `:active`, because no
   press began.
4. The same event at a point outside the view ends the hover: `mouseleave`/`mouseout`, `:hover`
   cleared. Two events in one poll are merged by WebKit (the later one wins).
5. A `cursor: pointer` on a hovered element does not change the system cursor.
6. `+[NSEvent mouseEventWithType:...]` throws (an Objective-C exception Rust cannot catch) for
   `NSEventTypeMouseExited`; enter/exit events need their own constructor, so they are not used.

## Decision
- `WebWallpaperView::forward_mouse_move` with no button held sends a left-mouse-dragged
  `NSEvent` to the `WKWebView` at the window point (`crates/web/src/macos_host.rs`,
  `send_native`); the shim's synthetic move is only the fallback for a view without a window.
  The point is not mirrored for a flipped page: the flip is a CSS transform and WebKit's hit test
  follows it.
- Presses, releases, drags with the button held and the wheel stay on the shim, as before.
- `forward_mouse_leave` sends the same event at a point outside the view.
- `Pointer` (`crates/tools/src/macos.rs`) sends `PointerKind::Leave` in place of the one last
  move it sent when the pointer went over a window, and to the display the pointer moves away
  from. A display that holds a press hears of the leave after the release. A leave reaches a
  paused display too. Scenes, Live2D and Music treat a leave as that last move, as before.
- `objc2-app-kit` and `objc2-foundation` become macOS dependencies of `frame-web` (already in the
  workspace through `desktop-host` and `wry`; no new crate).

## Consequences
- Pages that style on `:hover` or listen for enter/leave behave as in Wallpaper Engine.
- WebKit treats each move as one that may start a drag and prepares for it; the cost is to be
  measured with the manual checklist ("macOS web hover").
- This depends on WebKit keeping the "button pressed" path for inactive pages. If a later macOS
  drops it, hover falls back to nothing (moves are lost, not wrong); the fixture page shows it.
