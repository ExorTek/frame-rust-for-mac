//! Upstream sync for the macOS-only fork (ADR 0009).
//!
//! `removed-paths.txt` lists the Windows and Linux paths the fork deleted; `ours-paths.txt` lists
//! shared paths where the fork keeps its own version. `sync-upstream` merges an upstream ref
//! without committing, deletes the removed paths again, resets the ours paths and prints the
//! conflicts that are left. `check-removed` fails while a removed path is tracked.

use std::process::Command;

const REMOVED: &str = include_str!("../removed-paths.txt");
const OURS: &str = include_str!("../ours-paths.txt");
const DEFAULT_REF: &str = "upstream/main";

/// Glob patterns from one of the list files: one per line, `#` comments and blank lines skipped.
fn patterns(list: &str) -> Vec<&str> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// Whether `path` (slash-separated, relative to the repository root) matches `pattern`.
/// `**` matches any number of segments, `*` any run of characters inside one segment.
fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    match_segments(&pattern, &path)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| match_segments(rest, &path[skip..])),
        Some((first, rest)) => path.split_first().is_some_and(|(segment, tail)| {
            match_segment(first, segment) && match_segments(rest, tail)
        }),
    }
}

fn match_segment(pattern: &str, segment: &str) -> bool {
    let Some((head, tail)) = pattern.split_once('*') else {
        return pattern == segment;
    };
    let Some(rest) = segment.strip_prefix(head) else {
        return false;
    };
    (0..=rest.len())
        .filter(|&i| rest.is_char_boundary(i))
        .any(|i| match_segment(tail, &rest[i..]))
}

fn matches_any(patterns: &[&str], path: &str) -> bool {
    patterns.iter().any(|pattern| glob_match(pattern, path))
}

/// The paths of `paths` that match one of `patterns`, sorted and without duplicates.
fn select<'a>(patterns: &[&str], paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut hits: Vec<String> = paths
        .into_iter()
        .filter(|path| matches_any(patterns, path))
        .map(str::to_string)
        .collect();
    hits.sort();
    hits.dedup();
    hits
}

/// Runs git with an argument list and returns its standard output.
fn git(args: &[&str]) -> Result<String, ()> {
    let output = Command::new("git").args(args).output().map_err(|err| {
        eprintln!("Failed to run git: {err}");
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        eprintln!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Err(())
    }
}

/// Runs git with an argument list, showing its output; the exit status is returned, not checked.
fn git_status(args: &[&str]) -> Result<bool, ()> {
    eprintln!("> git {}", args.join(" "));
    Command::new("git")
        .args(args)
        .status()
        .map(|status| status.success())
        .map_err(|err| eprintln!("Failed to run git: {err}"))
}

fn tracked_files() -> Result<Vec<String>, ()> {
    let out = git(&["ls-files", "-z"])?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect())
}

fn unmerged_files() -> Result<Vec<String>, ()> {
    let out = git(&["diff", "--name-only", "-z", "--diff-filter=U"])?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect())
}

/// `cargo xtask check-removed`: fails while a path from `removed-paths.txt` is tracked.
pub fn check_removed() -> Result<(), ()> {
    let removed = patterns(REMOVED);
    let files = tracked_files()?;
    let hits = select(&removed, files.iter().map(String::as_str));
    if hits.is_empty() {
        eprintln!("check-removed: no Windows or Linux paths tracked.");
        return Ok(());
    }
    eprintln!("check-removed: these paths are listed in xtask/removed-paths.txt but tracked:");
    for hit in &hits {
        eprintln!("  {hit}");
    }
    eprintln!("Run `git rm -r` on them (and drop their `mod` lines), see ADR 0009.");
    Err(())
}

