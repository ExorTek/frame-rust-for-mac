//! Desktop widgets: a declarative format, the data they show, and on Windows the windows that draw
//! them on the desktop. See `docs/widgets/DESIGN.md`.

pub mod backdrop;
pub mod bind;
pub mod cities;
pub mod config;
pub mod fonts;
pub mod format;
pub mod library;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod path;
pub mod symbols;
pub mod value;
pub mod words;

pub use format::{Element, Kind, Setting, SettingKind, Widget};
pub use value::{Clock, Names, Value, Values};
