//! Upstream sync for the macOS-only fork (ADR 0009).
//!
//! `removed-paths.txt` lists the Windows and Linux paths the fork deleted; `ours-paths.txt` lists
//! shared paths where the fork keeps its own version. `sync-upstream` merges an upstream ref
//! without committing, deletes the removed paths again, resets the ours paths, keeps the fork's
//! workspace version (ADR 0010) and prints the conflicts that are left. `check-removed` fails
//! while a removed path is tracked; `check-platform` fails while code is gated on the target
//! operating system, which an upstream merge can bring back.

use std::fs;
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

/// Predicate names that gate code on the target operating system. The fork builds for macOS
/// only, so none of them may appear in a `cfg` (ADR 0009).
const PLATFORM_WORDS: [&str; 5] = [
    "windows",
    "unix",
    "target_os",
    "target_family",
    "target_vendor",
];

/// The `cfg(...)`, `cfg!(...)` and `cfg_attr(...)` predicates in one line of Rust that name a
/// target operating system. Comment lines are skipped.
fn platform_cfgs(line: &str) -> Vec<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("cfg") {
        let after = &rest[at + 3..];
        let open = ["(", "!(", "_attr("]
            .iter()
            .find_map(|prefix| after.strip_prefix(prefix).map(|_| prefix.len()));
        let word_start = at == 0 || !is_ident(rest.as_bytes()[at - 1]);
        let Some(open) = open.filter(|_| word_start) else {
            rest = after;
            continue;
        };
        let body = &after[open..];
        let mut depth = 1;
        let end = body
            .char_indices()
            .find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i)
            })
            .unwrap_or(body.len());
        let predicate = &body[..end];
        if predicate
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| PLATFORM_WORDS.contains(&word))
        {
            hits.push(&rest[at..at + 3 + open + end + usize::from(end < body.len())]);
        }
        rest = &body[end..];
    }
    hits
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whether a `Cargo.toml` line opens a target-specific table (`[target.'cfg(...)'.*]`).
fn is_target_table(line: &str) -> bool {
    line.trim_start().starts_with("[target.")
}

/// `cargo xtask check-platform`: fails while a tracked Rust file gates code on the target
/// operating system or a `Cargo.toml` has a target-specific table.
pub fn check_platform() -> Result<(), ()> {
    let mut hits = Vec::new();
    for path in tracked_files()? {
        let rust = path.ends_with(".rs");
        let manifest = path == "Cargo.toml" || path.ends_with("/Cargo.toml");
        if !rust && !manifest {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            let found = if rust {
                !platform_cfgs(line).is_empty()
            } else {
                is_target_table(line)
            };
            if found {
                hits.push(format!("{path}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    if hits.is_empty() {
        eprintln!("check-platform: no code gated on the target operating system.");
        return Ok(());
    }
    eprintln!("check-platform: the fork builds for macOS only, so these gates must go (ADR 0009):");
    for hit in &hits {
        eprintln!("  {hit}");
    }
    eprintln!(
        "Delete Windows and Linux code, and keep macOS code without its gate. A target table in \
         a Cargo.toml becomes a plain dependency table or goes."
    );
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

    let version = keep_fork_version()?;

    let left = unmerged_files()?;
    eprintln!("\nsync-upstream: merged {target} without committing.");
    eprintln!("  removed again: {} path(s)", removed.len());
    for path in &removed {
        eprintln!("    {path}");
    }
    eprintln!("  kept ours: {}", ours.join(", "));
    eprintln!("  workspace version: {version}");
    if left.is_empty() {
        eprintln!("  conflicts left: none");
    } else {
        eprintln!("  conflicts left ({}):", left.len());
        for path in &left {
            eprintln!("    {path}");
        }
    }
    eprintln!(
        "Next: resolve the rest, drop `mod` lines of removed files, delete the Windows and \
         Linux code the merge brought in (`cargo xtask check-platform` lists it), run \
         `cargo xtask ci`, commit on a `sync/upstream-*` branch and open a PR on the fork."
    );
    Ok(())
}

/// The `version = "..."` value under `[workspace.package]` of a `Cargo.toml`.
fn workspace_version(toml: &str) -> Option<&str> {
    let mut in_section = false;
    for line in toml.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == "[workspace.package]";
        } else if in_section && let Some(value) = version_value(line) {
            return Some(value);
        }
    }
    None
}

/// The quoted value of a `version = "..."` line.
fn version_value(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("version")?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    rest.strip_prefix('"')?.strip_suffix('"')
}

/// `toml` with the `[workspace.package]` version set to `version`, or `None` without that line.
fn set_workspace_version(toml: &str, version: &str) -> Option<String> {
    let mut in_section = false;
    let mut done = false;
    let mut out = String::with_capacity(toml.len());
    for line in toml.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[workspace.package]";
        } else if in_section && !done && version_value(trimmed).is_some() {
            let indent = &line[..line.len() - line.trim_start().len()];
            let eol = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("{indent}version = \"{version}\"{eol}"));
            done = true;
            continue;
        }
        out.push_str(line);
    }
    done.then_some(out)
}

