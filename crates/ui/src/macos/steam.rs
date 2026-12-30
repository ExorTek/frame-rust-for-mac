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
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_arch = "aarch64")]
const RELEASE_URL: &str = "https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-macos-arm64.zip";
#[cfg(target_arch = "x86_64")]
const RELEASE_URL: &str = "https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-macos-x64.zip";
/// SHA-256 of the release zip (release `DepotDownloader_3.4.0`).
#[cfg(target_arch = "aarch64")]
const ZIP_SHA256: &str = "60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5";
#[cfg(target_arch = "x86_64")]
const ZIP_SHA256: &str = "3214b689564d73e9342a8a4aef693de6ad3d293801b0f300a4466f60ec75befb";
/// SHA-256 of the `DepotDownloader` binary inside that zip.
#[cfg(target_arch = "aarch64")]
const BIN_SHA256: &str = "e5588dff802b7395b22b308ee796dd57bacbbbb2decddb12fd94101cb4f40fa5";
#[cfg(target_arch = "x86_64")]
const BIN_SHA256: &str = "8433ea659f93fffb3c0da3400c2fd71393238db35d7780cf5a449fe8b8b10dba";
const BIN_NAME: &str = "DepotDownloader";
const WE_APP_ID: &str = "431960";
/// Wallpaper Engine's Steam store page.
pub const STORE_URL: &str = "https://store.steampowered.com/app/431960/";

/// The `steamcommunity.com` page of a Workshop item given as
/// `steam://url/CommunityFilePage/<id>`, the link the Workshop menu's "Open in Steam" uses. The
/// Steam client for Mac can show the item but not download it, and may not be installed.
pub(crate) fn workshop_page_url(uri: &str) -> Option<String> {
    let id = uri.strip_prefix("steam://url/CommunityFilePage/")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}"))
}
/// File that records where DepotDownloader stored the sign-in token, for sign-out.
const TOKEN_STORE_NOTE: &str = "token-store.txt";

/// `~/Library/Application Support/frame-rust/depotdownloader`.
#[must_use]
pub fn install_dir() -> Option<PathBuf> {
    frame_scene::macos::paths::app_support().map(|a| a.join("frame-rust").join("depotdownloader"))
}

/// The Steam-style library the downloads go to.
#[must_use]
pub fn library_root() -> Option<PathBuf> {
    frame_scene::macos::paths::frame_steam_root()
}

/// Whether `steamapps` is the `steamapps` folder of [`library_root`]: the DepotDownloader library
/// of the manager is ours, even if Steam markers appear in it.
pub(crate) fn is_own_steamapps(steamapps: &Path) -> bool {
    library_root()
        .and_then(|root| std::fs::canonicalize(root).ok())
        .is_some_and(|root| steamapps.parent() == Some(root.as_path()))
}

/// `assets/` of the Wallpaper Engine files downloaded into [`library_root`].
#[must_use]
pub fn we_assets_dir() -> Option<PathBuf> {
    library_root().map(|r| frame_scene::WallpaperEnginePaths::from_library_root(&r).assets_dir)
}

/// SHA-256 of a file in lowercase hex, read by `shasum` in a stream (not loaded into memory).
pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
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
    ensure_installed_unless(&|| false)
}

/// [`ensure_installed`] whose first-use download stops once `cancelled` returns `true`.
fn ensure_installed_unless(cancelled: &dyn Fn() -> bool) -> Result<PathBuf, String> {
    let dir = install_dir().ok_or("no home directory")?;
    let bin = dir.join(BIN_NAME);
    if bin.is_file() && check_hash(&bin, BIN_SHA256).is_ok() {
        return Ok(bin);
    }
    install(&dir, cancelled)?;
    check_hash(&bin, BIN_SHA256)?;
    Ok(bin)
}

