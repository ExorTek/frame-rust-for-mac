# Manual Test Checklists

Some behaviors cannot be reliably verified in headless or sandboxed agent sessions because they depend on the live interactive Windows Explorer desktop (`Progman`/`SHELLDLL_DefView`/`WorkerW`), physical monitors, GPU drivers, and external local media/DLLs.

Execute these commands from a normal Windows PowerShell terminal in the repository root and record Pass/Fail.

---

## Test Environment Metadata (Fill Per Run)
- **Windows Version & Build**: `Windows 11 Pro 10.0.26200 (Build 26200)` (auto-detected)
- **GPUs**: `AMD Radeon 780M Graphics` (iGPU) + `NVIDIA GeForce RTX 4070 Laptop GPU` (dGPU)
- **Monitor Topology** (count, resolutions, DPI scales, arrangement): _Fill on run_
- **LGPL `libmpv-2.dll` Source & Build Date**: _Fill on run_

---

## Phase 1: `desktop-host` MVP (Behind-Icons Window + Animated Color)

### Commands to Run
```powershell
# 1. Inspect your live Windows 11 24H2 Progman/SHELLDLL_DefView/WorkerW hierarchy
cargo run -p frame-tools -- probe-desktop

# 2. Quick 3-second GDI behind-icons smoke test
cargo run -p frame-tools -- test-gdi-embed --seconds 3

# 3. Phase 1 full multi-monitor animated color wallpaper (default: DX12 DirectComposition, LowPower iGPU, 30 FPS)
cargo run --release -p frame-tools -- run-color --fps 30

# If icons disappear or canvas does not appear on live 24H2 Progman, test fallback combinations:
cargo run --release -p frame-tools -- run-color --child-style layered --presentation visual
cargo run --release -p frame-tools -- run-color --child-style layered --presentation hwnd
```

### Checklist
- [ ] **`probe-desktop` hierarchy**: Reports `Selected embedding mode: RaisedDesktopProgmanChild` (on Win 11 24H2+) and lists all connected monitors with exact physical pixel bounds and DPI %.
- [ ] **Z-Order behind icons**: Desktop icons are rendered clearly **in front of** the animated aurora gradient and remain clickable/draggable.
- [ ] **Hidden desktop icons toggle**: Right-click Desktop -> View -> uncheck "Show desktop icons" and re-check it; confirm whether wallpaper remains visible or note behavior.
- [ ] **Windows 11 24H2 shell integrity**: `Win+D` (Show Desktop), `Alt+Tab`, Task View (`Win+Tab`), Start Menu, and Taskbar behave normally; wallpaper does not minimize on `Win+D` and does not appear in `Alt+Tab` or Taskbar.
- [ ] **Multi-monitor placement**: One window spawns per monitor covering exact bounds with no 1-pixel gaps or off-by-origin shift (including monitors placed left/above primary).
- [ ] **Mixed DPI scaling**: Monitors with different DPI scales render crisp full-coverage gradients.
- [ ] **Monitor hotplug & display change**: Plugging/unplugging a monitor or changing resolution/DPI updates wallpaper windows cleanly without crashing.
- [ ] **Explorer restart recovery**: Restarting `explorer.exe` via Task Manager triggers `TaskbarCreated` re-attachment behind desktop icons cleanly.
- [ ] **Clean exit restoration (`Ctrl-C`)**: Pressing `Ctrl-C` exits cleanly and leaves the stock Windows desktop wallpaper intact with no frozen residual frame.
- [ ] **Mouse cursor reactivity**: Moving the mouse across empty desktop space moves the subtle glow under the cursor while desktop icon clicks, marquee selection, and right-click context menu continue working normally.
- [ ] **Fullscreen pause**: Launching a borderless or exclusive fullscreen game/app (or YouTube fullscreen) pauses rendering on that monitor (Task Manager GPU % drops to ~0%); leaving fullscreen resumes smoothly.
- [ ] **Battery saver / Lock screen (`Win+L`)**: Enabling Battery Saver or locking the session pauses rendering; disabling/unlocking resumes.
- [ ] **GPU & CPU efficiency check**: In Task Manager -> Performance, verify **RTX 4070 stays at 0% (asleep)** while `AMD Radeon 780M` handles rendering at minimal % and `frame-tools.exe` CPU % stays near `0.0–0.5%` (and `0.0%` while paused).

---

## Phase 2: Video Wallpaper (`frame-video`)

