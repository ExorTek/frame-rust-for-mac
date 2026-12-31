//! Brings over the folders and playlists of Wallpaper Engine from its `config.json`, which is only
//! read. What is in it, for each Windows user:
//!
//! - `general.browser.folders`: folders with a `title`, the wallpapers as the keys of `items`
//!   (Workshop IDs, or paths) and more folders in `subfolders`.
//! - `general.wallpaperconfig.selectedwallpapers.<screen>.playlist`: the playlist a screen plays,
//!   with its wallpaper files in `items` and a `name`, which is empty if it was never saved.

use std::path::Path;

use frame_scene::{NamedPlaylist, normalize_wallpaper_key};
use serde_json::Value;

/// A folder or playlist as Wallpaper Engine has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeList {
    /// Its name; folders inside folders are `Outer / Inner`.
    pub name: String,
    /// Workshop IDs or file paths.
    pub items: Vec<String>,
}

/// Everything there is to import.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WeLists {
    /// Folders of the wallpaper browser.
    pub folders: Vec<WeList>,
    /// Playlists of the screens.
    pub playlists: Vec<WeList>,
}

/// A wallpaper of the library, as far as matching needs it.
pub struct Known<'a> {
    /// Workshop ID, or the name of its folder.
    pub id: &'a str,
    /// Its key in folders and playlists.
    pub key: &'a str,
}

/// What an import changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Added {
    /// Lists that are new or got wallpapers.
    pub lists: usize,
    /// Entries of those lists whose wallpaper is not in the library.
    pub missing: usize,
}

/// Reads the lists of `user`. A config without that user is read for all of its users.
pub fn read_lists(config: &str, user: Option<&str>) -> Result<WeLists, String> {
    let root: Value = serde_json::from_str(config.trim_start_matches('\u{feff}'))
        .map_err(|err| err.to_string())?;
    let users = root.as_object().ok_or("not a settings file")?;
    let own = |name: &str| user.is_some_and(|user| user.eq_ignore_ascii_case(name));
    let only_own = users.keys().any(|name| own(name));
    let mut lists = WeLists::default();
    for (name, settings) in users {
        let Some(general) = settings.get("general") else {
            continue;
        };
        if only_own && !own(name) {
            continue;
        }
        read_folders(&general["browser"]["folders"], "", &mut lists.folders);
        let screens = general["wallpaperconfig"]["selectedwallpapers"].as_object();
        for screen in screens.into_iter().flat_map(|screens| screens.values()) {
            let playlist = &screen["playlist"];
            let items: Vec<String> = playlist["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect();
            // Screens that play the same list have it once.
            if items.is_empty() || lists.playlists.iter().any(|known| known.items == items) {
                continue;
            }
            let name = playlist["name"].as_str().unwrap_or("").trim();
            let name = if name.is_empty() {
                format!("Wallpaper Engine {}", lists.playlists.len() + 1)
            } else {
                name.to_string()
            };
            lists.playlists.push(WeList { name, items });
        }
    }
    Ok(lists)
}

fn read_folders(folders: &Value, outer: &str, into: &mut Vec<WeList>) {
    for folder in folders.as_array().into_iter().flatten() {
        let title = folder["title"].as_str().unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }
        let name = if outer.is_empty() {
            title.to_string()
        } else {
            format!("{outer} / {title}")
        };
        let items: Vec<String> = folder["items"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(item, _)| item.clone())
            .collect();
        if !items.is_empty() {
            into.push(WeList {
                name: name.clone(),
                items,
            });
        }
        read_folders(&folder["subfolders"], &name, into);
    }
}

