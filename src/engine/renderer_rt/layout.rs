//! Shared CPU/GPU memory layout for `renderer_rt`.
//!
//! Every struct here is `#[repr(C)]`, `Pod + Zeroable`, and a multiple of 16
//! bytes. Three-component values are always stored in `[f32; 4]` so WGSL
//! `vec3` alignment rules cannot silently insert padding on one side only.

use bytemuck::{Pod, Zeroable};

/// Column-major 4x4 matrix, matching WGSL `mat4x4<f32>`.
pub type RtMat4 = [[f32; 4]; 4];

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtCameraGpu {
    /// xyz = lens position, w = frame index as f32.
    pub origin: [f32; 4],
    /// xyz = forward axis, w = unused.
    pub forward: [f32; 4],
    /// xyz = right axis, w = unused.
    pub right: [f32; 4],
    /// xyz = up axis, w = unused.
    pub up: [f32; 4],
    /// tan(fov_x/2), tan(fov_y/2), near, far.
    pub lens: [f32; 4],
    /// width, height, tile width, tile height.
    pub viewport: [u32; 4],
    /// Stable hashes and rendering flags.
    pub hashes: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtRenderParamsGpu {
    /// width, height, tile width, tile height.
    pub viewport: [u32; 4],
    /// tile x, tile y, spp begin, spp end.
    pub tile: [u32; 4],
    /// sample sequence, frame, sample offset, flags.
    pub samples: [u32; 4],
    pub scene_hash: [u32; 4],
    pub camera_hash: [u32; 4],
    /// environment texture, CDF offset, rows, columns.
    pub environment: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtVertexGpu {
    pub position: [f32; 4],
    pub normal: [f32; 4],
    pub uv: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtTriangleGpu {
    /// i0, i1, i2, material id.
    pub indices: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtBvhNodeGpu {
    /// xyz = minimum corner.
    pub bmin: [f32; 4],
    /// xyz = maximum corner.
    pub bmax: [f32; 4],
    /// x = left child / first order entry, y = primitive count
    /// (0 means an internal node), z = split axis, w = right child / flags.
    pub meta: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtInstanceGpu {
    pub world_to_local: RtMat4,
    pub local_to_world: RtMat4,
    /// x = BLAS root node, y = object id, z = material override, w = geometry id.
    pub ids: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtMaterialGpu {
    pub base_color: [f32; 4],
    /// rgb = emission, w = unused.
    pub emissive: [f32; 4],
    /// metallic, roughness, transmission, alpha cutoff.
    pub params: [f32; 4],
    /// base colour, metallic, roughness, cutoff textures.
    pub textures: [u32; 4],
    pub flags: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtLightGpu {
    pub position: [f32; 4],
    pub direction: [f32; 4],
    /// rgb = linear colour, w = intensity.
    pub colour_intensity: [f32; 4],
    /// range, spot cosine, penumbra, area scale.
    pub params: [f32; 4],
    pub flags: [u32; 4],
}

pub const MAX_RT_MATERIALS: usize = 64;
pub const MAX_RT_LIGHTS: usize = 16;
pub const MAX_RT_CDF_SAMPLES: usize = 4096;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtSceneInfoGpu {
    /// vertex count, triangle count, material count, light count.
    pub counts: [u32; 4],
    /// environment enabled, CDF width, CDF height, flags.
    pub env: [u32; 4],
    /// environment intensity, rotation in radians, frame, unused.
    pub params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtAccumPixelGpu {
    /// rgb = beauty sum, a = accumulated sample count.
    pub beauty: [f32; 4],
    /// rgb = albedo sum, a = hit count.
    pub albedo: [f32; 4],
    /// rgb = world normal sum, a = depth sum.
    pub normal_depth: [f32; 4],
    /// rgb = world position sum, a = object-id sum.
    pub position_id: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct RtResolveParamsGpu {
    /// width, height, unused, unused.
    pub viewport: [u32; 4],
    /// Reserved for future resolve flags.
    pub flags: [u32; 4],
    /// far plane, unused, unused, unused.
    pub values: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<RtCameraGpu>() == 112);
const _: () = assert!(std::mem::size_of::<RtRenderParamsGpu>() == 96);
const _: () = assert!(std::mem::size_of::<RtVertexGpu>() == 48);
const _: () = assert!(std::mem::size_of::<RtTriangleGpu>() == 16);
const _: () = assert!(std::mem::size_of::<RtBvhNodeGpu>() == 48);
const _: () = assert!(std::mem::size_of::<RtInstanceGpu>() == 144);
const _: () = assert!(std::mem::size_of::<RtMaterialGpu>() == 80);
const _: () = assert!(std::mem::size_of::<RtLightGpu>() == 80);
const _: () = assert!(std::mem::size_of::<RtSceneInfoGpu>() == 48);
const _: () = assert!(std::mem::size_of::<RtAccumPixelGpu>() == 64);
const _: () = assert!(std::mem::size_of::<RtResolveParamsGpu>() == 48);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_gpu_layouts_are_16_byte_aligned() {
        for size in [
            std::mem::size_of::<RtCameraGpu>(),
            std::mem::size_of::<RtRenderParamsGpu>(),
            std::mem::size_of::<RtVertexGpu>(),
            std::mem::size_of::<RtTriangleGpu>(),
            std::mem::size_of::<RtBvhNodeGpu>(),
            std::mem::size_of::<RtInstanceGpu>(),
            std::mem::size_of::<RtMaterialGpu>(),
            std::mem::size_of::<RtLightGpu>(),
            std::mem::size_of::<RtResolveParamsGpu>(),
        ] {
            assert_eq!(size % 16, 0);
        }
    }
}
