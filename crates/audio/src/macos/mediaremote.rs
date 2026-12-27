//! Now playing through `MediaRemote`: `/usr/bin/perl` hosts `libframe_mediaremote.dylib`, which
//! writes a line per change (ADR 0003). The worker uses it while it answers and falls back to the
//! `AppleScript` path otherwise.
//!
//! The perl script is a constant, the environment is cleared, and the library path comes only from
//! next to the running executable, so nothing outside the app decides what perl loads.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use frame_mediaremote::protocol::MAX_LINE_BYTES;
pub use frame_mediaremote::protocol::{Command as RemoteCommand, NowPlaying, State as RemoteState};

const PERL: &str = "/usr/bin/perl";
const LIBRARY: &str = "libframe_mediaremote.dylib";
/// Loads the library given as the only argument and calls its entry point, which never returns.
const SCRIPT: &str = r#"use DynaLoader;
my $lib = DynaLoader::dl_load_file($ARGV[0], 0) or exit 3;
my $run = DynaLoader::dl_find_symbol($lib, "frame_mediaremote_run") or exit 3;
DynaLoader::dl_install_xsub("main::run", $run);
run();
exit 3;"#;
/// How long a new helper may take for its first line.
const FIRST_LINE: Duration = Duration::from_secs(3);
/// The helper writes at least every 30 s; after this long without a line it is replaced.
const STALE: Duration = Duration::from_secs(90);
/// How long the helper gets to exit after its stdin closes.
const EXIT_GRACE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(20);

/// Set while a helper answers; transport commands then work for any app.
static ANSWERING: AtomicBool = AtomicBool::new(false);

/// Whether a helper answers in this process.
pub fn answering() -> bool {
    ANSWERING.load(Ordering::Acquire)
}

/// What the helper reported last.
#[derive(Debug, Default)]
struct Received {
    latest: Option<(NowPlaying, Instant)>,
    /// The last cover and its id.
    cover: Option<(String, Arc<[u8]>)>,
    last_line: Option<Instant>,
    ended: bool,
}

/// The latest report, with the cover that belongs to it.
#[derive(Debug, Clone)]
pub struct Answer {
    pub now_playing: NowPlaying,
    pub sampled_at: Instant,
    pub cover: Option<Arc<[u8]>>,
}

/// A running helper; dropping it closes its stdin and reaps it.
#[derive(Debug)]
pub struct Helper {
    child: Child,
    stdin: Mutex<Option<ChildStdin>>,
    received: Arc<Mutex<Received>>,
    reader: Option<JoinHandle<()>>,
}

impl Helper {
    /// Starts the helper and waits for its first line; `None` when the library is missing or the
    /// helper does not answer. `wake` runs after every line and when the helper ends.
    pub fn start(wake: impl Fn() + Send + 'static) -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        let library = library_near(exe.parent()?)?;
        let mut child = Command::new(PERL)
            .env_clear()
            .current_dir("/")
            .arg("-e")
            .arg(SCRIPT)
            .arg(&library)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let stdin = child.stdin.take();
        let received = Arc::new(Mutex::new(Received::default()));
        let shared = Arc::clone(&received);
        let reader = thread::Builder::new()
            .name("frame-audio-mediaremote".to_string())
            .spawn(move || read_lines(stdout, &shared, &wake))
            .ok();
        let helper = Self {
            child,
            stdin: Mutex::new(stdin),
            received,
            reader,
        };
        let deadline = Instant::now() + FIRST_LINE;
        while Instant::now() < deadline {
            let (answered, ended) = helper
                .received
                .lock()
                .map_or((false, true), |r| (r.last_line.is_some(), r.ended));
            if answered {
                return Some(helper);
            }
            if ended {
                break;
            }
            thread::sleep(POLL);
        }
        tracing::info!("MediaRemote helper did not answer; using AppleScript");
        None
    }

