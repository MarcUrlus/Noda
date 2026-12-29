//! Deep compositing operators (Step 2).
//!
//! These pure engine functions operate on `Image::deep` while keeping the
//! flattened `Image::px` buffer in sync via `Image::with_deep`. They follow
//! Noda's conventions: premultiplied RGBA, smaller `z` is nearer, samples
//! sorted front-to-back, straight per-sample AOVs, and a bounded sample count
//! per pixel.
//!
//! Flat inputs are accepted everywhere: a flat image becomes one sample per
//! pixel with its depth from `channels["Z"]` (or a caller-supplied default).
//! That makes it possible to mix deep renders with flat plates, Z-depth passes
//! and holdout mattes without a separate conversion node.

use std::collections::BTreeMap;

use super::deep::{DeepFrame, Z_CHANNEL};
use super::{ops, Image, ImageWindows, DEPTH_SOURCE_Z_PASS};

const EPS: f32 = 1e-6;
const DEPTH_EPS: f32 = 1e-5;

/// Tail compression strategy for DeepCompress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeepCompressMode {
    /// Keep the frontmost `max - 1` samples and composite the rest into one
    /// final sample, preserving the total opacity and colour of the tail.
    MergeTail,
    /// Keep only the frontmost `max` samples and discard the rest.
    Nearest,
}

/// One deep sample with straight AOVs, used while combining pixels.
#[derive(Clone, Debug)]
struct Sample {
    z: f32,
    rgba: [f32; 4],
    aovs: BTreeMap<String, f32>,
}

impl Sample {
    fn scale(&mut self, k: f32) {
        for c in 0..4 {
            self.rgba[c] *= k;
        }
    }
}

/// Read a pixel's samples from either `Image::deep` or the flat `px`/`channels`
/// buffers, translated into the output grid `[0, w) x [0, h)`.
fn samples_in_grid(
    img: &Image,
    w: usize,
    h: usize,
    default_z: f32,
) -> Vec<Vec<Sample>> {
    let mut grid = vec![Vec::new(); w * h];
    let (ox, oy) = img
        .windows
        .map(|win| (win.data.x as isize, win.data.y as isize))
        .unwrap_or((0, 0));
    match &img.deep {
        Some(deep) => {
            let offsets = deep.offsets();
            let aov_names: Vec<String> = deep.aovs.keys().cloned().collect();
            for sy in 0..deep.h {
                let dy = oy + sy as isize;
                if dy < 0 || dy as usize >= h {
                    continue;
                }
                for sx in 0..deep.w {
                    let dx = ox + sx as isize;
                    if dx < 0 || dx as usize >= w {
                        continue;
                    }
                    let start = offsets[sy * deep.w + sx];
                    let end = offsets[sy * deep.w + sx + 1];
                    let dst = &mut grid[dy as usize * w + dx as usize];
                    dst.reserve(end - start);
                    for i in start..end {
                        let mut aovs = BTreeMap::new();
                        for name in &aov_names {
                            aovs.insert(name.clone(), deep.aovs[name][i]);
                        }
                        dst.push(Sample {
                            z: deep.z[i],
                            rgba: deep.rgba[i],
                            aovs,
                        });
                    }
                }
            }
        }
        None => {
            let flat = img.as_premultiplied();
            let z_plane = flat.channels.get(Z_CHANNEL);
            let aov_names: Vec<&String> = flat
                .channels
                .keys()
                .filter(|name| name.as_str() != Z_CHANNEL)
                .collect();
            for sy in 0..flat.h {
                let dy = oy + sy as isize;
                if dy < 0 || dy as usize >= h {
                    continue;
                }
                for sx in 0..flat.w {
                    let dx = ox + sx as isize;
                    if dx < 0 || dx as usize >= w {
                        continue;
                    }
                    let src = sy * flat.w + sx;
                    let mut aovs = BTreeMap::new();
                    for name in &aov_names {
                        if let Some(values) = flat.channels.get(*name) {
                            if let Some(&v) = values.get(src) {
                                aovs.insert((*name).clone(), v);
                            }
                        }
                    }
                    grid[dy as usize * w + dx as usize].push(Sample {
                        z: z_plane
                            .and_then(|v| v.get(src))
                            .copied()
                            .unwrap_or(default_z),
                        rgba: flat.px[src],
                        aovs,
                    });
                }
            }
        }
    }
    grid
}

fn sort_front_to_back(samples: &mut [Sample]) {
    samples.sort_by(|a, b| {
        let za = if a.z.is_nan() { f32::INFINITY } else { a.z };
        let zb = if b.z.is_nan() { f32::INFINITY } else { b.z };
        za.total_cmp(&zb)
    });
}

/// Build a `DeepFrame` from per-pixel samples, canonicalising order, AOVs and
/// sample limit, and return an `Image` with its flattened `px` in sync.
fn assemble(
    mut grid: Vec<Vec<Sample>>,
    w: usize,
    h: usize,
    windows: Option<ImageWindows>,
    max_samples: usize,
    mode: DeepCompressMode,
) -> Result<Image, String> {
    let mut aov_names: Vec<String> = grid
        .iter()
        .flat_map(|samples| samples.iter())
        .flat_map(|s| s.aovs.keys().cloned())
        .collect();
    aov_names.sort();
    aov_names.dedup();

    let mut frame = DeepFrame::new(w, h);
    frame.windows = windows;
    for name in &aov_names {
        frame.aovs.insert(name.clone(), Vec::new());
    }
    for (pixel, pixel_samples) in grid.iter_mut().enumerate() {
        sort_front_to_back(pixel_samples);
        let len = pixel_samples.len();
        let count = if mode == DeepCompressMode::Nearest {
            len.min(max_samples)
        } else if max_samples == 0 {
            0
        } else {
            len.min(max_samples)
        };
        if count == 0 {
            continue;
        }
        frame.counts[pixel] = count as u32;
        let tail_start = if mode == DeepCompressMode::MergeTail && len > max_samples {
            max_samples - 1
        } else {
            count
        };
        for s in &pixel_samples[..tail_start] {
            frame.z.push(s.z);
            frame.rgba.push(s.rgba);
            for name in &aov_names {
                frame
                    .aovs
                    .get_mut(name)
                    .unwrap()
                    .push(s.aovs.get(name).copied().unwrap_or(0.0));
            }
        }
        if mode == DeepCompressMode::MergeTail && pixel_samples.len() > max_samples {
            if max_samples == 0 {
                frame.counts[pixel] = 0;
                continue;
            }
            let mut acc = [0.0f32; 4];
            let mut weighted: BTreeMap<&str, f32> = BTreeMap::new();
            for name in &aov_names {
                weighted.insert(name.as_str(), 0.0);
            }
            for s in &pixel_samples[tail_start..] {
                let behind = 1.0 - acc[3].clamp(0.0, 1.0);
                let alpha = s.rgba[3].clamp(0.0, 1.0);
                for c in 0..3 {
                    acc[c] += behind * s.rgba[c];
                }
                acc[3] += behind * alpha;
                for (name, value) in &mut weighted {
                    *value += behind * alpha * s.aovs.get(*name).copied().unwrap_or(0.0);
                }
            }
            frame.z.push(pixel_samples[tail_start].z);
            frame.rgba.push(acc);
            for name in &aov_names {
                frame.aovs.get_mut(name).unwrap().push(if acc[3] > 0.0 {
                    weighted[name.as_str()] / acc[3]
                } else {
                    0.0
                });
            }
        }
    }
    frame.validate()?;
    let mut out = Image::with_deep(Image::new(w, h), frame);
    out.alpha_state = super::AlphaState::Premultiplied;
    Ok(out)
}

