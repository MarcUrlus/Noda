//! Tangent-space normal maps generated from a height source.
//!
//! Behaviour follows the common browser normal-map generators: treat brightness
//! (or a selected channel) as height, estimate slopes with Sobel or Scharr,
//! encode the normal as RGB, and flip green for DirectX-style tangent space.
//! Everything is deterministic and runs on the CPU; no model or runtime is
//! needed, so this works for stills and every decoded movie frame.

use crate::engine::{linear_to_srgb, Image};
use rayon::prelude::*;

const EPS: f32 = 1.0e-6;

pub const NORMAL_METHOD_OPTIONS: &[&str] = &["Sobel", "Scharr"];
pub const NORMAL_SOURCE_OPTIONS: &[&str] =
    &["Luminance", "Red", "Green", "Blue", "Alpha", "Z Pass"];
pub const NORMAL_WRAP_OPTIONS: &[&str] = &["Clamp", "Repeat", "Mirror"];

/// Sidecar written by **Write Height to Z**. It is named `Height` rather than
/// `Z` because a normal map's source brightness is not necessarily a camera
/// depth: DepthMap's `Z` keeps its near-is-low convention untouched.
pub const HEIGHT_CHANNEL: &str = "Height";

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NormalParams {
    pub method: usize,
    pub source: usize,
    pub strength: f32,
    pub detail: f32,
    pub blur: f32,
    pub sharpen: f32,
    pub black: f32,
    pub white: f32,
    pub gamma: f32,
    pub invert_y: bool,
    pub invert_height: bool,
    pub wrap: usize,
    pub write_height: bool,
    pub mix: f32,
}

impl Default for NormalParams {
    fn default() -> Self {
        Self {
            method: 0,
            source: 0,
            strength: 1.5,
            detail: 1.0,
            blur: 0.5,
            sharpen: 0.0,
            black: 0.0,
            white: 1.0,
            gamma: 1.0,
            invert_y: false,
            invert_height: false,
            wrap: 0,
            write_height: false,
            mix: 1.0,
        }
    }
}

fn sampled_index(v: i32, size: usize, wrap: usize) -> usize {
    let n = size.max(1) as i32;
    match wrap {
        1 => v.rem_euclid(n) as usize,
        2 => {
            let period = 2 * n;
            let m = v.rem_euclid(period);
            if m < n {
                m as usize
            } else {
                (period - 1 - m) as usize
            }
        }
        _ => v.clamp(0, n - 1) as usize,
    }
}

/// Convert the selected image component into a 0..1 height plane.
///
/// RGB components are read in display space, matching how a photo viewer
/// presents the source and how browser generators treat "brightness". The
/// `Z Pass` source prefers a sidecar channel and falls back to luminance, the
/// same fallback Defocus uses for greyscale Z plates.
pub fn height_field(img: &Image, p: &NormalParams) -> Vec<f32> {
    let mut out: Vec<f32> = img
        .px
        .par_iter()
        .map(|&pixel| {
            let inv_a = if pixel[3] > EPS { 1.0 / pixel[3] } else { 1.0 };
            let straight = [
                (pixel[0] * inv_a).max(0.0),
                (pixel[1] * inv_a).max(0.0),
                (pixel[2] * inv_a).max(0.0),
            ];
            let srgb = [
                linear_to_srgb(straight[0]),
                linear_to_srgb(straight[1]),
                linear_to_srgb(straight[2]),
            ];
            let h = match p.source {
                1 => srgb[0],
                2 => srgb[1],
                3 => srgb[2],
                4 => pixel[3],
                5 => 0.0,
                _ => 0.2126 * srgb[0] + 0.7152 * srgb[1] + 0.0722 * srgb[2],
            };
            if h.is_finite() { h.clamp(0.0, 1.0) } else { 0.0 }
        })
        .collect();
    if p.source == 5 {
        if let Some(z) = img.channels.get("Z").or_else(|| img.channels.get("z")) {
            if z.len() == out.len() {
                out.par_iter_mut().zip(z.par_iter()).for_each(|(dst, src)| {
                    *dst = if src.is_finite() { src.clamp(0.0, 1.0) } else { 0.0 };
                });
            }
        }
    }

    let span = p.white - p.black;
    out.par_iter_mut().for_each(|h| {
        if span > EPS {
            *h = ((*h - p.black) / span).clamp(0.0, 1.0);
        } else {
            *h = 0.0;
        }
        *h = h.powf(p.gamma.max(0.01)).clamp(0.0, 1.0);
        if p.invert_height {
            *h = 1.0 - *h;
        }
    });

    let radius = p.blur.round().max(0.0) as usize;
    if radius > 0 {
        out = crate::engine::depth_map::box_blur(&out, img.w, img.h, radius.min(16));
    }
    if p.sharpen > 0.0 {
        let soft = crate::engine::depth_map::box_blur(&out, img.w, img.h, 1);
        out.par_iter_mut()
            .zip(soft.par_iter())
            .for_each(|(h, s)| {
                *h = (*h + p.sharpen * (*h - *s)).clamp(0.0, 1.0);
            });
    }
    out
}

