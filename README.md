<p align="center">
  <a href="https://github.com/ExorTek/frame-rust-for-mac/releases/latest"><img src="docs/assets/hero.webp" alt="Six desktops, one after another: an enchanted forest with glass widgets, a cafe at night with a nixie clock, a field of red flowers with paper scenes, a cable car over city lights, a blue night with thin white lines, and a cat at a window" width="100%" /></a>
</p>

<h1 align="center">Frame Rust for macOS</h1>

<p align="center">
  Live wallpapers and desktop widgets for macOS on Apple Silicon and Intel, written in Rust.<br />
  It plays the Wallpaper Engine scenes you already have. Free and open source.
</p>

<p align="center">
  <a href="https://github.com/ExorTek/frame-rust-for-mac/releases/latest/download/frame-rust-macos-universal.dmg"><img src="https://img.shields.io/badge/Download%20for%20macOS-Apple%20Silicon%20%26%20Intel-2ea043?style=for-the-badge&logo=apple&logoColor=white" alt="Download for macOS (Apple Silicon and Intel)" height="46" /></a>
</p>

<p align="center">
  <a href="https://github.com/ExorTek/frame-rust-for-mac/releases"><img src="https://img.shields.io/github/v/release/ExorTek/frame-rust-for-mac?include_prereleases&style=flat-square&color=30363d&labelColor=30363d&label=version" alt="Latest version" /></a>
  <a href="https://github.com/ExorTek/frame-rust-for-mac/releases"><img src="https://img.shields.io/github/downloads/ExorTek/frame-rust-for-mac/total?style=flat-square&color=30363d&labelColor=30363d&label=downloads" alt="Total downloads" /></a>
  <img src="https://img.shields.io/badge/macOS%2014.2%2B-universal-30363d?style=flat-square&logo=apple&logoColor=white" alt="macOS 14.2 or newer, universal (Apple Silicon and Intel)" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/GPL--3.0-30363d?style=flat-square" alt="GPL-3.0 licence" /></a>
  <a href="https://github.com/ExorTek/frame-rust-for-mac/stargazers"><img src="https://img.shields.io/github/stars/ExorTek/frame-rust-for-mac?style=flat-square&color=30363d&labelColor=30363d&logo=github" alt="GitHub stars" /></a>
  <a href="https://github.com/aliumutidiz/frame-rust"><img src="https://img.shields.io/github/v/release/aliumutidiz/frame-rust?style=flat-square&color=30363d&labelColor=30363d&label=upstream" alt="Upstream: aliumutidiz/frame-rust" /></a>
  <a href="https://rustyard.store/apps/frame-rust/"><img src="https://rustyard.store/badge.svg" alt="Listed on Rustyard" /></a>
</p>

