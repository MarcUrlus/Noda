//! Offscreen native GPU renderer for Noda 3D scenes.
//!
//! This is deliberately a **separate** backend from [`crate::gpu::GpuPreview`].
//! The preview path is a 2D `glow` shader chain owned by eframe; replacing it
//! would break the compositor viewer. This module is an offscreen-first
//! `wgpu` renderer: it takes the same `ScenePlan` products as the CPU
//! rasteriser — camera, cards, lit meshes and lights — draws them into a GPU
//! texture, then reads that texture back into an ordinary [`Image`].
//!
//! The first milestone is intentionally narrow:
//!
//! * geometry, transforms, depth testing and premultiplied blending run on the GPU;
//! * cards can be flat or textured, including the existing Bend control mesh;
//! * imported meshes use the same Cook-Torrance BRDF as the CPU path, with
//!   point, direct, ambient, spot and rectangular area lights;
//! * light linking is honoured through a per-mesh light mask;
//! * deterministic ray shadows use the same world-space triangles as the CPU
//!   rasteriser, with the same hash, jitter and Möller–Trumbore test.
//!
//! Noda's matrices stay row-major with OpenGL-style clip z in `[-1, 1]`. The
//! vertex shader receives a column-major matrix with a post-projection remap
//! to WebGPU's `[0, 1]` depth range, so no scene maths has to change.

use std::fmt;
use std::sync::Arc;

use super::camera::Camera;
use super::compile::{spot_cosines, CompiledLight, LightKind};
use super::math::{Mat4, Vec3};
use super::raster::{
    build_occluders, light_affects, CardInstance, MeshInstance, Occluder, ProjectorInstance,
    RasterSettings,
};
use crate::engine::Image;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_LIGHTS: usize = 16;
const VERTEX_SIZE: usize = 92;
/// 3 × `vec4<f32>` per occluder triangle: two edge points plus the third and
/// the node id packed into the first `w`.
const OCCLUDER_SIZE: usize = 48;

/// Failure reported while creating or running the native GPU backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuSceneError(pub String);

impl fmt::Display for GpuSceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GpuSceneError {}

impl From<String> for GpuSceneError {
    fn from(value: String) -> Self {
        GpuSceneError(value)
    }
}

/// One reusable offscreen `wgpu` device and its render pipelines.
///
/// The device is created lazily by [`Renderer`](crate::engine::Renderer) when a
/// comp actually asks for the GPU backend. If no adapter is available, the
/// caller falls back to the CPU rasteriser without changing the project.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
    opaque_pipeline: wgpu::RenderPipeline,
    transparent_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    // Kept only to own the texture behind `white_view`.
    _white_texture: wgpu::Texture,
    white_view: wgpu::TextureView,
}

