//! Minimal WGSL debug pass: ray generation, two-level BVH traversal, and
//! Normal / Depth AOV output. This is Stage 2 only; there is no BSDF shading.

use bytemuck::Pod;

use super::error::RenderRtError;
use super::layout::{RtCameraGpu, RtRenderParamsGpu};
use super::scene::RtGpuData;

const SHADER: &str = r"
struct RtCamera {
    origin: vec4<f32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    lens: vec4<f32>,
    viewport: vec4<u32>,
    hashes: vec4<u32>,
};

struct RtParams {
    viewport: vec4<u32>,
    tile: vec4<u32>,
    samples: vec4<u32>,
    scene_hash: vec4<u32>,
    camera_hash: vec4<u32>,
    environment: vec4<u32>,
};

struct RtVertex {
    position: vec4<f32>,
    normal: vec4<f32>,
    uv: vec4<f32>,
};

struct RtTriangle {
    indices: vec4<u32>,
};

struct RtBvhNode {
    bmin: vec4<f32>,
    bmax: vec4<f32>,
    node_meta: vec4<u32>,
};

struct RtInstance {
    world_to_local: mat4x4<f32>,
    local_to_world: mat4x4<f32>,
    ids: vec4<u32>,
};

struct HitData {
    data: vec4<f32>,
    normal: vec4<f32>,
    ids: vec4<u32>,
};

@group(0) @binding(0) var<uniform> camera: RtCamera;
@group(0) @binding(1) var<uniform> params: RtParams;
@group(0) @binding(2) var<storage, read> vertices: array<RtVertex>;
@group(0) @binding(3) var<storage, read> triangles: array<RtTriangle>;
@group(0) @binding(4) var<storage, read> blas_nodes: array<RtBvhNode>;
@group(0) @binding(5) var<storage, read> blas_order: array<u32>;
@group(0) @binding(6) var<storage, read> instances: array<RtInstance>;
@group(0) @binding(7) var<storage, read> tlas_nodes: array<RtBvhNode>;
@group(0) @binding(8) var<storage, read> tlas_order: array<u32>;
@group(0) @binding(9) var normal_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(10) var depth_out: texture_storage_2d<r32float, write>;

fn nonzero(v: f32) -> f32 {
    let eps = 1.0e-7;
    if (abs(v) < eps) {
        return select(-eps, eps, v >= 0.0);
    }
    return v;
}

fn safe_inverse(d: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(1.0 / nonzero(d.x), 1.0 / nonzero(d.y), 1.0 / nonzero(d.z));
}

fn hit_aabb(node: RtBvhNode, o: vec3<f32>, inv_d: vec3<f32>, t_max: f32) -> bool {
    let t0 = (node.bmin.xyz - o) * inv_d;
    let t1 = (node.bmax.xyz - o) * inv_d;
    let near = min(t0, t1);
    let far = max(t0, t1);
    let t_near = max(max(near.x, near.y), near.z);
    let t_far = min(min(far.x, far.y), far.z);
    return t_far >= max(t_near, 0.0) && t_near <= t_max;
}

fn triangle_hit(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, o: vec3<f32>, d: vec3<f32>, t_max: f32) -> f32 {
    let edge1 = b - a;
    let edge2 = c - a;
    let pvec = cross(d, edge2);
    let det = dot(edge1, pvec);
    if (abs(det) < 1.0e-10) { return -1.0; }
    let inv_det = 1.0 / det;
    let tvec = o - a;
    let u = dot(tvec, pvec) * inv_det;
    if (u < 0.0 || u > 1.0) { return -1.0; }
    let qvec = cross(tvec, edge1);
    let v = dot(d, qvec) * inv_det;
    if (v < 0.0 || u + v > 1.0) { return -1.0; }
    let t = dot(edge2, qvec) * inv_det;
    if (t > 1.0e-5 && t < t_max) { return t; }
    return -1.0;
}

