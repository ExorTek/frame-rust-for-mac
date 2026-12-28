//! Where widgets go: default spots for new ones, and snapping while one is dragged. All in
//! screen pixels.

/// A rectangle on the virtual screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    #[must_use]
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    #[must_use]
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    #[must_use]
    pub const fn overlaps(&self, other: &Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// Space between widgets and to the screen's edge.
pub const GAP: i32 = 16;

/// The first free spot for a `width` x `height` widget: down the right edge, then further left.
#[must_use]
pub fn free_spot(work: Area, width: i32, height: i32, taken: &[Area]) -> (i32, i32) {
    let mut x = work.right - GAP - width;
    while x >= work.left {
        let mut y = work.top + GAP;
        while y + height + GAP <= work.bottom {
            let here = Area {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            };
            match taken
                .iter()
                .filter(|area| area.overlaps(&here))
                .map(|area| area.bottom)
                .max()
            {
                Some(below) => y = below + GAP,
                None => return (x, y),
            }
        }
        // The next column starts left of the widest widget in this one.
        let next = taken
            .iter()
            .filter(|area| area.left < x + width && x < area.right)
            .map(|area| area.left)
            .min()
            .unwrap_or(x);
        x = next.min(x) - GAP - width;
    }
    (work.left + GAP, work.top + GAP)
}

/// Moves `moving` onto edges near it: the work area's, with or without the gap, and the other
/// widgets', lined up or side by side.
#[must_use]
pub fn snap(moving: Area, work: Area, others: &[Area], within: i32) -> Area {
    let (width, height) = (moving.width(), moving.height());
    let mut lefts = vec![
        work.left,
        work.left + GAP,
        work.right - width,
        work.right - GAP - width,
    ];
    let mut tops = vec![
        work.top,
        work.top + GAP,
        work.bottom - height,
        work.bottom - GAP - height,
    ];
    // The middle of the screen, across and down.
    lefts.push(work.left + (work.width() - width) / 2);
    tops.push(work.top + (work.height() - height) / 2);
    for other in others {
        lefts.extend([
            other.left,
            other.right - width,
            other.right + GAP,
            other.left - GAP - width,
        ]);
        tops.extend([
            other.top,
            other.bottom - height,
            other.bottom + GAP,
            other.top - GAP - height,
        ]);
    }
    let nearest = |value: i32, choices: &[i32]| {
        choices
            .iter()
            .copied()
            .filter(|choice| (choice - value).abs() <= within)
            .min_by_key(|choice| (choice - value).abs())
            .unwrap_or(value)
    };
    let left = nearest(moving.left, &lefts);
    let top = nearest(moving.top, &tops);
    Area {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    #[test]
    fn new_widgets_line_up_down_the_right_edge_then_leftwards() {
        let first = free_spot(WORK, 300, 400, &[]);
        assert_eq!(first, (1920 - 16 - 300, 16));
        let a = Area {
            left: first.0,
            top: first.1,
            right: first.0 + 300,
            bottom: first.1 + 400,
        };
        let second = free_spot(WORK, 300, 400, &[a]);
        assert_eq!(second, (first.0, a.bottom + 16));
        let b = Area {
            top: second.1,
            bottom: second.1 + 400,
            ..a
        };
        let third = free_spot(WORK, 300, 400, &[a, b]);
        assert_eq!(third, (a.left - 16 - 300, 16));
    }

    #[test]
    fn a_dragged_widget_snaps_to_near_edges_only() {
        let moving = Area {
            left: 10,
            top: 500,
            right: 210,
            bottom: 600,
        };
        assert_eq!(snap(moving, WORK, &[], 12).left, 16);
        assert_eq!(snap(moving, WORK, &[], 2).left, 10);
        let other = Area {
            left: 300,
            top: 505,
            right: 500,
            bottom: 700,
        };
        let snapped = snap(moving, WORK, &[other], 12);
        assert_eq!((snapped.left, snapped.top), (16, 505));
        assert_eq!(snapped.width(), 200);
    }
}
