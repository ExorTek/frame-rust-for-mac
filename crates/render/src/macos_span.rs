//! One picture for several displays on macOS: span mode, and clone mode when the displays share a
//! shape (REPORT PERF-11 and BUG-04).
//!
//! A wallpaper is drawn once into a [`SpanCanvas`], and every display then copies its part of the
//! canvas into its own swapchain with a small textured quad. The scene is stepped and drawn once
//! per frame however many displays show it.

use std::collections::HashMap;

use crate::context::GpuContext;
use crate::error::Result;
use crate::image_wallpaper::{ImagePlacement, ImageWallpaper};
use crate::live2d::Live2DRenderer;
use crate::music::MusicRenderer;
use crate::scene_renderer::{SceneMonitorSurface, SceneRenderer};

const SLICE_SHADER: &str = r"
struct Slice { rect: vec4<f32> };
@group(0) @binding(0) var canvas: texture_2d<f32>;
@group(0) @binding(1) var canvas_sampler: sampler;
@group(0) @binding(2) var<uniform> slice: Slice;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    // One triangle that covers the target.
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: Out;
    out.pos = vec4<f32>(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
    out.uv = slice.rect.xy + p * slice.rect.zw;
    return out;
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    return textureSample(canvas, canvas_sampler, in.uv);
}
";

/// The part of the canvas one display shows, in texture coordinates: `[x, y, width, height]`.
pub type Slice = [f32; 4];

/// An offscreen picture as large as every display it serves, and the bind groups that copy each
/// display's part of it.
pub struct SpanCanvas {
    format: wgpu::TextureFormat,
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// Display name to its slice, uniform and bind group.
    slices: HashMap<String, (Slice, wgpu::Buffer, wgpu::BindGroup)>,
}

impl SpanCanvas {
    /// Creates a canvas of `size` pixels in `format`, the format of the display swapchains.
    #[must_use]
    pub fn new(gpu: &GpuContext, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let device = gpu.device();
        let (texture, view) = canvas_texture(gpu, format, size);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("span-canvas-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("span-slice-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("span-slice-shader"),
            source: wgpu::ShaderSource::Wgsl(SLICE_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("span-slice-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("span-slice-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            format,
            size,
            texture,
            view,
            sampler,
            layout,
            pipeline,
            slices: HashMap::new(),
        }
    }

    /// The canvas size in pixels.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Changes the canvas size; its content is lost, and the slices stay.
    pub fn resize(&mut self, gpu: &GpuContext, size: (u32, u32)) {
        if size == self.size {
            return;
        }
        let (texture, view) = canvas_texture(gpu, self.format, size);
        self.texture = texture;
        self.view = view;
        self.size = size;
        let slices: Vec<(String, Slice)> = self
            .slices
            .iter()
            .map(|(name, (slice, _, _))| (name.clone(), *slice))
            .collect();
        self.set_slices(gpu, &slices);
    }

    /// Sets which part of the canvas each display shows; displays not listed show nothing.
    pub fn set_slices(&mut self, gpu: &GpuContext, slices: &[(String, Slice)]) {
        let device = gpu.device();
        self.slices.clear();
        for (name, slice) in slices {
            let bytes: Vec<u8> = slice.iter().flat_map(|v| v.to_ne_bytes()).collect();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("span-slice-rect"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue().write_buffer(&buffer, 0, &bytes);
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("span-slice-bg"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: buffer.as_entire_binding(),
                    },
                ],
            });
            self.slices
                .insert(name.clone(), (*slice, buffer, bind_group));
        }
    }

    /// Steps and draws one scene frame into the canvas. `cursor` is `0..1` of the whole canvas.
    pub fn render_scene(
        &self,
        gpu: &GpuContext,
        renderer: &SceneRenderer,
        time_sec: f32,
        cursor: Option<(f32, f32)>,
    ) {
        let (w, h) = self.size;
        renderer.render_to_view(gpu, &self.view, w, h, time_sec, cursor);
    }

