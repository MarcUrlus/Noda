//! Stage 4 AOV outputs: GPU texture resolve and non-blocking CPU readback.
//!
//! The path tracer accumulates one `RtAccumPixelGpu` per pixel. This module
//! resolves that accumulator into six `Rgba32Float` storage textures so the
//! textures can be sampled by downstream compositing nodes, then copies them
//! to mapped staging buffers for EXR export without blocking the calling
//! thread. The resolve is split into two three-output passes so it never needs
//! more than four writable storage textures per shader stage and does not rely
//! on 2D-array storage textures, which some software Vulkan drivers mishandle.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::error::RenderRtError;
use super::layout::{RtAccumPixelGpu, RtResolveParamsGpu};

const RESOLVE_SHADER: &str = r"
struct RtResolveParams {
    viewport: vec4<u32>,
    flags: vec4<u32>,
    values: vec4<f32>,
};

struct RtAccumPixel {
    beauty: vec4<f32>,
    albedo: vec4<f32>,
    normal_depth: vec4<f32>,
    position_id: vec4<f32>,
};

@group(0) @binding(0) var<uniform> resolve: RtResolveParams;
@group(0) @binding(1) var<storage, read> accum: array<RtAccumPixel>;
@group(0) @binding(2) var out0: texture_storage_2d<rgba32float, write>;
@group(0) @binding(3) var out1: texture_storage_2d<rgba32float, write>;
@group(0) @binding(4) var out2: texture_storage_2d<rgba32float, write>;

@compute @workgroup_size(8, 8)
fn resolve_surface(@builtin(global_invocation_id) gid: vec3<u32>) {
    let width = resolve.viewport.x;
    let height = resolve.viewport.y;
    if (gid.x >= width || gid.y >= height) { return; }

    let pixel_index = gid.y * width + gid.x;
    let pixel = accum[pixel_index];
    let spp = max(pixel.beauty.w, 1.0);
    let hits = max(pixel.albedo.w, 1.0);
    let coverage = clamp(pixel.albedo.w / spp, 0.0, 1.0);
    let xy = vec2<i32>(gid.xy);

    textureStore(out0, xy, vec4<f32>(pixel.beauty.rgb / spp, 1.0));
    textureStore(out1, xy, vec4<f32>(pixel.albedo.rgb / hits, coverage));
    textureStore(out2, xy, vec4<f32>(pixel.normal_depth.rgb / hits, coverage));
}

@compute @workgroup_size(8, 8)
fn resolve_aux(@builtin(global_invocation_id) gid: vec3<u32>) {
    let width = resolve.viewport.x;
    let height = resolve.viewport.y;
    if (gid.x >= width || gid.y >= height) { return; }

    let pixel_index = gid.y * width + gid.x;
    let pixel = accum[pixel_index];
    let spp = max(pixel.beauty.w, 1.0);
    let hits = max(pixel.albedo.w, 1.0);
    let coverage = clamp(pixel.albedo.w / spp, 0.0, 1.0);
    let xy = vec2<i32>(gid.xy);

    var depth = max(resolve.values.x, 1.0);
    if (pixel.albedo.w > 0.0) {
        depth = pixel.normal_depth.w / hits;
    }
    textureStore(out0, xy, vec4<f32>(depth, depth, depth, 1.0));
    textureStore(out1, xy, vec4<f32>(pixel.position_id.rgb / hits, coverage));

    let object_id = max(0.0, round(pixel.position_id.w / hits));
    textureStore(out2, xy, vec4<f32>(object_id, object_id, object_id, 1.0));
}
";

/// AOV channels exposed by the path tracer.
///
/// All six outputs are `Rgba32Float` so they can share one resolve shader and
/// one readback path. Greyscale AOVs are replicated into RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AovKind {
    Beauty,
    Albedo,
    Normal,
    Depth,
    Position,
    ObjectId,
}

