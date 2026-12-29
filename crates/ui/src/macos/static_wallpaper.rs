//! Sets the macOS desktop picture to a still of the live wallpaper, and gives the user's own
//! picture back when the setting is turned off, on Quit and on the next start after a crash.
//!
//! - The still depends on the wallpaper type ([`still_plan`]): an image is copied (GIF and WebP
//!   frame 0 become PNG), a video gives one frame through `frame-tools video-thumb`, a scene is
//!   rendered off screen through `frame-tools render-scene`. Web, Live2D and other types keep the
//!   current picture.
//! - Stills are made on a background thread. `NSScreen` and `NSWorkspace` desktop pictures are used
//!   on the main thread only: [`StaticWallpaperSyncer::poll`] applies finished stills there.
//! - The original picture of each display is saved to `static_wallpaper_backup.json` beside
//!   `settings.json` before the first still replaces it.
//! - `setDesktopImageURL` changes the picture of the active Space of each display only.
//! - The lock screen is not synced on macOS: `sync_windows_lockscreen` stays hidden.
//! - While desktop widgets are on, every still is also copied to `widget-scenery/<display>.<ext>`
//!   for their glass (`frame_widgets::macos::scenery`), with the setting on or off. A wallpaper
//!   without a still (web, Live2D) gives its project's preview picture there instead.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use frame_scene::{
    AppSettings, VIDEO_EXTENSIONS, WallpaperProject, WallpaperType, is_music_wallpaper_dir,
};
use objc2::MainThreadMarker;
use serde::{Deserialize, Serialize};

const SCENE_CAPTURE_TIMEOUT: Duration = Duration::from_secs(25);
const VIDEO_CAPTURE_TIMEOUT: Duration = Duration::from_secs(12);
const BACKUP_FILE: &str = "static_wallpaper_backup.json";
const STILL_DIR: &str = "static-sync";
const STILL_PREFIX: &str = "still_";
/// `NSImageScaleProportionallyUpOrDown`: fills the display, keeping the aspect ratio.
const SCALE_FILL: isize = 3;

/// The picture a display showed before the first still replaced it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OriginalPicture {
    /// File of the picture.
    pub path: PathBuf,
    /// `NSImageScaling` value, if the display had one.
    pub scaling: Option<isize>,
    /// Whether the picture could be clipped to fill the display.
    pub allow_clipping: Option<bool>,
}

/// Saved original desktop pictures, keyed by display ID (`NSScreenNumber`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StaticWallpaperBackup {
    /// Original picture per display that still has to be given back.
    pub displays: BTreeMap<String, OriginalPicture>,
    /// `true` once the macOS default (off) was applied to existing settings.
    pub defaults_migrated: bool,
}

