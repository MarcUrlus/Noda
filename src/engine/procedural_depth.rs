//! Model-free relative depth cues for the native DepthMap node.
//!
//! This module is intentionally independent of ONNX, external runtimes and
//! environment variables. It derives a relative-depth plate from image cues
//! only: upper-left shading, local focus, or block motion parallax. The
//! renderer applies the shared invert/normalize/smooth presentation step, so
//! every provider produces the same kind of scalar plane.

use crate::engine::{depth_map::box_blur, Image};
use rayon::prelude::*;

/// User-visible procedural depth cues. `Landscape` is appended so saved
/// indices 0..=2 keep their historical meanings.
pub const PROCEDURAL_METHOD_OPTIONS: &[&str] =
    &["Shading", "Focus", "Motion", "Landscape"];
pub const METHOD_SHADING: usize = 0;
pub const METHOD_FOCUS: usize = 1;
pub const METHOD_MOTION: usize = 2;
pub const METHOD_LANDSCAPE: usize = 3;

/// Inputs that affect the procedural estimate itself.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ProceduralParams {
    pub method: usize,
    pub detail: f32,
}

impl Default for ProceduralParams {
    fn default() -> Self {
        Self {
            method: METHOD_SHADING,
            detail: 0.5,
        }
    }
}

fn safe_detail(detail: f32) -> f32 {
    if detail.is_finite() {
        detail.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Luminance of the unpremultiplied source. Transparent pixels stay at zero so
/// they never influence a depth score.
fn luminance(img: &Image) -> Vec<f32> {
    let len = img.w.saturating_mul(img.h);
    let mut out = vec![0.0f32; len];
    out.par_iter_mut()
        .zip(img.px.par_iter().take(len))
        .for_each(|(dst, px)| {
            let a = px[3].max(0.0);
            if a <= 1.0e-6 {
                return;
            }
            let inv = if a > 0.0 { 1.0 / a } else { 0.0 };
            let r = (px[0] * inv).clamp(0.0, 1.0);
            let g = (px[1] * inv).clamp(0.0, 1.0);
            let b = (px[2] * inv).clamp(0.0, 1.0);
            let v = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            *dst = if v.is_finite() { v } else { 0.0 };
        });
    out
}

fn shading_radius(w: usize, h: usize, detail: f32) -> usize {
    let base = w.min(h) as f32 * (0.012 + 0.055 * detail);
    base.round().max(1.0).min(32.0) as usize
}

fn focus_radius(w: usize, h: usize, detail: f32) -> usize {
    let base = w.min(h) as f32 * (0.025 + 0.075 * detail);
    base.round().max(2.0).min(48.0) as usize
}

/// Broad upper-left light plus a smaller local-detail term.
fn shading(lum: &[f32], w: usize, h: usize, detail: f32) -> Vec<f32> {
    let smooth = box_blur(lum, w, h, shading_radius(w, h, detail));
    let mut out = vec![0.0f32; lum.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let ym = y.saturating_sub(1) * w;
        let yp = (y + 1).min(h - 1) * w;
        for (x, dst) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(w - 1);
            let gx = smooth[y * w + xp] - smooth[y * w + xm];
            let gy = smooth[yp + x] - smooth[ym + x];
            let local = (lum[i] - smooth[i]).abs();
            *dst = -(gx + gy) * 0.5 + local * 0.35;
        }
    });
    out
}

/// Local high-pass energy: sharp detail reads as nearer than soft detail.
fn focus(lum: &[f32], w: usize, h: usize, detail: f32) -> Vec<f32> {
    let broad = box_blur(lum, w, h, focus_radius(w, h, detail));
    let mut high = vec![0.0f32; lum.len()];
    high.par_iter_mut()
        .zip(lum.par_iter())
        .zip(broad.par_iter())
        .for_each(|((dst, v), base)| {
            *dst = (*v - *base).abs();
        });
    box_blur(&high, w, h, 1)
}

fn downsample(src: &[f32], w: usize, h: usize, max_dim: usize) -> (Vec<f32>, usize, usize) {
    let scale = (max_dim as f32 / w.max(h).max(1) as f32).min(1.0);
    let dw = ((w as f32 * scale).round() as usize).max(1).min(w);
    let dh = ((h as f32 * scale).round() as usize).max(1).min(h);
    let mut out = vec![0.0f32; dw * dh];
    for y in 0..dh {
        let sy0 = y * h / dh;
        let sy1 = ((y + 1) * h / dh).max(sy0 + 1).min(h);
        for x in 0..dw {
            let sx0 = x * w / dw;
            let sx1 = ((x + 1) * w / dw).max(sx0 + 1).min(w);
            let mut sum = 0.0f64;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    sum += src[sy * w + sx] as f64;
                }
            }
            out[y * dw + x] = (sum / ((sy1 - sy0) * (sx1 - sx0)) as f64) as f32;
        }
    }
    (out, dw, dh)
}