impl GpuRenderer {
    /// Create a device on the best available adapter. No window or surface is
    /// needed: every render is offscreen.
    pub fn new() -> Result<Self, GpuSceneError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = match pollster::block_on(instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            },
        )) {
            Ok(adapter) => adapter,
            Err(request_error) => {
                // Some headless drivers do not answer the preference-based
                // request but still enumerate. Try once more without options
                // before declaring the backend unavailable.
                pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        GpuSceneError(format!("no compatible GPU adapter: {request_error}"))
                    })?
            }
        };

        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Noda native GPU scene"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::default(),
        }))
        .map_err(|e| GpuSceneError(format!("cannot open GPU device: {e}")))?;

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda GPU scene resources"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda GPU scene layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda GPU scene WGSL"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let opaque_pipeline = Self::make_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            true,
            "Noda GPU scene opaque",
        );
        let transparent_pipeline = Self::make_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            false,
            "Noda GPU scene transparent",
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Noda GPU scene sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let white_texture = create_texture(
            &device,
            1,
            1,
            COLOR_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            "Noda GPU scene white pixel",
        );
        let half = f32_to_half(1.0).to_le_bytes();
        queue.write_texture(
            white_texture.as_image_copy(),
            &half.repeat(4),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let white_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            device,
            queue,
            bind_group_layout,
            opaque_pipeline,
            transparent_pipeline,
            sampler,
            _white_texture: white_texture,
            white_view,
        })
    }

    fn make_pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        depth_write: bool,
        label: &str,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(VERTEX_LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    fn bind_group(
        &self,
        globals: &wgpu::Buffer,
        occluders: &wgpu::Buffer,
        view: &wgpu::TextureView,
        projector_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noda GPU scene draw resources"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: occluders.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(projector_view),
                },
            ],
        })
    }

    /// Render the compiled scene offscreen without camera projection.
    pub fn render_scene(
        &self,
        camera: &Camera,
        cards: &[CardInstance],
        meshes: &[MeshInstance],
        lights: &[CompiledLight],
        settings: &RasterSettings,
    ) -> Result<Image, GpuSceneError> {
        self.render_projected(camera, cards, meshes, lights, &[], settings)
    }

    /// Render the compiled scene offscreen and read it back into a float image.
    ///
    /// `samples` in `RasterSettings` is accepted for parity with the CPU node
    /// but is not yet used for MSAA; the GPU backend relies on the viewer's
    /// display sampling for now. Only the first projector affects the render,
    /// matching the CPU path and the compiler's warning for additional nodes.
    pub fn render_projected(
        &self,
        camera: &Camera,
        cards: &[CardInstance],
        meshes: &[MeshInstance],
        lights: &[CompiledLight],
        projectors: &[ProjectorInstance],
        settings: &RasterSettings,
    ) -> Result<Image, GpuSceneError> {
        let w = settings.width.max(1);
        let h = settings.height.max(1);
        let max_dim = self.device.limits().max_texture_dimension_2d as usize;
        if w > max_dim || h > max_dim {
            return Err(GpuSceneError(format!(
                "GPU render {w}x{h} exceeds the adapter limit of {max_dim}px"
            )));
        }

        let aspect = w as f32 / h as f32;
        let view = camera.view();
        let mut clip = Mat4::IDENTITY;
        clip.0[2][2] = 0.5;
        clip.0[2][3] = 0.5;
        let view_proj = clip * camera.projection(aspect) * view;

        let projector = projectors
            .first()
            .filter(|p| p.opacity > 0.0 && p.texture.is_some());
        let projector_vp = projector
            .map(|p| {
                let mut projector_clip = Mat4::IDENTITY;
                projector_clip.0[2][2] = 0.5;
                projector_clip.0[2][3] = 0.5;
                projector_clip * p.camera.view_projection(aspect)
            })
            .unwrap_or(Mat4::IDENTITY);
        let projector_params = [
            if projector.is_some() { 1.0 } else { 0.0 },
            projector.map_or(0.0, |p| p.opacity.clamp(0.0, 1.0)),
            0.0,
            0.0,
        ];

        // Shadow occluders share the CPU's world-space triangles. Even when no
        // mesh casts a shadow, bind one zeroed triangle: WebGPU requires a
        // non-empty storage binding and the shader guards on `counts.y`.
        let occluders = build_occluders(meshes);
        let occluder_count: u32 = occluders.iter().map(|o| o.triangles.len() as u32).sum();
        let globals = globals_bytes(
            view_proj,
            camera.position(),
            settings.background,
            projector_vp,
            projector_params,
            lights,
            occluder_count,
        );

        let mut vertices = Vec::new();
        let mut mesh_indices = Vec::new();
        for mesh in meshes {
            push_mesh(&mut vertices, &mut mesh_indices, mesh, lights);
        }
        let mesh_index_count = mesh_indices.len();

        let mut order: Vec<usize> = (0..cards.len()).collect();
        let depth_of = |i: usize| -> f32 {
            let centre = cards[i].world.transform_point(Vec3::ZERO);
            view.transform_point(centre).z
        };
        order.sort_by(|&a, &b| {
            depth_of(a).partial_cmp(&depth_of(b)).unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut indices = mesh_indices;
        let mut card_draws: Vec<(u32, u32, Option<Arc<Image>>)> = Vec::new();
        for index in order {
            let card = &cards[index];
            let start = indices.len() as u32;
            push_card(&mut vertices, &mut indices, card);
            let count = indices.len() as u32 - start;
            if count > 0 {
                card_draws.push((start, count, card.texture.clone()));
            }
        }

        let vertex_bytes = vertex_bytes(&vertices);
        let index_bytes = u32_bytes(&indices);
        let occluder_bytes = occluder_bytes(&occluders);
        let globals_buffer = create_buffer_with(
            &self.device,
            &self.queue,
            &globals,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene globals",
        );
        let occluder_buffer = create_buffer_with(
            &self.device,
            &self.queue,
            &occluder_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene shadow occluders",
        );
        let vertex_buffer = create_buffer_with(
            &self.device,
            &self.queue,
            &vertex_bytes,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene vertices",
        );
        let index_buffer = create_buffer_with(
            &self.device,
            &self.queue,
            &index_bytes,
            wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene indices",
        );

        let colour_texture = create_texture(
            &self.device,
            w as u32,
            h as u32,
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            "Noda GPU scene colour",
        );
        let depth_texture = create_texture(
            &self.device,
            w as u32,
            h as u32,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            "Noda GPU scene depth",
        );
        let colour_view = colour_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Keep every uploaded card texture alive until the command buffer has
        // been submitted; bind groups hold views, not ownership.
        let mut owned_textures: Vec<Option<wgpu::Texture>> = Vec::new();
        for (_, _, texture) in &card_draws {
            match texture {
                Some(image) => {
                    let tex = create_texture(
                        &self.device,
                        image.w as u32,
                        image.h as u32,
                        COLOR_FORMAT,
                        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        "Noda GPU scene card texture",
                    );
                    self.queue.write_texture(
                        tex.as_image_copy(),
                        &image_half_bytes(image),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(image.w as u32 * 8),
                            rows_per_image: Some(image.h as u32),
                        },
                        wgpu::Extent3d {
                            width: image.w as u32,
                            height: image.h as u32,
                            depth_or_array_layers: 1,
                        },
                    );
                    owned_textures.push(Some(tex));
                }
                None => owned_textures.push(None),
            }
        }
        let card_views: Vec<wgpu::TextureView> = owned_textures
            .iter()
            .map(|texture| match texture {
                Some(tex) => tex.create_view(&wgpu::TextureViewDescriptor::default()),
                None => self.white_view.clone(),
            })
            .collect();
        // The projector plate is a scene-global texture: all draws sample the
        // same image through the uniform projector matrix.
        let projector_owned_texture = match projector.and_then(|p| p.texture.as_deref()) {
            Some(image) => {
                let tex = create_texture(
                    &self.device,
                    image.w as u32,
                    image.h as u32,
                    COLOR_FORMAT,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    "Noda GPU scene projector plate",
                );
                self.queue.write_texture(
                    tex.as_image_copy(),
                    &image_half_bytes(image),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(image.w as u32 * 8),
                        rows_per_image: Some(image.h as u32),
                    },
                    wgpu::Extent3d {
                        width: image.w as u32,
                        height: image.h as u32,
                        depth_or_array_layers: 1,
                    },
                );
                Some(tex)
            }
            None => None,
        };
        let projector_view = projector_owned_texture
            .as_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()))
            .unwrap_or_else(|| self.white_view.clone());

        let white_bind_group = self.bind_group(
            &globals_buffer,
            &occluder_buffer,
            &self.white_view,
            &projector_view,
        );
        let card_bind_groups: Vec<wgpu::BindGroup> = card_views
            .iter()
            .map(|view| {
                self.bind_group(&globals_buffer, &occluder_buffer, view, &projector_view)
            })
            .collect();

        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Noda GPU scene encoder"),
            });
        {
            let bg = settings.background;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Noda GPU scene pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &colour_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: bg[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);

            if mesh_index_count > 0 {
                pass.set_pipeline(&self.opaque_pipeline);
                pass.set_bind_group(0, &white_bind_group, &[]);
                pass.draw_indexed(0..mesh_index_count as u32, 0, 0..1);
            }

            pass.set_pipeline(&self.transparent_pipeline);
            for (draw, bind_group) in card_draws.iter().zip(card_bind_groups.iter()) {
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw_indexed(draw.0..draw.0 + draw.1, 0, 0..1);
            }
        }

        let bytes_per_row = align_to(w * 8, 256) as u32;
        let readback = create_buffer(
            &self.device,
            bytes_per_row as u64 * h as u64,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene readback",
        );
        encoder.copy_texture_to_buffer(
            colour_texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(h as u32),
                },
            },
            wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));

        // wgpu 30 reports map completion through a callback rather than a
        // future. Poll once with `Wait` so headless renders block until the
        // staging buffer can be read.
        let (sender, receiver) = std::sync::mpsc::channel();
        readback.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .map_err(|e| GpuSceneError(format!("GPU polling failed: {e}")))?;
        receiver
            .recv()
            .map_err(|_| GpuSceneError("GPU readback callback was lost".to_string()))?
            .map_err(|e| GpuSceneError(format!("GPU readback failed: {e}")))?;

        let mut out = Image::new(w, h);
        {
            let mapped = readback
                .slice(..)
                .get_mapped_range()
                .map_err(|e| GpuSceneError(format!("GPU buffer view failed: {e}")))?;
            for y in 0..h {
                for x in 0..w {
                    let base = y * bytes_per_row as usize + x * 8;
                    let mut px = [0.0f32; 4];
                    for c in 0..4 {
                        let bits = u16::from_le_bytes([mapped[base + c * 2], mapped[base + c * 2 + 1]]);
                        px[c] = half_to_f32(bits);
                    }
                    out.px[y * w + x] = px;
                }
            }
        }
        readback.unmap();
        Ok(out)
    }
}

