//! macOS parts of the manager loop and its web view session: Finder and System Settings,
//! system language, page pushes and the silent-audio notice. A child module of `app` so it can
//! reach the manager's private state; `app.rs` keeps one-line hooks (ADR 0009).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use frame_desktop_host::{MacMenuState, MacTrayCommand, MacTrayLabels, PLAYBACK_SPEEDS};
use frame_scene::normalize_wallpaper_key;

use super::{UiApp, UiSession, UiToast, filled_playlists};
use crate::i18n::tr_or;
use crate::ipc::{ToggleSetting, UiRequest};
use crate::recents::{Recents, menu_recents};

// The menu has a slot for each recent wallpaper the list keeps.
const _: () = assert!(crate::recents::MAX_RECENTS == frame_desktop_host::MAX_RECENTS);

/// Shows the settings page; a fixed script, no outside data.
const SHOW_SETTINGS: &str = "window.__frameApp && window.__frameApp.switchView(\"settings\");";

/// Picture files the menu can show as a preview (not video previews).
const STILL_PREVIEWS: [&str; 7] = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic"];

/// App-side state of the menu bar menu.
pub(super) struct MacTray {
    recents: RefCell<Recents>,
    /// Wallpapers behind the menu's recent entries, in menu order.
    shown_recents: RefCell<Vec<PathBuf>>,
    /// Playlist ids behind the menu's playlist entries; entry 0 is all wallpapers.
    shown_playlists: RefCell<Vec<Option<String>>>,
    /// Pids of the running workers, read by the resource line while the menu is open.
    workers: Rc<RefCell<Vec<u32>>>,
    /// Show the settings page once the window that is opening has loaded.
    settings_on_bootstrap: bool,
}

impl MacTray {
    pub(super) fn new(config_path: &Path) -> Self {
        Self {
            recents: RefCell::new(Recents::load(config_path.with_file_name("recents.json"))),
            shown_recents: RefCell::default(),
            shown_playlists: RefCell::default(),
            workers: Rc::default(),
            settings_on_bootstrap: false,
        }
    }
}

/// Labels of the macOS menu in `language`.
pub(super) fn mac_tray_labels(language: &str) -> MacTrayLabels {
    let d = MacTrayLabels::default();
    if language == "en" {
        return d;
    }
    let t = |key: &str, fallback: &str| tr_or(language, key, fallback).to_string();
    MacTrayLabels {
        previous: t("tray.previous", &d.previous),
        shuffle: t("tray.shuffle", &d.shuffle),
        speed: t("tray.speed", &d.speed),
        recents: t("tray.recents", &d.recents),
        no_recents: t("tray.noRecents", &d.no_recents),
        playlists: t("tray.playlists", &d.playlists),
        all_wallpapers: t("tray.allWallpapers", &d.all_wallpapers),
        settings: t("tray.settings", &d.settings),
        quit: t("tray.quit", &d.quit),
    }
}

/// Selects the folder in Finder. Plain `open` would launch a folder named like a bundle.
pub(super) fn show_folder(dir: &Path) {
    // `status` also reaps the child; `open` returns at once.
    let _ = Command::new("/usr/bin/open").arg("-R").arg(dir).status();
}

/// Opens System Settings > Displays.
pub(super) fn open_display_settings() -> Result<(), String> {
    Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Displays-Settings.extension")
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

pub(super) fn detect_system_language() -> &'static str {
    let preferred = objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|l| l.to_string())
        .unwrap_or_default();
    language_for(&preferred)
}

/// The UI language for a preferred language such as `ru-RU`, as upstream picks it on Linux.
fn language_for(preferred: &str) -> &'static str {
    let lower = preferred.to_ascii_lowercase();
    // Traditional Chinese: `zh-Hant-TW`, `zh-TW`, `zh-HK`, `zh-MO`.
    if ["zh-hant", "zh-tw", "zh-hk", "zh-mo"]
        .iter()
        .any(|tag| lower.starts_with(tag))
    {
        return "zh-TW";
    }
    match preferred.split('-').next() {
        Some("zh") => "zh-CN",
        Some("tr") => "tr",
        Some("es") => "es",
        Some("ar") => "ar",
        Some("pt") => "pt-BR",
        Some("vi") => "vi",
        Some("fa") => "fa",
        Some("fr") => "fr",
        Some("ru") => "ru",
        _ => "en",
    }
}

