use super::Image;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LensParams {
    pub k1: f32,
    pub k2: f32,
    pub center: [f32; 2],
    pub squeeze: f32,
    pub asymmetric: [f32; 2],
}

impl Default for LensParams {
    fn default() -> Self {
        LensParams {
            k1: 0.0,
            k2: 0.0,
            center: [0.0, 0.0],
            squeeze: 1.0,
            asymmetric: [0.0, 0.0],
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct LensDistortionParams {
    pub lens: LensParams,
    pub direction: usize,
    pub output_mode: usize,
    pub filter: usize,
    pub black_outside: bool,
    pub mix: f32,
}

fn nonzero(v: f32) -> f32 {
    if v.abs() < 1e-8 {
        v.signum() * 1e-8
    } else {
        v
    }
}

pub fn radial_undistort(point: [f32; 2], params: LensParams) -> [f32; 2] {
    let cx = params.center[0];
    let cy = params.center[1];
    let x = point[0] - cx;
    let y = point[1] - cy;
    let r2 = x * x + y * y;
    let base = params.k2 * r2 + params.k1;
    let sq = params.squeeze.max(0.001);
    let ky = 1.0 + base * r2 + params.asymmetric[1] * x * x;
    let kx = 1.0 + (base * r2 + params.asymmetric[0] * y * y) / sq;
    let yp = y / nonzero(ky) + cy;
    let xp = x / nonzero(kx) + cx;
    [xp, yp]
}

pub fn radial_distort(point: [f32; 2], params: LensParams) -> [f32; 2] {
    let mut p = point;
    let eps = 1e-4f32;
    for _ in 0..16 {
        let f = radial_undistort(p, params);
        let rx = point[0] - f[0];
        let ry = point[1] - f[1];
        if rx.abs() < 1e-7 && ry.abs() < 1e-7 {
            break;
        }
        let fx = radial_undistort([p[0] + eps, p[1]], params);
        let fy = radial_undistort([p[0], p[1] + eps], params);
        let a = (fx[0] - f[0]) / eps;
        let b = (fy[0] - f[0]) / eps;
        let c = (fx[1] - f[1]) / eps;
        let d = (fy[1] - f[1]) / eps;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return point;
        }
        let mut nx = (d * rx - b * ry) / det;
        let mut ny = (a * ry - c * rx) / det;
        if !nx.is_finite() || !ny.is_finite() {
            return point;
        }
        let step = nx.hypot(ny);
        if step > 4.0 {
            let s = 4.0 / step;
            nx *= s;
            ny *= s;
        }
        p[0] += nx;
        p[1] += ny;
        if !p[0].is_finite() || !p[1].is_finite() {
            return point;
        }
    }
    p
}

fn nearest_pixel(img: &Image, ix: i32, iy: i32) -> [f32; 4] {
    if ix < 0 || iy < 0 || (ix as usize) >= img.w || (iy as usize) >= img.h {
        [0.0, 0.0, 0.0, 0.0]
    } else {
        img.px[iy as usize * img.w + ix as usize]
    }
}

pub fn lens_distortion(img: &Image, params: LensDistortionParams) -> Image {
    let w = img.w;
    let h = img.h;
    let wm1 = w.saturating_sub(1) as f32;
    let hm1 = h.saturating_sub(1) as f32;
    let half = (wm1.max(hm1) * 0.5).max(1e-6);
    let denom_x = (w.saturating_sub(1)).max(1) as f32;
    let denom_y = (h.saturating_sub(1)).max(1) as f32;
    let cx0 = wm1 * 0.5;
    let cy0 = hm1 * 0.5;
    let mix = params.mix.clamp(0.0, 1.0);

    let mut out = Image::new(w, h);
    out.channels = img.channels.clone();

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let p = [(x as f32 - cx0) / half, (y as f32 - cy0) / half];
            let pp = if params.direction == 0 {
                radial_undistort(p, params.lens)
            } else {
                radial_distort(p, params.lens)
            };

            // sx/sy are normalised coordinates in [0, 1] across the image.
            let sx = pp[0] * half / denom_x + 0.5;
            let sy = pp[1] * half / denom_y + 0.5;

            if params.output_mode == 1 {
                out.px[idx] = [
                    sx.clamp(0.0, 1.0),
                    (1.0 - sy).clamp(0.0, 1.0),
                    0.0,
                    1.0,
                ];
                continue;
            }

            // Convert the normalised map to pixel coordinates for sampling.
            let src_x = sx * denom_x;
            let src_y = sy * denom_y;

            let sampled = if params.filter == 0 {
                let (q_x, q_y) = if params.black_outside {
                    (src_x, src_y)
                } else {
                    (src_x.clamp(0.0, wm1), src_y.clamp(0.0, hm1))
                };
                nearest_pixel(img, q_x.round() as i32, q_y.round() as i32)
            } else if params.black_outside {
                img.sample(src_x, src_y, false)
            } else {
                img.sample(src_x.clamp(0.0, wm1), src_y.clamp(0.0, hm1), false)
            };

            let orig = img.px[idx];
            for c in 0..4 {
                out.px[idx][c] = orig[c] + (sampled[c] - orig[c]) * mix;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        let dw = (w.saturating_sub(1)).max(1) as f32;
        let dh = (h.saturating_sub(1)).max(1) as f32;
        for y in 0..h {
            for x in 0..w {
                img.px[y * w + x] = [x as f32 / dw, y as f32 / dh, 0.25, 1.0];
            }
        }
        img
    }

    #[test]
    fn zero_lens_coefficients_leave_gradient_unchanged() {
        let img = gradient(16, 16);
        let params = LensDistortionParams {
            lens: LensParams::default(),
            direction: 0,
            output_mode: 0,
            filter: 1,
            black_outside: false,
            mix: 1.0,
        };
        let out = lens_distortion(&img, params);
        assert_eq!(out.w, img.w);
        assert_eq!(out.h, img.h);
        for i in 0..img.px.len() {
            for c in 0..4 {
                assert!(
                    (out.px[i][c] - img.px[i][c]).abs() < 1e-3,
                    "pixel {} channel {} got {} expected {}",
                    i,
                    c,
                    out.px[i][c],
                    img.px[i][c]
                );
            }
        }
    }

    #[test]
    fn lens_uv_centre_and_top_left() {
        let img = Image::new(15, 15);
        let params = LensDistortionParams {
            lens: LensParams::default(),
            direction: 0,
            output_mode: 1,
            filter: 1,
            black_outside: false,
            mix: 1.0,
        };
        let out = lens_distortion(&img, params);
        let w = 15;
        let centre = out.px[7 * w + 7];
        assert!((centre[0] - 0.5).abs() < 1e-3, "u centre {}", centre[0]);
        assert!((centre[1] - 0.5).abs() < 1e-3, "v centre {}", centre[1]);
        assert!((centre[2] - 0.0).abs() < 1e-6);
        assert!((centre[3] - 1.0).abs() < 1e-6);
        let top_left = out.px[0];
        assert!((top_left[0] - 0.0).abs() < 1e-3, "u top-left {}", top_left[0]);
        assert!(
            (top_left[1] - 1.0).abs() < 1e-3,
            "v top-left {}",
            top_left[1]
        );
    }

    #[test]
    fn lens_distort_undistort_roundtrip() {
        let lens = LensParams {
            k1: 0.12,
            k2: -0.05,
            center: [0.05, -0.03],
            squeeze: 1.2,
            asymmetric: [0.02, -0.01],
        };
        let points = [[0.0, 0.0], [0.3, 0.4], [-0.5, 0.25], [0.7, -0.6]];
        for p in points {
            let q = radial_undistort(p, lens);
            let back = radial_distort(q, lens);
            assert!((back[0] - p[0]).abs() < 1e-2, "x {} vs {}", back[0], p[0]);
            assert!((back[1] - p[1]).abs() < 1e-2, "y {} vs {}", back[1], p[1]);

            let q2 = radial_distort(p, lens);
            let back2 = radial_undistort(q2, lens);
            assert!((back2[0] - p[0]).abs() < 1e-2, "x2 {} vs {}", back2[0], p[0]);
            assert!((back2[1] - p[1]).abs() < 1e-2, "y2 {} vs {}", back2[1], p[1]);
        }
    }
}
