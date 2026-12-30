//! Covers at the size the source app has them (ADR 0015). `MediaRemote` passes on what a player
//! gives it, which can be small (the `YouTube Music` web app gives 120 x 120), so each app's own
//! cover is asked for first:
//!
//! - Music: the artwork bytes of the current track, through `AppleScript`.
//! - Spotify: the `artwork url` of the current track, fetched from Spotify's CDN (`i.scdn.co`).
//! - `YouTube Music`: the video id in the tab URL `music.youtube.com/watch?v=<id>` (only there
//!   while the player page is open), then the video's picture from `YouTube`'s CDN
//!   (`i.ytimg.com`), cut to its centre square.
//!
//! The scripts are fixed text: nothing from outside ever becomes part of one. Addresses are built
//! from a fixed host and a checked id only, and fetched by `/usr/bin/curl` over HTTPS alone.

use std::io::Cursor;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use image::ImageFormat;
use image::codecs::jpeg::JpegEncoder;

use crate::subprocess;

pub(super) const MUSIC_ARTWORK_SCRIPT: &str =
    r#"tell application "Music" to get raw data of artwork 1 of current track"#;

pub(super) const SPOTIFY_ARTWORK_SCRIPT: &str =
    r#"tell application "Spotify" to get artwork url of current track"#;

/// The title and URL of the first `YouTube Music` tab that shows a track, separated by
/// [`super::SEPARATOR`]; empty when there is none.
macro_rules! watch_tab_script {
    ($app:literal, $title:literal) => {
        concat!(
            "tell application \"",
            $app,
            "\"\n",
            "    set d to character id 31\n",
            "    repeat with w in windows\n",
            "        set hits to every tab of w whose URL starts with \"https://music.youtube.com/watch?\"\n",
            "        if hits is not {} then\n",
            "            set t to item 1 of hits\n",
            "            return (",
            $title,
            " of t) & d & (URL of t)\n",
            "        end if\n",
            "    end repeat\n",
            "end tell\n",
            "return \"\""
        )
    };
}

/// The watch tab script of each browser, in the order of `media::BROWSERS`.
pub(super) const WATCH_TAB_SCRIPTS: [&str; 4] = [
    watch_tab_script!("Safari", "name"),
    watch_tab_script!("Google Chrome", "title"),
    watch_tab_script!("Brave Browser", "title"),
    watch_tab_script!("Microsoft Edge", "title"),
];

const SPOTIFY_CDN: &str = "https://i.scdn.co/image/";
const YOUTUBE_WATCH: &str = "https://music.youtube.com/watch?";
/// The video pictures tried, largest first: 1280 x 720, then 640 x 480 and 480 x 360, which hold
/// the 16:9 picture between bars.
const YOUTUBE_PICTURES: [&str; 3] = ["maxresdefault", "sddefault", "hqdefault"];

const CURL: &str = "/usr/bin/curl";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FETCH_BYTES: u64 = 4 * 1024 * 1024;
const JPEG_QUALITY: u8 = 90;

/// How often a track without its app's cover is asked again, and how many times.
const RETRY: Duration = Duration::from_secs(15);
const MAX_TRIES: u8 = 4;

/// The Spotify CDN address in the `artwork url` answer, when it is one.
pub(super) fn spotify_cover_url(output: &str) -> Option<String> {
    let url = output.trim();
    let id = url.strip_prefix(SPOTIFY_CDN)?;
    ((16..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("{SPOTIFY_CDN}{id}"))
}

/// The video id of a `YouTube Music` watch URL.
pub(super) fn youtube_id(url: &str) -> Option<&str> {
    let query = url.trim().strip_prefix(YOUTUBE_WATCH)?;
    let query = query.split('#').next()?;
    let id = query.split('&').find_map(|pair| pair.strip_prefix("v="))?;
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

/// The video id of the watch tab answer `title␟url`, when its title is `title`: the URL may still
/// be the last track's while the tab changes tracks.
pub(super) fn watch_tab_id<'a>(output: &'a str, title: &str) -> Option<&'a str> {
    let output = output.strip_suffix('\n').unwrap_or(output);
    let (tab_title, url) = output.split_once(super::SEPARATOR)?;
    let tab_title = super::without_site_suffix(tab_title.trim());
    (!title.trim().is_empty() && tab_title == title.trim())
        .then(|| youtube_id(url))
        .flatten()
}