/// Estimate horizontal and vertical slopes from a height plane.
///
/// Kernels are normalised so a linear ramp returns a slope of one regardless
/// of method. `gy` is positive when height increases toward lower image rows.
pub fn slopes(height: &[f32], w: usize, h: usize, method: usize, wrap: usize) -> (Vec<f32>, Vec<f32>) {
    let (kx, ky, denom) = if method == 1 {
        (
            [[-3.0f32, 0.0, 3.0], [-10.0, 0.0, 10.0], [-3.0, 0.0, 3.0]],
            [[-3.0f32, -10.0, -3.0], [0.0, 0.0, 0.0], [3.0, 10.0, 3.0]],
            32.0f32,
        )
    } else {
        (
            [[-1.0f32, 0.0, 1.0], [-2.0, 0.0, 2.0], [-1.0, 0.0, 1.0]],
            [[-1.0f32, -2.0, -1.0], [0.0, 0.0, 0.0], [1.0, 2.0, 1.0]],
            8.0f32,
        )
    };
    let mut gx = vec![0.0f32; w.saturating_mul(h)];
    let mut gy = vec![0.0f32; w.saturating_mul(h)];
    if w == 0 || h == 0 {
        return (gx, gy);
    }
    gx.par_chunks_mut(w)
        .zip(gy.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (gx_row, gy_row))| {
            for x in 0..w {
                let mut sx = 0.0f32;
                let mut sy = 0.0f32;
                for (j, dy) in [-1i32, 0, 1].iter().enumerate() {
                    let sy_idx = sampled_index(y as i32 + *dy, h, wrap);
                    for (i, dx) in [-1i32, 0, 1].iter().enumerate() {
                        let sx_idx = sampled_index(x as i32 + *dx, w, wrap);
                        let value = height[sy_idx * w + sx_idx];
                        sx += value * kx[j][i];
                        sy += value * ky[j][i];
                    }
                }
                gx_row[x] = sx / denom;
                gy_row[x] = sy / denom;
            }
        });
    (gx, gy)
}

/// Encode slopes as a tangent-space RGB normal map.
pub fn apply(
    img: &Image,
    height: &[f32],
    gx: &[f32],
    gy: &[f32],
    p: &NormalParams,
) -> Image {
    let mut out = img.clone();
    let scale = p.strength.max(0.0) * p.detail.max(0.0);
    let mix = p.mix.clamp(0.0, 1.0);
    out.px
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, pixel)| {
            let before = *pixel;
            let mut nx = -gx.get(i).copied().unwrap_or(0.0) * scale;
            let mut ny = -gy.get(i).copied().unwrap_or(0.0) * scale;
            if p.invert_y {
                ny = -ny;
            }
            let length = (nx * nx + ny * ny + 1.0).sqrt();
            nx /= length;
            ny /= length;
            let nz = 1.0 / length;
            let target = [
                nx * 0.5 + 0.5,
                ny * 0.5 + 0.5,
                nz * 0.5 + 0.5,
                1.0,
            ];
            for c in 0..4 {
                pixel[c] = before[c] + (target[c] - before[c]) * mix;
            }
        });
    if p.write_height && height.len() == img.w * img.h {
        out.channels
            .insert(HEIGHT_CHANNEL.to_string(), height.to_vec());
    }
    out
}

