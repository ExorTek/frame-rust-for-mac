//! The widgets there are to choose from: the built-in ones and those in the user's folder.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::format::Widget;
use crate::value::Picture;

include!(concat!(env!("OUT_DIR"), "/builtin.rs"));

/// Largest `widget.json` that is read.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// Largest picture file, and the largest width or height of one.
const MAX_PICTURE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PICTURE_SIDE: u32 = 4096;

/// A widget of the library.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Folder name; a user's folder replaces the built-in widget of the same name.
    pub id: String,
    pub widget: Widget,
    /// Where its files are; `None` for a built-in widget.
    pub folder: Option<PathBuf>,
}

/// A folder of the user's that could not be read, and why.
#[derive(Debug, Clone)]
pub struct Broken {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub entries: BTreeMap<String, Entry>,
    pub broken: Vec<Broken>,
}

impl Library {
    /// The built-in widgets, then those under `user_folder`.
    #[must_use]
    pub fn load(user_folder: &Path) -> Self {
        Self::read(user_folder, |_| true)
    }

    /// Only the widgets of the given ids: reading all of them takes time and memory.
    #[must_use]
    pub fn only(user_folder: &Path, ids: &BTreeSet<String>) -> Self {
        Self::read(user_folder, |id| ids.contains(id))
    }

    fn read(user_folder: &Path, wanted: impl Fn(&str) -> bool) -> Self {
        let mut library = Self::default();
        for (id, json) in BUILTIN.iter().filter(|(id, _)| wanted(id)) {
            library.take(id, Widget::parse(json), None);
        }
        let Ok(folders) = std::fs::read_dir(user_folder) else {
            return library;
        };
        for folder in folders.flatten().map(|entry| entry.path()) {
            let manifest = folder.join("widget.json");
            let Some(id) = folder
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if !wanted(&id) || !manifest.is_file() {
                continue;
            }
            let widget = read_limited(&manifest, MAX_MANIFEST_BYTES)
                .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
                .and_then(|json| Widget::parse(json.trim_start_matches('\u{feff}')));
            library.take(&id, widget, Some(folder));
        }
        library
    }

    fn take(&mut self, id: &str, widget: Result<Widget, String>, folder: Option<PathBuf>) {
        let id = id.to_string();
        match widget {
            Ok(widget) => {
                let entry = Entry {
                    id: id.clone(),
                    widget,
                    folder,
                };
                self.entries.insert(id, entry);
            }
            Err(error) => self.broken.push(Broken { id, error }),
        }
    }
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!("{} is larger than {limit} bytes", path.display()));
    }
    Ok(bytes)
}

/// `name` inside `folder`, refusing paths that lead out of it.
#[must_use]
pub fn inside(folder: &Path, name: &str) -> Option<PathBuf> {
    // A backslash separates folders here too, as it does on Windows, so `\\host\a` is caught.
    #[cfg(not(windows))]
    let name = &name.replace('\\', "/");
    let relative = Path::new(name);
    let plain = !name.is_empty()
        && !name.contains(':')
        && relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    plain.then(|| folder.join(relative))
}

/// Reads a picture of a widget's folder.
///
/// # Errors
/// When the path leads out of the folder, or the file is too large or not a picture.
pub fn picture(folder: &Path, name: &str) -> Result<Picture, String> {
    let path = inside(folder, name).ok_or_else(|| format!("`{name}` is not inside the widget"))?;
    decode_picture(&read_limited(&path, MAX_PICTURE_BYTES)?)
}

/// Decodes picture bytes, within the size a widget may use.
///
/// # Errors
/// When they are not a picture, or one too large.
pub fn decode_picture(bytes: &[u8]) -> Result<Picture, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PICTURE_SIDE);
    limits.max_image_height = Some(MAX_PICTURE_SIDE);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|e| e.to_string())?.to_rgba8();
    let (width, height) = decoded.dimensions();
    Ok(Picture {
        width,
        height,
        rgba: decoded.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_widget_reads() {
        let library = Library::load(Path::new("no-such-folder"));
        assert!(library.broken.is_empty(), "{:?}", library.broken);
        assert_eq!(library.entries.len(), BUILTIN.len());
    }

    #[test]
    fn pictures_stay_inside_the_folder() {
        let folder = Path::new("w");
        assert_eq!(inside(folder, "a.png"), Some(folder.join("a.png")));
        assert_eq!(inside(folder, "art/a.png"), Some(folder.join("art/a.png")));
        for outside in [
            "",
            "../a.png",
            "a/../../b",
            "C:\\a.png",
            "\\\\host\\a",
            "/etc/x",
        ] {
            assert_eq!(inside(folder, outside), None, "{outside}");
        }
    }

    #[test]
    fn every_built_in_widget_reads_and_is_complete() {
        let library = Library::load(Path::new("nowhere"));
        assert!(library.broken.is_empty(), "{:?}", library.broken);
        for (id, entry) in &library.entries {
            let widget = &entry.widget;
            assert!(
                !widget.set.is_empty() && !widget.description.is_empty(),
                "{id}"
            );
            for palette in &widget.palettes {
                for key in palette.values.keys() {
                    let known = widget.settings.iter().any(|s| s.key == *key);
                    assert!(known, "{id}: palette `{}` sets `{key}`", palette.name);
                }
            }
            for path in crate::bind::paths(widget) {
                if let Some(key) = path.strip_prefix("settings.") {
                    let known = widget.settings.iter().any(|s| s.key == key);
                    assert!(known, "{id} has no setting `{key}`");
                }
                if let Some(word) = path.strip_prefix("word.") {
                    assert!(crate::words::word("en", word).is_some(), "{id}: {path}");
                }
            }
        }
        let one = Library::only(Path::new("nowhere"), &["lcd-clock".to_string()].into());
        assert_eq!(one.entries.len(), 1);
    }
}