fn bilinear(src: &[f32], sw: usize, sh: usize, x: f32, y: f32) -> f32 {
    if sw == 0 || sh == 0 || src.is_empty() {
        return 0.0;
    }
    let x = x.clamp(0.0, (sw - 1) as f32);
    let y = y.clamp(0.0, (sh - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let top = src[y0 * sw + x0] * (1.0 - fx) + src[y0 * sw + x1] * fx;
    let bottom = src[y1 * sw + x0] * (1.0 - fx) + src[y1 * sw + x1] * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Block-match parallax against one neighbouring frame. Work happens on a
/// downsampled copy so the search stays bounded on large footage.
fn motion(
    current: &[f32],
    neighbour: &[f32],
    w: usize,
    h: usize,
    detail: f32,
) -> Vec<f32> {
    let (cur, dw, dh) = downsample(current, w, h, 512);
    let (prev, pw, ph) = downsample(neighbour, w, h, 512);
    if dw != pw || dh != ph {
        return shading(current, w, h, detail);
    }
    let step = 4usize;
    let search = (2.0 + 10.0 * detail).round().max(2.0).min(12.0) as i32;
    let bw = dw.div_ceil(step);
    let bh = dh.div_ceil(step);
    let mut blocks = vec![0.0f32; bw * bh];
    blocks
        .par_chunks_mut(bw)
        .enumerate()
        .for_each(|(by, row)| {
            let y0 = by * step;
            let y1 = (y0 + step).min(dh);
            for (bx, dst) in row.iter_mut().enumerate() {
                let x0 = bx * step;
                let x1 = (x0 + step).min(dw);
                let mut best = f32::INFINITY;
                let mut best_disp = 0.0f32;
                for dy in -search..=search {
                    for dx in -search..=search {
                        let mut ssd = 0.0f64;
                        let mut count = 0usize;
                        for y in y0..y1 {
                            let ny = y as i32 + dy;
                            if ny < 0 || ny >= ph as i32 {
                                continue;
                            }
                            for x in x0..x1 {
                                let nx = x as i32 + dx;
                                if nx < 0 || nx >= pw as i32 {
                                    continue;
                                }
                                let d =
                                    cur[y * dw + x] - prev[ny as usize * pw + nx as usize];
                                ssd += d as f64 * d as f64;
                                count += 1;
                            }
                        }
                        if count == 0 {
                            continue;
                        }
                        let mean = ssd / count as f64;
                        let disp = ((dx * dx + dy * dy) as f32).sqrt();
                        // On a flat tie, keep the smallest displacement.
                        // Picking the first searched offset would mark static
                        // backgrounds as fast-moving.
                        if mean < best as f64 - 1.0e-9
                            || ((mean - best as f64).abs() <= 1.0e-9 && disp < best_disp)
                        {
                            best = mean as f32;
                            best_disp = disp;
                        }
                    }
                }
                *dst = best_disp;
            }
        });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let by = y as f32 * bh as f32 / h as f32 - 0.5;
        for (x, dst) in row.iter_mut().enumerate() {
            let bx = x as f32 * bw as f32 / w as f32 - 0.5;
            *dst = bilinear(&blocks, bw, bh, bx, by);
        }
    });
    out
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Landscape matte cue: bright low-contrast upper regions read as sky, while
/// darker textured lower regions read as foreground. The returned polarity is
/// the shared one: larger values are farther away.
fn landscape(lum: &[f32], w: usize, h: usize, detail: f32) -> Vec<f32> {
    let radius = ((w.min(h) as f32 * (0.035 + 0.065 * detail))
        .round()
        .max(2.0)
        .min(48.0)) as usize;
    let broad = box_blur(lum, w, h, radius);
    let mut contrast = vec![0.0f32; lum.len()];
    contrast
        .par_iter_mut()
        .zip(lum.par_iter())
        .zip(broad.par_iter())
        .for_each(|((dst, v), base)| {
            *dst = (*v - *base).abs();
        });
    let contrast = box_blur(&contrast, w, h, radius.max(1));

    let denom_y = (h - 1).max(1) as f32;
    let mut out = vec![0.0f32; lum.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let v = y as f32 / denom_y;
        let upper = 1.0 - smoothstep(0.22, 0.78, v);
        for (x, dst) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let bright = smoothstep(0.34, 0.86, broad[i]);
            // Contrast softens sky evidence but must not erase it at a ridge
            // silhouette, otherwise the outline reads as a bright near surface.
            let flat = 1.0 - 0.55 * smoothstep(0.015, 0.18, contrast[i]);
            let sky = upper * bright * flat;
            let texture = smoothstep(0.02, 0.22, contrast[i]).min(1.0);
            let nearness = (v * (0.70 + 0.30 * texture)
                + (1.0 - bright) * 0.12
                + texture * 0.03)
                .clamp(0.0, 1.0);
            let far = sky + (1.0 - sky) * (1.0 - nearness);
            *dst = if far.is_finite() { far.clamp(0.0, 1.0) } else { 0.0 };
        }
    });
    out
}

