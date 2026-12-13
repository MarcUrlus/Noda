//! Camera-facing instanced billboards for the deterministic particle system.
//!
//! The quad is a six-index base mesh; every live particle is one instance and
//! is uploaded directly from the shared [`Particle`] record. No CPU-side vertex
//! expansion is needed. The vertex shader derives the camera basis from the
//! view matrix, so a billboard stays square on screen under any projection.
//!
//! Transparent sprites are blended back-to-front. [`sort_back_to_front`]
//! performs the CPU ordering; on the GPU the equivalent is a bitonic sort over
//! view-space depth keys followed by an indirect or pre-sorted instance draw.
//! Depth writes stay off because a sprite must not occlude another sprite.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use glam::{Mat4, Vec4};

use super::particle_system::Particle;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CameraUniform {
    view: [[f32; 4]; 4],
    proj: [[f32; 4]; 4],
}

/// WGSL billboard shader. The shared particle struct is prepended so the
/// instance fields stay byte-identical to the compute shader's output.
pub const RENDER_SHADER: &str = r"
struct Camera {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var sprite: texture_2d<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;

struct VertexIn {
    @location(0) corner: vec2<f32>,
    @location(1) position_age: vec4<f32>,
    @location(2) tint_colour: vec4<f32>,
    @location(3) shape: vec4<f32>,
    @location(4) identity: vec4<u32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint_colour: vec4<f32>,
};

@vertex
fn vs(input: VertexIn) -> VertexOut {
    // Rows 0 and 1 of a view matrix are the world-space camera right/up axes.
    let right = vec3<f32>(camera.view[0].x, camera.view[1].x, camera.view[2].x);
    let up = vec3<f32>(camera.view[0].y, camera.view[1].y, camera.view[2].y);
    let angle = input.shape.z;
    let c = cos(angle);
    let s = sin(angle);
    let local = vec2<f32>(
        input.corner.x * c - input.corner.y * s,
        input.corner.x * s + input.corner.y * c,
    ) * input.shape.x;
    let world = input.position_age.xyz + right * local.x + up * local.y;
    var out: VertexOut;
    out.clip = camera.proj * camera.view * vec4<f32>(world, 1.0);
    out.uv = input.corner * 0.5 + vec2<f32>(0.5);
    out.tint_colour = input.tint_colour;
    return out;
}

@fragment
fn fs(input: VertexOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(sprite, sprite_sampler, input.uv);
    let radius = length(input.uv - vec2<f32>(0.5)) * 2.0;
    let falloff = 1.0 - smoothstep(0.35, 1.0, radius);
    let rgba = input.tint_colour * sampled * falloff;
    return vec4<f32>(rgba.rgb, rgba.a);
}
";

const QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
const INDICES: [u16; 6] = [0, 1, 2, 2, 1, 3];

fn concat_shader() -> String {
    let mut out = String::with_capacity(super::particle_system::WGSL_COMMON.len() + RENDER_SHADER.len());
    out.push_str(super::particle_system::WGSL_COMMON);
    out.push('\n');
    out.push_str(RENDER_SHADER);
    out
}

fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Particle>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 32, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 48, shader_location: 3 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x4, offset: 64, shader_location: 4 },
        ],
    }
}

/// Sort particles far-to-near for correct source-over alpha blending.
/// GPU alternative: a bitonic compute sort over view-space depth keys, then an
/// indirect draw whose instance count comes from the simulation's live counter.
pub fn sort_back_to_front(particles: &mut [Particle], view: Mat4) {
    let depth = |p: &Particle| -> f32 {
        let world = p.position();
        (view * Vec4::new(world.x, world.y, world.z, 1.0)).z
    };
    particles.sort_unstable_by(|a, b| depth(a).total_cmp(&depth(b)));
}

/// Owns the billboard pipeline and its reusable resources.
pub struct ParticleBillboards {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    no_depth_pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    quad_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    _sprite: wgpu::Texture,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
}

impl ParticleBillboards {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda particle billboard"),
            source: wgpu::ShaderSource::Wgsl(concat_shader().into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda particle billboard bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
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
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda particle billboard layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        // A 1x1 white sprite is the neutral fallback when an emitter has no IMG.
        let sprite = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Noda particle default sprite"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            sprite.as_image_copy(),
            &[255u8, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let sprite_view = sprite.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Noda particle sprite sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noda particle camera"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noda particle billboard frame"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: camera_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sprite_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });

