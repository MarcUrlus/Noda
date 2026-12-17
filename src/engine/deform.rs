//! Self-contained 2D deformers shared by the `Deform` node.
//!
//! The heat and iDistort modes are thin wrappers around the existing warp
//! operators in `engine::mod`. Wobble and Wave are deterministic field
//! deformers: they generate a UV offset per destination pixel and resample the
//! source once. Alpha and auxiliary channels are preserved by the image
//! sampler because every pixel is reconstructed from the source RGBA value.

use super::{ops, Image};
use rayon::prelude::*;

pub const DEFORM_MODE_OPTIONS: &[&str] =
    &["Heat Distortion", "IDistort", "Wobble", "Wave"];
pub const WAVE_SHAPE_OPTIONS: &[&str] = &["Linear", "Circular"];
pub const WAVE_AXIS_OPTIONS: &[&str] = &["Both", "X", "Y"];

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

fn fetch(img: &Image, x: i32, y: i32, clamp: bool) -> [f32; 4] {
    if clamp {
        img.pixel_at(
            x.clamp(0, img.w.saturating_sub(1) as i32) as usize,
            y.clamp(0, img.h.saturating_sub(1) as i32) as usize,
        )
    } else if x < 0 || y < 0 || x >= img.w as i32 || y >= img.h as i32 {
        [0.0; 4]
    } else {
        img.pixel_at(x as usize, y as usize)
    }
}

/// Bilinear sample in pixel coordinates. `clamp` replicates the edge; when
/// false, samples outside the image return transparent black.
pub fn sample(img: &Image, x: f32, y: f32, clamp: bool) -> [f32; 4] {
    let x0 = x.floor();
    let y0 = y.floor();
    let tx = x - x0;
    let ty = y - y0;
    let a = fetch(img, x0 as i32, y0 as i32, clamp);
    let b = fetch(img, x0 as i32 + 1, y0 as i32, clamp);
    let c = fetch(img, x0 as i32, y0 as i32 + 1, clamp);
    let d = fetch(img, x0 as i32 + 1, y0 as i32 + 1, clamp);
    lerp4(lerp4(a, b, tx), lerp4(c, d, tx), ty)
}

fn apply_offsets(
    img: &Image,
    offsets: &[[f32; 2]],
    clamp: bool,
    mix: f32,
) -> Image {
    let mut out = img.clone();
    let mix = clamp01(mix);
    out.px
        .par_chunks_mut(img.w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let [dx, dy] = offsets[y * img.w + x];
                let sampled = sample(img, x as f32 + dx, y as f32 + dy, clamp);
                *dst = lerp4(img.px[y * img.w + x], sampled, mix);
            }
        });
    out.channels = img.channels.clone();
    out
}

/// Smooth, time-varying noise warp modelled on the supplied Fusion Wobble
/// reference: Jaggedness controls octave richness, X/Y Scale control feature
/// size, and Strength/Wobble control amplitude.
#[allow(clippy::too_many_arguments)]
pub fn wobble(
    img: &Image,
    jaggedness: f32,
    phase: f32,
    x_scale: f32,
    y_scale: f32,
    seed: i32,
    strength: f32,
    wobble_amount: f32,
    speed: f32,
    frame: i32,
    clamp_source: bool,
    mix: f32,
) -> Image {
    if img.px.is_empty() || strength == 0.0 || wobble_amount == 0.0 || mix == 0.0 {
        return img.clone();
    }
    let jagged = jaggedness.max(0.0).min(8.0);
    let octaves = (1.0 + jagged.round()).max(1.0).min(6.0) as usize;
    let sx = (64.0 * x_scale.max(0.05)).max(4.0);
    let sy = (64.0 * y_scale.max(0.05)).max(4.0);
    let time = phase + frame as f32 * speed.max(-8.0).min(8.0) * 0.08;
    let amplitude = strength.max(0.0).min(1.0)
        * wobble_amount.max(0.0).min(4.0)
        * img.w.min(img.h).max(1) as f32
        * 0.22;
    let offsets: Vec<[f32; 2]> = (0..img.h)
        .into_par_iter()
        .flat_map(|y| {
            (0..img.w)
                .into_par_iter()
                .map(|x| {
                    let mut nx = 0.0f32;
                    let mut ny = 0.0f32;
                    let mut amp = 1.0f32;
                    let mut freq = 1.0f32;
                    for _ in 0..octaves {
                        nx += ops::value_noise_3d(
                            x as f32 / sx * freq,
                            y as f32 / sy * freq,
                            time * freq,
                            seed as u32 + freq as u32,
                        ) * amp;
                        ny += ops::value_noise_3d(
                            x as f32 / sx * freq + 29.3,
                            y as f32 / sy * freq + 11.7,
                            time * freq + 5.1,
                            seed as u32 + 31 + freq as u32,
                        ) * amp;
                        amp *= 0.5;
                        freq *= 2.0;
                    }
                    [(nx * amplitude).clamp(-amplitude, amplitude), (ny * amplitude).clamp(-amplitude, amplitude)]
                })
                .collect::<Vec<_>>()
        })
        .collect();
    apply_offsets(img, &offsets, clamp_source, mix)
}

