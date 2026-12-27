# 0003: now playing through AppleScript

Status: accepted, 2026-12-22.

## Decision
Query Music and Spotify with AppleScript. For YouTube Music, read matching browser tab titles where the browser allows it.

## Alternative
`mediaremote-adapter`: covers all players but relies on a private framework that Apple restricted in macOS 15.4.

## Consequences
The user grants Automation permission per app. YouTube Music gives less detail, and unsupported players are not shown.

## Phase 7 implementation notes
- Scripts are fixed strings run by `/usr/bin/osascript`. An app is asked only while its process
  runs, so nothing is launched. Since REPORT Batch B the process list is read in-process through
  libproc (`proc_listallpids`, `proc_name`) instead of starting `pgrep`.
- Music gives metadata and artwork. Spotify gives metadata only: its artwork is a URL, and nothing
  is fetched from the network.
- YouTube Music: the tab title in Safari, Chrome, Brave and Edge. It is assumed to be playing, with
  no position, duration or artwork. Firefox cannot be scripted.
- Transport control (Phase 7b): fixed scripts for previous, play/pause and next in Music and
  Spotify, sent only while the app runs. Browser tabs cannot be controlled.

## REPORT Batch B (polling)
- Music and Spotify are asked every 10 s (was 2 s). The distributed notifications
  `com.apple.Music.playerInfo` and `com.spotify.client.PlaybackStateChanged` wake the query thread
  at once; the position is moved forward between answers. Observing them needs no Automation
  permission. They are delivered on the main run loop, which the desktop host pumps, with
  "deliver immediately", because the worker is an accessory app and never active.
- Browsers are asked at most every 15 s, and the last answer is kept in between. The script asks
  each window once for its `YouTube Music` tabs (`every tab of w whose URL starts with ...`)
  instead of once per tab. A playing tab's title can lag by up to 15 s.
- A source whose script fails (error, timeout, denied permission) waits twice as long after each
  failure, up to 60 s. A player notification or a transport command resets it.
- `osascript` still starts once per answer. A long-lived script per player was considered and left
  out (owner decision, 2026-12-23).

## MediaRemote through perl (2026-12-27)
Owner decision after YouTube Music showed "Chrome" and neither it nor Spotify had a cover.
- Since macOS 15.4 the private `MediaRemote` framework answers only Apple-signed processes; the
  worker itself gets nothing. Loaded into `/usr/bin/perl` (DynaLoader), our library
  `libframe_mediaremote.dylib` (`crates/mediaremote`, in `Contents/Frameworks`) gets what Control
  Center shows: title, artist, album, duration, position, play state, the cover bytes and the
  playing app, for any app (Music, Spotify, browsers and their installed web apps).
- The worker starts `/usr/bin/perl -e <fixed script> <library>` with an empty environment, the
  library path taken only from next to its own executable, and talks over pipes: one line per
  change, at least every 30 s; transport words on stdin (`MRMediaRemoteSendCommand`), so the
  buttons work for every app. The helper exits when stdin closes.
- A browser source is `youtube-music@<browser>` when the app is the installed `YouTube Music` web
  app or the browser has a `music.youtube.com` tab (the tab scan above), else the browser name.
- Nothing is fetched from the network: the cover comes from `MediaRemote`.
- Fallback: when the library is missing, perl fails, or no line comes for 90 s, the AppleScript
  path above runs unchanged, and the helper is tried again after 5 s, doubling up to 60 s.
- Risk: this relies on a private framework and on Apple not limiting perl or `dlopen` into it.
  When that closes, the fallback keeps the old behavior.
