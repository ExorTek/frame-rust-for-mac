# 0014: macOS module layout

Status: accepted, 2026-12-30. `PLAN.md`, "Refactor: macOS module layout".

## Context
macOS code grew in three shapes: a `src/macos/` folder with a `mod.rs` (audio's `wasapi`,
desktop-host, video, widgets), `#[path = "macos/x.rs"]` mounts in shared files (ui, audio), and
flat `macos_*.rs` files next to the shared ones (tools, render, scene, web). The worker's
`crates/tools/src/macos.rs` held every wallpaper type in one file of about 3000 lines, and nine
`macos_*.rs` siblings were declared one by one in the shared `main.rs`.

## Decision
1. Each crate keeps its macOS code under `src/macos/`, mounted as one `macos` module from the
   crate root. A shared file gets one `mod macos;` line. It does not get one line per file.
   - tools: `macos/{mod, run, image, video, web, pointer, gpu, scene, live2d, wallpaper, music,
     audio, clone, frame_clock, free_memory, play, repeat, span, widgets}.rs`. `mod.rs` only
     declares the modules and re-exports the `cmd_run_*` entry points that `main.rs` calls.
   - render: `macos/{live2d, span}.rs` (`frame_render::macos::span`).
   - scene: `macos/{paths, project}.rs` (`frame_scene::macos::paths`). `project` is compiled on
     every target, because `project.rs` re-exports `MAX_PROJECT_JSON_BYTES` and `is_inside_dir`
     on every target. So the `macos` module itself is not gated; `paths` is.
   - web: `macos/host.rs`; the crate root still re-exports `WebWallpaperConfig` and
     `WebWallpaperView`.
2. A `#[path]` mount stays where the macOS file stands in for an upstream module name (audio
   `media` and `wasapi`), or where it must be a child of a shared module to reach that module's
   private items (ui `app.rs` children: `widgets_tab`, `steam_app`, `settings_app`, `app_mac`;
   `protocol.rs`: `widget_previews`; `updater.rs`: `macos`). The ui and audio crate-root
   mounts already point into `macos/` and are left as they are.
3. The tools split is by wallpaper type over the shared pieces: `run` (options, host, run loop),
   `gpu` (surfaces, device-loss recovery, display targets), `pointer` (cursor and clicks for web
   pages). Items another module needs are `pub(super)`; the rest stay private. Tests move with
   the code they test.
4. Not split now, kept as later candidates: widgets `macos/render.rs` (2462 lines) and
   `macos/host.rs` (2185) mirror upstream's `win/` API so that upstream widget changes port
   file by file; ui `macos/steam.rs` (1471), audio `macos/media.rs` (1389), ui
   `macos/static_wallpaper.rs` (1194).

## Consequences
- No behaviour change: same items, same tests (878 before and after), only paths and
  visibility.
- Upstream syncs: shared files changed only in fork-added lines (module declarations and
  `macos_*` paths). The upstream `cfg(windows)`/`cfg(target_os = "linux")` hunks are untouched
  (ADR 0009). The fork's macOS files do not exist upstream, so moving them adds no merge
  conflict.
- `PLAN.md` history entries and older ADRs keep the old `macos_*.rs` paths.