impl AovKind {
    pub const ALL: [AovKind; 6] = [
        AovKind::Beauty,
        AovKind::Albedo,
        AovKind::Normal,
        AovKind::Depth,
        AovKind::Position,
        AovKind::ObjectId,
    ];

    pub fn index(self) -> usize {
        match self {
            AovKind::Beauty => 0,
            AovKind::Albedo => 1,
            AovKind::Normal => 2,
            AovKind::Depth => 3,
            AovKind::Position => 4,
            AovKind::ObjectId => 5,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::Beauty)
    }

    pub fn label(self) -> &'static str {
        match self {
            AovKind::Beauty => "beauty",
            AovKind::Albedo => "albedo",
            AovKind::Normal => "normal",
            AovKind::Depth => "depth",
            AovKind::Position => "position",
            AovKind::ObjectId => "object_id",
        }
    }

    /// Layer prefix used when exporting these images to multi-layer EXR.
    pub fn exr_layer(self) -> &'static str {
        match self {
            AovKind::Beauty => "Beauty",
            AovKind::Albedo => "Albedo",
            AovKind::Normal => "Normal",
            AovKind::Depth => "Depth",
            AovKind::Position => "Position",
            AovKind::ObjectId => "ObjectID",
        }
    }
}

/// Linear float CPU images resolved from the path tracer.
#[derive(Clone, Debug)]
pub struct PathOutputs {
    pub beauty: crate::engine::Image,
    pub albedo: crate::engine::Image,
    pub normal: crate::engine::Image,
    pub depth: crate::engine::Image,
    pub position: crate::engine::Image,
    pub object_id: crate::engine::Image,
}

impl PathOutputs {
    pub fn image(&self, aov: AovKind) -> &crate::engine::Image {
        match aov {
            AovKind::Beauty => &self.beauty,
            AovKind::Albedo => &self.albedo,
            AovKind::Normal => &self.normal,
            AovKind::Depth => &self.depth,
            AovKind::Position => &self.position,
            AovKind::ObjectId => &self.object_id,
        }
    }
}

/// One layer of the shared AOV texture array, exposed as a 2D view.
pub struct AovTexture {
    kind: AovKind,
    layer: u32,
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl AovTexture {
    pub fn kind(&self) -> AovKind {
        self.kind
    }

    pub fn layer(&self) -> u32 {
        self.layer
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.texture.format()
    }

    /// The `Rgba32Float` texture holding this AOV.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// A 2D view of this AOV, suitable for compositing inputs.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    fn copy_source(&self) -> wgpu::TexelCopyTextureInfo<'_> {
        wgpu::TexelCopyTextureInfo {
            texture: &self.texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        }
    }
}

/// Six `Rgba32Float` AOV textures.
///
/// Each AOV owns a plain 2D texture instead of a layer of one array texture.
/// The resolve pass writes them in two three-output dispatches, which stays
/// inside the common four-writable-storage-texture limit without depending on
/// 2D-array storage textures that software Vulkan drivers can drop.
pub struct AovTextureSet {
    width: u32,
    height: u32,
    textures: [AovTexture; 6],
}

