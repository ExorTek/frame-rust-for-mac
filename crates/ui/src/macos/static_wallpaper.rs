//! Still-image sync of the desktop and lock screen is Windows-only. macOS keeps the same API so the
//! supervisor stays shared; the settings that call it are hidden by `platform.css`.

use std::path::PathBuf;

use frame_scene::AppSettings;

pub struct StaticWallpaperSyncer;

impl StaticWallpaperSyncer {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[allow(clippy::unused_self, clippy::needless_pass_by_value)]
    pub fn schedule_apply(
        &self,
        _monitor_key: &str,
        _wallpaper_path: PathBuf,
        _worker_exe: PathBuf,
        _settings: &AppSettings,
        _update_lockscreen: bool,
    ) {
    }

    #[allow(clippy::unused_self)]
    pub const fn schedule_restore_desktop(&self) {}

    #[allow(clippy::unused_self)]
    pub const fn schedule_restore_lockscreen(&self) {}
}

impl Default for StaticWallpaperSyncer {
    fn default() -> Self {
        Self::new()
    }
}
