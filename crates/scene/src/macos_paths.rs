//! macOS per-user directories (`~/Library/...`).

use std::path::PathBuf;

fn library() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .map(|home| home.join("Library"))
}

/// `~/Library/Application Support`: settings, catalog and downloads.
#[must_use]
pub fn app_support() -> Option<PathBuf> {
    library().map(|l| l.join("Application Support"))
}

/// `~/Library/Logs`.
#[must_use]
pub fn logs() -> Option<PathBuf> {
    library().map(|l| l.join("Logs"))
}

/// `~/Library/Caches`: thumbnails and web view data.
#[must_use]
pub fn caches() -> Option<PathBuf> {
    library().map(|l| l.join("Caches"))
}

/// `~/Library/Application Support/frame-rust/steam`: the Steam-style library that the
/// manager fills through DepotDownloader (`steamapps/workshop/content/431960`,
/// `steamapps/common/wallpaper_engine`).
#[must_use]
pub fn frame_steam_root() -> Option<PathBuf> {
    app_support().map(|a| a.join("frame-rust").join("steam"))
}

/// Steam roots checked on macOS: the manager's own DepotDownloader library first, then the
/// Steam for Mac client folder.
pub(crate) fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    roots.extend(frame_steam_root());
    roots.extend(app_support().map(|a| a.join("Steam")));
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_roots_start_with_the_frame_library() {
        let roots = steam_roots();
        assert_eq!(roots.first(), frame_steam_root().as_ref());
        assert!(roots[0].ends_with("Library/Application Support/frame-rust/steam"));
        assert!(roots[1].ends_with("Library/Application Support/Steam"));
    }

    #[test]
    fn settings_live_under_application_support() {
        let path = crate::AppSettings::default_path();
        assert!(path.is_absolute(), "{}", path.display());
        assert!(path.ends_with("Library/Application Support/frame-rust/settings.json"));
        assert!(logs().is_some_and(|p| p.ends_with("Library/Logs")));
        assert!(caches().is_some_and(|p| p.ends_with("Library/Caches")));
    }
}
