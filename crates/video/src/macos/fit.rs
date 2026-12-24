//! macOS side of upstream #126: a video far larger than its display is shrunk by `VideoToolbox`
//! (`scale_vt`) before the renderer sees it. The filter goes in from an mpv `on_preloaded` hook,
//! when the file is open and no decoder exists yet, and comes out again if the decoded picture
//! turns out not to suit it (software decoded, not 8 bit, or HDR).

use std::cell::Cell;

use crate::mpv_ffi::MpvHandle;
use crate::player::shrink_factor;
use crate::scaling::VideoScaleMode;

/// Codecs `VideoToolbox` may decode. Others are decoded in software, where `scale_vt` would only
/// add an upload.
const SHRINKABLE_CODECS: [&str; 4] = ["h264", "hevc", "vp9", "av1"];

/// What a player knows about fitting its video to the display.
pub(crate) struct Fit {
    scale_mode: VideoScaleMode,
    /// The size the video is shown at, once [`Self::fit_to_display`] has said it.
    display: Cell<Option<(u32, u32)>>,
    /// The factor of the scaler now in the filter chain.
    shrunk_by: Cell<Option<f64>>,
}

impl Fit {
    pub(crate) const fn new(scale_mode: VideoScaleMode) -> Self {
        Self {
            scale_mode,
            display: Cell::new(None),
            shrunk_by: Cell::new(None),
        }
    }

    /// See `VideoPlayer::fit_to_display`. Call it before loading a file, so that the hook is in
    /// place, and then regularly, so that an unsuitable decoded picture loses the scaler again.
    pub(crate) fn fit_to_display(&self, handle: &MpvHandle, width: u32, height: u32) {
        if self.display.replace(Some((width, height))).is_none() {
            // Without hooks the video is left as it is.
            handle.add_preload_hook();
        }
        let Some(factor) = self.shrunk_by.get() else {
            return;
        };
        // The picture's size is reported before the decoder is.
        if handle.get_property_string("hwdec-current").is_none() {
            return;
        }
        let Some(video) = decoded_size(handle) else {
            return;
        };
        let wanted = decoded_picture_suits(handle)
            .then(|| shrink_factor(video, (width, height), self.scale_mode))
            .flatten();
        // Only ever to take it out, or to make it less: adding it while playing keeps the memory.
        if wanted != Some(factor) && wanted.is_none_or(|w| w > factor) {
            self.set_shrink(handle, wanted.map(|f| (f, video)));
        }
    }

    /// Called from the `on_preloaded` hook: what the file says about its video decides whether
    /// the scaler goes in.
    pub(crate) fn before_decoding(&self, handle: &MpvHandle) {
        let wanted = self.display.get().and_then(|display| {
            let video = video_of_the_file(handle)?;
            shrink_factor(video, display, self.scale_mode).map(|f| (f, video))
        });
        if wanted.map(|(f, _)| f) != self.shrunk_by.get() {
            self.set_shrink(handle, wanted);
        }
    }

    fn set_shrink(&self, handle: &MpvHandle, wanted: Option<(f64, (u32, u32))>) {
        let filter = wanted.map_or_else(String::new, |(f, video)| filter(scaled_size(video, f)));
        match handle.set_property_string("vf", &filter) {
            Ok(()) => {
                self.shrunk_by.set(wanted.map(|(f, _)| f));
                eprintln!("VideoToolbox scaling: vf=`{filter}`");
            }
            Err(err) => eprintln!("could not scale the video with VideoToolbox: {err}"),
        }
    }
}

/// The decoded picture's size, from `video-params`.
fn decoded_size(handle: &MpvHandle) -> Option<(u32, u32)> {
    let size = |name| {
        handle
            .get_property_i64(name)
            .and_then(|v| u32::try_from(v).ok())
    };
    size("video-params/w").zip(size("video-params/h"))
}