impl StaticWallpaperBackup {
    /// Loads the backup, or an empty one if the file is absent or unreadable.
    #[must_use]
    pub fn load_or_default(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Writes the backup through a temporary file and a rename.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("could not create `{}`: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("could not serialize the desktop picture backup: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("could not write `{}`: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| format!("could not save `{}`: {e}", path.display()))
    }

    /// Saves `original` for `display` unless one is already saved or it is one of our own stills
    /// in `still_dir`. Returns `true` if the backup changed.
    pub fn record_original(
        &mut self,
        display: &str,
        original: OriginalPicture,
        still_dir: &Path,
    ) -> bool {
        if self.displays.contains_key(display) || original.path.starts_with(still_dir) {
            return false;
        }
        self.displays.insert(display.to_string(), original);
        true
    }

    /// Calls `restore` for every saved display and forgets the ones it reports done. Entries
    /// of displays that are not connected stay for a later restore. Returns `true` if any entry
    /// was removed.
    pub fn restore_with(
        &mut self,
        mut restore: impl FnMut(&str, &OriginalPicture) -> bool,
    ) -> bool {
        let before = self.displays.len();
        self.displays
            .retain(|display, original| !restore(display, original));
        self.displays.len() != before
    }
}

/// How the still of one wallpaper is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StillPlan {
    /// The image is used as is.
    Copy(PathBuf),
    /// Frame 0 of a GIF or WebP becomes a PNG.
    Transcode(PathBuf),
    /// One frame of the video through `frame-tools video-thumb`.
    VideoThumb(PathBuf),
    /// Off-screen render through `frame-tools render-scene`.
    RenderScene {
        path: PathBuf,
        preset_dir: Option<PathBuf>,
    },
    /// No still: the desktop picture stays as it is.
    Skip,
}

fn lower_ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn image_plan(path: &Path) -> Option<StillPlan> {
    match lower_ext(path).as_str() {
        "png" | "jpg" | "jpeg" | "heic" | "bmp" | "tif" | "tiff" => {
            Some(StillPlan::Copy(path.to_path_buf()))
        }
        "gif" | "webp" => Some(StillPlan::Transcode(path.to_path_buf())),
        _ => None,
    }
}

fn classify(path: &Path) -> WallpaperType {
    if path.is_dir() {
        if is_music_wallpaper_dir(path) {
            return WallpaperType::Music;
        }
        return WallpaperProject::load_or_infer_from_dir(path).map_or_else(
            || WallpaperType::Other(String::new()),
            |p| p.wallpaper_type(),
        );
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if name.ends_with(".model3.json") {
        return WallpaperType::Live2D;
    }
    let ext = lower_ext(path);
    match ext.as_str() {
        "pkg" => WallpaperType::Scene,
        "html" | "htm" => WallpaperType::Web,
        e if VIDEO_EXTENSIONS.contains(&e) => WallpaperType::Video,
        _ => WallpaperType::Other(ext),
    }
}

/// The media file of a video or image wallpaper: the file itself or the `file` of its project.
fn media_file(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let project = WallpaperProject::load_or_infer_from_dir(path)?;
    let file = path.join(project.file.trim());
    file.is_file().then_some(file)
}

/// The wallpaper a preset points to: a path, or a sibling Workshop folder named by its ID.
fn preset_target(preset_dir: &Path) -> Option<PathBuf> {
    let project = WallpaperProject::load_from_dir(preset_dir).ok()?;
    let hint = project.preset_target()?.trim().to_string();
    let direct = PathBuf::from(&hint);
    if direct.is_absolute() && direct.exists() {
        return Some(if direct.is_file() {
            direct.parent().map_or(direct.clone(), Path::to_path_buf)
        } else {
            direct
        });
    }
    let id = Path::new(&hint)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or(&hint)
        .to_string();
    let sibling = preset_dir.parent()?.join(id);
    (sibling.is_dir() && sibling != preset_dir).then_some(sibling)
}

/// Chooses how the still of `path` is made, by wallpaper type.
pub(crate) fn still_plan(path: &Path) -> StillPlan {
    if !path.exists() {
        return StillPlan::Skip;
    }
    match classify(path) {
        WallpaperType::Preset => {
            let Some(target) = preset_target(path) else {
                return StillPlan::Skip;
            };
            if classify(&target) == WallpaperType::Preset {
                return StillPlan::Skip;
            }
            match still_plan(&target) {
                StillPlan::RenderScene { path: scene, .. } => StillPlan::RenderScene {
                    path: scene,
                    preset_dir: Some(path.to_path_buf()),
                },
                other => other,
            }
        }
        ty @ (WallpaperType::Video | WallpaperType::Other(_)) => {
            let Some(file) = media_file(path) else {
                return StillPlan::Skip;
            };
            if let Some(plan) = image_plan(&file) {
                return plan;
            }
            if ty == WallpaperType::Video && VIDEO_EXTENSIONS.contains(&lower_ext(&file).as_str()) {
                return StillPlan::VideoThumb(file);
            }
            StillPlan::Skip
        }
        WallpaperType::Scene => StillPlan::RenderScene {
            path: path.to_path_buf(),
            preset_dir: None,
        },
        _ => StillPlan::Skip,
    }
}

/// `frame-rust/` in Application Support, beside `settings.json`.
fn data_dir() -> PathBuf {
    AppSettings::default_path()
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn backup_path_in(dir: &Path) -> PathBuf {
    dir.join(BACKUP_FILE)
}

/// Turns the setting off once for settings saved before macOS had it (it defaulted to on).
/// Returns `true` if `settings` changed and must be saved.
pub fn migrate_settings_once(settings: &mut AppSettings) -> bool {
    migrate_settings_in(&backup_path_in(&data_dir()), settings)
}

fn migrate_settings_in(backup_path: &Path, settings: &mut AppSettings) -> bool {
    let mut backup = StaticWallpaperBackup::load_or_default(backup_path);
    if backup.defaults_migrated {
        return false;
    }
    backup.defaults_migrated = true;
    if let Err(err) = backup.save(backup_path) {
        tracing::warn!("could not record the desktop picture migration: {err}");
        return false;
    }
    let changed = settings.sync_windows_wallpaper;
    settings.sync_windows_wallpaper = false;
    changed
}

/// Whether a desktop widget is on, which wants stills for its glass.
fn widgets_on(dir: &Path) -> bool {
    let paths = frame_widgets::config::Paths::in_data_folder(dir);
    let config: frame_widgets::config::Config = frame_widgets::config::load(&paths.config);
    config.instances.iter().any(|i| i.enabled)
}

/// The preview picture of the wallpaper project at `path` (its folder, or the folder of its file).
fn preview_picture(path: &Path) -> Option<PathBuf> {
    let dir = if path.is_dir() { path } else { path.parent()? };
    [
        "preview.jpg",
        "preview.png",
        "preview.gif",
        "preview.jpeg",
        "preview.webp",
    ]
    .iter()
    .map(|name| dir.join(name))
    .find(|p| p.is_file())
}

/// Copies `still` to `<dir>/<display>.<ext>` through a temporary file, so the widgets never read
/// half of it, and removes the display's still of another ending.
fn give_widget_still(dir: &Path, display: &str, still: &Path, ext: &str) -> std::io::Result<()> {
    let name = display_slug(display);
    let part = dir.join(format!(".{name}.part"));
    fs::copy(still, &part)?;
    fs::rename(&part, dir.join(format!("{name}.{ext}")))?;
    for entry in fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let same = path.file_stem().and_then(|s| s.to_str()) == Some(name.as_str());
        if same && lower_ext(&path) != ext {
            let _ = fs::remove_file(&path);
        }
    }
    Ok(())
}

fn display_slug(key: &str) -> String {
    key.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Deletes our stills in `dir` except `keep`.
fn remove_stills(dir: &Path, keep: &[PathBuf]) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(STILL_PREFIX));
        if ours && !keep.contains(&path) {
            let _ = fs::remove_file(&path);
        }
    }
}

