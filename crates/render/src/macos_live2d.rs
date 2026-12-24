//! Fork-owned Live2D model hardening (ADR 0009). Model data is untrusted: every file it
//! references must stay inside the model folder, with size, keyform and texture caps checked
//! before mocari decodes anything. `live2d.rs` calls in through small hooks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mocari::json::Motion3;
use mocari::motion::load_motion;

/// The reader `load_model_runtime_from_source` gets for the model at `model3_path`. wgpu treats
/// an oversized texture as a fatal error, so PNG sizes are checked against `max_size` from the
/// header, before mocari decodes anything.
pub(crate) fn model_reader(
    model3_path: &Path,
    max_size: u32,
) -> impl Fn(&Path) -> std::io::Result<Vec<u8>> {
    let model_root = model_root_of(model3_path);
    let texture_bytes = AtomicU64::new(0);
    move |path: &Path| {
        let bytes = read_capped(&model_root, path)?;
        // Checked by content: `model3.json` may give the moc file any name.
        check_moc3_bands(&bytes)?;
        check_texture_budget(&bytes, max_size, &texture_bytes)?;
        Ok(bytes)
    }
}

/// Reads the text file `name` of the model in `model_dir`.
pub(crate) fn read_model_text(model_dir: &Path, name: &str) -> Option<String> {
    capped_path(model_dir, &model_dir.join(name))
        .and_then(std::fs::read_to_string)
        .ok()
}

/// Loads the motion file `name` of the model in `model_dir`.
pub(crate) fn load_model_motion(model_dir: &Path, name: &str) -> Option<Motion3> {
    load_motion(capped_path(model_dir, &model_dir.join(name)).ok()?).ok()
}

/// The folder a model's references must stay in.
fn model_root_of(model3_path: &Path) -> PathBuf {
    match model3_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Resolves `path` (symlinks and `..` included) and refuses it when it is outside `root`.
fn confined_path(root: &Path, path: &Path) -> std::io::Result<PathBuf> {
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let resolved = path.canonicalize()?;
    if resolved.starts_with(root.canonicalize()?) {
        Ok(resolved)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "file is outside the model folder",
        ))
    }
}

/// Largest single file a model may reference.
const MAX_MODEL_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// Most memory all decoded textures of one model may take.
const MAX_TEXTURE_BYTES: u64 = 1024 * 1024 * 1024;

/// A [`confined_path`] whose file is also within the size cap. Pipes and devices are refused:
/// reading a pipe would wait forever, and a device such as `/dev/zero` would fill the memory.
fn capped_path(root: &Path, path: &Path) -> std::io::Result<PathBuf> {
    let resolved = confined_path(root, path)?;
    let meta = resolved.metadata()?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "model file is not a regular file",
        ));
    }
    if meta.len() > MAX_MODEL_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "model file is too large",
        ));
    }
    Ok(resolved)
}

fn read_capped(root: &Path, path: &Path) -> std::io::Result<Vec<u8>> {
    std::fs::read(capped_path(root, path)?)
}

/// Most parameters one keyform band may bind. mocari expands `2^n` keyform slots for a band
/// with `n` bound parameters; real models use a few.
const MAX_KEYFORM_BAND_AXES: i32 = 16;
/// Offset table slot of the keyform binding band counts in a `.moc3` file.
const MOC3_BAND_COUNTS_SLOT: usize = 74;

/// Refuses a `.moc3` whose keyform bands bind more than [`MAX_KEYFORM_BAND_AXES`] parameters,
/// before mocari can try to allocate `2^n` slots. Any other file, and a file mocari cannot
/// parse, passes through, so mocari reports it.
fn check_moc3_bands(bytes: &[u8]) -> std::io::Result<()> {
    use mocari::moc3::{Endianness, Moc3CountInfo, Moc3Header, Moc3SectionOffsets};

    let refuse = |message: &str| {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message.to_string(),
        ))
    };
    let (Ok(header), Ok(offsets), Ok(counts)) = (
        Moc3Header::parse(bytes),
        Moc3SectionOffsets::parse(bytes),
        Moc3CountInfo::parse(bytes),
    ) else {
        return Ok(());
    };
    let Ok(count) = usize::try_from(counts.keyform_bindings()) else {
        return refuse("keyform band count is too large");
    };
    if count == 0 {
        return Ok(());
    }
    let section = offsets
        .section_offset(MOC3_BAND_COUNTS_SLOT)
        .and_then(|start| usize::try_from(start).ok())
        .filter(|&start| start != 0)
        .and_then(|start| Some(start..start.checked_add(count.checked_mul(4)?)?))
        .and_then(|range| bytes.get(range));
    let Some(section) = section else {
        return refuse("keyform band counts are missing or incomplete");
    };
    for &word in section.as_chunks::<4>().0 {
        let axes = match header.endianness() {
            Endianness::Little => i32::from_le_bytes(word),
            Endianness::Big => i32::from_be_bytes(word),
        };
        if !(0..=MAX_KEYFORM_BAND_AXES).contains(&axes) {
            return refuse("too many keyform parameters");
        }
    }
    Ok(())
}