### Required External Files (Gitignored — Do Not Commit)
1. **LGPL-2.1 `libmpv` DLL**: Place an LGPL-only Windows x64 `libmpv-2.dll` (or `mpv-2.dll`) at:
   `third_party\mpv\libmpv-2.dll`
2. **Sample Video Wallpaper Fixture**: Place a short 5–10s looping `.mp4` or `.webm` + minimal `project.json` at:
   `tests\fixtures\video\sample_video\`
   (or pass any local `.mp4` path directly!)

### Commands to Run
```powershell
# 1. Benchmark all 4 D3D11/zero-copy/child-style combinations on synthetic 24H2 harness
cargo run --release -p frame-tools -- bench-video tests/fixtures/video/sample_video --seconds 4

# 2. Run video wallpaper live behind desktop icons (accepts either folder with project.json or direct .mp4/.webm)
cargo run --release -p frame-tools -- run-video tests/fixtures/video/sample_video --scale fill

# Optional fallback if live 24H2 Progman + mpv wid needs layered child style:
cargo run --release -p frame-tools -- run-video tests/fixtures/video/sample_video --scale fill --child-style layered

# Optional test with audio enabled and iGPU pinning:
cargo run --release -p frame-tools -- run-video tests/fixtures/video/sample_video --unmute --volume 30 --adapter "AMD Radeon 780M Graphics"
```

### Checklist
- [ ] **`bench-video` output**: Confirms `hwdec=Some("d3d11va")` and `vo=Some("gpu-next")` with `dropped=Some(0)` and no green edge lines on `gpu-next-zero-copy` (note if `gpu-next-copy` is cleaner).
- [ ] **Hardware decode efficiency**: Task Manager shows active **Video Decode** engine on iGPU, RTX 4070 stays idle (`0%`), CPU usage is minimal (`<1%`), and RAM is lower than Wallpaper Engine playing the same video.
- [ ] **Z-order behind desktop icons**: Video plays smoothly behind clickable desktop icons; `Ctrl-C` cleanly restores the desktop.
- [ ] **Seamless looping**: No black flash or stutter when the video loops back to 0:00.
- [ ] **Scaling modes**: Verify `--scale fill`, `--scale fit`, `--scale stretch`, and `--scale center` behave as expected.
- [ ] **Audio & fullscreen pause**: `--unmute` plays audio; launching a fullscreen app pauses BOTH video decoding and audio (`0%` GPU/Video Decode); exiting fullscreen resumes seamlessly.
- [ ] **Multi-monitor playback**: Video runs cleanly on all connected monitors with independent per-monitor fullscreen pause.

---

## Phase 3: Web Wallpaper (`frame-web` — WebView2 + WE JS API)

### Required Local Fixture (Gitignored — Do Not Commit)
Place a Wallpaper Engine web wallpaper folder (containing `project.json` + `index.html` and assets) at:
`tests\fixtures\web\<wallpaper_folder>\`

### Commands to Run
```powershell
# 1. Self-contained WebView2 + WE JS API round-trip check (no fixtures needed)
cargo run -p frame-tools -- test-web-shim --seconds 3

# 2. Run a real Wallpaper Engine web wallpaper behind desktop icons
cargo run --release -p frame-tools -- run-web tests/fixtures/web/<wallpaper_folder>

# Optional: test with DevTools or alternate 24H2 child style
cargo run --release -p frame-tools -- run-web tests/fixtures/web/<wallpaper_folder> --devtools
cargo run --release -p frame-tools -- run-web tests/fixtures/web/<wallpaper_folder> --child-style dcomp
```

### Checklist
- [ ] **Z-order behind icons**: Web wallpaper renders smoothly **behind** clickable Windows desktop icons with no white startup flash (`background_color = black`).
- [ ] **Assets & scripts load cleanly**: Relative JS/CSS/WebGL/image/audio assets load over `https://frame.localhost/` with zero CORS errors (verify with `--devtools` Console if anything looks off).
- [ ] **WE `wallpaperPropertyListener`**: Initial defaults from `project.json` are delivered via `applyUserProperties` + `applyGeneralProperties({ fps })` and reflected visually.
- [ ] **Mouse interaction behind icons**: Moving the mouse across empty desktop space triggers hover/parallax effects in the web wallpaper while desktop icons & right-click menu remain unbroken.
- [ ] **Fullscreen & Battery Saver pause**: Launching a fullscreen app hides/pauses WebView2 (`setPaused(true)` + visibility off) and drops CPU/GPU usage near `0%`; leaving fullscreen resumes smoothly.
- [ ] **Multi-monitor & clean exit (`Ctrl-C`)**: Spawns on all monitors, handles display resize, and restores the Windows desktop cleanly on `Ctrl-C`.

