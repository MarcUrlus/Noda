//! Stable 128-bit hashing for scene/camera/request cache keys.

use super::job::RenderOptions;
use super::layout::{RtCameraGpu, RtSceneInfoGpu};
use super::scene::RtPreparedScene;

pub type Hash128 = [u32; 4];

#[derive(Clone, Debug)]
pub struct StableHasher {
    lanes: [u32; 4],
}

impl Default for StableHasher {
    fn default() -> Self {
        Self {
            lanes: [0x811C_9DC5, 0x0100_0193, 0x1E35_A5BD, 0x85EB_CA6B],
        }
    }
}

impl StableHasher {
    pub fn write_u32(&mut self, value: u32) {
        for (lane, prime) in
            self.lanes
                .iter_mut()
                .zip([1_000_003u32, 1_000_033u32, 1_000_037u32, 1_000_079u32])
        {
            *lane ^= value.wrapping_add(*lane).rotate_left(7);
            *lane = lane.wrapping_mul(prime);
        }
    }

    pub fn write_f32(&mut self, value: f32) {
        let bits = if value.is_nan() {
            0x7FC0_0000u32
        } else {
            value.to_bits()
        };
        self.write_u32(bits);
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_u32(bytes.len() as u32);
        for chunk in bytes.chunks(4) {
            let mut value = 0u32;
            for (i, byte) in chunk.iter().take(4).enumerate() {
                value |= (*byte as u32) << (i * 8);
            }
            self.write_u32(value);
        }
    }

    pub fn write_array<T: bytemuck::Pod>(&mut self, values: &[T]) {
        self.write_u32(values.len() as u32);
        self.write_bytes(bytemuck::cast_slice(values));
    }

    pub fn write_hash(&mut self, hash: Hash128) {
        for lane in hash {
            self.write_u32(lane);
        }
    }

    pub fn finish(self) -> Hash128 {
        let mut out = self.lanes;
        for lane in &mut out {
            *lane ^= *lane >> 16;
            *lane = lane.wrapping_mul(0x7FEB_352D);
            *lane ^= *lane >> 15;
        }
        out
    }
}

pub fn hash_scene(prepared: &RtPreparedScene) -> Hash128 {
    let mut hasher = StableHasher::default();
    let data = &prepared.gpu;
    hasher.write_array(&data.vertices);
    hasher.write_array(&data.triangles);
    hasher.write_array(&data.blas_nodes);
    hasher.write_array(&data.blas_order);
    hasher.write_array(&data.instances);
    hasher.write_array(&data.tlas_nodes);
    hasher.write_array(&data.tlas_order);
    hasher.write_array(&data.materials);
    hasher.write_array(&data.lights);
    for value in data.blas_roots.iter().copied() {
        hasher.write_u32(value);
    }
    hasher.finish()
}

pub fn hash_camera(camera: &RtCameraGpu) -> Hash128 {
    let mut hasher = StableHasher::default();
    hasher.write_bytes(bytemuck::bytes_of(camera));
    hasher.finish()
}

pub fn hash_environment(info: &RtSceneInfoGpu, cdf: &[f32]) -> Hash128 {
    let mut hasher = StableHasher::default();
    hasher.write_bytes(bytemuck::bytes_of(info));
    for value in cdf {
        hasher.write_f32(*value);
    }
    hasher.finish()
}

pub fn hash_request(
    scene: Hash128,
    camera: Hash128,
    environment: Hash128,
    options: RenderOptions,
) -> Hash128 {
    let mut hasher = StableHasher::default();
    hasher.write_hash(scene);
    hasher.write_hash(camera);
    hasher.write_hash(environment);
    hasher.write_u32(options.sample_sequence.index());
    hasher.write_u32(options.max_spp);
    hasher.write_u32(options.samples_per_dispatch);
    hasher.write_u32(options.tile_size);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hasher_is_order_sensitive_and_stable() {
        let mut a = StableHasher::default();
        a.write_u32(1);
        a.write_u32(2);
        let mut b = StableHasher::default();
        b.write_u32(2);
        b.write_u32(1);
        assert_ne!(a.clone().finish(), b.clone().finish());

        let mut again = StableHasher::default();
        again.write_u32(1);
        again.write_u32(2);
        assert_eq!(a.finish(), again.finish());
    }

    #[test]
    fn nan_canonicalisation_does_not_depend_on_bit_pattern() {
        let mut a = StableHasher::default();
        a.write_f32(f32::NAN);
        let mut b = StableHasher::default();
        b.write_f32(f32::from_bits(0xFFC0_1234));
        assert_eq!(a.finish(), b.finish());
    }
}