/// The key of the library's wallpaper that `item` stands for: its ID, its folder or a file in it.
fn find<'a>(item: &str, library: &'a [Known<'a>]) -> Option<&'a str> {
    if !item.contains(['/', '\\']) {
        return library.iter().find(|w| w.id == item).map(|w| w.key);
    }
    let file = normalize_wallpaper_key(Path::new(item));
    let here = library.iter().find(|w| {
        file.strip_prefix(w.key)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    // A Workshop item is the same one wherever Steam keeps it: under Proton its path starts with
    // a drive letter, and a Steam library can have moved.
    here.or_else(|| {
        let id = workshop_id(item)?;
        library.iter().find(|w| w.id == id)
    })
    .map(|w| w.key)
}

/// The ID of the Workshop item that `path` is in, if it is in one of Wallpaper Engine's.
pub(crate) fn workshop_id(path: &str) -> Option<&str> {
    let mut parts = path.split(['/', '\\']);
    parts.find(|part| *part == "431960")?;
    parts
        .next()
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Adds `imported` to the lists that are already here. A list of the same name gets the wallpapers
/// it does not have; nothing is taken away, so importing twice changes nothing the second time.
pub fn merge(
    existing: &mut Vec<NamedPlaylist>,
    imported: &[WeList],
    library: &[Known<'_>],
) -> Added {
    let mut added = Added::default();
    for list in imported {
        let mut keys: Vec<String> = Vec::new();
        for item in &list.items {
            match find(item, library) {
                Some(key) if !keys.iter().any(|known| known == key) => keys.push(key.to_string()),
                Some(_) => {}
                None => added.missing += 1,
            }
        }
        if keys.is_empty() {
            continue;
        }
        let same_name = |known: &&mut NamedPlaylist| {
            known.name.trim().to_lowercase() == list.name.to_lowercase()
        };
        if let Some(known) = existing.iter_mut().find(same_name) {
            let before = known.items.len();
            keys.retain(|key| !known.items.contains(key));
            known.items.extend(keys);
            added.lists += usize::from(known.items.len() > before);
        } else {
            let mut number = existing.len();
            let id = loop {
                number += 1;
                let id = format!("we-{number}");
                if !existing.iter().any(|known| known.id == id) {
                    break id;
                }
            };
            existing.push(NamedPlaylist {
                id,
                name: list.name.clone(),
                items: keys,
            });
            added.lists += 1;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real file, with made-up contents.
    const CONFIG: &str = r#"{
        "?installdirectory": "C:/x",
        "Someone": {"general": {
            "browser": {"folders": [
                {"title": "Night", "type": "folder", "items": {"111": 1, "999": 1},
                 "subfolders": [{"title": "City", "type": "folder", "items": {"222": 1}, "subfolders": []}]},
                {"title": "Empty", "items": {}, "subfolders": []}
            ]},
            "wallpaperconfig": {"selectedwallpapers": {
                "Monitor0": {"file": "a"},
                "Monitor1": {"file": "b", "playlist": {"name": "", "items": [
                    "C:/Steam/431960/222/scene.pkg", "C:/Steam/431960/111/clip.mp4"]}},
                "Monitor2": {"playlist": {"name": "Mine", "items": ["C:/Steam/431960/111/clip.mp4"]}}
            }}
        }},
        "Other": {"general": {"browser": {"folders": [{"title": "Theirs", "items": {"111": 1}}]}}}
    }"#;

    /// The key of a wallpaper's folder as this system writes keys.
    fn key(id: &str) -> String {
        normalize_wallpaper_key(Path::new(&format!("C:/Steam/431960/{id}")))
    }

    fn library(keys: &[String; 3]) -> [Known<'_>; 3] {
        ["111", "222", "22"].map(|id| Known {
            id,
            key: &keys[match id {
                "111" => 0,
                "222" => 1,
                _ => 2,
            }],
        })
    }

    #[test]
    fn reads_the_folders_and_screen_playlists_of_one_user() {
        let lists = read_lists(CONFIG, Some("someone")).expect("lists");
        let names = |lists: &[WeList]| lists.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&lists.folders), ["Night", "Night / City"]);
        assert_eq!(names(&lists.playlists), ["Wallpaper Engine 1", "Mine"]);
        // A user the file does not know gets everybody's.
        let all = read_lists(CONFIG, Some("nobody")).expect("lists");
        assert_eq!(all.folders.len(), 3);
        assert!(read_lists("[]", None).is_err());
        assert!(read_lists("{", None).is_err());
    }

    #[test]
    fn matches_wallpapers_and_adds_nothing_twice() {
        let lists = read_lists(CONFIG, Some("Someone")).expect("lists");
        let keys = ["111", "222", "22"].map(key);
        let library = library(&keys);
        let mut folders = vec![NamedPlaylist {
            id: "mine".into(),
            name: "night".into(),
            items: vec!["c:/elsewhere".into()],
        }];
        let added = merge(&mut folders, &lists.folders, &library);
        // `999` is not in the library.
        assert_eq!(
            added,
            Added {
                lists: 2,
                missing: 1
            }
        );
        assert_eq!(folders[0].items, ["c:/elsewhere".to_string(), key("111")]);
        assert_eq!(folders[1].name, "Night / City");
        assert_eq!(merge(&mut folders, &lists.folders, &library).lists, 0);
        assert_eq!(folders.len(), 2);

        let mut playlists = Vec::new();
        merge(&mut playlists, &lists.playlists, &library);
        // Files are found by the folder they are in, in the order of the list; `222` is not `22`.
        assert_eq!(playlists[0].items, [key("222"), key("111")]);
        assert_ne!(playlists[0].id, playlists[1].id);
    }

    #[test]
    fn a_workshop_item_is_found_by_its_id_when_steam_keeps_it_elsewhere() {
        let keys = ["111", "222", "22"].map(key);
        let library = library(&keys);
        let moved = "Z:\\home\\me\\steamapps\\workshop\\content\\431960\\222\\scene.pkg";
        assert_eq!(find(moved, &library), Some(keys[1].as_str()));
        assert_eq!(find("Z:/431960/333/scene.pkg", &library), None);
        assert_eq!(find("D:/pictures/111/a.png", &library), None);
    }
}
