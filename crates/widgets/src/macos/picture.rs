//! Pictures read and shrunk by ImageIO, the system's own decoder. A JPEG is decoded at a fraction
//! of its size when only a small copy is wanted, which is many times quicker than decoding it whole.

use std::path::Path;

use objc2_core_foundation::{
    CFData, CFDictionary, CFIndex, CFMutableData, CFNumber, CFRetained, CFString, CFType, CFURL,
    kCFBooleanTrue,
};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
};

/// An ImageIO image source or destination; released with `CFRelease` through `CFRetained`.
#[repr(C)]
struct Opaque {
    _private: [u8; 0],
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C-unwind" {
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static CFString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static CFString;
    static kCGImageSourceCreateThumbnailWithTransform: &'static CFString;
    static kCGImageDestinationLossyCompressionQuality: &'static CFString;
    fn CGImageSourceCreateWithURL(url: &CFURL, options: Option<&CFDictionary>) -> *mut Opaque;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: *mut Opaque,
        index: usize,
        options: Option<&CFDictionary>,
    ) -> Option<std::ptr::NonNull<CGImage>>;
    fn CGImageDestinationCreateWithData(
        data: &CFMutableData,
        kind: &CFString,
        count: usize,
        options: Option<&CFDictionary>,
    ) -> *mut Opaque;
    fn CGImageDestinationAddImage(
        destination: *mut Opaque,
        image: &CGImage,
        properties: Option<&CFDictionary>,
    );
    fn CGImageDestinationFinalize(destination: *mut Opaque) -> bool;
}

unsafe extern "C-unwind" {
    fn CFRelease(object: *const std::ffi::c_void);
}

/// Owns an ImageIO object and releases it once.
struct Owned(*mut Opaque);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a +1 reference from an ImageIO `Create` function, released only here.
            unsafe { CFRelease(self.0.cast()) };
        }
    }
}

/// The picture at `path`, turned upright and shrunk to at most `max` pixels on its longer side.
#[must_use]
pub fn thumbnail(path: &Path, max: u32) -> Option<CFRetained<CGImage>> {
    let url = CFURL::from_file_path(path)?;
    // SAFETY: a file URL and no options; the source is owned by `Owned`.
    let source = Owned(unsafe { CGImageSourceCreateWithURL(&url, None) });
    if source.0.is_null() {
        return None;
    }
    let size = CFNumber::new_i32(i32::try_from(max.max(1)).unwrap_or(i32::MAX));
    // SAFETY: the keys are ImageIO's own constants, valid for the life of the process.
    let (always, largest, upright) = unsafe {
        (
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceThumbnailMaxPixelSize,
            kCGImageSourceCreateThumbnailWithTransform,
        )
    };
    // SAFETY: a constant of CoreFoundation, valid for the life of the process.
    let yes: &CFType = unsafe { kCFBooleanTrue }?;
    let options = CFDictionary::<CFString, CFType>::from_slices(
        &[always, largest, upright],
        &[yes, &size, yes],
    );
    // SAFETY: a live source and a dictionary of the documented keys; +1 image or null.
    let image =
        unsafe { CGImageSourceCreateThumbnailAtIndex(source.0, 0, Some(options.as_opaque())) }?;
    // SAFETY: the image was created for us (+1).
    Some(unsafe { CFRetained::from_raw(image) })
}

/// `image` as a JPEG of `quality` (0 to 1).
#[must_use]
pub fn jpeg(image: &CGImage, quality: f64) -> Option<Vec<u8>> {
    encode(image, "public.jpeg", Some(quality))
}

/// Straight (not premultiplied) RGBA pixels, `width` by `height`, as a PNG. Written by ImageIO:
/// the PNG crate takes many times as long, most of all in a debug build.
#[must_use]
pub fn png_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return None;
    }
    let data = CFData::from_bytes(rgba);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `provider` keeps `data`, `height` rows of `width * 4` bytes; no decode array.
    let image = unsafe {
        CGImage::new(
            width as usize,
            height as usize,
            8,
            32,
            width as usize * 4,
            Some(&space),
            CGBitmapInfo(CGImageAlphaInfo::Last.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }?;
    encode(&image, "public.png", None)
}

/// `image` in the format of the type identifier `kind`.
fn encode(image: &CGImage, kind: &'static str, quality: Option<f64>) -> Option<Vec<u8>> {
    let data = CFMutableData::new(None, 0 as CFIndex)?;
    let kind = CFString::from_static_str(kind);
    // SAFETY: a live mutable data and a type identifier; the destination is owned by `Owned`.
    let destination = Owned(unsafe { CGImageDestinationCreateWithData(&data, &kind, 1, None) });
    if destination.0.is_null() {
        return None;
    }
    let properties = quality.map(|quality| {
        let quality = CFNumber::new_f64(quality.clamp(0.0, 1.0));
        // SAFETY: an ImageIO constant, valid for the life of the process.
        let key = unsafe { kCGImageDestinationLossyCompressionQuality };
        CFDictionary::<CFString, CFType>::from_slices(&[key], &[&quality])
    });
    // SAFETY: a live destination for one image, and a live image.
    let written = unsafe {
        CGImageDestinationAddImage(
            destination.0,
            image,
            properties.as_ref().map(|p| p.as_opaque()),
        );
        CGImageDestinationFinalize(destination.0)
    };
    written.then(|| data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_a_png_and_writes_a_jpeg() {
        let dir = std::env::temp_dir().join(format!("frame-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.png");
        image::RgbaImage::from_pixel(400, 200, image::Rgba([200, 40, 40, 255]))
            .save(&path)
            .unwrap();
        let small = thumbnail(&path, 100).unwrap();
        assert_eq!(
            (CGImage::width(Some(&small)), CGImage::height(Some(&small))),
            (100, 50)
        );
        let bytes = jpeg(&small, 0.9).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(thumbnail(&dir.join("missing.png"), 100).is_none());
        let png = png_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]).unwrap();
        let back = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(back.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(back.get_pixel(1, 0).0[3], 128);
        assert!(png_rgba(2, 2, &[0; 4]).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