/// Refuses a PNG over `max_size` or one that takes the model past [`MAX_TEXTURE_BYTES`].
/// Other files pass through.
fn check_texture_budget(bytes: &[u8], max_size: u32, used: &AtomicU64) -> std::io::Result<()> {
    if !bytes.starts_with(b"\x89PNG") {
        return Ok(());
    }
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let (w, h) = reader.into_dimensions().map_err(std::io::Error::other)?;
    let size = u64::from(w) * u64::from(h) * 4;
    let total = used.fetch_add(size, Ordering::Relaxed).saturating_add(size);
    if w > max_size || h > max_size || total > MAX_TEXTURE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "model textures are too large",
        ));
    }
    Ok(())
}

/// Most bytes decoding a background image may allocate: `image`'s default, which upstream's
/// decode uses too. An image wider or taller than the GPU limit still decodes and is resized
/// after, as upstream does; this cap keeps a huge one from being decoded at all.
pub(crate) const BACKGROUND_MAX_ALLOC: u64 = 512 * 1024 * 1024;

/// Decodes a background image that needs at most `max_alloc` bytes.
pub(crate) fn open_background_image(path: &Path, max_alloc: u64) -> Option<image::DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(max_alloc);
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| tracing::warn!("background image `{}` skipped: {e}", path.display()))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(name: &str, width: u32, height: u32) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("frame-live2d-bg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        image::RgbaImage::new(width, height).save(&path).unwrap();
        path
    }

    #[test]
    fn a_background_wider_than_the_gpu_limit_still_decodes() {
        let path = write_png("wide.png", 16_400, 2);
        let img = open_background_image(&path, BACKGROUND_MAX_ALLOC).expect("decodes");
        assert_eq!((img.width(), img.height()), (16_400, 2));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_background_past_the_allocation_cap_is_skipped() {
        let path = write_png("big.png", 100, 100);
        assert!(open_background_image(&path, 1024).is_none());
        assert!(open_background_image(&path, 100 * 100 * 4 * 2).is_some());
        let _ = std::fs::remove_file(path);
    }

    /// A `.moc3` with only a header, offset table, count table and the keyform band counts.
    fn synthetic_moc3(bands: &[i32], truncate: bool) -> Vec<u8> {
        const TABLE_END: usize = 0x40 + 160 * 4;
        const COUNTS_WORDS: usize = 23;
        let mut bytes = vec![0u8; TABLE_END];
        bytes[..4].copy_from_slice(b"MOC3");
        bytes[4] = 1; // version 3.0.0
        let set_offset = |bytes: &mut Vec<u8>, slot: usize, value: usize| {
            let at = 0x40 + slot * 4;
            bytes[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        };
        set_offset(&mut bytes, 0, TABLE_END);
        set_offset(&mut bytes, 1, TABLE_END);
        let mut counts = [0u32; COUNTS_WORDS];
        counts[12] = bands.len() as u32;
        for word in counts {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let bands_at = bytes.len();
        set_offset(&mut bytes, 74, bands_at);
        if !truncate {
            for band in bands {
                bytes.extend_from_slice(&band.to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn moc3_keyform_bands_over_the_cap_are_refused() {
        assert!(check_moc3_bands(&synthetic_moc3(&[1, 3, 2], false)).is_ok());
        assert!(check_moc3_bands(&synthetic_moc3(&[1, 16], false)).is_ok());
        assert!(check_moc3_bands(&synthetic_moc3(&[1, 17], false)).is_err());
        assert!(check_moc3_bands(&synthetic_moc3(&[64], false)).is_err());
        assert!(check_moc3_bands(&synthetic_moc3(&[-1], false)).is_err());
        assert!(check_moc3_bands(&synthetic_moc3(&[2, 2], true)).is_err());
    }

    #[test]
    fn moc3_files_mocari_rejects_anyway_pass_the_guard() {
        assert!(check_moc3_bands(b"not a moc3").is_ok());
        assert!(check_moc3_bands(&synthetic_moc3(&[], false)).is_ok());
    }

    #[test]
    fn oversized_textures_are_refused_before_decoding() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(8, 8)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        let used = AtomicU64::new(0);
        assert!(check_texture_budget(&png, 16, &used).is_ok());
        assert!(check_texture_budget(&png, 4, &used).is_err());
        let full = AtomicU64::new(MAX_TEXTURE_BYTES);
        assert!(check_texture_budget(&png, 16, &full).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn pipes_inside_the_model_folder_are_not_read() {
        let dir = std::env::temp_dir().join(format!("frame-l2d-pipe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.moc3"), b"MOC3").unwrap();
        assert_eq!(read_capped(&dir, &dir.join("a.moc3")).unwrap(), b"MOC3");
        let fifo = dir.join("b.moc3");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        // Reading the pipe would block forever; it must be refused before any read.
        assert!(read_capped(&dir, &fifo).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_references_cannot_leave_the_model_folder() {
        let root = std::env::temp_dir().join(format!("frame-l2d-confine-{}", std::process::id()));
        let dir = root.join("model");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.moc3"), "x").unwrap();
        std::fs::write(root.join("secret"), "x").unwrap();
        assert!(confined_path(&dir, &dir.join("m.moc3")).is_ok());
        assert!(confined_path(&dir, &dir.join("../secret")).is_err());
        assert!(confined_path(&dir, &dir.join(root.join("secret"))).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("secret"), dir.join("link")).unwrap();
            assert!(confined_path(&dir, &dir.join("link")).is_err());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