/// The CDN addresses of a video's pictures, largest first.
pub(super) fn youtube_picture_urls(id: &str) -> impl Iterator<Item = String> + '_ {
    YOUTUBE_PICTURES
        .into_iter()
        .map(move |name| format!("https://i.ytimg.com/vi/{id}/{name}.jpg"))
}

/// The centre square of a `width` x `height` video picture, as `(x, y, side)`. A 4:3 picture holds
/// the 16:9 one between bars, so the square is taken from that band.
pub(super) fn square_in_picture(width: u32, height: u32) -> (u32, u32, u32) {
    let band = if u64::from(width) * 3 == u64::from(height) * 4 {
        width * 9 / 16
    } else {
        height
    };
    let side = band.min(width).min(height);
    ((width - side) / 2, (height - side) / 2, side)
}

/// A video picture cut to its centre square, as JPEG.
pub(super) fn square_cover(file: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory_with_format(file, ImageFormat::Jpeg).ok()?;
    let (x, y, side) = square_in_picture(image.width(), image.height());
    if side == 0 {
        return None;
    }
    let square = image.crop_imm(x, y, side, side).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&square)
        .ok()?;
    Some(out.into_inner())
}

/// Fetches `url`, which must be on one of the two cover CDNs.
pub(super) fn fetch(url: &str, stop: &AtomicBool) -> Option<Vec<u8>> {
    if !url.starts_with(SPOTIFY_CDN) && !url.starts_with("https://i.ytimg.com/vi/") {
        return None;
    }
    let max = MAX_FETCH_BYTES.to_string();
    let seconds = FETCH_TIMEOUT.as_secs().to_string();
    // `-q` must come first: it keeps `~/.curlrc` from adding options.
    let args = [
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--fail",
        "--silent",
        "--location",
        "--max-redirs",
        "3",
        "--max-time",
        &seconds,
        "--max-filesize",
        &max,
        "--",
        url,
    ];
    let file = subprocess::run(CURL, &args, FETCH_TIMEOUT, MAX_FETCH_BYTES, stop)?;
    (!file.is_empty()).then_some(file)
}

/// Whether the source app's cover is asked for the playing track: once on a new track, then
/// every [`RETRY`] until it comes, at most [`MAX_TRIES`] times.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Upgrade {
    tries: u8,
    next: Option<Instant>,
    found: bool,
}

impl Upgrade {
    pub(super) fn due(&self, now: Instant) -> bool {
        !self.found && self.tries < MAX_TRIES && self.next.is_none_or(|next| now >= next)
    }

