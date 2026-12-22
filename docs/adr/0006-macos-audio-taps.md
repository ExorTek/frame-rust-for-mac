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