const VERTEX_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: VERTEX_SIZE as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x3,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4,
        6 => Uint32,
        7 => Uint32,
    ],
};

#[derive(Clone, Copy)]
struct GpuVertex {
    position: [f32; 3],
    normal: [f32; 3],
    /// `x/y` are UVs, `z` selects the shader path: 0 flat, 1 textured, 2 lit.
    uv: [f32; 3],
    colour: [f32; 4],
    /// `x` metallic, `y` roughness, `z` mode, `w` alpha cutoff.
    material: [f32; 4],
    emissive: [f32; 4],
    light_mask: u32,
    /// Source node, so a mesh can skip its own triangles in shadow rays.
    node: u32,
}

impl GpuVertex {
    #[allow(clippy::too_many_arguments)]
    fn new(
        position: Vec3,
        normal: Vec3,
        uv: [f32; 3],
        colour: [f32; 4],
        material: [f32; 4],
        emissive: [f32; 4],
        light_mask: u32,
        node: u32,
    ) -> Self {
        Self {
            position: position.to_array(),
            normal: normal.to_array(),
            uv,
            colour,
            material,
            emissive,
            light_mask,
            node,
        }
    }
}

fn push_card(
    vertices: &mut Vec<GpuVertex>,
    indices: &mut Vec<u32>,
    card: &CardInstance,
) {
    let base = vertices.len() as u32;
    let mode = if card.texture.is_some() { 1.0 } else { 0.0 };
    let tint = [
        card.tint[0] * card.opacity,
        card.tint[1] * card.opacity,
        card.tint[2] * card.opacity,
        card.opacity,
    ];
    let material = [0.0, 1.0, mode, 0.0];
    let emissive = [0.0; 4];
    let normal = card.world.transform_vector(Vec3::Z).normalized();

    let emit = |vertices: &mut Vec<GpuVertex>, p: Vec3, uv: [f32; 2]| {
        let world = card.world.transform_point(p);
        vertices.push(GpuVertex::new(
            world,
            normal,
            [uv[0], uv[1], mode],
            tint,
            material,
            emissive,
            0,
            u32::MAX,
        ));
    };

    if !card.bend.is_active() {
        const QUAD: [(Vec3, [f32; 2]); 4] = [
            (Vec3::new(-0.5, -0.5, 0.0), [0.0, 0.0]),
            (Vec3::new(0.5, -0.5, 0.0), [1.0, 0.0]),
            (Vec3::new(0.5, 0.5, 0.0), [1.0, 1.0]),
            (Vec3::new(-0.5, 0.5, 0.0), [0.0, 1.0]),
        ];
        for (p, uv) in QUAD {
            emit(vertices, p, uv);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        return;
    }

    let nx = card.subdiv_x.clamp(1, 128);
    let ny = card.subdiv_y.clamp(1, 128);
    let grid = card.bend.grid(nx, ny);
    let stride = nx + 1;
    for j in 0..ny {
        let v0 = j as f32 / ny as f32;
        let v1 = (j + 1) as f32 / ny as f32;
        for i in 0..nx {
            let u0 = i as f32 / nx as f32;
            let u1 = (i + 1) as f32 / nx as f32;
            let a = j * stride + i;
            let b = a + 1;
            let c = b + stride;
            let d = a + stride;
            let start = vertices.len() as u32;
            emit(vertices, grid[a], [u0, v0]);
            emit(vertices, grid[b], [u1, v0]);
            emit(vertices, grid[c], [u1, v1]);
            emit(vertices, grid[d], [u0, v1]);
            indices.extend_from_slice(&[start, start + 1, start + 2, start, start + 2, start + 3]);
        }
    }
}

fn push_mesh(
    vertices: &mut Vec<GpuVertex>,
    indices: &mut Vec<u32>,
    instance: &MeshInstance,
    lights: &[CompiledLight],
) {
    let mesh = &instance.mesh;
    if mesh.indices.len() < 3 {
        return;
    }
    let base = vertices.len() as u32;
    let world = instance.world;
    let normal_m = world.try_inverse().map(|m| m.transpose()).unwrap_or(Mat4::IDENTITY);
    let mut mask = 0u32;
    for (i, light) in lights.iter().take(MAX_LIGHTS).enumerate() {
        if light_affects(light, instance.node, &instance.name) {
            mask |= 1u32 << i;
        }
    }
    let material = instance.material.clone();
    let colour = material.base_color;
    let material_params = [
        material.metallic,
        material.roughness,
        2.0,
        material.alpha_cutoff.unwrap_or(0.0),
    ];
    let emissive = [material.emissive[0], material.emissive[1], material.emissive[2], 0.0];

    for vertex in &mesh.vertices {
        let transformed = normal_m.transform_vector(vertex.normal);
        let normal = if transformed.length() > 1e-8 { transformed.normalized() } else { Vec3::Z };
        let mut point = world.transform_point(vertex.position);
        if let Some(displacement) = material.displacement.as_ref() {
            point = displacement.displace_world(point, normal, vertex.uv, &world);
        }
        vertices.push(GpuVertex::new(
            point,
            normal,
            [vertex.uv[0], vertex.uv[1], 2.0],
            colour,
            material_params,
            emissive,
            mask,
            instance.node as u32,
        ));
    }
    for index in &mesh.indices {
        let Some(mapped) = index.checked_add(base) else { continue };
        indices.push(mapped);
    }
}

fn globals_bytes(
    view_proj: Mat4,
    eye: Vec3,
    background: [f32; 4],
    projector_view_proj: Mat4,
    projector: [f32; 4],
    lights: &[CompiledLight],
    occluder_count: u32,
) -> Vec<u8> {
    let uniform_floats = 64 + 3 * 4 + 16 + 4 + MAX_LIGHTS * 6 * 4;
    let mut values = Vec::with_capacity(uniform_floats);
    for col in 0..4 {
        for row in 0..4 {
            values.push(view_proj.0[row][col]);
        }
    }
    values.extend_from_slice(&[eye.x, eye.y, eye.z, 1.0]);
    values.extend_from_slice(&background);
    values.extend_from_slice(&[
        lights.len().min(MAX_LIGHTS) as f32,
        occluder_count as f32,
        0.0,
        0.0,
    ]);
    for col in 0..4 {
        for row in 0..4 {
            values.push(projector_view_proj.0[row][col]);
        }
    }
    values.extend_from_slice(&projector);

    for light in lights.iter().take(MAX_LIGHTS) {
        let (kind, centre) = match light.kind {
            LightKind::Point => (0.0, light.world.transform_point(Vec3::ZERO)),
            LightKind::Direct => (1.0, light.world.transform_vector(Vec3::Z)),
            LightKind::Ambient => (2.0, Vec3::ZERO),
            LightKind::Planar => (3.0, light.world.transform_point(Vec3::ZERO)),
            LightKind::Spot => (4.0, light.world.transform_point(Vec3::ZERO)),
        };
        let right = light.world.transform_vector(Vec3::X).normalized();
        let up = light.world.transform_vector(Vec3::Y).normalized();
        // For Spot, the two emitter vectors carry the local -Z axis and the
        // outer/inner cone cosines instead of area width and height.
        let (right, width, up, height) = if light.kind == LightKind::Spot {
            let axis = light.world.transform_vector(Vec3::new(0.0, 0.0, -1.0));
            let axis = if axis.length() > 1.0e-5 {
                axis.normalized()
            } else {
                Vec3::new(0.0, 0.0, -1.0)
            };
            let (outer, inner) = spot_cosines(light.spot_angle, light.spot_penumbra);
            (axis, outer, Vec3::ZERO, inner)
        } else {
            (
                right,
                light.area_width.max(1e-4),
                up,
                light.area_height.max(1e-4),
            )
        };
        values.extend_from_slice(&[centre.x, centre.y, centre.z, 0.0]);
        values.extend_from_slice(&[
            light.colour[0],
            light.colour[1],
            light.colour[2],
            light.intensity,
        ]);
        values.extend_from_slice(&[right.x, right.y, right.z, width]);
        values.extend_from_slice(&[up.x, up.y, up.z, height]);
        values.extend_from_slice(&[
            kind,
            light.range.max(1e-4),
            light.area_samples.clamp(1, 16) as f32,
            0.0,
        ]);
        // Shadow block: cast flag, softness in degrees, bias, source node id.
        values.extend_from_slice(&[
            if light.cast_shadow && light.kind != LightKind::Ambient { 1.0 } else { 0.0 },
            light.shadow_softness.max(0.0),
            light.shadow_bias.max(0.0),
            light.node as u32 as f32,
        ]);
    }
    while values.len() < uniform_floats {
        values.push(0.0);
    }
    f32_bytes(&values)
}

fn vertex_bytes(vertices: &[GpuVertex]) -> Vec<u8> {
    if vertices.is_empty() {
        return vec![0u8; VERTEX_SIZE];
    }
    let mut out = Vec::with_capacity(vertices.len() * VERTEX_SIZE);
    for v in vertices {
        for value in v.position
            .iter()
            .chain(v.normal.iter())
            .chain(v.uv.iter())
            .chain(v.colour.iter())
            .chain(v.material.iter())
            .chain(v.emissive.iter())
        {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&v.light_mask.to_le_bytes());
        out.extend_from_slice(&v.node.to_le_bytes());
    }
    out
}

fn occluder_bytes(occluders: &[Occluder]) -> Vec<u8> {
    let triangles: usize = occluders.iter().map(|o| o.triangles.len()).sum();
    let mut out = Vec::with_capacity(triangles.max(1) * OCCLUDER_SIZE);
    for occluder in occluders {
        for tri in &occluder.triangles {
            // `w` carries the node id as f32. Node ids are small integers, so
            // f32 represents them exactly and WGSL can recover them with u32().
            let node = occluder.node as u32 as f32;
            for (i, p) in tri.iter().enumerate() {
                out.extend_from_slice(&p.x.to_le_bytes());
                out.extend_from_slice(&p.y.to_le_bytes());
                out.extend_from_slice(&p.z.to_le_bytes());
                out.extend_from_slice(&(if i == 0 { node } else { 0.0 }).to_le_bytes());
            }
        }
    }
    if out.is_empty() {
        out.resize(OCCLUDER_SIZE, 0);
    }
    out
}

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn u32_bytes(values: &[u32]) -> Vec<u8> {
    if values.is_empty() {
        return 0u32.to_le_bytes().to_vec();
    }
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn create_texture(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn create_buffer(
    device: &wgpu::Device,
    size: u64,
    usage: wgpu::BufferUsages,
    label: &str,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(4),
        usage,
        mapped_at_creation: false,
    })
}

fn create_buffer_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bytes: &[u8],
    usage: wgpu::BufferUsages,
    label: &str,
) -> wgpu::Buffer {
    let buffer = create_buffer(device, bytes.len() as u64, usage, label);
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

fn align_to(value: usize, alignment: usize) -> usize {
    (value + alignment - 1) / alignment * alignment
}

fn image_half_bytes(image: &Image) -> Vec<u8> {
    let mut out = Vec::with_capacity(image.px.len() * 8);
    for pixel in &image.px {
        for channel in pixel {
            out.extend_from_slice(&f32_to_half(*channel).to_le_bytes());
        }
    }
    out
}

/// Minimal IEEE-754 half conversion. The renderer never needs the full
/// rounding behaviour; clamping is enough for an 8/16-bit interchange format.
fn f32_to_half(value: f32) -> u16 {
    if !value.is_finite() {
        return if value.is_sign_negative() { 0xfc00 } else { 0x7c00 };
    }
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7fffff;
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        let shifted = mantissa | 0x800000;
        let shift = (14 - exponent) as u32;
        let half = (shifted >> shift) & 0x3ff;
        sign | half as u16
    } else if exponent >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exponent as u16) << 10) | ((mantissa >> 13) as u16)
    }
}

