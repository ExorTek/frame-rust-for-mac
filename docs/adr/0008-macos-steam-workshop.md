# 0008: Steam Workshop on macOS through DepotDownloader

Status: accepted.

## Context
Wallpaper Engine is not available on Steam for Mac, so the Steam client never downloads its
Workshop items or the scene `assets/` folder. Steam offers no HTTP download for them:
`ISteamRemoteStorage/GetPublishedFileDetails` returns an empty `file_url` and only a depot manifest
(`hcontent_file`). A client of Steam's CM network is needed, and the account must own Wallpaper Engine.

## Decision
- The manager uses DepotDownloader 3.4.0 (SteamRE, GPL-2.0), a separate program. On first use it
  downloads `DepotDownloader-macos-arm64.zip` (`-x64` on Intel) from the project's GitHub release with `/usr/bin/curl`
  (HTTPS only), checks the pinned SHA-256 of the zip, unpacks it with `/usr/bin/ditto` into
  `~/Library/Application Support/frame-rust/depotdownloader`, and checks the pinned SHA-256 of the
  binary before every start. It is native to the Mac; no Rosetta. It is never bundled, and none of its
  code is copied.
- Sign-in is a QR code for the Steam Mobile App (`-qr -remember-password`). The manager draws the
  QR from DepotDownloader's text output. The app never sees a password. The same run uses
  `-manifest-only` on app 431960, so it also checks ownership: `... is not available from this
  account` means the account does not own Wallpaper Engine, and the manager offers the store page.
- The account name comes from DepotDownloader's output and is stored as `steam_user` (letters,
  digits, `_`). DepotDownloader keeps the refresh token in .NET isolated storage
  (`~/Library/Application Support/IsolatedStorage/.../account.config`); the manager records that
  file after sign-in and deletes only it on sign-out.
- Downloads: `-username <name> -remember-password -app 431960 -os windows` plus `-pubfile <id> -dir
  <root>/steamapps/workshop/content/431960/<id>` for items, or `-filelist` (`regex:^assets/`) `-dir
  <root>/steamapps/common/wallpaper_engine` for the scene files, which then become the assets folder.
  `<root>` is `~/Library/Application Support/frame-rust/steam`, a Steam-style library that
  `crates/scene` scans on macOS; `STEAM_PATH` keeps its `/` separators on macOS.
- Arguments are an argv list; Workshop IDs are digits only (or parsed from a `steamcommunity.com`
  item link). Standard input is an open pipe that is never written, so a password prompt (an expired
  or revoked sign-in) waits; the manager stops the run and asks for a new QR sign-in.
- Progress: DepotDownloader prints a percentage only when a file is done, so a one-file video
  item would jump from 0 to 100. For items the manager also divides the bytes the process has
  written (`proc_pid_rusage`, `ri_logical_writes`) by the file lengths under the item folder
  (DepotDownloader creates each file at full length first); written bytes also count as activity
  for the idle timeout. The higher of the two values is shown.
- Workshop browsing reuses the Windows parser; only the HTTPS GET is `/usr/bin/curl` on macOS.

## Alternatives
- SteamCMD (tried first in this phase, spike passed): x86_64 only (Rosetta 2), no QR login, the
  password is typed in Terminal, and the session is cached only after an interactive login that
  ends with `quit`. Too many manual steps.
- A Steam CM client in Rust: no external program, but protobuf, websocket, AES and decompression
  dependencies and weeks of work, plus upkeep when Steam changes.
- Third-party "workshop downloader" sites: do not work for paid apps and break Steam's terms.

## Consequences
- Updating DepotDownloader is a code change (new URL and hashes).
- GPL-2.0 applies to DepotDownloader as a separate program the user downloads; the app ships none of it.
- A revoked sign-in or a removed token store needs a new QR sign-in.
- Steam may change its protocol; DepotDownloader must then be updated.
- 2026-12-26 (owner): Discover also has a desktophut.com link-out that opens the site in the
  default browser. Its terms forbid scraping, bulk download and bypassing its ads, so the app does
  not list or download its wallpapers; the user imports the downloaded file.