    /// Draws one Live2D frame into the canvas.
    pub fn render_live2d(&self, gpu: &GpuContext, renderer: &mut Live2DRenderer) {
        let (w, h) = self.size;
        renderer.render_to_view(gpu, &self.view, w, h);
    }

    /// Draws one Music wallpaper frame into the canvas.
    pub fn render_music(&self, gpu: &GpuContext, renderer: &mut MusicRenderer, time_sec: f32) {
        let (w, h) = self.size;
        renderer.render_to_view(gpu, &self.view, w, h, time_sec);
    }

    /// Draws one scene frame into the canvas with the transparent Music layer over it. `cursor`
    /// is `0..1` of the whole canvas.
    pub fn render_scene_music(
        &self,
        gpu: &GpuContext,
        scene: &SceneRenderer,
        music: &mut MusicRenderer,
        scene_time_sec: f32,
        music_time_sec: f32,
        cursor: Option<(f32, f32)>,
    ) {
        let (w, h) = self.size;
        scene.render_to_view(gpu, &self.view, w, h, scene_time_sec, cursor);
        music.render_overlay_to_view(gpu, &self.view, w, h, music_time_sec);
    }

    /// Draws a still image over the whole canvas, as `ImageSurface::present` draws it on one
    /// display. The image must have been loaded for the canvas format.
    pub fn draw_image(&self, gpu: &GpuContext, image: &ImageWallpaper, placement: ImagePlacement) {
        draw_image_into(gpu, &self.view, self.size, image, placement);
    }

    /// Copies display `name`'s slice into `surface` and presents it. Does nothing for a display
    /// without a slice.
    ///
    /// # Errors
    ///
    /// The surface errors of `SceneMonitorSurface::render_scene_frame`.
    pub fn present(
        &self,
        gpu: &GpuContext,
        name: &str,
        surface: &SceneMonitorSurface,
    ) -> Result<()> {
        let Some((_, _, bind_group)) = self.slices.get(name) else {
            return Ok(());
        };
        surface.with_frame_view(gpu, |view, _, _| {
            let mut encoder =
                gpu.device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("span-slice-encoder"),
                    });
            {
                let mut pass = begin_pass(&mut encoder, view, "span-slice-pass");
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            gpu.queue().submit([encoder.finish()]);
        })
    }
}

/// Draws a still image onto one display's swapchain and presents it; see
/// [`SpanCanvas::draw_image`].
///
/// # Errors
///
/// The surface errors of `SceneMonitorSurface::render_scene_frame`.
pub fn present_image(
    gpu: &GpuContext,
    surface: &SceneMonitorSurface,
    image: &ImageWallpaper,
    placement: ImagePlacement,
) -> Result<()> {
    surface.with_frame_view(gpu, |view, w, h| {
        draw_image_into(gpu, view, (w, h), image, placement);
    })
}

fn draw_image_into(
    gpu: &GpuContext,
    view: &wgpu::TextureView,
    size: (u32, u32),
    image: &ImageWallpaper,
    placement: ImagePlacement,
) {
    let device = gpu.device();
    let bytes: Vec<u8> = placement
        .uniform(image.size, size)
        .iter()
        .flat_map(|v: &f32| v.to_ne_bytes())
        .collect();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("span-image-scale"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.queue().write_buffer(&buffer, 0, &bytes);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("span-image-bg"),
        layout: &image.pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&image.texture.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&image.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: buffer.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("span-image-encoder"),
    });
    {
        let mut pass = begin_pass(&mut encoder, view, "span-image-pass");
        pass.set_pipeline(&image.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..4, 0..1);
    }
    gpu.queue().submit([encoder.finish()]);
}

fn canvas_texture(
    gpu: &GpuContext,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("span-canvas"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // A scene drawn straight into its target may also copy from it.
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &'a wgpu::TextureView,
    label: &'static str,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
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
    })
}
