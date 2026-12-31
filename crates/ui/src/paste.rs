//! Pictures pasted from the clipboard. The page hands over the file the browser made of the
//! clipboard's picture; it is kept beside the downloaded wallpapers, with a `project.json`, so
//! the library shows, renames and deletes it like any of them.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, ImageReader};

/// Longest title kept, in characters.
const MAX_TITLE_CHARS: usize = 120;

/// Saves the picture `data` (base64) as a wallpaper under `root` and returns its folder. The same
/// picture pasted again goes to the folder it already has.
pub(crate) fn save_pasted_picture(root: &Path, data: &str, title: &str) -> Result<PathBuf, String> {
    let bytes = STANDARD
        .decode(data)
        .map_err(|e| format!("not a picture: {e}"))?;
    let reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let extension = match reader.format() {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Gif) => "gif",
        Some(ImageFormat::WebP) => "webp",
        Some(ImageFormat::Bmp) => "bmp",
        _ => return Err("not a supported picture".to_string()),
    };
    // Reads the header only: the picture is decoded when it is shown.
    reader.into_dimensions().map_err(|e| e.to_string())?;

    let dir = root.join(format!("pasted-{:016x}", fnv1a(&bytes)));
    let project = dir.join("project.json");
    if project.is_file() {
        return Ok(dir);
    }
    let file = format!("wallpaper.{extension}");
    let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let json = serde_json::to_vec_pretty(&serde_json::json!({
        "title": title,
        "type": "video",
        "file": file,
        "preview": file,
        "contentrating": "Everyone",
        "tags": [],
    }))
    .map_err(|e| e.to_string())?;
    let saved = fs::create_dir_all(&dir)
        .and_then(|()| fs::write(dir.join(&file), &bytes))
        .and_then(|()| fs::write(&project, json));
    if let Err(err) = saved {
        // A full disk must not leave half a wallpaper behind.
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("{}: {err}", dir.display()));
    }
    Ok(dir)
}

/// FNV-1a: names the folder after the picture. Not for security, only to know it again.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("frame-paste-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn png(shade: u8) -> String {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(4, 2, image::Rgb([shade; 3]))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        STANDARD.encode(out.into_inner())
    }

    #[test]
    fn a_pasted_picture_becomes_a_wallpaper_once() {
        let root = TestDir::new("once");
        let first = save_pasted_picture(root.path(), &png(10), "Pasted image").unwrap();
        assert!(first.join("wallpaper.png").is_file());
        let project = fs::read_to_string(first.join("project.json")).unwrap();
        assert!(project.contains("Pasted image"));

        let again = save_pasted_picture(root.path(), &png(10), "Another name").unwrap();
        assert_eq!(first, again);
        assert_eq!(
            project,
            fs::read_to_string(again.join("project.json")).unwrap()
        );
        assert_ne!(
            first,
            save_pasted_picture(root.path(), &png(20), "Pasted image").unwrap()
        );
    }

    #[test]
    fn anything_but_a_picture_is_refused_and_leaves_nothing() {
        let root = TestDir::new("refused");
        for data in [
            "%%%".to_string(),
            STANDARD.encode("<html></html>"),
            STANDARD.encode(b"\x89PNG\r\n\x1a\n"),
        ] {
            assert!(save_pasted_picture(root.path(), &data, "x").is_err());
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
