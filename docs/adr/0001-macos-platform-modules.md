# 0001: macOS support as per-platform modules

Status: superseded by 0009 (2026-12-23). Accepted 2026-12-22.

## Decision
Keep the existing crate workspace. Add macOS code in separate modules behind `cfg(target_os = "macos")`, following the Linux host.

## Reason
An upstream PR stays possible and upstream merges stay small.

## Consequences
Shared code that assumes Windows must be gated, and Windows and Linux CI must stay green.
