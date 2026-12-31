//! Wallpapers made for Lively Wallpaper: `LivelyInfo.json` instead of `project.json`, and
//! `LivelyProperties.json` for their settings. Written from the notes in `docs/formats/lively.md`;
//! both are turned into the project model that everything else already understands.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::project::{ComboOption, ProjectError, ProjectProperty, Result, WallpaperProject};

/// The file that makes a folder a Lively wallpaper.
pub const INFO_FILE: &str = "LivelyInfo.json";
const PROPERTIES_FILE: &str = "LivelyProperties.json";

/// Most files offered by one `folderDropdown`.
const MAX_FOLDER_FILES: usize = 500;

/// What a page made for Lively expects from its host, beyond the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LivelyPage {
    /// Settings in the order of the file, as name and kind.
    pub properties: Vec<(String, LivelyKind)>,
    /// Calls `livelyAudioListener` with the sound of the computer.
    pub audio: bool,
    /// Calls `livelyCurrentTrack` with the song that plays.
    pub now_playing: bool,
    /// Calls `livelyWallpaperPlaybackChanged` when it is paused.
    pub pause_events: bool,
}

/// How a value reaches `livelyPropertyListener`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LivelyKind {
    /// As it is: a number, a text or a boolean.
    Plain,
    /// `#rrggbb`.
    Color,
    /// The place in the list, from 0.
    Index,
    /// The file within this folder.
    File(String),
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Info {
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    title: String,
    #[serde(deserialize_with = "crate::flex::opt_string")]
    desc: Option<String>,
    #[serde(deserialize_with = "crate::flex::opt_string")]
    thumbnail: Option<String>,
    #[serde(deserialize_with = "crate::flex::opt_string")]
    preview: Option<String>,
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    file_name: String,
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    arguments: String,
    #[serde(deserialize_with = "crate::flex::vec_string_or_single")]
    tags: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Control {
    #[serde(rename = "type", deserialize_with = "crate::flex::string_or_default")]
    kind: String,
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    text: String,
    value: Value,
    #[serde(deserialize_with = "crate::flex::opt_f64")]
    min: Option<f64>,
    #[serde(deserialize_with = "crate::flex::opt_f64")]
    max: Option<f64>,
    #[serde(deserialize_with = "crate::flex::opt_f64")]
    step: Option<f64>,
    items: Vec<Value>,
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    folder: String,
    #[serde(deserialize_with = "crate::flex::string_or_default")]
    filter: String,
}

/// A JSON object in the order it is written, which is the order of the settings.
struct Ordered(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Ordered, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Ordered(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = crate::read_text_file(path, crate::MAX_MANIFEST_BYTES).map_err(|source| {
        ProjectError::Io {
            path: path.to_path_buf(),
            source,
        }
    })?;
    let text = crate::jsonc::sanitize_jsonc(text.trim_start_matches('\u{feff}'));
    serde_json::from_str(&text).map_err(|source| ProjectError::Parse {
        path: Some(path.to_path_buf()),
        source,
    })
}

/// Loads the Lively wallpaper in `dir`.
///
/// # Errors
/// When `LivelyInfo.json` cannot be read, or stands for a web address or a file elsewhere.
pub(crate) fn load(dir: &Path) -> Result<WallpaperProject> {
    let info: Info = read(&dir.join(INFO_FILE))?;
    let file = info.file_name.trim().replace('\\', "/");
    if !crate::is_inside_relative(&file) || !dir.join(&file).is_file() {
        return Err(ProjectError::InvalidEntryPath(info.file_name));
    }
    let extension = Path::new(&file)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // The number in `Type` says the same as the file does.
    let raw_type = match extension.as_str() {
        "html" | "htm" => "web",
        "exe" => "application",
        _ => "video",
    };
    let is_there = |name: &String| crate::is_inside_relative(name) && dir.join(name).is_file();
    let mut project = WallpaperProject {
        title: info.title,
        description: info.desc,
        file,
        raw_type: raw_type.to_string(),
        preview: info
            .preview
            .filter(is_there)
            .or_else(|| info.thumbnail.filter(is_there)),
        tags: info.tags,
        ..WallpaperProject::default()
    };
    if raw_type == "web" {
        let has = |name: &str| info.arguments.split_whitespace().any(|a| a == name);
        let mut page = LivelyPage {
            properties: Vec::new(),
            audio: has("--audio"),
            now_playing: has("--system-nowplaying"),
            pause_events: has("--pause-event"),
        };
        project.general.supportsaudioprocessing = page.audio;
        project.general.supportsmultimedia = page.now_playing;
        let path = dir.join(PROPERTIES_FILE);
        if path.is_file() {
            // A page without its settings is better than none.
            match read::<Ordered>(&path) {
                Ok(Ordered(entries)) => {
                    (project.general.properties, page.properties) = settings(dir, entries);
                }
                Err(err) => eprintln!("its settings are left out: {err}"),
            }
        }
        project.lively = Some(page);
    }
    Ok(project)
}

type Settings = (HashMap<String, ProjectProperty>, Vec<(String, LivelyKind)>);

fn settings(dir: &Path, entries: Vec<(String, Value)>) -> Settings {
    let mut properties = HashMap::new();
    let mut kinds = Vec::new();
    for (order, (name, value)) in entries.into_iter().enumerate() {
        let Ok(control) = serde_json::from_value::<Control>(value) else {
            continue;
        };
        let Some((mut property, kind)) = setting(dir, control) else {
            continue;
        };
        property.order = i32::try_from(order).unwrap_or(i32::MAX);
        if let Some(kind) = kind {
            kinds.push((name.clone(), kind));
        }
        properties.insert(name, property);
    }
    (properties, kinds)
}

/// The setting as `project.json` has it; no kind for what is only shown.
fn setting(dir: &Path, control: Control) -> Option<(ProjectProperty, Option<LivelyKind>)> {
    let text_of = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let mut property = ProjectProperty {
        text: control.text,
        ..ProjectProperty::default()
    };
    let (kind, how) = match control.kind.to_ascii_lowercase().as_str() {
        "slider" => {
            property.min = control.min;
            property.max = control.max;
            property.step = control.step.filter(|s| *s > 0.0);
            property.value = control.value;
            ("slider", LivelyKind::Plain)
        }
        "checkbox" => {
            property.value = control.value;
            ("bool", LivelyKind::Plain)
        }
        "textbox" => {
            property.value = Value::String(text_of(&control.value));
            ("textinput", LivelyKind::Plain)
        }
        "color" => {
            property.value = Value::String(color_to_fractions(&text_of(&control.value))?);
            ("color", LivelyKind::Color)
        }
        "dropdown" => {
            property.options = control
                .items
                .iter()
                .enumerate()
                .map(|(at, item)| ComboOption {
                    label: text_of(item),
                    value: Value::String(at.to_string()),
                })
                .collect();
            property.value = Value::String(text_of(&control.value));
            ("combo", LivelyKind::Index)
        }
        "folderdropdown" => {
            let folder = control.folder.trim().replace('\\', "/");
            if !crate::is_inside_relative(&folder) {
                return None;
            }
            property.options = files_in(&dir.join(&folder), &control.filter)
                .into_iter()
                .map(|name| ComboOption {
                    label: name.clone(),
                    value: Value::String(name),
                })
                .collect();
            property.value = Value::String(text_of(&control.value));
            let folder = folder.trim_end_matches('/').to_string();
            ("combo", LivelyKind::File(folder))
        }
        "label" => {
            property.text = text_of(&control.value);
            property.property_type = "text".to_string();
            return Some((property, None));
        }
        // A button has nothing to keep, and there is no such control in the panel.
        _ => return None,
    };
    property.property_type = kind.to_string();
    Some((property, Some(how)))
}

/// `#RRGGBB` as the three fractions that `project.json` writes.
fn color_to_fractions(hex: &str) -> Option<String> {
    let digits = hex.trim().strip_prefix('#')?;
    // Some have the opacity in front.
    let digits = match digits.len() {
        6 => digits,
        8 => digits.get(2..)?,
        _ => return None,
    };
    let part = |at: usize| {
        let byte = u8::from_str_radix(digits.get(at..at + 2)?, 16).ok()?;
        Some(format!("{:.5}", f32::from(byte) / 255.0))
    };
    Some(format!("{} {} {}", part(0)?, part(2)?, part(4)?))
}

/// Names of the files in `folder` that `filter` (`*.jpg|*.png`) lets through, sorted.
fn files_in(folder: &Path, filter: &str) -> Vec<String> {
    let endings: Vec<String> = filter
        .split('|')
        .map(|f| f.trim().trim_start_matches('*').to_ascii_lowercase())
        .filter(|f| !f.is_empty() && f != ".*")
        .collect();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            let name = name.to_ascii_lowercase();
            endings.is_empty() || endings.iter().any(|end| name.ends_with(end))
        })
        .collect();
    names.sort_unstable();
    names.truncate(MAX_FOLDER_FILES);
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("frame-lively-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("textures")).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_page_comes_with_its_settings_in_order() {
        let dir = Folder::new("page");
        dir.file("index.html", "");
        dir.file("t.jpg", "");
        dir.file("textures/b.jpg", "");
        dir.file("textures/a.PNG", "");
        dir.file("textures/notes.txt", "");
        dir.file(
            INFO_FILE,
            "\u{feff}{\"Title\":\"Rain\",\"Thumbnail\":\"t.jpg\",\"Preview\":\"gone.gif\",\
             \"Type\":1,\"Tags\":null,\"FileName\":\"index.html\",\
             \"Arguments\":\" --audio --pause-event true\"}",
        );
        dir.file(
            PROPERTIES_FILE,
            r##"{
              "z": {"type":"label","value":"Look"},
              "speed": {"type":"slider","min":0,"max":5,"step":0.1,"text":"Speed","value":0.5},
              "tint": {"type":"color","text":"Tint","value":"#FF0080"},
              "mode": {"type":"dropdown","text":"Mode","value":1,"items":["Low","High"]},
              "img": {"type":"folderDropdown","text":"Image","value":"b.jpg",
                      "folder":"textures","filter":"*.jpg|*.png"},
              "ok": {"type":"button","text":"Go","value":"OK"},
              "on": {"type":"checkbox","text":"On","value":true},
              "out": {"type":"folderDropdown","value":"x","folder":"../..","filter":"*.*"}
            }"##,
        );
        let project = WallpaperProject::load_from_dir(&dir.0).unwrap();
        assert_eq!(project.title, "Rain");
        assert_eq!(project.preview.as_deref(), Some("t.jpg"));
        assert_eq!(project.wallpaper_type(), crate::WallpaperType::Web);
        assert!(project.general.supportsaudioprocessing);
        let page = project.lively.as_ref().unwrap();
        assert!(page.audio && page.pause_events && !page.now_playing);
        let kinds: Vec<_> = page.properties.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(kinds, ["speed", "tint", "mode", "img", "on"]);
        let all = project.all_properties();
        assert_eq!(all["z"].text, "Look");
        assert_eq!(all["speed"].step, Some(0.1));
        assert_eq!(all["tint"].value, "1.00000 0.00000 0.50196");
        assert_eq!(all["mode"].value, "1");
        let images: Vec<_> = all["img"]
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect();
        assert_eq!(images, ["a.PNG", "b.jpg"]);
        assert!(!all.contains_key("ok") && !all.contains_key("out"));
        assert!(all["speed"].order < all["on"].order);
    }

    #[test]
    fn an_entry_outside_the_folder_or_on_the_web_is_refused() {
        let dir = Folder::new("outside");
        for file in [
            "https://example.com",
            "../index.html",
            "C:/x/index.html",
            "",
        ] {
            dir.file(
                INFO_FILE,
                &serde_json::json!({ "FileName": file }).to_string(),
            );
            assert!(WallpaperProject::load_from_dir(&dir.0).is_err(), "{file}");
        }
    }

    #[test]
    fn its_own_project_file_goes_first() {
        let dir = Folder::new("both");
        dir.file("a.mp4", "");
        dir.file(INFO_FILE, r#"{"Title":"Lively","FileName":"a.mp4"}"#);
        assert_eq!(
            WallpaperProject::load_from_dir(&dir.0).unwrap().title,
            "Lively"
        );
        dir.file(
            "project.json",
            r#"{"title":"Own","file":"a.mp4","type":"video"}"#,
        );
        assert_eq!(
            WallpaperProject::load_from_dir(&dir.0).unwrap().title,
            "Own"
        );
    }
}