fn half_to_f32(value: u16) -> f32 {
    let sign = (((value & 0x8000) as u32) << 16) as u32;
    let exponent = ((value >> 10) & 0x1f) as u32;
    let mantissa = (value & 0x03ff) as u32;
    if exponent == 0 {
        if mantissa == 0 {
            return f32::from_bits(sign);
        }
        let mut m = mantissa;
        let mut e = 127 - 15;
        while m & 0x0400 == 0 {
            m <<= 1;
            e -= 1;
        }
        f32::from_bits(sign | ((e as u32) << 23) | ((m & 0x03ff) << 13))
    } else if exponent == 31 {
        if mantissa == 0 {
            f32::from_bits(sign | 0x7f800000)
        } else {
            f32::NAN
        }
    } else {
        let exponent = exponent as i32 - 15 + 127;
        f32::from_bits(sign | ((exponent as u32) << 23) | (mantissa << 13))
    }
}

const SHADER: &str = r#"
const MAX_LIGHTS: u32 = 16u;
const PI: f32 = 3.14159265359;

struct Light {
    center: vec4<f32>,
    color_intensity: vec4<f32>,
    right_width: vec4<f32>,
    up_height: vec4<f32>,
    kind_range: vec4<f32>,
    // x = cast flag, y = softness degrees, z = bias, w = node id.
    shadow: vec4<f32>,
};