---

## Phase 4a: Scene `.pkg` / `.tex` / `scene.json` Verification

### Required Local Fixture (Gitignored — Do Not Commit)
Place a Wallpaper Engine scene wallpaper folder (containing `project.json` + `scene.pkg` or `scene.json`) at:
`tests\fixtures\scene\<wallpaper_folder>\`

### Commands to Run
```powershell
cargo run -p frame-tools -- pkg-extract tests/fixtures/scene/<wallpaper_folder>/scene.pkg tests/output/extracted
cargo run -p frame-tools -- tex-to-png tests/fixtures/scene/<wallpaper_folder>/scene.pkg tests/output/pngs
cargo run -p frame-tools -- scene-dump tests/fixtures/scene/<wallpaper_folder>
```
Verify all PNGs in `tests/output/pngs` open cleanly with correct orientation/transparency, and note any reported unsupported `.tex` format IDs or unknown JSON fields so we can add support next.

---

## Phase 4b / 4c: Animated Scene Effects, Maximize-Pause & Visual Parity Verification

### Commands to Run (PowerShell — no angle brackets)
```powershell
# 1. Run animated scene wallpapers LIVE behind your desktop icons (Ctrl-C to exit)
#    (java_programming: 5-pass animated shine light rays)
cargo run --release -p frame-tools -- run-scene tests/fixtures/scene/java_programming --fps 30

#    (minimalist_clock: undulating topographic waves via foliagesway)
cargo run --release -p frame-tools -- run-scene tests/fixtures/scene/minimalist_clock --fps 30

#    (Lofi Rainy Cabin: 5 layers + 27/27 live effects — swaying plants, fire, smoke, pulsing lamps)
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30

#    (Enchanted Forest: masked animated waterripple on the lake)
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\3020594952" --fps 30

# 2. (Optional) Compare two real PNG files (replace ref.png with your Wallpaper Engine screenshot path)
cargo run --release -p frame-tools -- compare ref.png tests/output/s3_java_t0.png --diff-out tests/output/java_diff.png
```

### Checklist
- [x] **Live animation**: `java_programming` shows shimmering shine rays, `minimalist_clock` shows moving topographic waves, and `3020594952` shows rippling lake water (verified by owner).
- [x] **Maximize pause -> 0% GPU**: Maximizing Task Manager drops `frame-tools.exe` GPU usage to `0%` (verified by owner).
- [x] **Z-order & efficiency**: Renders behind clickable desktop icons on **iGPU** (verified by owner).

---

## Phase 4d — Particle Systems (Stage S4) & `.mdl` Puppet Mesh / Skeletal Animation (Stage S5)

Run these commands from the repository root in Windows PowerShell to verify particles and animated puppets live behind your desktop icons (`Ctrl-C` to exit each test):

```powershell
# 1. Stray Feline (3085606089): 21-bone .mdl puppet + blinking/breathing/ears/head-sway + whisker sway + rain particles
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\3085606089" --fps 30

# 2. Lofi Rainy Cabin (2447397404): 27 animated effects + diagonal rain behind window frame + falling autumn leaves
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30

# 3. 11-Particle Forest (1959836574): golden light shafts, drifting mist/fog, glowing fireflies, tumbling leaves, sparkles
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\1959836574" --fps 30
```

### Checklist
- [ ] **Stray Feline (`3085606089`) puppet assembly & motion**: The cat renders cleanly as one assembled character (ears, eyelids, eyes, whiskers in their proper positions — zero broken/detached atlas fragments). Watch for ~5 seconds to confirm smooth eye blinking, ear twitches, chest breathing, subtle head sway, swaying whiskers, and falling rain.
- [ ] **Lofi Cabin (`2447397404`) particles & z-order**: Rain falls diagonally **behind** the cabin window frame (`Vordergrund`) and **in front of** the distant mountains, autumn leaves drift past, plants sway, and fire flickers.
- [ ] **11-Particle Forest (`1959836574`)**: Soft white/golden light shafts and drifting fog render smoothly (no solid red boxes), green fireflies drift, and autumn leaves tumble cleanly.
- [ ] **Efficiency & pause**: All three run smoothly on iGPU (`AMD Radeon 780M`), dGPU stays `0%`, and maximizing any window drops GPU usage to `0%`.

---

## Phase 4e — WASAPI Loopback Audio FFT (`frame-audio`), SceneScript (`frame-script`), `Text` Layers & Parity Fixes

Run these commands from the repository root in Windows PowerShell (`Ctrl-C` to exit live desktop tests):

```powershell
# 1. Test live Windows WASAPI loopback audio spectrum (play music or YouTube while running!)
cargo run --release -p frame-tools -- probe-audio --seconds 5