    /// Whether the helper still runs and wrote a line lately.
    pub fn alive(&self, now: Instant) -> bool {
        self.received.lock().is_ok_and(|r| {
            !r.ended
                && r.last_line
                    .is_some_and(|at| now.saturating_duration_since(at) < STALE)
        })
    }

    /// The latest report.
    pub fn answer(&self) -> Option<Answer> {
        let received = self.received.lock().ok()?;
        let (now_playing, sampled_at) = received.latest.clone()?;
        let cover = received
            .cover
            .as_ref()
            .filter(|(id, _)| !now_playing.artwork_id.is_empty() && *id == now_playing.artwork_id)
            .map(|(_, bytes)| Arc::clone(bytes));
        Some(Answer {
            now_playing,
            sampled_at,
            cover,
        })
    }

    /// Sends a transport command to the now playing app.
    pub fn send(&self, command: RemoteCommand) -> bool {
        let Ok(mut stdin) = self.stdin.lock() else {
            return false;
        };
        stdin.as_mut().is_some_and(|pipe| {
            writeln!(pipe, "{}", command.as_str())
                .and_then(|()| pipe.flush())
                .is_ok()
        })
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        ANSWERING.store(false, Ordering::Release);
        // Closing stdin asks the helper to exit.
        if let Ok(mut stdin) = self.stdin.lock() {
            stdin.take();
        }
        let deadline = Instant::now() + EXIT_GRACE;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// The library in the executable's folder (a dev build in `target/<profile>`) or in the bundle's
/// `Contents/Frameworks` (the worker runs from `Contents/Helpers`).
fn library_near(exe_dir: &Path) -> Option<PathBuf> {
    let beside = exe_dir.join(LIBRARY);
    if beside.is_file() {
        return Some(beside);
    }
    let bundled = exe_dir.parent()?.join("Frameworks").join(LIBRARY);
    bundled.is_file().then_some(bundled)
}

/// Reads lines until the helper ends; a line over [`MAX_LINE_BYTES`] ends the helper too.
fn read_lines(stdout: impl Read, received: &Mutex<Received>, wake: &dyn Fn()) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line);
        if !matches!(read, Ok(n) if n > 0) || line.last() != Some(&b'\n') {
            break;
        }
        let Some(mut now_playing) = std::str::from_utf8(&line).ok().and_then(NowPlaying::parse)
        else {
            continue;
        };
        let now = Instant::now();
        if let Ok(mut r) = received.lock() {
            if let Some(bytes) = now_playing.artwork.take() {
                r.cover = Some((now_playing.artwork_id.clone(), Arc::from(bytes)));
            }
            r.latest = Some((now_playing, now));
            r.last_line = Some(now);
        }
        ANSWERING.store(true, Ordering::Release);
        wake();
    }
    if let Ok(mut r) = received.lock() {
        r.ended = true;
    }
    ANSWERING.store(false, Ordering::Release);
    wake();
}

/// Where a `MediaRemote` report comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A player with its own source id (`AppleMusic`, `Spotify`).
    Player(&'static str),
    /// A browser or one of its web apps, by index in the browser table.
    Browser(usize),
    /// Any other app, by bundle id.
    Other(String),
}

const PLAYER_BUNDLES: [(&str, &str); 2] = [
    ("com.apple.Music", "AppleMusic"),
    ("com.spotify.client", "Spotify"),
];

/// Bundle ids of the browsers, in the order of `media.rs`'s `BROWSERS`. Their web apps get
/// `<bundle id>.app.<id>`, and Safari's media may come from a WebKit process whose parent it is.
pub const BROWSER_BUNDLES: [&str; 4] = [
    "com.apple.Safari",
    "com.google.Chrome",
    "com.brave.Browser",
    "com.microsoft.edgemac",
];

