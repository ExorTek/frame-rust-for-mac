//! One UI process per user: a locked file claims the role, a datagram socket wakes the owner.

use std::fs::{File, TryLockError};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::sync::Arc;

use crate::window::WakeHandle;

/// Holds the lock and the wake socket while the app runs.
pub struct SingleInstanceGuard {
    _lock: File,
    socket: WakeHandle,
}

impl SingleInstanceGuard {
    /// `Ok(None)` when another instance is running; it has then been asked to show its window.
    pub fn acquire() -> Result<Option<Self>, String> {
        let dir = frame_scene::macos_paths::app_support()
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
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Some(Self {
            _lock: lock,
            socket: Arc::new(socket),
        }))
    }

    /// Readable once per duplicate launch.
    #[must_use]
    pub fn activate_event(&self) -> WakeHandle {
        Arc::clone(&self.socket)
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
        let mut buf = [0_u8; 8];
        assert_eq!(first.activate_event().recv(&mut buf).expect("wake"), 4);
        drop(first);
        assert!(
            SingleInstanceGuard::acquire_in(&dir)
                .expect("reacquire")
                .is_some()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
