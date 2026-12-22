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
