//! Recently shown wallpapers for the tray menu, newest first, kept in `recents.json` beside
//! the settings file.

use std::path::{Path, PathBuf};

use frame_scene::normalize_wallpaper_key;

/// Most wallpapers the panel lists.
pub(crate) const MAX_RECENTS: usize = 10;

/// The list and the file it is saved to.
pub(crate) struct Recents {
    paths: Vec<PathBuf>,
    file: PathBuf,
}

impl Recents {
    /// Reads `file`; a missing or unreadable file gives an empty list. Wallpapers that are gone
    /// are left out.
    pub(crate) fn load(file: PathBuf) -> Self {
        let mut paths: Vec<PathBuf> = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        paths.retain(|p| p.exists());
        paths.truncate(MAX_RECENTS + 1);
        Self { paths, file }
    }

    /// Newest first.
    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Puts `path` first and saves the list when it changed.
    pub(crate) fn push(&mut self, path: &Path) {
        if push_recent(&mut self.paths, path, MAX_RECENTS + 1)
            && let Err(err) = self.save()
        {
            tracing::warn!("could not save recent wallpapers: {err}");
        }
    }

    fn save(&self) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(&self.paths).map_err(|e| e.to_string())?;
        std::fs::write(&self.file, json).map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

/// Moves or adds `path` to the front of `paths` (the same wallpaper once, whatever its spelling)
/// and keeps at most `cap`; whether the list changed.
fn push_recent(paths: &mut Vec<PathBuf>, path: &Path, cap: usize) -> bool {
    let key = normalize_wallpaper_key(path);
    if paths
        .first()
        .is_some_and(|first| normalize_wallpaper_key(first) == key)
    {
        return false;
    }
    paths.retain(|p| normalize_wallpaper_key(p) != key);
    paths.insert(0, path.to_path_buf());
    paths.truncate(cap);
    true
}

/// The recents the menu lists: all but the wallpaper on screen now (the current one is the
/// list's front, kept for "Previous"), at most [`MAX_RECENTS`].
pub(crate) fn menu_recents(paths: &[PathBuf], current: Option<&Path>) -> Vec<PathBuf> {
    let current = current.map(normalize_wallpaper_key);
    paths
        .iter()
        .filter(|p| current.as_ref() != Some(&normalize_wallpaper_key(p)))
        .take(MAX_RECENTS)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| PathBuf::from(format!("/w/{n}")))
            .collect()
    }

    #[test]
    fn the_newest_comes_first_once() {
        let mut list = paths(&["a", "b", "c"]);
        assert!(push_recent(&mut list, Path::new("/w/c"), 10));
        assert_eq!(list, paths(&["c", "a", "b"]));
        assert!(!push_recent(&mut list, Path::new("/w/c"), 10));
        assert!(!push_recent(&mut list, Path::new("/w/c/"), 10));
        assert_eq!(list, paths(&["c", "a", "b"]));
    }

    #[test]
    fn the_list_keeps_the_cap() {
        let mut list = Vec::new();
        for i in 0..15 {
            push_recent(&mut list, &PathBuf::from(format!("/w/{i}")), 11);
        }
        assert_eq!(list.len(), 11);
        assert_eq!(list[0], PathBuf::from("/w/14"));
        assert_eq!(list[10], PathBuf::from("/w/4"));
    }

    #[test]
    fn the_menu_leaves_out_the_current_wallpaper() {
        let list = paths(&["c", "a", "b"]);
        assert_eq!(
            menu_recents(&list, Some(Path::new("/w/c"))),
            paths(&["a", "b"])
        );
        assert_eq!(menu_recents(&list, None), list);
        let long: Vec<_> = (0..12).map(|i| PathBuf::from(format!("/w/{i}"))).collect();
        assert_eq!(menu_recents(&long, None).len(), MAX_RECENTS);
    }

    #[test]
    fn the_list_survives_a_restart_without_missing_wallpapers() {
        // `SystemTime`'s Debug text has `:`, which Windows refuses in a file name.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("frame-recents-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (kept, gone) = (dir.join("kept"), dir.join("gone"));
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::create_dir_all(&gone).unwrap();
        let file = dir.join("recents.json");

        let mut recents = Recents::load(file.clone());
        assert!(recents.paths().is_empty());
        recents.push(&kept);
        recents.push(&gone);
        std::fs::remove_dir(&gone).unwrap();

        let again = Recents::load(file);
        assert_eq!(again.paths(), [kept]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_file_gives_an_empty_list() {
        let dir = std::env::temp_dir().join(format!("frame-recents-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("recents.json");
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(Recents::load(file).paths().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
