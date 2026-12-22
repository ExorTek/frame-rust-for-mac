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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_live_under_application_support() {
        let path = crate::AppSettings::default_path();
        assert!(path.is_absolute(), "{}", path.display());
        assert!(path.ends_with("Library/Application Support/frame-rust/settings.json"));
        assert!(logs().is_some_and(|p| p.ends_with("Library/Logs")));
        assert!(caches().is_some_and(|p| p.ends_with("Library/Caches")));
    }
}
