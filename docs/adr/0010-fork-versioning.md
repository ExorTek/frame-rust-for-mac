# 0010: Fork version line and plain release tags

Status: accepted, 2026-12-24. Replaces the "Release / versioning" decision in `PLAN.md` section 5
(`v<upstream>-mac.N` tags).

## Context
Releases were tagged `v<upstream>-mac.N`, and the workspace version had to match upstream's. Since
upstream v3.1.0 the fork has gained a lot of macOS-only work: span layout, the display link, per-app
rules, the settings screen, the updater and the REPORT fixes. A `mac.N` counter on an upstream
number does not show that. Upstream also bumps `[workspace.package] version` on every release, so
any fork-owned number in `Cargo.toml` conflicts on every sync.
No published build has the fork updater: `v2.5.3-mac.1` predates Phase 15a. Changing the tag format
breaks no installed client.

## Decision
- **Own version line.** The workspace version in `Cargo.toml` is the fork's version, starting at
  `3.2.0` (upstream base v3.1.0, `3d2e82f`). The fork bumps it for its own releases. Upstream's
  number no longer decides it.
- **Plain tags.** Releases are tagged `v<x.y.z>`. A prerelease has a suffix, `v<x.y.z>-<suffix>`,
  made of dot-separated alphanumeric parts (`-rc1`, `-beta.2`). The tag version must equal the
  workspace version (`scripts/package-macos.sh` checks it). `release-macos.yml` runs on both forms
  and marks a release as a prerelease when the tag has a suffix.
- **Updater.** `ReleaseTag` (`crates/ui/src/macos/updater.rs`) compares `x.y.z`, then the suffix. A
  suffix sorts below the plain tag. Old `v<x.y.z>-mac.N` tags still parse, with `mac.N` as a suffix,
  so they sort below the fork's releases. An unpackaged build is `v<version>-dev`.
- **Sync.** `cargo xtask sync-upstream` keeps the fork's `[workspace.package] version` after the
  merge:
  - A `Cargo.toml` conflict that only touches that line resolves to the fork's line.
  - Any other conflict is left for a person.
  - `Cargo.lock` takes upstream's copy, then `cargo update --workspace --offline` refreshes the
    workspace entries.
  - The summary prints upstream's version and the version kept.
- **Upstream base.** The README names the upstream release the fork is based on. Each sync PR
  updates it when upstream moves.

## Alternatives
- Keep `v<upstream>-mac.N`. This is traceable to upstream, but it hides fork work and keeps
  `mac.N` in every tag.
- Put the whole `Cargo.toml` in `ours-paths.txt`. This would drop upstream dependency changes on
  every sync.

## Consequences
- The fork and upstream can show the same number for different code. The README names the upstream
  base.
- `CFBundleVersion` is `x.y.z`. A prerelease and its final release share it.
- A pushed upstream tag such as `v3.1.0` starts "Release (macOS)", but the job stops at the
  package script's version check.
