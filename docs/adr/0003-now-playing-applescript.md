# 0003: now playing through AppleScript

Status: accepted, 2026-12-22.

## Decision
Query Music and Spotify with AppleScript. For YouTube Music, read matching browser tab titles where the browser allows it.

## Alternative
`mediaremote-adapter`: covers all players but relies on a private framework that Apple restricted in macOS 15.4.

## Consequences
The user grants Automation permission per app. YouTube Music gives less detail, and unsupported players are not shown.

## Phase 7 implementation notes
- Scripts are fixed strings run by `/usr/bin/osascript`. An app is asked only while `pgrep` finds its
  process, so nothing is launched.
- Music gives metadata and artwork. Spotify gives metadata only: its artwork is a URL, and nothing
  is fetched from the network.
- YouTube Music: the tab title in Safari, Chrome, Brave and Edge. It is assumed to be playing, with
  no position, duration or artwork. Firefox cannot be scripted.
- Transport control (Phase 7b): fixed scripts for previous, play/pause and next in Music and
  Spotify, sent only while the app runs. Browser tabs cannot be controlled.