/// Resolves the conflict hunks of a merged `Cargo.toml` to ours when every hunk only changes a
/// `version = "..."` line on both sides. `None` when another conflict is left.
fn resolve_version_conflicts(text: &str) -> Option<String> {
    #[derive(PartialEq)]
    enum Side {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mut side = Side::Outside;
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        match side {
            Side::Outside if line.starts_with("<<<<<<<") => side = Side::Ours,
            Side::Outside => out.push_str(line),
            Side::Ours | Side::Base if line.starts_with("=======") => side = Side::Theirs,
            Side::Ours if line.starts_with("|||||||") => side = Side::Base,
            Side::Ours => ours.push(line),
            Side::Base => {}
            Side::Theirs if line.starts_with(">>>>>>>") => {
                let one_version =
                    |lines: &[&str]| lines.len() == 1 && version_value(lines[0]).is_some();
                if !one_version(&ours) || !one_version(&theirs) {
                    return None;
                }
                out.push_str(ours[0]);
                (ours, theirs) = (Vec::new(), Vec::new());
                side = Side::Outside;
            }
            Side::Theirs => theirs.push(line),
        }
    }
    (side == Side::Outside).then_some(out)
}

/// Keeps the fork's `[workspace.package]` version after the merge (ADR 0010) and refreshes the
/// workspace entries of `Cargo.lock`. Returns a line for the summary.
fn keep_fork_version() -> Result<String, ()> {
    let head = git(&["show", "HEAD:Cargo.toml"])?;
    let Some(fork) = workspace_version(&head).map(str::to_string) else {
        return Ok("no [workspace.package] version in HEAD:Cargo.toml, left as is".into());
    };
    let upstream = git(&["show", "MERGE_HEAD:Cargo.toml"])
        .ok()
        .and_then(|toml| workspace_version(&toml).map(str::to_string))
        .unwrap_or_else(|| "unknown".into());

    let unmerged = unmerged_files()?;
    let mut text = fs::read_to_string("Cargo.toml")
        .map_err(|err| eprintln!("Failed to read Cargo.toml: {err}"))?;
    if unmerged.iter().any(|p| p == "Cargo.toml") {
        match resolve_version_conflicts(&text) {
            Some(resolved) => text = resolved,
            None => {
                return Ok(format!(
                    "upstream {upstream}, fork {fork}; Cargo.toml has other conflicts, \
                     keep `version = \"{fork}\"` by hand"
                ));
            }
        }
    }
    let Some(text) = set_workspace_version(&text, &fork) else {
        return Ok(format!(
            "upstream {upstream}; no version line left in Cargo.toml"
        ));
    };
    fs::write("Cargo.toml", text).map_err(|err| eprintln!("Failed to write Cargo.toml: {err}"))?;
    git(&["add", "--", "Cargo.toml"])?;

    if unmerged.iter().any(|p| p == "Cargo.lock") {
        git(&["checkout", "--theirs", "--", "Cargo.lock"])?;
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    eprintln!("> {cargo} update --workspace --offline");
    let refreshed = Command::new(&cargo)
        .args(["update", "--workspace", "--offline"])
        .status()
        .is_ok_and(|status| status.success());
    if refreshed {
        git(&["add", "--", "Cargo.lock"])?;
        Ok(format!(
            "upstream {upstream}, kept fork {fork}; Cargo.lock refreshed"
        ))
    } else {
        Ok(format!(
            "upstream {upstream}, kept fork {fork}; run `cargo update --workspace` and add Cargo.lock"
        ))
    }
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

    const TOML: &str = "[workspace]\nmembers = [\"a\"]\n\n[workspace.package]\nversion = \"3.2.0\"\nedition = \"2024\"\n\n[dependencies]\nversion_check = { version = \"0.9\" }\n";

    #[test]
    fn workspace_version_reads_only_the_package_section() {
        assert_eq!(workspace_version(TOML), Some("3.2.0"));
        assert_eq!(workspace_version("[package]\nversion = \"1.0.0\"\n"), None);
        assert_eq!(version_value("version   =  \"1.2.3\""), Some("1.2.3"));
        assert_eq!(version_value("version_check = \"1\""), None);
    }

    #[test]
    fn set_workspace_version_rewrites_one_line() {
        let out = set_workspace_version(&TOML.replace("3.2.0", "3.1.1"), "3.2.0").unwrap();
        assert_eq!(out, TOML);
        assert!(set_workspace_version("[workspace]\n", "1.0.0").is_none());
    }

    #[test]
    fn version_only_conflicts_resolve_to_ours() {
        let conflict = TOML.replace(
            "version = \"3.2.0\"\n",
            "<<<<<<< HEAD\nversion = \"3.2.0\"\n||||||| base\nversion = \"3.1.0\"\n=======\nversion = \"3.1.1\"\n>>>>>>> upstream/main\n",
        );
        assert_eq!(resolve_version_conflicts(&conflict).as_deref(), Some(TOML));
        let two_way = TOML.replace(
            "version = \"3.2.0\"\n",
            "<<<<<<< HEAD\nversion = \"3.2.0\"\n=======\nversion = \"3.1.1\"\n>>>>>>> upstream/main\n",
        );
        assert_eq!(resolve_version_conflicts(&two_way).as_deref(), Some(TOML));
    }

    #[test]
    fn other_conflicts_are_left_for_a_person() {
        let deps = "<<<<<<< HEAD\nwgpu = \"31\"\n=======\nwgpu = \"32\"\n>>>>>>> upstream/main\n";
        assert!(resolve_version_conflicts(deps).is_none());
        let wide = "<<<<<<< HEAD\nversion = \"3.2.0\"\nedition = \"2024\"\n=======\nversion = \"3.1.1\"\n>>>>>>> x\n";
        assert!(resolve_version_conflicts(wide).is_none());
        assert!(resolve_version_conflicts("<<<<<<< HEAD\nversion = \"1\"\n").is_none());
    }

    #[test]
    fn platform_cfgs_are_found() {
        let gate = |p: &str| format!("#[{}({p})]", "cfg");
        assert_eq!(
            platform_cfgs(&gate("windows")),
            [&gate("windows")[2..gate("windows").len() - 1]]
        );
        assert_eq!(platform_cfgs(&gate("target_os = \"macos\"")).len(), 1);
        assert_eq!(platform_cfgs(&gate("any(test, unix)")).len(), 1);
        let attr = format!(
            "#![{}_attr(not(debug_assertions), windows_subsystem = \"x\")]",
            "cfg"
        );
        assert_eq!(platform_cfgs(&attr).len(), 0);
        let attr = format!("#[{}_attr(target_os = \"macos\", path = \"a.rs\")]", "cfg");
        assert_eq!(platform_cfgs(&attr).len(), 1);
        let call = format!("let x = {}!(target_family = \"unix\") && y;", "cfg");
        assert_eq!(platform_cfgs(&call).len(), 1);
        let two = format!("{}!(windows) || {}!(test)", "cfg", "cfg");
        assert_eq!(platform_cfgs(&two).len(), 1);
    }

    #[test]
    fn other_cfgs_and_comments_pass() {
        let gate = |p: &str| format!("#[{}({p})]", "cfg");
        assert!(platform_cfgs(&gate("test")).is_empty());
        assert!(platform_cfgs(&gate("target_arch = \"aarch64\"")).is_empty());
        assert!(platform_cfgs(&gate("all(test, debug_assertions)")).is_empty());
        assert!(
            platform_cfgs(&format!(
                "// upstream keeps this behind {}",
                gate("windows")
            ))
            .is_empty()
        );
        assert!(platform_cfgs("let config = load_config(); // windows").is_empty());
        assert!(platform_cfgs("fn my_cfg(windows: u8) {}").is_empty());
        assert!(is_target_table(&format!(
            "[target.'{}'.dependencies]",
            gate("windows")
        )));
        assert!(!is_target_table("[dependencies]"));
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
