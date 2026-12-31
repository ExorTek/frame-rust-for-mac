//! Manager side of the Steam Workshop downloads (ADR 0008): IPC requests, job results and state
//! pushes. A child module of `app` so it can reach the manager's private state.

use std::collections::{BTreeSet, VecDeque};

use super::{UiApp, UiRequest, UiToast};
use crate::steam::{Job, Outcome};
use crate::we_import::workshop_id;

/// The Workshop ID of a library wallpaper: its folder's, else the one it was read with.
fn wallpaper_workshop_id<'a>(key: &'a str, id: &'a str) -> &'a str {
    workshop_id(key).unwrap_or(id)
}

/// Queues the `ids` that are neither in the library (`have`) nor queued; returns how many.
fn queue_missing<'a>(
    queue: &mut VecDeque<String>,
    ids: impl IntoIterator<Item = &'a String>,
    have: &BTreeSet<&str>,
) -> usize {
    let before = queue.len();
    for id in ids {
        if !have.contains(id.as_str()) && !queue.contains(id) {
            queue.push_back(id.clone());
        }
    }
    queue.len() - before
}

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
                self.steam_queue.clear();
                self.steam_favorite_ids.clear();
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

    /// Queues the Steam favorites that are not in the library for download and starts the first;
    /// says so in a sentence for the import's message, or `None` when nothing is missing.
    pub(super) fn download_steam_favorites(&mut self, ids: &BTreeSet<String>) -> Option<String> {
        let have: BTreeSet<&str> = self
            .library
            .iter()
            .map(|w| wallpaper_workshop_id(&w.norm_key, &w.id))
            .collect();
        let added = queue_missing(&mut self.steam_queue, ids, &have);
        if added == 0 {
            return None;
        }
        self.steam_favorite_ids
            .extend(self.steam_queue.iter().cloned());
        let count = self.steam_queue.len().to_string();
        if self.steam_user().is_none() {
            if !self.steam.busy()
                && let Err(err) = self.steam.start_sign_in()
            {
                tracing::warn!("steam sign-in for the favorites: {err}");
            }
            self.push_steam();
            return Some(self.tr_ui_fmt(
                "steam.toast.favoritesSignIn",
                "Sign in to Steam to download {count} favorites",
                &[("count", count.as_str())],
            ));
        }
        self.start_next_favorite();
        Some(self.tr_ui_fmt(
            "steam.toast.favoritesQueued",
            "Downloading {count} favorites from the Workshop…",
            &[("count", count.as_str())],
        ))
    }

    /// Starts the next queued favorite when Steam is free and signed in.
    fn start_next_favorite(&mut self) {
        if self.steam_queue.is_empty() || self.steam.busy() {
            return;
        }
        let Some(user) = self.steam_user() else {
            return;
        };
        while !self.steam.busy()
            && let Some(id) = self.steam_queue.pop_front()
        {
            match self.steam.start_workshop(&user, &id) {
                Ok(_) => {
                    self.push_steam();
                    return;
                }
                Err(err) => {
                    tracing::warn!("steam favorite {id} not started: {err}");
                    self.steam_favorite_ids.remove(&id);
                }
            }
        }
    }

    /// Marks the downloaded Workshop item `id` as a favorite if it came from the Steam favorites.
    fn mark_downloaded_favorite(&mut self, id: &str) {
        if !self.steam_favorite_ids.remove(id) {
            return;
        }
        let mut added = false;
        for wallpaper in &mut self.library {
            if wallpaper_workshop_id(&wallpaper.norm_key, &wallpaper.id) == id
                && !self.settings.favorites.contains(&wallpaper.norm_key)
            {
                wallpaper.is_favorite = true;
                self.settings.favorites.push(wallpaper.norm_key.clone());
                added = true;
            }
        }
        if added {
            self.save_settings();
        }
    }

    pub(super) fn poll_steam(&mut self) {
        let (finished, changed) = self.steam.poll();
        for (job, account, result) in finished {
            self.finish_steam_job(&job, account, result);
        }
        self.start_next_favorite();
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
        // The rest of the favorites cannot download now either.
        if matches!(result, Ok(Outcome::NotOwned | Outcome::LoginRequired))
            || matches!(&result, Err(err) if err == "cancelled")
        {
            self.steam_queue.clear();
            self.steam_favorite_ids.clear();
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
                        self.mark_downloaded_favorite(id);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_favorites_are_queued_once() {
        let ids: BTreeSet<String> = ["1", "2", "3"].map(String::from).into();
        let have: BTreeSet<&str> = ["2"].into();
        let mut queue = VecDeque::new();
        assert_eq!(queue_missing(&mut queue, &ids, &have), 2);
        assert_eq!(queue, ["1", "3"]);
        // A second import adds nothing that is already waiting.
        assert_eq!(queue_missing(&mut queue, &ids, &have), 0);
        assert_eq!(queue.len(), 2);
    }

    #[test]
    fn the_folder_names_the_workshop_item() {
        // `project.json` can carry the ID of the wallpaper this one was made from.
        let key = "/lib/steamapps/workshop/content/431960/123/project.json";
        assert_eq!(wallpaper_workshop_id(key, "999"), "123");
        assert_eq!(wallpaper_workshop_id("/elsewhere/clip", "clip"), "clip");
    }
}