impl AovTextureSet {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, RenderRtError> {
        if width == 0 || height == 0 {
            return Err(RenderRtError::InvalidResolution(width, height));
        }
        let textures = std::array::from_fn(|index| {
            let kind = AovKind::ALL[index];
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("Noda RT AOV {}", kind.exr_layer())),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(&format!("Noda RT AOV {} view", kind.exr_layer())),
                dimension: Some(wgpu::TextureViewDimension::D2),
                ..Default::default()
            });
            AovTexture {
                kind,
                layer: index as u32,
                width,
                height,
                texture,
                view,
            }
        });
        Ok(Self {
            width,
            height,
            textures,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn get(&self, kind: AovKind) -> &AovTexture {
        &self.textures[kind.index()]
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &AovTexture> {
        self.textures.iter()
    }
}

/// WGSL compute pass that averages the accumulator into `AovTextureSet`.
pub struct AovResolvePass {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_pipeline: wgpu::ComputePipeline,
    aux_pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params_buffer: wgpu::Buffer,
}

impl AovResolvePass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, RenderRtError> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda RT AOV resolve WGSL"),
            source: wgpu::ShaderSource::Wgsl(RESOLVE_SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda RT AOV resolve bindings"),
            entries: &[
                uniform(0),
                storage_read(1),
                storage_texture_2d(2),
                storage_texture_2d(3),
                storage_texture_2d(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda RT AOV resolve pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, label: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let surface_pipeline = pipeline("resolve_surface", "Noda RT AOV resolve surface");
        let aux_pipeline = pipeline("resolve_aux", "Noda RT AOV resolve aux");
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noda RT AOV resolve params"),
            size: std::mem::size_of::<RtResolveParamsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            surface_pipeline,
            aux_pipeline,
            layout,
            params_buffer,
        })
    }

    pub fn resolve(
        &self,
        accum: &wgpu::Buffer,
        outputs: &AovTextureSet,
        far_plane: f32,
    ) -> Result<(), RenderRtError> {
        if outputs.width() == 0 || outputs.height() == 0 {
            return Err(RenderRtError::InvalidResolution(
                outputs.width(),
                outputs.height(),
            ));
        }
        let params = RtResolveParamsGpu {
            viewport: [outputs.width(), outputs.height(), 0, 0],
            flags: [0; 4],
            values: [far_plane.max(1.0), 0.0, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));

        let bind_group = |a: AovKind, b: AovKind, c: AovKind, label: &str| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.params_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: accum.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(outputs.get(a).view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(outputs.get(b).view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(outputs.get(c).view()),
                    },
                ],
            })
        };
        let surface_group = bind_group(
            AovKind::Beauty,
            AovKind::Albedo,
            AovKind::Normal,
            "Noda RT AOV resolve surface group",
        );
        let aux_group = bind_group(
            AovKind::Depth,
            AovKind::Position,
            AovKind::ObjectId,
            "Noda RT AOV resolve aux group",
        );

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.surface_pipeline);
            pass.set_bind_group(0, &surface_group, &[]);
            pass.dispatch_workgroups(outputs.width().div_ceil(8), outputs.height().div_ceil(8), 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.aux_pipeline);
            pass.set_bind_group(0, &aux_group, &[]);
            pass.dispatch_workgroups(outputs.width().div_ceil(8), outputs.height().div_ceil(8), 1);
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }
}

#[derive(Clone)]
struct MapSignal {
    ready: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
}

impl MapSignal {
    fn new() -> Self {
        Self {
            ready: Arc::new(AtomicBool::new(false)),
            error: Arc::new(Mutex::new(None)),
        }
    }

    fn complete(self, result: Result<(), wgpu::BufferAsyncError>) {
        if result.is_err() {
            if let Ok(mut error) = self.error.lock() {
                *error = Some("AOV staging buffer could not be mapped".to_string());
            }
        }
        self.ready.store(true, Ordering::Release);
    }

    fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    fn error(&self) -> Option<String> {
        self.error
            .lock()
            .ok()
            .and_then(|error| error.clone())
    }
}

struct ReadbackJob {
    kind: AovKind,
    buffer: wgpu::Buffer,
    bytes_per_row: u32,
    signal: MapSignal,
}

/// One-shot asynchronous GPU→CPU readback of all six AOV textures.
///
/// `begin` returns immediately after submitting the texture copies. Call
/// `poll` from an update loop, then `try_finish` when ready. `finish_blocking`
/// is a convenience for offline export paths that can afford to wait.
pub struct AovReadback {
    device: wgpu::Device,
    width: u32,
    height: u32,
    jobs: Vec<ReadbackJob>,
}

