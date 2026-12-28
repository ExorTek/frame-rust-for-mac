//! macOS update checks against the fork's GitHub releases (`ExorTek/frame-rust-for-mac`).
//!
//! Releases are tagged `v<x.y.z>[-suffix]` (ADR 0010) and carry
//! one universal (arm64 and x86_64) disk image, `frame-rust-macos-universal.dmg`, plus
//! `SHA256SUMS-macos.txt`. The same image is also published as `frame-rust-<tag>-macos-arm64.dmg`,
//! the name that installs up to v3.5.0 look for (ADR 0007). An update is downloaded into
//! `~/Downloads`, checked against the checksum file and opened in Finder, then the app quits so the
//! user can drag the new app into Applications. Nothing is replaced silently.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{
    GithubAsset, GithubRelease, UpdateCheckResult, UpdateDownloadProgress, normalize_sha256_hex,
    parse_github_sha256_digest, parse_sha256sums_entry,
};

/// The fork that publishes macOS releases.
const REPO: &str = "ExorTek/frame-rust-for-mac";
/// The only prefix accepted for downloads.
const DOWNLOAD_PREFIX: &str = "https://github.com/ExorTek/frame-rust-for-mac/releases/download/";
const SUMS_NAME: &str = "SHA256SUMS-macos.txt";
/// The release tag this build was packaged from (`scripts/package-macos.sh`).
const BUILD_TAG: Option<&str> = option_env!("FRAME_MAC_TAG");

const API_LIMIT: u64 = 4 * 1024 * 1024;
const SUMS_LIMIT: u64 = 64 * 1024;
const API_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A release tag: `v<x.y.z>[-suffix]` (ADR 0010). A suffix (`-rc1`, `-beta.2`) marks a
/// prerelease. The old `v<x.y.z>-mac.<N>` tags still parse, with `mac.<N>` as their suffix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseTag {
    core: (u32, u32, u32),
    suffix: Option<String>,
}

impl ReleaseTag {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let rest = raw.trim().strip_prefix('v')?;
        let (core, suffix) = match rest.split_once('-') {
            Some((core, suffix)) => (core, Some(suffix)),
            None => (rest, None),
        };
        let mut parts = core.split('.');
        let mut number = || -> Option<u32> {
            let part = parts.next()?;
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        };
        let core = (number()?, number()?, number()?);
        if parts.next().is_some() {
            return None;
        }
        // Same rule as `scripts/package-macos.sh`: dot-separated alphanumeric parts.
        let suffix_ok = |s: &str| {
            s.split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
        };
        if suffix.is_some_and(|s| !suffix_ok(s)) {
            return None;
        }
        Some(Self {
            core,
            suffix: suffix.map(str::to_owned),
        })
    }

    /// The tag of this build; an unpackaged build counts as `v<version>-dev`.
    pub(crate) fn current() -> Self {
        BUILD_TAG
            .and_then(Self::parse)
            .or_else(|| Self::parse(concat!("v", env!("CARGO_PKG_VERSION"), "-dev")))
            .unwrap_or(Self {
                core: (0, 0, 0),
                suffix: None,
            })
    }
}

impl std::fmt::Display for ReleaseTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (major, minor, patch) = self.core;
        write!(f, "v{major}.{minor}.{patch}")?;
        if let Some(suffix) = &self.suffix {
            write!(f, "-{suffix}")?;
        }
        Ok(())
    }
}

impl Ord for ReleaseTag {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (&self.suffix, &other.suffix) {
                (None, None) => Ordering::Equal,
                // A suffix marks a build before the plain one.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => natural_cmp(a, b),
            })
    }
}