/// Convenience wrapper used by the renderer.
pub fn render(img: &Image, p: &NormalParams) -> Image {
    let height = height_field(img, p);
    let (gx, gy) = slopes(&height, img.w, img.h, p.method, p.wrap);
    apply(img, &height, &gx, &gy, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                // Store linear light that decodes back to `v` in sRGB.
                let v = x as f32 / (w - 1) as f32;
                img.px[y * w + x] = [crate::engine::srgb_to_linear(v), 0.0, 0.0, 1.0];
            }
        }
        img
    }

    #[test]
    fn flat_height_gives_a_neutral_normal() {
        let img = Image::filled(3, 3, [0.5, 0.5, 0.5, 1.0]);
        let out = render(&img, &NormalParams::default());
        for p in &out.px {
            assert!((p[0] - 0.5).abs() < 1.0e-5);
            assert!((p[1] - 0.5).abs() < 1.0e-5);
            assert!((p[2] - 1.0).abs() < 1.0e-5);
            assert_eq!(p[3], 1.0);
        }
    }

    #[test]
    fn horizontal_ramp_tilts_red_and_leaves_green_neutral() {
        let img = ramp(8, 4);
        let params = NormalParams {
            blur: 0.0,
            source: 1,
            strength: 1.0,
            ..NormalParams::default()
        };
        let out = render(&img, &params);
        let left = out.px[0];
        let right = out.px[7];
        // Height rises to the right, so the tangent-space normal tilts left:
        // negative X becomes a red channel below the neutral 0.5.
        assert!(left[0] < 0.49, "left edge should tilt left: {:?}", left);
        assert!(right[0] < 0.49, "right edge should tilt left: {:?}", right);
        assert!((left[1] - 0.5).abs() < 1.0e-4);
        assert!((right[1] - 0.5).abs() < 1.0e-4);
        assert!(left[2] > 0.5 && right[2] > 0.5);
    }

    #[test]
    fn invert_y_flips_only_the_green_channel() {
        let img = ramp(8, 4);
        let params = NormalParams {
            blur: 0.0,
            source: 0,
            ..NormalParams::default()
        };
        let normal = render(&img, &params);
        let mut directx = params;
        directx.invert_y = true;
        let flipped = render(&img, &directx);
        for (a, b) in normal.px.iter().zip(flipped.px.iter()) {
            assert!((a[0] - b[0]).abs() < 1.0e-6);
            assert!((a[1] + b[1] - 1.0).abs() < 1.0e-6);
            assert!((a[2] - b[2]).abs() < 1.0e-6);
        }
    }

    #[test]
    fn sobel_and_scharr_agree_on_a_linear_ramp() {
        let img = ramp(16, 4);
        let height = height_field(&img, &NormalParams {
            blur: 0.0,
            ..NormalParams::default()
        });
        let (sx, sy) = slopes(&height, 16, 4, 0, 0);
        let (cx, cy) = slopes(&height, 16, 4, 1, 0);
        for i in 3..13 {
            assert!((sx[i] - cx[i]).abs() < 1.0e-4, "gx {} {} {}", i, sx[i], cx[i]);
            assert!((sy[i] - cy[i]).abs() < 1.0e-4, "gy {} {} {}", i, sy[i], cy[i]);
        }
    }

    #[test]
    fn levels_and_invert_height_reshape_the_source() {
        let img = Image::filled(2, 2, [0.5, 0.5, 0.5, 1.0]);
        let base = linear_to_srgb(0.5);
        let flat = height_field(&img, &NormalParams::default());
        assert!((flat[0] - base).abs() < 1.0e-4);
        let lifted = height_field(&img, &NormalParams {
            black: base,
            ..NormalParams::default()
        });
        assert!(lifted[0] < 1.0e-4);
        let inverted = height_field(&img, &NormalParams {
            invert_height: true,
            ..NormalParams::default()
        });
        assert!((inverted[0] - (1.0 - base)).abs() < 1.0e-4);
    }

    #[test]
    fn z_pass_source_prefers_a_sidecar_channel() {
        let mut img = Image::filled(2, 2, [1.0, 1.0, 1.0, 1.0]);
        img.channels.insert("Z".into(), vec![0.0, 0.25, 0.5, 0.75]);
        let height = height_field(&img, &NormalParams {
            source: 5,
            blur: 0.0,
            ..NormalParams::default()
        });
        assert_eq!(height, vec![0.0, 0.25, 0.5, 0.75]);
    }

    #[test]
    fn repeat_wrap_keeps_edges_seamless() {
        let img = ramp(8, 4);
        let params = NormalParams {
            blur: 0.0,
            source: 1,
            wrap: 1,
            ..NormalParams::default()
        };
        let out = render(&img, &params);
        assert!((out.px[0][0] - out.px[7][0]).abs() < 0.02);
    }

    #[test]
    fn height_sidecar_is_optional() {
        let img = ramp(8, 4);
        let with = render(&img, &NormalParams {
            write_height: true,
            ..NormalParams::default()
        });
        assert!(with.channels.contains_key(HEIGHT_CHANNEL));
        let without = render(&img, &NormalParams::default());
        assert!(!without.channels.contains_key(HEIGHT_CHANNEL));
    }
}
