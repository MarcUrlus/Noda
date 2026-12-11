//! Clean-room implementation of the UV remapping operators (spec section 3).
//!
//! Only `Image` from the parent module is used; all sampling maths is local so
//! the behaviour does not depend on any previously existing implementation.

use super::Image;
use rayon::prelude::*;

// ---------------------------------------------------------------------------
// small numeric helpers
// ---------------------------------------------------------------------------

fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn clamp01(v: f32) -> f32 {
    clamp(v, 0.0, 1.0)
}

fn clamp_i(v: i64, lo: i64, hi: i64) -> i64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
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

/// Wrap a single integer pixel index into `[0, n-1]`.
/// 0 = clamp, 1 = repeat, 2 = mirror.
fn wrap_index(i: i64, n: usize, mode: usize) -> i64 {
    let len = n as i64;
    if len <= 0 {
        return 0;
    }
    match mode {
        1 => {
            let mut r = i % len;
            if r < 0 {
                r += len;
            }
            r
        }
        2 => {
            let m = len - 1;
            if m <= 0 {
                return 0;
            }
            let period = 2 * m;
            let mut r = i % period;
            if r < 0 {
                r += period;
            }
            if r > m {
                period - r
            } else {
                r
            }
        }
        _ => clamp_i(i, 0, len - 1),
    }
}

/// Fetch one source pixel.
///
/// `mode`: 0 = transparent outside, 1 = clamp (replicate edge),
/// 2 = wrap with `wrap = [wrap_u, wrap_v]`.
fn fetch(img: &Image, ix: i64, iy: i64, mode: usize, wrap: [usize; 2]) -> [f32; 4] {
    match mode {
        0 => {
            if ix < 0 || iy < 0 || ix >= img.w as i64 || iy >= img.h as i64 {
                [0.0; 4]
            } else {
                img.get_transparent(ix as isize, iy as isize)
            }
        }
        2 => img.get_transparent(
            wrap_index(ix, img.w, wrap[0]) as isize,
            wrap_index(iy, img.h, wrap[1]) as isize,
        ),
        _ => img.get_transparent(
            clamp_i(ix, 0, img.w as i64 - 1) as isize,
            clamp_i(iy, 0, img.h as i64 - 1) as isize,
        ),
    }
}

/// Local bilinear / nearest sampler with explicit out-of-bounds policy.
fn sample_filtered(
    img: &Image,
    x: f32,
    y: f32,
    filter: usize,
    mode: usize,
    wrap: [usize; 2],
) -> [f32; 4] {
    if filter == 0 {
        return fetch(img, x.round() as i64, y.round() as i64, mode, wrap);
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let tx = x - x0;
    let ty = y - y0;
    let p00 = fetch(img, x0 as i64, y0 as i64, mode, wrap);
    let p10 = fetch(img, x0 as i64 + 1, y0 as i64, mode, wrap);
    let p01 = fetch(img, x0 as i64, y0 as i64 + 1, mode, wrap);
    let p11 = fetch(img, x0 as i64 + 1, y0 as i64 + 1, mode, wrap);
    lerp4(lerp4(p00, p10, tx), lerp4(p01, p11, tx), ty)
}

// ---------------------------------------------------------------------------
// public operators
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn i_distort(
    img: &Image,
    uv: &Image,
    channel_u: usize,
    channel_v: usize,
    channel_a: usize,
    unpremult_uv: bool,
    uv_offset: [f32; 2],
    uv_scale: [f32; 2],
    filter: usize,
    clamp_output: bool,
    black_outside: bool,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let w = img.w;
    let h = img.h;
    let mut out = Image::new(w, h);
    let mix = clamp01(mix_amt);
    let mode = if black_outside { 0usize } else { 1usize };

    if w == 0 || h == 0 {
        return out;
    }
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                let orig = img.px[y * w + x];

                // UV is read at the same integer pixel (no filtering).
                let mut uvp = uv.get_transparent(x as isize, y as isize);
                let a = uvp[channel_a];
                if unpremult_uv && a > 1e-4 {
                    for c in 0..3 {
                        uvp[c] /= a;
                    }
                }

                let u = (uvp[channel_u] - uv_offset[0]) * uv_scale[0];
                let v = (uvp[channel_v] - uv_offset[1]) * uv_scale[1];

                let mut s =
                    sample_filtered(img, x as f32 + u, y as f32 + v, filter, mode, [0, 0]);

                // Apply the selected UV alpha channel to the whole RGBA sample.
                for c in 0..4 {
                    s[c] *= a;
                }
                if clamp_output {
                    for c in 0..4 {
                        s[c] = clamp01(s[c]);
                    }
                }
                if unpremult {
                    let oa = s[3];
                    for c in 0..3 {
                        s[c] *= oa;
                    }
                }

                *pixel = lerp4(orig, s, mix);
            }
        });

    out
}