# 2. Lofi Rainy Cabin (2447397404): Live local-time pixel clock on the upper-right window pane + 27 effects + rain & leaves
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30

# 3. Stray Feline (3085606089): 9/9 effects (including live WASAPI Simple_Audio_Bars!), faster natural rain, cat puppet + Head sway SceneScript
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\3085606089" --fps 30

# 4. 11-Particle Forest (1959836574): Parity-fixed natural teal tone, subtle mist, small tumbling leaves, pinpoint fireflies (0 audio/script overhead)
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\1959836574" --fps 30
```

### Checklist
- [ ] **`probe-audio` live spectrum**: With silence it reports `silent=true`; while playing music/YouTube, `peak` and left/right bass/mid/treble bars react smoothly in real time without needing any microphone permission.
- [ ] **Lofi Cabin (`2447397404`) live clock**: The tilted retro pixel-art clock (`HH:MM`, matching your current Windows system time) renders cleanly on the upper-right cabin window pane and updates automatically when the minute ticks over.
- [ ] **Stray Feline (`3085606089`) parity & audio**: Rain streaks fall quickly and naturally (no slow over-stretched streaks), cat head sway & blinking run smoothly, and audio-reactive bars respond when music is playing (and stay cleanly out of the way when silent).
- [ ] **Forest (`1959836574`) parity**: Original deep teal tones, subtle mist/fog, small crisp leaves, and delicate pinpoint fireflies on the right match Wallpaper Engine closely.
- [ ] **Efficiency & pause**: CPU/GPU stays low on iGPU (`AMD Radeon 780M`), dGPU stays `0%`, non-audio scenes (`2447397404`, `1959836574`) do not open WASAPI loopback, and maximizing any window drops GPU usage to `0%`.

---

## Phase 4f — Windows SMTC Media Integration, Scene Sound (`rodio`), Scripted Effect Uniforms, Lights & 3D Camera

Run these commands from the repository root in Windows PowerShell (`Ctrl-C` to exit live desktop tests):

```powershell
# 1. Lofi Rainy Cabin (2447397404): Live ambient Lofi MP3 soundtrack (rodio) + live clock + 27 effects + rain & leaves
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30

# 1b. Same scene with custom volume (35%) or completely muted:
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30 --volume 35
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\2447397404" --fps 30 --mute

# 2. Stray Feline (3085606089): Live Windows SMTC song Title + Artist display + audio bars + direct-swapchain final pass!
#    Start playing a song on Spotify, YouTube (Chrome/Edge), or any Windows media player while running!
cargo run --release -p frame-tools -- run-scene "C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\3085606089" --fps 30
```

### Checklist
- [ ] **Lofi Cabin (`2447397404`) ambient sound & auto-pause**: The embedded Lofi MP3 track plays smoothly at default volume, respects `--volume 35` and `--mute`, pauses automatically when you maximize any window (and resumes cleanly when you unmaximize), and stops immediately on `Ctrl-C`.
- [ ] **Stray Feline (`3085606089`) Windows SMTC media metadata**: When playing a track in Spotify / Chrome / Edge / Media Player, the scene's `Artist Name` and `Media Title` text layers update automatically with the live song info and hide/fade cleanly when paused or stopped; `Simple_Audio_Bars` opacity script reacts smoothly to live audio.
- [ ] **No stutter / low GPU & RAM**: Confirm `frame-tools.exe` stays well below real Wallpaper Engine in both RAM and GPU on iGPU, and dragging windows across the desktop never causes stutter or false pausing.

---

## Phase 5 — Application Wallpapers, System Tray, Library Discovery, Persistent Config & Visual Polish

Run these commands from the repository root in Windows PowerShell:

```powershell
# 1. List all discovered Steam Workshop & local WE wallpapers in your library:
cargo run --release -p frame-tools -- list-library

# 2. Launch Stray Feline by Workshop ID (now with white Solid baseline under audio bars + warm golden bloom + System Tray icon!) and save as default:
cargo run --release -p frame-tools -- run-wallpaper 3085606089 --fps 30 --save

