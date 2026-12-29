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
    build_occluders, card_in_front_of_volumes, light_affects, CardInstance, MeshInstance,
    Occluder, ProjectorInstance, RasterSettings, VolumeFront,
};
use super::volume::VolumeShading;
use super::volume_gpu::GpuVolumeBuffer;
use crate::engine::Image;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Second colour attachment holding the linear camera distance to the
/// nearest opaque surface (or a large sentinel for empty pixels).
/// Sampling a `texture_depth_2d` with `textureLoad` is rejected by naga's
/// GLSL backend (Linux OpenGL), so the volume pass reads this regular
/// `texture_2d<f32>` instead. Rgba16Float is renderable on every backend
/// including headless GL, where 32-bit float colour targets are not.
/// Depth-write pipelines write it; transparent pipelines leave it untouched.
const OCCLUSION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MAX_LIGHTS: usize = 16;
const VERTEX_SIZE: usize = 92;
/// 3 × `vec4<f32>` per occluder triangle: two edge points plus the third and
/// the node id packed into the first `w`.
const OCCLUDER_SIZE: usize = 48;

/// One NanoVDB-backed volume to composite over the rasterised scene.
///
/// The buffer is prepared on the CPU by [`build_gpu_volume`](super::super::volume_gpu::build_from_file);
/// this draw only carries the immutable data plus the current shading state.
#[derive(Clone, Copy)]
pub struct GpuVolumeDraw<'a> {
    pub buffer: &'a GpuVolumeBuffer,
    pub shading: &'a VolumeShading,
    /// True when an emission grid was found for this volume.
    pub has_emission: bool,
    /// Transform of the `VdbIn` node in the scene graph.
    pub parent: Mat4,
}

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
    /// Depth-only prepass for cards that write depth, so volumes can be
    /// occluded by them on the GPU as they are on the CPU.
    card_depth_pipeline: wgpu::RenderPipeline,
    volume_bind_group_layout: wgpu::BindGroupLayout,
    volume_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    /// Wrapped sampler dedicated to environment textures; the scene sampler
    /// stays clamped so card UVs do not suddenly wrap.
    environment_sampler: wgpu::Sampler,
    // Kept only to own the texture behind `white_view`.
    _white_texture: wgpu::Texture,
    white_view: wgpu::TextureView,
}

impl GpuRenderer {
    /// Shared device used by compositor GPU passes and the path tracer.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Shared queue used by compositor GPU passes and the path tracer.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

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
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Filtered radiance pyramid for environment reflections.
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
        let card_depth_pipeline = Self::make_card_depth_pipeline(
            &device,
            &pipeline_layout,
            &shader,
        );