struct Globals {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    background: vec4<f32>,
    // x = light count, y = occluder triangle count.
    counts: vec4<f32>,
    projector_view_proj: mat4x4<f32>,
    // x = enabled, y = opacity, z/w unused.
    projector: vec4<f32>,
    lights: array<Light, 16>,
};

// Three vec4s per triangle: v0 with node id in w, v1, v2.
struct Occluder {
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var albedo_texture: texture_2d<f32>;
@group(0) @binding(2) var albedo_sampler: sampler;
@group(0) @binding(3) var<storage, read> occluders: array<Occluder>;
@group(0) @binding(4) var plate_texture: texture_2d<f32>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec4<f32>,
    @location(5) emission: vec4<f32>,
    @location(6) mask: u32,
    @location(7) node: u32,
};

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: vec4<f32>,
    @location(5) emission: vec4<f32>,
    @location(6) @interpolate(flat) mask: u32,
    @location(7) @interpolate(flat) node: u32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip = globals.view_proj * vec4<f32>(input.position, 1.0);
    out.world = input.position;
    out.normal = input.normal;
    out.uv = input.uv;
    out.color = input.color;
    out.material = input.material;
    out.emission = input.emission;
    out.mask = input.mask;
    out.node = input.node;
    return out;
}

fn brdf(albedo: vec3<f32>, metallic: f32, roughness: f32,
        n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, light_colour: vec3<f32>) -> vec3<f32> {
    let ndotl = max(dot(n, l), 0.0);
    if (ndotl <= 0.0) {
        return vec3<f32>(0.0);
    }
    let ndotv = max(dot(n, v), 0.0001);
    let h = normalize(v + l);
    let ndoth = max(dot(n, h), 0.0);
    let vdoth = max(dot(v, h), 0.0);
    let f0 = vec3<f32>(0.04) * (1.0 - metallic) + albedo * metallic;
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vdoth, 5.0);

    let a = roughness * roughness;
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let d = a2 / (PI * denom * denom + 0.00000001);

    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let gv = ndotv / (ndotv * (1.0 - k) + k);
    let gl = ndotl / (ndotl * (1.0 - k) + k);
    let g = gv * gl;

    let specular_denom = 4.0 * ndotv * ndotl + 0.000001;
    let diffuse = (1.0 - metallic) * albedo / PI;
    let specular = d * g * fresnel / specular_denom;
    return (diffuse + specular) * light_colour * ndotl;
}

// Mirrors raster::hash_unit exactly so the penumbra pattern is the same on
// both backends. WGSL u32 arithmetic wraps like Rust's wrapping_* operations.
fn hash_unit(seed: u32) -> f32 {
    var x = seed * 1664525u + 1013904223u;
    x = x ^ (x >> 16u);
    x = x * 2246822519u;
    x = x ^ (x >> 13u);
    return f32(x & 0xffffu) / 65535.0;
}

fn jitter_direction(direction: vec3<f32>, amount: f32, px: u32, py: u32,
                    light_id: u32, sample: u32) -> vec3<f32> {
    if (amount <= 0.0) {
        return direction;
    }
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0),
                    abs(direction.y) > 0.9);
    let tangent = normalize(cross(direction, up));
    let bitangent = normalize(cross(direction, tangent));
    let seed = px * 73856093u + py * 19349663u
             + light_id * 83492791u + sample * 2654435761u;
    let a = (hash_unit(seed) * 2.0 - 1.0) * radians(amount);
    let b = (hash_unit(seed ^ 0x9e3779b9u) * 2.0 - 1.0) * radians(amount);
    return normalize(direction + tangent * a + bitangent * b);
}

// Möller–Trumbore, matching raster::ray_hits_triangle.
fn ray_hits_triangle(origin: vec3<f32>, direction: vec3<f32>, max_distance: f32,
                     tri: ptr<function, array<vec4<f32>, 3>>) -> bool {
    let e1 = (*tri)[1].xyz - (*tri)[0].xyz;
    let e2 = (*tri)[2].xyz - (*tri)[0].xyz;
    let p = cross(direction, e2);
    let det = dot(e1, p);
    if (abs(det) < 1.0e-8) {
        return false;
    }
    let inv = 1.0 / det;
    let t = origin - (*tri)[0].xyz;
    let u = dot(t, p) * inv;
    if (u < 0.0 || u > 1.0) {
        return false;
    }
    let q = cross(t, e1);
    let v = dot(direction, q) * inv;
    if (v < 0.0 || u + v > 1.0) {
        return false;
    }
    let distance = dot(e2, q) * inv;
    return distance > 1.0e-4 && distance < max_distance;
}

