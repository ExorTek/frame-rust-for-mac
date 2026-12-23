//! Distributed notifications that Music and Spotify post when the track or the player state
//! changes. They only wake the query thread; observing them needs no Automation permission.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use objc2_core_foundation::{
    CFDictionary, CFNotificationCenter, CFNotificationName, CFNotificationSuspensionBehavior,
    CFString,
};

const NAMES: [&str; 2] = [
    "com.apple.Music.playerInfo",
    "com.spotify.client.PlaybackStateChanged",
];

/// What a notification touches: the query thread's wake flag, and `notified`, which tells it to
/// ask the players again at once even if they failed before.
#[derive(Debug)]
pub struct Wake {
    pub query: Arc<(Mutex<bool>, Condvar)>,
    pub notified: Arc<AtomicBool>,
}

impl Wake {
    fn fire(&self) {
        self.notified.store(true, Ordering::Release);
        if let Ok(mut now) = self.query.0.lock() {
            *now = true;
            self.query.1.notify_all();
        }
    }
}

/// The observer registration; dropping it stops the notifications.
///
/// Notifications are delivered on the main run loop, which the desktop host pumps.
#[derive(Debug)]
pub struct PlayerNotifications {
    /// Owned; freed in `drop` after the observer is removed.
    wake: *mut Wake,
}

// SAFETY: `wake` is only read through shared references, and every field of `Wake` is `Sync`.
unsafe impl Send for PlayerNotifications {}
// SAFETY: as above; `PlayerNotifications` has no methods that touch `wake` besides `drop`.
unsafe impl Sync for PlayerNotifications {}

impl PlayerNotifications {
    /// Starts observing; `None` without a distributed notification center.
    pub fn start(wake: Wake) -> Option<Self> {
        let center = CFNotificationCenter::distributed_center()?;
        let wake = Box::into_raw(Box::new(wake));
        for name in NAMES {
            let name = CFString::from_static_str(name);
            // SAFETY: `wake` stays valid until `drop` removes this observer; `on_notification`
            // matches `CFNotificationCallback`. Delivered at once: an accessory app is never
            // active, so the default behaviour would hold every notification back.
            unsafe {
                center.add_observer(
                    wake.cast_const().cast(),
                    Some(on_notification),
                    Some(&name),
                    std::ptr::null(),
                    CFNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        Some(Self { wake })
    }
}

impl Drop for PlayerNotifications {
    fn drop(&mut self) {
        if let Some(center) = CFNotificationCenter::distributed_center() {
            // SAFETY: `wake` is the observer registered in `start`.
            unsafe { center.remove_every_observer(self.wake.cast_const().cast()) };
        }
        // SAFETY: `wake` came from `Box::into_raw` and the center no longer calls back with it.
        // Callbacks run on the main thread, like the monitor's owner, so none is in progress.
        drop(unsafe { Box::from_raw(self.wake) });
    }
}

unsafe extern "C-unwind" fn on_notification(
    _center: *mut CFNotificationCenter,
    observer: *mut c_void,
    _name: *const CFNotificationName,
    _object: *const c_void,
    _info: *const CFDictionary,
) {
    // SAFETY: `observer` is the `Wake` registered in `PlayerNotifications::start`, alive until
    // the observer is removed.
    if let Some(wake) = unsafe { observer.cast::<Wake>().as_ref() } {
        wake.fire();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_wakes_the_query_thread() {
        let wake = Wake {
            query: Arc::new((Mutex::new(false), Condvar::new())),
            notified: Arc::new(AtomicBool::new(false)),
        };
        wake.fire();
        assert!(*wake.query.0.lock().unwrap());
        assert!(wake.notified.load(Ordering::Acquire));
    }

    #[test]
    fn observing_starts_and_stops() {
        let wake = Wake {
            query: Arc::new((Mutex::new(false), Condvar::new())),
            notified: Arc::new(AtomicBool::new(false)),
        };
        drop(PlayerNotifications::start(wake));
    }
}