fn traverse_blas(
    root: u32,
    o: vec3<f32>,
    d: vec3<f32>,
    inv_d: vec3<f32>,
    inst: RtInstance,
    best: ptr<function, HitData>,
) {
    var stack: array<u32, 64>;
    var stack_len = 0u;
    stack[stack_len] = root;
    stack_len = stack_len + 1u;

    loop {
        if (stack_len == 0u) { break; }
        stack_len = stack_len - 1u;
        let node = blas_nodes[stack[stack_len]];
        if (!hit_aabb(node, o, inv_d, (*best).data.x)) { continue; }

        let count = node.node_meta.y;
        if (count > 0u) {
            let first = node.node_meta.x;
            for (var k = 0u; k < count; k = k + 1u) {
                let tri = triangles[blas_order[first + k]];
                let a = vertices[tri.indices.x].position.xyz;
                let b = vertices[tri.indices.y].position.xyz;
                let c = vertices[tri.indices.z].position.xyz;
                let t = triangle_hit(a, b, c, o, d, (*best).data.x);
                if (t > 0.0) {
                    let edge1 = b - a;
                    let edge2 = c - a;
                    var local_n = normalize(cross(edge1, edge2));
                    let det = dot(edge1, cross(d, edge2));
                    if (det < 0.0) { local_n = -local_n; }
                    let m3 = mat3x3<f32>(
                        inst.world_to_local[0].xyz,
                        inst.world_to_local[1].xyz,
                        inst.world_to_local[2].xyz,
                    );
                    let world_n = normalize(transpose(m3) * local_n);
                    (*best).data.x = t;
                    (*best).data.y = 1.0;
                    (*best).normal = vec4<f32>(world_n, 1.0);
                    (*best).ids = vec4<u32>(inst.ids.x, tri.indices.w, inst.ids.y, 0u);
                }
            }
        } else {
            if (stack_len + 2u < 64u) {
                stack[stack_len] = node.node_meta.x;
                stack_len = stack_len + 1u;
                stack[stack_len] = node.node_meta.w;
                stack_len = stack_len + 1u;
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let width = params.viewport.x;
    let height = params.viewport.y;
    if (gid.x >= width || gid.y >= height) { return; }

    let pixel = vec2<f32>(f32(gid.x) + 0.5, f32(gid.y) + 0.5);
    let ndc = vec2<f32>(
        pixel.x / f32(width) * 2.0 - 1.0,
        1.0 - pixel.y / f32(height) * 2.0,
    );
    let direction = normalize(
        camera.forward.xyz
        + camera.right.xyz * ndc.x * camera.lens.x
        + camera.up.xyz * ndc.y * camera.lens.y
    );
    let origin = camera.origin.xyz;

    var best: HitData;
    best.data = vec4<f32>(max(camera.lens.w, 1.0), 0.0, 0.0, 0.0);
    best.normal = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    best.ids = vec4<u32>(0u);

    var stack: array<u32, 64>;
    var stack_len = 0u;
    stack[stack_len] = 0u;
    stack_len = stack_len + 1u;

    loop {
        if (stack_len == 0u) { break; }
        stack_len = stack_len - 1u;
        let node = tlas_nodes[stack[stack_len]];
        if (!hit_aabb(node, origin, safe_inverse(direction), best.data.x)) { continue; }

        let count = node.node_meta.y;
        if (count > 0u) {
            let first = node.node_meta.x;
            for (var k = 0u; k < count; k = k + 1u) {
                let inst = instances[tlas_order[first + k]];
                let local_origin = (inst.world_to_local * vec4<f32>(origin, 1.0)).xyz;
                let local_direction = (inst.world_to_local * vec4<f32>(direction, 0.0)).xyz;
                traverse_blas(
                    inst.ids.x,
                    local_origin,
                    local_direction,
                    safe_inverse(local_direction),
                    inst,
                    &best,
                );
            }
        } else {
            if (stack_len + 2u < 64u) {
                stack[stack_len] = node.node_meta.x;
                stack_len = stack_len + 1u;
                stack[stack_len] = node.node_meta.w;
                stack_len = stack_len + 1u;
            }
        }
    }

    textureStore(normal_out, vec2<i32>(gid.xy), best.normal);
    textureStore(depth_out, vec2<i32>(gid.xy), vec4<f32>(best.data.x, 0.0, 0.0, 0.0));
}
";

/// GPU buffers for the prepared CPU scene.
pub struct RtGpuScene {
    pub vertices: wgpu::Buffer,
    pub triangles: wgpu::Buffer,
    pub blas_nodes: wgpu::Buffer,
    pub blas_order: wgpu::Buffer,
    pub instances: wgpu::Buffer,
    pub tlas_nodes: wgpu::Buffer,
    pub tlas_order: wgpu::Buffer,
}

impl RtGpuScene {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, data: &RtGpuData) -> Self {
        let mut vertices = data.vertices.clone();
        let mut triangles = data.triangles.clone();
        let mut instances = data.instances.clone();
        let mut blas_nodes = data.blas_nodes.clone();
        let mut tlas_nodes = data.tlas_nodes.clone();
        if vertices.is_empty() {
            vertices.push(bytemuck::Zeroable::zeroed());
        }
        if triangles.is_empty() {
            triangles.push(bytemuck::Zeroable::zeroed());
        }
        if instances.is_empty() {
            instances.push(bytemuck::Zeroable::zeroed());
        }
        if blas_nodes.is_empty() {
            blas_nodes.push(bytemuck::Zeroable::zeroed());
        }
        if tlas_nodes.is_empty() {
            tlas_nodes.push(bytemuck::Zeroable::zeroed());
        }
        let mut blas_order = data.blas_order.clone();
        let mut tlas_order = data.tlas_order.clone();
        if blas_order.is_empty() {
            blas_order.push(0);
        }
        if tlas_order.is_empty() {
            tlas_order.push(0);
        }

        Self {
            vertices: upload(device, queue, &vertices, "Noda RT vertices"),
            triangles: upload(device, queue, &triangles, "Noda RT triangles"),
            blas_nodes: upload(device, queue, &blas_nodes, "Noda RT BLAS nodes"),
            blas_order: upload(device, queue, &blas_order, "Noda RT BLAS order"),
            instances: upload(device, queue, &instances, "Noda RT instances"),
            tlas_nodes: upload(device, queue, &tlas_nodes, "Noda RT TLAS nodes"),
            tlas_order: upload(device, queue, &tlas_order, "Noda RT TLAS order"),
        }
    }
}

/// Output of the Stage 2 debug pass.
pub struct RtDebugOutputs {
    pub width: u32,
    pub height: u32,
    /// Linear world normals in RGB, alpha = 1 on hit and 0 on miss.
    pub normal: Vec<[f32; 4]>,
    /// Linear hit distance; misses keep the camera far distance.
    pub depth: Vec<f32>,
}

impl RtDebugOutputs {
    pub fn normal_image(&self) -> crate::engine::Image {
        let mut image = crate::engine::Image::new(self.width as usize, self.height as usize);
        image.px = self.normal.clone();
        image
    }

    pub fn depth_image(&self) -> crate::engine::Image {
        let mut image = crate::engine::Image::new(self.width as usize, self.height as usize);
        for (pixel, depth) in image.px.iter_mut().zip(&self.depth) {
            *pixel = [*depth, *depth, *depth, 1.0];
        }
        image
    }
}

/// Minimal compute pipeline used to validate the BVH and ray layout.
pub struct RtDebugPass {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl RtDebugPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, RenderRtError> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda RT debug WGSL"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda RT debug bindings"),
            entries: &[
                uniform(0),
                uniform(1),
                storage(2),
                storage(3),
                storage(4),
                storage(5),
                storage(6),
                storage(7),
                storage(8),
                storage_texture(9, wgpu::TextureFormat::Rgba32Float),
                storage_texture(10, wgpu::TextureFormat::R32Float),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda RT debug pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Noda RT debug pass"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            layout,
        })
    }

    pub fn render(
        &self,
        scene: &RtGpuScene,
        camera: &RtCameraGpu,
        width: u32,
        height: u32,
        params: &RtRenderParamsGpu,
    ) -> Result<RtDebugOutputs, RenderRtError> {
        if width == 0 || height == 0 {
            return Err(RenderRtError::InvalidResolution(width, height));
        }

        let camera_buffer = upload(
            &self.device,
            &self.queue,
            std::slice::from_ref(camera),
            "Noda RT debug camera",
        );
        let params_buffer = upload(
            &self.device,
            &self.queue,
            std::slice::from_ref(params),
            "Noda RT debug params",
        );
        let normal_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Noda RT normal debug"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let depth_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Noda RT depth debug"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let normal_view = normal_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noda RT debug frame"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: scene.vertices.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: scene.triangles.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: scene.blas_nodes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: scene.blas_order.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: scene.instances.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: scene.tlas_nodes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: scene.tlas_order.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
            ],
        });

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        self.queue.submit(Some(encoder.finish()));

        let normal_bytes = read_texture(
            &self.device,
            &self.queue,
            &normal_texture,
            width,
            height,
            width * 16,
        )?;
        let depth_bytes = read_texture(
            &self.device,
            &self.queue,
            &depth_texture,
            width,
            height,
            width * 4,
        )?;

        let mut normal = Vec::with_capacity((width * height) as usize);
        for row in 0..height as usize {
            let start = row * aligned_row(width * 16) as usize;
            for column in 0..width as usize {
                let offset = start + column * 16;
                normal.push(bytemuck::pod_read_unaligned::<[f32; 4]>(
                    &normal_bytes[offset..offset + 16],
                ));
            }
        }
        let mut depth = Vec::with_capacity((width * height) as usize);
        for row in 0..height as usize {
            let start = row * aligned_row(width * 4) as usize;
            for column in 0..width as usize {
                let offset = start + column * 4;
                depth.push(bytemuck::pod_read_unaligned::<f32>(
                    &depth_bytes[offset..offset + 4],
                ));
            }
        }

        Ok(RtDebugOutputs {
            width,
            height,
            normal,
            depth,
        })
    }
}

