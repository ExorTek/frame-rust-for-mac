//! Fork-owned `project.json` hardening (ADR 0009): size cap and symlink confinement.
//! `project.rs` calls in through small hooks and re-exports the public items.

#[cfg(target_os = "macos")]
use std::fs;
#[cfg(target_os = "macos")]
use std::io::Read;
use std::path::Path;

#[cfg(target_os = "macos")]
use crate::project::{ProjectError, Result};

/// Largest `project.json` that is read. Real files are a few KB, up to a few hundred KB.
pub const MAX_PROJECT_JSON_BYTES: u64 = 4 * 1024 * 1024;

/// Whether the existing `path`, with every symlink resolved, is inside `root`. False when `path`
/// cannot be resolved. When `root` itself cannot be resolved (some RAM, network or FUSE drives),
/// only a symlink at `path` is refused, so such drives keep working.
#[must_use]
pub fn is_inside_dir(root: &Path, path: &Path) -> bool {
    match (root.canonicalize(), path.canonicalize()) {
        (Ok(root), Ok(path)) => path.starts_with(root),
        (Err(_), _) => !path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink()),
        (Ok(_), Err(_)) => false,
    }
}

/// Opens `path` for reading only if the file that was opened is the one [`is_inside_dir`] would
/// accept. Closes the gap between checking a path and reading it: a file swapped for a symlink
/// that leads out of `root` after the check is refused, because the opened file's `(dev, ino)`
/// no longer matches the canonical path inside `root`. When `root` cannot be canonicalized, only
/// a symlink at `path` is refused, as in [`is_inside_dir`].
///
/// Not covered: a parent folder swapped for a symlink between the canonicalization and the
/// metadata read, and a hard link inside `root` to a file outside it (as in [`is_inside_dir`]).
///
/// # Errors
///
/// The error of opening `path`, or `PermissionDenied` when the opened file is not the one inside
/// `root`.
#[cfg(target_os = "macos")]
pub fn open_inside_dir(root: &Path, path: &Path) -> std::io::Result<fs::File> {
    let file = fs::File::open(path)?;
    check_opened(root, path, &file.metadata()?)?;
    Ok(file)
}

/// Reads the whole file at `path` through [`open_inside_dir`].
///
/// # Errors
///
/// See [`open_inside_dir`]; also any read error.
#[cfg(target_os = "macos")]
pub fn read_inside_dir(root: &Path, path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_inside_dir(root, path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether `opened` is the file at `path` with every symlink resolved, and that file is inside
/// `root`.
#[cfg(target_os = "macos")]
fn check_opened(root: &Path, path: &Path, opened: &fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let expected = match root.canonicalize() {
        Ok(root) => {
            let canonical = path.canonicalize()?;
            // `canonical` has no symlinks; one swapped in as its last part is not followed.
            canonical
                .starts_with(&root)
                .then(|| canonical.symlink_metadata())
        }
        // A symlink's own metadata never matches the file it leads to.
        Err(_) => Some(path.symlink_metadata()),
    }
    .transpose()?;
    if expected.is_some_and(|e| (e.dev(), e.ino()) == (opened.dev(), opened.ino())) {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("`{}` leaves the wallpaper folder", path.display()),
        ))
    }
}

