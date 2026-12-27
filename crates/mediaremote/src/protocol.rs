//! The pipe format between the library and the worker.
//!
//! Each change is one line, fields split by [`SEPARATOR`]:
//! `np1␟state␟title␟artist␟album␟duration␟position␟bundle id␟parent bundle id␟pid␟app name␟artwork
//! id␟artwork hex`. The cover goes out only when its id changes; an empty hex field keeps the last
//! one. Commands go the other way, one [`Command`] word per line.

use std::fmt::Write as _;

/// Field separator (ASCII unit separator). Text fields never contain it.
pub const SEPARATOR: char = '\u{1f}';
/// First field of every line; a new format gets a new tag.
pub const TAG: &str = "np1";
/// The largest cover sent, before hex.
pub const MAX_ARTWORK_BYTES: usize = 4 * 1024 * 1024;
/// The longest line: the cover as hex and the text fields.
pub const MAX_LINE_BYTES: usize = MAX_ARTWORK_BYTES * 2 + 64 * 1024;
/// Text fields are cut to this many characters.
pub const MAX_TEXT_CHARS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    /// No app is playing or holds a paused track.
    #[default]
    None,
    Playing,
    Paused,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Playing => "playing",
            Self::Paused => "paused",
        }
    }
}

/// What the now playing app reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NowPlaying {
    pub state: State,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds; 0 when unknown.
    pub duration: f64,
    /// Seconds, at the time the line was written.
    pub position: f64,
    /// The app that plays, such as `com.spotify.client` or a browser's web app.
    pub bundle_id: String,
    pub parent_bundle_id: String,
    pub pid: i32,
    /// The app's name as the Dock shows it, such as `YouTube Music` for an installed web app.
    pub app_name: String,
    /// Changes when the cover changes; empty when the track has none.
    pub artwork_id: String,
    /// Cover bytes, only on the line where `artwork_id` changed.
    pub artwork: Option<Vec<u8>>,
}

impl NowPlaying {
    /// The line for this state, without the newline.
    #[must_use]
    pub fn to_line(&self) -> String {
        let mut line = String::from(TAG);
        let mut push = |field: &str| {
            line.push(SEPARATOR);
            line.push_str(field);
        };
        push(self.state.as_str());
        push(&clean(&self.title));
        push(&clean(&self.artist));
        push(&clean(&self.album));
        push(&number(self.duration));
        push(&number(self.position));
        push(&clean(&self.bundle_id));
        push(&clean(&self.parent_bundle_id));
        push(&self.pid.max(0).to_string());
        push(&clean(&self.app_name));
        push(&clean(&self.artwork_id));
        let artwork = self
            .artwork
            .as_deref()
            .filter(|bytes| bytes.len() <= MAX_ARTWORK_BYTES)
            .map(hex)
            .unwrap_or_default();
        push(&artwork);
        line
    }

    /// Reads a line written by [`Self::to_line`]; `None` for anything else.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let fields: Vec<&str> = line.split(SEPARATOR).collect();
        let [
            TAG,
            state,
            title,
            artist,
            album,
            duration,
            position,
            bundle_id,
            parent_bundle_id,
            pid,
            app_name,
            artwork_id,
            artwork,
        ] = fields[..]
        else {
            return None;
        };
        let state = match state {
            "none" => State::None,
            "playing" => State::Playing,
            "paused" => State::Paused,
            _ => return None,
        };
        let artwork = if artwork.is_empty() {
            None
        } else {
            Some(unhex(artwork).filter(|bytes| bytes.len() <= MAX_ARTWORK_BYTES)?)
        };
        Some(Self {
            state,
            title: clean(title),
            artist: clean(artist),
            album: clean(album),
            duration: seconds(duration),
            position: seconds(position),
            bundle_id: clean(bundle_id),
            parent_bundle_id: clean(parent_bundle_id),
            pid: pid.parse().unwrap_or(0),
            app_name: clean(app_name),
            artwork_id: clean(artwork_id),
            artwork,
        })
    }
}

/// A transport command for the now playing app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
}

impl Command {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Toggle => "toggle",
            Self::Next => "next",
            Self::Previous => "previous",
        }
    }

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word.trim() {
            "play" => Self::Play,
            "pause" => Self::Pause,
            "toggle" => Self::Toggle,
            "next" => Self::Next,
            "previous" => Self::Previous,
            _ => return None,
        })
    }
}

/// `text` without control characters (the separator and newlines among them), cut to
/// [`MAX_TEXT_CHARS`].
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT_CHARS)
        .collect()
}

fn number(value: f64) -> String {
    if value.is_finite() && value > 0.0 {
        format!("{value:.3}")
    } else {
        "0".to_string()
    }
}

fn seconds(text: &str) -> f64 {
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |c: u8| char::from(c).to_digit(16);
            Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NowPlaying {
        NowPlaying {
            state: State::Playing,
            title: "Kazılı Kuyum".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration: 208.628,
            position: 12.5,
            bundle_id: "com.google.Chrome.app.abc".to_string(),
            parent_bundle_id: String::new(),
            pid: 42,
            app_name: "YouTube Music".to_string(),
            artwork_id: "7e36".to_string(),
            artwork: Some(vec![0xff, 0xd8, 0x00, 0x7f]),
        }
    }

    #[test]
    fn a_line_reads_back() {
        let line = sample().to_line();
        assert!(!line.contains('\n'));
        assert_eq!(NowPlaying::parse(&format!("{line}\n")), Some(sample()));
    }

    #[test]
    fn separators_and_newlines_in_text_become_spaces() {
        let mut np = sample();
        np.title = "A\u{1f}B\nC \"q\"".to_string();
        let back = NowPlaying::parse(&np.to_line()).unwrap();
        assert_eq!(back.title, "A B C \"q\"");
    }

    #[test]
    fn long_text_is_cut() {
        let mut np = sample();
        np.artist = "x".repeat(MAX_TEXT_CHARS + 10);
        let back = NowPlaying::parse(&np.to_line()).unwrap();
        assert_eq!(back.artist.chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn a_cover_over_the_cap_is_not_sent() {
        let mut np = sample();
        np.artwork = Some(vec![0; MAX_ARTWORK_BYTES + 1]);
        let back = NowPlaying::parse(&np.to_line()).unwrap();
        assert_eq!(back.artwork, None);
        assert_eq!(back.artwork_id, "7e36");
    }

    #[test]
    fn missing_fields_bad_hex_and_other_tags_are_rejected() {
        assert_eq!(NowPlaying::parse(""), None);
        assert_eq!(NowPlaying::parse("np1\u{1f}playing\u{1f}t"), None);
        let line = sample().to_line();
        assert_eq!(NowPlaying::parse(&line.replacen("np1", "np2", 1)), None);
        assert_eq!(NowPlaying::parse(&format!("{line}0")), None);
        assert_eq!(NowPlaying::parse(&format!("{line}zz")), None);
        assert_eq!(
            NowPlaying::parse(&line.replacen("playing", "loud", 1)),
            None
        );
    }

    #[test]
    fn bad_numbers_read_as_zero() {
        let mut np = sample();
        np.duration = f64::NAN;
        np.position = -3.0;
        let back = NowPlaying::parse(&np.to_line()).unwrap();
        assert_eq!((back.duration, back.position), (0.0, 0.0));
    }

    #[test]
    fn commands_read_back() {
        for command in [
            Command::Play,
            Command::Pause,
            Command::Toggle,
            Command::Next,
            Command::Previous,
        ] {
            assert_eq!(Command::parse(command.as_str()), Some(command));
        }
        assert_eq!(Command::parse("rm"), None);
    }
}
