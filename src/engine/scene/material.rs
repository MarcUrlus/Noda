//! PBR material data and its shading equation.
//!
//! Materials come from glTF's `pbrMetallicRoughness` model, which is the same
//! metal/roughness workflow Fyrox uses. The renderer is a CPU scanline
//! rasteriser rather than a `wgpu` forward pass, but the BRDF is the same
//! Cook-Torrance split: Lambert diffuse plus a GGX specular lobe with Smith
//! geometry and Schlick Fresnel. Keeping the equation here, as pure maths over
//! our own vectors, means it can be tested without an image or a context.

use std::sync::Arc;

use super::math::{Mat4, Vec3};
use crate::engine::Image;

/// Direction in which a Height sample moves a vertex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplacementDirection {
    Normal,
    X,
    Y,
    Z,
}

impl DisplacementDirection {
    pub const OPTIONS: &'static [&'static str] = &["Normal", "X", "Y", "Z"];

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => DisplacementDirection::X,
            2 => DisplacementDirection::Y,
            3 => DisplacementDirection::Z,
            _ => DisplacementDirection::Normal,
        }
    }

    pub fn index(self) -> usize {
        match self {
            DisplacementDirection::Normal => 0,
            DisplacementDirection::X => 1,
            DisplacementDirection::Y => 2,
            DisplacementDirection::Z => 3,
        }
    }

    pub fn label(self) -> &'static str {
        Self::OPTIONS[self.index()]
    }
}

/// Height-driven displacement settings carried by a material.
///
/// The texture is filled in by the renderer, after the graph has resolved the
/// `HEIGHT` socket. Keeping the image behind an `Option` means the compiler can
/// build a material with no render context, and glTF materials keep working
/// unchanged when displacement is off.
#[derive(Clone, Debug)]
pub struct Displacement {
    /// World units added at Height 1 and removed at Height 0.
    pub scale: f32,
    /// Grey level treated as zero displacement, usually 0.5.
    pub midlevel: f32,
    pub direction: DisplacementDirection,
    pub height_texture: Option<Arc<Image>>,
}

impl Displacement {
    /// Black/white Height sample as a scalar in 0..1.
    pub fn height_at(&self, uv: [f32; 2]) -> f32 {
        let Some(tex) = &self.height_texture else {
            return self.midlevel;
        };
        let x = (uv[0].fract().max(0.0) * tex.w as f32) as usize;
        let y = (uv[1].fract().max(0.0) * tex.h as f32) as usize;
        let p = tex.px[y.min(tex.h - 1) * tex.w + x.min(tex.w - 1)];
        // Recover an un-premultiplied luma so a semi-transparent Height plate
        // does not silently shrink the displacement.
        let alpha = p[3].clamp(1e-4, 1.0);
        let luma = (p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722) / alpha;
        luma.clamp(0.0, 1.0)
    }

    /// Signed displacement in world units for one UV.
    pub fn amount_at(&self, uv: [f32; 2]) -> f32 {
        (self.height_at(uv) - self.midlevel.clamp(0.0, 1.0)) * self.scale
    }

    /// World-space direction of displacement for one vertex.
    pub fn direction_world(&self, world: &Mat4, normal: Vec3) -> Vec3 {
        match self.direction {
            DisplacementDirection::Normal => normal,
            DisplacementDirection::X => world.transform_vector(Vec3::X).normalized(),
            DisplacementDirection::Y => world.transform_vector(Vec3::Y).normalized(),
            DisplacementDirection::Z => world.transform_vector(Vec3::Z).normalized(),
        }
    }

    /// Displace one already-transformed vertex. Both the rasteriser and the
    /// viewport call this, so wireframe editing cannot drift from the render.
    pub fn displace_world(
        &self,
        point: Vec3,
        normal: Vec3,
        uv: [f32; 2],
        world: &Mat4,
    ) -> Vec3 {
        let amount = self.amount_at(uv);
        if amount.abs() < 1e-8 {
            return point;
        }
        let direction = self.direction_world(world, normal);
        if direction.length() < 1e-8 {
            point
        } else {
            point + direction * amount
        }
    }
}

