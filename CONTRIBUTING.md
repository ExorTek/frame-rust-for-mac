# Contributing to Frame Rust for macOS

Bug reports, rendering fixes and macOS improvements are welcome. This fork holds the macOS port of
[`aliumutidiz/frame-rust`](https://github.com/aliumutidiz/frame-rust) and contains only macOS code.
Windows and Linux changes belong upstream: open those issues and pull requests at
[aliumutidiz/frame-rust](https://github.com/aliumutidiz/frame-rust).

Upstream features, interface changes and platform-independent fixes (scenes, Live2D, shaders,
Workshop) reach the fork selectively, one `sync/upstream-*` pull request at a time
(`cargo xtask sync-upstream`, [ADR 0009](docs/adr/0009-macos-only-fork.md)). A fix that is not tied
to macOS is best sent upstream first, so both projects get it.

## Development setup

- **OS:** macOS 14.2 or later, on Apple Silicon or Intel.
- **Toolchain:** Xcode, Rust stable (edition 2024), and `meson`, `ninja` and `pkgconf` for the
  libmpv build (`brew install meson ninja pkgconf`, plus `nasm` on Intel).
- **libmpv:** `scripts/build-libmpv-macos.sh` builds the LGPL `libmpv.2.dylib` into
  `third_party/mpv/macos/` (needed for video and for `scripts/package-macos.sh`).
- **Checks:**

```sh
cargo xtask ci
```

`cargo xtask ci` runs `cargo fmt --all -- --check`, Clippy with `-D warnings` and the workspace
tests, after `check-removed` (no Windows or Linux paths tracked) and `check-platform` (no code
gated on the target operating system). CI runs the same on macOS only;
Windows and Linux are built and tested upstream.

### Dev mode

```sh
cargo xtask dev
```

`cargo xtask dev` builds `frame-ui` and `frame-tools` (debug) and starts `frame-ui` with
`FRAME_UI_DEV=1`. It polls `crates/` and rebuilds on a Rust change. It then stops the old app and
starts the new one. A failed build keeps the old app running. Arguments after `dev` go to
`frame-ui`.

With `FRAME_UI_DEV=1`, macOS debug builds read the web UI from the source tree in place of the
embedded copies: `crates/ui/assets/` and `crates/ui/src/macos/platform.{css,html,js}`. A CSS edit swaps the
styles without a reload. An HTML, JS or i18n edit reloads the page and loses the page state. Release
builds ignore the variable.

## Pull request workflow

- **Branch:** work on a `feat/...`, `fix/...` or `docs/...` branch in your fork and open the pull
  request against `main` of `ExorTek/frame-rust-for-mac`.
- **Larger changes:** comment on the issue first so work is not duplicated.
- **Stay up to date:** merge the latest `main` and run `cargo xtask ci` before opening or updating
  a pull request.
- **Allow maintainer edits:** keep *"Allow edits by maintainers"* checked.

## Rules

- **License (`GPL-3.0-only`):** by submitting a pull request you agree that your contribution is
  licensed under `GPL-3.0-only`.
- **Clean room only:** write code from format notes and documentation; do not copy third-party code
  or disassemble or patch proprietary binaries.
- **No copyrighted assets:** never commit Wallpaper Engine assets, default shaders, Workshop
  wallpapers or proprietary SDK binaries. Keep local test files in gitignored folders.
- **Platform code:** this fork is macOS only ([ADR 0009](docs/adr/0009-macos-only-fork.md)). Put
  macOS logic in `macos/` modules, with small hooks in shared files. Do not add Windows or Linux
  code, and do not gate code on the target operating system (`cfg(target_os = ...)`,
  `cfg(windows)`, `cfg(unix)` or target tables in `Cargo.toml`): the fork builds for macOS only.
- **Unsafe and native handles:** every `unsafe` block needs a `// SAFETY:` comment (enforced by
  Clippy). Wrap native handles in RAII types with `Drop`.
- **Focused pull requests:** one fix or feature per pull request. For visual or UI changes, add a
  before/after screenshot.
