//! A 32-bit bitmap with its Core Graphics context: what the renderer draws into and what a
//! widget's window shows. Rows run top down in memory, pixels are blue, green, red and alpha,
//! premultiplied, as on Windows.

use std::cell::UnsafeCell;
use std::ffi::c_void;

use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};

/// Largest width or height in pixels.
const MAX_PIXELS: u32 = 8192;

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// sRGB, the space the designs' colours are in. The widget windows are in it too, so that Core
/// Animation shows a frame as it is, without matching each one to the display on the CPU.
#[must_use]
pub fn color_space() -> Option<CFRetained<CGColorSpace>> {
    // SAFETY: `kCGColorSpaceSRGB` is a constant Core Graphics name.
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

pub struct Surface {
    /// The pixels; Core Graphics writes into them through `context`.
    bits: Box<[UnsafeCell<u8>]>,
    context: CFRetained<CGContext>,
    width: u32,
    height: u32,
}

impl Surface {
    /// # Errors
    /// When Core Graphics cannot make a context of that size.
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        let width = width.clamp(1, MAX_PIXELS);
        let height = height.clamp(1, MAX_PIXELS);
        let len = width as usize * height as usize * 4;
        let bits: Box<[UnsafeCell<u8>]> = (0..len).map(|_| UnsafeCell::new(0)).collect();
        let space = color_space().ok_or_else(|| Error("no colour space".into()))?;
        let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
        // SAFETY: `bits` holds `height` rows of `width * 4` bytes and lives as long as the
        // context, which is dropped with it; `UnsafeCell` lets Core Graphics write through it.
        let context = unsafe {
            CGBitmapContextCreate(
                bits.as_ptr().cast_mut().cast::<c_void>(),
                width as usize,
                height as usize,
                8,
                width as usize * 4,
                Some(&space),
                info,
            )
        }
        .ok_or_else(|| Error(format!("no bitmap of {width}x{height}")))?;
        // Top down, like the Windows bitmap: y grows downwards from the top left corner.
        CGContext::translate_ctm(Some(&context), 0.0, f64::from(height));
        CGContext::scale_ctm(Some(&context), 1.0, -1.0);
        Ok(Self {
            bits,
            context,
            width,
            height,
        })
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The context to draw with, top down in pixels.
    #[must_use]
    pub fn context(&self) -> &CGContext {
        &self.context
    }

    /// Clears every pixel to transparent.
    pub fn clear(&self) {
        CGContext::flush(Some(&self.context));
        for byte in &self.bits {
            // SAFETY: nothing else reads or writes the pixels while this runs.
            unsafe { *byte.get() = 0 };
        }
    }

    /// Puts back pixels that `pixels` gave; those of another size are left out.
    pub fn restore(&self, pixels: &[u8]) {
        if pixels.len() != self.bits.len() {
            return;
        }
        CGContext::flush(Some(&self.context));
        // SAFETY: the bitmap holds as many bytes as checked above, and `pixels` is a copy
        // elsewhere, so that the two do not overlap.
        unsafe {
            std::ptr::copy_nonoverlapping(
                pixels.as_ptr(),
                self.bits.as_ptr().cast_mut().cast::<u8>(),
                pixels.len(),
            );
        }
    }

    /// The pixels as blue, green, red and alpha, premultiplied.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        CGContext::flush(Some(&self.context));
        // SAFETY: `UnsafeCell<u8>` has the layout of `u8`; drawing has finished once flushed.
        unsafe { std::slice::from_raw_parts(self.bits.as_ptr().cast::<u8>(), self.bits.len()) }
    }

    /// A copy of the pixels as an image, for a window's layer.
    #[must_use]
    pub fn image(&self) -> Option<CFRetained<CGImage>> {
        CGBitmapContextCreateImage(Some(&self.context))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_are_top_down_bgra() {
        let surface = Surface::new(4, 2).unwrap();
        let context = surface.context();
        CGContext::set_rgb_fill_color(Some(context), 1.0, 0.0, 0.0, 1.0);
        // The top row only.
        CGContext::fill_rect(
            Some(context),
            objc2_core_foundation::CGRect::new(
                objc2_core_foundation::CGPoint::new(0.0, 0.0),
                objc2_core_foundation::CGSize::new(4.0, 1.0),
            ),
        );
        let pixels = surface.pixels();
        assert_eq!(&pixels[..4], &[0, 0, 255, 255]);
        assert_eq!(&pixels[16..20], &[0, 0, 0, 0]);
        surface.clear();
        assert!(surface.pixels().iter().all(|&b| b == 0));
    }
}