Pick a wallpaper, apply it, and it takes over the desktop. The scenes are drawn by Frame Rust itself, with `wgpu` on Metal, videos decode with VideoToolbox and web wallpapers run in `WKWebView`. [Credits](#wallpapers-shown)

> **On Windows or Linux?** Use the original project, [frame-rust](https://github.com/aliumutidiz/frame-rust): Windows installers are on its [Releases](https://github.com/aliumutidiz/frame-rust/releases/latest), Linux (experimental) starts with its [Linux guide](https://github.com/aliumutidiz/frame-rust/blob/main/docs/linux/USER_GUIDE.md), and Windows or Linux issues go to [its issue tracker](https://github.com/aliumutidiz/frame-rust/issues).

> [!IMPORTANT]
> **Intel Macs:** supported for now, but likely only until 2027. Apple dropped Intel in macOS 27 and GitHub removes its Intel Mac build machines in 2027; see [Requirements](#requirements).

## Your wallpapers

If you own Wallpaper Engine, sign in with Steam once and your Workshop items come to the Mac: Wallpaper Engine is not on Steam for Mac, so Frame Rust downloads them itself. Scenes keep their particles, puppets, 3D models, scripts and sound. Without Steam, videos, pictures, web pages, Live2D models and the Music wallpaper work on their own.

<p align="center">
  <img src="docs/assets/pages.webp" alt="The library, Discover, Now Playing, displays and settings pages of Frame Rust" width="100%" />
</p>

You can try a wallpaper on the real desktop before keeping it; after a minute it goes back by itself. Each display can have its own, or one can play on all of them. Playlists change them on a timer, and the new one fades in over the old. While music plays in Music, Spotify or YouTube Music, the Music wallpaper shows the cover, the track and a visualizer that follows the sound. With **Match desktop picture** on, the desktop picture and the lock screen show a still of the live wallpaper, and your own picture comes back when you quit.

The menu bar item has a preview, a row of playback buttons, the speed, your recent wallpapers and playlists. The window takes its colour from whatever is playing. (The pictures on this page come from upstream and were taken on Windows; the Mac app looks the same.)

<details>
<summary>What it can play, in detail</summary>

| Type | On macOS |
| --- | --- |
| **Scene (2D and 3D)** | Wallpaper Engine `.pkg`, `.tex` and `.mdl` assets: multi-pass effects, particles, puppet warp, 3D models, SceneScript, cursor and click input, audio reactivity and now-playing info |
| **Video and pictures** | `MP4`, `MKV`, `WebM`, `MOV`, `AVI`, `GIF`, `PNG`, `JPG`, `WebP` through a bundled LGPL `libmpv` with VideoToolbox decoding; alignment modes and `0.25x`-`2.0x` speed |
| **Web** | HTML/JS wallpapers with Wallpaper Engine's web API: properties, audio spectrum, media info, cursor input, FPS cap |
| **Live2D** | Cubism 3, 4 and 5 (`.model3.json`, or a dropped `.zip`/`.7z`) with masks, physics, idle motions and cursor tracking |
| **Music** | A now-playing wallpaper with cover, track info, buttons and a visualizer, over the built-in background or your own picture |

**Not on macOS yet:** application (`.exe`) wallpapers, video layers inside scenes, scene memory release, other online sources, YouTube import.

</details>

<p align="center">
  <img src="docs/assets/now-playing.webp" alt="The Now Playing wallpaper with cover, track, progress and visualizer" width="820" />
</p>

## Your desktop

There are 119 widgets: clocks, weather, music players, calendars and system meters. They are drawn after real things, so a pilot's watch, a till receipt and a neon sign can hang on the same wall.

<p align="center">
  <img src="docs/assets/widgets.webp" alt="Seventeen of the widgets on a desert at night: a pilot's watch, a turntable, a nixie clock, a tear-off calendar, an enamel street sign, a cassette, a floating pixel island, a receipt and more" width="100%" />
</p>

Move them around on a picture of your desktop, change their colours and typefaces, or write one yourself: a widget is a folder with [one JSON file](docs/widgets/FORMAT.md), and saving it updates the desktop. On the Mac they sit above the desktop icons and below your windows, on every Space, and glass widgets use the Liquid Glass of macOS 26.

## And then it gets out of the way

A wallpaper should not cost you a game or an hour of battery. It pauses when a window covers it, when the screen is locked, on battery or in Low Power Mode, while other audio plays, or for the apps you pick, as you set it. Closing the window frees the whole interface; only the wallpaper and the menu bar item stay.

Videos keep to the frame-rate setting, and a video with no Retina detail is not drawn at Retina size. A 1080p60 video capped at 30 fps uses about 40% less CPU and a quarter of the drawing memory. The menu bar item shows the real cost as a share of the whole Mac, as Activity Monitor does.

Per wallpaper you set alignment, speed, flips, volume, its properties and your own music. Hide the desktop icons when idle, start at login, and use global hotkeys (`Control-Option-P` pause, `Control-Option-M` mute, `Control-Option-N` next).

There is no account, no telemetry and nothing to pay for. The interface speaks English, Turkish, Spanish, Arabic, Persian, Russian and Simplified Chinese.

## Download

### Requirements

- macOS 14.2 or later, on Apple Silicon or Intel.
- Intel Macs: supported for now. Apple dropped Intel in macOS 27, Homebrew no longer builds Intel bottles, and GitHub Actions removes its Intel macOS runners in 2027, so Intel builds may end then. The Intel build will then be cross-compiled on Apple Silicon or dropped; the release notes will say which.
- Steam Workshop scenes need a Steam account that owns Wallpaper Engine. Everything else works without Steam.

### Install

1. Download [`frame-rust-macos-universal.dmg`](https://github.com/ExorTek/frame-rust-for-mac/releases/latest/download/frame-rust-macos-universal.dmg) from [Releases](https://github.com/ExorTek/frame-rust-for-mac/releases), open it and drag **Frame Rust** into **Applications**. The same app runs natively on Apple Silicon and Intel.
2. Open Frame Rust. The app is not notarized by Apple, so macOS shows **"Frame Rust.app" Not Opened**. Click **Done** (not Move to Trash).
3. Open **System Settings > Privacy & Security**, scroll down to the Frame Rust message, click **Open Anyway** and confirm with your password or Touch ID. Click **Open Anyway** once more in the next dialog.

   Or, in Terminal: `xattr -dr com.apple.quarantine "/Applications/Frame Rust.app"`

This is needed once per new version. Optional check: `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` and `gh attestation verify frame-rust-macos-universal.dmg --repo ExorTek/frame-rust-for-mac`. Each release also carries the same file as `frame-rust-<version>-macos-arm64.dmg`, the name that versions up to 3.5.0 update from.

### Updating

Frame Rust checks [Releases](https://github.com/ExorTek/frame-rust-for-mac/releases) at startup (turn it off in **Settings > Library and System**, or use **Check Now**). **Include pre-releases** also offers test builds. When an update is found:

1. Click **Download & Open**. The disk image is saved to `~/Downloads`, checked against `SHA256SUMS-macos.txt` from the same release and opened in Finder, and Frame Rust quits. A download whose checksum does not match is deleted.
2. Drag the new **Frame Rust** into **Applications**, replacing the old one. Nothing is replaced automatically.
3. Open it as in Install, step 3. Each build has a new ad-hoc signature, so macOS asks for **Open Anyway** and may ask for the permissions below again.

Builds before `v2.5.3-mac.1` were named `frame-rust.app`; delete that copy after the first launch of the new one, which moves "start at login" to the new app.

### Permissions

Asked only when a feature needs them:

- **Audio recording:** audio-reactive scenes, web wallpapers and the Music visualizer read system audio. Nothing is recorded or sent.
- **Automation:** now-playing info and the Music wallpaper ask Music, Spotify and your browser (for the YouTube Music tab title).

### Steam Workshop

1. In **Settings > Library and System**, click **Sign in with Steam** and scan the QR code with the Steam Mobile App. Frame Rust never sees your password.
2. Your account must own Wallpaper Engine; otherwise Frame Rust links to its store page.
3. Use **Download** in Discover, or paste a Workshop ID or link. Scenes also need **Download Scene Files** once.

Frame Rust uses [DepotDownloader](https://github.com/SteamRE/DepotDownloader) (GPL-2.0), a separate program. It is downloaded on first use and checked against a pinned SHA-256; it is not bundled.

**Versions.** The fork has its own version line, tagged `v<x.y.z>` (a suffix such as `-rc1` marks a pre-release) ([ADR 0010](docs/adr/0010-fork-versioning.md)). Version 3.9.0, with Lively wallpapers, pasting pictures from the clipboard, Steam favorites from a public profile and video drawn through IOSurfaces ([ADR 0017](docs/adr/0017-macos-video-present-cost.md)), is based on upstream v3.9.0 (`3f93bfb`). Since 3.7.0 every release is one universal (Apple Silicon and Intel) build.

**How this fork relates to upstream.** This repository contains only macOS code. Upstream develops Windows and Linux. From upstream the fork takes, selectively and by pull request, what is not tied to a platform: new features, interface changes, and scene, Live2D, shader and Workshop fixes. The macOS side lives here: the desktop host, Metal rendering, video, audio, the web host, packaging and the macOS-only fixes ([ADR 0009](docs/adr/0009-macos-only-fork.md)).

## Known limitations

- **Not every scene looks exactly like it does in Wallpaper Engine.** Shaders are translated to WGSL; some effects, custom shaders and lighting cases differ. 3D shadows and SSAO are simplified and can be turned off in Quality settings.
- **Live2D** supports Cubism 3 to 5 models only.
- **Signing:** the app is ad-hoc signed and not notarized (see Install).
- Found a wallpaper that looks wrong or does not load? [Open an issue](https://github.com/ExorTek/frame-rust-for-mac/issues) with its Workshop ID (or file type), your macOS version and a screenshot.

## Building from source

Needs Xcode, Rust stable (edition 2024), and `meson`, `ninja` and `pkgconf` (for example `brew install meson ninja pkgconf`), plus `nasm` on Intel.

```sh
scripts/build-libmpv-macos.sh       # LGPL libmpv from pinned sources -> third_party/mpv/macos/
scripts/package-macos.sh            # "dist/Frame Rust.app" and dist/frame-rust-<tag>-macos-<arch>.dmg (this Mac's architecture)
cargo xtask ci                      # fmt, clippy -D warnings (also for x86_64), tests
```

<details>
<summary>CLI (<code>frame-tools</code>) and workspace layout</summary>

```sh
cargo build --release -p frame-ui -p frame-tools

# Run a wallpaper directly
./target/release/frame-tools run-wallpaper <workshop-id-or-dir> --fps 30
./target/release/frame-tools run-video path/to/clip.mp4
./target/release/frame-tools run-live2d path/to/Model.model3.json --fps 30

# Render a scene off screen
./target/release/frame-tools render-scene <scene-dir> --out tests/output/cand.png --size 1920x1080
```

```text
crates/
├── desktop-host/  desktop windows, pause rules, cursor input (macos/)
├── pkg/           .pkg, .tex and .mdl parsers
├── scene/         project.json / scene.json, library scan, settings (macos/)
├── render/        wgpu renderer (Metal), GLSL -> WGSL, particles, puppets, 3D, Live2D (macos/)
├── script/        SceneScript sandbox (rquickjs)
├── audio/         Core Audio process taps, FFT, now playing (macos/)
├── mediaremote/   now-playing helper for macOS MediaRemote
├── video/         libmpv wrapper, OpenGL render API (macos/)
├── web/           WKWebView host and web API shim (macos/)
├── ui/            manager app, Workshop client (macos/)
├── widgets/       desktop widgets (macos/)
└── tools/         wallpaper worker and CLI (macos/)
xtask/             CI and upstream sync tasks
scripts/           libmpv build and app/DMG packaging
docs/adr/          macOS design decisions
```

This fork is macOS only: the Windows and Linux code from upstream is removed, and shared code is synced from upstream by pull request ([ADR 0009](docs/adr/0009-macos-only-fork.md)).

</details>

## The people behind it

Thanks to everyone who helped build the macOS port, and to [aliumutidiz](https://github.com/aliumutidiz) and the contributors of [frame-rust](https://github.com/aliumutidiz/frame-rust), which this fork is based on. To join in, see [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

<a href="https://github.com/ExorTek/frame-rust-for-mac/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=ExorTek/frame-rust-for-mac" alt="Contributors to frame-rust-for-mac" />
</a>

<a href="https://www.star-history.com/#ExorTek/frame-rust-for-mac&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=ExorTek/frame-rust-for-mac&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=ExorTek/frame-rust-for-mac&type=Date" />
    <img src="https://api.star-history.com/svg?repos=ExorTek/frame-rust-for-mac&type=Date" alt="Star history of frame-rust-for-mac" />
  </picture>
</a>

## Wallpapers shown

The artwork in the pictures belongs to its authors on Steam Workshop and, on the Discover page, on Wallhaven. It is shown only to illustrate what the app plays. No wallpaper is part of this repository or of the releases.

[Enchanted Forest](https://steamcommunity.com/sharedfiles/filedetails/?id=3020594952) · [Lofi Cafe](https://steamcommunity.com/sharedfiles/filedetails/?id=2370927443) · [Red flowers](https://steamcommunity.com/sharedfiles/filedetails/?id=3220033627) · [Teleférico](https://steamcommunity.com/sharedfiles/filedetails/?id=3852890802) · [Moonlight](https://steamcommunity.com/sharedfiles/filedetails/?id=3293156956) · [Stray Feline](https://steamcommunity.com/sharedfiles/filedetails/?id=3085606089) · [Desert at night](https://steamcommunity.com/sharedfiles/filedetails/?id=1960765686) · [Lonely Cat](https://steamcommunity.com/sharedfiles/filedetails/?id=3299228616) · [In The Early Morning Forest](https://steamcommunity.com/sharedfiles/filedetails/?id=1959836574) · the covers are cut from [this sea at night](https://steamcommunity.com/sharedfiles/filedetails/?id=3856530293)

If one of these is yours and you would rather not have it here, open an issue and it will be removed.

## License and disclaimer

- **License:** [GNU General Public License v3.0 (`GPL-3.0-only`)](LICENSE), as upstream. Copyright (C) 2026 frame-rust contributors; the macOS port in this fork is Copyright (C) 2026 ExorTek and is under the same license. Releases up to `v2.5.0` were `MIT OR Apache-2.0`; their notices are kept in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt).
- **Bundled libraries:** the app ships an LGPL-2.1-or-later `libmpv` (mpv and FFmpeg built without GPL parts) in `Frame Rust.app/Contents/Frameworks/`, with every license text in `Contents/Resources/licenses/`. Sources and versions are listed in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt); `scripts/build-libmpv-macos.sh` rebuilds it.
- **Clean room, no proprietary assets:** parsers and shader translation are written from independent format notes ([`docs/formats/`](docs/formats/)). No Wallpaper Engine assets or shaders and no Live2D Cubism SDK binaries are bundled.
- **Trademarks:** Frame Rust is an independent open-source project and is **not affiliated with, endorsed by, or associated with** Wallpaper Engine, Steam, Valve Corporation, Live2D Inc. or Apple Inc. macOS is a trademark of Apple Inc.