struct CaptureJob {
    generation: u64,
    key: String,
    plan: StillPlan,
    /// The project's preview picture, for the widgets when the plan gives no still.
    preview: Option<PathBuf>,
    /// Whether the still becomes the desktop picture, or is for the widgets only.
    desktop: bool,
    size: (u32, u32),
    worker_exe: PathBuf,
    we_assets: Option<PathBuf>,
    high_perf: bool,
}

struct CaptureDone {
    generation: u64,
    key: String,
    still: PathBuf,
    desktop: bool,
}

/// Which stills are still wanted: the newest generation per display key, and a floor below
/// which everything is stale (raised by a restore).
#[derive(Default)]
struct Generations {
    latest: BTreeMap<String, u64>,
    floor: u64,
}

impl Generations {
    fn is_current(&self, key: &str, generation: u64) -> bool {
        generation >= self.floor && self.latest.get(key).is_none_or(|g| *g == generation)
    }
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<(), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start the still helper: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("the still helper exited with {status}")),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the still helper timed out".to_string());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("could not wait for the still helper: {e}"));
            }
        }
    }
}

/// Makes the still of one job in `dir`. `Ok(None)` when the plan has no still.
fn capture(job: &CaptureJob, dir: &Path) -> Result<Option<PathBuf>, String> {
    fs::create_dir_all(dir).map_err(|e| format!("could not create `{}`: {e}", dir.display()))?;
    let stem = format!(
        "{STILL_PREFIX}{}_{}",
        display_slug(&job.key),
        job.generation
    );
    let out = |ext: &str| dir.join(format!("{stem}.{ext}"));
    let produced = |path: PathBuf, result: Result<(), String>| {
        if result.is_ok() && path.is_file() {
            Ok(Some(path))
        } else {
            let _ = fs::remove_file(&path);
            result.and(Err("the still helper wrote no file".to_string()))
        }
    };
    match &job.plan {
        StillPlan::Skip => match &job.preview {
            Some(src) => {
                let dest = out("png");
                image::open(src)
                    .and_then(|img| img.save(&dest))
                    .map_err(|e| format!("could not convert `{}`: {e}", src.display()))?;
                Ok(Some(dest))
            }
            None => Ok(None),
        },
        StillPlan::Copy(src) => {
            let dest = out(&lower_ext(src));
            fs::copy(src, &dest).map_err(|e| format!("could not copy `{}`: {e}", src.display()))?;
            Ok(Some(dest))
        }
        StillPlan::Transcode(src) => {
            let dest = out("png");
            image::open(src)
                .and_then(|img| img.save(&dest))
                .map_err(|e| format!("could not convert `{}`: {e}", src.display()))?;
            Ok(Some(dest))
        }
        StillPlan::VideoThumb(video) => {
            let dest = out("jpg");
            let mut cmd = Command::new(&job.worker_exe);
            cmd.arg("video-thumb")
                .arg(video)
                .arg(&dest)
                .arg("--max-width")
                .arg("0");
            produced(dest, run_with_timeout(cmd, VIDEO_CAPTURE_TIMEOUT))
        }
        StillPlan::RenderScene { path, preset_dir } => {
            let dest = out("png");
            let mut cmd = Command::new(&job.worker_exe);
            cmd.arg("render-scene")
                .arg(path)
                .arg("--out")
                .arg(&dest)
                .arg("--size")
                .arg(format!("{}x{}", job.size.0, job.size.1))
                .arg("--time")
                .arg("1.0")
                .arg("--skip-text")
                .arg("--use-saved-props");
            if let Some(assets) = &job.we_assets {
                cmd.arg("--we-assets").arg(assets);
            }
            if let Some(dir) = preset_dir {
                cmd.arg("--preset-dir").arg(dir);
            }
            if job.high_perf {
                cmd.arg("--high-perf");
            }
            produced(dest, run_with_timeout(cmd, SCENE_CAPTURE_TIMEOUT))
        }
    }
}

