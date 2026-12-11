//! Lightweight 2D relighting for the native Relight2D node.
//!
//! A normal plate supplies surface orientation, a depth plate supplies a
//! cheap near/far weighting, and a light positioned on the image border
//! supplies direction. The result is deliberately not a physical relight: it
//! only adds a controllable exposure-like lift and falloff to the beauty
//! plate, which is enough for a subtle in-comp effect while staying fully
//! CPU-only and deterministic.

use crate::engine::{ops, Image};
use rayon::prelude::*;

const EPS: f32 = 1.0e-6;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RelightParams {
    /// Normalised image position of the light. It is snapped to the border.
    pub light_x: f32,
    pub light_y: f32,
    /// Distance of the light in front of the image plane.
    pub light_height: f32,
    pub light_color: [f32; 4],
    pub diffuse: f32,
    /// Exposure in stops, applied to the signed relight amount.
    pub exposure: f32,
    pub specular: f32,
    pub shininess: f32,
    /// True when the connected normal plate uses DirectX green convention.
    pub directx: bool,
    pub normal_strength: f32,
    pub depth_source: usize,
    pub depth_influence: f32,
    pub mix: f32,
}

impl Default for RelightParams {
    fn default() -> Self {
        Self {
            light_x: 1.0,
            light_y: 0.62,
            light_height: 0.55,
            light_color: [1.0, 0.88, 0.74, 1.0],
            diffuse: 0.65,
            exposure: 0.5,
            specular: 0.08,
            shininess: 24.0,
            directx: false,
            normal_strength: 1.0,
            depth_source: crate::engine::DEPTH_SOURCE_Z_PASS,
            depth_influence: 0.35,
            mix: 1.0,
        }
    }
}