/// A glTF-compatible metallic/roughness material.
#[derive(Clone, Debug)]
pub struct PbrMaterial {
    pub name: String,
    /// Linear RGBA base colour.
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    /// Artistic multiplier for the specular lobe. 1 is physically correct;
    /// 0 removes reflections completely without changing diffuse lighting.
    pub reflection: f32,
    /// Linear RGB emission, added after lighting.
    pub emissive: [f32; 3],
    pub double_sided: bool,
    /// `None` for OPAQUE/BLEND, Some(cutoff) for MASK.
    pub alpha_cutoff: Option<f32>,
    /// Decoded base-colour texture, sampled in linear space.
    pub base_color_texture: Option<Arc<Image>>,
    /// Per-texel metallic, driven by 3D Material's METAL socket.
    pub metallic_texture: Option<Arc<Image>>,
    /// Per-texel roughness, driven by 3D Material's ROUGH socket.
    pub roughness_texture: Option<Arc<Image>>,
    /// Per-texel alpha cutoff, driven by 3D Material's CO socket.
    pub cutoff_texture: Option<Arc<Image>>,
    /// Height-driven vertex displacement. `None` keeps the original geometry.
    pub displacement: Option<Displacement>,
}

impl Default for PbrMaterial {
    fn default() -> Self {
        PbrMaterial {
            name: String::new(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            reflection: 1.0,
            emissive: [0.0, 0.0, 0.0],
            double_sided: true,
            alpha_cutoff: None,
            base_color_texture: None,
            metallic_texture: None,
            roughness_texture: None,
            cutoff_texture: None,
            displacement: None,
        }
    }
}

/// Nearest texel for a UV, wrapping outside 0..1. Our `Image` is row-major
/// top-down, so V needs no flip.
fn texel_at(tex: &Image, uv: [f32; 2]) -> [f32; 4] {
    let x = (uv[0].fract().max(0.0) * tex.w as f32) as usize;
    let y = (uv[1].fract().max(0.0) * tex.h as f32) as usize;
    tex.px[y.min(tex.h - 1) * tex.w + x.min(tex.w - 1)]
}

/// Un-premultiplied luma in 0..1, so a semi-transparent plate driving a scalar
/// channel does not silently shrink its value.
fn luma_at(tex: &Image, uv: [f32; 2]) -> f32 {
    let p = texel_at(tex, uv);
    let alpha = p[3].clamp(1e-4, 1.0);
    ((p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722) / alpha).clamp(0.0, 1.0)
}

impl PbrMaterial {
    /// Multiply the material's base colour by a sampled texel.
    pub fn albedo_at(&self, uv: [f32; 2]) -> [f32; 4] {
        let Some(tex) = &self.base_color_texture else {
            return self.base_color;
        };
        let texel = texel_at(tex, uv);
        [
            texel[0] * self.base_color[0],
            texel[1] * self.base_color[1],
            texel[2] * self.base_color[2],
            texel[3] * self.base_color[3],
        ]
    }

    /// Metallic for one texel: the METAL plate when it is wired, otherwise the
    /// material's scalar. The compiler neutralises the scalar to 1.0 when a
    /// plate is connected, so the plate's value is used as authored.
    pub fn metallic_at(&self, uv: [f32; 2]) -> f32 {
        match &self.metallic_texture {
            Some(tex) => luma_at(tex, uv),
            None => self.metallic,
        }
    }

    /// Roughness for one texel, from the ROUGH plate or the scalar.
    pub fn roughness_at(&self, uv: [f32; 2]) -> f32 {
        match &self.roughness_texture {
            Some(tex) => luma_at(tex, uv),
            None => self.roughness,
        }
    }