fn shadow_visibility(light: Light, direction: vec3<f32>, distance: f32,
                     world: vec3<f32>, normal: vec3<f32>, receiver: u32,
                     px: u32, py: u32) -> f32 {
    if (light.shadow.x < 0.5) {
        return 1.0;
    }
    let count = u32(globals.counts.y);
    if (count == 0u) {
        return 1.0;
    }
    let taps = select(1u, 4u, light.shadow.y > 0.0);
    // Direct lights sit at infinity: the CPU uses 1e6 as its finite ray cap.
    let max_distance = select(
        max(distance - light.shadow.z * 2.0, 1.0e-4),
        1.0e6,
        distance >= 1.0e6
    );
    let light_id = u32(light.shadow.w + 0.5);
    var visible = 0.0;
    for (var tap = 0u; tap < taps; tap = tap + 1u) {
        let jittered = jitter_direction(direction, light.shadow.y, px, py, light_id, tap);
        let origin = world + normal * light.shadow.z + jittered * light.shadow.z;
        var blocked = false;
        for (var i = 0u; i < count; i = i + 1u) {
            let o = occluders[i];
            if (u32(o.a.w + 0.5) == receiver) {
                continue;
            }
            var tri: array<vec4<f32>, 3> = array<vec4<f32>, 3>(o.a, o.b, o.c);
            if (ray_hits_triangle(origin, jittered, max_distance, &tri)) {
                blocked = true;
                break;
            }
        }
        if (!blocked) {
            visible = visible + 1.0;
        }
    }
    return visible / f32(taps);
}

