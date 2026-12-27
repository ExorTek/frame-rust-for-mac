//! Stop-after and replay of a macOS video wallpaper (#94): the macOS side of upstream's Windows
//! video loop in `main.rs`, built on the shared [`PlayLimit`].

use std::collections::HashMap;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use frame_video::VideoPlayer;

use crate::play_limit::{PlayLimit, Position, Step};

/// Line the manager writes to a worker's stdin when the replay shortcut is pressed. The manager
/// side is `REPLAY_LINE` in `crates/ui/src/macos/worker.rs`.
pub(crate) const REPLAY_LINE: &str = "frame-replay";

/// Set when the manager asked for a replay; taken by the video loop.
static REPLAY: AtomicBool = AtomicBool::new(false);

/// Reads the manager's lines from a worker's stdin until it closes (EOF or a read error, both
/// meaning the manager is gone). [`REPLAY_LINE`] sets `replay` and calls `wake`.
pub(crate) fn watch_lines(input: impl BufRead, replay: &AtomicBool, wake: impl Fn()) {
    for line in input.lines().map_while(Result::ok) {
        if line.trim() == REPLAY_LINE {
            replay.store(true, Ordering::Release);
            wake();
        }
    }
}

/// [`watch_lines`] on this process's stdin; returns when the manager is gone.
pub(crate) fn watch_stdin(wake: impl Fn()) {
    watch_lines(std::io::stdin().lock(), &REPLAY, wake);
}

/// Whether the manager asked for a replay since the last call.
pub(crate) fn take_replay() -> bool {
    REPLAY.swap(false, Ordering::AcqRel)
}

/// What one player should do on this poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Action {
    pause: bool,
    /// The time is up near the end of the file: stop looping and end on the last picture.
    stop_looping: bool,
}

/// The play limit of every player of one wallpaper, by display name.
#[derive(Debug)]
pub(crate) struct PlayStops {
    /// The wallpaper's `stop_after`: `None` loops, `0` plays once, else seconds.
    seconds: Option<u32>,
    limits: HashMap<String, PlayLimit>,
}

impl PlayStops {
    pub(crate) fn new(seconds: Option<u32>) -> Self {
        Self {
            seconds,
            limits: HashMap::new(),
        }
    }

    fn next(&mut self, name: &str, position: Position, paused: bool, now: Instant) -> Action {
        let Some(seconds) = self.seconds else {
            return Action {
                pause: paused,
                stop_looping: false,
            };
        };
        let step = self
            .limits
            .entry(name.to_string())
            .or_default()
            .update(seconds, now, paused, position);
        Action {
            pause: paused || step == Step::Stop,
            stop_looping: step == Step::PlayToEnd,
        }
    }

    /// Whether the player of display `name` should be paused: `paused` by the pause rules, or
    /// stopped on its last picture.
    pub(crate) fn step(&mut self, name: &str, player: &VideoPlayer, paused: bool) -> bool {
        if self.seconds.is_none() {
            return paused;
        }
        let position = Position {
            at_end: player.eof_reached(),
            secs: player.position_secs(),
            length: player.duration_secs(),
        };
        let action = self.next(name, position, paused, Instant::now());
        if action.stop_looping
            && let Err(err) = player.set_looping(false)
        {
            eprintln!("Play limit warning on {name}: {err}");
        }
        action.pause
    }

    /// Plays every player from the start again. Without a limit there is nothing to replay.
    pub(crate) fn replay<'a>(
        &mut self,
        players: impl IntoIterator<Item = (&'a str, &'a mut VideoPlayer)>,
    ) {
        if self.seconds.is_none() {
            return;
        }
        for (name, player) in players {
            let again = player
                .set_looping(self.seconds != Some(0))
                .and_then(|()| player.rewind());
            if let Err(err) = again {
                eprintln!("Replay warning on {name}: {err}");
            }
        }
        self.limits.clear();
    }

    /// Starts the count again for a new player, or forgets a display that is gone.
    pub(crate) fn forget(&mut self, name: &str) {
        self.limits.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Duration;

    use super::*;

    fn at(secs: f64, at_end: bool) -> Position {
        Position {
            at_end,
            secs: Some(secs),
            length: Some(60.0),
        }
    }

    #[test]
    fn only_the_replay_line_asks_for_a_replay() {
        let replay = AtomicBool::new(false);
        let woken = std::cell::Cell::new(0);
        watch_lines(Cursor::new("hello\n\n"), &replay, || {
            woken.set(woken.get() + 1)
        });
        assert!(!replay.load(Ordering::Acquire));
        watch_lines(
            Cursor::new(format!("{REPLAY_LINE}\n{REPLAY_LINE}\r\n")),
            &replay,
            || woken.set(woken.get() + 1),
        );
        assert!(replay.load(Ordering::Acquire));
        assert_eq!(woken.get(), 2);
    }

    #[test]
    fn without_a_limit_only_the_pause_rules_pause() {
        let mut stops = PlayStops::new(None);
        let now = Instant::now();
        for paused in [false, true] {
            let action = stops.next("a", at(59.0, true), paused, now);
            assert_eq!(action.pause, paused);
            assert!(!action.stop_looping);
        }
        assert!(stops.limits.is_empty());
    }

    #[test]
    fn a_stopped_video_stays_paused_until_a_replay() {
        let mut stops = PlayStops::new(Some(5));
        let t0 = Instant::now();
        let t = |secs| t0 + Duration::from_secs(secs);
        assert!(!stops.next("a", at(0.0, false), false, t(0)).pause);
        // Display `b` keeps its own count.
        assert!(!stops.next("b", at(0.0, false), false, t(4)).pause);
        assert!(stops.next("a", at(5.0, false), false, t(5)).pause);
        assert!(stops.next("a", at(5.0, false), false, t(30)).pause);
        assert!(!stops.next("b", at(1.0, false), false, t(5)).pause);
        // What `replay` does after rewinding the players.
        stops.limits.clear();
        assert!(!stops.next("a", at(0.0, false), false, t(31)).pause);
        assert!(!stops.next("a", at(1.0, false), false, t(32)).pause);
    }

    #[test]
    fn near_the_end_it_plays_to_the_last_picture() {
        let mut stops = PlayStops::new(Some(5));
        let t0 = Instant::now();
        let t = |secs| t0 + Duration::from_secs(secs);
        stops.next("a", at(54.0, false), false, t(0));
        let action = stops.next("a", at(59.0, false), false, t(5));
        assert_eq!(
            action,
            Action {
                pause: false,
                stop_looping: true
            }
        );
        assert!(stops.next("a", at(60.0, true), false, t(6)).pause);
        stops.forget("a");
        assert!(!stops.next("a", at(0.0, false), false, t(7)).pause);
    }
}
