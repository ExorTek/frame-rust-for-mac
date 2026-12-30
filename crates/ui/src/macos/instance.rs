//! One UI process per user: a locked file claims the role, a datagram socket wakes the owner.

use std::fs::{File, TryLockError};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::window::WakeHandle;

/// Holds the lock while the app runs; a thread waits on the wake socket.
pub struct SingleInstanceGuard {
    _lock: File,
    activated: WakeHandle,
}

impl SingleInstanceGuard {
    /// `Ok(None)` when another instance is running; it has then been asked to show its window.
    pub fn acquire() -> Result<Option<Self>, String> {
        let dir = frame_scene::macos::paths::app_support()
            .ok_or("HOME is not set")?
            .join("frame-rust");
        Self::acquire_in(&dir)
    }

    /// [`Self::acquire`] with the lock and socket in `dir`.
    pub fn acquire_in(dir: &Path) -> Result<Option<Self>, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let lock = File::create(dir.join("ui.lock")).map_err(|e| e.to_string())?;
        let socket_path = dir.join("ui.sock");
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                if let Ok(sender) = UnixDatagram::unbound() {
                    let _ = sender.send_to(b"show", &socket_path);
                }
                return Ok(None);
            }
            Err(TryLockError::Error(e)) => return Err(e.to_string()),
        }
        // The lock is ours, so a leftover socket file is stale.
        let _ = std::fs::remove_file(&socket_path);
        let socket = UnixDatagram::bind(&socket_path).map_err(|e| e.to_string())?;
        let activated: WakeHandle = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&activated);
        // A blocking read costs no wake-ups; the loop is woken only by a launch (REPORT PERF-13).
        std::thread::Builder::new()
            .name("frame-ui-instance".into())
            .spawn(move || {
                let mut buf = [0_u8; 8];
                while socket.recv(&mut buf).is_ok() {
                    flag.store(true, Ordering::Release);
                    crate::window::wake_main_loop();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Some(Self {
            _lock: lock,
            activated,
        }))
    }

    /// Set once per duplicate launch; the loop clears it.
    #[must_use]
    pub fn activate_event(&self) -> WakeHandle {
        Arc::clone(&self.activated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_instance_wakes_the_first_and_leaves() {
        // Short on purpose: a Unix socket path is limited to about 100 bytes.
        let dir = std::env::temp_dir().join(format!("fr-si-{}", std::process::id()));
        let first = SingleInstanceGuard::acquire_in(&dir)
            .expect("acquire")
            .expect("primary");
        assert!(
            SingleInstanceGuard::acquire_in(&dir)
                .expect("second")
                .is_none()
        );
        let activated = first.activate_event();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !activated.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(activated.load(Ordering::Acquire), "wake");
        drop(first);
        // A process that another test forks holds the lock's descriptor until it execs, so the
        // lock can stay taken for a moment after the drop.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let reacquired = loop {
            let guard = SingleInstanceGuard::acquire_in(&dir).expect("reacquire");
            if guard.is_some() || std::time::Instant::now() >= deadline {
                break guard;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(reacquired.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
