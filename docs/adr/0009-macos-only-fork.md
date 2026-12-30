# 0009: macOS-only fork with selective upstream sync

Status: accepted, 2026-12-23; amended 2026-12-30 (platform code stripped from shared files).
Supersedes 0001.

## Context
The owner decided on 2026-12-23 that the fork is macOS only. Others develop Windows and Linux
upstream (`aliumutidiz/frame-rust`), so the fork should not carry them. Upstream is still worth
merging: scene, Live2D, shader, Workshop and UI fixes reach macOS for free. Upstream is very
active, though: 691 commits in the 60 days before this decision. Shared files with
`cfg(windows)` / `cfg(target_os = "linux")` hunks change often, for example `crates/ui/src/app.rs`
(113 commits), `crates/render/src/scene_renderer.rs` (105) and `crates/tools/src/main.rs` (68).
Staying in full lockstep with upstream would also limit how freely the fork can change shared
code.

## Decision
- **Whole-file deletes.** Every Windows-only and Linux-only file and folder is deleted: platform
  modules, Windows default paths that macOS replaces through `cfg_attr(path)`, tools, tests,
  packaging (`installer/`, `linux/`, `scripts/build-release.ps1`), `release.yml` and the Linux
  and Windows research docs. The list is in `xtask/removed-paths.txt`.
- **No platform gates in shared files (since 2026-12-30).** The owner decided on 2026-12-30 that
  the fork is a port and takes the merge conflicts this causes. Every Windows and Linux hunk in
  shared files is deleted: `cfg(windows)`, `cfg(target_os = "linux")` and every predicate that is
  false on macOS. The macOS gates go too, because the fork builds for macOS only: code behind
  `cfg(target_os = "macos")`, `cfg(unix)` or `cfg(not(windows))` is kept without its gate, and
  `cfg_attr(target_os = "macos", path = ...)` becomes a plain `#[path = ...]`. In `Cargo.toml`
  the Windows and Linux target tables are deleted and the macOS tables become plain dependency
  tables. The manager page loses its Linux branches, Linux-only cards and the Linux setup notice;
  setting keys and `win-*` CSS class names stay, so saved settings keep working. Gates on
  `test`, `debug_assertions` and `target_arch` (the universal DMG) stay.
- **Selective sync, by pull request.** The fork may change shared code freely. Each upstream sync
  is its own `sync/upstream-*` branch and fork PR. `cargo xtask sync-upstream [<ref>]` runs
  `git merge --no-commit` with upstream and then does two things. It deletes every path from
  `removed-paths.txt` again, including new upstream files under the removed folders. It resets
  every path in `xtask/ours-paths.txt` to the fork's version. The owner reviews what upstream
  brought in the PR. When the fork has diverged from upstream on purpose in a shared file, that
  file is added to `ours-paths.txt`, and from then on upstream changes to it are ported by hand.
- **Guard.** `cargo xtask ci` first runs `check-removed`, which fails while a removed path is
  tracked, and then `check-platform`, which fails while a tracked Rust file has a `cfg`, `cfg!` or
  `cfg_attr` predicate naming `windows`, `unix`, `target_os`, `target_family` or
  `target_vendor`, or a `Cargo.toml` has a target table.
- **Separation rule.** macOS logic lives in `macos/` modules (or `macos_*.rs` files). Shared files
  get only small hooks into them. This keeps sync conflicts small and makes it possible to remove
  stale hunks later. About 2k lines of current fork changes in shared files are moved in a
  follow-up (Phase 16b). The largest are `crates/ui/assets/app.js`, `crates/scene/src/project.rs`,
  `crates/render/src/live2d.rs`, `crates/ui/src/app.rs` and `xtask`.

## Alternatives
- Keep the upstream `cfg(windows)` and Linux hunks in shared files (this ADR from 2026-12-23 to
  2026-12-30). Merges stayed cheap, but the fork carried thousands of lines it never built, and
  each sync still had to drop new Windows-only hunks by hand. Replaced by the decision above.
- Stop syncing (hard fork). Not chosen: upstream scene, Live2D, shader, Workshop and UI work is
  still wanted.
- Keep everything and only stop building Windows and Linux (0001). The fork would carry about 47k
  lines it never builds.

## Consequences
- The fork CI builds and tests macOS only. Windows and Linux users are sent upstream.
- Every upstream edit inside or next to a stripped hunk now conflicts. The hot files are
  `crates/ui/src/app.rs`, `supervisor.rs`, `protocol.rs`, `crates/render/src/scene_renderer.rs`
  and `crates/tools/src/main.rs`. The sync still uses `git merge`, so the merge base moves and only
  new upstream edits conflict. Conflicts are resolved by hand in the sync PR.
- A clean merge can still bring new Windows or Linux code into a shared file. `check-platform`
  fails until it is deleted in the sync PR. A new Windows-only file that upstream adds with a new
  gated `mod` line is caught the same way; the file is deleted, or added to the removed list.
- Upstream fixes inside Windows- or Linux-only code are left out on purpose.
- The workspace no longer builds on Windows or Linux at all.
- The cost of syncing grows with every file in `ours-paths.txt`. Each sync PR shows how much
  upstream work was left out.
