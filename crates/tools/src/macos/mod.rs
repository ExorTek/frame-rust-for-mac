//! macOS desktop commands.
//!
//! One module per wallpaper type (`image`, `video`, `web`, `scene`, `live2d`, `music`) over the
//! shared run loop (`run`), GPU targets (`gpu`) and pointer forwarding (`pointer`); `wallpaper`
//! picks the runner for a file or folder (ADR 0014).

mod audio;
mod clone;
mod frame_clock;
mod free_memory;
mod gpu;
mod image;
mod live2d;
mod music;
mod play;
mod pointer;
mod repeat;
mod run;
mod scene;
mod span;
mod video;
mod wallpaper;
mod web;
pub(crate) mod widgets;

pub(crate) use image::cmd_run_image;
pub(crate) use live2d::cmd_run_live2d;
pub(crate) use scene::cmd_run_scene;
pub(crate) use video::cmd_run_video;
pub(crate) use wallpaper::{cmd_run_music, cmd_run_wallpaper};
