//! Native warp operators: an editable grid mesh and animated heat shimmer.
//!
//! Both operators are CPU-side and sample from the canonical premultiplied
//! float image. GridWarp inverts a bilinear cell so the source pixel is found
//! for every destination pixel; HeatDistortion offsets the sample position
//! with a time-varying 3D value-noise field.

use rayon::prelude::*;

use super::{ops, Image};

type Uv = [f32; 2];

fn bilinear(q: &[Uv; 4], s: f32, t: f32) -> Uv {
    let top = [
        q[0][0] + (q[1][0] - q[0][0]) * s,
        q[0][1] + (q[1][1] - q[0][1]) * s,
    ];
    let bottom = [
        q[3][0] + (q[2][0] - q[3][0]) * s,
        q[3][1] + (q[2][1] - q[3][1]) * s,
    ];
    [
        top[0] + (bottom[0] - top[0]) * t,
        top[1] + (bottom[1] - top[1]) * t,
    ]
}

/// Newton inversion of a bilinear quad. Six iterations converge well within a
/// pixel for the gently curved cells an artist drags in the viewer.
fn inverse_bilinear(q: &[Uv; 4], p: Uv) -> Uv {
    let mut s = 0.5_f32;
    let mut t = 0.5_f32;
    for _ in 0..6 {
        let cur = bilinear(q, s, t);
        let dx_ds = (q[1][0] - q[0][0]) * (1.0 - t) + (q[2][0] - q[3][0]) * t;
        let dy_ds = (q[1][1] - q[0][1]) * (1.0 - t) + (q[2][1] - q[3][1]) * t;
        let dx_dt = (q[3][0] - q[0][0]) * (1.0 - s) + (q[2][0] - q[1][0]) * s;
        let dy_dt = (q[3][1] - q[0][1]) * (1.0 - s) + (q[2][1] - q[1][1]) * s;
        let det = dx_ds * dy_dt - dx_dt * dy_ds;
        if det.abs() < 1e-6 {
            break;
        }
        let rx = p[0] - cur[0];
        let ry = p[1] - cur[1];
        s = (s + (rx * dy_dt - ry * dx_dt) / det).clamp(0.0, 1.0);
        t = (t + (dx_ds * ry - dy_ds * rx) / det).clamp(0.0, 1.0);
    }
    [s, t]
}

fn sample_bilinear(img: &Image, u: f32, v: f32, clamp: bool) -> [f32; 4] {
    if clamp {
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        return img.sample(u * (img.w - 1).max(1) as f32, v * (img.h - 1).max(1) as f32, false);
    }
    if u < 0.0 || v < 0.0 || u > 1.0 || v > 1.0 {
        return [0.0; 4];
    }
    img.sample(u * (img.w - 1).max(1) as f32, v * (img.h - 1).max(1) as f32, false)
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

#[cfg(test)]
fn identity_grid(cols: usize, rows: usize) -> Vec<Uv> {
    let mut out = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            out.push([
                c as f32 / (cols - 1).max(1) as f32,
                r as f32 / (rows - 1).max(1) as f32,
            ]);
        }
    }
    out
}

