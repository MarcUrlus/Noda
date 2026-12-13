//! Equirectangular HDR environment maps for image-based lighting.
//!
//! Phase 0 keeps this deliberately small: read a float EXR through the
//! existing channel-preserving reader, map a world direction to UV, sample the
//! map bilinearly, and provide a deterministic cosine-weighted hemisphere
//! integral for diffuse irradiance. No renderer depends on it yet.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use super::math::Vec3;
use crate::engine::Image;

type HdriCache = HashMap<PathBuf, (Option<SystemTime>, Arc<HdriMap>)>;
static CACHE: OnceLock<Mutex<HdriCache>> = OnceLock::new();

/// A float equirectangular environment map.
#[derive(Debug)]
pub struct HdriMap {
    image: Image,
    /// Radiance pyramid for roughness-aware specular lookup. Built once on
    /// first use and shared through `Arc` when the map is cached.
    mips: OnceLock<Vec<Image>>,
}

impl Clone for HdriMap {
    fn clone(&self) -> Self {
        Self {
            image: self.image.clone(),
            mips: OnceLock::new(),
        }
    }
}

impl HdriMap {
    /// Build a map from an already decoded linear float image.
    pub fn from_image(image: Image) -> Self {
        Self {
            image,
            mips: OnceLock::new(),
        }
    }

