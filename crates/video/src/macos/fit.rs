//! macOS side of upstream #126: a video far larger than its display is shrunk by `VideoToolbox`
//! (`scale_vt`) before the renderer sees it. The filter goes in from an mpv `on_preloaded` hook,
//! when the file is open and no decoder exists yet, and comes out again if the decoded picture
//! turns out not to suit it (software decoded, not 8 bit, or HDR).
//!
//! A video with no more detail than the display has points is drawn at points rather than at
//! Retina pixels, and the compositor enlarges it: about a quarter of the GPU work and of the
//! drawable memory, for a picture that had no detail to fill the extra pixels.
//!
//! A video faster than the app's frame-rate setting drops the extra pictures in the same filter
//! chain (`fps`), before they are drawn: half the render and flush work for a 60 fps video at 30.

use std::cell::Cell;

use crate::mpv_ffi::MpvHandle;
use crate::player::shrink_factor;
use crate::scaling::VideoScaleMode;

/// A video at most this much larger than the display's points on each side is drawn at points.
const POINTS_UP_TO: f64 = 1.25;

/// Codecs `VideoToolbox` may decode. Others are decoded in software, where `scale_vt` would only
/// add an upload.
const SHRINKABLE_CODECS: [&str; 4] = ["h264", "hevc", "vp9", "av1"];

/// A video at most this much faster than the frame-rate cap is left alone: 59.94 fps under a cap
/// of 60 would otherwise repeat a picture now and then.
const CAP_TOLERANCE: f64 = 1.01;

/// What a player knows about fitting its video to the display.
pub(crate) struct Fit {
    scale_mode: VideoScaleMode,
    /// The most pictures a second to show, and the playback speed they are shown at.
    max_fps: Option<u32>,
    speed: f64,
    /// The `fps` value of the frame-rate cap now in the filter chain.
    capped_at: Cell<Option<f64>>,
    /// The size the video is shown at, once [`Self::fit_to_display`] has said it.
    display: Cell<Option<(u32, u32)>>,
    /// The factor of the scaler now in the filter chain.
    shrunk_by: Cell<Option<f64>>,
    /// Whether the drawing resolution has been chosen for the playing video, and the backing
    /// scale it is drawn at points with (`None`: at pixels).
    resolution: Cell<Option<Option<f64>>>,
}

