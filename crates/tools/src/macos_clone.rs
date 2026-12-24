//! Clone mode with one decoder on macOS (#85): which displays can share one picture, and how
//! large it is. The checks follow upstream's `clone_show.rs`; the picture itself is shown by
//! `frame_video::VideoPlayer::attach_shared`.

/// One picture can stand in for every display only if it looks the same as separate players
/// would: displays of one shape, and for unscaled video also of one size.
pub(crate) fn can_share(sizes: &[(u32, u32)], unscaled: bool) -> bool {
    let Some(&(width, height)) = sizes.first() else {
        return false;
    };
    sizes.len() > 1
        && sizes.iter().all(|&(w, h)| {
            if unscaled {
                (w, h) == (width, height)
            } else {
                // Within one percent, so that 2560x1440 and 1366x768 count as one shape.
                let (a, b) = (
                    u64::from(w) * u64::from(height),
                    u64::from(h) * u64::from(width),
                );
                a.abs_diff(b) * 100 <= b
            }
        })
}

/// The picture is as large as the largest display, so that one is shown unscaled.
pub(crate) fn picture_size(sizes: &[(u32, u32)]) -> (u32, u32) {
    sizes
        .iter()
        .copied()
        .max_by_key(|&(width, height)| u64::from(width) * u64::from(height))
        .unwrap_or((1920, 1080))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_displays_that_would_look_the_same_share_a_picture() {
        assert!(can_share(&[(2560, 1440), (1920, 1080)], false));
        assert!(can_share(&[(2560, 1440), (1366, 768)], false));
        assert!(can_share(&[(1920, 1080), (1920, 1080)], true));
        // One display has nothing to share; other shapes would be cropped differently.
        assert!(!can_share(&[(1920, 1080)], false));
        assert!(!can_share(&[], false));
        assert!(!can_share(&[(1920, 1080), (1920, 1200)], false));
        assert!(!can_share(&[(1920, 1080), (1080, 1920)], false));
        // Unscaled video is as large as its own pixels on every display.
        assert!(!can_share(&[(2560, 1440), (1920, 1080)], true));
    }

    #[test]
    fn the_picture_is_the_size_of_the_largest_display() {
        assert_eq!(picture_size(&[(1920, 1080), (3456, 2234)]), (3456, 2234));
        assert_eq!(picture_size(&[]), (1920, 1080));
    }
}
