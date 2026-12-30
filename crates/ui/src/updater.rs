//! Zero-dependency native Windows (`WinHttp`) auto-update checker & `.msi` installer launcher
//! backed by GitHub Releases (`aliumutidiz/frame-rust`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// macOS update checks against the fork's releases (DMG into `~/Downloads`, opened in Finder).
#[path = "macos/updater.rs"]
mod macos;
pub use macos::{check_for_updates, current_mac_version, download_dmg_with_progress};

/// GitHub repository queried for official releases.
pub const GITHUB_REPO_OWNER: &str = "aliumutidiz";
/// GitHub repository name queried for official releases.
pub const GITHUB_REPO_NAME: &str = "frame-rust";
/// Current compiled application version (`Cargo.toml`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Result of checking GitHub Releases for a newer version.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    /// Currently running application version (e.g. `"1.0.0"`).
    pub current_version: String,
    /// Latest release tag reported by GitHub (e.g. `"v1.1.0"`).
    pub latest_version: Option<String>,
    /// True strictly when `latest_version > current_version`.
    pub update_available: bool,
    /// Direct download URL for the preferred `.msi` installer (if attached to the release).
    pub msi_url: Option<String>,
    /// Suggested filename for the `.msi` installer.
    pub msi_name: Option<String>,
    /// Reported `.msi` asset size in bytes (from GitHub Releases metadata), if available.
    pub msi_size_bytes: Option<u64>,
    /// Expected lowercase hex SHA-256 of the `.msi` asset (from GitHub Releases `digest`), if available.
    pub msi_sha256: Option<String>,
    /// Direct download URL for the release's `SHA256SUMS.txt` checksum manifest, if attached.
    pub sha256sums_url: Option<String>,
    /// GitHub Release HTML page URL.
    pub release_url: Option<String>,
    /// Short human-readable summary of release notes.
    pub release_notes: String,
    /// Non-empty when the network check failed.
    pub error: Option<String>,
}

