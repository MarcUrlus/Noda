//! Clean-room rebuild of the filter-style operators described in
//! `docs/cleanroom/spec-warp-keying.md` sections 4-7.
//!
//! Only the behaviour described in that document is used.  All sampling and
//! convolution helpers below are private so this module does not depend on any
//! existing implementation details.

use super::{AlphaState, Image};
use rayon::prelude::*;

// ---------------------------------------------------------------------------
// Small private helpers
// ---------------------------------------------------------------------------

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
        lerp(a[3], b[3], t),
    ]
}

#[inline]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn luminance(p: [f32; 4]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// Convert premultiplied RGB to straight RGB.
fn straight_image(img: &Image) -> Image {
    let mut out = img.clone();
    out.px.par_iter_mut().for_each(|p| {
        let a = p[3];
        if a.abs() > 1e-4 {
            for c in 0..3 {
                p[c] = finite_or(p[c] / a, 0.0);
            }
        } else {
            for c in 0..3 {
                p[c] = 0.0;
            }
        }
    });
    out.alpha_state = AlphaState::Straight;
    out
}

/// Convert straight RGB back to premultiplied RGB.
fn premultiply_image(img: &Image) -> Image {
    let mut out = img.clone();
    out.px.par_iter_mut().for_each(|p| {
        let a = p[3];
        for c in 0..3 {
            p[c] = finite_or(p[c] * a, 0.0);
        }
    });
    out.alpha_state = AlphaState::Premultiplied;
    out
}

/// Fetch one pixel.  When `black_outside` is false the coordinate is clamped
/// into the image instead of returning transparent black.
#[inline]
fn fetch(img: &Image, xi: isize, yi: isize, black_outside: bool) -> [f32; 4] {
    let w = img.w as isize;
    let h = img.h as isize;
    if xi < 0 || yi < 0 || xi >= w || yi >= h {
        if black_outside {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            let cx = xi.clamp(0, w - 1) as usize;
            let cy = yi.clamp(0, h - 1) as usize;
            img.px[cy * img.w + cx]
        }
    } else {
        img.px[yi as usize * img.w + xi as usize]
    }
}

fn sample_nearest(img: &Image, x: f32, y: f32, black_outside: bool) -> [f32; 4] {
    fetch(img, x.round() as isize, y.round() as isize, black_outside)
}

fn sample_bilinear(img: &Image, x: f32, y: f32, black_outside: bool) -> [f32; 4] {
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = x - x0;
    let fy = y - y0;
    let xi = x0 as isize;
    let yi = y0 as isize;
    let p00 = fetch(img, xi, yi, black_outside);
    let p10 = fetch(img, xi + 1, yi, black_outside);
    let p01 = fetch(img, xi, yi + 1, black_outside);
    let p11 = fetch(img, xi + 1, yi + 1, black_outside);
    let mut out = [0.0; 4];
    for c in 0..4 {
        let a = lerp(p00[c], p10[c], fx);
        let b = lerp(p01[c], p11[c], fx);
        out[c] = lerp(a, b, fy);
    }
    out
}

/// 0 = nearest, 1 = bilinear; anything else falls back to nearest.
fn sample_img(img: &Image, x: f32, y: f32, filter: usize, black_outside: bool) -> [f32; 4] {
    if !x.is_finite() || !y.is_finite() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    if filter == 1 {
        sample_bilinear(img, x, y, black_outside)
    } else {
        sample_nearest(img, x, y, black_outside)
    }
}

fn box_blur_1d(vals: &[f32], radius: usize) -> Vec<f32> {
    let n = vals.len();
    let mut out = vec![0.0; n];
    let width = 2 * radius + 1;
    for i in 0..n {
        let mut sum = 0.0;
        for k in 0..width {
            let idx = (i as isize + k as isize - radius as isize).clamp(0, n as isize - 1) as usize;
            sum += vals[idx];
        }
        out[i] = sum / width as f32;
    }
    out
}

