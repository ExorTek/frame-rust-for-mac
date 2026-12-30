//! Places follow the screen's edges when a work area changes size.
//!
//! A place is kept in points from the top left of a monitor's work area. After a scaling change
//! ("More Space") or a moved Dock the work area has another size, and a widget left at the right
//! edge would stay at the old distance from the left. So the size each monitor had when its places
//! were last right is kept beside them (`widget-screens.json`), and a widget in the right or
//! bottom half keeps its distance to that edge instead.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{self, Paths, Places};

/// Smaller changes are rounding, not a new size.
const TOLERANCE: f32 = 0.5;

/// The work-area size in points of each monitor, by name, when its places were last right.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Seen {
    pub screens: BTreeMap<String, [f32; 2]>,
}

/// Where `Seen` is kept: beside the places.
#[must_use]
pub fn seen_path(paths: &Paths) -> PathBuf {
    paths.places.with_file_name("widget-screens.json")
}

/// One axis: a corner past the middle keeps its distance to the far edge.
fn along(at: f32, old: f32, new: f32) -> f32 {
    if at > old / 2.0 { new - (old - at) } else { at }
}

/// Moves the places of each monitor whose work area changed size, and records the sizes `now`
/// (monitor name, work-area width and height in points). `true` when anything changed.
pub fn follow(places: &mut Places, seen: &mut Seen, now: &[(String, [f32; 2])]) -> bool {
    let mut changed = false;
    for (name, size) in now {
        let size = *size;
        if !(size[0].is_finite() && size[1].is_finite() && size[0] > 0.0 && size[1] > 0.0) {
            continue;
        }
        match seen.screens.get(name).copied() {
            Some(old)
                if (old[0] - size[0]).abs() <= TOLERANCE
                    && (old[1] - size[1]).abs() <= TOLERANCE => {}
            Some(old) => {
                for place in places.places.values_mut().filter(|p| p.monitor == *name) {
                    place.x = along(place.x, old[0], size[0]).round();
                    place.y = along(place.y, old[1], size[1]).round();
                }
                seen.screens.insert(name.clone(), size);
                changed = true;
            }
            None => {
                seen.screens.insert(name.clone(), size);
                changed = true;
            }
        }
    }
    changed
}