    /// Load an environment map. Float EXR and Radiance `.hdr` are both
    /// supported: HDRIs are published in both formats and most free libraries
    /// offer the `.hdr` file first. RGB channels are read as scene-linear
    /// radiance; alpha is ignored because an environment has no transparency.
    pub fn load(path: &str) -> Result<Self, String> {
        let radiance = Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("hdr") || ext.eq_ignore_ascii_case("pic")
            });
        let image = if radiance {
            super::radiance::load(path)?
        } else {
            crate::engine::exr_io::load(path, None, false)?
        };
        if image.w < 2 || image.h < 2 {
            return Err(format!(
                "HDRI image {path} is too small: {}x{}",
                image.w, image.h
            ));
        }
        Ok(Self::from_image(image))
    }

    /// Load through the shared cache. Compilation happens on every evaluation,
    /// so rereading a multi-megabyte EXR for every frame would be wasteful.
    /// A changed modification timestamp invalidates the entry.
    pub fn cached_load(path: &str) -> Result<Arc<Self>, String> {
        let key = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(path));
        let modified = std::fs::metadata(&key).and_then(|m| m.modified()).ok();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut cache = cache.lock().map_err(|_| "HDRI cache is poisoned".to_string())?;
        if let Some((stamp, map)) = cache.get(&key) {
            if *stamp == modified {
                return Ok(map.clone());
            }
        }
        let map = Arc::new(Self::load(path)?);
        cache.insert(key, (modified, map.clone()));
        Ok(map)
    }

    pub fn width(&self) -> usize {
        self.image.w
    }

    pub fn height(&self) -> usize {
        self.image.h
    }

    /// Equirectangular UV for a unit direction, with an optional panorama
    /// rotation in degrees. U wraps horizontally; V is clamped at the poles.
    pub fn direction_to_uv(direction: Vec3, rotation_degrees: f32) -> [f32; 2] {
        let d = if direction.length_squared() > 1.0e-12 {
            direction.normalized()
        } else {
            Vec3::Y
        };
        let longitude = d.z.atan2(d.x) / TAU + 0.5 + rotation_degrees / 360.0;
        let latitude = d.y.clamp(-1.0, 1.0).acos() / PI;
        [longitude.rem_euclid(1.0), latitude.clamp(0.0, 1.0)]
    }

    /// Bilinear radiance lookup. The horizontal seam wraps; vertical edges
    /// clamp so looking straight up or down cannot read a wrapped row.
    pub fn sample(&self, direction: Vec3, rotation_degrees: f32) -> [f32; 3] {
        Self::sample_image(&self.image, direction, rotation_degrees)
    }

    fn sample_image(image: &Image, direction: Vec3, rotation_degrees: f32) -> [f32; 3] {
        let [u, v] = Self::direction_to_uv(direction, rotation_degrees);
        let w = image.w as isize;
        let h = image.h as isize;
        let x = u * w as f32 - 0.5;
        let y = v * (h - 1) as f32;
        let x0 = x.floor() as isize;
        let y0 = y.floor() as isize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let texel = |xi: isize, yi: isize| {
            let xi = xi.rem_euclid(w) as usize;
            let yi = yi.clamp(0, h - 1) as usize;
            image.px[yi * image.w + xi]
        };
        let p00 = texel(x0, y0);
        let p10 = texel(x0 + 1, y0);
        let p01 = texel(x0, y0 + 1);
        let p11 = texel(x0 + 1, y0 + 1);
        let mut out = [0.0f32; 3];
        for channel in 0..3 {
            let top = p00[channel] + (p10[channel] - p00[channel]) * fx;
            let bottom = p01[channel] + (p11[channel] - p01[channel]) * fx;
            out[channel] = (top + (bottom - top) * fy).max(0.0);
        }
        out
    }

    /// Lazily built radiance pyramid used for roughness-aware reflections.
    /// Level 0 is the original float map. Each following level averages 2×2
    /// texels, wrapping longitude and clamping latitude, so the equirectangular
    /// seam and the poles behave the same as the bilinear sampler.
    fn radiance_pyramid(&self) -> &[Image] {
        self.mips.get_or_init(|| {
            let mut levels = vec![self.image.clone()];
            while {
                let last = levels.last().expect("pyramid always has level 0");
                last.w > 1 || last.h > 1
            } {
                let src = levels.last().expect("pyramid always has level 0");
                let w = (src.w + 1) / 2;
                let h = (src.h + 1) / 2;
                let mut dst = Image::new(w, h);
                for y in 0..h {
                    let y0 = (y * 2).min(src.h - 1);
                    let y1 = (y0 + 1).min(src.h - 1);
                    for x in 0..w {
                        let x0 = (x * 2) % src.w;
                        let x1 = (x0 + 1) % src.w;
                        let mut accum = [0.0f32; 3];
                        for (xi, yi) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                            let p = src.px[yi * src.w + xi];
                            for channel in 0..3 {
                                accum[channel] += p[channel] * 0.25;
                            }
                        }
                        dst.px[y * w + x] = [accum[0], accum[1], accum[2], 1.0];
                    }
                }
                levels.push(dst);
            }
            levels
        })
    }

    /// Number of radiance levels, including the full-resolution original.
    pub fn mip_count(&self) -> usize {
        self.radiance_pyramid().len()
    }

    /// Radiance levels, level 0 first. Renderers upload these as a texture
    /// pyramid so a shader can pick a filtered lobe with one explicit LOD.
    pub fn radiance_levels(&self) -> &[Image] {
        self.radiance_pyramid()
    }

    /// Reflection lookup filtered by roughness. Roughness 0 reads the original
    /// map; roughness 1 reads the coarsest level. Adjacent levels are blended
    /// so a roughness slider does not step visibly between mips.
    pub fn sample_radiance(
        &self,
        direction: Vec3,
        rotation_degrees: f32,
        roughness: f32,
    ) -> [f32; 3] {
        let levels = self.radiance_pyramid();
        let max_lod = (levels.len() - 1) as f32;
        // The split-sum roughness term is folded into the mip select. A small
        // floor keeps a mirror from reading a single texel on either backend,
        // where sub-texel filtering differences would otherwise be visible.
        let filtered = (0.30 + 0.70 * roughness.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let lod = (filtered * max_lod).min(max_lod);
        let lower = lod.floor() as usize;
        let upper = (lower + 1).min(levels.len() - 1);
        let t = lod - lower as f32;
        let a = Self::sample_image(&levels[lower], direction, rotation_degrees);
        if lower == upper {
            return a;
        }
        let b = Self::sample_image(&levels[upper], direction, rotation_degrees);
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    }

    /// Cosine-weighted hemisphere integral, returning average incoming
    /// radiance scaled by `1 / pi` ( irradiance / pi ). For a constant map this
    /// is exactly the map colour, independent of the normal.
    pub fn diffuse(&self, normal: Vec3, rotation_degrees: f32, samples: usize) -> [f32; 3] {
        let n = if normal.length_squared() > 1.0e-12 {
            normal.normalized()
        } else {
            Vec3::Y
        };
        let count = samples.clamp(1, 256);
        let up = if n.dot(Vec3::Y).abs() > 0.999 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let tangent = up.cross(n).normalized();
        let bitangent = n.cross(tangent).normalized();
        let mut total = [0.0f32; 3];
        for i in 0..count {
            let r1 = hash_unit((i as u32).wrapping_mul(0x9e37_79b9));
            let r2 = hash_unit((i as u32).wrapping_mul(0x85eb_ca6b) ^ 0x27d4_eb2f);
            let phi = TAU * r1;
            let r = r2.sqrt();
            let local = Vec3::new(
                r * phi.cos(),
                (1.0 - r2).max(0.0).sqrt(),
                r * phi.sin(),
            );
            let direction = tangent * local.x + n * local.y + bitangent * local.z;
            let radiance = self.sample(direction, rotation_degrees);
            for channel in 0..3 {
                total[channel] += radiance[channel];
            }
        }
        let inv = 1.0 / count as f32;
        [total[0] * inv, total[1] * inv, total[2] * inv]
    }

    /// Bake unrotated irradiance into an equirectangular float image for the
    /// GPU. Texel centres use the inverse of `direction_to_uv()`:
    /// `u = atan2(z, x) / TAU + 0.5`, `v = acos(y) / PI`. The shader adds each
    /// light's rotation and tint, so one baked map serves every HDRI light.
    pub fn bake_irradiance(&self, samples: usize, width: usize, height: usize) -> Image {
        let w = width.max(2);
        let h = height.max(2);
        let mut out = Image::new(w, h);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let theta = v * PI;
            let sy = theta.cos();
            let sr = theta.sin();
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let longitude = (u - 0.5) * TAU;
                let direction = Vec3::new(longitude.cos() * sr, sy, longitude.sin() * sr);
                let c = self.diffuse(direction, 0.0, samples);
                out.px[y * w + x] = [c[0], c[1], c[2], 1.0];
            }
        }
        out
    }
}