fn blur_pass(img: &Image, radius: f32, horizontal: bool) -> Image {
    let r = radius.max(0.0).round() as usize;
    let mut out = img.clone();
    if r == 0 {
        return out;
    }
    if horizontal {
        out.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
            for c in 0..4 {
                let col: Vec<f32> = (0..img.w).map(|x| img.px[y * img.w + x][c]).collect();
                let blurred = box_blur_1d(&col, r);
                for x in 0..img.w {
                    row[x][c] = blurred[x];
                }
            }
        });
    } else {
        // Vertical columns are independent. Filter each column once on the
        // pool, then scatter the finished columns back row by row.
        let columns: Vec<Vec<[f32; 4]>> = (0..img.w)
            .into_par_iter()
            .map(|x| {
                let mut column: Vec<[f32; 4]> =
                    (0..img.h).map(|y| img.px[y * img.w + x]).collect();
                for c in 0..4 {
                    let values: Vec<f32> = column.iter().map(|p| p[c]).collect();
                    let blurred = box_blur_1d(&values, r);
                    for (p, value) in column.iter_mut().zip(blurred) {
                        p[c] = value;
                    }
                }
                column
            })
            .collect();
        out.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                *dst = columns[x][y];
            }
        });
    }
    out
}

/// Separable box blur repeated `passes` times (two 1-D passes per iteration).
fn blur(img: &Image, radius: f32, passes: usize) -> Image {
    let mut cur = img.clone();
    let r = finite_or(radius, 0.0).max(0.0);
    for _ in 0..passes {
        cur = blur_pass(&cur, r, true);
        cur = blur_pass(&cur, r, false);
    }
    cur
}

/// Blend `work` over `original` with `mix` clamped to [0, 1].
fn blend(original: &Image, work: &Image, mix: f32) -> Image {
    let t = finite_or(mix, 0.0).clamp(0.0, 1.0);
    if t <= 0.0 {
        return original.clone();
    }
    let mut out = original.clone();
    let len = out.px.len().min(work.px.len());
    out.px[..len]
        .par_iter_mut()
        .zip(original.px[..len].par_iter())
        .zip(work.px[..len].par_iter())
        .for_each(|((dst, a), b)| *dst = lerp4(*a, *b, t));
    out
}

// ---------------------------------------------------------------------------
// 4. EdgeDetect
// ---------------------------------------------------------------------------

/// Gradient of a single channel at `(x, y)` using clamped 3x3 neighbours.
/// Returns `(gx, gy)`.
fn channel_gradient(
    src: &Image,
    x: usize,
    y: usize,
    c: usize,
    filter: usize,
) -> (f32, f32) {
    let tl = fetch(src, x as isize - 1, y as isize - 1, false)[c];
    let t = fetch(src, x as isize, y as isize - 1, false)[c];
    let tr = fetch(src, x as isize + 1, y as isize - 1, false)[c];
    let l = fetch(src, x as isize - 1, y as isize, false)[c];
    let r = fetch(src, x as isize + 1, y as isize, false)[c];
    let bl = fetch(src, x as isize - 1, y as isize + 1, false)[c];
    let b = fetch(src, x as isize, y as isize + 1, false)[c];
    let br = fetch(src, x as isize + 1, y as isize + 1, false)[c];

    match filter {
        1 => {
            // Sobel.
            let gx = (tr + 2.0 * r + br - tl - 2.0 * l - bl) * 0.125;
            let gy = (bl + 2.0 * b + br - tl - 2.0 * t - tr) * 0.125;
            (gx, gy)
        }
        2 => {
            // Rotation-invariant derivative: central difference reinforced by
            // the four diagonal differences.
            let k = std::f32::consts::FRAC_1_SQRT_2;
            let gx = ((r - l) + k * ((tr - tl) + (br - bl))) * 0.25;
            let gy = ((b - t) + k * ((bl - tl) + (br - tr))) * 0.25;
            (gx, gy)
        }
        // 0 (central), 3 (pre-blurred derivative) and any unknown value all
        // use the plain central difference.
        _ => ((r - l) * 0.5, (b - t) * 0.5),
    }
}