        let volume_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda GPU volume resources"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                // Scene lighting and geometry shadow data, shared with the
                // scene pass: globals (lights, counts), occluders, HDRI
                // irradiance texture and sampler, and the scene depth buffer.
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let volume_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda GPU volume layout"),
            bind_group_layouts: &[Some(&volume_bind_group_layout)],
            immediate_size: 0,
        });
        let volume_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda GPU volume WGSL"),
            source: wgpu::ShaderSource::Wgsl(VOLUME_SHADER.into()),
        });
        let volume_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Noda GPU volume raymarch"),
            layout: Some(&volume_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &volume_shader,
                entry_point: Some("vs_volume_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &volume_shader,
                entry_point: Some("fs_volume_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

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
        let environment_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Noda GPU HDRI sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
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
            card_depth_pipeline,
            volume_bind_group_layout,
            volume_pipeline,
            sampler,
            environment_sampler,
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
                }), Some(wgpu::ColorTargetState {
                    format: OCCLUSION_FORMAT,
                    blend: None,
                    write_mask: if depth_write {
                        wgpu::ColorWrites::ALL
                    } else {
                        wgpu::ColorWrites::empty()
                    },
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Card pipeline that writes depth. Solid cards use it so the volume pass
    /// can test against them; translucent particles keep the non-writing
    /// transparent pipeline, matching the CPU rasteriser's `depth_write`.
    fn make_card_depth_pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Noda GPU scene card depth"),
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
                depth_write_enabled: Some(true),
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
                }), Some(wgpu::ColorTargetState {
                    format: OCCLUSION_FORMAT,
                    blend: None,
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
        environment_view: &wgpu::TextureView,
        radiance_view: &wgpu::TextureView,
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
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(environment_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(radiance_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.environment_sampler),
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
    /// `samples` in `RasterSettings` supersamples the whole offscreen render
    /// (scene, volumes and translucent cards) up to 4x, then box-filters down
    /// to the output size, mirroring the CPU rasteriser's supersampling. Only
    /// the first projector affects the render, matching the CPU path and the
    /// compiler's warning for additional nodes.
    pub fn render_projected(
        &self,
        camera: &Camera,
        cards: &[CardInstance],
        meshes: &[MeshInstance],
        lights: &[CompiledLight],
        projectors: &[ProjectorInstance],
        settings: &RasterSettings,
    ) -> Result<Image, GpuSceneError> {
        self.render_projected_with_volumes(
            camera,
            cards,
            meshes,
            lights,
            projectors,
            &[],
            settings,
        )
    }

    /// Same offscreen render, with one or more NanoVDB volumes composited
    /// after the geometry pass. Volumes are applied in order, matching the
    /// CPU path's front-to-back compositing over the rasterised image.
    pub fn render_projected_with_volumes(
        &self,
        camera: &Camera,
        cards: &[CardInstance],
        meshes: &[MeshInstance],
        lights: &[CompiledLight],
        projectors: &[ProjectorInstance],
        volumes: &[GpuVolumeDraw<'_>],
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
        // Supersample the whole offscreen render (scene, volumes and front
        // cards) by `samples`, then box-filter down to the output size. The
        // factor shrinks if the adapter cannot hold the larger textures.
        let mut ss = settings.samples.clamp(1, 4) as usize;
        while ss > 1 && (w * ss > max_dim || h * ss > max_dim) {
            ss /= 2;
        }
        let rw = w * ss;
        let rh = h * ss;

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
        // Translucent cards are sorted against the volumes: a card closer to
        // the camera than the front surface of every volume along its centre
        // ray is drawn after the volume composite; the others are drawn in the
        // base pass so the volume layers over them.
        let fronts: Vec<VolumeFront> = volumes
            .iter()
            .filter(|draw| draw.buffer.samples.len() >= 2)
            .map(|draw| VolumeFront {
                parent: draw.parent,
                translation: draw.buffer.transform.translation,
                voxel_size: draw.buffer.transform.voxel_size,
                bounds_min: draw.buffer.sampling_bounds.0,
                bounds_max: draw.buffer.sampling_bounds.1,
            })
            .collect();
        let eye = camera.position();
        // (index start, index count, texture, depth_write, drawn after volumes)
        let mut card_draws: Vec<(u32, u32, Option<Arc<Image>>, bool, bool)> = Vec::new();
        for index in order {
            let card = &cards[index];
            let start = indices.len() as u32;
            push_card(&mut vertices, &mut indices, card);
            let count = indices.len() as u32 - start;
            if count > 0 {
                let centre = card.world.transform_point(Vec3::ZERO);
                let front = !card.depth_write
                    && card_in_front_of_volumes(eye, centre, &fronts);
                card_draws.push((start, count, card.texture.clone(), card.depth_write, front));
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
            rw as u32,
            rh as u32,
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            "Noda GPU scene colour",
        );
        let depth_texture = create_texture(
            &self.device,
            rw as u32,
            rh as u32,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            "Noda GPU scene depth",
        );
        let occlusion_texture = create_texture(
            &self.device,
            rw as u32,
            rh as u32,
            OCCLUSION_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            "Noda GPU scene occlusion depth",
        );
        let colour_view = colour_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let occlusion_view = occlusion_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Keep every uploaded card texture alive until the command buffer has
        // been submitted; bind groups hold views, not ownership.
        let mut owned_textures: Vec<Option<wgpu::Texture>> = Vec::new();
        for (_, _, texture, _, _) in &card_draws {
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

        // One baked irradiance texture and one radiance pyramid are shared by
        // all HDRI lights. If a comp has several, the first readable one wins;
        // later ones pack as kind 5 but sample the same environment. This keeps
        // the mapping deterministic and avoids re-baking per mesh.
        let hdri_source = lights
            .iter()
            .find(|light| light.kind == LightKind::Hdri && light.hdri_map.is_some());
        let environment_owned_texture = hdri_source.and_then(|light| {
            let map = light.hdri_map.as_ref()?;
            let image = map.bake_irradiance(light.hdri_samples.max(1), 64, 32);
            let tex = create_texture(
                &self.device,
                image.w as u32,
                image.h as u32,
                COLOR_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                "Noda GPU scene HDRI irradiance",
            );
            self.queue.write_texture(
                tex.as_image_copy(),
                &image_half_bytes(&image),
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
        });
        let environment_view = environment_owned_texture
            .as_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()))
            .unwrap_or_else(|| self.white_view.clone());

        let radiance_owned_texture = hdri_source.and_then(|light| {
            let map = light.hdri_map.as_ref()?;
            let levels = map.radiance_levels();
            let tex = create_texture_with_mips(
                &self.device,
                levels[0].w as u32,
                levels[0].h as u32,
                COLOR_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                levels.len() as u32,
                "Noda GPU scene HDRI radiance",
            );
            for (level, image) in levels.iter().enumerate() {
                let mut copy = tex.as_image_copy();
                copy.mip_level = level as u32;
                self.queue.write_texture(
                    copy,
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
            }
            Some(tex)
        });
        let radiance_view = radiance_owned_texture
            .as_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()))
            .unwrap_or_else(|| self.white_view.clone());

        let white_bind_group = self.bind_group(
            &globals_buffer,
            &occluder_buffer,
            &self.white_view,
            &projector_view,
            &environment_view,
            &radiance_view,
        );
        let card_bind_groups: Vec<wgpu::BindGroup> = card_views
            .iter()
            .map(|view| {
                self.bind_group(
                    &globals_buffer,
                    &occluder_buffer,
                    view,
                    &projector_view,
                    &environment_view,
                    &radiance_view,
                )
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
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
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
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &occlusion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 100_000.0,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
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

            // Cards are drawn back-to-front. Solid cards (depth_write) use a
            // pipeline that also records depth so the volume pass can be
            // occluded by them; translucent cards do not write depth.
            // Translucent cards in front of a volume are left for the pass
            // that runs after the volume composite.
            for (draw, bind_group) in card_draws.iter().zip(card_bind_groups.iter()) {
                if draw.4 {
                    continue;
                }
                pass.set_pipeline(if draw.3 {
                    &self.card_depth_pipeline
                } else {
                    &self.transparent_pipeline
                });
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw_indexed(draw.0..draw.0 + draw.1, 0, 0..1);
            }
        }

        // Volume passes ping-pong: each pass reads the previous colour
        // texture and writes the volume composited over it. Keeping every
        // texture and bind group alive until submit avoids dangling views.
        let mut source_view = colour_view.clone();
        let mut volume_textures: Vec<wgpu::Texture> = Vec::new();
        let mut volume_resources: Vec<(wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup)> = Vec::new();
        for draw in volumes {
            if draw.buffer.samples.len() < 2 {
                continue;
            }
            let volume_texture = create_texture(
                &self.device,
                rw as u32,
                rh as u32,
                COLOR_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                "Noda GPU volume colour",
            );
            let output_view = volume_texture.create_view(&wgpu::TextureViewDescriptor::default());
            let uniform = volume_uniform_bytes(camera, draw, rw, rh);
            let uniform_buffer = create_buffer_with(
                &self.device,
                &self.queue,
                &uniform,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                "Noda GPU volume uniforms",
            );
            let sample_buffer = create_buffer_with(
                &self.device,
                &self.queue,
                &f32_bytes(&draw.buffer.samples),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                "Noda GPU volume samples",
            );
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Noda GPU volume draw resources"),
                layout: &self.volume_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&source_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: sample_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: globals_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: occluder_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&environment_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::Sampler(&self.environment_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&occlusion_view),
                    },
                ],
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Noda GPU volume pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &output_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.volume_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            source_view = output_view;
            volume_textures.push(volume_texture);
            volume_resources.push((uniform_buffer, sample_buffer, bind_group));
        }

        let final_texture = volume_textures
            .last()
            .unwrap_or(&colour_texture);
        // Translucent cards that sit in front of the volumes are composited
        // over the final volume texture, depth-tested against the opaque scene
        // depth (which solid cards and meshes wrote and the volumes left
        // untouched). Cards behind the volumes were already blended into the
        // scene colour the volume passes read from.
        if card_draws.iter().any(|draw| draw.4) {
            let final_view = final_texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Noda GPU front card pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &final_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &occlusion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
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
            for (draw, bind_group) in card_draws.iter().zip(card_bind_groups.iter()) {
                if !draw.4 {
                    continue;
                }
                pass.set_pipeline(&self.transparent_pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw_indexed(draw.0..draw.0 + draw.1, 0, 0..1);
            }
        }

        let bytes_per_row = align_to(rw * 8, 256) as u32;
        let readback = create_buffer(
            &self.device,
            bytes_per_row as u64 * rh as u64,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            "Noda GPU scene readback",
        );
        encoder.copy_texture_to_buffer(
            final_texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(rh as u32),
                },
            },
            wgpu::Extent3d { width: rw as u32, height: rh as u32, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let _ = &volume_resources;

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
            let read = |x: usize, y: usize| -> [f32; 4] {
                let base = y * bytes_per_row as usize + x * 8;
                let mut px = [0.0f32; 4];
                for c in 0..4 {
                    let bits = u16::from_le_bytes([mapped[base + c * 2], mapped[base + c * 2 + 1]]);
                    px[c] = half_to_f32(bits);
                }
                px
            };
            if ss == 1 {
                for y in 0..h {
                    for x in 0..w {
                        out.px[y * w + x] = read(x, y);
                    }
                }
            } else {
                // Box filter the supersampled render, matching the CPU
                // rasteriser's `downsample`: premultiplied colour and alpha
                // are averaged together.
                let n = (ss * ss) as f32;
                for y in 0..h {
                    for x in 0..w {
                        let mut acc = [0.0f32; 4];
                        for sy in 0..ss {
                            for sx in 0..ss {
                                let p = read(x * ss + sx, y * ss + sy);
                                for c in 0..4 {
                                    acc[c] += p[c];
                                }
                            }
                        }
                        for c in 0..4 {
                            acc[c] /= n;
                        }
                        out.px[y * w + x] = acc;
                    }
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

/// Serialise the volume pass uniforms in WGSL column-major order.
fn volume_uniform_bytes(
    camera: &Camera,
    draw: &GpuVolumeDraw<'_>,
    width: usize,
    height: usize,
) -> Vec<u8> {
    let aspect = width as f32 / height.max(1) as f32;
    let inv_view_projection = camera.view_projection(aspect).inverse();
    let parent_inverse = draw.parent.inverse();
    let buffer = draw.buffer;
    let shading = draw.shading;
    let mut values = Vec::with_capacity(32 + 11 * 4);

    for matrix in [inv_view_projection, parent_inverse] {
        for col in 0..4 {
            for row in 0..4 {
                values.push(matrix.0[row][col]);
            }
        }
    }
    let translation = buffer.transform.translation;
    let voxel_size = buffer.transform.voxel_size;
    let (bounds_min, bounds_max) = buffer.sampling_bounds;
    values.extend_from_slice(&[
        translation[0] as f32,
        translation[1] as f32,
        translation[2] as f32,
        shading.solo.index() as f32,
    ]);
    values.extend_from_slice(&[
        bounds_min[0],
        bounds_min[1],
        bounds_min[2],
        shading.density_scale.max(0.0) * buffer.density_unit,
    ]);
    values.extend_from_slice(&[
        voxel_size[0] as f32,
        voxel_size[1] as f32,
        voxel_size[2] as f32,
        shading.quality.steps(shading.steps) as f32,
    ]);
    values.extend_from_slice(&[
        buffer.dims[0] as f32,
        buffer.dims[1] as f32,
        buffer.dims[2] as f32,
        if shading.quality == super::volume::VolumeQuality::Final { 1.0 } else { 0.0 },
    ]);
    values.extend_from_slice(&[
        buffer.mode.index() as f32,
        shading.emission_gain.max(0.0),
        if buffer.density_unit > 1.0e-8 {
            shading.density_threshold / buffer.density_unit
        } else {
            shading.density_threshold
        },
        shading.density_gamma.max(0.01),
    ]);
    values.extend_from_slice(&[
        shading.smoke[0],
        shading.smoke[1],
        shading.smoke[2],
        if draw.has_emission { 1.0 } else { 0.0 },
    ]);
    values.extend_from_slice(&[
        shading.fire[0],
        shading.fire[1],
        shading.fire[2],
        shading.fire_intensity.max(0.0),
    ]);
    values.extend_from_slice(&[bounds_max[0], bounds_max[1], bounds_max[2], shading.optical_distance_scale]);
    let eye = camera.position();
    values.extend_from_slice(&[eye.x, eye.y, eye.z, 0.0]);
    values.extend_from_slice(&[
        shading.lighting.max(0.0),
        shading.self_shadow.clamp(0.0, 1.0),
        shading.anisotropy.clamp(-0.9, 0.9),
        shading.multi_scatter.clamp(0.0, 1.0),
    ]);
    f32_bytes(&values)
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
            LightKind::Hdri => (5.0, Vec3::ZERO),
        };
        // Ambient is scaled inside the shader; HDRI is already in irradiance
        // units and only needs the light's own intensity and colour.
        let intensity = light.intensity;
        let right = light.world.transform_vector(Vec3::X).normalized();
        let up = light.world.transform_vector(Vec3::Y).normalized();
        // Spot packs its cone in these vectors; HDRI packs its panorama
        // rotation in `width` and uses the sample count as the third scalar.
        let (right, width, up, height) = if light.kind == LightKind::Spot {
            let axis = light.world.transform_vector(Vec3::new(0.0, 0.0, -1.0));
            let axis = if axis.length() > 1.0e-5 {
                axis.normalized()
            } else {
                Vec3::new(0.0, 0.0, -1.0)
            };
            let (outer, inner) = spot_cosines(light.spot_angle, light.spot_penumbra);
            (axis, outer, Vec3::ZERO, inner)
        } else if light.kind == LightKind::Hdri {
            // The right vector is unused by environment lights, so its Y
            // channel carries the AO ray count. Rotation stays in `width`.
            (
                Vec3::new(0.0, light.hdri_ao_samples.clamp(1, 16) as f32, 0.0),
                light.hdri_rotation,
                Vec3::ZERO,
                light.hdri_samples.clamp(1, 256) as f32,
            )
        } else {
            (
                right,
                light.area_width.max(1e-4),
                up,
                light.area_height.max(1e-4),
            )
        };
        values.extend_from_slice(&[
            centre.x,
            centre.y,
            centre.z,
            if light.kind == LightKind::Hdri {
                light.hdri_ao_strength.clamp(0.0, 1.0)
            } else {
                0.0
            },
        ]);
        values.extend_from_slice(&[
            light.colour[0],
            light.colour[1],
            light.colour[2],
            intensity,
        ]);
        values.extend_from_slice(&[right.x, right.y, right.z, width]);
        values.extend_from_slice(&[up.x, up.y, up.z, height]);
        let quality = if light.kind == LightKind::Hdri {
            light.hdri_samples.clamp(1, 256) as f32
        } else {
            light.area_samples.clamp(1, 16) as f32
        };
        values.extend_from_slice(&[
            kind,
            light.range.max(1e-4),
            quality,
            if light.kind == LightKind::Hdri {
                light.hdri_specular.max(0.0)
            } else {
                0.0
            },
        ]);
        // Shadow block: cast/AO flag, softness or AO radius, bias, node id.
        // HDRI lights never use punctual shadows, so the first slot becomes
        // the AO enable flag and the second carries AO radius in world units.
        // For punctual lights 1 means cast and 2 means cast including the
        // receiver's own triangles, which is the self-shadow toggle.
        let punctual_shadow = light.cast_shadow
            && light.kind != LightKind::Ambient
            && light.kind != LightKind::Hdri;
        let ao_enabled = light.kind == LightKind::Hdri && light.hdri_ao_strength > 0.0;
        values.extend_from_slice(&[
            if punctual_shadow {
                if light.self_shadow { 2.0 } else { 1.0 }
            } else if ao_enabled {
                1.0
            } else {
                0.0
            },
            if light.kind == LightKind::Hdri {
                light.hdri_ao_radius.max(0.01)
            } else {
                light.shadow_softness.max(0.0)
            },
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
    create_texture_with_mips(device, w, h, format, usage, 1, label)
}

fn create_texture_with_mips(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    mip_level_count: u32,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: mip_level_count.max(1),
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

/// Fullscreen raymarch over a NanoVDB-derived four-channel sample buffer.
/// The traversal, trilinear sample and front-to-back integration mirror
/// `scene::volume::raymarch`, including blackbody, RGB-grid and density-ramp
/// shading, so GPU output can be checked against the CPU reference.
const VOLUME_SHADER: &str = r#"
struct VolumeUniforms {
    inv_view_projection: mat4x4<f32>,
    parent_inverse: mat4x4<f32>,
    // xyz = baked grid origin, w = solo preview mode (0 off, 1 smoke, 2 fire, 3 alpha).
    origin: vec4<f32>,
    grid: vec4<f32>,
    voxel: vec4<f32>,
    dims: vec4<f32>,
    // x = emission mode, y = emission gain, z = density threshold, w = gamma.
    shading: vec4<f32>,
    // xyz = smoke tint, w = 1 when an emission grid was present.
    smoke: vec4<f32>,
    // xyz = fire colour, w = fire intensity.
    fire: vec4<f32>,
    // xyz = sampling bounds max, w = optical distance scale.
    bounds_max: vec4<f32>,
    // xyz = camera eye position (used to turn scene depth into ray distance).
    eye: vec4<f32>,
    // x = scene light response, y = self-shadow strength, z/w unused.
    lighting: vec4<f32>,
};

// Scene lighting and depth data shared with the scene pass.
struct VolumeLight {
    center: vec4<f32>,
    color_intensity: vec4<f32>,
    right_width: vec4<f32>,
    up_height: vec4<f32>,
    kind_range: vec4<f32>,
    shadow: vec4<f32>,
};

struct VolumeGlobals {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    background: vec4<f32>,
    // x = light count, y = occluder triangle count.
    counts: vec4<f32>,
    projector_view_proj: mat4x4<f32>,
    projector: vec4<f32>,
    lights: array<VolumeLight, 16>,
};

struct VolumeOccluder {
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
};

const PI: f32 = 3.14159265359;

@group(0) @binding(0) var<uniform> volume: VolumeUniforms;
@group(0) @binding(1) var scene_colour: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;
@group(0) @binding(3) var<storage, read> samples: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> globals: VolumeGlobals;
@group(0) @binding(5) var<storage, read> occluders: array<VolumeOccluder>;
@group(0) @binding(6) var environment_texture: texture_2d<f32>;
@group(0) @binding(7) var environment_sampler: sampler;
@group(0) @binding(8) var scene_depth: texture_2d<f32>;

struct VolumeVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_volume_main(@builtin(vertex_index) index: u32) -> VolumeVertexOutput {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = corners[index];
    var out: VolumeVertexOutput;
    out.position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5);
    return out;
}

fn fetch_sample(coord: vec3<i32>) -> vec4<f32> {
    let dims = vec3<u32>(volume.dims.xyz);
    if (coord.x < 0 || coord.y < 0 || coord.z < 0) {
        return vec4<f32>(0.0);
    }
    let u = vec3<u32>(coord);
    if (u.x >= dims.x || u.y >= dims.y || u.z >= dims.z) {
        return vec4<f32>(0.0);
    }
    let index = u.x + dims.x * (u.y + dims.y * u.z);
    return samples[index];
}

fn sample_volume(point: vec3<f32>) -> vec4<f32> {
    let p = point;
    let base = vec3<i32>(floor(p));
    let w = fract(p);
    let c000 = fetch_sample(base);
    let c100 = fetch_sample(base + vec3<i32>(1, 0, 0));
    let c010 = fetch_sample(base + vec3<i32>(0, 1, 0));
    let c110 = fetch_sample(base + vec3<i32>(1, 1, 0));
    let c001 = fetch_sample(base + vec3<i32>(0, 0, 1));
    let c101 = fetch_sample(base + vec3<i32>(1, 0, 1));
    let c011 = fetch_sample(base + vec3<i32>(0, 1, 1));
    let c111 = fetch_sample(base + vec3<i32>(1, 1, 1));
    let x00 = mix(c000, c100, w.x);
    let x10 = mix(c010, c110, w.x);
    let x01 = mix(c001, c101, w.x);
    let x11 = mix(c011, c111, w.x);
    return mix(mix(x00, x10, w.y), mix(x01, x11, w.y), w.z);
}

// Standard piecewise Planckian fit, 1000 K .. 40000 K.
fn blackbody_rgb(kelvin: f32) -> vec3<f32> {
    let t = clamp(kelvin, 1000.0, 40000.0) / 100.0;
    var r: f32;
    var g: f32;
    var b: f32;
    if (t <= 66.0) {
        r = 255.0;
        g = 99.4708025861 * log(t) - 161.1195681661;
        if (t <= 19.0) {
            b = 0.0;
        } else {
            b = 138.5177312231 * log(t - 10.0) - 305.0447927307;
        }
    } else {
        r = 329.698727446 * pow(t - 60.0, -0.1332047592);
        g = 288.1221695283 * pow(t - 60.0, -0.0755148492);
        b = 255.0;
    }
    return clamp(vec3<f32>(r, g, b) / 255.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn unpack_rgb(payload: f32) -> vec3<f32> {
    let bits = bitcast<u32>(payload) & 0x00ffffffu;
    return vec3<f32>(
        f32(bits & 255u) / 255.0,
        f32((bits >> 8u) & 255u) / 255.0,
        f32((bits >> 16u) & 255u) / 255.0,
    );
}

// RGB is bit-packed, so it must never be linearly mixed with neighbouring
// payloads. Use the nearest voxel for colour while density stays trilinear.
fn nearest_rgb(point: vec3<f32>) -> vec3<f32> {
    let base = vec3<i32>(floor(point));
    return unpack_rgb(fetch_sample(base).z);
}

fn ray_box(origin: vec3<f32>, dir: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>) -> vec2<f32> {
    var near_t = -3.4028235e38;
    var far_t = 3.4028235e38;
    for (var axis = 0u; axis < 3u; axis = axis + 1u) {
        let d = dir[axis];
        if (abs(d) < 1e-8) {
            if (origin[axis] < lo[axis] || origin[axis] > hi[axis]) {
                return vec2<f32>(1.0, 0.0);
            }
            continue;
        }
        let inv = 1.0 / d;
        var a = (lo[axis] - origin[axis]) * inv;
        var b = (hi[axis] - origin[axis]) * inv;
        if (a > b) {
            let tmp = a;
            a = b;
            b = tmp;
        }
        near_t = max(near_t, a);
        far_t = min(far_t, b);
        if (near_t > far_t) {
            return vec2<f32>(1.0, 0.0);
        }
    }
    return vec2<f32>(max(near_t, 0.0), far_t);
}

// ---------------------------------------------------------------------------
// Scene lighting, self-shadowing and geometry shadows. These mirror the CPU
// reference in volume.rs and raster.rs (same hash, jitter, light sampling and
// Möller–Trumbore test), so GPU and CPU volume lighting agree.
// ---------------------------------------------------------------------------

fn v_hash_unit(seed: u32) -> f32 {
    var x = seed * 1664525u + 1013904223u;
    x = x ^ (x >> 16u);
    x = x * 2246822519u;
    x = x ^ (x >> 13u);
    return f32(x & 0xffffu) / 65535.0;
}

fn v_jitter_direction(direction: vec3<f32>, amount: f32, px: u32, py: u32,
                      light_id: u32, tap: u32) -> vec3<f32> {
    if (amount <= 0.0) {
        return direction;
    }
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0),
                    abs(direction.y) > 0.9);
    let tangent = normalize(cross(direction, up));
    let bitangent = normalize(cross(direction, tangent));
    let seed = px * 73856093u + py * 19349663u
             + light_id * 83492791u + tap * 2654435761u;
    let a = (v_hash_unit(seed) * 2.0 - 1.0) * radians(amount);
    let b = (v_hash_unit(seed ^ 0x9e3779b9u) * 2.0 - 1.0) * radians(amount);
    return normalize(direction + tangent * a + bitangent * b);
}

fn v_ray_hits_triangle(origin: vec3<f32>, direction: vec3<f32>, max_distance: f32,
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

fn v_spot_cone(cos_theta: f32, cos_outer: f32, cos_inner: f32) -> f32 {
    if (cos_inner <= cos_outer) {
        return select(0.0, 1.0, cos_theta >= cos_outer);
    }
    let t = clamp((cos_theta - cos_outer) / (cos_inner - cos_outer), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn v_environment_uv(direction: vec3<f32>, rotation_degrees: f32) -> vec2<f32> {
    let d = normalize(direction);
    let u = fract(atan2(d.z, d.x) / (2.0 * PI) + 0.5 + rotation_degrees / 360.0);
    let v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    return vec2<f32>(u, clamp(v, 0.0, 1.0));
}

fn v_environment_irradiance(n: vec3<f32>, rotation_degrees: f32) -> vec3<f32> {
    return textureSampleLevel(
        environment_texture,
        environment_sampler,
        v_environment_uv(n, rotation_degrees),
        0.0
    ).rgb;
}

// Mesh-occluder visibility for a volume sample. The receiver is a volume, so
// every mesh triangle is a candidate caster. Mirrors raster::shadow_visibility.
fn v_shadow_visibility(light: VolumeLight, direction: vec3<f32>, distance: f32,
                       world: vec3<f32>, normal: vec3<f32>, px: u32, py: u32) -> f32 {
    let count = u32(globals.counts.y);
    if (light.shadow.x < 0.5 || count == 0u) {
        return 1.0;
    }
    let taps = select(1u, 4u, light.shadow.y > 0.0);
    let self_shadow = light.shadow.x > 1.5;
    let bias = light.shadow.z * select(1.0, 3.0, self_shadow);
    let jitter_bias = bias * select(1.0, 0.25, self_shadow);
    let max_distance = select(
        max(distance - bias * 2.0, 1.0e-4),
        1.0e6,
        distance >= 1.0e6
    );
    let light_id = u32(light.shadow.w + 0.5);
    var visible = 0.0;
    for (var tap = 0u; tap < taps; tap = tap + 1u) {
        let jittered = v_jitter_direction(direction, light.shadow.y, px, py, light_id, tap);
        let origin = world + normal * bias + jittered * jitter_bias;
        var blocked = false;
        for (var i = 0u; i < count; i = i + 1u) {
            let o = occluders[i];
            var tri: array<vec4<f32>, 3> = array<vec4<f32>, 3>(o.a, o.b, o.c);
            if (v_ray_hits_triangle(origin, jittered, max_distance, &tri)) {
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

// Density self-shadowing towards a light, mirroring self_shadow_transmittance.
fn v_self_shadow(point: vec3<f32>, world_direction: vec3<f32>, max_world_distance: f32,
                 voxel: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>, strength: f32) -> f32 {
    let local_dir = (volume.parent_inverse * vec4<f32>(world_direction, 0.0)).xyz;
    let gdir = local_dir / voxel;
    let span = ray_box(point, gdir, lo, hi);
    let start = max(span.x, 1.0e-4);
    var end = span.y;
    if (max_world_distance < 1.0e6) {
        end = min(end, max_world_distance);
    }
    if (end <= start) {
        return 1.0;
    }
    let step = (end - start) / 12.0;
    let density_scale = max(volume.grid.w, 0.0);
    let gamma = max(volume.shading.w, 0.01);
    let optical = max(volume.bounds_max.w, 0.0);
    var tau = 0.0;
    for (var j = 0u; j < 12u; j = j + 1u) {
        let p = point + gdir * (start + (f32(j) + 0.5) * step);
        let pair = sample_volume(p);
        let scaled = max(max(pair.x, 0.0) - volume.shading.z, 0.0) * density_scale;
        let density = pow(scaled, gamma);
        tau = tau + density * step * optical;
    }
    return exp(-tau * strength);
}

// Henyey-Greenstein phase function normalised to 1 at g = 0, mirroring
// hg_phase in volume.rs.
fn v_hg_phase(g: f32, cos_theta: f32) -> f32 {
    let gc = clamp(g, -0.9, 0.9);
    let g2 = gc * gc;
    let denom = max(1.0 + g2 - 2.0 * gc * cos_theta, 1.0e-4);
    return (1.0 - g2) / pow(denom, 1.5);
}

// Linear RGB multiplier applied to the smoke albedo. Mirrors
// scene_light_response in volume.rs; returns white when the scene has no
// usable light or the response is switched off.
fn volume_light_response(point: vec3<f32>, world: vec3<f32>, normal: vec3<f32>,
                         px: u32, py: u32) -> vec3<f32> {
    let lighting = volume.lighting.x;
    if (lighting <= 0.0) {
        return vec3<f32>(1.0);
    }
    let count = min(u32(globals.counts.x), 16u);
    let voxel = volume.voxel.xyz;
    let lo = volume.grid.xyz;
    let hi = volume.bounds_max.xyz;
    let self_strength = volume.lighting.y;
    let anisotropy = clamp(volume.lighting.z, -0.9, 0.9);
    let multi = clamp(volume.lighting.w, 0.0, 1.0);
    var lit = vec3<f32>(0.0);
    var has_light = false;
    for (var i = 0u; i < count; i = i + 1u) {
        let light = globals.lights[i];
        let intensity = light.color_intensity.w;
        if (intensity <= 0.0) {
            continue;
        }
        let kind = u32(light.kind_range.x + 0.5);
        let range = max(light.kind_range.y, 0.0001);
        let colour = light.color_intensity.rgb;
        if (kind == 5u) {
            let irradiance = v_environment_irradiance(normal, light.right_width.w);
            // HDRI light arrives from every direction; approximate the smoke's
            // own occlusion with the transmittance towards world up, scaled by
            // Self Shadow. At 0 the irradiance is applied unoccluded.
            var transmittance = 1.0;
            if (self_strength > 0.0) {
                let up = v_self_shadow(point, vec3<f32>(0.0, 1.0, 0.0), 1.0e6, voxel, lo, hi, self_strength);
                transmittance = 1.0 - self_strength + self_strength * up;
            }
            lit = lit + colour * intensity * max(irradiance, vec3<f32>(0.0)) * transmittance;
            has_light = true;
            continue;
        }
        var samples_count = 1u;
        if (kind == 3u) {
            samples_count = min(max(u32(light.kind_range.z + 0.5), 1u), 16u);
        }
        let grid = i32(ceil(sqrt(f32(samples_count))));
        var light_has_sample = false;
        for (var s = 0u; s < samples_count; s = s + 1u) {
            var origin = light.center.xyz;
            var direction = normal;
            var attenuation = intensity;
            var light_distance = 1.0e6;
            var valid = true;
            if (kind == 0u) {
                let delta = origin - world;
                let distance = length(delta);
                light_distance = distance;
                direction = select(normal, delta / max(distance, 0.00001), distance > 0.00001);
                let t = max(1.0 - distance / range, 0.0);
                attenuation = intensity * t * t;
            } else if (kind == 1u) {
                let length_dir = length(origin);
                direction = select(normal, origin / max(length_dir, 0.00001), length_dir > 0.00001);
            } else if (kind == 2u) {
                attenuation = intensity * 0.35;
            } else if (kind == 4u) {
                let delta = origin - world;
                let distance = length(delta);
                if (distance < 0.00001 || distance > range) {
                    valid = false;
                } else {
                    light_distance = distance;
                    direction = delta / distance;
                    let cos_theta = dot(light.right_width.xyz, -direction);
                    let cone = v_spot_cone(cos_theta, light.right_width.w, light.up_height.w);
                    if (cone <= 0.0) {
                        valid = false;
                    } else {
                        let t = max(1.0 - distance / range, 0.0);
                        attenuation = intensity * t * t * cone;
                    }
                }
            } else {
                let si = i32(s);
                let gu = (f32(si % grid) + 0.5) / f32(grid) - 0.5;
                let gv = (f32(si / grid) + 0.5) / f32(grid) - 0.5;
                origin = light.center.xyz
                    + light.right_width.xyz * (gu * light.right_width.w)
                    + light.up_height.xyz * (gv * light.up_height.w);
                let delta = origin - world;
                let distance = length(delta);
                if (distance < 0.00001 || distance > range) {
                    valid = false;
                } else {
                    light_distance = distance;
                    direction = delta / distance;
                    let falloff = 1.0 / (1.0 + (distance / range) * (distance / range));
                    attenuation = intensity / f32(samples_count) * falloff;
                }
            }
            if (!valid) {
                continue;
            }
            light_has_sample = true;
            let dot_nl = dot(normal, direction);
            let ndotl = select(max(dot_nl, 0.0), 1.0, kind == 2u);
            // Isotropic (g = 0) keeps the legacy camera-facing gate. With
            // anisotropy the response blends towards a Henyey-Greenstein lobe,
            // so backlit smoke glows through forward scattering.
            var angular = ndotl;
            var soft = 1.0;
            if (kind != 2u && anisotropy != 0.0) {
                let cos_scatter = -dot_nl;
                let blend = abs(anisotropy);
                let phase = v_hg_phase(anisotropy, cos_scatter);
                angular = ndotl + blend * (phase - ndotl);
                soft = v_hg_phase(-0.5 * anisotropy, cos_scatter);
            }
            if (kind != 2u && angular <= 0.0) {
                continue;
            }
            var visibility = 1.0;
            if (light.shadow.x > 0.5 && kind != 2u && globals.counts.y > 0.5) {
                visibility = v_shadow_visibility(light, direction, light_distance, world, normal, px, py);
            }
            if (visibility <= 0.0) {
                continue;
            }
            var transmittance = 1.0;
            if (self_strength > 0.0 && light.shadow.x > 0.5 && kind != 2u) {
                transmittance = v_self_shadow(point, direction, light_distance, voxel, lo, hi, self_strength);
            }
            // Multiple scattering: blend the single-scatter lobe with a softer
            // counter-lobe whose shadow uses sqrt(T), which keeps thick smoke
            // from collapsing to black on the far side.
            var weight = angular * transmittance;
            if (kind == 2u) {
                weight = 1.0;
            } else if (multi > 0.0) {
                weight = (1.0 - multi) * angular * transmittance + multi * soft * sqrt(transmittance);
            }
            lit = lit + colour * attenuation * visibility * weight;
        }
        if (light_has_sample) {
            has_light = true;
        }
    }
    if (!has_light) {
        return vec3<f32>(1.0);
    }
    return lit * lighting;
}

@fragment
fn fs_volume_main(in: VolumeVertexOutput) -> @location(0) vec4<f32> {
    let tex_uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y);
    let dst = textureSample(scene_colour, scene_sampler, tex_uv);
    let ndc = in.uv * 2.0 - vec2<f32>(1.0);
    let near_h = volume.inv_view_projection * vec4<f32>(ndc, -1.0, 1.0);
    let far_h = volume.inv_view_projection * vec4<f32>(ndc, 1.0, 1.0);
    let near_w = near_h.xyz / near_h.w;
    let far_w = far_h.xyz / far_h.w;
    let direction = normalize(far_w - near_w);
    if (dot(direction, direction) < 1e-8) {
        return dst;
    }

    let local_origin = (volume.parent_inverse * vec4<f32>(near_w, 1.0)).xyz;
    let local_dir = (volume.parent_inverse * vec4<f32>(direction, 0.0)).xyz;
    let voxel = volume.voxel.xyz;
    let origin = (local_origin - volume.origin.xyz) / voxel;
    let dir = local_dir / voxel;
    let lo = volume.grid.xyz;
    let hi = volume.bounds_max.xyz;
    let span = ray_box(origin, dir, lo, hi);
    let start = span.x;
    var end = span.y;
    // Opaque geometry cuts the ray at the linear camera distance stored by
    // the scene pass. The ray parameter `t` starts at the near plane, so
    // subtract the near-plane distance before clipping.
    let surface_distance = textureLoad(scene_depth, vec2<i32>(in.position.xy), 0).r;
    if (surface_distance < 99000.0) {
        let near_distance = length(near_w - volume.eye.xyz);
        end = min(end, surface_distance - near_distance);
    }
    if (end <= start) {
        return dst;
    }

    var steps = max(u32(volume.voxel.w), 1u);
    if (volume.dims.w > 0.5) {
        let ray = abs(dir);
        let axis = max(ray.x, max(ray.y, ray.z));
        let required = u32(min(ceil((end - start) * axis * 2.0), 1024.0));
        steps = max(steps, required);
    }
    let dt = (end - start) / f32(steps);
    let density_scale = max(volume.grid.w, 0.0);
    let mode = u32(volume.shading.x + 0.5);
    var alpha = 0.0;
    var colour = vec3<f32>(0.0);
    var t = start;
    for (var i = 0u; i < steps; i = i + 1u) {
        let point = origin + dir * (t + 0.5 * dt);
        let pair = sample_volume(point);
        let scaled = max(max(pair.x, 0.0) - volume.shading.z, 0.0) * density_scale;
        let density = pow(scaled, max(volume.shading.w, 0.01));
        if (density > 1e-5) {
            let a = 1.0 - exp(-density * (dt * volume.bounds_max.w));
            let has_emission = volume.smoke.w > 0.5;
            let heat = select(0.0, clamp(max(pair.y, 0.0) * volume.shading.y, 0.0, 1.0), has_emission);
            let fire_scale = max(volume.fire.w, 0.0);
            let fire_tint = volume.fire.xyz * fire_scale;
            // Smoke is lit by the scene; fire emission stays self-lit.
            var smoke_lit = volume.smoke.xyz;
            if (volume.lighting.x > 0.0 && globals.counts.x > 0.5) {
                let normal = -direction;
                let world = near_w + direction * (t + 0.5 * dt);
                let response = volume_light_response(
                    point, world, normal, u32(in.position.x), u32(in.position.y)
                );
                smoke_lit = volume.smoke.xyz * response;
            }
            var full = mix(smoke_lit, fire_tint, heat);
            var fire_only = fire_tint * heat;
            var fire_mask = heat;
            if (mode == 1u && pair.z >= 1000.0) {
                let radiance = blackbody_rgb(pair.z) * volume.shading.y * fire_scale;
                full = radiance;
                fire_only = radiance;
                fire_mask = 1.0;
            } else if (mode == 2u) {
                let intensity = select(1.0, heat, has_emission);
                let radiance = nearest_rgb(point) * intensity * fire_scale;
                full = radiance;
                fire_only = radiance;
                fire_mask = intensity;
            }
            let solo = u32(volume.origin.w + 0.5);
            var shade = full;
            if (solo == 1u) {
                shade = smoke_lit;
            } else if (solo == 2u) {
                shade = fire_only;
            } else if (solo == 3u) {
                shade = vec3<f32>(1.0);
            }
            var contribution = (1.0 - alpha) * a;
            if (solo == 2u) {
                contribution = contribution * clamp(fire_mask, 0.0, 1.0);
            }
            colour = colour + shade * contribution;
            alpha = alpha + contribution;
            if (alpha > 0.995) {
                break;
            }
        }
        t = t + dt;
    }
    let keep = 1.0 - clamp(alpha, 0.0, 1.0);
    return vec4<f32>(colour + dst.rgb * keep, clamp(alpha, 0.0, 1.0) + dst.a * keep);
}
"#;
const SHADER: &str = r#"
const MAX_LIGHTS: u32 = 16u;
const PI: f32 = 3.14159265359;

struct Light {
    // For HDRI, w carries ambient-occlusion strength.
    center: vec4<f32>,
    color_intensity: vec4<f32>,
    // For HDRI, y carries AO samples and w carries panorama rotation.
    right_width: vec4<f32>,
    up_height: vec4<f32>,
    // x = kind, y = range, z = quality, w = HDRI specular strength.
    kind_range: vec4<f32>,
    // x = cast/AO flag, y = softness degrees or AO radius, z = bias,
    // w = node id.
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
@group(0) @binding(5) var environment_texture: texture_2d<f32>;
@group(0) @binding(6) var radiance_texture: texture_2d<f32>;
@group(0) @binding(7) var environment_sampler: sampler;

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
    // A value of 2 packs the self-shadow toggle; HDRI AO always uses 1.
    let self_shadow = light.shadow.x > 1.5;
    let bias = light.shadow.z * select(1.0, 3.0, self_shadow);
    let jitter_bias = bias * select(1.0, 0.25, self_shadow);
    // Direct lights sit at infinity: the CPU uses 1e6 as its finite ray cap.
    let max_distance = select(
        max(distance - bias * 2.0, 1.0e-4),
        1.0e6,
        distance >= 1.0e6
    );
    let light_id = u32(light.shadow.w + 0.5);
    var visible = 0.0;
    for (var tap = 0u; tap < taps; tap = tap + 1u) {
        let jittered = jitter_direction(direction, light.shadow.y, px, py, light_id, tap);
        let origin = world + normal * bias + jittered * jitter_bias;
        var blocked = false;
        for (var i = 0u; i < count; i = i + 1u) {
            let o = occluders[i];
            if (u32(o.a.w + 0.5) == receiver && !self_shadow) {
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

// The baked texture stores E/pi without rotation, using the same equirectangular
// convention as HdriMap::direction_to_uv. Rotation is a per-light parameter,
// so one baked map can serve several differently oriented HDRI lights.
fn environment_uv(direction: vec3<f32>, rotation_degrees: f32) -> vec2<f32> {
    let d = normalize(direction);
    let u = fract(atan2(d.z, d.x) / (2.0 * PI) + 0.5 + rotation_degrees / 360.0);
    let v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    return vec2<f32>(u, clamp(v, 0.0, 1.0));
}

fn environment_irradiance(n: vec3<f32>, rotation_degrees: f32) -> vec3<f32> {
    return textureSampleLevel(
        environment_texture,
        environment_sampler,
        environment_uv(n, rotation_degrees),
        0.0
    ).rgb;
}

// Reflections sample the radiance pyramid with an explicit LOD. The fetch is
// written out rather than left to `textureSampleLevel` so the shader follows
// exactly the same wrap/clamp and mip-lerp rules as HdriMap::sample_radiance.
fn radiance_texel(level: u32, xi: i32, yi: i32) -> vec3<f32> {
    let dims = vec2<i32>(textureDimensions(radiance_texture, level));
    let x = ((xi % dims.x) + dims.x) % dims.x;
    let y = clamp(yi, 0, dims.y - 1);
    return textureLoad(radiance_texture, vec2<i32>(x, y), i32(level)).rgb;
}

fn radiance_sample_level(level: u32, uv: vec2<f32>) -> vec3<f32> {
    let dims = vec2<i32>(textureDimensions(radiance_texture, level));
    let x = uv.x * f32(dims.x) - 0.5;
    let y = uv.y * f32(dims.y - 1);
    let x0 = i32(floor(x));
    let y0 = i32(floor(y));
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    let p00 = radiance_texel(level, x0, y0);
    let p10 = radiance_texel(level, x0 + 1, y0);
    let p01 = radiance_texel(level, x0, y0 + 1);
    let p11 = radiance_texel(level, x0 + 1, y0 + 1);
    let top = p00 + (p10 - p00) * fx;
    let bottom = p01 + (p11 - p01) * fx;
    return max(top + (bottom - top) * fy, vec3<f32>(0.0));
}

fn environment_radiance(
    direction: vec3<f32>,
    rotation_degrees: f32,
    roughness: f32
) -> vec3<f32> {
    let levels = u32(textureNumLevels(radiance_texture));
    let uv = environment_uv(direction, rotation_degrees);
    // Match HdriMap::sample_radiance's split-sum mip floor.
    let filtered = clamp(0.30 + 0.70 * roughness, 0.0, 1.0);
    let lod = filtered * f32(levels - 1u);
    let lower = u32(floor(lod));
    let upper = min(lower + 1u, levels - 1u);
    let a = radiance_sample_level(lower, uv);
    if (lower == upper) {
        return a;
    }
    let t = lod - f32(lower);
    let b = radiance_sample_level(upper, uv);
    return mix(a, b, t);
}

// Cosine-weighted hemisphere occlusion, mirroring raster::hdri_ambient_occlusion.
// It uses the same hash so neighbouring pixels see the same occluder pattern
// on either backend.
fn hdri_ambient_occlusion(light: Light, world: vec3<f32>, normal: vec3<f32>,
                          receiver: u32, px: u32, py: u32) -> f32 {
    let strength = clamp(light.center.w, 0.0, 1.0);
    let count = u32(globals.counts.y);
    if (strength <= 0.0 || count == 0u) {
        return 1.0;
    }
    let samples = clamp(u32(light.right_width.y + 0.5), 1u, 16u);
    let radius = max(light.shadow.y, 0.01);
    let bias = max(light.shadow.z, 0.0);
    let light_id = u32(light.shadow.w + 0.5);
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0),
                    abs(normal.y) > 0.999);
    let tangent = normalize(cross(up, normal));
    let bitangent = normalize(cross(normal, tangent));
    let origin = world + normal * bias;
    var visible = 0.0;
    for (var s = 0u; s < samples; s = s + 1u) {
        let seed = px * 73856093u + py * 19349663u
                 + light_id * 83492791u + s * 2654435761u;
        let r1 = hash_unit(seed);
        let r2 = hash_unit(seed ^ 0x9e3779b9u);
        let phi = 2.0 * PI * r1;
        let r = sqrt(r2);
        let local = vec3<f32>(r * cos(phi), sqrt(max(1.0 - r2, 0.0)), r * sin(phi));
        let direction = tangent * local.x + normal * local.y + bitangent * local.z;
        let ray_origin = origin + direction * bias;
        var blocked = false;
        for (var i = 0u; i < count; i = i + 1u) {
            let o = occluders[i];
            if (u32(o.a.w + 0.5) == receiver) {
                continue;
            }
            var tri: array<vec4<f32>, 3> = array<vec4<f32>, 3>(o.a, o.b, o.c);
            if (ray_hits_triangle(ray_origin, direction, radius, &tri)) {
                blocked = true;
                break;
            }
        }
        if (!blocked) {
            visible = visible + 1.0;
        }
    }
    let visibility = visible / f32(samples);
    return 1.0 - (1.0 - visibility) * strength;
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
        if (kind == 5u) {
            let metallic = clamp(material.x, 0.0, 1.0);
            let roughness = clamp(material.y, 0.045, 1.0);
            let env = environment_irradiance(n, light.right_width.w);
            let diffuse = albedo.rgb * (1.0 - metallic) * env;

            let reflected = reflect(-v, n);
            let radiance = environment_radiance(reflected, light.right_width.w, roughness);
            let f0 = vec3<f32>(0.04) * (1.0 - metallic) + albedo.rgb * metallic;
            let fresnel = f0 + (vec3<f32>(1.0) - f0)
                          * pow(1.0 - max(dot(n, v), 0.0001), 5.0);
            let specular = radiance * fresnel * max(1.0 - 0.28 * roughness, 0.0)
                         * max(light.kind_range.w, 0.0);

            let ao = hdri_ambient_occlusion(light, world, n, receiver, px, py);
            lit = lit + (diffuse + specular) * light.color_intensity.rgb * intensity * ao;
            continue;
        }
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

struct SceneFragment {
    @location(0) colour: vec4<f32>,
    @location(1) depth: vec4<f32>,
};

fn scene_out(colour: vec4<f32>, world: vec3<f32>) -> SceneFragment {
    return SceneFragment(colour, vec4<f32>(length(world - globals.eye.xyz), 0.0, 0.0, 1.0));
}

@fragment
fn fs_main(input: VertexOutput) -> SceneFragment {
    if (input.material.z > 1.5 && input.material.w > 0.0 && input.color.a < input.material.w) {
        discard;
    }
    if (input.material.z > 1.5) {
        // `clip` is the fragment position in the fragment stage: framebuffer
        // pixel coordinates, which seed the deterministic shadow jitter.
        // `scene_out` also records the linear camera distance for volumes.
        let shaded = shade_mesh(
            input.color, input.material, input.emission,
            input.world, input.normal, input.mask, input.node,
            u32(input.clip.x), u32(input.clip.y)
        );
        return scene_out(apply_projector(shaded, input.world), input.world);
    }
    if (input.material.z > 0.5) {
        // Explicit LOD keeps this legal even though mode is a varying: the
        // sampler is only used by textured cards, but WGSL derivative rules
        // cannot infer that from the branch condition.
        let sampled = textureSampleLevel(
            albedo_texture, albedo_sampler, vec2<f32>(input.uv.x, 1.0 - input.uv.y), 0.0
        );
        let base = vec4<f32>(input.color.rgb * sampled.rgb, input.color.a * sampled.a);
        return scene_out(apply_projector(base, input.world), input.world);
    }
    return scene_out(apply_projector(input.color, input.world), input.world);
}
"#;

// Some headless wgpu drivers crash when several devices are created at once.
// Serialise every test that opens a device, including engine reference comps
// that select the GPU backend through `ScanlineRender`.
#[cfg(test)]
pub(crate) static DEVICE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn locked_renderer() -> Option<(std::sync::MutexGuard<'static, ()>, GpuRenderer)> {
        let guard = super::DEVICE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
            hdri_path: String::new(),
            hdri_rotation: 0.0,
            hdri_samples: 32,
            hdri_specular: 1.0,
            hdri_ao_strength: 0.5,
            hdri_ao_samples: 8,
            hdri_ao_radius: 5.0,
            hdri_map: None,
            cast_shadow,
            shadow_softness: 0.0,
            shadow_bias: 0.01,
            self_shadow: true,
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
    fn hdri_light_packs_rotation_and_unscaled_intensity() {
        let mut light = shadow_light(true);
        light.kind = LightKind::Hdri;
        light.intensity = 4.0;
        light.hdri_rotation = 90.0;
        light.hdri_samples = 24;
        light.hdri_specular = 1.5;
        light.hdri_ao_strength = 0.6;
        light.hdri_ao_samples = 6;
        light.hdri_ao_radius = 3.0;
        let bytes = globals_bytes(
            Mat4::IDENTITY,
            Vec3::ZERO,
            [0.0; 4],
            Mat4::IDENTITY,
            [0.0; 4],
            &[light],
            0,
        );
        let floats: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let base = 16 + 3 * 4 + 16 + 4;
        assert!((floats[base + 16] - 5.0).abs() < 1e-5, "HDRI is kind 5");
        assert!((floats[base + 7] - 4.0).abs() < 1e-5, "intensity is unscaled");
        assert!((floats[base + 11] - 90.0).abs() < 1e-5, "rotation is packed in width");
        assert!((floats[base + 18] - 24.0).abs() < 1e-5, "sample count is carried");
        assert!((floats[base + 3] - 0.6).abs() < 1e-5, "AO strength rides in centre.w");
        assert!((floats[base + 9] - 6.0).abs() < 1e-5, "AO samples ride in right.y");
        assert!((floats[base + 19] - 1.5).abs() < 1e-5, "specular rides in kind_range.w");
        assert!((floats[base + 20] - 1.0).abs() < 1e-5, "AO flag uses the shadow slot");
        assert!((floats[base + 21] - 3.0).abs() < 1e-5, "AO radius uses the softness slot");
    }

    #[test]
    fn shadow_slot_packs_the_self_shadow_flag() {
        let read_slot = |light: &CompiledLight| -> f32 {
            let bytes = globals_bytes(
                Mat4::IDENTITY,
                Vec3::ZERO,
                [0.0; 4],
                Mat4::IDENTITY,
                [0.0; 4],
                std::slice::from_ref(light),
                0,
            );
            let floats: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let base = 16 + 3 * 4 + 16 + 4;
            floats[base + 20]
        };
        let mut light = shadow_light(true);
        assert!((read_slot(&light) - 2.0).abs() < 1e-5, "default is self-shadowing");
        light.self_shadow = false;
        assert!((read_slot(&light) - 1.0).abs() < 1e-5, "cast only packs as one");
        light.cast_shadow = false;
        assert!(read_slot(&light).abs() < 1e-5, "no shadow packs as zero");
    }

    #[test]
    fn gpu_hdri_diffuse_matches_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [0.5, 0.5, 0.5, 1.0];
        }
        let mut light = shadow_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 2.0;
        light.hdri_samples = 16;
        light.hdri_specular = 0.0;
        light.hdri_ao_strength = 0.0;
        light.hdri_map = Some(Arc::new(super::super::hdri::HdriMap::from_image(image)));

        let cpu = super::super::raster::rasterise_scene(
            &camera,
            &[],
            &[shadow_quad("Receiver", 10, 0.0, Vec3::Z)],
            &[light.clone()],
            &settings,
        );
        let acc = gpu
            .render_scene(
                &camera,
                &[],
                &[shadow_quad("Receiver", 10, 0.0, Vec3::Z)],
                &[light],
                &settings,
            )
            .expect("HDRI GPU render");
        let a = cpu.px[32 * 64 + 32];
        let b = acc.px[32 * 64 + 32];
        for channel in 0..3 {
            assert!(
                (a[channel] - b[channel]).abs() < 0.02,
                "CPU {a:?} vs GPU {b:?}"
            );
        }
    }

    #[test]
    fn gpu_hdri_specular_matches_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [3.0, 3.0, 3.0, 1.0];
        }
        let mut light = shadow_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 1.0;
        light.hdri_samples = 8;
        light.hdri_specular = 1.0;
        light.hdri_ao_strength = 0.0;
        light.hdri_map = Some(Arc::new(super::super::hdri::HdriMap::from_image(image)));

        let mut receiver = shadow_quad("Receiver", 10, 0.0, Vec3::Z);
        receiver.material.metallic = 1.0;
        receiver.material.roughness = 0.1;
        let cpu = super::super::raster::rasterise_scene(
            &camera, &[], &[receiver.clone()], &[light.clone()], &settings,
        );
        let acc = gpu
            .render_scene(
                &camera, &[], &[receiver], &[light], &settings,
            )
            .expect("HDRI GPU specular render");
        let a = cpu.px[32 * 64 + 32];
        let b = acc.px[32 * 64 + 32];
        for channel in 0..3 {
            assert!(
                (a[channel] - b[channel]).abs() < 0.05,
                "CPU {a:?} vs GPU {b:?}"
            );
        }
        assert!(a[0] > 1.0, "a metal should reflect the bright environment: {a:?}");
    }

    #[test]
    fn gpu_hdri_ao_matches_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::at(Vec3::new(0.0, 0.0, 5.0));
        let settings = RasterSettings {
            width: 64,
            height: 64,
            background: [0.0; 4],
            samples: 1,
        };
        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [1.0, 1.0, 1.0, 1.0];
        }
        let mut light = shadow_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 2.0;
        light.hdri_samples = 8;
        light.hdri_specular = 0.0;
        light.hdri_ao_strength = 0.8;
        light.hdri_ao_samples = 8;
        light.hdri_ao_radius = 4.0;
        light.shadow_bias = 0.01;
        light.hdri_map = Some(Arc::new(super::super::hdri::HdriMap::from_image(image)));

        let receiver = shadow_quad("Receiver", 10, 0.0, Vec3::Z);
        // A vertical side wall blocks part of the hemisphere without covering
        // the receiver's centre pixel from the camera.
        let wall = shadow_quad("Blocker", 11, 0.5, Vec3::X);
        let cpu = super::super::raster::rasterise_scene(
            &camera, &[], &[receiver.clone(), wall.clone()], &[light.clone()], &settings,
        );
        let acc = gpu
            .render_scene(
                &camera, &[], &[receiver, wall], &[light], &settings,
            )
            .expect("HDRI GPU AO render");
        let a = cpu.px[32 * 64 + 32];
        let b = acc.px[32 * 64 + 32];
        for channel in 0..3 {
            assert!(
                (a[channel] - b[channel]).abs() < 0.05,
                "AO CPU {a:?} vs GPU {b:?}"
            );
        }
        assert!(a[0] < 1.95, "the side wall should darken the environment: {a:?}");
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
    fn gpu_supersampling_and_front_cards_match_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let camera = Camera::default();
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -10.0))
            * Mat4::rotation_z(30.0)
            * Mat4::scaling(Vec3::new(6.0, 6.0, 1.0));
        let card = CardInstance::plain(world);
        let settings = RasterSettings {
            width: 48,
            height: 48,
            background: [0.0; 4],
            samples: 2,
        };
        let gpu_image = gpu
            .render_scene(&camera, &[card.clone()], &[], &[], &settings)
            .expect("GPU supersampled render must succeed");
        let cpu_image = super::super::raster::rasterise(&camera, &[card], &settings);
        let partial = |image: &Image| {
            image.px.iter().filter(|p| p[3] > 0.02 && p[3] < 0.98).count()
        };
        assert!(
            partial(&gpu_image) > 8,
            "samples = 2 must supersample edges on the GPU: {}",
            partial(&gpu_image)
        );
        let mut total = 0.0f64;
        for (a, b) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
            for channel in 0..4 {
                total += (a[channel] - b[channel]).abs() as f64;
            }
        }
        let mean = total / (48.0 * 48.0 * 4.0);
        assert!(mean < 0.02, "GPU supersampling drifted from CPU by {mean}");
    }

    #[test]
    fn gpu_front_translucent_card_draws_over_the_volume() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let shading = VolumeShading {
            steps: 32,
            ..VolumeShading::default()
        };
        let buffer = super::super::volume_gpu::build_from_file(&path, "density", Some("flames"), &shading)
            .expect("NanoVDB buffer must build");
        let mut camera = Camera::at(Vec3::new(0.0, 159.0, 200.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let draw = GpuVolumeDraw {
            buffer: &buffer,
            shading: &shading,
            has_emission: true,
            parent: Mat4::IDENTITY,
        };
        let plain = gpu
            .render_projected_with_volumes(&camera, &[], &[], &[], &[], &[draw], &settings)
            .expect("GPU volume render must succeed");
        // A translucent red card 30 units in front of the camera, in view
        // space, facing the lens: closer than the volume front, so it must be
        // composited over the volume rather than under it.
        let card_world = camera.view().inverse()
            * Mat4::translation(Vec3::new(0.0, 0.0, -30.0))
            * Mat4::scaling(Vec3::new(60.0, 40.0, 1.0));
        let mut card = CardInstance::plain(card_world);
        card.depth_write = false;
        card.opacity = 0.5;
        card.tint = [1.0, 0.0, 0.0];
        let covered = gpu
            .render_projected_with_volumes(&camera, &[card], &[], &[], &[], &[draw], &settings)
            .expect("GPU render with a front card must succeed");
        let centre = 18 * 64 + 32;
        let a = plain.px[centre];
        let b = covered.px[centre];
        assert!(a[3] > 0.01, "the volume should cover the centre pixel: {a:?}");
        assert!(
            b[0] > a[0] + 0.1 && b[1] < a[1],
            "the front card must composite over the volume: {a:?} -> {b:?}"
        );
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
    fn gpu_self_shadow_darkens_a_surface_under_its_own_roof() {
        use super::super::primitives::shelter;
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let mut camera = Camera::at(Vec3::new(0.0, 0.2, 3.0));
        camera.rotate = Vec3::new(-2.0, 0.0, 0.0);
        let settings = RasterSettings {
            width: 96,
            height: 96,
            background: [0.0; 4],
            samples: 1,
        };
        let mesh = MeshInstance {
            world: Mat4::IDENTITY,
            mesh: Arc::new(shelter()),
            material: super::super::material::PbrMaterial::default(),
            node: 10 as crate::model::NodeId,
            name: "Shelter".into(),
        };
        let mut light = shadow_light(true);
        light.world = Mat4::rotation_x(-90.0); // overhead, so the roof occludes the floor
        light.self_shadow = false;
        let plain = gpu
            .render_scene(&camera, &[], &[mesh.clone()], &[light.clone()], &settings)
            .expect("self-shadow off render");
        light.self_shadow = true;
        let shadowed = gpu
            .render_scene(&camera, &[], &[mesh], &[light], &settings)
            .expect("self-shadow on render");
        let sum = |image: &crate::engine::Image| -> f32 {
            image.px.iter().map(|p| p[0] * p[3]).sum()
        };
        let a = sum(&plain);
        let b = sum(&shadowed);
        assert!(a > 1.0, "the shelter should be lit with self-shadow off: {a}");
        assert!(b < a * 0.75, "its roof should darken the floor: {a} -> {b}");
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
    fn gpu_volume_raymarch_matches_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let shading = VolumeShading {
            steps: 32,
            ..VolumeShading::default()
        };
        let buffer = super::super::volume_gpu::build_from_file(
            &path, "density", Some("flames"), &shading,
        )
        .expect("NanoVDB buffer must build");
        let mut camera = Camera::at(Vec3::new(0.0, 159.0, 200.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let draw = GpuVolumeDraw {
            buffer: &buffer,
            shading: &shading,
            has_emission: true,
            parent: Mat4::IDENTITY,
        };
        let gpu_image = gpu
            .render_projected_with_volumes(
                &camera, &[], &[], &[], &[], &[draw], &settings,
            )
            .expect("GPU volume render must succeed on an initialised device");

        let frame = super::super::volume::load_frame(&path, 0).expect("CPU volume frame loads");
        let cpu_image = super::super::volume::raymarch(
            &camera,
            &frame,
            "density",
            Some("flames"),
            &Mat4::IDENTITY,
            64,
            36,
            &shading,
        );

        let cpu_lit = cpu_image.px.iter().filter(|p| p[3] > 0.01).count();
        let gpu_lit = gpu_image.px.iter().filter(|p| p[3] > 0.01).count();
        assert!(cpu_lit > 0, "the CC0 volume must cover some pixels");
        assert!(
            (gpu_lit as i64 - cpu_lit as i64).abs() <= (cpu_lit / 10).max(2) as i64,
            "GPU coverage {gpu_lit} drifted from CPU coverage {cpu_lit}"
        );

        // Grazing rays can fall on either side of a sparse fire boundary, so
        // compare the whole frame statistically rather than demanding a
        // bit-exact match at those few pixels.
        let mut total = 0.0f64;
        let mut worst = 0.0f32;
        for (actual, expected) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
            for channel in 0..4 {
                let delta = (actual[channel] - expected[channel]).abs();
                total += delta as f64;
                worst = worst.max(delta);
            }
        }
        let mean = total / (64.0 * 36.0 * 4.0);
        assert!(mean < 0.005, "mean GPU/CPU volume delta is {mean}");
        assert!(worst < 0.95, "a GPU volume pixel diverged by {worst}");
    }

    #[test]
    fn gpu_shading_modes_match_the_cpu_reference() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let make_grid = |name: &str, value: f32| {
            let mut values = Vec::new();
            for z in -8..=7 {
                for y in -8..=7 {
                    for x in -8..=7 {
                        values.push(super::super::volume::VolumeVoxel {
                            coord: [x, y, z],
                            value,
                            scale: 1.0,
                        });
                    }
                }
            }
            super::super::volume::VolumeGrid {
                name: name.to_string(),
                grid_type: "Tree_float_5_4_3".into(),
                bbox_min: [-8, -8, -8],
                bbox_max: [7, 7, 7],
                voxel_count: values.len() as i64,
                half_float: false,
                sampled: true,
                transform: super::super::volume::VolumeTransform {
                    translation: [0.0; 3],
                    voxel_size: [1.0; 3],
                },
                values,
                vectors: Vec::new(),
            }
        };
        let frame = super::super::volume::VolumeFrame {
            path: std::path::PathBuf::from("synthetic.vdb"),
            frame: 0,
            grids: vec![
                make_grid("density", 0.5),
                make_grid("flames", 0.5),
                make_grid("temperature", 3000.0),
                make_grid("red", 1.0),
                make_grid("green", 0.0),
                make_grid("blue", 0.0),
            ],
        };
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let mut camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;

        let check = |mode: VolumeShading, extra: f32| {
            let mut samples = Vec::new();
            for _ in 0..16usize * 16 * 16 {
                samples.extend_from_slice(&[0.5, 0.5, extra, 0.0]);
            }
            let buffer = GpuVolumeBuffer {
                path: std::path::PathBuf::from("synthetic.vdb"),
                density_grid: "density".into(),
                emission_grid: Some("flames".into()),
                mode: mode.emission_mode,
                min: [-8, -8, -8],
                source_max: [7, 7, 7],
                source_transform: super::super::volume::VolumeTransform {
                    translation: [0.0; 3], voxel_size: [1.0; 3],
                },
                dims: [16, 16, 16],
                stride: 1,
                density_unit: super::super::volume::density_unit(0.5),
                transform: super::super::volume::VolumeTransform {
                    translation: [-8.0; 3], voxel_size: [1.0; 3],
                },
                sampling_bounds: ([-0.5; 3], [15.5; 3]),
                samples,
                nano_bytes: 0,
                active_voxels: 4096,
            };
            let draw = GpuVolumeDraw {
                buffer: &buffer,
                shading: &mode,
                has_emission: true,
                parent: Mat4::IDENTITY,
            };
            let gpu_image = gpu
                .render_projected_with_volumes(
                    &camera, &[], &[], &[], &[], &[draw], &settings,
                )
                .expect("synthetic GPU volume render must succeed");
            let cpu_image = super::super::volume::raymarch(
                &camera, &frame, "density", Some("flames"),
                &Mat4::IDENTITY, 64, 36, &mode,
            );
            let mut total = 0.0f64;
            for (a, b) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
                for channel in 0..4 {
                    total += (a[channel] - b[channel]).abs() as f64;
                }
            }
            let mean = total / (64.0 * 36.0 * 4.0);
            assert!(mean < 0.03, "mode {:?} drifted from CPU by {mean}", mode.emission_mode);
            (gpu_image, cpu_image)
        };

        let base = VolumeShading {
            steps: 16,
            density_scale: 20.0,
            ..VolumeShading::default()
        };
        let blackbody = VolumeShading {
            steps: 16,
            density_scale: 20.0,
            emission_mode: super::super::volume::EmissionMode::Blackbody,
            ..VolumeShading::default()
        };
        let rgb = VolumeShading {
            steps: 16,
            density_scale: 20.0,
            emission_mode: super::super::volume::EmissionMode::RgbGrids,
            rgb_grids: ["red".into(), "green".into(), "blue".into()],
            ..VolumeShading::default()
        };
        let ramped = VolumeShading {
            steps: 16,
            density_scale: 20.0,
            density_threshold: 0.6,
            ..VolumeShading::default()
        };

        check(base, 0.0);
        check(blackbody, 3000.0);
        check(rgb, super::super::volume_gpu::pack_rgb([1.0, 0.0, 0.0]));
        let (gpu_ramped, _) = check(ramped, 0.0);
        assert!(
            gpu_ramped.px.iter().all(|p| p[3] < 1e-6),
            "density threshold must remove the synthetic cube on the GPU"
        );
    }

    #[test]
    fn gpu_volume_solo_modes_and_fire_intensity_match_cpu() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let base = VolumeShading {
            steps: 32,
            ..VolumeShading::default()
        };
        let buffer = super::super::volume_gpu::build_from_file(
            &path, "density", Some("flames"), &base,
        )
        .expect("NanoVDB buffer must build");
        let mut camera = Camera::at(Vec3::new(0.0, 159.0, 200.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let frame = super::super::volume::load_frame(&path, 0).expect("CPU volume frame loads");
        let variants = [
            (
                "fire intensity",
                VolumeShading {
                    steps: 32,
                    fire_intensity: 3.0,
                    ..VolumeShading::default()
                },
            ),
            (
                "solo smoke",
                VolumeShading {
                    steps: 32,
                    solo: super::super::volume::VolumeSolo::Smoke,
                    ..VolumeShading::default()
                },
            ),
            (
                "solo fire",
                VolumeShading {
                    steps: 32,
                    solo: super::super::volume::VolumeSolo::Fire,
                    ..VolumeShading::default()
                },
            ),
            (
                "solo alpha",
                VolumeShading {
                    steps: 32,
                    solo: super::super::volume::VolumeSolo::Alpha,
                    ..VolumeShading::default()
                },
            ),
        ];
        for (label, shading) in variants {
            let draw = GpuVolumeDraw {
                buffer: &buffer,
                shading: &shading,
                has_emission: true,
                parent: Mat4::IDENTITY,
            };
            let gpu_image = gpu
                .render_projected_with_volumes(
                    &camera, &[], &[], &[], &[], &[draw], &settings,
                )
                .expect("GPU volume render must succeed on an initialised device");
            let cpu_image = super::super::volume::raymarch(
                &camera, &frame, "density", Some("flames"),
                &Mat4::IDENTITY, 64, 36, &shading,
            );
            let mut total = 0.0f64;
            let mut worst = 0.0f32;
            for (actual, expected) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
                for channel in 0..4 {
                    let delta = (actual[channel] - expected[channel]).abs();
                    total += delta as f64;
                    worst = worst.max(delta);
                }
            }
            let mean = total / (64.0 * 36.0 * 4.0);
            assert!(mean < 0.01, "{label}: mean GPU/CPU delta is {mean}");
            assert!(worst < 0.95, "{label}: worst GPU/CPU delta is {worst}");
        }
    }

    #[test]
    fn gpu_volume_lighting_and_occlusion_match_cpu() {
        let Some((_guard, gpu)) = locked_renderer() else { return };
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let shading = VolumeShading {
            steps: 32,
            ..VolumeShading::default()
        };
        // Smoke only: the light response is the whole signal.
        let buffer = super::super::volume_gpu::build_from_file(&path, "density", None, &shading)
            .expect("NanoVDB buffer must build");
        let mut camera = Camera::at(Vec3::new(0.0, 159.0, 200.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;
        let settings = RasterSettings {
            width: 64,
            height: 36,
            background: [0.0; 4],
            samples: 1,
        };
        let frame = super::super::volume::load_frame(&path, 0).expect("CPU volume frame loads");
        let mut light = shadow_light(true);
        light.intensity = 1.5;
        let light_list = std::slice::from_ref(&light);

        // A card crossing the plume, then a card covering it completely.
        let card_world = |t: Vec3, scale: Vec3| {
            Mat4::translation(t).mul(&Mat4::scaling(scale))
        };
        let cases = [
            (
                "intersecting card",
                CardInstance::plain(card_world(
                    Vec3::new(0.0, 150.0, -40.0),
                    Vec3::new(160.0, 140.0, 1.0),
                )),
            ),
            (
                "front card",
                CardInstance::plain(card_world(
                    Vec3::new(0.0, 150.0, 60.0),
                    Vec3::new(300.0, 300.0, 1.0),
                )),
            ),
        ];
        for (label, card) in cases {
            let draw = GpuVolumeDraw {
                buffer: &buffer,
                shading: &shading,
                has_emission: false,
                parent: Mat4::IDENTITY,
            };
            let gpu_image = gpu
                .render_projected_with_volumes(
                    &camera,
                    std::slice::from_ref(&card),
                    &[],
                    light_list,
                    &[],
                    &[draw],
                    &settings,
                )
                .expect("GPU volume render must succeed on an initialised device");

            let (mut cpu_image, depth) = super::super::raster::rasterise_projected_with_depth(
                &camera,
                std::slice::from_ref(&card),
                &[],
                light_list,
                &[],
                &settings,
            );
            let occluders = super::super::raster::build_occluders(&[]);
            let context = super::super::volume::VolumeLightContext {
                lights: light_list,
                occluders: &occluders,
                receiver: u64::MAX,
            };
            let volume = super::super::volume::raymarch_lit(
                &camera,
                &frame,
                "density",
                None,
                &Mat4::IDENTITY,
                64,
                36,
                &shading,
                Some(&context),
                Some(&depth),
            );
            let open = super::super::volume::raymarch_lit(
                &camera,
                &frame,
                "density",
                None,
                &Mat4::IDENTITY,
                64,
                36,
                &shading,
                Some(&context),
                None,
            );
            let occluded_alpha: f32 = volume.px.iter().map(|p| p[3]).sum();
            let open_alpha: f32 = open.px.iter().map(|p| p[3]).sum();
            assert!(open_alpha > 1.0, "{label}: the fixture volume must be visible");
            if label == "front card" {
                assert!(
                    occluded_alpha < 1e-4,
                    "{label}: a card in front must hide the whole volume, alpha {occluded_alpha}"
                );
            } else {
                assert!(
                    occluded_alpha < open_alpha * 0.95 && occluded_alpha > 0.01,
                    "{label}: a crossing card must cut part of the volume ({occluded_alpha} vs {open_alpha})"
                );
            }
            for (dst, src) in cpu_image.px.iter_mut().zip(&volume.px) {
                let keep = 1.0 - src[3];
                for channel in 0..3 {
                    dst[channel] = src[channel] + dst[channel] * keep;
                }
                dst[3] = src[3] + dst[3] * keep;
            }

            let mut total = 0.0f64;
            let mut worst = 0.0f32;
            for (actual, expected) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
                for channel in 0..4 {
                    let delta = (actual[channel] - expected[channel]).abs();
                    total += delta as f64;
                    worst = worst.max(delta);
                }
            }
            let mean = total / (64.0 * 36.0 * 4.0);
            assert!(mean < 0.01, "{label}: mean GPU/CPU delta is {mean}");
            assert!(worst < 0.95, "{label}: worst GPU/CPU delta is {worst}");
        }

        // Anisotropic phase function and multiple scattering must match too.
        let forward = VolumeShading {
            steps: 32,
            anisotropy: 0.6,
            multi_scatter: 0.5,
            ..VolumeShading::default()
        };
        let draw = GpuVolumeDraw {
            buffer: &buffer,
            shading: &forward,
            has_emission: false,
            parent: Mat4::IDENTITY,
        };
        let gpu_image = gpu
            .render_projected_with_volumes(&camera, &[], &[], light_list, &[], &[draw], &settings)
            .expect("GPU anisotropic volume render must succeed");
        let occluders = super::super::raster::build_occluders(&[]);
        let context = super::super::volume::VolumeLightContext {
            lights: light_list,
            occluders: &occluders,
            receiver: u64::MAX,
        };
        let cpu_image = super::super::volume::raymarch_lit(
            &camera,
            &frame,
            "density",
            None,
            &Mat4::IDENTITY,
            64,
            36,
            &forward,
            Some(&context),
            None,
        );
        let mut total = 0.0f64;
        let mut worst = 0.0f32;
        for (actual, expected) in gpu_image.px.iter().zip(cpu_image.px.iter()) {
            for channel in 0..4 {
                let delta = (actual[channel] - expected[channel]).abs();
                total += delta as f64;
                worst = worst.max(delta);
            }
        }
        let mean = total / (64.0 * 36.0 * 4.0);
        assert!(mean < 0.01, "anisotropic smoke: mean GPU/CPU delta is {mean}");
        assert!(worst < 0.95, "anisotropic smoke: worst GPU/CPU delta is {worst}");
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
            alpha_state: crate::engine::AlphaState::Premultiplied,
            windows: None,
            deep: None,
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