#[allow(clippy::too_many_arguments)]
pub fn stmap(
    src: &Image,
    uv: &Image,
    channel_u: usize,
    channel_v: usize,
    channel_a: usize,
    unpremult_uv: bool,
    uv_offset: [f32; 2],
    uv_scale: [f32; 2],
    v_origin: usize,
    wrap_u: usize,
    wrap_v: usize,
    filter: usize,
    clamp_output: bool,
    black_outside: bool,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    // STMap addressing is fully governed by the wrap modes; black_outside is
    // accepted for signature parity with i_distort and has no additional effect.
    let _ = black_outside;

    let w = uv.w;
    let h = uv.h;
    let mut out = Image::new(w, h);
    let mix = clamp01(mix_amt);
    let swm = src.w.saturating_sub(1) as f32;
    let shm = src.h.saturating_sub(1) as f32;
    let wrap = [wrap_u, wrap_v];

    if w == 0 || h == 0 {
        return out;
    }
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                // Mix baseline: source pixel at the output coordinate, clamped.
                let bx = x.min(src.w.saturating_sub(1)) as isize;
                let by = y.min(src.h.saturating_sub(1)) as isize;
                let baseline = src.get_transparent(bx, by);

                let mut uvp = uv.get_transparent(x as isize, y as isize);
                let a = uvp[channel_a];
                if unpremult_uv && a > 1e-4 {
                    for c in 0..3 {
                        uvp[c] /= a;
                    }
                }

                // Offset/scale first, then bottom-up -> top-down V conversion.
                let u = (uvp[channel_u] - uv_offset[0]) * uv_scale[0];
                let mut v = (uvp[channel_v] - uv_offset[1]) * uv_scale[1];
                if v_origin == 0 {
                    v = 1.0 - v;
                }

                let mut s = sample_filtered(src, u * swm, v * shm, filter, 2usize, wrap);

                for c in 0..4 {
                    s[c] *= a;
                }
                if clamp_output {
                    for c in 0..4 {
                        s[c] = clamp01(s[c]);
                    }
                }
                if unpremult {
                    let oa = s[3];
                    for c in 0..3 {
                        s[c] *= oa;
                    }
                }

                *pixel = lerp4(baseline, s, mix);
            }
        });

    out
}

// ---------------------------------------------------------------------------
// tests (spec section 9, items 4-5, UV parts)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f32 = 1e-4;

    fn gradient(w: usize, h: usize) -> Image {
        let mut im = Image::new(w, h);
        let sx = (w.saturating_sub(1).max(1)) as f32;
        let sy = (h.saturating_sub(1).max(1)) as f32;
        for y in 0..im.h {
            for x in 0..im.w {
                im.px[y * im.w + x] = [x as f32 / sx, y as f32 / sy, 0.5, 1.0];
            }
        }
        im
    }

    fn assert_close(got: [f32; 4], want: [f32; 4], tol: f32) {
        for c in 0..4 {
            assert!(
                (got[c] - want[c]).abs() <= tol,
                "channel {}: got {} want {}",
                c,
                got[c],
                want[c]
            );
        }
    }

    // Item 4: mix = 0 returns the original image (IDistort and STMap).
    #[test]
    fn idistort_mix_zero_returns_original() {
        let img = gradient(8, 6);
        let uv = gradient(8, 6);
        let out = i_distort(
            &img, &uv, 0, 1, 3, false, [0.0, 0.0], [1.0, 1.0], 1, true, false, false, 0.0,
        );
        for y in 0..img.h {
            for x in 0..img.w {
                assert_close(out.px[y * img.w + x], img.px[y * img.w + x], 1e-6);
            }
        }
    }

    #[test]
    fn stmap_mix_zero_returns_original() {
        let src = gradient(8, 6);
        let uv = gradient(8, 6);
        let out = stmap(
            &src, &uv, 0, 1, 3, false, [0.0, 0.0], [1.0, 1.0], 1, 0, 0, 1, true, false, false,
            0.0,
        );
        for y in 0..uv.h {
            for x in 0..uv.w {
                let want = src.px[(y.min(src.h - 1)) * src.w + (x.min(src.w - 1))];
                assert_close(out.px[y * uv.w + x], want, 1e-6);
            }
        }
    }

    // Item 5: STMap identity map preserves a gradient when U/V are centre
    // (normalised, 0.5-at-centre) coordinates.
    #[test]
    fn stmap_identity_preserves_gradient() {
        let src = gradient(16, 12);
        let mut uv = Image::new(src.w, src.h);
        for y in 0..src.h {
            for x in 0..src.w {
                uv.px[y * uv.w + x] = [
                    x as f32 / (src.w - 1) as f32,
                    y as f32 / (src.h - 1) as f32,
                    0.0,
                    1.0,
                ];
            }
        }
        let out = stmap(
            &src, &uv, 0, 1, 3, false, [0.0, 0.0], [1.0, 1.0], 1, 0, 0, 1, true, false, false,
            1.0,
        );
        for y in 0..src.h {
            for x in 0..src.w {
                assert_close(out.px[y * src.w + x], src.px[y * src.w + x], TOL);
            }
        }
    }

    // IDistort with a zero (but opaque) UV map is also identity.
    #[test]
    fn idistort_zero_uv_preserves_gradient() {
        let src = gradient(16, 12);
        let mut uv = Image::new(src.w, src.h);
        for p in uv.px.iter_mut() {
            *p = [0.0, 0.0, 0.0, 1.0];
        }
        let out = i_distort(
            &src, &uv, 0, 1, 3, false, [0.0, 0.0], [1.0, 1.0], 1, true, false, false, 1.0,
        );
        for y in 0..src.h {
            for x in 0..src.w {
                assert_close(out.px[y * src.w + x], src.px[y * src.w + x], TOL);
            }
        }
    }
}