impl PartialOrd for ReleaseTag {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Splits off the leading run of digits or of non-digits: `(is_digits, run, rest)`.
fn leading_run(s: &str) -> (bool, &str, &str) {
    let digit = s.as_bytes().first().is_some_and(u8::is_ascii_digit);
    let end = s
        .bytes()
        .position(|c| c.is_ascii_digit() != digit)
        .unwrap_or(s.len());
    (digit, &s[..end], &s[end..])
}

/// Compares runs of digits by value and everything else by text, so `rc9 < rc10`.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.is_empty(), b.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let (a_digit, a_run, a_rest) = leading_run(a);
        let (b_digit, b_run, b_rest) = leading_run(b);
        let order = if a_digit && b_digit {
            let (a_num, b_num) = (a_run.trim_start_matches('0'), b_run.trim_start_matches('0'));
            a_num.len().cmp(&b_num.len()).then_with(|| a_num.cmp(b_num))
        } else {
            a_run.cmp(b_run)
        };
        if order != Ordering::Equal {
            return order;
        }
        (a, b) = (a_rest, b_rest);
    }
}

/// The universal DMG asset of a release; the same name in every release since v3.6.0, so
/// `releases/latest/download/` links keep working.
const DMG_NAME: &str = "frame-rust-macos-universal.dmg";

/// The heading GitHub's generated release notes start with.
const CHANGES_HEADING: &str = "## What's Changed";

/// The release notes shown in the update dialog: the generated "What's Changed" list when the
/// body has one (the install steps then stay out), otherwise the start of the body.
fn release_notes(body: &str) -> String {
    let changes = body
        .lines()
        .position(|l| l.trim() == CHANGES_HEADING)
        .map_or(0, |i| i + 1);
    body.lines()
        .skip(changes)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(8)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Accepts only release downloads of the fork over HTTPS.
pub(crate) fn is_trusted_download_url(url: &str) -> bool {
    url.strip_prefix(DOWNLOAD_PREFIX).is_some_and(|rest| {
        let mut parts = rest.split('/');
        let (Some(tag), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        let safe = |s: &str| {
            !s.is_empty()
                && !s.starts_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        };
        safe(tag) && safe(file)
    })
}

/// Picks the newest macOS release from a `/releases` list, or reads the single
/// `/releases/latest` object, and compares it with `current`.
pub(crate) fn pick_release(
    json: &str,
    include_prereleases: bool,
    current: &ReleaseTag,
) -> UpdateCheckResult {
    let releases = if include_prereleases {
        serde_json::from_str::<Vec<GithubRelease>>(json)
    } else {
        serde_json::from_str::<GithubRelease>(json).map(|r| vec![r])
    };
    let releases = match releases {
        Ok(list) => list,
        Err(err) => {
            return failed(
                current,
                format!("failed to parse GitHub release metadata: {err}"),
            );
        }
    };
    let newest = releases
        .into_iter()
        .filter(|r| !r.draft && (include_prereleases || !r.prerelease))
        .filter_map(|r| ReleaseTag::parse(&r.tag_name).map(|tag| (tag, r)))
        .max_by(|(a, _), (b, _)| a.cmp(b));
    let Some((tag, release)) = newest else {
        return UpdateCheckResult {
            error: None,
            ..failed(current, String::new())
        };
    };

    let dmg_asset = release
        .assets
        .iter()
        .find(|a| a.name == DMG_NAME && is_trusted_download_url(&a.browser_download_url));
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == SUMS_NAME && is_trusted_download_url(&a.browser_download_url));
    let notes = release_notes(&release.body);
    let url_of = |a: Option<&GithubAsset>| a.map(|a| a.browser_download_url.clone());

    UpdateCheckResult {
        current_version: display_version(current),
        latest_version: Some(tag.to_string()),
        update_available: tag > *current,
        msi_url: url_of(dmg_asset),
        msi_name: dmg_asset.map(|a| a.name.clone()),
        msi_size_bytes: dmg_asset.and_then(|a| (a.size > 0).then_some(a.size)),
        msi_sha256: dmg_asset
            .and_then(|a| a.digest.as_deref())
            .and_then(parse_github_sha256_digest),
        sha256sums_url: url_of(sums_asset),
        release_url: Some(release_page(&release.html_url)),
        release_notes: notes,
        error: None,
    }
}

/// This build's version as the UI shows it, e.g. `3.2.0` or `3.2.0-dev`.
#[must_use]
pub fn current_mac_version() -> String {
    display_version(&ReleaseTag::current())
}

/// The version shown after a `v` in the UI.
fn display_version(tag: &ReleaseTag) -> String {
    tag.to_string().trim_start_matches('v').to_string()
}

fn release_page(html_url: &str) -> String {
    let releases = format!("https://github.com/{REPO}/releases");
    if html_url.starts_with(&format!("{releases}/")) {
        html_url.to_string()
    } else {
        releases
    }
}

fn failed(current: &ReleaseTag, error: String) -> UpdateCheckResult {
    UpdateCheckResult {
        current_version: display_version(current),
        latest_version: None,
        update_available: false,
        msi_url: None,
        msi_name: None,
        msi_size_bytes: None,
        msi_sha256: None,
        sha256sums_url: None,
        release_url: Some(format!("https://github.com/{REPO}/releases")),
        release_notes: String::new(),
        error: Some(error),
    }
}

/// Checks the fork's GitHub releases for a newer macOS build.
#[must_use]
pub fn check_for_updates(include_prereleases: bool) -> UpdateCheckResult {
    let current = ReleaseTag::current();
    let (owner, name) = REPO.split_once('/').unwrap_or((REPO, ""));
    let url = format!(
        "https://api.github.com{}",
        super::releases_api_path(owner, name, include_prereleases)
    );
    match crate::curl::get(&url, API_LIMIT, API_TIMEOUT) {
        Ok(body) => pick_release(
            &String::from_utf8_lossy(&body),
            include_prereleases,
            &current,
        ),
        Err(err) => failed(&current, err),
    }
}

/// The expected SHA-256 of `dmg_name`: `SHA256SUMS-macos.txt` is required; a GitHub asset digest,
/// when present, must agree with it.
pub(crate) fn expected_sha256(
    sums_text: &str,
    dmg_name: &str,
    asset_digest: Option<&str>,
) -> Result<String, String> {
    let from_sums = parse_sha256sums_entry(sums_text, dmg_name)
        .ok_or_else(|| format!("{SUMS_NAME} has no entry for {dmg_name}"))?;
    match asset_digest.and_then(normalize_sha256_hex) {
        Some(digest) if digest != from_sums => {
            Err(format!("the release digest disagrees with {SUMS_NAME}"))
        }
        _ => Ok(from_sums),
    }
}

fn downloads_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .map(|home| home.join("Downloads"))
        .ok_or_else(|| "cannot find the Downloads folder".to_string())
}

