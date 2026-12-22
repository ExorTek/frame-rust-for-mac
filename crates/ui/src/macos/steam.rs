//! Steam Workshop on macOS through DepotDownloader (ADR 0008): QR sign-in with the Steam Mobile
//! App, ownership check of Wallpaper Engine, Workshop item and scene file downloads.
//!
//! DepotDownloader (SteamRE, GPL-2.0) is a separate program. The manager downloads one pinned
//! release on first use and checks its hashes; it is never bundled. The app never sees a password:
//! sign-in is a QR code, and DepotDownloader keeps the refresh token in its own store. Standard
//! input stays an open, empty pipe, so a password prompt waits and is stopped by the manager.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

const RELEASE_URL: &str = "https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-macos-arm64.zip";
/// SHA-256 of `DepotDownloader-macos-arm64.zip` (release `DepotDownloader_3.4.0`).
const ZIP_SHA256: &str = "60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5";
/// SHA-256 of the `DepotDownloader` binary inside that zip.
const BIN_SHA256: &str = "e5588dff802b7395b22b308ee796dd57bacbbbb2decddb12fd94101cb4f40fa5";
const BIN_NAME: &str = "DepotDownloader";
const WE_APP_ID: &str = "431960";
/// Wallpaper Engine's Steam store page.
pub const STORE_URL: &str = "https://store.steampowered.com/app/431960/";
/// File that records where DepotDownloader stored the sign-in token, for sign-out.
const TOKEN_STORE_NOTE: &str = "token-store.txt";

/// `~/Library/Application Support/frame-rust/depotdownloader`.
#[must_use]
pub fn install_dir() -> Option<PathBuf> {
    frame_scene::macos_paths::app_support().map(|a| a.join("frame-rust").join("depotdownloader"))
}

/// The Steam-style library the downloads go to.
#[must_use]
pub fn library_root() -> Option<PathBuf> {
    frame_scene::macos_paths::frame_steam_root()
}

/// `assets/` of the Wallpaper Engine files downloaded into [`library_root`].
#[must_use]
pub fn we_assets_dir() -> Option<PathBuf> {
    library_root().map(|r| frame_scene::WallpaperEnginePaths::from_library_root(&r).assets_dir)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run shasum: {e}"))?;
    if !out.status.success() {
        return Err(format!("cannot hash {}", path.display()));
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| format!("cannot hash {}", path.display()))
}

fn check_hash(path: &Path, expected: &str) -> Result<(), String> {
    let actual = sha256_file(path)?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{} has SHA-256 {actual}, expected {expected}",
            path.display()
        ))
    }
}

/// Returns the DepotDownloader binary, downloading and checking it on first use. Its hash is
/// checked on every call.
pub fn ensure_installed() -> Result<PathBuf, String> {
    let dir = install_dir().ok_or("no home directory")?;
    let bin = dir.join(BIN_NAME);
    if bin.is_file() && check_hash(&bin, BIN_SHA256).is_ok() {
        return Ok(bin);
    }
    install(&dir)?;
    check_hash(&bin, BIN_SHA256)?;
    Ok(bin)
}

fn install(dir: &Path) -> Result<(), String> {
    let parent = dir.parent().ok_or("no install parent")?;
    let staging = parent.join("depotdownloader.partial");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("bin"))
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    let result = (|| {
        let zip = staging.join("DepotDownloader-macos-arm64.zip");
        crate::curl::download(RELEASE_URL, &zip, Duration::from_secs(600))?;
        check_hash(&zip, ZIP_SHA256)?;
        let status = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(&zip)
            .arg(staging.join("bin"))
            .stdin(Stdio::null())
            .status()
            .map_err(|e| format!("cannot run ditto: {e}"))?;
        if !status.success() {
            return Err(format!("unpacking DepotDownloader failed ({status})"));
        }
        check_hash(&staging.join("bin").join(BIN_NAME), BIN_SHA256)?;
        // Keep the sign-in token store path note across updates.
        let note = dir.join(TOKEN_STORE_NOTE);
        if note.is_file() {
            let _ = std::fs::copy(&note, staging.join("bin").join(TOKEN_STORE_NOTE));
        }
        let _ = std::fs::remove_dir_all(dir);
        std::fs::rename(staging.join("bin"), dir)
            .map_err(|e| format!("cannot move DepotDownloader: {e}"))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Accepts a Workshop ID or a `steamcommunity.com` item link and returns the ID.
pub fn parse_workshop_id(input: &str) -> Result<String, String> {
    let input = input.trim();
    let is_id = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    if is_id(input) {
        return valid_u64(input);
    }
    let rest = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))
        .unwrap_or(input);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host_ok = matches!(host, "steamcommunity.com" | "www.steamcommunity.com");
    let page_ok =
        path.starts_with("sharedfiles/filedetails") || path.starts_with("workshop/filedetails");
    if host_ok
        && page_ok
        && let Some((_, query)) = path.split_once('?')
    {
        for pair in query.split(['&', '#']) {
            if let Some(id) = pair.strip_prefix("id=")
                && is_id(id)
            {
                return valid_u64(id);
            }
        }
    }
    Err(format!("`{input}` is not a Steam Workshop ID or item link"))
}