/// Estimate a raw relative-depth score plane. The caller applies the shared
/// normalization and presentation controls.
pub fn estimate(img: &Image, neighbours: &[Option<&Image>], p: &ProceduralParams) -> Vec<f32> {
    let len = img.w.saturating_mul(img.h);
    if img.w == 0 || img.h == 0 || img.px.len() < len {
        return Vec::new();
    }
    let detail = safe_detail(p.detail);
    let lum = luminance(img);
    let mut out = match p.method {
        METHOD_FOCUS => focus(&lum, img.w, img.h, detail),
        METHOD_LANDSCAPE => landscape(&lum, img.w, img.h, detail),
        METHOD_MOTION => match neighbours.iter().find_map(|n| *n) {
            Some(other) if other.w == img.w && other.h == img.h && other.px.len() >= len => {
                let other_lum = luminance(other);
                motion(&lum, &other_lum, img.w, img.h, detail)
            }
            _ => shading(&lum, img.w, img.h, detail),
        },
        _ => shading(&lum, img.w, img.h, detail),
    };
    out.par_iter_mut().for_each(|v| {
        if !v.is_finite() {
            *v = 0.0;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: usize, h: usize, value: f32) -> Image {
        Image::filled(w, h, [value, value, value, 1.0])
    }

    #[test]
    fn shading_prefers_the_upper_left_lit_side() {
        let mut img = grey(8, 8, 0.0);
        for y in 0..8 {
            for x in 0..8 {
                let v = 0.1 + 0.8 * x as f32 / 7.0;
                img.px[y * 8 + x] = [v, v, v, 1.0];
            }
        }
        let out = estimate(&img, &[], &ProceduralParams::default());
        assert!(out[0] > out[7], "left = {}, right = {}", out[0], out[7]);
    }

    #[test]
    fn focus_scores_a_sharp_region_above_a_soft_one() {
        let mut img = grey(16, 8, 0.5);
        for y in 0..8 {
            for x in 0..8 {
                let v = if (x + y) % 2 == 0 { 0.9 } else { 0.1 };
                img.px[y * 16 + x] = [v, v, v, 1.0];
            }
        }
        let out = estimate(
            &img,
            &[],
            &ProceduralParams {
                method: METHOD_FOCUS,
                detail: 0.5,
            },
        );
        let sharp = out[3 * 16 + 3];
        let soft = out[3 * 16 + 12];
        assert!(sharp > soft, "sharp = {}, soft = {}", sharp, soft);
    }

    #[test]
    fn motion_detects_a_shifted_patch_and_falls_back_without_a_neighbour() {
        let mut prev = grey(16, 16, 0.2);
        let mut cur = grey(16, 16, 0.2);
        for y in 4..8 {
            for x in 4..8 {
                prev.px[y * 16 + x] = [0.9, 0.9, 0.9, 1.0];
                cur.px[y * 16 + (x + 2)] = [0.9, 0.9, 0.9, 1.0];
            }
        }
        let params = ProceduralParams {
            method: METHOD_MOTION,
            detail: 0.5,
        };
        let with_neighbour = estimate(&cur, &[Some(&prev)], &params);
        let patch = with_neighbour[5 * 16 + 7];
        let background = with_neighbour[12 * 16 + 12];
        assert!(
            patch > background,
            "patch = {}, background = {}",
            patch,
            background
        );

        let fallback = estimate(&cur, &[], &params);
        let shading = estimate(
            &cur,
            &[],
            &ProceduralParams {
                method: METHOD_SHADING,
                detail: 0.5,
            },
        );
        assert_eq!(fallback, shading);
    }

    #[test]
    fn landscape_orders_sky_ridge_and_foreground() {
        let w = 24usize;
        let h = 18usize;
        let mut img = grey(w, h, 0.0);
        for y in 0..h {
            for x in 0..w {
                let (base, texture) = if y < 6 {
                    (0.86, 0.01)
                } else if y < 12 {
                    (0.56, 0.14)
                } else {
                    (0.34, 0.22)
                };
                let v = base + texture * (((x + y) % 2) as f32 - 0.5);
                img.px[y * w + x] = [v, v, v, 1.0];
            }
        }
        let out = estimate(
            &img,
            &[],
            &ProceduralParams {
                method: METHOD_LANDSCAPE,
                detail: 0.5,
            },
        );
        let band_mean = |y0: usize, y1: usize| -> f32 {
            let mut sum = 0.0;
            let mut count = 0;
            for y in y0..y1 {
                for x in 4..w - 4 {
                    sum += out[y * w + x];
                    count += 1;
                }
            }
            sum / count as f32
        };
        let sky = band_mean(0, 5);
        let ridge = band_mean(7, 11);
        let foreground = band_mean(13, 18);
        assert!(
            sky > ridge && ridge > foreground,
            "sky={}, ridge={}, foreground={}",
            sky,
            ridge,
            foreground
        );
    }

    #[test]
    fn empty_images_produce_empty_planes() {
        let img = Image {
            w: 0,
            h: 0,
            px: Vec::new(),
            channels: Default::default(),
            alpha_state: crate::engine::AlphaState::Premultiplied,
            windows: None,
            deep: None,
        };
        assert!(estimate(&img, &[], &ProceduralParams::default()).is_empty());
    }
}
