//! Manager side of the Steam Workshop downloads (ADR 0008): IPC requests, job results and state
//! pushes. A child module of `app` so it can reach the manager's private state.

use super::{UiApp, UiRequest, UiToast};
use crate::steam::{Job, Outcome};

impl UiApp {
    fn steam_user(&self) -> Option<String> {
        self.settings.steam_user.clone()
    }

    pub(super) fn push_steam(&self) {
        if let Some(ref session) = self.session {
            session.push_steam_state(&self.steam.state(self.settings.steam_user.as_deref()));
        }
    }

    fn steam_toast(&self, kind: &str, message: String) {
        self.push_state_to_ui(Some(UiToast {
            kind: kind.into(),
            message,
        }));
        self.push_steam();
    }

    pub(super) fn handle_steam(&mut self, req: UiRequest) {
        let started = match req {
            UiRequest::SteamStatus => Ok(()),
            UiRequest::SteamSignIn => self.steam.start_sign_in(),
            UiRequest::SteamSignOut => {
                self.steam.sign_out();
                self.settings.steam_user = None;
                let _ = self.settings.save(&self.config_path);
                Ok(())
            }
            UiRequest::WorkshopDownload { id_or_link } => match self.steam_user() {
                Some(user) => self.steam.start_workshop(&user, &id_or_link).map(|_| ()),
                None => self.steam.start_sign_in(),
            },
            UiRequest::WeFilesDownload => match self.steam_user() {
                Some(user) => self.steam.start_we_files(&user),
                None => self.steam.start_sign_in(),
            },
            UiRequest::SteamCancel => {
                self.steam.cancel();
                Ok(())
            }
            _ => Ok(()),
        };
        match started {
            Ok(()) => self.push_steam(),
            Err(err) => self.steam_toast("error", err),
        }
    }

    pub(super) fn poll_steam(&mut self) {
        let (finished, changed) = self.steam.poll();
        for (job, account, result) in finished {
            self.finish_steam_job(&job, account, result);
        }
        if changed {
            self.push_steam();
        }
    }

    fn finish_steam_job(
        &mut self,
        job: &Job,
        account: Option<String>,
        result: Result<Outcome, String>,
    ) {
        if let Some(name) = account
            && self.settings.steam_user.as_deref() != Some(name.as_str())
        {
            self.settings.steam_user = Some(name);
            let _ = self.settings.save(&self.config_path);
        }
        let (kind, message) = match result {
            Ok(Outcome::Done) => {
                // A job that ended after sign-out says nothing about the next account.
                if self.settings.steam_user.is_some() {
                    self.steam.owned = Some(true);
                }
                match job {
                    Job::SignIn if self.settings.steam_user.is_none() => (
                        "error",
                        self.tr_ui(
                            "steam.toast.noAccount",
                            "Steam sign-in did not report the account name; try again",
                        ),
                    ),
                    Job::SignIn => (
                        "ok",
                        self.tr_ui_fmt(
                            "steam.toast.signedIn",
                            "Signed in to Steam as {user}",
                            &[("user", self.settings.steam_user.as_deref().unwrap_or(""))],
                        ),
                    ),
                    Job::Workshop(id) => {
                        self.rescan_library();
                        // Announced here, so the folder watcher must not repeat it.
                        let _ = self.watcher.poll_changes();
                        (
                            "ok",
                            self.tr_ui_fmt(
                                "steam.toast.itemDone",
                                "Workshop item {id} downloaded to Installed",
                                &[("id", id)],
                            ),
                        )
                    }
                    Job::WeFiles => {
                        // Keep a folder the user chose; set ours only when none works.
                        let current_ok = self
                            .settings
                            .we_assets_override
                            .as_ref()
                            .is_some_and(|p| p.is_dir());
                        if !current_ok
                            && let Some(assets) =
                                crate::steam::we_assets_dir().filter(|d| d.is_dir())
                        {
                            self.settings.we_assets_override = Some(assets);
                            let _ = self.settings.save(&self.config_path);
                        }
                        self.rescan_library();
                        (
                            "ok",
                            self.tr_ui("steam.toast.weDone", "Scene files downloaded"),
                        )
                    }
                }
            }
            Ok(Outcome::NotOwned) => {
                self.steam.owned = Some(false);
                (
                    "error",
                    self.tr_ui(
                        "steam.toast.notOwned",
                        "This Steam account does not own Wallpaper Engine",
                    ),
                )
            }
            Ok(Outcome::LoginRequired) => {
                self.steam.sign_out();
                self.settings.steam_user = None;
                let _ = self.settings.save(&self.config_path);
                (
                    "error",
                    self.tr_ui("steam.toast.login", "Steam sign-in expired; sign in again"),
                )
            }
            Ok(Outcome::Failed(line)) => ("error", format!("Steam: {line}")),
            Err(err) if err == "cancelled" => {
                ("info", self.tr_ui("steam.toast.cancelled", "Cancelled"))
            }
            Err(err) => ("error", err),
        };
        tracing::info!("steam job {job:?} ended: {message}");
        self.steam_toast(kind, message);
    }
}