fn worker_loop(
    jobs: &mpsc::Receiver<CaptureJob>,
    done: &mpsc::Sender<CaptureDone>,
    generations: &Mutex<Generations>,
    dir: &Path,
) {
    let current = |key: &str, generation: u64| {
        generations
            .lock()
            .map(|g| g.is_current(key, generation))
            .unwrap_or(true)
    };
    while let Ok(job) = jobs.recv() {
        if !current(&job.key, job.generation) {
            continue;
        }
        match capture(&job, dir) {
            Ok(Some(still)) => {
                let _ = done.send(CaptureDone {
                    generation: job.generation,
                    key: job.key,
                    still,
                    // A preview picture is no still of the wallpaper: the desktop keeps its own.
                    desktop: job.desktop && !matches!(job.plan, StillPlan::Skip),
                });
            }
            Ok(None) => {}
            Err(err) => tracing::warn!("no desktop picture still for {}: {err}", job.key),
        }
    }
}

/// Keeps the macOS desktop picture in step with the live wallpaper.
pub struct StaticWallpaperSyncer {
    jobs: mpsc::Sender<CaptureJob>,
    done: mpsc::Receiver<CaptureDone>,
    next_generation: AtomicU64,
    generations: Arc<Mutex<Generations>>,
    dir: PathBuf,
    restore_pending: Cell<bool>,
    /// The wallpaper last asked for on each display, made into a still for the widgets once they
    /// are turned on.
    running: RefCell<BTreeMap<String, Running>>,
    /// Whether a widget was on when last looked at, and when that was.
    widgets_were_on: Cell<bool>,
    widgets_looked: Cell<Option<Instant>>,
}

/// A wallpaper that runs, as `schedule_apply` was given it.
#[derive(Clone)]
struct Running {
    path: PathBuf,
    worker_exe: PathBuf,
    we_assets: Option<PathBuf>,
    high_perf: bool,
    /// Whether its still became the desktop picture.
    desktop: bool,
}

impl StaticWallpaperSyncer {
    /// Starts the still thread and gives back pictures left over from a crash.
    #[must_use]
    pub fn new() -> Self {
        let (jobs, job_rx) = mpsc::channel::<CaptureJob>();
        let (done_tx, done) = mpsc::channel::<CaptureDone>();
        let generations = Arc::new(Mutex::new(Generations::default()));
        let dir = data_dir();
        let worker_generations = Arc::clone(&generations);
        let still_dir = dir.join(STILL_DIR);
        if let Err(err) = thread::Builder::new()
            .name("frame-static-wallpaper".to_string())
            .spawn(move || worker_loop(&job_rx, &done_tx, &worker_generations, &still_dir))
        {
            tracing::warn!("could not start the desktop picture thread: {err}");
        }
        let syncer = Self {
            jobs,
            done,
            next_generation: AtomicU64::new(1),
            generations,
            dir,
            restore_pending: Cell::new(true),
            running: RefCell::default(),
            widgets_were_on: Cell::new(false),
            widgets_looked: Cell::new(None),
        };
        if let Some(mtm) = MainThreadMarker::new() {
            syncer.restore_now(mtm);
        }
        syncer
    }

    fn backup_path(&self) -> PathBuf {
        backup_path_in(&self.dir)
    }

    fn still_dir(&self) -> PathBuf {
        self.dir.join(STILL_DIR)
    }

