//! Temporal and spatial noise reduction for the native Degrain node.

use super::{depth_map, ops, Image};
use rayon::prelude::*;

/// Option order shared by the node table, inspector and renderer.
pub const DEGRAIN_METHOD_OPTIONS: &[&str] =
    &["Temporal + Spatial", "Temporal", "Spatial"];

/// Controls for the Degrain node.
#[derive(Clone, Debug)]
pub struct DegrainParams {
    pub method: usize,
    pub temporal_frames: usize,
    pub temporal_amount: f32,
    pub spatial_amount: f32,
    pub spatial_radius: f32,
    pub motion_threshold: f32,
    pub edge_threshold: f32,
    pub mix: f32,
    /// Multiplier on the automatically estimated noise level. 0 disables
    /// profile-derived thresholds and falls back to the legacy edge protection.
    pub profile_gain: f32,
    /// Spatial reduction applied to chrominance detail. Luma keeps the older
    /// `spatial_amount` control so existing comps retain their look.
    pub chroma_amount: f32,
    /// Fraction of whole-frame brightness drift removed before temporal
    /// comparison. 1 removes all measured global flicker.
    pub flicker_amount: f32,
    /// Conservative unsharp mask applied after denoising.
    pub sharpen_amount: f32,
}

impl Default for DegrainParams {
    fn default() -> Self {
        Self {
            method: 0,
            temporal_frames: 1,
            temporal_amount: 0.70,
            spatial_amount: 0.35,
            spatial_radius: 1.0,
            motion_threshold: 0.08,
            edge_threshold: 0.12,
            mix: 1.0,
            profile_gain: 1.0,
            chroma_amount: 0.55,
            flicker_amount: 0.25,
            sharpen_amount: 0.0,
        }
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

fn clamp01(value: f32) -> f32 {
    finite_or(value, 0.0).clamp(0.0, 1.0)
}

fn clean_px(px: [f32; 4]) -> [f32; 4] {
    [
        finite_or(px[0], 0.0),
        finite_or(px[1], 0.0),
        finite_or(px[2], 0.0),
        finite_or(px[3], 0.0),
    ]
}

fn motion(current: [f32; 4], other: [f32; 4]) -> f32 {
    let a = clean_px(current);
    let b = clean_px(other);
    let mut m = 0.0f32;
    for k in 0..3 {
        m = m.max((a[k] - b[k]).abs());
    }
    m
}

/// Estimate per-channel noise amplitude from high-frequency residuals in
/// locally flat parts of the frame. The estimate is deliberately conservative:
/// it is a threshold hint, not a copy of any vendor profile format.
fn noise_profile(img: &Image) -> [f32; 3] {
    let len = img.px.len();
    if len == 0 {
        return [0.01, 0.01, 0.01];
    }
    let planes = [
        depth_map::box_blur(
            &img.px.iter().map(|p| finite_or(p[0], 0.0)).collect::<Vec<_>>(),
            img.w,
            img.h,
            1,
        ),
        depth_map::box_blur(
            &img.px.iter().map(|p| finite_or(p[1], 0.0)).collect::<Vec<_>>(),
            img.w,
            img.h,
            1,
        ),
        depth_map::box_blur(
            &img.px.iter().map(|p| finite_or(p[2], 0.0)).collect::<Vec<_>>(),
            img.w,
            img.h,
            1,
        ),
    ];
    let luma: Vec<f32> = img
        .px
        .iter()
        .map(|p| ops::luma([p[0], p[1], p[2], p[3]]))
        .collect();
    let mut flat_sum = [0.0f32; 3];
    let mut flat_count = 0usize;
    let mut all_sum = [0.0f32; 3];
    for i in 0..len {
        let x = i % img.w;
        let y = i / img.w;
        let x0 = x.saturating_sub(1);
        let x1 = (x + 1).min(img.w - 1);
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(img.h - 1);
        let grad = (luma[y * img.w + x1] - luma[y * img.w + x0])
            .abs()
            .max((luma[y1 * img.w + x] - luma[y0 * img.w + x]).abs());
        let flat = grad < 0.04;
        for k in 0..3 {
            let residual = (finite_or(img.px[i][k], 0.0) - planes[k][i]).abs();
            all_sum[k] += residual;
            if flat {
                flat_sum[k] += residual;
            }
        }
        if flat {
            flat_count += 1;
        }
    }
    let denom_flat = flat_count.max(1) as f32;
    let denom_all = len as f32;
    let mut out = [0.01f32; 3];
    for k in 0..3 {
        let flat = flat_sum[k] / denom_flat;
        let all = all_sum[k] / denom_all;
        let value = if flat_count >= len / 20 { flat } else { all };
        out[k] = value.max(0.001).min(0.5);
    }
    out
}

/// Signed frame offset for a neighbour slot. Slots are ordered oldest to
/// newest with the current frame omitted.
fn neighbour_offset(slot: usize, radius: usize) -> i32 {
    if slot < radius {
        -((radius - slot) as i32)
    } else {
        (slot.saturating_sub(radius) + 1) as i32
    }
}

fn mean_luma(img: &Image) -> f32 {
    if img.px.is_empty() {
        return 0.0;
    }
    img.px
        .iter()
        .map(|p| ops::luma([p[0], p[1], p[2], p[3]]))
        .sum::<f32>()
        / img.px.len() as f32
}

fn temporal_stage(
    current: &Image,
    neighbours: &[Option<&Image>],
    radius: usize,
    amount: f32,
    threshold: f32,
    flicker_amount: f32,
) -> Vec<[f32; 4]> {
    let len = current.px.len();
    let mut result: Vec<[f32; 4]> = current.px.iter().copied().map(clean_px).collect();
    if amount <= 0.0 || threshold <= 0.0 || len == 0 {
        return result;
    }

    let mut sums = vec![[0.0f32; 3]; len];
    let mut weights = vec![0.0f32; len];

    for (slot, entry) in neighbours.iter().enumerate() {
        let Some(img) = entry else { continue };
        if img.w != current.w || img.h != current.h || img.px.len() != len {
            continue;
        }
        let offset = neighbour_offset(slot, radius);
        let time_weight = 1.0 / (offset.abs() + 1) as f32;
        // Whole-frame brightness drift is not noise. Removing a fraction of
        // it before comparison stops flicker from being averaged into moving
        // detail as if it were camera noise.
        let flicker_delta = (mean_luma(img) - mean_luma(current)) * flicker_amount;
        // One neighbour at a time keeps the temporal accumulation order
        // identical; pixels inside that neighbour are independent.
        sums.par_iter_mut()
            .zip(weights.par_iter_mut())
            .zip(current.px.par_iter())
            .zip(img.px.par_iter())
            .for_each(|(((sum, weight_out), current_px), other_px)| {
                let diff = motion(*current_px, *other_px);
                if diff >= threshold {
                    return;
                }
                let weight = (1.0 - diff / threshold) * time_weight;
                if !weight.is_finite() || weight <= 0.0 {
                    return;
                }
                *weight_out += weight;
                let mut px = clean_px(*other_px);
                for k in 0..3 {
                    px[k] -= flicker_delta;
                    sum[k] += px[k] * weight;
                }
            });
    }

    result.par_iter_mut().enumerate().for_each(|(i, dst)| {
        if weights[i] > 0.0 {
            for k in 0..3 {
                let average = sums[i][k] / weights[i];
                dst[k] += (average - dst[k]) * amount;
            }
        }
        dst[3] = current.px[i][3];
    });
    result
}

fn spatial_stage(
    stage: &[[f32; 4]],
    w: usize,
    h: usize,
    radius: usize,
    amount: f32,
    edge_threshold: f32,
    profile: [f32; 3],
    profile_gain: f32,
    chroma_amount: f32,
    sharpen_amount: f32,
) -> Vec<[f32; 4]> {
    let len = stage.len();
    let mut result = stage.to_vec();
    if len == 0 || (amount <= 0.0 && sharpen_amount <= 0.0) {
        return result;
    }
    let radius = if radius == 0 { 1 } else { radius };

    let mut planes = [Vec::new(), Vec::new(), Vec::new()];
    for k in 0..3 {
        planes[k] = stage.par_iter().map(|px| px[k]).collect();
    }
    let blurred = [
        depth_map::box_blur(&planes[0], w, h, radius),
        depth_map::box_blur(&planes[1], w, h, radius),
        depth_map::box_blur(&planes[2], w, h, radius),
    ];
    let broad_radius = radius.saturating_mul(2).max(1);
    let broad = [
        depth_map::box_blur(&planes[0], w, h, broad_radius),
        depth_map::box_blur(&planes[1], w, h, broad_radius),
        depth_map::box_blur(&planes[2], w, h, broad_radius),
    ];
    let luma: Vec<f32> = stage
        .par_iter()
        .map(|px| ops::luma([px[0], px[1], px[2], px[3]]))
        .collect();

    let edge_hi = (edge_threshold * 2.0).max(edge_threshold + 0.01);
    result.par_chunks_mut(w).enumerate().for_each(|(y, out_row)| {
        let y1 = y.saturating_sub(1);
        let y2 = (y + 1).min(h - 1);
        let ya = y.saturating_sub(2);
        let yb = (y + 2).min(h - 1);
        for x in 0..w {
            let x1 = x.saturating_sub(1);
            let x2 = (x + 1).min(w - 1);
            let xa = x.saturating_sub(2);
            let xb = (x + 2).min(w - 1);
            let i = y * w + x;
            let g1 = (luma[y * w + x2] - luma[y * w + x1])
                .abs()
                .max((luma[y2 * w + x] - luma[y1 * w + x]).abs());
            let g2 = (luma[y * w + xb] - luma[y * w + xa])
                .abs()
                .max((luma[yb * w + x] - luma[ya * w + x]).abs());
            let edge = g1.min(g2);
            let edge_protect = (1.0 - ops::smoothstep(edge_threshold, edge_hi, edge)).clamp(0.0, 1.0);
            let thresholds = [
                profile[0] * profile_gain.max(0.0),
                profile[1] * profile_gain.max(0.0),
                profile[2] * profile_gain.max(0.0),
            ];
            let luma_residual = (luma[i]
                - ops::luma([
                    blurred[0][i],
                    blurred[1][i],
                    blurred[2][i],
                    stage[i][3],
                ]))
            .abs();
            let luma_profile = if thresholds[0] > 0.0 {
                1.0 - ops::smoothstep(thresholds[0] * 0.5, thresholds[0] * 1.5, luma_residual)
            } else {
                1.0
            };
            let weights = [0.2126f32, 0.7152f32, 0.0722f32];
            for k in 0..3 {
                let residual = (stage[i][k] - blurred[k][i]).abs();
                let profile_protect = if thresholds[k] > 0.0 {
                    1.0 - ops::smoothstep(thresholds[k] * 0.5, thresholds[k] * 1.5, residual)
                } else {
                    1.0
                };
                let band_protect = if thresholds[k] > 0.0 {
                    1.0 - ops::smoothstep(
                        thresholds[k] * 1.5,
                        thresholds[k] * 3.0,
                        (blurred[k][i] - broad[k][i]).abs(),
                    )
                } else {
                    1.0
                };
                let luma_mix = amount * edge_protect * luma_profile.max(profile_protect);
                let chroma_mix = chroma_amount.max(0.0).min(1.0)
                    * edge_protect
                    * profile_protect
                    * (1.0 - weights[k]);
                let t = (luma_mix * weights[k] + chroma_mix)
                    * if thresholds[k] > 0.0 { band_protect.max(0.25) } else { 1.0 };
                let mut filtered = stage[i][k] + (blurred[k][i] - stage[i][k]) * t.clamp(0.0, 1.0);
                if sharpen_amount > 0.0 {
                    let detail = filtered - broad[k][i];
                    filtered += detail * sharpen_amount.max(0.0).min(0.5) * edge_protect;
                }
                out_row[x][k] = filtered;
            }
            out_row[x][3] = stage[i][3];
        }
    });
    result
}

/// Reduce noise across neighbouring frames and within the current frame.
///
/// `neighbours` has one slot per neighbour frame on each side of the current
/// frame, ordered oldest to newest. `None` marks an unavailable frame.
pub fn render(current: &Image, neighbours: &[Option<&Image>], p: &DegrainParams) -> Image {
    let mut out = current.clone();
    let len = current.px.len();
    if len == 0 {
        return out;
    }
    let mix = clamp01(p.mix);
    if mix <= 0.0 {
        return out;
    }

    let method = if p.method <= 2 { p.method } else { 0 };
    let radius = p.temporal_frames.clamp(0, 3);
    let spatial_radius = if p.spatial_radius.is_finite() {
        p.spatial_radius.clamp(0.0, 8.0).round() as usize
    } else {
        0
    };
    let temporal_amount = clamp01(p.temporal_amount);
    let spatial_amount = clamp01(p.spatial_amount);
    let motion_threshold = clamp01(p.motion_threshold);
    let edge_threshold = clamp01(p.edge_threshold);
    let profile_gain = if p.profile_gain.is_finite() {
        p.profile_gain.clamp(0.0, 2.0)
    } else {
        1.0
    };
    let chroma_amount = clamp01(p.chroma_amount);
    let flicker_amount = clamp01(p.flicker_amount);
    let sharpen_amount = clamp01(p.sharpen_amount).min(0.5);
    let profile = noise_profile(current);

    let temporal = if method == 2 {
        out.px.iter().copied().map(clean_px).collect()
    } else {
        temporal_stage(
            current,
            neighbours,
            radius,
            temporal_amount,
            motion_threshold,
            flicker_amount,
        )
    };
    let filtered = if method == 1 {
        temporal
    } else {
        spatial_stage(
            &temporal,
            current.w,
            current.h,
            spatial_radius,
            spatial_amount,
            edge_threshold,
            profile,
            profile_gain,
            chroma_amount,
            sharpen_amount,
        )
    };

    out.px
        .par_iter_mut()
        .zip(current.px.par_iter())
        .zip(filtered.par_iter())
        .for_each(|((dst, current_px), filtered_px)| {
            let source = clean_px(*current_px);
            for k in 0..3 {
                dst[k] = source[k] + (filtered_px[k] - source[k]) * mix;
            }
            dst[3] = current_px[3];
        });
    out.channels = current.channels.clone();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, value: f32) -> Image {
        let mut img = Image::new(w, h);
        for px in &mut img.px {
            *px = [value, value, value, 1.0];
        }
        img
    }

    #[test]
    fn static_neighbours_and_mix_zero_are_identity() {
        let img = flat(8, 8, 0.3);
        let neighbours = [Some(&img), Some(&img)];
        let out = render(&img, &neighbours, &DegrainParams::default());
        for (a, b) in out.px.iter().zip(img.px.iter()) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5);
            }
        }
        let mut identity = DegrainParams::default();
        identity.mix = 0.0;
        assert_eq!(render(&img, &neighbours, &identity).px, img.px);
        let mut neutral = DegrainParams::default();
        neutral.temporal_amount = 0.0;
        neutral.spatial_amount = 0.0;
        assert_eq!(render(&img, &neighbours, &neutral).px, img.px);
    }

    #[test]
    fn temporal_only_with_no_neighbours_is_identity() {
        let img = flat(4, 4, 0.6);
        let mut p = DegrainParams::default();
        p.method = 1;
        assert_eq!(render(&img, &[None, None], &p).px, img.px);
    }

    #[test]
    fn fast_motion_is_rejected_from_temporal_average() {
        let mut current = flat(8, 8, 0.0);
        let mut other = flat(8, 8, 1.0);
        for y in 0..8 {
            for x in 4..8 {
                current.px[y * 8 + x][0] = 1.0;
                other.px[y * 8 + x][0] = 0.0;
            }
        }
        let mut p = DegrainParams::default();
        p.spatial_amount = 0.0;
        let out = render(&current, &[Some(&other), Some(&other)], &p);
        assert_eq!(out.px, current.px);
    }

    #[test]
    fn flicker_reduction_suppresses_whole_frame_brightness_steps() {
        let current = flat(8, 8, 0.0);
        let neighbour = flat(8, 8, 0.5);
        let neighbours = [Some(&neighbour), Some(&neighbour)];

        let mut legacy = DegrainParams::default();
        legacy.method = 1;
        legacy.temporal_amount = 1.0;
        legacy.spatial_amount = 0.0;
        legacy.motion_threshold = 1.0;
        legacy.flicker_amount = 0.0;
        let without = render(&current, &neighbours, &legacy);

        let mut compensated = legacy.clone();
        compensated.flicker_amount = 0.25;
        let with = render(&current, &neighbours, &compensated);

        assert!((without.px[0][0] - 0.5).abs() < 1e-5, "{:?}", without.px[0]);
        assert!(
            (with.px[0][0] - 0.375).abs() < 1e-5,
            "global brightness step should be treated as flicker: {:?}",
            with.px[0]
        );
    }

    #[test]
    fn spatial_stage_removes_impulse_but_keeps_sustained_edges() {
        let mut impulse = flat(9, 9, 0.0);
        impulse.px[4 * 9 + 4][0] = 1.0;
        let mut p = DegrainParams::default();
        p.method = 2;
        p.spatial_amount = 1.0;
        p.chroma_amount = 1.0;
        p.profile_gain = 0.0; // legacy impulse-removal path
        p.edge_threshold = 0.0;
        let smoothed = render(&impulse, &[], &p);
        assert!(smoothed.px[4 * 9 + 4][0] < 0.25);

        let mut step = flat(9, 9, 0.0);
        for y in 0..9 {
            for x in 4..9 {
                step.px[y * 9 + x][0] = 1.0;
            }
        }
        let kept = render(&step, &[], &p);
        let contrast = kept.px[4 * 9 + 6][0] - kept.px[4 * 9 + 2][0];
        assert!(contrast.abs() > 0.8, "contrast {}", contrast);
    }

    #[test]
    fn alpha_and_sidecar_channels_are_preserved() {
        let mut img = flat(8, 8, 0.5);
        img.channels.insert("Z".to_string(), vec![0.25; 64]);
        for px in &mut img.px {
            px[3] = 0.75;
        }
        let out = render(&img, &[None, None], &DegrainParams::default());
        assert!(out.px.iter().all(|px| px[3] == 0.75));
        assert_eq!(out.channels.get("Z"), Some(&vec![0.25; 64]));
    }

    #[test]
    fn renders_are_deterministic() {
        let img = flat(8, 8, 0.5);
        let neighbours = [Some(&img), Some(&img)];
        let a = render(&img, &neighbours, &DegrainParams::default());
        let b = render(&img, &neighbours, &DegrainParams::default());
        assert_eq!(a.px, b.px);
    }
}