fn valid_u64(id: &str) -> Result<String, String> {
    match id.parse::<u64>() {
        Ok(n) if n > 0 => Ok(n.to_string()),
        _ => Err(format!("`{id}` is not a Steam Workshop ID")),
    }
}

/// Steam account names: letters, digits and `_`, at most 64 characters.
pub fn validate_user(user: &str) -> Result<&str, String> {
    let user = user.trim();
    if !user.is_empty()
        && user.len() <= 64
        && user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        Ok(user)
    } else {
        Err("invalid Steam account name".to_string())
    }
}

fn os_arg(s: &str) -> OsString {
    s.into()
}

/// QR sign-in that also checks ownership: `-manifest-only` writes only manifest text files.
#[must_use]
pub fn login_args(probe_dir: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-qr",
        "-remember-password",
        "-app",
        WE_APP_ID,
        "-os",
        "windows",
        "-manifest-only",
        "-dir",
    ]
    .into_iter()
    .map(os_arg)
    .collect();
    args.push(probe_dir.as_os_str().to_owned());
    args
}

fn user_args(user: &str) -> Result<Vec<OsString>, String> {
    let user = validate_user(user)?;
    Ok(vec![
        "-username".into(),
        user.into(),
        "-remember-password".into(),
        "-app".into(),
        WE_APP_ID.into(),
        "-os".into(),
        "windows".into(),
    ])
}

/// Downloads one item into `<root>/steamapps/workshop/content/431960/<id>`.
pub fn item_args(user: &str, id: &str, root: &Path) -> Result<Vec<OsString>, String> {
    let id = valid_u64(id)?;
    let dir = frame_scene::WallpaperEnginePaths::from_library_root(root)
        .workshop_dir
        .join(&id);
    let mut args = user_args(user)?;
    args.extend(["-pubfile".into(), id.into(), "-dir".into(), dir.into()]);
    Ok(args)
}

/// Downloads only `assets/` of Wallpaper Engine into `<root>/steamapps/common/wallpaper_engine`.
pub fn assets_args(user: &str, root: &Path, filelist: &Path) -> Result<Vec<OsString>, String> {
    let dir = frame_scene::WallpaperEnginePaths::from_library_root(root).install_dir;
    let mut args = user_args(user)?;
    args.extend([
        "-filelist".into(),
        filelist.as_os_str().to_owned(),
        "-dir".into(),
        dir.into(),
    ]);
    Ok(args)
}

/// `-filelist` content that keeps only the scene `assets/` folder.
pub const ASSETS_FILELIST: &str = "regex:^assets/\n";

/// Result of a DepotDownloader run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The run finished.
    Done,
    /// The account does not own Wallpaper Engine.
    NotOwned,
    /// No stored sign-in (or it was revoked): sign in again with a QR code.
    LoginRequired,
    /// Another error, with DepotDownloader's line.
    Failed(String),
}

/// What one output line means.
#[derive(Debug, Clone, PartialEq)]
pub enum LineEvent {
    /// Nothing to act on.
    Other,
    /// A new QR code starts.
    QrStart,
    /// One row of the QR code.
    QrLine(String),
    /// The signed-in account name.
    Account(String),
    /// Download progress in percent.
    Progress(f32),
    /// An error line, kept as the failure message.
    Error(String),
    /// The run must stop with this outcome.
    End(Outcome),
}

/// Reads DepotDownloader output line by line.
#[derive(Debug, Default)]
pub struct OutputParser {
    in_qr: bool,
}

