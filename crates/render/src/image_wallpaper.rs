//! Static image wallpaper: decode once, draw one textured quad per monitor surface.

use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};

use crate::context::GpuContext;
use crate::error::{RenderError, Result, SurfaceAcquireFailure};
use crate::texture::GpuTexture;

const IMAGE_WGSL: &str = r#"
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
// `xy`: the quad's half size in clip space (negative when mirrored); `zw`: its offset.
@group(0) @binding(2) var<uniform> scale: vec4<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    // Two-triangle strip covering the unit square.
    let uv = vec2<f32>(f32(idx & 1u), f32(idx >> 1u));
    var out: VsOut;
    let at = vec2<f32>((uv.x * 2.0 - 1.0) * scale.x, (1.0 - uv.y * 2.0) * scale.y) + scale.zw;
    out.pos = vec4<f32>(at, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(tex, smp, in.uv);
    // Composite transparency over black.
    return vec4<f32>(c.rgb * c.a, 1.0);
}
"#;

/// How an image is placed on a monitor with a different aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageFit {
    /// Cover the whole monitor and crop the overflow.
    #[default]
    Fill,
    /// Show the whole image with black bars.
    Fit,
    /// Ignore the aspect ratio.
    Stretch,
}

/// Mirroring of an image wallpaper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageFlip {
    /// Mirror horizontally.
    pub x: bool,
    /// Mirror vertically.
    pub y: bool,
}

/// Size of the image quad relative to the monitor, per axis.
fn quad_scale(fit: ImageFit, image: (u32, u32), screen: (u32, u32)) -> [f32; 2] {
    let ratio = (image.0.max(1) as f32 / image.1.max(1) as f32)
        / (screen.0.max(1) as f32 / screen.1.max(1) as f32);
    match fit {
        ImageFit::Stretch => [1.0, 1.0],
        ImageFit::Fill => [ratio.max(1.0), (1.0 / ratio).max(1.0)],
        ImageFit::Fit => [ratio.min(1.0), (1.0 / ratio).min(1.0)],
    }
}

/// [`quad_scale`] enlarged by the user's `zoom` (1 to 3, about the centre), with a negative axis
/// for each mirrored direction. The quad is drawn without culling, so the reversed winding still
/// draws.
fn signed_quad_scale(
    fit: ImageFit,
    flip: ImageFlip,
    zoom: f32,
    image: (u32, u32),
    screen: (u32, u32),
) -> [f32; 2] {
    let zoom = if zoom.is_finite() {
        zoom.clamp(1.0, 3.0)
    } else {
        1.0
    };
    let [x, y] = quad_scale(fit, image, screen).map(|side| side * zoom);
    [if flip.x { -x } else { x }, if flip.y { -y } else { y }]
}

/// How far the quad moves so that `position` of what overflows the screen stays in view: per axis
/// `0` shows the left or top edge, `1` the right or bottom edge, as mpv's `video-align` does.
/// Clip space points up, so the vertical offset is negated. An axis that fits does not move.
fn quad_offset(scale: [f32; 2], position: [f32; 2]) -> [f32; 2] {
    let shift = |side: f32, at: f32| {
        let at = if at.is_finite() {
            at.clamp(0.0, 1.0)
        } else {
            0.5
        };
        (1.0 - 2.0 * at) * (side.abs() - 1.0).max(0.0)
    };
    [shift(scale[0], position[0]), -shift(scale[1], position[1])]
}

/// How an image is drawn on a display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImagePlacement {
    pub fit: ImageFit,
    pub flip: ImageFlip,
    /// The user's zoom, 1 to 3.
    pub zoom: f32,
    /// The part of an image larger than the display that stays in view, per axis from 0 (left
    /// or top) to 1 (right or bottom); 0.5 is the centre.
    pub position: [f32; 2],
}

impl Default for ImagePlacement {
    fn default() -> Self {
        Self {
            fit: ImageFit::default(),
            flip: ImageFlip::default(),
            zoom: 1.0,
            position: [0.5, 0.5],
        }
    }
}

impl ImagePlacement {
    /// The shader's `scale` uniform for an `image` drawn on a `screen` of that pixel size.
    pub(crate) fn uniform(&self, image: (u32, u32), screen: (u32, u32)) -> [f32; 4] {
        let [sx, sy] = signed_quad_scale(self.fit, self.flip, self.zoom, image, screen);
        let [ox, oy] = quad_offset([sx, sy], self.position);
        [sx, sy, ox, oy]
    }
}

