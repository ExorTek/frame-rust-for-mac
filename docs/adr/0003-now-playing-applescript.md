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
