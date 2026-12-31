//! Live worker changes. One stdin reader handles both sound and manual pause.

use std::io::BufRead;
use std::sync::mpsc::{Receiver, Sender, channel};

use frame_scene::{LIVE_CHANGES_FLAG, WallpaperSound, WorkerChange};

use crate::has_flag;

/// The changes the worker loop has not taken yet.
pub(crate) struct LiveSound(Option<Receiver<WallpaperSound>>);

impl LiveSound {
    /// Listens on stdin when the manager says that it writes there; a worker run from a terminal
    /// leaves it alone. This starts a thread, so the environment has to be set up by now.
    pub(crate) fn start(flags: &[String]) -> Self {
        Self(has_flag(flags, LIVE_CHANGES_FLAG).then(|| {
            let (sender, changes) = channel();
            std::thread::spawn(move || pass_on(std::io::stdin().lock(), &sender));
            changes
        }))
    }

    /// The latest change since the last call. Call it on every pass of the worker loop.
    pub(crate) fn take(&self) -> Option<WallpaperSound> {
        self.0.as_ref()?.try_iter().last()
    }
}

/// Forward sound to the player and pause to the host, even for workers without sound.
fn pass_on(lines: impl BufRead, sender: &Sender<WallpaperSound>) {
    for line in lines.split(b'\n').map_while(Result::ok) {
        match WorkerChange::parse_line(&line) {
            Some(WorkerChange::Sound(sound)) if sender.send(sound).is_err() => return,
            #[cfg(target_os = "linux")]
            Some(WorkerChange::Pause(paused)) => {
                frame_desktop_host::DesktopHost::set_manual_pause(paused);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_gets_the_latest_change_once() {
        let (sender, changes) = channel();
        let live = LiveSound(Some(changes));
        assert_eq!(live.take(), None);
        let lines = b"{\"sound\":{\"volume\":80,\"muted\":false}}\n\
                      something newer\n\xff\n\
                      {\"sound\":{\"volume\":30,\"muted\":true}}\n";
        pass_on(lines.as_slice(), &sender);
        let latest = WallpaperSound {
            volume: 30,
            muted: true,
        };
        assert_eq!(live.take(), Some(latest));
        assert_eq!(live.take(), None);
        // The manager is gone: the wallpaper keeps playing as it is.
        drop(sender);
        assert_eq!(live.take(), None);
    }

    #[test]
    fn a_worker_run_by_hand_does_not_listen() {
        assert!(LiveSound::start(&["--unmute".to_string()]).0.is_none());
    }
}