/// Live streaming download/install progress event pushed to the Update Modal UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadProgress {
    /// `"connecting"` | `"downloading"` | `"verifying"` | `"launching"` | `"error"`
    pub stage: String,
    /// Progress percentage (`0..=100`).
    pub percent: u8,
    /// Bytes downloaded so far.
    pub downloaded_bytes: u64,
    /// Total expected bytes (`0` if server omitted `Content-Length`).
    pub total_bytes: u64,
    /// Human-readable status text.
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Parsed SemVer core + pre-release flag (`major.minor.patch[-pre]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemVer {
    /// Major version component.
    pub major: u32,
    /// Minor version component.
    pub minor: u32,
    /// Patch version component.
    pub patch: u32,
    /// True if a `-alpha`/`-beta`/`-rc` suffix was present.
    pub is_prerelease: bool,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch, !self.is_prerelease).cmp(&(
            other.major,
            other.minor,
            other.patch,
            !other.is_prerelease,
        ))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Parses a SemVer string such as `"v1.0.0"`, `"0.2.1-beta"`, or `"1.2.3"`.
#[must_use]
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let (core, is_prerelease) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some(SemVer {
        major,
        minor,
        patch,
        is_prerelease,
    })
}

/// The installer to download: that of `latest`, asked for just before installing, if it has one.
/// Otherwise that of `found`, which may be from hours ago and behind by a release (#254).
#[must_use]
pub fn newest_installer(
    found: Option<UpdateCheckResult>,
    latest: UpdateCheckResult,
) -> Option<UpdateCheckResult> {
    if latest.update_available && latest.msi_url.is_some() {
        Some(latest)
    } else {
        found
    }
}

/// GitHub API path of the release check for `owner/name`: `/releases/latest` (the newest stable
/// release), or the release list when pre-releases are included.
#[must_use]
pub fn releases_api_path(owner: &str, name: &str, include_prereleases: bool) -> String {
    if include_prereleases {
        format!("/repos/{owner}/{name}/releases?per_page=20")
    } else {
        format!("/repos/{owner}/{name}/releases/latest")
    }
}

/// Parses a GitHub `/releases` list payload, picks the newest non-draft release (pre-releases
/// included; the API lists the newest first) and compares it against `current_version`.
#[must_use]
pub fn parse_github_release_list_json(json: &str, current_version: &str) -> UpdateCheckResult {
    match serde_json::from_str::<Vec<GithubRelease>>(json) {
        Ok(list) => match list.into_iter().find(|r| !r.draft) {
            Some(release) => release_check_result(release, current_version),
            None => release_parse_error(current_version, "no published GitHub release".into()),
        },
        Err(err) => release_parse_error(
            current_version,
            format!("failed to parse GitHub release metadata: {err}"),
        ),
    }
}

fn release_parse_error(current_version: &str, error: String) -> UpdateCheckResult {
    UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: None,
        update_available: false,
        msi_url: None,
        msi_name: None,
        msi_size_bytes: None,
        msi_sha256: None,
        sha256sums_url: None,
        release_url: Some(format!(
            "https://github.com/{GITHUB_REPO_OWNER}/{GITHUB_REPO_NAME}/releases"
        )),
        release_notes: String::new(),
        error: Some(error),
    }
}

/// What the update window shows of a release's notes: the summary they open with, or, if they
/// open with a heading, their first lines without headings.
fn summarize_notes(body: &str) -> String {
    const LINES: usize = 12;
    let lines = || body.lines().map(str::trim).filter(|line| !line.is_empty());
    let heading = |line: &str| line.starts_with('#');
    let mut summary: Vec<&str> = lines()
        .take_while(|line| !heading(line))
        .take(LINES)
        .collect();
    if summary.is_empty() {
        summary = lines().filter(|line| !heading(line)).take(LINES).collect();
    }
    summary.join("\n")
}

/// Parses a GitHub Releases API JSON payload and compares it against `current_version`.
#[must_use]
pub fn parse_github_release_json(json: &str, current_version: &str) -> UpdateCheckResult {
    match serde_json::from_str::<GithubRelease>(json) {
        Ok(release) => release_check_result(release, current_version),
        Err(err) => release_parse_error(
            current_version,
            format!("failed to parse GitHub release metadata: {err}"),
        ),
    }
}

fn release_check_result(parsed: GithubRelease, current_version: &str) -> UpdateCheckResult {
    if parsed.draft {
        return UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: None,
            update_available: false,
            msi_url: None,
            msi_name: None,
            msi_size_bytes: None,
            msi_sha256: None,
            sha256sums_url: None,
            release_url: Some(parsed.html_url),
            release_notes: String::new(),
            error: None,
        };
    }

    let current_sv = parse_semver(current_version);
    let latest_sv = parse_semver(&parsed.tag_name).map(|mut sv| {
        if parsed.prerelease {
            sv.is_prerelease = true;
        }
        sv
    });
    let update_available = match (current_sv, latest_sv) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    };

    let msi_asset = parsed
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"));
    let sums_asset = parsed
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"));
    let msi_sha256 = msi_asset
        .and_then(|a| a.digest.as_deref())
        .and_then(parse_github_sha256_digest);

    let summary_notes = summarize_notes(&parsed.body);

    UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: Some(parsed.tag_name),
        update_available,
        msi_url: msi_asset.map(|a| a.browser_download_url.clone()),
        msi_name: msi_asset.map(|a| a.name.clone()),
        msi_size_bytes: msi_asset.and_then(|a| (a.size > 0).then_some(a.size)),
        msi_sha256,
        sha256sums_url: sums_asset.map(|a| a.browser_download_url.clone()),
        release_url: if parsed.html_url.is_empty() {
            Some(format!(
                "https://github.com/{GITHUB_REPO_OWNER}/{GITHUB_REPO_NAME}/releases"
            ))
        } else {
            Some(parsed.html_url)
        },
        release_notes: summary_notes,
        error: None,
    }
}

/// Returns `true` when the currently running `frame-rust.exe` appears to be running from a
/// portable `.zip` extraction rather than the standard per-user MSI install directory
/// (`%LOCALAPPDATA%\Programs\frame-rust\`, or legacy `%LOCALAPPDATA%\frame-rust\`). Portable
/// builds only install verified ZIP assets, never a second copy through `msiexec`.
#[must_use]
pub fn is_portable_install() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_portable_exe(&exe))
}

/// Whether the program at `exe` is outside the directories the installer uses.
pub(crate) fn is_portable_exe(exe: &Path) -> bool {
    is_portable_exe_path(
        exe,
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("ProgramFiles").as_deref(),
    )
}

fn is_portable_exe_path(
    exe: &Path,
    local_appdata: Option<&std::ffi::OsStr>,
    program_files: Option<&std::ffi::OsStr>,
) -> bool {
    let Some(exe_parent) = exe.parent() else {
        return false;
    };
    let exe_norm = exe_parent
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let exe_trimmed = exe_norm.trim_end_matches('\\');

    let mut msi_roots: Vec<PathBuf> = Vec::new();
    if let Some(la) = local_appdata {
        let base = PathBuf::from(la);
        // Current WiX v5 per-user installer directory (`installer/frame-rust.wxs`).
        msi_roots.push(base.join("Programs").join("frame-rust"));
        // Legacy per-user path.
        msi_roots.push(base.join("frame-rust"));
    }
    if let Some(pf) = program_files {
        msi_roots.push(PathBuf::from(pf).join("frame-rust"));
    }
    if msi_roots.is_empty() {
        return false;
    }

    !msi_roots.iter().any(|root| {
        let root_norm = root
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let root_trimmed = root_norm.trim_end_matches('\\');
        exe_trimmed == root_trimmed || exe_trimmed.starts_with(&format!("{root_trimmed}\\"))
    })
}

/// macOS updates through the disk image flow; there is no MSI to run.
pub fn launch_detached_msi_upgrade(
    _msi_path: &Path,
    _wait_pid: u32,
    _relaunch_exe: Option<&Path>,
) -> Result<(), String> {
    Err("MSI upgrades are not used on macOS".to_string())
}

#[cfg(test)]
fn parse_trusted_github_https_url(url: &str) -> Result<(String, String), String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .ok_or_else(|| "update URL must use HTTPS".to_string())?;
    let (host, raw_path) = rest
        .split_once('/')
        .ok_or_else(|| "invalid update URL".to_string())?;
    let path = format!("/{raw_path}");
    let host_lc = host.to_ascii_lowercase();
    let trusted = if host_lc == "github.com" {
        let repo_prefix = format!(
            "/{}/{}/",
            GITHUB_REPO_OWNER.to_ascii_lowercase(),
            GITHUB_REPO_NAME.to_ascii_lowercase()
        );
        path.to_ascii_lowercase().starts_with(&repo_prefix)
    } else {
        host_lc == "objects.githubusercontent.com"
            || host_lc == "release-assets.githubusercontent.com"
    };
    if !trusted {
        return Err(format!("refusing untrusted update URL `{host}`"));
    }
    Ok((host.to_string(), path))
}

fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let hex = raw.trim().to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

fn parse_github_sha256_digest(digest: &str) -> Option<String> {
    let rest = digest
        .trim()
        .strip_prefix("sha256:")
        .or_else(|| digest.trim().strip_prefix("SHA256:"))?;
    normalize_sha256_hex(rest)
}

fn parse_sha256sums_entry(text: &str, filename: &str) -> Option<String> {
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut parts = line.trim_start_matches('\u{feff}').split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let name = name_raw.trim_start_matches('*');
        if name.eq_ignore_ascii_case(filename) {
            return normalize_sha256_hex(hash);
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 returning a lowercase 64-character hex digest.
#[cfg(test)]
#[must_use]
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.as_chunks::<64>().0 {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE_LIST: &str = r#"[
        {"tag_name": "v1.3.0-rc1", "draft": true, "prerelease": true, "assets": []},
        {"tag_name": "v1.2.0-beta", "draft": false, "prerelease": true,
         "html_url": "https://github.com/aliumutidiz/frame-rust/releases/tag/v1.2.0-beta",
         "assets": []},
        {"tag_name": "v1.1.0", "draft": false, "prerelease": false, "assets": []}
    ]"#;

    #[test]
    fn release_path_follows_the_prerelease_setting() {
        assert_eq!(
            releases_api_path("o", "r", false),
            "/repos/o/r/releases/latest"
        );
        assert_eq!(
            releases_api_path("o", "r", true),
            "/repos/o/r/releases?per_page=20"
        );
    }

    #[test]
    fn release_list_picks_the_newest_published_release() {
        let res = parse_github_release_list_json(RELEASE_LIST, "1.1.0");
        assert!(res.error.is_none());
        assert_eq!(res.latest_version.as_deref(), Some("v1.2.0-beta"));
        assert!(res.update_available);
    }

    #[test]
    fn release_list_without_published_releases_is_an_error() {
        let drafts = r#"[{"tag_name": "v9.0.0", "draft": true, "assets": []}]"#;
        let res = parse_github_release_list_json(drafts, "1.0.0");
        assert!(res.error.is_some());
        assert!(!res.update_available);
        assert!(
            parse_github_release_list_json("{}", "1.0.0")
                .error
                .is_some()
        );
    }

    #[test]
    fn semver_ordering_handles_prerelease_and_major_bumps() {
        let beta = parse_semver("v0.2.1-beta").unwrap();
        let stable_same = parse_semver("0.2.1").unwrap();
        let v1 = parse_semver("v1.0.0").unwrap();
        let v1_1 = parse_semver("1.1.0").unwrap();

        assert!(stable_same > beta);
        assert!(v1 > stable_same);
        assert!(v1_1 > v1);
    }

    #[test]
    fn parses_github_release_payload_and_selects_msi_asset() {
        let sample = r###"{
            "tag_name": "v1.1.0",
            "html_url": "https://github.com/aliumutidiz/frame-rust/releases/tag/v1.1.0",
            "body": "## Highlights\n- Faster startup\n- New shaders",
            "prerelease": false,
            "draft": false,
            "assets": [
                {
                    "name": "frame-rust-v1.1.0-win64-portable.zip",
                    "browser_download_url": "https://github.com/aliumutidiz/frame-rust/releases/download/v1.1.0/frame-rust-v1.1.0-win64-portable.zip"
                },
                {
                    "name": "frame-rust-v1.1.0-win64-setup.msi",
                    "browser_download_url": "https://github.com/aliumutidiz/frame-rust/releases/download/v1.1.0/frame-rust-v1.1.0-win64-setup.msi",
                    "size": 6098944
                }
            ]
        }"###;
        let res = parse_github_release_json(sample, "1.0.0");
        assert!(res.update_available);
        assert_eq!(res.latest_version.as_deref(), Some("v1.1.0"));
        assert_eq!(
            res.msi_name.as_deref(),
            Some("frame-rust-v1.1.0-win64-setup.msi")
        );
        assert_eq!(res.msi_size_bytes, Some(6_098_944));
        assert!(res.msi_url.as_deref().unwrap().ends_with(".msi"));

        let up_to_date = parse_github_release_json(sample, "1.1.0");
        assert!(!up_to_date.update_available);
    }

    #[test]
    fn rejects_untrusted_update_hosts() {
        assert!(
            parse_trusted_github_https_url("https://github.com/aliumutidiz/frame-rust/a.msi")
                .is_ok()
        );
        assert!(
            parse_trusted_github_https_url(
                "https://release-assets.githubusercontent.com/github-production-release-asset/foo"
            )
            .is_ok()
        );
        assert!(
            parse_trusted_github_https_url("https://github.com/other-user/other-repo/a.msi")
                .is_err()
        );
        assert!(parse_trusted_github_https_url("https://evil.example.com/a.msi").is_err());
        assert!(parse_trusted_github_https_url("http://github.com/a.msi").is_err());
    }

    #[test]
    fn sha256_matches_nist_vectors_and_parses_checksum_manifests() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let sums = "748d9bcafa482e4f46d5658ac283d6988638a8173b806f2e6b401a5745cdca19  frame-rust-v2.3.3-win64-setup.msi\n";
        assert_eq!(
            parse_sha256sums_entry(sums, "frame-rust-v2.3.3-win64-setup.msi").as_deref(),
            Some("748d9bcafa482e4f46d5658ac283d6988638a8173b806f2e6b401a5745cdca19")
        );
        assert_eq!(
            parse_github_sha256_digest(
                "sha256:748d9bcafa482e4f46d5658ac283d6988638a8173b806f2e6b401a5745cdca19"
            )
            .as_deref(),
            Some("748d9bcafa482e4f46d5658ac283d6988638a8173b806f2e6b401a5745cdca19")
        );
    }

    #[test]
    fn sha256sums_parser_handles_utf8_bom() {
        let sums = "\u{feff}3578cf33ae068b255fb0f2cf144d11b53ab5a0e05f441423cadb13bf64403ddd  frame-rust-v2.5.1-win64-setup.msi\r\n";
        assert_eq!(
            parse_sha256sums_entry(sums, "frame-rust-v2.5.1-win64-setup.msi").as_deref(),
            Some("3578cf33ae068b255fb0f2cf144d11b53ab5a0e05f441423cadb13bf64403ddd")
        );
    }

    #[test]
    fn the_installer_is_the_newest_one_at_the_moment_of_installing() {
        let release = |version: &str| {
            let json = format!(
                r#"{{"tag_name":"v{version}","html_url":"https://github.com/aliumutidiz/frame-rust/releases/tag/v{version}","assets":[{{"name":"a.msi","browser_download_url":"https://github.com/aliumutidiz/frame-rust/releases/download/v{version}/a.msi","size":1}}]}}"#
            );
            parse_github_release_json(&json, "1.0.0")
        };
        let version = |result: Option<UpdateCheckResult>| result.and_then(|r| r.latest_version);
        let found = release("2.0.0");
        let newer = newest_installer(Some(found.clone()), release("3.0.0"));
        assert_eq!(version(newer), release("3.0.0").latest_version);
        // Offline at that moment: what was found earlier still installs.
        let offline = parse_github_release_json("not json", "1.0.0");
        let kept = newest_installer(Some(found.clone()), offline);
        assert_eq!(version(kept), found.latest_version);
    }

    #[test]
    fn the_notes_shown_end_before_the_first_section() {
        let notes = "Thanks all.\n\n- fades\n- playlists\n\n## New\n\n- details";
        assert_eq!(summarize_notes(notes), "Thanks all.\n- fades\n- playlists");
        assert_eq!(
            summarize_notes("## Fixed\n- a\n## Changed\n- b"),
            "- a\n- b"
        );
    }
}
