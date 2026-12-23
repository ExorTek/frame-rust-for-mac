//! Decides whether a settings change has to restart the wallpaper workers.

use frame_scene::AppSettings;

/// `true` when a field that reaches a wallpaper worker differs between `old` and `new`.
///
/// Workers read these from `settings.json` or their command line when they start, so a change
/// needs a restart. UI-only fields (language, hotkeys, menu bar, updates, playlists) do not.
#[must_use]
pub(crate) fn worker_settings_changed(old: &AppSettings, new: &AppSettings) -> bool {
    old.quality_preset != new.quality_preset
        || old.target_fps != new.target_fps
        || old.render_scale_percent != new.render_scale_percent
        || old.particle_density_percent != new.particle_density_percent
        || old.bloom_enabled != new.bloom_enabled
        || old.shadow_quality != new.shadow_quality
        || old.reflections_enabled != new.reflections_enabled
        || old.ssao_enabled != new.ssao_enabled
        || old.master_volume != new.master_volume
        || old.muted != new.muted
        || old.pause_on_fullscreen != new.pause_on_fullscreen
        || old.pause_on_maximized != new.pause_on_maximized
        || old.pause_on_battery_saver != new.pause_on_battery_saver
        || old.pause_on_battery != new.pause_on_battery
        || old.pause_free_memory != new.pause_free_memory
        || old.mute_on_other_audio != new.mute_on_other_audio
        || old.display_mode != new.display_mode
        || old.default_monitor != new.default_monitor
        || old.app_rules != new.app_rules
        || old.high_perf_gpu != new.high_perf_gpu
        || old.allow_web_redirects != new.allow_web_redirects
        || old.single_decode_clone != new.single_decode_clone
        || old.hide_desktop_icons_minutes != new.hide_desktop_icons_minutes
        || old.we_assets_override != new.we_assets_override
        || old.wallpaper_properties != new.wallpaper_properties
        || old.wallpaper_audio != new.wallpaper_audio
        || old.wallpaper_display != new.wallpaper_display
        || old.music != new.music
}

#[cfg(test)]
mod tests {
    use super::*;
    use frame_scene::{AppRule, AppRuleAction};
    use std::path::PathBuf;

    fn changed(edit: impl FnOnce(&mut AppSettings)) -> bool {
        let old = AppSettings::default();
        let mut new = old.clone();
        edit(&mut new);
        worker_settings_changed(&old, &new)
    }

    #[test]
    fn worker_fields_need_a_restart() {
        assert!(changed(|s| s.target_fps += 1));
        assert!(changed(|s| s.quality_preset = "low".into()));
        assert!(changed(|s| s.render_scale_percent = 50));
        assert!(changed(|s| s.particle_density_percent = 50));
        assert!(changed(|s| s.bloom_enabled = !s.bloom_enabled));
        assert!(changed(|s| s.shadow_quality = "off".into()));
        assert!(changed(|s| s.reflections_enabled = !s.reflections_enabled));
        assert!(changed(|s| s.ssao_enabled = !s.ssao_enabled));
        assert!(changed(
            |s| s.master_volume = s.master_volume.wrapping_add(1)
        ));
        assert!(changed(|s| s.muted = !s.muted));
        assert!(changed(|s| s.pause_on_fullscreen = !s.pause_on_fullscreen));
        assert!(changed(|s| s.pause_on_maximized = !s.pause_on_maximized));
        assert!(changed(
            |s| s.pause_on_battery_saver = !s.pause_on_battery_saver
        ));
        assert!(changed(|s| s.pause_on_battery = !s.pause_on_battery));
        assert!(changed(|s| s.mute_on_other_audio = !s.mute_on_other_audio));
        assert!(changed(|s| s.default_monitor = "DISPLAY2".into()));
        assert!(changed(
            |s| s.we_assets_override = Some(PathBuf::from("/tmp/assets"))
        ));
        assert!(changed(|s| s.app_rules.push(AppRule {
            exe_name: "com.example.app".into(),
            action: AppRuleAction::default(),
        })));
    }

    #[test]
    fn ui_only_fields_do_not_restart() {
        assert!(!changed(|_| {}));
        assert!(!changed(|s| s.language = "tr".into()));
        assert!(!changed(
            |s| s.global_hotkeys_enabled = !s.global_hotkeys_enabled
        ));
        assert!(!changed(|s| s.close_to_tray = !s.close_to_tray));
        assert!(!changed(|s| s.start_with_windows = !s.start_with_windows));
        assert!(!changed(|s| s.check_for_updates = !s.check_for_updates));
        assert!(!changed(|s| s.include_prereleases = !s.include_prereleases));
        assert!(!changed(|s| s.playlist_interval_minutes = 15));
        assert!(!changed(
            |s| s.playlist_favorites_only = !s.playlist_favorites_only
        ));
        assert!(!changed(|s| s.playlist_shuffle = !s.playlist_shuffle));
        assert!(!changed(|s| s
            .extra_library_dirs
            .push(PathBuf::from("/tmp/more"))));
    }
}