struct PartialFile(PathBuf);

impl Drop for PartialFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Download progress up to 95 %; verifying and opening take the rest.
fn download_percent(done: u64, total: u64) -> u8 {
    let pct = done
        .saturating_mul(95)
        .checked_div(total)
        .unwrap_or(0)
        .min(95);
    u8::try_from(pct).unwrap_or(95).max(1)
}

fn progress(
    stage: &str,
    percent: u8,
    done: u64,
    total: u64,
    message: &str,
) -> UpdateDownloadProgress {
    UpdateDownloadProgress {
        stage: stage.to_string(),
        percent,
        downloaded_bytes: done,
        total_bytes: total,
        message: message.to_string(),
    }
}

/// Downloads the DMG into `~/Downloads`, checks it against `SHA256SUMS-macos.txt` and opens it
/// in Finder. Returns the saved path.
pub fn download_dmg_with_progress<F>(
    dmg_url: &str,
    dmg_name: Option<&str>,
    expected_size: Option<u64>,
    asset_sha256: Option<&str>,
    sums_url: Option<&str>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(UpdateDownloadProgress),
{
    let total = expected_size.unwrap_or(0);
    let result = download_dmg(
        dmg_url,
        dmg_name,
        total,
        asset_sha256,
        sums_url,
        &mut on_progress,
    );
    if let Err(err) = &result {
        on_progress(progress("error", 0, 0, total, err));
    }
    result
}

fn download_dmg(
    dmg_url: &str,
    dmg_name: Option<&str>,
    total: u64,
    asset_sha256: Option<&str>,
    sums_url: Option<&str>,
    on_progress: &mut dyn FnMut(UpdateDownloadProgress),
) -> Result<PathBuf, String> {
    on_progress(progress(
        "connecting",
        0,
        0,
        total,
        "Connecting to GitHub Releases…",
    ));
    if !is_trusted_download_url(dmg_url) {
        return Err(format!("refusing untrusted update URL `{dmg_url}`"));
    }
    let name = dmg_name
        .filter(|n| Path::new(n).file_name().and_then(|f| f.to_str()) == Some(*n))
        .filter(|n| *n == DMG_NAME)
        .filter(|n| dmg_url.ends_with(&format!("/{n}")))
        .ok_or_else(|| "the update has no macOS disk image".to_string())?;
    let sums_url = sums_url
        .filter(|u| is_trusted_download_url(u))
        .ok_or_else(|| format!("the release has no {SUMS_NAME}; refusing an unverified update"))?;
    let sums = crate::curl::get(sums_url, SUMS_LIMIT, API_TIMEOUT)?;
    let expected = expected_sha256(&String::from_utf8_lossy(&sums), name, asset_sha256)?;

    let dir = downloads_dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let part = PartialFile(dir.join(format!(".{name}.part")));
    {
        // `curl::download` reports no progress: the size of the partial file stands in for it.
        let ticker = RefCell::new((Instant::now() - Duration::from_secs(1), &mut *on_progress));
        let poll = || {
            let mut ticker = ticker.borrow_mut();
            if ticker.0.elapsed() >= Duration::from_millis(150) {
                ticker.0 = Instant::now();
                let done = fs::metadata(&part.0).map_or(0, |m| m.len());
                (ticker.1)(progress(
                    "downloading",
                    download_percent(done, total),
                    done,
                    total,
                    "Downloading the disk image…",
                ));
            }
            false
        };
        crate::curl::download(dmg_url, &part.0, DOWNLOAD_TIMEOUT, &poll)?;
    }
    let done = fs::metadata(&part.0).map(|m| m.len()).unwrap_or(0);
    on_progress(progress(
        "verifying",
        97,
        done,
        done,
        "Verifying the disk image…",
    ));
    // Hashed in a stream: the disk image is not loaded into memory (REPORT BUG-07).
    let actual = crate::steam::sha256_file(&part.0)?;
    if actual != expected {
        return Err(format!(
            "SHA-256 mismatch (expected {}, got {}); the download was deleted",
            &expected[..12],
            &actual[..12]
        ));
    }
    let dest = dir.join(name);
    fs::rename(&part.0, &dest).map_err(|e| format!("cannot save {}: {e}", dest.display()))?;

    // The path is one argument; `open` mounts the image and shows it in Finder.
    Command::new("/usr/bin/open")
        .arg(&dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot open {}: {e}", dest.display()))?;
    on_progress(progress("launching", 100, done, done, "Opened in Finder"));
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(s: &str) -> ReleaseTag {
        ReleaseTag::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
    }

    #[test]
    fn release_tags_parse() {
        let t = tag("v3.2.0");
        assert_eq!((t.core, t.suffix.as_deref()), ((3, 2, 0), None));
        let t = tag("v3.2.0-rc1");
        assert_eq!(t.suffix.as_deref(), Some("rc1"));
        assert_eq!(tag("v3.2.1-beta.2").to_string(), "v3.2.1-beta.2");
        // Tags from before ADR 0010 keep `mac.<N>` as their suffix.
        let t = tag("v2.5.3-mac.1");
        assert_eq!((t.core, t.suffix.as_deref()), ((2, 5, 3), Some("mac.1")));
        assert_eq!(t.to_string(), "v2.5.3-mac.1");
        for bad in [
            "3.2.0",
            "v3.2",
            "v3.2.0.1",
            "v3.2.0-",
            "v3.2.0-rc.",
            "v3.2.0-rc-1",
            "v3.2.0-.x",
            "v3.2.0-a..b",
            "v3.2.0-rc/1",
            "v+3.2.0",
            "v3.x.0",
            "vnightly",
        ] {
            assert!(ReleaseTag::parse(bad).is_none(), "{bad} should not parse");
        }
    }

    #[test]
    fn release_tags_compare_version_then_suffix() {
        assert!(tag("v3.2.1") > tag("v3.2.0"));
        assert!(tag("v3.3.0") > tag("v3.2.0"));
        assert!(tag("v3.2.0") > tag("v3.2.0-rc1"));
        assert!(tag("v3.2.0-rc10") > tag("v3.2.0-rc9"));
        assert!(tag("v3.2.0-rc1") > tag("v2.5.3-mac.1"));
        assert!(tag("v3.2.0") > tag("v2.5.3-mac.1"));
        assert!(tag("v3.0.0") > tag("v2.10.10"));
        assert_eq!(tag("v3.2.0").cmp(&tag("v3.2.0")), Ordering::Equal);
    }

    #[test]
    fn an_unpackaged_build_is_dev() {
        if BUILD_TAG.is_none() {
            let current = ReleaseTag::current();
            assert_eq!(current.suffix.as_deref(), Some("dev"));
            assert!(tag(concat!("v", env!("CARGO_PKG_VERSION"))) > current);
        }
    }

    #[test]
    fn only_fork_release_downloads_are_trusted() {
        let ok = "https://github.com/ExorTek/frame-rust-for-mac/releases/download/v3.2.0/frame-rust-v3.2.0-macos-arm64.dmg";
        assert!(is_trusted_download_url(ok));
        for bad in [
            "http://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/a.dmg",
            "https://github.com/aliumutidiz/frame-rust/releases/download/v1/a.dmg",
            "https://github.com/ExorTek/frame-rust-for-mac-evil/releases/download/v1/a.dmg",
            "https://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/../x/a.dmg",
            "https://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/a.dmg?x=1",
            "https://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/a b.dmg",
            "https://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/",
            "https://github.com.evil.io/ExorTek/frame-rust-for-mac/releases/download/v1/a.dmg",
            "https://evil.io/https://github.com/ExorTek/frame-rust-for-mac/releases/download/v1/a.dmg",
        ] {
            assert!(!is_trusted_download_url(bad), "{bad} should be refused");
        }
    }

    const DL: &str = "https://github.com/ExorTek/frame-rust-for-mac/releases/download";

    fn release(tag: &str, prerelease: bool, draft: bool) -> String {
        format!(
            r#"{{"tag_name": "{tag}", "prerelease": {prerelease}, "draft": {draft},
                "html_url": "https://github.com/ExorTek/frame-rust-for-mac/releases/tag/{tag}",
                "body": "notes",
                "assets": [
                    {{"name": "{DMG_NAME}",
                      "browser_download_url": "{DL}/{tag}/{DMG_NAME}",
                      "size": 1000, "digest": "sha256:{hash}"}},
                    {{"name": "SHA256SUMS-macos.txt",
                      "browser_download_url": "{DL}/{tag}/SHA256SUMS-macos.txt"}}
                ]}}"#,
            hash = "ab".repeat(32)
        )
    }

    #[test]
    fn stable_channel_reads_the_latest_release() {
        let current = tag("v3.2.0-dev");
        let res = pick_release(&release("v3.2.0", false, false), false, &current);
        assert!(res.error.is_none());
        assert!(res.update_available);
        assert_eq!(res.current_version, "3.2.0-dev");
        assert_eq!(res.latest_version.as_deref(), Some("v3.2.0"));
        assert_eq!(res.msi_name.as_deref(), Some(DMG_NAME));
        assert_eq!(res.msi_sha256.as_deref(), Some("ab".repeat(32).as_str()));
        assert!(
            res.sha256sums_url
                .unwrap()
                .ends_with("/SHA256SUMS-macos.txt")
        );

        let same = pick_release(&release("v3.2.0", false, false), false, &tag("v3.2.0"));
        assert!(!same.update_available);
    }

    #[test]
    fn prerelease_channel_picks_the_newest_published_release() {
        let list = format!(
            "[{}, {}, {}, {}]",
            release("v3.2.0", false, false),
            release("v3.2.1-rc1", true, false),
            release("v3.3.0", false, true),
            r#"{"tag_name": "nightly", "assets": []}"#
        );
        let current = tag("v3.2.0");
        let res = pick_release(&list, true, &current);
        assert_eq!(res.latest_version.as_deref(), Some("v3.2.1-rc1"));
        assert!(res.update_available);
        assert!(pick_release("{}", true, &current).error.is_some());
    }

    #[test]
    fn assets_outside_the_fork_are_ignored() {
        let json = release("v3.2.0", false, false).replace(
            "ExorTek/frame-rust-for-mac/releases/download",
            "evil/x/releases/download",
        );
        let res = pick_release(&json, false, &tag("v3.2.0-dev"));
        assert!(res.update_available);
        assert!(res.msi_url.is_none());
        assert!(res.sha256sums_url.is_none());
    }

    #[test]
    fn a_legacy_mac_release_is_older_than_a_fork_release() {
        let list = format!(
            "[{}, {}]",
            release("v2.5.3-mac.1", false, false),
            release("v3.2.0", false, false)
        );
        let res = pick_release(&list, true, &tag("v2.5.3-mac.1"));
        assert_eq!(res.latest_version.as_deref(), Some("v3.2.0"));
        assert!(res.update_available);
        let res = pick_release(
            &release("v2.5.3-mac.1", false, false),
            false,
            &tag("v3.2.0"),
        );
        assert!(!res.update_available);
    }

    #[test]
    fn checksums_are_required_and_must_agree() {
        let hash = "cd".repeat(32);
        let name = DMG_NAME;
        let sums = format!("{hash}  {name}\n");
        assert_eq!(expected_sha256(&sums, name, None).unwrap(), hash);
        assert_eq!(
            expected_sha256(&sums, name, Some(&hash.to_uppercase())).unwrap(),
            hash
        );
        assert!(expected_sha256(&sums, name, Some(&"ef".repeat(32))).is_err());
        assert!(expected_sha256(&sums, "frame-rust-v9-macos-arm64.dmg", None).is_err());
        assert!(expected_sha256("", name, Some(&hash)).is_err());
    }

    #[test]
    fn notes_start_at_whats_changed() {
        let body = "## Install\n\n1. Download\n2. Open\n\n## What's Changed\n* feat: a by @x in #1\n\n**Full Changelog**: v1...v2";
        assert_eq!(
            release_notes(body),
            "* feat: a by @x in #1\n**Full Changelog**: v1...v2"
        );
        assert_eq!(release_notes("a\n\nb"), "a\nb");
        let long = (0..20)
            .map(|i| format!("* {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(release_notes(&long).lines().count(), 8);
    }

    #[test]
    #[ignore = "live network test hitting the fork's GitHub releases"]
    fn live_check_finds_a_fork_release() {
        for include_prereleases in [false, true] {
            let res = check_for_updates(include_prereleases);
            assert!(res.error.is_none(), "{:?}", res.error);
            let latest = res.latest_version.expect("a mac release");
            assert!(ReleaseTag::parse(&latest).is_some());
            assert!(res.msi_url.as_deref().is_some_and(is_trusted_download_url));
            let sums_url = res.sha256sums_url.expect("a checksum file");
            assert!(is_trusted_download_url(&sums_url));
            let sums = crate::curl::get(&sums_url, SUMS_LIMIT, API_TIMEOUT).expect("sums download");
            let name = res.msi_name.expect("a disk image");
            let hash = expected_sha256(
                &String::from_utf8_lossy(&sums),
                &name,
                res.msi_sha256.as_deref(),
            );
            assert!(hash.is_ok(), "{hash:?}");
        }
    }

    #[test]
    fn download_percent_stays_below_the_verify_step() {
        assert_eq!(download_percent(0, 0), 1);
        assert_eq!(download_percent(50, 100), 47);
        assert_eq!(download_percent(200, 100), 95);
    }

    #[test]
    fn a_tampered_download_fails_the_hash_check() {
        use crate::updater::sha256_hex;
        let file = std::env::temp_dir().join(format!("frame-dmg-hash-{}", std::process::id()));
        let expected = sha256_hex(b"disk image");
        fs::write(&file, b"disk image").expect("write");
        assert_eq!(
            crate::steam::sha256_file(&file).as_deref(),
            Ok(expected.as_str())
        );
        fs::write(&file, b"disk imagf").expect("write");
        assert_ne!(
            crate::steam::sha256_file(&file).as_deref(),
            Ok(expected.as_str())
        );
        let _ = fs::remove_file(file);
    }
}