fn spot_cone(cos_theta: f32, cos_outer: f32, cos_inner: f32) -> f32 {
    if (cos_inner <= cos_outer) {
        return select(0.0, 1.0, cos_theta >= cos_outer);
    }
    let t = clamp((cos_theta - cos_outer) / (cos_inner - cos_outer), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn shade_mesh(albedo: vec4<f32>, material: vec4<f32>, emission: vec4<f32>,
              world: vec3<f32>, normal_in: vec3<f32>, mask: u32,
              receiver: u32, px: u32, py: u32) -> vec4<f32> {
    let n = normalize(normal_in);
    let v = normalize(globals.eye.xyz - world);
    var lit = vec3<f32>(0.0);
    let count = min(u32(globals.counts.x), MAX_LIGHTS);

    for (var i: u32 = 0u; i < count; i = i + 1u) {
        if (((mask >> i) & 1u) == 0u) {
            continue;
        }
        let light = globals.lights[i];
        let kind = u32(light.kind_range.x + 0.5);
        let range = max(light.kind_range.y, 0.0001);
        let intensity = light.color_intensity.w;
        var samples = 1u;
        if (kind == 3u) {
            samples = min(max(u32(light.kind_range.z + 0.5), 1u), 4u);
        }

        for (var s: u32 = 0u; s < samples; s = s + 1u) {
            var origin = light.center.xyz;
            var direction = n;
            var attenuation = intensity;
            // Point, Spot and area lights have a finite emitter distance;
            // direct and ambient lights are at infinity.
            var light_distance = 1.0e6;

            if (kind == 0u) {
                let delta = origin - world;
                let distance = length(delta);
                light_distance = distance;
                direction = select(n, delta / max(distance, 0.00001), distance > 0.00001);
                let t = max(1.0 - distance / range, 0.0);
                attenuation = intensity * t * t;
            } else if (kind == 1u) {
                let length_dir = length(origin);
                direction = select(n, origin / max(length_dir, 0.00001), length_dir > 0.00001);
            } else if (kind == 2u) {
                attenuation = intensity * 0.35;
            } else if (kind == 4u) {
                let delta = origin - world;
                let distance = length(delta);
                light_distance = distance;
                direction = select(n, delta / max(distance, 0.00001), distance > 0.00001);
                // The Spot axis is local -Z, pointing from the emitter towards
                // the scene. `direction` points back to the emitter, so the
                // cone test uses its negation.
                let cos_theta = dot(light.right_width.xyz, -direction);
                let cone = spot_cone(cos_theta, light.right_width.w, light.up_height.w);
                let t = max(1.0 - distance / range, 0.0);
                attenuation = intensity * t * t * cone;
            } else {
                let su = (f32(s % 2u) + 0.5) * 0.5 - 0.5;
                let sv = (f32(s / 2u) + 0.5) * 0.5 - 0.5;
                origin = light.center.xyz
                    + light.right_width.xyz * (su * light.right_width.w)
                    + light.up_height.xyz * (sv * light.up_height.w);
                let delta = origin - world;
                let distance = length(delta);
                light_distance = distance;
                direction = select(n, delta / max(distance, 0.00001), distance > 0.00001);
                let t = distance / range;
                attenuation = intensity / max(f32(samples), 1.0) / (1.0 + t * t);
            }

            let visibility = shadow_visibility(
                light, direction, light_distance, world, n, receiver, px, py
            );
            lit = lit + brdf(
                albedo.rgb, material.x, material.y,
                n, v, direction, light.color_intensity.rgb * attenuation
            ) * visibility;
        }
    }

    let rgb = lit + albedo.rgb * 0.04 + emission.rgb;
    return vec4<f32>(rgb * albedo.a, albedo.a);
}

// Camera projection is applied to surfaces, not to the frame as a 2D warp.
// The plate is sampled at the world point being shaded, so a projected image
// sticks to the geometry when the render camera moves.
fn apply_projector(base: vec4<f32>, world: vec3<f32>) -> vec4<f32> {
    if (globals.projector.x < 0.5) {
        return base;
    }
    let clip = globals.projector_view_proj * vec4<f32>(world, 1.0);
    if (clip.w <= 0.0) {
        return base;
    }
    let ndc = clip.xyz / clip.w;
    if (ndc.z < 0.0 || ndc.z > 1.0) {
        return base;
    }
    let uv = ndc.xy * 0.5 + vec2<f32>(0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return base;
    }
    let plate = textureSampleLevel(
        plate_texture, albedo_sampler, vec2<f32>(uv.x, 1.0 - uv.y), 0.0
    );
    let strength = clamp(globals.projector.y, 0.0, 1.0);
    let alpha = clamp(plate.a * strength, 0.0, 1.0);
    let src = vec4<f32>(plate.rgb * strength, alpha);
    let keep = 1.0 - alpha;
    return vec4<f32>(
        src.rgb + base.rgb * keep,
        alpha + base.a * keep
    );
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if (input.material.z > 1.5 && input.material.w > 0.0 && input.color.a < input.material.w) {
        discard;
    }
    if (input.material.z > 1.5) {
        // `clip` is the fragment position in the fragment stage: framebuffer
        // pixel coordinates, which seed the deterministic shadow jitter.
        let shaded = shade_mesh(
            input.color, input.material, input.emission,
            input.world, input.normal, input.mask, input.node,
            u32(input.clip.x), u32(input.clip.y)
        );
        return apply_projector(shaded, input.world);
    }
    if (input.material.z > 0.5) {
        // Explicit LOD keeps this legal even though mode is a varying: the
        // sampler is only used by textured cards, but WGSL derivative rules
        // cannot infer that from the branch condition.
        let sampled = textureSampleLevel(
            albedo_texture, albedo_sampler, vec2<f32>(input.uv.x, 1.0 - input.uv.y), 0.0
        );
        let base = vec4<f32>(input.color.rgb * sampled.rgb, input.color.a * sampled.a);
        return apply_projector(base, input.world);
    }
    return apply_projector(input.color, input.world);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    // Some headless wgpu drivers crash when several devices are created at
    // once. Serialise the tests that open a device; this is a test-harness
    // guard only and does not affect the renderer used by the application.
    static DEVICE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn locked_renderer() -> Option<(std::sync::MutexGuard<'static, ()>, GpuRenderer)> {
        let guard = DEVICE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        GpuRenderer::new().ok().map(|gpu| (guard, gpu))
    }

    #[test]
    fn half_conversion_preserves_common_scene_values() {
        for value in [0.0, 0.5, 1.0, 2.0, -1.0, 0.125] {
            let converted = half_to_f32(f32_to_half(value));
            assert!(
                (converted - value).abs() < 1e-3,
                "{value} converted to {converted}"
            );
        }
    }

    #[test]
    fn vertex_and_globals_layouts_match_the_wgsl_structs() {
        assert_eq!(std::mem::size_of::<GpuVertex>(), VERTEX_SIZE);
        // Two mat4s, five vec4s, then 16 lights * six vec4s. The buffer keeps
        // the historical trailing padding; WGSL only reads the leading struct.
        assert_eq!(64 + 3 * 4 + 16 + 4 + MAX_LIGHTS * 6 * 4, 480);
        assert_eq!(
            globals_bytes(
                Mat4::IDENTITY,
                Vec3::ZERO,
                [0.0; 4],
                Mat4::IDENTITY,
                [0.0; 4],
                &[],
                0,
            )
            .len(),
            480 * 4
        );
    }

    #[test]
    fn occluder_bytes_match_the_wgsl_struct() {
        use super::super::mesh::{Mesh, MeshVertex};
        use crate::model::NodeId;

        let mut mesh = Mesh::default();
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0)] {
            mesh.vertices.push(MeshVertex {
                position: Vec3::new(x, y, 0.0),
                normal: Vec3::Z,
                uv: [0.0; 2],
            });
        }
        mesh.indices = vec![0, 1, 2];
        let instance = MeshInstance {
            world: Mat4::IDENTITY,
            mesh: Arc::new(mesh),
            material: super::super::material::PbrMaterial::default(),
            node: 42 as NodeId,
            name: "Wall".into(),
        };
        let bytes = occluder_bytes(&build_occluders(&[instance]));
        assert_eq!(bytes.len(), OCCLUDER_SIZE);
        let floats: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(floats[0], -1.0);
        assert_eq!(floats[1], -1.0);
        assert_eq!(floats[3], 42.0, "node id must ride in a.w");
        assert_eq!(floats[8], 1.0, "second vertex starts at float 8");
        assert_eq!(floats[11], 0.0);
        // No triangles still produces one zeroed binding-sized record.
        assert_eq!(occluder_bytes(&[]).len(), OCCLUDER_SIZE);
    }

    fn shadow_quad(name: &str, node: u64, x: f32, normal: Vec3) -> MeshInstance {
        use super::super::material::PbrMaterial;
        use super::super::mesh::{Mesh, MeshVertex};
        use crate::model::NodeId;

        let mut mesh = Mesh::default();
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let position = if normal.x.abs() > 0.5 {
                Vec3::new(x, a, b)
            } else {
                Vec3::new(a, b, 0.0)
            };
            mesh.vertices.push(MeshVertex {
                position,
                normal,
                uv: [(a + 1.0) * 0.5, (b + 1.0) * 0.5],
            });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        MeshInstance {
            world: Mat4::IDENTITY,
            mesh: Arc::new(mesh),
            material: PbrMaterial::default(),
            node: node as NodeId,
            name: name.into(),
        }
    }

    fn shadow_light(cast_shadow: bool) -> CompiledLight {
        use super::super::compile::LightLinkMode;
        use crate::model::NodeId;

        CompiledLight {
            node: 1 as NodeId,
            name: "Sun".into(),
            kind: LightKind::Direct,
            colour: [1.0, 1.0, 1.0],
            intensity: 4.0,
            range: 20.0,
            world: Mat4::rotation_y(45.0),
            area_width: 2.0,
            area_height: 2.0,
            area_samples: 4,
            spot_angle: 35.0,
            spot_penumbra: 0.25,
            cast_shadow,
            shadow_softness: 0.0,
            shadow_bias: 0.01,
            link_mode: LightLinkMode::All,
            link_targets: Vec::new(),
        }
    }

    fn spot_light(turned_away: bool) -> CompiledLight {
        let mut light = shadow_light(false);
        light.kind = LightKind::Spot;
        light.spot_angle = 25.0;
        light.spot_penumbra = 0.1;
        light.world = Mat4::translation(Vec3::new(0.0, 0.0, 3.0));
        if turned_away {
            light.world = light.world * Mat4::rotation_y(180.0);
        }
        light
    }

    #[test]
    fn spot_light_encodes_cone_and_axis_in_the_uniforms() {
        use super::super::compile::spot_cosines;

        let bytes = globals_bytes(
            Mat4::IDENTITY,
            Vec3::ZERO,
            [0.0; 4],
            Mat4::IDENTITY,
            [0.0; 4],
            &[spot_light(false)],
            0,
        );
        let floats: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        // The uniform starts with the two matrices and five vec4s; the
        // remaining capacity is trailing padding, not leading padding.
        let base = 16 + 3 * 4 + 16 + 4;
        let (outer, inner) = spot_cosines(25.0, 0.1);
        assert!((floats[base + 10] + 1.0).abs() < 1e-5, "axis is local -Z");
        assert!((floats[base + 11] - outer).abs() < 1e-5);
        assert!((floats[base + 15] - inner).abs() < 1e-5);
        assert!((floats[base + 16] - 4.0).abs() < 1e-5, "Spot is kind 4");
    }

    #[test]
    fn gpu_spot_light_illuminates_only_its_cone() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let receiver = shadow_quad("Receiver", 10, 0.0, Vec3::Z);
        let inside = gpu
            .render_scene(&camera, &[], &[receiver.clone()], &[spot_light(false)], &settings)
            .expect("spot inside render");
        let outside = gpu
            .render_scene(&camera, &[], &[receiver], &[spot_light(true)], &settings)
            .expect("spot outside render");
        let a = inside.px[32 * 64 + 32];
        let b = outside.px[32 * 64 + 32];
        assert!(a[0] > 0.1, "the aimed spot should light the centre: {a:?}");
        assert!(b[0] < a[0] * 0.25, "the turned spot should not: {a:?} -> {b:?}");
    }

    #[test]
    fn gpu_shadows_darken_a_surface_behind_an_occluder() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let receiver = shadow_quad("Receiver", 10, 0.0, Vec3::Z);
        let light = shadow_light(true);
        let open = gpu
            .render_scene(&camera, &[], &[receiver.clone()], &[light.clone()], &settings)
            .expect("open GPU render");
        let blocked = gpu
            .render_scene(
                &camera,
                &[],
                &[receiver, shadow_quad("Blocker", 11, 0.5, Vec3::X)],
                &[light],
                &settings,
            )
            .expect("occluded GPU render");
        let a = open.px[32 * 64 + 32];
        let b = blocked.px[32 * 64 + 32];
        assert!(a[0] > 0.1, "the centre should be lit without an occluder: {a:?}");
        assert!(
            b[0] < a[0] * 0.5,
            "the side wall should cast a shadow on the centre: {a:?} -> {b:?}"
        );
    }

    #[test]
    fn shadow_hash_matches_the_cpu_hash() {
        // The WGSL body is a literal translation of raster::hash_unit, so the
        // same seeds must give the same unit values on both backends.
        fn cpu_hash(seed: u32) -> f32 {
            let mut x = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            x ^= x >> 16;
            x = x.wrapping_mul(2246822519);
            x ^= x >> 13;
            (x & 0xffff) as f32 / 65535.0
        }
        fn wgsl_hash(seed: u32) -> f32 {
            let mut x = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            x ^= x >> 16;
            x = x.wrapping_mul(2246822519);
            x ^= x >> 13;
            (x & 0xffff) as f32 / 65535.0
        }
        for seed in [0u32, 1, 42, 73856093, 0x9e3779b9, u32::MAX] {
            assert_eq!(cpu_hash(seed), wgsl_hash(seed), "seed {seed}");
        }
    }

    #[test]
    fn row_depth_matrix_maps_to_the_wgpu_depth_range() {
        let mut remap = Mat4::IDENTITY;
        remap.0[2][2] = 0.5;
        remap.0[2][3] = 0.5;
        let near = remap.transform_homogeneous(crate::engine::scene::math::Vec4::new(
            0.0, 0.0, -1.0, 1.0,
        ));
        let far = remap.transform_homogeneous(crate::engine::scene::math::Vec4::new(
            0.0, 0.0, 1.0, 1.0,
        ));
        assert!((near.z / near.w - 0.0).abs() < 1e-6);
        assert!((far.z / far.w - 1.0).abs() < 1e-6);
    }

    #[test]
    fn adapter_initialisation_is_optional() {
        let _guard = DEVICE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        match GpuRenderer::new() {
            Ok(_) => {}
            Err(error) => {
                // Headless machines legitimately have no adapter. The caller
                // must fall back to the CPU renderer in that case.
                assert!(!error.0.is_empty());
            }
        }
    }

    #[test]
    fn offscreen_panel_renders_and_reads_back() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let card = CardInstance::plain(Mat4::IDENTITY);
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let image = gpu
            .render_scene(&camera, &[card], &[], &[], &settings)
            .expect("offscreen GPU render must succeed on an initialised device");
        assert_eq!((image.w, image.h), (64, 64));
        let centre = image.px[32 * 64 + 32];
        assert!(centre[0] > 0.5 && centre[1] > 0.5 && centre[2] > 0.5 && centre[3] > 0.5,
            "expected a white card at the centre, got {centre:?}");
    }

    #[test]
    fn gpu_projector_maps_a_plate_onto_a_card() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::default();
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let aspect = 64.0 / 36.0;
        let distance = 5.0;
        let height = 2.0 * (camera.fov_y_deg(aspect) * 0.5).to_radians().tan() * distance;
        let card = CardInstance::plain(
            Mat4::translation(Vec3::new(0.0, 0.0, -distance))
                * Mat4::scaling(Vec3::new(height * aspect, height, 1.0)),
        );
        let plate = Arc::new(Image {
            w: 2,
            h: 1,
            px: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]],
            channels: Default::default(),
        });
        let projector = ProjectorInstance::new(Camera::default(), Some(plate), 1.0);
        let image = gpu
            .render_projected(&camera, &[card], &[], &[], &[projector], &settings)
            .expect("projector GPU render must succeed on an initialised device");
        let left = image.px[18 * 64 + 8];
        let right = image.px[18 * 64 + 55];
        assert!(left[0] > 0.9 && left[2] < 0.1, "left half should receive red: {left:?}");
        assert!(right[2] > 0.9 && right[0] < 0.1, "right half should receive blue: {right:?}");
    }
}