    /// Makes a still of `wallpaper_path` for the display `monitor_key` (`"default"`: all) and
    /// sets it as the desktop picture once it is ready. Main thread only.
    #[allow(clippy::needless_pass_by_value)]
    pub fn schedule_apply(
        &self,
        monitor_key: &str,
        wallpaper_path: PathBuf,
        worker_exe: PathBuf,
        settings: &AppSettings,
        _update_lockscreen: bool,
    ) {
        let key = match monitor_key.trim() {
            "" => "default".to_string(),
            k => k.to_string(),
        };
        let running = Running {
            path: wallpaper_path,
            worker_exe,
            we_assets: settings.we_assets_override.clone(),
            high_perf: settings.high_perf_gpu,
            desktop: settings.sync_windows_wallpaper,
        };
        {
            let mut known = self.running.borrow_mut();
            if key == "default" {
                known.clear();
            }
            known.insert(key.clone(), running.clone());
        }
        if !running.desktop && !widgets_on(&self.dir) {
            return;
        }
        self.make_still(&key, &running);
    }

    /// Asks the still thread for a still of `running` on display `key`.
    fn make_still(&self, key: &str, running: &Running) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("desktop picture sync was asked for off the main thread");
            return;
        };
        let key = key.to_string();
        let Some(size) = native::screens(mtm)
            .into_iter()
            .filter(|s| key == "default" || s.id == key)
            .map(|s| s.pixels)
            .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
        else {
            return;
        };
        let generation = self.next_generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut g) = self.generations.lock() {
            if key == "default" {
                g.latest.clear();
            }
            g.latest.insert(key.clone(), generation);
        }
        let plan = still_plan(&running.path);
        let preview = (plan == StillPlan::Skip)
            .then(|| preview_picture(&running.path))
            .flatten();
        let _ = self.jobs.send(CaptureJob {
            generation,
            key,
            plan,
            preview,
            desktop: running.desktop,
            size,
            worker_exe: running.worker_exe.clone(),
            we_assets: running.we_assets.clone(),
            high_perf: running.high_perf,
        });
    }

    /// Makes stills of the running wallpapers once a widget is turned on, looked at every few
    /// seconds.
    fn follow_widgets(&self) {
        if self
            .widgets_looked
            .get()
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.widgets_looked.set(Some(Instant::now()));
        let on = widgets_on(&self.dir);
        let turned_on = on && !self.widgets_were_on.replace(on);
        if !turned_on {
            return;
        }
        let known: Vec<(String, Running)> = self
            .running
            .borrow()
            .iter()
            .map(|(k, r)| (k.clone(), r.clone()))
            .collect();
        for (key, running) in known {
            self.make_still(&key, &running);
        }
    }

    /// Gives back the user's own desktop pictures and drops stills still being made.
    pub fn schedule_restore_desktop(&self) {
        match MainThreadMarker::new() {
            Some(mtm) => self.restore_now(mtm),
            None => self.restore_pending.set(true),
        }
    }

    /// The lock screen is not synced on macOS.
    #[allow(clippy::unused_self)]
    pub const fn schedule_restore_lockscreen(&self) {}

    /// Applies finished stills. Call it from the main loop.
    pub fn poll(&self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if self.restore_pending.get() {
            self.restore_now(mtm);
        }
        self.follow_widgets();
        while let Ok(done) = self.done.try_recv() {
            let current = self
                .generations
                .lock()
                .map(|g| g.is_current(&done.key, done.generation))
                .unwrap_or(true);
            if current {
                self.give_widgets(mtm, &done);
            }
            if current && done.desktop {
                self.apply_still(mtm, &done);
            } else {
                let _ = fs::remove_file(&done.still);
            }
        }
    }

    /// Copies a still to the widgets' folder, under the id of each display it is for.
    fn give_widgets(&self, mtm: MainThreadMarker, done: &CaptureDone) {
        let dir = self.dir.join(frame_widgets::macos::scenery::DIR);
        if let Err(err) = fs::create_dir_all(&dir) {
            tracing::warn!("no pictures for the widgets' glass: {err}");
            return;
        }
        let ext = lower_ext(&done.still);
        for screen in native::screens(mtm)
            .into_iter()
            .filter(|s| done.key == "default" || s.id == done.key)
        {
            if let Err(err) = give_widget_still(&dir, &screen.id, &done.still, &ext) {
                tracing::warn!("no picture for the widgets' glass on {}: {err}", screen.id);
            }
        }
    }

    fn apply_still(&self, mtm: MainThreadMarker, done: &CaptureDone) {
        let screens: Vec<_> = native::screens(mtm)
            .into_iter()
            .filter(|s| done.key == "default" || s.id == done.key)
            .collect();
        let backup_path = self.backup_path();
        let still_dir = self.still_dir();
        let mut backup = StaticWallpaperBackup::load_or_default(&backup_path);
        let mut changed = false;
        for screen in &screens {
            if let Some(original) = native::current(&screen.screen) {
                changed |= backup.record_original(&screen.id, original, &still_dir);
            }
        }
        // Without a saved original the user's picture could not come back: change nothing.
        if changed && let Err(err) = backup.save(&backup_path) {
            tracing::warn!("desktop picture left as is: {err}");
            let _ = fs::remove_file(&done.still);
            return;
        }
        for screen in &screens {
            if let Err(err) = native::set(&screen.screen, &done.still, Some(SCALE_FILL), Some(true))
            {
                tracing::warn!("could not set the desktop picture of {}: {err}", screen.id);
            }
        }
        let mut keep: Vec<PathBuf> = native::screens(mtm)
            .iter()
            .filter_map(|s| native::current(&s.screen).map(|o| o.path))
            .collect();
        keep.push(done.still.clone());
        remove_stills(&still_dir, &keep);
    }

    fn restore_now(&self, mtm: MainThreadMarker) {
        self.restore_pending.set(false);
        // The user's own pictures are back: later stills are for the widgets only.
        for running in self.running.borrow_mut().values_mut() {
            running.desktop = false;
        }
        let floor = self.next_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut g) = self.generations.lock() {
            g.floor = floor;
            g.latest.clear();
        }
        let backup_path = self.backup_path();
        let mut backup = StaticWallpaperBackup::load_or_default(&backup_path);
        if !backup.displays.is_empty() {
            let screens: BTreeMap<String, native::Screen> = native::screens(mtm)
                .into_iter()
                .map(|s| (s.id.clone(), s))
                .collect();
            let changed = backup.restore_with(|display, original| {
                let Some(screen) = screens.get(display) else {
                    return false;
                };
                if !original.path.exists() {
                    tracing::warn!(
                        "original desktop picture `{}` is gone; leaving the display as is",
                        original.path.display()
                    );
                    return true;
                }
                match native::set(
                    &screen.screen,
                    &original.path,
                    original.scaling,
                    original.allow_clipping,
                ) {
                    Ok(()) => true,
                    Err(err) => {
                        tracing::warn!("could not give back the desktop picture: {err}");
                        false
                    }
                }
            });
            if changed && let Err(err) = backup.save(&backup_path) {
                tracing::warn!("{err}");
            }
        }
        if backup.displays.is_empty() {
            remove_stills(&self.still_dir(), &[]);
        }
    }
}