/// Decodes an image file, applies its EXIF orientation and keeps it within `max_side` pixels.
///
/// The format is detected from the content. The `image` crate's default allocation limits apply.
fn decode(path: &Path, max_side: u32) -> Result<image::RgbaImage> {
    let fail = |e: &dyn std::fmt::Display| {
        RenderError::TextureUpload(format!("cannot load image `{}`: {e}", path.display()))
    };
    let mut decoder = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| fail(&e))?
        .into_decoder()
        .map_err(|e| fail(&e))?;
    let orientation = decoder.orientation().map_err(|e| fail(&e))?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| fail(&e))?;
    image.apply_orientation(orientation);
    if image.width() > max_side || image.height() > max_side {
        image = image.resize(max_side, max_side, FilterType::Triangle);
    }
    Ok(image.into_rgba8())
}

/// The uploaded image and the pipeline that draws it.
pub struct ImageWallpaper {
    pub(crate) pipeline: wgpu::RenderPipeline,
    pub(crate) texture: GpuTexture,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) size: (u32, u32),
    target_format: wgpu::TextureFormat,
}

impl ImageWallpaper {
    /// Loads `path` and builds a pipeline for surfaces of `target_format`.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::TextureUpload`] when the file cannot be read or decoded.
    pub fn load(gpu: &GpuContext, path: &Path, target_format: wgpu::TextureFormat) -> Result<Self> {
        let device = gpu.device();
        let rgba = decode(path, device.limits().max_texture_dimension_2d)?;
        let size = rgba.dimensions();
        let texture =
            GpuTexture::from_rgba_pixels(gpu, size.0, size.1, &rgba, 0, "image-wallpaper");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image-wallpaper-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("image-wallpaper-shader"),
            source: wgpu::ShaderSource::Wgsl(IMAGE_WGSL.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image-wallpaper-pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(target_format.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            pipeline,
            texture,
            sampler,
            size,
            target_format,
        })
    }
}

/// One monitor's swapchain showing an [`ImageWallpaper`].
pub struct ImageSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl ImageSurface {
    /// Configures `surface` with a non-sRGB format, so image bytes reach the screen unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::UnsupportedSurface`] when the adapter cannot present to it.
    pub fn new(
        gpu: &GpuContext,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let config = gpu.build_unorm_surface_config(&surface, width, height)?;
        surface.configure(gpu.device(), &config);
        Ok(Self { surface, config })
    }

    /// Returns the swapchain texture format.
    #[must_use]
    pub const fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Reconfigures the swapchain for a new size.
    pub fn resize(&mut self, gpu: &GpuContext, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(gpu.device(), &self.config);
    }

