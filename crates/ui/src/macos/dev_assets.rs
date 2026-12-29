//! UI dev mode for macOS debug builds: with `FRAME_UI_DEV=1` the web UI assets are read from the
//! source tree in place of the copies embedded at build time, and a poll thread tells the main
//! loop when one changes. A stylesheet change swaps the styles in place; any other change reloads
//! the page. Release builds do not compile this module.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

/// The environment variable that turns dev mode on.
pub(crate) const ENV_VAR: &str = "FRAME_UI_DEV";

const POLL: Duration = Duration::from_millis(300);

/// What the page has to do after an asset changed on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// Only stylesheets changed: re-fetch them without a reload.
    Styles,
    /// HTML, JS or an i18n catalog changed: reload the page.
    Reload,
}

impl Change {
    /// The script that applies this change in the page.
    pub(crate) fn script(self) -> &'static str {
        match self {
            Self::Styles => {
                "document.querySelectorAll('link[rel=\"stylesheet\"]').forEach(function (l) {\
                 var u = new URL(l.href); u.searchParams.set('dev', Date.now()); l.href = u.href; });"
            }
            Self::Reload => "location.reload();",
        }
    }
}

const NONE: u8 = 0;
const STYLES: u8 = 1;
const RELOAD: u8 = 2;

static PENDING: AtomicU8 = AtomicU8::new(NONE);

/// The source tree root of the UI assets when `flag` turns dev mode on.
fn dev_root(flag: Option<&OsStr>) -> Option<PathBuf> {
    (flag? == "1").then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

fn root() -> Option<&'static Path> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| dev_root(std::env::var_os(ENV_VAR).as_deref()))
        .as_deref()
}

/// The source path of a served asset, relative to the `ui` crate root.
fn source_path(served: &str) -> Option<&'static str> {
    Some(match served {
        "index.html" => "assets/index.html",
        "styles.css" => "assets/styles.css",
        "app.js" => "assets/app.js",
        "youtube.js" => "assets/youtube.js",
        "music.js" => "assets/music.js",
        "i18n/zh-CN.json" => "assets/i18n/zh-CN.json",
        "i18n/tr.json" => "assets/i18n/tr.json",
        "i18n/es.json" => "assets/i18n/es.json",
        "i18n/ar.json" => "assets/i18n/ar.json",
        "i18n/fa.json" => "assets/i18n/fa.json",
        "i18n/fr.json" => "assets/i18n/fr.json",
        "i18n/ru.json" => "assets/i18n/ru.json",
        "macos.css" => "src/macos/platform.css",
        "macos.js" => "src/macos/platform.js",
        // Not served: inserted into `index.html`.
        "macos.html" => "src/macos/platform.html",
        _ => return None,
    })
}

/// Reads `served` from `root`; `None` keeps the embedded copy.
fn read_from(root: Option<&Path>, served: &str) -> Option<String> {
    let path = root?.join(source_path(served)?);
    match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(err) => {
            tracing::warn!("dev mode: cannot read {}: {err}", path.display());
            None
        }
    }
}

/// The asset `served` (as named in the UI URL) from disk in dev mode, else `None`.
pub(crate) fn read(served: &str) -> Option<String> {
    read_from(root(), served)
}

/// Starts the poll thread once, when dev mode is on.
pub(crate) fn start_watcher() {
    static STARTED: OnceLock<()> = OnceLock::new();
    let Some(root) = root() else { return };
    STARTED.get_or_init(|| {
        tracing::info!("UI dev mode: serving assets from {}", root.display());
        let spawned = thread::Builder::new()
            .name("ui-dev-watch".into())
            .spawn(move || watch(root));
        if let Err(err) = spawned {
            tracing::warn!("dev mode: cannot start the asset watcher: {err}");
        }
    });
}

