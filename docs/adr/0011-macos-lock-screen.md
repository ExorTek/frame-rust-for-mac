# 0011: Live wallpaper on the macOS lock screen

Status: accepted, 2026-12-28. Result of the v3.7.0 Phase C spike (`PLAN.md`). Decides the v3.8 scope.

## Context
The desktop host draws the live wallpaper in a window at desktop level. The lock screen is drawn by
the system, and no third-party window shows there. The owner asked whether a live (video) wallpaper
can reach the lock screen another way. Three ways were known:
- A `com.apple.wallpaper` ExtensionKit extension. It needs the private entitlement
  `com.apple.private.wallpaper.extension`, which Apple does not grant to third parties.
- The per-user Aerial catalog in `~/Library/Application Support/com.apple.wallpaper/aerials/`
  (`manifest/entries.json`, `manifest.tar`, `videos/<asset-id>.mov`). Other Mac wallpaper apps were
  thought to add their videos there. This was not confirmed.
- The system image provider (`com.apple.wallpaper.choice.image`), which `NSWorkspace
  setDesktopImageURL:forScreen:options:` and the Wallpaper settings write to. Phase B (PR #60) uses
  it for a still of the live wallpaper.

The spike ran on macOS 27.3.1 (26C91), Apple silicon, with a synthetic HEVC clip (`testsrc2`,
1920x1080, 10 s, `hvc1`). `entries.json`, `manifest.tar`, `manifest.source` and
`Store/Index.plist` were backed up first and restored at the end. The restored files match the
backup hashes. The wallpaper choices in `Index.plist` match the backup.

## Findings
1. **The Aerial catalog in the user folder is not read.** A new category and asset were added to
   `aerials/manifest/entries.json`, and the clip was copied to `videos/<asset-id>.mov`, with a
   thumbnail. Even after a `WallpaperAgent` restart, which also restarts
   `WallpaperAerialsExtension`, the category did not show in System Settings. The extension log shows
   the reason:
   - It asks Apple's server for a remote resource configuration. On this build the request returns
     HTTP 404.
   - It then logs "No remote resource configuration; using the manifest on disk" and "Loading
     fallback manifest (AerialManifestLocalPathOverride: none)".
   - The fallback manifest is `WallpaperAerialsExtension.appex/Contents/Resources/entries.json` on
     the read-only system volume, not the copy in the user folder.
2. **The user copy is Apple's download.** `manifest/entries.json` is byte-identical to the
   `entries.json` inside `aerials/manifest.tar`, and `manifest.source` names the remote tar. When the
   download path works, a new remote manifest replaces `entries.json`. Any edit would be lost.
3. **Hidden overrides are out of reach.** The extension binary reads `AerialManifestForceLocal`,
   `AerialManifestLocalPathOverride` and `AerialManifestURLOverride`. They are read from the
   extension's sandbox container (`~/Library/Containers/com.apple.wallpaper.extension.aerials`). TCC
   blocks access to that container from other apps ("Operation not permitted"). Debug switches like
   these can change or vanish in any update. A shipped app must not rely on them.
4. **The image provider takes a `.mov` path but shows no video.** The test clip ended up as the
   desktop choice (`com.apple.wallpaper.choice.image`, `type = imageFile`, URL of the `.mov`). The
   file picker in Settings greys out `.mov`. The desktop then showed only the choice's fill colour
   (blue, from `EncodedOptionValues`), not a frame of the clip. The image extension cannot decode a
   movie.
5. **Another wallpaper app has its own extension container.**
   `~/Library/Containers/wallspace.app.wallpaper-extension` exists on the test Mac (from a trial
   install, since removed). How that app registers its extension, and with which entitlement, was
   not checked. No third-party code was run or copied.
6. **Image-provider stills can go stale.** `Index.plist` still pointed two desktops at a
   `$TMPDIR/StaticWallpaper/*_static.jpg` from another app. The file no longer exists. The system
   keeps such choices even when the file is gone. Phase B already keeps its stills in the app data
   dir, not in `$TMPDIR`, and restores the original picture on Quit or when turned off.
7. **Phase B still on the lock screen: confirmed.** The lock screen shows the desktop choice of
   the image provider. Owner check on `main` after PR #60 (2026-12-28): with "Match desktop
   picture" on, the lock screen shows the still of the live wallpaper; turning it off or Quit
   restores the original picture.

## Decision
- **No-go for a live (video) lock screen in v3.8.** No public path was found:
  - The Aerial catalog is not read from the user folder.
  - The extension point needs a private entitlement.
  - The image provider does not play movies.
- **The lock screen shows a still.** Phase B (`setDesktopImageURL` with a still of the live
  wallpaper) is the supported way (finding 7). The hidden
  `sync_windows_lockscreen` setting stays hidden on macOS.
- **No writes to system wallpaper stores.** The app does not edit `com.apple.wallpaper` files
  (`aerials/`, `Store/Index.plist`) or wallpaper defaults.

## Alternatives
- Edit `entries.json` and restart `WallpaperAgent`. This does not work on 27.3.1 (finding 1), would
  be overwritten by Apple's download (finding 2), and needs a process kill.
- Set the hidden defaults in the extension container. TCC blocks this, and the keys are private
  (finding 3).
- Ship our own `com.apple.wallpaper` extension. This needs a private entitlement. Revisit only if
  Apple documents the extension point, or if a check of how other apps do it shows a public route.

## Consequences
- v3.8 does not plan lock screen video. `PLAN.md` keeps the lock screen to the Phase B still.
- If a later macOS release documents third-party wallpaper extensions, a new ADR replaces this one.
- Spike scripts and backups stayed in the session scratchpad. Nothing was added to `crates/`.