/// Flatten a deep image front-to-back. A flat input is returned unchanged with
/// any detached deep payload removed.
pub fn deep_to_flat(src: &Image) -> Result<Image, String> {
    match &src.deep {
        Some(deep) => {
            deep.validate()?;
            let mut sorted = (**deep).clone();
            sorted.sort_pixels_front_to_back();
            let mut out = sorted.flatten();
            out.deep = None;
            Ok(out)
        }
        None => {
            let mut out = src.clone();
            out.deep = None;
            Ok(out)
        }
    }
}

/// Convert a flat image into a one-sample-per-pixel deep image. Uses
/// `channels["Z"]` when present, otherwise `default_z`. Already-deep inputs
/// pass through.
pub fn deep_from_flat(
    src: &Image,
    default_z: f32,
    max_samples: usize,
) -> Result<Image, String> {
    if src.deep.is_some() {
        return deep_compress(src, max_samples, DeepCompressMode::MergeTail);
    }
    let flat = src.as_premultiplied();
    let z_plane = flat.channels.get(Z_CHANNEL);
    let mut frame = DeepFrame::new(flat.w, flat.h);
    frame.windows = flat.windows;
    for (name, values) in &flat.channels {
        if name != Z_CHANNEL && values.len() == flat.px.len() {
            frame.aovs.insert(name.clone(), Vec::new());
        }
    }
    for (i, p) in flat.px.iter().enumerate() {
        frame.counts[i] = 1;
        frame.z.push(z_plane.and_then(|v| v.get(i)).copied().unwrap_or(default_z));
        frame.rgba.push(*p);
        for (name, values) in &flat.channels {
            if name != Z_CHANNEL && values.len() == flat.px.len() {
                frame.aovs.get_mut(name).unwrap().push(values[i]);
            }
        }
    }
    frame.validate()?;
    let capped = frame.compress(max_samples);
    Ok(Image::with_deep(Image::new(flat.w, flat.h), capped))
}

/// Cap the number of samples per pixel. `MergeTail` preserves the total
/// coverage and colour of the discarded tail; `Nearest` simply truncates.
pub fn deep_compress(
    src: &Image,
    max_samples: usize,
    mode: DeepCompressMode,
) -> Result<Image, String> {
    let (w, h) = (src.w, src.h);
    let grid = samples_in_grid(src, w, h, 0.0);
    assemble(grid, w, h, src.windows, max_samples, mode)
}

/// Merge two deep (or flat) images by depth, sorting all samples front-to-back.
/// `opacity` scales the foreground samples; `reverse` swaps the inputs; when
/// `holdout` is true, the background (B / second input) acts as a holdout
/// matte on the foreground and is not added to the output.
pub fn deep_merge(
    fg: &Image,
    bg: &Image,
    opacity: f32,
    holdout: bool,
    reverse: bool,
    max_samples: usize,
) -> Result<Image, String> {
    let (a, b) = if reverse { (bg, fg) } else { (fg, bg) };
    if holdout {
        return deep_holdout(a, b, max_samples);
    }
    // Output resolution and window follow B (background), matching flat Merge.
    let (w, h) = (b.w, b.h);
    let mut front = samples_in_grid(a, w, h, 0.0);
    let mut back = samples_in_grid(b, w, h, f32::INFINITY);
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity < 1.0 {
        for pixel in &mut front {
            for s in pixel {
                s.scale(opacity);
            }
        }
    }
    for pixel in 0..w * h {
        if front[pixel].is_empty() {
            continue;
        }
        // Stable extension: foreground samples precede background samples at
        // equal depth, so A visually sits over B for flat inputs.
        let mut merged = std::mem::take(&mut front[pixel]);
        merged.append(&mut back[pixel]);
        back[pixel] = merged;
    }
    assemble(back, w, h, b.windows, max_samples, DeepCompressMode::MergeTail)
}

/// Cut foreground samples that lie behind a holdout surface. The holdout
/// image can be deep or flat; a flat holdout without a `Z` plane holds out all
/// foreground samples proportionally to its alpha.
pub fn deep_holdout(
    fg: &Image,
    holdout: &Image,
    max_samples: usize,
) -> Result<Image, String> {
    let (w, h) = (fg.w, fg.h);
    let mut front = samples_in_grid(fg, w, h, 0.0);
    let mut mask = samples_in_grid(holdout, w, h, f32::NEG_INFINITY);
    for pixel in 0..w * h {
        if front[pixel].is_empty() || mask[pixel].is_empty() {
            continue;
        }
        sort_front_to_back(&mut mask[pixel]);
        let mut kept = Vec::with_capacity(front[pixel].len());
        for s in &front[pixel] {
            let mut transmittance = 1.0f32;
            for h_sample in &mask[pixel] {
                if h_sample.z <= s.z + DEPTH_EPS {
                    transmittance *= 1.0 - h_sample.rgba[3].clamp(0.0, 1.0);
                } else {
                    break;
                }
            }
            let mut cut = s.clone();
            cut.scale(transmittance.clamp(0.0, 1.0));
            if cut.rgba[3] > EPS {
                kept.push(cut);
            }
        }
        front[pixel] = kept;
    }
    assemble(
        front,
        w,
        h,
        fg.windows,
        max_samples,
        DeepCompressMode::MergeTail,
    )
}

// ---------------------------------------------------------------------------
// Step 4: transforms and depth-aware filters
// ---------------------------------------------------------------------------

