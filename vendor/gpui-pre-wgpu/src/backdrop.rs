//! HERDR: blurs what a frame has drawn so far under a rounded rectangle.
//!
//! The renderer ends its pass, the area is copied out of the frame, shrunk, blurred in
//! two directions and drawn back inside the rounded rectangle; then the pass goes on.
//! Every texture keeps the coordinates of the frame (divided by the scale), so one set of
//! parameters serves the four passes.

use bytemuck::{Pod, Zeroable};
use gpui::{Bounds, ScaledPixels, Shadow};

const SLOT: u64 = 256;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    /// The copied area: left, top, right, bottom, in frame pixels.
    area: [f32; 4],
    bounds: [f32; 4],
    mask: [f32; 4],
    /// Top left, top right, bottom right, bottom left.
    radii: [f32; 4],
    sigma: f32,
    scale: f32,
    strength: f32,
    pad: f32,
}

struct Textures {
    width: u32,
    height: u32,
    copy: wgpu::Texture,
    small: [wgpu::TextureView; 2],
    from_copy: wgpu::BindGroup,
    from_small: [wgpu::BindGroup; 2],
}

/// One blur of the frame being recorded.
pub(crate) struct Blur {
    params: Params,
    /// x, y, width, height.
    area: [u32; 4],
    /// The same area in the small textures.
    small: [u32; 4],
}

pub(crate) struct Backdrop {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    slots: u64,
    shrink: wgpu::RenderPipeline,
    across: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    paint: wgpu::RenderPipeline,
    textures: Option<Textures>,
}

fn edges(b: &Bounds<ScaledPixels>) -> [f32; 4] {
    [
        b.origin.x.0,
        b.origin.y.0,
        b.origin.x.0 + b.size.width.0,
        b.origin.y.0 + b.size.height.0,
    ]
}

impl Backdrop {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop_shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("backdrop.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop_pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, blend, depth| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_area"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        // The pass it is drawn in has a depth attachment; what is drawn so far is all below.
        let depth = wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let slots = 32;
        Self {
            shrink: pipeline("fs_shrink", None, None),
            across: pipeline("fs_across", None, None),
            down: pipeline("fs_down", None, None),
            paint: pipeline(
                "fs_paint",
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                Some(depth),
            ),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("backdrop_sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            params: Self::params_buffer(device, slots),
            slots,
            layout,
            textures: None,
        }
    }

    fn params_buffer(device: &wgpu::Device, slots: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("backdrop_params"),
            size: slots * SLOT,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Readies the textures and parameters for a frame's blurs, in drawing order.
    /// One that would show nothing is `None`.
    pub fn prepare<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &wgpu::Texture,
        shadows: impl Iterator<Item = &'a Shadow>,
    ) -> Vec<Option<Blur>> {
        let (width, height) = (frame.width(), frame.height());
        let blurs: Vec<_> = shadows.map(|s| Self::measure(s, width, height)).collect();
        if blurs.len() as u64 > self.slots {
            self.slots = (blurs.len() as u64).next_power_of_two();
            self.params = Self::params_buffer(device, self.slots);
            self.textures = None;
        }
        if self
            .textures
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height)
        {
            self.textures = Some(self.create_textures(device, frame));
        }
        let mut bytes = vec![0u8; blurs.len() * SLOT as usize];
        for (slot, blur) in bytes.chunks_exact_mut(SLOT as usize).zip(&blurs) {
            if let Some(blur) = blur {
                slot[..size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&blur.params));
            }
        }
        queue.write_buffer(&self.params, 0, &bytes);
        blurs
    }

    fn measure(shadow: &Shadow, width: u32, height: u32) -> Option<Blur> {
        let bounds = edges(&shadow.shape_bounds);
        let mask = edges(&shadow.content_mask.bounds);
        let sigma = shadow.blur_radius.0.clamp(0.0, 64.0);
        // A small blur needs the finer picture; a wide one is smooth enough at a quarter.
        let scale: u32 = if sigma < 6.0 { 2 } else { 4 };
        let reach = (sigma * 2.5).ceil() + scale as f32;
        let low = |a: f32, b: f32| ((a.max(b) - reach).max(0.0) as u32) / scale * scale;
        let high = |a: f32, b: f32, end: u32| {
            (((a.min(b) + reach).max(0.0).ceil() as u32).next_multiple_of(scale)).min(end)
        };
        let (left, top) = (low(bounds[0], mask[0]), low(bounds[1], mask[1]));
        let right = high(bounds[2], mask[2], width);
        let bottom = high(bounds[3], mask[3], height);
        if right <= left || bottom <= top || sigma <= 0.0 || shadow.color.a <= 0.0 {
            return None;
        }
        let r = &shadow.shape_corner_radii;
        Some(Blur {
            params: Params {
                area: [left as f32, top as f32, right as f32, bottom as f32],
                bounds,
                mask,
                radii: [r.top_left.0, r.top_right.0, r.bottom_right.0, r.bottom_left.0],
                sigma: sigma / scale as f32,
                scale: scale as f32,
                strength: shadow.color.a,
                pad: 0.0,
            },
            area: [left, top, right - left, bottom - top],
            small: [
                left / scale,
                top / scale,
                (right - left).div_ceil(scale),
                (bottom - top).div_ceil(scale),
            ],
        })
    }

    fn create_textures(&self, device: &wgpu::Device, frame: &wgpu::Texture) -> Textures {
        let (width, height) = (frame.width(), frame.height());
        let texture = |label, width, height, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | usage,
                view_formats: &[],
            })
        };
        let group = |view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("backdrop_bind_group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.params,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<Params>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            })
        };
        let copy = texture("backdrop_copy", width, height, wgpu::TextureUsages::COPY_DST);
        let small = ["backdrop_a", "backdrop_b"].map(|label| {
            texture(
                label,
                width.div_ceil(2),
                height.div_ceil(2),
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default())
        });
        Textures {
            width,
            height,
            from_copy: group(&copy.create_view(&Default::default())),
            from_small: [group(&small[0]), group(&small[1])],
            copy,
            small,
        }
    }

    /// Between passes: blurs the frame so far.
    pub fn blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        blur: &Blur,
        slot: usize,
    ) {
        let Some(textures) = &self.textures else {
            return;
        };
        let origin = wgpu::Origin3d { x: blur.area[0], y: blur.area[1], z: 0 };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { origin, ..frame.as_image_copy() },
            wgpu::TexelCopyTextureInfo { origin, ..textures.copy.as_image_copy() },
            wgpu::Extent3d {
                width: blur.area[2],
                height: blur.area[3],
                depth_or_array_layers: 1,
            },
        );
        for (pipeline, source, target) in [
            (&self.shrink, &textures.from_copy, &textures.small[0]),
            (&self.across, &textures.from_small[0], &textures.small[1]),
            (&self.down, &textures.from_small[1], &textures.small[0]),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("backdrop_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            let [x, y, w, h] = blur.small;
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[(slot as u64 * SLOT) as u32]);
            pass.draw(0..3, 0..1);
        }
    }

    /// In the resumed pass: draws the blurred area. Leaves group 0 and the scissor changed.
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'_>, blur: &Blur, slot: usize) {
        let Some(textures) = &self.textures else {
            return;
        };
        let [x, y, w, h] = blur.area;
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&self.paint);
        pass.set_bind_group(0, &textures.from_small[0], &[(slot as u64 * SLOT) as u32]);
        pass.draw(0..3, 0..1);
    }
}