fn catmull_scalar(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5
        * ((2.0 * p1)
            + (-p0 + p2) * t
            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
            + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn extrapolate2(a: Uv, b: Uv) -> Uv {
    [2.0 * a[0] - b[0], 2.0 * a[1] - b[1]]
}

/// Catmull-Rom needs one virtual point beyond each edge. Reflecting the edge
/// (rather than clamping to it) keeps a flat grid perfectly linear right up to
/// the image border, which is what a Fusion-style GridWarp mesh looks like.
fn grid_point(points: &[Uv], cols: usize, rows: usize, c: i32, r: i32) -> Uv {
    let at_col = |c: i32, r: usize| -> Uv {
        if (0..cols as i32).contains(&c) {
            return points[r * cols + c as usize];
        }
        if c < 0 {
            extrapolate2(points[r * cols], points[r * cols + 1])
        } else {
            let last = cols - 1;
            extrapolate2(points[r * cols + last], points[r * cols + last - 1])
        }
    };
    if (0..rows as i32).contains(&r) {
        return at_col(c, r as usize);
    }
    if r < 0 {
        extrapolate2(at_col(c, 0), at_col(c, 1))
    } else {
        let last = rows - 1;
        extrapolate2(at_col(c, last), at_col(c, last - 1))
    }
}

/// Bicubic Catmull-Rom position of one grid cell. This is the same curve the
/// viewer paints, so what the artist drags is what the renderer samples.
fn grid_surface(
    points: &[Uv],
    cols: usize,
    rows: usize,
    cell_c: usize,
    cell_r: usize,
    u: f32,
    v: f32,
) -> Uv {
    let mut column = [[0.0_f32; 2]; 4];
    for i in 0..4 {
        let c = cell_c as i32 - 1 + i as i32;
        let r0 = cell_r as i32 - 1;
        column[i][0] = catmull_scalar(
            grid_point(points, cols, rows, c, r0)[0],
            grid_point(points, cols, rows, c, r0 + 1)[0],
            grid_point(points, cols, rows, c, r0 + 2)[0],
            grid_point(points, cols, rows, c, r0 + 3)[0],
            v,
        );
        column[i][1] = catmull_scalar(
            grid_point(points, cols, rows, c, r0)[1],
            grid_point(points, cols, rows, c, r0 + 1)[1],
            grid_point(points, cols, rows, c, r0 + 2)[1],
            grid_point(points, cols, rows, c, r0 + 3)[1],
            v,
        );
    }
    [
        catmull_scalar(column[0][0], column[1][0], column[2][0], column[3][0], u),
        catmull_scalar(column[0][1], column[1][1], column[2][1], column[3][1], u),
    ]
}

/// Newton inversion of one smooth grid cell. A bilinear solve gives the first
/// estimate; finite differences then follow the Catmull-Rom surface.
fn inverse_surface(
    points: &[Uv],
    cols: usize,
    rows: usize,
    cell_c: usize,
    cell_r: usize,
    p: Uv,
) -> Uv {
    let corners = [
        grid_surface(points, cols, rows, cell_c, cell_r, 0.0, 0.0),
        grid_surface(points, cols, rows, cell_c, cell_r, 1.0, 0.0),
        grid_surface(points, cols, rows, cell_c, cell_r, 1.0, 1.0),
        grid_surface(points, cols, rows, cell_c, cell_r, 0.0, 1.0),
    ];
    let initial = inverse_bilinear(&corners, p);
    let (mut u, mut v) = (initial[0], initial[1]);
    let eps = 0.01_f32;
    for _ in 0..5 {
        let cur = grid_surface(points, cols, rows, cell_c, cell_r, u, v);
        let rx = p[0] - cur[0];
        let ry = p[1] - cur[1];
        if rx.abs() < 1e-5 && ry.abs() < 1e-5 {
            break;
        }
        let u0 = (u - eps).max(0.0);
        let u1 = (u + eps).min(1.0);
        let v0 = (v - eps).max(0.0);
        let v1 = (v + eps).min(1.0);
        let du = (u1 - u0).max(1e-4);
        let dv = (v1 - v0).max(1e-4);
        let sx = grid_surface(points, cols, rows, cell_c, cell_r, u1, v);
        let sy = grid_surface(points, cols, rows, cell_c, cell_r, u0, v);
        let tx = grid_surface(points, cols, rows, cell_c, cell_r, u, v1);
        let ty = grid_surface(points, cols, rows, cell_c, cell_r, u, v0);
        let dx_du = (sx[0] - sy[0]) / du;
        let dy_du = (sx[1] - sy[1]) / du;
        let dx_dv = (tx[0] - ty[0]) / dv;
        let dy_dv = (tx[1] - ty[1]) / dv;
        let det = dx_du * dy_dv - dx_dv * dy_du;
        if det.abs() < 1e-6 {
            break;
        }
        u = (u + (rx * dy_dv - ry * dx_dv) / det).clamp(0.0, 1.0);
        v = (v + (dx_du * ry - dy_du * rx) / det).clamp(0.0, 1.0);
    }
    [u, v]
}

fn cell_bbox(points: &[Uv], cols: usize, rows: usize, c: usize, r: usize) -> [f32; 4] {
    let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let mut include = |p: Uv| {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    };
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        include(grid_surface(points, cols, rows, c, r, t, 0.0));
        include(grid_surface(points, cols, rows, c, r, t, 1.0));
        include(grid_surface(points, cols, rows, c, r, 0.0, t));
        include(grid_surface(points, cols, rows, c, r, 1.0, t));
    }
    for i in 0..=3 {
        for j in 0..=3 {
            include(grid_surface(
                points,
                cols,
                rows,
                c,
                r,
                i as f32 / 3.0,
                j as f32 / 3.0,
            ));
        }
    }
    let pad = 0.008;
    [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]
}

/// Warp an image through an editable normalised control-point grid.
///
/// Inversion is solved on a capped-resolution field and bilinearly expanded
/// to the full image. That keeps a 4K plate responsive while preserving the
/// smooth Catmull-Rom mesh drawn in the viewer.
pub fn grid_warp(
    img: &Image,
    points: &[Uv],
    cols: usize,
    rows: usize,
    clamp: bool,
    mix: f32,
) -> Image {
    let cols = cols.max(2);
    let rows = rows.max(2);
    if points.len() != cols * rows {
        return img.clone();
    }
    let mix = mix.clamp(0.0, 1.0);
    let cells: Vec<(usize, usize, [f32; 4])> = (0..rows - 1)
        .flat_map(|r| {
            (0..cols - 1).map(move |c| (c, r, cell_bbox(points, cols, rows, c, r)))
        })
        .collect();

    let scale = (512.0_f32 / img.w.max(img.h).max(1) as f32).min(1.0);
    let fw = ((img.w.max(1) as f32 * scale).ceil() as usize).max(2);
    let fh = ((img.h.max(1) as f32 * scale).ceil() as usize).max(2);
    let mut field = vec![[0.0_f32; 2]; fw * fh];
    field
        .par_chunks_mut(fw)
        .enumerate()
        .for_each(|(fy, row)| {
            let py = fy as f32 / (fh - 1) as f32;
            for (fx, source) in row.iter_mut().enumerate() {
                let p = [fx as f32 / (fw - 1) as f32, py];
                let mut best: Option<(f32, Uv)> = None;
                for (c, r, bbox) in &cells {
                    if p[0] < bbox[0]
                        || p[0] > bbox[2]
                        || p[1] < bbox[1]
                        || p[1] > bbox[3]
                    {
                        continue;
                    }
                    let uv = inverse_surface(points, cols, rows, *c, *r, p);
                    let hit = grid_surface(points, cols, rows, *c, *r, uv[0], uv[1]);
                    let residual = (hit[0] - p[0]).powi(2) + (hit[1] - p[1]).powi(2);
                    if best.map(|(err, _)| residual < err).unwrap_or(true) {
                        best = Some((
                            residual,
                            [
                                (*c as f32 + uv[0]) / (cols - 1) as f32,
                                (*r as f32 + uv[1]) / (rows - 1) as f32,
                            ],
                        ));
                    }
                }
                *source = best.map(|(_, uv)| uv).unwrap_or(p);
            }
        });

    let mut out = Image::new(img.w, img.h);
    out.px
        .par_chunks_mut(img.w)
        .enumerate()
        .for_each(|(y, row)| {
            // The canonical coordinate system puts image pixel centres at
            // integer texel indices, so normalised 0..1 maps to 0..w-1.
            let gy = y as f32 / img.h.max(1).saturating_sub(1).max(1) as f32 * (fh - 1) as f32;
            let y0 = gy.floor() as usize;
            let y1 = (y0 + 1).min(fh - 1);
            let ty = gy - y0 as f32;
            for (x, dst_px) in row.iter_mut().enumerate() {
                let gx = x as f32 / img.w.max(1).saturating_sub(1).max(1) as f32 * (fw - 1) as f32;
                let x0 = gx.floor() as usize;
                let x1 = (x0 + 1).min(fw - 1);
                let tx = gx - x0 as f32;
                let a = field[y0 * fw + x0];
                let b = field[y0 * fw + x1];
                let c = field[y1 * fw + x0];
                let d = field[y1 * fw + x1];
                let mapped_u = (a[0] * (1.0 - tx) + b[0] * tx) * (1.0 - ty)
                    + (c[0] * (1.0 - tx) + d[0] * tx) * ty;
                let mapped_v = (a[1] * (1.0 - tx) + b[1] * tx) * (1.0 - ty)
                    + (c[1] * (1.0 - tx) + d[1] * tx) * ty;
                let px = x as f32 / img.w.max(1).saturating_sub(1).max(1) as f32;
                let py = y as f32 / img.h.max(1).saturating_sub(1).max(1) as f32;
                let u = px + (mapped_u - px) * mix;
                let v = py + (mapped_v - py) * mix;
                *dst_px = sample_bilinear(img, u, v, clamp);
            }
        });
    out
}

/// Heat shimmer driven by two evolving 3D noise fields. `direction` follows
/// the inspector's Omni/Up/Down/Left/Right ordering.
#[allow(clippy::too_many_arguments)]
pub fn heat_distortion(
    img: &Image,
    amplitude: f32,
    scale: f32,
    octaves: i32,
    seed: i32,
    evolution: f32,
    frame: i32,
    direction: usize,
    clamp: bool,
    mix: f32,
) -> Image {
    let mut out = Image::new(img.w, img.h);
    let s = scale.max(2.0);
    let t = frame as f32 * evolution;
    let mix = mix.clamp(0.0, 1.0);
    out.px
        .par_chunks_mut(img.w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, dst_px) in row.iter_mut().enumerate() {
                let mut acc_u = 0.0_f32;
                let mut acc_v = 0.0_f32;
                let mut norm = 0.0_f32;
                let mut amp = 0.5_f32;
                let mut freq = 1.0_f32;
                for _ in 0..octaves.max(1) {
                    acc_u += ops::value_noise_3d(
                        x as f32 / s * freq,
                        y as f32 / s * freq,
                        t * freq,
                        seed as u32 + freq as u32,
                    ) * amp;
                    acc_v += ops::value_noise_3d(
                        x as f32 / s * freq + 31.7,
                        y as f32 / s * freq + 17.3,
                        t * freq + 5.2,
                        seed as u32 + 17 + freq as u32,
                    ) * amp;
                    norm += amp;
                    amp *= 0.5;
                    freq *= 2.0;
                }
                let u = (acc_u / norm.max(1e-6)).clamp(0.0, 1.0);
                let v = (acc_v / norm.max(1e-6)).clamp(0.0, 1.0);
                let (dx, dy) = match direction {
                    1 => ((u - 0.5) * 0.7, -(0.25 + v * 0.5)),
                    2 => ((u - 0.5) * 0.7, 0.25 + v * 0.5),
                    3 => (-(0.25 + u * 0.5), (v - 0.5) * 0.7),
                    4 => (0.25 + u * 0.5, (v - 0.5) * 0.7),
                    _ => ((u - 0.5) * 2.0, (v - 0.5) * 2.0),
                };
                let iw = img.w.max(1).saturating_sub(1).max(1) as f32;
                let ih = img.h.max(1).saturating_sub(1).max(1) as f32;
                let sx = x as f32 / iw + dx * amplitude / iw;
                let sy = y as f32 / ih + dy * amplitude / ih;
                let original = img.px[y * img.w + x];
                let mapped = sample_bilinear(img, sx, sy, clamp);
                *dst_px = lerp4(original, mapped, mix);
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> Image {
        let mut img = Image::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                img.px[y * 8 + x] = if (x / 2 + y / 2) % 2 == 0 {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
            }
        }
        img
    }

    fn gradient() -> Image {
        let (w, h) = (16, 12);
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.px[y * w + x] = [
                    x as f32 / (w - 1) as f32,
                    y as f32 / (h - 1) as f32,
                    0.5,
                    1.0,
                ];
            }
        }
        img
    }

    #[test]
    fn identity_grid_leaves_the_image_unchanged() {
        // A smooth gradient is exactly reconstructible by the bilinear source
        // sampler. A hard checker would legitimately soften at its edges.
        let src = gradient();
        let points = identity_grid(3, 3);
        let out = grid_warp(&src, &points, 3, 3, true, 1.0);
        for (a, b) in out.px.iter().zip(src.px.iter()) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 0.02, "{} != {}", a[c], b[c]);
            }
        }
    }

    #[test]
    fn moving_a_grid_point_displaces_pixels() {
        let src = checker();
        let mut points = identity_grid(3, 3);
        points[4] = [0.8, 0.8];
        let out = grid_warp(&src, &points, 3, 3, true, 1.0);
        let changed = out
            .px
            .iter()
            .zip(src.px.iter())
            .filter(|(a, b)| (a[0] - b[0]).abs() > 0.05)
            .count();
        assert!(changed > 0, "warped grid must move some pixels");
    }

    #[test]
    fn heat_distortion_evolves_with_time_and_respects_mix() {
        let src = checker();
        let still = heat_distortion(&src, 8.0, 24.0, 2, 3, 0.0, 1, 0, true, 1.0);
        assert_ne!(still.px, src.px);
        let later = heat_distortion(&src, 8.0, 24.0, 2, 3, 0.05, 40, 0, true, 1.0);
        assert_ne!(still.px, later.px);
        let zero = heat_distortion(&src, 8.0, 24.0, 2, 3, 0.05, 40, 0, true, 0.0);
        assert_eq!(zero.px, src.px);
    }
}
