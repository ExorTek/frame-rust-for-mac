//! Reads the files of a wallpaper, which come from strangers, without waiting for ever or filling the
//! memory: only regular files (no pipe, device or folder) up to a given size.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result};
use std::path::Path;

/// Largest manifest: `project.json`, `stream.json`.
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// Largest loose asset: a texture, a model, `scene.json`, a shader.
pub const MAX_ASSET_BYTES: u64 = 1024 * 1024 * 1024;
/// Largest `.pkg` archive; its 32-bit offsets cannot address more.
pub const MAX_PACKAGE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Opens a regular file and returns it with its length.
pub(crate) fn open_file(path: &Path) -> Result<(File, u64)> {
    let mut options = OpenOptions::new();
    options.read(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        /// `O_NONBLOCK` on macOS (`<sys/fcntl.h>`), as on Linux above.
        const O_NONBLOCK: i32 = 0x0004;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok((file, metadata.len()))
}

/// Reads a regular file of at most `max` bytes. The size is counted while reading, so a file that
/// grows or reports a wrong length is limited too.
pub fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let (file, length) = open_file(path)?;
    let mut bytes = Vec::with_capacity(length.min(max) as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::new(
            ErrorKind::FileTooLarge,
            format!("larger than {max} bytes"),
        ));
    }
    Ok(bytes)
}

/// [`read_file`] for UTF-8 text.
pub fn read_text_file(path: &Path, max: u64) -> Result<String> {
    String::from_utf8(read_file(path, max)?).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_regular_files_up_to_the_limit() {
        let dir = std::env::temp_dir().join(format!("frame-scene-files-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        fs::write(&path, "abcd").unwrap();
        assert_eq!(read_file(&path, 4).unwrap(), b"abcd");
        assert_eq!(read_text_file(&path, 4).unwrap(), "abcd");
        assert!(read_file(&path, 3).is_err());
        fs::write(&path, [0xff]).unwrap();
        assert!(read_text_file(&path, 4).is_err());
        assert!(read_file(&dir, 4).is_err());
        assert!(read_file(&dir.join("none"), 4).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
