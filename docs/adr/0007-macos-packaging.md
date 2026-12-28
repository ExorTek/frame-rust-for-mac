# 0007: macOS app bundle, ad-hoc signing and release tags

Status: accepted.

## Decision
- `scripts/package-macos.sh` builds `Frame Rust.app` and a DMG with tools that ship with macOS and
  Xcode only (`sips`, `iconutil`, `plutil`, `codesign`, `hdiutil`).
- Bundle layout:
  - `Contents/MacOS/frame-rust` (the `frame-ui` binary, renamed as on Windows).
  - `Contents/Helpers/frame-tools`, the worker (since 2026-12-27; it was beside the manager). The
    supervisor looks there first. A binary in `Contents/MacOS` runs as the app itself: it has the
    app's bundle id and name. As an accessory app the worker became the active app after each
    Apply, which took key status from the manager window. As a prohibited app (it is one now) its
    windows stayed off screen. In `Contents/Helpers` it runs as a plain tool.
  - `Contents/Frameworks/libmpv.2.dylib`, which `crates/video` already looks for.
  - `Contents/Resources/`: `AppIcon.icns` (from the 256 px `logo.png`), `LICENSE`,
    `THIRD_PARTY_NOTICES.txt` and the libmpv `licenses/` folder.
  - `Contents/Info.plist` starts from `crates/ui/macos-info.plist`, the same file embedded in both
    binaries, so the bundle id and usage strings have one source.
- Signing is ad hoc (`codesign --sign -`), inside out: dylib, worker, then the app. No hardened
  runtime, no notarization.
- Release tags are `v<upstream version>-mac.<N>[-suffix]`. The version must equal the workspace
  version. `CFBundleShortVersionString` is the upstream version, `CFBundleVersion` is
  `<version>.<N>`.
- `.github/workflows/release-macos.yml` builds one app per architecture on these tags, natively on
  `macos-latest` (arm64) and `macos-26-intel` (x86_64), with `scripts/package-macos.sh --app-only`.
  `scripts/merge-universal-macos.sh` joins every Mach-O (app, worker, libmpv, MediaRemote dylib)
  with `lipo -create`, signs the result again, attests it and
  publishes a prerelease. libmpv is built by `scripts/build-libmpv-macos.sh` in CI and cached by the
  script's hash. `release.yml` skips its Windows job for `-mac.` tags.

## Alternatives
- Developer ID signing and notarization: needs a paid Apple account; out of scope for v1.
- `cargo-bundle` or `create-dmg`: new tools for a few lines of shell.
- Download a prebuilt libmpv (MPVKit, libmpv-darwin-build): the pinned script keeps the LGPL
  configuration and the license files under our control.

## Consequences
- Gatekeeper blocks the first launch; users click **Open Anyway** or remove the quarantine flag.
- The ad-hoc identity changes with every build, so macOS may ask for the audio recording and
  Automation permissions again after an update.
- Replacing `libmpv.2.dylib` inside the app (LGPL) breaks the signature; the user re-signs ad hoc.
- A hosted runner may stay queued; the release then waits for capacity.
- Since v3.6.0 there is one universal DMG (about twice the arm64 size), published as
  `frame-rust-macos-universal.dmg` (a stable name for `releases/latest/download/`) and, the same
  file, as `frame-rust-<tag>-macos-arm64.dmg`, the name installs up to v3.5.0 update from.
  `SHA256SUMS-macos.txt` lists both. A release is published only when both architectures build.
- Separate per-architecture DMGs (PR #53) were rejected for one download for everyone; its
  per-architecture build steps are kept. Rust code picks per-architecture values with
  `cfg(target_arch)` (DepotDownloader, ADR 0008); each slice carries its own.
- `cargo xtask ci` runs Clippy for `x86_64-apple-darwin` too, so the Intel half is checked before a
  release.