impl UiSession {
    /// Puts one instant switch back to `value` and shows `message`.
    pub(super) fn push_toggle_failed(&self, setting: ToggleSetting, value: bool, message: &str) {
        let setting = match setting {
            ToggleSetting::CloseToTray => "closeToTray",
            ToggleSetting::GlobalHotkeys => "globalHotkeys",
        };
        let Ok(message) = serde_json::to_string(message) else {
            return;
        };
        let script = format!(
            "window.__frameToggleFailed && window.__frameToggleFailed(\"{setting}\", {value}, {message});"
        );
        let _ = self.webview.evaluate_script(&script);
    }

    pub(super) fn push_steam_state(&self, state: &crate::steam::SteamUiState) {
        let Ok(json) = serde_json::to_string(state) else {
            return;
        };
        let script = format!("window.__frameReceiveSteam && window.__frameReceiveSteam({json});");
        let _ = self.webview.evaluate_script(&script);
    }

    fn push_running_apps(&self, apps: &[crate::running_apps::RunningApp]) {
        let Ok(json) = serde_json::to_string(apps) else {
            return;
        };
        let script = format!(
            "window.__frameReceiveRunningApps && window.__frameReceiveRunningApps({json});"
        );
        let _ = self.webview.evaluate_script(&script);
    }
}

impl UiApp {
    /// Connects the resource line and fills the menu once the tray exists.
    pub(super) fn init_mac_tray(&mut self) {
        if let Some(tray) = &self.tray {
            let mut sampler =
                crate::macos_usage::UsageSampler::new(Rc::clone(&self.mac_tray.workers));
            tray.set_usage_source(crate::macos_usage::UsageSampler::labels(), move || {
                sampler.values()
            });
        }
        self.sync_mac_tray_labels();
        self.sync_mac_tray();
    }

    pub(super) fn sync_mac_tray_labels(&self) {
        if let Some(tray) = &self.tray {
            tray.set_mac_labels(mac_tray_labels(&self.settings.language));
        }
    }