# 3. Relaunch with ZERO arguments (automatically resumes your saved wallpaper from %APPDATA%\frame-rust\settings.json!):
cargo run --release -p frame-tools -- run-wallpaper

# 4. Inspect your saved configuration:
cargo run --release -p frame-tools -- show-config

# 5. Test Application wallpaper embedding behind desktop icons (e.g. Windows Character Map or any standalone .exe):
cargo run --release -p frame-tools -- run-app C:\Windows\System32\charmap.exe
```

### Checklist
- [x] **Stray Feline (`3085606089`) baseline & glow**: Verified by owner.
- [x] **System Tray icon**: Verified by owner.
- [x] **Persistent config (`--save`)**: Verified by owner.
- [x] **Application wallpaper (`run-app`)**: Verified by owner.

---

## Phase 6 — Desktop Manager GUI (`frame-ui`) & General Particle Perspective Fix

Build both `frame-tools` (background worker) and `frame-ui` (desktop manager) in release mode, then launch `frame-ui`:

```powershell
# 1. Build both release binaries (required once so frame-ui finds target\release\frame-tools.exe):
cargo build --release -p frame-tools -p frame-ui

# 2. Launch the full desktop GUI (auto-resumes your saved wallpaper, opens the library window + tray icon):
.\target\release\frame-ui.exe

# Optional: start minimized directly into the system tray (0 MB UI RAM):
.\target\release\frame-ui.exe --minimized
```

### Checklist
- [ ] **Visual Craft & Library Grid**: Window opens with dark native Windows titlebar, matte graphite Wallpaper Engine–style layout (zero AI-slop aesthetics), animated `.gif` thumbnails for your 33 Steam Workshop & preset wallpapers, instant search (`/`), type filters (`All / Scene / Video / Web / App`), `Audio` filter, and sorting.
- [ ] **Switching & Applying Wallpapers**: Double-click any wallpaper (or click a tile -> **Apply Wallpaper**) to switch cleanly between Scene (`3085606089`, `2447397404`, `1959836574`), Video (`1498197700`), and Web (`1373816444`) wallpapers with zero GPU/RAM leaks.
- [ ] **Dynamic Property Editor**: Select `Stray Feline` (`3085606089`) or `Lofi Cabin` (`2447397404`), tweak a slider/toggle/color in the right-hand **Properties** panel, click **Apply Properties**, and confirm the live wallpaper updates immediately (and **Reset Defaults** restores defaults).
- [ ] **General Particle Perspective Fix (`3085606089`)**: Verify rain streaks now show natural 3D depth separation (fast close-up foreground streaks + distant fine drizzle) matching WE's `perspectiveoverridefov: 95°`.
- [ ] **Displays & Settings Tabs**: Check **Displays** shows your real monitor resolution/DPI topology; check **Settings** saves FPS (`15/30/60/120`), Master Volume, GPU profile, and Pause rules atomically and applies them live.
- [ ] **Close-to-Tray 0 MB UI RAM & Clean Exit**: Click the window's `X` close button -> the UI closes cleanly to the system tray while your wallpaper keeps running (check Task Manager: WebView2 UI memory disappears!). Double-click the tray icon (or right-click -> **Open frame-rust**) to reopen instantaneously; right-click tray -> **Exit frame-rust** to stop everything cleanly with zero leftover processes.

---

## Phase 7 — Single-Row WE Tab Deck, Filter Results Drawer, Per-Monitor Workers, Playlist Auto-Cycle & 3D `.mdl` Scenes

> Note: Close any running `frame-ui.exe` (tray right-click -> **Exit frame-rust**) before rebuilding `--release`.

```powershell
# 1. Rebuild release binaries with all Phase 7 features:
cargo build --release -p frame-tools -p frame-ui