/// Linear or circular travelling wave. `shape` follows
/// `WAVE_SHAPE_OPTIONS`; `axis` follows `WAVE_AXIS_OPTIONS`.
#[allow(clippy::too_many_arguments)]
pub fn wave(
    img: &Image,
    amplitude: f32,
    cycles: f32,
    speed: f32,
    phase: f32,
    shape: usize,
    axis: usize,
    center: [f32; 2],
    wavelength: f32,
    frame: i32,
    clamp_source: bool,
    mix: f32,
) -> Image {
    if img.px.is_empty() || amplitude == 0.0 || mix == 0.0 {
        return img.clone();
    }
    let w = img.w.max(1) as f32;
    let h = img.h.max(1) as f32;
    let cycles = cycles.max(0.01).min(32.0);
    let wavelength = wavelength.max(2.0);
    let t = phase + frame as f32 * speed.max(-8.0).min(8.0) * 0.08;
    let cx = center[0].max(0.0).min(1.0) * (w - 1.0);
    let cy = center[1].max(0.0).min(1.0) * (h - 1.0);
    let offsets: Vec<[f32; 2]> = (0..img.h)
        .into_par_iter()
        .flat_map(|y| {
            (0..img.w)
                .into_par_iter()
                .map(|x| {
                    let s = if shape == 1 {
                        let dx = x as f32 - cx;
                        let dy = y as f32 - cy;
                        let r = (dx * dx + dy * dy).sqrt();
                        (r / wavelength * cycles + t) * std::f32::consts::TAU
                    } else {
                        let p = match axis {
                            1 => x as f32 / w,
                            2 => y as f32 / h,
                            _ => (x as f32 / w + y as f32 / h) * 0.5,
                        };
                        (p * cycles + t) * std::f32::consts::TAU
                    };
                    let v = s.sin() * amplitude;
                    match (shape, axis) {
                        (1, _) => {
                            let dx = x as f32 - cx;
                            let dy = y as f32 - cy;
                            let r = (dx * dx + dy * dy).sqrt().max(1e-4);
                            [dx / r * v, dy / r * v]
                        }
                        (_, 1) => [v, 0.0],
                        (_, 2) => [0.0, v],
                        _ => [v, v * 0.5],
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    apply_offsets(img, &offsets, clamp_source, mix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.px[y * w + x] = [
                    x as f32 / w.max(1) as f32,
                    y as f32 / h.max(1) as f32,
                    0.25,
                    0.75,
                ];
            }
        }
        img
    }

    #[test]
    fn wobble_zero_strength_is_identity() {
        let src = gradient(16, 12);
        let out = wobble(&src, 3.0, 0.0, 1.0, 1.0, 7, 0.0, 1.0, 1.0, 10, true, 1.0);
        assert_eq!(out.px, src.px);
    }

    #[test]
    fn wobble_is_deterministic_and_animates() {
        let src = gradient(32, 24);
        let a = wobble(&src, 3.5, 0.0, 1.0, 1.0, 0, 0.1, 1.0, 1.0, 1, true, 1.0);
        let b = wobble(&src, 3.5, 0.0, 1.0, 1.0, 0, 0.1, 1.0, 1.0, 1, true, 1.0);
        let c = wobble(&src, 3.5, 0.0, 1.0, 1.0, 0, 0.1, 1.0, 1.0, 40, true, 1.0);
        assert_eq!(a.px, b.px);
        assert_ne!(a.px, c.px);
    }

    #[test]
    fn wave_moves_pixels_and_mix_zero_is_identity() {
        let src = gradient(32, 16);
        let linear = wave(&src, 4.0, 2.0, 0.0, 0.0, 0, 1, [0.5, 0.5], 40.0, 0, true, 1.0);
        assert_ne!(linear.px, src.px);
        let identity = wave(&src, 4.0, 2.0, 0.0, 0.0, 0, 1, [0.5, 0.5], 40.0, 0, true, 0.0);
        assert_eq!(identity.px, src.px);
    }

    #[test]
    fn circular_wave_is_radial() {
        let src = gradient(32, 32);
        let out = wave(&src, 3.0, 3.0, 0.0, 0.0, 1, 0, [0.5, 0.5], 24.0, 0, true, 1.0);
        let c = out.px[16 * 32 + 16];
        assert!((c[0] - src.px[16 * 32 + 16][0]).abs() < 0.05);
        assert!((out.px[0][0] - src.px[0][0]).abs() > 0.01);
    }

    #[test]
    fn alpha_and_sidecar_channels_are_preserved() {
        let mut src = gradient(16, 16);
        src.channels.insert("Z".into(), vec![0.4; 256]);
        let out = wobble(&src, 2.0, 0.0, 1.0, 1.0, 3, 0.05, 1.0, 1.0, 5, true, 1.0);
        assert_eq!(out.channels.get("Z"), src.channels.get("Z"));
        assert!(out.px.iter().all(|p| p[3] == 0.75));
    }
}