/// Reads `<dir>/project.json` for [`crate::WallpaperProject::load_from_dir`].
///
/// # Errors
///
/// `TooLarge` over [`MAX_PROJECT_JSON_BYTES`], otherwise `Io`.
#[cfg(target_os = "macos")]
pub(crate) fn read_project_json(dir: &Path, path: &Path) -> Result<String> {
    // The file is checked after it is opened, so it cannot be swapped after the check.
    let read = open_inside_dir(dir, path).and_then(|file| {
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let mut content = String::new();
        // One byte over the cap is read, so a file that grows after a size check is caught.
        file.take(MAX_PROJECT_JSON_BYTES + 1)
            .read_to_string(&mut content)?;
        if content.len() as u64 > MAX_PROJECT_JSON_BYTES {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        Ok(content)
    });
    match read {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == std::io::ErrorKind::FileTooLarge => Err(ProjectError::TooLarge {
            path: path.to_path_buf(),
        }),
        Err(source) => Err(ProjectError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Refuses an entry `path` whose symlinks lead out of the wallpaper folder. A missing path
/// passes, so the caller reports it as missing.
///
/// # Errors
///
/// `InvalidEntryPath(file)` when `path` leaves `project_dir`.
#[cfg(target_os = "macos")]
pub(crate) fn check_entry(project_dir: &Path, path: &Path, file: &str) -> Result<()> {
    if path.exists() && !is_inside_dir(project_dir, path) {
        return Err(ProjectError::InvalidEntryPath(file.to_string()));
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::project::WallpaperProject;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("frame-project-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_oversized_project_json_is_refused() {
        let dir = temp_dir("oversized");
        let mut body = br#"{ "title": "Big", "type": "video", "file": "a.mp4", "pad": ""#.to_vec();
        body.resize(MAX_PROJECT_JSON_BYTES as usize, b' ');
        body.extend_from_slice(b"\"}");
        fs::write(dir.join("project.json"), &body).unwrap();
        fs::write(dir.join("index.html"), "<html></html>").unwrap();
        let loaded = WallpaperProject::load_from_dir(&dir);
        let inferred = WallpaperProject::load_or_infer_from_dir(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(loaded, Err(ProjectError::TooLarge { .. })));
        // The folder contents still say what the wallpaper is.
        assert_eq!(inferred.map(|p| p.file), Some("index.html".to_string()));
    }

    #[test]
    fn a_project_json_at_the_cap_loads() {
        let dir = temp_dir("at-cap");
        let mut body = br#"{ "title": "Edge", "type": "video", "file": "a.mp4" }"#.to_vec();
        body.resize(MAX_PROJECT_JSON_BYTES as usize, b' ');
        fs::write(dir.join("project.json"), &body).unwrap();
        let loaded = WallpaperProject::load_from_dir(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(loaded.unwrap().title, "Edge");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_that_leave_the_wallpaper_folder_are_refused() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("symlink");
        let dir = root.join("item");
        fs::create_dir_all(&dir).unwrap();
        fs::write(root.join("secret.mp4"), "x").unwrap();
        fs::write(dir.join("inside.mp4"), "x").unwrap();
        symlink(root.join("secret.mp4"), dir.join("out.mp4")).unwrap();
        symlink(dir.join("inside.mp4"), dir.join("in.mp4")).unwrap();
        let entry = |file: &str| {
            WallpaperProject::parse_str(&format!(r#"{{"type":"video","file":"{file}"}}"#))
                .unwrap()
                .resolve_entry_path(&dir)
        };
        let out = entry("out.mp4");
        let inside = entry("in.mp4");
        let missing = entry("missing.mp4");

        let outside_json = root.join("other.json");
        fs::write(
            &outside_json,
            r#"{"title":"Other","type":"video","file":"a.mp4"}"#,
        )
        .unwrap();
        symlink(&outside_json, dir.join("project.json")).unwrap();
        let loaded = WallpaperProject::load_from_dir(&dir);
        fs::remove_dir_all(&root).unwrap();

        assert!(matches!(out, Err(ProjectError::InvalidEntryPath(_))));
        assert_eq!(inside.unwrap(), dir.join("in.mp4"));
        // A missing entry keeps its path, so the caller reports it as missing.
        assert_eq!(missing.unwrap(), dir.join("missing.mp4"));
        assert!(loaded.is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_is_opened_only_inside_the_folder() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("open-inside");
        let dir = root.join("item");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(root.join("secret.tex"), "secret").unwrap();
        fs::write(dir.join("sub/a.tex"), "inside").unwrap();
        symlink(dir.join("sub/a.tex"), dir.join("in.tex")).unwrap();
        symlink(root.join("secret.tex"), dir.join("out.tex")).unwrap();
        symlink(&root, dir.join("up")).unwrap();

        let inside = read_inside_dir(&dir, &dir.join("sub/a.tex"));
        let linked_in = read_inside_dir(&dir, &dir.join("in.tex"));
        let linked_out = read_inside_dir(&dir, &dir.join("out.tex"));
        let dir_out = read_inside_dir(&dir, &dir.join("up/secret.tex"));
        let missing = read_inside_dir(&dir, &dir.join("missing.tex"));
        // A swap between the check and the read: the opened file is the one outside, while the
        // path, checked afterwards, is a plain file inside.
        let opened = fs::metadata(root.join("secret.tex")).unwrap();
        let swapped = check_opened(&dir, &dir.join("sub/a.tex"), &opened);
        let same = check_opened(
            &dir,
            &dir.join("sub/a.tex"),
            &fs::metadata(dir.join("sub/a.tex")).unwrap(),
        );
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(inside.unwrap(), b"inside");
        assert_eq!(linked_in.unwrap(), b"inside");
        let denied = std::io::ErrorKind::PermissionDenied;
        assert_eq!(linked_out.unwrap_err().kind(), denied);
        assert_eq!(dir_out.unwrap_err().kind(), denied);
        assert_eq!(missing.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(swapped.unwrap_err().kind(), denied);
        assert!(same.is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_root_that_cannot_be_resolved_refuses_only_symlinks() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("open-unresolved");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.tex"), "a").unwrap();
        symlink(root.join("a.tex"), root.join("link.tex")).unwrap();
        let gone = root.join("gone");
        let plain = check_opened(
            &gone,
            &root.join("a.tex"),
            &fs::metadata(root.join("a.tex")).unwrap(),
        );
        let link = check_opened(
            &gone,
            &root.join("link.tex"),
            &fs::metadata(root.join("a.tex")).unwrap(),
        );
        fs::remove_dir_all(&root).unwrap();
        assert!(plain.is_ok());
        assert!(link.is_err());
    }
}