# 2. Launch frame-ui:
.\target\release\frame-ui.exe
```

### Checklist
- [ ] **Single-Row Header (No Duplicate Logo)**: Verify there is only the native Windows titlebar copper-`F` logo + `"frame-rust 0.1.0"`, directly followed by the single-row WE folder-tab deck (`Installed / Discover / Favorites` | live pill + transport | `Import / Displays / Settings`).
- [ ] **Collapsible "Filter Results" Drawer**: Click **Filter Results** on both **Installed** and **Discover** tabs -> verify `Reset Filters`, `Show only` (`Approved / Audio Responsive / Customizable`), collapsible `Type`, `Age Rating`, `Resolution`, `Genre` checkboxes with `All / None`, and the `(Filtered)` badge work smoothly.
- [ ] **3D `.mdl` Depth-Buffered Scene (`3477054430` — *Cat with headphones on the roof*)**: Double-click *Cat with headphones on the roof* in **Installed** -> verify the 3D cat with pink headphones, rooftop, glowing city windows, and starry sky render cleanly with proper depth occlusion, and moving the mouse across the desktop smoothly turns the cat's head to follow the cursor! Also try WE 3D presets (`Demon Core`, `Neon Sunset`).
- [ ] **Per-Monitor Independent Wallpapers**: In **Displays**, select a specific monitor and apply a different wallpaper to each monitor (or test CLI `.\target\release\frame-tools.exe run-wallpaper 3477054430 --monitor \\.\DISPLAY1`).
- [ ] **Playlist Auto-Cycle**: In **Settings**, set **Playlist Auto-Cycle** to `5 min` (optional `Favorites only` + `Shuffle`) and verify wallpapers rotate automatically.

---

## Phase 8 — 6 Wallpaper Parity Fixes, Per-Wallpaper Audio Controls, Cropped `F` Tray Icon & Dark Popup Menu

```powershell
# Launch the freshly built stripped thin-LTO release GUI:
.\target\release\frame-ui.exe
```

### Checklist
- [ ] **Per-Wallpaper Audio Mute & Volume in Properties**: Select a wallpaper with music (e.g. `3388716953` *sims cat vibing on train* or `2447397404` *Lofi Cabin*), toggle **Wallpaper Audio** OFF in the right-hand **Properties** panel -> music stops immediately while other wallpapers stay unaffected; adjust the **Volume** slider and confirm it persists across switches.
- [ ] **Cropped Copper-`F` Tray Icon + Left-Click Dark Menu**: Look at the bottom-right Windows system tray -> verify the bold copper-`F` icon is sharp and unmistakable. **Left-click** (and right-click) the tray icon -> verify the matte-dark (`#15181d`) custom popup menu opens with bold `Open frame-rust`, copper active dots for `Pause`/`Mute`, and soft-crimson hover on `Exit frame-rust`.
- [ ] **All 6 Fixed Wallpapers**:
  - `3388716953` (*sims cat vibing on train*): stays fullscreen & animated (no tiling grid!).
  - `Neon Sunset`: starry deep-blue sky with cyan horizon glow, pinpoint stars, striped sun, neon mountains (no white sky!).
  - `Fantastic Car`: loads cleanly with zero worker error, solid glossy red Mustang + racing stripes + glass interior!
  - `Shimmering Particles`: warm golden round bokeh orbs (not B&W, not vertically stretched!).
  - `Demon Core`: fiery red/orange spiky 3D core & diamond nebula (not grayscale!).
  - `Dino Run`: crisp animated pixel dinosaur running smoothly on grass with moon & mountains!

---

## Phase 8b — Universal 3D Camera Rotation, Interactive Desktop Clicks (`Dino Run`) & Hide Anime Filter

```powershell
.\target\release\frame-ui.exe
```

### Checklist
- [ ] **Universal 3D Camera Angle (`3477054430` — *Cat with headphones on the roof*)**: Open `3477054430` and confirm the framing matches real Wallpaper Engine 1:1 (cat + glowing Moon positioned on the right third at `X ≈ 80%`, glowing apartment blocks and diagonal red roof on the left).
- [ ] **Interactive `Dino Run` Jump + Properties**: Open `Dino Run`, **left-click anywhere on your empty desktop** -> verify the pixel dinosaur immediately switches to its jump pose and leaps cleanly into the air (and lands back smoothly), follows your cursor horizontally, and switching **Dino** (`Vita / Doux / Mort / Tard`) or **Level** (`Mountains / Glacier / Country / Industrial / Mario`) in **Properties** switches the live character and background!
- [ ] **Hide Anime Filter (`Installed` & `Discover`)**: Open **Filter Results** on **Installed** -> tick **Hide Anime** -> anime-tagged wallpapers disappear immediately; open **Discover** -> tick **Hide Anime** -> Steam Workshop refreshes with `&excludedtags[]=Anime` so zero anime wallpapers appear in search/trending results.

---

## First-Run Onboarding Wizard, Quality Engine & Multi-Source Free Discover

```powershell
# Launch UI (rebuild release if testing release binaries):
cargo build --release -p frame-tools -p frame-ui
.\target\release\frame-ui.exe
```

