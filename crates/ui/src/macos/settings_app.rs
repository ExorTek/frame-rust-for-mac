//! On/off settings saved as soon as they are switched on macOS, without "Save & Apply". A child
//! module of `app` so it can reach the manager's private state.

use super::UiApp;
use crate::ipc::ToggleSetting;

impl UiApp {
    /// Applies and saves one toggle. The page already shows the new value; on failure only that
    /// switch is put back, so other unsaved settings on the page are kept.
    pub(super) fn set_toggle(&mut self, setting: ToggleSetting, value: bool) {
        let old = self.settings.clone();
        let applied = match setting {
            ToggleSetting::CloseToTray => {
                self.settings.close_to_tray = value;
                Ok(())
            }
            ToggleSetting::GlobalHotkeys => {
                self.settings.global_hotkeys_enabled = value;
                self.sync_global_hotkeys();
                if value && self.hotkeys.is_none() {
                    Err(self.tr_ui(
                        "toast.hotkeysFailed",
                        "Global shortcuts could not be registered",
                    ))
                } else {
                    Ok(())
                }
            }
        };
        let Err(err) = applied.and_then(|()| self.settings.save(&self.config_path)) else {
            return;
        };
        tracing::warn!("switching {setting:?} failed: {err}");
        self.settings = old;
        if setting == ToggleSetting::GlobalHotkeys {
            self.sync_global_hotkeys();
        }
        let current = match setting {
            ToggleSetting::CloseToTray => self.settings.close_to_tray,
            ToggleSetting::GlobalHotkeys => self.settings.global_hotkeys_enabled,
        };
        if let Some(ref session) = self.session {
            session.push_toggle_failed(setting, current, &err);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ipc::{ToggleSetting, UiRequest};

    #[test]
    fn set_toggle_parses_only_known_settings() {
        let req_toggle: UiRequest =
            serde_json::from_str(r#"{"cmd":"setToggle","setting":"closeToTray","value":true}"#)
                .unwrap();
        assert!(matches!(
            req_toggle,
            UiRequest::SetToggle {
                setting: ToggleSetting::CloseToTray,
                value: true
            }
        ));
        assert!(
            serde_json::from_str::<UiRequest>(
                r#"{"cmd":"setToggle","setting":"highPerfGpu","value":true}"#
            )
            .is_err()
        );
    }

    #[test]
    fn save_settings_is_manual_unless_auto_is_sent() {
        let body = r#""target_fps":30,"master_volume":50,"muted":false,"pause_on_fullscreen":true,"pause_on_maximized":false,"pause_on_battery_saver":true,"high_perf_gpu":false,"extra_library_dirs":[]"#;
        let auto_of = |json: String| match serde_json::from_str::<UiRequest>(&json).unwrap() {
            UiRequest::SaveSettings { auto, .. } => auto,
            _ => panic!("not a saveSettings request"),
        };
        assert!(!auto_of(format!(r#"{{"cmd":"saveSettings",{body}}}"#)));
        assert!(auto_of(format!(
            r#"{{"cmd":"saveSettings",{body},"auto":true}}"#
        )));
    }
}