/// `cargo xtask sync-upstream [<ref>]`: merges `<ref>` (default `upstream/main`) without
/// committing, deletes the removed paths, keeps ours for the ours paths and lists what is left.
pub fn sync_upstream(args: &[String]) -> Result<(), ()> {
    let target = args.first().map_or(DEFAULT_REF, String::as_str);
    if target.starts_with('-') {
        eprintln!("sync-upstream: expected a ref, got `{target}`.");
        return Err(());
    }
    if !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        eprintln!("sync-upstream: commit or stash tracked changes first.");
        return Err(());
    }
    if let Some((remote, _)) = target.split_once('/')
        && git(&["remote"])?.lines().any(|r| r == remote)
    {
        git_status(&["fetch", remote])?;
    }

    // A conflicting merge exits non-zero; the conflicts are handled below.
    let clean = git_status(&["merge", "--no-commit", "--no-ff", target])?;
    if !clean && git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_err() {
        eprintln!("sync-upstream: the merge did not start.");
        return Err(());
    }

    let files = tracked_files()?;
    let removed = select(&patterns(REMOVED), files.iter().map(String::as_str));
    if !removed.is_empty() {
        let mut rm = vec!["rm", "-r", "-f", "-q", "--"];
        rm.extend(removed.iter().map(String::as_str));
        git(&rm)?;
    }

    let head_files = git(&["ls-tree", "-r", "-z", "--name-only", "HEAD"])?;
    let ours = select(
        &patterns(OURS),
        head_files.split('\0').filter(|p| !p.is_empty()),
    );
    if !ours.is_empty() {
        let mut checkout = vec!["checkout", "HEAD", "--"];
        checkout.extend(ours.iter().map(String::as_str));
        git(&checkout)?;
    }

    let left = unmerged_files()?;
    eprintln!("\nsync-upstream: merged {target} without committing.");
    eprintln!("  removed again: {} path(s)", removed.len());
    for path in &removed {
        eprintln!("    {path}");
    }
    eprintln!("  kept ours: {}", ours.join(", "));
    if left.is_empty() {
        eprintln!("  conflicts left: none");
    } else {
        eprintln!("  conflicts left ({}):", left.len());
        for path in &left {
            eprintln!("    {path}");
        }
    }
    eprintln!(
        "Next: resolve the rest, drop `mod` lines of removed files, run `cargo xtask ci`, \
         commit on a `sync/upstream-*` branch and open a PR on the fork."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_segments() {
        assert!(glob_match("linux/**", "linux/packaging/build-deb.sh"));
        assert!(glob_match(
            "crates/*/src/linux/**",
            "crates/ui/src/linux/tray.rs"
        ));
        assert!(glob_match(
            "crates/*/src/linux/**",
            "crates/audio/src/linux/mpris/mod.rs"
        ));
        assert!(glob_match(
            "crates/*/tests/linux_*.rs",
            "crates/tools/tests/linux_desktop.rs"
        ));
        assert!(glob_match("docs/linux.md", "docs/linux.md"));
        assert!(!glob_match("docs/linux.md", "docs/linux.md.bak"));
        assert!(!glob_match(
            "crates/*/src/linux/**",
            "crates/ui/src/macos/window.rs"
        ));
        assert!(!glob_match(
            "crates/*/tests/linux_*.rs",
            "crates/ui/tests/macos_content.rs"
        ));
        assert!(!glob_match(
            "crates/ui/src/window.rs",
            "crates/ui/src/macos/window.rs"
        ));
        assert!(!glob_match("linux/**", "crates/linux/x.rs"));
    }

    #[test]
    fn lists_parse_and_keep_macos_paths() {
        let removed = patterns(REMOVED);
        assert!(removed.contains(&"installer/**"));
        assert!(!removed.iter().any(|p| p.starts_with('#') || p.is_empty()));
        for kept in [
            "crates/ui/src/macos/window.rs",
            "crates/ui/src/app.rs",
            "crates/desktop-host/src/lib.rs",
            "crates/desktop-host/src/host_unsupported.rs",
            "crates/audio/src/macos/media.rs",
            "crates/render/src/video_tex_unsupported.rs",
            ".github/workflows/ci.yml",
            ".github/workflows/release-macos.yml",
            "scripts/package-macos.sh",
            "README.md",
        ] {
            assert!(!matches_any(&removed, kept), "{kept}");
        }
        let ours = patterns(OURS);
        assert!(matches_any(&ours, "README.md"));
        assert!(!matches_any(&ours, "crates/ui/src/app.rs"));
    }

    #[test]
    fn select_sorts_and_filters() {
        let hits = select(
            &["linux/**", "crates/web/src/host.rs"],
            [
                "crates/web/src/lib.rs",
                "linux/a.sh",
                "crates/web/src/host.rs",
                "linux/a.sh",
            ],
        );
        assert_eq!(hits, ["crates/web/src/host.rs", "linux/a.sh"]);
    }
}