    /// Alpha threshold for one texel. A connected CO plate replaces the scalar
    /// cutoff, so wiring one can add a cut-out to a material that had none.
    pub fn cutoff_at(&self, uv: [f32; 2]) -> Option<f32> {
        match (&self.cutoff_texture, self.alpha_cutoff) {
            (Some(tex), _) => Some(luma_at(tex, uv)),
            (None, cutoff) => cutoff,
        }
    }
}

/// Cook-Torrance BRDF for one punctual light. Inputs must be unit vectors
/// pointing *away* from the surface: `n` normal, `v` towards the eye, `l`
/// towards the light. Returns premultiplied linear RGB plus the surface alpha.
pub fn shade(
    material: &PbrMaterial,
    albedo: [f32; 4],
    n: Vec3,
    v: Vec3,
    l: Vec3,
    light_colour: [f32; 3],
) -> [f32; 4] {
    shade_with(
        albedo,
        material.metallic,
        material.roughness,
        n,
        v,
        l,
        light_colour,
    )
}

/// Same BRDF, but sampling the METAL and ROUGH plates at `uv`. The rasteriser
/// uses this entry so a textured material shades per pixel.
pub fn shade_at(
    material: &PbrMaterial,
    albedo: [f32; 4],
    uv: [f32; 2],
    n: Vec3,
    v: Vec3,
    l: Vec3,
    light_colour: [f32; 3],
) -> [f32; 4] {
    shade_with(
        albedo,
        material.metallic_at(uv),
        material.roughness_at(uv),
        n,
        v,
        l,
        light_colour,
    )
}

/// Diffuse response to preintegrated environment irradiance.
///
/// `irradiance` is the `E / pi` value returned by `HdriMap::diffuse`, so the
/// Lambert term is simply `albedo * (1 - metallic) * irradiance`.
pub fn environment_diffuse(
    material: &PbrMaterial,
    uv: [f32; 2],
    albedo: [f32; 4],
    irradiance: [f32; 3],
) -> [f32; 3] {
    let kd = 1.0 - material.metallic_at(uv).clamp(0.0, 1.0);
    [
        albedo[0] * kd * irradiance[0].max(0.0),
        albedo[1] * kd * irradiance[1].max(0.0),
        albedo[2] * kd * irradiance[2].max(0.0),
    ]
}

/// Specular response to roughness-filtered environment radiance.
///
/// `radiance` comes from `HdriMap::sample_radiance` along the reflection
/// vector, so roughness has already widened and blurred the lobe. This term
/// applies the metallic/ggx Fresnel colour and a mild roughness energy loss,
/// which is enough to give dielectrics a 4% white sheen and metals an albedo-
/// tinted reflection without a second importance-sampled integration.
pub fn environment_specular(
    material: &PbrMaterial,
    uv: [f32; 2],
    albedo: [f32; 4],
    n: Vec3,
    v: Vec3,
    radiance: [f32; 3],
    strength: f32,
) -> [f32; 3] {
    let metallic = material.metallic_at(uv).clamp(0.0, 1.0);
    let roughness = material.roughness_at(uv).clamp(0.045, 1.0);
    let ndotv = n.dot(v).clamp(1.0e-4, 1.0);
    let edge = (1.0 - ndotv).powi(5);
    let gain = strength.max(0.0) * (1.0 - 0.28 * roughness);
    let mut out = [0.0f32; 3];
    for channel in 0..3 {
        let f0 = 0.04 * (1.0 - metallic) + albedo[channel] * metallic;
        let fresnel = f0 + (1.0 - f0) * edge;
        out[channel] = radiance[channel].max(0.0) * fresnel * gain;
    }
    out
}

fn shade_with(
    albedo: [f32; 4],
    metallic: f32,
    roughness: f32,
    n: Vec3,
    v: Vec3,
    l: Vec3,
    light_colour: [f32; 3],
) -> [f32; 4] {
    // Emission is independent of the lights and is added once by the caller,
    // after all light contributions, so it must not appear in this term.
    let mut out = [0.0f32; 4];
    out[3] = albedo[3];
    let ndotl = n.dot(l).max(0.0);
    if ndotl <= 0.0 {
        return out;
    }
    let ndotv = n.dot(v).max(1.0e-4);
    let h = (v + l).normalized();
    let ndoth = n.dot(h).max(0.0);
    let vdoth = v.dot(h).max(0.0);

    let metallic = metallic.clamp(0.0, 1.0);
    let roughness = roughness.clamp(0.045, 1.0);
    let f0 = [
        0.04 * (1.0 - metallic) + albedo[0] * metallic,
        0.04 * (1.0 - metallic) + albedo[1] * metallic,
        0.04 * (1.0 - metallic) + albedo[2] * metallic,
    ];
    let fresnel = |i: usize| -> f32 {
        f0[i] + (1.0 - f0[i]) * (1.0 - vdoth).powi(5)
    };

    // Trowbridge-Reitz normal distribution.
    let a = roughness * roughness;
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let d = a2 / (std::f32::consts::PI * denom * denom + 1.0e-8);

    // Smith geometry with Schlick-GGX masking.
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let gv = ndotv / (ndotv * (1.0 - k) + k);
    let gl = ndotl / (ndotl * (1.0 - k) + k);
    let g = gv * gl;

    let spec_denom = 4.0 * ndotv * ndotl + 1.0e-6;
    let kd = 1.0 - metallic;
    for i in 0..3 {
        let f = fresnel(i);
        let diffuse = kd * albedo[i] / std::f32::consts::PI;
        let specular = d * g * f / spec_denom;
        out[i] += (diffuse + specular) * light_colour[i] * ndotl;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_plates_drive_metallic_roughness_and_cutoff() {
        let half = Arc::new(Image::filled(2, 2, [0.25, 0.25, 0.25, 1.0]));
        let mut m = PbrMaterial {
            metallic: 0.9,
            roughness: 0.1,
            ..PbrMaterial::default()
        };
        // Without plates the scalars are what shades.
        assert!((m.metallic_at([0.5, 0.5]) - 0.9).abs() < 1e-6);
        assert!((m.roughness_at([0.5, 0.5]) - 0.1).abs() < 1e-6);
        assert_eq!(m.cutoff_at([0.5, 0.5]), None);

        m.metallic_texture = Some(half.clone());
        m.roughness_texture = Some(half.clone());
        m.cutoff_texture = Some(half.clone());
        assert!((m.metallic_at([0.5, 0.5]) - 0.25).abs() < 1e-6);
        assert!((m.roughness_at([0.5, 0.5]) - 0.25).abs() < 1e-6);
        // A CO plate adds a cut-out even when the scalar cutoff was off.
        assert!((m.cutoff_at([0.5, 0.5]).unwrap() - 0.25).abs() < 1e-6);

        // The two BRDF entries disagree on the same material: `shade` reads the
        // scalars, `shade_at` reads the plates.
        let n = Vec3::Y;
        let v = Vec3::Y;
        let l = Vec3::Y;
        let scalar = shade(&m, [1.0; 4], n, v, l, [1.0, 1.0, 1.0]);
        let plate = shade_at(&m, [1.0; 4], [0.5, 0.5], n, v, l, [1.0, 1.0, 1.0]);
        assert!((plate[0] - scalar[0]).abs() > 1e-3);
    }

    #[test]
    fn a_colour_plate_replaces_the_neutralised_picker() {
        let plate = Arc::new(Image::filled(2, 2, [0.2, 0.4, 0.6, 1.0]));
        let m = PbrMaterial {
            base_color: [1.0, 1.0, 1.0, 1.0],
            base_color_texture: Some(plate),
            ..PbrMaterial::default()
        };
        let albedo = m.albedo_at([0.25, 0.75]);
        assert!((albedo[0] - 0.2).abs() < 1e-6);
        assert!((albedo[1] - 0.4).abs() < 1e-6);
        assert!((albedo[2] - 0.6).abs() < 1e-6);
        assert!((albedo[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn height_samples_a_black_and_white_plate() {
        let plate = Arc::new(Image::filled(2, 2, [1.0, 1.0, 1.0, 1.0]));
        let disp = Displacement {
            scale: 2.0,
            midlevel: 0.5,
            direction: DisplacementDirection::Normal,
            height_texture: Some(plate),
        };
        assert!((disp.height_at([0.25, 0.25]) - 1.0).abs() < 1e-6);
        assert!((disp.amount_at([0.25, 0.25]) - 1.0).abs() < 1e-6);
        assert!((disp.amount_at([0.75, 0.75]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn displacement_direction_options_round_trip() {
        for (i, dir) in [
            DisplacementDirection::Normal,
            DisplacementDirection::X,
            DisplacementDirection::Y,
            DisplacementDirection::Z,
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(DisplacementDirection::from_index(i), *dir);
            assert_eq!(DisplacementDirection::OPTIONS[i], dir.label());
        }
    }

    #[test]
    fn default_material_is_opaque_white() {
        let m = PbrMaterial::default();
        assert_eq!(m.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(m.albedo_at([0.3, 0.7]), m.base_color);
        assert!(m.alpha_cutoff.is_none());
    }

    #[test]
    fn a_metal_has_no_diffuse_term() {
        let m = PbrMaterial {
            metallic: 1.0,
            roughness: 0.3,
            base_color: [0.8, 0.8, 0.8, 1.0],
            ..PbrMaterial::default()
        };
        let n = Vec3::Y;
        let v = Vec3::new(0.0, 0.7, 0.7).normalized();
        let l = Vec3::new(0.0, 0.7, -0.7).normalized();
        // With the light behind the surface there is nothing to shade.
        let back = shade(&m, m.base_color, n, v, -l, [1.0, 1.0, 1.0]);
        assert_eq!(back[0], 0.0);
        let front = shade(&m, m.base_color, n, v, l, [1.0, 1.0, 1.0]);
        assert!(front[0] > 0.0, "a metal still has a specular lobe");
    }

    #[test]
    fn roughness_changes_the_specular_peak() {
        let smooth = PbrMaterial { roughness: 0.1, ..PbrMaterial::default() };
        let rough = PbrMaterial { roughness: 0.9, ..PbrMaterial::default() };
        let n = Vec3::Y;
        let v = Vec3::new(0.0, 1.0, 0.0);
        // At the mirror angle the GGX distribution is at its peak, where a
        // smooth surface is markedly brighter than a rough one.
        let l = Vec3::Y;
        let a = shade(&smooth, smooth.base_color, n, v, l, [1.0, 1.0, 1.0]);
        let b = shade(&rough, rough.base_color, n, v, l, [1.0, 1.0, 1.0]);
        assert!(a[0] > b[0], "a smoother surface has a tighter, brighter lobe");
    }

    #[test]
    fn an_unlit_surface_has_no_light_contribution() {
        let m = PbrMaterial::default();
        let c = shade(&m, m.base_color, Vec3::Y, Vec3::Y, -Vec3::Y, [0.0; 3]);
        assert_eq!(c[0], 0.0);
        assert_eq!(c[1], 0.0);
        assert_eq!(c[3], 1.0);
    }

    #[test]
    fn environment_diffuse_follows_albedo_and_metallic() {
        let dielectric = PbrMaterial::default();
        let lit = environment_diffuse(
            &dielectric,
            [0.0, 0.0],
            [0.5, 0.25, 1.0, 1.0],
            [2.0, 4.0, 6.0],
        );
        assert!((lit[0] - 1.0).abs() < 1e-6);
        assert!((lit[1] - 1.0).abs() < 1e-6);
        assert!((lit[2] - 6.0).abs() < 1e-6);

        let metal = PbrMaterial { metallic: 1.0, ..PbrMaterial::default() };
        let dark = environment_diffuse(&metal, [0.0, 0.0], [1.0; 4], [2.0, 4.0, 6.0]);
        assert_eq!(dark, [0.0, 0.0, 0.0], "metals have no diffuse response");
    }

    #[test]
    fn environment_specular_uses_metallic_fresnel_and_roughness() {
        let dielectric = PbrMaterial::default();
        let metal = PbrMaterial {
            metallic: 1.0,
            roughness: 0.1,
            base_color: [0.8, 0.4, 0.2, 1.0],
            ..PbrMaterial::default()
        };
        let n = Vec3::Y;
        let v = Vec3::Y;
        let radiance = [2.0, 2.0, 2.0];
        let d = environment_specular(
            &dielectric, [0.0, 0.0], [1.0; 4], n, v, radiance, 1.0,
        );
        let m = environment_specular(
            &metal, [0.0, 0.0], metal.base_color, n, v, radiance, 1.0,
        );
        assert!(d[0] < 0.1, "dielectrics keep the 4% dielectric F0: {d:?}");
        assert!(m[0] > d[0] * 5.0 && m[0] > m[2] * 2.0, "metals tint the reflection: {m:?}");

        let grazing = Vec3::new(0.0, 0.1, 0.995).normalized();
        let edge = environment_specular(
            &dielectric, [0.0, 0.0], [1.0; 4], n, grazing, radiance, 1.0,
        );
        assert!(edge[0] > d[0] * 2.0, "Fresnel rises at grazing angles: {edge:?}");

        let rough = PbrMaterial { roughness: 1.0, ..PbrMaterial::default() };
        let soft = environment_specular(
            &rough, [0.0, 0.0], [1.0; 4], n, v, radiance, 1.0,
        );
        assert!(soft[0] < d[0], "roughness loses specular energy: {soft:?}");
    }
}