fn rect_min_filter(mag: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut out = vec![0.0; mag.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let mut m = f32::INFINITY;
            for yy in y.saturating_sub(radius)..=(y + radius).min(h - 1) {
                for xx in x.saturating_sub(radius)..=(x + radius).min(w - 1) {
                    m = m.min(mag[yy * w + xx]);
                }
            }
            *dst = m;
        }
    });
    out
}

fn scalar_at(mag: &[f32], w: usize, h: usize, xi: isize, yi: isize) -> f32 {
    if xi < 0 || yi < 0 || xi >= w as isize || yi >= h as isize {
        0.0
    } else {
        mag[yi as usize * w + xi as usize]
    }
}

fn non_max_suppress(mag: &[f32], dir: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let mut out = mag.to_vec();
    out.par_iter_mut().enumerate().for_each(|(i, dst)| {
        let m = mag[i];
        if m <= 0.0 {
            return;
        }
        let dx = dir[i][0];
        let dy = dir[i][1];
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-8 {
            return;
        }
        let ux = dx / len;
        let uy = dy / len;
        let x = (i % w) as isize;
        let y = (i / w) as isize;
        let ahead = scalar_at(mag, w, h, x + ux.round() as isize, y + uy.round() as isize);
        let behind = scalar_at(mag, w, h, x - ux.round() as isize, y - uy.round() as isize);
        if ahead > m || behind > m {
            *dst = 0.0;
        }
    });
    out
}

pub fn edge_detect(
    img: &Image,
    filter: usize,
    multi_channel: usize,
    blur_size: f32,
    erode_size: f32,
    nms: bool,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let mut src = if unpremult {
        straight_image(img)
    } else {
        img.clone()
    };

    // Filters >= 3 use a pre-blurred derivative; a positive blur_size
    // overrides both the radius and the filter choice.
    if finite_or(blur_size, 0.0) > 0.0 || filter >= 3 {
        let radius = if finite_or(blur_size, 0.0) > 0.0 {
            blur_size
        } else {
            1.0
        };
        src = blur(&src, radius, 2);
    }

    let (w, h) = (src.w, src.h);
    let mut mag = vec![0.0f32; w * h];
    let mut dir = vec![[0.0f32; 2]; w * h];

    mag.par_chunks_mut(w)
        .zip(dir.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (mag_row, dir_row))| {
        for x in 0..w {
            let mut gx = [0.0f32; 4];
            let mut gy = [0.0f32; 4];
            for c in 0..4 {
                let (a, b) = channel_gradient(&src, x, y, c, filter);
                gx[c] = finite_or(a, 0.0);
                gy[c] = finite_or(b, 0.0);
            }

            let (dx, dy) = match multi_channel {
                0 => (gx[3], gy[3]),
                1 => {
                    let mut sx = 0.0;
                    let mut sy = 0.0;
                    for c in 0..4 {
                        sx += gx[c];
                        sy += gy[c];
                    }
                    (sx * 0.25, sy * 0.25)
                }
                _ => (
                    0.2126 * gx[0] + 0.7152 * gx[1] + 0.0722 * gx[2],
                    0.2126 * gy[0] + 0.7152 * gy[1] + 0.0722 * gy[2],
                ),
            };
            dir_row[x] = [dx, dy];

            let m = match multi_channel {
                0 => (gx[3] * gx[3] + gy[3] * gy[3]).sqrt(),
                1 => {
                    let mut s = 0.0;
                    for c in 0..4 {
                        s += gx[c] * gx[c] + gy[c] * gy[c];
                    }
                    (s * 0.25).sqrt()
                }
                _ => (dx * dx + dy * dy).sqrt(),
            };
            mag_row[x] = finite_or(m, 0.0);
        }
        });

    if finite_or(erode_size, 0.0) > 0.0 {
        let r = finite_or(erode_size, 0.0).max(0.0).round() as usize;
        if r > 0 {
            mag = rect_min_filter(&mag, w, h, r);
        }
    }

    if nms {
        mag = non_max_suppress(&mag, &dir, w, h);
    }

    let t = finite_or(mix_amt, 0.0).clamp(0.0, 1.0);
    if t <= 0.0 {
        return img.clone();
    }
    let mut out = img.clone();
    let len = out.px.len().min(mag.len());
    out.px[..len]
        .par_iter_mut()
        .zip(img.px[..len].par_iter())
        .zip(mag[..len].par_iter())
        .for_each(|((dst, src), m)| {
            let m = m.clamp(0.0, 1.0);
            *dst = lerp4(*src, [m, m, m, 1.0], t);
        });
    out
}