fn uniform(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn storage(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn storage_texture(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn aligned_row(bytes: u32) -> u32 {
    bytes.div_ceil(256) * 256
}

fn upload<T: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: &[T],
    label: &str,
) -> wgpu::Buffer {
    let bytes = bytemuck::cast_slice(data);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (bytes.len() as u64).max(4),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::UNIFORM
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    if !bytes.is_empty() {
        queue.write_buffer(&buffer, 0, bytes);
    }
    buffer
}

fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    unaligned_row: u32,
) -> Result<Vec<u8>, RenderRtError> {
    let bytes_per_row = aligned_row(unaligned_row);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Noda RT debug readback"),
        size: (bytes_per_row * height) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let (sender, receiver) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = sender.send(result);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    let mapped = receiver
        .recv()
        .ok()
        .and_then(|result| result.ok())
        .is_some();
    if !mapped {
        return Err(RenderRtError::Readback(
            "debug AOV staging buffer never became readable".to_string(),
        ));
    }
    let view = staging
        .slice(..)
        .get_mapped_range()
        .map_err(|error| RenderRtError::Readback(error.to_string()))?;
    let bytes = view.to_vec();
    drop(view);
    staging.unmap();
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::renderer_rt::bvh::BvhOptions;
    use crate::engine::renderer_rt::scene::{quad_test_scene, RtSceneCpu};
    use crate::engine::scene::Camera;

    fn device() -> Option<(
        std::sync::MutexGuard<'static, ()>,
        wgpu::Device,
        wgpu::Queue,
    )> {
        let guard = crate::engine::scene::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Noda RT debug test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::default(),
        }))
        .ok()?;
        Some((guard, device, queue))
    }

    #[test]
    fn debug_pass_renders_normal_and_depth() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let scene: RtSceneCpu = quad_test_scene();
        let prepared = scene.prepare(BvhOptions::default());
        let gpu_scene = RtGpuScene::new(&device, &queue, &prepared.gpu);
        let pass = RtDebugPass::new(&device, &queue).expect("debug pipeline must build");
        let camera = RtCameraGpu::from_camera(&Camera::default(), 32, 32, 0);
        let params = RtRenderParamsGpu::debug(32, 32);
        let output = pass
            .render(&gpu_scene, &camera, 32, 32, &params)
            .expect("debug pass must render");

        let centre = 16 * 32 + 16;
        assert!((output.depth[centre] - 3.0).abs() < 0.05);
        assert!((output.normal[centre][2] - 1.0).abs() < 0.05);
        assert!(output.normal[centre][3] > 0.5);

        let corner = 0 * 32 + 0;
        assert!(output.normal[corner][3] < 0.5);
        assert!(output.depth[corner] > 10.0);
    }
}
