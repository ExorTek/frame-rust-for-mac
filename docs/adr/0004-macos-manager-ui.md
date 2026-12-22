# ADR 0004: macOS manager UI without new crates

## Status
Accepted (Phase 3).

## Context
The manager UI was written for Win32 and WebView2. The port must not change Windows behavior and
should not add dependencies.

## Decision
- macOS modules live in `crates/ui/src/macos/` and expose the same API as the Windows modules;
  `#[cfg_attr(..., path)]` picks one, so `app.rs` is shared.
- Window, menu bar item and file panels use `objc2-app-kit`; hotkeys use Carbon
  `RegisterEventHotKey` (no permission prompt); autostart is a per-user `LaunchAgent`.
- Single instance is a locked file plus a Unix datagram socket.
- Workers report readiness with a `frame-ready` line on stdout and exit when their stdin pipe
  closes. This replaces named events and the Job Object.
- The web assets stay written for Windows. macOS rewrites the origin and a few labels when serving
  them and adds `macos.css` to hide controls that do not work yet.

## Consequences
- No `tray-icon`, `global-hotkey` or `rfd`.
- Video tiles have no generated thumbnail: the bundled `libmpv` has no image encoder.
- The `LaunchAgent` stores the current executable path; packaging (Phase 8) changes that path.
- Online sources, YouTube import and update checks are off on macOS.
