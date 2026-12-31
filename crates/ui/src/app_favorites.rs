//! The favorites from Steam: read when the button in the settings is pressed, never on their own.

use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use super::{UiApp, UiToast};
use crate::steam_favorites::{FavoritesError, fetch_favorites, find_installed, profile_link};
use crate::we_import::Known;

/// Brings the Workshop IDs of the favorites while they are being read.
pub(super) type SteamImport = Receiver<Result<BTreeSet<String>, FavoritesError>>;

impl UiApp {
    /// Takes over the Steam profile that `text` links to; no text forgets the known one. Says what
    /// is wrong if it is not such a link.
    pub(super) fn set_steam_profile(&mut self, text: &str) -> Result<(), String> {
        self.settings.steam_profile = if text.trim().is_empty() {
            String::new()
        } else {
            profile_link(text).ok_or_else(|| self.no_steam_profile())?
        };
        Ok(())
    }

    /// Starts to read the favorites of the profile that `text` links to.
    pub(super) fn import_steam_favorites(&mut self, text: &str) {
        if self.steam_import.is_some() {
            return;
        }
        let Some(link) = profile_link(text) else {
            self.push_state_to_ui(Some(UiToast {
                kind: "error".into(),
                message: self.no_steam_profile(),
            }));
            return;
        };
        self.settings.steam_profile.clone_from(&link);
        self.save_settings();
        let (tx, rx) = mpsc::channel();
        self.steam_import = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(fetch_favorites(&link));
            // Show them now, not at the loop's next timed wake-up.
            crate::window::wake_main_loop();
        });
        self.push_state_to_ui(Some(UiToast {
            kind: "info".into(),
            message: self.tr_ui(
                "toast.steamFavoritesReading",
                "Reading your favorites from Steam…",
            ),
        }));
    }

    /// Takes the answer once it is there. Runs on every turn of the event loop.
    pub(super) fn tick_steam_import(&mut self) {
        let Some(import) = &self.steam_import else {
            return;
        };
        let favorites = match import.try_recv() {
            Ok(favorites) => favorites,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(FavoritesError::Failed("it stopped halfway".to_string()))
            }
        };
        self.steam_import = None;
        let (kind, message) = match favorites {
            Ok(ids) if ids.is_empty() => (
                "info",
                self.tr_ui(
                    "toast.steamFavoritesNone",
                    "This Steam profile has no Wallpaper Engine favorites",
                ),
            ),
            Ok(ids) => ("ok", self.add_steam_favorites(&ids)),
            Err(error) => {
                tracing::warn!(?error, "could not read the favorites from Steam");
                ("error", self.steam_import_error(&error))
            }
        };
        self.push_state_to_ui(Some(UiToast {
            kind: kind.into(),
            message,
        }));
    }

    /// Adds the installed ones to the favorites here, where all others stay, and tells how many.
    fn add_steam_favorites(&mut self, ids: &BTreeSet<String>) -> String {
        // Wallpapers that arrived since the last look count too.
        self.rescan_library();
        let library: Vec<Known<'_>> = self
            .library
            .iter()
            .map(|w| Known {
                id: &w.id,
                key: &w.norm_key,
            })
            .collect();
        let (mut keys, missing) = find_installed(ids, &library);
        keys.retain(|key| !self.settings.favorites.iter().any(|known| known == key));
        let new: BTreeSet<String> = keys.into_iter().map(str::to_string).collect();
        for wallpaper in &mut self.library {
            wallpaper.is_favorite |= new.contains(&wallpaper.norm_key);
        }
        let (count, added, missing) = (
            ids.len().to_string(),
            new.len().to_string(),
            missing.to_string(),
        );
        self.settings.favorites.extend(new);
        self.save_settings();
        let done = self.tr_ui_fmt(
            "toast.steamFavoritesDone",
            "Favorites on Steam: {count}. Added here: {added}, not in your library: {missing}",
            &[
                ("count", count.as_str()),
                ("added", added.as_str()),
                ("missing", missing.as_str()),
            ],
        );
        // macOS downloads the missing ones from the Workshop.
        match self.download_steam_favorites(ids) {
            Some(more) => format!("{done} {more}"),
            None => done,
        }
    }

    fn steam_import_error(&self, error: &FavoritesError) -> String {
        match error {
            FavoritesError::NoProfile => self.no_steam_profile(),
            FavoritesError::Private => self.tr_ui(
                "toast.steamFavoritesPrivate",
                "This Steam profile is private. Make it public on Steam for the import; you can hide it again afterwards.",
            ),
            FavoritesError::Failed(error) => self.tr_ui_fmt(
                "toast.steamFavoritesFailed",
                "Could not read the favorites from Steam: {error}",
                &[("error", error.as_str())],
            ),
        }
    }

    fn no_steam_profile(&self) -> String {
        self.tr_ui(
            "toast.steamFavoritesNoProfile",
            "There is no Steam profile at this link. It should look like https://steamcommunity.com/id/name",
        )
    }
}