        let quad_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Noda particle quad"),
            contents: bytemuck::cast_slice(&QUAD),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Noda particle quad indices"),
            contents: bytemuck::cast_slice(&INDICES),
            usage: wgpu::BufferUsages::INDEX,
        });
        let instance_capacity = 4096usize;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noda particle instances"),
            size: (instance_capacity * std::mem::size_of::<Particle>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let vertex_buffers: [Option<wgpu::VertexBufferLayout<'_>>; 2] = [
            Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                }],
            }),
            Some(instance_layout()),
        ];
        let build = |depth: Option<wgpu::DepthStencilState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Noda particle billboard pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &vertex_buffers,
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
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
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: depth,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let depth_state = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let pipeline = build(Some(depth_state));
        let no_depth_pipeline = build(None);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            bind_group,
            pipeline,
            no_depth_pipeline,
            camera_buffer,
            quad_buffer,
            index_buffer,
            _sprite: sprite,
            instance_buffer,
            instance_capacity,
        }
    }

    /// Draw `particles` into `target`. Callers should pass a sorted slice for
    /// correct alpha blending; depth writes are always disabled.
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: Option<&wgpu::TextureView>,
        view: Mat4,
        projection: Mat4,
        particles: &[Particle],
    ) {
        if particles.is_empty() {
            return;
        }
        let uniform = CameraUniform {
            view: view.to_cols_array_2d(),
            proj: projection.to_cols_array_2d(),
        };
        self.queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        if particles.len() > self.instance_capacity {
            self.instance_capacity = particles.len().next_power_of_two();
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Noda particle instances"),
                size: (self.instance_capacity * std::mem::size_of::<Particle>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(particles));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Noda particle billboards"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
                view,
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
        let pipeline = if depth.is_some() { &self.pipeline } else { &self.no_depth_pipeline };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.quad_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..INDICES.len() as u32, 0, 0..particles.len() as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scene::particle_system::SHAPE_POINT;
    use glam::Vec3;

    #[test]
    fn depth_sort_orders_far_to_near() {
        let mut pool = vec![
            Particle { position_age: [0.0, 0.0, -1.0, 0.0], ..Particle::zeroed() },
            Particle { position_age: [0.0, 0.0, -10.0, 0.0], ..Particle::zeroed() },
            Particle { position_age: [0.0, 0.0, -5.0, 0.0], ..Particle::zeroed() },
        ];
        sort_back_to_front(&mut pool, Mat4::IDENTITY);
        let depths: Vec<f32> = pool.iter().map(|p| p.position().z).collect();
        assert_eq!(depths, vec![-10.0, -5.0, -1.0]);
    }

    #[test]
    fn billboard_shader_renders_an_instance() {
        let Some((_guard, device, queue)) = super::super::particle_gpu::tests::test_device()
        else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut billboards = ParticleBillboards::new(&device, &queue, format);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("particle render test target"),
            size: wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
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
        }
        let camera = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0);
        let particle = Particle {
            position_age: [0.0, 0.0, 0.0, 0.0],
            velocity_life: [0.0, 0.0, 0.0, 1.0],
            tint: [1.0, 0.0, 0.0, 1.0],
            shape: [1.0, 1.0, 0.0, 0.0],
            meta: [0, 0, 1, SHAPE_POINT],
        };
        billboards.render(&mut encoder, &view, None, camera, projection, &[particle]);
        queue.submit(Some(encoder.finish()));

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle render readback"),
            size: 64 * 64 * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut copy = device.create_command_encoder(&Default::default());
        copy.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(64 * 4),
                    rows_per_image: Some(64),
                },
            },
            wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 },
        );
        queue.submit(Some(copy.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        readback.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = sender.send(r);
        });
        let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        assert!(receiver.recv().ok().and_then(|r| r.ok()).is_some());
        let Ok(pixels) = readback.slice(..).get_mapped_range() else { return };
        let centre = 32 * 64 * 4 + 32 * 4;
        assert!(pixels[centre] > 0, "billboard centre must be red");
        assert_eq!(pixels[centre + 3], 255, "billboard centre must be opaque");
        drop(pixels);
        readback.unmap();
    }
}
