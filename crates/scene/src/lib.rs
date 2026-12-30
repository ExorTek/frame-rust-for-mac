//! Data model for `project.json`, `scene.json`, materials, effects,
//! particle systems, puppet rigs, and Steam library resolution.

pub mod config;
pub mod files;
pub mod flex;
pub mod jsonc;
pub mod library;
pub mod live;
pub mod macos;
pub mod material;
pub mod music;
pub mod particle;
pub mod project;
pub mod scene;
pub mod sound;
pub mod steam;
pub mod stream;
pub mod wallpaper_cache;
pub mod youtube;

pub use config::{
    AppRule, AppRuleAction, AppSettings, DayPlaylists, MONITOR_PLAYLIST_ALL, MONITOR_PLAYLIST_OFF,
    MonitorPlaylistConfig, MonitorWallpaperAssignment, MusicWallpaperConfig, NamedPlaylist,
    OledCare, PLAYLIST_FAVORITES, PlaylistTime, SETTINGS_SCHEMA_VERSION, SHORTCUT_MUTE,
    SHORTCUT_PAUSE, Shortcut, ShortcutKeys, WallpaperAudioOverride, WallpaperDisplayOverride,
    day_number, normalize_wallpaper_key, parse_shortcut,
};
pub use files::{
    MAX_ASSET_BYTES, MAX_MANIFEST_BYTES, MAX_PACKAGE_BYTES, read_file, read_text_file,
};
pub use library::{
    LibraryScanResult, VIDEO_EXTENSIONS, WallpaperLibraryEntry, WallpaperSource,
    is_inside_relative, is_single_wallpaper_project_dir, is_supported_media_wallpaper_file,
    parallel_map, scan_wallpaper_library,
};
pub use live::{LIVE_CHANGES_FLAG, WallpaperSound, WorkerChange};

pub use material::{
    EffectDefinition, EffectFboSpec, EffectPassBind, EffectPassSpec, MaterialDefinition,
    MaterialPass, ModelDefinition,
};
pub use music::{
    MUSIC_MANIFEST_FILE, ensure_music_wallpaper_dir, is_music_wallpaper_dir, music_wallpaper_dir,
};
pub use particle::{
    ParticleChild, ParticleControlPoint, ParticleDefinition, ParticleEntry,
    ParticleInstanceOverride,
};
pub use project::{
    ComboOption, MAX_PROJECT_JSON_BYTES, ProjectError, ProjectGeneral, ProjectProperty, Result,
    WallpaperProject, WallpaperType, is_inside_dir,
};
#[cfg(target_os = "macos")]
pub use project::{open_inside_dir, read_inside_dir};
pub use scene::{
    BoundPropertyValue, CameraPathKeyframe, CameraPathTrack, CameraPathsFile, DynamicValue,
    EffectPassOverride, OrthogonalProjection, SceneCamera, SceneDocument, SceneEffect,
    SceneGeneral, SceneObject, SceneObjectKind, UserPropertyBinding, parse_vec2_str,
    parse_vec3_str,
};
pub use sound::has_sound;
pub use steam::{
    WALLPAPER_ENGINE_APP_ID, WallpaperEnginePaths, auto_detect_wallpaper_engine_paths,
    parse_steam_library_paths, resolve_we_assets_dir,
};
pub use stream::{
    STREAM_MANIFEST_FILE, STREAM_MANIFEST_SCHEMA_VERSION, STREAM_TELEMETRY_PREFIX, StreamManifest,
    StreamTelemetry, is_stream_wallpaper_dir, validate_stream_media_url,
    youtube_stream_format_selector, youtube_stream_format_selector_with_protocol,
};
pub use youtube::{
    ValidatedYouTubeUrl, YouTubeQuality, build_youtube_folder_slug, find_external_ffmpeg,
    find_external_ytdlp, http_proxy, is_valid_video_id, parse_and_validate_youtube_url,
};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-scene"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-scene");
    }
}
