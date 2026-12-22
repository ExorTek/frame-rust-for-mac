//! macOS stand-ins for the Win32 objects the supervisor uses.
//!
//! The "named event" is an in-process flag set when the worker prints `frame-ready`. There is no
//! Job Object: each worker holds a pipe on stdin and exits when the UI's end closes.

use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Line a worker prints once its first frame is up.
pub(crate) const READY_LINE: &str = "frame-ready";

type Events = HashMap<String, Arc<AtomicBool>>;

static EVENTS: Mutex<Option<Events>> = Mutex::new(None);

fn with_events<R>(f: impl FnOnce(&mut Events) -> R) -> R {
    let mut guard = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_default())
}

/// Marks the event `name` as signaled, if it still exists.
pub(crate) fn signal(name: &str) {
    with_events(|events| {
        if let Some(flag) = events.get(name) {
            flag.store(true, Ordering::Release);
        }
    });
}

/// A flag registered under a name until dropped.
pub(crate) struct OwnedNamedEvent {
    name: String,
    flag: Arc<AtomicBool>,
}

impl OwnedNamedEvent {
    pub(crate) fn create(name: &str) -> Option<Self> {
        let flag = Arc::new(AtomicBool::new(false));
        with_events(|events| events.insert(name.to_string(), Arc::clone(&flag)));
        Some(Self {
            name: name.to_string(),
            flag,
        })
    }

    pub(crate) fn is_signaled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

impl Drop for OwnedNamedEvent {
    fn drop(&mut self) {
        with_events(|events| events.remove(&self.name));
    }
}

/// Child cleanup is the pipe's job; this only keeps the call sites identical.
pub(crate) struct OwnedJobObject;

impl OwnedJobObject {
    pub(crate) fn new_kill_on_close() -> Result<Self, String> {
        Ok(Self)
    }

    pub(crate) fn assign(&self, _child: &Child) {}
}

impl Drop for OwnedJobObject {
    // Present so that explicit `drop` calls mean the same on every platform.
    fn drop(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_reaches_only_its_own_live_event() {
        let first = OwnedNamedEvent::create("test-ready-1").expect("first");
        let second = OwnedNamedEvent::create("test-ready-2").expect("second");
        signal("test-ready-1");
        assert!(first.is_signaled());
        assert!(!second.is_signaled());
        drop(second);
        // A late line from a worker whose event is gone is ignored.
        signal("test-ready-2");
    }
}