impl Default for StaticWallpaperSyncer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StaticWallpaperSyncer {
    /// Quit gives back the user's desktop pictures.
    fn drop(&mut self) {
        if let Some(mtm) = MainThreadMarker::new() {
            self.restore_now(mtm);
        }
    }
}

/// `NSScreen` and `NSWorkspace` desktop picture calls.
mod native {
    use std::path::{Path, PathBuf};

    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSScreen, NSWorkspace, NSWorkspaceDesktopImageAllowClippingKey,
        NSWorkspaceDesktopImageScalingKey,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

    use super::OriginalPicture;

    pub(super) struct Screen {
        pub(super) id: String,
        pub(super) pixels: (u32, u32),
        pub(super) screen: Retained<NSScreen>,
    }

    pub(super) fn screens(mtm: MainThreadMarker) -> Vec<Screen> {
        let key = NSString::from_str("NSScreenNumber");
        NSScreen::screens(mtm)
            .iter()
            .filter_map(|screen| {
                let id = screen
                    .deviceDescription()
                    .objectForKey(&key)
                    .and_then(|v| v.downcast::<NSNumber>().ok())
                    .map(|n| n.as_u32())?;
                let size = screen.frame().size;
                let scale = screen.backingScaleFactor();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let pixels = (
                    (size.width * scale).round().max(1.0) as u32,
                    (size.height * scale).round().max(1.0) as u32,
                );
                Some(Screen {
                    id: id.to_string(),
                    pixels,
                    screen,
                })
            })
            .collect()
    }

    /// The current desktop picture of `screen`, if it is a file.
    pub(super) fn current(screen: &NSScreen) -> Option<OriginalPicture> {
        let workspace = NSWorkspace::sharedWorkspace();
        let url = workspace.desktopImageURLForScreen(screen)?;
        if !url.isFileURL() {
            return None;
        }
        let path = PathBuf::from(url.path()?.to_string());
        let options = workspace.desktopImageOptionsForScreen(screen);
        let number = |key: &NSString| {
            options
                .as_ref()
                .and_then(|o| o.objectForKey(key))
                .and_then(|v| v.downcast::<NSNumber>().ok())
        };
        // SAFETY: AppKit exports these keys as immutable `NSString` constants.
        let (scaling_key, clipping_key) = unsafe {
            (
                NSWorkspaceDesktopImageScalingKey,
                NSWorkspaceDesktopImageAllowClippingKey,
            )
        };
        Some(OriginalPicture {
            path,
            scaling: number(scaling_key).map(|n| n.as_isize()),
            allow_clipping: number(clipping_key).map(|n| n.as_bool()),
        })
    }