impl AovReadback {
    pub fn begin(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &AovTextureSet,
    ) -> Result<Self, RenderRtError> {
        let width = textures.width();
        let height = textures.height();
        let bytes_per_row = aligned_row(width * 16);
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut copies = Vec::with_capacity(AovKind::ALL.len());

        for texture in textures.iter() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("Noda RT {} readback", texture.kind().exr_layer())),
                size: (bytes_per_row * height) as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                texture.copy_source(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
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
            copies.push((texture.kind(), buffer));
        }
        queue.submit(Some(encoder.finish()));

        let mut jobs = Vec::with_capacity(copies.len());
        for (kind, buffer) in copies {
            let signal = MapSignal::new();
            let callback_signal = signal.clone();
            buffer.map_async(wgpu::MapMode::Read, .., move |result| {
                callback_signal.complete(result);
            });
            jobs.push(ReadbackJob {
                kind,
                buffer,
                bytes_per_row,
                signal,
            });
        }

        Ok(Self {
            device: device.clone(),
            width,
            height,
            jobs,
        })
    }

    /// Non-blocking pump. Returns `true` once every AOV staging buffer is mapped.
    pub fn poll(&self) -> bool {
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.is_ready()
    }

    pub fn is_ready(&self) -> bool {
        self.jobs.iter().all(|job| job.signal.is_ready())
    }

    /// Decode the readback if it is ready, otherwise return `Ok(None)`.
    pub fn try_finish(&mut self) -> Result<Option<PathOutputs>, RenderRtError> {
        let _ = self.device.poll(wgpu::PollType::Poll);
        if !self.is_ready() {
            return Ok(None);
        }
        for job in &self.jobs {
            if let Some(error) = job.signal.error() {
                return Err(RenderRtError::Readback(error));
            }
        }

        let mut beauty = None;
        let mut albedo = None;
        let mut normal = None;
        let mut depth = None;
        let mut position = None;
        let mut object_id = None;

        for job in &mut self.jobs {
            let view = job
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|error| RenderRtError::Readback(error.to_string()))?;
            let image = decode_rgba32(&view, self.width, self.height, job.bytes_per_row)?;
            drop(view);
            job.buffer.unmap();
            match job.kind {
                AovKind::Beauty => beauty = Some(image),
                AovKind::Albedo => albedo = Some(image),
                AovKind::Normal => normal = Some(image),
                AovKind::Depth => depth = Some(image),
                AovKind::Position => position = Some(image),
                AovKind::ObjectId => object_id = Some(image),
            }
        }

        Ok(Some(PathOutputs {
            beauty: beauty.expect("all six AOVs are requested"),
            albedo: albedo.expect("all six AOVs are requested"),
            normal: normal.expect("all six AOVs are requested"),
            depth: depth.expect("all six AOVs are requested"),
            position: position.expect("all six AOVs are requested"),
            object_id: object_id.expect("all six AOVs are requested"),
        }))
    }

    pub fn finish(&mut self) -> Result<PathOutputs, RenderRtError> {
        self.try_finish()?.ok_or_else(|| {
            RenderRtError::Readback("AOV readback is still pending; call poll first".to_string())
        })
    }

    pub fn finish_blocking(&mut self) -> Result<PathOutputs, RenderRtError> {
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        self.finish()
    }
}