// ---------------------------------------------------------------------------
// 5. Soften
// ---------------------------------------------------------------------------

pub fn soften(
    img: &Image,
    amount: f32,
    size: [f32; 2],
    uniform: bool,
    filter: usize,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let sx = finite_or(size[0], 0.0).max(0.0);
    let sy = finite_or(if uniform { size[0] } else { size[1] }, 0.0).max(0.0);
    let average = (sx + sy) * 0.5;

    let (divisor, passes) = match filter {
        2 => (2.0, 1),
        3 => (3.0, 2),
        4 => (2.4, 2),
        _ => (2.4, 3),
    };
    let radius = average / divisor;

    let base = if unpremult {
        straight_image(img)
    } else {
        img.clone()
    };
    let blurred = blur(&base, radius, passes);
    let a = finite_or(amount, 0.0).clamp(0.0, 1.0);
    let mut work = blend(&base, &blurred, a);
    if unpremult {
        work = premultiply_image(&work);
    }
    blend(img, &work, mix_amt)
}

// ---------------------------------------------------------------------------
// 6. DirectionalBlur
// ---------------------------------------------------------------------------

/// Apply scale, skew and rotation about `center`, then add `translate`.
fn transform_point(
    p: [f32; 2],
    translate: [f32; 2],
    rotate: f32,
    scale: [f32; 2],
    uniform: bool,
    skew_x: f32,
    skew_y: f32,
    skew_order: usize,
    center: [f32; 2],
) -> [f32; 2] {
    let sx = scale[0];
    let sy = if uniform { scale[0] } else { scale[1] };
    let mut q = [p[0] - center[0], p[1] - center[1]];
    q[0] *= sx;
    q[1] *= sy;
    if skew_order == 0 {
        q[0] += skew_x * q[1];
        q[1] += skew_y * q[0];
    } else {
        q[1] += skew_y * q[0];
        q[0] += skew_x * q[1];
    }
    let (c, s) = (rotate.cos(), rotate.sin());
    let rx = q[0] * c - q[1] * s;
    let ry = q[0] * s + q[1] * c;
    [rx + center[0] + translate[0], ry + center[1] + translate[1]]
}