/// QR rows are spaces and `█` (QRCoder's `AsciiQRCode`, two characters per module).
fn is_qr_row(line: &str) -> bool {
    !line.is_empty() && line.chars().all(|c| matches!(c, ' ' | '█'))
}

impl OutputParser {
    /// Classifies a complete line.
    pub fn line(&mut self, line: &str) -> LineEvent {
        if self.in_qr {
            if is_qr_row(line) {
                return LineEvent::QrLine(line.to_string());
            }
            self.in_qr = false;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("Use the Steam Mobile App to sign in with this QR code") {
            self.in_qr = true;
            return LineEvent::QrStart;
        }
        if let Some(rest) = trimmed.strip_prefix("Success! Next time you can login with -username ")
            && let Some(name) = rest.split_whitespace().next()
            && let Ok(name) = validate_user(name)
        {
            return LineEvent::Account(name.to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("Logging '")
            && let Some((name, _)) = rest.split_once("' into Steam3")
            && let Ok(name) = validate_user(name)
        {
            return LineEvent::Account(name.to_string());
        }
        if trimmed.contains("is not available from this account") {
            return LineEvent::End(Outcome::NotOwned);
        }
        if let Some(event) = Self::login_prompt(trimmed) {
            return event;
        }
        if let Some((num, _)) = trimmed.split_once("% ")
            && let Ok(pct) = num.parse::<f32>()
        {
            return LineEvent::Progress(pct.clamp(0.0, 100.0));
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("error")
            || lower.starts_with("unable to")
            || lower.starts_with("failed")
            || lower.contains("aborting")
            || lower.contains("was not completely downloaded")
            || lower.starts_with("download failed")
        {
            return LineEvent::Error(trimmed.to_string());
        }
        LineEvent::Other
    }

    /// Checks text without a line end yet: prompts are printed without one.
    pub fn partial(&self, text: &str) -> LineEvent {
        Self::login_prompt(text.trim()).unwrap_or(LineEvent::Other)
    }

    fn login_prompt(text: &str) -> Option<LineEvent> {
        let lower = text.to_ascii_lowercase();
        (lower.starts_with("enter account password")
            || lower.contains("access token was rejected")
            || lower.contains("please enter your 2 factor")
            || lower.contains("steam guard")
            || lower.contains("invalidpassword")
            || lower.contains("did you forget to specify -remember-password"))
        .then_some(LineEvent::End(Outcome::LoginRequired))
    }
}

/// Cancels a running job from another thread.
#[derive(Debug, Default)]
pub struct CancelHandle {
    cancelled: AtomicBool,
    pgid: AtomicU32,
}

impl CancelHandle {
    /// Stops the running process group, if any.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let pgid = self.pgid.load(Ordering::Acquire);
        if pgid != 0 {
            kill_group(pgid);
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

fn kill_group(pgid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-TERM", "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

enum Chunk {
    Line(String),
    Partial(String),
}

/// How often the output loop wakes without output, and how often the target folder is measured.
const TICK: Duration = Duration::from_millis(250);
const DISK_SAMPLE_EVERY: Duration = Duration::from_millis(750);
/// Disk progress stays below this until DepotDownloader reports the end.
const DISK_PROGRESS_CAP: f32 = 99.0;

/// Measures a running download. DepotDownloader prints a percentage only when a whole file is
/// done, so one large video file would jump from 0 to 100. It creates each file at full length
/// before writing it, so the file lengths under the target folder are the size of the download
/// and the bytes the process has written since then (`ri_logical_writes`, page cache included)
/// are the part already done. Fits items with few files, which are created together.
#[derive(Debug)]
pub struct DiskProgress {
    dir: PathBuf,
    pid: u32,
    last_written: u64,
    /// Bytes written before the first file appeared (manifests, caches).
    base: Option<u64>,
}

/// Sum of the file lengths under `dir`, skipping DepotDownloader's `.DepotDownloader` state
/// folder and symlinks.
#[must_use]
pub fn files_total(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![(dir.to_path_buf(), 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < 16 && entry.file_name() != ".DepotDownloader" {
                    stack.push((entry.path(), depth + 1));
                }
            } else if meta.is_file() {
                total += meta.len();
            }
        }
    }
    total
}

/// `RUSAGE_INFO_V4` of `<libproc.h>`.
const RUSAGE_INFO_V4: i32 = 4;
/// Index of `ri_logical_writes` in `rusage_info_v4` read as `u64` words (the 16-byte UUID is
/// words 0 and 1).
const RI_LOGICAL_WRITES: usize = 29;

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
}

/// Bytes the process has written to files, page cache included.
#[must_use]
pub fn logical_writes(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    // Larger than `rusage_info_v4` (37 words), so later fields never write past it.
    let mut info = [0_u64; 64];
    // SAFETY: `info` is a writable, 8-byte aligned buffer larger than `rusage_info_v4`, the
    // struct written for `RUSAGE_INFO_V4`.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, info.as_mut_ptr()) };
    (rc == 0).then_some(info[RI_LOGICAL_WRITES])
}

/// Percent done, capped below 100 until the run ends; `None` while the size is unknown.
#[must_use]
pub fn write_percent(written: u64, total: u64) -> Option<f32> {
    (total > 0)
        .then(|| ((written as f64 / total as f64 * 100.0) as f32).clamp(0.0, DISK_PROGRESS_CAP))
}

impl DiskProgress {
    /// Watches the process `pid` writing into `dir` (it may not exist yet).
    #[must_use]
    pub fn new(dir: PathBuf, pid: u32) -> Self {
        Self {
            dir,
            pid,
            last_written: 0,
            base: None,
        }
    }

    /// Returns the progress and whether more bytes were written since the last sample.
    fn sample(&mut self) -> (Option<f32>, bool) {
        let Some(written) = logical_writes(self.pid) else {
            return (None, false);
        };
        let grew = written > self.last_written;
        self.last_written = written;
        let total = files_total(&self.dir);
        if total == 0 {
            return (None, grew);
        }
        let base = *self.base.get_or_insert(written);
        (write_percent(written - base, total), grew)
    }
}

/// Runs DepotDownloader with `args`; `on_event` gets QR, account and progress events. Stops when
/// a line decides the outcome, after `idle_timeout` without output or written bytes, or on
/// `cancel`. `watch` is the download folder measured for progress.
pub fn run(
    args: &[OsString],
    idle_timeout: Duration,
    watch: Option<&Path>,
    cancel: &CancelHandle,
    mut on_event: impl FnMut(&LineEvent),
) -> Result<Outcome, String> {
    use std::os::unix::process::CommandExt as _;

    let bin = ensure_installed()?;
    if cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }
    let dir = bin.parent().ok_or("no install dir")?;
    let mut child = Command::new(&bin)
        .args(args)
        .current_dir(dir)
        // An open pipe that is never written: a password prompt waits instead of reading EOF.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start DepotDownloader: {e}"))?;
    cancel.pgid.store(child.id(), Ordering::Release);

    let (tx, rx) = mpsc::channel::<Chunk>();
    let readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|stream| {
        let tx = tx.clone();
        std::thread::spawn(move || read_chunks(stream, &tx))
    })
    .collect();
    drop(tx);

    let mut parser = OutputParser::default();
    let mut outcome = None;
    let mut last_error = None;
    let mut disk = watch.map(|dir| DiskProgress::new(dir.to_path_buf(), child.id()));
    let mut last_activity = Instant::now();
    let mut last_sample = Instant::now();
    loop {
        let event = match rx.recv_timeout(TICK) {
            Ok(Chunk::Line(line)) => {
                tracing::debug!(target: "depotdownloader", "{line}");
                last_activity = Instant::now();
                parser.line(&line)
            }
            Ok(Chunk::Partial(text)) => {
                last_activity = Instant::now();
                parser.partial(&text)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => LineEvent::Other,
        };
        // A large file prints nothing until it is done; written bytes count as activity.
        if let Some(disk) = disk.as_mut()
            && last_sample.elapsed() >= DISK_SAMPLE_EVERY
        {
            last_sample = Instant::now();
            let (pct, grew) = disk.sample();
            if grew {
                last_activity = Instant::now();
            }
            if let Some(pct) = pct {
                on_event(&LineEvent::Progress(pct));
            }
        }
        if last_activity.elapsed() >= idle_timeout {
            outcome = Some(Outcome::Failed("DepotDownloader stopped responding".into()));
            kill_group(child.id());
            break;
        }
        match event {
            LineEvent::End(o) => {
                outcome = Some(o);
                kill_group(child.id());
                break;
            }
            LineEvent::Error(msg) => last_error = Some(msg),
            LineEvent::Other => {}
            other => on_event(&other),
        }
        if cancel.is_cancelled() {
            kill_group(child.id());
            break;
        }
    }
    drop(child.stdin.take());
    let status = child
        .wait()
        .map_err(|e| format!("DepotDownloader wait failed: {e}"))?;
    cancel.pgid.store(0, Ordering::Release);
    for reader in readers {
        let _ = reader.join();
    }
    if cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }
    Ok(outcome.unwrap_or_else(|| {
        if status.success() {
            Outcome::Done
        } else {
            Outcome::Failed(
                last_error.unwrap_or_else(|| format!("DepotDownloader exited ({status})")),
            )
        }
    }))
}

/// Splits output on `\n` and `\r`; text left without a line end after a read is also sent, so
/// prompts are seen.
fn read_chunks(mut stream: impl Read, tx: &mpsc::Sender<Chunk>) {
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    let _ = tx.send(Chunk::Line(String::from_utf8_lossy(&line).into_owned()));
                    line.clear();
                }
            } else if line.len() < 8192 {
                line.push(b);
            }
        }
        if !line.is_empty() {
            let _ = tx.send(Chunk::Partial(String::from_utf8_lossy(&line).into_owned()));
        }
    }
    if !line.is_empty() {
        let _ = tx.send(Chunk::Line(String::from_utf8_lossy(&line).into_owned()));
    }
}