    /// Draws and presents the image once, placed as `placement` says. Returns `false` when nothing
    /// was presented (window not visible, or the swapchain must be retried), so the caller should
    /// try again later.
    ///
    /// # Errors
    ///
    /// Fails on a surface validation error or a format that differs from the pipeline's.
    pub fn present(
        &self,
        gpu: &GpuContext,
        wallpaper: &ImageWallpaper,
        placement: ImagePlacement,
    ) -> Result<bool> {
        if wallpaper.target_format != self.config.format {
            return Err(RenderError::UnsupportedSurface);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(gpu.device(), &self.config);
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::SurfaceAcquire(
                    SurfaceAcquireFailure::Validation,
                ));
            }
        };

        let uniform: Vec<u8> = placement
            .uniform(wallpaper.size, (self.config.width, self.config.height))
            .iter()
            .flat_map(|v: &f32| v.to_ne_bytes())
            .collect();
        let device = gpu.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("image-wallpaper-scale"),
            size: uniform.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue().write_buffer(&buffer, 0, &uniform);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image-wallpaper-bg"),
            layout: &wallpaper.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&wallpaper.texture.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&wallpaper.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("image-wallpaper-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("image-wallpaper-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&wallpaper.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..4, 0..1);
        }
        gpu.queue().submit([encoder.finish()]);
        gpu.queue().present(frame);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_crops_and_fit_letterboxes() {
        let wide = (3840, 1080);
        let screen = (1920, 1080);
        assert_eq!(quad_scale(ImageFit::Fill, wide, screen), [2.0, 1.0]);
        assert_eq!(quad_scale(ImageFit::Fit, wide, screen), [1.0, 0.5]);
        assert_eq!(quad_scale(ImageFit::Stretch, wide, screen), [1.0, 1.0]);
    }

    #[test]
    fn flip_mirrors_the_quad() {
        let wide = (3840, 1080);
        let screen = (1920, 1080);
        let none = ImageFlip::default();
        assert_eq!(
            signed_quad_scale(ImageFit::Fill, none, 1.0, wide, screen),
            quad_scale(ImageFit::Fill, wide, screen)
        );
        let x = ImageFlip { x: true, y: false };
        let y = ImageFlip { x: false, y: true };
        let both = ImageFlip { x: true, y: true };
        assert_eq!(
            signed_quad_scale(ImageFit::Fill, x, 1.0, wide, screen),
            [-2.0, 1.0]
        );
        assert_eq!(
            signed_quad_scale(ImageFit::Fit, y, 1.0, wide, screen),
            [1.0, -0.5]
        );
        assert_eq!(
            signed_quad_scale(ImageFit::Stretch, both, 1.0, wide, screen),
            [-1.0, -1.0]
        );
    }

    #[test]
    fn zoom_enlarges_the_quad_within_one_to_three() {
        let wide = (3840, 1080);
        let screen = (1920, 1080);
        let none = ImageFlip::default();
        let mirrored = ImageFlip { x: true, y: false };
        assert_eq!(
            signed_quad_scale(ImageFit::Fill, none, 1.5, wide, screen),
            [3.0, 1.5]
        );
        assert_eq!(
            signed_quad_scale(ImageFit::Stretch, mirrored, 2.0, wide, screen),
            [-2.0, 2.0]
        );
        assert_eq!(
            signed_quad_scale(ImageFit::Stretch, none, 5.0, wide, screen),
            [3.0, 3.0]
        );
        for low in [0.5, f32::NAN] {
            assert_eq!(
                signed_quad_scale(ImageFit::Stretch, none, low, wide, screen),
                [1.0, 1.0]
            );
        }
    }

    #[test]
    fn position_moves_only_what_overflows_the_screen() {
        let wide = (3840, 1080);
        let screen = (1920, 1080);
        let at = |fit, flip, zoom, position| {
            ImagePlacement {
                fit,
                flip,
                zoom,
                position,
            }
            .uniform(wide, screen)
        };
        let none = ImageFlip::default();
        // The centre, and an image that fits, do not move.
        assert_eq!(
            at(ImageFit::Fill, none, 1.0, [0.5, 0.5]),
            [2.0, 1.0, 0.0, 0.0]
        );
        assert_eq!(
            at(ImageFit::Fit, none, 1.0, [0.0, 1.0]),
            [1.0, 0.5, 0.0, 0.0]
        );
        // Cover: 0 puts the image's left edge on the screen's, 1 its right edge.
        assert_eq!(
            at(ImageFit::Fill, none, 1.0, [0.0, 0.0]),
            [2.0, 1.0, 1.0, 0.0]
        );
        assert_eq!(
            at(ImageFit::Fill, none, 1.0, [1.0, 0.5]),
            [2.0, 1.0, -1.0, 0.0]
        );
        // Zoom: 0 on the vertical axis shows the top edge (clip space points up).
        assert_eq!(
            at(ImageFit::Stretch, none, 2.0, [0.5, 0.0]),
            [2.0, 2.0, 0.0, -1.0]
        );
        assert_eq!(
            at(ImageFit::Stretch, none, 2.0, [0.25, 1.0]),
            [2.0, 2.0, 0.5, 1.0]
        );
        // A mirror does not change where the quad sits.
        let both = ImageFlip { x: true, y: true };
        assert_eq!(
            at(ImageFit::Stretch, both, 2.0, [0.0, 0.0]),
            [-2.0, -2.0, 1.0, -1.0]
        );
        // Out of range or not a number: clamped, or the centre.
        assert_eq!(
            at(ImageFit::Fill, none, 1.0, [-3.0, f32::NAN]),
            [2.0, 1.0, 1.0, 0.0]
        );
        assert_eq!(
            ImagePlacement::default().uniform(wide, screen),
            [2.0, 1.0, 0.0, 0.0]
        );
    }

    #[test]
    fn decode_downscales_oversized_images_and_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!("frame_img_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("wide.png");
        image::RgbaImage::new(64, 16).save(&good).unwrap();
        assert_eq!(decode(&good, 32).unwrap().dimensions(), (32, 8));
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(decode(&bad, 32).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
