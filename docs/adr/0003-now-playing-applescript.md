# 0003: now playing through AppleScript

Status: accepted, 2026-12-22.

## Decision
Query Music and Spotify with AppleScript. For YouTube Music, read matching browser tab titles where the browser allows it.

## Alternative
`mediaremote-adapter`: covers all players but relies on a private framework that Apple restricted in macOS 15.4.

## Consequences
The user grants Automation permission per app. YouTube Music gives less detail, and unsupported players are not shown.