#[allow(clippy::too_many_arguments)]
pub fn directional_blur(
    img: &Image,
    translate: [f32; 2],
    rotate: f32,
    scale: [f32; 2],
    uniform: bool,
    skew_x: f32,
    skew_y: f32,
    skew_order: usize,
    amount: f32,
    center: [f32; 2],
    invert: bool,
    filter: usize,
    samples: i32,
    centered: bool,
    fading: f32,
    clamp_output: bool,
    black_outside: bool,
    mix_amt: f32,
) -> Image {
    let tmix = finite_or(mix_amt, 0.0).clamp(0.0, 1.0);
    if tmix <= 0.0 {
        return img.clone();
    }

    let n = finite_or(samples as f32, 1.0).round().clamp(1.0, 64.0) as usize;
    let (start, end) = if centered { (-0.5, 0.5) } else { (0.0, 1.0) };
    let amt = finite_or(amount, 0.0);
    let fade = finite_or(fading, 0.0);
    let center = [finite_or(center[0], 0.0), finite_or(center[1], 0.0)];
    let translate = [finite_or(translate[0], 0.0), finite_or(translate[1], 0.0)];
    let rotate = finite_or(rotate, 0.0);
    let scale = [finite_or(scale[0], 1.0), finite_or(scale[1], 1.0)];
    let skew_x = finite_or(skew_x, 0.0);
    let skew_y = finite_or(skew_y, 0.0);

    let mut work = img.clone();
    for y in 0..img.h {
        for x in 0..img.w {
            let idx = y * img.w + x;
            let p = [x as f32, y as f32];
            let tp = transform_point(
                p, translate, rotate, scale, uniform, skew_x, skew_y, skew_order, center,
            );
            let mut vx = finite_or(tp[0] - p[0], 0.0) * amt;
            let mut vy = finite_or(tp[1] - p[1], 0.0) * amt;
            if invert {
                vx = -vx;
                vy = -vy;
            }

            let mut acc = [0.0f32; 4];
            let mut weight_sum = 0.0;
            for i in 0..n {
                let t = if n > 1 {
                    start + (end - start) * (i as f32) / ((n - 1) as f32)
                } else {
                    (start + end) * 0.5
                };
                let tn = if n > 1 { i as f32 / ((n - 1) as f32) } else { 0.5 };
                let mut weight = 1.0 - fade * tn;
                if !weight.is_finite() || weight < 0.0 {
                    weight = 0.0;
                }
                let sx = p[0] + vx * t;
                let sy = p[1] + vy * t;
                let s = sample_img(img, sx, sy, filter, black_outside);
                for c in 0..4 {
                    acc[c] += s[c] * weight;
                }
                weight_sum += weight;
            }

            let mut res = [0.0f32; 4];
            for c in 0..4 {
                if weight_sum > 1e-6 {
                    res[c] = finite_or(acc[c] / weight_sum, img.px[idx][c]);
                } else {
                    res[c] = img.px[idx][c];
                }
            }
            if clamp_output {
                for c in 0..4 {
                    res[c] = finite_or(res[c], 0.0).clamp(0.0, 1.0);
                }
            }
            work.px[idx] = res;
        }
    }

    blend(img, &work, tmix)
}

// ---------------------------------------------------------------------------
// 7. Godray
// ---------------------------------------------------------------------------

fn zoom_factor(s: f32, amount: f32, t: f32, invert: bool) -> f32 {
    let mut z = 1.0 + (s - 1.0) * amount * t;
    if !z.is_finite() || z.abs() < 1e-6 {
        z = 1e-6;
    }
    if invert {
        z = 1.0 / z;
        if !z.is_finite() {
            z = 1.0;
        }
    }
    z
}