/// The source of a report from its client's bundle id and parent bundle id.
pub fn source(bundle_id: &str, parent_bundle_id: &str) -> Source {
    for id in [bundle_id, parent_bundle_id] {
        if let Some((_, source)) = PLAYER_BUNDLES.iter().find(|(bundle, _)| *bundle == id) {
            return Source::Player(source);
        }
        if let Some(index) = BROWSER_BUNDLES.iter().position(|browser| {
            id == *browser
                || id
                    .strip_prefix(browser)
                    .is_some_and(|rest| rest.starts_with('.'))
        }) {
            return Source::Browser(index);
        }
    }
    let id = if bundle_id.is_empty() {
        parent_bundle_id
    } else {
        bundle_id
    };
    Source::Other(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_browsers_and_web_apps_map_to_sources() {
        assert_eq!(source("com.apple.Music", ""), Source::Player("AppleMusic"));
        assert_eq!(source("com.spotify.client", ""), Source::Player("Spotify"));
        assert_eq!(source("com.google.Chrome", ""), Source::Browser(1));
        assert_eq!(
            source("com.google.Chrome.app.cinhimbnkkaeohfgghhklpknlkffjgod", ""),
            Source::Browser(1)
        );
        assert_eq!(
            source("com.apple.WebKit.GPU", "com.apple.Safari"),
            Source::Browser(0)
        );
        assert_eq!(source("com.microsoft.edgemac", ""), Source::Browser(3));
        assert_eq!(
            source("com.google.Chromeish", ""),
            Source::Other("com.google.Chromeish".to_string())
        );
        assert_eq!(
            source("", "com.apple.podcasts"),
            Source::Other("com.apple.podcasts".to_string())
        );
    }

    #[test]
    fn the_library_is_found_beside_the_executable_or_in_frameworks() {
        let root = std::env::temp_dir().join(format!("frame-mr-{}", std::process::id()));
        let helpers = root.join("Contents/Helpers");
        let frameworks = root.join("Contents/Frameworks");
        std::fs::create_dir_all(&helpers).unwrap();
        std::fs::create_dir_all(&frameworks).unwrap();
        assert_eq!(library_near(&helpers), None);
        std::fs::write(frameworks.join(LIBRARY), b"").unwrap();
        assert_eq!(library_near(&helpers), Some(frameworks.join(LIBRARY)));
        std::fs::write(helpers.join(LIBRARY), b"").unwrap();
        assert_eq!(library_near(&helpers), Some(helpers.join(LIBRARY)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lines_update_the_report_and_keep_the_cover_by_id() {
        let first = NowPlaying {
            state: RemoteState::Playing,
            title: "One".to_string(),
            artwork_id: "a".to_string(),
            artwork: Some(vec![1, 2, 3]),
            ..Default::default()
        };
        let second = NowPlaying {
            artwork: None,
            position: 5.0,
            ..first.clone()
        };
        let third = NowPlaying {
            title: "Two".to_string(),
            artwork_id: "b".to_string(),
            artwork: None,
            ..first.clone()
        };
        let input = format!(
            "{}\nnoise\n{}\n{}\n",
            first.to_line(),
            second.to_line(),
            third.to_line()
        );
        let received = Mutex::new(Received::default());
        let wakes = std::cell::Cell::new(0);
        read_lines(input.as_bytes(), &received, &|| wakes.set(wakes.get() + 1));
        let r = received.lock().unwrap();
        assert!(r.ended);
        assert_eq!(wakes.get(), 4);
        assert_eq!(r.latest.as_ref().unwrap().0.title, "Two");
        assert_eq!(r.cover.as_ref().unwrap().0, "a");
        assert_eq!(&*r.cover.as_ref().unwrap().1, &[1, 2, 3]);
    }

    #[test]
    fn an_endless_line_ends_the_helper() {
        let input = vec![b'x'; MAX_LINE_BYTES + 10];
        let received = Mutex::new(Received::default());
        read_lines(input.as_slice(), &received, &|| {});
        let r = received.lock().unwrap();
        assert!(r.ended && r.latest.is_none());
    }
}