/// The places, moved first when a work area changed size since they were last right.
#[must_use]
pub fn load_places(paths: &Paths, now: &[(String, [f32; 2])]) -> Places {
    let mut places: Places = config::load(&paths.places);
    let seen_file = seen_path(paths);
    let mut seen: Seen = config::load(&seen_file);
    let before = places.clone();
    if follow(&mut places, &mut seen, now) {
        // Places first: should the second write fail, the next look moves them again rather
        // than leaving moved places with the old sizes.
        if places != before
            && let Err(err) = config::save(&paths.places, &places)
        {
            tracing::warn!("saving widget places: {err}");
            return places;
        }
        if let Err(err) = config::save(&seen_file, &seen) {
            tracing::warn!("saving widget screens: {err}");
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Place;

    fn place(monitor: &str, x: f32, y: f32) -> Place {
        Place {
            monitor: monitor.into(),
            x,
            y,
        }
    }

    fn places(list: &[(&str, Place)]) -> Places {
        Places {
            places: list
                .iter()
                .map(|(id, p)| ((*id).to_string(), p.clone()))
                .collect(),
        }
    }

    fn seen(list: &[(&str, [f32; 2])]) -> Seen {
        Seen {
            screens: list.iter().map(|(n, s)| ((*n).to_string(), *s)).collect(),
        }
    }

    fn now(list: &[(&str, [f32; 2])]) -> Vec<(String, [f32; 2])> {
        list.iter().map(|(n, s)| ((*n).to_string(), *s)).collect()
    }

    #[test]
    fn right_edge_widget_follows_a_wider_screen() {
        let mut p = places(&[("a", place("1", 1216.0, 16.0))]);
        let mut s = seen(&[("1", [1512.0, 944.0])]);
        assert!(follow(&mut p, &mut s, &now(&[("1", [1800.0, 1131.0])])));
        assert_eq!(p.places["a"], place("1", 1504.0, 16.0));
        assert_eq!(s.screens["1"], [1800.0, 1131.0]);
    }

    #[test]
    fn right_edge_widget_follows_a_narrower_screen() {
        let mut p = places(&[("a", place("1", 1504.0, 16.0))]);
        let mut s = seen(&[("1", [1800.0, 1131.0])]);
        assert!(follow(&mut p, &mut s, &now(&[("1", [1512.0, 944.0])])));
        assert_eq!(p.places["a"], place("1", 1216.0, 16.0));
    }

    #[test]
    fn bottom_widget_keeps_its_distance_to_the_bottom() {
        let mut p = places(&[("a", place("1", 16.0, 800.0))]);
        let mut s = seen(&[("1", [1512.0, 944.0])]);
        follow(&mut p, &mut s, &now(&[("1", [1512.0, 1000.0])]));
        assert_eq!(p.places["a"], place("1", 16.0, 856.0));
    }

    #[test]
    fn top_left_widget_stays() {
        let mut p = places(&[("a", place("1", 40.0, 40.0))]);
        let mut s = seen(&[("1", [1512.0, 944.0])]);
        follow(&mut p, &mut s, &now(&[("1", [1800.0, 1131.0])]));
        assert_eq!(p.places["a"], place("1", 40.0, 40.0));
    }

    #[test]
    fn other_monitor_is_left_alone() {
        let mut p = places(&[("a", place("2", 1216.0, 16.0))]);
        let mut s = seen(&[("1", [1512.0, 944.0]), ("2", [1512.0, 944.0])]);
        follow(
            &mut p,
            &mut s,
            &now(&[("1", [1800.0, 1131.0]), ("2", [1512.0, 944.0])]),
        );
        assert_eq!(p.places["a"], place("2", 1216.0, 16.0));
    }

    #[test]
    fn first_sight_only_records() {
        let mut p = places(&[("a", place("1", 1216.0, 16.0))]);
        let mut s = Seen::default();
        assert!(follow(&mut p, &mut s, &now(&[("1", [1800.0, 1131.0])])));
        assert_eq!(p.places["a"], place("1", 1216.0, 16.0));
        assert_eq!(s.screens["1"], [1800.0, 1131.0]);
    }

    #[test]
    fn same_size_changes_nothing() {
        let mut p = places(&[("a", place("1", 1216.0, 16.0))]);
        let mut s = seen(&[("1", [1512.0, 944.0])]);
        assert!(!follow(&mut p, &mut s, &now(&[("1", [1512.3, 944.0])])));
        assert_eq!(p.places["a"], place("1", 1216.0, 16.0));
    }

    #[test]
    fn a_monitor_that_is_gone_keeps_its_size() {
        let mut p = places(&[("a", place("2", 1216.0, 16.0))]);
        let mut s = seen(&[("2", [1512.0, 944.0])]);
        assert!(!follow(&mut p, &mut s, &now(&[])));
        assert_eq!(s.screens["2"], [1512.0, 944.0]);
    }

    #[test]
    fn load_places_moves_saves_and_moves_once() {
        let dir = std::env::temp_dir().join(format!("frame-edges-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::in_data_folder(&dir);
        config::save(&paths.places, &places(&[("a", place("1", 1216.0, 16.0))])).unwrap();
        config::save(&seen_path(&paths), &seen(&[("1", [1512.0, 944.0])])).unwrap();
        let wide = now(&[("1", [1800.0, 1131.0])]);
        assert_eq!(load_places(&paths, &wide).places["a"].x, 1504.0);
        // Read back from the files, not moved a second time.
        assert_eq!(load_places(&paths, &wide).places["a"].x, 1504.0);
        let on_disk: Seen = config::load(&seen_path(&paths));
        assert_eq!(on_disk.screens["1"], [1800.0, 1131.0]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
