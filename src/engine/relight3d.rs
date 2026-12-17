//! Nuke-style relighting from 3D AOVs.
//!
//! The node takes a beauty/albedo plate, a camera, and the usual Normal / Z /
//! Position passes. All lighting happens in world space on the CPU so it is
//! deterministic and available on every build. Unlike `Relight2D`, the light
//! direction comes from real 3D light positions, not a dot dragged on the
//! image border.

use rayon::prelude::*;

use crate::engine::ops;
use crate::engine::scene::{Camera, Projection, Vec3};
use crate::engine::Image;
use crate::model::Node;

pub const NORMAL_SPACE_OPTIONS: &[&str] =
    &["World Signed", "World 0-1", "Tangent 0-1"];
pub const POSITION_SPACE_OPTIONS: &[&str] = &["World Signed", "World 0-1"];
pub const DEPTH_UNIT_OPTIONS: &[&str] = &["World Units", "Normalised 0-1"];
pub const LIGHT_TYPE_OPTIONS: &[&str] = &["Point", "Directional"];
pub const OUTPUT_MODE_OPTIONS: &[&str] = &["Replace", "Add"];
pub const RELIGHT3D_LIGHT_COUNT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelightLight {
    pub enabled: bool,
    pub directional: bool,
    pub position: Vec3,
    pub travel: Vec3,
    pub colour: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
}

