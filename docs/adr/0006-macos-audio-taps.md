# 0006: system audio through Core Audio process taps

Status: accepted.

## Decision
- The spectrum comes from a private global process tap read through a private aggregate device.
  The minimum system is therefore macOS 14.2.
- `objc2-core-audio` does not bind the tap API, so `CATapDescription` and the two tap functions are
  declared in `crates/audio/src/macos/capture.rs`.
- "Mute when another app plays audio" cannot trust `IsRunningOutput`: some apps keep output running
  while silent. The other processes are tapped on their own and only real sound counts.
- Web wallpaper audio comes from `com.apple.WebKit.GPU`, which has the same bundle id in every host.
  `lsof` shows which app it serves through the cache path `com.apple.WebKit.GPU+<host>`.
- The usage strings are embedded in the unbundled binaries from `crates/ui/macos-info.plist`.
- REPORT Batch C: the global tap runs only while some process other than the worker has audio
  output running (`kAudioProcessPropertyIsRunningOutput`, `WebKit` services included), checked
  every second; otherwise the tap and its aggregate device are released. The spectrum is analyzed
  once per wallpaper frame (16 to 100 ms), not at a fixed 16 ms. Once the input looks blocked, the
  tap is opened for a 2 s probe every 30 s instead of running on zeros.

## Alternatives
- ScreenCaptureKit: needs the screen recording permission.
- `responsibility_get_pid_responsible_for_pid`: private API.

## Consequences
- The `WebKit` cache path is not documented. If it changes, other apps' web audio (Safari) stops
  muting the wallpaper; the wallpaper never mutes itself because of it.
- A denied recording permission delivers zeros without an error. The manager shows a hint when
  another app has had output running for ten seconds and nothing was ever heard. It can appear
  although permission is granted, if that app is silent.
- Every worker (one per display) runs its own tap and player queries.
- An app that keeps output running while silent keeps the tap running, as before Batch C.
- After a long silence, sound reaches the spectrum up to about a second late while the tap opens.
