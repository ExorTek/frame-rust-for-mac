# Manual Test Checklists

Checks that need a real Mac: the desktop, displays, the GPU, Core Audio, Automation permissions
and the signed app. Run them from Terminal in the repository root on Apple Silicon or Intel (macOS 14 or
later) and mark each item Pass or Fail. Windows and Linux are tested upstream
([`aliumutidiz/frame-rust`](https://github.com/aliumutidiz/frame-rust)).

## macOS Phase 1: image wallpaper

Use any PNG, JPEG or WebP image. Add `--scale fit` or `--scale stretch` to check the other modes.

```sh
cargo run --release -p frame-tools -- run-image /path/to/image.png
```

### Checklist
- [x] **Behind icons**: desktop icons are in front of the image and can be clicked, dragged and right-clicked.
- [x] **No Dock icon**: the process does not appear in the Dock or in Cmd+Tab.
- [x] **All displays**: every display shows the image at full size, including one left of or above the primary.
- [x] **Spaces**: the image stays in place when switching Spaces.
- [x] **Mission Control and Show Desktop**: the image does not move or appear as a window.
- [x] **Stage Manager**: with Stage Manager on, the image stays behind everything.
- [x] **Fullscreen**: enter and leave a fullscreen app; the image is still there. Also start the command from a fullscreen Space.
- [x] **Hotplug and resolution**: plug and unplug a display and change the resolution; the windows follow.
- [x] **Sleep and lock**: after wake and unlock the image is still shown.
- [x] **Idle cost**: Activity Monitor shows about 0% CPU and GPU while nothing changes.
- [x] **Exit**: Ctrl-C restores the system wallpaper.

---

## macOS Phase 2: video and GIF

Build `libmpv` once (needs Xcode, `meson`, `ninja`, `pkgconf`), then play your own files.

```sh
./scripts/build-libmpv-macos.sh
cargo run --release -p frame-tools -- run-video /path/to/video.mp4
```

Add `--unmute` for sound and `--scale fill|fit|stretch|center` to check the modes.

### Checklist
- [x] **Formats**: an mp4, a webm, an mkv and a GIF of your own each play.
- [x] **Loop**: playback restarts without a black frame or a stall.
- [x] **Behind icons**: desktop icons stay in front and can be used.
- [x] **All displays**: each display plays the file, sharp on Retina.
- [x] **Sound**: with `--unmute`, sound comes from one player only (no echo).
- [x] **Scale modes**: `fill`, `fit`, `stretch` and `center` look as named.
- [x] **Spaces, Mission Control, fullscreen**: playback stays behind everything and resumes.
- [x] **Hotplug and resolution**: plug and unplug a display, change the resolution.
- [x] **Sleep and lock**: playback continues after wake and unlock.
- [x] **Cost**: note CPU and memory in Activity Monitor for a 1080p and a 4K file.
- [x] **Exit**: Ctrl-C restores the system wallpaper.

---

## macOS Phase 3: manager UI, tray, autostart, hotkeys

Build `libmpv` first (see Phase 2), then:

```sh
cargo build --release -p frame-tools -p frame-ui
./target/release/frame-ui
```

### Checklist
- [x] **Window**: it opens, has a Dock icon, and Cmd+C/V/A work in the search box.
- [x] **Import**: add an image, a video and a GIF with "Import", and drop one file onto the window.
- [x] **Folder dialog**: "Link Library Folder" opens a folder panel and the folder is scanned.
- [x] **Apply**: each of the three plays behind the icons; switching shows no black gap.
- [x] **Kept after restart**: choose Exit in the menu bar, start again; the same wallpaper returns.
- [x] **Per display**: with two displays, give each its own wallpaper.
- [x] **Close to menu bar**: the red button and Cmd+Q close the window; the Dock icon goes and the wallpaper stays.
- [x] **Menu bar**: Open, Next, Pause/Resume, Mute/Unmute, Reload and Exit work; labels follow the state and language.
- [x] **Hotkeys**: Ctrl+Option+P, M and N work while another app is focused.
- [x] **Second launch**: starting `frame-ui` again shows the first window and exits.
- [x] **Autostart**: enable "Start at login", log out and in; the app starts in the menu bar. Disable it and check that `~/Library/LaunchAgents/io.github.exortek.frame-rust.plist` is gone.
- [x] **Crash cleanup**: force quit `frame-ui`; no `frame-tools` process is left.
- [x] **Hidden controls**: no Discover, YouTube, update, pause-rule or app-rule controls are shown.
- [x] **Idle cost**: note CPU of `frame-ui` with the window open and closed.

---

## macOS Phase 4: web wallpapers and pause rules

Build as in Phase 3, then import a web wallpaper folder (`project.json` + `index.html`) and apply it.
Keep the desktop visible for the first group. Watch CPU and GPU in Activity Monitor.

### Checklist
- [x] **Web wallpaper**: it animates behind the icons; images, fonts, video and WebGL load.
- [x] **Mouse**: hover effects follow the cursor; a click on empty desktop reaches the page. Clicks on
  other apps, the Dock and the menu bar do not.
- [x] **Properties**: changing a property in the manager and applying it shows on the desktop.
- [x] **Sound**: with two displays, a page with audio is heard once. Mute silences it.
- [x] **Fullscreen**: a fullscreen app pauses video and web wallpapers on that display only,
  including the built-in display with a camera housing.
- [x] **Maximized**: a window filling the space above the Dock pauses; turning the setting off resumes.
- [x] **Lock**: playback and sound stop on the lock screen and resume after unlock.
- [x] **Low Power Mode**: with "Pause on Battery Saver" on, turning it on pauses.
- [x] **Battery**: with "Pause on battery power" on, unplugging pauses and plugging in resumes.
- [x] **Paused cost**: about 0% CPU and GPU for `frame-tools` and its web content processes.
- [x] **Hotplug**: plug and unplug a display while a web wallpaper runs.

---

## macOS Phase 5: scene wallpapers

Put scene folders under `tests/fixtures/scene/` and the Wallpaper Engine `assets` folder at
`tests/fixtures/we-assets/` (both gitignored).

```sh
cargo run --release -p frame-tools -- render-scene tests/fixtures/scene/2407172811 \
  --we-assets tests/fixtures/we-assets --out tests/output/2407172811.png
cargo run --release -p frame-tools -- run-scene tests/fixtures/scene/2407172811 \
  --we-assets tests/fixtures/we-assets
```

Acceptance scenes: `2407172811`, `2447397404`, `3085606089`. Scene sound, audio
reactivity and media metadata are not fed on macOS yet.

For the manager, build both binaries, start `frame-ui`, set **Settings > Wallpaper Engine assets
folder** to `tests/fixtures/we-assets`, then use **Import** and pick a scene's `scene.pkg`.

```sh
cargo build --release -p frame-tools -p frame-ui
./target/release/frame-ui
```

### Checklist
- [x] **Offscreen**: each scene renders a PNG that matches its Wallpaper Engine screenshot.
- [x] **Live**: each scene animates behind the desktop icons on every display.
- [x] **Cursor**: cursor-reactive effects follow the mouse.
- [x] **Pause**: fullscreen, lock and battery pause the scene; paused CPU and GPU are about 0%.
- [x] **Manager**: a scene can be imported, applied and is restored after restart.
- [x] **Hotplug**: plug and unplug a display while a scene runs.

---

## macOS Phase 6: Live2D wallpapers

Put a Cubism 3/4/5 model (`.model3.json`, `.moc3`, textures, motions) under
`tests/fixtures/live2d/` (gitignored).

```sh
cargo run --release -p frame-tools -- render-live2d tests/fixtures/live2d \
  --out tests/output/live2d.png
cargo run --release -p frame-tools -- run-live2d tests/fixtures/live2d
```

For the manager, build both binaries, start `frame-ui`, then use **Import** and pick the model's
`.model3.json` file.

### Checklist
- [x] **Offscreen**: the PNG shows the whole model with correct masks and no missing parts.
- [x] **Live**: the model animates behind the desktop icons on every display.
- [x] **Cursor**: head and eyes follow the mouse.
- [x] **Click**: a click on the empty desktop over the model plays a tap motion, if it has one.
- [x] **Pause**: fullscreen, lock and battery pause the model; paused CPU and GPU are about 0%.
- [x] **Manager**: a model can be imported with a preview, applied and is restored after restart.
- [x] **Hotplug**: plug and unplug a display while a model runs.

---

## macOS Phase 7: audio reactivity and now playing

Needs macOS 14.2 or later. Build both binaries (`cargo build --release -p frame-tools -p frame-ui`)
and use an audio-reactive scene or web wallpaper that also shows the track. The first use asks for
the audio recording and Automation permissions; when started from a terminal, macOS asks on behalf
of the terminal.

```sh
cargo run --release -p frame-tools -- probe-audio --seconds 10
cargo run --release -p frame-tools -- run-wallpaper <wallpaper>
```

### Checklist
- [x] **Probe**: with music playing the peaks move, without it they fall to zero.
- [x] **Scene**: an audio-reactive scene moves with the music.
- [x] **Web**: an audio-reactive web wallpaper moves with the music.
- [x] **Music**: title and artist appear and follow track changes and pause.
  Track artwork is not delivered to web or scene wallpapers.
- [x] **Spotify**: title and artist appear.
- [x] **YouTube Music**: the tab title appears, in each browser you use.
- [x] **Denied**: with recording permission off, the manager shows the hint once.
- [x] **Mute**: with the setting on, a video or web wallpaper with sound goes silent while another
  app plays, and returns about two seconds after it stops.
- [x] **No self-mute**: a wallpaper with sound never mutes itself, also with two displays.
- [x] **Pause**: fullscreen, lock and battery stop the wallpaper; CPU and GPU are about 0%.

---

## macOS Phase 7b: Music wallpaper

Needs macOS 14.2 or later. Build both binaries (`cargo build --release -p frame-tools -p frame-ui`).
The first use asks for the Automation permission, and with the visualizer on also for audio
recording. Open the manager's **Music** tab and apply, or run:

```sh
cargo run --release -p frame-tools -- run-music
```

The buttons react to a click on the empty desktop. If macOS is set to reveal the desktop on a
wallpaper click, the windows also move aside.

### Checklist
- [ ] **Apply**: **Apply to Desktop** shows the wallpaper; it is restored after restarting the manager.
- [ ] **Music**: cover, title, artist, album and progress appear and follow track changes and pause.
- [ ] **Spotify**: title and artist appear, with the placeholder instead of a cover.
- [ ] **YouTube Music**: the tab title appears and there are no buttons.
- [ ] **Buttons**: previous, play/pause and next work for Music and Spotify.
- [ ] **Covered**: a click on a window above a button does not control the player.
- [ ] **Visualizer**: all three styles move with the music; turned off, there is no audio permission
  prompt.
- [ ] **Settings**: backdrop, source and the show/hide toggles take effect on the running wallpaper.
- [ ] **Text**: Turkish and other non-ASCII titles are drawn correctly.
- [ ] **Web artwork**: a web wallpaper with a media thumbnail listener shows the Music cover and
  colors, and drops them on a track without a cover.
- [ ] **Pause**: fullscreen, lock and battery stop the wallpaper; CPU and GPU are about 0%.
- [ ] **Displays**: two displays both draw; plugging and unplugging one works.

### MediaRemote (2026-12-27, ADR 0003)
Packaged app; `pgrep -fl frame_mediaremote_run` shows the perl helper under the worker.
- [x] **YouTube Music web app**: cover, title, artist and progress appear, the source reads
  "YouTube Music", and play/pause and next work. 2026-12-27, one display, Chrome web app.
- [ ] **YouTube Music tab**: the same with a `music.youtube.com` tab in Chrome or Safari.
- [ ] **Plain video**: a YouTube video in a Chrome tab, with no YouTube Music tab, reads "Chrome".
- [ ] **Spotify**: the cover appears; the buttons work.
- [ ] **Music**: the cover appears; the buttons work.
- [ ] **Exclude browsers**: with browsers excluded, a browser source shows nothing.
- [x] **Fallback**: without `Contents/Frameworks/libframe_mediaremote.dylib` no perl helper starts
  and the AppleScript path runs. 2026-12-27.
- [x] **Exit**: stopping the worker ends the helper. 2026-12-27.

---

## macOS Phase 8: packaging and release

Build the DMG with `scripts/package-macos.sh` (needs `scripts/build-libmpv-macos.sh` first), or
download it from a `v<version>` release (`v<version>-mac.<N>` before ADR 0010). Test on a user account that has never run
frame-rust, so no settings, LaunchAgent or permission grants exist.

### Checklist
- [ ] **Checksum**: `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` passes next to the DMG.
- [ ] **Install**: the DMG shows `Frame Rust.app` and an `Applications` link; dragging works.
- [ ] **First launch**: macOS blocks it; **Open Anyway** in System Settings > Privacy & Security
  starts the manager. The app icon shows in Finder and the Dock.
- [ ] **Bundle**: `codesign --verify --deep --strict "/Applications/Frame Rust.app"` passes.
- [ ] **Types**: image, video (proves `Contents/Frameworks/libmpv.2.dylib` loads), GIF, web, scene,
  Live2D and Music each play on every display.
- [ ] **Pause**: a fullscreen app pauses the wallpaper; CPU and GPU are about 0%.
- [ ] **Autostart**: with autostart on, `~/Library/LaunchAgents` points at
  `/Applications/Frame Rust.app/Contents/MacOS/frame-rust`; the wallpaper returns after a new login.
- [ ] **Upgrade**: with an older `frame-rust.app` installed and autostart on, the first launch of
  `Frame Rust.app` points `~/Library/LaunchAgents/io.github.exortek.frame-rust.plist` at the new app.
- [ ] **Permissions**: the audio recording and Automation prompts name Frame Rust and show its
  usage text.
- [ ] **Own web audio**: a web wallpaper with sound does not mute itself with "mute when another app
  plays audio" on (ADR 0006 cache path inside the bundle).
- [ ] **Licenses**: `Contents/Resources` holds `LICENSE`, `THIRD_PARTY_NOTICES.txt` and `licenses/`.
- [ ] **Uninstall**: quitting and deleting the app leaves no running `frame-tools`.

### Memory (Activity Monitor, Memory column; 1 display unless noted)
Dropped (owner, 2026-12-23): the manager header shows worker memory (macOS Phase 14). One sample
row is kept; WebKit processes are not counted.
| State | frame-rust | frame-tools (each) |
|---|---|---|
| Manager open, no wallpaper | | — |
| Manager closed (menu bar only), image | | |
| Video 1080p | | |
| GIF | | |
| Web | | |
| Scene (3085606089, manager open) | 30.7 MB | 690.3 MB |
| Live2D | | |
| Music (visualizer on) | | |
| Video, 2 displays | | |

## macOS Phase 9: Steam Workshop (DepotDownloader)

Needs a Steam account with the Steam Mobile App; one that owns Wallpaper Engine, and if possible one
that does not.

### Checklist
- [ ] **First use**: **Sign in with Steam** downloads DepotDownloader into
  `~/Library/Application Support/frame-rust/depotdownloader` and shows a QR code.
- [ ] **QR sign-in**: scanning and approving in the Steam Mobile App closes the dialog; Settings shows
  "Signed in as <name>". No password field anywhere.
- [ ] **Not owned** (account without Wallpaper Engine): Settings and Discover show **Buy on Steam**,
  which opens the store page.
- [ ] **Browse**: Discover shows only the Steam Workshop; search, sort, pages and thumbnails work.
- [ ] **Download from the list**: **Download** on a video item shows progress, then the item is in
  Installed and plays. The percentage rises during the download of a large single-file video,
  in the Discover bar, the inspector and Settings.
- [ ] **Menu bar**: with **Keep running in the menu bar on close** on, closing the window keeps the
  wallpaper and the menu bar icon; **Open Frame Rust** reopens it. Off: closing quits.
- [ ] **Instant switches**: **Keep running in the menu bar on close** and **Enable global shortcuts** take effect
  without **Save & Apply** and keep their value after quitting and reopening.
- [ ] **Download by ID or link**: a `https://steamcommunity.com/sharedfiles/filedetails/?id=<id>` link
  and a bare ID both download; `abc` and other links show an error.
- [ ] **Signed out**: **Download** opens the QR dialog first, then downloads.
- [ ] **Web item**: a downloaded web item plays without the scene files.
- [ ] **Scene files**: **Download Scene Files** fills
  `.../frame-rust/steam/steamapps/common/wallpaper_engine/assets`, sets the assets folder, and a
  downloaded Workshop scene plays.
- [ ] **Restart**: after quitting and reopening, Download works without a new QR code.
- [ ] **Sign out**: after **Sign Out**, Download asks for a new QR sign-in.
- [ ] **Cancel**: closing the QR dialog or **Cancel** during a download leaves no `DepotDownloader`
  process (`pgrep DepotDownloader`), also when the download does not stop on its own within 5 s.
- [ ] **Sign out during a download**: **Sign Out** while a download runs; after the job ends,
  Download asks for a new QR sign-in.
- [ ] **Delete**: a downloaded item can be deleted from Installed.
- [ ] **STEAM_PATH**: `STEAM_PATH=~/WallpaperEngine` lists the items of that Steam-style folder.

## macOS upstream v3.0.0

Upstream v3.0.0 (`d5a396c`) merged on `sync/upstream-v3.0.0`.

### Checklist
- [x] **Look**: the window shows the blurred running wallpaper behind glass panes; Library,
  Discover, Now Playing and Settings read well and nothing overlaps.
- [x] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the Music
  wallpaper each start and show the "Applied" toast once.
- [x] **Try on desktop**: **Try** in the inspector plays the wallpaper with the Keep / Go back bar;
  **Go back** restores the previous wallpaper, **Keep** saves the new one, and the countdown goes
  back on its own.
- [x] **Browse Folder**: **Browse Folder** lists a folder of images and videos with previews; adding
  one puts it in the library. A dropped folder opens the same picker.
- [x] **Menu bar**: with two playlists, the menu shows **Next Playlist** and it switches playlist.
  Without playlists the item is gone.
- [x] **Hidden on macOS**: Settings shows no single decode, hide desktop icons or Quit card, and the
  inspector has no music row.
- [x] **Show in Finder**: **Open Folder** in the inspector selects the wallpaper folder in Finder.
- [x] **Steam Workshop**: a Workshop download still uses DepotDownloader and plays; an installed
  item shows **Try** in Discover.
- [x] **Earlier phases**: app rules with the running app picker (15b) and the update settings with
  pre-releases (15a) still work.

## macOS upstream v2.5.3

Upstream changes merged in `a36e09a` that touch the macOS build.

### Checklist
- [ ] **Video flip**: in the inspector of a video wallpaper, **Horizontal** and **Vertical** mirror the
  running video at once and keep their value after a restart (`render_api.rs` `create_core`
  sets `vf` and `hwdec=auto-copy`). A GIF mirrors the same way.
- [ ] **Image flip**: the same switches mirror an image wallpaper in Fill, Fit and Stretch.
- [ ] **Scene and web flip**: the same switches mirror a scene and a web wallpaper. Live2D shows no
  flip row.
- [ ] **Web cursor under flip**: on a flipped web wallpaper that draws at the cursor, the effect
  appears under the pointer with Horizontal, Vertical and both. Unflipped, nothing changes.
- [ ] **Workshop ID search**: in Discover, a bare ID and a
  `https://steamcommunity.com/sharedfiles/filedetails/?id=<id>` link each show exactly that item
  (`curl::post_form` to `GetPublishedFileDetails`); a word search still lists results.
- [ ] **Library ID search**: the same ID in the library search shows the installed item.
- [ ] **Applied toast**: choosing a wallpaper shows "Starting <title>…", then "Applied <title>" once
  the first frame is on the desktop; image, video, scene and web each show it once.
- [ ] **Switch hand-off**: switching between two wallpapers leaves no blank desktop, and within
  about 5 s only one `frame-tools` worker per display runs (`pgrep -fl frame-tools`). The old worker
  does not stay for the 60 s limit.
- [ ] **Failed switch**: switching to a broken video (a text file renamed to `.mp4`) shows an error
  and the previous wallpaper keeps running.

## macOS Phase 11: hardening and scene artwork

### Checklist
- [x] **Fast click**: a quick click on the empty desktop (press and release in under 30 ms, e.g. a
  trackpad tap) reaches a web wallpaper that reacts to clicks, a scene with `cursorDown` or
  `cursorClick`, a Live2D tap motion and the Music wallpaper buttons. A fast click on a Finder window
  or the Dock reaches none of them. No macOS permission prompt appears.
- [x] **Held click**: a slow press, drag and release behaves as before (web drag, scene buttons).
- [x] **Scene artwork**: a scene with a `mediaThumbnailChanged` script (for example
  `thisLayer.color = event.primaryColor;`) changes color when Music or Spotify moves to a track with
  another cover. A track with the same cover does not fire it again.
- [x] **`.moc3`**: the Haru fixture still loads with `frame-tools run-live2d tests/fixtures/live2d`.
- [x] **Symlinks**: in a copy of a scene folder, replace one texture with a symlink to a file outside
  the folder. The scene loads, and the texture is reported as missing. A symlink to a file inside the
  folder still works.
- [x] **`project.json` cap**: a wallpaper folder whose `project.json` is over 4 MiB shows the type
  inferred from its files (or is skipped), and the app does not hang.
- [x] **GPU device loss** (observe only; it cannot be forced): if `GPU device lost; rebuilding the
  renderer.` appears in the worker log, the wallpaper comes back within a second. After 3 losses
  within 60 s, the worker exits as before.
- [x] **Memory table**: dropped (owner, 2026-12-23, macOS Phase 14).

## macOS Phase 12: input polish, file safety, first test release

### Checklist
Passed (owner, 2026-12-23), except the memory table.
- [x] **Double and triple tap**: a quick double tap on the empty desktop reaches a web page as two
  `mousedown`/`mouseup`/`click` sequences (the shim does not send `dblclick`, as before). A triple
  tap gives three clicks to a scene with `cursorClick` or `cursorDown`. Many taps in a row never send more than three clicks per
  poll and never leave a button held.
- [x] **Press, release, press while dragging**: in a web page that draws while the button is held,
  press, drag, release and press again quickly. The first stroke ends and a new one starts; no
  stroke joins the two.
- [x] **Hover behind windows**: move the cursor over a Finder or Safari window that covers the
  wallpaper. A web page's hover effect and a scene's cursor effect stop near the window's edge and
  do not follow the cursor under it. Back on the empty desktop, they follow the cursor again. The menu
  bar and the Dock count as not on the desktop. A Live2D model stops following the cursor while it
  is over a window; Music wallpaper buttons do not highlight under a window.
- [x] **Window check cost**: with a web or scene wallpaper running, move the cursor around for
  30 s. Activity Monitor shows no CPU rise for the wallpaper process compared with Phase 11.
  With the cursor still, CPU is as before.
- [x] **Symlinks**: in a copy of a scene folder, replace a texture with a symlink to a file outside
  the folder; the texture is reported as missing. Do the same with `project.json` and the scene's
  `.pkg`: the item is refused or shown as invalid. A symlink to a file inside the folder still works.
- [x] **Release**: the owner pushes `v2.5.3-mac.1`. "Release (macOS)" finishes, the Windows job in
  `release.yml` is skipped, the prerelease holds the DMG and `SHA256SUMS-macos.txt`, and
  `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` and `gh attestation verify <dmg> --repo
  ExorTek/frame-rust-for-mac` pass. The DMG from the release installs and runs.
- [x] **Memory table**: dropped (owner, 2026-12-23, macOS Phase 14).
## macOS Phase 14: inspector polish, property labels, worker memory

### Checklist
Passed (owner, 2026-12-23).
- [x] **Turkish inspector**: Settings > Language > Türkçe; apply a wallpaper and select it. The apply
  button reads "Duvar Kağıdını Yeniden Uygula" on two lines; Durdur, the folder and the delete
  buttons stay inside the inspector. Narrow the window below 1080 px: still inside. In English the
  row looks as before (one line).
- [x] **Property labels**: a Workshop item with a scheme color shows "Scheme color" (English) and
  "Renk şeması" (Türkçe), not `ui_browse_properties_scheme_color`. Hovering the label shows the
  property key. Other labels are unchanged.
- [x] **Worker memory**: with an image, video and scene wallpaper running, the header shows a
  non-zero MB value close to the `frame-tools` "Memory" column in Activity Monitor (with 2 displays,
  the sum of both). The status bar shows the same value after "Worker". With no wallpaper
  running, the header shows "Idle" as before.
- [x] **Carried over**: web clicks (upstream #111, section above), one Live2D model, one scene.
- [x] **Memory table**: dropped (owner, 2026-12-23); one scene sample in the Phase 8 table.

## macOS Phase 15a: dev mode, video thumbnails, update checks

Needs a debug build (`cargo xtask dev`), a library with an `.mp4` and a `.webm` video wallpaper, and
the live release `v2.5.3-mac.1`.

### Checklist
- [x] **Dev mode, Rust**: `cargo xtask dev` starts the app; saving a `.rs` file under `crates/`
  rebuilds and restarts it. A build error keeps the old app running.
- [x] **Dev mode, CSS**: editing `crates/ui/assets/styles.css` or `crates/ui/src/macos/platform.css`
  shows the change within a second, without a reload (the open tab and scroll position stay).
- [x] **Dev mode, JS/HTML/i18n**: editing `app.js`, `index.html` or a catalog reloads the page.
- [x] **Release build**: a packaged app ignores `FRAME_UI_DEV=1`.
- [x] **Video thumbnails**: `.mp4` and `.webm` tiles in Installed show a frame, not the placeholder.
- [x] **Update found**: on a dev build (`mac.0`), **Check Now** shows `v2.5.3-mac.0 → v2.5.3-mac.1`
  in the header pill and the modal, with the DMG size.
- [ ] **Download & Open**: progress runs, then `frame-rust-v2.5.3-mac.1-macos-arm64.dmg` is in
  `~/Downloads` and opens in Finder, then the app quits (owner, 2026-12-23: it kept running with a
  toast before; re-check). No `.part` file is left.
- [x] **Tampered hash**: with a wrong hash for the DMG, the download is refused with "SHA-256
  mismatch" and no file is left in `~/Downloads`. (Test build: change `expected` in
  `download_dmg` locally; do not commit.)
- [x] **Pre-releases off**: **Check Now** offers the newest release that is not a pre-release.
- [x] **Pre-releases on**: after **Save & Apply**, **Check Now** offers the newest published
  release, pre-releases included (with no newer pre-release, the same `v2.5.3-mac.1`).
- [x] **Up to date**: a build packaged as `v2.5.3-mac.1` shows "Up to date" in Settings.

## macOS Phase 15b: per-app rules

Needs two displays (one is enough for the items marked "one display"), a video wallpaper with
sound, and Safari, TextEdit and a music or video app (for example Music or QuickTime Player).

### Checklist
- [x] **Group shown**: Settings shows "Per-Application Rules". The Windows quick chips
  (`chrome.exe`, `obs64.exe`, ...) are not shown.
- [x] **Picker**: the list shows running Dock apps by name and bundle ID, sorted by name, without
  Frame. Open a new app and press **Refresh**: it appears.
- [x] **Free text**: typing `com.apple.TextEdit` while TextEdit is closed adds the rule as
  `com.apple.textedit`, with no `.exe` suffix. Adding the same app again only changes its action.
- [x] **Pause** (one display): a Pause rule for TextEdit. With TextEdit in front, every display
  pauses within about a second. Clicking the desktop resumes it.
- [x] **Keep Running**: turn on "Pause on fullscreen". A Keep Running rule for Safari. A
  fullscreen Safari window keeps its own display running. A fullscreen window of another app on the
  other display still pauses that display.
- [x] **Mute** (one display): a Mute rule for the music app. With it in front, the wallpaper
  sound stops. With another app in front, the sound comes back.
- [x] **Keep Running sound**: turn on "mute when another app plays audio". Music from an app with
  a Keep Running rule does not mute the wallpaper. Music from an app without a rule still mutes it.
  Safari playing a video counts as Safari.
- [x] **Case**: a rule saved in `settings.json` as `COM.APPLE.TEXTEDIT` still matches.
- [x] **Remove**: removing a rule stops its effect after the toast, without restarting the app.
- [x] **No rules**: with every rule removed, pause and sound behave as in Phase 15a.

## macOS Phase 15c: settings layout

Needs a video or scene wallpaper with sound and a second display for the per-display item. The UI
is dark only. Compare with a Windows build only if one is at hand.

### Checklist
- [ ] **Sidebar**: Settings shows a left sidebar with General, Display & Performance, Pause &
  Audio, App Rules, Playlists, Shortcuts, Library and Updates & About. The four top tabs and
  **Save & Apply** are not shown.
- [ ] **Keyboard**: the up and down arrows move between sections; the pane follows.
- [ ] **Nothing lost**: every setting visible before 15c is in one of the sections. The hidden
  Windows cards (GPU, free GPU memory, Windows wallpaper sync, quick chips) stay hidden.
- [ ] **Look**: groups are rounded boxes with thin dividers and no row icons. Long text wraps
  cleanly at the smallest window size.
- [ ] **Advanced**: Bloom, shadows, reflections and SSAO sit in a closed "Advanced" group that
  opens and closes.
- [ ] **Custom preset**: **Custom** is hidden while a preset matches. Changing one effect shows it
  selected.
- [ ] **Auto-apply, worker**: changing FPS, a preset or volume applies within about a second, with
  no toast. The wallpaper restarts once, not once per key press or slider step.
- [ ] **Auto-apply, no restart**: changing the language, the menu bar switch, the shortcut switch,
  update checks or playlist auto-cycle applies without restarting the wallpaper.
- [ ] **Persist**: quit and reopen the app; every changed setting kept its value.
- [ ] **App Rules**: the 15b picker, **Refresh**, free text and rule list work in their section.
- [ ] **Updates & About**: **Check Now**, the automatic switch and the pre-release switch work; the
  version, config path, **Open Config Folder** and **Open Logs Folder** are there.
- [ ] **Low Power Mode**: the card reads "Pause in Low Power Mode". With it on, turning on Low
  Power Mode pauses the wallpaper.
- [ ] **Shortcuts**: the legend shows `⌃⌥P`, `⌃⌥M` and `⌃⌥N`, and each key does what it says.
- [ ] **Per-display playlists** (two displays): the card is in Playlists and both displays are
  listed.
- [ ] **Setup Wizard**: **Run Setup Wizard** in General opens the wizard.

## macOS REPORT Batch A: all displays, CJK fallback, colour controls, shader cache

Fixes from the macOS review (REPORT.md Batch A): BUG-01, BUG-02, BUG-03 and PERF-10.

### Checklist

- [ ] **All displays** (two displays): apply a wallpaper to All Displays, pick display 2 as the
  default display, quit and reopen the app. The wallpaper is on both displays. **Reload** keeps it
  on both.
- [ ] **CJK text**: a scene with a clock or date in Chinese, Japanese or Korean (or a text layer
  whose font lacks those glyphs) draws the characters instead of leaving gaps.
- [ ] **Colour, scene**: saturation, hue, brightness, contrast and gamma change the scene within
  about a second; **Reset** restores it.
- [ ] **Colour, video**: the same five sliders change a video wallpaper, flipped and unflipped.
- [ ] **Colour, web**: the same sliders change a web wallpaper; a flip still works with a filter.
- [ ] **Shader cache**: after a scene starts, `~/Library/Caches/frame-rust/shader-cache` holds
  files. After a restart, the second start of the same scene is as fast as before the restart.

## macOS REPORT Batch B: background polling

Fixes from the macOS review (REPORT.md Batch B): PERF-01, PERF-09 and PERF-03.

### Checklist

- [ ] **No `pgrep`**: with the Music wallpaper showing and nothing playing, run
  `sudo eslogger exec | grep -E 'pgrep|osascript'` for 60 seconds. No `pgrep` starts; `osascript`
  starts about every 10 seconds per running player, and at most every 15 seconds per running
  browser.
- [ ] **Notifications**: change the track in Music, then in Spotify. The wallpaper shows the new
  track and artwork within about a second. Play/pause from the wallpaper buttons still flips at
  once.
- [ ] **YouTube Music**: with a `music.youtube.com` tab open in Safari, Chrome, Brave or Edge and no
  player running, the title appears within 15 seconds.
- [ ] **Backoff**: deny Automation for Spotify (System Settings, Privacy & Security, Automation).
  With Spotify running, `osascript` starts for it less and less often, at most once a minute.
- [ ] **Image idle**: `top -pid <image worker> -stats pid,cpu,idlew` shows about 0 percent CPU and
  idle wake-ups near zero. Ctrl-C and closing the manager stop the worker at once.
- [ ] **Displays**: connect, disconnect and rearrange a display with an image, a video and a scene
  wallpaper. The windows follow within a second. Moving or resizing the Dock is picked up within
  3 seconds.
- [ ] **Pause**: maximize a window, enter fullscreen, lock the screen; a scene and a video pause
  within about half a second and resume after.
- [ ] **Cursor**: a web wallpaper and a scene still follow the cursor and take clicks on the empty
  desktop; the Music wallpaper buttons still work.
- [ ] **Profile**: Time Profiler on a scene worker for 30 seconds shows fewer
  `CGWindowListCopyWindowInfo` and `NSScreen` calls on the main thread than before.

## macOS REPORT Batch C: pause signals

Fixes from the macOS review (REPORT.md Batch C): PERF-05, PERF-06, PERF-08 and PERF-03 step 5.

### Checklist

- [ ] **Display sleep**: with "Require password" off or delayed, run `pmset displaysleepnow` with a
  scene, a video and a web wallpaper. `top -pid <worker> -stats pid,cpu,idlew` shows near 0 percent
  CPU for each; all resume on wake.
- [ ] **Screen saver**: start it from a hot corner; same result. A fullscreen app on its own Space
  pauses the wallpaper on that display.
- [ ] **Occlusion log**: `RUST_LOG=frame_desktop_host=debug` on a worker prints
  "wallpaper windows hidden" with the display when the screen saver starts and an empty list when
  it ends. Check on macOS 14 and 15.
- [ ] **Settings off**: turn off "pause on fullscreen", "pause on maximized" and "pause when
  locked". Display sleep and the screen saver do not pause; sound keeps playing.
- [ ] **Events**: an app rule for the front app, lock and unlock, Low Power Mode on and off, and
  unplugging power with "pause on battery" on each change the state within about half a second.
- [ ] **Muted video**: quit every app that plays sound, then play a muted video wallpaper with an
  audio track. `pmset -g assertions` shows no `coreaudiod` "prevent idle sleep" entry.
- [ ] **Unmute**: unmute from the menu bar item; sound starts within about a second, in sync.
  Mute again; it stops at once. With several displays, only the primary display's video sounds.
- [ ] **Idle tap**: an audio-reactive scene with nothing playing: `sample <worker pid> 5` shows the
  `frame-audio-tap` thread waiting, and `pmset -g assertions` shows no entry for the worker. Bars
  react within about a second when Music, then a YouTube tab in Safari, starts playing.
- [ ] **Blocked permission**: deny the recording permission and play music; the manager shows its
  hint after about 10 seconds, the bars stay flat, and granting the permission brings them back
  within about 30 seconds.

## macOS REPORT Batch D: rendering cost

Fixes from the macOS review (REPORT.md Batch D): PERF-02, PERF-04 and PERF-12. PERF-11 (render
once for all displays) moves to Phase 16.

### Checklist

- [ ] **Authored size**: on a Retina display, play a scene with bloom or a full-screen effect whose
  `scene.json` canvas is 1920x1080. Activity Monitor's GPU column for the worker is lower than
  before this change and the picture still looks acceptable. A scene without such effects and a
  3840x2160 scene look as before.
- [ ] **Render scale**: Settings → render scale 50 still lowers the resolution on top of that.
- [ ] **Frame rate**: a scene, a Live2D model and the Music wallpaper at 30 and 60 FPS hold the
  target (Metal HUD with `MTL_HUD_ENABLED=1`: flat frame-time graph, no periodic spikes).
- [ ] **Pause and resume**: cover the wallpaper with a fullscreen app and return; frames resume at
  once without a burst.
- [ ] **Drawables**: `footprint <worker pid>` shows about one full-screen drawable less under
  `IOSurface` than before (about 30 MB on a 14-inch MacBook Pro); no stalls in the Metal HUD.

## macOS REPORT Batch E: the rest

Fixes from the macOS review (REPORT.md Batch E): PERF-07, PERF-13, PERF-14, PERF-15, BUG-05,
BUG-06 and BUG-07. BUG-04 moves to Phase 16 with PERF-11.

### Checklist

- [ ] **Video flip**: play a video with horizontal, vertical and both flips (wallpaper settings).
  Each looks mirrored the right way, also after a resize or display change. The worker log line
  says `hwdec: videotoolbox`, not `videotoolbox-copy`.
- [ ] **Rotated video**: a phone video with rotation metadata plays upright, flipped and unflipped.
- [ ] **Manager reacts at once**: with the window open, clicks, tab switches, a Workshop search
  page and a wallpaper trial respond without a noticeable delay.
- [ ] **Second launch**: with the window closed, open the app again from Finder; the window shows
  within about a second.
- [ ] **Workshop download**: download a Workshop item through Discover; it appears in Installed
  with one toast. Opening the window after copying an item into the Workshop folder by hand
  imports it.
- [ ] **Music buttons**: on the Music wallpaper with transport buttons, hover highlights and
  clicks on the buttons work, also right after moving the cursor from an app window onto the
  desktop.
- [ ] **Audio-reactive scene and now playing**: still react and update as before (helper threads
  now run at utility QoS).
- [ ] **Web wallpaper**: a web wallpaper that loads a large file (video or data, over 64 MB)
  still plays; the wallpaper stays smooth while it loads.
- [ ] **Update**: installing an update verifies the disk image (no SHA-256 error) and opens it.

## macOS Phase 17: follow-ups from v3.0.0

Your own music with a wallpaper (#118), hiding the desktop icons when idle (#113), one decode for
cloned video (#85), upstream's mpv tuning, and the Live2D background resize. Use the app
(`cargo xtask` build or the DMG) unless a command is given.

### Checklist

- [ ] **Music on video**: in the inspector of a video wallpaper, choose an MP3 under "Your own
  music". The picker offers only MP3, Ogg, WAV and FLAC files. The music loops in place of the
  video's sound; removing it brings the video's sound back.
- [ ] **Music on web, picture and scene**: the same for a web wallpaper, a still picture and a
  scene. With music, the picture shows the audio switch and volume rows.
- [ ] **Music and pause rules**: the music pauses under a fullscreen app (with that rule on) and
  goes on after; it stops while another app plays sound (with "mute on other audio" on) and for a
  Mute app rule; the wallpaper volume and mute switch apply to it.
- [ ] **Music on several displays**: with the same wallpaper on every display, the music plays
  once.
- [ ] **Icons when idle**: Settings > Display & Performance > "Hide desktop icons when idle":
  After 1 minute. Leave the Mac alone: after a minute the wallpaper covers the desktop icons; the
  first mouse move or key brings them back at once.
- [ ] **Icons and pause**: while the icons are covered, a fullscreen app still pauses the
  wallpaper; desktop widgets come back with the icons. Quitting the app while they are covered
  shows them again.
- [ ] **Icons off**: with "Never", the icons stay.
- [ ] **One decode for cloned video** (two displays): Settings > Display & Performance > "Clone:
  decode video once (experimental)" on, Clone mode, a video on all displays. Both displays play the same
  frame in sync, without black screens; plug a display in and out and it carries on. Compare
  `footprint <pid>` and the GPU time of the worker with the setting on and off.
- [ ] **Video memory**: a video that VideoToolbox cannot decode (for example an MPEG-4 Part 2
  file) plays smoothly as before.
- [ ] **Live2D background**: a Live2D model whose background image is wider than 16384 pixels
  shows the background scaled down instead of black.

## macOS Phase 18: shrink very large videos (upstream #126)

A video at least a third larger than its display is scaled down by VideoToolbox (`scale_vt`)
before it is drawn. On the built-in 3456x2234 display only videos above about 4.6K shrink, so use
an 8K clip there; a 4K clip shrinks on a 1080p or 1440p display. Run the worker from a terminal to
see its log: `frame-tools run-video <file> --seconds 30`.

### Checklist

- [ ] **8K HEVC**: the log shows a `VideoToolbox scaling` line with `scale_vt` and a size just
  above the display, and `hwdec: videotoolbox`. The picture is sharp, smooth and not shifted
  against the same clip before this change.
- [ ] **4K on the built-in display**: no `VideoToolbox scaling` line; plays as before.
- [ ] **Scale modes**: the 8K clip in Fill, Fit and Stretch shrinks (Fit to the smaller side);
  Center shows no scaling line.
- [ ] **Flip**: the 8K clip flipped horizontally, vertically and both plays the right way round.
- [ ] **Software and HDR**: an 8K H.264 clip (decoded in software) and an HDR or 10-bit HEVC clip
  log a second `VideoToolbox scaling` line with an empty `vf` (scaler taken out) and play as
  before.
- [ ] **Clone, one decode** (two displays): the 8K clip in Clone mode with "decode video once" on
  shrinks to the shared picture size (the largest display) and looks the same on both.
- [ ] **Display change**: plug a display in or change the resolution while the 8K clip plays; it
  carries on without a black screen.
- [ ] **Measure** (optional, desktop visible): GPU time (`ioreg -r -c AGXDeviceUserClient -l -w0`)
  and `footprint <pid>` (IOSurface) of the worker for the 8K clip on `main` and on this branch.

## macOS Phase 16: span layout

One wallpaper across every display (Displays → "Span All"; the button was hidden on macOS until
branch `fix/mac-settings-free-mem-span`). The worker
draws one picture as large as the displays together, laid out as in System Settings → Displays
(in points), and each display shows its part. Bezels are not compensated; the part of the picture
in the gap of offset displays is not shown. Needs two real displays. Without them, the worker can
split one display into fake ones: `FRAME_SPAN_SPLIT=2 frame-tools run-wallpaper <file> --span
--seconds 30` (development only).

### Checklist

- [ ] **Button**: Displays shows "Span All" next to "Per Display" and "Clone"; choosing it puts
  one wallpaper across every display, and "Per Display" brings the separate wallpapers back.
- [ ] **Image**: a wide picture in Span mode continues from one display to the other without a
  jump or a stretch; Fill, Fit and Stretch apply to the whole picture.
- [ ] **Video and GIF**: a video and a GIF in Span mode play in step on both displays (one
  decoder; the log says `in Span mode: one decoder for 2 displays`); sound plays once.
- [ ] **Scene**: a scene with parallax and particles spans both displays; the cursor moves the
  parallax and particles across the seam the same way on both.
- [ ] **Live2D and Music**: a Live2D model spans both displays and follows the cursor on both; the
  Music wallpaper's buttons react where they are drawn.
- [ ] **Web**: a web wallpaper spans both displays; the page reports the size of both together
  (`innerWidth`), and clicks land where the cursor is. Animations may be slightly out of step
  between the displays (each display runs its own copy).
- [ ] **Arrangement**: move the second display above, below and offset by half its height in
  System Settings → Displays; the picture follows the new arrangement within a few seconds.
- [ ] **Mixed scales**: a Retina display next to a 1x display: the picture lines up at the seam
  (same size on both sides of the edge).
- [ ] **Hot plug**: unplug and plug the second display while each type plays; nothing goes black
  for good and the worker keeps running. With one display left, the wallpaper fills it.
- [ ] **Pause per display**: a fullscreen app on one display pauses only what needs pausing and
  the other display keeps playing (scene, video pauses only when every display is covered).
- [ ] **Clone and Independent**: switching back to Clone or Independent per display shows the
  wallpaper as before this change.
- [ ] **Measure PERF-11** (desktop visible): the same scene in Clone mode on two displays of one
  shape, `main` against this branch, interleaved: GPU time
  (`ioreg -r -c AGXDeviceUserClient -l -w0`, `accumulatedGPUTime` of the worker over 15 s) and
  `footprint <pid>` (IOSurface). The branch should use less GPU time (one draw per frame).
- [ ] **BUG-04**: a scene with a script or particle animation runs at the same speed on one
  display and in Clone on two displays (compare a timed loop).

## macOS REPORT closeout: display link, hidden wallpapers, idle polling

The last items of the macOS performance review. Scene, Live2D and the animated Music wallpaper
start frames on the display's refresh (`NSView.displayLink`); a link that fires too slowly for the
frame rate (25 FPS on a 120 Hz display) is asked for twice the rate, and the frame deadline picks
the ticks. Without ticks (display asleep) the deadline paces frames as before. A wallpaper that is
not on screen at all (display asleep, screen saver, lock screen, fullscreen Space) draws nothing
and stops its audio analysis, whatever the pause settings say. A scene without scripts, pointer
input or cursor parallax no longer reads the cursor. A stopped Music or Spotify is asked less
often until it posts a notification. The manager wakes at once for worker readiness, the silent
audio hint, Steam jobs and update checks.

### Checklist

- [ ] **Frame rate**: a scene at 24, 25, 30, 45 and 60 FPS (Settings → target FPS) holds the rate
  (Metal HUD or Activity Monitor GPU history): flat frame times, no periodic hitch. On a ProMotion
  display, 25 and 45 also hold the rate.
- [ ] **Live2D and Music**: a Live2D model and the Music wallpaper with an animated visualizer
  move smoothly at 30 and 60 FPS.
- [ ] **Display asleep**: with "Require password" off, let the display sleep while a scene plays
  with every pause setting off; `top -pid <worker>` shows near 0% CPU, and the scene goes on at
  once on wake.
- [ ] **Screen saver and fullscreen Space**: the same with the screen saver (hot corner) and with
  an app in its own fullscreen Space; the scene continues right after.
- [ ] **Sound continues**: in the cases above, a scene's added music keeps playing (only drawing
  and audio analysis stop).
- [ ] **Two displays**: one display asleep, the other on: the wallpaper keeps playing on the awake
  display at its frame rate, also when the sleeping one is the main display.
- [ ] **Cursor**: a scene with cursor parallax or a cursor script still follows the cursor and
  takes clicks; a plain scene without them looks and plays as before.
- [ ] **Now playing**: stop Spotify (or Music) for a minute, then press play: within a few seconds
  the Music wallpaper shows the track again. A YouTube Music tab still shows up within 15 s.
- [ ] **Manager wake-ups**: an update check shows its result at once, a Steam sign-in shows its QR
  code at once, and switching wallpapers leaves no gap or double wallpaper.

## macOS v3.2.0: fork version line (ADR 0010)

Needs `scripts/build-libmpv-macos.sh` output for packaging. The release items need the owner to
push the tag after the PR is merged.

### Checklist

- [ ] **Dev build**: `cargo run -p frame-ui` (or `cargo xtask dev`). Settings > Updates & About
  shows version `3.2.0-dev`. **Check Now** does not offer `v2.5.3-mac.1` as an update.
- [ ] **Package tag check**: `scripts/package-macos.sh v3.1.0` stops with "tag version 3.1.0
  differs from the workspace version 3.2.0". `scripts/package-macos.sh v3.2.0-mac.1` stops with
  "does not match v<x.y.z>[-suffix]". `scripts/package-macos.sh v3.2.0-rc1` builds
  `dist/frame-rust-v3.2.0-rc1-macos-arm64.dmg`. Its `Info.plist` has `CFBundleShortVersionString`
  and `CFBundleVersion` both set to `3.2.0`.
- [ ] **Release**: the owner pushes `v3.2.0`. "Release (macOS)" finishes. The release is **not**
  marked as a pre-release and holds `frame-rust-v3.2.0-macos-arm64.dmg` and
  `SHA256SUMS-macos.txt`. `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` and `gh attestation verify
  <dmg> --repo ExorTek/frame-rust-for-mac` pass. The DMG installs and runs.
- [ ] **Up to date**: the installed `v3.2.0` shows "Up to date" with **Include pre-releases** off
  and on.
- [ ] **Pre-release tag** (optional): a later `v3.2.1-rc1` tag makes a pre-release. It is offered
  only with **Include pre-releases** on.
- [ ] **Download & Open**: from the dev build, **Download & Open** saves
  `frame-rust-v3.2.0-macos-arm64.dmg` in `~/Downloads`, opens it in Finder and quits. This also
  re-checks the open item from Phase 15a.

## macOS v3.3.0: upstream 3.2.0 sync and updater test

Upstream 3.2.0 (`5e1c0e5`) merged on `sync/upstream-3.2.0`; the fork version is `3.3.0`. The
updater items need an installed `v3.2.0` and the owner's `v3.3.0` tag after the PR is merged.

### Checklist

- [ ] **Library folders** (upstream #132): **+ New folder** makes a folder; right-click a
  wallpaper > **Folders** adds it; the folder chip lists only its wallpapers; rename and delete
  work, and a deleted folder's wallpapers stay in **All**.
- [ ] **Hidden on macOS**: the inspector shows no **Horizontal/Vertical position** sliders and no
  **Playback** (stop-after) row for an image, a video or a scene.
- [ ] **Single decode**: Settings still reads "Clone: decode video once (experimental)" (and the
  Turkish text "Klon: ..."). With two displays in Clone it still decodes once (Phase 17).
- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start; a scene with particle trails or a parented layer looks as before.
- [ ] **Updater**: with `v3.2.0` installed from its DMG, the owner pushes `v3.3.0`. Once "Release
  (macOS)" finishes, the installed app's **Check Now** offers `v3.3.0`. **Download & Open**
  saves `frame-rust-v3.3.0-macos-arm64.dmg` in `~/Downloads`, opens it and quits. After copying
  the app, Settings > Updates & About shows `3.3.0` and **Check Now** says "Up to date".

## macOS sync 3.3.0: upstream 3.3.0 sync and fork 3.4.0

Upstream 3.3.0 (`26da6f6`) and upstream main up to `85fc3b9` merged on `sync/upstream-3.3.0`; the
fork version is `3.4.0`. The updater item needs an installed `v3.3.0` and the owner's `v3.4.0` tag
after the PR is merged.

### Checklist

- [x] **Scenes** (upstream #156, #166): a heavy scene keeps its frame rate and its memory stays
  flat for 30 minutes (Activity Monitor); blurred text has no dark edge; particle trails, emitters
  with a negative speed, ropes, the moons of `3597772384` and rain drops on glass look like
  Wallpaper Engine. A scene that reads `engine.timeOfDay` in `init()` starts without errors.
- [x] **Mouse wheel** (#111): a web wallpaper with a long scrollable panel scrolls with the wheel
  and with two-finger trackpad scrolling while the pointer is over the empty desktop. It does not
  scroll while the pointer is over another window or a desktop icon area covered by a window, or
  while the display is paused. A flipped page scrolls the way the wheel moves on screen.
- [x] **Update check while running** (#165): with a newer release published, a running app
  shows an "Update ... is available" toast once (window open). `frame-rust.log` gets a "still
  running" line every 30 minutes (#173).
- [x] **Pause log** (#155): maximise a window over a display; `worker-last.log` shows
  `paused on <display>: MaximizedWindow, covered by <bundle ID>`, and `resumed on <display>`
  after it is restored.
- [x] **Russian**: Settings > Language > Русский translates the whole window, including the
  macOS settings sections, Steam Workshop, the updater and the per-app rule picker. With macOS's
  first preferred language set to Russian, a fresh settings file starts in Russian.
- [x] **Page header** (upstream header fix): in Russian and Spanish, the header buttons of each
  page stay inside the window at the smallest window size.
- [x] **Each type plays**: an image, a video (also a 4K video on a smaller display), a scene, a
  web wallpaper, a Live2D model and the Music wallpaper each start.
- [x] **Hidden on macOS**: Settings shows no "Create wallpaper cache" and no "Free GPU memory
  when paused".
- [x] **Updater**: with `v3.3.0` installed from its DMG, the owner pushes `v3.4.0`. The installed
  app offers `v3.4.0` (at start or within 6 hours), **Download & Open** opens
  `frame-rust-v3.4.0-macos-arm64.dmg` and quits; after copying, Settings > Updates & About shows
  `3.4.0`.

## macOS sync 2026-12-27: upstream 3.4.0 and main up to `c307d76`

Upstream 3.4.0 (`fa1f1e5`) and upstream main up to `c307d76` merged on
`sync/upstream-2026-12-27`; the fork version stays `3.4.0`. The updater item needs two published
fork releases newer than the installed one.

### Checklist

- [ ] **Smooth transition** (#181, macOS port): Settings > Display & Performance shows "Smooth
  transition", on by default. Switching between an image, a video, a scene and a web wallpaper
  fades the new one in over the old one in under a second, with no flash of the macOS desktop
  picture. With two displays, applying to one display fades only that one; applying to all, and
  in Span, fades every display. With the switch off, wallpapers cut as before. Activity Monitor
  shows the old `frame-tools` gone within about a second.
  2026-12-27, one display: passes for one display, Span (`FRAME_SPAN_SPLIT=2`) and the off
  switch. Measured with `CGWindowListCopyWindowInfo`: the new window goes from alpha 0 to 1 in
  about 0.7 s above the old one, and the old worker is gone about 0.2 s later. Applying to one or
  all of two displays still needs a second display.
  2026-12-27, two fake displays (`FRAME_SPAN_SPLIT=2`, with the UI's display list split by a local
  patch that was not committed): applying a scene or a video to display 1 fades only display 1,
  and applying to all fades both. Scene, video and web were switched about ten times; in every
  sample the fading window was listed above the old one. When display 1 leaves an all-displays
  wallpaper, display 2 restarts it in a worker of its own. That worker used to cut in at once; it
  now fades in too. A real second display is still needed.
- [ ] **Music background** (#219): the Music tab picks a PNG, JPEG or WebP picture through the
  macOS open panel; blur, brightness and opacity follow each change; choosing a backdrop style
  removes the picture; another file type shows "Choose a PNG, JPEG or WebP picture.". In Span
  the picture covers all displays. With two displays, Music applied to one display only and then
  **Stop** leaves the other wallpaper running.
  2026-12-27, one display: everything passes except the two-display **Stop** case, which still
  needs a second display. PNG, JPEG and WebP all work. Span was tried with `FRAME_SPAN_SPLIT=2`.
  2026-12-27, two fake displays (as above): Music applied to display 1 only, then **Stop**, leaves
  the video on display 2 running; display 1 shows the desktop picture. A real second display is
  still needed.
- [ ] **Open in Steam** (upstream e877167): the menu of a Workshop wallpaper in the library has
  "Open in Steam", which opens the item's `steamcommunity.com` page in the browser, with or
  without the Steam app installed. A local wallpaper has no such item.
- [ ] **Playlists** (#117): the library's **Playlists** button opens the playlists dialog with
  the playlists, per-display playlists, interval, favourites only and shuffle; each change applies
  at once. Settings has no Playlists section any more. **Next Playlist** in the menu bar still
  works.
- [ ] **Folders in All** (upstream 9b71d0f): with at least one folder, the library shows "Hide
  foldered in All"; on, the wallpapers in a folder leave All but stay in their folder, in
  Favorites and in search results. The choice survives a restart.
- [ ] **Sort by date** (upstream 027da99): the library sorts by when a wallpaper was added or
  updated.
- [ ] **Discover** (#198): after a restart Discover opens with the source, filters and sort used
  last.
- [ ] **Updater** (upstream 5507825): with `v3.4.0` installed, a check finds a newer release; the
  owner then publishes one more. **Download & Open** downloads the newest one, not the one found
  first. The update window shows the opening summary of the notes, not a lone heading.
- [ ] **Low Power Mode**: there is no "Pause while Energy Saver is on" setting; "Pause in Low Power
  Mode" still pauses the wallpaper.
- [ ] **Scheme color**: a wallpaper with a "Scheme color" property shows the translated label in
  Turkish, Spanish, Arabic, Russian and Simplified Chinese.
- [ ] **Scenes** (upstream #210, #211, #218, 68c9fd5, 9c2e8f8, df17c67, 6f0402c): ropes and
  particle trails, the parallax and blend modes of scene `3414858021`, morph targets, camera
  shots on curves and scripts that check the mouse button look and behave as in Wallpaper Engine;
  large text stays on one line.
- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start.
- [ ] **Focus after Apply** (packaged app): after **Apply**, **Reapply** or **Stop** the manager
  window stays key (coloured traffic lights), and the next click acts at once. The worker is
  `Contents/Helpers/frame-tools` (ADR 0007). It does not show in Activity Monitor as a second
  "Frame Rust".
  2026-12-27, one display: with the worker in `Contents/MacOS` the worker became the front app
  after each Apply (`lsappinfo front`). With the worker in `Contents/Helpers` and the prohibited
  activation policy, the manager stayed the front app after applying a scene, a video and a web
  wallpaper. The first click after each Apply acted, and every new window faded to alpha 1. The
  wallpaper restored at launch shows. **Stop** was not tried.

---

## macOS sync 2026-12-27: upstream 3.5.0

Upstream v3.5.0 (`f06192b`) merged on `sync/upstream-3.5.0`; the fork version stays `3.4.0`.
Packaged app (`scripts/package-macos.sh`) unless noted. Passed (owner, 2026-12-27): every item below.

### Checklist

- [x] **Zoom**: the inspector's Zoom slider (100–300%) on a video, a scene and a picture shows the
  wallpaper closer, centred, after **Apply**; 100% looks as before. Mirroring still works with a
  zoom. In Span the whole picture zooms.
- [x] **Own shortcuts**: Settings > Shortcuts shows "Your shortcuts". Add one, press
  Control+Option+Down: the button reads ⌃⌥Down. With the manager in the background, the keys show
  the next wallpaper, or the chosen playlist; with two displays and per-display mode, only the
  chosen display changes. Control+K is refused (a letter needs two modifiers);
  Control+Option+P is refused (the app's own). A combination another app holds shows "already
  used by another program". Turning global hotkeys off releases them.
- [x] **Wallpaper Engine import**: Settings > Library > Import. With `config.json` next to the
  Wallpaper Engine assets folder it imports at once; without it, an open panel asks for a
  `config.json`, and its folders and playlists appear. Cancel shows "settings were not found".
  Importing twice adds nothing twice.
- [x] **Change on start**: Playlists > "Change when Frame Rust starts" on: quitting and starting the
  app shows the next wallpaper of the list.
- [x] **Persian**: Settings > Language > فارسی: the window turns right-to-left, the macOS settings
  sidebar and every macOS string read Persian; a macOS system language of Persian picks it at the
  first start.
- [x] **Scene text**: a scene with a `systemfont_consolas` or `systemfont_timesnewroman` text layer
  draws it in Menlo or Times New Roman, not Arial; text layers sit where Wallpaper Engine puts them.
- [x] **Lit scenes**: a 3D scene with lights looks as before or closer to Wallpaper Engine; no
  black or white models.
- [x] **YouTube proxy**: not on macOS (no stream wallpapers); the card does not appear.

## macOS free-memory pause

"Free GPU memory when paused" for scene wallpapers on branch `feat/mac-free-memory-pause`.
Packaged app (`scripts/package-macos.sh`) unless noted. Not yet run.

### Checklist

- [ ] **Setting**: Settings > Pause & Audio shows "Free GPU memory when paused" under Pause &
  Power; "Create wallpaper cache" is still not shown.
- [ ] **Unload**: with the setting on and a scene on every display, maximize a window (or start a
  full-screen app): about 2 s later `worker-last.log` says "Free-memory pause: scene GPU resources
  unloaded." and the worker's memory in Activity Monitor drops by a few hundred MB.
- [ ] **Still frame**: while it is unloaded, show the desktop (for example a paused display that
  is still visible, or a pause rule that leaves the desktop in view): it shows the scene's last
  frame, not black and not the system wallpaper.
- [ ] **Reload**: un-pause: the scene comes back where it was, with no black flash; clicks and
  cursor effects work; pausing and resuming ten times does not raise the worker's memory.
- [ ] **Off**: with the setting off, a pause longer than 2 s writes no unload line and the scene
  resumes at once.
- [ ] **Two displays** (`FRAME_SPAN_SPLIT=2` or two real displays): with one display paused and
  the other showing the scene, nothing is unloaded.

## macOS tray update notification

A Notification Center banner for a new release while the manager window is closed, on branch
`feat/mac-tray-update-notify`. Packaged app (`scripts/package-macos.sh`) built from a local copy
whose workspace version is below the latest release (do not commit that change). Not yet run.

### Checklist

- [ ] **Permission**: start the app with `--minimized` and "Check for updates automatically" on:
  the first check asks once whether Frame Rust may send notifications.
- [ ] **Banner**: after allowing, a banner "Update x.y.z is available" from Frame Rust appears and
  `frame-rust.log` says "a new release is available".
- [ ] **Click**: a click on the banner opens the manager window, which shows the update.
- [ ] **Window open**: with the manager window open, a new release shows the toast only, no banner.
- [ ] **Once**: the next 6-hourly check does not show the same release again; "Check Now" in
  Settings shows the toast again but no banner while the window is open.
- [ ] **Declined**: with notifications turned off for Frame Rust in System Settings, nothing is
  shown and the app keeps running.
- [ ] **Bare binary**: `cargo run -p frame-ui -- --minimized` logs "not inside an app bundle: no
  notification" instead of crashing when a release is found.

## macOS picture position and replay

Upstream #94 on macOS: picture position for images, videos and scenes, and stop-after with the
Ctrl+Option+R replay shortcut for videos, on branch `feat/mac-picture-position-replay`. Packaged
app (`scripts/package-macos.sh`) or `cargo run -p frame-ui`; a wide picture, a video longer than
a minute and a Workshop scene. Not yet run.

### Checklist

- [ ] **Rows**: the inspector shows **Horizontal/Vertical position** for a picture, video or
  scene set to Cover (or zoomed past 100%), and **Playback** for a video only (not for a GIF).
- [ ] **Picture**: Cover on a wide picture, Horizontal 0% shows its left edge and 100% its right
  edge; zoom 200% with Vertical 0% shows the top. Fit without zoom does not move.
- [ ] **Video**: the same with a video, also with "Show the same picture on every display" (one
  decoder) and in Span mode.
- [ ] **Scene**: zoom 200%, then the position sliders move the scene; the reload has no black frame.
- [ ] **Mirror**: with Flip horizontal on, the sliders still move the picture the same way.
- [ ] **Stop after 5 s**: the video stops on a frame after 5 s of playing; time under a fullscreen
  app does not count. "Play once" ends on the last frame.
- [ ] **Replay**: Ctrl+Option+R plays the stopped video again in place, without a blink; with
  Ctrl+Option+R taken by another app, Ctrl+Option+Shift+R works. The hint under Playback says
  Ctrl+Option+R.
- [ ] **Shortcut freed**: with every wallpaper back on Loop, Ctrl+Option+R reaches other apps again.

## macOS scene sound

Sound layers (`kind=Sound`) of Wallpaper Engine scenes on macOS, on branch `feat/mac-scene-sound`.
Packaged app (`scripts/package-macos.sh`) or `cargo run -p frame-ui`; a Workshop scene with sound
(ambient loop, and one whose script starts a sound on click if available). Not yet run.

### Checklist

- [ ] **Plays**: the scene's sound is heard; `worker-last.log` says `Scene sound: <n> layer(s)`.
- [ ] **Volume**: the wallpaper's volume (global and per wallpaper) changes the loudness; 0 is
  silent.
- [ ] **Mute**: Mute silences it, and unmute brings it back.
- [ ] **Pause**: a fullscreen or maximized app (as set), the lock screen and battery rules stop the
  sound with the picture; it comes back on resume.
- [ ] **Other audio**: with "Mute when another app plays audio" on, music in another app silences
  the scene; a Mute app rule for the front app does too. The scene never mutes itself.
- [ ] **Once**: with two displays, in Clone and in Span mode, the sound is heard once (no echo).
- [ ] **Free memory**: with "Free GPU memory when paused" on, the sound keeps its state through an
  unload and reload; a layer a script stopped stays stopped.
- [ ] **Scripts**: a scene that plays a sound on click plays it on a click on the empty desktop.
- [ ] **Added music**: with music added to the scene, only the music plays.

## macOS v3.5.0

Fork release `3.5.0` on branch `chore/release-3.5.0`: upstream 3.5.0 (`f06192b`) synced, the
free-memory pause, the menu bar update notice, picture position and replay, the settings fixes and
scene sound. The open items of "macOS free-memory pause", "macOS tray update notification", "macOS
picture position and replay" and "macOS scene sound" above are part of this release. The updater
item needs an installed `v3.4.0` and the owner's `v3.5.0` tag after the PR is merged.

### Checklist

- [ ] **Each type plays**: an image, a video, a scene (with and without sound), a web wallpaper, a
  Live2D model and the Music wallpaper each start.
- [ ] **Updater**: with `v3.4.0` installed from its DMG, the owner pushes `v3.5.0`. The installed
  app offers `v3.5.0` (at start or within 6 hours), **Download & Open** opens
  `frame-rust-v3.5.0-macos-arm64.dmg` and quits; after copying, Settings > Updates & About shows
  `3.5.0`.
- [ ] **Menu bar notice**: with the window closed, the running `v3.4.0` announces `v3.5.0` from the
  menu bar.

## macOS v3.7.0

Fork release `3.7.0` on branch `chore/release-3.7.0`. Version 3.6.0 was never published (its tag
was deleted), so 3.7.0 carries its content: one universal (arm64 and x86_64) DMG, built on PR #53's
Intel steps (ADR 0007), and release notes that start with "What's Changed". Also in 3.7.0: the rich
menu bar menu (PR #58), the desktop picture matched to a still of the live wallpaper (PR #60) and
the lock screen spike (ADR 0011, PR #61). Owner decision 2026-12-28: no hand test on an Intel Mac
before the release; the Intel half is checked by `cargo xtask ci` (Clippy for
`x86_64-apple-darwin`) and the release build only.

### Checklist

- [ ] **Release assets**: the `v3.7.0` release holds `frame-rust-macos-universal.dmg`,
  `frame-rust-v3.7.0-macos-arm64.dmg` (same SHA-256) and `SHA256SUMS-macos.txt` listing both;
  `shasum -a 256 -c SHA256SUMS-macos.txt` passes. Its notes start with "What's Changed".
- [ ] **Universal**: in the mounted DMG,
  `lipo -archs "Frame Rust.app/Contents/MacOS/frame-rust"` prints `x86_64 arm64`, and the same for
  `Contents/Helpers/frame-tools`, `Contents/Frameworks/libmpv.2.dylib` and
  `Contents/Frameworks/libframe_mediaremote.dylib`; `codesign --verify --deep --strict` passes.
- [ ] **Updater from v3.5.0**: the installed `v3.5.0` offers `v3.7.0`, its notes show the
  "What's Changed" list (not the install steps), **Download & Open** opens
  `frame-rust-v3.7.0-macos-arm64.dmg` and quits; after copying, Settings > Updates & About shows
  `3.7.0`.
- [ ] **Each type plays** (Apple Silicon): an image, a video, a scene, a web wallpaper, a Live2D
  model and the Music wallpaper each start; Now Playing shows the playing track.
- [ ] **Steam sign-in** (Apple Silicon): DepotDownloader installs and downloads one Workshop item.
- [ ] **Latest link**: `https://github.com/ExorTek/frame-rust-for-mac/releases/latest/download/frame-rust-macos-universal.dmg`
  downloads the `v3.7.0` DMG.
- [ ] **Menu bar menu**: the menu shows a preview of the wallpaper, the icon row (reload, previous,
  pause/play, next, shuffle, mute) acts, playback speed changes, Recents and Playlists open a
  wallpaper, CPU, RAM and GPU rows update only while the menu is open, Settings and Quit work.
- [ ] **Match desktop picture**: turned on, the desktop picture becomes a still of the live
  wallpaper for an image, a video and a scene; turned off or on Quit, the original picture is back.
- [x] **Lock screen**: with "Match desktop picture" on, the lock screen shows the still (owner,
  2026-12-28, on `main` after PR #60; ADR 0011 finding 7).

## macOS upstream v3.6.0

Sync of upstream v3.6.0 (`0274d8d`, 73 commits) on branch `sync/upstream-v3.6.0`. Taken: the
shared widget crate (`crates/widgets`, without its Windows host; the widgets tab stays hidden until
the macOS port), custom rotation time and random Workshop order, sharper Now Playing covers, the
music shader work, newer puppet clips, the draw order of see-through 3D parts, the pause settings
code and i18n. Left out: the Windows widget host, portable ZIP updates, sound rules and the
display change watcher (Windows/Linux only). "Pause while an app is in use" and "Pause all
displays together" stay hidden; the Repeat button of the Music wallpaper does nothing on macOS yet.

### Checklist

- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start.
- [ ] **Scenes**: a puppet scene and a 3D scene with see-through parts look as before or better.
- [ ] **Playlists**: a custom rotation time and random Workshop order change the wallpaper.
- [ ] **Now Playing**: the cover is sharp; Previous, Play/Pause and Next work.
- [ ] **Settings**: no widgets tab; the sound rule cards (mute on fullscreen or maximized, resume
  after) and the Windows-only pause cards are not shown; saving settings keeps every value.
- [ ] **Pause rules**: a covering window, the lock screen and Low Power Mode still pause.
- [ ] **Updater**: Settings > Updates & About checks the fork's releases.

## macOS upstream v3.7.0

Sync of upstream v3.7.0 (`ae49381`, 39 commits) on branch `sync/upstream-v3.7.0`. Taken: the new
playlists dialog, folders as playlists, playlists by time of day, the "Scenes follow the mouse" and
"Wallpapers react to sound" switches, pause and mute as shortcut actions, French, web page fixes
(clicks inside frames, videos that seek), particle and light-shaft fixes, the one-time Widgets tab
hint. Left out: taskbar hiding, Music over a Wallpaper Engine scene (later), the Windows icon
hit test, Linux packaging.

### Checklist

- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start.
- [ ] **Playlists**: create a playlist, add wallpapers, play it; a folder works as a playlist;
  "Next wallpaper" and the change interval work.
- [ ] **Time of day**: a playlist with times switches its wallpaper at the set minute.
- [ ] **Parallax**: Settings > Display & Performance > "Scenes follow the mouse" off stops a
  parallax scene from moving with the pointer; on again, it moves.
- [ ] **Sound reaction**: Settings > Pause & Audio > "Wallpapers react to sound" off: an
  audio-reactive scene and a web visualizer stand still and macOS shows no recording indicator;
  on again, they react.
- [ ] **Shortcuts**: a shortcut set to "Pause / Resume wallpaper" and one set to "Mute / Unmute"
  work; no display picker shows for them.
- [ ] **French**: Language > Français; the macOS screens (settings sections, Steam, Music,
  updates, menu bar menu) are in French.
- [ ] **Web**: a page with a video can seek; a click inside a frame of the page works.
- [ ] **Widgets hint**: on a fresh profile with a 3.8.x build the Widgets tab glows once; after
  opening it, it does not glow again.
- [ ] **Music**: the background library list shows pictures only, no Wallpaper Engine scenes.
- [ ] **Settings**: no taskbar card; saving settings keeps every value.

## macOS widgets W1

Phase W1 on branch `feat/mac-widgets-w1` (stacked on `sync/upstream-v3.6.0`): the upstream desktop
widgets on macOS, drawn with Core Graphics and Core Text by `frame-tools widgets`, one window per
widget above the desktop icons and below apps. Sources: time, cities, countdown, calendar, CPU,
memory, disk, network, battery, system. Media, sound levels, GPU, weather and Liquid Glass come in W2.

### Checklist

- [x] **Tab**: the Widgets tab shows; the library lists every built-in with its picture; the
  desktop view shows the display's desktop picture.
  (agent, 2026-12-30): 119 widgets with pictures; the desktop view shows the running wallpaper.
- [x] **Add**: adding a clock puts it on the desktop within 2 seconds, in a free spot of the
  display's visible area (not under the menu bar or the Dock).
  (agent, 2026-12-30): a clock is placed within 2 s, below the menu bar.
- [x] **Look**: a few widgets of each set look like their pictures in the tab (fonts, gradients,
  rings, calendar, dot-matrix digits), sharp on a Retina display.
  (agent, 2026-12-30): Frost, Dial, Draft, Paper and Pixel sets match their pictures, sharp at 2x.
- [x] **Move**: dragging moves it and snaps to the screen edges and other widgets; the tab shows
  the new place; a locked widget does not move.
  (agent, 2026-12-30): snaps to the right edge (x = 1728 - widget width); a locked widget stays. The tab showed the old place until it was opened again: fixed, `widgets_tab.rs` now notices a changed `widgets.json` or `widget-places.json` within a second.
- [ ] **Menu**: right click shows settings, lock, keep on top and remove; each works.
  (agent, 2026-12-30, open): Lock (written to `widgets.json`), Keep on top and Remove work, chosen with the keyboard. Size and "Open Frame Rust" not tried.
- [ ] **Layer**: widgets stay above desktop icons and below app windows; "Keep on top of windows"
  puts one above apps; click-through passes clicks to the desktop.
  (agent, 2026-12-30, open): above desktop icons, below app windows and full screen apps (CGWindowList: layer -2147483602 against 0); Keep on top puts one above apps. Click-through not tried.
- [x] **Spaces**: widgets are on every desktop Space, stay through Mission Control and Show
  Desktop, and are not over a full screen app.
  (agent, 2026-12-30): on another Space (ctrl+right), in Mission Control and Show Desktop; below a full screen app.
- [ ] **Places**: places survive a restart of the app and a change of display scaling; a widget of
  an unplugged display moves to the main one.
  (agent, 2026-12-30, open): places survive a restart. Display scaling Default to More Space (2056 x 1329): `widget-places.json` unchanged and places kept in points, so widgets snapped to the right edge are no longer at it. Unplugged display not tried.
  (agent, 2026-12-30, W4, open): places in a display's right or bottom half now keep their distance to that edge when the display's size changes (`edges::follow`, unit tests); to check on screen both ways.
- [x] **Settings**: colour, size, opacity and per-widget settings change the widget at once;
  layouts save and load; "Line them up" arranges them; "Widgets folder" opens Finder.
  (agent, 2026-12-30): colour, seconds, date, opacity and size apply at once; layouts save, load and remove; Line them up and Widgets folder work. The panel jumped back to its top after each change: fixed in `platform.js` (WebKit gives a clicked switch or slider no focus). Known: after typing a layout name, the first click on Save only ends the autocorrect suggestion; Enter works.
  (agent, 2026-12-30, W4): the panel's text fields no longer autocorrect (`platform.js`); one click on Save to check on screen.
- [ ] **Readings**: CPU, memory, disk, network and battery move like Activity Monitor's; a city
  clock shows that city's time.
  (agent, 2026-12-30, open): CPU 13 against `top` 12.4, memory 70 against active + wired + compressed 70%, disk 64 against `df`, battery 85 against `pmset`. Network not compared with Activity Monitor; city clock not tried.
- [x] **Quit**: quitting the app removes the widgets; a crash of the app does too within seconds.
  (agent, 2026-12-30): the widgets go within 1 s after TERM and after `kill -9`.
- [ ] **Cost**: three clocks: `frame-tools` uses a few MB and about 0% CPU (Activity Monitor).
  (agent, 2026-12-30, open): three clocks (Dial Wall, Dial Moon, Draft Clock): `phys_footprint` 30 MB, 0.6 to 1.0% CPU. More than the few MB of the item; for the owner.
  (agent, 2026-12-30, W4, open): measured again, release `frame-tools widgets` with only those three clocks: `phys_footprint` 18 to 19 MB (13 MB "Malloc Small", of it 8.8 MB live: three 1.6 MB bitmaps at 2x), 0.4 to 1.2% CPU. Drawing into fresh `mmap` bitmaps did not lower it (15 to 19 MB), dropped. Still more than a few MB; for the owner.

## macOS widgets W2

Phase W2 on branch `feat/mac-widgets-w2`: Liquid Glass (ADR 0012), the still of the running
wallpaper behind blurred glass, GPU usage, and media, sound and weather checked on real sources.
Packaged app, a few Frost widgets (Levels, Song, Weather, Pill, Month, Day) on the desktop.

### Checklist

- [ ] **Liquid Glass (macOS 26+)**: Frost glass is the system's Liquid Glass, as in Control
  Center: one rim of light, one shadow, no white band at the top. Frost Day's turned card stays
  blurred. Moving a widget moves its glass with it; opacity, hover fade and "Keep on top" apply
  to the glass too.
  (agent, 2026-12-30, open): Frost glass is the system's Liquid Glass; moving a widget moves its glass. Opacity, hover fade and Keep on top on the glass not checked one by one.
- [ ] **Blurred glass**: with `FRAME_WIDGETS_GLASS_BLUR=1` (or on macOS 14.2 to 25) the glass
  shows the running wallpaper, blurred and lined up with what is behind it.
  (agent, 2026-12-30, open): imitated with `FRAME_WIDGETS_GLASS_BLUR=1` on macOS 26: the glass shows the running scene blurred and lined up. Not on macOS 14.2 to 25.
- [ ] **Desk picture**: change the wallpaper with widgets on (desktop picture setting off): within
  a few seconds of the still (a scene takes longer) the blurred glass and the Widgets tab's desktop
  show the new wallpaper. An image, a video and a scene give their own still; a web wallpaper its
  preview picture. Turning the first widget on while a wallpaper runs does the same. The macOS
  desktop picture does not change while its setting is off.
  (agent, 2026-12-30, open): scene to scene (Stray Feline): the blurred glass and the tab's desktop show it after about 14 s; a web wallpaper gives its preview picture. Image, video and macOS's own desktop picture not checked.
- [x] **Tab previews**: library and desktop pictures of glass widgets show the wallpaper blurred.
  (agent, 2026-12-30): library and desktop pictures of Frost widgets show the wallpaper blurred.
- [ ] **GPU**: a GPU widget follows Activity Monitor's GPU History (Window > GPU History).
  (agent, 2026-12-30, open): the Paper receipt's Graphics row (66 to 75%) follows `IOAccelerator` "Device Utilization %" (64 to 79%), the counter behind GPU History; the window itself not opened.
- [ ] **Media**: with Music, Spotify or a browser playing, a song widget shows title, artist,
  cover and progress; play/pause and next work from the widget. Paused shows paused.
  (agent, 2026-12-30, open): title, artist, cover and progress from YouTube Music; play/pause from the widget works and shows paused. Next not tried.
- [x] **Sound**: level and spectrum widgets move with sound and rest in silence (CPU near 0%).
  (agent, 2026-12-30): Hi-Fi Analyser, Cut City and Draft Signal move with the music and rest in silence at 0.2% CPU. While playing they took 20 to 30% CPU: joined letter edges are now kept between frames (`render.rs`), and frames are drawn in sRGB into sRGB windows (`surface.rs`, `host.rs`) so that Core Animation no longer converts each frame on the CPU. About 19% now, mostly drawing each whole widget every frame.
- [ ] **Weather**: a weather widget with a city shows the readings Open-Meteo gives within a few
  seconds; offline it shows dashes and fills in once the network is back.
  (agent, 2026-12-30, open): Istanbul 10°, cloudy, as Open-Meteo gives. Offline not tried.
- [ ] **Menu (macOS 26+)**: the right-click menu has the system's Liquid Glass look; every item
  works.
  (agent, 2026-12-30, open): the menu has the Liquid Glass look; Lock, Keep on top and Remove work; Size and "Open Frame Rust" not tried.
- [x] **Cost**: six Frost widgets: `frame-tools` memory and CPU in Activity Monitor about as in W1
  (17 MB, 0.2% for three clocks).
  (agent, 2026-12-30): six Frost widgets (Weather, Pill, Levels, Song, Month, Day): native glass 44 MB, 0.8% CPU; blurred glass 24 MB, about 3% CPU.

## macOS Music scene background

Branch `feat/mac-music-scene`: the Music wallpaper over a Wallpaper Engine scene, as upstream
v3.7.0 has it on Windows. The scene is drawn first and the Music layer (cover, texts, buttons,
visualizer) over it; the scene's own sounds never play.

### Checklist

- [ ] **Library list**: Music tab > Background lists "Wallpaper Engine scenes" next to the
  pictures.
- [ ] **Scene behind Music**: choose a scene; the Music wallpaper restarts with the scene moving
  behind the cover and the buttons, no built-in backdrop in between.
- [ ] **Buttons**: previous, play/pause and next work over the scene; one click is one command.
- [ ] **Scene pointer**: in an interactive or parallax scene, the pointer and clicks outside the
  Music buttons reach the scene; a click on a button does not.
- [ ] **Reacting scene**: an audio-reactive scene moves with the music; with "Wallpapers react to
  sound" off it stands still and, with the visualizer off too, macOS shows no recording indicator.
- [ ] **No scene sound**: a scene with its own sound layers stays silent under Music.
- [ ] **All displays**: with "All displays" (span) the scene runs across the displays as one
  picture and the Music layer sits on it as without a scene.
- [ ] **Pause**: a fullscreen app on the display stops the frames (CPU near 0 in Activity
  Monitor); leaving it, the scene and the progress bar go on.
- [ ] **Back to a picture**: choosing a picture or "Built-in background" replaces the scene.
- [ ] **Broken scene**: a scene folder that was deleted or does not load falls back to the
  built-in background; the Music wallpaper still starts.
- [ ] **Cost**: note `frame-tools` CPU and memory with a scene behind Music next to the same
  scene alone.

## macOS web hover (upstream #248)

Branch `feat/mac-web-hover` (ADR 0013): the pointer reaches web wallpapers through WebKit's own
input, so CSS `:hover` and `mouseenter`/`mouseleave` work. Test page:
`crates/web/fixtures/hover/` (add the folder as a wallpaper, or
`frame-tools run-wallpaper crates/web/fixtures/hover --seconds 60`). Keep part of the desktop
free of windows.

### Checklist

- [ ] **CSS hover**: over the first box it turns green; off it, back to grey.
- [ ] **Enter and leave**: over the second box it gets a yellow outline; the line at the bottom
  counts `enter` and `leave` and shows `trusted true`.
- [ ] **Frame**: over the third box (an iframe) it turns blue.
- [ ] **Over a window**: with the pointer on a box, move it onto a Finder window that covers the
  box: the box loses its hover colour or outline (`leave` counts up).
- [ ] **Dock and menu bar**: moving from a box to the Dock or the menu bar ends the hover too.
- [ ] **Two displays**: with the page on both displays, move from a box on one display to the
  other: the first display's box loses its hover.
- [ ] **Flipped page**: flip the page horizontally (wallpaper settings); the box under the
  pointer is the one that lights up.
- [ ] **Clicks and drags**: a Workshop web wallpaper with buttons still takes clicks; one that
  drags on a canvas (or a range slider) still drags.
- [ ] **No drag side effects**: hovering text on a page does not select it, and no element looks
  pressed.
- [ ] **Paused**: a fullscreen app on the display pauses the page; leaving it, hover works again.
- [ ] **Cost**: Activity Monitor, `frame-tools` and its "Web Content" process: CPU with the
  pointer still on the desktop, then while moving it over the page, on `main` and on this branch.

## macOS pause and sound rules (v3.8.0 follow-ups)

Branch `feat/mac-pause-sound-rules`: "Pause while an app is in use", "Pause all displays
together", "Mute on fullscreen application", "Mute on maximized window", "Play audio again after a
timer" and the Repeat button of the Music wallpaper on macOS. Use a video wallpaper with sound
unless a line says otherwise; with two displays where a line asks for them.

### Checklist

- [ ] **Settings**: Settings > Pause & Audio shows "Pause while an app is in use" and "Pause all
  displays together" under Pause & Power, and the two mute switches and the timer under Audio,
  after "Mute when another app plays audio". The timer card is dimmed until a mute switch is on.
- [ ] **App in use**: with "Pause while an app is in use" on, bring Safari to the front (any window
  size): every display pauses; the log says `paused on <display>: AppFocused`. Click the desktop:
  the wallpaper plays again.
- [ ] **Finder**: with a Finder window open and in front, the wallpaper pauses; close the last
  Finder window (Finder still in front): it plays.
- [ ] **Keep Running**: give Safari a Keep Running rule; with Safari in front (small window) the
  wallpaper keeps playing.
- [ ] **Focus off**: with the switch off, a small window in front changes nothing.
- [ ] **All displays (two displays)**: with "Pause all displays together" on, a maximized or
  fullscreen window on one display pauses both. Off, only that display pauses.
- [ ] **All displays, two wallpapers**: with a different wallpaper on each display (one worker
  each), a fullscreen window on the external display pauses the built-in one too.
- [ ] **Keep Running and all displays**: a Keep Running app that fills one display does not pause
  the other display, and its own display keeps running.
- [ ] **Mute on fullscreen**: with the switch on, a fullscreen app (green button) on either display
  silences the wallpaper; the picture keeps moving on the other display. Leaving fullscreen, the
  sound comes back.
- [ ] **Mute on maximized**: the same with a window zoomed to fill the work area (Option-click the
  green button, or Window > Fill).
- [ ] **Timer**: with a mute switch on and the timer at 5 minutes, open a fullscreen window and
  play nothing else: after 5 minutes the sound comes back. Play a video in Safari: it goes silent
  again, and the wait starts over once Safari stops.
- [ ] **Scene and web sound**: a scene with sound layers and a web wallpaper with sound follow the
  same two mute switches.
- [ ] **Repeat, Music app**: Music wallpaper, a song playing in Music: click Repeat; the button
  lights, Music's Controls > Repeat shows "One", and the song starts again at its end. Click Repeat
  again: off in both.
- [ ] **Repeat ends on skip**: with Repeat on, Next or Previous (wallpaper or Music app) turns it
  off; Music's repeat is "Off" again.
- [ ] **Repeat, Spotify**: with Spotify playing, Repeat on: about a second before the end the song
  goes back to 0:00. Spotify's own repeat setting is left as it was.
- [ ] **Repeat, other apps**: with YouTube Music or a browser tab as the source, Repeat does nothing
  and does not light up.
- [ ] **Repeat after stop**: with Repeat on for Music, stop the wallpaper (choose another one):
  Music's repeat is "Off".

## macOS upstream v3.8.0

Sync of upstream v3.8.0 (`0ec4b24`, 37 commits) on branch `sync/upstream-v3.8.0`. Taken: volume
and mute without a new worker, the library's "With Sound" filter, hiding Wallpaper Engine's own
wallpapers, the update window staying hidden while it downloads (#338), Vietnamese, Brazilian
Portuguese and Traditional Chinese (Taiwan), Music idle and spectrum fixes, scene fixes (#354 fade
without a width, #358 fluid simulation and perspective particles), and the sound output closing
while paused (ported to macOS). Left out: Flatpak, the SignPath workflow, Windows SMTC, VLC and
the Shuffle button.

### Checklist

- [ ] **Volume without restart**: a video with sound plays; Settings > Pause & Audio: move the
  volume and switch "Mute all" on and off. The video keeps its place (no black frame, no restart)
  and the sound follows. The same from the menu bar Mute and from the Mute shortcut.
- [ ] **Scene sound**: the same with a scene that has sound layers; the scene does not start over.
- [ ] **Added music**: an image with added music (#118): its volume follows the wallpaper's volume
  slider without a restart.
- [ ] **Web**: a web wallpaper with sound mutes and unmutes without a restart. Its volume does not
  change (WKWebView has no page volume).
- [ ] **Started muted**: start with "Mute all" on, then switch it off: the wallpaper starts again
  once and is heard.
- [ ] **Sleep**: a scene with sound, paused by a full-screen app: after about 5 s
  `pmset -g assertions` lists no `coreaudiod` `preventuseridlesleep` for Frame Rust; back on the
  desktop the sound goes on where it stopped.
- [ ] **With Sound filter**: Library > Filter Results > "With Sound" leaves the wallpapers with
  sound and those with added music; the library opens as fast as before.
- [ ] **Hide presets**: Settings > Library > "Hide the wallpapers that come with Wallpaper Engine"
  takes them out of the library and the playlists; off brings them back; the wallpaper that plays
  goes on.
- [ ] **Update window**: on an older build, Download & open: the update window stays closed while
  the disk image downloads; a failure opens it once.
- [ ] **Languages**: Language > Tiếng Việt, Português (Brasil), 繁體中文（台灣）: the macOS screens
  (settings sections, Steam, Music, updates, menu bar menu) and the widget right-click menu and
  day names are in that language. With macOS set to Traditional Chinese (Taiwan or Hong Kong),
  "Automatic" picks 繁體中文.
- [ ] **Scenes**: a scene with a fade effect of width 0 shows its layer (#354); a fluid simulation
  scene moves; snow or rain with perspective fills the screen (#358).
- [ ] **Music**: with nothing playing, the Music wallpaper's disc and bars stand still; no Shuffle
  button shows.

## macOS v3.8.0

Fork release `3.8.0` on branch `chore/release-3.8.0`, based on upstream v3.8.0 (`0ec4b24`). New
since 3.7.0: desktop widgets on macOS (W1 to W4), "Pause while an app is in use", "Pause all
displays together", sound rules and Repeat on macOS, the upstream v3.6.0 to v3.8.0 syncs ("With
Sound" filter, volume and mute on a running wallpaper, vi, pt-BR and zh-TW), and the removal of
all Windows and Linux code (ADR 0009). The detailed checks are in the sections above; this list
covers the release itself.

### Checklist

- [ ] **Release assets**: the `v3.8.0` release holds `frame-rust-macos-universal.dmg`,
  `frame-rust-v3.8.0-macos-arm64.dmg` (same SHA-256), `frame-rust-v3.8.0-macos-x86_64.dmg` and
  `SHA256SUMS-macos.txt`; `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` passes and
  `gh attestation verify frame-rust-macos-universal.dmg --repo ExorTek/frame-rust-for-mac` passes.
  Its notes start with "What's Changed".
- [ ] **Universal**: in the mounted DMG,
  `lipo -archs "Frame Rust.app/Contents/MacOS/frame-rust"` prints `x86_64 arm64`, and the same for
  `Contents/Helpers/frame-tools`, `Contents/Frameworks/libmpv.2.dylib` and
  `Contents/Frameworks/libframe_mediaremote.dylib`; `codesign --verify --deep --strict` passes.
- [ ] **Updater from v3.7.0**: the installed `v3.7.0` offers `v3.8.0`, its notes show the
  "What's Changed" list, **Download & Open** opens the DMG and quits; after copying, Settings >
  Updates & About shows `3.8.0`.
- [ ] **Settings kept**: settings saved by `v3.7.0` (open at login, match desktop picture) load
  unchanged in `v3.8.0`.
- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start; Now Playing shows the playing track.
- [ ] **Widgets**: a clock and a weather widget show on the desktop, move, and stay after a restart.
- [ ] **Sound**: the volume slider and mute change a running video and scene; "With Sound" filters
  the library.
- [ ] **Languages**: Tiếng Việt, Português (Brasil) and 繁體中文（台灣） show in the language list.
- [ ] **Latest link**: `https://github.com/ExorTek/frame-rust-for-mac/releases/latest/download/frame-rust-macos-universal.dmg`
  downloads the `v3.8.0` DMG.

## macOS v3.9.0

Fork release `3.9.0` on branch `chore/release-3.9.0`, based on upstream v3.9.0 (`3f93bfb`). New
since 3.8.0: video drawn through IOSurfaces and `CALayer` contents (ADR 0017), the video
switch delay fix, the upstream v3.9.0 sync (Lively wallpapers, scene script models and layers,
pasting pictures from the clipboard, Steam favorites from a public profile, alignment for every
picked wallpaper) and the missing translations. The detailed checks are in the sections above;
this list covers the release itself.

### Checklist

- [ ] **Release assets**: the `v3.9.0` release holds `frame-rust-macos-universal.dmg`,
  `frame-rust-v3.9.0-macos-arm64.dmg` (same SHA-256), `frame-rust-v3.9.0-macos-x86_64.dmg` and
  `SHA256SUMS-macos.txt`; `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt` passes and
  `gh attestation verify frame-rust-macos-universal.dmg --repo ExorTek/frame-rust-for-mac` passes.
  Its notes start with "What's Changed".
- [ ] **Universal**: in the mounted DMG,
  `lipo -archs "Frame Rust.app/Contents/MacOS/frame-rust"` prints `x86_64 arm64`, and the same for
  `Contents/Helpers/frame-tools`, `Contents/Frameworks/libmpv.2.dylib` and
  `Contents/Frameworks/libframe_mediaremote.dylib`; `codesign --verify --deep --strict` passes.
- [ ] **Updater from v3.8.0**: the installed `v3.8.0` offers `v3.9.0`, its notes show the
  "What's Changed" list, **Download & Open** opens the DMG and quits; after copying, Settings >
  Updates & About shows `3.9.0`.
- [ ] **Settings kept**: settings and recent wallpapers saved by `v3.8.0` load unchanged.
- [ ] **Each type plays**: an image, a video, a scene, a web wallpaper, a Live2D model and the
  Music wallpaper each start; a video switches to another without a delay.
- [ ] **Lively**: a folder with `LivelyInfo.json` and `LivelyProperties.json` shows its settings in
  the inspector, plays, and follows a changed setting.
- [ ] **Paste**: with a picture in the clipboard, ⌘V in the library and Import > Paste Image
  (⌘V) each add it.
- [ ] **Steam favorites**: Settings > Library > Favorites from Steam with a public profile that has
  Wallpaper Engine favorites marks the installed ones as favorites, downloads the missing ones from
  the Workshop one at a time (signed in to Steam) and marks each as a favorite when it lands; an
  invalid link shows "There is no Steam profile at this link".
- [ ] **Menu bar**: Recent Wallpapers lists the earlier wallpapers without the one on screen and
  opens one.
- [ ] **Latest link**: `https://github.com/ExorTek/frame-rust-for-mac/releases/latest/download/frame-rust-macos-universal.dmg`
  downloads the `v3.9.0` DMG.