/// Resolve accumulated samples into CPU float images.
///
/// This is the CPU twin of `RESOLVE_SHADER` and is used by the existing
/// synchronous `PathTracer::result()` path.
pub fn images_from_accumulated(
    pixels: &[RtAccumPixelGpu],
    width: u32,
    height: u32,
    far_plane: f32,
) -> PathOutputs {
    let count = width as usize * height as usize;
    let mut beauty = crate::engine::Image::new(width as usize, height as usize);
    let mut albedo = crate::engine::Image::new(width as usize, height as usize);
    let mut normal = crate::engine::Image::new(width as usize, height as usize);
    let mut depth = crate::engine::Image::new(width as usize, height as usize);
    let mut position = crate::engine::Image::new(width as usize, height as usize);
    let mut object_id = crate::engine::Image::new(width as usize, height as usize);

    let far = far_plane.max(1.0);
    for index in 0..count {
        let pixel = pixels.get(index).copied().unwrap_or_default();
        let spp = pixel.beauty[3].max(1.0);
        let hits = pixel.albedo[3].max(1.0);
        let coverage = (pixel.albedo[3] / spp).clamp(0.0, 1.0);
        beauty.px[index] = [
            pixel.beauty[0] / spp,
            pixel.beauty[1] / spp,
            pixel.beauty[2] / spp,
            1.0,
        ];
        albedo.px[index] = [
            pixel.albedo[0] / hits,
            pixel.albedo[1] / hits,
            pixel.albedo[2] / hits,
            coverage,
        ];
        normal.px[index] = [
            pixel.normal_depth[0] / hits,
            pixel.normal_depth[1] / hits,
            pixel.normal_depth[2] / hits,
            coverage,
        ];
        let hit_depth = if pixel.albedo[3] > 0.0 {
            pixel.normal_depth[3] / hits
        } else {
            far
        };
        depth.px[index] = [hit_depth, hit_depth, hit_depth, 1.0];
        position.px[index] = [
            pixel.position_id[0] / hits,
            pixel.position_id[1] / hits,
            pixel.position_id[2] / hits,
            coverage,
        ];
        let id = (pixel.position_id[3] / hits).round().max(0.0);
        object_id.px[index] = [id, id, id, 1.0];
    }

    PathOutputs {
        beauty,
        albedo,
        normal,
        depth,
        position,
        object_id,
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

fn storage_read(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

fn storage_texture_2d(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba32Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn aligned_row(bytes: u32) -> u32 {
    bytes.div_ceil(256) * 256
}

fn decode_rgba32(
    bytes: &[u8],
    width: u32,
    height: u32,
    bytes_per_row: u32,
) -> Result<crate::engine::Image, RenderRtError> {
    let needed = bytes_per_row as usize * height as usize;
    if bytes.len() < needed {
        return Err(RenderRtError::Readback(format!(
            "short AOV readback buffer: {} bytes, expected {}",
            bytes.len(),
            needed
        )));
    }
    let mut image = crate::engine::Image::new(width as usize, height as usize);
    for y in 0..height as usize {
        let row = y * bytes_per_row as usize;
        for x in 0..width as usize {
            let offset = row + x * 16;
            image.px[y * width as usize + x] = bytemuck::pod_read_unaligned::<[f32; 4]>(
                &bytes[offset..offset + 16],
            );
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulated_pixels_resolve_to_normalized_aov_images() {
        let pixel = RtAccumPixelGpu {
            beauty: [8.0, 4.0, 2.0, 4.0],
            albedo: [2.0, 0.0, 0.0, 2.0],
            normal_depth: [0.0, 0.0, 2.0, 6.0],
            position_id: [2.0, 4.0, 6.0, 8.0],
        };
        let outputs = images_from_accumulated(&[pixel], 1, 1, 100.0);
        assert_eq!(outputs.beauty.px[0], [2.0, 1.0, 0.5, 1.0]);
        assert_eq!(outputs.albedo.px[0], [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(outputs.normal.px[0], [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(outputs.depth.px[0], [3.0, 3.0, 3.0, 1.0]);
        assert_eq!(outputs.position.px[0], [1.0, 2.0, 3.0, 0.5]);
        assert_eq!(outputs.object_id.px[0], [4.0, 4.0, 4.0, 1.0]);
    }

    #[test]
    fn aov_kind_indices_are_stable() {
        for (index, kind) in AovKind::ALL.iter().enumerate() {
            assert_eq!(kind.index(), index);
            assert!(!kind.exr_layer().is_empty());
        }
    }
}
