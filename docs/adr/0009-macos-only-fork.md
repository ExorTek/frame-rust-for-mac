# 0009: macOS-only fork with selective upstream sync

Status: accepted, 2026-12-23. Supersedes 0001.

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
- **Shared files keep their upstream hunks.** The `cfg(windows)` and Linux hunks in shared files,
  and the target-specific dependencies in `Cargo.toml`, stay as upstream has them. They are not
  compiled on macOS. Only the `mod` lines of deleted files are removed, because rustfmt fails on a
  plain `mod x;` whose file is missing. `cfg_attr(..., path = ...)` lines are kept.
- **Selective sync, by pull request.** The fork may change shared code freely. Each upstream sync
  is its own `sync/upstream-*` branch and fork PR. `cargo xtask sync-upstream [<ref>]` runs
  `git merge --no-commit` with upstream and then does two things. It deletes every path from
  `removed-paths.txt` again, including new upstream files under the removed folders. It resets
  every path in `xtask/ours-paths.txt` to the fork's version. The owner reviews what upstream
  brought in the PR. When the fork has diverged from upstream on purpose in a shared file, that
  file is added to `ours-paths.txt`, and from then on upstream changes to it are ported by hand.
- **Guard.** `cargo xtask ci` first runs `check-removed`, which fails while a removed path is
  tracked.
- **Separation rule.** macOS logic lives in `macos/` modules (or `macos_*.rs` files). Shared files
  get only small hooks into them. This keeps sync conflicts small and makes it possible to remove
  stale hunks later. About 2k lines of current fork changes in shared files are moved in a
  follow-up (Phase 16b). The largest are `crates/ui/assets/app.js`, `crates/scene/src/project.rs`,
  `crates/render/src/live2d.rs`, `crates/ui/src/app.rs` and `xtask`.

## Alternatives
- Strip every Windows and Linux hunk from shared files (hard fork). This gives the cleanest code,
  but almost every upstream sync would conflict, and in practice syncing would stop. It can still
  be done file by file: a shared file listed in `ours-paths.txt` can lose its stale hunks.
- Keep everything and only stop building Windows and Linux (0001). The fork would carry about 47k
  lines it never builds.

## Consequences
- The fork CI builds and tests macOS only. Windows and Linux users are sent upstream.
- A new Windows-only top-level file that upstream adds with a new `cfg(windows) mod` line does not
  match the removed list. It stays as dead code until it is added to the list. Its `mod` line is
  removed at the same time.
- A sync can bring a `use` of a deleted module into a shared file. That fails only on Windows or
  Linux, so macOS CI does not see it, which is acceptable.
- The cost of syncing grows with every file in `ours-paths.txt`. Each sync PR shows how much
  upstream work was left out.