/// Takes the change waiting since the last call.
pub(crate) fn take_change() -> Option<Change> {
    match PENDING.swap(NONE, Ordering::AcqRel) {
        STYLES => Some(Change::Styles),
        RELOAD => Some(Change::Reload),
        _ => None,
    }
}

fn watch(root: &Path) {
    let mut last = snapshot(root);
    loop {
        thread::sleep(POLL);
        let now = snapshot(root);
        if let Some(change) = classify(&last, &now) {
            let flag = match change {
                Change::Styles => STYLES,
                Change::Reload => RELOAD,
            };
            PENDING.fetch_max(flag, Ordering::AcqRel);
        }
        last = now;
    }
}

const WATCHED: [&str; 15] = [
    "index.html",
    "styles.css",
    "app.js",
    "youtube.js",
    "music.js",
    "i18n/zh-CN.json",
    "i18n/tr.json",
    "i18n/es.json",
    "i18n/ar.json",
    "i18n/fa.json",
    "i18n/fr.json",
    "i18n/ru.json",
    "macos.css",
    "macos.js",
    "macos.html",
];

type Snapshot = Vec<(&'static str, Option<SystemTime>)>;

fn snapshot(root: &Path) -> Snapshot {
    WATCHED
        .iter()
        .map(|served| {
            let mtime = source_path(served)
                .and_then(|rel| fs::metadata(root.join(rel)).ok())
                .and_then(|meta| meta.modified().ok());
            (*served, mtime)
        })
        .collect()
}

/// The change between two snapshots: a reload wins over a style swap.
fn classify(old: &Snapshot, new: &Snapshot) -> Option<Change> {
    let mut change = None;
    for ((served, before), (_, after)) in old.iter().zip(new) {
        if before == after {
            continue;
        }
        if served.ends_with(".css") {
            change.get_or_insert(Change::Styles);
        } else {
            return Some(Change::Reload);
        }
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_is_used_only_when_the_flag_is_one() {
        assert!(dev_root(None).is_none());
        assert!(dev_root(Some(OsStr::new("0"))).is_none());
        assert!(dev_root(Some(OsStr::new(""))).is_none());
        assert!(dev_root(Some(OsStr::new("1"))).is_some());
    }

    #[test]
    fn without_a_root_the_embedded_copy_is_kept() {
        assert!(read_from(None, "styles.css").is_none());
    }

    #[test]
    fn with_a_root_the_source_file_is_read() {
        let root = dev_root(Some(OsStr::new("1")));
        let disk = read_from(root.as_deref(), "styles.css").expect("styles.css on disk");
        assert_eq!(
            disk,
            fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/styles.css")).unwrap()
        );
        let mac = read_from(root.as_deref(), "macos.css").expect("platform.css on disk");
        assert_eq!(mac, crate::platform::CSS);
        let mac = read_from(root.as_deref(), "macos.js").expect("platform.js on disk");
        assert_eq!(mac, crate::platform::JS);
    }

    #[test]
    fn unknown_paths_are_not_served_from_disk() {
        let root = dev_root(Some(OsStr::new("1")));
        assert!(read_from(root.as_deref(), "../Cargo.toml").is_none());
        assert!(read_from(root.as_deref(), "logo.png").is_none());
    }

    #[test]
    fn css_swaps_styles_and_anything_else_reloads() {
        let t0 = Some(SystemTime::UNIX_EPOCH);
        let t1 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1));
        let base: Snapshot = WATCHED.iter().map(|s| (*s, t0)).collect();
        assert_eq!(classify(&base, &base), None);

        let mut css = base.clone();
        css[1].1 = t1;
        assert_eq!(classify(&base, &css), Some(Change::Styles));

        let mut both = css.clone();
        both[2].1 = t1;
        assert_eq!(classify(&base, &both), Some(Change::Reload));

        let mut catalog = base.clone();
        catalog[6].1 = None;
        assert_eq!(classify(&base, &catalog), Some(Change::Reload));
    }
}