fn install(dir: &Path, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    let parent = dir.parent().ok_or("no install parent")?;
    let staging = parent.join("depotdownloader.partial");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("bin"))
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    let result = (|| {
        let zip = staging.join("DepotDownloader.zip");
        crate::curl::download(RELEASE_URL, &zip, Duration::from_secs(600), cancelled)?;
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
    /// A "was not completely downloaded" line: the run failed even if it exits with 0.
    incomplete: Option<String>,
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
        if lower.contains("was not completely downloaded") {
            self.incomplete = Some(trimmed.to_string());
        }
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

/// Result of a run whose output did not decide it: a zero exit with an incomplete-download line
/// still failed.
fn exit_outcome(
    success: bool,
    incomplete: Option<String>,
    last_error: Option<String>,
    status: &dyn std::fmt::Display,
) -> Outcome {
    match (success, incomplete) {
        (true, None) => Outcome::Done,
        (true, Some(line)) => Outcome::Failed(line),
        (false, _) => Outcome::Failed(
            last_error.unwrap_or_else(|| format!("DepotDownloader exited ({status})")),
        ),
    }
}

/// Cancels a running job from another thread.
#[derive(Debug, Default)]
pub struct CancelHandle {
    cancelled: AtomicBool,
    /// Process group of the running child, 0 when there is none. It is cleared under the lock
    /// before the child is reaped, so a cancel never signals a recycled process group.
    pgid: Mutex<u32>,
}

impl CancelHandle {
    /// Stops the running process group, if any.
    pub fn cancel(&self) {
        let pgid = self.lock_pgid();
        self.cancelled.store(true, Ordering::Release);
        if *pgid != 0 {
            kill_group(*pgid, Signal::Term);
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Records the started child's process group; stops it at once if cancel came first.
    fn attach(&self, pgid: u32) {
        let mut slot = self.lock_pgid();
        *slot = pgid;
        if self.is_cancelled() {
            kill_group(pgid, Signal::Term);
        }
    }

    /// Forgets the process group. Call it before the child can be reaped.
    fn detach(&self) {
        *self.lock_pgid() = 0;
    }

    fn lock_pgid(&self) -> MutexGuard<'_, u32> {
        self.pgid.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

fn kill_group(pgid: u32, signal: Signal) {
    let signal = match signal {
        Signal::Term => "-TERM",
        Signal::Kill => "-KILL",
    };
    let _ = Command::new("/bin/kill")
        .args([signal, "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// How long a process group gets to exit after `TERM` before it gets `KILL`.
const KILL_AFTER: Duration = Duration::from_secs(5);
const WAIT_POLL: Duration = Duration::from_millis(50);

/// Waits for `child`, the leader of its own process group. A cancel while waiting sends `TERM`;
/// `KILL` follows `kill_after` after a `TERM` (`term_sent` or that one), so a process that ignores
/// `TERM` cannot keep the job running. Signals go out only while `try_wait` has not reaped the
/// child, so the group ID is still its own.
fn wait_child(
    child: &mut Child,
    cancel: &CancelHandle,
    mut term_sent: Option<Instant>,
    kill_after: Duration,
) -> std::io::Result<ExitStatus> {
    let pgid = child.id();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        match term_sent {
            None if cancel.is_cancelled() => {
                kill_group(pgid, Signal::Term);
                term_sent = Some(Instant::now());
            }
            Some(at) if at.elapsed() >= kill_after => {
                kill_group(pgid, Signal::Kill);
                return child.wait();
            }
            _ => {}
        }
        std::thread::sleep(WAIT_POLL);
    }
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

    let bin = ensure_installed_unless(&|| cancel.is_cancelled())?;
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
    cancel.attach(child.id());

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
    let mut term_sent = None;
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
            kill_group(child.id(), Signal::Term);
            term_sent = Some(Instant::now());
            break;
        }
        match event {
            LineEvent::End(o) => {
                outcome = Some(o);
                kill_group(child.id(), Signal::Term);
                term_sent = Some(Instant::now());
                break;
            }
            LineEvent::Error(msg) => last_error = Some(msg),
            LineEvent::Other => {}
            other => on_event(&other),
        }
        if cancel.is_cancelled() {
            kill_group(child.id(), Signal::Term);
            term_sent = Some(Instant::now());
            break;
        }
    }
    drop(child.stdin.take());
    // From here only `wait_child` signals the group, and only while the child is unreaped.
    cancel.detach();
    let status = wait_child(&mut child, cancel, term_sent, KILL_AFTER)
        .map_err(|e| format!("DepotDownloader wait failed: {e}"))?;
    for reader in readers {
        let _ = reader.join();
    }
    if cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }
    Ok(outcome.unwrap_or_else(|| {
        exit_outcome(
            status.success(),
            parser.incomplete.take(),
            last_error,
            &status,
        )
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
    frame_scene::macos::paths::app_support().map(|a| a.join("IsolatedStorage"))
}

/// Records where a sign-in run stored its token, whatever the run's result: a cancelled, timed-out
/// or failed sign-in may already have stored one, and sign-out must find it.
fn record_token_store(started: SystemTime) {
    if let Some(root) = isolated_storage_root()
        && let Some(dir) = install_dir()
    {
        record_token_store_in(&root, &dir.join(TOKEN_STORE_NOTE), started);
    }
}

/// Writes the path of the newest `account.config` under `root` since `since` into `note`.
fn record_token_store_in(root: &Path, note: &Path, since: SystemTime) -> bool {
    newest_account_config(root, since)
        .is_some_and(|store| std::fs::write(note, store.to_string_lossy().as_bytes()).is_ok())
}

/// Finds DepotDownloader's `account.config` under `root` written since `since`.
fn newest_account_config(root: &Path, since: SystemTime) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut stack = vec![(root.to_path_buf(), 0u8)];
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
    /// Sign-out came while a job ran: forget the token once it has finished, as DepotDownloader
    /// may rewrite its store while it exits.
    forget_on_finish: bool,
    /// Deletes the recorded token store ([`forget_token_store`]; replaced in tests).
    forget: fn(),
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
            forget_on_finish: false,
            forget: forget_token_store,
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
            // Before `Finished` is sent, so a sign-out waiting for it sees the note.
            record_token_store(started);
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

    /// Forgets the sign-in: deletes DepotDownloader's recorded token store, after the running
    /// job (if any) has stopped.
    pub fn sign_out(&mut self) {
        if self.job.is_some() {
            self.cancel();
            self.forget_on_finish = true;
        } else {
            (self.forget)();
        }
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
                    let mut result = result;
                    if std::mem::take(&mut self.forget_on_finish) {
                        (self.forget)();
                        // Signed out: the account name must not be saved again, and a sign-in
                        // that finished meanwhile counts as cancelled.
                        self.account = None;
                        if job == Job::SignIn {
                            result = Err("cancelled".to_string());
                        }
                    }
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
                // Show the QR code and progress now, not at the loop's next timed wake-up.
                crate::window::wake_main_loop();
            };
            let result = work(&cancel, &mut emit);
            let _ = tx.send(JobEvent::Finished(job, result));
            crate::window::wake_main_loop();
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workshop_item_opens_as_a_web_page() {
        assert_eq!(
            workshop_page_url("steam://url/CommunityFilePage/3493548690").as_deref(),
            Some("https://steamcommunity.com/sharedfiles/filedetails/?id=3493548690")
        );
        assert_eq!(workshop_page_url("steam://url/CommunityFilePage/"), None);
        assert_eq!(workshop_page_url("steam://url/CommunityFilePage/12a"), None);
        assert_eq!(workshop_page_url("steam://run/431960"), None);
        assert_eq!(workshop_page_url("https://example.com/"), None);
    }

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

    #[test]
    fn incomplete_download_with_exit_zero_fails() {
        let mut p = OutputParser::default();
        let line = "Depot 431961 was not completely downloaded. 2 files failed.";
        assert_eq!(p.line(line), LineEvent::Error(line.into()));
        assert_eq!(p.incomplete.as_deref(), Some(line));
        assert_eq!(
            exit_outcome(true, p.incomplete.take(), None, &"exit status: 0"),
            Outcome::Failed(line.into())
        );
        assert_eq!(
            exit_outcome(true, None, None, &"exit status: 0"),
            Outcome::Done
        );
        assert_eq!(
            exit_outcome(false, None, Some("Error: x".into()), &"exit status: 1"),
            Outcome::Failed("Error: x".into())
        );
        assert_eq!(
            exit_outcome(false, None, None, &"exit status: 1"),
            Outcome::Failed("DepotDownloader exited (exit status: 1)".into())
        );
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("frame-steam-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn token_store_is_recorded_when_found() {
        let dir = temp_dir("token");
        let root = dir.join("IsolatedStorage");
        let note = dir.join(TOKEN_STORE_NOTE);
        let store = root.join("a").join("b").join("account.config");
        assert!(!record_token_store_in(&root, &note, SystemTime::UNIX_EPOCH));
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, b"token").unwrap();
        std::fs::write(root.join("a").join("other.config"), b"x").unwrap();
        let later = SystemTime::now() + Duration::from_secs(3600);
        assert!(!record_token_store_in(&root, &note, later));
        assert!(!note.exists());
        assert!(record_token_store_in(&root, &note, SystemTime::UNIX_EPOCH));
        assert_eq!(
            std::fs::read_to_string(&note).unwrap(),
            store.to_string_lossy()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    static FORGOTTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn count_forget() {
        FORGOTTEN.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn sign_out_waits_for_the_running_job() {
        let mut c = Controller::new();
        c.forget = count_forget;
        c.sign_out();
        assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 1);

        let (release_tx, release_rx) = mpsc::channel::<()>();
        c.spawn(Job::SignIn, move |cancel, emit| {
            emit(&LineEvent::Account("user_1".into()));
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            // DepotDownloader may still write its token store here, and the sign-in may
            // complete before the cancel reaches it.
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            Ok(Outcome::Done)
        })
        .unwrap();
        c.sign_out();
        assert!(c.cancel.is_cancelled());
        assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 1, "deleted while running");
        release_tx.send(()).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let finished = loop {
            let (finished, _) = c.poll();
            if !finished.is_empty() {
                break finished;
            }
            assert!(Instant::now() < deadline, "job did not finish");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 2);
        assert_eq!(finished[0].1, None, "account name kept after sign-out");
        assert!(
            matches!(&finished[0].2, Err(e) if e == "cancelled"),
            "a sign-in that ends after sign-out must not report success"
        );
        assert!(!c.busy());
        c.poll();
        assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 2);
    }

    fn spawn_group(script: &str) -> Child {
        use std::os::unix::process::CommandExt as _;
        Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    #[test]
    fn ignored_term_is_followed_by_kill() {
        let mut child = spawn_group("trap '' TERM; sleep 30");
        // Let the shell install the trap before TERM is sent.
        std::thread::sleep(Duration::from_millis(200));
        kill_group(child.id(), Signal::Term);
        let start = Instant::now();
        let status = wait_child(
            &mut child,
            &CancelHandle::default(),
            Some(Instant::now()),
            Duration::from_millis(300),
        )
        .unwrap();
        assert!(!status.success());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn cancel_while_waiting_stops_the_child() {
        let mut child = spawn_group("sleep 30");
        let cancel = CancelHandle::default();
        cancel.cancel();
        let start = Instant::now();
        let status = wait_child(&mut child, &cancel, None, Duration::from_secs(5)).unwrap();
        assert!(!status.success());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn detached_handle_signals_nothing() {
        let mut child = spawn_group("sleep 30");
        let cancel = CancelHandle::default();
        cancel.attach(child.id());
        cancel.detach();
        cancel.cancel();
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            child.try_wait().unwrap().is_none(),
            "detached group was signalled"
        );
        kill_group(child.id(), Signal::Kill);
        let _ = child.wait();

        // A cancel before attach stops the group as soon as it is recorded.
        let mut child = spawn_group("sleep 30");
        let cancel = CancelHandle::default();
        cancel.cancel();
        cancel.attach(child.id());
        let status = wait_child(
            &mut child,
            &CancelHandle::default(),
            None,
            Duration::from_secs(5),
        );
        assert!(!status.unwrap().success());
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
