//! Which widgets are shown (written by the app) and where they are (written by the host).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::format::{SettingKind, Widget};
use crate::value::{Value, Values};

/// Sizes a user can give a widget.
pub const MIN_SCALE: f32 = 0.5;
pub const MAX_SCALE: f32 = 3.0;

/// What a widget does under the pointer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hover {
    #[default]
    Stay,
    /// Turns faint, to see what is behind.
    Fade,
    /// Goes away, and lets clicks through.
    Hide,
}

/// One widget on the desktop.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Instance {
    /// Unique among the instances, so that two clocks keep their own places.
    pub id: String,
    /// Id of the widget in the library.
    pub widget: String,
    /// Settings changed from the widget's defaults.
    pub settings: BTreeMap<String, serde_json::Value>,
    pub scale: f32,
    /// Cannot be dragged.
    pub locked: bool,
    /// Above other windows.
    pub topmost: bool,
    pub enabled: bool,
    /// 0.1 to 1.
    pub opacity: f32,
    /// Clicks go to what is behind.
    pub click_through: bool,
    pub hover: Hover,
}

impl Default for Instance {
    fn default() -> Self {
        Self {
            id: String::new(),
            widget: String::new(),
            settings: BTreeMap::new(),
            scale: 1.0,
            locked: false,
            topmost: false,
            enabled: true,
            opacity: 1.0,
            click_through: false,
            hover: Hover::Stay,
        }
    }
}

impl Instance {
    /// Writes this instance's settings into `values` as `settings.<key>`, defaults first.
    pub fn apply_settings(&self, widget: &Widget, values: &mut Values) {
        for setting in &widget.settings {
            let chosen = self.settings.get(&setting.key);
            let value = match &setting.kind {
                SettingKind::Number {
                    default, min, max, ..
                } => {
                    let number = chosen
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(*default);
                    Value::Number(number.clamp(*min, max.max(*min)))
                }
                SettingKind::Toggle { default } => Value::Bool(
                    chosen
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(*default),
                ),
                SettingKind::Choice { default, options } => Value::Text(
                    chosen
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| options.iter().any(|option| option == value))
                        .unwrap_or(default)
                        .to_string(),
                ),
                SettingKind::Color { default }
                | SettingKind::Text { default }
                | SettingKind::City { default }
                | SettingKind::Font { default } => Value::Text(
                    chosen
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(default)
                        .chars()
                        .take(500)
                        .collect(),
                ),
            };
            values.set(&format!("settings.{}", setting.key), value);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub instances: Vec<Instance>,
}

/// Where a widget was left: its top left corner in design units from the work area of a monitor.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Place {
    pub monitor: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Places {
    pub places: BTreeMap<String, Place>,
}

/// A desktop the user saved under a name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Layout {
    pub instances: Vec<Instance>,
    pub places: BTreeMap<String, Place>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Layouts {
    pub layouts: BTreeMap<String, Layout>,
}

/// The files of the widgets in the app's data folder.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub places: PathBuf,
    pub layouts: PathBuf,
    /// The user's own widgets.
    pub folder: PathBuf,
}

impl Paths {
    #[must_use]
    pub fn in_data_folder(data: &Path) -> Self {
        Self {
            config: data.join("widgets.json"),
            places: data.join("widget-places.json"),
            layouts: data.join("widget-layouts.json"),
            folder: data.join("widgets"),
        }
    }
}

/// Reads a JSON file; the default when it is missing or unreadable.
pub fn load<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|err| {
                tracing::warn!("{} is not readable: {err}", path.display());
                T::default()
            })
        }
        Err(_) => T::default(),
    }
}

/// Writes a JSON file whole or not at all.
///
/// # Errors
/// When the folder or the file cannot be written.
pub fn save<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string_pretty(value)?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path)
}

impl Config {
    /// Drops instances without an id or a widget and repeated ids, and keeps sizes in range.
    pub fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.instances
            .retain(|i| !i.id.is_empty() && !i.widget.is_empty() && seen.insert(i.id.clone()));
        for instance in &mut self.instances {
            instance.scale = if instance.scale.is_finite() {
                instance.scale.clamp(MIN_SCALE, MAX_SCALE)
            } else {
                1.0
            };
            instance.opacity = if instance.opacity.is_finite() {
                instance.opacity.clamp(0.1, 1.0)
            } else {
                1.0
            };
        }
    }

    /// An id for a new instance of `widget` that no instance has.
    #[must_use]
    pub fn new_id(&self, widget: &str) -> String {
        (1u32..)
            .map(|n| format!("{widget}-{n}"))
            .find(|id| self.instances.iter().all(|i| &i.id != id))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_fall_back_to_defaults_and_stay_in_range() {
        let widget = Widget::parse(
            r##"{"name":"x","size":[10,10],"settings":[
            {"key":"accent","type":"color","default":"#000000"},
            {"key":"bars","type":"number","default":16,"min":4,"max":64},
            {"key":"unit","type":"choice","default":"c","options":["c","f"]}]}"##,
        )
        .unwrap();
        let mut instance = Instance::default();
        instance.settings.insert("bars".into(), 500.into());
        instance.settings.insert("unit".into(), "kelvin".into());
        let mut values = Values::default();
        instance.apply_settings(&widget, &mut values);
        assert_eq!(
            values.get("settings.accent"),
            Some(Value::Text("#000000".into()))
        );
        assert_eq!(values.get("settings.bars"), Some(Value::Number(64.0)));
        assert_eq!(values.get("settings.unit"), Some(Value::Text("c".into())));
    }

    #[test]
    fn new_ids_skip_the_taken_ones() {
        let mut config = Config::default();
        config.instances.push(Instance {
            id: "clock-1".into(),
            widget: "clock".into(),
            ..Instance::default()
        });
        config.instances.push(Instance {
            id: "clock-1".into(),
            widget: "clock".into(),
            ..Instance::default()
        });
        config.instances.push(Instance {
            scale: 9.0,
            id: "a".into(),
            widget: "b".into(),
            ..Instance::default()
        });
        config.sanitize();
        assert_eq!(config.instances.len(), 2);
        assert_eq!(config.instances[1].scale, MAX_SCALE);
        assert_eq!(config.new_id("clock"), "clock-2");
    }
}