### Checklist
- [ ] **First-Run Setup Wizard**: Opens automatically on first launch (or via **Settings → Run Setup Wizard**). Verify Step 1 (Low/Medium/High/Ultra presets + 15/24/30/60 FPS pills), Step 2 (Pause & Startup toggles), Step 3 (Library & Steam WE detection summary), and that choices persist into `settings.json`.
- [ ] **Quality Settings (End-to-End)**: In **Settings → Graphics Quality & Performance**, switch presets (`Low / Medium / High / Ultra`) and individual knobs (`Render resolution 50/75/100%`, `Particle density 50/75/100%`, `Bloom`, `3D shadows`, `Reflections`, `SSAO`), click **Save & Apply**, and confirm the active Scene wallpaper reloads cleanly with lower/higher GPU footprint.
- [ ] **Steam Workshop InfoBar**: Open **Discover → Steam Workshop** and verify the first-visit Windows 11 InfoBar clearly explains how Steam Workshop + original Wallpaper Engine ownership work, dismisses permanently via **Got it**, and re-opens via `?`.
- [ ] **Keyless Free Discover Sources**: Test **Wallhaven (4K)** (search, sort, 4K+ filter, Hide Anime), **NASA Live** (Public Domain space timelapses), **Wikimedia Loops** (CC0 / Public Domain / CC-BY videos), and **Free Catalog**; click **Download & Apply** on an item and verify it downloads into `%LOCALAPPDATA%\frame-rust\downloads\`, appears in **Installed**, and plays on the desktop.

---

## v2.0.0 Pre-Release Readiness Checklist

```powershell
# Close any running frame-ui.exe from the system tray first, then build & run release:
cargo build --release -p frame-tools -p frame-ui
.\target\release\frame-ui.exe
```

### Checklist
- [ ] **Zero-Flash Wallpaper Switching & Reloading**: Switch rapidly between two heavy Scene wallpapers (e.g. `3085606089` and `1959836574`) and change a property -> **Apply Changes**. Verify the previous wallpaper stays visible until frame 1 of the new wallpaper is painted (no 3–4s bare Windows desktop flash).
- [ ] **Settings 4-Tab Sub-Navigation**: Open **Settings** and verify all 4 tabs (`Quality & Performance`, `Playback & Rules`, `Playlists & Hotkeys`, `Library & System`) switch cleanly with no cramped or clipped controls even on narrower windows.
- [ ] **Per-Application Rules**: In **Settings → Playback & Rules**, click quick-add `chrome.exe · Keep Running` (or add `notepad.exe · Pause` / `vlc.exe · Mute`). Verify maximizing Chrome keeps the wallpaper running, focusing a `Pause` app pauses rendering, and focusing a `Mute` app silences wallpaper audio.
- [ ] **Mute on Other App Audio**: Enable **Mute when another app plays audio**, play a wallpaper with music (e.g. `2447397404` or `3388716953`), then start a YouTube video or Spotify track -> verify wallpaper audio mutes automatically within ~1s and resumes when the other audio stops.
- [ ] **Laptop Battery Pause**: Unplug AC power with **Pause on laptop battery power** enabled -> verify wallpaper pauses cleanly even when Windows Battery Saver is OFF.
- [ ] **Per-Wallpaper Alignment & Playback Speed**: Select a Scene or Video wallpaper -> adjust **Alignment** (`Cover / Contain / Stretch / Center`) and **Playback Speed** (`0.50×` / `1.50×`) in the right-hand Inspector -> confirm framing and animation/video speed update immediately and persist.
- [ ] **Multi-Monitor Mode Selector**: Open **Displays** and test `Per Display`, `Clone`, and `Span All` (if 2+ displays are connected, verify `Span All` stretches one seamless canvas across all monitors).
- [ ] **Named Custom Playlists & Global Hotkeys**: Create a playlist in **Settings → Playlists & Hotkeys**, right-click 2–3 wallpapers to add them, close the UI window to the system tray, and press **`Ctrl+Alt+P`** (Pause/Resume), **`Ctrl+Alt+M`** (Mute/Unmute), and **`Ctrl+Alt+N`** (Next Wallpaper) — plus test **Next Wallpaper** in the dark tray popup menu.
- [ ] **Drag & Drop Import**: Drag a local `.mp4`, `.jpg`, or wallpaper project folder from File Explorer onto the `frame-rust` window -> verify the dashed Fluent drop overlay appears and dropping imports it into **Installed**.
- [ ] **Safe Disk Delete**: Right-click a downloaded Wallhaven/NASA/Wikimedia/Free Catalog wallpaper -> click **Delete from Disk** -> confirm it deletes cleanly (and verify Steam Workshop / WE Preset items never show **Delete from Disk**).
- [ ] **Systemic Fixes Verification (`3293156956` & `884307090`)**:
  - `3293156956` (*Moonlight*): confirm radial cyan light shafts stream softly from the moon (`Light shafts - radial`, `"shape": "quad"`), with zero giant squares even if tested with WE `assets/` disabled.
  - `884307090` (*Perfect Wallpaper*): confirm background image, clock, and sakura WebGL petals render cleanly on first load (no `file:///null` / broken slideshow) and Task Manager shows low WebView2 + `dwm.exe` GPU% (throttled to your configured FPS and dropping to ~0% when paused).