impl Default for RelightLight {
    fn default() -> Self {
        Self {
            enabled: false,
            directional: false,
            position: Vec3::ZERO,
            travel: Vec3::new(0.0, 0.0, -1.0),
            colour: [1.0, 1.0, 1.0],
            intensity: 1.0,
            radius: 10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelightParams {
    pub camera: Camera,
    pub aspect: f32,
    /// 0: world signed, 1: world 0..1, 2: tangent 0..1.
    pub normal_space: usize,
    pub directx: bool,
    pub normal_strength: f32,
    /// 0: world signed, 1: world 0..1.
    pub position_space: usize,
    pub depth_source: usize,
    pub depth_normalised: bool,
    pub depth_far: f32,
    pub lights: [RelightLight; RELIGHT3D_LIGHT_COUNT],
    pub ambient: [f32; 3],
    pub use_image_albedo: bool,
    pub diffuse: f32,
    pub specular: f32,
    pub roughness: f32,
    pub add_mode: bool,
    pub mix: f32,
}

impl Default for RelightParams {
    fn default() -> Self {
        let mut lights = [RelightLight::default(); RELIGHT3D_LIGHT_COUNT];
        lights[0] = RelightLight {
            enabled: true,
            position: Vec3::new(3.0, 2.0, 5.0),
            colour: [1.0, 0.95, 0.88],
            intensity: 1.2,
            ..RelightLight::default()
        };
        Self {
            camera: Camera::default(),
            aspect: 1.0,
            normal_space: 0,
            directx: false,
            normal_strength: 1.0,
            position_space: 0,
            depth_source: crate::engine::DEPTH_SOURCE_Z_PASS,
            depth_normalised: false,
            depth_far: 10_000.0,
            lights,
            ambient: [0.02, 0.02, 0.025],
            use_image_albedo: true,
            diffuse: 1.0,
            specular: 0.3,
            roughness: 0.25,
            add_mode: false,
            mix: 1.0,
        }
    }
}

fn light_from_node(n: &Node, index: usize) -> RelightLight {
    let k = index + 1;
    let colour = n.c(&format!("light{k}_color"));
    RelightLight {
        enabled: n.b(&format!("light{k}_enable")),
        directional: n.e(&format!("light{k}_type")) == 1,
        position: Vec3::new(
            n.f(&format!("light{k}_x")),
            n.f(&format!("light{k}_y")),
            n.f(&format!("light{k}_z")),
        ),
        travel: Vec3::new(
            n.f(&format!("light{k}_dx")),
            n.f(&format!("light{k}_dy")),
            n.f(&format!("light{k}_dz")),
        ),
        colour: [colour[0], colour[1], colour[2]],
        intensity: n.f(&format!("light{k}_intensity")),
        radius: n.f(&format!("light{k}_radius")),
    }
}

/// Build the CPU shading parameters from an evaluated node and its resolved camera.
pub fn params_from_node(n: &Node, camera: Camera, aspect: f32) -> RelightParams {
    let ambient = n.c("ambient");
    let mut lights = [RelightLight::default(); RELIGHT3D_LIGHT_COUNT];
    for (i, light) in lights.iter_mut().enumerate() {
        *light = light_from_node(n, i);
    }
    RelightParams {
        camera,
        aspect: if aspect.is_finite() && aspect > 1e-5 { aspect } else { 1.0 },
        normal_space: n.e("normal_space"),
        directx: n.b("invert_y"),
        normal_strength: n.f("normal_strength"),
        position_space: n.e("position_space"),
        depth_source: n.e("depth_source"),
        depth_normalised: n.e("depth_space") == 1,
        depth_far: n.f("depth_far").max(1e-3),
        lights,
        ambient: [ambient[0], ambient[1], ambient[2]],
        use_image_albedo: n.b("use_image_albedo"),
        diffuse: n.f("diffuse"),
        specular: n.f("specular"),
        roughness: n.f("roughness").clamp(0.01, 1.0),
        add_mode: n.e("output_mode") == 1,
        mix: n.f("mix"),
    }
}

fn sample(img: &Image, x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    if img.w == 0 || img.h == 0 {
        return [0.0; 4];
    }
    let sx = (x * img.w / w.max(1)).min(img.w - 1);
    let sy = (y * img.h / h.max(1)).min(img.h - 1);
    img.px[sy * img.w + sx]
}

fn decode_unit(v: [f32; 3], zero_one: bool) -> Vec3 {
    if zero_one {
        Vec3::new(v[0] * 2.0 - 1.0, v[1] * 2.0 - 1.0, v[2] * 2.0 - 1.0)
    } else {
        Vec3::new(v[0], v[1], v[2])
    }
}

fn decode_normal(px: [f32; 4], p: &RelightParams) -> (Vec3, f32) {
    let zero_one = p.normal_space != 0;
    let mut n = decode_unit([px[0], px[1], px[2]], zero_one);
    if p.normal_space == 2 && p.directx {
        n.y = -n.y;
    }
    let strength = p.normal_strength.clamp(0.0, 2.0);
    n = Vec3::new(
        n.x * strength,
        n.y * strength,
        n.z * strength + (1.0 - strength),
    );
    let coverage = if px[3] > 1e-6 || px[0].abs() + px[1].abs() + px[2].abs() > 1e-6 {
        px[3].clamp(0.0, 1.0)
    } else {
        0.0
    };
    (n.normalized(), coverage)
}

fn camera_ray(camera: &Camera, aspect: f32, x: usize, y: usize, w: usize, h: usize) -> (Vec3, Vec3) {
    let (right, up, forward) = camera.basis();
    let nx = ((x as f32 + 0.5) / w as f32) * 2.0 - 1.0;
    let ny = 1.0 - ((y as f32 + 0.5) / h as f32) * 2.0;
    if camera.projection == Projection::Orthographic {
        let half_h = camera.ortho_height.max(1e-4) * 0.5;
        let half_w = half_h * aspect;
        (
            camera.position() + right * nx * half_w + up * ny * half_h,
            forward,
        )
    } else {
        let focal = camera.focal.max(1e-3);
        let aperture = camera.aperture.max(1e-3);
        let tan_x = aperture / (2.0 * focal);
        let tan_y = tan_x / aspect;
        (
            camera.position(),
            (forward + right * nx * tan_x + up * ny * tan_y).normalized(),
        )
    }
}

fn depth_from_plate(
    z: Option<&Image>,
    p: &RelightParams,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> (f32, f32) {
    let Some(zimg) = z else {
        return (1.0, 1.0);
    };
    let sx = (x * zimg.w / w.max(1)).min(zimg.w.saturating_sub(1));
    let sy = (y * zimg.h / h.max(1)).min(zimg.h.saturating_sub(1));
    let mut depth = ops::depth_value(zimg, p.depth_source, sx, sy);
    if !depth.is_finite() || depth < 0.0 {
        depth = p.depth_far;
    }
    if p.depth_normalised {
        depth *= p.depth_far;
    }
    if depth <= 1e-6 {
        depth = 1.0;
    }
    let px = sample(zimg, x, y, w, h);
    let coverage = if px[3] > 1e-6 || px[0].abs() + px[1].abs() + px[2].abs() > 1e-6 {
        px[3].clamp(0.0, 1.0)
    } else {
        1.0
    };
    (depth, coverage)
}

/// Relight `image` with world-space lights. Missing passes degrade gracefully:
/// no Normal means a flat surface, no Position is reconstructed from Z and the
/// camera, and no Z uses one world unit.
pub fn render(
    image: &Image,
    normal: Option<&Image>,
    z: Option<&Image>,
    position: Option<&Image>,
    p: &RelightParams,
) -> Image {
    let mut out = image.clone();
    let w = image.w.max(1);
    let h = image.h.max(1);
    let mix = p.mix.clamp(0.0, 1.0);
    let shininess = (2.0 / (p.roughness * p.roughness) - 2.0).clamp(1.0, 512.0);
    let flat_normal = Vec3::new(0.0, 0.0, 1.0);

    out.px
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, pixel)| {
            let x = i % w;
            let y = i / w;
            let base = *pixel;

            let (mut n, normal_cov) = match normal {
                Some(img) => decode_normal(sample(img, x, y, w, h), p),
                None => (flat_normal, 1.0),
            };

            let (depth, z_cov) = depth_from_plate(z, p, x, y, w, h);
            let (ray_origin, ray_dir) = camera_ray(&p.camera, p.aspect, x, y, w, h);
            let (surface, position_cov) = match position {
                Some(img) => {
                    let px = sample(img, x, y, w, h);
                    let cov = if px[3] > 1e-6
                        || px[0].abs() + px[1].abs() + px[2].abs() > 1e-6
                    {
                        px[3].clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    (
                        decode_unit([px[0], px[1], px[2]], p.position_space == 1),
                        cov,
                    )
                }
                None => (ray_origin + ray_dir * depth, z_cov),
            };

            let camera_pos = p.camera.position();
            let mut view = camera_pos - surface;
            if view.length_squared() <= 1e-12 {
                view = -ray_dir;
            }
            let view = view.normalized();
            if n.dot(view) < 0.0 {
                let mut corrected = n - view * n.dot(view);
                if corrected.length_squared() <= 1e-12 {
                    corrected = view;
                }
                n = corrected.normalized();
            }

            let albedo = if p.use_image_albedo {
                Vec3::new(
                    base[0].clamp(0.0, 16.0),
                    base[1].clamp(0.0, 16.0),
                    base[2].clamp(0.0, 16.0),
                )
            } else {
                Vec3::ONE
            };

            let mut lit = Vec3::new(
                p.ambient[0] * albedo.x,
                p.ambient[1] * albedo.y,
                p.ambient[2] * albedo.z,
            );
            let diffuse = p.diffuse.max(0.0);
            let specular = p.specular.max(0.0);

            for light in p.lights.iter().copied() {
                if !light.enabled || light.intensity <= 0.0 {
                    continue;
                }
                let (l, attenuation) = if light.directional {
                    let direction = light.travel.normalized();
                    (-direction, 1.0)
                } else {
                    let delta = light.position - surface;
                    let distance = delta.length();
                    let l = delta.normalized();
                    let attenuation = if light.radius > 1e-6 {
                        let ratio = distance / light.radius;
                        1.0 / (1.0 + ratio * ratio)
                    } else {
                        1.0
                    };
                    (l, attenuation)
                };
                let ndl = n.dot(l).max(0.0);
                if ndl <= 0.0 {
                    continue;
                }
                let energy = light.intensity * attenuation * ndl;
                lit.x += albedo.x * light.colour[0] * energy * diffuse;
                lit.y += albedo.y * light.colour[1] * energy * diffuse;
                lit.z += albedo.z * light.colour[2] * energy * diffuse;

                if specular > 0.0 {
                    let half = (l + view).normalized();
                    let spec = n.dot(half).max(0.0).powf(shininess) * specular;
                    let s = spec * light.intensity * attenuation * ndl;
                    lit.x += light.colour[0] * s;
                    lit.y += light.colour[1] * s;
                    lit.z += light.colour[2] * s;
                }
            }

            let coverage = base[3].clamp(0.0, 1.0)
                * normal_cov.max(position_cov).clamp(0.0, 1.0);
            let lit_rgb = [lit.x, lit.y, lit.z];
            for channel in 0..3 {
                let target = if p.add_mode {
                    base[channel] + lit_rgb[channel]
                } else {
                    lit_rgb[channel]
                };
                let target = if target.is_finite() {
                    target.clamp(0.0, 1e6)
                } else {
                    base[channel]
                };
                pixel[channel] = base[channel] + (target - base[channel]) * mix * coverage;
            }
            pixel[3] = base[3];
        });

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_pixel(rgb: [f32; 3]) -> Image {
        Image::filled(1, 1, [rgb[0], rgb[1], rgb[2], 1.0])
    }

    fn front_camera() -> Camera {
        Camera {
            translate: Vec3::new(0.0, 0.0, 5.0),
            ..Camera::default()
        }
    }

    #[test]
    fn world_signed_normals_drive_diffuse_lighting() {
        let beauty = one_pixel([0.4, 0.4, 0.4]);
        let position = Image::filled(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let lit_normal = Image::filled(1, 1, [1.0, 0.0, 0.0, 1.0]);
        let dark_normal = Image::filled(1, 1, [-1.0, 0.0, 0.0, 1.0]);
        let mut params = RelightParams {
            camera: front_camera(),
            ..RelightParams::default()
        };
        params.lights[0].position = Vec3::new(5.0, 0.0, 0.0);
        params.lights[0].radius = 0.0;
        params.specular = 0.0;

        let lit = render(&beauty, Some(&lit_normal), None, Some(&position), &params);
        let dark = render(&beauty, Some(&dark_normal), None, Some(&position), &params);
        assert!(lit.px[0][0] > dark.px[0][0] + 0.1);
    }

    #[test]
    fn a_missing_position_pass_is_reconstructed_from_the_camera_and_z() {
        let beauty = one_pixel([0.5, 0.5, 0.5]);
        let normal = Image::filled(1, 1, [0.0, 0.0, 1.0, 1.0]);
        let z = Image::filled(1, 1, [5.0, 5.0, 5.0, 1.0]);
        let params = RelightParams {
            camera: front_camera(),
            specular: 0.0,
            ..RelightParams::default()
        };
        let out = render(&beauty, Some(&normal), Some(&z), None, &params);
        assert!(out.px[0][0].is_finite());
        assert!(out.px[0][0] > 0.0);
    }

    #[test]
    fn an_unlit_surface_falls_back_to_ambient() {
        let beauty = one_pixel([0.5, 0.4, 0.3]);
        let normal = Image::filled(1, 1, [-1.0, 0.0, 0.0, 1.0]);
        let position = Image::filled(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let params = RelightParams {
            camera: front_camera(),
            ambient: [0.1, 0.2, 0.3],
            diffuse: 2.0,
            specular: 0.0,
            ..RelightParams::default()
        };
        let out = render(&beauty, Some(&normal), None, Some(&position), &params);
        assert!((out.px[0][0] - 0.05).abs() < 1e-5);
        assert!((out.px[0][1] - 0.08).abs() < 1e-5);
        assert!((out.px[0][2] - 0.09).abs() < 1e-5);
    }

    #[test]
    fn add_mode_keeps_the_original_beauty_as_a_base() {
        let beauty = one_pixel([0.2, 0.2, 0.2]);
        let normal = Image::filled(1, 1, [-1.0, 0.0, 0.0, 1.0]);
        let position = Image::filled(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let replace = RelightParams {
            camera: front_camera(),
            ambient: [0.0, 0.0, 0.0],
            specular: 0.0,
            add_mode: false,
            ..RelightParams::default()
        };
        let add = RelightParams {
            add_mode: true,
            ..replace
        };
        let a = render(&beauty, Some(&normal), None, Some(&position), &replace);
        let b = render(&beauty, Some(&normal), None, Some(&position), &add);
        assert_eq!(a.px[0][0], 0.0);
        assert!(b.px[0][0] >= 0.2);
    }
}