/// Keep the light on the nearest image edge. The viewer drag and the renderer
/// both call this, so typed or scripted values behave like the visible gizmo.
pub fn snap_to_border(x: f32, y: f32) -> [f32; 2] {
    let x = x.clamp(0.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let mut best = x;
    let mut out = [0.0, y];
    if 1.0 - x < best {
        best = 1.0 - x;
        out = [1.0, y];
    }
    if y < best {
        best = y;
        out = [x, 0.0];
    }
    if 1.0 - y < best {
        out = [x, 1.0];
    }
    out
}

fn sample(img: &Image, x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    let sx = (x * img.w / w.max(1)).min(img.w - 1);
    let sy = (y * img.h / h.max(1)).min(img.h - 1);
    img.px[sy * img.w + sx]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len <= EPS {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Decode a tangent-space normal plate into screen-oriented coordinates.
/// NormalMap writes OpenGL/Blender green by default; DirectX plates flip it.
fn decode_normal(px: [f32; 4], directx: bool, strength: f32) -> [f32; 3] {
    let flat = px[3] <= EPS && px[0] <= EPS && px[1] <= EPS && px[2] <= EPS;
    if flat {
        return [0.0, 0.0, 1.0];
    }
    let encoded_y = px[1] * 2.0 - 1.0;
    let y = if directx { encoded_y } else { -encoded_y };
    unit([
        (px[0] * 2.0 - 1.0) * strength,
        y * strength,
        (px[2] * 2.0 - 1.0).max(0.0),
    ])
}

/// Relight `beauty` with optional normal and depth passes.
///
/// Missing normal input means a flat surface, so the node becomes an exposure
/// control. Missing depth input falls back to the beauty's own channels, which
/// lets a DepthMap `Z` sidecar travel on the beauty plate.
pub fn render(
    beauty: &Image,
    normal: Option<&Image>,
    z: Option<&Image>,
    p: &RelightParams,
) -> Image {
    let mut out = beauty.clone();
    let w = beauty.w.max(1);
    let h = beauty.h.max(1);
    let [lx, ly] = snap_to_border(p.light_x, p.light_y);
    let light_x = lx * 2.0 - 1.0;
    let light_y = ly * 2.0 - 1.0;
    let light_z = p.light_height.max(0.05);
    let mix = p.mix.clamp(0.0, 1.0);
    let diffuse = p.diffuse.max(0.0);
    let specular = p.specular.max(0.0);
    let shininess = p.shininess.max(1.0);
    let depth_weight = p.depth_influence.clamp(0.0, 1.0);
    let zimg = z.unwrap_or(beauty);

    out.px
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, pixel)| {
            let x = i % w;
            let y = i / w;
            let sx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let sy = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
            let light = unit([light_x - sx, light_y - sy, light_z]);

            let normal_px = normal
                .map(|img| sample(img, x, y, w, h))
                .unwrap_or([0.5, 0.5, 1.0, 1.0]);
            let n = decode_normal(normal_px, p.directx, p.normal_strength.max(0.0));

            let depth = ops::depth_value(
                zimg,
                p.depth_source,
                (x * zimg.w / w).min(zimg.w - 1),
                (y * zimg.h / h).min(zimg.h - 1),
            );
            let depth = if depth.is_finite() {
                depth.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let atten = 1.0 - depth_weight * depth;

            // Compare against a flat surface under the same light. That keeps
            // neutral normals untouched and limits the node to a lift/falloff
            // effect rather than a full re-render of the scene.
            let ndotl = dot(n, light).max(0.0);
            let signed = (ndotl - light[2].max(0.0)) * atten;

            let mut half = [light[0], light[1], light[2] + 1.0];
            if specular > EPS {
                half = unit(half);
            }
            let spec = if specular > EPS {
                let facing = dot(n, half).max(0.0).powf(shininess);
                let flat_facing = half[2].max(0.0).powf(shininess);
                (facing - flat_facing).max(0.0) * specular * atten
            } else {
                0.0
            };

            for c in 0..3 {
                let tint = p.light_color[c].clamp(0.0, 4.0);
                let amount = if signed >= 0.0 {
                    signed * tint
                } else {
                    signed
                };
                let mut gain = 1.0 + diffuse * amount;
                gain *= 2.0f32.powf(p.exposure * amount);
                gain += spec * tint;
                if !gain.is_finite() {
                    gain = 1.0;
                }
                let gain = gain.clamp(0.0, 8.0);
                let relit = pixel[c] * gain;
                pixel[c] += (relit - pixel[c]) * mix;
            }
        });

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DEPTH_SOURCE_Z_PASS;

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter()
            .zip(b.iter())
            .all(|(x, y)| (x - y).abs() < 1.0e-5)
    }

    #[test]
    fn light_snaps_to_the_nearest_image_border() {
        assert_eq!(snap_to_border(1.2, 0.3), [1.0, 0.3]);
        assert_eq!(snap_to_border(0.4, -0.1), [0.4, 0.0]);
        assert_eq!(snap_to_border(0.9, 0.8), [1.0, 0.8]);
        assert_eq!(snap_to_border(-0.2, 0.1), [0.0, 0.1]);
    }

    #[test]
    fn a_flat_normal_is_unchanged_even_with_an_extreme_light() {
        let beauty = Image::filled(2, 2, [0.3, 0.4, 0.5, 1.0]);
        let normal = Image::filled(2, 2, [0.5, 0.5, 1.0, 1.0]);
        let params = RelightParams {
            diffuse: 2.0,
            exposure: 4.0,
            specular: 1.0,
            ..RelightParams::default()
        };
        let out = render(&beauty, Some(&normal), None, &params);
        for px in &out.px {
            assert!(near(*px, [0.3, 0.4, 0.5, 1.0]), "{px:?}");
        }
    }

    #[test]
    fn a_normal_facing_the_border_light_brightens() {
        let beauty = Image::filled(2, 1, [0.25, 0.25, 0.25, 1.0]);
        let mut normal = Image::filled(2, 1, [0.5, 0.5, 1.0, 1.0]);
        normal.px[1] = [1.0, 0.5, 0.5, 1.0];
        let params = RelightParams {
            light_y: 0.5,
            light_height: 0.05,
            exposure: 0.0,
            specular: 0.0,
            depth_influence: 0.0,
            ..RelightParams::default()
        };
        let out = render(&beauty, Some(&normal), None, &params);
        assert!(out.px[1][0] > out.px[0][0] + 0.01);
    }

    #[test]
    fn nearer_depth_receives_more_of_the_relight() {
        let beauty = Image::filled(1, 1, [0.4, 0.4, 0.4, 1.0]);
        let normal = Image::filled(1, 1, [1.0, 0.5, 0.5, 1.0]);
        let mut near_z = beauty.clone();
        near_z.channels.insert("Z".into(), vec![0.1]);
        let mut far_z = beauty.clone();
        far_z.channels.insert("Z".into(), vec![0.9]);
        let params = RelightParams {
            depth_source: DEPTH_SOURCE_Z_PASS,
            depth_influence: 1.0,
            exposure: 0.0,
            specular: 0.0,
            ..RelightParams::default()
        };
        let near_out = render(&beauty, Some(&normal), Some(&near_z), &params);
        let far_out = render(&beauty, Some(&normal), Some(&far_z), &params);
        assert!(near_out.px[0][0] > far_out.px[0][0] + 0.01);
    }
}
