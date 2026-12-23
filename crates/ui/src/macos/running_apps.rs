//! Running apps offered by the per-app rule picker in Settings.
//!
//! Lists the apps with a Dock icon (`NSApplicationActivationPolicy::Regular`), by name and bundle
//! ID. A rule stores the bundle ID; the desktop host matches it against the front app.

use std::collections::HashSet;

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use serde::Serialize;

/// One app in the picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningApp {
    /// Localized app name, or the bundle ID when the app has none.
    pub name: String,
    /// Bundle ID as the app reports it (for example `com.apple.Safari`).
    pub bundle_id: String,
}

/// One entry of `NSWorkspace.runningApplications`, before filtering.
#[derive(Debug, Clone)]
struct Entry {
    name: Option<String>,
    bundle_id: Option<String>,
    regular: bool,
}

/// Regular apps with a bundle ID, without `own_bundle_id` or duplicates, sorted by name.
fn tidy(entries: impl IntoIterator<Item = Entry>, own_bundle_id: Option<&str>) -> Vec<RunningApp> {
    let mut seen = HashSet::new();
    let mut apps: Vec<RunningApp> = entries
        .into_iter()
        .filter(|e| e.regular)
        .filter_map(|e| {
            let bundle_id = e.bundle_id.filter(|id| !id.trim().is_empty())?;
            if own_bundle_id.is_some_and(|own| own.eq_ignore_ascii_case(&bundle_id))
                || !seen.insert(bundle_id.to_ascii_lowercase())
            {
                return None;
            }
            let name = e
                .name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| bundle_id.clone());
            Some(RunningApp { name, bundle_id })
        })
        .collect();
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });
    apps
}

/// The running apps with a Dock icon, without this app.
#[must_use]
pub fn running_apps() -> Vec<RunningApp> {
    autoreleasepool(|_| {
        let own = NSRunningApplication::currentApplication()
            .bundleIdentifier()
            .map(|id| id.to_string());
        let entries = NSWorkspace::sharedWorkspace()
            .runningApplications()
            .iter()
            .map(|app| Entry {
                name: app.localizedName().map(|n| n.to_string()),
                bundle_id: app.bundleIdentifier().map(|id| id.to_string()),
                regular: app.activationPolicy() == NSApplicationActivationPolicy::Regular,
            })
            .collect::<Vec<_>>();
        tidy(entries, own.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: Option<&str>, bundle_id: Option<&str>, regular: bool) -> Entry {
        Entry {
            name: name.map(Into::into),
            bundle_id: bundle_id.map(Into::into),
            regular,
        }
    }

    fn app(name: &str, bundle_id: &str) -> RunningApp {
        RunningApp {
            name: name.into(),
            bundle_id: bundle_id.into(),
        }
    }

    #[test]
    fn keeps_regular_apps_with_a_bundle_id_sorted_by_name() {
        let entries = [
            entry(Some("TextEdit"), Some("com.apple.TextEdit"), true),
            entry(Some("Helper"), Some("com.example.helper"), false),
            entry(Some("No ID"), None, true),
            entry(Some("blank"), Some("  "), true),
            entry(Some("archive tool"), Some("com.example.archive"), true),
            entry(Some("Safari"), Some("com.apple.Safari"), true),
        ];
        assert_eq!(
            tidy(entries, None),
            [
                app("archive tool", "com.example.archive"),
                app("Safari", "com.apple.Safari"),
                app("TextEdit", "com.apple.TextEdit"),
            ]
        );
    }

    #[test]
    fn drops_this_app_and_duplicates() {
        let entries = [
            entry(Some("Frame Rust"), Some("com.example.frame"), true),
            entry(Some("Player"), Some("com.example.player"), true),
            entry(Some("Player"), Some("COM.EXAMPLE.PLAYER"), true),
        ];
        assert_eq!(
            tidy(entries, Some("com.example.frame")),
            [app("Player", "com.example.player")]
        );
    }

    #[test]
    fn an_app_without_a_name_shows_its_bundle_id() {
        let entries = [entry(None, Some("com.example.tool"), true)];
        assert_eq!(
            tidy(entries, None),
            [app("com.example.tool", "com.example.tool")]
        );
    }
}