#[allow(clippy::too_many_arguments)]
pub fn godray(
    img: &Image,
    rotate: f32,
    scale: [f32; 2],
    uniform: bool,
    skew_x: f32,
    skew_y: f32,
    skew_order: usize,
    amount: f32,
    center: [f32; 2],
    invert: bool,
    filter: usize,
    clamp_output: bool,
    black_outside: bool,
    from_color: [f32; 4],
    to_color: [f32; 4],
    gamma: [f32; 4],
    steps: i32,
    use_max: bool,
    mix_amt: f32,
) -> Image {
    let tmix = finite_or(mix_amt, 0.0).clamp(0.0, 1.0);
    if tmix <= 0.0 {
        return img.clone();
    }

    let n = 1usize << (finite_or(steps as f32, 0.0).round().clamp(0.0, 8.0) as usize);
    let cx = finite_or(center[0], 0.5) * (img.w as f32 - 1.0);
    let cy = finite_or(center[1], 0.5) * (img.h as f32 - 1.0);
    let sx = finite_or(scale[0], 1.0);
    let sy = finite_or(if uniform { scale[0] } else { scale[1] }, 1.0);
    let amt = finite_or(amount, 0.0);
    let rotate = finite_or(rotate, 0.0);
    let skew_x = finite_or(skew_x, 0.0);
    let skew_y = finite_or(skew_y, 0.0);
    let (cr, sr) = (rotate.cos(), rotate.sin());

    let mut work = img.clone();
    for y in 0..img.h {
        for x in 0..img.w {
            let idx = y * img.w + x;
            let px = x as f32;
            let py = y as f32;
            let qx = px - cx;
            let qy = py - cy;
            let rx = qx * cr - qy * sr;
            let ry = qx * sr + qy * cr;
            let mut sqx = rx;
            let mut sqy = ry;
            if skew_order == 0 {
                sqx += skew_x * sqy;
                sqy += skew_y * sqx;
            } else {
                sqy += skew_y * sqx;
                sqx += skew_x * sqy;
            }

            let mut acc = if use_max {
                [f32::NEG_INFINITY; 4]
            } else {
                [0.0f32; 4]
            };

            for i in 0..n {
                let t = if n > 1 { i as f32 / ((n - 1) as f32) } else { 0.5 };
                let zx = zoom_factor(sx, amt, t, invert);
                let zy = zoom_factor(sy, amt, t, invert);
                let spx = cx + sqx / zx;
                let spy = cy + sqy / zy;
                let s = sample_img(img, spx, spy, filter, black_outside);
                for c in 0..4 {
                    if use_max {
                        acc[c] = acc[c].max(s[c]);
                    } else {
                        acc[c] += s[c];
                    }
                }
            }

            let mut accum = [0.0f32; 4];
            for c in 0..4 {
                let v = if use_max {
                    acc[c]
                } else {
                    acc[c] / n as f32
                };
                accum[c] = finite_or(v, img.px[idx][c]);
            }

            let l = luminance(accum).clamp(0.0, 1.0);
            let base = l.max(1e-6);
            let mut res = [0.0f32; 4];
            for c in 0..4 {
                let g = finite_or(gamma[c], 1.0);
                let g = if g.abs() > 1e-6 { g } else { 1.0 };
                let t = base.powf(g).clamp(0.0, 1.0);
                res[c] = finite_or(lerp(from_color[c], to_color[c], t), 0.0);
            }
            if clamp_output {
                for c in 0..4 {
                    res[c] = res[c].clamp(0.0, 1.0);
                }
            }
            work.px[idx] = res;
        }
    }

    blend(img, &work, tmix)
}

// ---------------------------------------------------------------------------
// Tests from spec section 9 (items 4, 6 and 7).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-4;

    fn gradient(w: usize, h: usize) -> Image {
        let mut im = Image::new(w, h);
        let dw = (w.saturating_sub(1)).max(1) as f32;
        let dh = (h.saturating_sub(1)).max(1) as f32;
        for y in 0..h {
            for x in 0..w {
                im.px[y * w + x] = [
                    x as f32 / dw,
                    y as f32 / dh,
                    0.5,
                    1.0,
                ];
            }
        }
        im
    }

    fn assert_pixels_close(a: &Image, b: &Image, eps: f32) {
        assert_eq!(a.w, b.w);
        assert_eq!(a.h, b.h);
        for (pa, pb) in a.px.iter().zip(b.px.iter()) {
            for c in 0..4 {
                assert!(
                    (pa[c] - pb[c]).abs() <= eps,
                    "channel {} differs: {} vs {}",
                    c,
                    pa[c],
                    pb[c]
                );
            }
        }
    }

    /// Spec item 4: mix = 0 returns the original image (edge-detect part).
    #[test]
    fn edge_detect_mix_zero_returns_original() {
        let src = gradient(6, 5);
        let out = edge_detect(&src, 0, 1, 0.0, 0.0, false, false, 0.0);
        assert_pixels_close(&src, &out, EPS);
    }

    /// Spec item 6: EdgeDetect returns a grey matte with alpha 1.
    #[test]
    fn edge_detect_returns_grey_matte_with_unit_alpha() {
        let src = gradient(8, 8);
        let out = edge_detect(&src, 0, 1, 0.0, 0.0, false, false, 1.0);
        for p in &out.px {
            assert!((p[0] - p[1]).abs() <= EPS);
            assert!((p[1] - p[2]).abs() <= EPS);
            assert!((p[3] - 1.0).abs() <= EPS);
        }
    }

    /// Spec item 7: Soften with amount 0 returns the original image.
    #[test]
    fn soften_amount_zero_returns_original() {
        let src = gradient(7, 6);
        let out = soften(&src, 0.0, [3.0, 2.0], false, 0, false, 1.0);
        assert_pixels_close(&src, &out, EPS);
    }
}