    pub(super) fn record(&mut self, found: bool, now: Instant) {
        self.tries = self.tries.saturating_add(1);
        self.found = found;
        self.next = Some(now + RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_spotify_cdn_hex_ids_are_taken() {
        let id = "ab67616d0000b2733b5e11ca1b063583df9492db";
        assert_eq!(
            spotify_cover_url(&format!("https://i.scdn.co/image/{id}\n")).as_deref(),
            Some(format!("https://i.scdn.co/image/{id}").as_str())
        );
        for bad in [
            "",
            "missing value",
            "http://i.scdn.co/image/ab67616d0000b273",
            "https://i.scdn.co.evil.example/image/ab67616d0000b273",
            "https://i.scdn.co/image/ab67616d0000b273/../x",
            "https://i.scdn.co/image/ab67",
            "https://i.scdn.co/image/ab67616d0000b273?x=1",
        ] {
            assert_eq!(spotify_cover_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn youtube_ids_come_from_watch_urls_only() {
        assert_eq!(
            youtube_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            youtube_id("https://music.youtube.com/watch?list=RDAMVM&v=a_b-c1234XY&t=3#x"),
            Some("a_b-c1234XY")
        );
        for bad in [
            "https://music.youtube.com/",
            "https://music.youtube.com/watch?v=short",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQQ",
            "https://music.youtube.com/watch?v=dQw4w9W/XcQ",
            "https://music.youtube.com/watch?vv=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "http://music.youtube.com/watch?v=dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_watch_tab_counts_only_for_the_playing_title() {
        let tab = "Song | YouTube Music\u{1f}https://music.youtube.com/watch?v=dQw4w9WgXcQ\n";
        assert_eq!(watch_tab_id(tab, "Song"), Some("dQw4w9WgXcQ"));
        assert_eq!(watch_tab_id(tab, "Other song"), None);
        assert_eq!(watch_tab_id(tab, ""), None);
        assert_eq!(watch_tab_id("", "Song"), None);
        let home = "Song | YouTube Music\u{1f}https://music.youtube.com/\n";
        assert_eq!(watch_tab_id(home, "Song"), None);
    }

    #[test]
    fn picture_urls_are_largest_first_on_the_youtube_cdn() {
        let urls: Vec<String> = youtube_picture_urls("dQw4w9WgXcQ").collect();
        assert_eq!(
            urls,
            [
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg",
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/sddefault.jpg",
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg",
            ]
        );
    }

    #[test]
    fn the_square_is_cut_from_the_picture_between_the_bars() {
        assert_eq!(square_in_picture(1280, 720), (280, 0, 720));
        assert_eq!(square_in_picture(640, 480), (140, 60, 360));
        assert_eq!(square_in_picture(480, 360), (105, 45, 270));
        assert_eq!(square_in_picture(500, 500), (0, 0, 500));
        assert_eq!(square_in_picture(300, 600), (0, 150, 300));
    }

    #[test]
    fn square_cover_gives_a_square_jpeg() {
        let picture = image::RgbImage::from_pixel(640, 480, image::Rgb([200, 30, 30]));
        let mut file = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(picture)
            .write_to(&mut file, ImageFormat::Jpeg)
            .unwrap();
        let cover = square_cover(file.get_ref()).unwrap();
        let decoded = image::load_from_memory(&cover).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (360, 360));
        assert!(square_cover(b"not a picture").is_none());
    }

    #[test]
    fn only_the_cover_cdns_are_fetched() {
        let stop = AtomicBool::new(true);
        assert!(fetch("https://example.com/x.jpg", &stop).is_none());
        assert!(fetch("file:///etc/hosts", &stop).is_none());
    }

    #[test]
    fn a_missing_cover_is_asked_again_a_few_times() {
        let now = Instant::now();
        let mut upgrade = Upgrade::default();
        assert!(upgrade.due(now));
        upgrade.record(false, now);
        assert!(!upgrade.due(now + RETRY / 2));
        assert!(upgrade.due(now + RETRY));
        for i in 1..u32::from(MAX_TRIES) {
            upgrade.record(false, now + RETRY * i);
        }
        assert!(!upgrade.due(now + RETRY * 100));
        let mut found = Upgrade::default();
        found.record(true, now);
        assert!(!found.due(now + RETRY * 100));
    }

    #[test]
    fn scripts_are_fixed_text() {
        assert!(SPOTIFY_ARTWORK_SCRIPT.ends_with("artwork url of current track"));
        assert!(MUSIC_ARTWORK_SCRIPT.ends_with("artwork 1 of current track"));
        for script in WATCH_TAB_SCRIPTS {
            assert_eq!(script.matches("every tab of w whose").count(), 1);
            assert!(script.contains("\"https://music.youtube.com/watch?\""));
        }
    }

    /// Needs the `YouTube Music` app or a tab on its player page, playing.
    #[test]
    #[ignore = "live: asks Chrome and fetches from i.ytimg.com"]
    fn live_youtube_music_cover() {
        let stop = AtomicBool::new(false);
        let output = subprocess::run(
            "/usr/bin/osascript",
            &["-e", WATCH_TAB_SCRIPTS[1]],
            FETCH_TIMEOUT,
            16 * 1024,
            &stop,
        )
        .map(|o| String::from_utf8_lossy(&o).into_owned())
        .unwrap();
        let (title, _) = output.split_once(super::super::SEPARATOR).unwrap();
        let title = super::super::without_site_suffix(title.trim()).to_string();
        let id = watch_tab_id(&output, &title).unwrap();
        let cover = youtube_picture_urls(id)
            .find_map(|url| fetch(&url, &stop))
            .and_then(|file| square_cover(&file))
            .unwrap();
        let decoded = image::load_from_memory(&cover).unwrap();
        println!("{id}: {} x {}", decoded.width(), decoded.height());
        assert_eq!(decoded.width(), decoded.height());
        assert!(decoded.width() >= 270);
    }
}
