//! The macOS side: drawing, data and the windows on the desktop. Mirrors the Windows module, so
//! that its plain files (dots, placement, previews, weather) are shared as they are.

#[path = "../win/glyphs.rs"]
pub mod glyphs;
#[path = "../win/placement.rs"]
pub mod placement;
#[path = "../win/preview.rs"]
pub mod preview;
#[path = "../win/weather.rs"]
pub mod weather;

pub mod edges;
pub mod glass;
pub mod gpu;
pub mod host;
pub mod http;
pub mod picture;
pub mod render;
pub mod scenery;
pub mod sources;
pub mod surface;
pub mod text;
pub mod zones;