---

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
- [ ] **Offscreen**: the PNG shows the whole model with correct masks and no missing parts.
- [ ] **Live**: the model animates behind the desktop icons on every display.
- [ ] **Cursor**: head and eyes follow the mouse.
- [ ] **Click**: a click on the empty desktop over the model plays a tap motion, if it has one.
- [ ] **Pause**: fullscreen, lock and battery pause the model; paused CPU and GPU are about 0%.
- [ ] **Manager**: a model can be imported with a preview, applied and is restored after restart.
- [ ] **Hotplug**: plug and unplug a display while a model runs.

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

---

## macOS Phase 8: packaging and release

Build the DMG with `scripts/package-macos.sh` (needs `scripts/build-libmpv-macos.sh` first), or
download it from a `v<version>-mac.<N>` release. Test on a user account that has never run
frame-rust, so no settings, LaunchAgent or permission grants exist.

### Checklist
- [ ] **Checksum**: `shasum -a 256 -c SHA256SUMS-macos.txt` passes next to the DMG.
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
  `shasum -a 256 -c SHA256SUMS-macos.txt` and `gh attestation verify <dmg> --repo
  ExorTek/frame-rust-for-mac` pass. The DMG from the release installs and runs.
- [x] **Memory table**: dropped (owner, 2026-12-23, macOS Phase 14).
## Web wallpaper clicks (#111, #112)

- [x] Koi pond or any canvas wallpaper: clicking open water reacts.
- [x] A wallpaper with its own settings button: the button opens the panel, its buttons and checkboxes work, its sliders drag.
- [x] Clicking next to a button does not press it.
- [x] Dragging a selection box around desktop icons still works over an interactive wallpaper.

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

## Scene sounds and video GPU (#115, #114)

- [ ] `2725249413`: exactly one background track plays (which one depends on the time of day).
- [ ] `3353695150`: one song plays; its buttons switch tracks without the old one going on.
- [ ] A scene with plain looping ambient sounds (`3846170330`) sounds as before.
- [ ] Mute and unmute, and a fullscreen pause, leave the same track playing.
- [ ] On a two-GPU PC, a video wallpaper uses the GPU chosen in Settings (Task Manager, per-process GPU column).

## Frame pacing, new look and requests (#92, #113, #118, #120)

- [ ] A scene with slow particles or fog (`1960765686`) and a Live2D model move evenly, without hitches.
- [ ] Inspector buttons stay inside the panel in every language; the playing card shows an accent line and caption.
- [ ] Download something from Discover: the bottom right shows speed and total, and the panel has values.
- [ ] Now Playing tab: every option changes the preview; Apply shows the same layout on the desktop.
- [ ] Your own music: choose a file for a video, an image, a scene and a web wallpaper. It loops, replaces the wallpaper's sound, stops on mute and on a fullscreen pause, and Remove brings the old sound back.
- [ ] Tray, with a playlist that has wallpapers: Next Playlist goes through the lists and back to all wallpapers.
- [ ] Hide desktop icons (1 minute): they disappear when idle and return at the first mouse move. End `frame-rust` from Task Manager while they are hidden: they return. With "Show desktop icons" off in Explorer they never appear.
- [ ] Apply a wallpaper (also the Music one), press Stop, quit from the tray and start again: nothing plays. Apply one: it is back after the next restart. With a playlist timer set, Stop stays stopped.

## Single-decode Clone mode (#85)

Needs two displays of the same aspect ratio.

- [ ] Display mode Clone, Settings → "Clone: decode video once" on: both displays show the video.
- [ ] Task Manager shows one video decode load, not two.
- [ ] A fullscreen app on one display leaves the video running; on both displays it pauses.
- [ ] Unplug and replug a display, then change a resolution: the picture returns on both.
- [ ] Switch wallpapers ten times: no black screen, no freeze.
- [ ] Turn the setting off: playback is as before.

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