    /// Brings the menu's preview, speed, recents and playlists up to date, and notes the wallpaper
    /// on screen as the newest recent one.
    pub(super) fn sync_mac_tray(&self) {
        let Some(tray) = &self.tray else {
            return;
        };
        let mac = &self.mac_tray;
        *mac.workers.borrow_mut() = self.supervisor.worker_pids();
        let active = self.supervisor.active_path().map(Path::to_path_buf);
        if let Some(path) = &active {
            mac.recents.borrow_mut().push(path);
        }
        let recents = menu_recents(mac.recents.borrow().paths(), active.as_deref());
        let title_of = |path: &Path| {
            self.find_title_for_path(path).unwrap_or_else(|| {
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            })
        };

        let item = active.as_deref().and_then(|path| {
            let key = normalize_wallpaper_key(path);
            self.library.iter().find(|w| w.norm_key == key)
        });
        let preview = item.and_then(|w| self.previews.get(&w.key)).filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| STILL_PREVIEWS.contains(&e.to_ascii_lowercase().as_str()))
        });
        let has_speed = item.is_none_or(|w| matches!(w.wallpaper_type.as_str(), "Video" | "Scene"));
        let speed = active
            .as_deref()
            .filter(|_| has_speed)
            .map(|path| self.settings.display_override_for_path(path).playback_speed);

        let playlists: Vec<_> = filled_playlists(&self.settings).collect();
        let active_playlist = self
            .settings
            .active_playlist_id
            .as_deref()
            .and_then(|id| playlists.iter().position(|p| p.id == id))
            .map_or(0, |i| i + 1);
        let state = MacMenuState {
            title: active.as_deref().map(title_of),
            preview,
            speed,
            recents: recents.iter().map(|p| title_of(p)).collect(),
            playlists: playlists.iter().map(|p| p.name.clone()).collect(),
            active_playlist,
            shuffle: self.settings.playlist_shuffle,
        };
        *mac.shown_playlists.borrow_mut() = std::iter::once(None)
            .chain(playlists.iter().map(|p| Some(p.id.clone())))
            .collect();
        *mac.shown_recents.borrow_mut() = recents;
        tray.set_mac_state(state);
    }

    /// Runs a command only the macOS menu has.
    pub(super) fn handle_mac_tray(&mut self, command: MacTrayCommand) {
        match command {
            MacTrayCommand::Previous => self.open_recent(0),
            MacTrayCommand::OpenRecent(i) => self.open_recent(usize::from(i)),
            MacTrayCommand::ToggleShuffle => {
                self.settings.playlist_shuffle = !self.settings.playlist_shuffle;
                self.save_settings();
                self.push_state_to_ui(None);
            }
            MacTrayCommand::SetSpeed(i) => {
                if let Some(&speed) = PLAYBACK_SPEEDS.get(usize::from(i)) {
                    self.set_active_speed(speed);
                }
            }
            MacTrayCommand::SelectPlaylist(i) => {
                let id = self
                    .mac_tray
                    .shown_playlists
                    .borrow()
                    .get(usize::from(i))
                    .cloned();
                if let Some(id) = id {
                    self.show_playlist(id);
                    self.push_state_to_ui(None);
                }
            }
            MacTrayCommand::OpenSettings => self.open_settings_page(),
        }
        self.sync_mac_tray();
    }

    /// Shows the `i`-th recent wallpaper of the menu on the main display.
    fn open_recent(&mut self, i: usize) {
        let Some(path) = self.mac_tray.shown_recents.borrow().get(i).cloned() else {
            return;
        };
        let Some(path_text) = path.to_str().map(str::to_string) else {
            return;
        };
        self.handle_ipc(UiRequest::ApplyWallpaper {
            path: path_text,
            title: self.find_title_for_path(&path),
            monitor_key: None,
            save_default: None,
        });
    }

    /// Saves `speed` for the wallpaper on the main display and restarts it with it.
    fn set_active_speed(&mut self, speed: f32) {
        let Some(path) = self.supervisor.active_path().map(Path::to_path_buf) else {
            return;
        };
        let mut display = self.settings.display_override_for_path(&path);
        display.playback_speed = speed;
        self.settings
            .set_full_display_override_for_path(&path, display);
        self.save_settings();
        self.sync_library_overrides();
        let toast = self
            .supervisor
            .reload(&self.settings)
            .err()
            .map(|message| UiToast {
                kind: "error".into(),
                message,
            });
        self.push_state_to_ui(toast);
    }

    /// Opens the window on its settings page; a window that is just opening shows it once its
    /// page has loaded.
    fn open_settings_page(&mut self) {
        let opening = self.session.is_none();
        if let Err(err) = self.open_or_focus_window() {
            tracing::error!("failed to open the settings page: {err}");
            return;
        }
        if opening {
            self.mac_tray.settings_on_bootstrap = true;
        } else if let Some(session) = &self.session {
            let _ = session.webview.evaluate_script(SHOW_SETTINGS);
        }
    }

    /// After the page asked for its first state: the settings page if the menu asked for it.
    pub(super) fn after_bootstrap_mac(&mut self) {
        if std::mem::take(&mut self.mac_tray.settings_on_bootstrap)
            && let Some(session) = &self.session
        {
            let _ = session.webview.evaluate_script(SHOW_SETTINGS);
        }
    }

    /// Starts one pass of the manager loop: an autorelease pool that lives until the pass ends,
    /// and in debug builds the UI asset edits picked up live.
    pub(super) fn begin_loop_pass(&self) -> crate::platform::LoopPool {
        let pool = crate::platform::LoopPool::new();
        #[cfg(debug_assertions)]
        if let Some(change) = crate::dev_assets::take_change()
            && let Some(ref session) = self.session
        {
            let _ = session.webview.evaluate_script(change.script());
        }
        pool
    }

    /// Sends the running apps for the per-app rule picker.
    pub(super) fn list_running_apps(&self) {
        if let Some(ref session) = self.session {
            session.push_running_apps(&crate::running_apps::running_apps());
        }
    }

    /// Tells the open window when no system audio reaches the wallpaper.
    pub(super) fn poll_silent_audio(&mut self) {
        if self.session.is_some() && crate::macos_worker::take_silent_audio() {
            let toast = UiToast {
                kind: "info".into(),
                message: self.tr_ui_fmt(
                    "toast.audioSilent",
                    "No system audio reaches the wallpaper. Allow Frame Rust under System Settings > Privacy & Security > Screen & System Audio Recording.",
                    &[],
                ),
            };
            self.push_state_to_ui(Some(toast));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::language_for;

    #[test]
    fn system_languages_map_to_ui_languages() {
        assert_eq!(language_for("ru-RU"), "ru");
        assert_eq!(language_for("ru"), "ru");
        assert_eq!(language_for("zh-Hans-CN"), "zh-CN");
        assert_eq!(language_for("tr-TR"), "tr");
        assert_eq!(language_for("fa-IR"), "fa");
        assert_eq!(language_for("fr-CA"), "fr");
        assert_eq!(language_for("es-MX"), "es");
        assert_eq!(language_for("ar-SA"), "ar");
        assert_eq!(language_for("pt-PT"), "pt-BR");
        assert_eq!(language_for("vi-VN"), "vi");
        assert_eq!(language_for("zh-Hant-TW"), "zh-TW");
        assert_eq!(language_for("zh-HK"), "zh-TW");
        assert_eq!(language_for("zh-Hans-HK"), "zh-CN");
        assert_eq!(language_for("de-DE"), "en");
        assert_eq!(language_for(""), "en");
    }
}