/// The size of the file's video, if the scaler is worth putting in. The pixel format is not
/// known yet; [`decoded_picture_suits`] looks at it later.
fn video_of_the_file(handle: &MpvHandle) -> Option<(u32, u32)> {
    let count = handle.get_property_i64("track-list/count")?;
    for n in 0..count {
        let text = |field: &str| handle.get_property_string(&format!("track-list/{n}/{field}"));
        if text("type").as_deref() != Some("video") || text("albumart").as_deref() == Some("yes") {
            continue;
        }
        let suits = track_suits(
            text("codec").as_deref(),
            text("demux-rotation").as_deref(),
            text("demux-par").as_deref(),
        );
        let size = |field| text(field).and_then(|v| v.parse::<u32>().ok());
        return suits
            .then(|| size("demux-w").zip(size("demux-h")))
            .flatten();
    }
    None
}

/// A codec `VideoToolbox` decodes, upright, with square pixels.
fn track_suits(codec: Option<&str>, rotation: Option<&str>, par: Option<&str>) -> bool {
    codec.is_some_and(|c| SHRINKABLE_CODECS.contains(&c))
        && rotation.is_none_or(|r| r == "0")
        && par.is_none_or(|p| p.parse::<f64>() == Ok(1.0))
}

/// Whether `VideoToolbox` decoded the picture itself as 8 bit SDR: what the file cannot say
/// before the decoder exists.
fn decoded_picture_suits(handle: &MpvHandle) -> bool {
    let text = |name| handle.get_property_string(name);
    picture_suits(
        text("hwdec-current").as_deref(),
        text("video-params/hw-pixelformat").as_deref(),
        text("video-params/gamma").as_deref(),
    )
}

fn picture_suits(hwdec: Option<&str>, hw_format: Option<&str>, gamma: Option<&str>) -> bool {
    hwdec == Some("videotoolbox")
        && hw_format == Some("nv12")
        && !matches!(gamma, Some("pq" | "hlg"))
}

/// `video` scaled by `factor`, rounded up to even sizes so that 4:2:0 chroma stays whole and no
/// row or column of the display is left short.
fn scaled_size(video: (u32, u32), factor: f64) -> (u32, u32) {
    let side = |v: u32| {
        // Factors are in (0, 0.75], so the result fits in `u32`.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let scaled = (f64::from(v) * factor).ceil() as u32;
        (scaled + 1) & !1
    };
    (side(video.0), side(video.1))
}

fn filter((width, height): (u32, u32)) -> String {
    format!("lavfi=[scale_vt=w={width}:h={height}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_k_on_the_built_in_display_is_scaled_to_cover_it() {
        let factor = shrink_factor((7680, 4320), (3456, 2234), VideoScaleMode::Fill).unwrap();
        let (w, h) = scaled_size((7680, 4320), factor);
        assert!(w >= 3456 && h >= 2234);
        assert_eq!((w % 2, h % 2), (0, 0));
        assert_eq!(filter((w, h)), format!("lavfi=[scale_vt=w={w}:h={h}]"));
        assert_eq!(scaled_size((3840, 2160), 0.5), (1920, 1080));
        assert_eq!(scaled_size((3841, 2161), 0.5), (1922, 1082));
    }

    #[test]
    fn only_upright_square_pixel_hardware_codecs_suit() {
        assert!(track_suits(Some("hevc"), None, None));
        assert!(track_suits(Some("h264"), Some("0"), Some("1")));
        assert!(!track_suits(Some("mpeg4"), None, None));
        assert!(!track_suits(None, None, None));
        assert!(!track_suits(Some("hevc"), Some("90"), None));
        assert!(!track_suits(Some("hevc"), None, Some("1.333333")));
    }

    #[test]
    fn only_videotoolbox_eight_bit_sdr_pictures_keep_the_scaler() {
        assert!(picture_suits(
            Some("videotoolbox"),
            Some("nv12"),
            Some("bt.1886")
        ));
        assert!(!picture_suits(Some("no"), None, None));
        assert!(!picture_suits(Some("videotoolbox"), Some("p010"), None));
        assert!(!picture_suits(
            Some("videotoolbox"),
            Some("nv12"),
            Some("pq")
        ));
        assert!(!picture_suits(
            Some("videotoolbox"),
            Some("nv12"),
            Some("hlg")
        ));
    }
}