/// Upper bound on distinct depth layers processed by a deep blur/defocus.
/// When a render has more distinct sample depths than this, the closest depth
/// layers are merged so cost stays predictable.
const MAX_DEPTH_BUCKETS: usize = 128;

/// A cluster of sample depths blurred together without mixing across the
/// depth guard. `lo`/`hi` cover every original z assigned to the bucket; `z`
/// is the representative depth written back to the output samples.
struct DepthBucket {
    lo: f32,
    hi: f32,
    z: f32,
    count: usize,
}

fn canonical_z(z: f32) -> f32 {
    if z.is_nan() {
        f32::INFINITY
    } else {
        z
    }
}

/// Cluster all sample depths in `grid`, grouping values within `z_tolerance`
/// and capping the number of clusters at `MAX_DEPTH_BUCKETS` by repeatedly
/// merging the closest adjacent pair.
fn cluster_depths(grid: &[Vec<Sample>], z_tolerance: f32) -> Vec<DepthBucket> {
    let mut zs: Vec<f32> = grid
        .iter()
        .flat_map(|pixel| pixel.iter())
        .map(|s| canonical_z(s.z))
        .collect();
    zs.sort_by(f32::total_cmp);
    zs.dedup_by(|a, b| a.total_cmp(b) == std::cmp::Ordering::Equal);
    if zs.is_empty() {
        return Vec::new();
    }
    let tol = z_tolerance.max(0.0);
    let mut buckets: Vec<DepthBucket> = Vec::new();
    for z in zs {
        if let Some(last) = buckets.last_mut() {
            if z.is_finite() && last.hi.is_finite() && z - last.hi <= tol {
                let count = last.count + 1;
                last.z = (last.z * last.count as f32 + z) / count as f32;
                last.hi = z;
                last.count = count;
                continue;
            }
        }
        buckets.push(DepthBucket {
            lo: z,
            hi: z,
            z,
            count: 1,
        });
    }
    while buckets.len() > MAX_DEPTH_BUCKETS {
        let mut best = 0usize;
        let mut best_gap = f32::INFINITY;
        for i in 1..buckets.len() {
            let gap = buckets[i].lo - buckets[i - 1].hi;
            if gap < best_gap {
                best_gap = gap;
                best = i - 1;
            }
        }
        let a = buckets.remove(best);
        let b = buckets.remove(best);
        let count = a.count + b.count;
        buckets.insert(
            best,
            DepthBucket {
                lo: a.lo.min(b.lo),
                hi: a.hi.max(b.hi),
                z: (a.z * a.count as f32 + b.z * b.count as f32) / count as f32,
                count,
            },
        );
    }
    buckets
}