/// `~/Library/Application Support/IsolatedStorage`, where .NET keeps DepotDownloader's token.
fn isolated_storage_root() -> Option<PathBuf> {
    frame_scene::macos_paths::app_support().map(|a| a.join("IsolatedStorage"))
}

/// Finds DepotDownloader's `account.config` written since `since`, for sign-out later.
fn newest_token_store(since: SystemTime) -> Option<PathBuf> {
    let root = isolated_storage_root()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut stack = vec![(root, 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let path = entry.path();
            if meta.is_dir() && depth < 6 && !meta.is_symlink() {
                stack.push((path, depth + 1));
            } else if meta.is_file()
                && entry.file_name() == "account.config"
                && let Ok(modified) = meta.modified()
                && modified >= since
                && best.as_ref().is_none_or(|(t, _)| modified > *t)
            {
                best = Some((modified, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Deletes the recorded token store (only an `account.config` under `IsolatedStorage`).
fn forget_token_store() {
    let Some(note) = install_dir().map(|d| d.join(TOKEN_STORE_NOTE)) else {
        return;
    };
    if let Ok(text) = std::fs::read_to_string(&note) {
        let path = PathBuf::from(text.trim());
        let inside = isolated_storage_root()
            .and_then(|r| std::fs::canonicalize(r).ok())
            .zip(std::fs::canonicalize(&path).ok())
            .is_some_and(|(root, p)| p.starts_with(root));
        if inside && path.file_name().is_some_and(|n| n == "account.config") {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_file(note);
}

/// A job started from the manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// QR sign-in and ownership check.
    SignIn,
    /// Download one Workshop item.
    Workshop(String),
    /// Download the scene `assets/` of Wallpaper Engine.
    WeFiles,
}

impl Job {
    fn key(&self) -> String {
        match self {
            Self::SignIn => "signIn".into(),
            Self::Workshop(id) => format!("workshop:{id}"),
            Self::WeFiles => "weFiles".into(),
        }
    }
}

/// A finished job, the account name it reported, and its result.
pub type FinishedJob = (Job, Option<String>, Result<Outcome, String>);

enum JobEvent {
    Progress(f32),
    QrStart,
    QrLine(String),
    Account(String),
    Finished(Job, Result<Outcome, String>),
}

/// Steam state shown in the manager (`window.__frameReceiveSteam`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamUiState {
    /// Signed-in account name.
    pub user: Option<String>,
    /// Whether the account owns Wallpaper Engine (`None`: not checked in this session).
    pub owned: Option<bool>,
    /// Rows of the QR code while sign-in waits for a scan.
    pub qr: Vec<String>,
    /// The scene files are present.
    pub we_files: bool,
    /// Running job (`signIn`, `workshop:<id>`, `weFiles`).
    pub job: Option<String>,
    /// Progress of the running job in percent.
    pub progress: Option<f32>,
    /// DepotDownloader is being downloaded for a running job (first use).
    pub installing: bool,
    /// Workshop ID of the last item downloaded in this session.
    pub last_item: Option<String>,
    /// Steam store page of Wallpaper Engine.
    pub store_url: &'static str,
}

/// Owns at most one running job.
pub struct Controller {
    tx: mpsc::Sender<JobEvent>,
    rx: mpsc::Receiver<JobEvent>,
    cancel: Arc<CancelHandle>,
    job: Option<Job>,
    account: Option<String>,
    progress: Option<f32>,
    qr: Vec<String>,
    last_item: Option<String>,
    /// Ownership learned in this session.
    pub owned: Option<bool>,
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

impl Controller {
    /// Creates an idle controller.
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            cancel: Arc::default(),
            job: None,
            account: None,
            progress: None,
            qr: Vec::new(),
            last_item: None,
            owned: None,
        }
    }

    /// Current state for the UI.
    #[must_use]
    pub fn state(&self, user: Option<&str>) -> SteamUiState {
        SteamUiState {
            user: user.and_then(|u| validate_user(u).ok()).map(str::to_owned),
            owned: self.owned,
            qr: self.qr.clone(),
            we_files: we_assets_dir().is_some_and(|d| d.is_dir()),
            job: self.job.as_ref().map(Job::key),
            progress: self.progress,
            installing: self.job.is_some()
                && !install_dir().is_some_and(|d| d.join(BIN_NAME).is_file()),
            last_item: self.last_item.clone(),
            store_url: STORE_URL,
        }
    }

    /// Starts the QR sign-in.
    pub fn start_sign_in(&mut self) -> Result<(), String> {
        let probe = std::env::temp_dir().join(format!("frame-rust-steam-{}", std::process::id()));
        let args = login_args(&probe);
        let started = SystemTime::now();
        self.spawn(Job::SignIn, move |cancel, emit| {
            let result = run(&args, Duration::from_secs(900), None, cancel, emit);
            let _ = std::fs::remove_dir_all(&probe);
            if matches!(result, Ok(Outcome::Done | Outcome::NotOwned))
                && let Some(store) = newest_token_store(started)
                && let Some(note) = install_dir().map(|d| d.join(TOKEN_STORE_NOTE))
            {
                let _ = std::fs::write(note, store.to_string_lossy().as_bytes());
            }
            result
        })
    }

    /// Starts downloading the Workshop item named by `input` (ID or link); returns the ID.
    pub fn start_workshop(&mut self, user: &str, input: &str) -> Result<String, String> {
        let id = parse_workshop_id(input)?;
        let root = library_root().ok_or("no home directory")?;
        let args = item_args(user, &id, &root)?;
        let watch = frame_scene::WallpaperEnginePaths::from_library_root(&root)
            .workshop_dir
            .join(&id);
        self.spawn(Job::Workshop(id.clone()), move |cancel, emit| {
            run(&args, Duration::from_secs(300), Some(&watch), cancel, emit)
        })?;
        Ok(id)
    }

    /// Starts downloading the scene files.
    pub fn start_we_files(&mut self, user: &str) -> Result<(), String> {
        let root = library_root().ok_or("no home directory")?;
        let dir = install_dir().ok_or("no home directory")?;
        let filelist = dir
            .parent()
            .ok_or("no install parent")?
            .join("we-assets-filelist.txt");
        std::fs::create_dir_all(dir.parent().ok_or("no install parent")?)
            .map_err(|e| format!("cannot create the app folder: {e}"))?;
        std::fs::write(&filelist, ASSETS_FILELIST)
            .map_err(|e| format!("cannot write {}: {e}", filelist.display()))?;
        let args = assets_args(user, &root, &filelist)?;
        // Thousands of small files: DepotDownloader's own percentage is close enough.
        self.spawn(Job::WeFiles, move |cancel, emit| {
            run(&args, Duration::from_secs(300), None, cancel, emit)
        })
    }

    /// Forgets the sign-in: deletes DepotDownloader's recorded token store.
    pub fn sign_out(&mut self) {
        self.cancel();
        forget_token_store();
        self.owned = None;
    }

    /// Stops the running job.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Whether a job is running.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Drains job events; returns finished jobs and whether the UI state changed.
    pub fn poll(&mut self) -> (Vec<FinishedJob>, bool) {
        let mut finished = Vec::new();
        let mut changed = false;
        while let Ok(ev) = self.rx.try_recv() {
            changed = true;
            match ev {
                // Output and disk samples both report progress; it never goes back.
                JobEvent::Progress(p) => {
                    self.progress = Some(self.progress.map_or(p, |c| c.max(p)));
                }
                JobEvent::QrStart => self.qr.clear(),
                JobEvent::QrLine(line) => {
                    if self.qr.len() < 200 {
                        self.qr.push(line);
                    }
                }
                JobEvent::Account(name) => {
                    self.account = Some(name);
                    self.qr.clear();
                }
                JobEvent::Finished(job, result) => {
                    if let (Job::Workshop(id), Ok(Outcome::Done)) = (&job, &result) {
                        self.last_item = Some(id.clone());
                    }
                    self.job = None;
                    self.progress = None;
                    self.qr.clear();
                    finished.push((job, self.account.take(), result));
                }
            }
        }
        (finished, changed)
    }

    fn spawn(
        &mut self,
        job: Job,
        work: impl FnOnce(&CancelHandle, &mut dyn FnMut(&LineEvent)) -> Result<Outcome, String>
        + Send
        + 'static,
    ) -> Result<(), String> {
        if self.job.is_some() {
            return Err("a Steam download is already running".to_string());
        }
        let cancel = Arc::new(CancelHandle::default());
        self.cancel = Arc::clone(&cancel);
        self.job = Some(job.clone());
        self.account = None;
        self.progress = None;
        self.qr.clear();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let events = tx.clone();
            let mut emit = move |ev: &LineEvent| {
                let msg = match ev {
                    LineEvent::Progress(p) => JobEvent::Progress(*p),
                    LineEvent::QrStart => JobEvent::QrStart,
                    LineEvent::QrLine(l) => JobEvent::QrLine(l.clone()),
                    LineEvent::Account(a) => JobEvent::Account(a.clone()),
                    _ => return,
                };
                let _ = events.send(msg);
            };
            let result = work(&cancel, &mut emit);
            let _ = tx.send(JobEvent::Finished(job, result));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workshop_ids_and_links_are_parsed() {
        assert_eq!(parse_workshop_id(" 3859055179 ").unwrap(), "3859055179");
        assert_eq!(
            parse_workshop_id("https://steamcommunity.com/sharedfiles/filedetails/?id=2407172811")
                .unwrap(),
            "2407172811"
        );
        assert_eq!(
            parse_workshop_id(
                "steamcommunity.com/workshop/filedetails/?searchtext=&id=2447397404#x"
            )
            .unwrap(),
            "2447397404"
        );
        for bad in [
            "",
            "0",
            "12a",
            "99999999999999999999",
            "123456789012345678901",
            "https://evil.example/sharedfiles/filedetails/?id=1",
            "https://steamcommunity.com.evil/sharedfiles/filedetails/?id=1",
            "https://steamcommunity.com/app/431960?id=1",
            "1; rm -rf ~",
            "-qr",
        ] {
            assert!(parse_workshop_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn user_names_are_restricted() {
        assert_eq!(validate_user(" some_user1 ").unwrap(), "some_user1");
        for bad in ["", "a b", "-qr", "user;id", "ü", &"a".repeat(65)] {
            assert!(validate_user(bad).is_err(), "{bad}");
        }
    }

    fn strs(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    #[test]
    fn arguments_are_an_argv_list() {
        let root = Path::new("/Users/x/Library/Application Support/frame-rust/steam");
        assert_eq!(
            strs(&item_args("user_1", "42", root).unwrap()),
            [
                "-username",
                "user_1",
                "-remember-password",
                "-app",
                "431960",
                "-os",
                "windows",
                "-pubfile",
                "42",
                "-dir",
                "/Users/x/Library/Application Support/frame-rust/steam/steamapps/workshop/content/431960/42",
            ]
        );
        assert!(item_args("user -qr", "42", root).is_err());
        assert!(item_args("user", "42 -dir /", root).is_err());

        let args = assets_args("user_1", root, Path::new("/f.txt")).unwrap();
        let args = strs(&args);
        assert_eq!(args[7..9], ["-filelist", "/f.txt"]);
        assert!(args[10].ends_with("steam/steamapps/common/wallpaper_engine"));

        let args = login_args(Path::new("/tmp/p"));
        assert_eq!(strs(&args)[..2], ["-qr", "-remember-password"]);
        assert!(strs(&args).contains(&"-manifest-only"));
        assert_eq!(ASSETS_FILELIST, "regex:^assets/\n");
    }

    #[test]
    fn output_is_classified() {
        let mut p = OutputParser::default();
        assert_eq!(p.line("Logging in with QR code..."), LineEvent::Other);
        assert_eq!(
            p.line("Use the Steam Mobile App to sign in with this QR code:"),
            LineEvent::QrStart
        );
        assert_eq!(
            p.line("  ██████  ██"),
            LineEvent::QrLine("  ██████  ██".into())
        );
        assert_eq!(
            p.line(
                "Success! Next time you can login with -username user_1 -remember-password instead of -qr."
            ),
            LineEvent::Account("user_1".into())
        );
        // Not a QR row once the block ended.
        assert_eq!(p.line("  █"), LineEvent::Other);
        assert_eq!(
            p.line("Logging 'user_2' into Steam3..."),
            LineEvent::Account("user_2".into())
        );
        assert_eq!(
            p.line("App 431960 (Wallpaper Engine) is not available from this account."),
            LineEvent::End(Outcome::NotOwned)
        );
        assert_eq!(
            p.partial("Enter account password for \"user_1\": "),
            LineEvent::End(Outcome::LoginRequired)
        );
        assert_eq!(
            p.line("Access token was rejected (AccessDenied)."),
            LineEvent::End(Outcome::LoginRequired)
        );
        assert_eq!(
            p.line(" 47.85% /x/steamapps/workshop/content/431960/1/preview.gif"),
            LineEvent::Progress(47.85)
        );
        assert_eq!(
            p.line("Encountered 404 for depot manifest 1 2. Aborting."),
            LineEvent::Error("Encountered 404 for depot manifest 1 2. Aborting.".into())
        );
        assert_eq!(p.partial("Connecting to Steam3..."), LineEvent::Other);
        assert_eq!(p.line("Total downloaded: 5 bytes"), LineEvent::Other);
    }

    #[test]
    fn write_progress_follows_the_process() {
        let dir = std::env::temp_dir().join(format!("frame-steam-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files_total(&dir), 0);
        std::fs::create_dir_all(dir.join(".DepotDownloader")).unwrap();
        std::fs::write(dir.join(".DepotDownloader").join("state.bin"), [1u8; 64]).unwrap();
        std::fs::write(dir.join("a.bin"), [0u8; 300]).unwrap();
        assert_eq!(files_total(&dir), 300);
        assert_eq!(write_percent(0, 0), None);
        assert_eq!(write_percent(75, 300), Some(25.0));
        assert_eq!(write_percent(900, 300), Some(DISK_PROGRESS_CAP));

        // This process writes 4 MiB; the counter includes writes still in the page cache.
        let before = logical_writes(std::process::id()).unwrap();
        std::fs::write(dir.join("b.bin"), vec![7u8; 4 << 20]).unwrap();
        let after = logical_writes(std::process::id()).unwrap();
        assert!(after - before >= 4 << 20, "{before} -> {after}");
        assert_eq!(logical_writes(u32::MAX), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinned_hashes_are_sha256_hex() {
        for h in [ZIP_SHA256, BIN_SHA256] {
            assert_eq!(h.len(), 64);
            assert!(
                h.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
        assert!(RELEASE_URL.starts_with("https://github.com/SteamRE/DepotDownloader/"));
    }
}

/// Live check against GitHub and Steam with the signed-in account `FRAME_STEAM_LIVE_USER`:
/// installs DepotDownloader into the app folder and downloads one item into
/// `FRAME_STEAM_LIVE_ROOT`. Run with `cargo test -p frame-ui live_ -- --ignored`.
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore = "network, Steam sign-in"]
    fn live_install_and_download() {
        let user = std::env::var("FRAME_STEAM_LIVE_USER").expect("FRAME_STEAM_LIVE_USER");
        let root =
            PathBuf::from(std::env::var("FRAME_STEAM_LIVE_ROOT").expect("FRAME_STEAM_LIVE_ROOT"));
        ensure_installed().expect("install");
        let args = item_args(&user, "3859055179", &root).unwrap();
        let outcome = run(
            &args,
            Duration::from_secs(300),
            None,
            &CancelHandle::default(),
            |_| {},
        )
        .expect("run");
        assert_eq!(outcome, Outcome::Done);
        assert!(
            root.join("steamapps/workshop/content/431960/3859055179/project.json")
                .is_file()
        );
    }
}