impl Fit {
    pub(crate) const fn new(scale_mode: VideoScaleMode, max_fps: Option<u32>, speed: f64) -> Self {
        Self {
            scale_mode,
            max_fps,
            speed,
            capped_at: Cell::new(None),
            display: Cell::new(None),
            shrunk_by: Cell::new(None),
            resolution: Cell::new(None),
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
    /// the scaler and the frame-rate cap go in.
    pub(crate) fn before_decoding(&self, handle: &MpvHandle) {
        let track = video_track(handle);
        let wanted = self.display.get().and_then(|display| {
            let video = video_of_the_file(handle, track?)?;
            shrink_factor(video, display, self.scale_mode).map(|f| (f, video))
        });
        let cap = track
            .and_then(|n| handle.get_property_f64(&format!("track-list/{n}/demux-fps")))
            .and_then(|fps| fps_cap(fps, self.speed, self.max_fps));
        if wanted.map(|(f, _)| f) != self.shrunk_by.get() || cap != self.capped_at.get() {
            self.capped_at.set(cap);
            self.set_shrink(handle, wanted);
        }
    }

    /// The backing scale to draw at points with, once the decoded picture's size is known and if
    /// it suits [`points_scale`]; `None` while undecided or when the choice is made already.
    /// `display` is in pixels.
    pub(crate) fn choose_resolution(
        &self,
        handle: &MpvHandle,
        display: (u32, u32),
        scale: f64,
    ) -> Option<Option<f64>> {
        if self.resolution.get().is_some() {
            return None;
        }
        let video = decoded_size(handle)?;
        let chosen = points_scale(video, display, scale);
        self.resolution.set(Some(chosen));
        Some(chosen)
    }

    /// The backing scale the video is drawn at points with, if it is.
    pub(crate) fn points(&self) -> Option<f64> {
        self.resolution.get().flatten()
    }

    /// Forgets the choice, so that the next [`Self::choose_resolution`] makes it again.
    pub(crate) fn forget_resolution(&self) {
        self.resolution.set(None);
    }

    fn set_shrink(&self, handle: &MpvHandle, wanted: Option<(f64, (u32, u32))>) {
        let scaled = wanted.map(|(f, video)| scaled_size(video, f));
        let filter = filter_chain(self.capped_at.get(), scaled);
        match handle.set_property_string("vf", &filter) {
            Ok(()) => {
                self.shrunk_by.set(wanted.map(|(f, _)| f));
                eprintln!("video filters: vf=`{filter}`");
            }
            Err(err) => eprintln!("could not set the video filters `{filter}`: {err}"),
        }
    }
}

/// The backing `scale` to draw a `video` at points with on a `display` of that many pixels, or
/// `None` to draw at pixels: on a Retina display, when the video has at most [`POINTS_UP_TO`]
/// times the display's points on each side.
fn points_scale(video: (u32, u32), display: (u32, u32), scale: f64) -> Option<f64> {
    if scale.is_nan()
        || scale <= 1.0
        || video.0 == 0
        || video.1 == 0
        || display.0 == 0
        || display.1 == 0
    {
        return None;
    }
    let fits =
        |video: u32, display: u32| f64::from(video) <= f64::from(display) / scale * POINTS_UP_TO;
    (fits(video.0, display.0) && fits(video.1, display.1)).then_some(scale)
}

/// The size in points of `pixels` at backing `scale`, at least one by one.
pub(crate) fn point_size(pixels: (u32, u32), scale: f64) -> (u32, u32) {
    // A display side over `scale` fits in `u32`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = |p: u32| ((f64::from(p) / scale).round() as u32).max(1);
    (side(pixels.0), side(pixels.1))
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

/// The index in `track-list` of the file's video track (not album art).
fn video_track(handle: &MpvHandle) -> Option<i64> {
    let count = handle.get_property_i64("track-list/count")?;
    (0..count).find(|n| {
        let text = |field: &str| handle.get_property_string(&format!("track-list/{n}/{field}"));
        text("type").as_deref() == Some("video") && text("albumart").as_deref() != Some("yes")
    })
}

/// The size of the file's video track `n`, if the scaler is worth putting in. The pixel format
/// is not known yet; [`decoded_picture_suits`] looks at it later.
fn video_of_the_file(handle: &MpvHandle, n: i64) -> Option<(u32, u32)> {
    let text = |field: &str| handle.get_property_string(&format!("track-list/{n}/{field}"));
    let suits = track_suits(
        text("codec").as_deref(),
        text("demux-rotation").as_deref(),
        text("demux-par").as_deref(),
    );
    let size = |field| text(field).and_then(|v| v.parse::<u32>().ok());
    suits
        .then(|| size("demux-w").zip(size("demux-h")))
        .flatten()
}

/// The `fps` value that keeps a video of `fps` played at `speed` to at most `max_fps` pictures a
/// second, or `None` when it is not faster than that.
fn fps_cap(fps: f64, speed: f64, max_fps: Option<u32>) -> Option<f64> {
    let max = f64::from(max_fps.filter(|&m| m > 0)?);
    let valid = |v: f64| v.is_finite() && v > 0.0;
    (valid(fps) && valid(speed) && fps * speed > max * CAP_TOLERANCE).then_some(max / speed)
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

/// The `vf` value: the frame-rate cap first, so that dropped pictures are not scaled, then the
/// `VideoToolbox` scaler; empty for neither. Both take hardware frames as they are.
fn filter_chain(fps: Option<f64>, scaled: Option<(u32, u32)>) -> String {
    let mut filters = Vec::with_capacity(2);
    if let Some(fps) = fps {
        // Three decimals are plenty; `30.000` reads `30`.
        let value = format!("{fps:.3}");
        filters.push(format!(
            "fps={}",
            value.trim_end_matches('0').trim_end_matches('.')
        ));
    }
    if let Some((width, height)) = scaled {
        filters.push(format!("scale_vt=w={width}:h={height}"));
    }
    if filters.is_empty() {
        String::new()
    } else {
        format!("lavfi=[{}]", filters.join(","))
    }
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
        assert_eq!(
            filter_chain(None, Some((w, h))),
            format!("lavfi=[scale_vt=w={w}:h={h}]")
        );
        assert_eq!(scaled_size((3840, 2160), 0.5), (1920, 1080));
        assert_eq!(scaled_size((3841, 2161), 0.5), (1922, 1082));
    }

    #[test]
    fn a_video_about_the_point_size_draws_at_points() {
        // 1080p on the 14" built-in display (1728x1117 points at 2x).
        assert_eq!(points_scale((1920, 1080), (3456, 2234), 2.0), Some(2.0));
        assert_eq!(points_scale((1280, 720), (3456, 2234), 2.0), Some(2.0));
        // Portrait video on a portrait display.
        assert_eq!(points_scale((1080, 1920), (2234, 3456), 2.0), Some(2.0));
    }

    #[test]
    fn a_video_with_detail_for_retina_keeps_the_pixels() {
        assert_eq!(points_scale((3840, 2160), (3456, 2234), 2.0), None);
        assert_eq!(points_scale((2560, 1440), (3456, 2234), 2.0), None);
        // A tall 1080p video is larger than the points of a landscape display on one side.
        assert_eq!(points_scale((1080, 1920), (3456, 2234), 2.0), None);
    }

    #[test]
    fn a_non_retina_display_or_no_size_keeps_the_pixels() {
        assert_eq!(points_scale((1920, 1080), (1920, 1080), 1.0), None);
        assert_eq!(points_scale((0, 0), (3456, 2234), 2.0), None);
        assert_eq!(points_scale((1920, 1080), (0, 0), 2.0), None);
        assert_eq!(points_scale((1920, 1080), (3456, 2234), f64::NAN), None);
    }

    #[test]
    fn a_video_faster_than_the_cap_is_capped() {
        assert_eq!(fps_cap(60.0, 1.0, Some(30)), Some(30.0));
        assert_eq!(fps_cap(120.0, 1.0, Some(60)), Some(60.0));
        // Played twice as fast, the filter halves the media rate to show 30 a second.
        assert_eq!(fps_cap(30.0, 2.0, Some(30)), Some(15.0));
    }

    #[test]
    fn a_video_not_faster_than_the_cap_is_left_alone() {
        assert_eq!(fps_cap(30.0, 1.0, Some(60)), None);
        assert_eq!(fps_cap(60.0, 1.0, Some(60)), None);
        assert_eq!(fps_cap(59.94, 1.0, Some(60)), None);
        assert_eq!(fps_cap(30.0, 1.0, Some(30)), None);
        assert_eq!(fps_cap(60.0, 0.5, Some(30)), None);
    }

    #[test]
    fn no_cap_without_a_setting_or_a_known_rate() {
        assert_eq!(fps_cap(60.0, 1.0, None), None);
        assert_eq!(fps_cap(60.0, 1.0, Some(0)), None);
        assert_eq!(fps_cap(0.0, 1.0, Some(30)), None);
        assert_eq!(fps_cap(f64::NAN, 1.0, Some(30)), None);
        assert_eq!(fps_cap(60.0, 0.0, Some(30)), None);
    }

    #[test]
    fn the_filter_chain_caps_before_it_scales() {
        assert_eq!(filter_chain(None, None), "");
        assert_eq!(filter_chain(Some(30.0), None), "lavfi=[fps=30]");
        assert_eq!(filter_chain(Some(12.5), None), "lavfi=[fps=12.5]");
        assert_eq!(filter_chain(Some(20.0 / 3.0), None), "lavfi=[fps=6.667]");
        assert_eq!(
            filter_chain(Some(30.0), Some((3840, 2160))),
            "lavfi=[fps=30,scale_vt=w=3840:h=2160]"
        );
    }

    #[test]
    fn point_size_rounds_to_whole_pixels() {
        assert_eq!(point_size((3456, 2234), 2.0), (1728, 1117));
        assert_eq!(point_size((3024, 1964), 2.0), (1512, 982));
        assert_eq!(point_size((1, 1), 2.0), (1, 1));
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
