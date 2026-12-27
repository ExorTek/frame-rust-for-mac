//! macOS parts of the manager loop and its web view session: Finder and System Settings,
//! system language, page pushes and the silent-audio notice. A child module of `app` so it can
//! reach the manager's private state; `app.rs` keeps one-line hooks (ADR 0009).

use std::path::Path;
use std::process::Command;

use super::{UiApp, UiSession, UiToast};
use crate::ipc::ToggleSetting;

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
    match preferred.split('-').next() {
        Some("zh") => "zh-CN",
        Some("tr") => "tr",
        Some("fa") => "fa",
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
        assert_eq!(language_for("de-DE"), "en");
        assert_eq!(language_for(""), "en");
    }
}
