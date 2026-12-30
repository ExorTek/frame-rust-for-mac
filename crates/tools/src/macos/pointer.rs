//! Cursor and click forwarding to web wallpapers.

use frame_desktop_host::{CursorSnapshot, ShortClicks};

/// At most this many short clicks are sent per poll, so a stalled poll cannot flood a page.
const MAX_SHORT_CLICKS: u32 = 3;

/// Turns cursor samples into the mouse events of the web views.
#[derive(Default)]
pub(super) struct Pointer {
    was_down: bool,
    /// The monitor and position of a press that started on the empty desktop.
    drag: Option<(String, i32, i32)>,
    last_sent: Option<(String, i32, i32, u8)>,
    /// The monitor whose page was shown the pointer last (on the desktop or held there), and
    /// where; it hears of it when the pointer leaves.
    shown_on: Option<(String, i32, i32)>,
}

/// One mouse event for the view of `monitor`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PointerEvent {
    pub(super) monitor: String,
    pub(super) at: (i32, i32),
    pub(super) kind: PointerKind,
    /// Part of a short click, whose press and release are sent together.
    short: bool,
}

impl PointerEvent {
    /// Whether the event reaches a display that is `paused`. A release and a leave always go
    /// through, so nothing is left with the button held or hovered; a short click is sent whole
    /// or not at all.
    pub(super) fn reaches(&self, paused: bool) -> bool {
        !paused
            || self.kind == PointerKind::Leave
            || (self.kind == PointerKind::Button(false) && !self.short)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerKind {
    Move(u8),
    Button(bool),
    /// The pointer left the page: over a window of another app, or onto another display. `at`
    /// is where it was last seen on that display.
    Leave,
}

impl Pointer {
    /// `clicks` are the presses and releases no poll saw (see [`ShortClicks`]). Moves are sent
    /// only on the empty desktop or while a press from there is held, then one leave when the
    /// cursor goes over a window or onto another display, so the page's hover state ends. A
    /// display that holds a press hears of the leave after the release.
    pub(super) fn update(
        &mut self,
        cursor: Option<&CursorSnapshot>,
        down: bool,
        clicks: ShortClicks,
    ) -> Vec<PointerEvent> {
        let mut events = Vec::new();
        let event = |monitor: &str, at, kind| PointerEvent {
            monitor: monitor.to_string(),
            at,
            kind,
            short: false,
        };
        let repress = down && self.was_down && clicks.repress;
        let pressed = down && (!self.was_down || repress);
        self.was_down = down;
        // The held press ended before the new one started.
        if repress && let Some((monitor, x, y)) = self.drag.take() {
            events.push(event(&monitor, (x, y), PointerKind::Button(false)));
        }
        // Short clicks came before a press that is down now.
        if pressed {
            self.short_clicks(&mut events, cursor, clicks);
        }
        if let Some(c) = cursor {
            let (x, y) = c.local_px;
            if pressed && c.over_desktop {
                // The page's hover target must be current before the button goes down.
                let hovered = (c.monitor_device.clone(), x, y, 0);
                if self.last_sent.as_ref() != Some(&hovered) {
                    events.push(event(&c.monitor_device, (x, y), PointerKind::Move(0)));
                    self.last_sent = Some(hovered);
                }
                events.push(event(&c.monitor_device, (x, y), PointerKind::Button(true)));
                self.drag = Some((c.monitor_device.clone(), x, y));
            }
            if let Some(drag) = &mut self.drag
                && drag.0 == c.monitor_device
            {
                (drag.1, drag.2) = (x, y);
            }
            // Only the monitor that saw the press sees the button held.
            let held_here = down && self.drag.as_ref().is_some_and(|d| d.0 == c.monitor_device);
            let shown = c.over_desktop || held_here;
            if let Some((monitor, lx, ly)) = self
                .shown_on
                .take_if(|(m, ..)| !shown || *m != c.monitor_device)
            {
                if self.drag.as_ref().is_some_and(|d| d.0 == monitor) {
                    // Told after the release, below.
                } else if monitor == c.monitor_device {
                    events.push(event(&monitor, (x, y), PointerKind::Leave));
                } else {
                    events.push(event(&monitor, (lx, ly), PointerKind::Leave));
                }
            }
            let sample = (c.monitor_device.clone(), x, y, u8::from(held_here));
            if shown && self.last_sent.as_ref() != Some(&sample) {
                events.push(event(
                    &c.monitor_device,
                    (x, y),
                    PointerKind::Move(sample.3),
                ));
                self.last_sent = Some(sample);
            }
            if shown {
                self.shown_on = Some((c.monitor_device.clone(), x, y));
            }
        }
        if !down {
            if let Some((monitor, x, y)) = self.drag.take() {
                events.push(event(&monitor, (x, y), PointerKind::Button(false)));
                // The press is over; a display the pointer is no longer shown on is left now.
                if self.shown_on.as_ref().is_none_or(|s| s.0 != monitor) {
                    events.push(event(&monitor, (x, y), PointerKind::Leave));
                }
            }
            // Short clicks came after a release.
            self.short_clicks(&mut events, cursor, clicks);
        }
        events
    }

    /// One press and release pair per short click on the desktop, at most [`MAX_SHORT_CLICKS`].
    fn short_clicks(
        &mut self,
        events: &mut Vec<PointerEvent>,
        cursor: Option<&CursorSnapshot>,
        clicks: ShortClicks,
    ) {
        let Some(c) = cursor.filter(|_| clicks.on_desktop && clicks.count > 0) else {
            return;
        };
        let at = c.local_px;
        let event = |kind, short| PointerEvent {
            monitor: c.monitor_device.clone(),
            at,
            kind,
            short,
        };
        let sample = (c.monitor_device.clone(), at.0, at.1, 0);
        if self.last_sent.as_ref() != Some(&sample) {
            events.push(event(PointerKind::Move(0), false));
            self.last_sent = Some(sample);
        }
        for _ in 0..clicks.count.min(MAX_SHORT_CLICKS) {
            events.push(event(PointerKind::Button(true), true));
            events.push(event(PointerKind::Button(false), true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_CLICKS: ShortClicks = ShortClicks {
        count: 0,
        on_desktop: false,
        repress: false,
    };

    fn clicks(count: u32, on_desktop: bool, repress: bool) -> ShortClicks {
        ShortClicks {
            count,
            on_desktop,
            repress,
        }
    }

    fn kinds(events: Vec<PointerEvent>) -> Vec<PointerKind> {
        events.into_iter().map(|e| e.kind).collect()
    }

    fn buttons(events: &[PointerEvent]) -> Vec<(bool, bool)> {
        events
            .iter()
            .filter_map(|e| match e.kind {
                PointerKind::Button(down) => Some((down, e.short)),
                PointerKind::Move(_) | PointerKind::Leave => None,
            })
            .collect()
    }

    #[test]
    fn a_click_on_the_desktop_reaches_the_page_and_is_released() {
        let cursor = |x, over_desktop| CursorSnapshot {
            monitor_device: "1".into(),
            screen_xy: (x, 0),
            local_px: (x, 0),
            normalized_xy: (0.0, 0.0),
            over_desktop,
        };
        let mut pointer = Pointer::default();
        let step = |pointer: &mut Pointer, c: CursorSnapshot, down| -> Vec<PointerKind> {
            kinds(pointer.update(Some(&c), down, NO_CLICKS))
        };
        assert_eq!(
            step(&mut pointer, cursor(1, true), false),
            [PointerKind::Move(0)]
        );
        // The hover target is already current, so the press needs no move first.
        assert_eq!(
            step(&mut pointer, cursor(1, true), true),
            [PointerKind::Button(true), PointerKind::Move(1)]
        );
        assert_eq!(
            step(&mut pointer, cursor(2, true), false),
            [PointerKind::Move(0), PointerKind::Button(false)]
        );
        // A press on another window is not forwarded; the page only hears that it was left.
        assert_eq!(
            step(&mut pointer, cursor(2, false), true),
            [PointerKind::Leave]
        );
        step(&mut pointer, cursor(2, false), false);
        step(&mut pointer, cursor(2, true), true);
        // Dragging onto another monitor does not report the button as held there.
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..cursor(5, true)
        };
        assert_eq!(step(&mut pointer, other, true), [PointerKind::Move(0)]);
    }

    #[test]
    fn hover_moves_stop_off_the_desktop_after_one_leave() {
        let cursor = |x, over_desktop| CursorSnapshot {
            over_desktop,
            ..desktop_cursor(x)
        };
        let mut pointer = Pointer::default();
        assert_eq!(
            kinds(pointer.update(Some(&cursor(1, true)), false, NO_CLICKS)),
            [PointerKind::Move(0)]
        );
        // Over another window: one leave, so the page's hover ends, then nothing.
        let left = pointer.update(Some(&cursor(2, false)), false, NO_CLICKS);
        assert_eq!(kinds_at(&left), [(PointerKind::Leave, "1", (2, 0))]);
        assert_eq!(
            pointer.update(Some(&cursor(3, false)), false, NO_CLICKS),
            []
        );
        assert_eq!(
            pointer.update(Some(&cursor(4, false)), false, NO_CLICKS),
            []
        );
        // Back on the desktop, moves resume.
        let back = pointer.update(Some(&cursor(5, true)), false, NO_CLICKS);
        assert_eq!(kinds(back), [PointerKind::Move(0)]);
    }

    #[test]
    fn the_display_the_pointer_leaves_hears_of_it_once() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(3)), false, NO_CLICKS);
        let other = |x| CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(x)
        };
        // The first display is left where the pointer was last seen on it.
        let events = pointer.update(Some(&other(9)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Leave, "1", (3, 0)),
                (PointerKind::Move(0), "2", (9, 0))
            ]
        );
        let events = pointer.update(Some(&other(10)), false, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(0), "2", (10, 0))]);
        // And back.
        let events = pointer.update(Some(&desktop_cursor(4)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Leave, "2", (10, 0)),
                (PointerKind::Move(0), "1", (4, 0))
            ]
        );
    }

    #[test]
    fn a_display_holding_a_press_is_left_after_the_release() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        // Dragged over another window: the press keeps the page, no leave yet.
        let over_window = CursorSnapshot {
            over_desktop: false,
            ..desktop_cursor(5)
        };
        let events = pointer.update(Some(&over_window), true, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(1), "1", (5, 0))]);
        // Released there: the release, then the leave.
        let events = pointer.update(Some(&over_window), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Button(false), "1", (5, 0)),
                (PointerKind::Leave, "1", (5, 0))
            ]
        );
        assert_eq!(pointer.update(Some(&over_window), false, NO_CLICKS), []);

        // Dragged onto another display and released there.
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(9)
        };
        let events = pointer.update(Some(&other), true, NO_CLICKS);
        assert_eq!(kinds_at(&events), [(PointerKind::Move(0), "2", (9, 0))]);
        let events = pointer.update(Some(&other), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Button(false), "1", (1, 0)),
                (PointerKind::Leave, "1", (1, 0))
            ]
        );
    }

    #[test]
    fn a_release_on_the_desktop_needs_no_leave() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(2)), false, NO_CLICKS);
        assert_eq!(
            kinds_at(&events),
            [
                (PointerKind::Move(0), "1", (2, 0)),
                (PointerKind::Button(false), "1", (2, 0))
            ]
        );
    }

    fn kinds_at(events: &[PointerEvent]) -> Vec<(PointerKind, &str, (i32, i32))> {
        events
            .iter()
            .map(|e| (e.kind, e.monitor.as_str(), e.at))
            .collect()
    }

    fn desktop_cursor(x: i32) -> CursorSnapshot {
        CursorSnapshot {
            monitor_device: "1".into(),
            screen_xy: (x, 0),
            local_px: (x, 0),
            normalized_xy: (0.0, 0.0),
            over_desktop: true,
        }
    }

    #[test]
    fn a_short_click_on_the_desktop_sends_down_and_up() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(3)), false, clicks(1, true, false));
        let kinds: Vec<_> = events.iter().map(|e| &e.kind).collect();
        assert_eq!(
            kinds,
            [
                &PointerKind::Move(0),
                &PointerKind::Button(true),
                &PointerKind::Button(false)
            ]
        );
        assert!(events.iter().all(|e| e.at == (3, 0) && e.monitor == "1"));
        // The move is not sent twice on the next poll.
        assert_eq!(
            pointer.update(Some(&desktop_cursor(3)), false, NO_CLICKS),
            []
        );
    }

    #[test]
    fn each_short_click_sends_one_pair_up_to_the_cap() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let pair = [(true, true), (false, true)];
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(2, true, false));
        assert_eq!(buttons(&events), pair.repeat(2));
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(3, true, false));
        assert_eq!(buttons(&events), pair.repeat(3));
        // A stalled poll cannot flood the page.
        let events = pointer.update(Some(&desktop_cursor(1)), false, clicks(40, true, false));
        assert_eq!(buttons(&events), pair.repeat(MAX_SHORT_CLICKS as usize));
    }

    #[test]
    fn short_clicks_before_a_held_press_come_first() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(1)), true, clicks(2, true, false));
        assert_eq!(
            buttons(&events),
            [
                (true, true),
                (false, true),
                (true, true),
                (false, true),
                (true, false)
            ]
        );
    }

    #[test]
    fn a_short_click_off_the_desktop_sends_nothing() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), false, NO_CLICKS);
        assert_eq!(
            pointer.update(Some(&desktop_cursor(1)), false, clicks(2, false, false)),
            []
        );
        assert_eq!(pointer.update(None, false, clicks(1, true, false)), []);
    }

    #[test]
    fn a_short_click_while_the_button_is_held_is_ignored() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(1)), true, clicks(1, true, false));
        assert_eq!(buttons(&events), []);
    }

    #[test]
    fn a_short_click_after_a_release_follows_the_release() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let kinds = kinds(pointer.update(Some(&desktop_cursor(1)), false, clicks(1, true, false)));
        assert_eq!(
            kinds,
            [
                PointerKind::Move(0),
                PointerKind::Button(false),
                PointerKind::Button(true),
                PointerKind::Button(false)
            ]
        );
    }

    #[test]
    fn a_repress_while_held_sends_up_then_down() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        pointer.update(Some(&desktop_cursor(2)), true, NO_CLICKS);
        let events = pointer.update(Some(&desktop_cursor(6)), true, clicks(0, false, true));
        assert_eq!(buttons(&events), [(false, false), (true, false)]);
        // The release is where the held press was last seen, the new press where it is now.
        let at: Vec<_> = events
            .iter()
            .filter(|e| matches!(e.kind, PointerKind::Button(_)))
            .map(|e| e.at)
            .collect();
        assert_eq!(at, [(2, 0), (6, 0)]);
        // The new press is held.
        assert_eq!(
            kinds(pointer.update(Some(&desktop_cursor(7)), true, NO_CLICKS)),
            [PointerKind::Move(1)]
        );
        // Short clicks between the release and the new press come between them.
        let events = pointer.update(Some(&desktop_cursor(7)), true, clicks(1, true, true));
        assert_eq!(
            buttons(&events),
            [(false, false), (true, true), (false, true), (true, false)]
        );
    }

    #[test]
    fn a_repress_on_another_monitor_releases_on_the_first() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let other = CursorSnapshot {
            monitor_device: "2".into(),
            ..desktop_cursor(9)
        };
        let events = pointer.update(Some(&other), true, clicks(0, false, true));
        let presses: Vec<_> = events
            .iter()
            .filter_map(|e| match e.kind {
                PointerKind::Button(down) => Some((down, e.monitor.as_str(), e.at)),
                PointerKind::Move(_) | PointerKind::Leave => None,
            })
            .collect();
        assert_eq!(presses, [(false, "1", (1, 0)), (true, "2", (9, 0))]);
    }

    #[test]
    fn a_repress_off_the_desktop_only_releases() {
        let mut pointer = Pointer::default();
        pointer.update(Some(&desktop_cursor(1)), true, NO_CLICKS);
        let off = CursorSnapshot {
            over_desktop: false,
            ..desktop_cursor(4)
        };
        let events = pointer.update(Some(&off), true, clicks(0, false, true));
        assert_eq!(buttons(&events), [(false, false)]);
        assert_eq!(pointer.update(Some(&off), false, NO_CLICKS), []);
    }

    #[test]
    fn a_paused_display_gets_only_plain_releases() {
        let event = |kind, short| PointerEvent {
            monitor: "1".into(),
            at: (0, 0),
            kind,
            short,
        };
        for (kind, short) in [
            (PointerKind::Move(0), false),
            (PointerKind::Button(true), false),
            (PointerKind::Button(true), true),
            (PointerKind::Button(false), true),
        ] {
            assert!(!event(kind, short).reaches(true));
        }
        assert!(event(PointerKind::Button(false), false).reaches(true));
        // A paused page is still told that the pointer left, so its hover does not stay.
        assert!(event(PointerKind::Leave, false).reaches(true));
        assert!(event(PointerKind::Button(true), true).reaches(false));
        assert!(event(PointerKind::Move(0), false).reaches(false));
    }
}