fn bucket_for(buckets: &[DepthBucket], z: f32) -> usize {
    let z = canonical_z(z);
    match buckets.binary_search_by(|b| {
        if b.hi < z {
            std::cmp::Ordering::Less
        } else if b.lo > z {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1).min(buckets.len().saturating_sub(1)),
    }
}

/// Per-pixel frontmost depth used by deep-aware ZCompose and Defocus. Empty
/// pixels and flat pixels with no usable depth are reported at the far plane
/// `1e6`, matching the flat `ops::z_compose` convention.
fn front_depth_map(img: &Image, channel: usize, w: usize, h: usize) -> Vec<f32> {
    let mut depths = vec![1.0e6; w * h];
    let (ox, oy) = img
        .windows
        .map(|win| (win.data.x as isize, win.data.y as isize))
        .unwrap_or((0, 0));
    if let Some(deep) = &img.deep {
        if channel == DEPTH_SOURCE_Z_PASS {
            let offsets = deep.offsets();
            let aov_names: Vec<&String> = deep.aovs.keys().collect();
            for sy in 0..deep.h {
                let dy = oy + sy as isize;
                if dy < 0 || dy as usize >= h {
                    continue;
                }
                for sx in 0..deep.w {
                    let dx = ox + sx as isize;
                    if dx < 0 || dx as usize >= w {
                        continue;
                    }
                    let start = offsets[sy * deep.w + sx];
                    let end = offsets[sy * deep.w + sx + 1];
                    if start == end {
                        continue;
                    }
                    // Nearest visible sample wins, independent of the order
                    // in which the samples were authored in the frame.
                    let mut front = f32::INFINITY;
                    let mut any = f32::INFINITY;
                    for i in start..end {
                        let z = canonical_z(deep.z[i]);
                        any = any.min(z);
                        let mut covered = deep.rgba[i][3] > EPS;
                        if !covered {
                            for c in 0..3 {
                                if deep.rgba[i][c].abs() > EPS {
                                    covered = true;
                                    break;
                                }
                            }
                        }
                        if !covered && !aov_names.is_empty() {
                            covered = aov_names.iter().any(|name| {
                                deep.aovs
                                    .get(*name)
                                    .and_then(|v| v.get(i))
                                    .is_some_and(|&v| v.abs() > EPS)
                            });
                        }
                        if covered {
                            front = front.min(z);
                        }
                    }
                    depths[dy as usize * w + dx as usize] = if front.is_finite() {
                        front
                    } else {
                        any
                    };
                }
            }
            return depths;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let p = img.get_transparent(x as isize, y as isize);
            let empty = p[3] <= EPS && p[0] == 0.0 && p[1] == 0.0 && p[2] == 0.0;
            if !empty {
                depths[y * w + x] = ops::depth_value(img, channel, x, y);
            }
        }
    }
    depths
}

/// Blur RGBA and coverage-weighted AOV planes using the exact same box filter
/// as `ops::blur`, packing up to four planes per RGBA image.
fn blur_planes(
    planes: &[Vec<f32>],
    w: usize,
    h: usize,
    radius: f32,
    passes: usize,
) -> Vec<Vec<f32>> {
    let mut out = vec![vec![0.0; w * h]; planes.len()];
    for (chunk_idx, chunk) in planes.chunks(4).enumerate() {
        let mut img = Image::new(w, h);
        for i in 0..w * h {
            for (c, plane) in chunk.iter().enumerate() {
                img.px[i][c] = plane[i];
            }
        }
        let blurred = ops::blur(&img, radius, passes);
        for c in 0..chunk.len() {
            for i in 0..w * h {
                out[chunk_idx * 4 + c][i] = blurred.px[i][c];
            }
        }
    }
    out
}

/// Build one flat layer per depth bucket and turn the blurred layers back into
/// deep samples. `depth_guard` keeps unrelated depths from bleeding together.
fn blur_depth_buckets(
    grid: &[Vec<Sample>],
    w: usize,
    h: usize,
    windows: Option<ImageWindows>,
    aov_names: &[String],
    radius: impl Fn(&DepthBucket, usize) -> f32,
    passes: usize,
    mix_amt: f32,
    z_tolerance: f32,
    max_samples: usize,
) -> Result<Image, String> {
    let buckets = cluster_depths(grid, z_tolerance);
    let mut out_grid = vec![Vec::new(); w * h];
    for (bucket_idx, bucket) in buckets.iter().enumerate() {
        let mut layer = Image::new(w, h);
        layer.windows = windows;
        let mut weighted_aovs: Vec<Vec<f32>> = vec![vec![0.0; w * h]; aov_names.len()];
        let mut occupied = Vec::new();
        for (pixel, samples) in grid.iter().enumerate() {
            for s in samples {
                if bucket_for(&buckets, s.z) != bucket_idx {
                    continue;
                }
                for c in 0..4 {
                    layer.px[pixel][c] += s.rgba[c];
                }
                for (i, name) in aov_names.iter().enumerate() {
                    weighted_aovs[i][pixel] += s.rgba[3] * s.aovs.get(name).copied().unwrap_or(0.0);
                }
                occupied.push(pixel);
            }
        }
        if occupied.is_empty() {
            continue;
        }
        let mean_radius = occupied
            .iter()
            .map(|&p| radius(bucket, p))
            .sum::<f32>()
            / occupied.len() as f32;
        let radius = mean_radius.round();
        let mut blurred = layer.clone();
        if radius > 0.0 {
            blurred = ops::blur(&layer, radius, passes);
            blurred = ops::mix(&layer, &blurred, mix_amt);
        }
        let blurred_aovs = blur_planes(&weighted_aovs, w, h, radius, passes);
        for pixel in occupied {
            let rgba = blurred.px[pixel];
            let alpha = rgba[3];
            if alpha <= EPS && rgba[0] == 0.0 && rgba[1] == 0.0 && rgba[2] == 0.0 {
                continue;
            }
            let mut aovs = BTreeMap::new();
            for (i, name) in aov_names.iter().enumerate() {
                let mut v = weighted_aovs[i][pixel]
                    + (blurred_aovs[i][pixel] - weighted_aovs[i][pixel]) * mix_amt;
                if alpha > EPS {
                    v /= alpha;
                }
                aovs.insert(name.clone(), v);
            }
            out_grid[pixel].push(Sample {
                z: bucket.z,
                rgba,
                aovs,
            });
        }
    }
    assemble(
        out_grid,
        w,
        h,
        windows,
        max_samples,
        DeepCompressMode::MergeTail,
    )
}

/// Collapse samples that ended up at the same depth in one pixel. Bilinear
/// splatting of a flat plate contributes up to four samples per pixel; those
/// share a depth and are really one surface, so folding them back together
/// keeps sample counts bounded and matches flat `Transform` exactly.
fn collapse_equal_z(samples: &mut Vec<Sample>) {
    sort_front_to_back(samples);
    let mut out: Vec<Sample> = Vec::with_capacity(samples.len());
    for s in samples.drain(..) {
        if let Some(last) = out.last_mut() {
            if (last.z - s.z).abs() <= DEPTH_EPS {
                let old_alpha = last.rgba[3].clamp(0.0, 1.0);
                let sa = s.rgba[3].clamp(0.0, 1.0);
                let new_alpha = old_alpha + sa;
                for c in 0..4 {
                    last.rgba[c] += s.rgba[c];
                }
                for (name, value) in &s.aovs {
                    let prev = last.aovs.entry(name.clone()).or_insert(0.0);
                    *prev = if new_alpha > EPS {
                        (old_alpha * *prev + sa * value) / new_alpha
                    } else {
                        0.0
                    };
                }
                continue;
            }
        }
        out.push(s);
    }
    *samples = out;
}

/// Transform deep sample positions by the same affine 2D map as `Transform`,
/// resampling each depth layer independently with bilinear weights and an
/// optional `z_offset`. Samples at equal depth are folded back together so a
/// flat input reproduces `ops::transform2d` exactly.
#[allow(clippy::too_many_arguments)]
pub fn deep_transform(
    src: &Image,
    dx: f32,
    dy: f32,
    sx: f32,
    sy: f32,
    angle_deg: f32,
    cx: f32,
    cy: f32,
    wrap: bool,
    z_offset: f32,
    max_samples: usize,
) -> Result<Image, String> {
    let (w, h) = (src.w, src.h);
    let grid = samples_in_grid(src, w, h, 0.0);
    let mut out_grid = vec![Vec::new(); w * h];
    let a = -angle_deg.to_radians();
    let (sin, cos) = a.sin_cos();
    let (ox, oy) = (cx * w as f32, cy * h as f32);
    let sx = sx.abs().max(0.001);
    let sy = sy.abs().max(0.001);
    for (p, dest) in out_grid.iter_mut().enumerate() {
        let (x, y) = (p % w, p / w);
        let qx = x as f32 - dx - ox;
        let qy = y as f32 - dy - oy;
        let mut u = (qx * cos - qy * sin) / sx + ox;
        let mut v = (qx * sin + qy * cos) / sy + oy;
        if !u.is_finite() || !v.is_finite() {
            continue;
        }
        if wrap {
            u = u.rem_euclid(w as f32);
            v = v.rem_euclid(h as f32);
        } else if u < -0.5 || v < -0.5 || u > w as f32 - 0.5 || v > h as f32 - 0.5 {
            continue;
        }
        let x0 = u.floor() as isize;
        let y0 = v.floor() as isize;
        let tx = u - x0 as f32;
        let ty = v - y0 as f32;
        for (ix, wx) in [(x0, 1.0 - tx), (x0 + 1, tx)] {
            if wx <= EPS {
                continue;
            }
            for (iy, wy) in [(y0, 1.0 - ty), (y0 + 1, ty)] {
                let weight = wx * wy;
                if weight <= EPS {
                    continue;
                }
                // `Image::sample` wraps the lookup coordinate for `wrap`, then
                // clamps the four adjacent reads to the frame edge.
                let sx = ix.clamp(0, w as isize - 1) as usize;
                let sy = iy.clamp(0, h as isize - 1) as usize;
                for s in &grid[sy * w + sx] {
                    let mut sample = s.clone();
                    sample.scale(weight);
                    sample.z += z_offset;
                    dest.push(sample);
                }
            }
        }
        collapse_equal_z(dest);
    }
    assemble(
        out_grid,
        w,
        h,
        src.windows,
        max_samples,
        DeepCompressMode::MergeTail,
    )
}

/// Separable box blur of deep samples with a depth guard: only samples whose
/// depths fall within `z_tolerance` are blurred together. Preserves exact
/// flat `Blur` output when the input has a single depth plane.
pub fn deep_blur(
    src: &Image,
    radius: f32,
    passes: usize,
    z_tolerance: f32,
    max_samples: usize,
) -> Result<Image, String> {
    if radius <= 0.0 {
        return deep_compress(src, max_samples, DeepCompressMode::MergeTail);
    }
    let (w, h) = (src.w, src.h);
    let grid = samples_in_grid(src, w, h, 0.0);
    let mut aov_names: Vec<String> = grid
        .iter()
        .flat_map(|p| p.iter())
        .flat_map(|s| s.aovs.keys().cloned())
        .collect();
    aov_names.sort();
    aov_names.dedup();
    blur_depth_buckets(
        &grid,
        w,
        h,
        src.windows,
        &aov_names,
        |_, _| radius,
        passes.max(1),
        1.0,
        z_tolerance,
        max_samples,
    )
}

/// Depth-aware ZCompose. When either input carries deep samples, the Z test
/// reads the frontmost visible sample depth (for `Z Pass`) and the winning
/// input's deep samples are preserved instead of flattening them. Flat inputs
/// keep the exact legacy `ops::z_compose` result.
pub fn deep_z_compose(
    fg: &Image,
    bg: &Image,
    channel: usize,
    reverse: bool,
    softness: f32,
    mix_amt: f32,
    max_samples: usize,
) -> Result<Image, String> {
    if fg.deep.is_none() && bg.deep.is_none() {
        return Ok(ops::z_compose(fg, bg, channel, reverse, softness, mix_amt));
    }
    let (w, h) = (bg.w, bg.h);
    let mut front = samples_in_grid(fg, w, h, 0.0);
    let mut back = samples_in_grid(bg, w, h, f32::INFINITY);
    let da_map = front_depth_map(fg, channel, w, h);
    let db_map = front_depth_map(bg, channel, w, h);
    let mix_amt = mix_amt.clamp(0.0, 1.0);
    for pixel in 0..w * h {
        let d = if reverse {
            db_map[pixel] - da_map[pixel]
        } else {
            da_map[pixel] - db_map[pixel]
        };
        let t = if softness <= 0.0 {
            if d < 0.0 {
                1.0
            } else {
                0.0
            }
        } else {
            1.0 - ops::smoothstep(-softness, softness, d)
        };
        let t = (t * mix_amt).clamp(0.0, 1.0);
        if t > EPS {
            for s in &mut front[pixel] {
                s.scale(t);
            }
        } else {
            front[pixel].clear();
        }
        let inv = 1.0 - t;
        if inv > EPS {
            for s in &mut back[pixel] {
                s.scale(inv);
            }
        } else {
            back[pixel].clear();
        }
        front[pixel].append(&mut back[pixel]);
    }
    assemble(
        front,
        w,
        h,
        bg.windows,
        max_samples,
        DeepCompressMode::MergeTail,
    )
}

/// Defocus deep samples using each depth layer's own Z. When a separate Z
/// input is connected, its per-pixel depth drives the blur radius; otherwise
/// every sample is blurred according to its own depth. Flat inputs keep the
/// legacy `ops::z_defocus` result.
#[allow(clippy::too_many_arguments)]
pub fn deep_defocus(
    src: &Image,
    z_img: Option<&Image>,
    channel: usize,
    focus: f32,
    range: f32,
    max_radius: f32,
    near_blur: f32,
    far_blur: f32,
    invert_z: bool,
    mix_amt: f32,
    max_samples: usize,
) -> Result<Image, String> {
    if src.deep.is_none() {
        return Ok(match z_img {
            Some(z) => ops::z_defocus(
                src,
                z,
                channel,
                focus,
                range,
                max_radius,
                near_blur,
                far_blur,
                invert_z,
                4,
                mix_amt,
            ),
            None => {
                let b = ops::blur(src, max_radius, 4);
                ops::mix(src, &b, mix_amt)
            }
        });
    }
    if mix_amt <= 0.0 || max_radius <= 0.0 {
        return deep_compress(src, max_samples, DeepCompressMode::MergeTail);
    }
    let (w, h) = (src.w, src.h);
    let grid = samples_in_grid(src, w, h, 0.0);
    let mut aov_names: Vec<String> = grid
        .iter()
        .flat_map(|p| p.iter())
        .flat_map(|s| s.aovs.keys().cloned())
        .collect();
    aov_names.sort();
    aov_names.dedup();
    let near = near_blur.clamp(0.0, 1.0);
    let far = far_blur.clamp(0.0, 1.0);
    let radius = max_radius.clamp(0.0, 500.0);
    let radius_for = |d: f32| {
        if !d.is_finite() || d >= 1.0e6 {
            return 0.0;
        }
        let offset = if invert_z { focus - d } else { d - focus };
        let (near_t, far_t) = if range <= EPS {
            if offset < 0.0 {
                (1.0, 0.0)
            } else if offset > 0.0 {
                (0.0, 1.0)
            } else {
                (0.0, 0.0)
            }
        } else {
            (
                ops::smoothstep(0.0, range, -offset),
                ops::smoothstep(0.0, range, offset),
            )
        };
        radius * (near_t * near).max(far_t * far)
    };
    let radius_fn: Box<dyn Fn(&DepthBucket, usize) -> f32> = match z_img {
        Some(z) => {
            let depth_map = front_depth_map(z, channel, w, h);
            Box::new(move |_, pixel| radius_for(depth_map[pixel]))
        }
        None => Box::new(move |bucket, _| radius_for(bucket.z)),
    };
    blur_depth_buckets(
        &grid,
        w,
        h,
        src.windows,
        &aov_names,
        radius_fn,
        4,
        mix_amt.clamp(0.0, 1.0),
        0.0,
        max_samples,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::deep::DEFAULT_MAX_SAMPLES;
    use crate::engine::ImageWindow;

    fn deep_1x1(z: &[f32], rgba: &[[f32; 4]], aov: &[f32]) -> Image {
        let mut d = DeepFrame::new(1, 1);
        d.counts = vec![z.len() as u32];
        d.z = z.to_vec();
        d.rgba = rgba.to_vec();
        if !aov.is_empty() {
            d.aovs.insert("id".into(), aov.to_vec());
        }
        Image::new(1, 1).with_deep(d)
    }

    #[test]
    fn deep_to_flat_returns_the_front_to_back_over_result() {
        let img = deep_1x1(
            &[7.0, 2.0],
            &[[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]],
            &[1.0, 2.0],
        );
        let flat = deep_to_flat(&img).unwrap();
        assert!(flat.deep.is_none());
        assert!((flat.px[0][0] - 0.25).abs() < 1e-6);
        assert!((flat.px[0][2] - 0.5).abs() < 1e-6);
        assert!((flat.px[0][3] - 0.75).abs() < 1e-6);
        assert_eq!(flat.channels[Z_CHANNEL][0], 2.0);
    }

    #[test]
    fn deep_from_flat_uses_z_plane_and_carries_aovs() {
        let mut flat = Image::new(2, 1);
        flat.px[0] = [0.2, 0.4, 0.6, 0.8];
        flat.channels.insert(Z_CHANNEL.into(), vec![11.0, 13.0]);
        flat.channels.insert("id".into(), vec![5.0, 6.0]);
        let deep = deep_from_flat(&flat, 0.0, DEFAULT_MAX_SAMPLES).unwrap();
        let d = deep.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![1, 1]);
        assert_eq!(d.z, vec![11.0, 13.0]);
        assert_eq!(d.aovs["id"], vec![5.0, 6.0]);
        assert_eq!(deep.px[0], flat.px[0]);

        let no_z = Image::filled(1, 1, [1.0, 0.0, 0.0, 1.0]);
        let d2 = deep_from_flat(&no_z, 42.0, 4).unwrap();
        assert_eq!(d2.deep.as_ref().unwrap().z, vec![42.0]);
    }

    #[test]
    fn deep_merge_sorts_both_inputs_by_depth_and_unions_aovs() {
        let a = deep_1x1(&[8.0], &[[0.5, 0.0, 0.0, 0.5]], &[10.0]);
        let mut b = DeepFrame::new(1, 1);
        b.counts = vec![2];
        b.z = vec![9.0, 3.0];
        b.rgba = vec![[0.0, 0.0, 0.7, 0.7], [0.0, 0.4, 0.0, 0.4]];
        b.aovs.insert("id".into(), vec![20.0, 30.0]);
        b.aovs.insert("normal.X".into(), vec![0.2, 0.8]);
        let b_img = Image::new(1, 1).with_deep(b);

        let out = deep_merge(&a, &b_img, 1.0, false, false, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![3]);
        assert_eq!(d.z, vec![3.0, 8.0, 9.0]);
        assert_eq!(d.rgba[0], [0.0, 0.4, 0.0, 0.4]);
        assert_eq!(d.rgba[1], [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(d.aovs["id"], vec![30.0, 10.0, 20.0]);
        assert_eq!(d.aovs["normal.X"], vec![0.8, 0.0, 0.2]);
        assert_eq!(out.px, d.flatten().px);
    }

    #[test]
    fn deep_merge_opacity_and_reverse_behave_as_expected() {
        let a = deep_1x1(&[1.0], &[[0.8, 0.0, 0.0, 0.8]], &[]);
        let b = deep_1x1(&[5.0], &[[0.0, 0.0, 0.4, 0.4]], &[]);
        let half = deep_merge(&a, &b, 0.5, false, false, 64).unwrap();
        assert_eq!(half.deep.as_ref().unwrap().rgba[0], [0.4, 0.0, 0.0, 0.4]);
        let rev = deep_merge(&a, &b, 1.0, false, true, 64).unwrap();
        assert_eq!(rev.deep.as_ref().unwrap().z, vec![1.0, 5.0]);
        assert_eq!(rev.w, b.w);
    }

    #[test]
    fn deep_holdout_removes_only_samples_behind_the_holdout() {
        let fg = deep_1x1(
            &[1.0, 5.0, 9.0],
            &[
                [0.1, 0.0, 0.0, 0.2],
                [0.0, 0.2, 0.0, 0.4],
                [0.0, 0.0, 0.3, 0.6],
            ],
            &[1.0, 2.0, 3.0],
        );
        // Opaque holdout surface at z=4: front fg sample survives, the two
        // behind it are cut out completely.
        let hold = deep_1x1(&[4.0], &[[0.0, 0.0, 0.0, 1.0]], &[]);
        let out = deep_holdout(&fg, &hold, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![1]);
        assert_eq!(d.z, vec![1.0]);
        assert_eq!(d.rgba[0], [0.1, 0.0, 0.0, 0.2]);
        assert_eq!(d.aovs["id"], vec![1.0]);
    }

    #[test]
    fn deep_holdout_with_partial_matte_scales_samples_behind_it() {
        let fg = deep_1x1(&[2.0, 6.0], &[[0.0, 0.4, 0.0, 0.4], [0.0, 0.0, 0.6, 0.6]], &[]);
        let hold = deep_1x1(&[4.0], &[[1.0, 1.0, 1.0, 0.5]], &[]);
        let out = deep_holdout(&fg, &hold, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![2]);
        assert_eq!(d.rgba[0], [0.0, 0.4, 0.0, 0.4]);
        assert!((d.rgba[1][3] - 0.3).abs() < 1e-6); // 0.6 * (1 - 0.5)
        assert!((d.rgba[1][2] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn flat_holdout_matte_without_z_holds_out_all_samples() {
        let fg = deep_1x1(&[1.0, 9.0], &[[0.2, 0.0, 0.0, 0.2], [0.0, 0.0, 0.8, 0.8]], &[]);
        let matte = Image::filled(1, 1, [1.0, 1.0, 1.0, 0.25]);
        let out = deep_holdout(&fg, &matte, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![2]);
        assert!((d.rgba[0][3] - 0.15).abs() < 1e-6);
        assert!((d.rgba[1][3] - 0.6).abs() < 1e-6);
    }

    #[test]
    fn deep_merge_holdout_flag_cuts_without_adding_b_samples() {
        let a = deep_1x1(&[2.0, 8.0], &[[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]], &[]);
        let b = deep_1x1(&[5.0], &[[0.0, 1.0, 0.0, 1.0]], &[]);
        let out = deep_merge(&a, &b, 1.0, true, false, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![1]);
        assert_eq!(d.z, vec![2.0]);
        assert_eq!(d.rgba[0], [0.5, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn deep_compress_nearest_and_merge_tail_respect_the_limit() {
        let mut d = DeepFrame::new(1, 1);
        d.counts = vec![4];
        d.z = vec![1.0, 2.0, 3.0, 4.0];
        d.rgba = vec![
            [0.1, 0.0, 0.0, 0.25],
            [0.0, 0.2, 0.0, 0.25],
            [0.0, 0.0, 0.3, 0.25],
            [0.4, 0.0, 0.0, 0.25],
        ];
        d.aovs.insert("id".into(), vec![1.0, 2.0, 3.0, 4.0]);
        let img = Image::new(1, 1).with_deep(d);

        let near = deep_compress(&img, 2, DeepCompressMode::Nearest).unwrap();
        assert_eq!(near.deep.as_ref().unwrap().counts, vec![2]);
        assert_eq!(near.deep.as_ref().unwrap().z, vec![1.0, 2.0]);

        let tail = deep_compress(&img, 2, DeepCompressMode::MergeTail).unwrap();
        assert_eq!(tail.deep.as_ref().unwrap().counts, vec![2]);
        assert_eq!(tail.deep.as_ref().unwrap().z, vec![1.0, 2.0]);
        for c in 0..4 {
            assert!((tail.px[0][c] - img.px[0][c]).abs() < 1e-6);
        }
        let zero = deep_compress(&img, 0, DeepCompressMode::MergeTail).unwrap();
        assert_eq!(zero.deep.as_ref().unwrap().counts, vec![0]);
    }

    #[test]
    fn deep_pipeline_runs_on_deep_exrs_loaded_through_file_in() {
        use crate::engine::{deep_exr_io, Renderer};
        use crate::model::{Format, Graph, NodeKind, Value};
        use std::path::PathBuf;

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let fg_path = dir.join("noda_deep_ops_fg.exr");
        let bg_path = dir.join("noda_deep_ops_bg.exr");

        let mut fg = DeepFrame::new(1, 1);
        fg.counts = vec![2];
        fg.z = vec![8.0, 2.0];
        fg.rgba = vec![[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]];
        fg.aovs.insert("id".into(), vec![1.0, 2.0]);
        let mut bg = DeepFrame::new(1, 1);
        bg.counts = vec![1];
        bg.z = vec![5.0];
        bg.rgba = vec![[0.0, 0.8, 0.0, 0.8]];
        bg.aovs.insert("id".into(), vec![3.0]);

        deep_exr_io::write(fg_path.to_str().unwrap(), &Image::new(1, 1).with_deep(fg), false)
            .unwrap();
        deep_exr_io::write(bg_path.to_str().unwrap(), &Image::new(1, 1).with_deep(bg), false)
            .unwrap();

        let mut g = Graph::new();
        let a = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let b = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(a).unwrap().param_mut("path").unwrap().value =
            Value::Text(fg_path.to_str().unwrap().into());
        g.node_mut(b).unwrap().param_mut("path").unwrap().value =
            Value::Text(bg_path.to_str().unwrap().into());
        let fmt = Format {
            width: 1,
            height: 1,
            ..Format::default()
        };
        let mut renderer = Renderer::new();
        let a_img = renderer.render(&g, a, 0, &fmt).unwrap();
        let b_img = renderer.render(&g, b, 0, &fmt).unwrap();

        let merged = deep_merge(&a_img, &b_img, 1.0, false, false, 64).unwrap();
        let d = merged.deep.as_ref().unwrap();
        assert_eq!(d.z, vec![2.0, 5.0, 8.0]);
        assert_eq!(d.aovs["id"], vec![2.0, 3.0, 1.0]);

        let cut = deep_holdout(&a_img, &b_img, 64).unwrap();
        // B's z=5 sample has alpha 0.8, so the z=8 sample is reduced to 20%.
        assert_eq!(cut.deep.as_ref().unwrap().z, vec![2.0, 8.0]);
        assert_eq!(cut.deep.as_ref().unwrap().rgba[0], [0.0, 0.0, 0.5, 0.5]);
        assert!((cut.deep.as_ref().unwrap().rgba[1][3] - 0.1).abs() < 1e-6);

        let compressed = deep_compress(&merged, 2, DeepCompressMode::MergeTail).unwrap();
        assert_eq!(compressed.deep.as_ref().unwrap().counts, vec![2]);
        for c in 0..4 {
            assert!((compressed.px[0][c] - merged.px[0][c]).abs() < 1e-6);
        }
        let flat = deep_to_flat(&merged).unwrap();
        assert!(flat.deep.is_none());
        assert_eq!(flat.px, merged.px);

        std::fs::remove_file(fg_path).unwrap();
        std::fs::remove_file(bg_path).unwrap();
    }

    #[test]
    fn deep_ops_preserve_windows_and_ignore_out_of_bounds_samples() {
        let mut d = DeepFrame::new(1, 1);
        d.windows = Some(ImageWindows {
            data: ImageWindow::new(1, 0, 1, 1),
            display: ImageWindow::new(0, 0, 3, 1),
        });
        d.counts = vec![1];
        d.z = vec![3.0];
        d.rgba = vec![[0.0, 0.5, 0.0, 0.5]];
        let fg = Image::new(1, 1).with_deep(d);
        let bg = Image::filled(3, 1, [0.2, 0.0, 0.0, 1.0]);
        let out = deep_merge(&fg, &bg, 1.0, false, false, 64).unwrap();
        let got = out.deep.as_ref().unwrap();
        assert_eq!(got.w, 3);
        assert_eq!(got.counts, vec![1, 2, 1]);
        assert_eq!(got.z, vec![f32::INFINITY, 3.0, f32::INFINITY, f32::INFINITY]);
        assert_eq!(got.rgba[1], [0.0, 0.5, 0.0, 0.5]);
        assert_eq!(got.rgba[2], [0.2, 0.0, 0.0, 1.0]);
        assert_eq!(out.windows, bg.windows);
    }

    #[test]
    fn deep_transform_moves_samples_and_z_without_mixing_depths() {
        let mut d = DeepFrame::new(2, 1);
        d.counts = vec![2, 0];
        d.z = vec![2.0, 9.0];
        d.rgba = vec![[0.2, 0.0, 0.0, 0.2], [0.0, 0.0, 0.4, 0.4]];
        d.aovs.insert("id".into(), vec![10.0, 20.0]);
        let src = Image::new(2, 1).with_deep(d);

        let out = deep_transform(&src, 1.0, 0.0, 1.0, 1.0, 0.0, 0.5, 0.5, false, 5.0, 64)
            .unwrap();
        let got = out.deep.as_ref().unwrap();
        assert_eq!(got.counts, vec![0, 2]);
        assert_eq!(got.z, vec![7.0, 14.0]);
        assert_eq!(got.rgba[0], [0.2, 0.0, 0.0, 0.2]);
        assert_eq!(got.aovs["id"], vec![10.0, 20.0]);
    }

    #[test]
    fn deep_transform_matches_flat_transform_on_one_depth_plane() {
        let mut flat = Image::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                flat.px[y * 4 + x] = [x as f32 * 0.2, y as f32 * 0.2, 0.5, 1.0];
            }
        }
        flat.channels.insert(Z_CHANNEL.into(), vec![3.0; 16]);
        let expected = ops::transform2d(&flat, 0.25, 0.0, 1.1, 0.95, 8.0, 0.5, 0.5, false);
        let got = deep_transform(&flat, 0.25, 0.0, 1.1, 0.95, 8.0, 0.5, 0.5, false, 0.0, 64)
            .unwrap();
        assert_eq!(got.deep.as_ref().unwrap().z, vec![3.0; 16]);
        for i in 0..16 {
            for c in 0..4 {
                assert!(
                    (got.px[i][c] - expected.px[i][c]).abs() < 2e-4,
                    "pixel {i} channel {c}: {} vs {}",
                    got.px[i][c],
                    expected.px[i][c]
                );
            }
        }
    }

    #[test]
    fn deep_blur_matches_flat_blur_and_guards_depths() {
        let mut flat = Image::new(3, 1);
        flat.px[0] = [1.0, 0.0, 0.0, 1.0];
        flat.px[1] = [0.0, 1.0, 0.0, 1.0];
        flat.px[2] = [0.0, 0.0, 1.0, 1.0];
        flat.channels.insert(Z_CHANNEL.into(), vec![4.0; 3]);
        flat.channels.insert("id".into(), vec![1.0, 2.0, 3.0]);
        let expected = ops::blur(&flat, 1.0, 2);
        let got = deep_blur(&flat, 1.0, 2, 0.01, 64).unwrap();
        assert_eq!(got.deep.as_ref().unwrap().counts, vec![1, 1, 1]);
        assert_eq!(got.deep.as_ref().unwrap().z, vec![4.0; 3]);
        for i in 0..3 {
            for c in 0..4 {
                assert!((got.px[i][c] - expected.px[i][c]).abs() < 1e-5);
            }
        }
        // AOVs are coverage-normalised straight values: the blurred
        // coverage-weighted AOV must equal the blurred AOV plane.
        let mut aov_plane = Image::new(3, 1);
        for i in 0..3 {
            let v = flat.channels["id"][i];
            aov_plane.px[i] = [v; 4];
        }
        let expected_aov = ops::blur(&aov_plane, 1.0, 2);
        let aov = &got.deep.as_ref().unwrap().aovs["id"];
        for i in 0..3 {
            assert!(
                (aov[i] * got.px[i][3] - expected_aov.px[i][0]).abs() < 1e-5,
                "AOV {i}: {} vs {}",
                aov[i] * got.px[i][3],
                expected_aov.px[i][0]
            );
        }

        // Two well-separated depths never blend into one another.
        let mut d = DeepFrame::new(3, 1);
        d.z = vec![1.0, 100.0, 1.0, 100.0, 1.0, 100.0];
        d.rgba = vec![
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        d.counts = vec![2, 2, 2];
        let two = Image::new(3, 1).with_deep(d);
        let blurred = deep_blur(&two, 1.0, 1, 0.01, 64).unwrap();
        let bd = blurred.deep.as_ref().unwrap();
        assert_eq!(bd.counts, vec![2, 2, 0]);
        assert_eq!(bd.z, vec![1.0, 100.0, 1.0, 100.0]);
        assert!((bd.rgba[2][0] - 1.0 / 3.0).abs() < 1e-5, "got {:?}", bd.rgba[2]);
        assert!((bd.rgba[3][2] - 1.0 / 3.0).abs() < 1e-5, "got {:?}", bd.rgba[3]);
    }

    #[test]
    fn deep_z_compose_keeps_deep_samples_of_the_nearer_layer() {
        let fg = deep_1x1(
            &[8.0, 2.0],
            &[[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]],
            &[1.0, 2.0],
        );
        let bg = deep_1x1(&[5.0], &[[0.0, 0.8, 0.0, 0.8]], &[3.0]);
        let out = deep_z_compose(&fg, &bg, DEPTH_SOURCE_Z_PASS, false, 0.0, 1.0, 64).unwrap();
        let d = out.deep.as_ref().unwrap();
        assert_eq!(d.z, vec![2.0, 8.0]);
        assert_eq!(d.aovs["id"], vec![2.0, 1.0]);

        let soft = deep_z_compose(&fg, &bg, DEPTH_SOURCE_Z_PASS, false, 0.0, 0.5, 64).unwrap();
        assert_eq!(soft.deep.as_ref().unwrap().z, vec![2.0, 5.0, 8.0]);
        assert!((soft.deep.as_ref().unwrap().rgba[0][3] - 0.25).abs() < 1e-6);

        // Flat inputs still use the exact legacy ZCompose result.
        let mut a = Image::filled(1, 1, [0.8, 0.0, 0.0, 0.8]);
        a.channels.insert(Z_CHANNEL.into(), vec![2.0]);
        let mut b = Image::filled(1, 1, [0.0, 0.4, 0.0, 0.4]);
        b.channels.insert(Z_CHANNEL.into(), vec![9.0]);
        let legacy = ops::z_compose(&a, &b, DEPTH_SOURCE_Z_PASS, false, 0.0, 1.0);
        let got = deep_z_compose(&a, &b, DEPTH_SOURCE_Z_PASS, false, 0.0, 1.0, 64).unwrap();
        assert_eq!(got.px, legacy.px);
    }

    #[test]
    fn deep_defocus_blurs_only_the_out_of_focus_layer() {
        let mut d = DeepFrame::new(3, 1);
        d.counts = vec![2, 2, 2];
        d.z = vec![2.0, 30.0, 2.0, 30.0, 2.0, 30.0];
        d.rgba = vec![
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        let src = Image::new(3, 1).with_deep(d);
        let out = deep_defocus(
            &src,
            None,
            DEPTH_SOURCE_Z_PASS,
            2.0,
            4.0,
            2.0,
            1.0,
            1.0,
            false,
            1.0,
            64,
        )
        .unwrap();
        let got = out.deep.as_ref().unwrap();
        assert_eq!(got.counts, vec![2, 1, 1]);
        // The z=2 plane stays sharp; the z=30 plane spreads across all three.
        assert_eq!(got.z, vec![2.0, 30.0, 30.0, 30.0]);
        assert!((out.px[0][0] - 1.0).abs() < 1e-5, "got {:?}", out.px[0]);
        assert!((out.px[1][0] - 0.0).abs() < 1e-5, "got {:?}", out.px[1]);
        assert!(out.px[1][2] > 0.0, "out-of-focus layer should spread: {:?}", out.px[1]);
    }
}
