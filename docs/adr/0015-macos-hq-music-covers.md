# 0015: Music covers from the source app

Status: accepted, 2026-12-30. `PLAN.md`, "HQ music covers from the source app".

## Context
Covers on macOS come from `MediaRemote`, which passes on what the player gave it. The
`YouTube Music` Chrome web app gives a 120 x 120 JPEG, so widgets and wallpapers show it blurred.
Music and Spotify keep larger covers of their own. Before this change, only Music's artwork was
asked through `AppleScript`, and only when `MediaRemote` brought none; nothing was fetched from the
network.

Spike, 2026-12-30:
- The `YouTube Music` web app's window is a plain entry of `windows` of `Google Chrome` for
  `AppleScript` (`mode` is `normal`). Its tab title is "Song | YouTube Music" while a track plays.
- Its tab URL is `music.youtube.com/watch?v=<id>` only on a watch page. On the home page it is
  `https://music.youtube.com/`. On the owner's machine, with a track playing and the player page
  open, `AppleScript` still read `https://music.youtube.com/` and the title "YouTube Music".
- `MediaRemote`'s now-playing dictionary holds no video id. `ContentItemIdentifier` is a random
  UUID, and `ArtworkIdentifier` is a hash.
- `i.ytimg.com/vi/<id>/` serves `maxresdefault.jpg` (1280 x 720), `sddefault.jpg` (640 x 480) and
  `hqdefault.jpg` (480 x 360). The two 4:3 pictures hold the 16:9 picture between black bars.
- Other apps get a better `YouTube Music` cover by running JavaScript in the tab (Chrome's "Allow
  JavaScript from Apple Events") or through a browser extension. Both were turned down. While the
  Chrome setting is on, any app with the Automation permission can run JavaScript in every tab.

## Decision
1. Each app's own cover is asked first, then `MediaRemote`'s cover is used as the fallback.
   - Music: `raw data of artwork 1 of current track`, through `AppleScript`.
   - Spotify: `artwork url of current track`, through `AppleScript`. Only
     `https://i.scdn.co/image/<16 to 64 hex digits>` is taken and fetched.
   - `YouTube Music` (a browser tab or the web app): one script per browser returns the title and
     URL of the first tab whose URL starts with `https://music.youtube.com/watch?`. The `v` value
     must be 11 characters of `[A-Za-z0-9_-]`. It is used only when the tab title, without the
     site name, equals the playing title, because the URL can still be the last track's. The
     pictures are tried largest first. The 16:9 picture is cut to its centre square and encoded
     as JPEG (quality 90).
   - Without a watch URL, `YouTube Music` keeps `MediaRemote`'s cover. No JavaScript is run and
     no new permission is asked.
2. Network fetches go only to each source's own CDN: `i.scdn.co` and `i.ytimg.com`. They run
   through `/usr/bin/curl` with `-q` (so `~/.curlrc` is not read), HTTPS only, also on redirects.
   The limits are 10 s and 4 MiB, and the fetch stops when the monitor stops. An address is built
   only from a fixed host and a checked id. No cookies are sent.
3. `AppleScript` text is fixed: every script is a `&'static str`, and no external data is ever
   built into one.
4. A track without its app's cover is asked again every 15 s, at most 4 times, because the watch
   URL or the tab title can arrive later. A cover that arrives bumps `thumbnail_rev`. The
   existing `fetch_artwork` option still turns covers off.

## Consequences
- Music and Spotify covers are no longer limited by what `MediaRemote` passes on. Covers are
  still decoded to at most 512 px (`cover.rs`).
- Spotify's and `YouTube`'s CDNs learn which track plays. They are the same services that already
  stream it.
- `YouTube Music` gets the larger cover only when its tab shows a watch URL to `AppleScript`. On
  the spike machine this did not happen in the web app, so there it keeps the 120 px cover.
- A track change runs one or two more `osascript` calls and up to three fetches, on the query
  thread. Transport commands have their own thread.
- Other media in a browser (not `YouTube Music`) runs the watch tab script up to 4 times per
  track. It finds no matching tab, so nothing is fetched.