    pub(super) fn set(
        screen: &NSScreen,
        path: &Path,
        scaling: Option<isize>,
        allow_clipping: Option<bool>,
    ) -> Result<(), String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: AppKit exports these keys as immutable `NSString` constants.
        let (scaling_key, clipping_key) = unsafe {
            (
                NSWorkspaceDesktopImageScalingKey,
                NSWorkspaceDesktopImageAllowClippingKey,
            )
        };
        let mut keys: Vec<&NSString> = Vec::new();
        let mut values: Vec<Retained<NSNumber>> = Vec::new();
        if let Some(scaling) = scaling {
            keys.push(scaling_key);
            values.push(NSNumber::new_isize(scaling));
        }
        if let Some(clip) = allow_clipping {
            keys.push(clipping_key);
            values.push(NSNumber::new_bool(clip));
        }
        let objects: Vec<&AnyObject> = values.iter().map(|v| -> &AnyObject { v }).collect();
        let options = NSDictionary::from_slices(&keys, &objects);
        // SAFETY: `url`, `screen` and `options` are valid objects; the options hold the
        // documented `NSNumber` values for their keys.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .setDesktopImageURL_forScreen_options_error(&url, screen, &options)
        }
        .map_err(|e| e.localizedDescription().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "frame-still-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn original(path: &str) -> OriginalPicture {
        OriginalPicture {
            path: PathBuf::from(path),
            scaling: Some(1),
            allow_clipping: Some(false),
        }
    }

    fn project(dir: &Path, json: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("project.json"), json).unwrap();
    }

    #[test]
    fn backup_round_trips_through_json() {
        let dir = temp_dir("backup");
        let path = backup_path_in(&dir);
        let mut backup = StaticWallpaperBackup::default();
        assert!(backup.record_original("1", original("/Pictures/a.heic"), &dir));
        backup.defaults_migrated = true;
        backup.save(&path).unwrap();
        assert_eq!(StaticWallpaperBackup::load_or_default(&path), backup);
        assert!(!dir.join("static_wallpaper_backup.json.tmp").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_backup_loads_empty() {
        let dir = temp_dir("bad");
        let path = backup_path_in(&dir);
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(
            StaticWallpaperBackup::load_or_default(&path),
            StaticWallpaperBackup::default()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn original_is_recorded_once_and_never_our_own_still() {
        let still_dir = PathBuf::from("/data/frame-rust/static-sync");
        let mut backup = StaticWallpaperBackup::default();
        assert!(backup.record_original("1", original("/Pictures/a.heic"), &still_dir));
        assert!(!backup.record_original("1", original("/Pictures/b.heic"), &still_dir));
        assert!(!backup.record_original(
            "2",
            original("/data/frame-rust/static-sync/still_2_7.png"),
            &still_dir
        ));
        assert_eq!(backup.displays.len(), 1);
        assert_eq!(backup.displays["1"].path, PathBuf::from("/Pictures/a.heic"));
    }

    #[test]
    fn restore_keeps_displays_that_are_not_back() {
        let mut backup = StaticWallpaperBackup::default();
        let dir = Path::new("/still");
        backup.record_original("1", original("/a.heic"), dir);
        backup.record_original("2", original("/b.heic"), dir);
        let mut seen = Vec::new();
        assert!(backup.restore_with(|display, o| {
            seen.push((display.to_string(), o.path.clone()));
            display == "1"
        }));
        assert_eq!(seen.len(), 2);
        assert_eq!(backup.displays.keys().collect::<Vec<_>>(), ["2"]);
        assert!(!backup.restore_with(|_, _| false));
    }

    #[test]
    fn migration_turns_the_setting_off_once() {
        let dir = temp_dir("migrate");
        let path = backup_path_in(&dir);
        let mut settings = AppSettings {
            sync_windows_wallpaper: true,
            ..AppSettings::default()
        };
        assert!(migrate_settings_in(&path, &mut settings));
        assert!(!settings.sync_windows_wallpaper);
        settings.sync_windows_wallpaper = true;
        assert!(!migrate_settings_in(&path, &mut settings));
        assert!(settings.sync_windows_wallpaper);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn still_plan_follows_the_wallpaper_type() {
        let dir = temp_dir("plan");
        let file = |name: &str| {
            let p = dir.join(name);
            fs::write(&p, b"x").unwrap();
            p
        };
        let png = file("a.png");
        let jpg = file("a.JPG");
        let webp = file("a.webp");
        let gif = file("a.gif");
        let mp4 = file("a.mp4");
        assert_eq!(still_plan(&png), StillPlan::Copy(png.clone()));
        assert_eq!(still_plan(&jpg), StillPlan::Copy(jpg.clone()));
        assert_eq!(still_plan(&webp), StillPlan::Transcode(webp.clone()));
        assert_eq!(still_plan(&gif), StillPlan::Transcode(gif.clone()));
        assert_eq!(still_plan(&mp4), StillPlan::VideoThumb(mp4.clone()));
        assert_eq!(still_plan(&file("index.html")), StillPlan::Skip);
        assert_eq!(still_plan(&dir.join("missing.png")), StillPlan::Skip);

        let video = dir.join("video");
        project(&video, r#"{"type":"video","file":"clip.mov"}"#);
        fs::write(video.join("clip.mov"), b"x").unwrap();
        assert_eq!(
            still_plan(&video),
            StillPlan::VideoThumb(video.join("clip.mov"))
        );

        let scene = dir.join("scene");
        project(&scene, r#"{"type":"scene","file":"scene.json"}"#);
        assert_eq!(
            still_plan(&scene),
            StillPlan::RenderScene {
                path: scene.clone(),
                preset_dir: None
            }
        );

        let web = dir.join("web");
        project(&web, r#"{"type":"web","file":"index.html"}"#);
        assert_eq!(still_plan(&web), StillPlan::Skip);

        let live2d = dir.join("live2d");
        project(&live2d, r#"{"type":"live2d","file":"hiyori.model3.json"}"#);
        assert_eq!(still_plan(&live2d), StillPlan::Skip);

        let preset = dir.join("preset");
        project(&preset, r#"{"type":"preset","dependency":"scene"}"#);
        assert_eq!(
            still_plan(&preset),
            StillPlan::RenderScene {
                path: scene,
                preset_dir: Some(preset)
            }
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_generations_are_dropped() {
        let mut g = Generations::default();
        g.latest.insert("1".into(), 5);
        assert!(g.is_current("1", 5));
        assert!(!g.is_current("1", 4));
        assert!(g.is_current("2", 3));
        g.floor = 6;
        assert!(!g.is_current("2", 3));
    }

    #[test]
    fn copy_capture_writes_a_still_per_generation() {
        let dir = temp_dir("capture");
        let src = dir.join("a.png");
        fs::write(&src, b"png").unwrap();
        let job = CaptureJob {
            generation: 9,
            key: "default".into(),
            plan: StillPlan::Copy(src),
            preview: None,
            desktop: true,
            size: (10, 10),
            worker_exe: PathBuf::new(),
            we_assets: None,
            high_perf: false,
        };
        let still_dir = dir.join(STILL_DIR);
        let still = capture(&job, &still_dir).unwrap().unwrap();
        assert_eq!(still, still_dir.join("still_default_9.png"));
        remove_stills(&still_dir, &[]);
        assert!(!still.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_wallpaper_without_a_still_gives_the_widgets_its_preview() {
        let dir = temp_dir("preview");
        let project = dir.join("web");
        fs::create_dir_all(&project).unwrap();
        let preview = project.join("preview.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 200, 30, 255]))
            .save(&preview)
            .unwrap();
        assert_eq!(preview_picture(&project), Some(preview.clone()));
        assert_eq!(
            preview_picture(&project.join("index.html")),
            Some(preview.clone())
        );
        let job = CaptureJob {
            generation: 3,
            key: "7".into(),
            plan: StillPlan::Skip,
            preview: Some(preview),
            desktop: true,
            size: (10, 10),
            worker_exe: PathBuf::new(),
            we_assets: None,
            high_perf: false,
        };
        let still_dir = dir.join(STILL_DIR);
        let still = capture(&job, &still_dir).unwrap().unwrap();
        assert_eq!(still, still_dir.join("still_7_3.png"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_widget_still_replaces_the_one_of_another_ending() {
        let dir = temp_dir("widget-still");
        let still = dir.join("still_7_1.jpg");
        fs::write(&still, b"jpg").unwrap();
        fs::write(dir.join("7.png"), b"old").unwrap();
        give_widget_still(&dir, "7", &still, "jpg").unwrap();
        assert_eq!(fs::read(dir.join("7.jpg")).unwrap(), b"jpg");
        assert!(!dir.join("7.png").exists());
        assert!(!dir.join(".7.part").exists());
        assert!(still.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