fn hash_unit(seed: u32) -> f32 {
    let mut x = seed.wrapping_add(0x1656_67b1);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hdri/studio_blue_warm.exr")
    }

    #[test]
    #[ignore = "regenerates the checked-in synthetic HDRI fixture"]
    fn generate_hdri_fixture() {
        let path = fixture();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        const W: usize = 128;
        const H: usize = 64;
        exr::prelude::write_rgb_file(&path, W, H, |x, y| {
            let u = x as f32 / (W - 1) as f32;
            let v = y as f32 / (H - 1) as f32;
            let (mut r, mut g, mut b) = if v < 0.5 {
                (4.0, 5.0, 6.0)
            } else {
                (0.20, 0.10, 0.05)
            };
            let du = (u - 0.25).abs().min(1.0 - (u - 0.25).abs());
            let dv = (v - 0.35).abs();
            let d = (du * du + dv * dv).sqrt();
            if d < 0.04 {
                let sun = (1.0 - d / 0.04) * 40.0;
                r += sun;
                g += sun * 0.7;
                b += sun * 0.35;
            }
            (r, g, b)
        })
        .unwrap();
    }

    #[test]
    fn hdri_fixture_loads_as_float_radiance() {
        let path = fixture();
        if !path.exists() {
            return;
        }
        let map = HdriMap::load(path.to_str().unwrap()).expect("fixture must decode");
        assert_eq!((map.width(), map.height()), (128, 64));
        let up = map.sample(Vec3::Y, 0.0);
        let down = map.sample(-Vec3::Y, 0.0);
        assert!(up[0] > 3.0 && up[2] > up[0], "up={up:?}");
        assert!(down[0] < 0.5 && down[2] < down[0], "down={down:?}");
        assert!(up.iter().chain(down.iter()).all(|v| v.is_finite()));
    }

    #[test]
    fn cached_load_reuses_the_same_map() {
        let path = fixture();
        if !path.exists() {
            return;
        }
        let path = path.to_str().unwrap();
        let a = HdriMap::cached_load(path).expect("fixture must decode");
        let b = HdriMap::cached_load(path).expect("fixture must decode");
        assert!(Arc::ptr_eq(&a, &b), "unchanged HDRI files must reuse one map");
    }

    #[test]
    fn baked_irradiance_matches_direct_integration() {
        let map = uniform([0.5, 1.0, 2.0]);
        let baked = map.bake_irradiance(16, 8, 4);
        assert_eq!((baked.w, baked.h), (8, 4));
        for pixel in &baked.px {
            for channel in 0..3 {
                assert!(
                    (pixel[channel] - [0.5, 1.0, 2.0][channel]).abs() < 1.0e-5,
                    "baked={pixel:?}"
                );
            }
        }
    }

    fn uniform(colour: [f32; 3]) -> HdriMap {
        let mut image = Image::new(8, 4);
        for pixel in &mut image.px {
            *pixel = [colour[0], colour[1], colour[2], 1.0];
        }
        HdriMap::from_image(image)
    }

    fn sky_split() -> HdriMap {
        let mut image = Image::new(8, 4);
        for y in 0..image.h {
            let c = if y < image.h / 2 {
                [4.0, 5.0, 6.0, 1.0]
            } else {
                [0.1, 0.05, 0.02, 1.0]
            };
            for x in 0..image.w {
                image.px[y * image.w + x] = c;
            }
        }
        HdriMap::from_image(image)
    }

    #[test]
    fn direction_uv_uses_the_equirectangular_convention() {
        assert_eq!(HdriMap::direction_to_uv(Vec3::Y, 0.0), [0.5, 0.0]);
        let [_, v_down] = HdriMap::direction_to_uv(-Vec3::Y, 0.0);
        assert_eq!(v_down, 1.0, "longitude is undefined at the pole");
        let [u, v] = HdriMap::direction_to_uv(Vec3::X, 0.0);
        assert!((u - 0.5).abs() < 1.0e-6);
        assert!((v - 0.5).abs() < 1.0e-6);
    }

    #[test]
    fn rotation_shifts_the_longitude_without_changing_latitude() {
        let [u0, v0] = HdriMap::direction_to_uv(Vec3::Z, 0.0);
        let [u1, v1] = HdriMap::direction_to_uv(Vec3::Z, 90.0);
        assert!((v1 - v0).abs() < 1.0e-6);
        assert!((u1 - (u0 + 0.25).rem_euclid(1.0)).abs() < 1.0e-6);
    }

    #[test]
    fn uniform_map_samples_to_its_radiance() {
        let map = uniform([0.25, 1.5, 3.0]);
        for direction in [Vec3::X, Vec3::Y, -Vec3::Z, Vec3::new(0.3, -0.7, 0.2)] {
            let c = map.sample(direction, 0.0);
            for channel in 0..3 {
                assert!((c[channel] - [0.25, 1.5, 3.0][channel]).abs() < 1.0e-5);
            }
        }
    }

    #[test]
    fn radiance_pyramid_filters_by_roughness() {
        let map = sky_split();
        assert_eq!(map.mip_count(), 4, "8x4 has levels 8x4, 4x2, 2x1, 1x1");
        let direction = Vec3::new(0.8, -0.4, 0.3).normalized();
        let sharp = map.sample_radiance(direction, 0.0, 0.0);
        let blurred = map.sample_radiance(direction, 0.0, 1.0);
        // The lower hemisphere is dark; the coarsest mip mixes in the bright
        // sky, so a rough reflection must be brighter than a sharp one.
        assert!(blurred[0] > sharp[0] * 1.3, "sharp={sharp:?} blurred={blurred:?}");

        let flat = uniform([0.5, 1.0, 2.0]);
        for roughness in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let c = flat.sample_radiance(direction, 0.0, roughness);
            for channel in 0..3 {
                assert!((c[channel] - [0.5, 1.0, 2.0][channel]).abs() < 1.0e-5);
            }
        }
    }

    #[test]
    fn cosine_hemisphere_integral_is_constant_for_a_constant_map() {
        let map = uniform([0.75, 1.25, 2.0]);
        for normal in [Vec3::Y, -Vec3::Y, Vec3::X, Vec3::new(0.2, 0.4, -0.9)] {
            let c = map.diffuse(normal, 0.0, 64);
            for channel in 0..3 {
                assert!(
                    (c[channel] - [0.75, 1.25, 2.0][channel]).abs() < 1.0e-5,
                    "normal={normal:?} c={c:?}"
                );
            }
        }
    }

    #[test]
    fn sky_split_lighting_follows_the_surface_normal() {
        let map = sky_split();
        let up = map.diffuse(Vec3::Y, 0.0, 64);
        let down = map.diffuse(-Vec3::Y, 0.0, 64);
        assert!(up[0] > down[0] * 4.0, "up={up:?} down={down:?}");
        assert!(up[2] > down[2] * 4.0, "up={up:?} down={down:?}");
    }
}
